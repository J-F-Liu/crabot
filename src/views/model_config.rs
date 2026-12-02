use super::icons;
use super::styles::styled_pick_list;
use super::theme::{color_border, color_text_strong};
use crabot::model::{Model, ModelConfig, ModelList};
use iced::{
    Alignment, Border, Element, Fill, Widget as _,
    border::Radius,
    widget::{button, column, row, svg, text},
};

/// Pick-list value that turns thinking off, replacing the old toggle.
const THINKING_NONE: &str = "none";

/// Pick-list value keeping thinking on for a model that offers no levels.
const THINKING_DEFAULT: &str = "default";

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
    SelectProvider(String),
    SelectModel(String),
    SelectThinkingLevel(String),
    OpenSettings,
}

pub(crate) fn model_config_view<'a>(
    provided_models: &'a ModelList,
    selected: &'a String,
    lang: crabot::i18n::Lang,
) -> Element<'a, Event> {
    // Derived provider pick-list entries (rebuilt each frame; cheap).
    let providers: Vec<ProviderEntry> = provided_models
        .providers
        .iter()
        .map(|(id, p)| ProviderEntry {
            id: id.clone(),
            name: p.name.clone(),
        })
        .collect();
    // ── Tab bar for model config switching ───────────────────────
    let tab_bar = crate::views::scrollable_tab_bar(provided_models.models.keys().map(|name| {
        (
            name.clone(),
            name == selected,
            Event::SelectModelConfig(name.clone()),
        )
    }));

    let gear_icon = svg(svg::Handle::from_memory(icons::SETTINGS))
        .width(16)
        .height(16)
        .style(|_theme: &iced::Theme, _status| svg::Style {
            color: Some(color_text_strong()),
        });

    let gear_button = icons::with_tooltip(
        button(gear_icon)
            .padding([2, 6])
            .style(crate::views::styles::secondary_button)
            .on_press(Event::OpenSettings)
            .boxed(),
        lang.tr("Open Settings"),
    );

    let header_row = row![tab_bar, gear_button].align_y(Alignment::Center);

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
        header_row,
        iced::widget::container(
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
        )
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

pub(crate) fn update(
    event: Event,
    provided_models: &mut ModelList,
    selected_model: &mut String,
) -> bool {
    match event {
        Event::SelectModelConfig(name) => {
            if name != *selected_model {
                *selected_model = name;
                return false; // just switching the active config — not a models.ron change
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

    let selected = match config.filter(|cfg| supports && cfg.thinking) {
        Some(cfg) if cfg.thinking_level.is_empty() => THINKING_DEFAULT,
        Some(cfg) => cfg.thinking_level.as_str(),
        None => THINKING_NONE,
    };
    (options, selected)
}
