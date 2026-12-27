//! User Interface page: language, theme style, and chat font scale.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::Slider;
use gpui_kit::{
    AnyElement, App as GpuiApp, Hsla, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, Window, div, px,
};

use super::{SettingsEvent, SettingsState, hint_label, settings_event_message, settings_heading};
use crate::app_view::{AppView, Bindings, SelectKey, SliderKey};
use crate::views::theme::{preset_preview, swatch_id};
use crate::widgets::on_message;
use crabot::i18n::Lang;
use crabot::settings::ThemePreset;

/// Renders the User Interface page.
pub(super) fn user_interface_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;

    let mut language_box = GroupBox::new()
        .id("settings-ui-language")
        .title(lang.tr("Language"))
        .outline()
        .w_full();
    if let Some(select) = super::settings_select(&SelectKey::Language, bindings) {
        language_box = language_box.child(
            select
                .id("settings-language-select")
                .placeholder(lang.tr("Language"))
                .accessibility_label(lang.tr("Language")),
        );
    }

    let mut font_box = GroupBox::new()
        .id("settings-ui-font-scale")
        .title(lang.tr("Font scale"))
        .outline()
        .w_full();
    let mut scale_row = div().w_full().flex().items_center().gap_2();
    if let Some(e) = bindings.slider(SliderKey::FontScale) {
        scale_row = scale_row.child(div().flex_1().child(Slider::new(&e).w_full()));
    }
    scale_row = scale_row.child(Label::new(format!(
        "{}%",
        (state.font_scale * 100.0).round() as i32
    )));
    font_box = font_box.child(
        v_flex().w_full().gap_1().child(scale_row).child(
            hint_label(lang.tr("Chat text size; Ctrl + and Ctrl - also zoom."))
                .text_color(cx.theme().muted_foreground),
        ),
    );

    v_flex()
        .w_full()
        .gap_3()
        .child(settings_heading(lang.tr("User Interface")))
        .child(language_box)
        .child(theme_style_card(state, root, cx))
        .child(font_box)
        .into_any_element()
}

const SWATCH_PREVIEW_HEIGHT: f32 = 48.0;
const SWATCH_LABEL_MIN_HEIGHT: f32 = 28.0;

/// Six theme presets laid out as clickable palette previews.
fn theme_style_card(state: &SettingsState, root: &WeakEntity<AppView>, cx: &GpuiApp) -> GroupBox {
    let lang = state.language;
    let selected_theme = state.theme;

    let mut swatches = h_flex().w_full().gap_2().items_start();
    for preset in ThemePreset::ALL {
        swatches = swatches.child(theme_swatch(
            preset,
            lang,
            preset == selected_theme,
            root,
            cx,
        ));
    }

    GroupBox::new()
        .id("settings-ui-theme-style")
        .title(lang.tr("Theme style"))
        .outline()
        .w_full()
        .child(
            v_flex().w_full().gap_2().child(swatches).child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        hint_label(
                            lang.tr("Choose the theme that best matches your surroundings."),
                        )
                        .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        hint_label(lang.tr(selected_theme.recommendation()))
                            .text_color(cx.theme().muted_foreground),
                    ),
            ),
        )
}

/// One clickable palette preview tile in the horizontal theme picker.
fn theme_swatch(
    preset: ThemePreset,
    lang: Lang,
    selected: bool,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let preview = preset_preview(preset);
    let fixed_line = |color: Hsla, w: f32| div().w(px(w)).h(px(3.0)).rounded(px(1.5)).bg(color);
    let flex_line = |color: Hsla| div().flex_1().h(px(3.0)).rounded(px(1.5)).bg(color);

    let mini_card = div()
        .w_full()
        .flex_1()
        .min_h_0()
        .p_1()
        .rounded(px(3.0))
        .bg(preview.card)
        .border_1()
        .border_color(preview.border)
        .child(
            v_flex()
                .w_full()
                .gap(px(3.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_1()
                        .child(flex_line(preview.text))
                        .child(div().w(px(12.0))),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_1()
                        .child(div().w(px(20.0)))
                        .child(flex_line(preview.muted)),
                ),
        );

    let preview_panel = div()
        .w_full()
        .h(px(SWATCH_PREVIEW_HEIGHT))
        .p_1()
        .rounded(px(6.0))
        .border_2()
        .bg(preview.bg)
        .border_color(if selected {
            cx.theme().primary
        } else {
            preview.border
        })
        .child(
            v_flex()
                .w_full()
                .h_full()
                .gap_1()
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_1()
                        .child(fixed_line(preview.accent, 16.0))
                        .child(flex_line(preview.muted)),
                )
                .child(mini_card),
        );

    let label = div()
        .w_full()
        .min_h(px(SWATCH_LABEL_MIN_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Label::new(lang.tr(preset.label()))
                .text_size(px(11.0))
                .text_color(if selected {
                    cx.theme().primary
                } else {
                    cx.theme().foreground
                }),
        );

    Button::new(swatch_id(preset))
        .ghost()
        .flex_1()
        .min_w_0()
        .h_auto()
        .p_1()
        .accessibility_label(lang.tr(preset.label()))
        .tooltip(lang.tr(preset.recommendation()))
        .on_click(on_message(
            root,
            settings_event_message(SettingsEvent::SetThemePreset(preset)),
        ))
        .child(
            v_flex()
                .w_full()
                .items_center()
                .gap_1()
                .child(preview_panel)
                .child(label),
        )
        .into_any_element()
}
