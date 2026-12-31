use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::app::attention::{self, Attention, Owner};
use crate::app::conversation::{dispatch_pending, switch_tab};
use crate::app::session_tab::{
    SourceBody, prune_last_turn_markdown_sources, prune_stale_markdown_sources,
};
use crate::app::task::{AppTask, ScrollTarget, UiCommand};
use crate::app::{
    App, ConversationEvent, Message, SessionEndStatus, SessionTab, SubtaskConfirm,
    SubtaskConfirmKind,
};
use crate::llm::DialogPhase;
use crate::model::{Cost, ModelConfig, TaskTier, TokenAmount};
use crate::tools::TASK_MODES;
use crabot::HashSetExt;
use crabot::chat::{
    TextContent, Turn, TurnBody, attachment_marker_items, image_marker_paths, replace_emoji,
};
use crabot::event::{ASK_TIMEOUT_SECS, AgentEvent, AskRequest, RetryInfo, RetrySignal};
use crabot::i18n::Lang;
use crabot::lock;
use crabot::session::{RENEW_HINT_PROMPT, Session, first_line_label};
use crabot::user::{UserPrompt, WorkMode};
use genai::chat::{ChatMessage, ChatRole};

/// Minimum context-window size (tokens) for which the auto-injected renew hint is eligible.
const MIN_CW_FOR_RENEW_HINT: u32 = 1_000_000;
/// Seconds added to the ask deadline each time the user clicks "Extend".
pub(crate) const ASK_EXTEND_SECS: u64 = 300;
/// Tool result for a task dropped because its parent stopped waiting.
pub(super) const TASK_DROPPED: &str =
    "Subtask was not started: the parent session no longer waits for it.";
/// Result returned to a parent when the user stops its sub-agent.
pub(crate) const USER_CANCELLED_TASK: &str = "User cancelled this task";
/// Minimum interval between live Markdown refreshes while chunks stream in.
const LIVE_MARKDOWN_INTERVAL: Duration = Duration::from_millis(100);

/// Throttles live Markdown refreshes while a reply streams in.
#[derive(Debug, Default)]
struct LiveMarkdown {
    /// Time of the last refresh; `None` refreshes immediately.
    last_refresh: Option<Instant>,
    /// Monotonic id of the most recently scheduled flush timer.
    next_flush_id: u64,
    /// Id of the trailing flush timer still awaiting delivery, if any.
    pending_flush: Option<u64>,
}

impl LiveMarkdown {
    /// Reset throttle timing and invalidate any scheduled flush timer.
    fn reset(&mut self) {
        self.pending_flush = None;
        self.last_refresh = None;
    }

    /// Whether a refresh is due at `now`.
    fn due(&self, now: Instant) -> bool {
        self.last_refresh
            .is_none_or(|last| now.saturating_duration_since(last) >= LIVE_MARKDOWN_INTERVAL)
    }

    /// Delay until the next refresh is due at `now`.
    fn flush_delay(&self, now: Instant) -> Duration {
        self.last_refresh.map_or(Duration::ZERO, |last| {
            LIVE_MARKDOWN_INTERVAL.saturating_sub(now.saturating_duration_since(last))
        })
    }

    /// Register a new trailing flush timer and return its id.
    fn schedule_flush(&mut self) -> u64 {
        self.next_flush_id += 1;
        self.pending_flush = Some(self.next_flush_id);
        self.next_flush_id
    }

    /// Consume the pending marker only when `flush_id` is still the active timer.
    fn take_pending(&mut self, flush_id: u64) -> bool {
        if self.pending_flush == Some(flush_id) {
            self.pending_flush = None;
            true
        } else {
            false
        }
    }
}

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
    /// Cooldown counter for renew hints — only inject every N ToolExecuting phases.
    pub(crate) renew_hint_cooldown: Cell<u32>,
    /// Auto-retry countdown shown while the phase is `Retrying`.
    retry: Option<RetryInfo>,
    /// Live Markdown refresh throttle for the streaming turn.
    live_md: LiveMarkdown,
    /// Flat indices of notice turns appended during the current run.
    notice_turns: Vec<usize>,
    /// One-shot scroll target for revealing response content, consumed when its tab is viewed.
    pending_content_reveal: Option<ScrollTarget>,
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
            renew_hint_cooldown: Cell::new(0),
            retry: None,
            live_md: LiveMarkdown::default(),
            notice_turns: Vec::new(),
            pending_content_reveal: None,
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
        self.live_md.reset();
        self.notice_turns.clear();
        self.pending_content_reveal = None;
        self.cancel_token = CancellationToken::new();
        (self.cancel_token.clone(), self.stream_gen)
    }

    /// Take a queued content reveal once its tab is viewed; an active ask suppresses it.
    pub(crate) fn take_content_reveal(&mut self) -> Option<ScrollTarget> {
        let target = self.pending_content_reveal.take()?;
        self.ask_request.is_none().then_some(target)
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

/// Session events handled by the app: agent-engine output plus UI-only signals.
// Boxed wrapper would allocate on every streamed chunk; events are short-lived.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub(crate) enum SessionEvent {
    /// Event emitted by the streaming agent loop.
    Agent(AgentEvent),
    /// Trailing live Markdown refresh after a throttled chunk.
    FlushMarkdown { stream_gen: u64, flush_id: u64 },
    /// Skip the remaining auto-retry countdown and retry immediately.
    RetryNow,
    /// UI stop request; sub-agent confirmations are intercepted in `session_event`.
    Stop,
}

/// Handle a streaming event for a specific tab.
pub(crate) fn update(
    event: SessionEvent,
    tab: &mut SessionTab,
    model_cost: Option<Cost>,
    context_window: Option<u32>,
    fill_ratio_threshold: f32,
    viewing: bool,
) -> AppTask {
    let tab_number = tab.number;
    let SessionTab {
        session_state,
        session,
        dialog_title,
        expanded_dialogs,
        expanded_turns,
        markdown_source_turns,
        end_status,
        snapshot_files,
        modified_files_error,
        ..
    } = tab;
    let state: &mut SessionState = session_state;

    let event = match event {
        SessionEvent::RetryNow => {
            // Leave Retrying immediately; remember the attempt so late ticks drop.
            if !state.stop_requested()
                && let Some(attempt) = state.retry.as_ref().map(|retry| retry.attempt)
            {
                state.dismissed_retry_attempt = Some(attempt);
                state.set_phase(DialogPhase::LlmLoading);
                state.retry_signal.trigger();
            }
            return AppTask::none();
        }
        SessionEvent::FlushMarkdown {
            stream_gen,
            flush_id,
        } => {
            if stream_gen != state.stream_gen || !state.live_md.take_pending(flush_id) {
                return AppTask::none();
            }
            if state.phase == DialogPhase::Idle {
                return AppTask::none();
            }
            refresh_last_turn_markdown(session, markdown_source_turns);
            state.live_md.last_refresh = Some(Instant::now());
            return AppTask::none();
        }
        SessionEvent::Stop => {
            // Sub-agent confirmations are intercepted in `session_event`.
            state.stop();
            return AppTask::none();
        }
        SessionEvent::Agent(event) => event,
    };

    match event {
        AgentEvent::RetryCountdown { stream_gen, info } => {
            state.accept_retry_countdown(stream_gen, info);
            return AppTask::none();
        }
        AgentEvent::ToolCalls(tcs) => {
            *modified_files_error = None;
            // Live `ask` turns stay in this dialog; reload splits them (`rebuild_dialogs`).
            session.push_turn(Turn::from_tool_results(vec![]));
            session.push_turn(Turn::from_tool_calls(tcs));
            return AppTask::none();
        }
        AgentEvent::SnapshotsCaptured(files) => {
            snapshot_files.extend(files);
        }
        AgentEvent::AskRequest(request) => {
            state.ask_request = Some(request);
            state.ask_input.clear();
            state.ask_custom_input = false;
            state.ask_seconds_left = ASK_TIMEOUT_SECS;
            if viewing {
                return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::RevealAsk)).chain(
                    AppTask::ui(UiCommand::focus(
                        crate::app::InputFocus::AskAnswer,
                        Some(tab_number),
                    )),
                );
            }
        }
        AgentEvent::AskCountdown(seconds_left) => {
            state.ask_seconds_left = seconds_left;
            return AppTask::none();
        }
        AgentEvent::Content(chunk) => {
            return append_live_chunk(state, session, markdown_source_turns, tab_number, |tc| {
                tc.content.push_str(&chunk);
            });
        }
        AgentEvent::Reasoning(chunk) => {
            return append_live_chunk(state, session, markdown_source_turns, tab_number, |tc| {
                tc.reasoning
                    .get_or_insert_with(String::new)
                    .push_str(&chunk);
            });
        }
        AgentEvent::ToolResult(tr) => {
            // Clear the ask UI when the ask tool completes (covers both
            // user-response and timeout paths).
            if tr.name == "ask" {
                state.ask_request = None;
            }
            session.track_tool_result(&tr);
            if let Some(dialog) = session.dialogs.last_mut() {
                dialog.push_tool_result(tr);
            }
            return AppTask::none();
        }
        AgentEvent::ToolOutput { call_id, chunk } => {
            let Some(dialog) = session.dialogs.last_mut() else {
                return AppTask::none();
            };
            // Drops stale chunks; creates the placeholder on the first chunk.
            let Some((idx, created)) = dialog.push_tool_output(call_id.as_deref(), &chunk) else {
                return AppTask::none();
            };
            // First chunk reveals the live output; later chunks must not
            // re-expand what the user collapsed.
            if created {
                expanded_turns.set((session.total_turns() - 2, idx), true);
            }
            return AppTask::none();
        }
        AgentEvent::UserPrompt(content) => {
            // Take the mode from the pending prompt before clearing it.
            let mode = state.pending_prompt.as_ref().and_then(|p| p.mode);
            // A user message always creates a new dialog.
            let title = Session::derive_title(&content);
            session.add_dialog(title.clone(), mode);
            *dialog_title = title;
            expanded_dialogs.insert(session.dialogs.len() - 1);
            session.push_turn(Turn::user(content));
            state.pending_prompt = None;
            return AppTask::none();
        }
        AgentEvent::Tools(tools) => {
            // Audit-only, deduped by the session.
            if session.record_tools(&tools) {
                let _ = session.save();
            }
            return AppTask::none();
        }
        AgentEvent::MessageReady(msg) => {
            if msg.role == ChatRole::System {
                // Audit only: never a UI turn; deduped on record.
                if let Some(text) = msg.content.joined_texts() {
                    session.record_system_prompt(&text);
                }
                return AppTask::none();
            }
            // Attachment markers become their own user-facing block. History
            // keeps the marker; file contents are materialized per request.
            if let Some(items) = attachment_marker_items(&msg) {
                let timestamp = session.push_message(msg);
                session.push_turn_at(Turn::attachment(items), timestamp);
                let _ = session.save();
                return AppTask::none();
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
        AgentEvent::TokenUsage(usage) => {
            // Final refresh once all chunks are collected (live refreshes are throttled).
            refresh_last_turn_markdown(session, markdown_source_turns);
            state.live_md.reset();
            // If no usage (provider didn't report it) — keep the previous value.
            let Some(u) = usage else {
                return AppTask::none();
            };
            let tokens = TokenAmount::from_genai(&u);
            if tokens.prompt == 0 && tokens.output == 0 {
                return AppTask::none();
            }
            session.accumulate_tokens(&tokens, model_cost);
        }
        AgentEvent::Notice(text) => {
            session.push_notice(text);
            state.notice_turns.push(session.total_turns() - 1);
            return AppTask::none();
        }
        AgentEvent::Done => {
            let target = answer_content_target(session, &state.notice_turns);
            session.stamp_response();
            end_stream(state, session, end_status, SessionEndStatus::Done);
            state.pending_content_reveal = Some(target);
            return AppTask::none();
        }
        AgentEvent::Error { message, status } => {
            state.last_error = Some(status);
            // Flush unrendered tail chunks before error/notice turns take last_turn.
            refresh_last_turn_markdown(session, markdown_source_turns);
            record_error_turn(session, &message);
            // Capture before clear_pending_with_notice appends its warning turn.
            let target = answer_content_target(session, &state.notice_turns);
            // Stamp after the error turn so the Tally's updated_at covers it.
            clear_pending_with_notice(state, session);
            prune_stale_markdown_sources(session, markdown_source_turns);
            session.stamp_response();
            end_stream(state, session, end_status, SessionEndStatus::Error);
            state.pending_content_reveal = Some(target);
            return AppTask::none();
        }
        AgentEvent::Cancelled => {
            // Flush before clear_pending_with_notice can push a notice turn.
            refresh_last_turn_markdown(session, markdown_source_turns);
            let target = answer_content_target(session, &state.notice_turns);
            clear_pending_with_notice(state, session);
            end_stream(state, session, end_status, SessionEndStatus::Cancelled);
            state.pending_content_reveal = Some(target);
            return AppTask::none();
        }
        AgentEvent::PhaseChange(phase) => {
            if phase == DialogPhase::LlmThinking {
                // A retry re-emits LlmThinking — replace the failed attempt's placeholder.
                replace_stale_placeholder(
                    session,
                    state.backfill_from,
                    expanded_turns,
                    markdown_source_turns,
                );
                session.push_turn(Turn::assistant(String::new(), None));
                state.live_md.reset();
            } else if phase == DialogPhase::ToolExecuting {
                session.stamp_response();
                // Suggest renew when full unless a prompt is pending or renew was already called.
                let cooldown = state.renew_hint_cooldown.get();
                if cooldown > 0 {
                    state.renew_hint_cooldown.set(cooldown - 1);
                } else if state.pending_prompt.is_none()
                    && session.tool_names().is_some_and(|n| n.contains("renew"))
                    && !session.tool_call_counts().contains_key("renew")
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
        AgentEvent::RenewRequest(_) | AgentEvent::TaskRequest(_) => {
            unreachable!("intercepted in session_event")
        }
    }
    AppTask::none()
}

/// Whether `turn` is an assistant text turn with non-whitespace content.
pub(crate) fn is_assistant_content_turn(turn: &Turn) -> bool {
    turn.role == ChatRole::Assistant
        && matches!(&turn.body, TurnBody::Text(tc) if !tc.content.trim().is_empty())
}

// ── private helpers ───────────────────────────────────────────────

/// Reveal target for the last non-notice turn when it is assistant content, else `End`.
fn answer_content_target(session: &Session, notice_turns: &[usize]) -> ScrollTarget {
    session
        .dialogs
        .iter()
        .flat_map(|dialog| dialog.turns.iter())
        .enumerate()
        .filter(|(flat_turn, _)| !notice_turns.contains(flat_turn))
        .last()
        .and_then(|(flat_turn, turn)| {
            is_assistant_content_turn(turn).then_some(ScrollTarget::RevealTurnContent(flat_turn))
        })
        .unwrap_or(ScrollTarget::End)
}

/// Wrap up a stream: clear the ask, set end status, persist.
fn end_stream(
    state: &mut SessionState,
    session: &mut Session,
    end_status: &mut Option<SessionEndStatus>,
    status: SessionEndStatus,
) {
    state.ask_request = None;
    state.dismissed_retry_attempt = None;
    // Drop any unconsumed retry skip and rotate the token so stream state does not outlive the run.
    state.retry_signal.take();
    state.cancel_token = CancellationToken::new();
    state.live_md.reset();
    *end_status = Some(status);
    state.set_phase(DialogPhase::Idle);
    let _ = session.save_with_tally();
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

/// Append a streamed chunk to the last text turn, refreshing its Markdown
/// cache when the throttle allows or deferring it to a trailing flush.
fn append_live_chunk(
    state: &mut SessionState,
    session: &mut Session,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
    tab_number: usize,
    append: impl FnOnce(&mut TextContent),
) -> AppTask {
    let now = Instant::now();
    let due = {
        let Some(TurnBody::Text(tc)) = session.last_turn_mut().map(|last| &mut last.body) else {
            return AppTask::none();
        };
        append(tc);
        state.live_md.due(now)
    };
    if due {
        state.live_md.last_refresh = Some(now);
        refresh_last_turn_markdown(session, markdown_source_turns);
        return AppTask::none();
    }
    if state.live_md.pending_flush.is_some() {
        return AppTask::none();
    }
    let flush_id = state.live_md.schedule_flush();
    let delay = state.live_md.flush_delay(now);
    schedule_markdown_flush(tab_number, state.stream_gen, flush_id, delay)
}

/// Schedule the trailing live Markdown refresh after a throttled chunk.
fn schedule_markdown_flush(
    tab_number: usize,
    stream_gen: u64,
    flush_id: u64,
    delay: Duration,
) -> AppTask {
    // Construct the timer inside the future: AppTask::perform polls it on the Tokio
    // runtime, whereas update() itself runs outside a Tokio context on the UI thread.
    AppTask::perform(async move { tokio::time::sleep(delay).await }, move |()| {
        Message::Conversation(ConversationEvent::SessionEvent(
            tab_number,
            SessionEvent::FlushMarkdown {
                stream_gen,
                flush_id,
            },
        ))
    })
}

/// Refresh the last text turn's Markdown cache and prune its stale source keys.
fn refresh_last_turn_markdown(
    session: &mut Session,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
) {
    if let Some(last) = session.last_turn_mut()
        && let TurnBody::Text(tc) = &mut last.body
    {
        tc.refresh_md_cache();
    }
    prune_last_turn_markdown_sources(session, markdown_source_turns);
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
        turn.body = TurnBody::Text(TextContent::new(msg, None));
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

/// The tab's effective model config: its last-sent snapshot, else its recorded model choice.
pub(crate) fn tab_model_config(app: &App, tab: &SessionTab) -> Option<ModelConfig> {
    tab.session.model.clone().or_else(|| {
        let options = tab.session.options.as_ref()?;
        options
            .model_choice(&app.models, &options.model)
            .resolve(&app.models)
    })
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

/// Queue a confirmation if `tab` still owes its waiting parent a report; returns whether queued.
fn queue_subtask_confirm(app: &mut App, tab: usize, kind: SubtaskConfirmKind) -> bool {
    let Some(tab_pos) = app.conversation.tab_pos(tab) else {
        return false;
    };
    let child = &app.conversation.session_tabs[tab_pos];
    let Some(parent) = child.task_parent() else {
        return false;
    };
    let Some(call_id) = child.task_call_id.as_deref() else {
        return false;
    };
    let Some(parent_pos) = app.conversation.waiting_task_pos(parent, call_id) else {
        return false;
    };
    let stream_gen = child.session_state.stream_gen;
    let tab_label = child.tab_title();
    let parent_label = app.conversation.session_tabs[parent_pos].tab_title();

    // One child owes at most one report.
    app.overlay
        .subtask_confirms
        .retain(|confirm| confirm.tab != tab);
    let id = app.overlay.next_confirm_id();
    tracing::info!(
        subtask_tab = tab,
        parent_tab = parent,
        is_error = matches!(kind, SubtaskConfirmKind::Error(_)),
        "sub-agent report requires parent confirmation"
    );
    app.overlay.subtask_confirms.push_back(SubtaskConfirm {
        id,
        tab,
        stream_gen,
        tab_label,
        parent,
        parent_label,
        kind,
    });
    true
}

/// Focus the subtask of the active confirmation and raise attention.
fn activate_subtask_confirm(app: &mut App) -> AppTask {
    let Some(number) = app
        .overlay
        .subtask_confirms
        .front()
        .map(|confirm| confirm.tab)
    else {
        return AppTask::none();
    };
    switch_tab(app, number).chain(attention::raise(
        app.layout.window_focused,
        Attention::UntilFocused,
        Owner::Session,
    ))
}

fn subtask_confirm_front_id(app: &App) -> Option<u64> {
    app.overlay
        .subtask_confirms
        .front()
        .map(|confirm| confirm.id)
}

/// Unpause queued spawns and activate a changed front, concurrently with `base_task`.
pub(super) fn subtask_confirm_followup(
    app: &mut App,
    base_task: AppTask,
    front_changed: bool,
) -> AppTask {
    let mut tasks = vec![base_task, process_task_queue(app)];
    if front_changed {
        tasks.push(activate_subtask_confirm(app));
    }
    AppTask::batch(tasks)
}

/// Apply a queue mutation, then run the shared follow-up tasks.
fn update_subtask_confirms(app: &mut App, update: impl FnOnce(&mut App)) -> AppTask {
    let front_before = subtask_confirm_front_id(app);
    update(app);
    let front_changed = subtask_confirm_front_id(app) != front_before;
    subtask_confirm_followup(app, AppTask::none(), front_changed)
}

/// Drop confirmations tied to `number` without touching owed reports; returns front change.
fn remove_involving_confirms(app: &mut App, number: usize) -> bool {
    let front_before = subtask_confirm_front_id(app);
    app.overlay
        .subtask_confirms
        .retain(|confirm| !confirm.involves(number));
    subtask_confirm_front_id(app) != front_before
}

/// Drop confirmations superseded by a new run on `number` without taking its owed report.
pub(super) fn discard_subtask_confirms(app: &mut App, number: usize) -> AppTask {
    remove_involving_confirms(app, number);
    process_task_queue(app)
}

/// Cancel owed report and drop confirms for `number`; caller runs `subtask_confirm_followup`.
pub(super) fn cancel_pending_task(app: &mut App, number: usize) -> bool {
    let front_changed = remove_involving_confirms(app, number);
    if let Some((parent, call_id)) = take_task_report(app, number) {
        deliver_task_report(app, parent, &call_id, Err(USER_CANCELLED_TASK.into()));
    }
    front_changed
}

/// Resolve one queued subtask confirmation, then run follow-ups if the queue changed.
pub(super) fn answer_subtask_confirm(app: &mut App, id: u64, report: bool) -> AppTask {
    let Some(index) = app
        .overlay
        .subtask_confirms
        .iter()
        .position(|confirm| confirm.id == id)
    else {
        return AppTask::none();
    };
    update_subtask_confirms(app, move |app| {
        let Some(confirm) = app.overlay.subtask_confirms.remove(index) else {
            return;
        };
        // Stale confirmations from before a resumed run must not consume its report slot.
        let current = app.conversation.tab_pos(confirm.tab).is_some_and(|pos| {
            app.conversation.session_tabs[pos].session_state.stream_gen == confirm.stream_gen
        });
        if report
            && current
            && let Some(call_id) = take_task_call(app, confirm.tab, confirm.parent)
        {
            let result = match &confirm.kind {
                SubtaskConfirmKind::Stop => Err(USER_CANCELLED_TASK.into()),
                SubtaskConfirmKind::Error(error) => Err(format!("Subtask failed: {error}")),
            };
            deliver_task_report(app, confirm.parent, &call_id, result);
        }
        if report {
            app.overlay
                .subtask_confirms
                .retain(|other| !other.involves(confirm.tab));
        }
    })
}

/// Take the child's pending task call id when it belongs to `parent`.
fn take_task_call(app: &mut App, child: usize, parent: usize) -> Option<String> {
    let pos = app.conversation.tab_pos(child)?;
    let tab = &mut app.conversation.session_tabs[pos];
    if tab.task_parent() != Some(parent) {
        return None;
    }
    tab.task_call_id.take()
}

/// Take a tab's pending `(parent, call_id)` task report.
fn take_task_report(app: &mut App, number: usize) -> Option<(usize, String)> {
    let pos = app.conversation.tab_pos(number)?;
    let tab = &mut app.conversation.session_tabs[pos];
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
fn handle_renew(app: &mut App, number: usize, prompt: String) -> AppTask {
    let (model, work_mode, workspace, need_tree, selected_model, selected_preamble) = {
        let Some(pos) = app.conversation.tab_pos(number) else {
            return AppTask::none();
        };
        let tab = &app.conversation.session_tabs[pos];
        let Some(model) = tab_model_config(app, tab) else {
            return AppTask::none();
        };
        let options = app.committed_options(pos);
        (
            model,
            tab.session.dialogs.last().and_then(|d| d.mode),
            options.workspace_or(&app.prompt.workspace.1),
            session_started_with_tree(tab),
            options.model.label,
            options.selected_preamble,
        )
    };
    tracing::info!(parent_tab = number, model = %model.model_id, "renew tool: spawning successor session");
    let ws = workspace.clone();
    AppTask::perform(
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
fn handle_task_request(app: &mut App, number: usize, request: TaskRequest) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(number) else {
        // Parent closed mid-request — no stream is left to collect the report.
        tracing::warn!(
            parent_tab = number,
            call_id = %request.call_id,
            "task request dropped: parent tab is gone"
        );
        return AppTask::none();
    };
    app.conversation.task_queue.push_back(QueuedTask {
        parent: number,
        parent_label: app.conversation.session_tabs[pos].tab_title(),
        request,
    });
    process_task_queue(app)
}

/// Spawn queued subtasks as slots allow; parents with undecided error reports stay parked.
pub(super) fn process_task_queue(app: &mut App) -> AppTask {
    let limit = app.settings.task_max_concurrency.max(1);
    let mut spawns = Vec::new();
    // Remove in place (no rotation) to preserve FIFO order of kept items.
    let mut index = 0;
    while index < app.conversation.task_queue.len() {
        let parent = app.conversation.task_queue[index].parent;
        let waiting = app
            .conversation
            .waiting_task_pos(parent, &app.conversation.task_queue[index].request.call_id)
            .is_some();
        let paused_for_error = app
            .overlay
            .subtask_confirms
            .iter()
            .any(|confirm| confirm.parent == parent && confirm.is_error());
        if waiting && (paused_for_error || app.conversation.task_slots_used() >= limit) {
            index += 1;
            continue;
        }
        let queued = app.conversation.task_queue.remove(index).unwrap();
        if waiting {
            spawns.push(start_task_spawn(app, parent, queued.request));
        } else {
            // Orphaned request has nowhere to go — fail its `task` call instead.
            tracing::warn!(
                parent_tab = parent,
                call_id = %queued.request.call_id,
                "queued task dropped: parent no longer waits for it"
            );
            fail_task_spawn(app, parent, &queued.request.call_id, TASK_DROPPED.into());
        }
    }
    AppTask::batch(spawns)
}

/// Resolve and prepare one sub-agent spawn, reserving its slot until
/// [`super::conversation::continue_task_spawn`] creates the tab.
fn start_task_spawn(app: &mut App, number: usize, request: TaskRequest) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return AppTask::none();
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
        let options = app.committed_options(pos);
        let workspace = options.workspace_or(&app.prompt.workspace.1);
        (
            options.model.label,
            options.selected_preamble,
            tab_model_config(app, parent),
            workspace,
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
                return AppTask::none();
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
        return AppTask::none();
    }

    // The sub-agent inherits the parent's workspace; the tree and mode
    // preamble are scanned off the UI thread.
    let ws = workspace.clone();
    app.conversation.reserve_task_slot();
    AppTask::perform(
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
pub(super) fn process_pending_ask_queue(app: &mut App) -> AppTask {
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
    AppTask::none()
}

/// Taskbar attention an event asks for (sub-agent outcomes go to the parent).
fn attention_for(event: &SessionEvent, sub_agent: bool) -> Option<Attention> {
    match event {
        SessionEvent::Agent(AgentEvent::AskRequest(_)) => Some(Attention::UntilFocused),
        SessionEvent::Agent(AgentEvent::Done) => (!sub_agent).then_some(Attention::Flash),
        SessionEvent::Agent(AgentEvent::Error { .. }) => {
            (!sub_agent).then_some(Attention::UntilFocused)
        }
        _ => None,
    }
}

/// Route a tagged stream event to the owning tab.
pub(super) fn session_event(app: &mut App, number: usize, event: SessionEvent) -> AppTask {
    // Renew/task requests are intercepted here — they spawn successor sessions.
    match &event {
        SessionEvent::Agent(AgentEvent::RenewRequest(prompt)) => {
            return handle_renew(app, number, prompt.clone());
        }
        SessionEvent::Agent(AgentEvent::TaskRequest(request)) => {
            return handle_task_request(app, number, request.clone());
        }
        SessionEvent::Agent(AgentEvent::SnapshotsCaptured(_)) => {
            if let Some(pos) = app.conversation.tab_pos(number) {
                let workspace = app.conversation.session_tabs[pos].session.workspace.clone();
                super::snapshot::retain_workspace_lock(app, &workspace);
            }
        }
        _ => {}
    }

    let Some(pos) = app.conversation.tab_pos(number) else {
        // Tab was closed while the stream was still running — drop the event.
        return AppTask::none();
    };

    // A stopped sub-agent asks whether its parent gets a cancellation result.
    if matches!(event, SessionEvent::Stop)
        && app.conversation.session_tabs[pos].running()
        && !app.conversation.session_tabs[pos]
            .session_state
            .stop_requested()
    {
        let front_before = subtask_confirm_front_id(app);
        if queue_subtask_confirm(app, number, SubtaskConfirmKind::Stop) {
            let tab = &mut app.conversation.session_tabs[pos];
            tab.suppress_cancel_report = true;
            tab.session_state.stop();
            let front_changed = subtask_confirm_front_id(app) != front_before;
            return subtask_confirm_followup(app, AppTask::none(), front_changed);
        }
    }

    let switch_task = if pos != app.conversation.viewing
        && matches!(event, SessionEvent::Agent(AgentEvent::AskRequest(_)))
    {
        if app
            .conversation
            .viewing()
            .session_state
            .ask_request
            .is_some()
        {
            // Queue it — the user answers the current ask first.
            app.conversation.pending_ask_queue.push_back(number);
            AppTask::none()
        } else {
            // Auto-switch to a background tab that issues an ask.
            switch_tab(app, number)
        }
    } else {
        AppTask::none()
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

    let finished = matches!(event, SessionEvent::Agent(AgentEvent::Done));
    let is_cancelled = matches!(event, SessionEvent::Agent(AgentEvent::Cancelled));
    let task_error = match &event {
        SessionEvent::Agent(AgentEvent::Error { message, .. }) => Some(message.clone()),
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
    let mut queue_task = AppTask::none();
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
        AppTask::none()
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

    // Settle this run's subtask confirmations and owed parent report on termination.
    let confirm_followup_task = if terminated {
        app.conversation.task_queue.retain(|q| q.parent != number);
        update_subtask_confirms(app, |app| {
            // Keep only a held Stop confirm; terminal runs drop child confirms.
            app.overlay.subtask_confirms.retain(|confirm| {
                let keep_stop =
                    cancel_report_held && matches!(confirm.kind, SubtaskConfirmKind::Stop);
                confirm.parent != number && (confirm.tab != number || keep_stop)
            });
            let error_held = task_error.as_deref().is_some_and(|message| {
                queue_subtask_confirm(app, number, SubtaskConfirmKind::Error(message.to_owned()))
            });
            if !cancel_report_held
                && !error_held
                && let Some((parent, call_id)) = take_task_report(app, number)
            {
                let result = if let Some(err) = task_error {
                    Err(format!("Subtask failed: {err}"))
                } else if is_cancelled {
                    Err(USER_CANCELLED_TASK.into())
                } else {
                    Ok(
                        final_assistant_text(&app.conversation.session_tabs[pos].session)
                            .unwrap_or_else(|| {
                                "Subtask completed without a final text response.".to_string()
                            }),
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
        })
    } else {
        AppTask::none()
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
        Some(attention) => attention::raise(app.layout.window_focused, attention, Owner::Session),
        None if had_ask && !needs_attention => attention::clear(Owner::Session),
        None => AppTask::none(),
    };

    // Keep follow-ups out of `dispatch_task`'s chain, which may run a whole stream.
    AppTask::batch([
        switch_task
            .chain(update_task)
            .chain(dispatch_task)
            .chain(queue_task),
        confirm_followup_task,
        attention_task,
    ])
}
