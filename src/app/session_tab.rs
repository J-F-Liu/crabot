use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use crate::app::prompt_options::PromptOptions;
use crate::app::session_state::SessionState;
use crate::llm::DialogPhase;
use crate::tools::todo::{self, TodoList};
use crate::views::search_bar::SearchState;
use crabot::chat::{TextContent, TurnBody};
use crabot::session::Session;

/// Which Markdown body of a text turn is shown as raw source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SourceBody {
    Reasoning,
    Content,
}

impl SourceBody {
    /// Whether `tc` still has Markdown for this body to toggle.
    fn has_markdown(self, tc: &TextContent) -> bool {
        match self {
            Self::Reasoning => tc.reasoning_markdown().is_some(),
            Self::Content => tc.content_markdown().is_some(),
        }
    }
}

/// Drop source-view keys whose turn or body cannot currently toggle Markdown source.
pub(crate) fn prune_stale_markdown_sources(
    session: &Session,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
) {
    markdown_source_turns.retain(|&(index, body)| {
        session
            .dialogs
            .iter()
            .flat_map(|dialog| dialog.turns.iter())
            .nth(index)
            .is_some_and(|turn| match &turn.body {
                TurnBody::Text(tc) => body.has_markdown(tc),
                _ => false,
            })
    });
}

/// Drop source-view keys for the last turn alone (cheap during live refreshes).
pub(crate) fn prune_last_turn_markdown_sources(
    session: &Session,
    markdown_source_turns: &mut HashSet<(usize, SourceBody)>,
) {
    if markdown_source_turns.is_empty() {
        return;
    }
    let Some(last_index) = session.total_turns().checked_sub(1) else {
        return;
    };
    for body in [SourceBody::Content, SourceBody::Reasoning] {
        let keep = match session.last_turn().map(|turn| &turn.body) {
            Some(TurnBody::Text(tc)) => body.has_markdown(tc),
            _ => false,
        };
        if !keep {
            markdown_source_turns.remove(&(last_index, body));
        }
    }
}

/// Decoded inline preview content.
#[derive(Debug, Clone)]
pub(crate) enum PreviewContent {
    Image {
        image: Arc<gpui_kit::Image>,
        width: u32,
        height: u32,
    },
    /// Shared to keep event clones cheap.
    Text(Arc<str>),
}

/// Lazily loaded inline preview.
#[derive(Debug)]
pub(crate) enum AttachmentPreview {
    /// Request id; stale results are ignored.
    Loading(u64),
    Ready(PreviewContent),
    Failed(String),
}

/// Max characters of the workspace folder name in a tab title.
const WORKSPACE_TITLE_CHARS: usize = 20;

/// Final state after the session stream finishes — None while running or fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEndStatus {
    Done,
    Error,
    Cancelled,
}

/// A single session tab, owning the in-memory session and all UI state.
#[derive(Debug)]
pub(crate) struct SessionTab {
    /// 1-based monotonic label number — never reused within a run, resets on restart.
    pub(crate) number: usize,
    /// Identity of the `SessionTab` instance; increments when a tab slot is replaced.
    pub(crate) session_epoch: u64,
    /// The session proper (provides the implicit `number → session.id` mapping).
    pub(crate) session: Session,
    /// Dialog title of the most recent send in this run (see [`Self::header_title`]).
    pub(crate) dialog_title: String,
    /// Per-tab streaming lifecycle.
    pub(crate) session_state: SessionState,
    /// Expanded (turn, sub-item) keys for tool-call details.
    pub(crate) expanded_turns: HashSet<(usize, usize)>,
    /// Expanded dialog indices.
    pub(crate) expanded_dialogs: HashSet<usize>,
    /// `(turn, body)` pairs shown as raw Markdown source.
    pub(crate) markdown_source_turns: HashSet<(usize, SourceBody)>,
    /// Inline previews, keyed by path.
    pub(crate) attachment_previews: HashMap<String, AttachmentPreview>,
    /// Latest preview load request id.
    pub(crate) preview_generation: u64,
    /// Per-tab search state (query, results, offsets, widget ids).
    pub(crate) search: SearchState,
    /// Shared per-tab todo list — the `todo` tool writes to it during this tab's running.
    pub(crate) todo_items: TodoList,
    /// End status indicator — set when a stream finishes, cleared when a new dialog starts.
    pub(crate) end_status: Option<SessionEndStatus>,
    /// Hierarchical label path, e.g. `Some([1, 2])` → "Session 1-2" (task
    /// subtask of tab 1); `None` → plain "Session N" for user-created tabs.
    /// Stored as a full path so the label survives the parent tab closing.
    pub(crate) task_path: Option<Vec<usize>>,
    /// Task-tool call_id this tab was spawned for — tags the final report to the parent.
    pub(crate) task_call_id: Option<String>,
    /// Hold this run's cancellation report for the stop confirmation.
    pub(crate) suppress_cancel_report: bool,
    /// Raw file paths whose original content was snapshotted this run.
    pub(crate) snapshot_files: HashSet<String>,
    /// Transient error from the last Revert action.
    pub(crate) modified_files_error: Option<String>,
}

impl SessionTab {
    /// Shared body of [`Self::new`] and [`Self::from_session`].
    fn from_parts(number: usize, session: Session, todo_items: TodoList) -> Self {
        static NEXT_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            number,
            session_epoch: NEXT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            session,
            dialog_title: String::new(),
            session_state: SessionState::new(),
            expanded_turns: HashSet::new(),
            expanded_dialogs: HashSet::new(),
            markdown_source_turns: HashSet::new(),
            attachment_previews: HashMap::new(),
            preview_generation: 0,
            search: SearchState::default(),
            todo_items,
            end_status: None,
            task_path: None,
            task_call_id: None,
            suppress_cancel_report: false,
            snapshot_files: HashSet::new(),
            modified_files_error: None,
        }
    }

    /// Create a fresh (unsaved, empty) tab initialized with `options`.
    pub(crate) fn new(number: usize, options: &PromptOptions) -> Self {
        let mut session = Session::new();
        session.workspace = options.workspace.clone();
        session.options = Some(options.to_session_options());
        Self::from_parts(number, session, TodoList::default())
    }

    /// Build a tab from a previously-saved session loaded from disk.
    pub(crate) fn from_session(number: usize, session: Session) -> Self {
        let todo_items = todo::create_todo_list(session.last_todo_items());
        Self::from_parts(number, session, todo_items)
    }

    /// Whether this tab has an active LLM stream.
    pub(crate) fn running(&self) -> bool {
        self.session_state.phase() != DialogPhase::Idle
    }

    /// Whether this tab is waiting out an auto-retry countdown.
    pub(crate) fn retrying(&self) -> bool {
        self.session_state.phase() == DialogPhase::Retrying
    }

    /// Whether this tab is blocked on a `task` call awaiting its sub-agent report.
    pub(crate) fn waiting_for_task(&self) -> bool {
        self.session_state.phase() == DialogPhase::ToolExecuting
            && self.session.has_pending_call("task")
    }

    /// Whether this tab occupies a sub-agent slot: a live task tab that is not
    /// blocked on its own subtask (a blocked parent frees its slot).
    pub(crate) fn holds_task_slot(&self) -> bool {
        self.task_parent().is_some() && self.running() && !self.waiting_for_task()
    }

    /// Whether this tab is still blocked on the given `task` call.
    pub(crate) fn waiting_for_task_call(&self, call_id: &str) -> bool {
        self.session_state.phase() == DialogPhase::ToolExecuting
            && self.session.has_pending_call_id(call_id)
    }

    /// Whether this tab wants the window's attention: an `ask` is waiting, or a
    /// top-level run failed. Sub-agent outcomes go to the parent tab.
    pub(crate) fn needs_attention(&self) -> bool {
        self.session_state.ask_request.is_some()
            || (self.task_parent().is_none() && self.end_status == Some(SessionEndStatus::Error))
    }

    /// Untitled placeholder for [`Self::header_title`]; views localize it.
    pub(crate) const NEW_SESSION_TITLE: &str = "New session";

    /// Center-pane header title (also used by copy/export): the newest dialog sent in this run.
    pub(crate) fn header_title(&self) -> &str {
        // A lone dialog is named by the session title — the task tool may set it.
        if self.session.dialogs.len() > 1 && !self.dialog_title.is_empty() {
            return &self.dialog_title;
        }
        if self.session.title.is_empty() {
            Self::NEW_SESSION_TITLE
        } else {
            &self.session.title
        }
    }

    /// Stored session workspace when it exists.
    fn existing_workspace(&self) -> Option<&Path> {
        self.session
            .workspace
            .is_dir()
            .then_some(&self.session.workspace)
    }

    /// Tab-bar title `N-workspace` (folder name ≤ 20 chars), else `Session N`.
    pub(crate) fn tab_title(&self) -> String {
        let number = self.number_label();
        let Some(name) = self
            .existing_workspace()
            .and_then(crabot::workspace::folder_name)
        else {
            return format!("Session {number}");
        };
        let name: String = name.chars().take(WORKSPACE_TITLE_CHARS).collect();
        format!("{number}-{name}")
    }

    /// "1-2-3" for task subtasks, "N" for user-created tabs.
    fn number_label(&self) -> String {
        match &self.task_path {
            Some(path) => path
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join("-"),
            None => self.number.to_string(),
        }
    }

    /// Direct parent tab number when this tab was spawned by the task tool —
    /// this tab's final report is delivered to the parent's waiting stream.
    /// Derived from [`Self::task_path`]: the second-to-last element.
    pub(crate) fn task_parent(&self) -> Option<usize> {
        self.task_path
            .as_ref()
            .and_then(|p| p.iter().nth_back(1).copied())
    }
}
