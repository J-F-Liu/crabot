//! GPUI center-pane conversation header, status bar, and virtualized row builders.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use crabot::chat::{Dialog, Turn, TurnBody};
use crabot::i18n::Lang;
use crabot::model::ModelConfig;
use crabot::session::Session;
use crabot::user::UserPrompt;
use genai::chat::ChatRole;
use gpui_kit::base::h_flex;
use gpui_kit::component::bubble::{Bubble, BubbleVariant};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
};
use gpui_kit::{
    AnyElement, App as GpuiApp, AppContext as _, ClickEvent, Context, Entity,
    InteractiveElement as _, IntoElement as _, ListState, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, div, px,
};

use crate::app::session_state::{self, SessionEvent};
use crate::app::{App, ConversationEvent, Message, SessionTab, SourceBody};
use crate::app_view::{AppView, Bindings};
use crate::llm::DialogPhase;
use crate::widgets::on_message;

use super::icons;
use super::search_highlight::{SearchRef, highlighted_text};
use super::{search_bar, tool_message};

pub(crate) const PREVIEW_MAX_WIDTH: f32 = 480.0;
pub(crate) const PREVIEW_MAX_HEIGHT: f32 = 360.0;
pub(crate) const SCROLL_STEP: f32 = 40.0;

const HEADER_MAX_HEIGHT: f32 = 200.0;

static FORMULA_CACHE: LazyLock<Arc<Mutex<crate::views::math::FormulaCache>>> =
    LazyLock::new(|| Arc::new(Mutex::new(crate::views::math::FormulaCache::default())));

/// Dialog header title with a localized `Dialog N` fallback.
pub(crate) fn dialog_header_title(dialog: &Dialog, index: usize, lang: Lang) -> String {
    if dialog.title.is_empty() {
        lang.tr("Dialog {}")
            .replacen("{}", &(index + 1).to_string(), 1)
    } else {
        dialog.display_title(index)
    }
}

/// Index of the dialog containing the global flat turn index `flat_turn`.
pub(crate) fn dialog_index_for_flat_turn(session: &Session, flat_turn: usize) -> Option<usize> {
    let mut base = 0usize;
    for (di, dialog) in session.dialogs.iter().enumerate() {
        if flat_turn >= base && flat_turn < base + dialog.turns.len() {
            return Some(di);
        }
        base += dialog.turns.len();
    }
    None
}

/// Session header block: title, actions dropdown, session info, pending prompt, and search bar.
pub(crate) fn session_header_block(
    app: &App,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &mut GpuiApp,
) -> AnyElement {
    let conversation = &app.conversation;
    let tab = conversation.viewing();
    let lang = app.settings.language;
    let prompt = tab.header_title();
    let title = if prompt == SessionTab::NEW_SESSION_TITLE {
        lang.tr(SessionTab::NEW_SESSION_TITLE).to_string()
    } else {
        prompt.to_owned()
    };

    let idle = !conversation.viewing_is_streaming();
    let has_reply = tab.session.has_reply();
    let menu_items = [
        (
            lang.tr("Copy title").to_string(),
            true,
            ConversationEvent::CopySessionTitle,
        ),
        (
            lang.tr("Resend session").to_string(),
            idle,
            ConversationEvent::ResendSessionHistory,
        ),
        (
            lang.tr("Clone session").to_string(),
            has_reply,
            ConversationEvent::CloneSession,
        ),
        (
            lang.tr("Compact session").to_string(),
            idle && has_reply,
            ConversationEvent::CompactSession,
        ),
        (
            lang.tr("Export as HTML").to_string(),
            true,
            ConversationEvent::ExportSessionHtml,
        ),
    ];

    let menu_root = root.clone();
    let actions = Button::new("session-header-actions")
        .icon(IconName::Ellipsis)
        .ghost()
        .small()
        .accessibility_label(lang.tr("Session actions"))
        .tooltip(lang.tr("Session actions"))
        .dropdown_menu(move |menu, _, _| {
            let mut menu = menu;
            for (label, enabled, event) in &menu_items {
                let item = PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(on_message(&menu_root, Message::Conversation(event.clone())));
                menu = menu.item(item);
            }
            menu
        });

    let copy_title = icons::msg_icon_button(
        "copy-session-title",
        IconName::Copy,
        lang.tr("Copy title"),
        root,
        Message::Conversation(ConversationEvent::CopySessionTitle),
    );

    let header = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_h(px(HEADER_MAX_HEIGHT))
                .overflow_hidden()
                .child(Label::new(title)),
        )
        .child(copy_title)
        .child(actions);

    let mut col = gpui_kit::base::v_flex().w_full().gap_1();
    col = col.child(header);

    let model_id = tab.session.model.as_ref().map(|m| m.model_id.as_str());
    let parent = tab.session.parent.as_str();
    if model_id.is_some() || !parent.is_empty() {
        let mut info = h_flex().w_full().gap_4().px_3().items_center();
        if let Some(model_id) = model_id {
            info = info.child(
                Label::new(
                    lang.tr("Model: {model_id}")
                        .replacen("{model_id}", model_id, 1),
                )
                .text_size(px(12.0)),
            );
        }
        info = info.child(div().flex_1());
        if !parent.is_empty() {
            let source = parent_label(conversation, parent, lang);
            info = info.child(Label::new(
                lang.tr("Spawned from {}").replacen("{}", &source, 1),
            ));
        }
        info = info.child(Label::new(lang.tr("Created: {}").replacen(
            "{}",
            &tab.session.created_at_text(),
            1,
        )));
        col = col.child(info);
    }

    if let Some(pending) = tab.session_state.pending_prompt.as_ref() {
        let text = pending_prompt_text(pending);
        let cancel = icons::msg_icon_button(
            "discard-pending-prompt",
            IconName::Close,
            lang.tr("Discard pending prompt"),
            root,
            Message::Conversation(ConversationEvent::CancelPendingPrompt(tab.number)),
        );
        col = col.child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .px_3()
                .child(div().flex_1().min_w_0().child(Label::new(text)))
                .child(cancel),
        );
    }

    if let Some(request) = tab.session_state.ask_request.as_ref() {
        col = col.child(tool_message::ask_view(
            request,
            &tab.session_state.ask_input,
            tab.session_state.ask_custom_input,
            tab.session_state.ask_seconds_left,
            app.settings.font_scale,
            lang,
            root,
            bindings,
            cx,
        ));
    }

    if tab.search.visible {
        col = col.child(search_bar::search_bar_view(
            &tab.search.query,
            &tab.search.results,
            tab.search.current,
            lang,
            root,
            bindings,
        ));
    }

    col.into_any_element()
}

fn parent_label(conversation: &crate::app::ConversationState, parent: &str, lang: Lang) -> String {
    conversation
        .session_tabs
        .iter()
        .find(|t| t.session.id == parent)
        .map(|t| crate::views::modal::localize_tab_label(&t.tab_title(), lang))
        .unwrap_or_else(|| lang.tr("session {}").replacen("{}", parent, 1))
}

fn pending_prompt_text(prompt: &UserPrompt) -> String {
    let body = prompt.draft_text();
    let files = prompt.attachment_names();
    if files.is_empty() {
        return body.to_string();
    }
    let files = format!("📎 {files}");
    if body.is_empty() {
        files
    } else {
        format!("{body}\n{files}")
    }
}

fn usage_summary(tab: &SessionTab, model: Option<&ModelConfig>) -> String {
    let mut parts = Vec::new();
    let latest_usage = tab.session.latest_usage();
    if let Some(cw) = model.map(|m| m.context_window).filter(|&cw| cw > 0)
        && let Some(tokens) = latest_usage.as_ref()
    {
        let ratio = tokens.context_fill_ratio(cw);
        parts.push(format!("{ratio:.1}%"));
    }
    parts.push(tab.session.formatted_cost());
    parts.join(" · ")
}

fn background_tabs_label(tabs: &[usize], single: &str, many: &str, lang: Lang) -> Option<String> {
    if tabs.is_empty() {
        return None;
    }
    let nums = tabs
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let template = if tabs.len() == 1 { single } else { many };
    Some(lang.tr(template).replacen("{}", &nums, 1))
}

/// Bottom center-pane bar: pending ask controls, phase label, stop/retry, background tabs, and usage.
pub(crate) fn center_status_bar(
    app: &App,
    root: &WeakEntity<AppView>,
    _cx: &mut GpuiApp,
) -> AnyElement {
    let conversation = &app.conversation;
    let tab = conversation.viewing();
    let lang = app.settings.language;
    let status_text = conversation.status(lang);
    let phase = tab.session_state.phase();
    let stopping = tab.session_state.stop_requested();

    let mut running_tabs = Vec::new();
    let mut retrying_tabs = Vec::new();
    for bg_tab in conversation
        .running_positions()
        .filter(|&rp| rp != conversation.viewing)
        .map(|rp| &conversation.session_tabs[rp])
    {
        if bg_tab.retrying() {
            retrying_tabs.push(bg_tab.number);
        } else {
            running_tabs.push(bg_tab.number);
        }
    }

    let col = gpui_kit::base::v_flex().w_full();
    let mut row = h_flex().w_full().gap_2().p_2().items_center();
    row = row.child(Label::new(status_text.into_owned()));

    if phase != DialogPhase::Idle {
        row = row.child(
            Button::new("status-stop")
                .label(lang.tr("⏹ Stop"))
                .small()
                .on_click(on_message(
                    root,
                    Message::Conversation(ConversationEvent::SessionEvent(
                        tab.number,
                        SessionEvent::Stop,
                    )),
                )),
        );
    }
    if phase == DialogPhase::Retrying && !stopping {
        row = row.child(
            Button::new("status-retry")
                .label(lang.tr("🔄 Retry"))
                .small()
                .on_click(on_message(
                    root,
                    Message::Conversation(ConversationEvent::SessionEvent(
                        tab.number,
                        SessionEvent::RetryNow,
                    )),
                )),
        );
    }

    for (ix, (tabs, single, many)) in [
        (&running_tabs, "Session {} running…", "Sessions {} running…"),
        (
            &retrying_tabs,
            "Session {} retrying…",
            "Sessions {} retrying…",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if let Some(label) = background_tabs_label(tabs, single, many, lang) {
            row = row.child(Label::new(label).id(("bg-tabs-label", ix)));
        }
    }

    if app.settings.right_pane_width <= 0.0 {
        let model = session_state::tab_model_config(app, tab);
        row = row
            .child(div().flex_1())
            .child(Label::new(usage_summary(tab, model.as_ref())));
    } else {
        row = row.child(div().flex_1());
    }

    col.child(row).into_any_element()
}

/// One dialog header row (always emitted, even when collapsed or empty).
pub(crate) fn dialog_header_row(
    dialog_index: usize,
    dialog: &Dialog,
    tab: &SessionTab,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let expanded = tab.expanded_dialogs.contains(&dialog_index);
    let chevron_icon = if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let toggle_msg = Message::Conversation(ConversationEvent::ToggleDialogExpand(dialog_index));
    let chevron = icons::msg_icon_button(
        ("dialog-chevron", dialog_index),
        chevron_icon,
        lang.tr(if expanded { "Collapse" } else { "Expand" }),
        root,
        toggle_msg.clone(),
    );
    let search = tab.search.matcher();
    let title = dialog_header_title(dialog, dialog_index, lang);
    let title_button = Button::new(("dialog-title", dialog_index))
        .child(
            div()
                .min_w_0()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(highlighted_text(title.clone(), search, cx)),
        )
        .accessibility_label(title)
        .ghost()
        .small()
        .on_click(on_message(root, toggle_msg));

    let mut row = h_flex()
        .w_full()
        .gap_2()
        .px_2()
        .py_1()
        .items_center()
        .child(chevron);
    if let Some(mode) = &dialog.mode {
        row = row.child(Tag::info().xsmall().child(highlighted_text(
            mode.label(lang).to_string(),
            search,
            cx,
        )));
    }
    row = row
        .child(title_button)
        .child(
            Tag::secondary().xsmall().child(
                lang.tr(if dialog.turns.len() == 1 {
                    "{} turn"
                } else {
                    "{} turns"
                })
                .replacen("{}", &dialog.turns.len().to_string(), 1),
            ),
        )
        .child(div().flex_1())
        .child(
            icons::msg_icon_button(
                ("dialog-delete", dialog_index),
                icons::icon_data(icons::TRASH),
                lang.tr("Delete dialog"),
                root,
                Message::Conversation(ConversationEvent::RequestDeleteDialog(dialog_index)),
            )
            .disabled(tab.running()),
        );
    row.into_any_element()
}

/// One visible flat turn row inside the virtualized `ListState`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn turn_row(
    flat_turn: usize,
    row_ix: usize,
    row_key: u64,
    turn: &Turn,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    list_state: &ListState,
    slots: &SharedMarkdownSlots,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    match &turn.body {
        TurnBody::Text(tc) => text_turn_element(
            flat_turn, row_ix, row_key, tc, turn, tab, lang, font_scale, list_state, slots, root,
            cx,
        ),
        TurnBody::Tool(_) | TurnBody::Temp(_) => {
            tool_message::tool_turn_block(turn, flat_turn, row_key, tab, lang, font_scale, root, cx)
        }
        TurnBody::Attachment(items) => {
            let search = tab.search.matcher();
            let mut col = gpui_kit::base::v_flex().w_full().gap_2().p_2();
            col = col.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(Tag::secondary().xsmall().child(lang.tr("Attachment")))
                    .child(tool_message::timestamp_text(
                        &turn.timestamp,
                        font_scale,
                        search,
                        cx,
                    )),
            );
            for (i, item) in items.iter().enumerate() {
                let expanded = tab.attachment_previews.contains_key(&item.path);
                let label_text = format!("{}  {}", item.kind.icon(), item.display_name());
                let mut toggle = Button::new(format!("attach-toggle-{row_key}-{i}"))
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(highlighted_text(label_text.clone(), search, cx)),
                    )
                    .accessibility_label(label_text)
                    .tooltip(item.path.clone())
                    .ghost()
                    .small()
                    .on_click(on_message(
                        root,
                        Message::Conversation(ConversationEvent::ToggleAttachmentPreview(
                            item.path.clone(),
                            item.kind,
                        )),
                    ));
                if expanded {
                    toggle = toggle.selected(true);
                }
                col = col.child(toggle);
                if let Some(preview) = tab.attachment_previews.get(&item.path) {
                    col = col.child(tool_message::preview_body(
                        preview,
                        row_key,
                        i,
                        font_scale,
                        tab.search.matcher(),
                        lang,
                        cx,
                    ));
                }
            }
            Bubble::new()
                .with_variant(BubbleVariant::Secondary)
                .child(col)
                .into_any_element()
        }
    }
}

pub(crate) type SharedMarkdownSlots = Rc<RefCell<MarkdownSlotCache>>;

/// Per-tab cache of Markdown view states; lives outside render so scrolling off-screen
/// does not drop parsed documents or re-parse rows every time they re-enter the list.
#[derive(Default)]
pub(crate) struct MarkdownSlotCache {
    slots: HashMap<(u64, u8), MarkdownSlot>,
}

struct MarkdownSlot {
    text: Entity<TextViewState>,
    applied_source: String,
    hl_key: Option<u64>,
    hl_bg: Option<gpui_kit::Hsla>,
    row_ix: Rc<Cell<usize>>,
    _observer: Subscription,
}

impl MarkdownSlotCache {
    /// Drop cached bodies for removed rows and refresh surviving row indices.
    pub(crate) fn sync_rows(&mut self, rows: impl IntoIterator<Item = (u64, usize)>) {
        if self.slots.is_empty() {
            return;
        }
        let row_indices: HashMap<u64, usize> = rows.into_iter().collect();
        self.slots.retain(|key, slot| {
            let Some(&row_ix) = row_indices.get(&key.0) else {
                return false;
            };
            slot.row_ix.set(row_ix);
            true
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn text_for(
        &mut self,
        row_key: u64,
        slot_id: u8,
        source: &str,
        query: &str,
        search: SearchRef<'_>,
        highlight_bg: gpui_kit::Hsla,
        row_ix: usize,
        list_state: &ListState,
        cx: &mut Context<AppView>,
    ) -> Entity<TextViewState> {
        let slot = self.slots.entry((row_key, slot_id)).or_insert_with(|| {
            let text = cx.new(|cx| TextViewState::markdown(source, cx));
            let row_ix_cell = Rc::new(Cell::new(row_ix));
            let observer = cx.observe(&text, {
                let row_ix_cell = Rc::clone(&row_ix_cell);
                let list_state = list_state.clone();
                move |_, _text, cx: &mut Context<AppView>| {
                    let ix = row_ix_cell.get();
                    if ix < list_state.item_count() {
                        list_state.remeasure_items(ix..ix + 1);
                    }
                    cx.notify();
                }
            });
            MarkdownSlot {
                text,
                applied_source: source.to_owned(),
                hl_key: None,
                hl_bg: None,
                row_ix: row_ix_cell,
                _observer: observer,
            }
        });

        slot.row_ix.set(row_ix);
        let source_changed = slot.applied_source != source;
        if source_changed {
            slot.text.update(cx, |s, cx| s.set_text(source, cx));
            slot.applied_source = source.to_owned();
            slot.hl_key = None;
        }
        let rendered = slot.text.read(cx).rendered_text();
        let rendered_str = rendered.as_str();
        let new_hl_key = search.map(|_| {
            let mut hasher = DefaultHasher::new();
            query.hash(&mut hasher);
            rendered_str.hash(&mut hasher);
            hasher.finish()
        });
        if source_changed || slot.hl_key != new_hl_key || slot.hl_bg != Some(highlight_bg) {
            let highlights: Vec<RangeHighlight> = search
                .map(|m| {
                    m.ranges(rendered_str)
                        .into_iter()
                        .map(|range| RangeHighlight::new(range, highlight_bg))
                        .collect()
                })
                .unwrap_or_default();
            let _ = slot
                .text
                .update(cx, |s, cx| s.set_range_highlights(highlights, cx));
            slot.hl_key = new_hl_key;
            slot.hl_bg = Some(highlight_bg);
        }
        slot.text.clone()
    }
}

#[allow(clippy::too_many_arguments)]
fn markdown_body_element(
    slots: &SharedMarkdownSlots,
    row_key: u64,
    slot_id: u8,
    source: &str,
    query: &str,
    font_scale: f32,
    base_size: f32,
    search: SearchRef<'_>,
    row_ix: usize,
    list_state: &ListState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let highlight_bg = cx.theme().warning.opacity(0.35);
    let text_entity = slots.borrow_mut().text_for(
        row_key,
        slot_id,
        source,
        query,
        search,
        highlight_bg,
        row_ix,
        list_state,
        cx,
    );
    let formula_cache = FORMULA_CACHE.clone();
    let (inline_math, block_math) = crate::views::math::math_plugins(&text_entity, &formula_cache);
    let code_copy_root = root.clone();
    let code_copy_label: SharedString = lang.tr("Copy code").into();
    let code_lang_color: gpui_kit::Hsla = super::theme::active_colors(cx).code_text.into();
    // Reserve a header strip inside code blocks for their own actions.
    let mut text_style = super::theme::markdown_style(cx, font_scale);
    text_style.code_block = text_style.code_block.pt(px(32.0));

    let body = TextView::new(&text_entity)
        .style(text_style)
        .markdown_extensions(
            gpui_kit::component::text::MarkdownExtensions::default().raw_html(false),
        )
        .plugin(inline_math)
        .plugin(block_math)
        .plugin(crate::views::math::SafeImagePlugin)
        .image_source(crate::views::math::safe_image_source())
        .code_block_actions(move |code_block, _, _| {
            let copy = Button::new("copy-code-block")
                .icon(Icon::from(IconName::Copy).text_color(code_lang_color))
                .ghost()
                .xsmall()
                .accessibility_label(code_copy_label.clone())
                .tooltip(code_copy_label.clone())
                .on_click(on_message(
                    &code_copy_root,
                    Message::Conversation(ConversationEvent::Copy {
                        text: code_block.code().to_string(),
                        markdown: false,
                    }),
                ));
            let mut row = div().flex().items_center().gap_2();
            if let Some(language) = code_block.lang().filter(|l| !l.is_empty()) {
                row = row.child(
                    Label::new(language)
                        .text_size(px(12.0 * font_scale))
                        .text_color(code_lang_color),
                );
            }
            row.child(copy)
        })
        .on_link_click(
            |url: &SharedString, event: &ClickEvent, _window, cx: &mut GpuiApp| {
                if (event.is_keyboard() || event.modifiers().secondary(cx))
                    && let Err(e) = open::that_detached(url.as_str())
                {
                    tracing::warn!(%e, "failed to open link");
                }
            },
        )
        .text_size(px(base_size * font_scale));

    // A leading code block needs an outer strip for the turn actions so they
    // never cover the code block's own copy/language action bar.
    let mut body = div().w_full().child(body);
    if markdown_starts_with_code_block(source) {
        body = body.pt(px(32.0));
    }
    body.into_any_element()
}

fn markdown_starts_with_code_block(source: &str) -> bool {
    let Some(line) = source.lines().find(|line| !line.trim().is_empty()) else {
        return false;
    };
    if line.starts_with("    ") || line.starts_with('\t') {
        return true;
    }
    let trimmed = line.trim_start_matches(' ');
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

#[allow(clippy::too_many_arguments)]
fn text_turn_element(
    flat_turn: usize,
    row_ix: usize,
    row_key: u64,
    tc: &crabot::chat::TextContent,
    turn: &Turn,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    list_state: &ListState,
    slots: &SharedMarkdownSlots,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    let is_user = turn.role == ChatRole::User;
    let search = tab.search.matcher();
    let query = if tab.search.visible {
        &tab.search.query
    } else {
        ""
    };
    let mut col = gpui_kit::base::v_flex().w_full().gap_2().p_2();

    let role_tag = Tag::secondary()
        .xsmall()
        .child(lang.tr(turn.role_label()).to_string());
    // Reasoning is expanded by default; membership in `expanded_turns` means collapsed.
    let reasoning_expanded = !tab.expanded_turns.contains(&(flat_turn, 0));
    let mut header = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(role_tag)
        .id(("reasoning-header", row_key));
    if tc.reasoning.is_some() {
        let icon = if reasoning_expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        header = header.child(
            Icon::from(icon)
                .text_color(cx.theme().muted_foreground)
                .size(px(14.0)),
        );
    }
    header = header
        .child(div().flex_1())
        .child(tool_message::timestamp_text(
            &turn.timestamp,
            font_scale,
            search,
            cx,
        ));
    if tc.reasoning.is_some() {
        header = header
            .cursor_pointer()
            .aria_label(lang.tr(if reasoning_expanded {
                "Collapse"
            } else {
                "Expand"
            }))
            .on_click(on_message(
                root,
                Message::Conversation(ConversationEvent::ToggleTurnExpand(flat_turn, 0)),
            ));
    }
    col = col.child(header);

    if let Some(reasoning) = tc.reasoning.as_ref()
        && !tab.expanded_turns.contains(&(flat_turn, 0))
    {
        let key = (flat_turn, SourceBody::Reasoning);
        let source_shown = tab.markdown_source_turns.contains(&key);
        let md = tc.reasoning_markdown();
        let reasoning_body = render_text_or_md(
            row_key,
            1,
            md,
            reasoning,
            source_shown,
            13.0,
            font_scale,
            query,
            search,
            row_ix,
            list_state,
            slots,
            lang,
            root,
            cx,
        );
        let mut reasoning_actions = Vec::new();
        if md.is_some() {
            reasoning_actions.push(
                source_toggle_button(
                    format!("src-r-{row_key}"),
                    SourceBody::Reasoning,
                    flat_turn,
                    source_shown,
                    lang,
                    root,
                )
                .into_any_element(),
            );
        }
        col = col.child(hover_actions(reasoning_body, reasoning_actions, cx));
    }

    let content_key = (flat_turn, SourceBody::Content);
    let content_md = tc.content_markdown();
    let content_source_shown = tab.markdown_source_turns.contains(&content_key);
    let renders_md = content_md.is_some() && !content_source_shown;

    let content_body = render_text_or_md(
        row_key,
        0,
        content_md,
        &tc.content,
        content_source_shown,
        14.0,
        font_scale,
        query,
        search,
        row_ix,
        list_state,
        slots,
        lang,
        root,
        cx,
    );
    let mut content_actions = Vec::new();
    if content_md.is_some() {
        content_actions.push(
            source_toggle_button(
                format!("src-c-{row_key}"),
                SourceBody::Content,
                flat_turn,
                content_source_shown,
                lang,
                root,
            )
            .into_any_element(),
        );
    }
    if !tc.content.is_empty() {
        content_actions.push(
            icons::msg_icon_button(
                format!("copy-content-{row_key}"),
                icons::icon_data(icons::COPY),
                lang.tr("Copy content"),
                root,
                Message::Conversation(ConversationEvent::Copy {
                    text: tc.content.clone(),
                    markdown: renders_md,
                }),
            )
            .into_any_element(),
        );
    }
    col = col.child(hover_actions(content_body, content_actions, cx));

    let bubble = Bubble::new().with_variant(if is_user {
        BubbleVariant::Secondary
    } else {
        BubbleVariant::Ghost
    });
    bubble.child(col).into_any_element()
}

const TURN_ACTIONS_GROUP: &str = "turn-actions";

/// Overlay top-right action buttons on `content`, revealed while hovered.
fn hover_actions(content: AnyElement, actions: Vec<AnyElement>, cx: &GpuiApp) -> AnyElement {
    if actions.is_empty() {
        return content;
    }
    let row = h_flex().items_center().gap_1().children(actions);
    div()
        .relative()
        .w_full()
        .group(TURN_ACTIONS_GROUP)
        .child(content)
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .p_1()
                .invisible()
                .group_hover(TURN_ACTIONS_GROUP, |this| this.visible())
                .child(
                    div()
                        .p(px(1.0))
                        .rounded(cx.theme().radius)
                        .bg(cx.theme().popover)
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(row),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_text_or_md(
    row_key: u64,
    slot_id: u8,
    md: Option<&str>,
    plain: &str,
    source_shown: bool,
    base_size: f32,
    font_scale: f32,
    query: &str,
    search: SearchRef<'_>,
    row_ix: usize,
    list_state: &ListState,
    slots: &SharedMarkdownSlots,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    if !source_shown && let Some(md) = md {
        return markdown_body_element(
            slots, row_key, slot_id, md, query, font_scale, base_size, search, row_ix, list_state,
            lang, root, cx,
        );
    }
    tool_message::selectable_text(
        format!("plain-{row_key}-{slot_id}"),
        plain,
        base_size * font_scale,
        false,
        search,
        cx,
    )
}

fn source_toggle_button(
    id: String,
    body: SourceBody,
    flat_turn: usize,
    source_shown: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
) -> Button {
    let tip = if source_shown {
        lang.tr("Show rendered Markdown")
    } else {
        lang.tr("View Markdown source")
    };
    icons::msg_icon_button(
        id,
        icons::icon_data(icons::CODE),
        tip,
        root,
        Message::Conversation(ConversationEvent::SetMarkdownSource(
            flat_turn,
            body,
            !source_shown,
        )),
    )
}
