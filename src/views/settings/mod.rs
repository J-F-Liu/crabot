//! Settings dialog domain state (`SettingsState`) and persistent GPUI dialog content.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, TextAlign, WeakEntity, Window, div, px,
    relative,
};
use indexmap::IndexMap;
use tokio_util::sync::CancellationToken;

use crate::app::{Message, ModelSettingsEvent};
use crate::app_view::{AppView, Bindings, FieldKey, SelectKey};
use crate::tools::custom::{
    CustomTool, HttpHeader, HttpRequest, ToolKind, ToolList, ToolMode, ToolParameter,
};
use crate::tools::mcp::{McpList, McpServer, McpTransport};
use crate::views::theme::{ModeColors, active_colors, input_background};
use crate::widgets::{
    PlainFramedSelect, PlainSelect, framed_select, on_message, text_button_variant,
};
use crabot::i18n::Lang;
use crabot::model::{ModelConfig, ModelList, Provider, TaskModels};
use crabot::model_database::ModelDatabase;
use crabot::settings::ThemePreset;

pub mod about;
pub mod ai_models;
pub mod builtin_tools;
pub mod custom_tools;
pub mod fields;
pub mod mcp_servers;
pub mod prompt_recipes;
pub mod tool_playground;
pub mod user_interface;

// ── Tabs ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "title_case")]
pub(crate) enum SettingsTab {
    UserInterface,
    #[strum(serialize = "AI Models")]
    AiModels,
    PromptRecipes,
    BuiltinTools,
    CustomTools,
    #[strum(serialize = "MCP Servers")]
    McpServers,
    ToolPlayground,
    About,
}

// ── Events ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) enum SettingsEvent {
    SelectTab(SettingsTab),
    /// Switch the UI language (applied immediately, persisted to settings).
    SetLanguage(Lang),
    /// Apply one of the six theme presets (applied immediately, persisted on exit).
    SetThemePreset(ThemePreset),
    /// Change the chat font scale, clamped to 0.5–2.0 (applied immediately).
    SetFontScale(f32),
    Close,
    Models(ai_models::ModelsEvent),
    Recipes(prompt_recipes::RecipesEvent),
    BuiltinTools(builtin_tools::BuiltinToolsEvent),
    CustomTools(custom_tools::CustomToolsEvent),
    Mcp(mcp_servers::McpEvent),
    Playground(tool_playground::PlaygroundEvent),
    About(about::AboutEvent),
}

// ── State ─────────────────────────────────────────────────────────────

/// Inactive Command/HTTP payload retained while switching tool types.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolDraft {
    pub(super) command: String,
    pub(super) http: HttpRequest,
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
    pub(crate) language: crabot::i18n::Lang,
    pub(crate) theme: ThemePreset,
    pub(crate) font_scale: f32,
    pub(super) selected_provider_id: String,
    pub(super) provider_name: String,
    pub(super) provider_base_url: String,
    pub(super) provider_api_type: String,
    pub(super) provider_auth: String,
    pub(super) provider_api_key: String,
    pub(super) provider_extra_body: String,
    pub(super) provider_headers: String,
    pub(super) provider_form_error: Option<String>,
    pub(super) provider_advanced: bool,
    pub(super) provider_strict_mode: bool,
    pub(super) is_new_provider: bool,
    pub(super) fetching_models: bool,
    pub(crate) models_fetch_generation: u64,
    pub(super) available_model_ids: Vec<String>,
    unchecked_model_ids: HashMap<String, Vec<String>>,
    pub(super) models_fetch_error: Option<String>,
    pub(super) model_search: String,
    pub(super) model_filter: String,
    pub(super) adding_model: bool,
    pub(super) new_model_id: String,
    pub(super) model_add_error: Option<String>,
    cached_model_ids: HashMap<String, Vec<String>>,
    pub(super) selected_model_id: Option<String>,
    pub(super) model_edit: Option<ai_models::ModelEditDraft>,
    pub(super) new_label_name: String,
    pub(super) adding_label: bool,
    pub(super) model_db: ModelDatabase,
    pub(super) selected_offer_source: Option<String>,
    pub(crate) working_models: ModelList,
    pub(crate) working_prompt_recipes: indexmap::IndexMap<String, Vec<String>>,
    pub(super) expanded_recipe_mode: Option<usize>,
    pub(crate) working_max_iterations: String,
    pub(crate) working_task_max_concurrency: String,
    pub(crate) working_fill_ratio_threshold: String,
    pub(crate) working_stream_stall_timeout: String,
    pub(crate) working_use_system_proxy_llm: bool,
    pub(crate) working_use_system_proxy_tools: bool,
    pub(crate) working_tool_limits: builtin_tools::ToolLimitStrings,
    pub(crate) working_task_models: TaskModels,
    pub(crate) working_tools: ToolList,
    pub(super) expanded_tool: Option<usize>,
    pub(super) tool_drafts: Vec<ToolDraft>,
    pub(crate) tool_form_error: Option<String>,
    pub(crate) working_mcp: McpList,
    pub(super) expanded_mcp: Option<usize>,
    pub(super) save_feedback: Option<SettingsTab>,
    pub(crate) playground_tools: Vec<tool_playground::ToolInfo>,
    pub(crate) playground_selected_index: Option<usize>,
    pub(crate) playground_param_values: std::collections::HashMap<String, String>,
    pub(crate) playground_array_drafts: tool_playground::ArrayDrafts,
    /// UI-only stable uids for list rows whose indices shift on insert/remove, so
    /// bound widget entities stay attached to the same logical row.
    pub(super) next_row_uid: u64,
    pub(super) recipe_row_uids: HashMap<String, Vec<u64>>,
    pub(super) header_row_uids: HashMap<usize, Vec<u64>>,
    pub(super) param_row_uids: HashMap<usize, Vec<u64>>,
    pub(super) mcp_map_row_uids: HashMap<usize, Vec<u64>>,
    pub(super) array_item_row_uids: HashMap<String, Vec<u64>>,
    pub(crate) playground_result: Option<Result<String, String>>,
    pub(crate) playground_running: bool,
    pub(crate) playground_cancel: CancellationToken,
    pub(crate) playground_generation: u64,
    pub(crate) update_check: about::UpdateCheck,
    pub(crate) auto_check_updates: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            selected_tab: SettingsTab::UserInterface,
            language: crabot::i18n::Lang::default(),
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
            working_prompt_recipes: indexmap::IndexMap::new(),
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
            update_check: about::UpdateCheck::Idle,
            auto_check_updates: true,
            playground_tools: Vec::new(),
            playground_selected_index: None,
            playground_param_values: HashMap::new(),
            playground_array_drafts: HashMap::new(),
            next_row_uid: 1,
            recipe_row_uids: HashMap::new(),
            header_row_uids: HashMap::new(),
            param_row_uids: HashMap::new(),
            mcp_map_row_uids: HashMap::new(),
            array_item_row_uids: HashMap::new(),
            playground_result: None,
            playground_running: false,
            playground_cancel: CancellationToken::new(),
            playground_generation: 0,
        }
    }
}

impl SettingsState {
    fn load_provider(&mut self, p: &Provider) {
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

    fn bump_models_fetch_generation(&mut self) {
        self.models_fetch_generation = self.models_fetch_generation.wrapping_add(1);
    }

    fn invalidate_models_fetch(&mut self) {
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

    fn clear_cached_models(&mut self) {
        self.cached_model_ids.remove(&self.selected_provider_id);
        self.available_model_ids.clear();
        self.models_fetch_error = None;
        self.reset_model_add();
    }

    fn reset_provider_fields(&mut self) {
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

    pub(crate) fn load_tools(&mut self, tools: ToolList) {
        self.tool_drafts = vec![ToolDraft::default(); tools.custom_tools.len()];
        self.working_tools = tools;
        self.expanded_tool = None;
        self.tool_form_error = None;
        self.header_row_uids.clear();
        self.param_row_uids.clear();
    }

    pub(crate) fn load_mcp(&mut self, servers: McpList) {
        self.working_mcp = servers;
        self.expanded_mcp = None;
        self.mcp_map_row_uids.clear();
    }

    pub(crate) fn load_playground_tools(&mut self, tools: Vec<tool_playground::ToolInfo>) {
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

    fn reset_playground_cancel(&mut self) {
        self.playground_cancel.cancel();
        self.playground_cancel = CancellationToken::new();
    }

    pub(super) fn clear_array_drafts(&mut self, name: &str) {
        self.playground_array_drafts
            .retain(|(param, _), _| param != name);
    }

    pub(crate) fn refresh_playground_tools(&mut self, tools: Vec<tool_playground::ToolInfo>) {
        self.playground_tools = tools;
    }

    pub(crate) fn select_first_provider(&mut self) {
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

    fn commit_new_label(&mut self) {
        let name = self.new_label_name.trim().to_string();
        self.new_label_name.clear();
        if !name.is_empty() && !self.working_models.models.contains_key(&name) {
            self.working_models
                .models
                .insert(name, ModelConfig::default());
        }
    }

    fn flush_current_provider(&mut self) {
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

    pub(crate) fn update(&mut self, event: SettingsEvent) {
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

    fn tool_mut(&mut self, index: usize) -> Option<&mut CustomTool> {
        self.working_tools.custom_tools.get_mut(index)
    }

    fn tool_draft_mut(&mut self, index: usize) -> &mut ToolDraft {
        if self.tool_drafts.len() <= index {
            self.tool_drafts.resize_with(index + 1, ToolDraft::default);
        }
        &mut self.tool_drafts[index]
    }

    fn set_tool_kind(&mut self, index: usize, mode: ToolMode) {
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

    fn http_mut(&mut self, index: usize) -> Option<&mut HttpRequest> {
        match &mut self.working_tools.custom_tools.get_mut(index)?.kind {
            ToolKind::Http(request) => Some(request),
            ToolKind::Command(_) => None,
        }
    }

    fn header_mut(&mut self, tool_index: usize, index: usize) -> Option<&mut HttpHeader> {
        self.http_mut(tool_index)?.headers.get_mut(index)
    }

    fn param_mut(&mut self, tool_index: usize, index: usize) -> Option<&mut ToolParameter> {
        self.working_tools
            .custom_tools
            .get_mut(tool_index)
            .and_then(|t| t.parameters.get_mut(index))
    }

    fn mcp_mut(&mut self, index: usize) -> Option<&mut McpServer> {
        self.working_mcp.servers.get_mut(index)
    }

    fn mcp_map_mut(&mut self, index: usize) -> Option<&mut IndexMap<String, String>> {
        self.working_mcp
            .servers
            .get_mut(index)
            .map(|s| match &mut s.transport {
                McpTransport::Stdio { env_vars, .. } => env_vars,
                McpTransport::Http { headers, .. } => headers,
            })
    }

    pub(crate) fn load_prompt_recipes(&mut self, recipes: indexmap::IndexMap<String, Vec<String>>) {
        self.working_prompt_recipes = recipes;
        self.expanded_recipe_mode = None;
        self.recipe_row_uids.clear();
    }

    pub(crate) fn load_builtin_tools(&mut self, settings: &crabot::settings::Settings) {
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

    pub(crate) fn apply_builtin_tools(&self, settings: &mut crabot::settings::Settings) {
        settings.max_iterations = self.parsed_max_iterations();
        settings.task_max_concurrency = self.parsed_task_max_concurrency();
        settings.fill_ratio_threshold = self.parsed_fill_ratio_threshold();
        settings.stream_stall_timeout = self.parsed_stream_stall_timeout();
        settings.use_system_proxy_for_llm = self.working_use_system_proxy_llm;
        settings.use_system_proxy_for_tools = self.working_use_system_proxy_tools;
        settings.tool_limits = self.parsed_tool_limits();
        settings.task_models = self.working_task_models.clone();
    }

    pub(crate) fn parsed_max_iterations(&self) -> usize {
        builtin_tools::parse_num(&self.working_max_iterations, 100, None, false)
    }

    pub(crate) fn parsed_task_max_concurrency(&self) -> usize {
        builtin_tools::parse_num(&self.working_task_max_concurrency, 5, Some(64), false)
    }

    pub(crate) fn parsed_fill_ratio_threshold(&self) -> f32 {
        builtin_tools::parse_num(&self.working_fill_ratio_threshold, 25.0, Some(100.0), false)
    }

    pub(crate) fn parsed_stream_stall_timeout(&self) -> u64 {
        builtin_tools::parse_num(&self.working_stream_stall_timeout, 120, Some(3600), true)
    }

    pub(crate) fn parsed_tool_limits(&self) -> crabot::tools::ToolLimits {
        self.working_tool_limits.to_limits()
    }

    pub(crate) fn provider_base_url(&self) -> &str {
        &self.provider_base_url
    }

    pub(crate) fn current_provider_id(&self) -> &str {
        &self.selected_provider_id
    }

    pub(crate) fn provider_api_key(&self) -> &str {
        &self.provider_api_key
    }

    pub(crate) fn needs_fetch(&self) -> bool {
        self.fetching_models
    }

    /// Whether the new-label capsule input is currently active.
    pub(crate) fn is_adding_label(&self) -> bool {
        self.adding_label
    }

    pub(crate) fn recipe_row_uid(&self, mode_key: &str, index: usize) -> Option<u64> {
        self.recipe_row_uids.get(mode_key)?.get(index).copied()
    }

    pub(crate) fn header_row_uid(&self, tool: usize, index: usize) -> Option<u64> {
        self.header_row_uids.get(&tool)?.get(index).copied()
    }

    pub(crate) fn param_row_uid(&self, tool: usize, index: usize) -> Option<u64> {
        self.param_row_uids.get(&tool)?.get(index).copied()
    }

    pub(crate) fn mcp_map_row_uid(&self, server: usize, index: usize) -> Option<u64> {
        self.mcp_map_row_uids.get(&server)?.get(index).copied()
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

pub(crate) fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_string();
    let mut suffix = 2;
    while taken(&name) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    name
}

pub(crate) fn numbered_name(prefix: &str, start: usize, taken: impl Fn(&str) -> bool) -> String {
    let mut n = start;
    loop {
        let name = format!("{prefix}{n}");
        if !taken(&name) {
            return name;
        }
        n += 1;
    }
}

pub(crate) fn toggle_expanded(expanded: &mut Option<usize>, index: usize) {
    *expanded = if *expanded == Some(index) {
        None
    } else {
        Some(index)
    };
}

pub(crate) fn remove_expanded(expanded: Option<usize>, index: usize) -> Option<usize> {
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

// ── Default-style GPUI helpers shared by the 8 pages ─────────────────

pub(crate) fn settings_event_message(event: impl Into<SettingsEvent>) -> Message {
    Message::ModelSettings(ModelSettingsEvent::Settings(event.into()))
}

/// Click callback posting a settings or sub-page event after the callback returns.
pub(crate) fn settings_click(
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static {
    on_message(root, settings_event_message(event))
}

macro_rules! settings_event_from {
    ($($variant:ident($ty:ty)),+ $(,)?) => {
        $(impl From<$ty> for SettingsEvent {
            fn from(event: $ty) -> Self {
                Self::$variant(event)
            }
        })+
    };
}

settings_event_from! {
    Models(ai_models::ModelsEvent),
    Recipes(prompt_recipes::RecipesEvent),
    BuiltinTools(builtin_tools::BuiltinToolsEvent),
    CustomTools(custom_tools::CustomToolsEvent),
    Mcp(mcp_servers::McpEvent),
    Playground(tool_playground::PlaygroundEvent),
    About(about::AboutEvent),
}

pub(crate) fn settings_input_h(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
    height: f32,
) -> Option<Input> {
    let entity = bindings.input(key)?;
    let c = palette(cx);
    let input = Input::new(&entity)
        .small()
        .text_size(px(13.0))
        .aria_label(label.to_string());
    Some(
        gpui_kit::Styled::h(input, px(height))
            .w_full()
            .rounded(px(2.0))
            .bg(input_background(cx))
            .border_color(c.border_strong),
    )
}

/// Standard 1.6.0 single-line field (`text_input` with 4px padding).
pub(crate) fn settings_input(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Input> {
    settings_input_h(key, bindings, label, cx, 26.0)
}

/// Compact field matching 1.6.0's 2px-padding numeric/utility inputs.
pub(crate) fn settings_input_compact(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Input> {
    settings_input_h(key, bindings, label, cx, 22.0)
}

pub(crate) fn settings_textarea(
    key: &FieldKey,
    bindings: &Bindings,
    label: &str,
    cx: &GpuiApp,
) -> Option<Textarea> {
    let entity = bindings.textarea(key)?;
    let c = palette(cx);
    Some(
        Textarea::new(&entity)
            .small()
            .text_size(px(13.0))
            .line_height(relative(1.375))
            .rounded(px(2.0))
            .bg(input_background(cx))
            .border_color(c.border_strong)
            .aria_label(label.to_string()),
    )
}

/// Framed select for a settings key. `build` customizes the inner select before
/// the fixed-height frame wraps it.
pub(crate) fn settings_select(
    key: &SelectKey,
    bindings: &Bindings,
    height: f32,
    build: impl FnOnce(PlainSelect) -> PlainSelect,
) -> Option<PlainFramedSelect> {
    let state = bindings.select(key)?;
    let select = build(Select::new(&state).text_size(px(16.0)));
    Some(framed_select(state, select, height))
}

/// Standard 32px settings select.
pub(crate) fn framed_settings_select(
    key: &SelectKey,
    bindings: &Bindings,
) -> Option<PlainFramedSelect> {
    settings_select(key, bindings, 32.0, |select| select)
}

/// Compact 27px select used by card forms.
pub(crate) fn compact_settings_select(
    key: &SelectKey,
    bindings: &Bindings,
) -> Option<PlainFramedSelect> {
    settings_select(key, bindings, 27.0, |select| select.text_size(px(12.0)))
}

/// Active palette for the settings dialog chrome.
pub(crate) fn palette(cx: &GpuiApp) -> &'static ModeColors {
    active_colors(cx)
}

fn card_surface(cx: &GpuiApp, bg: gpui_kit::Rgba, radius: f32) -> Div {
    v_flex()
        .w_full()
        .rounded(px(radius))
        .border_1()
        .border_color(palette(cx).border)
        .bg(bg)
}

/// Recessed settings card matching the 1.6.0 iced form cards.
pub(crate) fn settings_card(cx: &GpuiApp) -> Div {
    card_surface(cx, palette(cx).recessed, 8.0)
        .gap(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
}

/// Nested card used for model details and editable key/value rows.
pub(crate) fn sub_card(cx: &GpuiApp) -> Div {
    card_surface(cx, palette(cx).card, 6.0)
        .gap(px(4.0))
        .p(px(8.0))
}

fn hrule(color: gpui_kit::Rgba) -> Div {
    div().w_full().h(px(1.0)).flex_shrink_0().bg(color)
}

/// Thin divider in the border color.
pub(crate) fn card_rule(cx: &GpuiApp) -> Div {
    hrule(palette(cx).border)
}

/// Thin divider in the accent color.
pub(crate) fn accent_rule(cx: &GpuiApp) -> Div {
    hrule(palette(cx).accent)
}

/// Label with a stable id derived from its text and a caller-supplied prefix.
fn named_label(prefix: &str, text: impl Into<SharedString>) -> Label {
    let text = text.into();
    Label::new(text.clone())
        .id(format!("{prefix}-{}", text.as_ref()))
        .line_height(relative(1.375))
}

/// Bold muted title inside a settings card.
pub(crate) fn section_title(title: impl Into<SharedString>, cx: &GpuiApp) -> Label {
    named_label("settings-section-title", title)
        .font_weight(FontWeight::BOLD)
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
}

/// Muted 11px hint line used throughout settings forms.
pub(crate) fn hint(cx: &GpuiApp, text: impl Into<SharedString>) -> Label {
    named_label("settings-hint", text)
        .text_size(px(11.0))
        .text_color(cx.theme().muted_foreground)
}

/// Small error text for settings forms and list footers.
pub(crate) fn error_label(cx: &GpuiApp, text: impl Into<SharedString>, size: f32) -> Label {
    named_label("settings-error", text)
        .text_size(px(size))
        .text_color(palette(cx).danger_text)
}

/// Right-aligned 90px label cell used by inline settings form rows.
pub(crate) fn form_label(label: impl Into<SharedString>, cx: &GpuiApp) -> Div {
    div()
        .w(px(90.0))
        .flex_shrink_0()
        .flex()
        .justify_end()
        .child(
            named_label("settings-form-label", label)
                .w_full()
                .text_align(TextAlign::Right)
                .text_size(px(14.0))
                .text_color(palette(cx).text),
        )
}

/// One inline form row: right-aligned label column plus a fill-width control.
pub(crate) fn form_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &GpuiApp,
) -> Div {
    h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(form_label(label, cx))
        .child(div().flex_1().min_w_0().child(control))
}

/// Top-aligned variant for multi-line controls.
pub(crate) fn form_row_top(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &GpuiApp,
) -> Div {
    h_flex()
        .w_full()
        .gap(px(10.0))
        .items_start()
        .child(div().pt(px(3.0)).child(form_label(label, cx)))
        .child(div().flex_1().min_w_0().child(control))
}

/// Muted ✕ delete button matching the 1.6.0 list rows.
pub(crate) fn delete_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cx: &GpuiApp,
) -> Button {
    let c = palette(cx);
    Button::new(id)
        .custom(text_button_variant(
            cx,
            c.text_muted.into(),
            c.danger_text.into(),
        ))
        .xsmall()
        .rounded(ButtonRounded::Small)
        .label("✕")
        .accessibility_label(label)
        .on_click(settings_click(root, event))
}

/// Key/value input row with a trailing delete button for editable list entries.
pub(crate) fn key_value_row(
    key_input: Option<Input>,
    value_input: Option<Input>,
    delete: Button,
    cx: &GpuiApp,
) -> Div {
    sub_card(cx).child(
        h_flex()
            .w_full()
            .gap(px(8.0))
            .items_center()
            .child(div().flex_1().flex_grow(2.0).min_w_0().children(key_input))
            .child(
                div()
                    .flex_1()
                    .flex_grow(3.0)
                    .min_w_0()
                    .children(value_input),
            )
            .child(delete),
    )
}

fn field_stack(control: Option<AnyElement>, hint_text: &str, cx: &GpuiApp) -> Div {
    let mut col = v_flex().w_full().gap(px(4.0));
    if let Some(control) = control {
        col = col.child(control);
    }
    if !hint_text.is_empty() {
        col = col.child(hint(cx, hint_text));
    }
    col
}

pub(crate) fn input_field(label: &str, hint_text: &str, input: Option<Input>, cx: &GpuiApp) -> Div {
    let control = field_stack(input.map(|input| input.into_any_element()), hint_text, cx);
    form_row(label, control, cx)
}

pub(crate) fn textarea_field(
    label: &str,
    hint_text: &str,
    area: Option<Textarea>,
    cx: &GpuiApp,
) -> Div {
    let control = field_stack(area.map(|area| area.into_any_element()), hint_text, cx);
    form_row_top(label, control, cx)
}

pub(crate) fn save_action_row(
    state: &SettingsState,
    tab: SettingsTab,
    on_save: SettingsEvent,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let lang = state.language;
    let label = if state.save_feedback == Some(tab) {
        lang.tr("Saved ✓")
    } else {
        lang.tr("Save")
    };
    div()
        .w_full()
        .flex()
        .justify_end()
        .pt(px(8.0))
        .child(
            Button::new(("settings-save", tab as usize))
                .primary()
                .small()
                .h(px(28.0))
                .px(px(10.0))
                .text_size(px(13.0))
                .label(label)
                .on_click(on_message(root, settings_event_message(on_save))),
        )
        .into_any_element()
}

pub(crate) fn settings_heading(title: impl Into<SharedString>, cx: &GpuiApp) -> Label {
    named_label("settings-heading", title)
        .font_weight(FontWeight::BOLD)
        .text_size(px(13.0))
        .text_color(palette(cx).accent)
}

/// Disclosure button for collapsible cards and sections.
pub(crate) fn collapse_toggle(
    id: impl Into<gpui_kit::ElementId>,
    expanded: bool,
    accessibility: impl Into<SharedString>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cx: &GpuiApp,
    content: impl IntoElement,
) -> Button {
    let foreground = cx.theme().foreground;
    Button::new(id)
        .custom(text_button_variant(
            cx,
            cx.theme().muted_foreground,
            cx.theme().primary,
        ))
        .small()
        .h_auto()
        .px(px(0.0))
        .py(px(0.0))
        .icon(crate::views::icons::disclosure_icon(expanded))
        .accessibility_label(accessibility)
        .on_click(settings_click(root, event))
        .child(div().text_color(foreground).child(content))
}

/// Label + "+ Add" action with indented sub-cards beneath.
pub(crate) fn add_section(
    label: &str,
    add_id: impl Into<gpui_kit::ElementId>,
    root: &WeakEntity<AppView>,
    event: impl Into<SettingsEvent>,
    cards: Vec<AnyElement>,
    cx: &GpuiApp,
) -> Div {
    let header = h_flex()
        .w_full()
        .gap(px(10.0))
        .items_center()
        .child(form_label(label.to_string(), cx))
        .child(
            Button::new(add_id)
                .secondary()
                .small()
                .h(px(24.0))
                .px(px(10.0))
                .text_size(px(12.0))
                .border_1()
                .border_color(palette(cx).border)
                .label("+ Add")
                .on_click(settings_click(root, event)),
        );
    let mut section = v_flex().w_full().gap(px(6.0)).child(header);
    if !cards.is_empty() {
        section = section.child(
            div()
                .w_full()
                .pl(px(100.0))
                .child(v_flex().w_full().gap(px(6.0)).children(cards)),
        );
    }
    section
}

// ── Persistent dialog content entity ─────────────────────────────────

/// Long-lived content rendered inside the Settings `Dialog`.
///
/// Reconstructed never: created once on `AppView` and cloned into `open_dialog`.
pub(crate) struct SettingsDialogContent {
    pub(crate) root: WeakEntity<AppView>,
}

impl SettingsDialogContent {
    pub(crate) fn new(root: WeakEntity<AppView>) -> Self {
        Self { root }
    }
}

impl Render for SettingsDialogContent {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let Some(root_entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let root = self.root.clone();

        root_entity.update(cx, |root_ref, vcx| {
            let state = &root_ref.app.settings_dialog;
            let bindings_snapshot = root_ref.bindings.clone();
            let lang = state.language;

            let tabs = [
                SettingsTab::UserInterface,
                SettingsTab::AiModels,
                SettingsTab::PromptRecipes,
                SettingsTab::BuiltinTools,
                SettingsTab::CustomTools,
                SettingsTab::McpServers,
                SettingsTab::ToolPlayground,
                SettingsTab::About,
            ];
            let c = palette(vcx);
            let mut side = v_flex()
                .w(px(160.0))
                .h_full()
                .flex_shrink_0()
                .gap(px(2.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(c.border)
                .bg(c.surface);
            for (index, tab) in tabs.into_iter().enumerate() {
                let active = state.selected_tab == tab;
                let button = Button::new(("settings-nav", index))
                    .small()
                    .text_size(px(13.0))
                    .accessibility_label(tab_title(tab, lang))
                    .w_full()
                    .rounded(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_start()
                            .child(tab_title(tab, lang)),
                    );
                let button = if active {
                    button.primary()
                } else {
                    button.ghost()
                };
                side = side.child(button.on_click(on_message(
                    &root,
                    settings_event_message(SettingsEvent::SelectTab(tab)),
                )));
            }

            let page: AnyElement = match state.selected_tab {
                SettingsTab::UserInterface => user_interface::user_interface_page(
                    state,
                    &root,
                    &bindings_snapshot,
                    window,
                    vcx,
                ),
                SettingsTab::AiModels => {
                    ai_models::ai_models_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::PromptRecipes => prompt_recipes::prompt_recipes_page(
                    state,
                    &root,
                    &bindings_snapshot,
                    window,
                    vcx,
                ),
                SettingsTab::BuiltinTools => {
                    builtin_tools::builtin_tools_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::CustomTools => {
                    custom_tools::custom_tools_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::McpServers => {
                    mcp_servers::mcp_servers_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::ToolPlayground => {
                    tool_playground::playground_page(state, &root, &bindings_snapshot, window, vcx)
                }
                SettingsTab::About => {
                    about::about_page(state, &root, &bindings_snapshot, window, vcx)
                }
            };

            let scroll_body = div()
                .id("settings-page-scroll")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(page)
                .overflow_y_scrollbar();

            // Keep the 1.6.0 body size and shrink on small viewports so the dialog never clips.
            let viewport_height = f32::from(window.viewport_size().height);
            let content_height = (viewport_height - 150.0).clamp(320.0, 721.5);

            v_flex()
                .w_full()
                .h(px(content_height))
                .min_h_0()
                .gap(px(12.0))
                .line_height(relative(1.375))
                .child(accent_rule(vcx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .gap(px(16.0))
                        .child(side)
                        .child(scroll_body),
                )
                .into_any_element()
        })
    }
}
