use crabot::i18n::Lang;
use crabot::session::{
    MONTHS_PER_BATCH, list_session_months, list_session_paths, recent_months, year_month_from_id,
};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, ClickEvent, FontWeight, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};
use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crate::app::{ConversationEvent, Message};
use crate::app_view::AppView;
use crate::views::theme::input_background;
use crate::widgets::{always_scrollbar, dispatch_deferred, keyed_scroll_handle};
use gpui_kit::InteractiveElement as _;

/// Translation keys for load-earlier rows.
const LOAD_EARLIER_LABEL: &str = "Load earlier…";
const LOADING_LABEL: &str = "Loading…";

/// Padding between the session menu edge and its rows. The scroll area spans
/// the full menu so its scrollbar hugs the edge.
const MENU_PADDING: f32 = 4.0;
/// Maximum menu height before the session list scrolls, padding included.
const MENU_MAX_HEIGHT: f32 = 360.0 + MENU_PADDING * 2.0;

/// What a [`SessionEntry`] row represents.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SessionEntryKind {
    /// A real session file.
    Session,
    /// A non-selectable year-month header.
    Header,
    /// Trailing action loading months older than `before`.
    LoadEarlier { before: String },
    /// Non-selectable stand-in for [`SessionEntryKind::LoadEarlier`] while its scan runs.
    LoadingEarlier { before: String },
}

/// Lightweight session metadata for dropdown listing.
#[derive(Debug, Clone)]
pub(crate) struct SessionEntry {
    pub id: String,
    pub title: String,
    pub path: PathBuf,
    /// Year-month label derived from the session id (e.g. "2026-07").
    pub year_month: String,
    kind: SessionEntryKind,
}

impl SessionEntry {
    pub(crate) fn is_session(&self) -> bool {
        matches!(self.kind, SessionEntryKind::Session)
    }

    pub(crate) fn is_header(&self) -> bool {
        matches!(self.kind, SessionEntryKind::Header)
    }

    pub(crate) fn is_loading_earlier(&self) -> bool {
        matches!(self.kind, SessionEntryKind::LoadingEarlier { .. })
    }

    /// Whether the row is the trailing load-earlier action (pending or not).
    fn is_action(&self) -> bool {
        self.action_before().is_some()
    }

    /// Exclusive cutoff month of a clickable load-earlier action.
    pub(crate) fn load_before(&self) -> Option<&str> {
        match &self.kind {
            SessionEntryKind::LoadEarlier { before } => Some(before),
            _ => None,
        }
    }

    /// Exclusive cutoff month of either action kind.
    pub(crate) fn action_before(&self) -> Option<&str> {
        match &self.kind {
            SessionEntryKind::LoadEarlier { before }
            | SessionEntryKind::LoadingEarlier { before } => Some(before),
            _ => None,
        }
    }

    /// Empty row shared by headers and actions.
    fn row(title: String, year_month: String, kind: SessionEntryKind) -> Self {
        Self {
            id: String::new(),
            title,
            path: PathBuf::new(),
            year_month,
            kind,
        }
    }

    /// Create a year-month header entry.
    fn header(label: &str) -> Self {
        let label = label.to_string();
        Self::row(label.clone(), label, SessionEntryKind::Header)
    }

    /// Trailing action; the title is a key relabeled on arrival.
    pub(crate) fn load_earlier(before: &str) -> Self {
        Self::row(
            LOAD_EARLIER_LABEL.to_string(),
            String::new(),
            SessionEntryKind::LoadEarlier {
                before: before.to_string(),
            },
        )
    }

    /// Non-selectable row shown while an older-month scan runs.
    fn loading_earlier(before: &str, lang: Lang) -> Self {
        Self::row(
            lang.tr(LOADING_LABEL).to_string(),
            String::new(),
            SessionEntryKind::LoadingEarlier {
                before: before.to_string(),
            },
        )
    }

    /// Create a session entry; the year-month derives from the id.
    pub(crate) fn session(id: String, title: String, path: PathBuf) -> Self {
        Self {
            year_month: year_month_from_id(&id),
            id,
            title,
            path,
            kind: SessionEntryKind::Session,
        }
    }

    /// Build an entry from a saved session; `None` when its file is not on disk yet.
    pub(crate) fn from_session(session: &crabot::session::Session) -> Option<Self> {
        let path = session.save_path()?;
        path.is_file()
            .then(|| Self::session(session.id.clone(), session.title.clone(), path))
    }
}

impl std::fmt::Display for SessionEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            SessionEntryKind::Session if self.title.is_empty() => write!(f, "{}", self.id),
            SessionEntryKind::Session => write!(f, "{} — {}", self.id, self.title),
            SessionEntryKind::Header
            | SessionEntryKind::LoadEarlier { .. }
            | SessionEntryKind::LoadingEarlier { .. } => write!(f, "{}", self.title),
        }
    }
}

impl PartialEq for SessionEntry {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.kind == other.kind
    }
}

fn session_click(
    root: &WeakEntity<AppView>,
    msgs: Vec<Message>,
) -> impl Fn(&ClickEvent, &mut Window, &mut GpuiApp) + 'static {
    let root = root.clone();
    move |_, window, cx| dispatch_deferred(&root, window, cx, msgs.clone())
}

/// Truncated 14px label shared by the session menu rows.
fn row_label(text: String) -> gpui_kit::Div {
    div().w_full().min_w_0().truncate().child(
        Label::new(text)
            .text_size(px(14.0))
            .line_height(gpui_kit::relative(1.375)),
    )
}

pub(crate) fn session_picker_view(
    session_options: &[SessionEntry],
    current_session_id: &str,
    loading: bool,
    open: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let trigger_label = if loading {
        lang.tr(LOADING_LABEL).to_string()
    } else if let Some(entry) = session_options
        .iter()
        .find(|e| e.is_session() && e.id == current_session_id)
    {
        if entry.title.is_empty() {
            entry.id.clone()
        } else {
            entry.title.clone()
        }
    } else {
        lang.tr("New session").to_string()
    };

    let open_root = root.clone();
    let entries = session_options.to_vec();
    let current_id = current_session_id.to_string();
    let content_root = root.clone();

    let popover = Popover::new("session-picker-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(1.0))
        .p(px(0.0))
        .w(px(600.0))
        .open(open)
        .on_open_change(
            move |is_open: &bool, window: &mut Window, cx: &mut GpuiApp| {
                dispatch_deferred(
                    &open_root,
                    window,
                    cx,
                    vec![Message::Conversation(
                        ConversationEvent::SessionMenuOpenChanged(*is_open),
                    )],
                );
            },
        )
        .trigger(
            Button::new("session-picker-trigger")
                .small()
                .w_full()
                .h(px(30.0))
                .text_size(px(14.0))
                .bg(input_background(cx))
                .dropdown_caret(true)
                .border_1()
                .border_color(cx.theme().border)
                .label(trigger_label),
        )
        .content(move |_, window, cx| -> AnyElement {
            // The keyed state drops on close, so reopening starts at the top.
            let scroll_handle =
                keyed_scroll_handle(window, cx, ("session-popover-scroll-state", 0u64));

            let mut list_col = v_flex().w_full().gap_1();
            if loading {
                list_col = list_col.child(
                    div()
                        .p_2()
                        .child(Label::new(lang.tr(LOADING_LABEL).to_string())),
                );
            }
            for entry in &entries {
                if entry.is_header() {
                    list_col = list_col.child(
                        div().w_full().px_2().py_1().child(
                            Label::new(entry.title.clone())
                                .id(format!("session-month-{}", entry.year_month))
                                .text_size(px(14.0))
                                .font_weight(FontWeight::BOLD),
                        ),
                    );
                } else if entry.is_session() {
                    let label = if entry.title.is_empty() {
                        entry.id.clone()
                    } else {
                        format!("{} — {}", entry.id, entry.title)
                    };
                    list_col = list_col.child(
                        ListItem::new(format!("session-item-{}", entry.id))
                            .w_full()
                            .min_w_0()
                            .selected(entry.id == current_id)
                            .child(row_label(label))
                            .on_click(session_click(
                                &content_root,
                                vec![
                                    Message::Conversation(ConversationEvent::LoadSession(
                                        entry.clone(),
                                    )),
                                    Message::Conversation(
                                        ConversationEvent::SessionMenuOpenChanged(false),
                                    ),
                                ],
                            )),
                    );
                } else {
                    // The trailing load-earlier action is a regular scrolling row.
                    let loading_row = entry.is_loading_earlier();
                    let text = if loading_row {
                        lang.tr(LOADING_LABEL)
                    } else {
                        lang.tr(LOAD_EARLIER_LABEL)
                    };
                    let mut item = ListItem::new("session-load-earlier")
                        .w_full()
                        .min_w_0()
                        .disabled(loading_row)
                        .child(row_label(text.to_string()));
                    if let Some(before) = entry.load_before() {
                        item = item.on_click(session_click(
                            &content_root,
                            vec![Message::Conversation(
                                ConversationEvent::LoadEarlierSessions(before.to_string()),
                            )],
                        ));
                    }
                    list_col = list_col.child(item);
                }
            }

            div()
                .relative()
                .w_full()
                .child(
                    div()
                        .id("session-popover-list")
                        .max_h(px(MENU_MAX_HEIGHT))
                        .w_full()
                        .px(px(MENU_PADDING))
                        .py(px(MENU_PADDING))
                        .child(list_col)
                        .overflow_y_scroll()
                        .track_scroll(&scroll_handle),
                )
                .child(div().absolute().inset_0().child(always_scrollbar(
                    &scroll_handle,
                    "session-popover-scrollbar",
                    ScrollbarAxis::Vertical,
                )))
                .into_any_element()
        });

    h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            Label::new(lang.tr("Session").to_string())
                .font_weight(FontWeight::BOLD)
                .text_size(px(14.0))
                .line_height(gpui_kit::relative(1.375)),
        )
        .child(div().flex_1().min_w_0().child(popover))
        .child(
            Button::new("session-new-btn")
                .primary()
                .small()
                .h(px(28.0))
                .px(px(10.0))
                .text_size(px(13.0))
                .label(lang.tr("New").to_string())
                .on_click(session_click(
                    root,
                    vec![Message::Conversation(ConversationEvent::NewSession)],
                )),
        )
        .into_any_element()
}

/// Only the fields needed for the dropdown; serde skips the rest.
#[derive(Deserialize)]
struct SessionMeta {
    id: String,
    #[serde(default)]
    title: String,
}

/// Read just the `SessionMeta` from the first line of a session JSONL file.
fn read_meta(path: &Path) -> Option<SessionMeta> {
    let file = std::fs::File::open(path).ok()?;
    let mut first = String::new();
    BufReader::new(file).read_line(&mut first).ok()?;
    serde_json::from_str(&first).ok()
}

/// Session entries for `months`, newest first, deduplicated by id.
fn sessions_in_months(workspace: &Path, months: &[String]) -> Vec<SessionEntry> {
    let mut entries: Vec<SessionEntry> = months
        .iter()
        .flat_map(|month| list_session_paths(workspace, Some(month)))
        .filter_map(|path| {
            let meta = read_meta(&path)?;
            Some(SessionEntry::session(meta.id, meta.title, path))
        })
        .collect();
    entries.sort_by(|a, b| b.id.cmp(&a.id));
    entries.dedup_by(|a, b| a.id == b.id);
    entries
}

/// Insert a year-month header before each group of id-sorted entries.
fn group_entries(entries: Vec<SessionEntry>) -> Vec<SessionEntry> {
    let mut grouped = Vec::with_capacity(entries.len() + 4);
    let mut last_ym = String::new();
    for entry in entries {
        if entry.year_month != last_ym {
            grouped.push(SessionEntry::header(&entry.year_month));
            last_ym.clone_from(&entry.year_month);
        }
        grouped.push(entry);
    }
    grouped
}

/// Existing month directories strictly older than `before`, newest first.
fn older_months(workspace: &Path, before: &str) -> Vec<String> {
    list_session_months(workspace)
        .into_iter()
        .filter(|month| month.as_str() < before)
        .collect()
}

/// List the initial month batch plus a "Load earlier…" action while older months exist.
pub(crate) fn list_entries(workspace: &Path) -> Vec<SessionEntry> {
    let months = recent_months(MONTHS_PER_BATCH);
    let mut grouped = group_entries(sessions_in_months(workspace, &months));
    if let Some(cutoff) = months.last()
        && !older_months(workspace, cutoff).is_empty()
    {
        grouped.push(SessionEntry::load_earlier(cutoff));
    }
    grouped
}

/// Result of an older-month scan, appended by the UI thread.
#[derive(Debug, Clone)]
pub(crate) struct OlderSessions {
    /// Cutoff month of the action that requested this batch.
    pub(crate) before: String,
    /// Ungrouped session entries, newest first.
    pub(crate) sessions: Vec<SessionEntry>,
    /// Cutoff for a follow-up action when older months remain.
    pub(crate) next_before: Option<String>,
}

/// Load the next batch of months older than `before`.
pub(crate) fn fetch_older_entries(workspace: &Path, before: &str) -> OlderSessions {
    let older = older_months(workspace, before);
    let (batch, rest) = older.split_at(older.len().min(MONTHS_PER_BATCH));
    let next_before = if rest.is_empty() {
        None
    } else {
        batch.last().cloned()
    };
    OlderSessions {
        before: before.to_string(),
        sessions: sessions_in_months(workspace, batch),
        next_before,
    }
}

/// Append an older batch, ignoring stale results.
pub(crate) fn append_older_entries(
    list: &mut Vec<SessionEntry>,
    batch: &OlderSessions,
    lang: Lang,
) {
    if !list
        .iter()
        .any(|entry| entry.action_before() == Some(batch.before.as_str()))
    {
        return;
    }
    list.retain(|entry| !entry.is_action());
    for entry in &batch.sessions {
        insert_listed_entry(list, entry.clone());
    }
    if let Some(next) = &batch.next_before {
        list.push(SessionEntry::load_earlier(next));
    }
    relabel_actions(list, lang);
}

/// Swap the matching `LoadEarlier` row for a loading row while its scan runs.
/// Returns `false` when the row is gone or already loading.
pub(crate) fn mark_loading(list: &mut [SessionEntry], before: &str, lang: Lang) -> bool {
    let Some(index) = list
        .iter()
        .position(|entry| entry.load_before() == Some(before))
    else {
        return false;
    };
    list[index] = SessionEntry::loading_earlier(before, lang);
    true
}

/// Swap a loading row back to its clickable action, e.g. after a failed scan.
pub(crate) fn restore_load_earlier(list: &mut [SessionEntry], lang: Lang) {
    for entry in list.iter_mut() {
        if let SessionEntryKind::LoadingEarlier { before } = &mut entry.kind {
            let before = std::mem::take(before);
            entry.kind = SessionEntryKind::LoadEarlier { before };
        }
    }
    relabel_actions(list, lang);
}

/// Update load-earlier labels after a language switch.
pub(crate) fn relabel_actions(entries: &mut [SessionEntry], lang: Lang) {
    for entry in entries.iter_mut() {
        match &entry.kind {
            SessionEntryKind::LoadEarlier { .. } => {
                entry.title = lang.tr(LOAD_EARLIER_LABEL).to_string();
            }
            SessionEntryKind::LoadingEarlier { .. } => {
                entry.title = lang.tr(LOADING_LABEL).to_string();
            }
            _ => {}
        }
    }
}

/// Insert an entry into its year-month group, creating the group in order if missing.
pub(crate) fn insert_listed_entry(list: &mut Vec<SessionEntry>, entry: SessionEntry) {
    if list.contains(&entry) {
        return;
    }
    let Some(header) = list
        .iter()
        .position(|e| e.is_header() && e.year_month == entry.year_month)
    else {
        let pos = list
            .iter()
            .position(|e| e.is_header() && e.year_month < entry.year_month)
            .or_else(|| list.iter().position(SessionEntry::is_action))
            .unwrap_or(list.len());
        list.insert(pos, SessionEntry::header(&entry.year_month));
        list.insert(pos + 1, entry);
        return;
    };
    let end = list[header + 1..]
        .iter()
        .position(|e| e.is_header())
        .map_or(list.len(), |off| header + 1 + off);
    let pos = list[header + 1..end]
        .iter()
        .position(|e| e.id < entry.id)
        .map_or(end, |off| header + 1 + off);
    list.insert(pos, entry);
}
