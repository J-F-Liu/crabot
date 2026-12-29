//! Tool Playground settings page: pick a tool, fill parameters, and run it.

use gpui_kit::base::{SelectableText, h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::{
    AnyElement, App as GpuiApp, IntoElement as _, ParentElement as _, Styled as _, WeakEntity,
    Window, div, px, relative,
};

use super::layout::{hint, settings_card, settings_heading, settings_input};
use crate::app::settings::state::SettingsState;
use crate::app::settings::tool_playground::{
    ParamDef, PlaygroundEvent, extract_params, pretty_json_or_raw,
};
use crate::app::settings::types::{SettingsEvent, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, GroupSelectKey};
use crate::ui::theme::active_colors;
use crate::ui::widgets::{CheckboxExt as _, framed_select, on_bool_message, on_message};
use gpui_kit::InteractiveElement as _;
use gpui_kit::component::Disableable as _;

// ── View ────────────────────────────────────────────────────────────

pub(crate) fn playground_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let c = active_colors(cx);

    let mut selector_col = v_flex()
        .w_full()
        .gap(px(12.0))
        .child(settings_heading(lang.tr("Tool Playground"), cx))
        .child(
            hint(
                cx,
                lang.tr("Select a tool, fill in parameters, and execute it directly."),
            )
            .text_size(px(12.0)),
        );
    if let Some(e) = bindings.group_select(GroupSelectKey::PlaygroundTool) {
        selector_col = selector_col.child(framed_select(
            e.clone(),
            Select::new(&e)
                .small()
                .text_size(px(13.0))
                .placeholder(lang.tr("Choose a tool to test…"))
                .accessibility_label(lang.tr("Choose a tool to test…")),
            28.0,
        ));
    }

    let selected_tool = state
        .playground_selected_index
        .and_then(|i| state.playground_tools.get(i));

    let tool_detail: AnyElement = if let Some(info) = selected_tool {
        let params = extract_params(&info.schema_raw);
        let mut detail = v_flex().w_full().gap(px(10.0));

        let desc_text = if info.description.is_empty() {
            lang.tr("(no description)").to_string()
        } else {
            info.description.clone()
        };
        detail = detail.child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(8.0))
                .child(
                    div().w(px(80.0)).flex_shrink_0().child(
                        Label::new(lang.tr("Description:"))
                            .id("pg-description-label")
                            .text_size(px(13.0))
                            .line_height(relative(1.375))
                            .text_color(c.text_muted),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(desc_text)
                            .id("pg-description-text")
                            .text_size(px(13.0))
                            .line_height(relative(1.375))
                            .text_color(c.text),
                    ),
                ),
        );

        if params.is_empty() {
            detail = detail.child(
                settings_card(cx).px(px(12.0)).py(px(12.0)).child(
                    Label::new(lang.tr("This tool takes no parameters."))
                        .text_size(px(13.0))
                        .line_height(relative(1.375))
                        .text_color(c.text_muted),
                ),
            );
        } else {
            let mut fields_col = v_flex().w_full().gap(px(6.0));
            for p in &params {
                fields_col = fields_col.child(
                    div()
                        .id(format!("pg-param-{}", p.name))
                        .w_full()
                        .child(param_field_card(
                            p,
                            state
                                .playground_param_values
                                .get(&p.name)
                                .map(String::as_str)
                                .unwrap_or(""),
                            state.array_item_row_uids.uids(&p.name),
                            bindings,
                            root,
                            lang,
                            cx,
                        )),
                );
            }
            detail = detail.child(
                v_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        Label::new(lang.tr("Parameters:"))
                            .id("pg-parameters-label")
                            .text_size(px(13.0))
                            .line_height(relative(1.375))
                            .text_color(c.text),
                    )
                    .child(fields_col),
            );
        }

        let exec_row: AnyElement = if state.playground_running {
            h_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    Button::new("pg-running")
                        .secondary()
                        .small()
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(13.0))
                        .border_1()
                        .border_color(c.border)
                        .label(lang.tr("⏳ Running…"))
                        .loading(true)
                        .disabled(true),
                )
                .child(
                    Button::new("pg-cancel")
                        .secondary()
                        .small()
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(13.0))
                        .border_1()
                        .border_color(c.border)
                        .label(lang.tr("✕ Cancel"))
                        .on_click(on_message(
                            root,
                            settings_event_message(SettingsEvent::Playground(
                                PlaygroundEvent::CancelPlaygroundTool,
                            )),
                        )),
                )
                .into_any_element()
        } else {
            h_flex()
                .w_full()
                .items_center()
                .child(
                    Button::new("pg-execute")
                        .primary()
                        .small()
                        .h(px(28.0))
                        .px(px(10.0))
                        .text_size(px(13.0))
                        .label(lang.tr("▶ Execute"))
                        .on_click(on_message(
                            root,
                            settings_event_message(SettingsEvent::Playground(
                                PlaygroundEvent::ExecutePlaygroundTool,
                            )),
                        )),
                )
                .into_any_element()
        };
        detail = detail.child(exec_row);
        detail = detail.child(
            Label::new(lang.tr("Result:"))
                .id("pg-result-label")
                .text_size(px(13.0))
                .line_height(relative(1.375))
                .text_color(c.text),
        );

        let box_color = match &state.playground_result {
            Some(Ok(_)) => c.success,
            Some(Err(_)) => c.danger_text,
            None => c.border,
        };
        let base: gpui_kit::Hsla = box_color.into();
        let body: AnyElement = match &state.playground_result {
            Some(Ok(output)) => div()
                .id("pg-result-scroll-ok")
                .w_full()
                .h(px(160.0))
                .overflow_y_scrollbar()
                .text_size(px(12.0))
                .font_family(cx.theme().mono_font_family.clone())
                .child(
                    SelectableText::new("pg-result-ok-text", pretty_json_or_raw(output))
                        .in_paint_order(),
                )
                .into_any_element(),
            Some(Err(err)) => div()
                .id("pg-result-scroll-err")
                .w_full()
                .h(px(160.0))
                .overflow_y_scrollbar()
                .text_size(px(12.0))
                .font_family(cx.theme().mono_font_family.clone())
                .child(
                    SelectableText::new("pg-result-err-text", pretty_json_or_raw(err))
                        .in_paint_order(),
                )
                .into_any_element(),
            None => Label::new(if state.playground_running {
                lang.tr("Executing…")
            } else {
                lang.tr("Result will appear here.")
            })
            .id("pg-result-placeholder")
            .text_size(px(13.0))
            .line_height(relative(1.375))
            .text_color(c.text_muted)
            .into_any_element(),
        };
        detail = detail.child(
            div()
                .w_full()
                .p(px(8.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(base)
                .bg(gpui_kit::Hsla { a: 0.12, ..base })
                .child(body),
        );
        detail.into_any_element()
    } else {
        settings_card(cx)
            .px(px(16.0))
            .py(px(16.0))
            .child(
                Label::new(lang.tr(
                    "Select a tool from the list above to see its description and test it with custom arguments.",
                ))
                .id("pg-empty-hint")
                .text_size(px(13.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(selector_col)
        .child(tool_detail)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn param_field_card(
    p: &ParamDef,
    current_value: &str,
    row_uids: &[u64],
    bindings: &Bindings,
    root: &WeakEntity<AppView>,
    lang: crabot::i18n::Lang,
    cx: &mut GpuiApp,
) -> AnyElement {
    let c = active_colors(cx);
    let header = h_flex()
        .w_full()
        .items_center()
        .gap(px(4.0))
        .child(
            div().w(px(120.0)).flex_shrink_0().child(
                Label::new(p.name.clone())
                    .id(format!("pg-param-name-{}", p.name))
                    .text_size(px(13.0))
                    .line_height(relative(1.375))
                    .text_color(c.text),
            ),
        )
        .child(
            Label::new(format!("[{}]", p.param_type))
                .id(format!("pg-param-type-{}", p.name))
                .text_size(px(11.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted),
        );

    let mut col = v_flex().w_full().gap(px(2.0)).child(header);
    if !p.description.is_empty() {
        col = col.child(
            Label::new(p.description.clone())
                .id(format!("pg-param-desc-{}", p.name))
                .text_size(px(11.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted),
        );
    }
    if !p.enum_values.is_empty() {
        col = col.child(
            Label::new(format!(
                "{} {}",
                lang.tr("Allowed values:"),
                p.enum_values.join(" · ")
            ))
            .id(format!("pg-param-enum-{}", p.name))
            .text_size(px(11.0))
            .line_height(relative(1.375))
            .text_color(c.text_muted),
        );
    }

    match p.param_type.as_str() {
        "boolean" => {
            let name = p.name.clone();
            col = col.child(
                Checkbox::new(format!("pg-bool-{}", p.name))
                    .label(p.name.clone())
                    .text_size(px(13.0))
                    .center_label()
                    .checked(current_value == "true")
                    .on_change(on_bool_message(root, move |v| {
                        settings_event_message(SettingsEvent::Playground(
                            PlaygroundEvent::EditPlaygroundParam(name.clone(), v.to_string()),
                        ))
                    })),
            );
        }
        "array" => {
            let items: Vec<String> = serde_json::from_str(current_value)
                .ok()
                .map(|arr: Vec<serde_json::Value>| {
                    arr.iter()
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => {
                                serde_json::to_string(other).unwrap_or_else(|_| other.to_string())
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let is_object_item = p.items_type.as_deref() == Some("object");
            let mut items_col = v_flex().w_full().gap(px(4.0));
            for i in 0..items.len() {
                let item_label = format!("{} item {}", p.name, i + 1);
                let input = row_uids
                    .get(i)
                    .copied()
                    .map(FieldKey::PlaygroundArrayItem)
                    .and_then(|key| settings_input(&key, bindings, &item_label, cx))
                    .map(|input| {
                        if is_object_item {
                            input.font_family(cx.theme().mono_font_family.clone())
                        } else {
                            input
                        }
                    });
                items_col = items_col.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(4.0))
                        .child(div().flex_1().min_w_0().children(input))
                        .child(
                            Button::new(format!("pg-arr-del-{}-{i}", p.name))
                                .secondary()
                                .small()
                                .h(px(22.0))
                                .px(px(6.0))
                                .text_size(px(13.0))
                                .border_1()
                                .border_color(c.border)
                                .label("×")
                                .text_color(c.danger_text)
                                .accessibility_label(lang.tr("Delete"))
                                .on_click(on_message(
                                    root,
                                    settings_event_message(SettingsEvent::Playground(
                                        PlaygroundEvent::RemovePlaygroundArrayItem(
                                            p.name.clone(),
                                            i,
                                        ),
                                    )),
                                )),
                        ),
                );
            }
            let items_type = p.items_type.clone();
            let add_name = p.name.clone();
            items_col = items_col.child(
                div().pt(px(2.0)).child(
                    Button::new(format!("pg-arr-add-{}", p.name))
                        .secondary()
                        .small()
                        .h(px(21.0))
                        .px(px(8.0))
                        .text_size(px(12.0))
                        .border_1()
                        .border_color(c.border)
                        .label(lang.tr("＋ Add item"))
                        .text_color(c.text_muted)
                        .on_click(on_message(
                            root,
                            settings_event_message(SettingsEvent::Playground(
                                PlaygroundEvent::AddPlaygroundArrayItem(add_name, items_type),
                            )),
                        )),
                ),
            );
            col = col.child(items_col);
        }
        _ => {
            let placeholder = if p.required {
                lang.tr("required")
            } else {
                lang.tr("optional")
            };
            let label = format!("{} ({placeholder})", p.name);
            let input = settings_input(
                &FieldKey::PlaygroundParam(p.name.clone()),
                bindings,
                &label,
                cx,
            )
            .map(|input| {
                if p.param_type == "object" {
                    input.font_family(cx.theme().mono_font_family.clone())
                } else {
                    input
                }
            });
            col = col.child(div().w_full().children(input));
        }
    }

    div().w_full().p(px(8.0)).child(col).into_any_element()
}
