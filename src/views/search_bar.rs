//! Center-pane search bar state, domain updates, and GPUI view.

use std::collections::HashSet;

use gpui_kit::base::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::task::{AppTask, InputFocus, ScrollTarget, UiCommand};
use crate::app::{ConversationEvent, Message, SessionTab};
use crate::app_view::{Bindings, FieldKey};
use crate::widgets::on_message;

use super::search_highlight::{SearchMatcher, SearchRef};
use crabot::chat::TurnBody;
use crabot::i18n::Lang;
use crabot::session::{SearchHit, SearchHitKind, Session};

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
        && let Some(di) = super::center_pane::dialog_index_for_flat_turn(session, hit.flat_idx)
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

fn search_msg(event: SearchEvent) -> Message {
    Message::Conversation(ConversationEvent::SearchEvent(event))
}

/// Search bar displayed between the session header and the conversation list.
pub(crate) fn search_bar_view(
    query: &str,
    results: &[SearchHit],
    current: usize,
    lang: Lang,
    root: &WeakEntity<crate::app_view::AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let total = results.len();
    let label = if query.is_empty() {
        String::new()
    } else if total == 0 {
        "0/0".to_string()
    } else {
        format!("{}/{}", current + 1, total)
    };

    let mut bar = h_flex()
        .w_full()
        .p_2()
        .gap_2()
        .items_center()
        .child(Icon::from(IconName::Search).size(px(14.0)));

    if let Some(input_state) = bindings.input(&FieldKey::Search) {
        bar = bar.child(
            div().flex_1().min_w_0().child(
                Input::new(&input_state)
                    .small()
                    .aria_label(lang.tr("Search…")),
            ),
        );
    }

    if !label.is_empty() {
        bar = bar.child(gpui_kit::component::label::Label::new(label).text_size(px(12.0)));
    }

    let prev = Button::new("search-prev")
        .icon(IconName::ChevronUp)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Previous match"))
        .tooltip(lang.tr("Previous match"))
        .on_click(on_message(root, search_msg(SearchEvent::Navigate(-1))));
    let next = Button::new("search-next")
        .icon(IconName::ChevronDown)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Next match"))
        .tooltip(lang.tr("Next match"))
        .on_click(on_message(root, search_msg(SearchEvent::Navigate(1))));
    let close = Button::new("search-close")
        .icon(IconName::Close)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Close search"))
        .tooltip(lang.tr("Close search"))
        .on_click(on_message(root, search_msg(SearchEvent::ToggleSearch)));

    bar.child(prev).child(next).child(close).into_any_element()
}
