use std::collections::HashSet;

use super::icons;
use super::styles::{primary_checkbox, secondary_button, styled_pick_list};
use super::theme::{color_border, color_muted, color_text_strong, thin_vertical};
use crate::widgets::scoped_scrollable::scrollable;
use crabot::i18n::Lang;
use crabot::model::{Model, ModelConfig, ModelList};
use iced::{
    Alignment, Border, Element, Fill, Length, Widget as _,
    border::Radius,
    widget::{Space, button, checkbox, column, container, row, svg, text, text::Wrapping},
};

/// Pick-list value that turns thinking off, replacing the old toggle.
const THINKING_NONE: &str = "none";

/// Pick-list value keeping thinking on for a model that offers no levels.
const THINKING_DEFAULT: &str = "default";

/// Label of the virtual multi-model tab (never a `ModelList.models` key).
const MULTI_TAB_TITLE: &str = "Multi";

/// Maximum checkbox-list height (about 4 rows); taller lists scroll and show a scrollbar.
const MULTI_LIST_MAX_HEIGHT: f32 = 100.0;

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

fn multi_sources(models: &ModelList) -> impl Iterator<Item = (&str, &ModelConfig)> {
    models
        .models
        .iter()
        .filter_map(|(label, cfg)| is_multi_source(models, cfg).then_some((label.as_str(), cfg)))
}

/// Whether at least two model-config tabs have a selectable model.
fn multi_tab_visible(models: &ModelList) -> bool {
    multi_sources(models).nth(1).is_some()
}

/// Pick-list entry pairing a provider id with its display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderEntry {
    pub id: String,
    pub name: String,
}

impl std::fmt::Display for ProviderEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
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

pub(crate) fn model_config_view<'a>(
    provided_models: &'a ModelList,
    selected: &str,
    multi: &MultiModelState,
    lang: Lang,
) -> Element<'a, Event> {
    let multi_active = multi.is_active(provided_models);
    // Place the virtual Multi tab directly to the right of the last model tab when visible.
    let model_tabs = crate::views::scrollable_tab_bar(
        provided_models
            .models
            .keys()
            .map(|name| {
                (
                    name.clone(),
                    !multi_active && name.as_str() == selected,
                    Event::SelectModelConfig(name.clone()),
                )
            })
            .chain(multi_tab_visible(provided_models).then(|| {
                (
                    lang.tr(MULTI_TAB_TITLE).to_string(),
                    multi_active,
                    Event::SelectMultiModelTab,
                )
            })),
    );

    let gear_icon = svg(svg::Handle::from_memory(icons::SETTINGS))
        .width(16)
        .height(16)
        .style(|_theme: &iced::Theme, _status| svg::Style {
            color: Some(color_text_strong()),
        });

    let gear_button = icons::with_tooltip(
        button(gear_icon)
            .padding([2, 6])
            .style(secondary_button)
            .on_press(Event::OpenSettings)
            .boxed(),
        lang.tr("Open Settings"),
    );

    let header_row = row![model_tabs, gear_button].align_y(Alignment::Center);
    let body = if multi_active {
        multi_model_body(provided_models, multi, lang)
    } else {
        single_model_body(provided_models, selected, lang)
    };

    column![
        header_row,
        container(body)
            .padding(8)
            .style(|_theme: &iced::Theme| iced::widget::container::Style {
                background: None,
                border: Border {
                    color: color_border(),
                    radius: Radius {
                        top_left: 0.0,
                        top_right: 0.0,
                        bottom_right: 4.0,
                        bottom_left: 4.0,
                    },
                    width: 2.0,
                },
                ..iced::widget::container::Style::default()
            }),
    ]
    .spacing(0)
    .boxed()
}

fn single_model_body<'a>(
    provided_models: &'a ModelList,
    selected: &str,
    lang: Lang,
) -> Element<'a, Event> {
    let providers: Vec<ProviderEntry> = provided_models
        .providers
        .iter()
        .map(|(id, p)| ProviderEntry {
            id: id.clone(),
            name: p.name.clone(),
        })
        .collect();
    let selected_config = provided_models.get_config(selected);
    let selected_entry: Option<ProviderEntry> = selected_config
        .and_then(|cfg| providers.iter().find(|e| e.id == cfg.provider_id))
        .cloned();
    let selected_provider =
        selected_config.and_then(|cfg| provided_models.providers.get(&cfg.provider_id));

    let models: Vec<&Model> = selected_provider
        .map(|p| p.models.iter().collect())
        .unwrap_or_default();
    let selected_model = selected_config.and_then(|cfg| provided_models.get_model(cfg));
    let (level_options, selected_level) = thinking_picker(selected_config, selected_model);

    let thinking_row: Element<_> = row![
        text(lang.tr("Thinking Level")).size(14),
        styled_pick_list(level_options, Some(selected_level), |level| {
            Event::SelectThinkingLevel(level.to_string())
        })
        .width(Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .boxed();

    column![
        row![
            styled_pick_list(providers, selected_entry, |e| Event::SelectProvider(e.id))
                .width(Fill),
            styled_pick_list(models, selected_model, |m| Event::SelectModel(m.id.clone())),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
        thinking_row,
    ]
    .spacing(8)
    .boxed()
}

fn multi_model_body<'a>(
    provided_models: &'a ModelList,
    multi: &MultiModelState,
    lang: Lang,
) -> Element<'a, Event> {
    let sources: Vec<_> = multi_sources(provided_models).collect();
    let selected_count = multi.selected_count(provided_models);
    let all_selected = selected_count == sources.len();
    let bulk_label = if all_selected {
        "Deselect All"
    } else {
        "Select All"
    };
    let bulk_button = button(text(lang.tr(bulk_label)).size(12))
        .padding([2, 8])
        .style(secondary_button)
        .on_press(Event::SetAllMultiModels(!all_selected));
    let header = row![
        text(
            lang.tr("{} selected")
                .replacen("{}", &selected_count.to_string(), 1)
        )
        .size(12)
        .color(color_muted()),
        Space::new().width(Fill),
        bulk_button,
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let rows: Vec<Element<'a, Event>> = sources
        .into_iter()
        .map(|(source_label, cfg)| {
            let row_label = format!(
                "{} {}",
                cfg.model_id,
                thinking_level_label(Some(cfg), provided_models.get_model(cfg))
            );
            let checked = multi.checked.contains(source_label);
            let provider_name = provided_models
                .providers
                .get(&cfg.provider_id)
                .map_or(cfg.provider_id.as_str(), |p| p.name.as_str());
            let tip = format!("{row_label} · {source_label} · {provider_name}");

            let toggle_label = source_label.to_string();
            let cb = checkbox(checked)
                .label(row_label)
                .style(primary_checkbox)
                .wrapping(Wrapping::None)
                .on_toggle(move |on| Event::ToggleMultiModel(toggle_label.clone(), on));
            icons::with_tooltip(container(cb).width(Fill).clip(true).boxed(), tip)
        })
        .collect();

    let list = scrollable(column(rows).spacing(2).width(Fill))
        .direction(thin_vertical())
        .width(Fill)
        .height(Length::Fit.max(MULTI_LIST_MAX_HEIGHT));

    column![header, list].spacing(6).boxed()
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
fn thinking_picker<'a>(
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
fn thinking_level_label<'a>(config: Option<&'a ModelConfig>, model: Option<&Model>) -> &'a str {
    let supports = model.is_some_and(|m| m.thinking);
    match config.filter(|cfg| supports && cfg.thinking) {
        Some(cfg) if cfg.thinking_level.is_empty() => THINKING_DEFAULT,
        Some(cfg) => cfg.thinking_level.as_str(),
        None => THINKING_NONE,
    }
}
