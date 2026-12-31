//! Model-config selection state and transitions (model tabs, multi-model set).

use std::collections::HashSet;

use crabot::model::{
    Model, ModelChoice, ModelConfig, ModelList, THINKING_NONE, clamp_thinking_level,
};

/// Pick-list value keeping thinking on for a model that offers no levels.
pub(crate) const THINKING_DEFAULT: &str = "default";

/// Multi tab state: `active` is view-only, `checked` is global.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MultiModelState {
    pub(crate) active: bool,
    /// Source model-config labels currently checked.
    checked: HashSet<String>,
}

impl MultiModelState {
    pub(crate) fn is_active(&self, models: &ModelList) -> bool {
        self.active && multi_tab_visible(models)
    }

    pub(crate) fn selected_count(&self, models: &ModelList) -> usize {
        self.selected_sources(models).count()
    }

    pub(crate) fn selected_sources<'a>(
        &'a self,
        models: &'a ModelList,
    ) -> impl Iterator<Item = (&'a str, &'a ModelConfig)> + 'a {
        multi_sources(models).filter(|(label, _)| self.checked.contains(*label))
    }

    pub(crate) fn is_checked(&self, label: &str) -> bool {
        self.checked.contains(label)
    }

    /// Drop unavailable selections and deactivate when fewer than two sources remain.
    pub(crate) fn prune(&mut self, models: &ModelList) {
        self.checked.retain(|label| {
            models
                .models
                .get(label)
                .is_some_and(|cfg| is_multi_source(models, cfg))
        });
        if !multi_tab_visible(models) {
            self.active = false;
        }
    }
}

fn is_multi_source(models: &ModelList, cfg: &ModelConfig) -> bool {
    !cfg.is_empty() && models.get_model(cfg).is_some()
}

pub(crate) fn multi_sources(models: &ModelList) -> impl Iterator<Item = (&str, &ModelConfig)> {
    models
        .models
        .iter()
        .filter_map(|(label, cfg)| is_multi_source(models, cfg).then_some((label.as_str(), cfg)))
}

/// Whether at least two model-config tabs have a selectable model.
pub(crate) fn multi_tab_visible(models: &ModelList) -> bool {
    multi_sources(models).nth(1).is_some()
}

/// Events emitted by the model config UI.
#[derive(Debug, Clone)]
pub(crate) enum Event {
    SelectModelConfig(String),
    SelectMultiModelTab,
    ToggleMultiModel(String, bool),
    SetAllMultiModels(bool),
    SelectProvider(String),
    SelectModel(String),
    SelectThinkingLevel(String),
    ToggleStrictMode(bool),
    OpenSettings,
}

pub(crate) fn update(
    event: Event,
    provided_models: &mut ModelList,
    choice: &mut ModelChoice,
    multi: &mut MultiModelState,
) -> bool {
    match event {
        Event::SelectModelConfig(name) => {
            multi.active = false;
            if name != choice.label {
                *choice = ModelChoice::from_label(provided_models, &name);
            }
        }
        Event::SelectMultiModelTab => {
            multi.active = true;
        }
        Event::ToggleMultiModel(label, enabled) => {
            if !enabled {
                multi.checked.remove(&label);
            } else if provided_models
                .models
                .get(&label)
                .is_some_and(|cfg| is_multi_source(provided_models, cfg))
            {
                multi.checked.insert(label);
            }
        }
        Event::SetAllMultiModels(enabled) => {
            if enabled {
                multi.checked = multi_sources(provided_models)
                    .map(|(label, _)| label.to_string())
                    .collect();
            } else {
                multi.checked.clear();
            }
        }
        Event::SelectProvider(id) => {
            // Provider change: defaults come from its first model and strict mode.
            let Some(provider) = provided_models.providers.get(&id) else {
                return false;
            };
            let Some(model) = provider.models.first().cloned() else {
                return false;
            };
            let strict_mode = provider.strict_mode;
            let Some(cfg) = provided_models.get_config_mut(&choice.label) else {
                return false;
            };
            cfg.provider_id = id;
            cfg.strict_mode = strict_mode;
            switch_model(cfg, &model, &choice.thinking_level);
            choice.thinking_level.clone_from(&cfg.thinking_level);
            choice.strict_mode = strict_mode;
            return true;
        }
        Event::SelectModel(id) => {
            // Model change: `apply_model` copies the model id; keep the provider.
            let Some(model) = provided_models
                .get_provider(&choice.label)
                .and_then(|p| p.models.iter().find(|m| m.id == *id))
                .cloned()
            else {
                return false;
            };
            let Some(cfg) = provided_models.get_config_mut(&choice.label) else {
                return false;
            };
            switch_model(cfg, &model, &choice.thinking_level);
            choice.thinking_level.clone_from(&cfg.thinking_level);
            return true;
        }
        Event::SelectThinkingLevel(level) => {
            // `none` turns thinking off; `default` keeps it on without a level.
            choice.thinking_level = if level == THINKING_DEFAULT {
                String::new()
            } else {
                level
            };
            return sync_preset(provided_models, choice);
        }
        Event::ToggleStrictMode(enabled) => {
            choice.strict_mode = enabled;
            return sync_preset(provided_models, choice);
        }
        Event::OpenSettings => {
            // Handled by `App::update`; no models.ron save needed.
        }
    }
    false
}

/// Apply `model`'s defaults, keeping the previous thinking choice if offered.
fn switch_model(cfg: &mut ModelConfig, model: &Model, previous: &str) {
    cfg.apply_model(model);
    cfg.thinking_level = clamp_thinking_level(previous, model);
}

/// Write the choice's thinking and strict settings back to its label preset.
fn sync_preset(models: &mut ModelList, choice: &ModelChoice) -> bool {
    let Some(cfg) = models.models.get_mut(&choice.label) else {
        return false;
    };
    if cfg.thinking_level == choice.thinking_level && cfg.strict_mode == choice.strict_mode {
        return false;
    }
    cfg.thinking_level.clone_from(&choice.thinking_level);
    cfg.strict_mode = choice.strict_mode;
    true
}

/// Pick-list entries and current value for the thinking row: `none` is off, a
/// level keeps thinking on, `default` is on for a model without levels.
pub(crate) fn thinking_picker<'a>(
    config: Option<&'a ModelConfig>,
    model: Option<&'a Model>,
) -> (Vec<&'a str>, &'a str) {
    let mut options = vec![THINKING_NONE];
    if let Some(m) = model.filter(|m| m.thinking) {
        let levels: Vec<&str> = m
            .thinking_levels
            .iter()
            .map(String::as_str)
            .filter(|level| *level != THINKING_NONE)
            .collect();
        if levels.is_empty() {
            options.push(THINKING_DEFAULT);
        } else {
            options.extend(levels);
        }
    }

    (options, thinking_level_label(config, model))
}

/// Display string for a tab's current thinking setting, matching [`thinking_picker`].
pub(crate) fn thinking_level_label<'a>(
    config: Option<&'a ModelConfig>,
    model: Option<&Model>,
) -> &'a str {
    if !model.is_some_and(|m| m.thinking) {
        return THINKING_NONE;
    }
    match config.map(|cfg| cfg.thinking_level.as_str()) {
        Some("") => THINKING_DEFAULT,
        Some(level) => level,
        None => THINKING_NONE,
    }
}
