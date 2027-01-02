//! Session configuration options exposed to clients (ACP `configOptions`):
//! model, thinking level, and work mode over recorded [`SessionOptions`].

use crate::i18n::Lang;
use crate::model::{
    Model, ModelChoice, ModelList, thinking_choice, thinking_choices, thinking_level_for_choice,
};
use crate::session::SessionOptions;
use crate::user::WorkMode;

/// Config option id for the model label.
pub const MODEL_ID: &str = "model";
/// Config option id for the thinking level.
pub const THOUGHT_LEVEL_ID: &str = "thought_level";
/// Config option id for the work mode.
pub const MODE_ID: &str = "mode";
/// Mode option choice id that turns work mode off.
pub const MODE_NONE_ID: &str = "none";

/// Semantic category of a config option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCategory {
    Mode,
    Model,
    ThoughtLevel,
}

/// One selectable config option and its current state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOptionView {
    pub id: &'static str,
    pub name: &'static str,
    pub category: ConfigCategory,
    pub current: String,
    /// `(value id, display name)` pairs.
    pub choices: Vec<(String, String)>,
}

/// Build the config options for `options`.
pub fn view(options: &SessionOptions, models: &ModelList, lang: Lang) -> Vec<ConfigOptionView> {
    let label = effective_label(options, models);
    let choice = options.model_choice(models, &label);
    let model = resolved_model(&choice, models);
    vec![
        ConfigOptionView {
            id: MODEL_ID,
            name: "Model",
            category: ConfigCategory::Model,
            current: label,
            choices: usable_model_labels(models)
                .map(|label| (label.clone(), label.clone()))
                .collect(),
        },
        ConfigOptionView {
            id: THOUGHT_LEVEL_ID,
            name: "Thinking level",
            category: ConfigCategory::ThoughtLevel,
            current: thinking_choice(&choice.thinking_level, model),
            choices: thinking_choices(model)
                .into_iter()
                .map(|level| (level.clone(), level))
                .collect(),
        },
        ConfigOptionView {
            id: MODE_ID,
            name: "Work mode",
            category: ConfigCategory::Mode,
            current: current_mode(options),
            choices: std::iter::once((MODE_NONE_ID.to_string(), lang.tr("None").to_string()))
                .chain(
                    WorkMode::all()
                        .iter()
                        .map(|mode| (mode_id(mode), mode.label(lang).to_string())),
                )
                .collect(),
        },
    ]
}

/// Configured model labels whose provider/model resolves.
fn usable_model_labels(models: &ModelList) -> impl Iterator<Item = &String> {
    models
        .models
        .iter()
        .filter(|(_, config)| models.is_usable(config))
        .map(|(label, _)| label)
}

/// Apply a select option value strictly; unknown ids and unacceptable values error.
pub fn apply(
    options: &mut SessionOptions,
    id: &str,
    value: &str,
    models: &ModelList,
) -> Result<(), String> {
    match id {
        MODEL_ID => {
            if !models.is_usable_label(value) {
                return Err(format!("unknown model: {value}"));
            }
            let choice = ModelChoice::new(
                models,
                value,
                options.thinking_level.clone(),
                options.strict_mode,
            );
            options.model = choice.label;
            options.thinking_level = choice.thinking_level;
            options.strict_mode = choice.strict_mode;
            Ok(())
        }
        THOUGHT_LEVEL_ID => {
            let Some(level) = thinking_level_for_choice(value, selected_model(options, models))
            else {
                return Err(format!("unsupported thinking level: {value}"));
            };
            options.thinking_level = level;
            Ok(())
        }
        MODE_ID => {
            if value.eq_ignore_ascii_case(MODE_NONE_ID) {
                options.workmode_enabled = false;
                return Ok(());
            }
            let Some(mode) = WorkMode::find(value) else {
                return Err(format!("unknown work mode: {value}"));
            };
            options.workmode = mode.name.to_string();
            options.workmode_enabled = true;
            Ok(())
        }
        other => Err(format!("unknown config option: {other}")),
    }
}

/// Apply initial values leniently; invalid entries are ignored.
pub fn apply_initial(
    options: &mut SessionOptions,
    values: &[(String, String)],
    models: &ModelList,
) {
    for (id, value) in values {
        let _ = apply(options, id, value, models);
    }
}

/// Selected label when usable, else the first usable label or fallback.
fn effective_label(options: &SessionOptions, models: &ModelList) -> String {
    if models.is_usable_label(&options.model) {
        return options.model.clone();
    }
    usable_model_labels(models)
        .next()
        .cloned()
        .unwrap_or_else(|| models.ensure_valid_label(&options.model))
}

/// Model resolved for the currently selected label (clamped thinking included).
fn selected_model<'a>(options: &SessionOptions, models: &'a ModelList) -> Option<&'a Model> {
    let label = effective_label(options, models);
    let choice = options.model_choice(models, &label);
    resolved_model(&choice, models)
}

fn resolved_model<'a>(choice: &ModelChoice, models: &'a ModelList) -> Option<&'a Model> {
    let config = choice.resolve(models)?;
    models.get_model(&config)
}

/// Lowercase work-mode id (matches the `work-mode:` tag).
fn mode_id(mode: &WorkMode) -> String {
    mode.name.to_ascii_lowercase()
}

/// Current work-mode id (`"none"` when disabled; unknown names use the default).
fn current_mode(options: &SessionOptions) -> String {
    if !options.workmode_enabled {
        return MODE_NONE_ID.to_string();
    }
    mode_id(&WorkMode::from(options.workmode.as_str()))
}
