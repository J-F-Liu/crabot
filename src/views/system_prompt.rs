//! System-prompt section field views (GPUI default components).

use std::path::PathBuf;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, ElementId, IntoElement as _, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, TextAlign, WeakEntity,
    Window, div, px,
};

use crate::app::{Message, PromptEvent, PromptMenu};
use crate::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::system::{AGENTS_MD, DATE, FilepathEntry, PREAMBLE, SKILLS, WORKSPACE};
use crate::widgets::{CheckboxExt as _, dispatch_deferred, framed_select, on_bool_message};
use crabot::i18n::Lang;

use super::icons;
use super::theme::input_background;
use gpui_kit::InteractiveElement as _;

pub(crate) fn expandable_header(
    name: &'static str,
    checked: bool,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            Checkbox::new(ElementId::from(format!("prompt-enable-{name}")))
                .label(lang.tr(name).to_string())
                .text_size(px(16.0))
                .center_label()
                .checked(checked)
                .on_change(on_bool_message(root, move |v| {
                    Message::Prompt(PromptEvent::ToggleEnabled(name, v))
                })),
        )
        .child(icons::disclosure_button(
            format!("prompt-expand-{name}"),
            expanded,
            lang,
            root,
            Message::Prompt(PromptEvent::ToggleExpanded(name)),
            cx,
        ))
        .into_any_element()
}

/// Two-column prompt row: leading label and trailing control.
fn field_row(label: impl gpui_kit::IntoElement, control: impl gpui_kit::IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .child(div().flex_1().min_w_0().child(label))
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

/// Styled select cell shared by prompt file pickers.
fn picker_control(key: &SelectKey, bindings: &Bindings) -> AnyElement {
    match bindings.select(key) {
        Some(e) => framed_select(e.clone(), Select::new(&e).small().text_size(px(16.0)), 30.0)
            .into_any_element(),
        None => div().into_any_element(),
    }
}

pub(crate) fn preamble_picker_view(
    checked: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let label = Checkbox::new("preamble-enable")
        .label(lang.tr(PREAMBLE).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(checked)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(PREAMBLE, v))
        }));
    // 1.6.0 refreshed the file list whenever the picker was opened.
    let refresh_root = root.clone();
    let picker = div()
        .id("preamble-picker-wrap")
        .w_full()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            dispatch_deferred(
                &refresh_root,
                window,
                cx,
                vec![Message::Prompt(PromptEvent::RefreshPreambleOptions)],
            );
        })
        .child(picker_control(&SelectKey::Preamble, bindings));
    field_row(label, picker)
}

/// Skills checkbox + multi-select popover of skill files.
pub(crate) fn skills_picker_view(
    enabled: bool,
    expanded: bool,
    options: &[FilepathEntry],
    selected: &[String],
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let summary = if selected.is_empty() {
        lang.tr("None selected").to_string()
    } else if selected.len() <= 2 {
        selected.join(", ")
    } else {
        selected[..2].join(", ") + "..."
    };

    let option_names: Vec<String> = options.iter().map(|e| e.display.clone()).collect();
    let selected_names: Vec<String> = selected.to_vec();
    let open_root = root.clone();
    let content_root = root.clone();
    let popover = Popover::new("skills-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(1.0))
        .p(px(4.0))
        .w(px(240.0))
        .open(expanded)
        .on_open_change(move |open: &bool, window: &mut Window, cx: &mut GpuiApp| {
            dispatch_deferred(
                &open_root,
                window,
                cx,
                vec![Message::Prompt(PromptEvent::MenuOpenChanged(
                    PromptMenu::Skills,
                    *open,
                ))],
            );
        })
        .trigger(
            Button::new("skills-trigger")
                .small()
                .w_full()
                .h(px(30.0))
                .text_size(px(16.0))
                .bg(input_background(cx))
                .dropdown_caret(true)
                .border_1()
                .border_color(cx.theme().border)
                .label(summary),
        )
        .content(move |_, _, _| -> AnyElement {
            let mut col = v_flex().w_full().gap_1();
            let content_root = content_root.clone();
            for name in &option_names {
                let checked = selected_names.contains(name);
                let toggle_name = name.clone();
                col = col.child(
                    Checkbox::new(ElementId::from(format!("skill-cb-{name}")))
                        .label(name.clone())
                        .checked(checked)
                        .on_change(on_bool_message(&content_root, move |v| {
                            Message::Prompt(PromptEvent::ToggleSkill(toggle_name.clone(), v))
                        })),
                );
            }
            div()
                .id("skills-popover-scroll")
                .w_full()
                .max_h(px(280.0))
                .child(col)
                .overflow_y_scroll()
                .into_any_element()
        });

    let label = Checkbox::new("skills-enable")
        .label(lang.tr(SKILLS).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(enabled)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(SKILLS, v))
        }));
    field_row(label, popover.into_any_element())
}

pub(crate) fn workspace_field_view(
    field: &(bool, PathBuf),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let label = Checkbox::new("workspace-enable")
        .label(lang.tr(WORKSPACE).to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(field.0)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(WORKSPACE, v))
        }));
    field_row(label, picker_control(&SelectKey::Workspace, bindings))
}

pub(crate) fn agents_md_field_view(
    field: &(bool, String),
    root: &WeakEntity<AppView>,
) -> AnyElement {
    Checkbox::new("agents-md-enable")
        .label(AGENTS_MD.to_string())
        .text_size(px(16.0))
        .center_label()
        .checked(field.0)
        .on_change(on_bool_message(root, |v| {
            Message::Prompt(PromptEvent::ToggleEnabled(AGENTS_MD, v))
        }))
        .into_any_element()
}

pub(crate) fn date_field_view(
    field: &(bool, String),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let mut row = h_flex().w_full().items_center().gap_2().child(
        Checkbox::new("date-enable")
            .label(lang.tr(DATE).to_string())
            .text_size(px(16.0))
            .center_label()
            .flex_1()
            .checked(field.0)
            .on_change(on_bool_message(root, |v| {
                Message::Prompt(PromptEvent::ToggleEnabled(DATE, v))
            })),
    );
    if let Some(e) = bindings.input(&FieldKey::PromptDate) {
        row = row.child(
            div().w(px(110.0)).child(
                Input::new(&e)
                    .id("prompt-date-input")
                    .small()
                    .w_full()
                    .h(px(26.0))
                    .px(px(6.0))
                    .text_size(px(16.0))
                    .rounded(px(2.0))
                    .bg(cx.theme().button)
                    .border_color(super::theme::active_colors(cx).border_strong)
                    .text_align(TextAlign::Center),
            ),
        );
    }
    row.into_any_element()
}
