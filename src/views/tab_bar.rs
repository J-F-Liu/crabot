//! A compact local tab bar, replacing `iced_aw`'s `TabBar`.

use iced::{
    Alignment, Background, Border, Element, Length, Theme, Widget,
    border::Radius,
    widget::scrollable::{Direction, Scrollbar},
    widget::{button, row, text},
};

use super::theme::{
    color_accent, color_accent_hover, color_border, color_on_accent, color_surface,
    color_text_strong,
};
use crate::widgets::scoped_scrollable::scrollable;

const TAB_RADIUS: Radius = Radius {
    top_left: 6.0,
    top_right: 6.0,
    bottom_right: 0.0,
    bottom_left: 0.0,
};

/// Standalone top-rounded tab, or a square segment joined into one control.
#[derive(Clone, Copy)]
enum TabVariant {
    Classic,
    Segmented,
}

impl TabVariant {
    fn border(self) -> Border {
        let radius = match self {
            Self::Classic => TAB_RADIUS,
            Self::Segmented => Radius::default(),
        };
        Border {
            color: color_border(),
            width: 1.0,
            radius,
        }
    }
}

/// Accent when active, accent-hover on hover, surface otherwise.
fn tab_style(
    active: bool,
    variant: TabVariant,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = if active {
            color_accent()
        } else if hovered {
            color_accent_hover()
        } else {
            color_surface()
        };

        button::Style {
            background: Some(Background::Color(background)),
            text_color: if active || hovered {
                color_on_accent()
            } else {
                color_text_strong()
            },
            border: variant.border(),
            ..button::Style::default()
        }
    }
}

fn tab_button<'a, M: Clone + 'a>(
    (label, active, on_press): (String, bool, M),
    variant: TabVariant,
) -> Element<'a, M> {
    button(text(label).size(13))
        .on_press(on_press)
        .padding([4, 10])
        .width(Length::Shrink)
        .style(tab_style(active, variant))
        .boxed()
}

/// Build a row of standalone tabs from `(label, active, message)` triples.
pub(crate) fn tab_bar<'a, M: Clone + 'a>(
    tabs: impl IntoIterator<Item = (String, bool, M)>,
) -> Element<'a, M> {
    row(tabs
        .into_iter()
        .map(|tab| tab_button(tab, TabVariant::Classic)))
    .spacing(2)
    .align_y(Alignment::Center)
    .boxed()
}

/// Build a joined segmented control from `(label, active, message)` triples.
pub(crate) fn segmented_tab_bar<'a, M: Clone + 'a>(
    tabs: impl IntoIterator<Item = (String, bool, M)>,
) -> Element<'a, M> {
    row(tabs
        .into_iter()
        .map(|tab| tab_button(tab, TabVariant::Segmented)))
    .spacing(-1.0) // overlap adjacent 1px borders into a single divider
    .align_y(Alignment::Center)
    .boxed()
}

/// Like [`tab_bar`], but scrolls horizontally so many tabs remain reachable.
pub(crate) fn scrollable_tab_bar<'a, M: Clone + 'a>(
    tabs: impl IntoIterator<Item = (String, bool, M)>,
) -> Element<'a, M> {
    scrollable(tab_bar(tabs))
        .direction(Direction::Horizontal(Scrollbar::hidden()))
        .width(Length::Fill)
        .height(Length::Shrink)
        .boxed()
}
