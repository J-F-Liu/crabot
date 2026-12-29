//! Session picker popover listing saved sessions by month.

use crabot::i18n::Lang;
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

use crate::app::session_list::{LOAD_EARLIER_LABEL, LOADING_LABEL, SessionEntry};
use crate::app::{ConversationEvent, Message};
use crate::ui::app_view::AppView;
use crate::ui::theme::input_background;
use crate::ui::widgets::{always_scrollbar, dispatch_deferred, keyed_scroll_handle};
use gpui_kit::InteractiveElement as _;

/// Padding between the session menu edge and its rows. The scroll area spans
/// the full menu so its scrollbar hugs the edge.
const MENU_PADDING: f32 = 4.0;
/// Maximum menu height before the session list scrolls, padding included.
const MENU_MAX_HEIGHT: f32 = 360.0 + MENU_PADDING * 2.0;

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
