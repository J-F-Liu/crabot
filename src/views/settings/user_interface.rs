//! User Interface page: language, theme style, and chat font scale.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::Slider;
use gpui_kit::{
    AnyElement, App as GpuiApp, Hsla, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, Window, div, px, relative,
};

use super::{
    SettingsEvent, SettingsState, hint, section_title, settings_card, settings_event_message,
    settings_heading,
};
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

    let mut language_box = settings_card(cx)
        .py(px(6.0))
        .child(section_title(lang.tr("Language"), cx));
    if let Some(select) = super::settings_select(&SelectKey::Language, bindings, cx) {
        language_box = language_box.child(
            div().w(px(220.0)).child(
                select
                    .id("settings-language-select")
                    .h(px(28.0))
                    .text_size(px(13.0))
                    .placeholder(lang.tr("Language"))
                    .accessibility_label(lang.tr("Language")),
            ),
        );
    }

    let mut scale_row = div().w_full().flex().items_center().gap_2();
    if let Some(e) = bindings.slider(SliderKey::FontScale) {
        scale_row = scale_row.child(Slider::new(&e).w(px(220.0)));
    }
    scale_row = scale_row.child(
        div().w(px(44.0)).child(
            Label::new(format!("{}%", (state.font_scale * 100.0).round() as i32))
                .text_size(px(13.0))
                .line_height(relative(1.375)),
        ),
    );
    let font_box = settings_card(cx)
        .py(px(6.0))
        .child(section_title(lang.tr("Font scale"), cx))
        .child(scale_row)
        .child(hint(
            cx,
            lang.tr("Chat text size; Ctrl + and Ctrl - also zoom."),
        ));

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(settings_heading(lang.tr("User Interface"), cx))
        .child(language_box)
        .child(theme_style_card(state, root, cx))
        .child(font_box)
        .into_any_element()
}

const SWATCH_PREVIEW_HEIGHT: f32 = 48.0;
const SWATCH_LABEL_MIN_HEIGHT: f32 = 28.0;

/// Six theme presets laid out as clickable palette previews.
fn theme_style_card(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> gpui_kit::Div {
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

    settings_card(cx)
        .py(px(6.0))
        .child(section_title(lang.tr("Theme style"), cx))
        .child(swatches)
        .child(hint(
            cx,
            lang.tr("Choose the theme that best matches your surroundings."),
        ))
        .child(hint(cx, lang.tr(selected_theme.recommendation())))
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
    let fixed_line = |color: Hsla, w: f32| {
        div()
            .w(px(w))
            .h(px(3.0))
            .flex_shrink_0()
            .rounded(px(1.5))
            .bg(color)
    };
    let flex_line = |color: Hsla| {
        div()
            .flex_grow(1.0)
            .flex_basis(px(0.0))
            .h(px(3.0))
            .rounded(px(1.5))
            .bg(color)
    };

    let mini_card = div()
        .w_full()
        .px(px(5.0))
        .py(px(4.0))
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
                        .child(flex_line(preview.text).flex_grow(3.0))
                        .child(div().flex_grow(2.0).flex_basis(px(0.0))),
                )
                .child(
                    h_flex()
                        .w_full()
                        .child(flex_line(preview.muted).flex_grow(2.0))
                        .child(div().flex_grow(3.0).flex_basis(px(0.0))),
                ),
        );

    let preview_panel = div()
        .w_full()
        .h(px(SWATCH_PREVIEW_HEIGHT))
        .px(px(6.0))
        .py(px(5.0))
        .flex()
        .flex_col()
        .justify_center()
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
                .gap(px(4.0))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.0))
                        .child(fixed_line(preview.accent, 16.0))
                        .child(flex_line(preview.muted)),
                )
                .child(mini_card),
        );

    let label = div()
        .w_full()
        .h(px(SWATCH_LABEL_MIN_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Label::new(lang.tr(preset.label()))
                .text_size(px(11.0))
                .line_height(relative(1.375))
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
                .gap(px(5.0))
                .child(preview_panel)
                .child(label),
        )
        .into_any_element()
}
