use iced::widget::Id;
use iced::widget::operation::{Animation, scrollable as scrollable_op};
use iced::widget::scrollable::{AbsoluteOffset, Direction, Scrollbar};
use iced::{
    Alignment, Color, Element, Font, Length, Padding, Task, Widget as _, font, mouse,
    widget::{Space, button, container, mouse_area, row, svg, text},
};

use super::PANE_HEADER_HEIGHT;
use super::icons::{
    CHEVRON_LEFT, CHEVRON_RIGHT, CLOSE, PANEL_RIGHT_CLOSE, PANEL_RIGHT_OPEN, PLUS, icon_action,
    with_tooltip,
};
use super::styles::{bordered_bar_style, session_tab_style, tab_close_button_style};
use super::theme;
use crate::app::{ConversationState, SessionEndStatus, SessionTab, conversation::TabBarDirection};
use crate::widgets::scoped_scrollable::scrollable;
use crate::{CenterPaneEvent, ConversationEvent};
use crabot::i18n::Lang;

/// Vertical padding above the tabs inside the bar (tabs extend to the bar's bottom edge).
const BAR_VPAD: f32 = 3.0;
/// Height of a single tab — fills the bar down to its bottom border.
const TAB_HEIGHT: f32 = PANE_HEADER_HEIGHT - BAR_VPAD;
/// Edge length of the square close button inside a tab.
const CLOSE_SIZE: f32 = 16.0;
/// Widget id for the tab bar scrollable — used to programmatically scroll it.
const TAB_BAR_ID: Id = Id::new("tab-bar");
/// Horizontal scroll step in pixels per arrow-click.
pub(crate) const TAB_SCROLL_STEP: f32 = 120.0;

/// Return a task that scrolls the tab bar to the given absolute horizontal offset.
pub(crate) fn scroll_tab_bar_to(target_x: f32) -> Task<()> {
    scrollable_op::scroll_to(
        TAB_BAR_ID.clone(),
        AbsoluteOffset {
            x: Some(target_x),
            y: None,
        },
        Animation::Instant,
    )
}

/// Build the session tab bar displayed at the top of the center pane.
pub(crate) fn session_tabs(
    conversation: &ConversationState,
    lang: Lang,
    right_pane_collapsed: bool,
) -> Element<'_, CenterPaneEvent> {
    let viewing_number = conversation.viewing_tab_number();
    let mut tabs: Vec<Element<'_, CenterPaneEvent>> = conversation
        .session_tabs
        .iter()
        .map(|tab| tab_button(tab, tab.number == viewing_number, lang))
        .collect();
    tabs.push(icon_action(
        PLUS,
        lang.tr("New session"),
        CenterPaneEvent::Conversation(ConversationEvent::NewSession),
    ));

    let bar = scrollable(row(tabs).spacing(4).align_y(Alignment::Center))
        .direction(Direction::Horizontal(
            Scrollbar::new().width(0).scroller_width(0),
        ))
        .width(Length::Fill)
        .height(Length::Shrink)
        .id(TAB_BAR_ID.clone())
        .on_scroll(|scroll| CenterPaneEvent::TabBarScrolled(scroll.viewport));

    let (toggle_icon, toggle_tip) = if right_pane_collapsed {
        (PANEL_RIGHT_OPEN, "Show right pane")
    } else {
        (PANEL_RIGHT_CLOSE, "Hide right pane")
    };

    container(
        row![
            arrow_button(CHEVRON_LEFT, TabBarDirection::Left, conversation),
            bar,
            arrow_button(CHEVRON_RIGHT, TabBarDirection::Right, conversation),
            icon_action(
                toggle_icon,
                lang.tr(toggle_tip),
                CenterPaneEvent::ToggleRightPane
            ),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(PANE_HEADER_HEIGHT))
    .padding(Padding::new(0.0).top(BAR_VPAD).horizontal(4.0))
    .style(bordered_bar_style)
    .boxed()
}

/// Localize a fixed "Session N"-style tab label ("Session 2", "Session 1-2")
/// for display. English is the identity; other languages translate the
/// label only — tab labels are never persisted, so this is pure rendering.
pub(super) fn localize_tab_label(label: &str, lang: Lang) -> String {
    match label.strip_prefix("Session ") {
        Some(rest) => lang.tr("Session {}").replacen("{}", rest, 1),
        None => label.to_string(),
    }
}

/// Build a single session tab: status dot, label with tooltip, close button.
fn tab_button<'a>(tab: &'a SessionTab, active: bool, lang: Lang) -> Element<'a, CenterPaneEvent> {
    let number = tab.number;
    let running = tab.running();

    // Status dot: ○ while streaming (orange while awaiting a task or retrying), ● when ended.
    let status = if running {
        let color = if tab.waiting_for_task() || tab.retrying() {
            theme::color_orange()
        } else {
            theme::color_accent()
        };
        Some(("○", color, 2.0))
    } else {
        tab.end_status.map(|s| ("●", end_status_color(s), 0.0))
    };

    let mut content: iced::widget::Row<Element<'a, CenterPaneEvent>> =
        row![].spacing(4).align_y(Alignment::Center);
    if let Some((glyph, color, raise)) = status {
        content = content.push(
            container(text(glyph).size(9.0).color(color))
                .padding(Padding::new(0.0).bottom(raise))
                .boxed(),
        );
    }

    let label = text(localize_tab_label(&tab.tab_title(), lang))
        .size(12.0)
        .font(Font {
            weight: if active {
                font::Weight::Bold
            } else {
                font::Weight::Normal
            },
            ..Font::DEFAULT
        });

    // Tooltip with session info — title, falling back to the session id.
    let tip = if tab.session.title.is_empty() {
        &tab.session.id
    } else {
        &tab.session.title
    };
    content = content.push(with_tooltip(label.boxed(), tip));

    // Close button — disabled while this tab is running; the glyph also stays muted on hover.
    let close = button(tinted_icon(CLOSE, CLOSE_SIZE, !running))
        .on_press_maybe(
            (!running).then(|| CenterPaneEvent::Conversation(ConversationEvent::CloseTab(number))),
        )
        .padding(0)
        .style(tab_close_button_style);
    content = content.push(close.boxed());

    button(container(content).center_y(Length::Fill))
        .on_press(CenterPaneEvent::Conversation(ConversationEvent::SwitchTab(
            number,
        )))
        .padding(Padding::from([4, 8]).top(6))
        .height(Length::Fixed(TAB_HEIGHT))
        .style(session_tab_style(active, running && !active))
        .boxed()
}

/// A small chevron arrow button for scrolling the tab bar. When the bar cannot
/// scroll further in `direction`, collapses to zero width so it doesn't affect
/// the row layout.
///
/// Uses a [`mouse_area`] so `on_press` fires on mouse-down, enabling press-and-hold
/// auto-repeat.  Hover feedback is driven by enter/exit events rather than a
/// [`button`] widget so that the area stays interactive even after the cursor is
/// dragged outside.
fn arrow_button<'a>(
    icon_data: &'static [u8],
    direction: TabBarDirection,
    conversation: &'a ConversationState,
) -> Element<'a, CenterPaneEvent> {
    let scroll = &conversation.tab_bar_scroll;
    let can_scroll = match direction {
        TabBarDirection::Left => scroll.can_scroll_left(),
        TabBarDirection::Right => scroll.can_scroll_right(),
    };
    // The TabBarScrollState is updated eagerly on arrow clicks and also from
    // `on_scroll` events, so it is always consistent.
    if !scroll.has_overflow() || !can_scroll {
        return Space::new()
            .width(0.0)
            .height(Length::Fixed(TAB_HEIGHT))
            .boxed();
    }

    let held = conversation.tab_bar_held_direction == Some(direction);
    let hovered = conversation.tab_bar_hovered_direction == Some(direction);
    let event = |e: ConversationEvent| CenterPaneEvent::Conversation(e);

    let area = mouse_area(
        container(tinted_icon(icon_data, 14.0, true))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .on_press(event(match direction {
        TabBarDirection::Left => ConversationEvent::TabBarScrollLeftHold,
        TabBarDirection::Right => ConversationEvent::TabBarScrollRightHold,
    }))
    .on_enter(event(ConversationEvent::TabBarArrowEnter(direction)))
    .on_exit(event(ConversationEvent::TabBarArrowExit))
    .interaction(mouse::Interaction::Pointer);

    container(area)
        .width(22.0)
        .height(Length::Fixed(TAB_HEIGHT))
        .align_y(Alignment::Center)
        .style(move |_theme: &iced::Theme| container::Style {
            background: (held || hovered).then(|| theme::color_hover().into()),
            ..container::Style::default()
        })
        .boxed()
}

/// An inline SVG icon tinted muted, brightening on hover if interactive.
fn tinted_icon<'a>(data: &'static [u8], size: f32, interactive: bool) -> svg::Svg<'a> {
    svg(svg::Handle::from_memory(data))
        .width(size)
        .height(size)
        .style(move |_theme, status| svg::Style {
            color: Some(match status {
                svg::Status::Hovered if interactive => theme::color_text_strong(),
                _ => theme::color_muted(),
            }),
        })
}

/// Map a session-end status to a dot color for the tab indicator.
fn end_status_color(status: SessionEndStatus) -> Color {
    match status {
        SessionEndStatus::Done => theme::color_success(),
        SessionEndStatus::Error => theme::color_danger_text(),
        SessionEndStatus::Cancelled => theme::color_warning(),
    }
}
