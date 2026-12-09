use std::cell::{Ref, RefCell};
use std::collections::HashSet;

use iced::Task;
use iced::widget::Id;
use iced::widget::{button, container, row, text, text_input};
use iced::{Alignment, Element, Length, Widget as _};

use super::search_highlight::{SearchMatcher, SearchRef};
use super::styles::{bordered_bar_style, icon_button_style};
use super::theme::color_muted;

use crate::ConversationEvent;
use crate::app::SessionTab;
use crate::views::{SEARCH_INPUT, measure_turn_offsets, scroll_to};
use crabot::chat::TurnBody;
use crabot::i18n::Lang;
use crabot::session::{SearchHit, Session};

/// UI state and widget bookkeeping for center-pane search.
#[derive(Debug)]
pub(crate) struct SearchState {
    /// Whether the search bar is visible (toggled via Ctrl+F).
    pub(crate) visible: bool,
    /// Current search query text.
    pub(crate) query: String,
    /// Flat turn indices matching the current query, with match kinds.
    pub(crate) results: Vec<SearchHit>,
    /// Index into `results` for the currently-highlighted match.
    pub(crate) current: usize,
    /// Compiled matcher for `query`, reused by every view call.
    matcher: Option<SearchMatcher>,
    /// Cached y-offsets for each turn in the scrollable content (pixels).
    /// Indexed by flat turn index. Invalidated when the view changes.
    turn_offsets: Vec<f32>,
    /// Pre-built widget IDs for each turn (flat turn index -> widget ID).
    /// Built once when the turn count changes, cloned cheaply in the view.
    turn_ids: RefCell<Vec<Id>>,
    /// Monotonic counter for in-flight `measure_and_scroll` calls.
    /// Stale results (from earlier clicks) are discarded on arrival.
    measure_generation: u64,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            visible: false,
            query: String::new(),
            results: Vec::new(),
            current: 0,
            matcher: None,
            turn_offsets: Vec::new(),
            turn_ids: RefCell::new(Vec::new()),
            measure_generation: 0,
        }
    }
}

impl SearchState {
    /// Clear cached layout measurements after content/layout changes.
    ///
    /// Bumps `measure_generation` so any in-flight measurement task that was
    /// started against the old layout is discarded when its result arrives.
    pub(crate) fn invalidate_offsets(&mut self) {
        self.turn_offsets.clear();
        self.measure_generation += 1;
    }

    /// Replace the query and clear stale search results.
    pub(crate) fn set_query(&mut self, query: String) {
        self.matcher = SearchMatcher::new(&query);
        self.query = query;
        self.results.clear();
        self.current = 0;
    }

    /// Matcher for the visible query; `None` while the bar is hidden.
    pub(super) fn matcher(&self) -> SearchRef<'_> {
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

    /// Scroll to a turn using stored offsets. Callers must ensure offsets have been measured.
    pub(crate) fn scroll_to_target(&self, target: usize) -> Option<Task<ConversationEvent>> {
        self.turn_offsets
            .get(target)
            .copied()
            .map(|y| scroll_to(Some(y)).discard())
    }

    /// Store measured offsets if they are from the latest measurement task.
    pub(crate) fn handle_offsets(&mut self, generation: u64, offsets: Vec<f32>) {
        if generation == self.measure_generation {
            self.turn_offsets = offsets;
        }
    }

    /// Ensure `turn_ids` matches the current turn count: truncate stale IDs
    /// beyond `total` and append new IDs as needed. Existing IDs keep their
    /// identity so cached offsets stay valid.
    pub(crate) fn ensure_turn_ids(&self, total: usize) {
        let mut ids = self.turn_ids.borrow_mut();
        if ids.len() > total {
            ids.truncate(total);
        } else if ids.len() < total {
            let start = ids.len();
            ids.extend((start..total).map(|_| Id::unique()));
        }
    }

    /// Borrow current turn IDs for view construction.
    pub(crate) fn turn_ids(&self) -> Ref<'_, Vec<Id>> {
        self.turn_ids.borrow()
    }

    /// Measure all turn offsets, cache them, and scroll to `target`.
    ///
    /// `tab_number` tags the async result so the handler can discard it
    /// if the user has already switched to a different tab.
    pub(crate) fn measure_and_scroll(
        &mut self,
        tab_number: usize,
        total: usize,
        target: usize,
    ) -> Task<ConversationEvent> {
        self.ensure_turn_ids(total);
        self.measure_generation += 1;
        let generation = self.measure_generation;
        let turn_ids = self.turn_ids.borrow().clone();
        measure_turn_offsets(turn_ids).then(move |offsets| {
            let y = offsets.get(target).copied();
            Task::done(ConversationEvent::TurnOffsetsMeasured(
                tab_number, generation, offsets, y,
            ))
        })
    }
}

/// Events emitted by the search bar UI.
#[derive(Debug, Clone)]
pub(crate) enum SearchEvent {
    ToggleSearch,
    QueryChanged(String),
    Navigate(i32),
}

/// Handle a search event, mutating the target tab's search/dialog/turn state.
pub(crate) fn update_on(
    event: SearchEvent,
    tab: &mut SessionTab,
    tab_number: usize,
) -> Task<ConversationEvent> {
    let state = &mut tab.search;
    let session = &tab.session;
    let expanded_dialogs = &mut tab.expanded_dialogs;
    let expanded_turns = &mut tab.expanded_turns;
    match event {
        SearchEvent::ToggleSearch => {
            state.visible = !state.visible;
            if state.visible {
                return iced::widget::operation::focus(SEARCH_INPUT.clone());
            }
            // Re-measure after the re-render and keep the current match in view.
            if let Some(target) = state.results.get(state.current).map(|h| h.flat_idx) {
                let total = session.total_turns();
                return state.measure_and_scroll(tab_number, total, target);
            }
        }
        SearchEvent::QueryChanged(q) => {
            state.set_query(q);
        }
        SearchEvent::Navigate(delta) => {
            // With no results yet (e.g. right after typing), first run the search
            // and jump to the first match; afterwards, move to the next/previous.
            let target = if state.results.is_empty() {
                state.submit(session)
            } else {
                state.navigate(delta)
            };
            if let Some(target) = target {
                // Header hits land on the dialog's first turn; expand it so the
                // target can be measured.
                let changed = expand_result(
                    session,
                    expanded_dialogs,
                    expanded_turns,
                    target,
                    state.matcher(),
                );
                if !changed && let Some(task) = state.scroll_to_target(target) {
                    return task;
                }
                let total = session.total_turns();
                return state.measure_and_scroll(tab_number, total, target);
            }
        }
    }
    Task::none()
}

/// Expand the dialog and turn body for `flat_idx`, so the matching content is
/// visible. Only matching tool items are expanded; returns `true` on change.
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
                        // `expanded_turns` tracks collapsed reasoning; remove to expand.
                        expanded_turns.remove(&(flat_idx, 0))
                    } else {
                        false
                    }
                }
                TurnBody::Tool(trs) => {
                    // `expanded_turns` tracks expanded tool items; insert matching items.
                    // The "Tool - {name}" badge is matched too, so queries like
                    // "Tool - read" find and expand the right tool items.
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
                TurnBody::Temp(_) => false,
                TurnBody::Attachment(_) => false,
            };
            return dialog_changed || turn_changed;
        }
        remaining -= dialog.turns.len();
    }
    false
}

/// Search bar widget displayed between the session header and the scrollable content.
pub(crate) fn view<'a>(
    query: &'a str,
    results: &[SearchHit],
    current: usize,
    lang: Lang,
) -> Element<'a, SearchEvent> {
    let total = results.len();
    let label = if query.is_empty() {
        String::new()
    } else if total == 0 {
        "0/0".to_string()
    } else {
        format!("{}/{}", current + 1, total)
    };

    let input = text_input(lang.tr("Search…"), query)
        .id(SEARCH_INPUT.clone())
        .on_input(SearchEvent::QueryChanged)
        .on_submit(SearchEvent::Navigate(1))
        .padding([4, 8])
        .size(13.0);

    let label_text = if !label.is_empty() {
        text(label).size(12.0).color(color_muted())
    } else {
        text("").size(12.0)
    };

    let prev_btn = button(text("▲").size(11.0))
        .on_press(SearchEvent::Navigate(-1))
        .padding([2, 6])
        .style(icon_button_style);

    let next_btn = button(text("▼").size(11.0))
        .on_press(SearchEvent::Navigate(1))
        .padding([2, 6])
        .style(icon_button_style);

    let close_btn = button(text("✕").size(12.0))
        .on_press(SearchEvent::ToggleSearch)
        .padding([2, 6])
        .style(icon_button_style);

    container(
        row![
            text("🔍").size(12.0),
            input.width(Length::Fill),
            label_text,
            prev_btn,
            next_btn,
            close_btn,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 10])
    .style(bordered_bar_style)
    .boxed()
}
