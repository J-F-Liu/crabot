//! Shared default-style GPUI builders for settings pages.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, Div, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, TextAlign, WeakEntity, Window, div, px, relative,
};

use crate::app::settings::state::SettingsState;
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::ui::icons::disclosure_icon;
use crate::ui::theme::{active_colors, input_background};
use crate::ui::widgets::{
    PlainFramedSelect, PlainSelect, framed_select, on_message, text_button_variant,
};
use crabot::i18n::Lang;

/// Click callback posting a settings or sub-page event after the callback returns.
pub(crate) fn settings_click(
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static {
    on_message(root, settings_event_message(event))
}

fn settings_input_h(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
    height: f32,
) -> Option<Input> {
    let entity = bindings.input(key)?;
    let c = active_colors(cx);
    let input = Input::new(&entity)
        .small()
        .text_size(px(13.0))
        .aria_label(label.to_string());
    Some(
        gpui_kit::Styled::h(input, px(height))
            .w_full()
            .rounded(px(2.0))
            .bg(input_background(cx))
            .border_color(c.border_strong),
    )
}

/// Standard 1.6.0 single-line field (`text_input` with 4px padding).
pub(crate) fn settings_input(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Input> {
    settings_input_h(key, bindings, label, cx, 26.0)
}

/// Compact field matching 1.6.0's 2px-padding numeric/utility inputs.
pub(crate) fn settings_input_compact(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Input> {
    settings_input_h(key, bindings, label, cx, 22.0)
}

pub(crate) fn settings_textarea(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Textarea> {
    let entity = bindings.textarea(key)?;
    let c = active_colors(cx);
    Some(
        Textarea::new(&entity)
            .small()
            .text_size(px(13.0))
            .line_height(relative(1.375))
            .rounded(px(2.0))
            .bg(input_background(cx))
            .border_color(c.border_strong)
            .aria_label(label.to_string()),
    )
}

/// Framed select for a settings key. `build` customizes the inner select before
/// the fixed-height frame wraps it.
pub(crate) fn settings_select(
    key: &SelectKey,
    bindings: &Bindings,
    height: f32,
    build: impl FnOnce(PlainSelect) -> PlainSelect,
) -> Option<PlainFramedSelect> {
    let state = bindings.select(key)?;
    let select = build(Select::new(&state).text_size(px(16.0)));
    Some(framed_select(state, select, height))
}

/// Standard 32px settings select.
pub(crate) fn framed_settings_select(
    key: &SelectKey,
    bindings: &Bindings,
) -> Option<PlainFramedSelect> {
    settings_select(key, bindings, 32.0, |select| select)
}

/// Compact 27px select used by card forms.
pub(crate) fn compact_settings_select(
    key: &SelectKey,
    bindings: &Bindings,
) -> Option<PlainFramedSelect> {
    settings_select(key, bindings, 27.0, |select| select.text_size(px(12.0)))
}

fn card_surface(cx: &GpuiApp, bg: gpui_kit::Rgba, radius: f32) -> Div {
    v_flex()
        .w_full()
        .rounded(px(radius))
        .border_1()
        .border_color(active_colors(cx).border)
        .bg(bg)
}

/// Recessed settings card matching the 1.6.0 iced form cards.
pub(crate) fn settings_card(cx: &GpuiApp) -> Div {
    card_surface(cx, active_colors(cx).recessed, 8.0)
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
}

/// Nested card used for model details and editable key/value rows.
pub(crate) fn sub_card(cx: &GpuiApp) -> Div {
    card_surface(cx, active_colors(cx).card, 6.0)
        .gap(px(4.0))
        .p(px(8.0))
}

fn hrule(color: gpui_kit::Rgba) -> Div {
    div().w_full().h(px(1.0)).flex_shrink_0().bg(color)
}

/// Thin divider in the border color.
pub(crate) fn card_rule(cx: &GpuiApp) -> Div {
    hrule(active_colors(cx).border)
}

/// Thin divider in the accent color.
pub(crate) fn accent_rule(cx: &GpuiApp) -> Div {
    hrule(active_colors(cx).accent)
}

/// Label with a stable id derived from its text and a caller-supplied prefix.
fn named_label(prefix: &str, text: impl Into<SharedString>) -> Label {
    let text = text.into();
    Label::new(text.clone())
        .id(format!("{prefix}-{}", text.as_ref()))
        .line_height(relative(1.375))
}

/// Bold muted title inside a settings card.
pub(crate) fn section_title(title: impl Into<SharedString>, cx: &GpuiApp) -> Label {
    named_label("settings-section-title", title)
        .font_weight(FontWeight::BOLD)
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
}

/// Muted 11px hint line used throughout settings forms.
pub(crate) fn hint(cx: &GpuiApp, text: impl Into<SharedString>) -> Label {
    named_label("settings-hint", text)
        .text_size(px(11.0))
        .text_color(cx.theme().muted_foreground)
}

/// Small error text for settings forms and list footers.
pub(crate) fn error_label(cx: &GpuiApp, text: impl Into<SharedString>, size: f32) -> Label {
    named_label("settings-error", text)
        .text_size(px(size))
        .text_color(active_colors(cx).danger_text)
}

/// Right-aligned 90px label cell used by inline settings form rows.
pub(crate) fn form_label(label: impl Into<SharedString>, cx: &GpuiApp) -> Div {
    div()
        .w(px(90.0))
        .flex_shrink_0()
        .flex()
        .justify_end()
        .child(
            named_label("settings-form-label", label)
                .w_full()
                .text_align(TextAlign::Right)
                .text_size(px(14.0))
                .text_color(active_colors(cx).text),
        )
}

/// One inline form row: right-aligned label column plus a fill-width control.
pub(crate) fn form_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &GpuiApp,
) -> Div {
    h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(form_label(label, cx))
        .child(div().flex_1().min_w_0().child(control))
}

/// Top-aligned variant for multi-line controls.
fn form_row_top(label: impl Into<SharedString>, control: impl IntoElement, cx: &GpuiApp) -> Div {
    h_flex()
        .w_full()
        .gap(px(10.0))
        .items_start()
        .child(div().pt(px(3.0)).child(form_label(label, cx)))
        .child(div().flex_1().min_w_0().child(control))
}

/// Muted ✕ delete button matching the 1.6.0 list rows.
pub(crate) fn delete_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cx: &GpuiApp,
) -> Button {
    let c = active_colors(cx);
    Button::new(id)
        .custom(text_button_variant(
            cx,
            c.text_muted.into(),
            c.danger_text.into(),
        ))
        .xsmall()
        .rounded(ButtonRounded::Small)
        .label("✕")
        .accessibility_label(label)
        .on_click(settings_click(root, event))
}

/// Key/value input row with a trailing delete button for editable list entries.
pub(crate) fn key_value_row(
    key_input: Option<Input>,
    value_input: Option<Input>,
    delete: Button,
    cx: &GpuiApp,
) -> Div {
    sub_card(cx).child(
        h_flex()
            .w_full()
            .gap(px(8.0))
            .items_center()
            .child(div().flex_1().flex_grow(2.0).min_w_0().children(key_input))
            .child(
                div()
                    .flex_1()
                    .flex_grow(3.0)
                    .min_w_0()
                    .children(value_input),
            )
            .child(delete),
    )
}

fn field_stack(control: Option<AnyElement>, hint_text: &str, cx: &GpuiApp) -> Div {
    let mut col = v_flex().w_full().gap(px(4.0));
    if let Some(control) = control {
        col = col.child(control);
    }
    if !hint_text.is_empty() {
        col = col.child(hint(cx, hint_text));
    }
    col
}

pub(crate) fn input_field(label: &str, hint_text: &str, input: Option<Input>, cx: &GpuiApp) -> Div {
    let control = field_stack(input.map(|input| input.into_any_element()), hint_text, cx);
    form_row(label, control, cx)
}

pub(crate) fn textarea_field(
    label: &str,
    hint_text: &str,
    area: Option<Textarea>,
    cx: &GpuiApp,
) -> Div {
    let control = field_stack(area.map(|area| area.into_any_element()), hint_text, cx);
    form_row_top(label, control, cx)
}

pub(crate) fn save_action_row(
    state: &SettingsState,
    tab: SettingsTab,
    on_save: SettingsEvent,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let lang = state.language;
    let label = if state.save_feedback == Some(tab) {
        lang.tr("Saved ✓")
    } else {
        lang.tr("Save")
    };
    div()
        .w_full()
        .flex()
        .justify_end()
        .pt(px(8.0))
        .child(
            Button::new(("settings-save", tab as usize))
                .primary()
                .small()
                .h(px(28.0))
                .px(px(10.0))
                .text_size(px(13.0))
                .label(label)
                .on_click(on_message(root, settings_event_message(on_save))),
        )
        .into_any_element()
}

pub(crate) fn settings_heading(title: impl Into<SharedString>, cx: &GpuiApp) -> Label {
    named_label("settings-heading", title)
        .font_weight(FontWeight::BOLD)
        .text_size(px(13.0))
        .text_color(active_colors(cx).accent)
}

/// Disclosure button for collapsible cards and sections.
pub(crate) fn collapse_toggle(
    id: impl Into<gpui_kit::ElementId>,
    expanded: bool,
    accessibility: impl Into<SharedString>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cx: &GpuiApp,
    content: impl IntoElement,
) -> Button {
    let foreground = cx.theme().foreground;
    Button::new(id)
        .custom(text_button_variant(
            cx,
            cx.theme().muted_foreground,
            cx.theme().primary,
        ))
        .small()
        .h_auto()
        .px(px(0.0))
        .py(px(0.0))
        .icon(disclosure_icon(expanded))
        .accessibility_label(accessibility)
        .on_click(settings_click(root, event))
        .child(div().text_color(foreground).child(content))
}

/// Label + localized "+ Add" action with indented sub-cards beneath.
pub(crate) fn add_section(
    label: &str,
    lang: Lang,
    add_id: impl Into<gpui_kit::ElementId>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cards: Vec<AnyElement>,
    cx: &GpuiApp,
) -> Div {
    let header = h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(form_label(label.to_string(), cx))
        .child(
            Button::new(add_id)
                .secondary()
                .small()
                .h(px(24.0))
                .px(px(10.0))
                .text_size(px(12.0))
                .border_1()
                .border_color(active_colors(cx).border)
                .label(lang.tr("+ Add"))
                .on_click(settings_click(root, event)),
        );
    let mut section = v_flex().w_full().gap(px(6.0)).child(header);
    if !cards.is_empty() {
        section = section.child(
            div()
                .w_full()
                .pl(px(100.0))
                .child(v_flex().w_full().gap(px(6.0)).children(cards)),
        );
    }
    section
}
