use std::sync::LazyLock;

use super::{
    NEW_LABEL_INPUT_ID, NEW_MODEL_ID_INPUT_ID, NEW_PROVIDER_NAME_INPUT_ID, SettingsEvent,
    SettingsState, SettingsTab, card_rule, delete_button_style, field_row, form_card_style, hint,
    label_col, section_header, section_title, sub_card_style,
};
use crate::views::styles::{primary_button, secondary_button, styled_pick_list};
use crate::views::theme::{
    color_accent, color_border, color_card, color_danger_text, color_muted, color_selection,
    color_surface, color_text_strong,
};
use crate::widgets::scoped_scrollable::scrollable;
use crabot::i18n::Lang;
use crabot::model::{Cost, Model, currency_symbol};
use crabot::model_database::ModelDatabase;
use genai::adapter::AdapterKind;
use iced::{
    Alignment, Border, Color, Element, Length, Widget as _, mouse,
    widget::{
        PickList, Row, button, checkbox, column, container, mouse_area, row,
        scrollable::{Direction, Scrollbar},
        text,
        text::Wrapping,
        text_input, toggler,
    },
};

// Adapters that need a special auth flow (GCP/AWS/OAuth) and cannot run on a
// base URL + bearer key.
const API_TYPES_EXCLUDED: &[&str] = &["vertex", "github_copilot", "bedrock_sigv4"];

/// Provider-form API-type choices, derived from genai's registry so new
/// adapters show up without a second list to maintain.
static API_TYPES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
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
    /// Begin dragging the label capsule at the given index.
    LabelDragStart(usize),
    /// Cursor entered the capsule at the given index mid-drag.
    LabelDragEnter(usize),
    /// End the capsule drag, saving if the order changed.
    LabelDragEnd,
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

/// Compact action button with a single-line label.
fn action_button(
    label: &'static str,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    on_press: Option<SettingsEvent>,
) -> Element<'static, SettingsEvent> {
    button(text(label).size(12).wrapping(Wrapping::None))
        .padding([3, 10])
        .style(style)
        .on_press_maybe(on_press)
        .boxed()
}

/// Stack an optional error message under a body element.
fn with_error<'a>(
    body: Element<'a, SettingsEvent>,
    error: Option<&'a str>,
) -> Element<'a, SettingsEvent> {
    let mut items = vec![body];
    if let Some(err) = error {
        items.push(text(err).size(11).color(color_danger_text()).boxed());
    }
    column(items).spacing(4).width(Length::Fill).boxed()
}

/// Height of the empty detail hint card, roughly matching a short model list.
const MODEL_PLACEHOLDER_HEIGHT: f32 = 130.0;

/// Maximum height of the model list before it scrolls; short lists hug their rows.
const MODEL_LIST_MAX_HEIGHT: f32 = 220.0;

/// List and detail panes share the row in a 2:3 ratio.
const MODEL_LIST_WIDTH: Length = Length::FillPortion(2);
const MODEL_DETAIL_WIDTH: Length = Length::FillPortion(3);

/// Rows visible in the model list; longer lists show the search box.
const MODEL_LIST_SCROLL_ROWS: usize = 9;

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
fn offers_for<'a>(state: &'a SettingsState, id: &str) -> &'a [Cost] {
    state.model_db.get(id).map_or(&[], |m| m.offers.as_slice())
}

/// Pick list of a model's pricing offers, wired to [`ModelsEvent::SelectOfferSource`].
fn offer_picker(
    offers: &[Cost],
    selected: Option<String>,
) -> PickList<'static, String, Vec<String>, String, SettingsEvent> {
    let sources: Vec<String> = offers.iter().map(|o| o.source.clone()).collect();
    styled_pick_list(sources, selected, |src| {
        SettingsEvent::Models(ModelsEvent::SelectOfferSource(src))
    })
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
fn current_offer<'a>(offers: &'a [Cost], cost: &Cost) -> Option<&'a Cost> {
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

// ── Provider entry for pick list ──────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
struct ProviderPickEntry {
    id: String,
    name: String,
}

impl std::fmt::Display for ProviderPickEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

// ── Provider section ────────────────────────────────────────────────

pub(super) fn provider_tab_view<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let entries: Vec<ProviderPickEntry> = state
        .working_models
        .providers
        .iter()
        .map(|(id, p)| ProviderPickEntry {
            id: id.clone(),
            name: p.name.clone(),
        })
        .collect();

    let selected = entries
        .iter()
        .find(|e| e.id == state.selected_provider_id)
        .cloned();

    let picker = styled_pick_list(entries, selected, |e: ProviderPickEntry| {
        SettingsEvent::Models(ModelsEvent::SelectProvider(e.id))
    })
    .width(Length::Fill);

    let is_editing = !state.selected_provider_id.is_empty() || state.is_new_provider;

    let form: Element<_> = if is_editing {
        let selected_api_type = API_TYPES
            .iter()
            .find(|&&t| t == state.provider_api_type)
            .copied();

        const AUTH_TYPES: &[&str] = &["apiKey", "none"];
        let selected_auth = AUTH_TYPES
            .iter()
            .find(|&&t| t == state.provider_auth)
            .copied();

        let mut form_body = column![
            field_row(
                lang.tr("Name"),
                &state.provider_name,
                lang.tr("Provider name"),
                false,
                Some(NEW_PROVIDER_NAME_INPUT_ID),
                None,
                move |v| SettingsEvent::Models(ModelsEvent::EditProviderName(v)),
            ),
            field_row(
                lang.tr("Base URL"),
                &state.provider_base_url,
                lang.tr("Base URL of the provider"),
                false,
                None,
                None,
                move |v| SettingsEvent::Models(ModelsEvent::EditProviderBaseUrl(v)),
            ),
            {
                row![
                    label_col(lang.tr("API Type")),
                    styled_pick_list(API_TYPES.as_slice(), selected_api_type, |v| {
                        SettingsEvent::Models(ModelsEvent::EditProviderApiType(v.to_string()))
                    })
                    .width(Length::Fill),
                    container(text(lang.tr("Auth Type")).size(14)).padding(iced::padding::left(12)),
                    styled_pick_list(AUTH_TYPES, selected_auth, |v| {
                        SettingsEvent::Models(ModelsEvent::EditProviderAuth(v.to_string()))
                    })
                    .width(Length::Fill),
                ]
                .spacing(12)
                .align_y(Alignment::Center)
            },
            api_key_row(state),
        ]
        .spacing(12);

        // Extra Body and Headers stay hidden until "More" is clicked.
        if state.provider_advanced {
            form_body = form_body
                .push(field_row(
                    lang.tr("Extra Body (JSON)"),
                    &state.provider_extra_body,
                    lang.tr("Extra request body merged into every request"),
                    false,
                    None,
                    None,
                    move |v| SettingsEvent::Models(ModelsEvent::EditProviderExtraBody(v)),
                ))
                .push(field_row(
                    lang.tr("Headers (JSON)"),
                    &state.provider_headers,
                    lang.tr("Extra HTTP headers, e.g. {\"X-Foo\":\"bar\"}"),
                    false,
                    None,
                    None,
                    move |v| SettingsEvent::Models(ModelsEvent::EditProviderHeaders(v)),
                ));
        }

        form_body = form_body.push(strict_mode_row(state));

        // Invalid JSON keeps the stored value; say so instead of showing "Saved".
        let form_body = match &state.provider_form_error {
            Some(message) => form_body.push(form_error_row(message, lang)),
            None => form_body,
        };
        let form_body = form_body.push(card_rule()).push(models_section_view(state));

        container(form_body)
            .padding(16)
            .style(form_card_style)
            .width(Length::Fill)
            .boxed()
    } else {
        column![
            text(lang.tr("Select a provider to edit, or create a new one."))
                .size(13)
                .color(color_muted()),
            iced::widget::Space::new().height(Length::Fill),
            button(text(lang.tr("New")))
                .style(crate::views::styles::primary_button)
                .on_press(SettingsEvent::Models(ModelsEvent::NewProvider)),
        ]
        .spacing(12)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .boxed()
    };

    let action_button: Element<'_, SettingsEvent> = if state.is_new_provider {
        button(text(lang.tr("Cancel")))
            .style(crate::views::styles::secondary_button)
            .on_press(SettingsEvent::Models(ModelsEvent::CancelNewProvider))
            .boxed()
    } else if !state.selected_provider_id.is_empty() {
        button(text(lang.tr("Delete")))
            .style(|theme: &iced::Theme, status| {
                let mut s = crate::views::styles::secondary_button(theme, status);
                s.text_color = color_danger_text();
                s
            })
            .on_press(SettingsEvent::Models(ModelsEvent::DeleteProvider(
                state.selected_provider_id.clone(),
            )))
            .boxed()
    } else {
        iced::widget::Space::new().width(0).boxed()
    };

    column![
        row![
            section_header(lang.tr("Model Providers")),
            picker,
            row![
                button(text(lang.tr("New")))
                    .style(crate::views::styles::primary_button)
                    .on_press(SettingsEvent::Models(ModelsEvent::NewProvider)),
                action_button,
            ]
            .spacing(8),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        form,
    ]
    .spacing(12)
    .boxed()
}

// ── Label section ──────────────────────────────────────────────────

/// Inline validation message for the provider form's JSON fields.
fn form_error_row<'a>(message: &'a str, lang: Lang) -> Element<'a, SettingsEvent> {
    text(lang.tr(message))
        .size(12)
        .color(color_danger_text())
        .boxed()
}

/// Labels are shown as draggable capsules on a single (scrollable) row.
/// The trailing "+" capsule opens a blank input capsule; the new label is
/// confirmed with Enter or when the input loses focus.
pub(super) fn label_tab_view<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let header = section_header(lang.tr("Model Labels"));

    let dragging = state.dragging_label();

    let mut chips: Vec<Element<'a, SettingsEvent>> = state
        .working_models
        .models
        .keys()
        .enumerate()
        .map(|(i, name)| {
            let chip = container(
                row![
                    text(name).size(13),
                    button(text("✕").size(10))
                        .padding(0)
                        .style(delete_button_style)
                        .on_press(SettingsEvent::Models(ModelsEvent::DeleteLabel(
                            name.clone(),
                        ))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([5, 12])
            .style(chip_style(dragging == Some(i)));

            mouse_area(chip)
                .on_press(SettingsEvent::Models(ModelsEvent::LabelDragStart(i)))
                .on_enter(SettingsEvent::Models(ModelsEvent::LabelDragEnter(i)))
                .interaction(if dragging.is_some() {
                    mouse::Interaction::Grabbing
                } else {
                    mouse::Interaction::Grab
                })
                .boxed()
        })
        .collect();

    if chips.is_empty() && !state.is_adding_label() {
        chips.push(
            text(lang.tr("No labels yet. Click + to add one."))
                .size(13)
                .color(color_muted())
                .boxed(),
        );
    }

    if state.is_adding_label() {
        chips.push(
            text_input(lang.tr("Label name"), &state.new_label_name)
                .id(NEW_LABEL_INPUT_ID)
                .on_input(move |v| SettingsEvent::Models(ModelsEvent::NewLabelName(v)))
                .on_submit(SettingsEvent::Models(ModelsEvent::AddLabel))
                .size(13)
                .padding([5, 12])
                .width(140)
                .style(chip_input_style)
                .boxed(),
        );
    } else {
        chips.push(
            mouse_area(
                container(text("+").size(13).color(color_accent()))
                    .padding([5, 12])
                    .style(add_chip_style),
            )
            .on_press(SettingsEvent::Models(ModelsEvent::StartAddLabel))
            .boxed(),
        );
    }

    let labels_section = scrollable(row(chips).spacing(8).align_y(Alignment::Center))
        .direction(Direction::Horizontal(Scrollbar::default()))
        .width(Length::Fill);

    let hint = text(lang.tr("Drag labels to reorder · Click + to add a new label"))
        .size(12)
        .color(color_muted());
    column![
        header,
        container(column![labels_section, hint].spacing(6))
            .padding([10, 12])
            .style(form_card_style)
            .width(Length::Fill)
    ]
    .spacing(8)
    .boxed()
}

// ── Capsule styles ────────────────────────────────────────────────

/// Filled capsule for an existing label; the border highlights while dragged.
fn chip_style(dragged: bool) -> impl Fn(&iced::Theme) -> container::Style {
    move |_: &iced::Theme| container::Style {
        background: Some(color_surface().into()),
        border: Border::default().rounded(999).width(1).color(if dragged {
            color_accent()
        } else {
            color_border()
        }),
        ..container::Style::default()
    }
}

/// Outlined "+" capsule that starts a new label.
fn add_chip_style(_: &iced::Theme) -> container::Style {
    container::Style {
        background: Some(color_card().into()),
        border: Border::default()
            .rounded(999)
            .width(1)
            .color(color_accent()),
        ..container::Style::default()
    }
}

/// Capsule-shaped style for the new-label text input.
fn chip_input_style(_theme: &iced::Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: color_card().into(),
        border: Border::default()
            .rounded(999)
            .width(1)
            .color(color_accent()),
        placeholder: color_muted(),
        value: color_text_strong(),
        selection: color_selection(),
    }
}

// ── Form helpers ──────────────────────────────────────────────────

/// API Key input row with a trailing "More"/"Less" button that expands or
/// collapses the advanced provider fields (extra body, headers).
fn api_key_row<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let input = text_input(
        lang.tr("API Key or its enviroment variable name"),
        &state.provider_api_key,
    )
    .width(Length::Fill)
    .padding(4)
    .size(13)
    .on_input(|v| SettingsEvent::Models(ModelsEvent::EditProviderApiKey(v)));

    let toggle_label = if state.provider_advanced {
        lang.tr("Less")
    } else {
        lang.tr("More")
    };
    let more = action_button(
        toggle_label,
        secondary_button,
        Some(SettingsEvent::Models(ModelsEvent::ToggleProviderAdvanced)),
    );

    row![label_col(lang.tr("API Key")), input, more]
        .spacing(10)
        .align_y(Alignment::Center)
        .boxed()
}

/// Strict-mode switch with an inline hint instead of a bare checkbox row.
fn strict_mode_row<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    row![
        label_col(lang.tr("Strict Mode")),
        toggler(state.provider_strict_mode)
            .size(16)
            .on_toggle(|v| SettingsEvent::Models(ModelsEvent::ToggleProviderStrictMode(v)))
            .style(crate::views::primary_toggler),
        hint(lang.tr("Strict tool parameter schemas; disable if a provider rejects tools.")),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .boxed()
}

/// Inline editor that adds a model by typing its ID; Enter or Add commits.
fn manual_add_editor<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    // Committing needs an ID; a new provider also needs a name first.
    let can_commit = !state.new_model_id.trim().is_empty() && provider_named(state);

    let input = text_input(lang.tr("Model ID"), &state.new_model_id)
        .id(NEW_MODEL_ID_INPUT_ID)
        .font(iced::Font::MONOSPACE)
        .size(12)
        .padding([2, 6])
        .width(Length::Fill)
        .on_input(|v| SettingsEvent::Models(ModelsEvent::EditNewModelId(v)))
        .on_submit_maybe(can_commit.then_some(SettingsEvent::Models(ModelsEvent::AddModel)));

    let actions = row![
        action_button(
            lang.tr("Add Model"),
            primary_button,
            can_commit.then_some(SettingsEvent::Models(ModelsEvent::AddModel)),
        ),
        action_button(
            lang.tr("Cancel"),
            secondary_button,
            Some(SettingsEvent::Models(ModelsEvent::CancelAddModel)),
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    with_error(
        column![input, actions]
            .spacing(4)
            .width(Length::Fill)
            .boxed(),
        state.model_add_error.as_deref(),
    )
}

/// One checkbox + model ID row in the model list.
fn model_row(state: &SettingsState, id: &str) -> Element<'static, SettingsEvent> {
    let checked = provider_models(state).is_some_and(|ms| ms.iter().any(|m| m.id == id));
    let is_selected = state.selected_model_id.as_deref() == Some(id);
    let id = id.to_string();

    let mut cb = checkbox(checked).style(crate::views::primary_checkbox);
    if provider_named(state) {
        let toggle_id = id.clone();
        cb = cb.on_toggle(move |v| {
            SettingsEvent::Models(ModelsEvent::ToggleModel(toggle_id.clone(), v))
        });
    }

    let id_cell = mouse_area(
        container(text(id.clone()).size(12).wrapping(Wrapping::None))
            .padding([3, 6])
            .width(Length::Fill)
            .clip(true)
            .style(move |_: &iced::Theme| {
                let accent = color_accent();
                container::Style {
                    background: is_selected.then(|| accent.scale_alpha(0.12).into()),
                    border: Border::default().rounded(4).width(1).color(if is_selected {
                        accent.scale_alpha(0.3)
                    } else {
                        Color::TRANSPARENT
                    }),
                    ..container::Style::default()
                }
            }),
    )
    .on_press(SettingsEvent::Models(ModelsEvent::SelectModelDetail(id)));

    container(
        row![cb, id_cell]
            .spacing(6)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .padding([2, 4])
    .width(Length::Fill)
    .boxed()
}

/// Left-hand card: optional search, scrollable rows, and the add/refresh footer.
fn model_list_card<'a>(
    state: &'a SettingsState,
    total_count: usize,
    display_ids: &[&str],
) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let mut items: Vec<Element<'a, SettingsEvent>> = Vec::new();

    // Keep search visible so an empty filter result can be cleared.
    if !state.model_filter.is_empty() || total_count > MODEL_LIST_SCROLL_ROWS {
        let search = text_input(lang.tr("Search models…"), &state.model_search)
            .on_input(|v| SettingsEvent::Models(ModelsEvent::EditModelSearch(v)))
            .on_submit(SettingsEvent::Models(ModelsEvent::ApplyModelFilter))
            .size(12)
            .padding([3, 8])
            .width(Length::Fill);
        items.push(container(search).padding([6, 8]).boxed());
        items.push(card_rule());
    }

    let rows_view: Element<'_, SettingsEvent> = if display_ids.is_empty() {
        container(
            text(lang.tr("No models match the search filter."))
                .size(11)
                .color(color_muted()),
        )
        .padding([8, 4])
        .width(Length::Fill)
        .boxed()
    } else {
        let rows: Vec<Element<'_, SettingsEvent>> =
            display_ids.iter().map(|&id| model_row(state, id)).collect();
        column(rows).spacing(1).width(Length::Fill).boxed()
    };

    items.push(
        container(
            scrollable(rows_view)
                .height(Length::Fit.max(MODEL_LIST_MAX_HEIGHT))
                .width(Length::Fill),
        )
        .padding([4, 6])
        .width(Length::Fill)
        .boxed(),
    );
    items.push(card_rule());

    let footer: Element<'a, SettingsEvent> = if state.adding_model {
        manual_add_editor(state)
    } else {
        row![
            action_button(
                lang.tr("+ Add Model"),
                secondary_button,
                provider_named(state).then_some(SettingsEvent::Models(ModelsEvent::StartAddModel)),
            ),
            action_button(
                lang.tr("Refresh List"),
                secondary_button,
                can_fetch_models(state)
                    .then_some(SettingsEvent::Models(ModelsEvent::RefreshModels)),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .boxed()
    };
    items.push(
        container(with_error(footer, state.models_fetch_error.as_deref()))
            .padding([6, 8])
            .width(Length::Fill)
            .boxed(),
    );

    container(column(items).spacing(0).width(Length::Fill))
        .width(MODEL_LIST_WIDTH)
        .style(sub_card_style)
        .boxed()
}

/// Renders the models section with the model list card and detail panel.
fn models_section_view<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    // All IDs, narrowed by the applied filter when set.
    let all_ids = display_model_ids(state);

    let body: Element<'_, SettingsEvent> = if state.fetching_models {
        text(lang.tr("Loading models…"))
            .size(12)
            .color(color_muted())
            .boxed()
    } else if all_ids.is_empty() {
        if state.adding_model {
            manual_add_editor(state)
        } else {
            let actions = row![
                action_button(
                    lang.tr("Fetch Models"),
                    primary_button,
                    can_fetch_models(state)
                        .then_some(SettingsEvent::Models(ModelsEvent::RefreshModels)),
                ),
                action_button(
                    lang.tr("Add Model"),
                    secondary_button,
                    provider_named(state)
                        .then_some(SettingsEvent::Models(ModelsEvent::StartAddModel)),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .boxed();
            with_error(actions, state.models_fetch_error.as_deref())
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
        row![
            model_list_card(state, all_ids.len(), &display_ids),
            model_details_view(state)
        ]
        .spacing(10)
        .align_y(Alignment::Start)
        .width(Length::Fill)
        .boxed()
    };

    column![section_title(lang.tr("Models")), body]
        .spacing(8)
        .width(Length::Fill)
        .boxed()
}

/// Right-hand panel: editable form for a checked model, preview otherwise.
fn model_details_view<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let lang = state.language;
    let Some(selected_id) = &state.selected_model_id else {
        return detail_placeholder(lang.tr("Click a model ID to see details."));
    };
    if let Some(model) =
        provider_models(state).and_then(|ms| ms.iter().find(|m| &m.id == selected_id))
    {
        let offers = offers_for(state, &model.id);
        return match state.model_edit.as_ref() {
            Some(draft) => model_edit_panel(model, draft, offers, lang),
            None => readonly_model_detail(model, lang),
        };
    }
    let Some(details) = state.model_db.get(selected_id) else {
        return detail_placeholder(
            lang.tr("Check the box to add this model,\nthen save to see parameters."),
        );
    };

    let active_cost = active_offer(state, details);
    let header = base_header(lang, &details.name, details.thinking, &[]);
    let detail = model_detail_panel(
        active_cost,
        &details.input,
        details.context_window,
        details.max_tokens,
        header,
        lang,
    );
    if details.offers.len() <= 1 {
        return detail;
    }
    column![
        container(
            row![
                text(lang.tr("Offer"))
                    .size(12)
                    .color(color_muted())
                    .width(60),
                offer_picker(&details.offers, Some(active_cost.source.clone()))
                    .text_size(12)
                    .width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([4, 0]),
        detail,
    ]
    .spacing(6)
    .width(MODEL_DETAIL_WIDTH)
    .boxed()
}

/// Renders the common lower half of the model detail panel.
fn model_detail_panel<'a>(
    cost: &crabot::model::Cost,
    input: &[String],
    context_window: u32,
    max_tokens: u32,
    header: Vec<Element<'a, SettingsEvent>>,
    lang: Lang,
) -> Element<'a, SettingsEvent> {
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

    let mut rows = header;
    if !input.is_empty() {
        rows.push(detail_row(lang.tr("Input Modes"), input.join(", ")));
    }
    rows.push(detail_row(lang.tr("Context"), ctx));
    rows.push(detail_row(lang.tr("Max Output Tokens"), max_tok));
    rows.push(detail_row(
        lang.tr("Cost (in)"),
        format!("{sym}{:.4}/M", cost.input),
    ));
    rows.push(detail_row(
        lang.tr("Cost (out)"),
        format!("{sym}{:.4}/M", cost.output),
    ));
    if cost.cache_read > 0.0 || cost.cache_write > 0.0 {
        rows.push(detail_row(
            lang.tr("Cache read"),
            format!("{sym}{:.4}/M", cost.cache_read),
        ));
        rows.push(detail_row(
            lang.tr("Cache write"),
            format!("{sym}{:.4}/M", cost.cache_write),
        ));
    }

    container(column(rows).spacing(2))
        .padding(8)
        .style(sub_card_style)
        .width(MODEL_DETAIL_WIDTH)
        .boxed()
}

/// Muted placeholder shown when no model detail is available.
fn detail_placeholder(message: &'static str) -> Element<'static, SettingsEvent> {
    container(text(message).size(12).color(color_muted()))
        .padding(12)
        .style(sub_card_style)
        .width(MODEL_DETAIL_WIDTH)
        .height(Length::Fixed(MODEL_PLACEHOLDER_HEIGHT))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .boxed()
}

/// Shared Name/Thinking(/Levels) rows for model detail panels.
fn base_header(
    lang: Lang,
    name: &str,
    thinking: bool,
    levels: &[String],
) -> Vec<Element<'static, SettingsEvent>> {
    let mut header = vec![
        detail_row(
            lang.tr("Name"),
            if name.is_empty() {
                "—".to_string()
            } else {
                name.to_string()
            },
        ),
        detail_row(
            lang.tr("Thinking"),
            if thinking {
                lang.tr("yes").to_string()
            } else {
                lang.tr("no").to_string()
            },
        ),
    ];
    if !levels.is_empty() {
        header.push(detail_row(lang.tr("Think Levels"), levels.join(", ")));
    }
    header
}

/// Read-only fallback for a checked model whose editor drafts aren't seeded.
fn readonly_model_detail(model: &Model, lang: Lang) -> Element<'static, SettingsEvent> {
    let header = base_header(lang, &model.name, model.thinking, &model.thinking_levels);
    model_detail_panel(
        &model.cost,
        &model.input,
        model.context_window,
        model.max_tokens,
        header,
        lang,
    )
}

/// Editable parameter form shown on the right for a checked model.
fn model_edit_panel<'a>(
    model: &'a Model,
    d: &'a ModelEditDraft,
    offers: &'a [Cost],
    lang: Lang,
) -> Element<'a, SettingsEvent> {
    // Right-aligned muted tag of fixed width (row labels and sub-labels).
    let tag = |t: &'static str, w: f32| {
        container(text(t).size(11).color(color_muted()))
            .width(Length::Fixed(w))
            .align_x(Alignment::End)
    };
    let input = |val: &'a str, ph: &'static str, w: Length, mk: fn(String) -> ModelParam| {
        text_input(ph, val)
            .on_input(move |v| SettingsEvent::Models(ModelsEvent::EditModelParam(mk(v))))
            .size(11)
            .padding([2, 4])
            .width(w)
    };
    let cb = |checked: bool, mk: fn(bool) -> ModelParam| {
        checkbox(checked)
            .label("")
            .on_toggle(move |v| SettingsEvent::Models(ModelsEvent::EditModelParam(mk(v))))
            .style(crate::views::primary_checkbox)
    };
    // One form row: leading label + widget body.
    let form_row = |label: &'static str, body: Row<Element<'a, SettingsEvent>>| {
        row![tag(label, 74.0), body.spacing(6).align_y(Alignment::Center)]
            .spacing(6)
            .align_y(Alignment::Center)
            .boxed()
    };
    let num = |val: &'a str, mk: fn(String) -> ModelParam| input(val, "0", Length::Fixed(72.0), mk);

    // Known currencies first; keep any custom value already on the model.
    let mut currencies: Vec<String> = ["USD", "CNY", "EUR", "GBP"]
        .into_iter()
        .map(String::from)
        .collect();
    if !d.currency.is_empty() && !currencies.contains(&d.currency) {
        currencies.push(d.currency.clone());
    }
    let selected_currency = currencies.iter().find(|c| **c == d.currency).cloned();

    // Offer selector: the price fields below follow the chosen offer (which
    // may use another currency); custom prices match no offer.
    let offer_row = (offers.len() > 1).then(|| {
        let selected = current_offer(offers, &model.cost).map(|o| o.source.clone());
        form_row(
            lang.tr("Offer"),
            row![
                offer_picker(offers, selected)
                    .placeholder(lang.tr("Custom"))
                    .text_size(11)
                    .padding([2, 4])
                    .width(Length::Fixed(120.0))
            ],
        )
    });

    let rows = [
        form_row(
            lang.tr("Name"),
            row![input(
                &d.name,
                lang.tr("Display name"),
                Length::Fill,
                ModelParam::Name
            )],
        ),
        form_row(
            lang.tr("Thinking"),
            row![
                cb(model.thinking, ModelParam::Thinking),
                text(lang.tr("Levels")).size(11).color(color_muted()),
                input(
                    &d.thinking_levels,
                    lang.tr("comma separated"),
                    Length::Fill,
                    ModelParam::ThinkingLevels
                ),
            ],
        ),
        form_row(
            lang.tr("Input Modes"),
            row![input(
                &d.input,
                lang.tr("comma separated"),
                Length::Fill,
                ModelParam::Input
            )],
        ),
        form_row(
            lang.tr("Context"),
            row![
                num(&d.context_window, ModelParam::ContextWindow),
                text(lang.tr("Max Output Tokens"))
                    .size(11)
                    .color(color_muted()),
                num(&d.max_tokens, ModelParam::MaxTokens),
            ],
        ),
    ]
    .into_iter()
    .chain(offer_row)
    .chain([
        form_row(
            lang.tr("Cost /M"),
            row![
                tag(lang.tr("Input"), 46.0),
                num(&d.cost_input, ModelParam::CostInput),
                tag(lang.tr("Output"), 46.0),
                num(&d.cost_output, ModelParam::CostOutput),
            ],
        ),
        form_row(
            lang.tr("Cache /M"),
            row![
                tag(lang.tr("Read"), 46.0),
                num(&d.cost_cache_read, ModelParam::CostCacheRead),
                tag(lang.tr("Write"), 46.0),
                num(&d.cost_cache_write, ModelParam::CostCacheWrite),
            ],
        ),
        form_row(
            lang.tr("Currency"),
            row![
                styled_pick_list(currencies, selected_currency, |c: String| {
                    SettingsEvent::Models(ModelsEvent::EditModelParam(ModelParam::Currency(c)))
                })
                .text_size(11)
                .padding([2, 4])
                .width(Length::Fixed(90.0)),
                text(lang.tr("Peak ×2")).size(11).color(color_muted()),
                cb(model.cost.double_on_peak_hour, ModelParam::DoubleOnPeakHour),
            ],
        ),
    ]);

    // Fixed-size controls keep the natural height stable while typing.
    container(column(rows).spacing(4))
        .padding([6, 10])
        .style(sub_card_style)
        .width(MODEL_DETAIL_WIDTH)
        .boxed()
}

/// Single label–value row for the model detail panel.
fn detail_row(label: &'static str, value: String) -> Element<'static, SettingsEvent> {
    row![
        text(label).size(11).color(color_muted()).width(70),
        text(value).size(11).color(color_text_strong()),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .boxed()
}

// ── Page ───────────────────────────────────────────────────────────

/// Full "AI Models" tab page: provider editor, label editor, and action buttons.
pub(super) fn ai_models_page<'a>(state: &'a SettingsState) -> Element<'a, SettingsEvent> {
    let providers_section = provider_tab_view(state);
    let labels_section = label_tab_view(state);

    let action_row = super::save_action_row(
        state,
        SettingsTab::AiModels,
        SettingsEvent::Models(ModelsEvent::SaveModels),
    );

    column![providers_section, labels_section, action_row]
        .spacing(12)
        .boxed()
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle an AI Models tab event, mutating `state.working_models`.
pub(super) fn update(state: &mut SettingsState, event: ModelsEvent) {
    match event {
        ModelsEvent::SaveModels => {
            state.adding_label = false;
            state.drag_label = None;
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
        ModelsEvent::LabelDragStart(index) => {
            state.drag_label = Some(index);
            state.drag_reordered = false;
        }
        ModelsEvent::LabelDragEnter(index) => {
            if let Some(from) = state.drag_label
                && from != index
                && index < state.working_models.models.len()
            {
                state.working_models.models.move_index(from, index);
                state.drag_label = Some(index);
                state.drag_reordered = true;
            }
        }
        ModelsEvent::LabelDragEnd => {
            state.drag_label = None;
            state.drag_reordered = false;
        }
        ModelsEvent::LabelInputFocus(focused) => {
            if !focused && state.adding_label {
                state.update(SettingsEvent::Models(ModelsEvent::AddLabel));
            }
        }
    }
}
