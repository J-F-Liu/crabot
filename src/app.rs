//! Application domain state and message routing.
//!
//! [`App`] is plain Rust domain state; the root GPUI `AppView` drives
//! [`App::boot`] / [`App::update`] and executes the returned [`AppTask`]s.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crabot::model::{self, ModelChoice, ModelConfig, ModelList};
use crabot::settings::{FONT_SCALE_MAX, FONT_SCALE_MIN, ThemePreset};
use crabot::setup;
use crabot::system::{self, FilepathEntry};
use crabot::tools;
use crabot::user::{AttachmentKind, UserAttachment, UserPrompt, WorkMode};

use crate::app::layout::{PanePinned, PaneSection, PaneSections};
use crate::app::model_config::MultiModelState;
use crate::app::session_list::{OlderSessions, SessionEntry};
use crate::app::settings::state::SettingsState;
use crate::app::tool_list::ToolListState;

pub(crate) mod conversation;
pub(crate) mod diff;
pub(crate) mod layout;
pub(crate) mod model_config;
mod overlay;
pub(crate) mod prompt;
pub(crate) mod prompt_options;
pub(crate) mod search;
pub(crate) mod session_config;
pub(crate) mod session_list;
pub(crate) mod session_state;
pub(crate) mod session_tab;
pub(crate) mod settings;
pub(crate) mod snapshot;
pub(crate) mod subscription;
pub(crate) mod task;
pub(crate) mod tool_list;
pub(crate) mod tool_state;
pub(crate) mod update;

pub(crate) mod attention;
pub(crate) mod paste;

pub(crate) use prompt_options::PromptOptions;
pub(crate) use session_state::QueuedTask;
pub(crate) use session_tab::{
    AttachmentPreview, PreviewContent, SessionEndStatus, SessionTab, SourceBody,
};
pub(crate) use task::{AppTask, InputFocus};

/// Minimum width of a side pane (px).
pub(crate) const MIN_PANE_WIDTH: f32 = 240.0;

/// Clear a drag highlight whose final OS event was lost.
const DROP_HOVER_TIMEOUT: Duration = Duration::from_secs(5);

// ── Domain state groups ────────────────────────────────────────────

/// Window focus and side-pane restore geometry.
#[derive(Debug)]
pub(crate) struct LayoutState {
    /// Last visible width, restored when the right pane is shown again.
    pub(crate) right_pane_restore_width: f32,
    /// Whether the window has OS focus (gates taskbar attention).
    pub(crate) window_focused: bool,
    /// Live preset displayed on screen (may differ from `settings.theme` after a dark preview).
    pub(crate) live_theme: ThemePreset,
}

/// Collapsible read-only preview of the workspace files tree.
#[derive(Debug)]
pub(crate) struct FileTreePane {
    pub(crate) enabled: bool,
    pub(crate) expanded: bool,
    /// Latest fetched tree (display-only; rebuilt each time the pane expands).
    pub(crate) tree: String,
}

/// System prompt, workspace, prompt-file options, and user-prompt editor.
pub(crate) struct PromptWorkspaceState {
    /// Model label picked in the model-config tab bar plus per-session request overrides.
    pub(crate) model: ModelChoice,
    /// Preamble file picked next to the Preamble checkbox.
    pub(crate) selected_preamble: String,
    /// Model-config Multi tab state (`checked` set is global).
    pub(crate) multi_model: MultiModelState,
    pub(crate) preamble_enabled: bool,
    pub(crate) skills_enabled: bool,
    /// Skill files picked for the viewing tab, in selection order.
    pub(crate) selected_skills: Vec<String>,
    pub(crate) workspace: (bool, PathBuf),
    pub(crate) agents_md: (bool, String),
    /// Last scanned AGENTS.md content per workspace, keyed by path.
    pub(crate) agents_md_cache: HashMap<PathBuf, String>,
    pub(crate) date: (bool, String),
    pub(crate) preamble_options: Vec<FilepathEntry>,
    pub(crate) skills_options: Vec<FilepathEntry>,
    pub(crate) workspace_options: Vec<FilepathEntry>,
    pub(crate) agents_md_exists: bool,
    pub(crate) files: FileTreePane,
    /// Prompt editor draft text (canonical domain copy).
    pub(crate) user_prompt: String,
    pub(crate) workmode: WorkMode,
    pub(crate) workmode_enabled: bool,
    pub(crate) recipe_dropdown_expanded: bool,
    /// Files picked for the next prompt, cleared after sending.
    pub(crate) attachments: Vec<UserAttachment>,
    /// Whether dragged files are currently over the main window.
    pub(crate) drop_hover: bool,
    /// Last time a drag was seen over the window.
    pub(crate) drop_hover_at: Option<Instant>,
    /// Whether the skills multi-select popover is open.
    pub(crate) skills_menu_expanded: bool,
    /// Whether the workspace picker popover is open.
    pub(crate) workspace_menu_expanded: bool,
    /// Keyboard cursor row in the workspace picker; the last row is "Select new...".
    pub(crate) workspace_menu_cursor: usize,
}

impl PromptWorkspaceState {
    /// Whether the prompt-area menu `menu` is currently open.
    pub(crate) fn is_menu_open(&self, menu: PromptMenu) -> bool {
        match menu {
            PromptMenu::Skills => self.skills_menu_expanded,
            PromptMenu::Recipe => self.recipe_dropdown_expanded,
            PromptMenu::Workspace => self.workspace_menu_expanded,
        }
    }

    /// Hide the drag highlight (drop, leave, escape, or window blur).
    pub(crate) fn clear_drop_hover(&mut self) {
        self.drop_hover = false;
        self.drop_hover_at = None;
    }

    /// Show the drag highlight and refresh its activity timestamp.
    pub(crate) fn mark_drop_hover(&mut self) {
        self.drop_hover = true;
        self.drop_hover_at = Some(Instant::now());
    }

    /// Refresh the drag highlight timestamp while the drag stays over the window.
    pub(crate) fn touch_drop_hover(&mut self) {
        if self.drop_hover {
            self.drop_hover_at = Some(Instant::now());
        }
    }

    /// Whether a drag highlight has outlived its timeout without activity.
    pub(crate) fn drop_hover_expired(&self) -> bool {
        self.drop_hover
            && self
                .drop_hover_at
                .is_some_and(|at| at.elapsed() >= DROP_HOVER_TIMEOUT)
    }

    pub(crate) fn get_mut(&mut self, name: &str) -> Option<&mut (bool, String)> {
        match name {
            system::AGENTS_MD => Some(&mut self.agents_md),
            system::DATE => Some(&mut self.date),
            _ => None,
        }
    }
}

/// Prompt-area popup menu tracked by domain state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptMenu {
    Skills,
    Recipe,
    Workspace,
}

/// Tool registry, enabled-tool sets.
pub(crate) struct ToolState {
    pub(crate) tool_registry: tools::ToolRegistry,
    pub(crate) enabled_tools: HashSet<String>,
    pub(crate) enabled_mcp_servers: HashSet<String>,
    /// Latest failure per MCP server, shown next to its name in the left pane.
    pub(crate) mcp_errors: HashMap<String, tools::mcp::DiscoverFailure>,
    /// Servers with an in-flight discovery; shown as "Connecting..."/"Reconnect...".
    pub(crate) mcp_pending: HashSet<String>,
    /// Per-server discovery counter; results tagged with an older epoch are stale.
    pub(crate) mcp_discovery_epoch: HashMap<String, u64>,
    /// Pre-reload tool names per server, so a reload only enables genuinely new tools.
    pub(crate) mcp_known_tools: HashMap<String, HashSet<String>>,
    pub(crate) tool_list_state: ToolListState,
}

impl ToolState {
    /// Bump the discovery epoch for `server`, returning it for the spawned task.
    pub(crate) fn next_epoch(&mut self, server: &str) -> u64 {
        let epoch = self
            .mcp_discovery_epoch
            .entry(server.to_string())
            .or_insert(0);
        *epoch += 1;
        *epoch
    }

    /// Drop a server's connection, discovery state, and tools, bumping its epoch
    /// so in-flight discoveries go stale. Returns the removed tool names, keeping
    /// enabled state for names a built-in, custom, or other MCP tool still claims.
    pub(crate) fn drop_mcp_server(&mut self, server: &str) -> Vec<String> {
        tools::mcp::drop_connection(server);
        self.enabled_mcp_servers.remove(server);
        self.mcp_errors.remove(server);
        self.mcp_pending.remove(server);
        self.mcp_known_tools.remove(server);
        self.tool_list_state.forget_server(server);
        self.next_epoch(server);
        let removed: Vec<String> = self
            .tool_registry
            .take_mcp_group(server)
            .into_iter()
            .map(|tool| tool.name)
            .filter(|name| !self.tool_registry.owns_name(name))
            .collect();
        self.enabled_tools.retain(|name| !removed.contains(name));
        removed
    }

    /// Start discovery for `server`, superseding any in-flight one.
    pub(crate) fn start_discovery(&mut self, server: tools::mcp::McpServer) -> AppTask {
        let epoch = self.next_epoch(&server.name);
        self.mcp_pending.insert(server.name.clone());
        AppTask::perform(
            async move { tools::mcp::discover_mcp_server(server, epoch).await },
            move |(name, result)| {
                Message::Tools(ToolEvent::McpToolsDiscovered((name, epoch, result)))
            },
        )
    }

    /// Discovery task for `server` when it needs a connection: none while one
    /// is in flight, and none after a failure unless `retry`.
    pub(crate) fn ensure_connection(&mut self, server: &str, retry: bool) -> AppTask {
        if self.mcp_pending.contains(server) {
            return AppTask::none();
        }
        let failed = self.mcp_errors.contains_key(server);
        if (failed && !retry) || (!failed && tools::mcp::has_connection(server)) {
            return AppTask::none();
        }
        let Some(config) = self.tool_registry.find_mcp_server(server) else {
            return AppTask::none();
        };
        self.start_discovery(config)
    }
}

/// Session tabbed conversation state.
pub(crate) struct ConversationState {
    pub(crate) session_tabs: Vec<SessionTab>,
    /// The *viewing* tab index, tabs list is never empty.
    pub(crate) viewing: usize,
    /// Monotonic counter for the next tab's `number`; reset on restart.
    next_tab_number: usize,
    pub(crate) session_list: Vec<SessionEntry>,
    /// True while a workspace's session list is being re-scanned off-thread
    /// after a workspace switch.
    pub(crate) session_list_loading: bool,
    /// Per-workspace cached session lists, keyed by workspace path.
    pub(crate) session_list_cache: HashMap<PathBuf, Vec<SessionEntry>>,
    /// Queue of tab numbers whose ask-tool requests arrived while the viewing tab already had an unanswered ask.
    pub(crate) pending_ask_queue: VecDeque<usize>,
    /// Task-tool requests waiting for a free sub-agent slot, oldest first.
    pub(crate) task_queue: VecDeque<QueuedTask>,
    /// Sub-agent spawns between dequeue and their tab going live; each holds a slot.
    pub(crate) task_spawns_in_flight: usize,
    /// Whether the session picker popover is open.
    pub(crate) session_menu_open: bool,
}

impl ConversationState {
    pub(crate) fn new(options: PromptOptions) -> Self {
        Self {
            session_tabs: vec![SessionTab::new(1, &options)],
            viewing: 0,
            next_tab_number: 2,
            session_list: Vec::new(),
            session_list_loading: false,
            session_list_cache: HashMap::new(),
            pending_ask_queue: VecDeque::new(),
            task_queue: VecDeque::new(),
            task_spawns_in_flight: 0,
            session_menu_open: false,
        }
    }

    /// Immutable reference to the currently-viewed tab.
    pub(crate) fn viewing(&self) -> &SessionTab {
        &self.session_tabs[self.viewing]
    }

    /// Mutable reference to the currently-viewed tab.
    pub(crate) fn viewing_mut(&mut self) -> &mut SessionTab {
        &mut self.session_tabs[self.viewing]
    }

    /// The 1-based number of the viewing tab.
    pub(crate) fn viewing_tab_number(&self) -> usize {
        self.viewing().number
    }

    /// Positions (indices into `tabs`) of all currently-running tabs.
    pub(crate) fn running_positions(&self) -> impl Iterator<Item = usize> + '_ {
        self.session_tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.running().then_some(i))
    }

    /// Sub-agent slots in use: live task tabs plus spawns still being prepared.
    pub(crate) fn task_slots_used(&self) -> usize {
        self.task_spawns_in_flight
            + self
                .session_tabs
                .iter()
                .filter(|t| t.holds_task_slot())
                .count()
    }

    /// Position of the tab that still blocks on the given `task` call.
    pub(crate) fn waiting_task_pos(&self, number: usize, call_id: &str) -> Option<usize> {
        self.tab_pos(number)
            .filter(|&pos| self.session_tabs[pos].waiting_for_task_call(call_id))
    }

    /// Reserve a slot for a spawn whose async workspace scan is starting.
    pub(crate) fn reserve_task_slot(&mut self) {
        self.task_spawns_in_flight += 1;
    }

    /// Release a reserved slot once its spawn created a tab or was abandoned.
    pub(crate) fn release_task_slot(&mut self) {
        self.task_spawns_in_flight = self.task_spawns_in_flight.saturating_sub(1);
    }

    /// Position of a tab by its stable number.
    pub(crate) fn tab_pos(&self, number: usize) -> Option<usize> {
        self.session_tabs.iter().position(|t| t.number == number)
    }

    /// Human-readable status for the viewing tab.
    pub(crate) fn status(&self, lang: crabot::i18n::Lang) -> Cow<'static, str> {
        self.viewing()
            .session_state
            .status(lang, self.viewing().session.is_empty())
    }

    /// Whether the viewing tab has an active stream.
    pub(crate) fn viewing_is_streaming(&self) -> bool {
        self.viewing().running()
    }

    /// Take the next tab number and advance the counter.
    pub(crate) fn next_tab_number(&mut self) -> usize {
        let n = self.next_tab_number;
        self.next_tab_number += 1;
        n
    }

    /// Take the pending prompt and empty its stream mailbox; the mailbox copy is
    /// returned when a late `UserPrompt` event already cleared the UI mirror.
    pub(crate) fn take_pending_prompt(&mut self, tab_pos: usize) -> Option<UserPrompt> {
        let state = &mut self.session_tabs[tab_pos].session_state;
        let queued = state.injected_prompt.lock().ok().and_then(|mut p| p.take());
        state.pending_prompt.take().or(queued)
    }

    /// Request all running tabs to stop streaming.
    pub(crate) fn stop(&mut self) {
        self.pending_ask_queue.clear();
        self.task_queue.clear();
        for tab in &mut self.session_tabs {
            if tab.running() {
                tab.session_state.stop();
            }
        }
    }
}

/// Outcome a pending subtask confirmation will report to the waiting parent.
#[derive(Debug)]
pub(crate) enum SubtaskConfirmKind {
    /// Cancellation from a user-requested stop.
    Stop,
    /// Run failure message.
    Error(String),
}

/// Pending "report this outcome to parent?" decision for a sub-agent.
#[derive(Debug)]
pub(crate) struct SubtaskConfirm {
    /// Unique id so stale modal clicks cannot answer a newer confirmation.
    pub(crate) id: u64,
    /// Child tab that produced the outcome.
    pub(crate) tab: usize,
    /// Stream generation that produced this outcome; ignores resumed runs.
    pub(crate) stream_gen: u64,
    /// Child tab label; identifies the failed subtask in dialogs.
    pub(crate) tab_label: String,
    /// Waiting parent tab.
    pub(crate) parent: usize,
    /// Parent label; the view localizes it.
    pub(crate) parent_label: String,
    /// Outcome to report if confirmed.
    pub(crate) kind: SubtaskConfirmKind,
}

impl SubtaskConfirm {
    /// Whether this confirmation asks to report an error.
    pub(crate) fn is_error(&self) -> bool {
        matches!(self.kind, SubtaskConfirmKind::Error(_))
    }

    /// Whether `number` is either the child or the waiting parent.
    pub(crate) fn involves(&self, number: usize) -> bool {
        self.tab == number || self.parent == number
    }
}

/// Pending confirmation for deleting a dialog (or an ask dialog's later turns).
pub(crate) struct DeleteDialogConfirm {
    /// Owning tab number captured when the modal opened.
    pub(crate) tab: usize,
    /// Dialog index within the session.
    pub(crate) index: usize,
    /// Localized dialog title shown in the confirmation body.
    pub(crate) title: String,
    /// Ask dialogs keep their call/response and delete only later turns.
    pub(crate) ask: bool,
}

/// Pending confirmation for deleting a tab's session and resetting the tab.
pub(crate) struct DeleteSessionConfirm {
    /// Owning tab number captured when the modal opened.
    pub(crate) tab: usize,
    /// Session id captured when the modal opened; stale confirmations are ignored.
    pub(crate) session_id: String,
    /// Session title shown in the confirmation body.
    pub(crate) title: String,
}

/// Overlays: empty-workspace confirmation, revert-all/delete/subtask confirms, update banner.
pub(crate) struct OverlayState {
    pub(crate) show_workspace_dialog: bool,
    pub(crate) default_workspace_path: PathBuf,
    /// Revert-All confirmation dialog visibility.
    pub(crate) show_revert_all_confirm: bool,
    /// Owning tab number captured when the dialog opened.
    pub(crate) revert_all_tab: usize,
    /// Pending dialog deletion confirmation.
    pub(crate) delete_dialog: Option<DeleteDialogConfirm>,
    /// Pending session deletion confirmation.
    pub(crate) delete_session: Option<DeleteSessionConfirm>,
    /// Pending subtask report confirmations, oldest first.
    pub(crate) subtask_confirms: VecDeque<SubtaskConfirm>,
    /// Monotonic id source for queued confirmations.
    next_subtask_confirm_id: u64,
    /// Latest update-check outcome; shared by the banner and the About tab.
    pub(crate) update_check: Option<update::UpdateCheckOutcome>,
    /// User dismissed the update banner in this run; cleared by a new available version.
    pub(crate) update_banner_dismissed: bool,
    pub(crate) download_state: update::UpdateDownloadState,
}

impl OverlayState {
    /// Allocate a unique id for a queued subtask confirmation.
    pub(crate) fn next_confirm_id(&mut self) -> u64 {
        let id = self.next_subtask_confirm_id;
        self.next_subtask_confirm_id = id.wrapping_add(1);
        id
    }

    /// Newer version to advertise in the banner; hidden once dismissed this run.
    pub(crate) fn visible_update(&self) -> Option<&str> {
        if self.update_banner_dismissed {
            return None;
        }
        self.update_check.as_ref()?.available()
    }
}

pub(crate) struct App {
    /// Persisted model/provider list (source of truth for model selection).
    pub models: ModelList,
    /// Persisted configuration shared across domains.
    pub settings: crabot::settings::Settings,
    /// Settings as last written to disk; baseline for the save merge.
    pub settings_saved: crabot::settings::Settings,
    pub layout: LayoutState,
    pub prompt: PromptWorkspaceState,
    pub tools: ToolState,
    pub conversation: ConversationState,
    /// Settings-dialog working state (`open` controls dialog visibility).
    pub settings_dialog: SettingsState,
    /// Right-pane section expand/collapse state, shared across all tabs.
    pub pane_sections: PaneSections,
    /// Right-pane headers scrolled past the top, mirrored as pinned summaries.
    pub pane_pinned: PanePinned,
    /// Running-process snapshot shown in the right pane, refreshed via `ProcessTick`.
    pub running_processes: Vec<tools::process::RunningProcess>,
    /// ACP HTTP server state (toggle, bind address, shutdown handle).
    pub(crate) acp: crate::acp::AcpState,
    pub overlay: OverlayState,
    /// Per-workspace shared snapshot locks held until exit.
    pub(crate) snapshot_locks: HashMap<PathBuf, snapshot::WorkspaceLock>,
    /// Set when the domain asks GPUI to quit the application after cleanup.
    pub(crate) quit_requested: bool,
    /// Guards one-time process cleanup (`save_settings`, snapshot cleanup, process stop).
    shutdown_cleanup_done: bool,
    /// Incremented when composer text is replaced programmatically with undo.
    pub(crate) composer_undoable_epoch: u64,
}

// ── Domain event types ────────────────────────────────────────────

/// Events related to window focus, scrolling, and zoom.
#[derive(Clone)]
pub(crate) enum LayoutEvent {
    WindowFocusChanged(bool),
    ScrollPageDown,
    ScrollPageUp,
    ScrollToHome,
    ScrollToEnd,
    /// Scroll the viewing conversation vertically by this many pixels.
    ScrollBy(f32),
    EscapePressed,
    Zoom(f32),
    /// Preview dark (`true`) or light (`false`) mode of the live color family.
    ToggleTheme(bool),
    /// Show or hide the right pane.
    ToggleRightPane,
}

/// Events from the prompt, workspace, and user-input area.
#[derive(Clone)]
pub(crate) enum PromptEvent {
    ToggleEnabled(&'static str, bool),
    ToggleExpanded(&'static str),
    /// A freshly built files tree for the expanded preview pane.
    FileTreeReady(String),
    SelectWorkspace(PathBuf),
    /// Open the folder dialog for a new workspace.
    PickWorkspace,
    /// Move the workspace picker's keyboard cursor.
    NavigateWorkspace(PickerNav),
    /// Activate the workspace picker's cursor row (a workspace or "Select new...").
    ConfirmWorkspace,
    WorkspaceDialogResult(Option<PathBuf>),
    SelectPreamble(FilepathEntry),
    /// Preamble options refreshed (e.g. before opening its selector).
    RefreshPreambleOptions,
    /// Toggle a skill file in the multi-selection.
    ToggleSkill(String, bool),
    /// Idempotent open/close of one prompt-area popup menu.
    MenuOpenChanged(PromptMenu, bool),
    SelectWorkMode(WorkMode),
    ToggleWorkMode(bool),
    SelectRecipe(usize),
    /// Open the file picker for the given attachment type.
    AttachFile(AttachmentKind),
    /// Returned by the attachment file picker (None when cancelled).
    AttachmentDialogResult(AttachmentKind, Option<Vec<PathBuf>>),
    /// Returned by the attachment validator: accepted files and rejection reasons.
    AttachmentsValidated(Vec<UserAttachment>, Vec<String>),
    /// Files are currently hovering the window (`true`) or left it (`false`).
    DropHoverChanged(bool),
    /// Clipboard images pasted into the composer.
    PasteImages(Vec<Arc<gpui_kit::Image>>),
    /// Saved clipboard images (or why each could not be attached).
    ClipboardImagesProcessed(Vec<Result<UserAttachment, String>>),
    /// Remove the selected attachment at the given index.
    RemoveAttachment(usize),
    SendPrompt,
}

/// Events related to tools and MCP server management.
#[derive(Clone)]
pub(crate) enum ToolEvent {
    ToggleMcpServer(String, bool),
    ToggleAgentTool(String, bool),
    /// Select or clear every tool of one MCP server.
    SetMcpServerTools(String, bool),
    /// Cycle one MCP server's tool grid between 1, 2, and 3 columns.
    CycleMcpColumns(String),
    /// Expand or collapse one MCP server's tool grid.
    ToggleMcpServerExpanded(String),
    McpToolsDiscovered((String, u64, crabot::tools::mcp::DiscoverResult)),
}

/// Directional selection movement in an open picker.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PickerNav {
    Up,
    Down,
    First,
    Last,
    /// Move `rows` picker rows up.
    PageUp(usize),
    /// Move `rows` picker rows down.
    PageDown(usize),
}

/// Events from the conversation, session management, and streaming.
#[derive(Clone)]
pub(crate) enum ConversationEvent {
    NewSession,
    LoadSession(SessionEntry),
    /// A finished workspace session-list scan, tagged with the workspace it scanned.
    SessionListLoaded(PathBuf, Vec<SessionEntry>),
    /// Load the next batch of older months before the given `YYYY-MM` cutoff.
    LoadEarlierSessions(String),
    /// Idempotent open/close of the session picker popover.
    SessionMenuOpenChanged(bool),
    /// Older-month batch finished off-thread; `None` clears loading without changing the list.
    EarlierSessionsLoaded(PathBuf, Option<OlderSessions>),
    /// A finished off-thread AGENTS.md scan, tagged with the workspace it scanned.
    WorkspaceContentReady(Box<prompt::WorkspaceScan>),
    /// A prepared task-tool spawn whose blocking workspace scan finished.
    TaskSpawnReady(Box<session_state::SuccessorSpawn>),
    /// A prepared renew spawn whose blocking workspace scan finished.
    RenewSpawnReady(Box<session_state::SuccessorSpawn>),
    /// A validated prompt whose fresh workspace-tree scan finished.
    SendWithFreshTree(Box<conversation::PendingSend>),
    /// A validated multi-model prompt whose fresh workspace-tree scan finished.
    SendMultiWithFreshTree(Box<conversation::PendingMultiSend>),
    ToggleTurnExpand(usize, usize),
    SetMarkdownSource(usize, SourceBody, bool),
    /// Toggle the inline preview for a file attachment.
    ToggleAttachmentPreview(String, AttachmentKind),
    /// A decoded preview for (tab number, attachment path, request id).
    AttachmentPreviewLoaded(usize, String, u64, Result<PreviewContent, String>),
    ToggleDialogExpand(usize),
    ToggleAllDialogsExpand,
    /// Open the delete confirmation for a dialog.
    RequestDeleteDialog(usize),
    /// Move the open session picker's selection.
    NavigateSession(PickerNav),
    ResendSessionHistory,
    /// Clone the viewing session into a new tab.
    CloneSession,
    /// Compact the viewing session into a new tab.
    CompactSession,
    /// Open the delete confirmation for the viewing session.
    RequestDeleteSession,
    AskAction(session_state::AskAction),
    /// A session-streaming event tagged with the tab number that owns the stream.
    SessionEvent(usize, session_state::SessionEvent),
    /// Discard a tab's pending prompt (UI copy and shared stream mailbox).
    CancelPendingPrompt(usize),
    /// Switch the viewing tab to the one with the given number.
    SwitchTab(usize),
    /// Switch to the Nth tab (1-based position); 0 means the last tab.
    SwitchTabByDigit(usize),
    /// Close the tab with the given number.
    CloseTab(usize),
    /// Close the currently-viewed tab (Ctrl/Cmd+W).
    CloseCurrentTab,
    CopySessionTitle,
    /// Copy text to the clipboard; `markdown` strips Markdown syntax first.
    Copy {
        text: String,
        markdown: bool,
    },
    /// Export the current session to an HTML file (opens a save dialog).
    ExportSessionHtml,
    /// Result of the HTML export.
    ExportSessionHtmlDone(conversation::ExportOutcome),
    SearchEvent(search::SearchEvent),
    /// Files dropped onto the main window in one OS drop batch.
    FilesDropped(Vec<PathBuf>),
}

/// Events for model configuration and settings dialog.
#[derive(Clone)]
pub(crate) enum ModelSettingsEvent {
    ModelConfig(model_config::Event),
    Settings(settings::types::SettingsEvent),
}

/// Events for overlays: update banner, external links, version check.
#[derive(Clone)]
pub(crate) enum OverlayEvent {
    VersionCheckResult(update::UpdateCheckOutcome),
    DismissUpdateBanner,
    OpenReleaseNotes,
    InstallUpdate,
    /// Streaming download progress: `(downloaded_bytes, total_bytes)`.
    UpdateProgress {
        downloaded: u64,
        total: Option<u64>,
    },
    UpdateReady(Result<PathBuf, update::UpdateFailure>),
    RestartFromUpdate,
    EmptyWorkspaceConfirm(Option<PathBuf>),
    /// User answered the Revert-All confirmation dialog.
    RevertAllConfirm(bool),
    /// User answered the dialog deletion confirmation.
    DeleteDialogConfirm(bool),
    /// User answered the session deletion confirmation.
    DeleteSessionConfirm(bool),
    /// User answered a subtask report confirmation.
    SubtaskConfirm {
        /// Confirmation id from the modal that was answered.
        id: u64,
        /// Whether to report the outcome to the waiting parent.
        report: bool,
    },
}

// ── Root Message ──────────────────────────────────────────────────

/// Root domain message dispatched through `AppView::dispatch_batch`.
#[derive(Clone)]
pub(crate) enum Message {
    Layout(LayoutEvent),
    Prompt(PromptEvent),
    Tools(ToolEvent),
    Conversation(ConversationEvent),
    Overlay(OverlayEvent),
    ModelSettings(ModelSettingsEvent),
    RestartApp,
    RevertFile(String),
    RevertAll,
    /// Single-file revert finished: (tab number, Ok(raw) | Err(message)).
    RevertDone(usize, Result<String, String>),
    /// Revert All finished: (tab number, per-file outcomes).
    RevertAllDone(usize, Vec<Result<String, String>>),
    /// Open the snapshot ↔ current diff of a modified file.
    OpenDiff(String),
    /// Diff launch finished: (tab number, Ok | Err(message)).
    DiffDone(usize, Result<(), String>),
    DismissRevertError,
    /// Expand or collapse a right-pane section.
    TogglePaneSection(PaneSection),
    /// Managed process started/exited; refresh the cached right-pane list.
    ProcessTick,
    /// Emitted at each local midnight to refresh date-dependent state.
    DateTick,
    /// ACP HTTP server bridge events.
    Acp(crate::acp::AcpMessage),
}

// ── App impl ──────────────────────────────────────────────────────

impl App {
    pub(crate) fn boot(saved: crabot::settings::Settings) -> (Self, AppTask) {
        crabot::tools::notice::activate();
        let mut app = Self::from_saved(saved);
        let mcp_servers = app.tools.tool_registry.mcp_servers.clone();
        let boot_task = app.build_boot_tasks(mcp_servers);
        (app, boot_task)
    }

    /// Build domain state from saved settings without spawning background work.
    pub(crate) fn from_saved(mut saved: crabot::settings::Settings) -> Self {
        let models = model::load_models();
        // Baseline before boot-time fixups, so those count as local changes.
        let settings_saved = saved.clone();
        saved.selected_model = models.ensure_valid_label(&saved.selected_model);

        tools::init_tool_limits(saved.tool_limits);

        let custom_tool_list = tools::custom::ToolList::load();
        let mcp_list = tools::mcp::McpList::load();

        let mut tool_registry = tools::ToolRegistry::new();
        tool_registry.register_custom(custom_tool_list);
        tool_registry.mcp_servers = mcp_list.servers.clone();

        let enabled_tools: HashSet<String> = tool_registry
            .builtin_names
            .iter()
            .cloned()
            .chain(tool_registry.custom_names())
            .filter(|name| saved.agent_tools.get(name).copied().unwrap_or(true))
            .collect();

        let preamble_options = prompt::build_md_file_options("preamble");
        let skills_options = prompt::build_md_file_options("skills");

        // Drop skills whose files vanished since the last run.
        system::retain_available_skills(&skills_options, &mut saved.selected_skills);

        let workspace_path = saved.workspace.clone();
        let enabled_mcp_servers: HashSet<_> = saved
            .mcp_servers
            .iter()
            .filter(|(_, setting)| setting.enabled)
            .map(|(name, _)| name.clone())
            .collect();
        let tools = ToolState {
            tool_registry,
            enabled_tools,
            enabled_mcp_servers: enabled_mcp_servers.clone(),
            mcp_errors: HashMap::new(),
            mcp_pending: HashSet::new(),
            mcp_discovery_epoch: HashMap::new(),
            mcp_known_tools: HashMap::new(),
            tool_list_state: ToolListState::with_mcp_prefs(saved.mcp_servers.iter()),
        };
        let enabled_tools_count = tools.enabled_tools.len();
        let enabled_mcp_count = tools.enabled_mcp_servers.len();

        let date_str = system::current_date();
        let update_check = saved
            .last_update_version
            .as_ref()
            .filter(|v| update::version_gt(v, update::CURRENT_VERSION))
            .cloned()
            .map(update::UpdateCheckOutcome::Available);

        let workspace_options = system::build_workspace_options(&saved.recent_workspaces);
        let acp_server_enabled = saved.acp_server_enabled;

        let initial_model = ModelChoice::from_label(&models, &saved.selected_model);
        let initial_selected_preamble = if preamble_options.iter().any(|e| e.display == "crabot") {
            "crabot".to_string()
        } else {
            saved.selected_preamble.clone()
        };

        let prompt = PromptWorkspaceState {
            model: initial_model,
            selected_preamble: initial_selected_preamble.clone(),
            multi_model: MultiModelState::default(),
            preamble_enabled: saved.preamble_enabled,
            skills_enabled: saved.skills_enabled,
            selected_skills: saved.selected_skills.clone(),
            workspace: (saved.workspace_enabled, workspace_path.clone()),
            agents_md: (saved.agents_md_enabled, String::new()),
            agents_md_cache: HashMap::new(),
            date: (saved.date_enabled, date_str),
            preamble_options,
            skills_options,
            workspace_options,
            agents_md_exists: false,
            files: FileTreePane {
                enabled: true,
                expanded: false,
                tree: String::new(),
            },
            user_prompt: saved.user_prompt.clone(),
            workmode: WorkMode::default_mode(),
            workmode_enabled: true,
            recipe_dropdown_expanded: false,
            attachments: Vec::new(),
            drop_hover: false,
            drop_hover_at: None,
            skills_menu_expanded: false,
            workspace_menu_expanded: false,
            workspace_menu_cursor: 0,
        };

        // The first tab starts from the persisted left-pane state.
        let initial_options = PromptOptions::from_live(&prompt, &tools);

        let models_count = models.models.len();
        let right_pane_restore_width = saved.right_pane_width.max(MIN_PANE_WIDTH);
        let initial_theme = saved.theme;
        let app = Self {
            settings: saved,
            layout: LayoutState {
                right_pane_restore_width,
                window_focused: true,
                live_theme: initial_theme,
            },
            prompt,
            tools,
            conversation: ConversationState::new(initial_options),
            models,
            settings_saved,
            settings_dialog: SettingsState::default(),
            pane_sections: PaneSections::default(),
            pane_pinned: PanePinned::default(),
            running_processes: Vec::new(),
            acp: crate::acp::AcpState::new(acp_server_enabled),
            snapshot_locks: HashMap::new(),
            overlay: OverlayState {
                show_workspace_dialog: false,
                default_workspace_path: setup::default_workspace_path(),
                show_revert_all_confirm: false,
                revert_all_tab: 0,
                delete_dialog: None,
                delete_session: None,
                subtask_confirms: VecDeque::new(),
                next_subtask_confirm_id: 0,
                update_check,
                update_banner_dismissed: false,
                download_state: update::UpdateDownloadState::Idle,
            },
            quit_requested: false,
            shutdown_cleanup_done: false,
            composer_undoable_epoch: 0,
        };
        tracing::info!(
            workspace = %workspace_path.display(),
            models = models_count,
            enabled_tools = enabled_tools_count,
            enabled_mcp_server_count = enabled_mcp_count,
            "crabot boot complete"
        );
        app
    }

    fn build_boot_tasks(&mut self, mcp_servers: Vec<tools::mcp::McpServer>) -> AppTask {
        // Boot-time session list scan: show the loading placeholder until it lands.
        let workspace_path = self.prompt.workspace.1.clone();
        self.conversation.session_list_loading = !workspace_path.as_os_str().is_empty();
        let session_task = conversation::refresh_session_list(workspace_path.clone());
        let workspace_task = prompt::scan_workspace_content(workspace_path, None);
        let discover_task = mcp_servers
            .into_iter()
            .map(|server| self.tools.start_discovery(server))
            .fold(AppTask::none(), |acc, next| acc.chain(next));
        let update_task =
            if self.settings.auto_check_updates && self.overlay.visible_update().is_none() {
                AppTask::perform(update::check_for_updates(), |outcome| {
                    Message::Overlay(OverlayEvent::VersionCheckResult(outcome))
                })
            } else {
                AppTask::none()
            };
        let acp_task = if self.acp.stdio {
            crate::acp::start_stdio(self)
        } else if self.settings.acp_server_enabled {
            crate::acp::start_http(self)
        } else {
            AppTask::none()
        };
        AppTask::batch([
            session_task,
            workspace_task,
            discover_task,
            update_task,
            acp_task,
        ])
    }

    pub(crate) fn update(&mut self, msg: Message) -> AppTask {
        match msg {
            Message::Layout(event) => layout::update(self, event),
            Message::Prompt(event) => prompt::update(self, event),
            Message::Tools(event) => tool_state::update(self, event),
            Message::Conversation(event) => conversation::update(self, event),
            Message::Overlay(event) => overlay::update(self, event),
            Message::ModelSettings(event) => match event {
                ModelSettingsEvent::ModelConfig(e) => {
                    if matches!(e, model_config::Event::OpenSettings) {
                        settings::open_settings(self)
                    } else {
                        settings::handle_model_config(self, e)
                    }
                }
                ModelSettingsEvent::Settings(e) => settings::handle_event(self, e),
            },
            Message::RestartApp => {
                self.shutdown_cleanup();
                self.relaunch_current_exe();
                self.quit_requested = true;
                AppTask::none()
            }
            Message::RevertFile(path) => snapshot::revert(self, path),
            Message::RevertAll => snapshot::request_revert_all(self),
            Message::RevertDone(number, outcome) => snapshot::revert_done(self, number, outcome),
            Message::RevertAllDone(number, outcomes) => {
                snapshot::revert_all_done(self, number, outcomes)
            }
            Message::OpenDiff(path) => diff::open_diff(self, path),
            Message::DiffDone(number, outcome) => diff::diff_done(self, number, outcome),
            Message::DismissRevertError => {
                self.conversation.viewing_mut().modified_files_error = None;
                AppTask::none()
            }
            Message::TogglePaneSection(section) => {
                let expanded = match section {
                    PaneSection::ContextWindow => &mut self.pane_sections.context_window,
                    PaneSection::TokenUsage => &mut self.pane_sections.token_usage,
                    PaneSection::CalledTools => &mut self.pane_sections.called_tools,
                    PaneSection::Processes => &mut self.pane_sections.processes,
                    PaneSection::TaskQueue => &mut self.pane_sections.task_queue,
                    PaneSection::AccessedFiles => &mut self.pane_sections.accessed_files,
                    PaneSection::ModifiedFiles => &mut self.pane_sections.modified_files,
                };
                *expanded = !*expanded;
                AppTask::none()
            }
            // Refresh the cached list once per registry change; the view only reads it.
            Message::ProcessTick => {
                self.running_processes = tools::process::running_processes();
                AppTask::none()
            }
            Message::DateTick => {
                self.prompt.refresh_date();
                AppTask::none()
            }
            Message::Acp(event) => crate::acp::update(self, event),
        }
    }

    /// One-time domain cleanup run before quit, restart, or app-quit.
    pub(crate) fn shutdown_cleanup(&mut self) {
        if self.shutdown_cleanup_done {
            return;
        }
        self.shutdown_cleanup_done = true;
        self.conversation.stop();
        crate::acp::stop(self);
        self.save_settings();
        snapshot::cleanup_snapshots(self);
        tools::process::shutdown();
    }

    /// Spawn the replacement process for `RestartApp` (after cleanup/save).
    fn relaunch_current_exe(&self) {
        let workspace_path = &self.prompt.workspace.1;
        tracing::info!("restarting crabot");
        match std::env::current_exe() {
            Ok(exe) => {
                // A workspace-local exe means a dev build — relaunch via cargo.
                if !workspace_path.as_os_str().is_empty() && exe.starts_with(workspace_path) {
                    tracing::info!("relaunching via cargo run --release");
                    if let Err(e) = std::process::Command::new("cargo")
                        .args(["run", "--release"])
                        .env_remove("RUST_RECURSION_COUNT")
                        .spawn()
                    {
                        tracing::error!("failed to spawn cargo run --release: {e}");
                    }
                } else {
                    tracing::info!(exe = %exe.display(), "relaunching current executable");
                    if let Err(e) = spawn_detached(&exe, &[]) {
                        tracing::error!("failed to spawn replacement process: {e}");
                    }
                }
            }
            Err(e) => tracing::error!("cannot determine current exe for restart: {e}"),
        }
    }

    // ── Settings helpers ──────────────────────────────────────────

    /// Programmatic composer draft update; `undoable` records an undo step.
    pub(crate) fn set_composer_text(&mut self, text: String, undoable: bool) {
        self.prompt.user_prompt = text;
        if undoable {
            self.composer_undoable_epoch = self.composer_undoable_epoch.wrapping_add(1);
        }
    }

    /// Apply a chat font scale.
    pub(crate) fn set_font_scale(&mut self, scale: f32) {
        let scale = scale.clamp(FONT_SCALE_MIN, FONT_SCALE_MAX);
        self.settings.font_scale = scale;
        self.settings_dialog.font_scale = scale;
    }

    /// Select and persist-on-exit a theme preset, applying it live.
    pub(crate) fn set_theme_preset(&mut self, preset: ThemePreset) {
        self.settings.theme = preset;
        self.settings_dialog.theme = preset;
        self.layout.live_theme = preset;
    }

    /// Preview the dark or light variant of the live color family without changing the saved preset.
    pub(crate) fn set_dark(&mut self, dark: bool) {
        self.layout.live_theme = self.layout.live_theme.with_dark(dark);
    }

    /// `settings` with live UI values written back.
    fn synced_settings(&self) -> crabot::settings::Settings {
        let mut settings = self.settings.clone();
        settings.selected_model = self.prompt.model.label.clone();
        settings.selected_preamble = self.prompt.selected_preamble.clone();
        settings.selected_skills = self.prompt.selected_skills.clone();
        settings.user_prompt = self.prompt.user_prompt.clone();
        settings.preamble_enabled = self.prompt.preamble_enabled;
        settings.skills_enabled = self.prompt.skills_enabled;
        settings.workspace_enabled = self.prompt.workspace.0;
        settings.agents_md_enabled = self.prompt.agents_md.0;
        settings.date_enabled = self.prompt.date.0;
        settings.workspace = self.prompt.workspace.1.clone();
        settings.sync_tools(
            &self.tools.tool_registry,
            &self.tools.enabled_tools,
            &self.tools.enabled_mcp_servers,
        );
        let prefs = &self.tools.tool_list_state;
        for server in &self.tools.tool_registry.mcp_servers {
            let Some(setting) = settings.mcp_servers.get_mut(&server.name) else {
                continue;
            };
            prefs.save_mcp_prefs(&server.name, setting);
        }
        // stdio mode is host-driven; don't persist the toggle into settings.
        if !self.acp.stdio {
            settings.acp_server_enabled = self.acp.enabled;
        }
        settings
    }

    /// Persist settings, merging other instances' concurrent edits.
    pub(crate) fn save_settings(&mut self) {
        self.settings = self.synced_settings();
        if self.settings == self.settings_saved {
            return;
        }
        let ours = self.settings.clone();
        match self.settings.save_merged(&self.settings_saved) {
            Ok(merged) => {
                self.settings = merged.clone();
                self.apply_merged_settings(&ours, &merged);
                self.settings_saved = merged;
            }
            Err(e) => tracing::warn!("failed to save settings: {e}"),
        }
    }

    /// Re-apply runtime state for settings `merged` adopted from disk.
    fn apply_merged_settings(
        &mut self,
        ours: &crabot::settings::Settings,
        merged: &crabot::settings::Settings,
    ) {
        if merged.tool_limits != ours.tool_limits {
            tools::init_tool_limits(merged.tool_limits);
        }
        if merged.font_scale != ours.font_scale {
            self.set_font_scale(merged.font_scale);
        }
        if merged.theme != ours.theme {
            self.layout.live_theme = merged.theme;
            self.settings_dialog.theme = merged.theme;
        }
    }

    /// The viewing tab's model: its last-sent config, else the live selection.
    pub(crate) fn current_model(&self) -> Option<ModelConfig> {
        self.conversation
            .viewing()
            .session
            .model
            .clone()
            .or_else(|| self.prompt.model.resolve(&self.models))
    }

    /// Look up the currently selected model's effective config.
    pub(crate) fn selected_model_config(&self) -> Option<ModelConfig> {
        self.prompt.model.resolve(&self.models)
    }
}

/// Spawn a child that outlives crabot: nulled stdio, no console window, a new
/// Unix session, and a reaper thread so it never becomes a zombie.
pub(crate) fn spawn_detached(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&std::ffi::OsStr],
) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
