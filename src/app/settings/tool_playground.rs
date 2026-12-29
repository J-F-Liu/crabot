//! Tool Playground tab events, schema helpers, and state transitions.

use crate::tools::{Tool, ToolRegistry};

use super::state::SettingsState;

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

/// A parameter extracted from a tool's JSON Schema.
#[derive(Debug, Clone)]
pub(crate) struct ParamDef {
    pub(crate) name: String,
    /// JSON type: "string", "integer", "number", "boolean", "array", "object"
    pub(crate) param_type: String,
    /// For array types, the JSON type of items (e.g. "string", "object").
    pub(crate) items_type: Option<String>,
    pub(crate) description: String,
    pub(crate) required: bool,
    /// Default value from the schema, if any.
    pub(crate) default: Option<serde_json::Value>,
    /// Values of an `enum` constraint, including `anyOf`/`oneOf` branches.
    pub(crate) enum_values: Vec<String>,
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
pub(crate) fn extract_params(schema: &serde_json::Value) -> Vec<ParamDef> {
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

/// If the string is valid JSON, return it pretty-printed; otherwise return as-is.
pub(crate) fn pretty_json_or_raw(s: &str) -> String {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(s) {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| s.to_string())
    } else {
        s.to_string()
    }
}

/// Build a JSON object of call arguments from parameter form values, guided by
/// the tool's JSON Schema so that every value is coerced to the correct type.
pub(super) fn build_params_json(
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
fn coerce_value(raw: &str, param_type: &str) -> serde_json::Value {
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

/// Build [`ToolInfo`] snapshots from the live tool registry for the playground,
/// in the same order as the left pane's tool lists.
pub(super) fn build_playground_tools(registry: &ToolRegistry) -> Vec<ToolInfo> {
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
            // Keep raw drafts attached to surviving items after a removal.
            let drafts = std::mem::take(&mut state.playground_array_drafts);
            state.playground_array_drafts = drafts
                .into_iter()
                .filter_map(|((param, i), text)| {
                    if param != name || i < index {
                        Some(((param, i), text))
                    } else if i > index {
                        Some(((param, i - 1), text))
                    } else {
                        None
                    }
                })
                .collect();
            state.array_item_row_uids.remove(&name, index);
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
