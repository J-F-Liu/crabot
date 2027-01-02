use genai::chat::{ChatMessage, ChatRole, ContentPart, MessageContent, Tool as GenaiTool};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hasher;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::{DateTime, Datelike, Local, TimeZone};

use crate::chat::{
    Dialog, ToolResult, Turn, TurnBody, attachment_marker_items, image_marker_paths,
    is_enveloped_error, strip_error_envelope,
};
use crate::model::{Currency, ModelChoice, ModelConfig, ModelList, TokenAmount, currency_symbol};
use crate::prompt::SystemPromptSpec;
use crate::search;
use crate::tools::ask::{ask_question, is_ask_failure};
use crate::tools::todo::TodoItem;
use crate::tools::{FileAccess, workspace_key};
use crate::user::{UserPrompt, WorkMode};

/// Prompt injected when the context is nearly full, suggesting `renew`.
pub const RENEW_HINT_PROMPT: &str = "Context fill ratio is near its limit, consider calling the renew tool to continue current task.";

/// Serde helpers for local wall-clock timestamps (`YYYY-MM-DD HH:MM:SS`).
mod local_datetime {
    use chrono::{DateTime, Local, NaiveDateTime};
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    const FORMAT: &str = "%Y-%m-%d %H:%M:%S";

    pub fn serialize<S>(time: &DateTime<Local>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.collect_str(&time.format(FORMAT))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<DateTime<Local>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        parse(&value).ok_or_else(|| D::Error::custom(format!("invalid timestamp: {value:?}")))
    }

    fn parse(value: &str) -> Option<DateTime<Local>> {
        let value = value.trim();
        // Older files stored an empty `updated_at` before the first response.
        if value.is_empty() {
            return Some(DateTime::default());
        }
        NaiveDateTime::parse_from_str(value, FORMAT)
            .ok()?
            .and_local_timezone(Local)
            .earliest()
    }
}

/// One timestamped message in the session history.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub message: ChatMessage,
    /// Local time when the message was recorded.
    #[serde(with = "local_datetime")]
    pub timestamp: DateTime<Local>,
}

/// Left-pane prompt options recorded with a session's last request.
/// Fields missing from older records read as their defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionOptions {
    /// Selected model-config label.
    pub model: String,
    /// Thinking level; `none` disables thinking, empty uses the model default.
    #[serde(default)]
    pub thinking_level: String,
    /// Strict tool-parameter schemas.
    #[serde(default)]
    pub strict_mode: bool,
    pub selected_preamble: String,
    pub preamble_enabled: bool,
    pub skills_enabled: bool,
    pub selected_skills: Vec<String>,
    pub workspace_enabled: bool,
    pub agents_md_enabled: bool,
    pub date_enabled: bool,
    pub files_enabled: bool,
    /// Work-mode name; empty falls back to the default mode.
    pub workmode: String,
    pub workmode_enabled: bool,
    pub enabled_tools: BTreeSet<String>,
}

impl SessionOptions {
    /// Build the recorded model choice, using `label` when the recorded label is stale.
    pub fn model_choice(&self, models: &ModelList, label: &str) -> ModelChoice {
        ModelChoice::new(models, label, self.thinking_level.clone(), self.strict_mode)
    }

    /// Model label, falling back to `recorded` config or a configured label when stale.
    pub fn model_label(&self, models: &ModelList, recorded: Option<&ModelConfig>) -> String {
        if models.models.contains_key(&self.model) {
            self.model.clone()
        } else if let Some(label) = recorded.and_then(|model| models.find_label(model)) {
            label
        } else {
            models.ensure_valid_label(&self.model)
        }
    }
}

/// One self-contained line in a `{id}.jsonl` session file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionRecord {
    /// Header — first line; session-list scan reads only this.
    Meta {
        id: String,
        parent: String,
        model: Option<ModelConfig>,
        title: String,
        workspace: PathBuf,
        /// Prompt options from the last dialog sent to the LLM; `None` before the first send.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<Box<SessionOptions>>,
        /// Client-provided system instructions (ACP `systemPrompt`), if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt: Option<SystemPromptSpec>,
        #[serde(default, with = "local_datetime")]
        created_at: DateTime<Local>,
    },
    /// One history message, appended incrementally.
    Message {
        message: ChatMessage,
        /// Local time when the message was recorded.
        #[serde(default, with = "local_datetime")]
        timestamp: DateTime<Local>,
    },
    /// UI-only notice turn (e.g. a truncated reply); never part of the history.
    Notice {
        at: usize,
        text: String,
        /// Local time when the notice was emitted.
        #[serde(default, with = "local_datetime")]
        timestamp: DateTime<Local>,
    },
    /// Cumulative usage snapshot — last record wins on load.
    Tally {
        tokens: TokenAmount,
        /// Latest response usage for the context estimate.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_usage: Option<TokenAmount>,
        cost: f64,
        currency: Currency,
        requests: u32,
        /// Last response time; the default epoch means no response yet.
        #[serde(default, with = "local_datetime")]
        updated_at: DateTime<Local>,
    },
    /// Workspace files a tool's own filesystem (bash) read or changed. UI-only.
    FileAccess {
        call_id: String,
        #[serde(flatten)]
        files: FileAccess,
    },
    /// Tool declarations sent to the LLM — appended when the set changes.
    Tools {
        tools: Vec<GenaiTool>,
        /// Local time when the declarations were recorded.
        #[serde(default, with = "local_datetime")]
        timestamp: DateTime<Local>,
    },
}

/// Latest `tools` record, deduped and re-appended on rewrite.
#[derive(Debug, Clone)]
struct ToolRecord {
    /// Digest of the serialized declarations, compared to detect changes.
    digest: u64,
    /// Declaration names, used to restore the left-pane tool selection.
    names: HashSet<String>,
    /// The complete record line, without the trailing newline.
    line: String,
    /// Whether `line` is already in the session file.
    written: bool,
    /// Bumped when a changed record replaces this one.
    revision: u64,
}

/// Sink hashing serialized declarations instead of buffering them.
struct DigestWriter(DefaultHasher);

impl DigestWriter {
    fn new() -> Self {
        Self(DefaultHasher::new())
    }
}

impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Hash serialized declarations without allocating their JSON text.
fn declaration_digest(tools: &[GenaiTool]) -> Result<u64, serde_json::Error> {
    let mut writer = DigestWriter::new();
    serde_json::to_writer(&mut writer, tools)?;
    Ok(writer.0.finish())
}

/// Names of a declaration list, in no particular order.
fn declaration_names(tools: &[GenaiTool]) -> HashSet<String> {
    tools
        .iter()
        .map(|tool| tool.name.as_str().to_string())
        .collect()
}

/// A UI-only notice turn, anchored to the history length when it appeared.
#[derive(Debug, Clone, Serialize)]
pub struct NoticeTurn {
    /// Number of history messages already recorded when the notice was emitted.
    pub at: usize,
    pub text: String,
    /// Local time when the notice was emitted.
    #[serde(with = "local_datetime")]
    pub timestamp: DateTime<Local>,
}

/// A conversation session, persisted to `.agent/sessions/` as `{id}.jsonl`.
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub id: String,
    /// Parent session id — set by `renew`/`task` spawns, empty for user tabs.
    pub parent: String,
    /// Title fixed at creation time; sessions are never renamed.
    pub title: String,
    pub model: Option<ModelConfig>,
    pub workspace: PathBuf,
    /// Left-pane options (last sent, or initial options before the first send).
    #[serde(skip)]
    pub options: Option<SessionOptions>,
    /// Client-provided system instructions (ACP `systemPrompt`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<SystemPromptSpec>,
    /// Timestamped messages in the order sent to and received from the LLM.
    history: Vec<HistoryEntry>,
    /// Notice turns (warnings) shown between messages but never sent to the LLM.
    pub notices: Vec<NoticeTurn>,
    /// Notice turns already written to the jsonl file.
    #[serde(skip)]
    pub persisted_notices: usize,
    /// Dialogs — each dialog groups one user prompt with its responses.
    #[serde(skip)]
    pub dialogs: Vec<Dialog>,
    /// History messages already written to the jsonl file.
    /// `#[serde(skip)]` — reset to 0 on fork/compact so the next save writes everything.
    #[serde(skip)]
    pub persisted: usize,
    /// Serialized snapshot of the last-written `Meta` record.
    #[serde(skip)]
    pub saved_meta: Option<String>,
    /// Latest tool declarations sent to the LLM; written when they change.
    #[serde(skip)]
    tool_record: Option<ToolRecord>,
    /// True until the identity is finalized (see [`Session::finalize_identity`]).
    #[serde(skip)]
    fresh: bool,
    /// Number of successful LLM requests in the session.
    pub requests: u32,
    /// Accumulated token usage across all turns.
    pub tokens: TokenAmount,
    /// Latest response usage; `None` until one is reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_usage: Option<TokenAmount>,
    /// Accumulated token cost.
    pub cost: f64,
    /// Currency for the accumulated cost (ISO 4217 code, e.g. "USD", "CNY").
    pub currency: Currency,
    /// Tool calls per tool name in `history` (rebuilt with dialogs).
    #[serde(skip)]
    tool_calls: BTreeMap<String, usize>,
    /// Files modified by `write` / `edit`, in first-touch order (rebuilt from history).
    #[serde(skip)]
    pub modified: TrackedFiles,
    /// Files the model read: `read` results plus files `bash` printed.
    #[serde(skip)]
    pub accessed: TrackedFiles,
    /// File reports from tools with their own filesystem (bash), by call id.
    #[serde(skip)]
    file_access: HashMap<String, FileAccess>,
    /// Current round id — bumped per user message, rebuilt from history on load.
    #[serde(skip)]
    round: u32,
    /// Session creation time.
    #[serde(with = "local_datetime")]
    pub created_at: DateTime<Local>,
    /// Last response time; the default means no response yet.
    #[serde(with = "local_datetime")]
    pub updated_at: DateTime<Local>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// Paths touched by tools, in first-touch order, with the last round each was
/// touched. Derived from history on load; never serialised directly.
#[derive(Debug, Clone, Default)]
pub struct TrackedFiles {
    pub files: Vec<String>,
    rounds: HashMap<String, u32>,
}

impl TrackedFiles {
    /// Record a completed tool call's files, keyed by [`workspace_key`].
    fn track_result(
        modified: &mut Self,
        accessed: &mut Self,
        round: u32,
        tr: &ToolResult,
        workspace: &Path,
    ) {
        // Argument paths (`write`/`read`) plus files tools reported themselves.
        let key = |path: &str| workspace_key(path, workspace);
        if let Some(path) = tr.get_modified_file() {
            modified.stamp(round, &key(path));
        }
        if let Some(path) = tr.get_read_file() {
            accessed.stamp(round, &key(path));
        }
        for path in &tr.files.modified {
            modified.stamp(round, &key(path));
        }
        for path in &tr.files.read {
            accessed.stamp(round, &key(path));
        }
    }

    fn stamp(&mut self, round: u32, path: &str) {
        if let Some(last) = self.rounds.get_mut(path) {
            *last = round;
            return;
        }
        let key = path.to_string();
        self.files.push(key.clone());
        self.rounds.insert(key, round);
    }

    /// True if `path` was touched in `round`.
    fn this_round(&self, round: u32, path: &str) -> bool {
        self.rounds.get(path).is_some_and(|r| *r == round)
    }
}

/// Reconstructed dialogs plus the history/notice records each one owns.
struct DialogBuild {
    dialogs: Vec<Dialog>,
    modified: TrackedFiles,
    accessed: TrackedFiles,
    round: u32,
    /// Ask dialogs and the last history index of their exchange.
    ask_exchanges: HashMap<usize, usize>,
    /// Owner dialog index per history message; `None` for system records.
    history_owners: Vec<Option<usize>>,
    /// Owner dialog index per notice.
    notice_owners: Vec<Option<usize>>,
}

/// Ask dialog waiting for a turn after its tool response.
struct PendingAsk {
    start: usize,
    title: String,
    mode: Option<WorkMode>,
    tool_turn: Turn,
}

/// Format a turn timestamp; legacy records without one stay hidden.
fn format_turn_time(timestamp: DateTime<Local>) -> String {
    if timestamp == DateTime::<Local>::default() {
        String::new()
    } else {
        timestamp.format("%H:%M:%S").to_string()
    }
}

/// Set a turn's `HH:MM:SS` display timestamp.
fn stamp_turn(mut turn: Turn, timestamp: DateTime<Local>) -> Turn {
    turn.timestamp = format_turn_time(timestamp);
    turn
}

/// Accumulate one message's assistant tool calls into a per-tool map.
fn accumulate_tool_calls(counts: &mut BTreeMap<String, usize>, message: &ChatMessage) {
    if message.role != ChatRole::Assistant {
        return;
    }
    for part in message.content.parts() {
        if let ContentPart::ToolCall(tc) = part {
            *counts.entry(tc.fn_name.clone()).or_insert(0) += 1;
        }
    }
}

/// Incremental dialog reconstruction that tracks which records each dialog owns.
struct DialogBuilder<'a> {
    history: &'a [HistoryEntry],
    notices: &'a [NoticeTurn],
    /// Tool file reports, keyed by call id.
    access: &'a HashMap<String, FileAccess>,
    /// Workspace root, used to key tracked file paths.
    workspace: &'a Path,
    dialogs: Vec<Dialog>,
    modified: TrackedFiles,
    accessed: TrackedFiles,
    round: u32,
    results: HashMap<String, (String, DateTime<Local>)>,
    ask_exchanges: HashMap<usize, usize>,
    history_owners: Vec<Option<usize>>,
    notice_owners: Vec<Option<usize>>,
    notice_index: usize,
    pending_ask: Option<PendingAsk>,
}

impl<'a> DialogBuilder<'a> {
    /// Rebuild dialogs from `history`, recording the records each one owns.
    fn build(
        history: &'a [HistoryEntry],
        notices: &'a [NoticeTurn],
        access: &'a HashMap<String, FileAccess>,
        workspace: &'a Path,
    ) -> DialogBuild {
        let mut results = HashMap::new();
        for entry in history {
            if entry.message.role != ChatRole::Tool {
                continue;
            }
            for tr in entry.message.content.tool_responses() {
                results.insert(tr.call_id.clone(), (tr.content.clone(), entry.timestamp));
            }
        }
        let mut builder = Self {
            history,
            notices,
            access,
            workspace,
            dialogs: Vec::new(),
            modified: TrackedFiles::default(),
            accessed: TrackedFiles::default(),
            round: 0,
            results,
            ask_exchanges: HashMap::new(),
            history_owners: vec![None; history.len()],
            notice_owners: vec![None; notices.len()],
            notice_index: 0,
            pending_ask: None,
        };
        for index in 0..history.len() {
            builder.push_notices(index);
            builder.process(index);
        }
        // Tail notices have no following message to anchor to.
        builder.push_notices(usize::MAX);
        builder.close_pending();
        builder.finish()
    }

    /// Stamp a turn with the recording time of `history[index]`.
    fn stamp(&self, turn: Turn, index: usize) -> Turn {
        stamp_turn(turn, self.history[index].timestamp)
    }

    /// Append `turn` to the last dialog, creating one when none exists.
    fn push(&mut self, turn: Turn) -> usize {
        match self.dialogs.last_mut() {
            Some(dialog) => {
                dialog.turns.push(turn);
                self.dialogs.len() - 1
            }
            None => {
                self.dialogs
                    .push(Dialog::new(String::new(), vec![turn], None));
                0
            }
        }
    }

    /// Emit notices anchored at or before `upto`, before the following message.
    fn push_notices(&mut self, upto: usize) {
        while self
            .notices
            .get(self.notice_index)
            .is_some_and(|notice| notice.at <= upto)
        {
            self.open_pending(upto);
            let notice = &self.notices[self.notice_index];
            let turn = stamp_turn(Turn::assistant(notice.text.clone(), None), notice.timestamp);
            let owner = self.push(turn);
            self.notice_owners[self.notice_index] = Some(owner);
            self.notice_index += 1;
        }
    }

    /// Open the pending ask dialog before a turn that follows its response.
    fn open_pending(&mut self, upto: usize) {
        let Some(ask) = self.pending_ask.take() else {
            return;
        };
        let index = self.dialogs.len();
        self.dialogs
            .push(Dialog::new(ask.title, vec![ask.tool_turn], ask.mode));
        let end = upto.min(self.history.len());
        let cutoff = (ask.start + 1..end)
            .rfind(|&i| self.history[i].message.role == ChatRole::Tool)
            .unwrap_or(ask.start);
        self.ask_exchanges.insert(index, cutoff);
        for i in ask.start..end {
            if self.history[i].message.role != ChatRole::System {
                self.history_owners[i] = Some(index);
            }
        }
    }

    /// Merge a pending ask into the previous dialog when no turn follows.
    fn close_pending(&mut self) {
        let Some(ask) = self.pending_ask.take() else {
            return;
        };
        let Some(index) = self.dialogs.len().checked_sub(1) else {
            return;
        };
        self.dialogs[index].turns.push(ask.tool_turn);
        self.history_owners[ask.start] = Some(index);
    }

    fn process(&mut self, index: usize) {
        match self.history[index].message.role {
            ChatRole::System => {}
            ChatRole::User => self.user(index),
            ChatRole::Assistant => self.assistant(index),
            ChatRole::Tool => self.history_owners[index] = self.dialogs.len().checked_sub(1),
        }
    }

    fn user(&mut self, index: usize) {
        let message = &self.history[index].message;
        if image_marker_paths(message).is_some() {
            // Image markers ride along in history but are not user turns.
            self.history_owners[index] = self.dialogs.len().checked_sub(1);
            return;
        }
        if let Some(items) = attachment_marker_items(message) {
            // Attachment markers become their own display block.
            self.open_pending(index);
            let owner = self.push(self.stamp(Turn::attachment(items), index));
            self.history_owners[index] = Some(owner);
            return;
        }
        let mode = mode_from_user_message(message);
        let text = message
            .content
            .parts()
            .last()
            .and_then(|part| part.as_text())
            .unwrap_or_default()
            .to_string();
        self.close_pending();
        let title = Session::derive_title(&text);
        self.dialogs.push(Dialog::new(
            title,
            vec![self.stamp(Turn::user(text), index)],
            mode,
        ));
        self.history_owners[index] = Some(self.dialogs.len() - 1);
        self.round += 1;
    }

    fn assistant(&mut self, index: usize) {
        let HistoryEntry { message, timestamp } = &self.history[index];
        let (text, reasoning) = (
            message.content.joined_texts().unwrap_or_default(),
            message
                .content
                .first_reasoning_content()
                .map(str::to_string),
        );
        let assistant_timestamp = *timestamp;
        let mut owner = None;
        if !text.is_empty() || reasoning.is_some() {
            self.open_pending(index);
            owner = Some(self.push(self.stamp(Turn::assistant(text, reasoning), index)));
        }

        let mut trs = Vec::new();
        for tc in self.history[index].message.content.tool_calls() {
            let (content, result_timestamp) = self
                .results
                .remove(&tc.call_id)
                .unwrap_or_else(|| (String::new(), assistant_timestamp));
            // Strip the "Error: " envelope to match live-stream display.
            let result = if is_enveloped_error(&content) {
                Err(strip_error_envelope(&content).to_string())
            } else {
                Ok(content)
            };
            let tr = ToolResult {
                name: tc.fn_name.clone(),
                call_id: Some(tc.call_id.clone()),
                args: tc.fn_arguments.clone(),
                result,
                files: self.access.get(&tc.call_id).cloned().unwrap_or_default(),
                timestamp: format_turn_time(result_timestamp),
                streaming: false,
            };
            TrackedFiles::track_result(
                &mut self.modified,
                &mut self.accessed,
                self.round,
                &tr,
                self.workspace,
            );
            trs.push(tr);
        }
        if !trs.is_empty() {
            if let Some(title) = trs
                .iter()
                .find_map(|tr| ask_dialog_title(&tr.name, &tr.args))
            {
                // A new ask starts its own dialog; text above may have opened one.
                self.close_pending();
                let mode = self.dialogs.last().and_then(|dialog| dialog.mode);
                self.pending_ask = Some(PendingAsk {
                    start: index,
                    title,
                    mode,
                    tool_turn: self.stamp(Turn::from_tool_results(trs), index),
                });
            } else {
                self.open_pending(index);
                owner = Some(self.push(self.stamp(Turn::from_tool_results(trs), index)));
            }
        }
        self.history_owners[index] = owner;
    }

    fn finish(self) -> DialogBuild {
        DialogBuild {
            dialogs: self.dialogs,
            modified: self.modified,
            accessed: self.accessed,
            round: self.round,
            ask_exchanges: self.ask_exchanges,
            history_owners: self.history_owners,
            notice_owners: self.notice_owners,
        }
    }
}

/// Global session-ID generator state — Unix seconds (UTC epoch).
static LAST_ID_TIME: Mutex<i64> = Mutex::new(0);

/// Generate a unique session ID and the timestamp it encodes.
fn generate_session_id(
    now: chrono::DateTime<chrono::Local>,
) -> (String, chrono::DateTime<chrono::Local>) {
    let mut last = LAST_ID_TIME.lock().unwrap();
    let candidate = now.timestamp();

    if candidate > *last {
        *last = candidate;
    } else {
        *last += 1;
    }

    let timestamp = chrono::Local
        .timestamp_opt(*last, 0)
        .single()
        .expect("timestamp must be in range");
    (
        timestamp.naive_local().format("%Y%m%d-%H%M%S").to_string(),
        timestamp,
    )
}

/// Add empty reasoning parts to assistant tool-calls missing them, so
/// deepseek-style APIs accept the history. Operates in place.
pub fn fix_history(history: &mut [ChatMessage]) {
    for message in history {
        if message.role == ChatRole::Assistant
            && message.content.contains_tool_call()
            && !message.content.contains_reasoning_content()
        {
            message
                .content
                .push(ContentPart::ReasoningContent(String::new()));
        }
    }
}

/// First non-blank line of `text`, truncated to `max` chars with an ellipsis.
pub fn first_line_label(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    crate::truncate_chars(line, max)
}

impl Session {
    /// Create an empty session with a provisional identity — see [`Self::finalize_identity`].
    pub fn new() -> Self {
        let (id, created_at) = generate_session_id(Local::now());
        Session {
            id,
            parent: String::new(),
            title: String::new(),
            model: None,
            workspace: PathBuf::new(),
            options: None,
            system_prompt: None,
            history: Vec::new(),
            notices: Vec::new(),
            persisted_notices: 0,
            dialogs: Vec::new(),
            persisted: 0,
            saved_meta: None,
            tool_record: None,
            fresh: true,
            requests: 0,
            tokens: TokenAmount::default(),
            last_usage: None,
            cost: 0.0,
            currency: Currency::new(),
            tool_calls: BTreeMap::new(),
            modified: TrackedFiles::default(),
            accessed: TrackedFiles::default(),
            file_access: HashMap::new(),
            round: 0,
            created_at,
            updated_at: DateTime::default(),
        }
    }

    /// Finalize `id`/`created_at` the first time the session is used, so they
    /// name the session rather than the tab it was opened with.
    pub fn finalize_identity(&mut self) {
        if !self.fresh {
            return;
        }
        self.assign_unused_identity();
    }

    /// Assign a new id/`created_at` from now and make the identity final.
    fn assign_identity(&mut self) {
        let (id, created_at) = generate_session_id(Local::now());
        self.id = id;
        self.created_at = created_at;
        self.fresh = false;
    }

    /// Assign identities until one names a free session file.
    fn assign_unused_identity(&mut self) {
        loop {
            self.assign_identity();
            if self.save_path().is_none_or(|path| !path.exists()) {
                break;
            }
        }
    }

    /// Append a message and return its recording timestamp.
    pub fn push_message(&mut self, message: ChatMessage) -> DateTime<Local> {
        let timestamp = Local::now();
        accumulate_tool_calls(&mut self.tool_calls, &message);
        self.history.push(HistoryEntry { message, timestamp });
        timestamp
    }

    /// Timestamped history in conversation order.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.history
    }

    /// Raw messages in conversation order.
    pub fn messages(&self) -> impl DoubleEndedIterator<Item = &ChatMessage> + '_ {
        self.history.iter().map(|entry| &entry.message)
    }

    /// Cached calls per tool name across history.
    pub fn tool_call_counts(&self) -> &BTreeMap<String, usize> {
        &self.tool_calls
    }

    /// Number of recorded messages.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Clone the messages for an LLM request.
    pub fn request_history(&self) -> Vec<ChatMessage> {
        self.messages().cloned().collect()
    }

    /// Clone with a fresh id/timestamps — the copy gets its own file and
    /// must rewrite everything on the next save.
    fn fresh_copy(&self) -> Self {
        let mut session = self.clone();
        session.assign_unused_identity();
        session.updated_at = DateTime::default();
        session.cost = 0.0;
        session.persisted = 0;
        if let Some(record) = &mut session.tool_record {
            record.written = false;
        }
        // Notice turns are dialog-only; the copy rebuilds dialogs from history.
        session.notices.clear();
        session.persisted_notices = 0;
        session.saved_meta = None;
        session
    }

    /// Fork: fresh copy with its own usage accounting and audit trail.
    pub fn fork(&self) -> Self {
        let mut session = self.fresh_copy();
        // Keep only cumulative prompt/output counts.
        session.tokens = TokenAmount {
            prompt: session.tokens.prompt,
            output: session.tokens.output,
            ..Default::default()
        };
        // Drop system-prompt audit records, then rebuild dialogs from history
        // so dialog-only turns (error/notice messages) don't carry over.
        session
            .history
            .retain(|entry| entry.message.role != ChatRole::System);
        session.rebuild_dialogs();
        // Persist the fork's usage too; failures are logged inside `save_with_tally`.
        if session.workspace.is_dir() {
            let _ = session.save_with_tally();
        }
        session
    }

    /// Keep user prompts, ask exchanges (answers and timeouts), and final replies.
    pub fn compact(&self) -> Self {
        let mut session = self.fresh_copy();
        let asks = ask_answers(&self.history);
        // Keep the last text-only assistant reply per dialog; flush it before
        // the next user prompt and at the end.
        let mut answer: Option<HistoryEntry> = None;
        // Work mode of the latest user prompt, carried into ask prompts.
        let mut mode: Option<WorkMode> = None;
        let mut compacted = Vec::with_capacity(self.dialogs.len() * 2);
        for entry in &self.history {
            let msg = &entry.message;
            match msg.role {
                ChatRole::User => {
                    // Image markers, attachment markers, and auto-injected hints are plumbing.
                    if image_marker_paths(msg).is_some()
                        || attachment_marker_items(msg).is_some()
                        || msg.content.parts().last().and_then(|p| p.as_text())
                            == Some(RENEW_HINT_PROMPT)
                    {
                        continue;
                    }
                    mode = mode_from_user_message(msg);
                    compacted.extend(answer.take());
                    compacted.push(entry.clone());
                }
                ChatRole::Assistant
                    if !msg.content.contains_tool_call()
                        && msg.content.joined_texts().is_some_and(|t| !t.is_empty()) =>
                {
                    answer = Some(entry.clone());
                }
                ChatRole::Assistant => {
                    // Preserve the text and reasoning that introduced an ask exchange.
                    if msg
                        .content
                        .tool_calls()
                        .iter()
                        .any(|tc| tc.fn_name == "ask" && asks.contains_key(tc.call_id.as_str()))
                        && let Some(preamble) = ask_preamble(msg)
                    {
                        compacted.extend(answer.take());
                        compacted.push(HistoryEntry {
                            message: preamble,
                            timestamp: entry.timestamp,
                        });
                    }
                }
                ChatRole::Tool => {
                    for tr in msg.content.tool_responses() {
                        let Some((question, response)) = asks.get(tr.call_id.as_str()) else {
                            continue;
                        };
                        compacted.extend(answer.take());
                        compacted.push(HistoryEntry {
                            message: ask_user_message(question, response, mode),
                            timestamp: entry.timestamp,
                        });
                    }
                }
                _ => {}
            }
        }
        compacted.extend(answer.take());
        session.history = compacted;
        session.rebuild_dialogs();
        // Fresh accumulators — compacted history has no measured usage.
        session.tokens = TokenAmount::default();
        session.last_usage = None;
        session.requests = 0;
        // Save the compacted session; failures are logged inside `save_with_tally`.
        if session.workspace.is_dir() {
            let _ = session.save_with_tally();
        }
        session
    }

    // ── Round tracking ───────────────────────────────────────────────

    /// Start a new round — called for every user message recorded in history.
    pub fn begin_round(&mut self) {
        self.round += 1;
    }

    /// Record files touched by a completed tool call.
    pub fn track_tool_result(&mut self, tr: &ToolResult) {
        TrackedFiles::track_result(
            &mut self.modified,
            &mut self.accessed,
            self.round,
            tr,
            &self.workspace,
        );
        if let Some(call_id) = &tr.call_id
            && !tr.files.is_empty()
        {
            self.file_access.insert(call_id.clone(), tr.files.clone());
        }
    }

    /// Drop file reports whose tool call is no longer in history.
    fn prune_file_access(&mut self) {
        if self.file_access.is_empty() {
            return;
        }
        let calls: HashSet<&str> = self
            .history
            .iter()
            .flat_map(|entry| entry.message.content.tool_responses())
            .map(|tr| tr.call_id.as_str())
            .collect();
        self.file_access
            .retain(|call_id, _| calls.contains(call_id.as_str()));
    }

    /// True if `path` was modified in the current round.
    pub fn modified_this_round(&self, path: &str) -> bool {
        self.modified.this_round(self.round, path)
    }

    /// True if `path` was read in the current round.
    pub fn accessed_this_round(&self, path: &str) -> bool {
        self.accessed.this_round(self.round, path)
    }

    // ── Dialog / turn helpers ────────────────────────────────────────

    /// Add a new empty dialog with the given title and optional work mode;
    /// the title becomes the session title when the session has none yet.
    pub fn add_dialog(&mut self, title: String, mode: Option<WorkMode>) {
        if self.title.is_empty() {
            self.title = title.clone();
        }
        self.dialogs.push(Dialog::new(title, Vec::new(), mode));
    }

    /// Push a turn.  A `User` turn starts a new dialog; all other roles
    /// append to the last dialog (creating one if none exists yet).
    pub fn push_turn(&mut self, turn: Turn) {
        self.push_turn_at(turn, Local::now());
    }

    /// Push a turn with an explicit display timestamp.
    pub fn push_turn_at(&mut self, turn: Turn, timestamp: DateTime<Local>) {
        let turn = stamp_turn(turn, timestamp);
        if let Some(last) = self.dialogs.last_mut() {
            last.turns.push(turn);
        } else {
            self.dialogs
                .push(Dialog::new(String::new(), vec![turn], None));
        }
    }

    /// Append a notice turn (warning shown between messages) and persist it as
    /// its own record so it survives a reload; it never enters `history`.
    pub fn push_notice(&mut self, text: String) {
        let timestamp = Local::now();
        self.notices.push(NoticeTurn {
            at: self.history.len(),
            text: text.clone(),
            timestamp,
        });
        self.push_turn_at(Turn::assistant(text, None), timestamp);
        let _ = self.save();
    }

    /// Reference to the last turn across all dialogs.
    pub fn last_turn(&self) -> Option<&Turn> {
        self.dialogs.last().and_then(|d| d.turns.last())
    }

    /// Whether the last turn still has a pending call to `name`.
    pub fn has_pending_call(&self, name: &str) -> bool {
        matches!(
            self.last_turn().map(|turn| &turn.body),
            Some(TurnBody::Temp(calls)) if calls.iter().any(|call| call.name == name)
        )
    }

    /// Whether the last turn still has a pending call with the given id.
    pub fn has_pending_call_id(&self, call_id: &str) -> bool {
        matches!(
            self.last_turn().map(|turn| &turn.body),
            Some(TurnBody::Temp(calls))
                if calls.iter().any(|call| call.call_id.as_deref() == Some(call_id))
        )
    }

    /// Mutable reference to the last turn across all dialogs.
    pub fn last_turn_mut(&mut self) -> Option<&mut Turn> {
        self.dialogs.last_mut().and_then(|d| d.turns.last_mut())
    }

    /// Remove and return the last turn, dropping any dialog it empties.
    pub fn pop_last_turn(&mut self) -> Option<Turn> {
        while let Some(dialog) = self.dialogs.last_mut() {
            if let Some(turn) = dialog.turns.pop() {
                return Some(turn);
            }
            self.dialogs.pop();
        }
        None
    }

    /// Total number of turns across all dialogs.
    pub fn total_turns(&self) -> usize {
        self.dialogs.iter().map(|d| d.turns.len()).sum()
    }

    /// Iterate mutably over turns, skipping the first `skip` turns.
    pub fn turns_from_mut(&mut self, skip: usize) -> impl Iterator<Item = &mut Turn> {
        self.dialogs
            .iter_mut()
            .flat_map(|d| d.turns.iter_mut())
            .skip(skip)
    }

    /// Accumulate token usage and recalculate cost from the model's pricing.
    pub fn accumulate_tokens(&mut self, tokens: &TokenAmount, cost: Option<crate::model::Cost>) {
        self.requests += 1;
        self.last_usage = Some(*tokens);
        self.tokens.accumulate(tokens);
        if let Some(c) = cost {
            self.cost += c.calculate(tokens);
            if self.currency != c.currency {
                self.currency = c.currency;
            }
        }
    }

    /// Latest response usage; old files fall back to the last prompt only.
    pub fn latest_usage(&self) -> Option<TokenAmount> {
        self.last_usage.or_else(|| {
            (self.tokens.prompt > 0).then_some(TokenAmount {
                prompt: self.tokens.prompt,
                ..Default::default()
            })
        })
    }

    /// Time of the last response ("%H:%M:%S"), or `None` before the first.
    pub fn updated_at_time(&self) -> Option<String> {
        (self.updated_at != DateTime::<Local>::default()).then(|| format_turn_time(self.updated_at))
    }

    /// Record the time of the last received assistant response.
    pub fn stamp_response(&mut self) {
        self.updated_at = Local::now();
    }

    /// Session creation time formatted for display.
    pub fn created_at_text(&self) -> String {
        self.created_at.format("%Y-%m-%d %H:%M:%S").to_string()
    }

    /// Format session cost as a string with the currency symbol prefix.
    /// Small amounts get 4 decimal places, larger amounts get 2 decimal places.
    pub fn formatted_cost(&self) -> String {
        let sym = currency_symbol(&self.currency);
        if self.cost > 0.0 && self.cost < 0.01 {
            format!("{sym}{:.4}", self.cost)
        } else {
            format!("{sym}{:.2}", self.cost)
        }
    }

    /// Derive a short title from text content: the first non-blank line,
    /// truncated to 144 characters.
    pub fn derive_title(text: &str) -> String {
        first_line_label(text, 144)
    }

    /// Whether the session has any dialogs.
    pub fn is_empty(&self) -> bool {
        self.dialogs.is_empty()
    }

    /// First user message, skipping system-prompt audit records.
    pub fn first_user_message(&self) -> Option<&ChatMessage> {
        self.messages()
            .find(|message| message.role == ChatRole::User)
    }

    /// Whether the conversation contains an assistant reply.
    pub fn has_reply(&self) -> bool {
        self.messages()
            .any(|message| message.role == ChatRole::Assistant)
    }

    /// Case-insensitive literal search across dialog headers and turn
    /// headers/content. `flat_idx` matches `center_pane` numbering;
    /// dialog-header hits land on the dialog's first turn so navigation can
    /// scroll to them.
    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        let Some(pattern) = search::matcher(query) else {
            return Vec::new();
        };
        let matches = |s: &str| pattern.is_match(s);
        let mut results = Vec::new();
        let mut flat_idx: usize = 0;
        for (di, dialog) in self.dialogs.iter().enumerate() {
            let dialog_start = flat_idx;
            // Dialog header: displayed title + work-mode badge.
            let header_hit = matches(&dialog.display_title(di))
                || dialog.mode.as_ref().is_some_and(|m| matches(&m.name));
            let mut dialog_hits = Vec::new();
            for turn in &dialog.turns {
                // Plain role labels ("User"/"Assistant") are uniform across
                // turn kinds, hence not searchable; tool badges embed the tool
                // name ("Tool - read") and are searchable. Timestamps, tool
                // names/args and message content are searchable too.
                let hit = match &turn.body {
                    TurnBody::Text(tc) => {
                        matches(&turn.timestamp)
                            || matches(&tc.content)
                            || tc.reasoning.as_deref().is_some_and(matches)
                    }
                    TurnBody::Tool(trs) => trs.iter().any(|tr| {
                        matches(&format!("Tool - {}", tr.name))
                            || matches(&tr.timestamp)
                            || matches(&tr.args.to_string())
                            || match &tr.result {
                                Ok(s) => matches(s),
                                Err(e) => matches(e),
                            }
                    }),
                    TurnBody::Temp(calls) => {
                        matches(&turn.timestamp)
                            || calls.iter().any(|c| {
                                matches(&format!("Tool - {}", c.name))
                                    || matches(&c.args.to_string())
                            })
                    }
                    TurnBody::Attachment(items) => {
                        matches(&turn.timestamp)
                            || items
                                .iter()
                                .any(|item| matches(item.display_name()) || matches(&item.path))
                    }
                };
                if hit {
                    dialog_hits.push(SearchHit {
                        flat_idx,
                        kind: SearchHitKind::Turn,
                    });
                }
                flat_idx += 1;
            }
            // Header hits jump to the dialog's first turn; skip when that turn
            // is itself a hit so Next/Prev never lands on the same spot twice.
            let first_turn_hit = dialog_hits
                .first()
                .is_some_and(|h| h.flat_idx == dialog_start);
            if header_hit && !dialog.turns.is_empty() && !first_turn_hit {
                results.push(SearchHit {
                    flat_idx: dialog_start,
                    kind: SearchHitKind::DialogHeader,
                });
            }
            results.extend(dialog_hits);
        }
        results
    }

    /// Rebuild `dialogs` and other history-derived state, pruning stale reports.
    pub fn rebuild_dialogs(&mut self) {
        self.prune_file_access();
        let built = self.dialog_build();
        let mut tool_calls = BTreeMap::new();
        for entry in &self.history {
            accumulate_tool_calls(&mut tool_calls, &entry.message);
        }
        self.tool_calls = tool_calls;
        self.modified = built.modified;
        self.accessed = built.accessed;
        self.round = built.round;
        self.dialogs = built.dialogs;
    }

    /// Rebuild dialogs from the current records.
    fn dialog_build(&self) -> DialogBuild {
        DialogBuilder::build(
            &self.history,
            &self.notices,
            &self.file_access,
            &self.workspace,
        )
    }

    /// Delete a dialog and its turns; ask dialogs keep the ask call/response.
    pub fn delete_dialog(&mut self, index: usize) -> bool {
        if index >= self.dialogs.len() {
            return false;
        }
        let built = self.dialog_build();
        let owns_history = built.history_owners.contains(&Some(index));
        if !owns_history && !built.notice_owners.contains(&Some(index)) {
            // UI-only dialog (e.g. a launch that failed before recording history).
            self.dialogs.remove(index);
            return true;
        }

        // An ask dialog keeps its exchange and drops only later owned records.
        let cutoff = built.ask_exchanges.get(&index).copied();
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.history.len());
        for (history_index, (entry, owner)) in std::mem::take(&mut self.history)
            .into_iter()
            .zip(built.history_owners)
            .enumerate()
        {
            if owner == Some(index) && cutoff.is_none_or(|cutoff| history_index > cutoff) {
                removed.push(history_index);
            } else {
                kept.push(entry);
            }
        }
        self.history = kept;
        self.notices = std::mem::take(&mut self.notices)
            .into_iter()
            .zip(built.notice_owners)
            .filter_map(|(mut notice, owner)| {
                if owner == Some(index) {
                    return None;
                }
                // Shift the anchor past the records removed before it.
                notice.at = notice
                    .at
                    .saturating_sub(removed.partition_point(|&index| index < notice.at));
                Some(notice)
            })
            .collect();

        self.rebuild_dialogs();
        if self.save_path().is_some() {
            let _ = self.rewrite();
        }
        true
    }

    /// Whether the dialog is an ask exchange.
    pub fn dialog_is_ask(&self, index: usize) -> bool {
        self.dialog_build().ask_exchanges.contains_key(&index)
    }

    /// Return the items of the last successful `todo` tool call.
    pub fn last_todo_items(&self) -> Vec<TodoItem> {
        // Reverse pass: collect successful todo call-ids from Tool messages,
        // then match against the preceding Assistant's todo tool call.
        static SUCCESS_RE: OnceLock<Regex> = OnceLock::new();
        let success_re = SUCCESS_RE.get_or_init(|| Regex::new(r"^Updated \d+ todo").unwrap());
        let mut successful: HashSet<&str> = HashSet::new();
        for entry in self.history.iter().rev() {
            let msg = &entry.message;
            match msg.role {
                ChatRole::Tool => {
                    for tr in msg.content.tool_responses() {
                        if success_re.is_match(&tr.content) {
                            successful.insert(tr.call_id.as_str());
                        }
                    }
                }
                ChatRole::Assistant => {
                    for tc in msg.content.tool_calls().iter().rev() {
                        if tc.fn_name == "todo" && successful.contains(tc.call_id.as_str()) {
                            return tc
                                .fn_arguments
                                .get("items")
                                .and_then(|v| {
                                    serde_json::from_value::<Vec<TodoItem>>(v.clone()).ok()
                                })
                                .unwrap_or_default();
                        }
                    }
                }
                _ => {}
            }
        }
        Vec::new()
    }

    // ── Persistence ─────────────────────────────────────────────────

    /// Compute the save path for this session.
    /// Sessions are stored under `.agent/sessions/{YYYY-MM}/{id}.jsonl`.
    pub fn save_path(&self) -> Option<PathBuf> {
        if !self.workspace.is_dir() {
            return None;
        }
        let base = sessions_dir(&self.workspace);
        let year_month = year_month_from_id(&self.id);
        Some(base.join(&year_month).join(format!("{}.jsonl", self.id)))
    }

    /// Delete this session's JSONL file; a missing file or unavailable workspace is a no-op.
    pub fn delete_file(&self) -> Result<(), String> {
        let Some(path) = self.save_path() else {
            return Ok(());
        };
        match std::fs::remove_file(&path) {
            Ok(()) => {
                tracing::debug!(session = %self.id, path = %path.display(), "session file deleted");
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "Failed to delete session file {}: {error}",
                path.display()
            )),
        }
    }

    /// Append new `Message` lines; re-append `Meta` whenever it changed (last one wins on load).
    /// No `Tally` — use [`Session::save_with_tally`] on terminal stream events.
    pub fn save(&mut self) -> Result<(), String> {
        // All callers discard the result, so failures are logged here once.
        self.persist(false, false).inspect_err(|e| {
            tracing::warn!(session = %self.id, "failed to save session: {e}");
        })
    }

    /// Like [`Session::save`], plus a [`SessionRecord::Tally`] line so counters
    /// persist on terminal stream events even without new history.
    pub fn save_with_tally(&mut self) -> Result<(), String> {
        self.persist(false, true).inspect_err(|e| {
            tracing::warn!(session = %self.id, "failed to save session: {e}");
        })
    }

    /// Rewrite the whole session file; normal saves only append new records.
    fn rewrite(&mut self) -> Result<(), String> {
        self.persist(true, true).inspect_err(|e| {
            tracing::warn!(session = %self.id, "failed to rewrite session: {e}");
        })
    }

    /// Append new records, or rewrite the whole file when `rewrite` is set.
    fn persist(&mut self, rewrite: bool, with_tally: bool) -> Result<(), String> {
        let path = self.prepared_save_path()?;
        let is_new = !path.exists();
        let start = if rewrite || is_new {
            0
        } else {
            self.persisted.min(self.history.len())
        };
        let new_messages = self.history.len() - start;

        let meta_json = self.meta_json()?;
        let write_meta = rewrite || is_new || self.saved_meta.as_deref() != Some(&meta_json);
        let notices_from = if rewrite {
            0
        } else {
            self.persisted_notices.min(self.notices.len())
        };
        let tools_line = self
            .tool_record
            .as_ref()
            .filter(|record| rewrite || is_new || !record.written)
            .map(|record| record.line.as_str());
        let write_tools = tools_line.is_some();
        let buf = self.serialize_records(
            start,
            notices_from,
            write_meta.then_some(meta_json.as_str()),
            tools_line,
            with_tally,
        )?;

        let mut file = if rewrite {
            std::fs::File::create(&path)
        } else {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        }
        .map_err(|e| format!("Failed to open session file: {e}"))?;
        file.write_all(buf.as_bytes())
            .map_err(|e| format!("Failed to write session: {e}"))?;

        self.persisted = self.history.len();
        self.persisted_notices = self.notices.len();
        self.saved_meta = Some(meta_json);
        if write_tools && let Some(record) = &mut self.tool_record {
            record.written = true;
        }

        tracing::debug!(
            session = %self.id,
            path = %path.display(),
            new_messages,
            rewritten = rewrite,
            "session persisted"
        );
        Ok(())
    }

    /// Session file path, creating its parent directory when needed.
    fn prepared_save_path(&self) -> Result<PathBuf, String> {
        let path = self.save_path().ok_or("No workspace set")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create session dir: {e}"))?;
        }
        Ok(path)
    }

    fn meta_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.meta_record())
            .map_err(|e| format!("Failed to serialize meta: {e}"))
    }

    /// Serialize the optional Meta line plus records from the given offsets.
    fn serialize_records(
        &self,
        messages_from: usize,
        notices_from: usize,
        meta: Option<&str>,
        tools: Option<&str>,
        with_tally: bool,
    ) -> Result<String, String> {
        let mut buf = String::new();
        if let Some(meta) = meta {
            buf.push_str(meta);
            buf.push('\n');
        }
        if let Some(tools) = tools {
            buf.push_str(tools);
            buf.push('\n');
        }
        Self::push_messages(&mut buf, &self.history, messages_from, &self.file_access)?;
        Self::push_notices(&mut buf, &self.notices, notices_from)?;
        if with_tally {
            self.push_tally(&mut buf)?;
        }
        Ok(buf)
    }

    /// Load a JSONL session from disk.
    ///
    /// The workspace is re-resolved from the file path so sessions survive the
    /// project being moved; the stale `saved_meta` rewrites the next save's Meta.
    pub fn load(path: &Path) -> Result<Self, String> {
        tracing::debug!(path = %path.display(), "loading session");
        if !is_jsonl(path) {
            return Err(format!("Not a session JSONL file: {}", path.display()));
        }
        let mut session = Self::load_jsonl(path)?;
        if let Some(workspace) = workspace_from_path(path) {
            session.workspace = workspace;
        }
        Ok(session)
    }

    /// Load from a jsonl file — merge all records line-by-line.
    fn load_jsonl(path: &Path) -> Result<Self, String> {
        let file =
            std::fs::File::open(path).map_err(|e| format!("Failed to open session file: {e}"))?;
        let reader = BufReader::new(file);

        let mut session = Session::new();
        let mut saw_meta = false;

        for (line_no, line) in reader.lines().enumerate() {
            let line = line
                .map_err(|e| format!("Failed to read session file at line {}: {e}", line_no + 1))?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<SessionRecord>(&line) {
                Ok(SessionRecord::Meta {
                    id,
                    parent,
                    title,
                    model,
                    workspace,
                    created_at,
                    options,
                    system_prompt,
                }) => {
                    saw_meta = true;
                    session.id = id;
                    session.parent = parent;
                    session.title = title;
                    session.model = model;
                    session.workspace = workspace;
                    session.created_at = created_at;
                    session.options = options.map(|options| *options);
                    session.system_prompt = system_prompt;
                }
                Ok(SessionRecord::Message { message, timestamp }) => {
                    session.history.push(HistoryEntry { message, timestamp });
                }
                Ok(SessionRecord::Notice {
                    at,
                    text,
                    timestamp,
                }) => {
                    session.notices.push(NoticeTurn {
                        at,
                        text,
                        timestamp,
                    });
                }
                Ok(SessionRecord::Tally {
                    requests,
                    tokens,
                    last_usage,
                    cost,
                    currency,
                    updated_at,
                }) => {
                    session.requests = requests;
                    session.tokens = tokens;
                    session.last_usage = last_usage;
                    session.cost = cost;
                    session.currency = currency;
                    session.updated_at = updated_at;
                }
                Ok(SessionRecord::FileAccess { call_id, files }) => {
                    session.file_access.insert(call_id, files);
                }
                Ok(SessionRecord::Tools { tools, .. }) => match declaration_digest(&tools) {
                    Ok(digest) => {
                        session.tool_record = Some(ToolRecord {
                            digest,
                            names: declaration_names(&tools),
                            line: line.clone(),
                            written: true,
                            revision: 1,
                        });
                    }
                    Err(e) => tracing::warn!(
                        "Skipping tools record on line {} in {}: {e}",
                        line_no + 1,
                        path.display()
                    ),
                },
                Err(e) => tracing::warn!(
                    "Skipping unparseable line {} in {}: {e}",
                    line_no + 1,
                    path.display()
                ),
            }
        }

        // Fall back to the file stem when the Meta header is missing/corrupt.
        if !saw_meta {
            session.id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
        }

        session.persisted = session.history.len();
        session.persisted_notices = session.notices.len();
        session.saved_meta = serde_json::to_string(&session.meta_record()).ok();
        session.fresh = false;
        session.rebuild_dialogs();
        Ok(session)
    }

    /// Record sent tool declarations; returns whether a `tools` line is due.
    pub fn record_tools(&mut self, tools: &[GenaiTool]) -> bool {
        let digest = match declaration_digest(tools) {
            Ok(digest) => digest,
            Err(e) => {
                tracing::warn!(session = %self.id, "failed to serialize tool declarations: {e}");
                return false;
            }
        };
        // An unchanged unwritten record is retried with its original timestamp.
        if let Some(record) = &self.tool_record
            && record.digest == digest
        {
            return !record.written;
        }
        let record = SessionRecord::Tools {
            tools: tools.to_vec(),
            timestamp: Local::now(),
        };
        let line = match Self::record_line(&record) {
            Ok(line) => line,
            Err(e) => {
                tracing::warn!(session = %self.id, "failed to record tool declarations: {e}");
                return false;
            }
        };
        let revision = self
            .tool_record
            .as_ref()
            .map_or(1, |record| record.revision + 1);
        self.tool_record = Some(ToolRecord {
            digest,
            names: declaration_names(tools),
            line,
            written: false,
            revision,
        });
        true
    }

    /// Names from the latest `tools` record, `None` until one is recorded.
    pub fn tool_names(&self) -> Option<&HashSet<String>> {
        self.tool_record.as_ref().map(|record| &record.names)
    }

    /// Revision of the latest `tools` record, bumped whenever it changes.
    pub fn tools_revision(&self) -> Option<u64> {
        self.tool_record.as_ref().map(|record| record.revision)
    }

    /// Audit record of the system prompt, deduped against the last record.
    pub fn record_system_prompt(&mut self, prompt: &str) -> bool {
        let changed = !prompt.trim().is_empty()
            && self
                .messages()
                .rev()
                .find(|message| message.role == ChatRole::System)
                .and_then(|message| message.content.joined_texts())
                .as_deref()
                != Some(prompt);
        if changed {
            self.push_message(ChatMessage::system(prompt));
        }
        changed
    }

    /// Append `history[start..]` as one line per message plus its file reports.
    fn push_messages(
        buf: &mut String,
        history: &[HistoryEntry],
        start: usize,
        access: &HashMap<String, FileAccess>,
    ) -> Result<(), String> {
        for entry in &history[start..] {
            Self::push_record(
                buf,
                &SessionRecord::Message {
                    message: entry.message.clone(),
                    timestamp: entry.timestamp,
                },
            )?;
            for tr in entry.message.content.tool_responses() {
                let Some(files) = access.get(tr.call_id.as_str()) else {
                    continue;
                };
                Self::push_record(
                    buf,
                    &SessionRecord::FileAccess {
                        call_id: tr.call_id.clone(),
                        files: files.clone(),
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Append `notices[start..]` as one `Notice` record line each.
    fn push_notices(buf: &mut String, notices: &[NoticeTurn], start: usize) -> Result<(), String> {
        for notice in &notices[start..] {
            Self::push_record(
                buf,
                &SessionRecord::Notice {
                    at: notice.at,
                    text: notice.text.clone(),
                    timestamp: notice.timestamp,
                },
            )?;
        }
        Ok(())
    }

    /// Append the cumulative usage snapshot as one `Tally` record line.
    fn push_tally(&self, buf: &mut String) -> Result<(), String> {
        Self::push_record(
            buf,
            &SessionRecord::Tally {
                requests: self.requests,
                tokens: self.tokens,
                last_usage: self.last_usage,
                cost: self.cost,
                currency: self.currency,
                updated_at: self.updated_at,
            },
        )
    }

    /// Serialize one record as a JSON line, without the trailing newline.
    fn record_line<T: Serialize>(record: &T) -> Result<String, String> {
        serde_json::to_string(record)
            .map_err(|e| format!("Failed to serialize session record: {e}"))
    }

    /// Append `record` as one JSON line.
    fn push_record<T: Serialize>(buf: &mut String, record: &T) -> Result<(), String> {
        buf.push_str(&Self::record_line(record)?);
        buf.push('\n');
        Ok(())
    }

    /// Build the current `Meta` record from this session's fields.
    fn meta_record(&self) -> SessionRecord {
        SessionRecord::Meta {
            id: self.id.clone(),
            parent: self.parent.clone(),
            model: self.model.clone(),
            title: self.title.clone(),
            workspace: self.workspace.clone(),
            created_at: self.created_at,
            options: self.options.clone().map(Box::new),
            system_prompt: self.system_prompt.clone(),
        }
    }
}

// ── Ask tool helpers ────────────────────────────────────────────────

/// Title for an `ask` call's dialog; `None` for other tools.
fn ask_dialog_title(name: &str, args: &serde_json::Value) -> Option<String> {
    (name == "ask").then(|| Session::derive_title(ask_question(args)))
}

/// Work mode declared by a user message's leading `work-mode: …` part.
fn mode_from_user_message(msg: &ChatMessage) -> Option<WorkMode> {
    msg.content
        .parts()
        .first()
        .and_then(|p| p.as_text())
        .and_then(|t| t.strip_prefix("work-mode: "))
        .filter(|s| !s.is_empty())
        .map(WorkMode::from)
}

/// Completed, non-empty ask exchanges (answers and timeouts) with their questions.
fn ask_answers(history: &[HistoryEntry]) -> HashMap<&str, (&str, &str)> {
    let mut questions: HashMap<&str, &str> = HashMap::new();
    let mut answers = HashMap::new();
    for entry in history {
        let msg = &entry.message;
        match msg.role {
            ChatRole::Assistant => {
                for tc in msg.content.tool_calls() {
                    if tc.fn_name == "ask" {
                        questions.insert(tc.call_id.as_str(), ask_question(&tc.fn_arguments));
                    }
                }
            }
            ChatRole::Tool => {
                for tr in msg.content.tool_responses() {
                    if let Some(question) = questions.remove(tr.call_id.as_str())
                        && !tr.content.trim().is_empty()
                        && !is_ask_failure(&tr.content)
                    {
                        answers.insert(tr.call_id.as_str(), (question, tr.content.as_str()));
                    }
                }
            }
            _ => {}
        }
    }
    answers
}

/// Keep a message's text and reasoning parts, dropping its tool calls.
fn ask_preamble(msg: &ChatMessage) -> Option<ChatMessage> {
    let parts: Vec<_> = msg
        .content
        .parts()
        .iter()
        .filter(|part| match part {
            ContentPart::Text(text) => !text.trim().is_empty(),
            ContentPart::ReasoningContent(reasoning) => !reasoning.trim().is_empty(),
            _ => false,
        })
        .cloned()
        .collect();
    (!parts.is_empty()).then(|| ChatMessage::assistant(MessageContent::from_parts(parts)))
}

/// Render an ask exchange (answer or timeout) as a user prompt for compacted history.
fn ask_user_message(question: &str, answer: &str, mode: Option<WorkMode>) -> ChatMessage {
    let prompt = UserPrompt::new(mode, format!("{question}\n\nAnswer: {answer}"), None);
    ChatMessage::user(MessageContent::from_parts(prompt.to_content_parts()))
}

/// Workspace root of a session file — the grandparent of the innermost
/// `.agent`/`sessions` ancestor (the layout written by [`Session::save_path`]).
/// `None` keeps the workspace recorded in the file.
fn workspace_from_path(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1) // the file itself
        .find(|dir| {
            dir.file_name().is_some_and(|n| n == "sessions")
                && dir
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == ".agent")
        })
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// Where a [`SearchHit`] matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchHitKind {
    /// Dialog header text; jumps to the dialog's first turn. Not emitted when
    /// that turn is also a hit, since both would share the same jump target.
    DialogHeader,
    /// Turn header or content.
    Turn,
}

/// One match from [`Session::search`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchHit {
    /// Flat turn index to jump to, matching `center_pane` numbering.
    pub flat_idx: usize,
    /// What part of the conversation matched.
    pub kind: SearchHitKind,
}

/// Whether `path` is a JSONL session file.
fn is_jsonl(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "jsonl")
}

/// Workspace session store directory.
fn sessions_dir(workspace: &Path) -> PathBuf {
    workspace.join(".agent").join("sessions")
}

/// Extract YYYY-MM from a session id (format: YYYYMMDD-HHMMSS).
pub fn year_month_from_id(id: &str) -> String {
    if id.len() >= 6 {
        format!("{}-{}", &id[..4], &id[4..6])
    } else {
        chrono::Local::now().format("%Y-%m").to_string()
    }
}

/// Months scanned initially and loaded per "Load earlier…" batch.
pub const MONTHS_PER_BATCH: usize = 3;

/// The `count` most recent calendar months as `YYYY-MM`, newest first.
pub fn recent_months(count: usize) -> Vec<String> {
    let now = chrono::Local::now();
    let current = now.year() * 12 + now.month() as i32 - 1;
    (0..count)
        .map(|i| {
            let index = current - i as i32;
            format!(
                "{:04}-{:02}",
                index.div_euclid(12),
                index.rem_euclid(12) + 1
            )
        })
        .collect()
}

/// Locate a saved session file by id in the first matching workspace.
/// Rejects ids outside ascii alphanumerics, `-`, and `_` to prevent path escape.
pub fn find_session_file(workspaces: &[PathBuf], id: &str) -> Option<PathBuf> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let month = year_month_from_id(id);
    workspaces.iter().find_map(|workspace| {
        let path = sessions_dir(workspace)
            .join(&month)
            .join(format!("{id}.jsonl"));
        path.is_file().then_some(path)
    })
}

/// Header fields of a saved session, read without loading its history.
#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub id: String,
    pub model: Option<ModelConfig>,
    pub workspace: PathBuf,
    pub options: Option<SessionOptions>,
}

/// Read the latest `Meta` record without parsing message lines.
/// Mirrors [`Session::load`] for id, model, options, and workspace.
pub fn read_session_meta(path: &Path) -> Result<SessionMeta, String> {
    if !is_jsonl(path) {
        return Err(format!("Not a session JSONL file: {}", path.display()));
    }
    let file =
        std::fs::File::open(path).map_err(|e| format!("Failed to open session file: {e}"))?;
    let mut meta = SessionMeta::default();
    let mut saw_meta = false;
    for (line_no, line) in BufReader::new(file).lines().enumerate() {
        let line =
            line.map_err(|e| format!("Failed to read session file at line {}: {e}", line_no + 1))?;
        if !line.contains(r#""type":"meta""#) {
            continue;
        }
        match serde_json::from_str::<SessionRecord>(&line) {
            Ok(SessionRecord::Meta {
                id,
                model,
                workspace,
                options,
                ..
            }) => {
                saw_meta = true;
                meta = SessionMeta {
                    id,
                    model,
                    workspace,
                    options: options.map(|options| *options),
                };
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(
                "Skipping unparseable line {} in {}: {e}",
                line_no + 1,
                path.display()
            ),
        }
    }
    if !saw_meta {
        meta.id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
    }
    if let Some(workspace) = workspace_from_path(path) {
        meta.workspace = workspace;
    }
    Ok(meta)
}

/// Whether `name` is a `YYYY-MM` month directory name.
fn is_year_month(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b[..4].iter().chain(&b[5..]).all(u8::is_ascii_digit)
        && matches!((b[5] - b'0') * 10 + (b[6] - b'0'), 1..=12)
}

/// Existing `YYYY-MM` session month directories for a workspace, newest first.
pub fn list_session_months(workspace: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(sessions_dir(workspace)) else {
        return Vec::new();
    };
    let mut months: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_year_month(name))
        .collect();
    months.sort_unstable_by(|a, b| b.cmp(a));
    months
}

/// List JSONL session paths newest-first for `month` (`YYYY-MM`), or the last
/// [`MONTHS_PER_BATCH`] calendar months when `month` is `None`.
pub fn list_session_paths(workspace: &Path, month: Option<&str>) -> Vec<PathBuf> {
    let base = sessions_dir(workspace);
    let months = match month {
        Some(month) => vec![month.to_string()],
        None => recent_months(MONTHS_PER_BATCH),
    };

    let mut paths = Vec::new();
    for month in &months {
        let Ok(entries) = std::fs::read_dir(base.join(month)) else {
            continue;
        };
        paths.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| is_jsonl(path)),
        );
    }
    paths.sort_unstable_by(|a, b| b.file_stem().cmp(&a.file_stem()));
    paths.dedup_by(|a, b| a.file_stem() == b.file_stem());
    paths
}
