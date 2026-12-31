//! GPUI center-pane conversation header, status bar, and virtualized row builders.

pub mod math;
pub mod search_bar;
pub mod search_highlight;
pub mod session_tabs;
pub mod tool_message;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use crabot::chat::{Dialog, TextContent, Turn, TurnBody};
use crabot::i18n::Lang;
use crabot::model::ModelConfig;
use crabot::user::UserPrompt;
use genai::chat::ChatRole;
use gpui_kit::base::h_flex;
use gpui_kit::component::bubble::{Bubble, BubbleContent, BubbleVariant};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::text::{RangeHighlight, TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, AppContext as _, ClickEvent, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement as _, ListState, ParentElement as _, Pixels, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, div, px,
};

use crate::app::conversation::dialog_header_title;
use crate::app::search::SearchRef;
use crate::app::session_state::{self, SessionEvent};
use crate::app::{App, ConversationEvent, Message, SessionTab, SourceBody};
use crate::llm::DialogPhase;
use crate::ui::app_view::{AppView, Bindings};
use crate::ui::icons;
use crate::ui::modal::localize_tab_label;
use crate::ui::theme::{active_colors, markdown_style};
use crate::ui::widgets::{menu_popover, on_message};

use self::math::{FormulaCache, SafeImagePlugin, math_plugins, safe_image_source};
use self::search_highlight::highlighted_text;

const HEADER_MAX_HEIGHT: f32 = 200.0;
const PENDING_ASK_MAX_HEIGHT: f32 = 240.0;

static FORMULA_CACHE: LazyLock<Arc<Mutex<FormulaCache>>> =
    LazyLock::new(|| Arc::new(Mutex::new(FormulaCache::default())));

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
    let can_delete_session = idle && !tab.session.is_empty();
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
    let actions_button = Button::new("session-header-actions")
        .icon(IconName::Ellipsis)
        .ghost()
        .small()
        .accessibility_label(lang.tr("Session actions"))
        .tooltip(lang.tr("Session actions"));
    let actions = menu_popover(
        "menu:session-header-actions",
        actions_button,
        move |menu, _, _| {
            let mut menu = menu;
            for (label, enabled, event) in &menu_items {
                let item = PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(on_message(&menu_root, Message::Conversation(event.clone())));
                menu = menu.item(item);
            }
            menu.separator().item(
                PopupMenuItem::new(lang.tr("Delete session").to_string())
                    .danger()
                    .disabled(!can_delete_session)
                    .on_click(on_message(
                        &menu_root,
                        Message::Conversation(ConversationEvent::RequestDeleteSession),
                    )),
            )
        },
    );

    let font_scale = app.settings.font_scale;
    let header = h_flex()
        .w_full()
        .gap_2()
        .items_center()
        .px(px(14.0))
        .py(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_h(px(HEADER_MAX_HEIGHT))
                .overflow_hidden()
                .child(
                    Label::new(title)
                        .line_height(gpui_kit::relative(1.375))
                        .selectable(true),
                ),
        )
        .child(actions);

    let header_bg: gpui_kit::Hsla = active_colors(cx).header.into();
    let title_bar = div()
        .w_full()
        .bg(header_bg)
        .border_b_1()
        .border_color(cx.theme().border)
        .child(header);
    let mut col = gpui_kit::base::v_flex().w_full();
    col = col.child(title_bar);

    let model_id = tab.session.model.as_ref().map(|m| m.model_id.as_str());
    let parent = tab.session.parent.as_str();
    if model_id.is_some() || !parent.is_empty() {
        let info_label = |id: &'static str, text: String| {
            Label::new(text)
                .id(id)
                .text_size(px(12.0 * font_scale))
                .line_height(gpui_kit::relative(1.375))
                .text_color(cx.theme().muted_foreground)
                .selectable(true)
        };
        // Equal `flex_1` side slots keep the parent label centered between the
        // model on the left and the creation time on the right.
        let mut left = h_flex().flex_1().min_w_0();
        if let Some(model_id) = model_id {
            left = left.child(info_label(
                "session-model-info",
                lang.tr("Model: {model_id}")
                    .replacen("{model_id}", model_id, 1),
            ));
        }

        let mut info = h_flex()
            .w_full()
            .gap_2()
            .px(px(14.0))
            .py(px(4.0))
            .items_center()
            .child(left);
        if !parent.is_empty() {
            let source = parent_label(conversation, parent, lang);
            info = info.child(info_label(
                "session-parent-info",
                lang.tr("Spawned from {}").replacen("{}", &source, 1),
            ));
        }
        info = info.child(
            h_flex().flex_1().min_w_0().justify_end().child(info_label(
                "session-created-info",
                lang.tr("Created: {}")
                    .replacen("{}", &tab.session.created_at_text(), 1),
            )),
        );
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
                .pb(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(text).selectable(true)),
                )
                .child(cancel),
        );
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
        .map(|t| localize_tab_label(&t.tab_title(), lang))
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

/// Bottom center-pane bar: interactive controls for a pending `ask` tool call.
pub(crate) fn pending_ask_bar(
    app: &App,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &mut GpuiApp,
) -> Option<AnyElement> {
    let state = &app.conversation.viewing().session_state;
    let request = state.ask_request.as_ref()?;
    // Let long questions or many options scroll instead of collapsing the list.
    Some(
        div()
            .id("pending-ask-bar")
            .w_full()
            .flex_none()
            .min_w_0()
            .max_h(px(PENDING_ASK_MAX_HEIGHT))
            .overflow_x_hidden()
            .overflow_y_scroll()
            .px(px(12.0))
            .py(px(6.0))
            .child(tool_message::ask_view(
                request,
                state,
                app.settings.font_scale,
                app.settings.language,
                root,
                bindings,
                cx,
            ))
            .into_any_element(),
    )
}

/// Bottom center-pane bar: phase label, stop/retry, background tabs, and usage.
pub(crate) fn center_status_bar(
    app: &App,
    root: &WeakEntity<AppView>,
    cx: &mut GpuiApp,
) -> AnyElement {
    let conversation = &app.conversation;
    let tab = conversation.viewing();
    let lang = app.settings.language;
    let font_scale = app.settings.font_scale;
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

    let mut row = h_flex()
        .w_full()
        .justify_center()
        .gap_2()
        .py(px(6.0))
        .px(px(12.0))
        .items_center();
    row = row.child(
        Label::new(status_text.into_owned())
            .text_size(px(12.0 * font_scale))
            .line_height(gpui_kit::relative(1.375))
            .text_color(cx.theme().muted_foreground),
    );

    if phase != DialogPhase::Idle {
        row = row.child(
            Button::new("status-stop")
                .label(lang.tr("⏹ Stop"))
                .ghost()
                .small()
                .disabled(stopping)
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
                .ghost()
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
            row = row.child(
                Label::new(label)
                    .id(("bg-tabs-label", ix))
                    .text_size(px(12.0 * font_scale))
                    .line_height(gpui_kit::relative(1.375))
                    .text_color(cx.theme().muted_foreground),
            );
        }
    }

    let mut bar = div()
        .relative()
        .w_full()
        .bg(cx.theme().background)
        .border_1()
        .border_color(cx.theme().border)
        .child(row);
    if app.settings.right_pane_width <= 0.0 {
        let model = session_state::tab_model_config(app, tab);
        bar = bar.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(12.0))
                .flex()
                .items_center()
                .child(
                    Label::new(usage_summary(tab, model.as_ref()))
                        .text_size(px(12.0 * font_scale))
                        .line_height(gpui_kit::relative(1.375))
                        .text_color(cx.theme().muted_foreground),
                ),
        );
    }
    bar.into_any_element()
}

/// Small work-mode badge pill shown in dialog headers.
fn work_mode_badge(
    name: String,
    font_scale: f32,
    search: SearchRef<'_>,
    cx: &GpuiApp,
) -> AnyElement {
    let accent = cx.theme().primary;
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(8.0))
        .bg(accent.opacity(0.12))
        .text_color(accent)
        .text_size(px(11.0 * font_scale))
        .line_height(gpui_kit::relative(1.375))
        .font_weight(FontWeight::SEMIBOLD)
        .child(highlighted_text(name, search, cx))
        .into_any_element()
}

/// Small turn-count pill shown at the trailing edge of dialog headers.
fn turn_count_badge(count: usize, font_scale: f32, lang: Lang, cx: &GpuiApp) -> AnyElement {
    let label = lang
        .tr(if count == 1 { "{} turn" } else { "{} turns" })
        .replacen("{}", &count.to_string(), 1);
    let bg: gpui_kit::Hsla = active_colors(cx).surface.into();
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(10.0))
        .bg(bg)
        .text_color(cx.theme().muted_foreground)
        .text_size(px(10.0 * font_scale))
        .line_height(gpui_kit::relative(1.375))
        .child(label)
        .into_any_element()
}

/// One dialog header row (always emitted, even when collapsed or empty).
pub(crate) fn dialog_header_row(
    dialog_index: usize,
    dialog: &Dialog,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let expanded = tab.expanded_dialogs.contains(&dialog_index);
    let toggle_msg = Message::Conversation(ConversationEvent::ToggleDialogExpand(dialog_index));
    let chevron = icons::msg_icon_button(
        ("dialog-chevron", dialog_index),
        icons::chevron_icon(expanded),
        lang.tr(if expanded { "Collapse" } else { "Expand" }),
        root,
        toggle_msg.clone(),
    );
    let search = tab.search.matcher();
    let title = dialog_header_title(dialog, dialog_index, lang);
    let title_el = div()
        .id(("dialog-title", dialog_index))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .truncate()
        .cursor_pointer()
        .text_size(px(13.0 * font_scale))
        .line_height(gpui_kit::relative(1.375))
        .font_weight(FontWeight::BOLD)
        .child(highlighted_text(title.clone(), search, cx))
        .aria_label(title)
        .on_click(on_message(root, toggle_msg));

    let mut row = h_flex()
        .w_full()
        .gap_2()
        .px(px(12.0))
        .py(px(8.0))
        .items_center()
        .group("dialog-header")
        .child(chevron);
    if let Some(mode) = &dialog.mode {
        row = row.child(work_mode_badge(
            mode.label(lang).to_string(),
            font_scale,
            search,
            cx,
        ));
    }
    let delete_button = icons::msg_icon_button(
        ("dialog-delete", dialog_index),
        icons::icon_data(icons::TRASH),
        lang.tr("Delete dialog"),
        root,
        Message::Conversation(ConversationEvent::RequestDeleteDialog(dialog_index)),
    )
    .disabled(tab.running());
    row = row.child(title_el).child(
        h_flex()
            .items_center()
            .child(turn_count_badge(dialog.turns.len(), font_scale, lang, cx))
            .child(
                // Collapse the hover-only delete slot so the badge sits flush right.
                div()
                    .id(("dialog-delete-slot", dialog_index))
                    .w(px(0.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .group_hover("dialog-header", |this| this.w(px(20.0)).ml(px(8.0)))
                    .child(delete_button),
            ),
    );
    row.into_any_element()
}

/// Full-width message bubble surface shared by user, assistant, attachment, and tool turns.
pub(crate) fn content_bubble(
    bg: gpui_kit::Hsla,
    radius: f32,
    child: AnyElement,
    cx: &GpuiApp,
) -> AnyElement {
    Bubble::new()
        .with_variant(BubbleVariant::Ghost)
        .w_full()
        .content(
            BubbleContent::new()
                .bg(bg)
                .rounded(px(radius))
                .border_1()
                .border_color(cx.theme().transparent)
                .px(px(10.0))
                .py(px(8.0))
                // Bubble defaults to 1.625; iced chat used 1.375.
                .line_height(gpui_kit::relative(1.375))
                .child(child),
        )
        .into_any_element()
}

fn role_badge_label(
    text: String,
    color: gpui_kit::Hsla,
    font_scale: f32,
    search: SearchRef<'_>,
    cx: &GpuiApp,
) -> AnyElement {
    div()
        .py(px(3.0))
        .text_size(px(12.0 * font_scale))
        .line_height(gpui_kit::relative(1.375))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .child(highlighted_text(text, search, cx))
        .into_any_element()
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
    content_reveal: &SharedContentReveal,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
    match &turn.body {
        TurnBody::Text(tc) => text_turn_element(
            flat_turn,
            row_ix,
            row_key,
            tc,
            turn,
            tab,
            lang,
            font_scale,
            list_state,
            slots,
            content_reveal,
            root,
            cx,
        ),
        TurnBody::Tool(_) | TurnBody::Temp(_) => {
            tool_message::tool_turn_block(turn, flat_turn, row_key, tab, lang, font_scale, root, cx)
        }
        TurnBody::Attachment(items) => {
            let search = tab.search.matcher();
            let mut col = gpui_kit::base::v_flex().w_full().gap_2();
            let user_color: gpui_kit::Hsla = active_colors(cx).role_user.into();
            col = col.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(role_badge_label(
                        lang.tr("Attachment").to_string(),
                        user_color,
                        font_scale,
                        search,
                        cx,
                    ))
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
                let toggle = Button::new(format!("attach-toggle-{row_key}-{i}"))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.0 * font_scale))
                                    .line_height(gpui_kit::relative(1.375))
                                    .child(highlighted_text(label_text.clone(), search, cx)),
                            )
                            .child(icons::chevron_icon(expanded)),
                    )
                    .accessibility_label(label_text)
                    .tooltip(item.path.clone())
                    .ghost()
                    .small()
                    .w_full()
                    .px(px(0.0))
                    .on_click(on_message(
                        root,
                        Message::Conversation(ConversationEvent::ToggleAttachmentPreview(
                            item.path.clone(),
                            item.kind,
                        )),
                    ));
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
            let bg: gpui_kit::Hsla = active_colors(cx).user_bg.into();
            content_bubble(bg, 12.0, col.into_any_element(), cx)
        }
    }
}

pub(crate) type SharedMarkdownSlots = Rc<RefCell<MarkdownSlotCache>>;

const REVEAL_TOLERANCE_PX: f32 = 0.5;

#[derive(Clone, Copy)]
struct PendingReveal {
    row_key: u64,
    /// Offset already applied; re-scroll only if the fresh measurement differs.
    applied_offset: Option<Pixels>,
}

/// Per-tab measurement for revealing a response content block on completion or activation.
#[derive(Default)]
pub(crate) struct ContentRevealState {
    /// Window-space content top from the current prepaint pass, awaiting row conversion.
    pending_measure: Option<(u64, Pixels)>,
    /// Row-relative content offsets keyed by row key, kept across frames for offscreen targets.
    measured: HashMap<u64, Pixels>,
    /// Active reveal kept aligned until cancelled by input, row changes, or another scroll.
    pending: Option<PendingReveal>,
    generation: u64,
}

impl ContentRevealState {
    /// Drop measurements and cancel queued reveals (session replacement).
    pub(crate) fn invalidate(&mut self) {
        self.cancel_pending();
        self.pending_measure = None;
        self.measured.clear();
    }

    /// Cancel queued/deferred reveals without discarding usable row offsets.
    pub(crate) fn cancel_pending(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
    }

    /// Keep only offsets for rows still present in the list plan.
    pub(crate) fn prune_measured(&mut self, is_live: impl Fn(u64) -> bool) {
        self.measured.retain(|key, _| is_live(*key));
    }

    pub(crate) fn record_content_top(&mut self, row_key: u64, top: Pixels) {
        self.pending_measure = Some((row_key, top));
    }

    /// Convert the content top to a row offset; returns `(offset, generation)`
    /// when the active reveal must move to the fresh offset.
    pub(crate) fn record_row(&mut self, row_key: u64, row_top: Pixels) -> Option<(Pixels, u64)> {
        let (measured_row, top) = self.pending_measure.take()?;
        if measured_row != row_key {
            return None;
        }
        let offset = (top - row_top).max(px(0.0));
        self.measured.insert(row_key, offset);
        let pending = self.pending.filter(|pending| pending.row_key == row_key)?;
        if pending
            .applied_offset
            .is_some_and(|applied| (offset - applied).abs() <= px(REVEAL_TOLERANCE_PX))
        {
            return None;
        }
        Some((offset, self.generation))
    }

    /// Queue a reveal confirmation for `row_key`; returns its cached offset, if any.
    pub(crate) fn request_reveal(&mut self, row_key: u64) -> Option<Pixels> {
        let measured = self.measured.get(&row_key).copied();
        self.pending = Some(PendingReveal {
            row_key,
            applied_offset: measured,
        });
        measured
    }

    /// Commit `offset` if still active for `row_key` at `generation`; returns whether committed.
    pub(crate) fn mark_applied(&mut self, row_key: u64, generation: u64, offset: Pixels) -> bool {
        if self.generation != generation {
            return false;
        }
        let Some(pending) = self.pending.as_mut().filter(|p| p.row_key == row_key) else {
            return false;
        };
        pending.applied_offset = Some(offset);
        true
    }
}

pub(crate) type SharedContentReveal = Rc<RefCell<ContentRevealState>>;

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
    let (inline_math, block_math) = math_plugins(&text_entity, &formula_cache);
    let code_copy_root = root.clone();
    let code_copy_label: SharedString = lang.tr("Copy code").into();
    let code_lang_color = cx.theme().muted_foreground;
    let text_style = markdown_style(cx, font_scale);

    let body = TextView::new(&text_entity)
        .style(text_style)
        .markdown_extensions(
            gpui_kit::component::text::MarkdownExtensions::default().raw_html(false),
        )
        .plugin(inline_math)
        .plugin(block_math)
        .plugin(SafeImagePlugin)
        .image_source(safe_image_source())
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
                        .pl(px(6.0))
                        .text_size(px(12.0 * font_scale))
                        .line_height(gpui_kit::relative(1.375))
                        .text_color(code_lang_color),
                );
            }
            // Collapse the action pill until the surrounding message is hovered.
            div()
                .id("code-block-actions")
                .w(px(0.0))
                .h(px(0.0))
                .overflow_hidden()
                .group_hover(TURN_ACTIONS_GROUP, |this| this.w_auto().h_auto())
                .child(row.child(copy))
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
        .text_size(px(base_size * font_scale))
        .line_height(gpui_kit::relative(1.375));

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

/// Padded panel shared by reasoning and framed content.
fn section_box(
    child: AnyElement,
    bg: Option<gpui_kit::Hsla>,
    border: gpui_kit::Hsla,
) -> AnyElement {
    let mut panel = div()
        .w_full()
        .p(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(border);
    if let Some(bg) = bg {
        panel = panel.bg(bg);
    }
    panel.child(child).into_any_element()
}

/// Assistant content body with its source toggle and copy action.
#[allow(clippy::too_many_arguments)]
fn text_content_body(
    flat_turn: usize,
    row_key: u64,
    tc: &TextContent,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    query: &str,
    search: SearchRef<'_>,
    row_ix: usize,
    list_state: &ListState,
    slots: &SharedMarkdownSlots,
    root: &WeakEntity<AppView>,
    cx: &mut Context<AppView>,
) -> AnyElement {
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
    let mut actions = Vec::new();
    if content_md.is_some() {
        actions.push(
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
    actions.push(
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
    hover_actions(content_body, actions, cx)
}

#[allow(clippy::too_many_arguments)]
fn text_turn_element(
    flat_turn: usize,
    row_ix: usize,
    row_key: u64,
    tc: &TextContent,
    turn: &Turn,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    list_state: &ListState,
    slots: &SharedMarkdownSlots,
    content_reveal: &SharedContentReveal,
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
    let mut col = gpui_kit::base::v_flex().w_full().gap_2();

    let role_color: gpui_kit::Hsla = if is_user {
        active_colors(cx).role_user.into()
    } else {
        active_colors(cx).accent.into()
    };
    let role_tag = role_badge_label(
        lang.tr(turn.role_label()).to_string(),
        role_color,
        font_scale,
        search,
        cx,
    );
    // Reasoning is expanded by default; membership in `expanded_turns` means collapsed.
    let reasoning_expanded = !tab.expanded_turns.contains(&(flat_turn, 0));
    let has_reasoning = tc.reasoning.is_some();
    let mut header = h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(role_tag)
        .id(("reasoning-header", row_key));
    if has_reasoning {
        header = header
            .text_color(cx.theme().primary)
            .child(icons::disclosure_icon(reasoning_expanded));
    }
    header = header
        .child(div().flex_1())
        .child(tool_message::timestamp_text(
            &turn.timestamp,
            font_scale,
            search,
            cx,
        ));
    if has_reasoning {
        let hover_color = cx.theme().primary_hover;
        header = header
            .cursor_pointer()
            .hover(move |style| style.text_color(hover_color))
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

    if reasoning_expanded && let Some(reasoning) = tc.reasoning.as_ref() {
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
        let colors = active_colors(cx);
        col = col.child(section_box(
            hover_actions(reasoning_body, reasoning_actions, cx),
            Some(colors.reasoning_bg.into()),
            colors.reasoning_border.into(),
        ));
    }

    // Skip the content body when empty so a reasoning-only turn has no blank line.
    if !tc.content.trim().is_empty() {
        let body = text_content_body(
            flat_turn, row_key, tc, tab, lang, font_scale, query, search, row_ix, list_state,
            slots, root, cx,
        );
        // Assistant content always gets the framed box; user messages stay plain.
        let block = if is_user {
            body
        } else {
            section_box(body, None, cx.theme().primary)
        };
        let reveal = content_reveal.clone();
        col = col.child(
            div()
                .w_full()
                .on_children_prepainted(move |bounds, _, _| {
                    let Some(block) = bounds.first() else {
                        return;
                    };
                    reveal.borrow_mut().record_content_top(row_key, block.top());
                })
                .child(block),
        );
    }

    let bubble_bg: gpui_kit::Hsla = if is_user {
        active_colors(cx).user_bg.into()
    } else {
        active_colors(cx).assistant_bg.into()
    };
    content_bubble(bubble_bg, 12.0, col.into_any_element(), cx)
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
