//! Strict-mode schema post-processing, action-branch metadata, and
//! stringified-argument decoding.

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::quoted_fields;

/// One action branch of a batched tool's tagged-union schema.
pub(crate) struct ActionSpec {
    pub kind: &'static str,
    pub description: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
}

impl ActionSpec {
    /// The action's own fields besides the `type` discriminator.
    pub(crate) fn fields(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.required.iter().chain(self.optional).copied()
    }

    /// Whether the pointer field `field` is accepted, including `type`.
    pub(crate) fn accepts(&self, field: &str) -> bool {
        field == "type" || self.required.contains(&field) || self.optional.contains(&field)
    }
}

/// Build the `actions` array property whose items are a strict tagged union.
pub(crate) fn actions_schema(
    specs: &[ActionSpec],
    description: &str,
    min_items: Option<usize>,
    max_items: usize,
    field_schema: impl Fn(&ActionSpec, &str) -> Value,
) -> Value {
    let branches: Vec<Value> = specs
        .iter()
        .map(|spec| action_schema(spec, &field_schema))
        .collect();
    let mut schema = json!({
        "type": "array",
        "description": description,
        "maxItems": max_items,
        "items": {"anyOf": branches}
    });
    if let Some(min) = min_items {
        schema["minItems"] = Value::from(min);
    }
    schema
}

/// One tagged-union branch: a `type` discriminator plus the action's fields.
fn action_schema(spec: &ActionSpec, field_schema: &impl Fn(&ActionSpec, &str) -> Value) -> Value {
    let mut properties = Map::new();
    for field in spec.fields() {
        properties.insert(field.to_string(), field_schema(spec, field));
    }
    properties.insert(
        "type".into(),
        json!({"const": spec.kind, "description": "Action kind."}),
    );
    let required: Vec<&str> = std::iter::once("type")
        .chain(spec.required.iter().copied())
        .collect();
    json!({
        "type": "object",
        "description": spec.description,
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

/// Adjust the schema in-place for strict tool-calling mode:
/// every property becomes required, and optional properties get `"type": ["T", "null"]` union types.
/// "additionalProperties: false" is automatically added by `genai`.
pub fn make_strict_schema(schema: &mut Value) {
    process_strict(schema);
}

fn process_strict(value: &mut Value) {
    let Value::Object(obj) = value else {
        // Recurse into array items
        if let Value::Array(arr) = value {
            for item in arr.iter_mut() {
                process_strict(item);
            }
        }
        return;
    };

    // If this is an object-typed schema node with properties, enforce that
    // *every* declared property appears in `required`.
    if obj.get("type").and_then(Value::as_str) == Some("object") {
        // Collect property keys and identify optional ones without holding
        // a borrow on `obj` across the mutable `insert` below.
        let (all_keys, optional_keys) =
            if let Some(properties) = obj.get("properties").and_then(|v| v.as_object()) {
                let required_set: HashSet<&str> = obj
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();

                let all: Vec<String> = properties.keys().cloned().collect();
                let optional: Vec<String> = all
                    .iter()
                    .filter(|k| !required_set.contains(k.as_str()))
                    .cloned()
                    .collect();
                (all, optional)
            } else {
                (Vec::new(), Vec::new())
            };

        if !all_keys.is_empty() {
            obj.insert(
                "required".to_string(),
                Value::Array(all_keys.iter().map(|k| Value::String(k.clone())).collect()),
            );
        }

        // Make optional properties nullable.
        if let Some(props) = obj.get_mut("properties").and_then(|v| v.as_object_mut()) {
            for key in &optional_keys {
                if let Some(prop) = props.get_mut(key) {
                    make_nullable(prop);
                }
            }
        }

        // Change to string type to accept arbitrary key-value data in strict
        // mode, dropping the object-only keyword a strict provider rejects on
        // a string schema.
        if !obj.contains_key("properties") {
            obj.remove("additionalProperties");
            if let Some(type_val) = obj.get_mut("type") {
                *type_val = Value::String("string".into());
            }
        }
    }

    // Recurse into every child value
    for (_k, v) in obj.iter_mut() {
        process_strict(v);
    }
}

/// Modify a property schema in-place so that it accepts `null`.
///
/// Handles `"type": "T"` → `"type": ["T", "null"]`, appends `null` to an
/// `enum` so it matches the nullable type, and `anyOf` → appends
/// `{"type": "null"}`.
fn make_nullable(value: &mut Value) {
    let Value::Object(obj) = value else { return };

    if let Some(type_val) = obj.get_mut("type") {
        match type_val {
            Value::String(s)
                if ["string", "number", "integer", "boolean", "array"].contains(&s.as_str()) =>
            {
                *type_val =
                    Value::Array(vec![Value::String(s.clone()), Value::String("null".into())]);
            }
            Value::Array(arr) if !arr.iter().any(|v| v.as_str() == Some("null")) => {
                arr.push(Value::String("null".into()));
            }
            _ => {}
        }
    }

    // An optional enum must also permit null to match the nullable type.
    if let Some(enum_values) = obj.get_mut("enum").and_then(Value::as_array_mut)
        && !enum_values.iter().any(Value::is_null)
    {
        enum_values.push(Value::Null);
    }

    // If the property uses `anyOf` (union type from custom tools), add a null variant.
    if let Some(any_of) = obj.get_mut("anyOf").and_then(|v| v.as_array_mut())
        && !any_of.iter().any(|v| {
            v.as_object()
                .and_then(|o| o.get("type"))
                .and_then(Value::as_str)
                == Some("null")
        })
    {
        any_of.push(serde_json::json!({"type": "null"}));
    }
}

/// Undo strict-mode string coercion in tool-call `args`: where `schema`
/// declares an object or array but the argument arrived as a JSON string
/// (strict schemas coerce free-form objects to strings), decode it back.
/// Recurses into declared properties and array items. Undecodable or
/// wrong-kind strings are left as-is so the callee reports the mismatch.
pub fn decode_stringified_args(schema: &Value, value: &mut Value) {
    if let Value::String(s) = &*value
        && let Some(decoded) = decode_container(schema, s)
    {
        *value = decoded;
    }

    match value {
        Value::Object(map) => {
            let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
                return;
            };
            for (key, val) in map.iter_mut() {
                if let Some(prop_schema) = properties.get(key) {
                    decode_stringified_args(prop_schema, val);
                }
            }
        }
        Value::Array(items) => {
            let Some(item_schema) = schema.get("items") else {
                return;
            };
            for val in items.iter_mut() {
                decode_stringified_args(item_schema, val);
            }
        }
        _ => {}
    }
}

/// Decode a JSON-encoded object or array that a strict-mode model sent as a
/// string, when the schema declares that container type (nullable unions included).
fn decode_container(schema: &Value, text: &str) -> Option<Value> {
    let declares = |wanted: &str| match schema.get("type") {
        Some(Value::String(ty)) => ty == wanted,
        Some(Value::Array(types)) => types.iter().any(|ty| ty.as_str() == Some(wanted)),
        _ => false,
    };
    let (wants_object, wants_array) = (declares("object"), declares("array"));
    if !wants_object && !wants_array {
        return None;
    }
    let decoded: Value = serde_json::from_str(text).ok()?;
    ((wants_object && decoded.is_object()) || (wants_array && decoded.is_array()))
        .then_some(decoded)
}

/// Reject unknown action keys and missing required fields before serde runs.
fn validate_action_fields(specs: &[ActionSpec], index: usize, value: &Value) -> Result<(), String> {
    let action = index + 1;
    let object = value
        .as_object()
        .ok_or_else(|| format!("Action {action} must be a JSON object."))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Action {action} requires a string `type`."))?;
    let spec = specs
        .iter()
        .find(|spec| spec.kind == kind)
        .ok_or_else(|| format!("Action {action} has unknown type `{kind}`."))?;
    if let Some(key) = object.keys().find(|key| !spec.accepts(key)) {
        let accepted = quoted_fields(std::iter::once("type").chain(spec.fields()));
        return Err(format!(
            "Unknown field `{key}` in action {action} ({kind}); accepted fields are {accepted}."
        ));
    }
    for field in spec.required {
        if matches!(object.get(*field), None | Some(Value::Null)) {
            return Err(format!("Action {action} ({kind}) requires `{field}`."));
        }
    }
    Ok(())
}

/// Validate and deserialize an `actions` array into typed action values.
pub(crate) fn parse_action_list<A: DeserializeOwned>(
    specs: &[ActionSpec],
    raw: Option<&Value>,
) -> Result<Vec<A>, String> {
    let Some(raw) = raw.filter(|raw| !raw.is_null()) else {
        return Ok(Vec::new());
    };
    let raw = match raw {
        Value::String(text) => {
            serde_json::from_str(text).map_err(|error| format!("Invalid actions: {error}"))?
        }
        _ => raw.clone(),
    };
    let items = raw
        .as_array()
        .ok_or_else(|| "Invalid actions: expected an array.".to_string())?;
    for (index, item) in items.iter().enumerate() {
        validate_action_fields(specs, index, item)?;
    }
    serde_json::from_value(raw).map_err(|error| format!("Invalid actions: {error}"))
}
