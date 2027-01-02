//! Session picker entries and month-batched listing operations.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use crabot::i18n::Lang;
use crabot::session::{
    MONTHS_PER_BATCH, list_session_months, list_session_paths, recent_months, year_month_from_id,
};
use serde::Deserialize;

use crate::app::App;

/// Translation keys for load-earlier rows.
pub(crate) const LOAD_EARLIER_LABEL: &str = "Load earlier…";
pub(crate) const LOADING_LABEL: &str = "Loading…";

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

    /// The row this entry renders as in the picker list.
    fn picker_row(&self) -> PickerRow<'_> {
        if self.is_header() {
            PickerRow::Header(self)
        } else if self.is_session() {
            PickerRow::Session(self)
        } else {
            PickerRow::Action(self)
        }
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

/// Where a session id resolves to: an open tab or a saved session file.
pub(crate) enum SessionRef {
    Tab(usize),
    File(PathBuf),
}

/// Position of the open tab for `session_id`.
pub(crate) fn tab_pos_for_session(app: &App, session_id: &str) -> Option<usize> {
    app.conversation
        .session_tabs
        .iter()
        .position(|tab| tab.session.id == session_id)
}

/// Resolve a session id to an open tab, else a saved file in `cwd` or a known workspace.
pub(crate) fn locate_session(app: &App, session_id: &str, cwd: &Path) -> Option<SessionRef> {
    if let Some(pos) = tab_pos_for_session(app, session_id) {
        return Some(SessionRef::Tab(pos));
    }
    let mut workspaces: Vec<PathBuf> = vec![cwd.to_path_buf()];
    for path in std::iter::once(&app.prompt.workspace.1)
        .chain(
            app.conversation
                .session_tabs
                .iter()
                .map(|tab| &tab.session.workspace),
        )
        .chain(app.settings.recent_workspaces.iter().map(|(path, _)| path))
    {
        if !path.as_os_str().is_empty() && !workspaces.contains(path) {
            workspaces.push(path.clone());
        }
    }
    crabot::session::find_session_file(&workspaces, session_id).map(SessionRef::File)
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

/// Remove a session entry and drop any month header left without sessions.
pub(crate) fn remove_listed_entry(list: &mut Vec<SessionEntry>, id: &str) {
    list.retain(|entry| !(entry.is_session() && entry.id == id));
    let mut entries = std::mem::take(list).into_iter().peekable();
    while let Some(entry) = entries.next() {
        if !entry.is_header() || entries.peek().is_some_and(|next| next.is_session()) {
            list.push(entry);
        }
    }
}

/// One direct row of the session picker list, in display order.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PickerRow<'a> {
    Loading,
    Header(&'a SessionEntry),
    Session(&'a SessionEntry),
    Action(&'a SessionEntry),
}

/// Rows the picker list renders, in order: the optional loading row, then one row per entry.
pub(crate) fn picker_rows(entries: &[SessionEntry], loading: bool) -> Vec<PickerRow<'_>> {
    let mut rows = Vec::with_capacity(entries.len() + usize::from(loading));
    if loading {
        rows.push(PickerRow::Loading);
    }
    rows.extend(entries.iter().map(SessionEntry::picker_row));
    rows
}

/// Scroll-list row index of the listed session with `session_id`.
pub(crate) fn picker_session_row(
    entries: &[SessionEntry],
    loading: bool,
    session_id: &str,
) -> Option<usize> {
    picker_rows(entries, loading)
        .into_iter()
        .position(|row| matches!(row, PickerRow::Session(entry) if entry.id == session_id))
}

/// First loadable session entry in the picker list.
pub(crate) fn first_session_entry(entries: &[SessionEntry]) -> Option<SessionEntry> {
    entries.iter().find(|entry| entry.is_session()).cloned()
}

/// Last loadable session entry in the picker list.
pub(crate) fn last_session_entry(entries: &[SessionEntry]) -> Option<SessionEntry> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.is_session())
        .cloned()
}

/// Selection `steps` picker rows above or below `current_id`, wrapping and skipping
/// headers, actions, and the current session.
pub(crate) fn step_session_entry(
    entries: &[SessionEntry],
    loading: bool,
    current_id: &str,
    up: bool,
    steps: usize,
) -> Option<SessionEntry> {
    let rows = picker_rows(entries, loading);
    let len = rows.len();
    if len == 0 {
        return None;
    }
    let current = rows
        .iter()
        .position(|row| matches!(row, PickerRow::Session(entry) if entry.id == current_id));
    let step = |index: usize| {
        if up {
            index.checked_sub(1).unwrap_or(len - 1)
        } else {
            (index + 1) % len
        }
    };
    let mut index = current.map_or(if up { len - 1 } else { 0 }, |mut index| {
        for _ in 0..steps.max(1) {
            index = step(index);
        }
        index
    });
    let start = index;
    loop {
        if let PickerRow::Session(entry) = rows[index]
            && current != Some(index)
        {
            return Some(entry.clone());
        }
        index = step(index);
        if index == start {
            return None;
        }
    }
}
