//! Bridge between domain `SettingsState` and GPUI input/select bindings.

use std::collections::HashMap;
use std::hash::Hash;

use super::settings_event_message;
use crate::app::Message;
use crate::app_view::{FieldKey, ModelParamKind, SelectKey};
use crate::tools::custom::{HttpMethod, ParameterType, ToolKind, ToolMode};
use crate::tools::mcp::McpTransport;
use crate::views::settings::{
    SettingsEvent, SettingsState, SettingsTab, ai_models, builtin_tools, custom_tools, mcp_servers,
    prompt_recipes, tool_playground,
};
use crate::widgets::SelectOption;
use ai_models::ModelParam;
use crabot::i18n::Lang;
use crabot::model::TaskTier;
use crabot::user::WorkMode;
use gpui_kit::component::searchable_list::SearchableGroup;

fn draft_str<'a>(
    state: &'a SettingsState,
    pick: impl FnOnce(&'a ai_models::ModelEditDraft) -> &'a str,
) -> String {
    state
        .model_edit
        .as_ref()
        .map(pick)
        .unwrap_or("")
        .to_string()
}

/// Ensure a parallel uid vector sized to `len` (minting fresh uids for appended rows) and return it.
fn row_uids<K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, Vec<u64>>,
    key: K,
    len: usize,
    next_uid: &mut u64,
) -> Vec<u64> {
    let ids = map.entry(key).or_default();
    while ids.len() < len {
        *next_uid = next_uid.wrapping_add(1);
        ids.push(*next_uid);
    }
    ids.truncate(len);
    ids.clone()
}

/// Resolve a stable row uid to its current `(owner, index)` position.
fn find_row_uid<K: Clone>(map: &HashMap<K, Vec<u64>>, uid: u64) -> Option<(K, usize)> {
    map.iter().find_map(|(k, ids)| {
        ids.iter()
            .position(|&id| id == uid)
            .map(|ix| (k.clone(), ix))
    })
}

/// Drop the uid at a deleted row index, shifting later uids with their rows.
pub(crate) fn remove_row_uid<K: Eq + Hash>(map: &mut HashMap<K, Vec<u64>>, key: &K, index: usize) {
    if let Some(ids) = map.get_mut(key)
        && index < ids.len()
    {
        ids.remove(index);
    }
}

/// Retain items and their parallel uids with the same predicate.
pub(crate) fn retain_row_uids<T>(
    items: &mut Vec<T>,
    ids: &mut Vec<u64>,
    keep: impl Fn(&T) -> bool,
) {
    if items.len() != ids.len() {
        items.retain(|item| keep(item));
        ids.clear();
        return;
    }
    let mut kept_items = Vec::with_capacity(items.len());
    let mut kept_ids = Vec::with_capacity(ids.len());
    for (item, id) in items.drain(..).zip(ids.drain(..)) {
        if keep(&item) {
            kept_items.push(item);
            kept_ids.push(id);
        }
    }
    *items = kept_items;
    *ids = kept_ids;
}

pub(crate) fn settings_field_value(state: &SettingsState, key: &FieldKey) -> Option<String> {
    let value = match key {
        FieldKey::ProviderName => state.provider_name.clone(),
        FieldKey::ProviderBaseUrl => state.provider_base_url.clone(),
        FieldKey::ProviderApiKey => state.provider_api_key.clone(),
        FieldKey::ProviderExtraBody => state.provider_extra_body.clone(),
        FieldKey::ProviderHeaders => state.provider_headers.clone(),
        FieldKey::NewLabel => state.new_label_name.clone(),
        FieldKey::NewModelId => state.new_model_id.clone(),
        FieldKey::ModelSearch => state.model_search.clone(),
        FieldKey::ModelParam(kind) => {
            return Some(match kind {
                ModelParamKind::Name => draft_str(state, |d| &d.name),
                ModelParamKind::ThinkingLevels => draft_str(state, |d| &d.thinking_levels),
                ModelParamKind::Input => draft_str(state, |d| &d.input),
                ModelParamKind::ContextWindow => draft_str(state, |d| &d.context_window),
                ModelParamKind::MaxTokens => draft_str(state, |d| &d.max_tokens),
                ModelParamKind::CostInput => draft_str(state, |d| &d.cost_input),
                ModelParamKind::CostOutput => draft_str(state, |d| &d.cost_output),
                ModelParamKind::CostCacheRead => draft_str(state, |d| &d.cost_cache_read),
                ModelParamKind::CostCacheWrite => draft_str(state, |d| &d.cost_cache_write),
            });
        }
        FieldKey::MaxIterations => state.working_max_iterations.clone(),
        FieldKey::TaskMaxConcurrency => state.working_task_max_concurrency.clone(),
        FieldKey::FillRatioThreshold => state.working_fill_ratio_threshold.clone(),
        FieldKey::StreamStallTimeout => state.working_stream_stall_timeout.clone(),
        FieldKey::ToolLimit(field) => state.working_tool_limits.get(*field).to_string(),
        FieldKey::Recipe(uid) => {
            let (mode_key, index) = find_row_uid(&state.recipe_row_uids, *uid)?;
            state
                .working_prompt_recipes
                .get(&mode_key)
                .and_then(|r| r.get(index))
                .cloned()
                .unwrap_or_default()
        }
        FieldKey::CustomToolName(i) => state
            .working_tools
            .custom_tools
            .get(*i)
            .map(|t| t.name.clone())
            .unwrap_or_default(),
        FieldKey::CustomToolDescription(i) => state
            .working_tools
            .custom_tools
            .get(*i)
            .map(|t| t.description.clone())
            .unwrap_or_default(),
        FieldKey::CustomToolCommand(i) => {
            match state.working_tools.custom_tools.get(*i).map(|t| &t.kind) {
                Some(ToolKind::Command(cmd)) => cmd.clone(),
                _ => String::new(),
            }
        }
        FieldKey::CustomToolUrl(i)
        | FieldKey::CustomToolBody(i)
        | FieldKey::CustomToolResponseTemplate(i) => {
            let http = state
                .working_tools
                .custom_tools
                .get(*i)
                .and_then(|t| match &t.kind {
                    ToolKind::Http(http) => Some(http),
                    _ => None,
                });
            match (key, http) {
                (FieldKey::CustomToolUrl(_), Some(h)) => h.url.clone(),
                (FieldKey::CustomToolBody(_), Some(h)) => h.body.clone(),
                (FieldKey::CustomToolResponseTemplate(_), Some(h)) => h.response_template.clone(),
                _ => String::new(),
            }
        }
        FieldKey::CustomToolHeaderName(uid) => {
            let (i, h) = find_row_uid(&state.header_row_uids, *uid)?;
            state
                .working_tools
                .custom_tools
                .get(i)
                .and_then(|t| match &t.kind {
                    ToolKind::Http(http) => http.headers.get(h).map(|hdr| hdr.name.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        }
        FieldKey::CustomToolHeaderValue(uid) => {
            let (i, h) = find_row_uid(&state.header_row_uids, *uid)?;
            state
                .working_tools
                .custom_tools
                .get(i)
                .and_then(|t| match &t.kind {
                    ToolKind::Http(http) => http.headers.get(h).map(|hdr| hdr.value.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        }
        FieldKey::CustomToolParamName(uid) => {
            let (i, p) = find_row_uid(&state.param_row_uids, *uid)?;
            state
                .working_tools
                .custom_tools
                .get(i)
                .and_then(|t| t.parameters.get(p).map(|param| param.name.clone()))
                .unwrap_or_default()
        }
        FieldKey::CustomToolParamDesc(uid) => {
            let (i, p) = find_row_uid(&state.param_row_uids, *uid)?;
            state
                .working_tools
                .custom_tools
                .get(i)
                .and_then(|t| t.parameters.get(p).map(|param| param.description.clone()))
                .unwrap_or_default()
        }
        FieldKey::McpName(i) => state
            .working_mcp
            .servers
            .get(*i)
            .map(|s| s.name.clone())
            .unwrap_or_default(),
        FieldKey::McpCmd(i) => match state.working_mcp.servers.get(*i).map(|s| &s.transport) {
            Some(McpTransport::Stdio { cmd, .. }) => cmd.clone(),
            _ => String::new(),
        },
        FieldKey::McpUrl(i) => match state.working_mcp.servers.get(*i).map(|s| &s.transport) {
            Some(McpTransport::Http { url, .. }) => url.clone(),
            _ => String::new(),
        },
        FieldKey::McpMapKey(uid) => {
            let (i, m) = find_row_uid(&state.mcp_map_row_uids, *uid)?;
            state
                .working_mcp
                .servers
                .get(i)
                .and_then(|s| {
                    transport_map(&s.transport)
                        .get_index(m)
                        .map(|(k, _)| k.clone())
                })
                .unwrap_or_default()
        }
        FieldKey::McpMapValue(uid) => {
            let (i, m) = find_row_uid(&state.mcp_map_row_uids, *uid)?;
            state
                .working_mcp
                .servers
                .get(i)
                .and_then(|s| {
                    transport_map(&s.transport)
                        .get_index(m)
                        .map(|(_, v)| v.clone())
                })
                .unwrap_or_default()
        }
        FieldKey::PlaygroundParam(name) => state
            .playground_param_values
            .get(name)
            .cloned()
            .unwrap_or_default(),
        FieldKey::PlaygroundArrayItem(uid) => {
            let (name, idx) = find_row_uid(&state.array_item_row_uids, *uid)?;
            if let Some(draft) = state.playground_array_drafts.get(&(name.clone(), idx)) {
                draft.clone()
            } else {
                let items: Vec<serde_json::Value> = state
                    .playground_param_values
                    .get(&name)
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();
                items
                    .get(idx)
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
                    })
                    .unwrap_or_default()
            }
        }
        _ => return None,
    };
    Some(value)
}

fn transport_map(transport: &McpTransport) -> &indexmap::IndexMap<String, String> {
    match transport {
        McpTransport::Stdio { env_vars, .. } => env_vars,
        McpTransport::Http { headers, .. } => headers,
    }
}

pub(crate) fn settings_field_edit(state: &mut SettingsState, key: &FieldKey, value: String) {
    use builtin_tools::BuiltinToolsEvent as B;
    use custom_tools::{CustomToolsEvent as C, ToolTextField};
    use mcp_servers::McpEvent as M;
    let event = match key {
        FieldKey::ProviderName => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderName(value))
        }
        FieldKey::ProviderBaseUrl => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderBaseUrl(value))
        }
        FieldKey::ProviderApiKey => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderApiKey(value))
        }
        FieldKey::ProviderExtraBody => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderExtraBody(value))
        }
        FieldKey::ProviderHeaders => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderHeaders(value))
        }
        FieldKey::NewLabel => SettingsEvent::Models(ai_models::ModelsEvent::NewLabelName(value)),
        FieldKey::NewModelId => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditNewModelId(value))
        }
        FieldKey::ModelSearch => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditModelSearch(value))
        }
        FieldKey::ModelParam(kind) => {
            let param = match kind {
                ModelParamKind::Name => ModelParam::Name(value),
                ModelParamKind::ThinkingLevels => ModelParam::ThinkingLevels(value),
                ModelParamKind::Input => ModelParam::Input(value),
                ModelParamKind::ContextWindow => ModelParam::ContextWindow(value),
                ModelParamKind::MaxTokens => ModelParam::MaxTokens(value),
                ModelParamKind::CostInput => ModelParam::CostInput(value),
                ModelParamKind::CostOutput => ModelParam::CostOutput(value),
                ModelParamKind::CostCacheRead => ModelParam::CostCacheRead(value),
                ModelParamKind::CostCacheWrite => ModelParam::CostCacheWrite(value),
            };
            SettingsEvent::Models(ai_models::ModelsEvent::EditModelParam(param))
        }
        FieldKey::MaxIterations => SettingsEvent::BuiltinTools(B::EditMaxIterations(value)),
        FieldKey::TaskMaxConcurrency => {
            SettingsEvent::BuiltinTools(B::EditTaskMaxConcurrency(value))
        }
        FieldKey::FillRatioThreshold => {
            SettingsEvent::BuiltinTools(B::EditFillRatioThreshold(value))
        }
        FieldKey::StreamStallTimeout => {
            SettingsEvent::BuiltinTools(B::EditStreamStallTimeout(value))
        }
        FieldKey::ToolLimit(field) => SettingsEvent::BuiltinTools(B::EditToolLimit(*field, value)),
        FieldKey::Recipe(uid) => {
            let Some((mode_key, index)) = find_row_uid(&state.recipe_row_uids, *uid) else {
                return;
            };
            SettingsEvent::Recipes(prompt_recipes::RecipesEvent::EditRecipe(
                mode_key, index, value,
            ))
        }
        FieldKey::CustomToolName(i) => SettingsEvent::CustomTools(C::EditToolName(*i, value)),
        FieldKey::CustomToolDescription(i) => {
            SettingsEvent::CustomTools(C::EditToolText(*i, ToolTextField::Description, value))
        }
        FieldKey::CustomToolCommand(i) => SettingsEvent::CustomTools(C::EditToolCommand(*i, value)),
        FieldKey::CustomToolUrl(i) => SettingsEvent::CustomTools(C::EditToolUrl(*i, value)),
        FieldKey::CustomToolBody(i) => {
            SettingsEvent::CustomTools(C::EditToolText(*i, ToolTextField::Body, value))
        }
        FieldKey::CustomToolResponseTemplate(i) => {
            SettingsEvent::CustomTools(C::EditToolText(*i, ToolTextField::ResponseTemplate, value))
        }
        FieldKey::CustomToolHeaderName(uid) => {
            let Some((i, h)) = find_row_uid(&state.header_row_uids, *uid) else {
                return;
            };
            SettingsEvent::CustomTools(C::EditToolHeaderName(i, h, value))
        }
        FieldKey::CustomToolHeaderValue(uid) => {
            let Some((i, h)) = find_row_uid(&state.header_row_uids, *uid) else {
                return;
            };
            SettingsEvent::CustomTools(C::EditToolHeaderValue(i, h, value))
        }
        FieldKey::CustomToolParamName(uid) => {
            let Some((i, p)) = find_row_uid(&state.param_row_uids, *uid) else {
                return;
            };
            SettingsEvent::CustomTools(C::EditParamName(i, p, value))
        }
        FieldKey::CustomToolParamDesc(uid) => {
            let Some((i, p)) = find_row_uid(&state.param_row_uids, *uid) else {
                return;
            };
            SettingsEvent::CustomTools(C::EditParamDescription(i, p, value))
        }
        FieldKey::McpName(i) => SettingsEvent::Mcp(M::EditMcpName(*i, value)),
        FieldKey::McpCmd(i) => SettingsEvent::Mcp(M::EditMcpCmd(*i, value)),
        FieldKey::McpUrl(i) => SettingsEvent::Mcp(M::EditMcpUrl(*i, value)),
        FieldKey::McpMapKey(uid) => {
            let Some((i, m)) = find_row_uid(&state.mcp_map_row_uids, *uid) else {
                return;
            };
            SettingsEvent::Mcp(M::EditMcpMapKey(i, m, value))
        }
        FieldKey::McpMapValue(uid) => {
            let Some((i, m)) = find_row_uid(&state.mcp_map_row_uids, *uid) else {
                return;
            };
            SettingsEvent::Mcp(M::EditMcpMapValue(i, m, value))
        }
        FieldKey::PlaygroundParam(name) => SettingsEvent::Playground(
            tool_playground::PlaygroundEvent::EditPlaygroundParam(name.clone(), value),
        ),
        FieldKey::PlaygroundArrayItem(uid) => {
            let Some((name, idx)) = find_row_uid(&state.array_item_row_uids, *uid) else {
                return;
            };
            let items_type = state
                .playground_selected_index
                .and_then(|i| state.playground_tools.get(i))
                .and_then(|tool| schema_param_prop(&tool.schema_raw, &name))
                .and_then(|prop| {
                    prop.get("items")
                        .and_then(|it| it.get("type"))
                        .and_then(|t| t.as_str())
                })
                .map(str::to_string);
            SettingsEvent::Playground(tool_playground::PlaygroundEvent::EditPlaygroundArrayItem(
                name, idx, value, items_type,
            ))
        }
        _ => return,
    };
    state.update(event);
}

fn schema_param_prop<'a>(
    schema: &'a serde_json::Value,
    name: &str,
) -> Option<&'a serde_json::Value> {
    schema
        .get("properties")
        .and_then(|p| p.as_object())
        .and_then(|props| props.get(name))
}

pub(crate) fn active_settings_fields(state: &mut SettingsState) -> Vec<FieldKey> {
    match state.selected_tab {
        SettingsTab::UserInterface | SettingsTab::About => Vec::new(),
        SettingsTab::AiModels => {
            let is_editing = !state.selected_provider_id.is_empty() || state.is_new_provider;
            let mut keys = Vec::new();
            if is_editing {
                keys.extend([
                    FieldKey::ProviderName,
                    FieldKey::ProviderBaseUrl,
                    FieldKey::ProviderApiKey,
                    FieldKey::ModelSearch,
                ]);
                if state.provider_advanced {
                    keys.push(FieldKey::ProviderExtraBody);
                    keys.push(FieldKey::ProviderHeaders);
                }
                if state.adding_model {
                    keys.push(FieldKey::NewModelId);
                }
            }
            if state.adding_label {
                keys.push(FieldKey::NewLabel);
            }
            if state.model_edit.is_some() {
                use ModelParamKind as P;
                keys.extend([
                    FieldKey::ModelParam(P::Name),
                    FieldKey::ModelParam(P::ThinkingLevels),
                    FieldKey::ModelParam(P::Input),
                    FieldKey::ModelParam(P::ContextWindow),
                    FieldKey::ModelParam(P::MaxTokens),
                    FieldKey::ModelParam(P::CostInput),
                    FieldKey::ModelParam(P::CostOutput),
                    FieldKey::ModelParam(P::CostCacheRead),
                    FieldKey::ModelParam(P::CostCacheWrite),
                ]);
            }
            keys
        }
        SettingsTab::PromptRecipes => {
            let work_modes = WorkMode::all();
            let mut keys = Vec::new();
            if let Some(mode_index) = state.expanded_recipe_mode
                && let Some(mode) = work_modes.get(mode_index)
            {
                let mode_key = mode.name.to_lowercase();
                if let Some(recipes) = state.working_prompt_recipes.get(&mode_key) {
                    let uids = row_uids(
                        &mut state.recipe_row_uids,
                        mode_key,
                        recipes.len(),
                        &mut state.next_row_uid,
                    );
                    keys.extend(uids.into_iter().map(FieldKey::Recipe));
                }
            }
            keys
        }
        SettingsTab::BuiltinTools => {
            let mut keys = vec![
                FieldKey::MaxIterations,
                FieldKey::TaskMaxConcurrency,
                FieldKey::FillRatioThreshold,
                FieldKey::StreamStallTimeout,
            ];
            keys.extend(
                builtin_tools::ToolLimitField::ALL
                    .into_iter()
                    .map(FieldKey::ToolLimit),
            );
            keys
        }
        SettingsTab::CustomTools => {
            let mut keys = Vec::new();
            if let Some(i) = state.expanded_tool
                && let Some(tool) = state.working_tools.custom_tools.get(i)
            {
                keys.extend([
                    FieldKey::CustomToolName(i),
                    FieldKey::CustomToolDescription(i),
                ]);
                let param_len = tool.parameters.len();
                match &tool.kind {
                    ToolKind::Command(_) => keys.push(FieldKey::CustomToolCommand(i)),
                    ToolKind::Http(http) => {
                        keys.extend([
                            FieldKey::CustomToolUrl(i),
                            FieldKey::CustomToolBody(i),
                            FieldKey::CustomToolResponseTemplate(i),
                        ]);
                        for uid in row_uids(
                            &mut state.header_row_uids,
                            i,
                            http.headers.len(),
                            &mut state.next_row_uid,
                        ) {
                            keys.push(FieldKey::CustomToolHeaderName(uid));
                            keys.push(FieldKey::CustomToolHeaderValue(uid));
                        }
                    }
                }
                for uid in row_uids(
                    &mut state.param_row_uids,
                    i,
                    param_len,
                    &mut state.next_row_uid,
                ) {
                    keys.push(FieldKey::CustomToolParamName(uid));
                    keys.push(FieldKey::CustomToolParamDesc(uid));
                }
            }
            keys
        }
        SettingsTab::McpServers => {
            let mut keys = Vec::new();
            if let Some(i) = state.expanded_mcp
                && let Some(server) = state.working_mcp.servers.get(i)
            {
                keys.push(FieldKey::McpName(i));
                let map_len = match &server.transport {
                    McpTransport::Stdio { env_vars, .. } => {
                        keys.push(FieldKey::McpCmd(i));
                        env_vars.len()
                    }
                    McpTransport::Http { headers, .. } => {
                        keys.push(FieldKey::McpUrl(i));
                        headers.len()
                    }
                };
                for uid in row_uids(
                    &mut state.mcp_map_row_uids,
                    i,
                    map_len,
                    &mut state.next_row_uid,
                ) {
                    keys.push(FieldKey::McpMapKey(uid));
                    keys.push(FieldKey::McpMapValue(uid));
                }
            }
            keys
        }
        SettingsTab::ToolPlayground => {
            let mut keys = Vec::new();
            let mut array_params: Vec<(String, usize)> = Vec::new();
            if let Some(props) = state
                .playground_selected_index
                .and_then(|i| state.playground_tools.get(i))
                .and_then(|info| info.schema_raw.get("properties"))
                .and_then(|p| p.as_object())
            {
                for (name, prop) in props {
                    let param_type = tool_playground::schema_param_type(prop);
                    if param_type == "array" {
                        let count = state
                            .playground_param_values
                            .get(name)
                            .and_then(|raw| {
                                serde_json::from_str::<Vec<serde_json::Value>>(raw).ok()
                            })
                            .map(|items| items.len())
                            .unwrap_or(0);
                        array_params.push((name.clone(), count));
                    } else if param_type != "boolean" {
                        keys.push(FieldKey::PlaygroundParam(name.clone()));
                    }
                }
            }
            for (name, count) in array_params {
                let uids = row_uids(
                    &mut state.array_item_row_uids,
                    name,
                    count,
                    &mut state.next_row_uid,
                );
                keys.extend(uids.into_iter().map(FieldKey::PlaygroundArrayItem));
            }
            keys
        }
    }
}

pub(crate) fn settings_select_spec(
    key: &SelectKey,
    state: &SettingsState,
) -> Option<(Vec<SelectOption>, Option<String>)> {
    let pair = |s: &str| SelectOption::new(s, s);
    match key {
        SelectKey::Language => {
            let opts = Lang::ALL
                .iter()
                .map(|l| SelectOption::new(l.label(), l.label()))
                .collect();
            Some((opts, Some(state.language.label().to_string())))
        }
        SelectKey::ProviderSelect => {
            let opts = state
                .working_models
                .providers
                .iter()
                .map(|(id, p)| SelectOption::new(id, p.name.clone()))
                .collect();
            let selected = (!state.selected_provider_id.is_empty()
                && state
                    .working_models
                    .providers
                    .contains_key(&state.selected_provider_id))
            .then(|| state.selected_provider_id.clone());
            Some((opts, selected))
        }
        SelectKey::ProviderApiType => {
            let opts = ai_models::API_TYPES.iter().map(|t| pair(t)).collect();
            Some((opts, Some(state.provider_api_type.clone())))
        }
        SelectKey::ProviderAuth => {
            let opts = ["apiKey", "none"].into_iter().map(pair).collect();
            Some((opts, Some(state.provider_auth.clone())))
        }
        SelectKey::ModelOffer => {
            let id = state.selected_model_id.as_deref()?;
            let offers = ai_models::offers_for(state, id);
            let opts: Vec<SelectOption> = offers
                .iter()
                .map(|o| SelectOption::new(o.source.clone(), o.source.clone()))
                .collect();
            let checked_cost = state
                .working_models
                .providers
                .get(&state.selected_provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == id))
                .map(|m| &m.cost);
            let selected = match checked_cost {
                // A checked model's offer is defined by its prices; editing a
                // price field turns it into a custom cost (no selection).
                Some(cost) => ai_models::current_offer(offers, cost).map(|o| o.source.clone()),
                // Preview of an unchecked DB model: mirror active_offer():
                // the chosen preview offer, else the first offer shown below.
                None => state
                    .selected_offer_source
                    .clone()
                    .filter(|src| offers.iter().any(|o| &o.source == src))
                    .or_else(|| offers.first().map(|o| o.source.clone())),
            };
            Some((opts, selected))
        }
        SelectKey::ModelCurrency => {
            let mut currencies: Vec<String> = ["USD", "CNY", "EUR", "GBP"]
                .into_iter()
                .map(String::from)
                .collect();
            if let Some(d) = &state.model_edit
                && !d.currency.is_empty()
                && !currencies.contains(&d.currency)
            {
                currencies.push(d.currency.clone());
            }
            let opts = currencies.iter().map(|c| pair(c)).collect();
            Some((opts, state.model_edit.as_ref().map(|d| d.currency.clone())))
        }
        SelectKey::TaskProvider(tier) => {
            let opts = state
                .working_models
                .providers
                .iter()
                .map(|(id, p)| SelectOption::new(id, p.name.clone()))
                .collect();
            let cfg = state.working_task_models.get_config(*tier);
            let selected = (!cfg.provider_id.is_empty()).then(|| cfg.provider_id.clone());
            Some((opts, selected))
        }
        SelectKey::TaskModel(tier) => {
            let cfg = state.working_task_models.get_config(*tier);
            let models: Vec<SelectOption> = state
                .working_models
                .providers
                .get(&cfg.provider_id)
                .map(|p| {
                    p.models
                        .iter()
                        .map(|m| {
                            let title = if m.name.is_empty() { &m.id } else { &m.name };
                            SelectOption::new(&m.id, title)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some((
                models,
                (!cfg.model_id.is_empty()).then(|| cfg.model_id.clone()),
            ))
        }
        SelectKey::CustomToolMode(i) => {
            let tool = state.working_tools.custom_tools.get(*i)?;
            let opts = vec![
                SelectOption::new("command", state.language.tr("Command")),
                SelectOption::new("http", "HTTP"),
            ];
            let selected = match tool.kind.mode() {
                ToolMode::Command => "command",
                ToolMode::Http => "http",
            };
            Some((opts, Some(selected.to_string())))
        }
        SelectKey::CustomToolHttpMethod(i) => {
            let tool = state.working_tools.custom_tools.get(*i)?;
            let ToolKind::Http(http) = &tool.kind else {
                return None;
            };
            let opts = HttpMethod::ALL
                .iter()
                .map(|m| SelectOption::new(m.to_string(), m.to_string()))
                .collect();
            Some((opts, Some(http.method.to_string())))
        }
        SelectKey::CustomToolParamKind(i, p) => {
            let tool = state.working_tools.custom_tools.get(*i)?;
            let param = tool.parameters.get(*p)?;
            let opts = custom_tools::PARAM_KINDS.iter().map(|k| pair(k)).collect();
            Some((opts, Some(custom_tools::kind_name(&param.kind).to_string())))
        }
        SelectKey::McpTransport(i) => {
            let server = state.working_mcp.servers.get(*i)?;
            let kind = match server.transport {
                McpTransport::Stdio { .. } => "stdio",
                McpTransport::Http { .. } => "http",
            };
            let opts = ["stdio", "http"].into_iter().map(pair).collect();
            Some((opts, Some(kind.to_string())))
        }
        _ => None,
    }
}

pub(crate) fn settings_select_message(key: &SelectKey, value: &str) -> Option<Message> {
    use builtin_tools::BuiltinToolsEvent as B;
    use custom_tools::CustomToolsEvent as C;
    use mcp_servers::McpEvent as M;
    let event = match key {
        SelectKey::Language => {
            let lang = Lang::ALL.into_iter().find(|l| l.label() == value)?;
            SettingsEvent::SetLanguage(lang)
        }
        SelectKey::ProviderSelect => {
            SettingsEvent::Models(ai_models::ModelsEvent::SelectProvider(value.to_string()))
        }
        SelectKey::ProviderApiType => SettingsEvent::Models(
            ai_models::ModelsEvent::EditProviderApiType(value.to_string()),
        ),
        SelectKey::ProviderAuth => {
            SettingsEvent::Models(ai_models::ModelsEvent::EditProviderAuth(value.to_string()))
        }
        SelectKey::ModelOffer => {
            SettingsEvent::Models(ai_models::ModelsEvent::SelectOfferSource(value.to_string()))
        }
        SelectKey::ModelCurrency => SettingsEvent::Models(ai_models::ModelsEvent::EditModelParam(
            ModelParam::Currency(value.to_string()),
        )),
        SelectKey::TaskProvider(tier) => {
            SettingsEvent::BuiltinTools(B::TaskModelSelectProvider(*tier, value.to_string()))
        }
        SelectKey::TaskModel(tier) => {
            SettingsEvent::BuiltinTools(B::TaskModelSelectModel(*tier, value.to_string()))
        }
        SelectKey::CustomToolMode(i) => {
            let mode = match value {
                "http" => ToolMode::Http,
                _ => ToolMode::Command,
            };
            SettingsEvent::CustomTools(C::SetToolKind(*i, mode))
        }
        SelectKey::CustomToolHttpMethod(i) => {
            let method = HttpMethod::ALL
                .into_iter()
                .find(|m| m.to_string() == value)?;
            SettingsEvent::CustomTools(C::EditToolMethod(*i, method))
        }
        SelectKey::CustomToolParamKind(i, p) => {
            SettingsEvent::CustomTools(C::EditParamKind(*i, *p, value.to_string()))
        }
        SelectKey::McpTransport(i) => {
            SettingsEvent::Mcp(M::EditMcpTransport(*i, value.to_string()))
        }
        _ => return None,
    };
    Some(settings_event_message(event))
}

pub(crate) fn active_settings_selects(state: &SettingsState) -> Vec<SelectKey> {
    match state.selected_tab {
        SettingsTab::UserInterface => vec![SelectKey::Language],
        SettingsTab::About => vec![],
        SettingsTab::AiModels => {
            let is_editing = !state.selected_provider_id.is_empty() || state.is_new_provider;
            let mut keys = Vec::new();
            if !state.working_models.providers.is_empty() {
                keys.push(SelectKey::ProviderSelect);
            }
            if is_editing {
                keys.extend([SelectKey::ProviderApiType, SelectKey::ProviderAuth]);
            }
            if let Some(id) = state.selected_model_id.as_deref()
                && ai_models::offers_for(state, id).len() > 1
            {
                keys.push(SelectKey::ModelOffer);
            }
            if state.model_edit.is_some() {
                keys.push(SelectKey::ModelCurrency);
            }
            keys
        }
        SettingsTab::BuiltinTools => {
            let mut keys = Vec::new();
            if !state.working_models.providers.is_empty() {
                for tier in TaskTier::ALL {
                    if !state.working_task_models.get_config(tier).is_empty() {
                        keys.push(SelectKey::TaskProvider(tier));
                        keys.push(SelectKey::TaskModel(tier));
                    }
                }
            }
            keys
        }
        SettingsTab::CustomTools => {
            let mut keys = Vec::new();
            if let Some(i) = state.expanded_tool
                && let Some(tool) = state.working_tools.custom_tools.get(i)
            {
                keys.push(SelectKey::CustomToolMode(i));
                if let ToolKind::Http(_) = &tool.kind {
                    keys.push(SelectKey::CustomToolHttpMethod(i));
                }
                for (p, param) in tool.parameters.iter().enumerate() {
                    if matches!(
                        param.kind,
                        ParameterType::String
                            | ParameterType::Integer
                            | ParameterType::Number
                            | ParameterType::Boolean
                    ) {
                        keys.push(SelectKey::CustomToolParamKind(i, p));
                    }
                }
            }
            keys
        }
        SettingsTab::McpServers => state
            .expanded_mcp
            .filter(|i| *i < state.working_mcp.servers.len())
            .map(SelectKey::McpTransport)
            .into_iter()
            .collect(),
        SettingsTab::PromptRecipes | SettingsTab::ToolPlayground => Vec::new(),
    }
}

pub(crate) fn playground_tool_groups(
    state: &SettingsState,
) -> (Vec<SearchableGroup<SelectOption>>, Option<String>) {
    let lang: Lang = state.language;
    let mut groups: Vec<(String, Vec<SelectOption>)> = Vec::new();
    for (index, tool) in state.playground_tools.iter().enumerate() {
        let group_title = match tool.group.as_str() {
            "Builtin" => lang.tr("Builtin").to_string(),
            "Custom" => lang.tr("Custom").to_string(),
            other => other.to_string(),
        };
        let item = SelectOption::new(index.to_string(), tool.name.clone());
        if let Some(last) = groups.last_mut()
            && last.0 == group_title
        {
            last.1.push(item);
        } else {
            groups.push((group_title, vec![item]));
        }
    }
    let group_nodes = groups
        .into_iter()
        .map(|(title, items)| SearchableGroup::new(title).items(items))
        .collect();
    let selected = state
        .playground_selected_index
        .filter(|i| *i < state.playground_tools.len())
        .map(|i| i.to_string());
    (group_nodes, selected)
}

pub(crate) fn playground_tool_message(value: &str) -> Message {
    let index = value.parse::<usize>().ok();
    settings_event_message(SettingsEvent::Playground(
        tool_playground::PlaygroundEvent::SelectPlaygroundTool(index),
    ))
}
