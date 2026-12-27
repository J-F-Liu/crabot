use gpui_kit::base::{SelectableText, h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, Window, div, px, relative,
};

use super::{SettingsEvent, SettingsState, settings_event_message, settings_input};
use crate::app_view::{AppView, Bindings, FieldKey, GroupSelectKey};
use crate::tools::{Tool, ToolRegistry};
use crate::widgets::{on_bool_message, on_message};
use gpui_kit::InteractiveElement as _;
use gpui_kit::component::Disableable as _;

// ── Events ──────────────────────────────────────────────────────────

/// Raw in-progress array-item input text, keyed by `(param name, item index)`.
/// Keeps inputs showing exactly what was typed while the coerced value lives
/// in [`SettingsState::playground_param_values`].
pub(crate) type ArrayDrafts = std::collections::HashMap<(String, usize), String>;

/// Events for the Tool Playground tab.
#[derive(Debug, Clone)]
pub(crate) enum PlaygroundEvent {
    /// Select a tool by index in the playground list.  `None` clears the selection.
    SelectPlaygroundTool(Option<usize>),
    /// Edit a parameter value in the playground form.
    EditPlaygroundParam(String, String),
    /// Add an empty item to an array parameter (param name, optional item type).
    AddPlaygroundArrayItem(String, Option<String>),
    /// Remove an item from an array parameter by index.
    RemovePlaygroundArrayItem(String, usize),
    /// Edit an item of an array parameter (name, index, value, items_type).
    EditPlaygroundArrayItem(String, usize, String, Option<String>),
    /// Execute the selected playground tool with the given JSON args.
    ExecutePlaygroundTool,
    /// Cancel the in-flight playground execution.
    CancelPlaygroundTool,
    /// Result of a playground tool execution (generation, result, is_todo).
    PlaygroundToolResult(u64, Result<String, String>, bool),
}

/// Snapshot of a tool for display in the playground picker.
#[derive(Debug, Clone)]
pub(crate) struct ToolInfo {
    pub name: String,
    pub description: String,
    /// Raw JSON Schema value for parameter extraction.
    pub schema_raw: serde_json::Value,
    /// Group label: "Builtin", "Custom", or "MCP: <server>".
    pub group: String,
}

// ── Parameter definitions ──────────────────────────────────────────

/// A parameter extracted from a tool's JSON Schema.
#[derive(Debug, Clone)]
struct ParamDef {
    name: String,
    /// JSON type: "string", "integer", "number", "boolean", "array", "object"
    param_type: String,
    /// For array types, the JSON type of items (e.g. "string", "object").
    items_type: Option<String>,
    description: String,
    required: bool,
    /// Default value from the schema, if any.
    default: Option<serde_json::Value>,
    /// Values of an `enum` constraint, including `anyOf`/`oneOf` branches.
    enum_values: Vec<String>,
}

/// Collect allowed values from a JSON Schema node: its own `enum`/`const`
/// plus `anyOf`/`oneOf` variants (the usual MCP shape), deduplicated in
/// first-seen order.
fn collect_enum_values(schema: &serde_json::Value, out: &mut Vec<String>) {
    let own: Vec<&serde_json::Value> = schema
        .get("enum")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .chain(schema.get("const"))
        .collect();
    for value in own {
        let text = match value {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if !out.contains(&text) {
            out.push(text);
        }
    }
    for key in ["anyOf", "oneOf"] {
        for variant in schema
            .get(key)
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            collect_enum_values(variant, out);
        }
    }
}

/// Resolve a property's effective JSON type, ignoring a `null` union branch.
pub(crate) fn schema_param_type(prop: &serde_json::Value) -> &str {
    prop.get("type")
        .and_then(|v| {
            // Handle "type": ["string", "null"] union types.
            if let Some(arr) = v.as_array() {
                arr.iter()
                    .find_map(|t| t.as_str().filter(|s| *s != "null"))
                    .or_else(|| v.as_str())
            } else {
                v.as_str()
            }
        })
        .unwrap_or("string")
}

/// Extract top-level parameter definitions from a JSON Schema object.
fn extract_params(schema: &serde_json::Value) -> Vec<ParamDef> {
    let Some(obj) = schema.as_object() else {
        return vec![];
    };
    let Some(properties) = obj.get("properties").and_then(|v| v.as_object()) else {
        return vec![];
    };

    let required: Vec<&str> = obj
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    properties
        .iter()
        .map(|(name, prop)| {
            let param_type = schema_param_type(prop).to_string();

            let description = prop
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let items_type = if param_type == "array" {
                prop.get("items")
                    .and_then(|items| items.get("type"))
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            };

            let required = required.contains(&name.as_str());

            let default = prop.get("default").cloned();

            let mut enum_values = Vec::new();
            collect_enum_values(prop, &mut enum_values);

            ParamDef {
                name: name.clone(),
                param_type,
                items_type,
                description,
                required,
                default,
                enum_values,
            }
        })
        .collect()
}

// ── Helpers ────────────────────────────────────────────────────────

/// If the string is valid JSON, return it pretty-printed; otherwise return as-is.
fn pretty_json_or_raw(s: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(s) {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| s.to_string())
    } else {
        s.to_string()
    }
}

/// Build a JSON object of call arguments from parameter form values, guided by
/// the tool's JSON Schema so that every value is coerced to the correct type.
pub(crate) fn build_params_json(
    schema: &serde_json::Value,
    param_values: &std::collections::HashMap<String, String>,
) -> serde_json::Value {
    let params = extract_params(schema);
    let mut args_map = serde_json::Map::new();

    for p in &params {
        let raw = param_values.get(&p.name).map(|s| s.as_str()).unwrap_or("");

        // Skip empty optional parameters that have no default.
        if raw.is_empty() && !p.required && p.default.is_none() {
            continue;
        }

        let val = if raw.is_empty() {
            // Use schema default when available.
            p.default.clone().unwrap_or_else(|| {
                if p.param_type == "boolean" {
                    serde_json::Value::Bool(false)
                } else {
                    serde_json::Value::Null
                }
            })
        } else {
            coerce_value(raw, &p.param_type)
        };

        args_map.insert(p.name.clone(), val);
    }

    serde_json::Value::Object(args_map)
}

/// Parse `raw` into a [`serde_json::Value`] whose variant matches `param_type`.
pub(crate) fn coerce_value(raw: &str, param_type: &str) -> serde_json::Value {
    match param_type {
        "boolean" => match raw.to_lowercase().as_str() {
            "true" | "1" | "yes" => serde_json::Value::Bool(true),
            "false" | "0" | "no" | "" => serde_json::Value::Bool(false),
            _ => {
                // Fall back to JSON parse; if that fails keep as string.
                serde_json::from_str(raw)
                    .unwrap_or_else(|_| serde_json::Value::String(raw.to_string()))
            }
        },
        "integer" => {
            // Try JSON first (handles negative / large numbers), then direct parse.
            let parsed = serde_json::from_str::<serde_json::Value>(raw).ok();
            let as_int = parsed.as_ref().and_then(|v| match v {
                serde_json::Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
                _ => None,
            });
            as_int
                .or_else(|| raw.parse::<i64>().ok())
                .map(|i| serde_json::Value::Number(i.into()))
                .unwrap_or_else(|| serde_json::Value::String(raw.to_string()))
        }
        "number" => match serde_json::from_str::<serde_json::Value>(raw) {
            Ok(serde_json::Value::Number(n)) => serde_json::Value::Number(n),
            _ => raw
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(serde_json::Value::Number)
                .unwrap_or_else(|| serde_json::Value::String(raw.to_string())),
        },
        "array" | "object" => {
            serde_json::from_str(raw).unwrap_or_else(|_| serde_json::Value::String(raw.to_string()))
        }
        // "string" and anything else: keep as a JSON string.
        _ => serde_json::Value::String(raw.to_string()),
    }
}

// ── View ────────────────────────────────────────────────────────────

pub(crate) fn playground_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let c = super::palette(cx);

    let mut selector_col = v_flex()
        .w_full()
        .gap(px(12.0))
        .child(
            Label::new(lang.tr("Tool Playground"))
                .font_weight(FontWeight::BOLD)
                .text_size(px(16.0))
                .line_height(relative(1.375))
                .text_color(c.accent),
        )
        .child(
            super::hint(
                cx,
                lang.tr("Select a tool, fill in parameters, and execute it directly."),
            )
            .text_size(px(12.0)),
        );
    if let Some(e) = bindings.group_select(GroupSelectKey::PlaygroundTool) {
        selector_col = selector_col.child(
            Select::new(&e)
                .small()
                .w_full()
                .h(px(28.0))
                .text_size(px(13.0))
                .bg(c.surface)
                .rounded(px(6.0))
                .placeholder(lang.tr("Choose a tool to test…"))
                .accessibility_label(lang.tr("Choose a tool to test…")),
        );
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
                super::settings_card(cx).px(px(12.0)).py(px(12.0)).child(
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
                            state
                                .array_item_row_uids
                                .get(&p.name)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]),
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
        super::settings_card(cx)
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
    let c = super::palette(cx);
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

/// Build [`ToolInfo`] snapshots from the live tool registry for the playground,
/// in the same order as the left pane's tool lists.
pub(crate) fn build_playground_tools(registry: &ToolRegistry) -> Vec<ToolInfo> {
    let mut list = Vec::new();

    // Builtin tools
    for tool in &registry.builtin {
        let schema = tool.schema();
        list.push(ToolInfo {
            name: tool.name().to_string(),
            description: tool.description().to_string(),
            schema_raw: schema,
            group: "Builtin".to_string(),
        });
    }

    // Custom tools
    for tool in &registry.custom {
        let schema = tool.schema();
        list.push(ToolInfo {
            name: tool.name.clone(),
            description: tool.description.clone(),
            schema_raw: schema,
            group: "Custom".to_string(),
        });
    }

    // MCP tools
    for (server, tools) in &registry.mcp {
        for tool in tools {
            let schema = tool.schema();
            list.push(ToolInfo {
                name: tool.name.clone(),
                description: tool.description.clone(),
                schema_raw: schema,
                group: format!("MCP: {server}"),
            });
        }
    }

    list
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle a Tool Playground tab event, mutating the playground state.
pub(super) fn update(state: &mut SettingsState, event: PlaygroundEvent) {
    match event {
        PlaygroundEvent::SelectPlaygroundTool(selected) => {
            if let Some(index) = selected
                && index < state.playground_tools.len()
            {
                state.playground_selected_index = Some(index);
                // Cancel any in-flight execution and invalidate its result so it
                // cannot land on the newly selected tool.
                state.reset_playground_cancel();
                state.playground_generation = state.playground_generation.wrapping_add(1);
                // Reset param values when switching tools.
                state.playground_param_values.clear();
                state.playground_array_drafts.clear();
                state.array_item_row_uids.clear();
                state.playground_result = None;
                state.playground_running = false;
            }
        }
        PlaygroundEvent::EditPlaygroundParam(name, value) => {
            state.playground_param_values.insert(name, value);
        }
        PlaygroundEvent::AddPlaygroundArrayItem(name, items_type) => {
            let default = match items_type.as_deref() {
                Some("object") => serde_json::Value::Object(serde_json::Map::new()),
                Some("boolean") => serde_json::Value::Bool(false),
                Some("number") | Some("integer") => serde_json::Value::Number(0_i32.into()),
                _ => serde_json::Value::String(String::new()),
            };
            edit_array_items(state, &name, |items| items.push(default));
        }
        PlaygroundEvent::RemovePlaygroundArrayItem(name, index) => {
            edit_array_items(state, &name, |items| {
                if index < items.len() {
                    items.remove(index);
                }
            });
            // Shift remaining raw drafts down with their items so other rows keep
            // their in-progress text and bound input state.
            let old_drafts: Vec<(usize, String)> = state
                .playground_array_drafts
                .iter()
                .filter(|((param, _), _)| param == &name)
                .map(|((_, i), text)| (*i, text.clone()))
                .collect();
            state.clear_array_drafts(&name);
            for (i, text) in old_drafts {
                if i < index {
                    state
                        .playground_array_drafts
                        .insert((name.clone(), i), text);
                } else if i > index {
                    state
                        .playground_array_drafts
                        .insert((name.clone(), i - 1), text);
                }
            }
            super::fields::remove_row_uid(&mut state.array_item_row_uids, &name, index);
        }
        PlaygroundEvent::EditPlaygroundArrayItem(name, index, value, items_type) => {
            // Remember raw text so the input shows exactly what was typed.
            state
                .playground_array_drafts
                .insert((name.clone(), index), value.clone());
            edit_array_items(state, &name, |items| {
                if index < items.len() {
                    items[index] = coerce_value(&value, items_type.as_deref().unwrap_or("string"));
                }
            });
        }
        PlaygroundEvent::ExecutePlaygroundTool => {
            // Cancel any in-flight execution before starting a new one.
            state.reset_playground_cancel();
            state.playground_running = true;
            state.playground_result = None;
            // Bump generation so stale results from previous runs are ignored.
            state.playground_generation = state.playground_generation.wrapping_add(1);
        }
        PlaygroundEvent::CancelPlaygroundTool => {
            state.playground_cancel.cancel();
        }
        PlaygroundEvent::PlaygroundToolResult(generation, result, _is_todo) => {
            if state.playground_generation == generation {
                state.playground_running = false;
                state.playground_result = Some(result);
            }
        }
    }
}

/// Load the JSON array stored under `name`, mutate it, and write it back.
fn edit_array_items(
    state: &mut SettingsState,
    name: &str,
    f: impl FnOnce(&mut Vec<serde_json::Value>),
) {
    let mut items: Vec<serde_json::Value> = state
        .playground_param_values
        .get(name)
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_default();
    f(&mut items);
    if let Ok(json) = serde_json::to_string(&items) {
        state.playground_param_values.insert(name.to_string(), json);
    }
}
