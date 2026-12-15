//! User Interface page: language, theme style, font scale, and renderer backend.

use iced::{
    Alignment, Border, Color, Element, Length, Widget,
    widget::{Space, button, column, container, row, text},
};

use super::{SettingsEvent, SettingsState, form_card_style, hint, section_header, section_title};
use crate::views::styles::secondary_dropdown_style;
use crate::views::theme::{self, color_accent, color_hover, color_pressed, color_text_strong};
use crate::widgets::dropdown::DropDown;
use crabot::i18n::Lang;
use crabot::settings::{FONT_SCALE_MAX, FONT_SCALE_MIN, FONT_SCALE_STEP, ThemePreset};

/// Renders the User Interface page.
pub(super) fn user_interface_page<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    column![
        section_header(lang.tr("User Interface")),
        language_card(state),
        theme_style_card(state),
        font_scale_card(state),
        renderer_backend_card(state),
    ]
    .spacing(8)
    .boxed()
}

/// Titled settings card: muted bold title over the given body.
fn card<'a>(
    title: &'static str,
    body: impl Widget<SettingsEvent, iced::Theme, iced::Renderer> + 'a,
) -> Element<'a, SettingsEvent> {
    container(column![section_title(title), body].spacing(6))
        .padding([6, 12])
        .style(form_card_style)
        .width(Length::Fill)
        .boxed()
}

/// Dropdown entry: the label shown to the user plus the value it selects.
#[derive(Clone, Copy, PartialEq)]
struct Choice<'a, T> {
    label: &'a str,
    value: T,
}

impl<T> std::fmt::Display for Choice<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label)
    }
}

/// The dropdown shared by every page-level choice.
fn picker<'a, T>(
    options: Vec<T>,
    selected: Option<T>,
    on_select: impl Fn(T) -> SettingsEvent + 'a,
) -> Element<'a, SettingsEvent>
where
    T: ToString + PartialEq + Clone + 'a,
{
    DropDown::new(options, selected, on_select)
        .width(Length::Fixed(220.0))
        .text_size(13)
        .style(secondary_dropdown_style)
        .boxed()
}

/// Language picker card.
fn language_card(state: &SettingsState) -> Element<'_, SettingsEvent> {
    let lang = state.language;
    card(
        lang.tr("Language"),
        picker(Lang::ALL.to_vec(), Some(lang), SettingsEvent::SetLanguage),
    )
}

/// Height of the mini palette preview inside a theme tile.
const SWATCH_PREVIEW_HEIGHT: f32 = 48.0;
/// Fixed label height so tiles align with one- or two-line names.
const SWATCH_LABEL_HEIGHT: f32 = 28.0;

/// Six theme presets laid out as clickable palette previews.
fn theme_style_card(state: &SettingsState) -> Element<'_, SettingsEvent> {
    let lang = state.language;
    let selected_theme = state.theme;
    let swatches = ThemePreset::ALL
        .into_iter()
        .map(|preset| theme_swatch(preset, lang.tr(preset.label()), preset == selected_theme))
        .collect::<Vec<_>>();

    card(
        lang.tr("Theme style"),
        column![
            row(swatches).spacing(8).align_y(Alignment::Start),
            hint(lang.tr("Choose the theme that best matches your surroundings.")),
            hint(lang.tr(selected_theme.recommendation())),
        ]
        .spacing(6),
    )
}

/// One clickable palette preview tile in the horizontal theme picker.
fn theme_swatch(
    preset: ThemePreset,
    label: &'static str,
    selected: bool,
) -> Element<'static, SettingsEvent> {
    let preview = theme::preset_preview(preset);
    let mini_card = container(
        column![
            row![
                preview_line(preview.text, Length::FillPortion(3)),
                Space::new().width(Length::FillPortion(2)),
            ]
            .width(Length::Fill),
            row![
                preview_line(preview.muted, Length::FillPortion(2)),
                Space::new().width(Length::FillPortion(3)),
            ]
            .width(Length::Fill),
        ]
        .spacing(3),
    )
    .padding([4, 5])
    .width(Length::Fill)
    .style(move |_: &iced::Theme| container::Style {
        background: Some(preview.card.into()),
        border: Border::default().rounded(3).width(1).color(preview.border),
        ..container::Style::default()
    });

    let preview_panel = container(
        column![
            row![
                preview_line(preview.accent, Length::Fixed(16.0)),
                preview_line(preview.muted, Length::Fill),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .width(Length::Fill),
            mini_card,
        ]
        .spacing(4),
    )
    .padding([5, 6])
    .width(Length::Fill)
    .height(Length::Fixed(SWATCH_PREVIEW_HEIGHT))
    .align_y(Alignment::Center)
    .style(move |_: &iced::Theme| container::Style {
        background: Some(preview.bg.into()),
        border: Border::default().rounded(6).width(2).color(if selected {
            color_accent()
        } else {
            preview.border
        }),
        ..container::Style::default()
    });

    button(
        column![
            preview_panel,
            container(
                text(label)
                    .size(11)
                    .width(Length::Fill)
                    .align_x(Alignment::Center)
            )
            .width(Length::Fill)
            .height(Length::Fixed(SWATCH_LABEL_HEIGHT))
            .align_y(Alignment::Center),
        ]
        .spacing(5),
    )
    .padding([4, 4])
    .width(Length::FillPortion(1))
    .style(swatch_button_style(selected))
    .on_press(SettingsEvent::SetThemePreset(preset))
    .boxed()
}

/// Rounded bar standing in for a text line in a theme preview tile.
fn preview_line(color: Color, width: impl Into<Length>) -> Element<'static, SettingsEvent> {
    container(Space::new())
        .width(width)
        .height(Length::Fixed(3.0))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(color.into()),
            border: Border::default().rounded(1.5),
            ..container::Style::default()
        })
        .boxed()
}

/// Swatch tile button: transparent at rest, tinted on hover or press.
fn swatch_button_style(selected: bool) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_: &iced::Theme, status: button::Status| button::Style {
        background: match status {
            button::Status::Hovered => Some(color_hover().into()),
            button::Status::Pressed => Some(color_pressed().into()),
            _ => None,
        },
        text_color: if selected {
            color_accent()
        } else {
            color_text_strong()
        },
        border: Border::default().rounded(8),
        ..button::Style::default()
    }
}

/// Chat font-scale slider card.
fn font_scale_card(state: &SettingsState) -> Element<'_, SettingsEvent> {
    let lang = state.language;
    let scale = state.font_scale;
    let slider = iced::widget::slider(
        FONT_SCALE_MIN..=FONT_SCALE_MAX,
        scale,
        SettingsEvent::SetFontScale,
    )
    .step(FONT_SCALE_STEP)
    .width(Length::Fixed(220.0));
    let percent = text(format!("{}%", (scale * 100.0).round() as i32))
        .size(13)
        .width(Length::Fixed(44.0));
    card(
        lang.tr("Font scale"),
        column![
            row![slider, percent].spacing(8).align_y(Alignment::Center),
            hint(lang.tr("Chat text size; Ctrl + and Ctrl - also zoom.")),
        ]
        .spacing(6),
    )
}

/// Renderer-backend presets as `(label, stored value)`.
const BACKEND_PRESETS: [(&str, &str); 3] =
    [("Auto", "auto"), ("Wgpu", "wgpu"), ("Software", "software")];

/// Renderer-backend picker card; takes effect after a restart.
fn renderer_backend_card<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let stored = state.iced_backend.trim();
    let options: Vec<Choice<'a, &'a str>> = BACKEND_PRESETS
        .iter()
        .map(|&(label, value)| Choice { label, value })
        .collect();
    // Preset match is case-insensitive; other stored values show verbatim.
    let selected = options
        .iter()
        .copied()
        .find(|o| o.value.eq_ignore_ascii_case(stored) || (o.value == "auto" && stored.is_empty()))
        .or_else(|| {
            (!stored.is_empty()).then_some(Choice {
                label: stored,
                value: stored,
            })
        });
    card(
        lang.tr("Renderer backend"),
        column![
            picker(options, selected, |o| SettingsEvent::SetIcedBackend(
                o.value.to_string()
            )),
            hint(lang.tr("Takes effect after a restart.")),
        ]
        .spacing(6),
    )
}
