//! Center-pane conversation search state, matcher, and domain transitions.

use std::collections::HashSet;
use std::ops::Range;

use crabot::chat::TurnBody;
use crabot::search::matcher;
use crabot::session::{SearchHit, SearchHitKind, Session};
use regex::Regex;

use crate::app::conversation::dialog_index_for_flat_turn;
use crate::app::task::{AppTask, InputFocus, ScrollTarget, UiCommand};
use crate::app::{ConversationEvent, Message, SessionTab};

/// The active search, if any; `None` skips highlighting.
pub(crate) type SearchRef<'a> = Option<&'a SearchMatcher>;

/// Compiled case-insensitive literal search query.
#[derive(Debug)]
pub(crate) struct SearchMatcher {
    regex: Regex,
}

impl SearchMatcher {
    /// Matcher for `query`; `None` when the query is blank.
    pub(crate) fn new(query: &str) -> Option<Self> {
        Some(Self {
            regex: matcher(query)?,
        })
    }

    pub(crate) fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    /// UTF-8 byte ranges of every match in `text`.
    pub(crate) fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.regex
            .find_iter(text)
            .map(|m| m.start()..m.end())
            .collect()
    }
}

/// UI state for center-pane search.
#[derive(Debug, Default)]
pub(crate) struct SearchState {
    /// Whether the search bar is visible (toggled via Ctrl/Cmd+F).
    pub(crate) visible: bool,
    /// Current search query text.
    pub(crate) query: String,
    /// Flat turn indices matching the current query, with match kinds.
    pub(crate) results: Vec<SearchHit>,
    /// Index into `results` for the currently-highlighted match.
    pub(crate) current: usize,
    /// Compiled matcher for `query`, reused by view calls.
    matcher: Option<SearchMatcher>,
}

impl SearchState {
    /// Replace the query and clear stale search results.
    pub(crate) fn set_query(&mut self, query: String) {
        self.matcher = SearchMatcher::new(&query);
        self.query = query;
        self.results.clear();
        self.current = 0;
    }

    /// Matcher for the visible query; `None` while the bar is hidden or blank.
    pub(crate) fn matcher(&self) -> SearchRef<'_> {
        if self.visible {
            self.matcher.as_ref()
        } else {
            None
        }
    }

    /// Recompute results for the current query and return the first target.
    pub(crate) fn submit(&mut self, session: &Session) -> Option<usize> {
        self.results = session.search(&self.query);
        self.current = 0;
        self.results.first().map(|h| h.flat_idx)
    }

    /// Move the current result pointer by `delta`, wrapping around.
    pub(crate) fn navigate(&mut self, delta: i32) -> Option<usize> {
        if self.results.is_empty() {
            return None;
        }
        let len = self.results.len() as i32;
        self.current = (self.current as i32 + delta).rem_euclid(len) as usize;
        Some(self.results[self.current].flat_idx)
    }
}

/// Events emitted by the search bar UI.
#[derive(Debug, Clone)]
pub(crate) enum SearchEvent {
    ToggleSearch,
    Navigate(i32),
}

/// Handle a search event, mutating the target tab's search/dialog/turn state.
pub(crate) fn update_on(event: SearchEvent, tab: &mut SessionTab, tab_number: usize) -> AppTask {
    let state = &mut tab.search;
    let session = &tab.session;
    let expanded_dialogs = &mut tab.expanded_dialogs;
    let expanded_turns = &mut tab.expanded_turns;
    match event {
        SearchEvent::ToggleSearch => {
            state.visible = !state.visible;
            if state.visible {
                return AppTask::ui(UiCommand::focus(InputFocus::Search, Some(tab_number)));
            }
            if let Some(hit) = state.results.get(state.current) {
                let target = search_scroll_target(session, hit);
                return AppTask::ui(UiCommand::scroll(tab_number, target));
            }
        }
        SearchEvent::Navigate(delta) => {
            let target = if state.results.is_empty() {
                state.submit(session)
            } else {
                state.navigate(delta)
            };
            if let Some(target) = target {
                expand_result(
                    session,
                    expanded_dialogs,
                    expanded_turns,
                    target,
                    state.matcher(),
                );
                let scroll_target = state
                    .results
                    .get(state.current)
                    .map(|hit| search_scroll_target(session, hit))
                    .unwrap_or(ScrollTarget::RevealTurn(target));
                return AppTask::ui(UiCommand::scroll(tab_number, scroll_target));
            }
        }
    }
    AppTask::none()
}

fn search_scroll_target(session: &Session, hit: &SearchHit) -> ScrollTarget {
    if hit.kind == SearchHitKind::DialogHeader
        && let Some(di) = dialog_index_for_flat_turn(session, hit.flat_idx)
    {
        return ScrollTarget::RevealDialog(di);
    }
    ScrollTarget::RevealTurn(hit.flat_idx)
}

/// Expand the dialog and turn body for `flat_idx`, so the matching content is visible.
fn expand_result(
    session: &Session,
    expanded_dialogs: &mut HashSet<usize>,
    expanded_turns: &mut HashSet<(usize, usize)>,
    flat_idx: usize,
    search: SearchRef<'_>,
) -> bool {
    let Some(search) = search else {
        return false;
    };
    let mut remaining = flat_idx;
    for (di, dialog) in session.dialogs.iter().enumerate() {
        if remaining < dialog.turns.len() {
            let dialog_changed = expanded_dialogs.insert(di);
            let turn = &dialog.turns[remaining];
            let turn_changed = match &turn.body {
                TurnBody::Text(tc) => {
                    if tc.reasoning.is_some() {
                        expanded_turns.remove(&(flat_idx, 0))
                    } else {
                        false
                    }
                }
                TurnBody::Tool(trs) => {
                    let mut changed = false;
                    for (idx, tr) in trs.iter().enumerate() {
                        let matched = search.is_match(&format!("Tool - {}", tr.name))
                            || search.is_match(&tr.args.to_string())
                            || match &tr.result {
                                Ok(s) => search.is_match(s),
                                Err(e) => search.is_match(e),
                            };
                        if matched && expanded_turns.insert((flat_idx, idx)) {
                            changed = true;
                        }
                    }
                    changed
                }
                TurnBody::Temp(_) | TurnBody::Attachment(_) => false,
            };
            return dialog_changed || turn_changed;
        }
        remaining -= dialog.turns.len();
    }
    false
}

/// Message posted by search-bar controls.
pub(crate) fn search_msg(event: SearchEvent) -> Message {
    Message::Conversation(ConversationEvent::SearchEvent(event))
}
