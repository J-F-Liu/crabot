//! Protocol mapping for ACP session config options.

use std::collections::HashSet;

use agent_client_protocol::v1::schema::{
    InitialSessionConfigOption, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigOptionValue, SessionConfigSelectOption,
};
use crabot::config_options::{ConfigCategory, ConfigOptionView};

/// Convert a client-supplied select value into its option id.
pub(super) fn parse_value(value: &SessionConfigOptionValue) -> Result<String, String> {
    match value {
        SessionConfigOptionValue::ValueId { value } => Ok(value.to_string()),
        SessionConfigOptionValue::Boolean { .. } => {
            Err("boolean config values are not supported".into())
        }
        _ => Err("unsupported config option value".into()),
    }
}

/// Convert initial `session/new` values, rejecting duplicate ids and ignoring bad values.
pub(super) fn parse_initial(
    values: Vec<InitialSessionConfigOption>,
) -> Result<Vec<(String, String)>, String> {
    let mut seen = HashSet::new();
    let mut parsed = Vec::with_capacity(values.len());
    for entry in values {
        let id = entry.config_id.to_string();
        if !seen.insert(id.clone()) {
            return Err(format!("duplicate configId: {id}"));
        }
        if let Ok(value) = parse_value(&entry.value) {
            parsed.push((id, value));
        }
    }
    Ok(parsed)
}

/// Convert domain views into protocol config options.
pub(super) fn to_protocol(views: Vec<ConfigOptionView>) -> Vec<SessionConfigOption> {
    views
        .into_iter()
        .map(|view| {
            let choices: Vec<SessionConfigSelectOption> = view
                .choices
                .into_iter()
                .map(|(value, name)| SessionConfigSelectOption::new(value, name))
                .collect();
            SessionConfigOption::select(view.id, view.name, view.current, choices)
                .category(category(view.category))
        })
        .collect()
}

fn category(category: ConfigCategory) -> SessionConfigOptionCategory {
    match category {
        ConfigCategory::Mode => SessionConfigOptionCategory::Mode,
        ConfigCategory::Model => SessionConfigOptionCategory::Model,
        ConfigCategory::ThoughtLevel => SessionConfigOptionCategory::ThoughtLevel,
    }
}
