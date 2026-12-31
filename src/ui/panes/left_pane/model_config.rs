//! Left-pane model config tabs and multi-model selector.

use crabot::i18n::Lang;
use crabot::model::{ModelChoice, ModelList};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, ElementId, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px, relative,
};

use crate::app::model_config::{
    Event, MultiModelState, multi_sources, multi_tab_visible, thinking_level_label,
};
use crate::app::{Message, ModelSettingsEvent};
use crate::ui::app_view::{AppView, Bindings, SelectKey};
use crate::ui::widgets::{CheckboxExt as _, framed_select, on_bool_message, on_message};
use gpui_kit::InteractiveElement as _;

/// Label of the virtual multi-model tab (never a `ModelList.models` key).
const MULTI_TAB_TITLE: &str = "Multi";

/// Maximum checkbox-list height (about 4 rows); taller lists scroll and show a scrollbar.
const MULTI_LIST_MAX_HEIGHT: f32 = 100.0;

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
        .text_size(px(13.0))
        .rounded(ButtonRounded::None)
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
    choice: &ModelChoice,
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
            !multi_active && name.as_str() == choice.label,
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
        single_model_body(provided_models, choice, lang, root, bindings)
    };

    v_flex()
        .w_full()
        .child(header_row)
        .child(
            div()
                .w_full()
                .p(px(6.0))
                .border_2()
                .border_color(cx.theme().border)
                .rounded_b(px(4.0))
                .child(body),
        )
        .into_any_element()
}

fn single_model_body(
    provided_models: &ModelList,
    choice: &ModelChoice,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let has_config = provided_models.models.contains_key(&choice.label);
    let provider = bindings.select(&SelectKey::ModelProvider);
    let model = bindings.select(&SelectKey::ModelId);
    let thinking = bindings.select(&SelectKey::ThinkingLevel);

    let mut picker_row = h_flex().w_full().items_center().gap_1();
    for entity in [provider, model].into_iter().flatten() {
        picker_row = picker_row.child(div().flex_1().min_w_0().child(framed_select(
            entity.clone(),
            Select::new(&entity).text_size(px(16.0)),
            32.0,
        )));
    }

    let strict_checkbox = Checkbox::new("model-config-strict")
        .label(lang.tr("Strict Mode").to_string())
        .text_size(px(14.0))
        .center_label()
        .checked(choice.strict_mode)
        .disabled(!has_config)
        .tooltip(
            lang.tr("Strict tool parameter schemas; disable if a provider rejects tools.")
                .to_string(),
        )
        .on_change(on_bool_message(root, |enabled| {
            model_cfg_message(Event::ToggleStrictMode(enabled))
        }));

    let mut thinking_row = h_flex().w_full().items_center().gap_2().child(
        Label::new(lang.tr("Thinking Level").to_string())
            .text_size(px(14.0))
            .line_height(relative(1.375)),
    );
    if let Some(e) = thinking {
        thinking_row = thinking_row.child(
            div().flex_1().min_w_0().child(framed_select(
                e.clone(),
                Select::new(&e)
                    .text_size(px(16.0))
                    .accessibility_label(lang.tr("Thinking Level").to_string()),
                32.0,
            )),
        );
    }
    thinking_row = thinking_row.child(div().flex_shrink_0().child(strict_checkbox));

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
        .text_size(px(12.0))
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
        let mut row_label = format!(
            "{} {}",
            cfg.model_id,
            thinking_level_label(Some(cfg), provided_models.get_model(cfg))
        );
        if cfg.strict_mode {
            row_label.push_str(" strict");
        }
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
                .center_label()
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
