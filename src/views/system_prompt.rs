//! System-prompt section field views (GPUI default components).

use std::path::PathBuf;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::select::Select;
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, ElementId, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};

use crate::app::{Message, PromptEvent, PromptMenu};
use crate::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::system::{AGENTS_MD, DATE, FilepathEntry, PREAMBLE, SKILLS, WORKSPACE};
use crate::widgets::{dispatch_deferred, on_bool_message};
use crabot::i18n::Lang;

use super::icons;
use gpui_kit::InteractiveElement as _;

pub(crate) fn expandable_header(
    name: &'static str,
    checked: bool,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            Checkbox::new(ElementId::from(format!("prompt-enable-{name}")))
                .label(lang.tr(name).to_string())
                .checked(checked)
                .on_change(on_bool_message(root, move |v| {
                    Message::Prompt(PromptEvent::ToggleEnabled(name, v))
                })),
        )
        .child(icons::chevron_button(
            format!("prompt-expand-{name}"),
            expanded,
            lang,
            root,
            Message::Prompt(PromptEvent::ToggleExpanded(name)),
        ))
        .into_any_element()
}

pub(crate) fn preamble_picker_view(
    checked: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let mut row = h_flex().w_full().items_center().gap_1().child(
        Checkbox::new("preamble-enable")
            .label(lang.tr(PREAMBLE).to_string())
            .checked(checked)
            .on_change(on_bool_message(root, |v| {
                Message::Prompt(PromptEvent::ToggleEnabled(PREAMBLE, v))
            })),
    );
    if let Some(e) = bindings.select(&SelectKey::Preamble) {
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .child(Select::new(&e).small().w_full()),
        );
    }
    row = row.child(icons::msg_icon_button(
        "preamble-refresh",
        IconName::RefreshCw,
        lang.tr("Refresh"),
        root,
        Message::Prompt(PromptEvent::RefreshPreambleOptions),
    ));
    row.into_any_element()
}

/// Skills checkbox + multi-select popover of skill files.
pub(crate) fn skills_picker_view(
    enabled: bool,
    expanded: bool,
    options: &[FilepathEntry],
    selected: &[String],
    lang: Lang,
    root: &WeakEntity<AppView>,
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
                .max_h(px(280.0))
                .min_w(px(240.0))
                .child(col)
                .overflow_y_scroll()
                .into_any_element()
        });

    h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .child(
            Checkbox::new("skills-enable")
                .label(lang.tr(SKILLS).to_string())
                .checked(enabled)
                .on_change(on_bool_message(root, |v| {
                    Message::Prompt(PromptEvent::ToggleEnabled(SKILLS, v))
                })),
        )
        .child(div().flex_1().min_w_0().child(popover))
        .into_any_element()
}

pub(crate) fn workspace_field_view(
    field: &(bool, PathBuf),
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let mut row = h_flex().w_full().items_center().gap_1().child(
        Checkbox::new("workspace-enable")
            .label(lang.tr(WORKSPACE).to_string())
            .checked(field.0)
            .on_change(on_bool_message(root, |v| {
                Message::Prompt(PromptEvent::ToggleEnabled(WORKSPACE, v))
            })),
    );
    if let Some(e) = bindings.select(&SelectKey::Workspace) {
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .child(Select::new(&e).small().w_full()),
        );
    }
    row.into_any_element()
}

pub(crate) fn agents_md_field_view(
    field: &(bool, String),
    root: &WeakEntity<AppView>,
) -> AnyElement {
    Checkbox::new("agents-md-enable")
        .label(AGENTS_MD.to_string())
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
) -> AnyElement {
    let mut row = h_flex().w_full().items_center().gap_2().child(
        Checkbox::new("date-enable")
            .label(lang.tr(DATE).to_string())
            .checked(field.0)
            .on_change(on_bool_message(root, |v| {
                Message::Prompt(PromptEvent::ToggleEnabled(DATE, v))
            })),
    );
    if let Some(e) = bindings.input(&FieldKey::PromptDate) {
        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&e).id("prompt-date-input").small()),
        );
    }
    row.into_any_element()
}
