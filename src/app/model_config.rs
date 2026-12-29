//! Model-config selection state and transitions (model tabs, multi-model set).

use std::collections::HashSet;

use crabot::model::{Model, ModelConfig, ModelList};

/// Pick-list value that turns thinking off, replacing the old toggle.
pub(crate) const THINKING_NONE: &str = "none";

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
    OpenSettings,
}

pub(crate) fn update(
    event: Event,
    provided_models: &mut ModelList,
    selected_model: &mut String,
    multi: &mut MultiModelState,
) -> bool {
    match event {
        Event::SelectModelConfig(name) => {
            multi.active = false;
            if name != *selected_model {
                *selected_model = name;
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
            // Provider change: defaults come from its first model.
            let Some(model) = provided_models
                .providers
                .get(&id)
                .and_then(|p| p.models.first())
                .cloned()
            else {
                return false;
            };
            let Some(cfg) = provided_models.get_config_mut(selected_model) else {
                return false;
            };
            cfg.provider_id = id;
            switch_model(cfg, &model);
            return true;
        }
        Event::SelectModel(id) => {
            // Model change: `apply_model` copies the model id; keep the provider.
            let Some(model) = provided_models
                .get_provider(selected_model)
                .and_then(|p| p.models.iter().find(|m| m.id == *id))
                .cloned()
            else {
                return false;
            };
            let Some(cfg) = provided_models.get_config_mut(selected_model) else {
                return false;
            };
            switch_model(cfg, &model);
            return true;
        }
        Event::SelectThinkingLevel(level) => {
            if let Some(cfg) = provided_models.get_config_mut(selected_model) {
                // `none` turns thinking off; `default` keeps it on without a level.
                let thinking = level != THINKING_NONE;
                let thinking_level = if level == THINKING_DEFAULT {
                    String::new()
                } else {
                    level
                };
                if cfg.thinking != thinking || cfg.thinking_level != thinking_level {
                    cfg.thinking = thinking;
                    cfg.thinking_level = thinking_level;
                    return true;
                }
            }
        }
        Event::OpenSettings => {
            // Handled by `App::update`; no models.ron save needed.
        }
    }
    false
}

/// Apply `model`'s defaults, keeping the previous thinking level if offered.
fn switch_model(cfg: &mut ModelConfig, model: &Model) {
    let previous = cfg.thinking_level.clone();
    cfg.apply_model(model);
    if !previous.is_empty() && model.thinking_levels.contains(&previous) {
        cfg.thinking_level = previous;
    }
}

/// Pick-list entries and current value for the thinking row: `none` is off, a
/// level keeps thinking on, `default` is on for a model without levels.
pub(crate) fn thinking_picker<'a>(
    config: Option<&'a ModelConfig>,
    model: Option<&'a Model>,
) -> (Vec<&'a str>, &'a str) {
    let supports = model.is_some_and(|m| m.thinking);
    let mut options = vec![THINKING_NONE];
    if supports {
        let levels: Vec<&str> = model
            .into_iter()
            .flat_map(|m| m.thinking_levels.iter().map(String::as_str))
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
    let supports = model.is_some_and(|m| m.thinking);
    match config.filter(|cfg| supports && cfg.thinking) {
        Some(cfg) if cfg.thinking_level.is_empty() => THINKING_DEFAULT,
        Some(cfg) => cfg.thinking_level.as_str(),
        None => THINKING_NONE,
    }
}
