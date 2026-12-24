use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::Task;
use iced::widget::scrollable::Viewport;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::app::attention::{self, Attention, Owner};
use crate::app::conversation::{dispatch_pending, switch_tab};
use crate::app::session_tab::{SourceBody, prune_stale_markdown_sources};
use crate::app::{
    App, ConversationEvent, Message, SessionEndStatus, SessionTab, StopSubtaskConfirm,
};
use crate::llm::DialogPhase;
use crate::model::{Cost, ModelConfig, TaskTier, TokenAmount};
use crate::tools::TASK_MODES;
use crate::views::search_bar::SearchState;
use crate::views::{reveal_ask, scroll_to_end};
use crabot::HashSetExt;
use crabot::chat::{
    TextContent, ToolCall, ToolResult, Turn, TurnBody, attachment_marker_items, image_marker_paths,
    replace_emoji,
};
use crabot::i18n::Lang;
use crabot::lock;
use crabot::session::{RENEW_HINT_PROMPT, Session, first_line_label};
use crabot::user::{UserPrompt, WorkMode};
use genai::chat::{ChatMessage, ChatRole};

/// Minimum context-window size (tokens) for which the auto-injected renew hint is eligible.
const MIN_CW_FOR_RENEW_HINT: u32 = 1_000_000;
/// Seconds the builtin ask tool waits for user input before timing out.
pub(crate) const ASK_TIMEOUT_SECS: u64 = 180;
/// Seconds added to the ask deadline each time the user clicks "Extend".
pub(crate) const ASK_EXTEND_SECS: u64 = 300;
/// Tool result for a task dropped because its parent stopped waiting.
pub(super) const TASK_DROPPED: &str =
    "Subtask was not started: the parent session no longer waits for it.";
/// Result returned to a parent when the user stops its sub-agent.
pub(crate) const USER_CANCELLED_TASK: &str = "User cancelled this task";

/// Streaming session state bundled together for the LLM interaction lifecycle.
#[derive(Debug)]
pub(crate) struct SessionState {
    /// Current phase of the LLM interaction.
    phase: DialogPhase,
    /// Flat turn index of the next assistant placeholder to backfill.
    pub(crate) backfill_from: usize,
    /// Cancellation token to stop an in-progress stream early.
    pub(crate) cancel_token: CancellationToken,
    /// Monotonic id of the active stream; tags retry ticks so stale ones are dropped.
    stream_gen: u64,
    /// Attempt whose countdown was dismissed by `RetryNow`; its late ticks are dropped.
    dismissed_retry_attempt: Option<u32>,
    /// Shared slot for a raw user prompt injected during streaming.
    pub(crate) injected_prompt: Arc<Mutex<Option<UserPrompt>>>,
    /// UI mirror of the injected prompt; drives the pending header and post-stream relaunch.
    pub(crate) pending_prompt: Option<UserPrompt>,
    /// Active ask-tool request shown in the tool turn.
    pub(crate) ask_request: Option<AskRequest>,
    pub(crate) ask_input: String,
    /// Free-text custom-answer input is visible ("Enter my answer" toggle).
    pub(crate) ask_custom_input: bool,
    /// Shared ask-tool deadline — the UI extends it while a question is pending.
    pub(crate) ask_deadline: Arc<Mutex<Instant>>,
    /// Seconds left on the active ask countdown (ticked by `AskCountdown`).
    pub(crate) ask_seconds_left: u64,
    /// Sender for the builtin ask tool — the UI calls `send()` to deliver
    /// the user's response to the streaming task's receiver.
    pub(crate) ask_sender: Option<mpsc::UnboundedSender<Result<String, String>>>,
    /// Sender for task-tool reports, tagged with the originating call_id so
    /// parallel task calls can be correlated.
    pub(crate) task_sender: Option<mpsc::UnboundedSender<(String, Result<String, String>)>>,
    /// Whether to auto-scroll the message view to the bottom during streaming (UI thread only).
    pub(crate) auto_scroll: Cell<bool>,
    /// Last notified `(offset_y, distance_from_bottom)` — baseline for detecting upward user scrolls.
    pub(crate) last_scroll: Cell<Option<(f32, f32)>>,
    /// Whether content overflows the viewport; scroll keys pause auto-scroll only then.
    /// Sticky once set: iced sends no viewport notification while the content fits.
    pub(crate) content_overflows: Cell<bool>,
    /// Timestamp of the last auto-scroll snap, throttled to avoid jitter.
    pub(crate) scroll_throttle: Cell<Instant>,
    /// Cooldown counter for renew hints — only inject every N ToolExecuting phases.
    pub(crate) renew_hint_cooldown: Cell<u32>,
    /// Auto-retry countdown shown while the phase is `Retrying`.
    retry: Option<RetryInfo>,
    /// UI → stream trigger that skips the auto-retry countdown.
    pub(crate) retry_signal: Arc<RetrySignal>,
    /// Failure label shown until the next request starts.
    pub(crate) last_error: Option<Cow<'static, str>>,
    /// Encoded images attached to this session's requests, shared with the
    /// stream tasks and dropped when the tab closes. Async-locked because a
    /// request encodes pictures between awaits.
    pub(crate) image_cache: Arc<tokio::sync::Mutex<crate::llm::ImageCache>>,
}

impl SessionState {
    /// Create a fresh session state.
    pub(crate) fn new() -> Self {
        Self {
            phase: DialogPhase::Idle,
            backfill_from: 0,
            cancel_token: CancellationToken::new(),
            stream_gen: 0,
            dismissed_retry_attempt: None,
            injected_prompt: Arc::new(Mutex::new(None)),
            pending_prompt: None,
            ask_request: None,
            ask_input: String::new(),
            ask_custom_input: false,
            ask_deadline: Arc::new(Mutex::new(Instant::now())),
            ask_seconds_left: 0,
            ask_sender: None,
            task_sender: None,
            auto_scroll: Cell::new(true),
            last_scroll: Cell::new(None),
            content_overflows: Cell::new(false),
            scroll_throttle: Cell::new(Instant::now()),
            renew_hint_cooldown: Cell::new(0),
            retry: None,
            retry_signal: Arc::new(RetrySignal::default()),
            last_error: None,
            image_cache: Arc::new(tokio::sync::Mutex::new(crate::llm::ImageCache::default())),
        }
    }

    /// Reset per-run state and return a fresh cancel token plus stream generation.
    pub(crate) fn begin_stream(&mut self) -> (CancellationToken, u64) {
        self.set_phase(DialogPhase::LlmLoading);
        self.stream_gen += 1;
        self.dismissed_retry_attempt = None;
        self.last_error = None;
        self.retry_signal.take();
        self.cancel_token = CancellationToken::new();
        (self.cancel_token.clone(), self.stream_gen)
    }

    /// Current LLM interaction phase.
    pub(crate) fn phase(&self) -> DialogPhase {
        self.phase
    }

    /// Set the phase, dropping any retry countdown that no longer applies.
    fn set_phase(&mut self, phase: DialogPhase) {
        self.retry = None;
        self.phase = phase;
    }

    /// Accept a retry tick from the active stream, dropping stale, stopped, or dismissed ones.
    fn accept_retry_countdown(&mut self, stream_gen: u64, info: RetryInfo) {
        if stream_gen != self.stream_gen
            || self.stop_requested()
            || self.phase == DialogPhase::Idle
            || self
                .dismissed_retry_attempt
                .is_some_and(|attempt| info.attempt <= attempt)
        {
            return;
        }
        self.phase = DialogPhase::Retrying;
        self.retry = Some(info);
    }

    /// Signal this session to stop streaming.
    pub(crate) fn stop(&self) {
        self.cancel_token.cancel();
    }

    /// Whether a stop is in flight for the active stream.
    pub(crate) fn stop_requested(&self) -> bool {
        self.cancel_token.is_cancelled()
    }

    /// Enable or pause auto-scroll for this session.
    pub(crate) fn set_auto_scroll(&self, enabled: bool) {
        self.auto_scroll.set(enabled);
    }

    /// Pause auto-scroll on a scroll-up intent; no-op when the view does not overflow.
    pub(crate) fn pause_auto_scroll(&self) {
        if self.content_overflows.get() {
            self.set_auto_scroll(false);
        }
    }

    /// Push the ask deadline back by `ASK_EXTEND_SECS` and refresh the
    /// countdown immediately instead of waiting for the next tick.
    pub(crate) fn extend_ask_deadline(&mut self) {
        let mut deadline = lock(&self.ask_deadline);
        *deadline += Duration::from_secs(ASK_EXTEND_SECS);
        self.ask_seconds_left = deadline.saturating_duration_since(Instant::now()).as_secs();
    }

    /// Store the raw content of a user prompt into the shared lock for
    /// interrupt injection into the ongoing stream on this tab.
    pub(crate) fn inject_prompt(&mut self, prompt: UserPrompt) {
        if let Ok(mut pending) = self.injected_prompt.lock() {
            *pending = Some(prompt.clone());
        }
        // for display on UI
        self.pending_prompt = Some(prompt);
    }

    /// Localized human-readable status label for the current streaming phase.
    pub(crate) fn status(&self, lang: Lang, session_empty: bool) -> Cow<'static, str> {
        // While auto-retrying, surface the failure reason and countdown.
        if let Some(retry) = &self.retry {
            return Cow::Owned(retry.label(lang));
        }
        // After a terminal failure, keep the reason visible until the next request.
        if let Some(error) = &self.last_error {
            return Cow::Owned(format!("❌ {}", lang.tr(error)));
        }
        match self.phase {
            // A `Retrying` phase always carries a countdown; without one it is just loading.
            DialogPhase::LlmLoading | DialogPhase::Retrying => {
                Cow::Borrowed(lang.tr("⏳ Loading LLM…"))
            }
            DialogPhase::LlmThinking => Cow::Borrowed(lang.tr("💭 LLM thinking…")),
            DialogPhase::ToolExecuting => Cow::Borrowed(lang.tr("🛠️ Tool executing…")),
            DialogPhase::Idle => {
                if session_empty {
                    Cow::Borrowed(lang.tr("Send user prompt to start dialog with LLM"))
                } else {
                    Cow::Borrowed(lang.tr("✅ Ready"))
                }
            }
        }
    }
}

/// Auto-retry countdown shown in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetryInfo {
    /// Attempt that runs after the countdown.
    pub(crate) attempt: u32,
    /// Total attempts (initial request + retries).
    pub(crate) max_attempts: u32,
    /// Seconds remaining until the next attempt.
    pub(crate) seconds_left: u32,
    /// Short label for the failure that triggered this retry, e.g. `response timeout`.
    pub(crate) status: Cow<'static, str>,
}

impl RetryInfo {
    /// Localized failure summary with remaining countdown.
    fn label(&self, lang: Lang) -> String {
        let countdown = lang
            .tr("Retry in {seconds} second{s} ({attempt}/{max})")
            .replace("{seconds}", &self.seconds_left.to_string())
            .replace("{s}", if self.seconds_left == 1 { "" } else { "s" })
            .replace("{attempt}", &self.attempt.to_string())
            .replace("{max}", &self.max_attempts.to_string());
        format!("❌ {} · {countdown}", lang.tr(&self.status))
    }
}

/// UI → stream trigger that skips the auto-retry countdown.
#[derive(Debug, Default)]
pub(crate) struct RetrySignal {
    triggered: AtomicBool,
    notify: tokio::sync::Notify,
}

impl RetrySignal {
    /// Skip the remaining countdown and retry immediately.
    pub(crate) fn trigger(&self) {
        self.triggered.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    /// Consume a pending trigger.
    pub(crate) fn take(&self) -> bool {
        self.triggered.swap(false, Ordering::AcqRel)
    }

    /// Wait until a trigger is pending.
    pub(crate) async fn wait(&self) {
        while !self.take() {
            self.notify.notified().await;
        }
    }
}

/// Request displayed by the builtin ask tool.
#[derive(Debug, Clone)]
pub(crate) struct AskRequest {
    pub question: String,
    pub options: Vec<String>,
}

/// Action taken from the builtin ask tool UI controls.
#[derive(Debug, Clone)]
pub(crate) enum AskAction {
    /// User submitted an answer (text read from `ask_input`).
    Ok,
    /// User chose to skip the question.
    YouDecide,
    /// User toggles the free-text input to type a custom answer.
    EnterAnswer,
    /// User selected one of the provided options.
    OptionSelected(String),
    /// User extended the response deadline.
    Extend,
}

/// Task-tool spawn request — defined in the lib crate next to the tool.
pub(crate) use crabot::tools::TaskRequest;

/// A task-tool call parked until a sub-agent slot frees up.
#[derive(Debug)]
pub(crate) struct QueuedTask {
    /// Originating (parent) tab number — its stream still waits for the report.
    pub(crate) parent: usize,
    /// Parent tab label ("Session 3", "Session 1-3") for the queue row.
    pub(crate) parent_label: String,
    /// The pending spawn request.
    pub(crate) request: TaskRequest,
}

impl QueuedTask {
    /// Longest label the queue row keeps before an ellipsis.
    const LABEL_MAX_CHARS: usize = 40;

    /// One-line label: the title, else the prompt's first non-empty line.
    pub(crate) fn label(&self) -> String {
        let title = self.request.title.as_deref().unwrap_or_default();
        let text = if title.trim().is_empty() {
            &self.request.prompt
        } else {
            title
        };
        first_line_label(text, Self::LABEL_MAX_CHARS)
    }
}

/// Events emitted from the streaming runtime channel.
#[derive(Debug, Clone)]
pub(crate) enum SessionEvent {
    ToolCalls(Vec<ToolCall>),
    /// Paths snapshotted before tool execution — populate the right-pane Revert list.
    SnapshotsCaptured(Vec<String>),
    AskRequest(AskRequest),
    /// Seconds remaining on the active ask-tool deadline (ticked every second).
    AskCountdown(u64),
    /// Prompt string for creating a new session to continue the task.
    RenewRequest(String),
    /// Spawn a sub-agent session; its final report answers the tool call.
    TaskRequest(TaskRequest),
    Content(String),
    Reasoning(String),
    ToolResult(ToolResult),
    /// Incremental output chunk from a running tool; `call_id` matches the
    /// pending call in the `Temp` turn.
    ToolOutput {
        call_id: Option<String>,
        chunk: String,
    },
    /// A user prompt injected during streaming (consumed by `send_stream`).
    UserPrompt(String),
    /// A complete genai message — recorded in history and persisted immediately.
    MessageReady(ChatMessage),
    /// Tool declarations sent with the request — audit-only, written when they change.
    Tools(Vec<genai::chat::Tool>),
    TokenUsage(Option<genai::chat::Usage>),
    /// Auto-retry countdown after a transient failure; enters `DialogPhase::Retrying`.
    RetryCountdown {
        /// Stream generation that produced this countdown; stale ticks are dropped.
        stream_gen: u64,
        /// Countdown detail for the upcoming attempt.
        info: RetryInfo,
    },
    /// Skip the remaining auto-retry countdown and retry immediately.
    RetryNow,
    /// Non-fatal warning appended to the conversation (not persisted to history).
    Notice(String),
    Done,
    /// A terminal failure; the run stopped without finishing.
    Error {
        message: String,
        /// Short status-bar label for the failure.
        status: Cow<'static, str>,
    },
    Cancelled,
    PhaseChange(DialogPhase),
    Stop,
}

impl SessionEvent {
    /// A terminal failure.
    pub(crate) fn error(message: impl Into<String>, status: impl Into<Cow<'static, str>>) -> Self {
        Self::Error {
            message: message.into(),
            status: status.into(),
        }
    }
}

/// Handle a streaming event for a specific tab.
pub(crate) fn update(
    event: SessionEvent,
    tab: &mut SessionTab,
    model_cost: Option<Cost>,
    context_window: Option<u32>,
    fill_ratio_threshold: f32,
    viewing: bool,
) -> Task<()> {
    let SessionTab {
        session_state,
        session,
        pane,
        dialog_title,
        search,
        expanded_dialogs,
        expanded_turns,
        markdown_source_turns,
        end_status,
        snapshot_files,
        modified_files_error,
        ..
    } = tab;
    let state: &mut SessionState = session_state;

    match event {
        SessionEvent::RetryCountdown { stream_gen, info } => {
            state.accept_retry_countdown(stream_gen, info);
            return Task::none();
        }
        SessionEvent::RetryNow => {
            // Leave Retrying immediately; remember the attempt so late ticks drop.
            if !state.stop_requested()
                && let Some(attempt) = state.retry.as_ref().map(|retry| retry.attempt)
            {
                state.dismissed_retry_attempt = Some(attempt);
                state.set_phase(DialogPhase::LlmLoading);
                state.retry_signal.trigger();
            }
            return Task::none();
        }
        SessionEvent::ToolCalls(tcs) => {
            *modified_files_error = None;
            // Live `ask` turns stay in this dialog; reload splits them (`rebuild_dialogs`).
            session.push_turn(Turn::from_tool_results(vec![]));
            session.push_turn(Turn::from_tool_calls(tcs));
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::SnapshotsCaptured(files) => {
            snapshot_files.extend(files);
        }
        SessionEvent::AskRequest(request) => {
            state.ask_request = Some(request);
            state.ask_input.clear();
            state.ask_custom_input = false;
            state.ask_seconds_left = ASK_TIMEOUT_SECS;
            if viewing {
                state.set_auto_scroll(true);
                return reveal_ask();
            }
        }
        SessionEvent::AskCountdown(seconds_left) => {
            state.ask_seconds_left = seconds_left;
            return Task::none();
        }
        SessionEvent::Content(chunk) => {
            if let Some(last) = session.last_turn_mut()
                && let TurnBody::Text(tc) = &mut last.body
            {
                tc.content.push_str(&chunk);
            }
            return if viewing {
                maybe_scroll_to_end_throttled(&state.auto_scroll, &state.scroll_throttle)
            } else {
                Task::none()
            };
        }
        SessionEvent::Reasoning(chunk) => {
            if let Some(last) = session.last_turn_mut()
                && let TurnBody::Text(tc) = &mut last.body
            {
                tc.reasoning
                    .get_or_insert_with(String::new)
                    .push_str(&chunk);
            }
            return if viewing {
                maybe_scroll_to_end_throttled(&state.auto_scroll, &state.scroll_throttle)
            } else {
                Task::none()
            };
        }
        SessionEvent::ToolResult(tr) => {
            // Clear the ask UI when the ask tool completes (covers both
            // user-response and timeout paths).
            if tr.name == "ask" {
                state.ask_request = None;
            }
            session.track_tool_result(&tr);
            if let Some(dialog) = session.dialogs.last_mut() {
                dialog.push_tool_result(tr);
            }
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::ToolOutput { call_id, chunk } => {
            let Some(dialog) = session.dialogs.last_mut() else {
                return Task::none();
            };
            // Drops stale chunks; creates the placeholder on the first chunk.
            let Some((idx, created)) = dialog.push_tool_output(call_id.as_deref(), &chunk) else {
                return Task::none();
            };
            // First chunk reveals the live output; later chunks must not
            // re-expand what the user collapsed.
            if created {
                expanded_turns.set((session.total_turns() - 2, idx), true);
            }
            return if viewing {
                maybe_scroll_to_end_throttled(&state.auto_scroll, &state.scroll_throttle)
            } else {
                Task::none()
            };
        }
        SessionEvent::UserPrompt(content) => {
            // Take the mode from the pending prompt before clearing it.
            let mode = state.pending_prompt.as_ref().and_then(|p| p.mode);
            // A user message always creates a new dialog.
            let title = Session::derive_title(&content);
            session.add_dialog(title.clone(), mode);
            *dialog_title = title;
            expanded_dialogs.insert(session.dialogs.len() - 1);
            session.push_turn(Turn::user(content));
            state.pending_prompt = None;
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::Tools(tools) => {
            // Audit-only, deduped by the session.
            if session.record_tools(&tools) {
                let _ = session.save();
            }
            // Mark this selection as sent; later edits stay local.
            pane.tools_revision = session.tools_revision();
            return Task::none();
        }
        SessionEvent::MessageReady(msg) => {
            if msg.role == ChatRole::System {
                // Audit only: never a UI turn; deduped on record.
                if let Some(text) = msg.content.joined_texts() {
                    session.record_system_prompt(&text);
                }
                return Task::none();
            }
            // Attachment markers become their own user-facing block. History
            // keeps the marker; file contents are materialized per request.
            if let Some(items) = attachment_marker_items(&msg) {
                let timestamp = session.push_message(msg);
                session.push_turn_at(Turn::attachment(items), timestamp);
                let _ = session.save();
                return if viewing {
                    maybe_scroll_to_end(&state.auto_scroll)
                } else {
                    Task::none()
                };
            }
            // A real user message starts a new round. Image markers are plumbing,
            // so they don't count — this mirrors `rebuild_dialogs`' round counting.
            if msg.role == ChatRole::User && image_marker_paths(&msg).is_none() {
                session.begin_round();
            }
            // Only non-empty assistant messages are emitted, so record as-is.
            backfill_assistant_turn(state, session, &msg);
            session.push_message(msg);
            prune_stale_markdown_sources(session, markdown_source_turns);
            let _ = session.save();
        }
        SessionEvent::TokenUsage(usage) => {
            // If no usage (provider didn't report it) — keep the previous value.
            let Some(u) = usage else { return Task::none() };
            let tokens = TokenAmount::from_genai(&u);
            if tokens.prompt == 0 && tokens.output == 0 {
                return Task::none();
            }
            session.accumulate_tokens(&tokens, model_cost);
            // Refresh the markdown cache after all chunks are collected.
            refresh_last_turn_markdown(session, markdown_source_turns);
        }
        SessionEvent::Notice(text) => {
            session.push_notice(text);
            search.invalidate_offsets();
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::Done => {
            session.stamp_response();
            end_stream(state, session, end_status, search, SessionEndStatus::Done);
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::Error { message, status } => {
            state.last_error = Some(status);
            record_error_turn(session, &message);
            // Stamp after the error turn so the Tally's updated_at covers it.
            clear_pending_with_notice(state, session);
            prune_stale_markdown_sources(session, markdown_source_turns);
            session.stamp_response();
            end_stream(state, session, end_status, search, SessionEndStatus::Error);
            return if viewing {
                maybe_scroll_to_end(&state.auto_scroll)
            } else {
                Task::none()
            };
        }
        SessionEvent::Cancelled => {
            clear_pending_with_notice(state, session);
            refresh_last_turn_markdown(session, markdown_source_turns);
            end_stream(
                state,
                session,
                end_status,
                search,
                SessionEndStatus::Cancelled,
            );
        }
        SessionEvent::PhaseChange(phase) => {
            if phase == DialogPhase::LlmThinking {
                // A retry re-emits LlmThinking — replace the failed attempt's placeholder.
                replace_stale_placeholder(
                    session,
                    state.backfill_from,
                    expanded_turns,
                    markdown_source_turns,
                );
                session.push_turn(Turn::assistant(String::new(), None));
                search.invalidate_offsets();
                // Back-date so the first content chunk scrolls immediately.
                state.scroll_throttle.set(Instant::now() - SCROLL_THROTTLE);
            } else if phase == DialogPhase::ToolExecuting {
                session.stamp_response();
                // Suggest renew past the fill threshold unless a prompt is pending or the tool was not sent.
                let cooldown = state.renew_hint_cooldown.get();
                if cooldown > 0 {
                    state.renew_hint_cooldown.set(cooldown - 1);
                } else if state.pending_prompt.is_none()
                    && session.tool_names().is_some_and(|n| n.contains("renew"))
                    && let Some(cw) = context_window
                    && cw >= MIN_CW_FOR_RENEW_HINT
                    && let Some(tokens) = session.latest_usage()
                    && tokens.context_fill_ratio(cw) >= fill_ratio_threshold
                {
                    let prompt = UserPrompt::new(
                        session.dialogs.last().and_then(|d| d.mode),
                        RENEW_HINT_PROMPT.into(),
                        None,
                    );
                    state.inject_prompt(prompt);
                    state.renew_hint_cooldown.set(5);
                }
            }
            // Any stream phase change means the retry countdown has ended.
            state.dismissed_retry_attempt = None;
            state.set_phase(phase);
        }
        SessionEvent::Stop => {
            // Sub-agent confirmations are intercepted in `session_event`.
            state.stop();
        }
        // RenewRequest / TaskRequest are intercepted earlier in session_event.
        SessionEvent::RenewRequest(_) | SessionEvent::TaskRequest(_) => {
            unreachable!("intercepted in session_event")
        }
    }
    Task::none()
}

/// Track a session-view scroll: pause auto-scroll away from the bottom, resume at it.
pub(crate) fn handle_scroll(state: &SessionState, viewport: Viewport) {
    let offset_y = viewport.absolute_offset().y;
    let distance_y = viewport.distance_to_end().y;
    state
        .content_overflows
        .set(viewport.content.height > viewport.bounds.height);
    // Track while idle too, so the baseline is never stale at stream start.
    let previous = state.last_scroll.replace(Some((offset_y, distance_y)));
    if state.phase != DialogPhase::Idle
        && let Some(auto_scroll) = auto_scroll_after(previous, offset_y, distance_y)
    {
        state.set_auto_scroll(auto_scroll);
    }
}

/// Pause auto-scroll on the viewing tab — the viewport notification arrives too
/// late (next redraw) for a streaming chunk, so pause eagerly.
pub(crate) fn pause_and_scroll(app: &mut App, task: Task<()>) -> Task<Message> {
    app.conversation
        .viewing_mut()
        .session_state
        .pause_auto_scroll();
    task.discard()
}

/// Pixels from the bottom within which the view counts as at the end.
/// Wide enough to resume auto-scroll near the bottom, narrow enough that a wheel notch pauses.
const BOTTOM_EPSILON: f32 = 4.0;

/// Next auto-scroll state from the viewport offsets, or `None` to keep the current one.
fn auto_scroll_after(previous: Option<(f32, f32)>, offset_y: f32, distance_y: f32) -> Option<bool> {
    // Pause only on a genuine upward move: content growth never lowers the offset.
    if let Some((prev_offset, prev_distance)) = previous
        && offset_y < prev_offset
        && distance_y > prev_distance
    {
        return Some(false);
    }
    (distance_y <= BOTTOM_EPSILON).then_some(true)
}

// ── private helpers ───────────────────────────────────────────────

/// Wrap up a stream: clear the ask, set end status, persist, refresh search.
fn end_stream(
    state: &mut SessionState,
    session: &mut Session,
    end_status: &mut Option<SessionEndStatus>,
    search: &mut SearchState,
    status: SessionEndStatus,
) {
    state.ask_request = None;
    state.dismissed_retry_attempt = None;
    // Drop any unconsumed retry skip and rotate the token so stream state does not outlive the run.
    state.retry_signal.take();
    state.cancel_token = CancellationToken::new();
    *end_status = Some(status);
    state.set_phase(DialogPhase::Idle);
    let _ = session.save_with_tally();
    search.invalidate_offsets();
}

/// Notice text for a prompt that never ran, listing its attachments.
pub(super) fn unexecuted_prompt_notice(reason: &str, prompt: &UserPrompt) -> String {
    let mut msg = reason.to_string();
    let body = prompt.draft_text();
    if !body.is_empty() {
        msg.push_str(&format!("\n\n> {body}"));
    }
    let files = prompt.attachment_names();
    if !files.is_empty() {
        msg.push_str(&format!("\n>\n> Attachments: {files}"));
    }
    msg
}

/// Clear and report injected prompt after a stream ended without consuming it.
fn clear_pending_with_notice(state: &mut SessionState, session: &mut Session) {
    if let Ok(mut pending) = state.injected_prompt.lock()
        && let Some(prompt) = pending.take()
    {
        let msg = unexecuted_prompt_notice(
            "⚠️ Stream ended — the following prompt was **not executed**:",
            &prompt,
        );
        session.push_turn(Turn::assistant(msg, None));
    }
    state.pending_prompt = None;
}

/// Minimum interval between auto-scroll snaps during streaming.
const SCROLL_THROTTLE: Duration = Duration::from_millis(500);

fn maybe_scroll_to_end(auto_scroll: &Cell<bool>) -> Task<()> {
    if auto_scroll.get() {
        scroll_to_end()
    } else {
        Task::none()
    }
}

/// Throttled variant for scroll to end, preventing jitter from rapid-fire updates.
fn maybe_scroll_to_end_throttled(auto_scroll: &Cell<bool>, last: &Cell<Instant>) -> Task<()> {
    if !auto_scroll.get() {
        return Task::none();
    }
    let now = Instant::now();
    if now.duration_since(last.get()) < SCROLL_THROTTLE {
        return Task::none();
    }
    last.set(now);
    scroll_to_end()
}

/// Refresh the last text turn's Markdown cache and prune stale source keys.
fn refresh_last_turn_markdown(
    session: &mut Session,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
) {
    if let Some(last) = session.last_turn_mut()
        && let TurnBody::Text(tc) = &mut last.body
    {
        tc.refresh_md_cache();
    }
    prune_stale_markdown_sources(session, markdown_source_turns);
}

/// Put the error into the stream's empty assistant placeholder, or push it fresh.
fn record_error_turn(session: &mut Session, err: &str) {
    let msg = format!("Error: {err}");
    if let Some(turn) = session.last_turn_mut()
        && turn.role == ChatRole::Assistant
        && matches!(
            &turn.body,
            TurnBody::Text(TextContent { content, reasoning: None, .. }) if content.is_empty()
        )
    {
        turn.body = TurnBody::Text(TextContent {
            content: msg,
            ..Default::default()
        });
        return;
    }
    session.push_turn(Turn::assistant(msg, None));
}

/// Fill the next stream placeholder with the captured assistant text/reasoning.
/// The slot is claimed even when empty so the next message targets the next one.
fn backfill_assistant_turn(state: &mut SessionState, session: &mut Session, msg: &ChatMessage) {
    if msg.role != ChatRole::Assistant {
        return;
    }
    let Some((offset, turn)) = session
        .turns_from_mut(state.backfill_from)
        .enumerate()
        .find(|(_, t)| t.role == ChatRole::Assistant)
    else {
        return;
    };
    state.backfill_from += offset + 1;
    let text = msg.content.joined_texts().unwrap_or_default();
    let reasoning = msg.content.first_reasoning_content().map(str::to_string);
    if text.is_empty() && reasoning.is_none() {
        return;
    }
    let TurnBody::Text(tc) = &mut turn.body else {
        return;
    };
    if !text.is_empty() {
        tc.content = replace_emoji(&text);
    }
    if tc.reasoning.is_none() {
        tc.reasoning = reasoning;
    }
    tc.refresh_md_cache();
}

/// Drop the failed attempt's stale placeholder so the retried response
/// backfills it, clearing that turn's cached view state.
/// Stream turns only — a resend's last reply must stay put.
fn replace_stale_placeholder(
    session: &mut Session,
    backfill_from: usize,
    expanded_turns: &mut HashSet<(usize, usize)>,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
) {
    if session.total_turns() > backfill_from
        && let Some(last) = session.last_turn()
        && last.role == ChatRole::Assistant
        && matches!(&last.body, TurnBody::Text(_))
    {
        let stale_index = session.total_turns() - 1;
        if session.pop_last_turn().is_some() {
            // Text turns track collapsed reasoning at sub-index 0.
            expanded_turns.remove(&(stale_index, 0));
            prune_stale_markdown_sources(session, markdown_source_turns);
        }
    }
}

// ── App-level stream-event routing ─────────────────────────────────

/// The tab's effective model config: the session's model, or tab's selected model label.
pub(crate) fn tab_model_config(app: &App, tab: &SessionTab) -> Option<ModelConfig> {
    tab.session
        .model
        .clone()
        .or_else(|| app.models.get_config(&tab.pane.selected_model).cloned())
}

/// Whether the session started with a workspace layout — a successor session
/// should then receive a freshly rebuilt tree. Cheap: no filesystem access.
fn session_started_with_tree(tab: &SessionTab) -> bool {
    tab.session.first_user_message().is_some_and(|m| {
        m.content.parts().iter().any(|p| {
            p.as_text()
                .is_some_and(|t| t.starts_with("Working directory layout"))
        })
    })
}

/// Send the task-tool result, tagged with its call_id, to the parent tab's
/// waiting stream (if still open).
fn deliver_task_report(
    app: &mut App,
    parent_number: usize,
    call_id: &str,
    result: Result<String, String>,
) {
    let delivered = if let Some(pos) = app.conversation.tab_pos(parent_number)
        && let Some(sender) = app.conversation.session_tabs[pos]
            .session_state
            .task_sender
            .as_ref()
    {
        sender.send((call_id.to_string(), result)).is_ok()
    } else {
        false
    };
    if !delivered {
        // Parent tab closed or its stream ended — the report has nowhere to go.
        tracing::warn!(parent_tab = parent_number, call_id = %call_id, "task report dropped: parent stream no longer waiting");
    }
}

/// Deliver a failure report for a task spawn.
pub(super) fn fail_task_spawn(app: &mut App, number: usize, call_id: &str, message: String) {
    deliver_task_report(app, number, call_id, Err(message));
}

/// Stop confirmation data when a sub-agent's parent still waits; `None` otherwise.
fn stop_confirmation(app: &App, number: usize) -> Option<StopSubtaskConfirm> {
    let tab = app
        .conversation
        .session_tabs
        .iter()
        .find(|tab| tab.number == number && tab.running())?;
    let parent = tab.task_parent()?;
    let call_id = tab.task_call_id.as_deref()?;
    let parent_pos = app.conversation.waiting_task_pos(parent, call_id)?;
    Some(StopSubtaskConfirm {
        tab: number,
        parent,
        parent_label: app.conversation.session_tabs[parent_pos].tab_title(),
    })
}

/// Answer a pending sub-agent task call with a cancellation.
pub(super) fn cancel_pending_task(app: &mut App, number: usize) {
    app.overlay
        .stop_subtask
        .take_if(|confirm| confirm.tab == number || confirm.parent == number);
    if let Some((parent, call_id)) = take_task_report(app, number) {
        deliver_task_report(app, parent, &call_id, Err(USER_CANCELLED_TASK.into()));
    }
}

/// Take a tab's pending `(parent, call_id)` task report.
fn take_task_report(app: &mut App, number: usize) -> Option<(usize, String)> {
    let tab = app
        .conversation
        .session_tabs
        .iter_mut()
        .find(|tab| tab.number == number)?;
    let parent = tab.task_parent()?;
    tab.task_call_id.take().map(|call_id| (parent, call_id))
}

/// Which tool triggered this successor spawn — each carries its own payload.
#[derive(Debug, Clone)]
pub(crate) enum SpawnKind {
    Renew {
        mode: Option<WorkMode>,
    },
    Task {
        call_id: String,
        title: Option<String>,
        preamble: Option<String>,
    },
}

/// Prepared successor-session spawn (renew/task tool) whose blocking workspace
/// scan has completed off the UI thread; the continuation message completes the spawn.
#[derive(Debug, Clone)]
pub(crate) struct SuccessorSpawn {
    /// Origin/parent tab number.
    pub(crate) number: usize,
    pub(crate) selected_model: String,
    pub(crate) selected_preamble: String,
    pub(crate) model: ModelConfig,
    pub(crate) workspace: PathBuf,
    /// Rebuilt "Working directory layout" tree (None when the origin session
    /// didn't start with one).
    pub(crate) workspace_tree: Option<String>,
    /// Which tool triggered the spawn and its mode-specific data.
    pub(crate) kind: SpawnKind,
    /// Prompt to launch in the new session.
    pub(crate) prompt: String,
}

/// Handle a renew-tool request: create a new session tab and launch the
/// continuation prompt on it, using the same model and work mode as the
/// originating session. The workspace tree is rebuilt off the UI thread; the
/// spawn itself happens in [`super::conversation::continue_renew_spawn`] once the scan lands.
fn handle_renew(app: &mut App, number: usize, prompt: String) -> Task<Message> {
    let (model, work_mode, workspace, need_tree, selected_model, selected_preamble) = {
        let Some(pos) = app.conversation.tab_pos(number) else {
            return Task::none();
        };
        let tab = &app.conversation.session_tabs[pos];
        let Some(model) = tab_model_config(app, tab) else {
            return Task::none();
        };
        (
            model,
            tab.session.dialogs.last().and_then(|d| d.mode),
            tab.workspace_or(&app.prompt.workspace.1),
            session_started_with_tree(tab),
            tab.pane.selected_model.clone(),
            tab.pane.selected_preamble.clone(),
        )
    };
    tracing::info!(parent_tab = number, model = %model.model_id, "renew tool: spawning successor session");
    let ws = workspace.clone();
    Task::perform(
        async move {
            if need_tree {
                tokio::task::spawn_blocking(move || crabot::workspace::build_files_tree(&ws))
                    .await
                    .ok()
            } else {
                None
            }
        },
        move |workspace_tree| {
            Message::Conversation(ConversationEvent::RenewSpawnReady(Box::new(
                SuccessorSpawn {
                    number,
                    selected_model,
                    selected_preamble,
                    model,
                    workspace,
                    workspace_tree,
                    kind: SpawnKind::Renew { mode: work_mode },
                    prompt,
                },
            )))
        },
    )
}

/// Queue a task-tool request, then start whatever fits under the limit.
fn handle_task_request(app: &mut App, number: usize, request: TaskRequest) -> Task<Message> {
    let Some(pos) = app.conversation.tab_pos(number) else {
        // Parent closed mid-request — no stream is left to collect the report.
        tracing::warn!(
            parent_tab = number,
            call_id = %request.call_id,
            "task request dropped: parent tab is gone"
        );
        return Task::none();
    };
    app.conversation.task_queue.push_back(QueuedTask {
        parent: number,
        parent_label: app.conversation.session_tabs[pos].tab_title(),
        request,
    });
    process_task_queue(app)
}

/// Start queued sub-agent spawns while slots are free, oldest request first.
pub(super) fn process_task_queue(app: &mut App) -> Task<Message> {
    let limit = app.settings.task_max_concurrency.max(1);
    let mut spawns = Vec::new();
    while app.conversation.task_slots_used() < limit {
        let Some(queued) = app.conversation.task_queue.pop_front() else {
            break;
        };
        // An orphaned request has nowhere to go — fail its `task` call instead.
        if app
            .conversation
            .waiting_task_pos(queued.parent, &queued.request.call_id)
            .is_none()
        {
            tracing::warn!(
                parent_tab = queued.parent,
                call_id = %queued.request.call_id,
                "queued task dropped: parent no longer waits for it"
            );
            fail_task_spawn(
                app,
                queued.parent,
                &queued.request.call_id,
                TASK_DROPPED.into(),
            );
            continue;
        }
        spawns.push(start_task_spawn(app, queued.parent, queued.request));
    }
    Task::batch(spawns)
}

/// Resolve and prepare one sub-agent spawn, reserving its slot until
/// [`super::conversation::continue_task_spawn`] creates the tab.
fn start_task_spawn(app: &mut App, number: usize, request: TaskRequest) -> Task<Message> {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return Task::none();
    };
    let TaskRequest {
        call_id,
        title,
        prompt,
        mode,
        difficulty,
    } = request;
    // A missing or unknown tier (including legacy `medium`) falls back to `hard`.
    let tier = difficulty.unwrap_or(TaskTier::Hard);
    tracing::info!(
        parent_tab = number,
        call_id = %call_id,
        mode = mode.as_deref().unwrap_or("default"),
        difficulty = tier.name(),
        "task tool: spawning sub-agent"
    );
    // Resolve the parent tab's context (cheap — no filesystem access).
    let (parent_selected, parent_selected_preamble, parent_model, workspace, need_tree) = {
        let parent = &app.conversation.session_tabs[pos];
        (
            parent.pane.selected_model.clone(),
            parent.pane.selected_preamble.clone(),
            tab_model_config(app, parent),
            parent.workspace_or(&app.prompt.workspace.1),
            session_started_with_tree(parent),
        )
    };

    // Difficulty → configured subtask model (fallback: the parent's model).
    let configured = app.settings.task_models.get_config(tier);
    let (selected_model, model) = if configured.is_empty() {
        // Empty config means "inherit the parent session's model".
        match parent_model {
            Some(cfg) => (parent_selected, cfg),
            None => {
                fail_task_spawn(
                    app,
                    number,
                    &call_id,
                    "No model available for the subtask.".into(),
                );
                return Task::none();
            }
        }
    } else {
        let label = app
            .models
            .find_label(configured)
            .unwrap_or_else(|| parent_selected.clone());
        (label, configured.clone())
    };
    // Stale config would silently no-op `start_dialog` and strand the parent.
    if app.models.get_model_info(&model).is_none() {
        fail_task_spawn(
            app,
            number,
            &call_id,
            format!(
                "Subtask model is no longer resolvable: '{}' (provider '{}' / model '{}').",
                selected_model, model.provider_id, model.model_id
            ),
        );
        return Task::none();
    }

    // The sub-agent inherits the parent's workspace; the tree and mode
    // preamble are scanned off the UI thread.
    let ws = workspace.clone();
    app.conversation.reserve_task_slot();
    Task::perform(
        async move {
            let tree = if need_tree {
                tokio::task::spawn_blocking(move || crabot::workspace::build_files_tree(&ws))
                    .await
                    .ok()
            } else {
                None
            };
            // Load the mode preamble; record the mode name only when a preamble file exists.
            let (preamble, preamble_name) = tokio::task::spawn_blocking(move || {
                let name = mode.as_deref().map(str::to_ascii_lowercase);
                let content = task_mode_preamble(name.as_deref());
                let name_used = name.filter(|_| content.is_some());
                (content, name_used)
            })
            .await
            .ok()
            .unwrap_or((None, None));
            (tree, preamble, preamble_name)
        },
        move |(workspace_tree, preamble, preamble_name)| {
            Message::Conversation(ConversationEvent::TaskSpawnReady(Box::new(
                SuccessorSpawn {
                    number,
                    selected_model,
                    selected_preamble: preamble_name.unwrap_or(parent_selected_preamble),
                    model,
                    workspace,
                    workspace_tree,
                    kind: SpawnKind::Task {
                        call_id,
                        title,
                        preamble,
                    },
                    prompt,
                },
            )))
        },
    )
}

/// Load the mode-specific sub-agent preamble (`~/.crabot/preamble/{mode}.md`).
/// Only the modes from the task schema are recognized; anything else
/// (including path-traversal attempts) falls back to the default prompt.
fn task_mode_preamble(mode: Option<&str>) -> Option<String> {
    let mode = mode?.to_ascii_lowercase();
    if !TASK_MODES.contains(&mode.as_str()) {
        return None;
    }
    let path = crabot::setup::default_workspace_path()
        .join("preamble")
        .join(format!("{mode}.md"));
    std::fs::read_to_string(path)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// Last non-empty assistant text — the sub-agent's report to the parent.
fn final_assistant_text(session: &Session) -> Option<String> {
    session
        .messages()
        .rev()
        .filter(|message| message.role == ChatRole::Assistant)
        .find_map(|message| {
            let text = message.content.joined_texts().unwrap_or_default();
            (!text.trim().is_empty()).then_some(text)
        })
}

/// Pop the next pending ask from the queue and switch to that tab.
pub(super) fn process_pending_ask_queue(app: &mut App) -> Task<Message> {
    while let Some(number) = app.conversation.pending_ask_queue.pop_front() {
        // Skip closed tabs or asks already resolved (e.g. by timeout).
        if let Some(pos) = app.conversation.tab_pos(number)
            && app.conversation.session_tabs[pos]
                .session_state
                .ask_request
                .is_some()
        {
            if pos == app.conversation.viewing {
                // Already viewing — request is visible, nothing to do.
                break;
            }
            return switch_tab(app, number);
        }
    }
    Task::none()
}

/// Taskbar attention an event asks for (sub-agent outcomes go to the parent).
fn attention_for(event: &SessionEvent, sub_agent: bool) -> Option<Attention> {
    match event {
        SessionEvent::AskRequest(_) => Some(Attention::UntilFocused),
        SessionEvent::Done => (!sub_agent).then_some(Attention::Flash),
        SessionEvent::Error { .. } => (!sub_agent).then_some(Attention::UntilFocused),
        _ => None,
    }
}

/// Route a tagged stream event to the owning tab.
pub(super) fn session_event(app: &mut App, number: usize, event: SessionEvent) -> Task<Message> {
    // Renew/task requests are intercepted here — they spawn successor sessions.
    match &event {
        SessionEvent::RenewRequest(prompt) => return handle_renew(app, number, prompt.clone()),
        SessionEvent::TaskRequest(request) => {
            return handle_task_request(app, number, request.clone());
        }
        SessionEvent::SnapshotsCaptured(_) => {
            if let Some(pos) = app.conversation.tab_pos(number) {
                let workspace = app.conversation.session_tabs[pos].session.workspace.clone();
                super::snapshot::retain_workspace_lock(app, &workspace);
            }
        }
        _ => {}
    }

    let Some(pos) = app.conversation.tab_pos(number) else {
        // Tab was closed while the stream was still running — drop the event.
        return Task::none();
    };

    // A stopped sub-agent asks whether its parent gets a cancellation result.
    if matches!(event, SessionEvent::Stop) {
        // One confirmation at a time.
        if app.overlay.stop_subtask.is_some() {
            return Task::none();
        }
        if let Some(confirm) = stop_confirmation(app, number) {
            tracing::info!(
                subtask_tab = number,
                parent_tab = confirm.parent,
                "sub-agent stop requires parent report confirmation"
            );
            app.overlay.stop_subtask = Some(confirm);
            let tab = &mut app.conversation.session_tabs[pos];
            tab.suppress_cancel_report = true;
            tab.session_state.stop();
            return Task::none();
        }
    }

    let switch_task =
        if pos != app.conversation.viewing && matches!(event, SessionEvent::AskRequest(_)) {
            if app
                .conversation
                .viewing()
                .session_state
                .ask_request
                .is_some()
            {
                // Queue it — the user answers the current ask first.
                app.conversation.pending_ask_queue.push_back(number);
                Task::none()
            } else {
                // Auto-switch to a background tab that issues an ask.
                switch_tab(app, number)
            }
        } else {
            Task::none()
        };
    // `switch_tab` only changes `viewing`, never reorders tabs, so `pos` stays valid.
    let viewing = pos == app.conversation.viewing;

    // Compute cost and context window from the tab's session model BEFORE mutably borrowing the tab.
    let model_config = tab_model_config(app, &app.conversation.session_tabs[pos]);
    let cost = model_config
        .as_ref()
        .and_then(|cfg| app.models.get_model(cfg))
        .map(|m| m.cost.clone());
    let context_window = model_config.as_ref().map(|cfg| cfg.context_window);

    let finished = matches!(event, SessionEvent::Done);
    let is_cancelled = matches!(event, SessionEvent::Cancelled);
    let task_error = match &event {
        SessionEvent::Error { message, .. } => Some(message.clone()),
        _ => None,
    };
    let terminated = finished || is_cancelled || task_error.is_some();
    // Terminal events clear the hold; only a cancelled run is withheld.
    let cancel_report_held = terminated
        && std::mem::take(&mut app.conversation.session_tabs[pos].suppress_cancel_report)
        && is_cancelled;
    if cancel_report_held {
        tracing::info!(subtask_tab = number, "cancellation report withheld");
    }
    let sub_agent = app.conversation.session_tabs[pos].task_parent().is_some();
    let attention = attention_for(&event, sub_agent);
    // Remember whether this tab had an active ask so we can detect a clear.
    let had_ask = app.conversation.session_tabs[pos]
        .session_state
        .ask_request
        .is_some();

    let tab = &mut app.conversation.session_tabs[pos];
    let fill_ratio_threshold = app.settings.fill_ratio_threshold;
    let update_task = update(
        event,
        tab,
        cost,
        context_window,
        fill_ratio_threshold,
        viewing,
    );

    // If this tab's ask was just resolved (user answer, timeout, Done, …),
    // remove it from the queue and, when the viewing tab has no active ask,
    // process remaining pending asks.
    let ask_cleared = had_ask
        && app.conversation.session_tabs[pos]
            .session_state
            .ask_request
            .is_none();
    let mut queue_task = Task::none();
    if ask_cleared {
        app.conversation.pending_ask_queue.retain(|&n| n != number);
        if app
            .conversation
            .viewing()
            .session_state
            .ask_request
            .is_none()
        {
            queue_task = process_pending_ask_queue(app);
        }
    }

    // Auto-dispatch a prompt injected too late for the just-ended stream.
    let dispatch_task = if finished {
        dispatch_pending(app, pos)
    } else {
        Task::none()
    };

    // Cancelled/errored turns never relaunch, so resolve any ACP feed that
    // was registered after the stream-side terminal event already ran.
    // (`Done` turns relaunch via `dispatch_pending` and adopt the feed.)
    if is_cancelled || task_error.is_some() {
        crate::acp::end_session(
            &app.conversation.session_tabs[pos].session.id,
            is_cancelled,
            task_error.clone(),
        );
    }

    // Task sub-agent that just terminated — deliver its final report to the parent.
    if terminated
        && !cancel_report_held
        && let Some((parent, call_id)) = take_task_report(app, number)
    {
        let result = if let Some(err) = task_error {
            Err(format!("Subtask failed: {err}"))
        } else if is_cancelled {
            Err(USER_CANCELLED_TASK.into())
        } else {
            Ok(
                final_assistant_text(&app.conversation.session_tabs[pos].session).unwrap_or_else(
                    || "Subtask completed without a final text response.".to_string(),
                ),
            )
        };
        tracing::info!(
            subtask_tab = number,
            parent_tab = parent,
            ok = result.is_ok(),
            "sub-agent finished, delivering report to parent"
        );
        deliver_task_report(app, parent, &call_id, result);
    }

    // A terminal parent no longer waits; a finished child resolves the question.
    if terminated {
        app.overlay.stop_subtask.take_if(|confirm| {
            confirm.parent == number || (confirm.tab == number && !is_cancelled)
        });
    }

    // Free this run's slot: trim its own requests early, then start the next one.
    let task_queue_task = if terminated {
        app.conversation.task_queue.retain(|q| q.parent != number);
        process_task_queue(app)
    } else {
        Task::none()
    };

    // A pending ask or failed run outranks this event's one-shot flash.
    let needs_attention = app
        .conversation
        .session_tabs
        .iter()
        .any(SessionTab::needs_attention);
    let attention = match attention {
        Some(_) if needs_attention => Some(Attention::UntilFocused),
        other => other,
    };
    let attention_task = match attention {
        Some(attention) => attention::raise(
            app.main_window,
            app.layout.window_focused,
            attention,
            Owner::Session,
        ),
        None if had_ask && !needs_attention => attention::clear(app.main_window, Owner::Session),
        None => Task::none(),
    };

    switch_task
        .chain(update_task.discard())
        .chain(dispatch_task)
        .chain(queue_task)
        .chain(task_queue_task)
        .chain(attention_task)
}
