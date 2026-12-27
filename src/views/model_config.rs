use std::collections::HashSet;

use crabot::i18n::Lang;
use crabot::model::{Model, ModelConfig, ModelList};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, ElementId, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px, relative,
};

use crate::app::{Message, ModelSettingsEvent};
use crate::app_view::{AppView, Bindings, SelectKey};
use crate::widgets::{on_bool_message, on_message};
use gpui_kit::InteractiveElement as _;

/// Pick-list value that turns thinking off, replacing the old toggle.
pub(crate) const THINKING_NONE: &str = "none";

/// Pick-list value keeping thinking on for a model that offers no levels.
pub(crate) const THINKING_DEFAULT: &str = "default";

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

fn multi_sources(models: &ModelList) -> impl Iterator<Item = (&str, &ModelConfig)> {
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

fn model_cfg_message(event: Event) -> Message {
    Message::ModelSettings(ModelSettingsEvent::ModelConfig(event))
}

fn model_tab_button(
    id: ElementId,
    label: String,
    selected: bool,
    event: Event,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> Button {
    let button = Button::new(id)
        .small()
        .px(px(8.0))
        .rounded_tl(px(6.0))
        .rounded_tr(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .label(label)
        .on_click(on_message(root, model_cfg_message(event)));
    if selected {
        button.primary()
    } else {
        button.secondary()
    }
}

pub(crate) fn model_config_view(
    provided_models: &ModelList,
    selected: &str,
    multi: &MultiModelState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let multi_active = multi.is_active(provided_models);
    let mut tabs_row = h_flex().flex_nowrap().items_center().gap(px(2.0));
    for name in provided_models.models.keys() {
        tabs_row = tabs_row.child(model_tab_button(
            ElementId::from(format!("model-tab-{name}")),
            name.clone(),
            !multi_active && name.as_str() == selected,
            Event::SelectModelConfig(name.clone()),
            root,
            cx,
        ));
    }
    if multi_tab_visible(provided_models) {
        tabs_row = tabs_row.child(model_tab_button(
            "model-tab-multi".into(),
            lang.tr(MULTI_TAB_TITLE).to_string(),
            multi_active,
            Event::SelectMultiModelTab,
            root,
            cx,
        ));
    }
    let tabs = div()
        .id("model-tabs-scroll")
        .flex_1()
        .min_w_0()
        .overflow_x_scroll()
        .child(tabs_row);

    let gear_tip = lang.tr("Open Settings").to_string();
    let gear_button = Button::new("model-config-settings")
        .icon(IconName::Settings)
        .secondary()
        .small()
        .border_1()
        .border_color(cx.theme().border)
        .accessibility_label(gear_tip.clone())
        .tooltip(gear_tip)
        .on_click(on_message(root, model_cfg_message(Event::OpenSettings)));

    let header_row = h_flex()
        .w_full()
        .items_end()
        .gap_1()
        .child(tabs)
        .child(gear_button);
    let body = if multi_active {
        multi_model_body(provided_models, multi, lang, root, cx)
    } else {
        single_model_body(lang, bindings, cx)
    };

    v_flex()
        .w_full()
        .child(header_row)
        .child(
            div()
                .w_full()
                .p_2()
                .border_2()
                .border_color(cx.theme().border)
                .rounded_b(px(4.0))
                .child(body),
        )
        .into_any_element()
}

fn single_model_body(lang: Lang, bindings: &Bindings, cx: &GpuiApp) -> AnyElement {
    let provider = bindings.select(&SelectKey::ModelProvider);
    let model = bindings.select(&SelectKey::ModelId);
    let thinking = bindings.select(&SelectKey::ThinkingLevel);

    let mut picker_row = h_flex().w_full().items_center().gap_1();
    if let Some(e) = provider {
        picker_row = picker_row.child(
            div().flex_1().min_w_0().child(
                Select::new(&e)
                    .w_full()
                    .bg(cx.theme().button)
                    .text_size(px(16.0)),
            ),
        );
    }
    if let Some(e) = model {
        picker_row = picker_row.child(
            div().flex_1().min_w_0().child(
                Select::new(&e)
                    .w_full()
                    .bg(cx.theme().button)
                    .text_size(px(16.0)),
            ),
        );
    }

    let mut thinking_row = h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(Label::new(lang.tr("Thinking Level").to_string()).line_height(relative(1.375)));
    if let Some(e) = thinking {
        thinking_row = thinking_row.child(
            div().flex_1().min_w_0().child(
                Select::new(&e)
                    .w_full()
                    .bg(cx.theme().button)
                    .text_size(px(16.0))
                    .accessibility_label(lang.tr("Thinking Level").to_string()),
            ),
        );
    }

    v_flex()
        .w_full()
        .gap_2()
        .child(picker_row)
        .child(thinking_row)
        .into_any_element()
}

fn multi_model_body(
    provided_models: &ModelList,
    multi: &MultiModelState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let sources: Vec<_> = multi_sources(provided_models).collect();
    let selected_count = multi.selected_count(provided_models);
    let all_selected = selected_count == sources.len();
    let bulk_label = if all_selected {
        "Deselect All"
    } else {
        "Select All"
    };
    let bulk_button = Button::new("multi-model-bulk")
        .small()
        .secondary()
        .border_1()
        .border_color(cx.theme().border)
        .label(lang.tr(bulk_label).to_string())
        .on_click(on_message(
            root,
            model_cfg_message(Event::SetAllMultiModels(!all_selected)),
        ));
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            Label::new(
                lang.tr("{} selected")
                    .replacen("{}", &selected_count.to_string(), 1),
            )
            .text_size(px(12.0))
            .line_height(relative(1.375))
            .text_color(cx.theme().muted_foreground),
        )
        .child(bulk_button);

    let mut rows = v_flex().w_full().gap(px(2.0));
    for (source_label, cfg) in sources {
        let row_label = format!(
            "{} {}",
            cfg.model_id,
            thinking_level_label(Some(cfg), provided_models.get_model(cfg))
        );
        let provider_name = provided_models
            .providers
            .get(&cfg.provider_id)
            .map_or(cfg.provider_id.as_str(), |p| p.name.as_str());
        let tip = format!("{row_label} · {source_label} · {provider_name}");
        let toggle_label = source_label.to_string();
        rows = rows.child(
            Checkbox::new(ElementId::from(format!("multi-cb-{source_label}")))
                .label(row_label)
                .text_size(px(16.0))
                .tooltip(tip)
                .checked(multi.is_checked(source_label))
                .on_change(on_bool_message(root, move |on| {
                    model_cfg_message(Event::ToggleMultiModel(toggle_label.clone(), on))
                })),
        );
    }

    let list = div()
        .id("multi-model-list")
        .max_h(px(MULTI_LIST_MAX_HEIGHT))
        .w_full()
        .child(rows)
        .overflow_y_scroll();

    v_flex()
        .w_full()
        .gap_1()
        .child(header)
        .child(list)
        .into_any_element()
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
fn thinking_level_label<'a>(config: Option<&'a ModelConfig>, model: Option<&Model>) -> &'a str {
    let supports = model.is_some_and(|m| m.thinking);
    match config.filter(|cfg| supports && cfg.thinking) {
        Some(cfg) if cfg.thinking_level.is_empty() => THINKING_DEFAULT,
        Some(cfg) => cfg.thinking_level.as_str(),
        None => THINKING_NONE,
    }
}
