//! Settings dialog domain state, working copies, and pure helpers.

use std::collections::{BTreeMap, HashMap};

use indexmap::IndexMap;
use tokio_util::sync::CancellationToken;

use super::types::{SettingsEvent, SettingsTab};
use super::{
    RowUidMap, about, ai_models, builtin_tools, custom_tools, mcp_servers, prompt_recipes,
    tool_playground,
};
use crate::app::update::UpdateCheckOutcome;
use crate::tools::custom::{
    CustomTool, HttpHeader, HttpRequest, ToolKind, ToolList, ToolMode, ToolParameter,
};
use crate::tools::mcp::{McpList, McpServer, McpTransport};
use crabot::i18n::Lang;
use crabot::model::{ModelConfig, ModelList, Provider, TaskModels};
use crabot::model_database::ModelDatabase;
use crabot::settings::ThemePreset;

/// Inactive Command/HTTP payload retained while switching tool types.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolDraft {
    command: String,
    http: HttpRequest,
}

impl ToolDraft {
    fn take(&mut self, mode: ToolMode) -> ToolKind {
        match mode {
            ToolMode::Command => ToolKind::Command(std::mem::take(&mut self.command)),
            ToolMode::Http => ToolKind::Http(std::mem::take(&mut self.http)),
        }
    }

    fn store(&mut self, kind: ToolKind) {
        match kind {
            ToolKind::Command(command) => self.command = command,
            ToolKind::Http(request) => self.http = request,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SettingsState {
    pub(crate) open: bool,
    pub(crate) selected_tab: SettingsTab,
    pub(crate) language: Lang,
    pub(crate) theme: ThemePreset,
    pub(crate) font_scale: f32,
    pub(crate) selected_provider_id: String,
    pub(crate) provider_name: String,
    pub(crate) provider_base_url: String,
    pub(crate) provider_api_type: String,
    pub(crate) provider_auth: String,
    pub(crate) provider_api_key: String,
    pub(crate) provider_extra_body: String,
    pub(crate) provider_headers: String,
    pub(crate) provider_form_error: Option<String>,
    pub(crate) provider_advanced: bool,
    pub(crate) provider_strict_mode: bool,
    pub(crate) is_new_provider: bool,
    pub(crate) fetching_models: bool,
    pub(super) models_fetch_generation: u64,
    pub(super) available_model_ids: Vec<String>,
    unchecked_model_ids: HashMap<String, Vec<String>>,
    pub(crate) models_fetch_error: Option<String>,
    pub(crate) model_search: String,
    pub(crate) model_filter: String,
    pub(crate) adding_model: bool,
    pub(crate) new_model_id: String,
    pub(crate) model_add_error: Option<String>,
    pub(super) cached_model_ids: HashMap<String, Vec<String>>,
    pub(crate) selected_model_id: Option<String>,
    pub(crate) model_edit: Option<ai_models::ModelEditDraft>,
    pub(crate) new_label_name: String,
    pub(crate) adding_label: bool,
    pub(crate) model_db: ModelDatabase,
    pub(crate) selected_offer_source: Option<String>,
    pub(crate) working_models: ModelList,
    pub(crate) working_prompt_recipes: IndexMap<String, Vec<String>>,
    pub(crate) expanded_recipe_mode: Option<usize>,
    pub(crate) working_max_iterations: String,
    pub(crate) working_task_max_concurrency: String,
    pub(crate) working_fill_ratio_threshold: String,
    pub(crate) working_stream_stall_timeout: String,
    pub(crate) working_use_system_proxy_llm: bool,
    pub(crate) working_use_system_proxy_tools: bool,
    pub(crate) working_tool_limits: builtin_tools::ToolLimitStrings,
    pub(crate) working_task_models: TaskModels,
    pub(crate) working_tools: ToolList,
    pub(crate) expanded_tool: Option<usize>,
    pub(super) tool_drafts: Vec<ToolDraft>,
    pub(crate) tool_form_error: Option<String>,
    pub(crate) working_mcp: McpList,
    pub(crate) expanded_mcp: Option<usize>,
    pub(crate) save_feedback: Option<SettingsTab>,
    pub(crate) playground_tools: Vec<tool_playground::ToolInfo>,
    pub(crate) playground_selected_index: Option<usize>,
    pub(crate) playground_param_values: HashMap<String, String>,
    pub(crate) playground_array_drafts: tool_playground::ArrayDrafts,
    // Stable widget uids keep bound inputs attached to rows that shift on edit.
    pub(crate) recipe_row_uids: RowUidMap<String>,
    pub(crate) header_row_uids: RowUidMap<usize>,
    pub(crate) param_row_uids: RowUidMap<usize>,
    pub(crate) mcp_map_row_uids: RowUidMap<usize>,
    pub(crate) array_item_row_uids: RowUidMap<String>,
    pub(crate) playground_result: Option<Result<String, String>>,
    pub(crate) playground_running: bool,
    pub(super) playground_cancel: CancellationToken,
    pub(super) playground_generation: u64,
    /// Latest known check outcome, copied from the overlay when the dialog opens.
    pub(crate) update_check: Option<UpdateCheckOutcome>,
    /// A manual check is in flight.
    pub(crate) update_checking: bool,
    pub(crate) auto_check_updates: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            selected_tab: SettingsTab::UserInterface,
            language: Lang::default(),
            theme: ThemePreset::default(),
            font_scale: 1.0,
            selected_provider_id: String::new(),
            provider_name: String::new(),
            provider_base_url: String::new(),
            provider_api_type: String::new(),
            provider_auth: String::new(),
            provider_api_key: String::new(),
            provider_extra_body: String::new(),
            provider_headers: String::new(),
            provider_form_error: None,
            provider_advanced: false,
            provider_strict_mode: false,
            is_new_provider: false,
            fetching_models: false,
            models_fetch_generation: 0,
            available_model_ids: Vec::new(),
            unchecked_model_ids: HashMap::new(),
            models_fetch_error: None,
            model_search: String::new(),
            model_filter: String::new(),
            adding_model: false,
            new_model_id: String::new(),
            model_add_error: None,
            cached_model_ids: HashMap::new(),
            selected_model_id: None,
            model_edit: None,
            new_label_name: String::new(),
            adding_label: false,
            model_db: ModelDatabase::default(),
            selected_offer_source: None,
            working_models: ModelList::default(),
            working_prompt_recipes: IndexMap::new(),
            expanded_recipe_mode: None,
            working_max_iterations: String::new(),
            working_task_max_concurrency: String::new(),
            working_fill_ratio_threshold: String::new(),
            working_stream_stall_timeout: String::new(),
            working_use_system_proxy_llm: true,
            working_use_system_proxy_tools: true,
            working_tool_limits: builtin_tools::ToolLimitStrings::default(),
            working_task_models: TaskModels::default(),
            working_tools: ToolList::default(),
            expanded_tool: None,
            tool_drafts: Vec::new(),
            tool_form_error: None,
            working_mcp: McpList::default(),
            expanded_mcp: None,
            save_feedback: None,
            update_check: None,
            update_checking: false,
            auto_check_updates: true,
            playground_tools: Vec::new(),
            playground_selected_index: None,
            playground_param_values: HashMap::new(),
            playground_array_drafts: HashMap::new(),
            recipe_row_uids: RowUidMap::default(),
            header_row_uids: RowUidMap::default(),
            param_row_uids: RowUidMap::default(),
            mcp_map_row_uids: RowUidMap::default(),
            array_item_row_uids: RowUidMap::default(),
            playground_result: None,
            playground_running: false,
            playground_cancel: CancellationToken::new(),
            playground_generation: 0,
        }
    }
}

impl SettingsState {
    pub(super) fn load_provider(&mut self, p: &Provider) {
        self.provider_name = p.name.clone();
        self.provider_base_url = p.base_url.clone();
        self.provider_api_type = p.api_type.clone();
        self.provider_auth = p.auth.clone();
        self.provider_api_key = p.api_key.clone();
        self.provider_extra_body = p.extra_body.clone();
        self.provider_headers = serde_json::to_string(&p.headers).unwrap_or_default();
        self.provider_form_error = None;
        self.provider_strict_mode = p.strict_mode;
        self.is_new_provider = false;
        self.selected_model_id = None;
        self.selected_offer_source = None;
        self.model_edit = None;
        self.model_search.clear();
        self.model_filter.clear();
        self.reset_model_add();
        self.invalidate_models_fetch();
        self.models_fetch_error = None;
        self.available_model_ids = self
            .cached_model_ids
            .get(&self.selected_provider_id)
            .cloned()
            .unwrap_or_default();
    }

    pub(super) fn bump_models_fetch_generation(&mut self) {
        self.models_fetch_generation = self.models_fetch_generation.wrapping_add(1);
    }

    pub(super) fn invalidate_models_fetch(&mut self) {
        self.bump_models_fetch_generation();
        self.fetching_models = false;
    }

    pub(super) fn unchecked_model_ids(&self) -> impl Iterator<Item = &str> {
        self.unchecked_model_ids
            .get(&self.selected_provider_id)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }

    pub(super) fn remember_unchecked_model(&mut self, id: &str) {
        let ids = self
            .unchecked_model_ids
            .entry(self.selected_provider_id.clone())
            .or_default();
        if !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }

    pub(super) fn forget_provider(&mut self, provider_id: &str) {
        self.unchecked_model_ids.remove(provider_id);
        self.cached_model_ids.remove(provider_id);
        if self.selected_provider_id == provider_id {
            self.invalidate_models_fetch();
        }
    }

    pub(super) fn clear_cached_models(&mut self) {
        self.cached_model_ids.remove(&self.selected_provider_id);
        self.available_model_ids.clear();
        self.models_fetch_error = None;
        self.reset_model_add();
    }

    pub(super) fn reset_provider_fields(&mut self) {
        self.provider_name.clear();
        self.provider_base_url.clear();
        self.provider_api_type = String::from("openai");
        self.provider_auth = String::from("apiKey");
        self.provider_api_key.clear();
        self.provider_extra_body.clear();
        self.provider_headers.clear();
        self.provider_form_error = None;
        self.provider_strict_mode = false;
        self.is_new_provider = true;
        self.model_search.clear();
        self.model_filter.clear();
        self.reset_model_add();
    }

    pub(super) fn reset_model_add(&mut self) {
        self.adding_model = false;
        self.new_model_id.clear();
        self.model_add_error = None;
    }

    pub(super) fn load_tools(&mut self, tools: ToolList) {
        self.tool_drafts = vec![ToolDraft::default(); tools.custom_tools.len()];
        self.working_tools = tools;
        self.expanded_tool = None;
        self.tool_form_error = None;
        self.header_row_uids.clear();
        self.param_row_uids.clear();
    }

    pub(super) fn load_mcp(&mut self, servers: McpList) {
        self.working_mcp = servers;
        self.expanded_mcp = None;
        self.mcp_map_row_uids.clear();
    }

    pub(super) fn load_playground_tools(&mut self, tools: Vec<tool_playground::ToolInfo>) {
        self.refresh_playground_tools(tools);
        self.playground_selected_index = None;
        self.playground_param_values.clear();
        self.playground_array_drafts.clear();
        self.array_item_row_uids.clear();
        self.playground_result = None;
        self.playground_running = false;
        self.reset_playground_cancel();
        self.playground_generation = self.playground_generation.wrapping_add(1);
    }

    pub(super) fn reset_playground_cancel(&mut self) {
        self.playground_cancel.cancel();
        self.playground_cancel = CancellationToken::new();
    }

    pub(super) fn refresh_playground_tools(&mut self, tools: Vec<tool_playground::ToolInfo>) {
        self.playground_tools = tools;
    }

    pub(super) fn select_first_provider(&mut self) {
        self.model_db = ModelDatabase::load_embedded();
        if let Some(first) = self.working_models.providers.keys().next() {
            self.selected_provider_id = first.clone();
            if let Some(p) = self.working_models.providers.get(first).cloned() {
                self.load_provider(&p);
            }
        }
    }

    fn build_provider(&self, headers: BTreeMap<String, String>, extra_body: String) -> Provider {
        Provider {
            name: self.provider_name.clone(),
            base_url: self.provider_base_url.clone(),
            api_type: self.provider_api_type.clone(),
            auth: self.provider_auth.clone(),
            api_key: self.provider_api_key.clone(),
            strict_mode: self.provider_strict_mode,
            headers,
            extra_body,
            models: vec![],
        }
    }

    pub(super) fn commit_new_label(&mut self) {
        let name = self.new_label_name.trim().to_string();
        self.new_label_name.clear();
        if !name.is_empty() && !self.working_models.models.contains_key(&name) {
            self.working_models
                .models
                .insert(name, ModelConfig::default());
        }
    }

    pub(super) fn flush_current_provider(&mut self) {
        let headers = parse_headers(&self.provider_headers);
        let extra_body = parse_extra_body(&self.provider_extra_body);
        let headers_invalid = headers.is_none();
        let extra_body_invalid = extra_body.is_none();
        self.provider_form_error =
            provider_json_error(self.is_new_provider, headers_invalid, extra_body_invalid);
        let name = self.provider_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let provider =
            self.build_provider(headers.unwrap_or_default(), extra_body.unwrap_or_default());
        if self.is_new_provider {
            let base = name.to_lowercase().replace(' ', "-");
            let mut id = base.clone();
            let mut suffix = 2;
            while self.working_models.providers.contains_key(&id) {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
            self.selected_provider_id = id.clone();
            self.working_models.providers.insert(id, provider);
            self.is_new_provider = false;
        } else {
            let id = self.selected_provider_id.clone();
            if id.is_empty() || !self.working_models.providers.contains_key(&id) {
                return;
            }
            if let Some(existing) = self.working_models.providers.get_mut(&id) {
                let models_list = std::mem::take(&mut existing.models);
                let old_headers = existing.headers.clone();
                let old_extra_body = existing.extra_body.clone();
                *existing = provider;
                existing.models = models_list;
                if headers_invalid {
                    existing.headers = old_headers;
                }
                if extra_body_invalid {
                    existing.extra_body = old_extra_body;
                }
            }
        }
    }

    pub(in crate::app) fn update(&mut self, event: SettingsEvent) {
        self.save_feedback = None;
        match event {
            SettingsEvent::SelectTab(tab) => {
                // Switching tabs drops the label input field widget; commit its
                // pending name first so it isn't silently left in editing state.
                if self.adding_label {
                    self.adding_label = false;
                    self.commit_new_label();
                }
                self.selected_tab = tab;
            }
            SettingsEvent::SetLanguage(lang) => self.language = lang,
            SettingsEvent::SetThemePreset(preset) => self.theme = preset,
            SettingsEvent::SetFontScale(v) => {
                self.font_scale = crabot::settings::snap_font_scale(v);
            }
            SettingsEvent::Close => {
                self.adding_label = false;
            }
            SettingsEvent::Models(e) => ai_models::update(self, e),
            SettingsEvent::Recipes(e) => prompt_recipes::update(self, e),
            SettingsEvent::BuiltinTools(e) => builtin_tools::update(self, e),
            SettingsEvent::CustomTools(e) => custom_tools::update(self, e),
            SettingsEvent::Mcp(e) => mcp_servers::update(self, e),
            SettingsEvent::Playground(e) => tool_playground::update(self, e),
            SettingsEvent::About(e) => about::update(self, e),
        }
    }

    pub(super) fn tool_mut(&mut self, index: usize) -> Option<&mut CustomTool> {
        self.working_tools.custom_tools.get_mut(index)
    }

    fn tool_draft_mut(&mut self, index: usize) -> &mut ToolDraft {
        if self.tool_drafts.len() <= index {
            self.tool_drafts.resize_with(index + 1, ToolDraft::default);
        }
        &mut self.tool_drafts[index]
    }

    pub(super) fn set_tool_kind(&mut self, index: usize, mode: ToolMode) {
        let previous = {
            let Some(tool) = self.working_tools.custom_tools.get_mut(index) else {
                return;
            };
            if tool.kind.mode() == mode {
                return;
            }
            std::mem::take(&mut tool.kind)
        };
        let draft = self.tool_draft_mut(index);
        let next = draft.take(mode);
        draft.store(previous);
        self.working_tools.custom_tools[index].kind = next;
    }

    pub(super) fn http_mut(&mut self, index: usize) -> Option<&mut HttpRequest> {
        match &mut self.working_tools.custom_tools.get_mut(index)?.kind {
            ToolKind::Http(request) => Some(request),
            ToolKind::Command(_) => None,
        }
    }

    pub(super) fn header_mut(
        &mut self,
        tool_index: usize,
        index: usize,
    ) -> Option<&mut HttpHeader> {
        self.http_mut(tool_index)?.headers.get_mut(index)
    }

    pub(super) fn param_mut(
        &mut self,
        tool_index: usize,
        index: usize,
    ) -> Option<&mut ToolParameter> {
        self.working_tools
            .custom_tools
            .get_mut(tool_index)
            .and_then(|t| t.parameters.get_mut(index))
    }

    pub(super) fn mcp_mut(&mut self, index: usize) -> Option<&mut McpServer> {
        self.working_mcp.servers.get_mut(index)
    }

    pub(super) fn mcp_map_mut(&mut self, index: usize) -> Option<&mut IndexMap<String, String>> {
        self.working_mcp
            .servers
            .get_mut(index)
            .map(|s| match &mut s.transport {
                McpTransport::Stdio { env_vars, .. } => env_vars,
                McpTransport::Http { headers, .. } => headers,
            })
    }

    pub(super) fn load_prompt_recipes(&mut self, recipes: IndexMap<String, Vec<String>>) {
        self.working_prompt_recipes = recipes;
        self.expanded_recipe_mode = None;
        self.recipe_row_uids.clear();
    }

    pub(super) fn load_builtin_tools(&mut self, settings: &crabot::settings::Settings) {
        self.working_max_iterations = settings.max_iterations.to_string();
        self.working_task_max_concurrency = settings.task_max_concurrency.to_string();
        self.working_fill_ratio_threshold = settings.fill_ratio_threshold.to_string();
        self.working_stream_stall_timeout = settings.stream_stall_timeout.to_string();
        self.working_use_system_proxy_llm = settings.use_system_proxy_for_llm;
        self.working_use_system_proxy_tools = settings.use_system_proxy_for_tools;
        self.working_tool_limits =
            builtin_tools::ToolLimitStrings::from_limits(&settings.tool_limits);
        self.working_task_models = settings.task_models.clone();
    }

    pub(super) fn apply_builtin_tools(&self, settings: &mut crabot::settings::Settings) {
        settings.max_iterations = self.parsed_max_iterations();
        settings.task_max_concurrency = self.parsed_task_max_concurrency();
        settings.fill_ratio_threshold = self.parsed_fill_ratio_threshold();
        settings.stream_stall_timeout = self.parsed_stream_stall_timeout();
        settings.use_system_proxy_for_llm = self.working_use_system_proxy_llm;
        settings.use_system_proxy_for_tools = self.working_use_system_proxy_tools;
        settings.tool_limits = self.parsed_tool_limits();
        settings.task_models = self.working_task_models.clone();
    }

    pub(super) fn parsed_max_iterations(&self) -> usize {
        builtin_tools::parse_num(&self.working_max_iterations, 100, None, false)
    }

    pub(super) fn parsed_task_max_concurrency(&self) -> usize {
        builtin_tools::parse_num(&self.working_task_max_concurrency, 5, Some(64), false)
    }

    pub(super) fn parsed_fill_ratio_threshold(&self) -> f32 {
        builtin_tools::parse_num(&self.working_fill_ratio_threshold, 25.0, Some(100.0), false)
    }

    pub(super) fn parsed_stream_stall_timeout(&self) -> u64 {
        builtin_tools::parse_num(&self.working_stream_stall_timeout, 120, Some(3600), true)
    }

    pub(super) fn parsed_tool_limits(&self) -> crabot::tools::ToolLimits {
        self.working_tool_limits.to_limits()
    }

    pub(super) fn provider_base_url(&self) -> &str {
        &self.provider_base_url
    }

    pub(super) fn current_provider_id(&self) -> &str {
        &self.selected_provider_id
    }

    pub(super) fn provider_api_key(&self) -> &str {
        &self.provider_api_key
    }

    pub(super) fn needs_fetch(&self) -> bool {
        self.fetching_models
    }

    /// Whether the new-label capsule input is currently active.
    pub(crate) fn is_adding_label(&self) -> bool {
        self.adding_label
    }
}

// ── Shared pure helpers (used by tab submodules) ─────────────────────

pub(crate) fn tab_title(tab: SettingsTab, lang: Lang) -> &'static str {
    match tab {
        SettingsTab::UserInterface => lang.tr("User Interface"),
        SettingsTab::AiModels => lang.tr("AI Models"),
        SettingsTab::PromptRecipes => lang.tr("Prompt Recipes"),
        SettingsTab::BuiltinTools => lang.tr("Builtin Tools"),
        SettingsTab::CustomTools => lang.tr("Custom Tools"),
        SettingsTab::McpServers => lang.tr("MCP Servers"),
        SettingsTab::ToolPlayground => lang.tr("Tool Playground"),
        SettingsTab::About => lang.tr("About"),
    }
}

pub(crate) fn count_label(lang: Lang, n: usize, word: &str) -> String {
    match lang {
        Lang::En => format!("{n} {word}{}", if n == 1 { "" } else { "s" }),
        Lang::Zh => format!("{n} 个{word}"),
    }
}

pub(super) fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_string();
    let mut suffix = 2;
    while taken(&name) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    name
}

pub(super) fn numbered_name(prefix: &str, start: usize, taken: impl Fn(&str) -> bool) -> String {
    let mut n = start;
    loop {
        let name = format!("{prefix}{n}");
        if !taken(&name) {
            return name;
        }
        n += 1;
    }
}

pub(super) fn toggle_expanded(expanded: &mut Option<usize>, index: usize) {
    *expanded = if *expanded == Some(index) {
        None
    } else {
        Some(index)
    };
}

pub(super) fn remove_expanded(expanded: Option<usize>, index: usize) -> Option<usize> {
    match expanded {
        Some(i) if i == index => None,
        Some(i) if i > index => Some(i - 1),
        other => other,
    }
}

fn parse_headers(text: &str) -> Option<BTreeMap<String, String>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(BTreeMap::new());
    }
    serde_json::from_str(trimmed).ok()
}

fn parse_extra_body(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return Some(String::new());
    }
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .filter(serde_json::Value::is_object)
        .map(|_| text.to_string())
}

const HEADERS_INVALID: &str =
    "Headers must be a JSON object of string values; the saved headers were left unchanged.";
const HEADERS_INVALID_NEW: &str =
    "Headers must be a JSON object of string values; no headers will be saved.";
const EXTRA_BODY_INVALID: &str =
    "Extra Body must be a JSON object; the saved extra body was left unchanged.";
const EXTRA_BODY_INVALID_NEW: &str =
    "Extra Body must be a JSON object; no extra body will be saved.";

fn provider_json_error(
    is_new: bool,
    headers_invalid: bool,
    extra_body_invalid: bool,
) -> Option<String> {
    let (headers_msg, extra_body_msg) = if is_new {
        (HEADERS_INVALID_NEW, EXTRA_BODY_INVALID_NEW)
    } else {
        (HEADERS_INVALID, EXTRA_BODY_INVALID)
    };
    let mut messages = Vec::new();
    if headers_invalid {
        messages.push(headers_msg);
    }
    if extra_body_invalid {
        messages.push(extra_body_msg);
    }
    (!messages.is_empty()).then(|| messages.join(" "))
}
