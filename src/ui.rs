//! GPUI presentation layer: root view, panes, settings, theme, notice, widgets.

pub mod app_view;
pub mod icons;
pub mod modal;
pub mod notice;
pub mod panes;
pub mod settings;
pub mod theme;
pub mod update_banner;
pub mod widgets;

/// Height of the top bar shared by the center tab bar and the right pane header.
pub(crate) const PANE_HEADER_HEIGHT: f32 = 30.0;
