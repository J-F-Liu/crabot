//! Inline monochrome SVG icons (Lucide), tinted via `svg::Style::color`.

use std::time::Duration;

use iced::{
    Element, Widget as _,
    widget::{button, container, svg, text, text::IntoFragment, tooltip},
};

use super::styles::{icon_button_style, tooltip_style};
use super::theme::{color_muted, color_text_strong};
use crabot::i18n::Lang;

/// Lucide "copy" icon.
pub(crate) const COPY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>"##;

/// Lucide "code" (`</>`) icon.
pub(crate) const CODE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"##;

/// Lucide "refresh-cw" icon.
pub(crate) const RESEND: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>"##;

/// Lucide "download" icon.
pub(crate) const DOWNLOAD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/></svg>"##;

/// Lucide "settings" gear icon.
pub(crate) const SETTINGS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/></svg>"##;

/// Lucide "x" close icon.
pub(crate) const CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>"##;

/// Lucide "trash-2" delete icon.
pub(crate) const TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>"##;

/// Lucide "chevron-left" icon.
pub(crate) const CHEVRON_LEFT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>"##;

/// Lucide "chevron-right" icon.
pub(crate) const CHEVRON_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"##;

/// Lucide "panel-right-close" icon.
pub(crate) const PANEL_RIGHT_CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m8 9 3 3-3 3"/></svg>"##;

/// Lucide "panel-right-open" icon.
pub(crate) const PANEL_RIGHT_OPEN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/><path d="m10 15-3-3 3-3"/></svg>"##;

/// Lucide "chevrons-right" icon.
pub(crate) const CHEVRONS_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 17 5-5-5-5"/><path d="m13 17 5-5-5-5"/></svg>"##;

/// Lucide "chevrons-down" icon.
pub(crate) const CHEVRONS_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m17 6-5 5-5-5"/><path d="m17 13-5 5-5-5"/></svg>"##;

/// Lucide "ellipsis" (more-horizontal) icon.
pub(crate) const MORE_HORIZONTAL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/></svg>"##;

/// Lucide "plus" icon.
pub(crate) const PLUS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"##;

/// Lucide "git-fork" icon.
pub(crate) const FORK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><path d="M18 12v2a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2v-2"/><line x1="12" x2="12" y1="9" y2="12"/></svg>"##;

/// Lucide "fold-vertical" icon, tweaked: two dashed rows in the middle, shorter arrows.
pub(crate) const COMPACT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="lucide lucide-fold-vertical-icon lucide-fold-vertical"><path d="M12 23v-5"/><path d="M12 6V1"/><path d="M4 10H2"/><path d="M10 10H8"/><path d="M16 10h-2"/><path d="M22 10h-2"/><path d="M4 14H2"/><path d="M10 14H8"/><path d="M16 14h-2"/><path d="M22 14h-2"/><path d="m15 21-3-3-3 3"/><path d="m15 3-3 3-3-3"/></svg>"##;

/// A tinted 14×14 SVG icon (no button wrapper).
pub(crate) fn svg_icon(icon: &'static [u8]) -> iced::widget::Svg<'static> {
    svg_icon_with_hover(icon, true)
}

/// Like [`svg_icon`], but `hover_highlight` can be disabled for rows that
/// are not actionable, so they do not react to the mouse.
#[must_use]
pub(crate) fn svg_icon_with_hover(
    icon: &'static [u8],
    hover_highlight: bool,
) -> iced::widget::Svg<'static> {
    svg(svg::Handle::from_memory(icon))
        .width(14)
        .height(14)
        .style(move |_theme, status| svg::Style {
            color: Some(match status {
                svg::Status::Hovered if hover_highlight => color_text_strong(),
                _ => color_muted(),
            }),
        })
}

/// A small SVG icon button with a tooltip shown below on hover.
#[must_use]
pub(crate) fn icon_action<M: Clone + 'static>(
    icon: &'static [u8],
    tip: &'static str,
    on_press: M,
) -> Element<'static, M> {
    with_tooltip(
        button(svg_icon(icon))
            .on_press(on_press)
            .padding(6)
            .style(icon_button_style)
            .boxed(),
        tip,
    )
}

/// Like [`icon_action`], but builds the message only when pressed.
#[must_use]
pub(crate) fn icon_action_with<'a, M: Clone + 'static>(
    icon: &'static [u8],
    tip: &'a str,
    on_press: impl Fn() -> M + 'a,
) -> Element<'a, M> {
    with_tooltip(
        button(svg_icon(icon))
            .on_press_with(on_press)
            .padding(6)
            .style(icon_button_style)
            .boxed(),
        tip,
    )
}

/// Wrap `content` in the standard dark tooltip shown below on hover.
#[must_use]
pub(crate) fn with_tooltip<'a, M: 'static>(
    content: Element<'a, M>,
    tip: impl IntoFragment<'a>,
) -> Element<'a, M> {
    tooltip(
        content,
        container(text(tip).size(11))
            .padding([3, 6])
            .style(tooltip_style),
    )
    .position(tooltip::Position::Bottom)
    .gap(4)
    .delay(Duration::from_millis(400))
    .boxed()
}

/// Chevron button that collapses or expands a section, with a tooltip.
#[must_use]
pub(crate) fn chevron_action<M: Clone + 'static>(
    expanded: bool,
    lang: Lang,
    on_press: M,
) -> Element<'static, M> {
    let (icon, tip) = if expanded {
        (CHEVRONS_DOWN, lang.tr("Collapse"))
    } else {
        (CHEVRONS_RIGHT, lang.tr("Expand"))
    };
    icon_action(icon, tip, on_press)
}
