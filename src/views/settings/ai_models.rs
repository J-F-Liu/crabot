use std::sync::LazyLock;

use super::{SettingsEvent, SettingsState, SettingsTab, input_field, settings_event_message};
use crate::app_view::{AppView, Bindings, FieldKey, ModelParamKind, SelectKey};
use crate::widgets::{dispatch_deferred, on_bool_message, on_message};
use crabot::model::{Cost, Model, currency_symbol};
use crabot::model_database::ModelDatabase;
use genai::adapter::AdapterKind;
use gpui_kit::AppContext as _;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Selectable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::form::Field;
use gpui_kit::component::group_box::GroupBox;
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::tag::Tag;
use gpui_kit::{
    AnyElement, App as GpuiApp, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};

// Adapters that need a special auth flow (GCP/AWS/OAuth) and cannot run on a
// base URL + bearer key.
const API_TYPES_EXCLUDED: &[&str] = &["vertex", "github_copilot", "bedrock_sigv4"];

/// Provider-form API-type choices, derived from genai's registry so new
/// adapters show up without a second list to maintain.
pub(crate) static API_TYPES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    AdapterKind::all()
        .iter()
        .map(AdapterKind::as_lower_str)
        .filter(|name| !API_TYPES_EXCLUDED.contains(name))
        .collect()
});

// ── Events ──────────────────────────────────────────────────────────

/// Events for the AI Models tab: provider, model, and label editing.
#[derive(Debug, Clone)]
pub(crate) enum ModelsEvent {
    // Provider actions
    SelectProvider(String),
    EditProviderName(String),
    EditProviderBaseUrl(String),
    EditProviderApiType(String),
    EditProviderAuth(String),
    EditProviderApiKey(String),
    /// Expand/collapse the advanced provider fields (extra body, headers).
    ToggleProviderAdvanced,
    EditProviderExtraBody(String),
    EditProviderHeaders(String),
    ToggleProviderStrictMode(bool),
    NewProvider,
    DeleteProvider(String),
    CancelNewProvider,
    /// Model-list fetch result; the `u64` generation discards stale responses.
    ModelsFetched(String, u64, Result<Vec<String>, String>),
    /// Manually refresh the available-model list for the current provider.
    RefreshModels,
    /// Open the inline editor that adds a model by typing its ID (no fetch).
    StartAddModel,
    /// Raw text of the model ID being typed in the "Add Model" editor.
    EditNewModelId(String),
    /// Commit the typed ID as a checked model (Enter or the Add button).
    AddModel,
    /// Close the "Add Model" editor without adding.
    CancelAddModel,
    /// Raw text of the model search box.
    EditModelSearch(String),
    /// Apply the search text as the model-list filter.
    ApplyModelFilter,
    ToggleModel(String, bool),
    SelectModelDetail(String),
    /// Edit one parameter of the currently-selected checked model.
    EditModelParam(ModelParam),
    /// Choose the pricing offer to display (preview) or use (checked model).
    SelectOfferSource(String),
    // Label actions
    DeleteLabel(String),
    /// Show the blank new-label capsule and focus its input.
    StartAddLabel,
    NewLabelName(String),
    /// Confirm the new-label input (Enter or focus loss).
    AddLabel,
    /// Move a label from its current position to another label's position.
    MoveLabelByName(String, String),
    /// Result of a focus check on the new-label input; `false` means the
    /// input lost focus and the pending label should be confirmed.
    LabelInputFocus(bool),
    /// Persist the working model list to disk.
    SaveModels,
}

// ── Model parameter editor ───────────────────────────────────────

/// One editable parameter of a checked model.
#[derive(Debug, Clone)]
pub(crate) enum ModelParam {
    Name(String),
    Thinking(bool),
    /// Comma-separated level names.
    ThinkingLevels(String),
    /// Comma-separated input modes ("text", "image", …).
    Input(String),
    ContextWindow(String),
    MaxTokens(String),
    CostInput(String),
    CostOutput(String),
    CostCacheRead(String),
    CostCacheWrite(String),
    Currency(String),
    DoubleOnPeakHour(bool),
}

/// Raw-text drafts backing the parameter editor — keeps partially-typed
/// numbers visible instead of snapping back to the last valid value.
#[derive(Debug, Clone, Default)]
pub(crate) struct ModelEditDraft {
    pub(crate) name: String,
    pub(crate) thinking_levels: String,
    pub(crate) input: String,
    pub(crate) context_window: String,
    pub(crate) max_tokens: String,
    pub(crate) cost_input: String,
    pub(crate) cost_output: String,
    pub(crate) cost_cache_read: String,
    pub(crate) cost_cache_write: String,
    pub(crate) currency: String,
}

impl ModelEditDraft {
    /// Seed raw-text drafts from a model's current parameters.
    fn from_model(m: &Model) -> Self {
        let mut draft = Self {
            name: m.name.clone(),
            thinking_levels: m.thinking_levels.join(", "),
            input: m.input.join(", "),
            context_window: m.context_window.to_string(),
            max_tokens: m.max_tokens.to_string(),
            ..Self::default()
        };
        draft.sync_cost(&m.cost);
        draft
    }

    /// Copy a cost's prices into the price drafts.
    fn sync_cost(&mut self, cost: &Cost) {
        self.cost_input = cost.input.to_string();
        self.cost_output = cost.output.to_string();
        self.cost_cache_read = cost.cache_read.to_string();
        self.cost_cache_write = cost.cache_write.to_string();
        self.currency = cost.currency.to_string();
    }

    /// Record the raw text of an edited field (flags have no draft).
    fn record(&mut self, param: &ModelParam) {
        let (field, value) = match param {
            ModelParam::Name(v) => (&mut self.name, v),
            ModelParam::ThinkingLevels(v) => (&mut self.thinking_levels, v),
            ModelParam::Input(v) => (&mut self.input, v),
            ModelParam::ContextWindow(v) => (&mut self.context_window, v),
            ModelParam::MaxTokens(v) => (&mut self.max_tokens, v),
            ModelParam::CostInput(v) => (&mut self.cost_input, v),
            ModelParam::CostOutput(v) => (&mut self.cost_output, v),
            ModelParam::CostCacheRead(v) => (&mut self.cost_cache_read, v),
            ModelParam::CostCacheWrite(v) => (&mut self.cost_cache_write, v),
            ModelParam::Currency(v) => (&mut self.currency, v),
            ModelParam::Thinking(_) | ModelParam::DoubleOnPeakHour(_) => return,
        };
        *field = value.clone();
    }
}

/// Split a comma-separated draft string into trimmed, non-empty entries.
fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

// Models of the currently-edited provider.
fn provider_models(state: &SettingsState) -> Option<&[Model]> {
    state
        .working_models
        .providers
        .get(&state.selected_provider_id)
        .map(|p| p.models.as_slice())
}

/// Whether the edited provider can accept models — a new provider must be
/// named first. Gates checkboxes, the Add buttons, and Enter submit.
fn provider_named(state: &SettingsState) -> bool {
    !state.is_new_provider || !state.provider_name.trim().is_empty()
}

/// Whether the provider form has a base URL to fetch a model list from.
fn can_fetch_models(state: &SettingsState) -> bool {
    !state.provider_base_url.trim().is_empty()
}

/// IDs shown: checked models first, then unchecked, then fetched.
fn display_model_ids(state: &SettingsState) -> Vec<&str> {
    let mut ids: Vec<&str> = provider_models(state)
        .map(|ms| ms.iter().map(|m| m.id.as_str()).collect())
        .unwrap_or_default();
    // Checked models stay visible even when /models no longer offers them.
    for id in state
        .unchecked_model_ids()
        .chain(state.available_model_ids.iter().map(String::as_str))
    {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// True when the model ID or its database name matches `query` (case-insensitive).
fn model_matches_filter(id: &str, query: &str, db: &ModelDatabase) -> bool {
    id.to_lowercase().contains(query)
        || db
            .get(id)
            .is_some_and(|m| m.name.to_lowercase().contains(query))
}

/// Parse a numeric field: empty means unset (default), invalid keeps `current`.
fn parse_field<T: Default + std::str::FromStr>(raw: &str, current: T) -> T {
    let raw = raw.trim();
    if raw.is_empty() {
        T::default()
    } else {
        raw.parse().unwrap_or(current)
    }
}

/// Apply one [`ModelParam`] to a model.
fn apply_to_model(model: &mut Model, param: &ModelParam) {
    use ModelParam::*;
    match param {
        Name(v) => model.name = v.clone(),
        Thinking(v) => model.thinking = *v,
        ThinkingLevels(v) => model.thinking_levels = split_csv(v),
        Input(v) => model.input = split_csv(v),
        ContextWindow(v) => model.context_window = parse_field(v, model.context_window),
        MaxTokens(v) => model.max_tokens = parse_field(v, model.max_tokens),
        CostInput(v) => model.cost.input = parse_field(v, model.cost.input),
        CostOutput(v) => model.cost.output = parse_field(v, model.cost.output),
        CostCacheRead(v) => model.cost.cache_read = parse_field(v, model.cost.cache_read),
        CostCacheWrite(v) => model.cost.cache_write = parse_field(v, model.cost.cache_write),
        DoubleOnPeakHour(v) => model.cost.double_on_peak_hour = *v,
        // Keep the current currency if the new value doesn't fit.
        Currency(v) => {
            model.cost.currency = v.trim().try_into().unwrap_or(model.cost.currency);
        }
    }
}

/// Apply one [`ModelParam`] to the selected checked model, keeping the
/// raw-text drafts in sync so partially-typed input stays visible.
fn apply_model_param(state: &mut SettingsState, param: ModelParam) {
    let Some(id) = state.selected_model_id.clone() else {
        return;
    };
    let Some(provider) = state
        .working_models
        .providers
        .get_mut(&state.selected_provider_id)
    else {
        return;
    };
    if let Some(model) = provider.models.iter_mut().find(|m| m.id == id) {
        apply_to_model(model, &param);
        // Keep the draft in sync only after a successful apply.
        if let Some(d) = state.model_edit.as_mut() {
            d.record(&param);
        }
    }
}

/// The active offer of a DB model: the selected source, else the primary cost.
fn active_offer<'a>(state: &SettingsState, model: &'a Model) -> &'a Cost {
    state
        .selected_offer_source
        .as_deref()
        .and_then(|src| model.offers.iter().find(|o| o.source == src))
        .unwrap_or_else(|| model.offers.first().unwrap_or(&model.cost))
}

/// Pricing offers known for a model ID; empty for unknown (custom) IDs.
pub(crate) fn offers_for<'a>(state: &'a SettingsState, id: &str) -> &'a [Cost] {
    state.model_db.get(id).map_or(&[], |m| m.offers.as_slice())
}

/// Whether two costs carry the same prices and currency.
fn same_prices(a: &Cost, b: &Cost) -> bool {
    a.input == b.input
        && a.output == b.output
        && a.cache_read == b.cache_read
        && a.cache_write == b.cache_write
        && a.currency == b.currency
}

/// The offer behind a model's prices: the one named by `cost.source` when its
/// prices match, else any offer with the same prices; `None` means custom.
pub(crate) fn current_offer<'a>(offers: &'a [Cost], cost: &Cost) -> Option<&'a Cost> {
    offers
        .iter()
        .find(|o| o.source == cost.source && same_prices(o, cost))
        .or_else(|| offers.iter().find(|o| same_prices(o, cost)))
}

/// Copy an offer's prices and source onto a cost, keeping user-set flags.
fn apply_offer(cost: &mut Cost, offer: &Cost) {
    cost.input = offer.input;
    cost.output = offer.output;
    cost.cache_read = offer.cache_read;
    cost.cache_write = offer.cache_write;
    cost.currency = offer.currency;
    cost.source = offer.source.clone();
}

/// Switch the selected checked model to another offer and refresh its drafts.
fn switch_selected_offer(state: &mut SettingsState, source: &str) {
    let Some(id) = state.selected_model_id.clone() else {
        return;
    };
    // Copy the offer out before borrowing the model list mutably.
    let Some(offer) = offers_for(state, &id)
        .iter()
        .find(|o| o.source == source)
        .cloned()
    else {
        return;
    };
    let Some(provider) = state
        .working_models
        .providers
        .get_mut(&state.selected_provider_id)
    else {
        return;
    };
    let Some(model) = provider.models.iter_mut().find(|m| m.id == id) else {
        return;
    };
    apply_offer(&mut model.cost, &offer);
    if let Some(d) = state.model_edit.as_mut() {
        d.sync_cost(&model.cost);
    }
}

/// Build a model for an ID from the embedded DB, or a bare model named after it.
fn model_for_id(state: &SettingsState, id: String) -> Model {
    let Some(db) = state.model_db.get(&id) else {
        return Model {
            name: id.clone(),
            id,
            ..Default::default()
        };
    };
    let mut model = db.clone();
    model.id = id;
    model.cost = active_offer(state, db).to_owned();
    model
}

/// Outcome of [`add_checked_model`]: whether the model was added, and why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddModelOutcome {
    /// The model was pushed to the current provider's checked list.
    Added,
    /// A checked model with this ID already exists for the provider.
    Duplicate,
    /// The provider isn't in `working_models` (e.g. an unnamed new provider).
    NoProvider,
}

/// Check a model ID for the current provider, flushing a new provider first.
fn add_checked_model(state: &mut SettingsState, id: &str) -> AddModelOutcome {
    if provider_models(state).is_some_and(|ms| ms.iter().any(|m| m.id == id)) {
        return AddModelOutcome::Duplicate;
    }
    // Auto-flush a new provider so it exists in working_models.
    if state.is_new_provider {
        state.flush_current_provider();
    }
    let model = model_for_id(state, id.to_string());
    let Some(provider) = state
        .working_models
        .providers
        .get_mut(&state.selected_provider_id)
    else {
        return AddModelOutcome::NoProvider;
    };
    provider.models.push(model);
    AddModelOutcome::Added
}

/// Seed the parameter editor for a checked model ID, if present.
fn seed_model_edit(state: &mut SettingsState, id: &str) {
    state.model_edit = provider_models(state)
        .and_then(|ms| ms.iter().find(|m| m.id == id))
        .map(ModelEditDraft::from_model);
}

/// Commit the typed ID from the "Add Model" editor as a checked model.
fn add_manual_model(state: &mut SettingsState) {
    let id = state.new_model_id.trim().to_string();
    if id.is_empty() {
        return;
    }
    // Mirror the Add button's `can_commit` guard: a new provider must be
    // named first, or the flush below cannot create it.
    if !provider_named(state) {
        return;
    }
    match add_checked_model(state, &id) {
        AddModelOutcome::Added => {
            state.reset_model_add();
            state.selected_model_id = Some(id.clone());
            state.selected_offer_source = None;
            seed_model_edit(state, &id);
        }
        AddModelOutcome::Duplicate => {
            state.model_add_error = Some(state.language.tr("Model already exists").to_string());
        }
        // Unreachable behind the guard above; a defensive no-op.
        AddModelOutcome::NoProvider => {}
    }
}

// ── GPUI view helpers ───────────────────────────────────────────────

fn param_input(kind: ModelParamKind, label: &str, bindings: &Bindings) -> Option<Input> {
    super::settings_input(&FieldKey::ModelParam(kind), bindings, label)
}

fn error_alert(id: &'static str, message: &str) -> Alert {
    Alert::error(id, message.to_string())
}

// ── Provider section ────────────────────────────────────────────────

fn provider_section(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &mut GpuiApp,
) -> GroupBox {
    let lang = state.language;
    let mut provider_tabs = h_flex().w_full().flex_wrap().gap_2().items_center();
    for (idx, (id, p)) in state.working_models.providers.iter().enumerate() {
        provider_tabs = provider_tabs.child(
            Button::new(("settings-provider-btn", idx))
                .small()
                .selected(state.selected_provider_id == *id)
                .label(p.name.clone())
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::SelectProvider(id.clone())),
                )),
        );
    }

    let mut header_actions = h_flex().gap_2().items_center().child(
        Button::new("settings-provider-new")
            .small()
            .label(lang.tr("New"))
            .on_click(on_message(
                root,
                settings_event_message(ModelsEvent::NewProvider),
            )),
    );
    if state.is_new_provider {
        header_actions = header_actions.child(
            Button::new("settings-provider-cancel")
                .small()
                .label(lang.tr("Cancel"))
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::CancelNewProvider),
                )),
        );
    } else if !state.selected_provider_id.is_empty() {
        header_actions = header_actions.child(
            Button::new("settings-provider-delete")
                .small()
                .danger()
                .label(lang.tr("Delete"))
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::DeleteProvider(
                        state.selected_provider_id.clone(),
                    )),
                )),
        );
    }

    let is_editing = !state.selected_provider_id.is_empty() || state.is_new_provider;
    let mut body = v_flex()
        .w_full()
        .gap_3()
        .child(provider_tabs)
        .child(h_flex().w_full().justify_end().child(header_actions));

    if !is_editing {
        body = body.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(Label::new(
                    lang.tr("Select a provider to edit, or create a new one."),
                )),
        );
        return GroupBox::new()
            .id("settings-provider-section")
            .title(lang.tr("Model Providers"))
            .child(body);
    }

    let mut form = v_flex().w_full().gap_3();
    if let Some(input) = super::settings_input(&FieldKey::ProviderName, bindings, lang.tr("Name")) {
        form = form.child(
            Field::new()
                .label(lang.tr("Name").to_string())
                .child(input.w_full()),
        );
    }
    if let Some(input) =
        super::settings_input(&FieldKey::ProviderBaseUrl, bindings, lang.tr("Base URL"))
    {
        form = form.child(
            Field::new()
                .label(lang.tr("Base URL").to_string())
                .child(input.w_full()),
        );
    }

    let mut type_row = h_flex().w_full().gap_3().items_start();
    let mut api_cell = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(Label::new(lang.tr("API Type")));
    if let Some(select) = super::settings_select(&SelectKey::ProviderApiType, bindings) {
        api_cell = api_cell.child(select);
    }
    let mut auth_cell = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(Label::new(lang.tr("Auth Type")));
    if let Some(select) = super::settings_select(&SelectKey::ProviderAuth, bindings) {
        auth_cell = auth_cell.child(select);
    }
    type_row = type_row.child(api_cell).child(auth_cell);
    form = form.child(type_row);

    let more_label = if state.provider_advanced {
        lang.tr("Less")
    } else {
        lang.tr("More")
    };
    let mut api_key_input = h_flex().flex_1().min_w_0();
    if let Some(entity) = bindings.input(&FieldKey::ProviderApiKey) {
        api_key_input = api_key_input.child(Input::new(&entity).small().mask_toggle().w_full());
    }
    form = form.child(
        Field::new().label(lang.tr("API Key").to_string()).child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(api_key_input)
                .child(
                    Button::new("settings-provider-more")
                        .small()
                        .label(more_label)
                        .on_click(on_message(
                            root,
                            settings_event_message(ModelsEvent::ToggleProviderAdvanced),
                        )),
                ),
        ),
    );

    if state.provider_advanced {
        if let Some(ta) = super::settings_textarea(
            &FieldKey::ProviderExtraBody,
            bindings,
            lang.tr("Extra Body (JSON)"),
        ) {
            form = form.child(
                Field::new()
                    .label(lang.tr("Extra Body (JSON)").to_string())
                    .child(ta.w_full().h(px(90.0))),
            );
        }
        if let Some(ta) = super::settings_textarea(
            &FieldKey::ProviderHeaders,
            bindings,
            lang.tr("Headers (JSON)"),
        ) {
            form = form.child(
                Field::new()
                    .label(lang.tr("Headers (JSON)").to_string())
                    .child(ta.w_full().h(px(90.0))),
            );
        }
    }

    form = form.child(
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(Label::new(lang.tr("Strict Mode")))
                    .child(
                        Checkbox::new("settings-provider-strict")
                            .label(lang.tr("Strict Mode"))
                            .checked(state.provider_strict_mode)
                            .on_change(on_bool_message(root, |checked| {
                                settings_event_message(ModelsEvent::ToggleProviderStrictMode(
                                    checked,
                                ))
                            })),
                    ),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(Label::new(lang.tr(
                        "Strict tool parameter schemas; disable if a provider rejects tools.",
                    ))),
            ),
    );

    if let Some(message) = &state.provider_form_error {
        form = form.child(error_alert("provider-form-error", lang.tr(message)));
    }

    form = form
        .child(Separator::horizontal())
        .child(models_section(state, root, bindings, cx));

    GroupBox::new()
        .id("settings-provider-section")
        .title(lang.tr("Model Providers"))
        .child(body.child(form))
}

// ── Models section ──────────────────────────────────────────────────

fn manual_add_editor(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let lang = state.language;
    let can_commit = !state.new_model_id.trim().is_empty() && provider_named(state);
    let mut col = v_flex().w_full().gap_2();
    if let Some(input) = super::settings_input(&FieldKey::NewModelId, bindings, lang.tr("Model ID"))
    {
        col = col.child(input.w_full());
    }
    col = col.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                Button::new("settings-manual-model-add")
                    .small()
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
                    .label(lang.tr("Cancel"))
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::CancelAddModel),
                    )),
            ),
    );
    if let Some(err) = &state.model_add_error {
        col = col.child(error_alert("model-add-error", err));
    }
    col.into_any_element()
}

fn model_row(
    state: &SettingsState,
    id: &str,
    idx: usize,
    root: &WeakEntity<AppView>,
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

    h_flex()
        .w_full()
        .items_center()
        .gap_1()
        .px_1()
        .child(cb)
        .child(
            div().flex_1().min_w_0().child(
                Button::new(("model-detail-btn", idx))
                    .ghost()
                    .small()
                    .selected(is_selected)
                    .label(id.to_string())
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::SelectModelDetail(detail_id)),
                    )),
            ),
        )
        .into_any_element()
}

fn model_list_card(
    state: &SettingsState,
    display_ids: &[&str],
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let mut list_col = v_flex().w_full().gap_1();
    if display_ids.is_empty() {
        list_col = list_col.child(
            div()
                .p_2()
                .text_color(cx.theme().muted_foreground)
                .child(Label::new(lang.tr("No models match the search filter."))),
        );
    } else {
        for (idx, &id) in display_ids.iter().enumerate() {
            list_col = list_col.child(model_row(state, id, idx, root));
        }
    }

    let footer: AnyElement = if state.adding_model {
        manual_add_editor(state, root, bindings)
    } else {
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                Button::new("settings-start-add-model")
                    .small()
                    .label(lang.tr("+ Add Model"))
                    .disabled(!provider_named(state))
                    .on_click(on_message(
                        root,
                        settings_event_message(ModelsEvent::StartAddModel),
                    )),
            )
            .into_any_element()
    };

    let list_scroll = div()
        .id("models-list-scroll")
        .w_full()
        .max_h(px(260.0))
        .overflow_y_scroll()
        .child(list_col);
    let mut card = v_flex()
        .w_full()
        .gap_2()
        .child(list_scroll)
        .child(Separator::horizontal())
        .child(footer);
    if let Some(err) = &state.models_fetch_error {
        card = card.child(error_alert("models-fetch-error", err));
    }
    card.into_any_element()
}

fn models_section(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;
    let all_ids = display_model_ids(state);

    let header = h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .child(Label::new(lang.tr("Models")).font_weight(gpui_kit::FontWeight::BOLD));
    let mut search_row = h_flex().w_full().gap_2().items_center().child(
        Button::new("settings-refresh-models")
            .small()
            .label(lang.tr("Refresh List"))
            .loading(state.fetching_models)
            .disabled(!can_fetch_models(state))
            .on_click(on_message(
                root,
                settings_event_message(ModelsEvent::RefreshModels),
            )),
    );
    if let Some(input) =
        super::settings_input(&FieldKey::ModelSearch, bindings, lang.tr("Search models…"))
    {
        search_row = search_row.child(div().flex_1().min_w_0().child(input.w_full()));
    }

    let body: AnyElement = if state.fetching_models {
        div()
            .text_color(cx.theme().muted_foreground)
            .child(Label::new(lang.tr("Loading models…")))
            .into_any_element()
    } else if all_ids.is_empty() {
        if state.adding_model {
            manual_add_editor(state, root, bindings)
        } else {
            let mut col = v_flex().w_full().gap_2().child(
                h_flex()
                    .gap_2()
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
                            .label(lang.tr("Add Model"))
                            .disabled(!provider_named(state))
                            .on_click(on_message(
                                root,
                                settings_event_message(ModelsEvent::StartAddModel),
                            )),
                    ),
            );
            if let Some(err) = &state.models_fetch_error {
                col = col.child(error_alert("models-fetch-error", err));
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
            .gap_3()
            .items_start()
            .child(div().w(px(280.0)).flex_shrink_0().child(model_list_card(
                state,
                &display_ids,
                root,
                bindings,
                cx,
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(model_details_view(state, root, bindings)),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap_2()
        .child(header)
        .child(search_row)
        .child(body)
        .into_any_element()
}

// ── Model detail panel ──────────────────────────────────────────────

fn detail_placeholder(message: &str) -> AnyElement {
    GroupBox::new()
        .id("settings-model-detail-placeholder")
        .child(
            div()
                .w_full()
                .min_h(px(130.0))
                .flex()
                .items_center()
                .justify_center()
                .p_3()
                .child(Label::new(message.to_string())),
        )
        .into_any_element()
}

#[track_caller]
fn detail_row(label: &'static str, value: String) -> AnyElement {
    let row_id = gpui_kit::ElementId::CodeLocation(*std::panic::Location::caller());
    h_flex()
        .id(row_id.clone())
        .w_full()
        .gap_2()
        .items_center()
        .child(
            div()
                .w(px(110.0))
                .flex_shrink_0()
                .child(Label::new(label).id((row_id.clone(), "label"))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Label::new(value).id((row_id, "value"))),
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
) -> gpui_kit::Div {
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

    let mut col = v_flex()
        .w_full()
        .gap_1()
        .child(detail_row(
            lang.tr("Name"),
            if name.is_empty() {
                "—".to_string()
            } else {
                name.to_string()
            },
        ))
        .child(detail_row(
            lang.tr("Thinking"),
            if thinking {
                lang.tr("yes").to_string()
            } else {
                lang.tr("no").to_string()
            },
        ));
    if !levels.is_empty() {
        col = col.child(detail_row(lang.tr("Think Levels"), levels.join(", ")));
    }
    if !input.is_empty() {
        col = col.child(detail_row(lang.tr("Input Modes"), input.join(", ")));
    }
    col = col
        .child(detail_row(lang.tr("Context"), ctx))
        .child(detail_row(lang.tr("Max Output Tokens"), max_tok))
        .child(detail_row(
            lang.tr("Cost (in)"),
            format!("{sym}{:.4}/M", cost.input),
        ))
        .child(detail_row(
            lang.tr("Cost (out)"),
            format!("{sym}{:.4}/M", cost.output),
        ));
    if cost.cache_read > 0.0 || cost.cache_write > 0.0 {
        col = col
            .child(detail_row(
                lang.tr("Cache read"),
                format!("{sym}{:.4}/M", cost.cache_read),
            ))
            .child(detail_row(
                lang.tr("Cache write"),
                format!("{sym}{:.4}/M", cost.cache_write),
            ));
    }
    col
}

fn model_details_view(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let lang = state.language;
    let Some(selected_id) = &state.selected_model_id else {
        return detail_placeholder(lang.tr("Click a model ID to see details."));
    };
    if let Some(model) =
        provider_models(state).and_then(|ms| ms.iter().find(|m| &m.id == selected_id))
    {
        let offers = offers_for(state, &model.id);
        return match state.model_edit.as_ref() {
            Some(_) => model_edit_panel(model, offers, root, bindings, lang),
            None => GroupBox::new()
                .id("settings-model-detail-card")
                .child(model_detail_panel(
                    &model.cost,
                    &model.input,
                    model.context_window,
                    model.max_tokens,
                    &model.name,
                    model.thinking,
                    &model.thinking_levels,
                    lang,
                ))
                .into_any_element(),
        };
    }
    let Some(details) = state.model_db.get(selected_id) else {
        return detail_placeholder(
            lang.tr("Check the box to add this model,\nthen save to see parameters."),
        );
    };

    let active_cost = active_offer(state, details);
    let detail = GroupBox::new()
        .id("settings-model-detail-card")
        .child(model_detail_panel(
            active_cost,
            &details.input,
            details.context_window,
            details.max_tokens,
            &details.name,
            details.thinking,
            &[],
            lang,
        ));
    if details.offers.len() <= 1 {
        return detail.into_any_element();
    }
    let mut offer_cell = v_flex()
        .w_full()
        .gap_1()
        .child(Label::new(lang.tr("Offer")));
    if let Some(select) = super::settings_select(&SelectKey::ModelOffer, bindings) {
        offer_cell = offer_cell.child(select);
    }
    v_flex()
        .w_full()
        .gap_2()
        .child(offer_cell)
        .child(detail)
        .into_any_element()
}

fn model_edit_panel(
    model: &Model,
    offers: &[Cost],
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    lang: crabot::i18n::Lang,
) -> AnyElement {
    let mut col = v_flex().w_full().gap_2();

    if let Some(input) = param_input(ModelParamKind::Name, lang.tr("Name"), bindings) {
        col = col.child(
            Field::new()
                .label(lang.tr("Name").to_string())
                .child(input.w_full()),
        );
    }

    if let Some(levels) = param_input(
        ModelParamKind::ThinkingLevels,
        lang.tr("Think Levels"),
        bindings,
    ) {
        col = col.child(
            Field::new().label(lang.tr("Thinking").to_string()).child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(
                        Checkbox::new("model-param-thinking")
                            .label(lang.tr("Thinking"))
                            .checked(model.thinking)
                            .on_change(on_bool_message(root, |v| {
                                settings_event_message(ModelsEvent::EditModelParam(
                                    ModelParam::Thinking(v),
                                ))
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(levels.w_full())),
            ),
        );
    }

    if let Some(input) = param_input(ModelParamKind::Input, lang.tr("Input Modes"), bindings) {
        col = col.child(
            Field::new()
                .label(lang.tr("Input Modes").to_string())
                .child(input.w_full()),
        );
    }

    let ctx_input = param_input(ModelParamKind::ContextWindow, lang.tr("Context"), bindings);
    let max_input = param_input(
        ModelParamKind::MaxTokens,
        lang.tr("Max Output Tokens"),
        bindings,
    );
    col = col.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(input_field(lang.tr("Context"), "", ctx_input))
            .child(input_field(lang.tr("Max Output Tokens"), "", max_input)),
    );

    if offers.len() > 1 {
        let mut offer_cell = v_flex()
            .w_full()
            .gap_1()
            .child(Label::new(lang.tr("Offer")));
        if let Some(select) = super::settings_select(&SelectKey::ModelOffer, bindings) {
            offer_cell = offer_cell.child(select.placeholder(lang.tr("Custom")));
        }
        col = col.child(offer_cell);
    }

    let cost_in = param_input(ModelParamKind::CostInput, lang.tr("Input"), bindings);
    let cost_out = param_input(ModelParamKind::CostOutput, lang.tr("Output"), bindings);
    col = col.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(input_field(lang.tr("Cost Input"), "", cost_in))
            .child(input_field(lang.tr("Cost Output"), "", cost_out)),
    );

    let cache_r = param_input(
        ModelParamKind::CostCacheRead,
        lang.tr("Cache read"),
        bindings,
    );
    let cache_w = param_input(
        ModelParamKind::CostCacheWrite,
        lang.tr("Cache write"),
        bindings,
    );
    col = col.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(input_field(lang.tr("Cache read"), "", cache_r))
            .child(input_field(lang.tr("Cache write"), "", cache_w)),
    );

    let mut currency_row = h_flex().w_full().gap_3().items_center();
    if let Some(select) = super::settings_select(&SelectKey::ModelCurrency, bindings) {
        currency_row = currency_row.child(div().w(px(110.0)).child(select));
    }
    currency_row = currency_row.child(
        Checkbox::new("model-param-peak")
            .label(lang.tr("Peak ×2"))
            .checked(model.cost.double_on_peak_hour)
            .on_change(on_bool_message(root, |v| {
                settings_event_message(ModelsEvent::EditModelParam(ModelParam::DoubleOnPeakHour(v)))
            })),
    );
    col = col.child(
        Field::new()
            .label(lang.tr("Currency").to_string())
            .child(currency_row),
    );

    GroupBox::new()
        .id("settings-model-edit-card")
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
    cx: &mut GpuiApp,
) -> GroupBox {
    let lang = state.language;
    let mut chips = h_flex().w_full().gap_2().items_center().flex_wrap();
    for (i, name) in state.working_models.models.keys().enumerate() {
        let chip_name = name.clone();
        let target_name = name.clone();
        let drop_root = root.clone();
        let drag_root = root.clone();
        let drag_name = name.clone();

        let chip_row = h_flex()
            .items_center()
            .gap_1()
            .child(Tag::new().child(name.clone()))
            .child(
                Button::new(("label-delete", i))
                    .ghost()
                    .xsmall()
                    .label("✕")
                    .accessibility_label(format!("Delete {chip_name}"))
                    .on_click(on_message(
                        &drag_root,
                        settings_event_message(ModelsEvent::DeleteLabel(drag_name)),
                    )),
            );

        chips = chips.child(
            div()
                .id(("label-chip", i))
                .p_1()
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
                .child(chip_row),
        );
    }

    if chips_children_empty(state) {
        chips = chips.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(Label::new(lang.tr("No labels yet. Click + to add one."))),
        );
    }

    if state.adding_label {
        if let Some(input) =
            super::settings_input(&FieldKey::NewLabel, bindings, lang.tr("Label name"))
        {
            let label_root = root.clone();
            chips = chips.child(
                div()
                    .id("settings-new-label-wrap")
                    .w(px(160.0))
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
                    .child(input.w_full()),
            );
        }
    } else {
        chips = chips.child(
            Button::new("settings-add-label-btn")
                .small()
                .label("+")
                .accessibility_label(lang.tr("Add Label"))
                .on_click(on_message(
                    root,
                    settings_event_message(ModelsEvent::StartAddLabel),
                )),
        );
    }

    GroupBox::new()
        .id("settings-model-labels-card")
        .title(lang.tr("Model Labels"))
        .child(
            v_flex().w_full().gap_2().child(chips).child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(Label::new(
                        lang.tr("Drag labels to reorder · Click + to add a new label"),
                    )),
            ),
        )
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
        .gap_3()
        .child(provider_section(state, root, bindings, cx))
        .child(label_section(state, root, bindings, cx))
        .child(super::save_action_row(
            state,
            SettingsTab::AiModels,
            SettingsEvent::Models(ModelsEvent::SaveModels),
            root,
        ))
        .into_any_element()
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle an AI Models tab event, mutating `state.working_models`.
pub(super) fn update(state: &mut SettingsState, event: ModelsEvent) {
    match event {
        ModelsEvent::SaveModels => {
            state.adding_label = false;
            state.flush_current_provider();
            // Also confirm any pending label input.
            state.commit_new_label();
            // An invalid JSON field left the stored value untouched; don't claim a clean save.
            state.save_feedback = state
                .provider_form_error
                .is_none()
                .then_some(SettingsTab::AiModels);
        }
        // ── Provider actions ──────────────────────────────────
        ModelsEvent::SelectProvider(id) => {
            state.flush_current_provider();
            state.selected_provider_id = id.clone();
            if let Some(p) = state.working_models.providers.get(&id).cloned() {
                state.load_provider(&p);
            }
        }
        ModelsEvent::EditProviderName(v) => state.provider_name = v,
        ModelsEvent::EditProviderBaseUrl(v) => {
            // URL changed: cached list and any in-flight fetch are stale.
            state.invalidate_models_fetch();
            state.clear_cached_models();
            state.provider_base_url = v;
        }
        ModelsEvent::EditProviderApiType(v) => state.provider_api_type = v,
        ModelsEvent::EditProviderAuth(v) => state.provider_auth = v,
        ModelsEvent::EditProviderApiKey(v) => state.provider_api_key = v,
        ModelsEvent::ToggleProviderAdvanced => {
            state.provider_advanced = !state.provider_advanced;
        }
        ModelsEvent::EditProviderExtraBody(v) => {
            state.provider_extra_body = v;
            state.provider_form_error = None;
        }
        ModelsEvent::EditProviderHeaders(v) => {
            state.provider_headers = v;
            state.provider_form_error = None;
        }
        ModelsEvent::ToggleProviderStrictMode(v) => state.provider_strict_mode = v,
        ModelsEvent::RefreshModels => {
            state.bump_models_fetch_generation();
            state.clear_cached_models();
            state.fetching_models = true;
        }
        ModelsEvent::StartAddModel => {
            state.reset_model_add();
            state.adding_model = true;
        }
        ModelsEvent::EditNewModelId(v) => {
            state.new_model_id = v;
            // Clear the error while the user retypes.
            state.model_add_error = None;
        }
        ModelsEvent::AddModel => add_manual_model(state),
        ModelsEvent::CancelAddModel => state.reset_model_add(),
        ModelsEvent::EditModelSearch(v) => {
            state.model_search = v;
            // Clearing the box drops the applied filter immediately so the
            // list can't be left stranded in a filtered state.
            if state.model_search.trim().is_empty() {
                state.model_filter.clear();
            }
        }
        ModelsEvent::ApplyModelFilter => {
            state.model_filter = state.model_search.trim().to_lowercase();
        }
        ModelsEvent::ModelsFetched(provider_id, generation, result) => {
            // Stale: superseded by a newer refresh, URL edit, or provider switch.
            if generation != state.models_fetch_generation {
                return;
            }
            state.fetching_models = false;
            match result {
                Ok(ids) => {
                    if !provider_id.is_empty()
                        && state.working_models.providers.contains_key(&provider_id)
                    {
                        state
                            .cached_model_ids
                            .insert(provider_id.clone(), ids.clone());
                    }
                    // Only update display if we're still on this provider.
                    if provider_id == state.selected_provider_id {
                        state.available_model_ids = ids;
                        state.reset_model_add();
                    }
                }
                Err(e) => {
                    if provider_id == state.selected_provider_id {
                        state.models_fetch_error = Some(e);
                    }
                }
            }
        }
        ModelsEvent::ToggleModel(id, checked) => {
            if checked {
                // add_checked_model auto-flushes a new provider.
                if add_checked_model(state, &id) == AddModelOutcome::Added
                    && state.selected_model_id.as_deref() == Some(id.as_str())
                {
                    seed_model_edit(state, &id);
                }
            } else {
                // Auto-flush new provider so it exists in working_models.
                if state.is_new_provider {
                    state.flush_current_provider();
                }
                if let Some(provider) = state
                    .working_models
                    .providers
                    .get_mut(&state.selected_provider_id)
                {
                    provider.models.retain(|m| m.id != id);
                    if state.selected_model_id.as_deref() == Some(&id) {
                        state.selected_model_id = None;
                        state.model_edit = None;
                    }
                }
                // Keep the unchecked row visible.
                state.remember_unchecked_model(&id);
            }
        }
        ModelsEvent::SelectModelDetail(id) => {
            if state.selected_model_id.as_deref() == Some(&id) {
                state.selected_model_id = None;
                state.selected_offer_source = None;
                state.model_edit = None;
            } else {
                state.selected_model_id = Some(id.clone());
                state.selected_offer_source = None;
                seed_model_edit(state, &id);
            }
        }
        ModelsEvent::EditModelParam(param) => apply_model_param(state, param),
        ModelsEvent::SelectOfferSource(source) => {
            // A checked model adopts the offer's prices right away.
            switch_selected_offer(state, &source);
            state.selected_offer_source = Some(source);
        }
        ModelsEvent::NewProvider => {
            state.flush_current_provider();
            state.reset_provider_fields();
            state.selected_model_id = None;
            state.model_edit = None;
            state.selected_offer_source = None;
            state.available_model_ids.clear();
            state.selected_provider_id.clear();
            state.models_fetch_error = None;
            // In-flight fetch belongs to the previous provider form.
            state.invalidate_models_fetch();
        }
        ModelsEvent::CancelNewProvider => {
            state.is_new_provider = false;
            state.select_first_provider();
        }
        ModelsEvent::DeleteProvider(id) => {
            state.working_models.providers.shift_remove(&id);
            state.forget_provider(&id);
            // Remove any labels referencing this provider
            state
                .working_models
                .models
                .retain(|_, cfg| cfg.provider_id != id);
            if state.selected_provider_id == id {
                state.selected_provider_id.clear();
                state.select_first_provider();
            }
        }
        // ── Label actions ─────────────────────────────────────
        ModelsEvent::DeleteLabel(name) => {
            state.working_models.models.shift_remove(&name);
        }
        ModelsEvent::StartAddLabel => {
            state.adding_label = true;
            state.new_label_name.clear();
        }
        ModelsEvent::NewLabelName(v) => state.new_label_name = v,
        ModelsEvent::AddLabel => {
            state.adding_label = false;
            state.commit_new_label();
        }
        ModelsEvent::MoveLabelByName(from_name, to_name) => {
            if from_name != to_name
                && let (Some(from), Some(to)) = (
                    state.working_models.models.get_index_of(&from_name),
                    state.working_models.models.get_index_of(&to_name),
                )
            {
                state.working_models.models.move_index(from, to);
            }
        }
        ModelsEvent::LabelInputFocus(focused) => {
            if !focused && state.adding_label {
                state.update(SettingsEvent::Models(ModelsEvent::AddLabel));
            }
        }
    }
}
