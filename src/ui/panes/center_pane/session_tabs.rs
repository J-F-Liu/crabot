//! GPUI session tab bar for the center pane.

use crabot::i18n::Lang;
use gpui_kit::base::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, AppContext as _, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    div, px,
};

use crate::app::session_tab::{SessionEndStatus, SessionTab};
use crate::app::{ConversationEvent, ConversationState, LayoutEvent, Message};
use crate::ui::app_view::AppView;
use crate::ui::modal::localize_tab_label;
use crate::ui::theme::active_colors;
use crate::ui::widgets::{dispatch_deferred, menu_popover, on_message};

/// Build the session tab bar displayed at the top of the center pane.
pub(crate) fn session_tabs_bar(
    conversation: &ConversationState,
    right_visible: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let c = active_colors(cx);
    let card: Hsla = c.card.into();
    let surface: Hsla = c.surface.into();
    let panel: Hsla = c.panel.into();
    let border: Hsla = c.border.into();
    let text: Hsla = c.text.into();
    let muted: Hsla = c.text_muted.into();
    let transparent = cx.theme().transparent;

    let mut tabs = h_flex().items_end().gap(px(4.0));
    let mut menu_entries: Vec<(usize, String)> = Vec::new();

    for (index, tab) in conversation.session_tabs.iter().enumerate() {
        let number = tab.number;
        let active = index == conversation.viewing;
        let running = tab.running();
        let label = localize_tab_label(&tab.tab_title(), lang);
        menu_entries.push((number, label.clone()));
        let header_title = tab.header_title();
        let tooltip_title = if header_title == SessionTab::NEW_SESSION_TITLE {
            lang.tr(SessionTab::NEW_SESSION_TITLE).to_string()
        } else {
            header_title.to_string()
        };

        let mut content = h_flex().items_center().gap(px(4.0));
        if running {
            content = content.child(Spinner::new().xsmall());
        } else if let Some(status) = tab.end_status {
            let icon = match status {
                SessionEndStatus::Done => IconName::CircleCheck,
                SessionEndStatus::Error => IconName::CircleAlert,
                SessionEndStatus::Cancelled => IconName::CircleX,
            };
            content = content.child(Icon::from(icon).size(px(12.0)));
        }
        content = content.child(
            div()
                .text_size(px(12.0))
                .font_weight(if active {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { text } else { muted })
                .child(label),
        );

        let close_root = root.clone();
        let close = Button::new(("session-tab-close", number))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .accessibility_label(lang.tr("Close tab"))
            .tooltip(lang.tr("Close tab"))
            .disabled(running)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                dispatch_deferred(
                    &close_root,
                    window,
                    cx,
                    vec![Message::Conversation(ConversationEvent::CloseTab(number))],
                );
            });
        content = content.child(close);

        let mut tab_el = div()
            .id(("session-tab", number))
            .flex()
            .items_center()
            .h(px(27.0))
            .px(px(8.0))
            .rounded_tl(px(4.0))
            .rounded_tr(px(4.0))
            .border_1()
            .border_color(if active { border } else { transparent })
            .bg(if active {
                card
            } else if running {
                panel
            } else {
                surface
            })
            .text_color(if active { text } else { muted })
            .child(content);
        if !active {
            tab_el = tab_el.hover(move |style| style.bg(panel));
        }
        tabs = tabs.child(
            tab_el
                .tooltip(move |_, cx| {
                    cx.new(|_| Tooltip::new(tooltip_title.clone()).max_w(px(360.0)))
                        .into()
                })
                .on_click(on_message(
                    root,
                    Message::Conversation(ConversationEvent::SwitchTab(number)),
                )),
        );
    }

    let scroll = div()
        .id("session-tabs-scroll")
        .flex()
        .flex_row()
        .items_end()
        .min_w_0()
        .flex_shrink(1.0)
        .child(tabs)
        .overflow_x_scroll();

    let new_session = Button::new("session-tab-new")
        .icon(IconName::Plus)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("New session"))
        .tooltip(lang.tr("New session"))
        .on_click(on_message(
            root,
            Message::Conversation(ConversationEvent::NewSession),
        ));

    let mut inner = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(4.0))
        .child(scroll)
        .child(new_session);

    if menu_entries.len() > 4 {
        let menu_root = root.clone();
        let menu_button = Button::new("session-tabs-menu")
            .icon(IconName::ChevronDown)
            .ghost()
            .xsmall()
            .accessibility_label(lang.tr("Session tabs"))
            .tooltip(lang.tr("Session tabs"));
        let menu = menu_popover("menu:session-tabs", menu_button, move |menu, _, _| {
            let mut menu = menu;
            for (number, label) in &menu_entries {
                menu = menu.item(PopupMenuItem::new(label.clone()).on_click(on_message(
                    &menu_root,
                    Message::Conversation(ConversationEvent::SwitchTab(*number)),
                )));
            }
            menu
        });
        inner = inner.child(menu);
    }

    let (toggle_icon, toggle_tip) = if right_visible {
        (IconName::PanelRightClose, lang.tr("Hide right pane"))
    } else {
        (IconName::PanelRightOpen, lang.tr("Show right pane"))
    };
    let right_toggle = Button::new("toggle-right-pane")
        .icon(toggle_icon)
        .ghost()
        .xsmall()
        .accessibility_label(toggle_tip)
        .tooltip(toggle_tip)
        .on_click(on_message(
            root,
            Message::Layout(LayoutEvent::ToggleRightPane),
        ));

    div()
        .w_full()
        .h(px(crate::ui::PANE_HEADER_HEIGHT))
        .pt(px(3.0))
        .px(px(4.0))
        .bg(card)
        .border_1()
        .border_color(border)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(inner)
        .child(right_toggle)
        .into_any_element()
}
