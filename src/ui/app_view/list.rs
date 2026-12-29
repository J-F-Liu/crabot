//! Per-tab virtual conversation list (`gpui::list`) row model and scroll sync.

use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use genai::chat::ChatRole;
use gpui_kit::component::button::Button;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, Context, FollowMode, InteractiveElement as _, IntoElement as _, ListAlignment,
    ListOffset, ListState, ParentElement as _, Pixels, Styled as _, div, list, px,
};

use crate::app::conversation::dialog_index_for_flat_turn;
use crate::app::session_state::is_assistant_content_turn;
use crate::app::task::ScrollTarget;
use crate::app::{App, SessionTab};
use crate::ui::panes::center_pane;
use crate::ui::widgets::on_message;
use crabot::chat::{TextContent, Turn, TurnBody, streaming_tool_ids};
use crabot::session::SearchHitKind;

use super::AppView;

static NEXT_ROW_KEY: AtomicU64 = AtomicU64::new(1);

fn next_row_key() -> u64 {
    NEXT_ROW_KEY.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowKind {
    DialogHeader,
    Turn,
}

/// Which tabs need row-plan reconciliation for a dispatched message batch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ListDirty {
    #[default]
    None,
    Tab(usize),
    All,
}

impl ListDirty {
    pub(crate) fn merge(&mut self, other: Self) {
        *self = match (*self, other) {
            (Self::All, _) | (_, Self::All) => Self::All,
            (Self::None, other) => other,
            (this, Self::None) => this,
            (Self::Tab(a), Self::Tab(b)) if a == b => Self::Tab(a),
            (Self::Tab(_), Self::Tab(_)) => Self::All,
        };
    }

    fn contains(self, tab_number: usize) -> bool {
        match self {
            Self::None => false,
            Self::Tab(number) => number == tab_number,
            Self::All => true,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RowMeta {
    pub kind: RowKind,
    pub key: u64,
    pub identity: u64,
    pub fingerprint: u64,
    pub dialog_index: usize,
    /// Index of the turn within its dialog (`usize::MAX` for headers).
    pub turn_in_dialog: usize,
    /// Global flat turn index for turns; first flat turn of the dialog for headers.
    pub flat_turn: usize,
}

pub(crate) struct TabListRows {
    pub session_epoch: u64,
    pub rows: Vec<RowMeta>,
    pub row_for_flat_turn: Vec<Option<usize>>,
    pub dialog_header_rows: Vec<usize>,
}

impl TabListRows {
    fn empty(session_epoch: u64) -> Self {
        Self {
            session_epoch,
            rows: Vec::new(),
            row_for_flat_turn: Vec::new(),
            dialog_header_rows: Vec::new(),
        }
    }
}

pub(crate) struct TabListUi {
    pub list_state: ListState,
    pub rows: Rc<RefCell<TabListRows>>,
    pub markdown_slots: center_pane::SharedMarkdownSlots,
    pub content_reveal: center_pane::SharedContentReveal,
}

fn hash_of(parts: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn text_sig(s: &str) -> (usize, u64, u64) {
    let bytes = s.as_bytes();
    let head_end = bytes.len().min(24);
    let tail_start = bytes.len().saturating_sub(32);
    (
        s.len(),
        hash_of(&bytes[..head_end]),
        hash_of(&bytes[tail_start..]),
    )
}

/// Fingerprint of a text body's rendered source: Markdown when rendered, else raw text.
fn body_sig(text: &str, md: Option<&str>, source_shown: bool) -> (usize, u64, u64) {
    text_sig(match md {
        Some(md) if !source_shown => md,
        _ => text,
    })
}

fn text_fingerprint(tc: &TextContent, flat_turn: usize, tab: &SessionTab) -> u64 {
    let content_source = tab
        .markdown_source_turns
        .contains(&(flat_turn, crate::app::SourceBody::Content));
    let reasoning_source = tab
        .markdown_source_turns
        .contains(&(flat_turn, crate::app::SourceBody::Reasoning));
    let (reasoning_len, reasoning_tail) = tc.reasoning.as_deref().map_or((0, 0), |text| {
        let (len, _, tail) = body_sig(text, tc.reasoning_markdown(), reasoning_source);
        (len, tail)
    });
    hash_of((
        body_sig(&tc.content, tc.content_markdown(), content_source),
        reasoning_len,
        reasoning_tail,
        tc.content_plain,
        tc.reasoning_plain,
        !tab.expanded_turns.contains(&(flat_turn, 0)),
        content_source,
        reasoning_source,
    ))
}

fn build_row_plan(tab: &SessionTab) -> (Vec<RowMeta>, Vec<Option<usize>>, Vec<usize>) {
    let mut rows = Vec::new();
    let total_turns = tab.session.total_turns();
    let mut row_for_flat_turn = vec![None; total_turns];
    let mut dialog_header_rows = Vec::with_capacity(tab.session.dialogs.len());
    let mut flat_base = 0usize;

    for (di, dialog) in tab.session.dialogs.iter().enumerate() {
        let expanded = tab.expanded_dialogs.contains(&di);
        let header_fp = hash_of((
            expanded,
            dialog.title.as_str(),
            dialog.turns.len(),
            dialog.mode.map(|m| m.name),
            tab.search.query.len(),
        ));
        dialog_header_rows.push(rows.len());
        rows.push(RowMeta {
            kind: RowKind::DialogHeader,
            key: next_row_key(),
            identity: hash_of(("dialog-header", di, &dialog.title)),
            fingerprint: header_fp,
            dialog_index: di,
            turn_in_dialog: usize::MAX,
            flat_turn: flat_base,
        });

        // Only dialogs with pending Temp turns need streaming-id lookups for visibility
        // and fingerprints; avoid allocating HashSets for historical dialogs.
        let streaming_ids = if dialog
            .turns
            .iter()
            .any(|turn| matches!(turn.body, TurnBody::Temp(_)))
        {
            streaming_tool_ids(dialog)
        } else {
            HashSet::new()
        };
        for (ti, turn) in dialog.turns.iter().enumerate() {
            let flat_turn = flat_base + ti;
            let visible = expanded && turn_row_visible(turn, &streaming_ids);
            if !visible {
                continue;
            }
            let row_ix = rows.len();
            row_for_flat_turn[flat_turn] = Some(row_ix);
            rows.push(RowMeta {
                kind: RowKind::Turn,
                key: next_row_key(),
                identity: turn_identity(di, ti, turn),
                fingerprint: turn_fingerprint(tab, turn, flat_turn, &streaming_ids),
                dialog_index: di,
                turn_in_dialog: ti,
                flat_turn,
            });
        }
        flat_base += dialog.turns.len();
    }

    (rows, row_for_flat_turn, dialog_header_rows)
}

fn turn_row_visible(turn: &Turn, streaming_ids: &HashSet<&str>) -> bool {
    match &turn.body {
        TurnBody::Tool(trs) => !trs.is_empty(),
        TurnBody::Temp(calls) => calls.iter().any(|call| {
            call.call_id
                .as_deref()
                .is_none_or(|id| !streaming_ids.contains(id))
        }),
        TurnBody::Text(_) | TurnBody::Attachment(_) => true,
    }
}

fn turn_identity(dialog_index: usize, turn_in_dialog: usize, turn: &Turn) -> u64 {
    let kind_tag = match &turn.body {
        TurnBody::Text(_) => 0u8,
        TurnBody::Tool(_) => 1u8,
        TurnBody::Temp(_) => 2u8,
        TurnBody::Attachment(_) => 3u8,
    };
    let role_tag = match &turn.role {
        ChatRole::User => 0u8,
        ChatRole::Assistant => 1u8,
        ChatRole::Tool => 2u8,
        _ => 3u8,
    };
    // Position within the dialog is stable while turns stream or dialogs expand;
    // display timestamps only have second resolution and collide for rapid turns.
    hash_of((dialog_index, turn_in_dialog, role_tag, kind_tag))
}

/// Bounded, allocation-free digest of tool arguments for row fingerprints.
/// Full `Hash` over `serde_json::Value` hashes every argument string byte on every
/// stream chunk, which is costly for large `write`/`edit` payloads.
fn args_summary_hash(value: &serde_json::Value) -> u64 {
    fn feed(v: &serde_json::Value, h: &mut std::collections::hash_map::DefaultHasher) {
        match v {
            serde_json::Value::Null => 0u8.hash(h),
            serde_json::Value::Bool(b) => {
                1u8.hash(h);
                b.hash(h);
            }
            serde_json::Value::Number(n) => {
                2u8.hash(h);
                if let Some(u) = n.as_u64() {
                    0u8.hash(h);
                    u.hash(h);
                } else if let Some(i) = n.as_i64() {
                    1u8.hash(h);
                    i.hash(h);
                } else if let Some(f) = n.as_f64() {
                    2u8.hash(h);
                    f.to_bits().hash(h);
                }
            }
            serde_json::Value::String(s) => {
                3u8.hash(h);
                let bytes = s.as_bytes();
                bytes.len().hash(h);
                h.write(&bytes[..bytes.len().min(64)]);
                h.write(&bytes[bytes.len().saturating_sub(64)..]);
            }
            serde_json::Value::Array(items) => {
                4u8.hash(h);
                items.len().hash(h);
                for item in items {
                    feed(item, h);
                }
            }
            serde_json::Value::Object(map) => {
                5u8.hash(h);
                map.len().hash(h);
                for (key, val) in map {
                    key.hash(h);
                    feed(val, h);
                }
            }
        }
    }

    let mut h = std::collections::hash_map::DefaultHasher::new();
    feed(value, &mut h);
    h.finish()
}

#[allow(clippy::too_many_arguments)]
fn mix_tool_item(
    acc: &mut u64,
    sub: usize,
    name: &str,
    args: &serde_json::Value,
    result: Option<&Result<String, String>>,
    ts: &str,
    streaming: bool,
    expanded: bool,
) {
    let res_sig = match result {
        Some(Ok(s)) => hash_of(("ok", s.len(), text_sig(s).2)),
        Some(Err(e)) => hash_of(("err", e.len(), text_sig(e).2)),
        None => 0,
    };
    let item_hash = hash_of((
        sub,
        name,
        args_summary_hash(args),
        res_sig,
        ts,
        streaming,
        expanded,
    ));
    *acc ^= item_hash.wrapping_add(sub as u64).rotate_left(7);
}

fn turn_fingerprint(
    tab: &SessionTab,
    turn: &Turn,
    flat_turn: usize,
    streaming_ids: &HashSet<&str>,
) -> u64 {
    match &turn.body {
        TurnBody::Text(tc) => text_fingerprint(tc, flat_turn, tab),
        TurnBody::Tool(trs) => {
            let mut acc = hash_of(("tool", trs.len(), turn.timestamp.len()));
            for (sub, tr) in trs.iter().enumerate() {
                let expanded = tab.expanded_turns.contains(&(flat_turn, sub));
                mix_tool_item(
                    &mut acc,
                    sub,
                    &tr.name,
                    &tr.args,
                    Some(&tr.result),
                    &tr.timestamp,
                    tr.streaming,
                    expanded,
                );
            }
            acc
        }
        TurnBody::Temp(calls) => {
            let pending = || {
                calls.iter().filter(|tc| {
                    tc.call_id
                        .as_deref()
                        .is_none_or(|id| !streaming_ids.contains(id))
                })
            };
            let count = pending().count();
            let mut acc = hash_of(("temp", count, turn.timestamp.len()));
            for (sub, tc) in pending().enumerate() {
                let expanded = tab.expanded_turns.contains(&(flat_turn, sub));
                mix_tool_item(
                    &mut acc,
                    sub,
                    &tc.name,
                    &tc.args,
                    None,
                    &turn.timestamp,
                    false,
                    expanded,
                );
            }
            acc
        }
        TurnBody::Attachment(items) => {
            let mut acc = hash_of(("attach", items.len()));
            for item in items {
                let (state_tag, extra) = match tab.attachment_previews.get(&item.path) {
                    None => (0u8, 0),
                    Some(crate::app::AttachmentPreview::Loading(_)) => (1, 0),
                    Some(crate::app::AttachmentPreview::Ready(
                        crate::app::PreviewContent::Text(t),
                    )) => (2, t.len() as u64),
                    Some(crate::app::AttachmentPreview::Ready(_)) => (2, 0),
                    Some(crate::app::AttachmentPreview::Failed(e)) => (3, e.len() as u64),
                };
                acc ^= hash_of((&item.path, state_tag, extra));
            }
            acc
        }
    }
}

/// Search highlight state for one row: 0 = none, 1 = match, 2 = current match.
fn search_hit_level(tab: &SessionTab, kind: SearchHitKind, flat_turn: usize) -> u8 {
    if !tab.search.visible {
        return 0;
    }
    if tab
        .search
        .results
        .get(tab.search.current)
        .is_some_and(|hit| hit.kind == kind && hit.flat_idx == flat_turn)
    {
        return 2;
    }
    if tab
        .search
        .results
        .iter()
        .any(|hit| hit.kind == kind && hit.flat_idx == flat_turn)
    {
        1
    } else {
        0
    }
}

impl TabListUi {
    fn new() -> Self {
        let list_state = ListState::new(0, ListAlignment::Top, px(600.0));
        // Tail follow lives entirely in ListState: it pauses on upward wheel/scrollbar moves
        // and re-engages after layout when the user returns to the bottom.
        list_state.set_follow_mode(FollowMode::Tail);

        Self {
            list_state,
            // Sentinel epoch forces the first sync through the reset path, which pauses
            // tail-follow so a fresh tab starts at the top instead of the bottom.
            rows: Rc::new(RefCell::new(TabListRows::empty(0))),
            markdown_slots: Default::default(),
            content_reveal: Rc::new(RefCell::new(center_pane::ContentRevealState::default())),
        }
    }

    /// Keep cached Markdown view states for live rows and refresh their row indices.
    fn prune_markdown_slots(&self, rows: &[RowMeta]) {
        self.markdown_slots
            .borrow_mut()
            .sync_rows(rows.iter().enumerate().map(|(ix, row)| (row.key, ix)));
    }

    /// Reconcile one tab's domain turns with `ListState` rows outside render.
    /// Returns `true` if list state or visible row mapping changed.
    pub(crate) fn sync(&mut self, tab: &SessionTab) -> bool {
        let (mut new_rows, row_for_flat_turn, dialog_header_rows) = build_row_plan(tab);
        let mut state = self.rows.borrow_mut();
        let session_replaced = state.session_epoch != tab.session_epoch;

        if session_replaced {
            let count = new_rows.len();
            self.list_state.reset_with_uniform_height(count, px(80.0));
            self.list_state.pause_following_tail();
            self.content_reveal.borrow_mut().invalidate();
            state.session_epoch = tab.session_epoch;
            state.rows = new_rows;
            state.row_for_flat_turn = row_for_flat_turn;
            state.dialog_header_rows = dialog_header_rows;
            self.prune_markdown_slots(&state.rows);
            return true;
        }

        let old = &state.rows;
        let old_len = old.len();
        let new_len = new_rows.len();

        // Common prefix / suffix aligned on stable turn identity.
        let mut p = 0usize;
        while p < old_len && p < new_len && old[p].identity == new_rows[p].identity {
            new_rows[p].key = old[p].key;
            p += 1;
        }
        let mut s = 0usize;
        while p + s < old_len
            && p + s < new_len
            && old[old_len - 1 - s].identity == new_rows[new_len - 1 - s].identity
        {
            let old_row = &old[old_len - 1 - s];
            let new_idx = new_len - 1 - s;
            new_rows[new_idx].key = old_row.key;
            s += 1;
        }

        let old_end = old_len - s;
        let new_end = new_len - s;
        let mut remeasure_positions: Vec<usize> = Vec::new();

        let pairwise_same_mid = old_end - p == new_end - p
            && (p..old_end).all(|i| old[i].identity == new_rows[i].identity);

        if pairwise_same_mid {
            // All rows align one-to-one: compare every fingerprint, including the
            // common prefix/suffix that were matched only by identity above.
            for (i, new_row) in new_rows.iter_mut().enumerate() {
                new_row.key = old[i].key;
                if old[i].fingerprint != new_row.fingerprint {
                    remeasure_positions.push(i);
                }
            }
        } else {
            // Splice only the changed middle interval so row counts and heights update.
            let old_mid = &old[p..old_end];
            let mut used = vec![false; old_mid.len()];
            for row in &mut new_rows[p..new_end] {
                // Reuse an old key for matching identity; unmatched rows keep fresh keys.
                let found = old_mid
                    .iter()
                    .enumerate()
                    .find(|(j, candidate)| !used[*j] && candidate.identity == row.identity)
                    .map(|(j, _)| j);
                if let Some(j) = found {
                    used[j] = true;
                    row.key = old_mid[j].key;
                }
            }
            self.list_state.splice(p..old_end, new_end - p);

            // Outside the spliced middle, remeasure surviving rows whose height fingerprint changed.
            for (i, row) in new_rows.iter().enumerate() {
                let in_spliced = i >= p && i < new_end;
                if in_spliced {
                    continue;
                }
                // Map new index outside middle to corresponding old index.
                let old_ix = if i < p { i } else { old_len - (new_len - i) };
                if old
                    .get(old_ix)
                    .is_some_and(|old_row| old_row.fingerprint != row.fingerprint)
                {
                    remeasure_positions.push(i);
                }
            }
        }

        remeasure_positions.sort_unstable();
        remeasure_positions.dedup();
        for range in contiguous_ranges(&remeasure_positions) {
            self.list_state.remeasure_items(range);
        }

        let count_changed = old_len != new_len;
        state.session_epoch = tab.session_epoch;
        state.rows = new_rows;
        state.row_for_flat_turn = row_for_flat_turn;
        state.dialog_header_rows = dialog_header_rows;
        self.prune_markdown_slots(&state.rows);
        let changed = count_changed || !remeasure_positions.is_empty();
        {
            let mut reveal = self.content_reveal.borrow_mut();
            if count_changed {
                let rows = &state.rows;
                reveal.prune_measured(|key| rows.iter().any(|row| row.key == key));
            }
            if changed {
                reveal.cancel_pending();
            }
        }
        changed
    }

    pub(crate) fn scroll(&mut self, target: &ScrollTarget, tab: &SessionTab) {
        self.content_reveal.borrow_mut().cancel_pending();
        match target {
            ScrollTarget::End | ScrollTarget::RevealAsk => self.scroll_to_end(),
            ScrollTarget::Start => {
                self.list_state.pause_following_tail();
                self.list_state.scroll_to(ListOffset {
                    item_ix: 0,
                    offset_in_item: px(0.0),
                });
            }
            ScrollTarget::By(delta) => {
                if *delta < 0.0 {
                    self.list_state.pause_following_tail();
                }
                self.list_state.scroll_by(px(*delta));
                if *delta > 0.0 && self.list_state.is_scrolled_to_end() == Some(true) {
                    self.list_state.set_follow_mode(FollowMode::Tail);
                }
            }
            ScrollTarget::PageUp | ScrollTarget::PageDown => {
                let raw_h = f32::from(self.list_state.viewport_bounds().size.height);
                let height = if raw_h > 1.0 { raw_h } else { 600.0 } * 0.9;
                if matches!(target, ScrollTarget::PageUp) {
                    self.list_state.pause_following_tail();
                    self.list_state.scroll_by(px(-height));
                } else {
                    self.list_state.scroll_by(px(height));
                    if self.list_state.is_scrolled_to_end() == Some(true) {
                        self.list_state.set_follow_mode(FollowMode::Tail);
                    }
                }
            }
            ScrollTarget::RevealDialog(dialog_index) => {
                let row_ix = self
                    .rows
                    .borrow()
                    .dialog_header_rows
                    .get(*dialog_index)
                    .copied();
                self.list_state.pause_following_tail();
                if let Some(ix) = row_ix {
                    // Index anchor avoids pixel estimates from unmeasured rows after splice.
                    self.list_state.scroll_to(ListOffset {
                        item_ix: ix,
                        offset_in_item: px(0.0),
                    });
                }
            }
            ScrollTarget::RevealTurn(flat_turn) => {
                let rows = self.rows.borrow();
                let row_ix = rows
                    .row_for_flat_turn
                    .get(*flat_turn)
                    .copied()
                    .flatten()
                    .or_else(|| {
                        // A hidden row (e.g. a Temp tool call already rendered by
                        // its streaming Tool turn) lands on the nearest visible
                        // turn in the same dialog rather than jumping to the header.
                        let di = dialog_index_for_flat_turn(&tab.session, *flat_turn)?;
                        rows.rows
                            .iter()
                            .enumerate()
                            .filter(|(_, row)| row.kind == RowKind::Turn && row.dialog_index == di)
                            .min_by_key(|(_, row)| row.flat_turn.abs_diff(*flat_turn))
                            .map(|(ix, _)| ix)
                            .or_else(|| rows.dialog_header_rows.get(di).copied())
                    });
                drop(rows);
                self.list_state.pause_following_tail();
                if let Some(ix) = row_ix {
                    self.list_state.scroll_to(ListOffset {
                        item_ix: ix,
                        offset_in_item: px(0.0),
                    });
                }
            }
            ScrollTarget::RevealTurnContent(flat_turn) => {
                if let Some((row_ix, row_key)) = self.target_content_row(*flat_turn, tab) {
                    self.reveal_turn_content(row_ix, row_key);
                } else {
                    self.scroll_to_end();
                }
            }
        }
    }

    fn scroll_to_end(&self) {
        self.list_state.set_follow_mode(FollowMode::Tail);
        self.list_state.scroll_to_end();
    }

    /// Force the target turn's content block to the viewport top, skipping reasoning.
    fn reveal_turn_content(&mut self, row_ix: usize, row_key: u64) {
        match self.content_reveal.borrow_mut().request_reveal(row_key) {
            Some(offset) => self.list_state.scroll_to(ListOffset {
                item_ix: row_ix,
                offset_in_item: offset,
            }),
            None => {
                // Bring an unmeasured target into prepaint before computing its offset.
                self.list_state.pause_following_tail();
                self.list_state.scroll_to_reveal_item(row_ix);
            }
        }
    }

    /// Resolve a visible row only when it still holds the given assistant text content turn.
    fn target_content_row(&self, flat_turn: usize, tab: &SessionTab) -> Option<(usize, u64)> {
        let rows = self.rows.borrow();
        let row_ix = rows.row_for_flat_turn.get(flat_turn).copied().flatten()?;
        let row = rows.rows.get(row_ix)?;
        let turn = tab
            .session
            .dialogs
            .get(row.dialog_index)?
            .turns
            .get(row.turn_in_dialog)?;
        is_assistant_content_turn(turn).then_some((row_ix, row.key))
    }
}

fn contiguous_ranges(indices: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut iter = indices.iter().copied();
    let Some(first) = iter.next() else {
        return ranges;
    };
    let (mut start, mut end) = (first, first + 1);
    for ix in iter {
        if ix == end {
            end = ix + 1;
        } else {
            ranges.push(start..end);
            start = ix;
            end = ix + 1;
        }
    }
    ranges.push(start..end);
    ranges
}

impl AppView {
    pub(crate) fn reconcile_lists(&mut self, dirty: ListDirty, cx: &mut Context<Self>) {
        let live_numbers: HashSet<usize> = self
            .app
            .conversation
            .session_tabs
            .iter()
            .map(|t| t.number)
            .collect();
        self.lists.retain(|number, _| live_numbers.contains(number));

        let mut changed = false;
        for tab in &self.app.conversation.session_tabs {
            let is_new = !self.lists.contains_key(&tab.number);
            if is_new {
                self.lists.insert(tab.number, TabListUi::new());
            }
            if !is_new && !dirty.contains(tab.number) {
                continue;
            }
            let ui = self.lists.get_mut(&tab.number).unwrap();
            if ui.sync(tab) {
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Consume the viewing tab's pending one-time content reveal after list rows are synced.
    pub(crate) fn reconcile_content_reveal(&mut self, cx: &mut Context<Self>) {
        let pos = self.app.conversation.viewing;
        let tab_number = self.app.conversation.session_tabs[pos].number;
        for (&number, ui) in &self.lists {
            if number != tab_number {
                ui.content_reveal.borrow_mut().cancel_pending();
            }
        }

        let tab = &mut self.app.conversation.session_tabs[pos];
        let Some(target) = tab.session_state.take_content_reveal() else {
            return;
        };
        if let Some(ui) = self.lists.get_mut(&tab_number) {
            ui.scroll(&target, tab);
            cx.notify();
        }
    }

    /// Apply a deferred content reveal once the target row's content offset was measured.
    pub(crate) fn finish_content_reveal(
        &mut self,
        tab_number: usize,
        row_key: u64,
        offset: Pixels,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if tab_number != self.app.conversation.viewing_tab_number() {
            return;
        }
        let Some(ui) = self.lists.get_mut(&tab_number) else {
            return;
        };
        if !ui.content_reveal.borrow().is_current(generation) {
            return;
        }
        let row_ix = {
            let rows = ui.rows.borrow();
            rows.rows.iter().position(|row| row.key == row_key)
        };
        let Some(row_ix) = row_ix else {
            return;
        };
        ui.list_state.scroll_to(ListOffset {
            item_ix: row_ix,
            offset_in_item: offset,
        });
        cx.notify();
    }

    pub(crate) fn scroll_tab_list(
        &mut self,
        tab_number: usize,
        target: &ScrollTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(pos) = self.app.conversation.tab_pos(tab_number) else {
            return;
        };
        let tab = &self.app.conversation.session_tabs[pos];
        if let Some(ui) = self.lists.get_mut(&tab_number) {
            ui.scroll(target, tab);
            cx.notify();
        }
    }

    pub(crate) fn remeasure_all_lists(&mut self, cx: &mut Context<Self>) {
        for ui in self.lists.values() {
            ui.list_state.remeasure();
        }
        cx.notify();
    }

    pub(crate) fn render_conversation_list(&self) -> Option<AnyElement> {
        let tab = self.app.conversation.viewing();
        let ui = self.lists.get(&tab.number)?;
        let list_state = ui.list_state.clone();
        let rows_rc = ui.rows.clone();
        let markdown_slots = ui.markdown_slots.clone();
        let content_reveal = ui.content_reveal.clone();
        let tab_number = tab.number;
        let weak = self.weak_self.clone();
        let lang = self.app.settings.language;
        let font_scale = self.app.settings.font_scale;

        let wheel_reveal = content_reveal.clone();
        let press_reveal = content_reveal.clone();
        let list_el = list(list_state.clone(), move |ix, _window, cx| -> AnyElement {
            let row = rows_rc.borrow().rows.get(ix).cloned();
            let Some(row) = row else {
                return div().into_any_element();
            };
            let Some(root_entity) = weak.upgrade() else {
                return div().into_any_element();
            };
            root_entity.update(cx, |view, vcx| -> AnyElement {
                let app: &App = &view.app;
                let Some(pos) = app.conversation.tab_pos(tab_number) else {
                    return div().into_any_element();
                };
                let tab_ref = &app.conversation.session_tabs[pos];
                let hit_kind = match row.kind {
                    RowKind::DialogHeader => SearchHitKind::DialogHeader,
                    RowKind::Turn => SearchHitKind::Turn,
                };
                let hit_level = search_hit_level(tab_ref, hit_kind, row.flat_turn);
                let row_el = match row.kind {
                    RowKind::DialogHeader => tab_ref
                        .session
                        .dialogs
                        .get(row.dialog_index)
                        .map(|dialog| {
                            center_pane::dialog_header_row(
                                row.dialog_index,
                                dialog,
                                tab_ref,
                                lang,
                                font_scale,
                                &weak,
                                vcx,
                            )
                        })
                        .unwrap_or_else(|| div().into_any_element()),
                    RowKind::Turn => tab_ref
                        .session
                        .dialogs
                        .get(row.dialog_index)
                        .and_then(|d| d.turns.get(row.turn_in_dialog))
                        .map(|turn| {
                            center_pane::turn_row(
                                row.flat_turn,
                                ix,
                                row.key,
                                turn,
                                tab_ref,
                                lang,
                                font_scale,
                                &list_state,
                                &markdown_slots,
                                &content_reveal,
                                &weak,
                                vcx,
                            )
                        })
                        .unwrap_or_else(|| div().into_any_element()),
                };

                // Fixed 1px border on every row keeps row heights independent of search state.
                let accent = vcx.theme().primary;
                let (pad_x, pad_y) = match row.kind {
                    RowKind::Turn => (px(10.0), px(5.0)),
                    RowKind::DialogHeader => (px(0.0), px(0.0)),
                };
                let base = div().w_full().px(pad_x).py(pad_y).border_1();
                let styled = match hit_level {
                    2 => base.bg(accent.opacity(0.16)).border_color(accent),
                    1 => base
                        .bg(accent.opacity(0.07))
                        .border_color(accent.opacity(0.35)),
                    _ => base.border_color(accent.opacity(0.0)),
                }
                .child(row_el)
                .into_any_element();
                let listener_reveal = content_reveal.clone();
                let listener_weak = weak.clone();
                let listener_key = row.key;
                // Scope default caller-derived element ids to this virtual row.
                div()
                    .w_full()
                    .on_children_prepainted(move |bounds, window, cx| {
                        let Some(styled) = bounds.first() else {
                            return;
                        };
                        let deferred = {
                            let mut state = listener_reveal.borrow_mut();
                            state.record_row(listener_key, styled.top())
                        };
                        let Some((offset, generation)) = deferred else {
                            return;
                        };
                        let weak = listener_weak.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = weak.update(cx, |view, vcx| {
                                view.finish_content_reveal(
                                    tab_number,
                                    listener_key,
                                    offset,
                                    generation,
                                    vcx,
                                );
                            });
                        });
                    })
                    .child(styled)
                    .id(("conv-row", row.key))
                    .into_any_element()
            })
        })
        .size_full();

        let top = ui.list_state.logical_scroll_top();
        let at_top = top.item_ix == 0 && top.offset_in_item <= px(0.0);
        let show_jump = !ui.list_state.is_following_tail()
            && !at_top
            && ui.list_state.is_scrolled_to_end() != Some(true);
        let mut container = div()
            .relative()
            .size_full()
            .min_h_0()
            .on_scroll(move |_, _, _| {
                wheel_reveal.borrow_mut().cancel_pending();
            })
            .capture_any_mouse_down(move |_, _, _| {
                press_reveal.borrow_mut().cancel_pending();
            })
            .child(list_el)
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&ui.list_state)
                        .id(("conv-scrollbar", tab_number))
                        .viewport_from_layout(),
                ),
            );

        if show_jump {
            let jump = Button::new("jump-to-bottom")
                .icon(IconName::ArrowDown)
                .small()
                .outline()
                .accessibility_label("Scroll to bottom")
                .tooltip("Scroll to bottom")
                .on_click(on_message(
                    &self.weak_self,
                    crate::app::Message::Layout(crate::app::LayoutEvent::ScrollToEnd),
                ));
            container = container.child(div().absolute().bottom_3().right_6().child(jump));
        }

        Some(container.into_any_element())
    }
}
