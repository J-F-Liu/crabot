//! GPUI session tab bar for the center pane.

use crabot::i18n::Lang;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::session_tab::SessionEndStatus;
use crate::app::{ConversationEvent, ConversationState, LayoutEvent, Message};
use crate::app_view::AppView;
use crate::widgets::{dispatch_deferred, on_message};

/// Build the session tab bar displayed at the top of the center pane.
pub(crate) fn session_tabs_bar(
    conversation: &ConversationState,
    right_visible: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let numbers: Vec<usize> = conversation.session_tabs.iter().map(|t| t.number).collect();
    let mut bar = TabBar::new("session-tabs")
        .small()
        .menu(true)
        .selected_index(conversation.viewing);

    for tab in &conversation.session_tabs {
        let number = tab.number;
        let label = crate::views::modal::localize_tab_label(&tab.tab_title(), lang);
        let prefix = if tab.running() {
            Some(Spinner::new().xsmall().into_any_element())
        } else {
            tab.end_status.map(|status| {
                let icon = match status {
                    SessionEndStatus::Done => IconName::CircleCheck,
                    SessionEndStatus::Error => IconName::CircleAlert,
                    SessionEndStatus::Cancelled => IconName::CircleX,
                };
                Icon::from(icon).size(px(14.0)).into_any_element()
            })
        };
        let close_root = root.clone();
        let close = Button::new(("session-tab-close", number))
            .icon(IconName::Close)
            .ghost()
            .xsmall()
            .accessibility_label(lang.tr("Close tab"))
            .tooltip(lang.tr("Close tab"))
            .disabled(tab.running())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                dispatch_deferred(
                    &close_root,
                    window,
                    cx,
                    vec![Message::Conversation(ConversationEvent::CloseTab(number))],
                );
            });
        let mut item = Tab::new().label(label).suffix(close);
        if let Some(prefix) = prefix {
            item = item.prefix(prefix);
        }
        bar = bar.child(item);
    }

    let switch_root = root.clone();
    let bar = bar.on_click(move |ix: &usize, window, cx| {
        if let Some(&number) = numbers.get(*ix) {
            dispatch_deferred(
                &switch_root,
                window,
                cx,
                vec![Message::Conversation(ConversationEvent::SwitchTab(number))],
            );
        }
    });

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
        .h(px(super::PANE_HEADER_HEIGHT))
        .flex()
        .flex_row()
        .items_center()
        .child(div().flex_1().min_w_0().child(bar))
        .child(new_session)
        .child(right_toggle)
        .into_any_element()
}
