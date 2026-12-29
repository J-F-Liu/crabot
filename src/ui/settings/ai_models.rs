//! AI Models settings page: providers, models, pricing, and labels.

use super::layout::{
    card_rule, delete_button, error_label, form_label, form_row, framed_settings_select, hint,
    save_action_row, section_title, settings_card, settings_heading, settings_input,
    settings_input_compact, settings_select, sub_card,
};
use crate::app::settings::ai_models::{
    ModelParam, ModelsEvent, active_offer, can_fetch_models, display_model_ids,
    model_matches_filter, offers_for, provider_models, provider_named,
};
use crate::app::settings::state::SettingsState;
use crate::app::settings::types::{SettingsEvent, SettingsTab, settings_event_message};
use crate::ui::app_view::{AppView, Bindings, FieldKey, ModelParamKind, SelectKey};
use crate::ui::theme::active_colors;
use crate::ui::widgets::{dispatch_deferred, on_bool_message, on_message};
use crabot::model::{Cost, Model, currency_symbol};
use gpui_kit::AppContext as _;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window,
    div, px, relative,
};

// ── GPUI view helpers ───────────────────────────────────────────────

fn param_input(
    kind: ModelParamKind,
    label: &str,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Option<Input> {
    settings_input_compact(&FieldKey::ModelParam(kind), bindings, label, cx)
        .map(|input| input.text_size(px(11.0)))
}

fn detail_row(label: &str, value: String, cx: &GpuiApp) -> AnyElement {
    let c = active_colors(cx);
    let label_id = format!("model-detail-label-{label}");
    let value_id = format!("model-detail-value-{label}");
    h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(
            div().w(px(70.0)).flex_shrink_0().child(
                Label::new(label.to_string())
                    .id(label_id)
                    .text_size(px(11.0))
                    .line_height(relative(1.375))
                    .text_color(c.text_muted),
            ),
        )
        .child(
            Label::new(value)
                .id(value_id)
                .text_size(px(11.0))
                .line_height(relative(1.375))
                .text_color(c.text),
        )
        .into_any_element()
}

/// Right-aligned muted tag of fixed width for model edit rows.
fn edit_tag(label: &str, width: f32, cx: &GpuiApp) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .justify_end()
        .child(hint(cx, label.to_string()).id(format!("model-edit-tag-{label}")))
}

/// One inline row of the compact model parameter editor.
fn edit_row(label: &str, body: impl IntoElement, cx: &GpuiApp) -> Div {
    h_flex()
        .w_full()
        .gap(px(6.0))
        .items_center()
        .child(edit_tag(label, 74.0, cx))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.0))
                .items_center()
                .child(body),
        )
}

// ── Provider section ────────────────────────────────────────────────

fn provider_section(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let c = active_colors(cx);
    let mut header_row = h_flex()
        .w_full()
        .gap(px(8.0))
        .items_center()
        .child(settings_heading(lang.tr("Model Providers"), cx));
    let provider_select = (!state.working_models.providers.is_empty())
        .then(|| {
            settings_select(&SelectKey::ProviderSelect, bindings, 32.0, |select| {
                select
                    .id("settings-provider-select")
                    .placeholder(lang.tr("Select a provider"))
            })
        })
        .flatten();
    header_row = header_row.child(div().flex_1().min_w_0().children(provider_select));

    let mut header_actions = h_flex().gap(px(8.0)).items_center().child(
        Button::new("settings-provider-new")
            .primary()
            .text_size(px(16.0))
            .label(lang.tr("New"))
            .on_click(on_message(
                root,
                settings_event_message(ModelsEvent::NewProvider),
            )),
    );
    if state.is_new_provider {
        header_actions = header_actions.child(
            Button::new("settings-provider-cancel")
                .secondary()
                .border_1()
                .border_color(c.border)
                .text_size(px(16.0))
                .label(lang.tr("Cancel"))
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::CancelNewProvider),
                )),
        );
    } else if !state.selected_provider_id.is_empty() {
        header_actions = header_actions.child(
            Button::new("settings-provider-delete")
                .secondary()
                .border_1()
                .border_color(c.border)
                .text_size(px(16.0))
                .label(lang.tr("Delete"))
                .text_color(c.danger_text)
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::DeleteProvider(
                        state.selected_provider_id.clone(),
                    )),
                )),
        );
    }
    header_row = header_row.child(header_actions);

    let is_editing = !state.selected_provider_id.is_empty() || state.is_new_provider;
    let section = v_flex().w_full().gap(px(12.0)).child(header_row);

    if !is_editing {
        let card = settings_card(cx).px(px(16.0)).py(px(16.0)).child(
            Label::new(lang.tr("Select a provider to edit, or create a new one."))
                .text_size(px(13.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted),
        );
        return section.child(card).into_any_element();
    }

    let mut form = v_flex().w_full().gap(px(12.0));
    if let Some(input) = settings_input(&FieldKey::ProviderName, bindings, lang.tr("Name"), cx) {
        form = form.child(form_row(lang.tr("Name"), input, cx));
    }
    if let Some(input) = settings_input(
        &FieldKey::ProviderBaseUrl,
        bindings,
        lang.tr("Base URL"),
        cx,
    ) {
        form = form.child(form_row(lang.tr("Base URL"), input, cx));
    }

    let api_select = framed_settings_select(&SelectKey::ProviderApiType, bindings);
    let auth_select = framed_settings_select(&SelectKey::ProviderAuth, bindings);
    let mut type_row = h_flex()
        .w_full()
        .gap(px(12.0))
        .items_center()
        .child(form_label(lang.tr("API Type"), cx));
    type_row = type_row.child(div().flex_1().min_w_0().children(api_select));
    type_row = type_row.child(
        div().flex_shrink_0().child(
            Label::new(lang.tr("Auth Type"))
                .text_size(px(14.0))
                .line_height(relative(1.375)),
        ),
    );
    type_row = type_row.child(div().flex_1().min_w_0().children(auth_select));
    form = form.child(type_row);

    let more_label = if state.provider_advanced {
        lang.tr("Less")
    } else {
        lang.tr("More")
    };
    let mut api_key_row = h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(form_label(lang.tr("API Key"), cx));
    if let Some(input) = settings_input(&FieldKey::ProviderApiKey, bindings, lang.tr("API Key"), cx)
    {
        api_key_row = api_key_row.child(div().flex_1().min_w_0().child(input.mask_toggle()));
    }
    api_key_row = api_key_row.child(
        Button::new("settings-provider-more")
            .secondary()
            .small()
            .h(px(23.0))
            .px(px(10.0))
            .text_size(px(12.0))
            .border_1()
            .border_color(active_colors(cx).border)
            .label(more_label)
            .on_click(on_message(
                root,
                settings_event_message(ModelsEvent::ToggleProviderAdvanced),
            )),
    );
    form = form.child(api_key_row);

    if state.provider_advanced {
        if let Some(input) = settings_input(
            &FieldKey::ProviderExtraBody,
            bindings,
            lang.tr("Extra Body (JSON)"),
            cx,
        ) {
            form = form.child(form_row(lang.tr("Extra Body (JSON)"), input, cx));
        }
        if let Some(input) = settings_input(
            &FieldKey::ProviderHeaders,
            bindings,
            lang.tr("Headers (JSON)"),
            cx,
        ) {
            form = form.child(form_row(lang.tr("Headers (JSON)"), input, cx));
        }
    }

    let strict_hint = hint(
        cx,
        lang.tr("Strict tool parameter schemas; disable if a provider rejects tools."),
    );
    form = form.child(
        h_flex()
            .w_full()
            .gap(px(10.0))
            .items_center()
            .child(form_label(lang.tr("Strict Mode"), cx))
            .child(
                Switch::new("settings-provider-strict")
                    .small()
                    .checked(state.provider_strict_mode)
                    .accessibility_label(lang.tr("Strict Mode"))
                    .on_change(on_bool_message(root, |checked| {
                        settings_event_message(ModelsEvent::ToggleProviderStrictMode(checked))
                    })),
            )
            .child(div().flex_1().min_w_0().child(strict_hint)),
    );

    if let Some(message) = &state.provider_form_error {
        form = form.child(error_label(cx, lang.tr(message), 12.0));
    }

    form = form
        .child(card_rule(cx))
        .child(models_section(state, root, bindings, cx));

    let card = settings_card(cx).p(px(16.0)).gap(px(12.0)).child(form);
    section.child(card).into_any_element()
}

// ── Models section ──────────────────────────────────────────────────

fn manual_add_editor(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> Div {
    let lang = state.language;
    let can_commit = !state.new_model_id.trim().is_empty() && provider_named(state);
    let mut col = v_flex().w_full().gap(px(4.0));
    if let Some(input) =
        settings_input_compact(&FieldKey::NewModelId, bindings, lang.tr("Model ID"), cx)
    {
        col = col.child(
            input
                .text_size(px(12.0))
                .font_family(cx.theme().mono_font_family.clone()),
        );
    }
    col = col.child(
        h_flex()
            .w_full()
            .gap(px(8.0))
            .items_center()
            .child(
                Button::new("settings-manual-model-add")
                    .small()
                    .h(px(23.0))
                    .px(px(10.0))
                    .text_size(px(12.0))
                    .primary()
                    .label(lang.tr("Add Model"))
                    .disabled(!can_commit)
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::AddModel),
                    )),
            )
            .child(
                Button::new("settings-manual-model-cancel")
                    .small()
                    .h(px(23.0))
                    .px(px(10.0))
                    .text_size(px(12.0))
                    .secondary()
                    .border_1()
                    .border_color(active_colors(cx).border)
                    .label(lang.tr("Cancel"))
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::CancelAddModel),
                    )),
            ),
    );
    if let Some(err) = &state.model_add_error {
        col = col.child(error_label(cx, err.clone(), 11.0));
    }
    col
}

fn model_row(
    state: &SettingsState,
    id: &str,
    idx: usize,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let checked = provider_models(state).is_some_and(|ms| ms.iter().any(|m| m.id == id));
    let is_selected = state.selected_model_id.as_deref() == Some(id);
    let toggle_id = id.to_string();
    let detail_id = id.to_string();

    let mut cb = Checkbox::new(("model-check", idx))
        .checked(checked)
        .accessibility_label(id.to_string())
        .disabled(!provider_named(state));
    if provider_named(state) {
        cb = cb.on_change(on_bool_message(root, move |v| {
            settings_event_message(ModelsEvent::ToggleModel(toggle_id.clone(), v))
        }));
    }

    let accent: gpui_kit::Hsla = active_colors(cx).accent.into();
    let mut id_cell = div()
        .id(("model-detail-btn", idx))
        .flex_1()
        .min_w_0()
        .px(px(6.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(gpui_kit::Hsla { a: 0.0, ..accent })
        .cursor_pointer()
        .on_click(on_message(
            root,
            settings_event_message(ModelsEvent::SelectModelDetail(detail_id)),
        ))
        .child(
            div().w_full().min_w_0().truncate().child(
                Label::new(id.to_string())
                    .id(("model-id-label", idx))
                    .text_size(px(12.0))
                    .line_height(relative(1.375)),
            ),
        );
    if is_selected {
        id_cell = id_cell
            .bg(gpui_kit::Hsla { a: 0.12, ..accent })
            .border_color(gpui_kit::Hsla { a: 0.30, ..accent });
    }

    h_flex()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .px(px(4.0))
        .py(px(2.0))
        .child(cb)
        .child(id_cell)
        .into_any_element()
}

fn model_list_card(
    state: &SettingsState,
    total_count: usize,
    display_ids: &[&str],
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let c = active_colors(cx);
    let mut card = v_flex()
        .w_full()
        .rounded(px(6.0))
        .border_1()
        .border_color(c.border)
        .bg(c.card)
        .overflow_hidden();

    // Keep search visible so an empty filter result can be cleared.
    if (!state.model_filter.is_empty() || total_count > 9)
        && let Some(input) = settings_input_compact(
            &FieldKey::ModelSearch,
            bindings,
            lang.tr("Search models…"),
            cx,
        )
    {
        card = card
            .child(
                div()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .child(input.text_size(px(12.0))),
            )
            .child(card_rule(cx));
    }

    let rows_view: AnyElement = if display_ids.is_empty() {
        hint(cx, lang.tr("No models match the search filter."))
            .text_size(px(11.0))
            .into_any_element()
    } else {
        let mut list_col = v_flex().w_full().gap(px(1.0));
        for (idx, &id) in display_ids.iter().enumerate() {
            list_col = list_col.child(model_row(state, id, idx, root, cx));
        }
        list_col.into_any_element()
    };
    card = card.child(
        div()
            .id("models-list-scroll")
            .w_full()
            .max_h(px(220.0))
            .overflow_y_scrollbar()
            .child(div().w_full().px(px(6.0)).py(px(4.0)).child(rows_view)),
    );
    card = card.child(card_rule(cx));

    let footer: AnyElement = if state.adding_model {
        manual_add_editor(state, root, bindings, cx).into_any_element()
    } else {
        h_flex()
            .w_full()
            .gap(px(8.0))
            .items_center()
            .child(
                Button::new("settings-start-add-model")
                    .secondary()
                    .small()
                    .h(px(23.0))
                    .px(px(10.0))
                    .text_size(px(12.0))
                    .border_1()
                    .border_color(c.border)
                    .label(lang.tr("+ Add Model"))
                    .disabled(!provider_named(state))
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::StartAddModel),
                    )),
            )
            .child(
                Button::new("settings-refresh-models")
                    .secondary()
                    .small()
                    .h(px(23.0))
                    .px(px(10.0))
                    .text_size(px(12.0))
                    .border_1()
                    .border_color(c.border)
                    .label(lang.tr("Refresh List"))
                    .disabled(!can_fetch_models(state))
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::RefreshModels),
                    )),
            )
            .into_any_element()
    };
    let mut footer_col = v_flex().w_full().gap(px(4.0)).child(footer);
    if let Some(err) = &state.models_fetch_error {
        footer_col = footer_col.child(error_label(cx, err.clone(), 11.0));
    }
    card.child(div().w_full().px(px(8.0)).py(px(6.0)).child(footer_col))
        .into_any_element()
}

fn models_section(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let all_ids = display_model_ids(state);

    let body: AnyElement = if state.fetching_models {
        hint(cx, lang.tr("Loading models…"))
            .text_size(px(12.0))
            .into_any_element()
    } else if all_ids.is_empty() {
        if state.adding_model {
            manual_add_editor(state, root, bindings, cx).into_any_element()
        } else {
            let mut col = v_flex().w_full().gap(px(4.0)).child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        Button::new("settings-fetch-models-empty")
                            .small()
                            .primary()
                            .label(lang.tr("Fetch Models"))
                            .disabled(!can_fetch_models(state))
                            .on_click(on_message(
                                root,
                                settings_event_message(ModelsEvent::RefreshModels),
                            )),
                    )
                    .child(
                        Button::new("settings-add-model-empty")
                            .small()
                            .secondary()
                            .h(px(24.0))
                            .px(px(10.0))
                            .text_size(px(12.0))
                            .border_1()
                            .border_color(active_colors(cx).border)
                            .label(lang.tr("Add Model"))
                            .disabled(!provider_named(state))
                            .on_click(on_message(
                                root,
                                settings_event_message(ModelsEvent::StartAddModel),
                            )),
                    ),
            );
            if let Some(err) = &state.models_fetch_error {
                col = col.child(error_label(cx, err.clone(), 11.0));
            }
            col.into_any_element()
        }
    } else {
        let display_ids: Vec<&str> = all_ids
            .iter()
            .copied()
            .filter(|id| {
                state.model_filter.is_empty()
                    || model_matches_filter(id, &state.model_filter, &state.model_db)
            })
            .collect();
        h_flex()
            .w_full()
            .gap(px(10.0))
            .items_start()
            .child(
                div()
                    .flex_1()
                    .flex_grow(2.0)
                    .min_w_0()
                    .child(model_list_card(
                        state,
                        all_ids.len(),
                        &display_ids,
                        root,
                        bindings,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .flex_grow(3.0)
                    .min_w_0()
                    .child(model_details_view(state, root, bindings, cx)),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(section_title(lang.tr("Models"), cx))
        .child(body)
        .into_any_element()
}

// ── Model detail panel ──────────────────────────────────────────────

fn detail_placeholder(message: &str, cx: &GpuiApp) -> AnyElement {
    sub_card(cx)
        .h(px(130.0))
        .items_center()
        .justify_center()
        .child(
            Label::new(message.to_string())
                .text_size(px(12.0))
                .line_height(relative(1.375))
                .text_color(active_colors(cx).text_muted),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn model_detail_panel(
    cost: &Cost,
    input: &[String],
    context_window: u32,
    max_tokens: u32,
    name: &str,
    thinking: bool,
    levels: &[String],
    lang: crabot::i18n::Lang,
    cx: &GpuiApp,
) -> Div {
    let sym = currency_symbol(&cost.currency);
    let ctx = if context_window > 0 {
        context_window.to_string()
    } else {
        "—".to_string()
    };
    let max_tok = if max_tokens > 0 {
        max_tokens.to_string()
    } else {
        "—".to_string()
    };

    let mut rows = v_flex().w_full().gap(px(2.0));
    rows = rows
        .child(detail_row(
            lang.tr("Name"),
            if name.is_empty() {
                "—".to_string()
            } else {
                name.to_string()
            },
            cx,
        ))
        .child(detail_row(
            lang.tr("Thinking"),
            if thinking {
                lang.tr("yes").to_string()
            } else {
                lang.tr("no").to_string()
            },
            cx,
        ));
    if !levels.is_empty() {
        rows = rows.child(detail_row(lang.tr("Think Levels"), levels.join(", "), cx));
    }
    if !input.is_empty() {
        rows = rows.child(detail_row(lang.tr("Input Modes"), input.join(", "), cx));
    }
    rows = rows
        .child(detail_row(lang.tr("Context"), ctx, cx))
        .child(detail_row(lang.tr("Max Output Tokens"), max_tok, cx))
        .child(detail_row(
            lang.tr("Cost (in)"),
            format!("{sym}{:.4}/M", cost.input),
            cx,
        ))
        .child(detail_row(
            lang.tr("Cost (out)"),
            format!("{sym}{:.4}/M", cost.output),
            cx,
        ));
    if cost.cache_read > 0.0 || cost.cache_write > 0.0 {
        rows = rows
            .child(detail_row(
                lang.tr("Cache read"),
                format!("{sym}{:.4}/M", cost.cache_read),
                cx,
            ))
            .child(detail_row(
                lang.tr("Cache write"),
                format!("{sym}{:.4}/M", cost.cache_write),
                cx,
            ));
    }
    rows
}

fn model_details_view(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let Some(selected_id) = &state.selected_model_id else {
        return detail_placeholder(lang.tr("Click a model ID to see details."), cx);
    };
    if let Some(model) =
        provider_models(state).and_then(|ms| ms.iter().find(|m| &m.id == selected_id))
    {
        let offers = offers_for(state, &model.id);
        return match state.model_edit.as_ref() {
            Some(_) => model_edit_panel(model, offers, root, bindings, lang, cx),
            None => sub_card(cx)
                .gap(px(2.0))
                .child(model_detail_panel(
                    &model.cost,
                    &model.input,
                    model.context_window,
                    model.max_tokens,
                    &model.name,
                    model.thinking,
                    &model.thinking_levels,
                    lang,
                    cx,
                ))
                .into_any_element(),
        };
    }
    let Some(details) = state.model_db.get(selected_id) else {
        return detail_placeholder(
            lang.tr("Check the box to add this model,\nthen save to see parameters."),
            cx,
        );
    };

    let active_cost = active_offer(state, details);
    let detail = sub_card(cx).gap(px(2.0)).child(model_detail_panel(
        active_cost,
        &details.input,
        details.context_window,
        details.max_tokens,
        &details.name,
        details.thinking,
        &[],
        lang,
        cx,
    ));
    if details.offers.len() <= 1 {
        return detail.into_any_element();
    }
    let offer_row = h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(
            div().w(px(60.0)).flex_shrink_0().child(
                Label::new(lang.tr("Offer"))
                    .text_size(px(12.0))
                    .line_height(relative(1.375))
                    .text_color(active_colors(cx).text_muted),
            ),
        )
        .child(div().flex_1().min_w_0().children(settings_select(
            &SelectKey::ModelOffer,
            bindings,
            20.0,
            |select| select.text_size(px(11.0)),
        )));
    v_flex()
        .w_full()
        .gap(px(6.0))
        .child(offer_row)
        .child(detail)
        .into_any_element()
}

fn model_edit_panel(
    model: &Model,
    offers: &[Cost],
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    lang: crabot::i18n::Lang,
    cx: &GpuiApp,
) -> AnyElement {
    let mut col = v_flex().w_full().gap(px(4.0));

    if let Some(input) = param_input(ModelParamKind::Name, lang.tr("Name"), bindings, cx) {
        col = col.child(edit_row(
            lang.tr("Name"),
            div().flex_1().min_w_0().child(input),
            cx,
        ));
    }

    if let Some(levels) = param_input(
        ModelParamKind::ThinkingLevels,
        lang.tr("Think Levels"),
        bindings,
        cx,
    ) {
        let thinking_cb = Checkbox::new("model-param-thinking")
            .accessibility_label(lang.tr("Thinking"))
            .checked(model.thinking)
            .on_change(on_bool_message(root, |v| {
                settings_event_message(ModelsEvent::EditModelParam(ModelParam::Thinking(v)))
            }));
        let body = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.0))
            .items_center()
            .child(thinking_cb)
            .child(hint(cx, lang.tr("Levels")))
            .child(div().flex_1().min_w_0().child(levels));
        col = col.child(edit_row(lang.tr("Thinking"), body, cx));
    }

    if let Some(input) = param_input(ModelParamKind::Input, lang.tr("Input Modes"), bindings, cx) {
        col = col.child(edit_row(
            lang.tr("Input Modes"),
            div().flex_1().min_w_0().child(input),
            cx,
        ));
    }

    let ctx_input = param_input(
        ModelParamKind::ContextWindow,
        lang.tr("Context"),
        bindings,
        cx,
    );
    let max_input = param_input(
        ModelParamKind::MaxTokens,
        lang.tr("Max Output Tokens"),
        bindings,
        cx,
    );
    let context_body = h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .child(div().w(px(72.0)).flex_shrink_0().children(ctx_input))
        .child(hint(cx, lang.tr("Max Output Tokens")))
        .child(div().w(px(72.0)).flex_shrink_0().children(max_input));
    col = col.child(edit_row(lang.tr("Context"), context_body, cx));

    if offers.len() > 1 {
        let offer_select = settings_select(&SelectKey::ModelOffer, bindings, 20.0, |select| {
            select.text_size(px(11.0)).placeholder(lang.tr("Custom"))
        });
        col = col.child(edit_row(
            lang.tr("Offer"),
            div().w(px(120.0)).flex_shrink_0().children(offer_select),
            cx,
        ));
    }

    let cost_in = param_input(ModelParamKind::CostInput, lang.tr("Input"), bindings, cx);
    let cost_out = param_input(ModelParamKind::CostOutput, lang.tr("Output"), bindings, cx);
    let cost_body = h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .child(edit_tag(lang.tr("Input"), 46.0, cx))
        .child(div().w(px(72.0)).flex_shrink_0().children(cost_in))
        .child(edit_tag(lang.tr("Output"), 46.0, cx))
        .child(div().w(px(72.0)).flex_shrink_0().children(cost_out));
    col = col.child(edit_row(lang.tr("Cost /M"), cost_body, cx));

    let cache_r = param_input(
        ModelParamKind::CostCacheRead,
        lang.tr("Cache read"),
        bindings,
        cx,
    );
    let cache_w = param_input(
        ModelParamKind::CostCacheWrite,
        lang.tr("Cache write"),
        bindings,
        cx,
    );
    let cache_body = h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .child(edit_tag(lang.tr("Read"), 46.0, cx))
        .child(div().w(px(72.0)).flex_shrink_0().children(cache_r))
        .child(edit_tag(lang.tr("Write"), 46.0, cx))
        .child(div().w(px(72.0)).flex_shrink_0().children(cache_w));
    col = col.child(edit_row(lang.tr("Cache /M"), cache_body, cx));

    let currency_select = settings_select(&SelectKey::ModelCurrency, bindings, 20.0, |select| {
        select.text_size(px(11.0))
    });
    let peak_cb = Checkbox::new("model-param-peak")
        .accessibility_label(lang.tr("Peak ×2"))
        .checked(model.cost.double_on_peak_hour)
        .on_change(on_bool_message(root, |v| {
            settings_event_message(ModelsEvent::EditModelParam(ModelParam::DoubleOnPeakHour(v)))
        }));
    let currency_body = h_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .child(div().w(px(90.0)).flex_shrink_0().children(currency_select))
        .child(hint(cx, lang.tr("Peak ×2")))
        .child(peak_cb);
    col = col.child(edit_row(lang.tr("Currency"), currency_body, cx));

    sub_card(cx)
        .px(px(10.0))
        .py(px(6.0))
        .gap(px(4.0))
        .child(col)
        .into_any_element()
}

// ── Label section ──────────────────────────────────────────────────

#[derive(Clone)]
struct LabelDragPayload(String);

struct LabelDragPreview(String);

impl Render for LabelDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().p_2().child(Tag::new().child(self.0.clone()))
    }
}

fn label_section(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let c = active_colors(cx);
    let mut chips = h_flex().gap(px(8.0)).items_center();
    for (i, name) in state.working_models.models.keys().enumerate() {
        let chip_name = name.clone();
        let target_name = name.clone();
        let drop_root = root.clone();
        let drag_name = name.clone();

        let chip = h_flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(4.0))
            .rounded(px(999.0))
            .border_1()
            .border_color(c.border)
            .bg(c.surface)
            .child(
                Label::new(name.clone())
                    .id(("label-chip-name", i))
                    .text_size(px(13.0))
                    .line_height(relative(1.375))
                    .text_color(c.text),
            )
            .child(delete_button(
                ("label-delete", i),
                format!("Delete {chip_name}"),
                &drop_root,
                ModelsEvent::DeleteLabel(drag_name),
                cx,
            ));

        chips = chips.child(
            div()
                .id(("label-chip", i))
                .flex_shrink_0()
                .on_drag(
                    LabelDragPayload(name.clone()),
                    |payload: &LabelDragPayload, _, _, cx: &mut GpuiApp| {
                        let label = payload.0.clone();
                        cx.new(|_| LabelDragPreview(label))
                    },
                )
                .on_drop::<LabelDragPayload>(move |dragged, window, cx| {
                    let msg = settings_event_message(ModelsEvent::MoveLabelByName(
                        dragged.0.clone(),
                        target_name.clone(),
                    ));
                    dispatch_deferred(&drop_root, window, cx, vec![msg]);
                })
                .child(chip),
        );
    }

    if chips_children_empty(state) {
        chips = chips.child(
            Label::new(lang.tr("No labels yet. Click + to add one."))
                .text_size(px(13.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted),
        );
    }

    if state.adding_label {
        if let Some(input) =
            settings_input(&FieldKey::NewLabel, bindings, lang.tr("Label name"), cx)
        {
            let input = input
                .h(px(28.0))
                .px(px(12.0))
                .rounded(px(999.0))
                .border_color(c.accent);
            let label_root = root.clone();
            chips = chips.child(
                div()
                    .id("settings-new-label-wrap")
                    .w(px(140.0))
                    // Escape inside the label input commits the pending label and keeps
                    // Settings open (runs on propagated input::Escape before Dialog Cancel).
                    // Dialog on_cancel stays a pure close for X / backdrop clicks.
                    .on_action(
                        move |_: &gpui_kit::component::input::Escape, window, cx: &mut GpuiApp| {
                            let adding_label = label_root.upgrade().is_some_and(|view| {
                                view.read(cx).app.settings_dialog.is_adding_label()
                            });
                            if adding_label {
                                cx.stop_propagation();
                                dispatch_deferred(
                                    &label_root,
                                    window,
                                    cx,
                                    vec![settings_event_message(ModelsEvent::AddLabel)],
                                );
                            } else {
                                cx.propagate();
                            }
                        },
                    )
                    .child(input),
            );
        }
    } else {
        chips = chips.child(
            Button::new("settings-add-label-btn")
                .small()
                .h(px(28.0))
                .px(px(12.0))
                .text_size(px(13.0))
                .rounded(px(999.0))
                .label("+")
                .accessibility_label(lang.tr("Add Label"))
                .text_color(c.accent)
                .border_1()
                .border_color(c.accent)
                .bg(c.card)
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::StartAddLabel),
                )),
        );
    }

    let card = settings_card(cx)
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(6.0))
        .child(
            div()
                .id("settings-label-chips")
                .w_full()
                .child(chips)
                .overflow_x_scrollbar(),
        )
        .child(
            hint(
                cx,
                lang.tr("Drag labels to reorder · Click + to add a new label"),
            )
            .text_size(px(12.0)),
        );

    v_flex()
        .w_full()
        .gap(px(8.0))
        .child(settings_heading(lang.tr("Model Labels"), cx))
        .child(card)
        .into_any_element()
}

fn chips_children_empty(state: &SettingsState) -> bool {
    state.working_models.models.is_empty() && !state.adding_label
}

// ── Page ───────────────────────────────────────────────────────────

/// Full "AI Models" tab page: provider editor, label editor, and action buttons.
pub(super) fn ai_models_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(px(12.0))
        .child(provider_section(state, root, bindings, cx))
        .child(label_section(state, root, bindings, cx))
        .child(save_action_row(
            state,
            SettingsTab::AiModels,
            SettingsEvent::Models(ModelsEvent::SaveModels),
            root,
        ))
        .into_any_element()
}
