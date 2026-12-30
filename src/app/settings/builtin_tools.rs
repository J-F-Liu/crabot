//! Builtin Tools tab events, raw-text limits, and state transitions.

use crabot::i18n::Lang;
use crabot::model::{ModelConfig, TaskTier};
use crabot::tools::ToolLimits;

use super::state::SettingsState;
use super::types::{SettingsEvent, SettingsTab};

/// Events for the Builtin Tools tab: agent limits, tool limits, task models.
#[derive(Debug, Clone)]
pub(crate) enum BuiltinToolsEvent {
    /// Edit the max agent-loop iterations field (raw text).
    EditMaxIterations(String),
    /// Edit the sub-agent concurrency limit field (raw text).
    EditTaskMaxConcurrency(String),
    /// Edit the context-fill renew threshold field (raw text).
    EditFillRatioThreshold(String),
    /// Edit the stream stall timeout field (s, raw text; 0 disables).
    EditStreamStallTimeout(String),
    /// Toggle routing LLM API traffic through the system proxy.
    ToggleUseSystemProxyLlm(bool),
    /// Toggle routing tool HTTP through the system proxy.
    ToggleUseSystemProxyTools(bool),
    /// Edit one built-in tool limit field (raw text).
    EditToolLimit(ToolLimitField, String),
    /// Pick a provider for a task sub-agent difficulty tier.
    TaskModelSelectProvider(TaskTier, String),
    /// Pick a model for a task sub-agent difficulty tier.
    TaskModelSelectModel(TaskTier, String),
    /// Toggle "inherit the parent session's model" for a tier.
    TaskModelInherit(TaskTier, bool),
    /// Persist agent limits, tool limits, and task models.
    SaveBuiltinTools,
}

/// Identifies one numeric field of [`ToolLimits`] being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ToolLimitField {
    CommandTimeoutMs,
    MaxCommandTimeoutMs,
    HeadTailBytes,
    MaxOutputBytes,
    ReadMaxLines,
    ReadMaxBytes,
    ReadImageMaxBytes,
    ReadMaxImagePixels,
    ReadMaxImageSide,
    FindMaxLines,
    SearchMaxEntries,
    FetchMaxBodyBytes,
    FetchTimeoutMs,
    McpConnectTimeoutMs,
    McpCallTimeoutMs,
}

impl ToolLimitField {
    pub(crate) const ALL: [ToolLimitField; 15] = [
        ToolLimitField::CommandTimeoutMs,
        ToolLimitField::MaxCommandTimeoutMs,
        ToolLimitField::HeadTailBytes,
        ToolLimitField::MaxOutputBytes,
        ToolLimitField::ReadMaxLines,
        ToolLimitField::ReadMaxBytes,
        ToolLimitField::ReadImageMaxBytes,
        ToolLimitField::ReadMaxImagePixels,
        ToolLimitField::ReadMaxImageSide,
        ToolLimitField::FindMaxLines,
        ToolLimitField::SearchMaxEntries,
        ToolLimitField::FetchMaxBodyBytes,
        ToolLimitField::FetchTimeoutMs,
        ToolLimitField::McpConnectTimeoutMs,
        ToolLimitField::McpCallTimeoutMs,
    ];

    pub(crate) fn label(self, lang: Lang) -> &'static str {
        match self {
            ToolLimitField::CommandTimeoutMs => lang.tr("bash timeout (ms)"),
            ToolLimitField::MaxCommandTimeoutMs => lang.tr("bash max timeout (ms)"),
            ToolLimitField::HeadTailBytes => lang.tr("truncation head+tail bytes (each)"),
            ToolLimitField::MaxOutputBytes => lang.tr("max output bytes"),
            ToolLimitField::ReadMaxLines => lang.tr("read max lines"),
            ToolLimitField::ReadMaxBytes => lang.tr("read max bytes"),
            ToolLimitField::ReadImageMaxBytes => lang.tr("read image max bytes"),
            ToolLimitField::ReadMaxImagePixels => lang.tr("read image max pixels"),
            ToolLimitField::ReadMaxImageSide => lang.tr("read image max side"),
            ToolLimitField::FindMaxLines => lang.tr("find max lines"),
            ToolLimitField::SearchMaxEntries => lang.tr("search max entries"),
            ToolLimitField::FetchMaxBodyBytes => lang.tr("HTTP max body bytes"),
            ToolLimitField::FetchTimeoutMs => lang.tr("HTTP timeout (ms)"),
            ToolLimitField::McpConnectTimeoutMs => lang.tr("mcp connect timeout (ms)"),
            ToolLimitField::McpCallTimeoutMs => lang.tr("mcp call timeout (ms)"),
        }
    }
}

/// Raw-text working copies of [`ToolLimits`] — parsed on Save so in-progress
/// typing is never clobbered by re-formatting.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToolLimitStrings {
    pub command_timeout_ms: String,
    pub max_command_timeout_ms: String,
    pub head_tail_bytes: String,
    pub max_output_bytes: String,
    pub read_max_lines: String,
    pub read_max_bytes: String,
    pub read_max_image_bytes: String,
    pub read_max_image_pixels: String,
    pub read_max_image_side: String,
    pub find_max_lines: String,
    pub search_max_entries: String,
    pub fetch_max_body_bytes: String,
    pub fetch_timeout_ms: String,
    pub mcp_connect_timeout_ms: String,
    pub mcp_call_timeout_ms: String,
}

impl ToolLimitStrings {
    pub(crate) fn from_limits(limits: &ToolLimits) -> Self {
        Self {
            command_timeout_ms: limits.command_timeout_ms.to_string(),
            max_command_timeout_ms: limits.max_command_timeout_ms.to_string(),
            head_tail_bytes: limits.head_tail_bytes.to_string(),
            max_output_bytes: limits.max_output_bytes.to_string(),
            read_max_lines: limits.read_max_lines.to_string(),
            read_max_bytes: limits.read_max_bytes.to_string(),
            read_max_image_bytes: limits.read_max_image_bytes.to_string(),
            read_max_image_pixels: limits.read_max_image_pixels.to_string(),
            read_max_image_side: limits.read_max_image_side.to_string(),
            find_max_lines: limits.find_max_lines.to_string(),
            search_max_entries: limits.search_max_entries.to_string(),
            fetch_max_body_bytes: limits.fetch_max_body_bytes.to_string(),
            fetch_timeout_ms: limits.fetch_timeout_ms.to_string(),
            mcp_connect_timeout_ms: limits.mcp_connect_timeout_ms.to_string(),
            mcp_call_timeout_ms: limits.mcp_call_timeout_ms.to_string(),
        }
    }

    /// Parse all fields, falling back per-field to the defaults when blank
    /// or unparseable.
    pub(crate) fn to_limits(&self) -> ToolLimits {
        let defaults = ToolLimits::default();
        ToolLimits {
            command_timeout_ms: parse(&self.command_timeout_ms, defaults.command_timeout_ms),
            max_command_timeout_ms: parse(
                &self.max_command_timeout_ms,
                defaults.max_command_timeout_ms,
            ),
            head_tail_bytes: parse(&self.head_tail_bytes, defaults.head_tail_bytes),
            max_output_bytes: parse(&self.max_output_bytes, defaults.max_output_bytes),
            read_max_lines: parse(&self.read_max_lines, defaults.read_max_lines),
            read_max_bytes: parse(&self.read_max_bytes, defaults.read_max_bytes),
            read_max_image_bytes: parse(&self.read_max_image_bytes, defaults.read_max_image_bytes),
            read_max_image_pixels: parse(
                &self.read_max_image_pixels,
                defaults.read_max_image_pixels,
            ),
            read_max_image_side: parse(&self.read_max_image_side, defaults.read_max_image_side),
            find_max_lines: parse(&self.find_max_lines, defaults.find_max_lines),
            search_max_entries: parse(&self.search_max_entries, defaults.search_max_entries),
            fetch_max_body_bytes: parse(&self.fetch_max_body_bytes, defaults.fetch_max_body_bytes),
            fetch_timeout_ms: parse(&self.fetch_timeout_ms, defaults.fetch_timeout_ms),
            mcp_connect_timeout_ms: parse(
                &self.mcp_connect_timeout_ms,
                defaults.mcp_connect_timeout_ms,
            ),
            mcp_call_timeout_ms: parse(&self.mcp_call_timeout_ms, defaults.mcp_call_timeout_ms),
        }
    }

    pub(crate) fn get(&self, field: ToolLimitField) -> &str {
        match field {
            ToolLimitField::CommandTimeoutMs => &self.command_timeout_ms,
            ToolLimitField::MaxCommandTimeoutMs => &self.max_command_timeout_ms,
            ToolLimitField::HeadTailBytes => &self.head_tail_bytes,
            ToolLimitField::MaxOutputBytes => &self.max_output_bytes,
            ToolLimitField::ReadMaxLines => &self.read_max_lines,
            ToolLimitField::ReadMaxBytes => &self.read_max_bytes,
            ToolLimitField::ReadImageMaxBytes => &self.read_max_image_bytes,
            ToolLimitField::ReadMaxImagePixels => &self.read_max_image_pixels,
            ToolLimitField::ReadMaxImageSide => &self.read_max_image_side,
            ToolLimitField::FindMaxLines => &self.find_max_lines,
            ToolLimitField::SearchMaxEntries => &self.search_max_entries,
            ToolLimitField::FetchMaxBodyBytes => &self.fetch_max_body_bytes,
            ToolLimitField::FetchTimeoutMs => &self.fetch_timeout_ms,
            ToolLimitField::McpConnectTimeoutMs => &self.mcp_connect_timeout_ms,
            ToolLimitField::McpCallTimeoutMs => &self.mcp_call_timeout_ms,
        }
    }

    pub(crate) fn get_mut(&mut self, field: ToolLimitField) -> &mut String {
        match field {
            ToolLimitField::CommandTimeoutMs => &mut self.command_timeout_ms,
            ToolLimitField::MaxCommandTimeoutMs => &mut self.max_command_timeout_ms,
            ToolLimitField::HeadTailBytes => &mut self.head_tail_bytes,
            ToolLimitField::MaxOutputBytes => &mut self.max_output_bytes,
            ToolLimitField::ReadMaxLines => &mut self.read_max_lines,
            ToolLimitField::ReadMaxBytes => &mut self.read_max_bytes,
            ToolLimitField::ReadImageMaxBytes => &mut self.read_max_image_bytes,
            ToolLimitField::ReadMaxImagePixels => &mut self.read_max_image_pixels,
            ToolLimitField::ReadMaxImageSide => &mut self.read_max_image_side,
            ToolLimitField::FindMaxLines => &mut self.find_max_lines,
            ToolLimitField::SearchMaxEntries => &mut self.search_max_entries,
            ToolLimitField::FetchMaxBodyBytes => &mut self.fetch_max_body_bytes,
            ToolLimitField::FetchTimeoutMs => &mut self.fetch_timeout_ms,
            ToolLimitField::McpConnectTimeoutMs => &mut self.mcp_connect_timeout_ms,
            ToolLimitField::McpCallTimeoutMs => &mut self.mcp_call_timeout_ms,
        }
    }
}

/// Parse a numeric field: invalid (or 0 unless `allow_zero`) falls back to
/// `default`; `max` clamps the value when given.
pub(super) fn parse_num<T>(s: &str, default: T, max: Option<T>, allow_zero: bool) -> T
where
    T: std::str::FromStr + PartialOrd + From<u8> + Copy,
{
    s.trim()
        .parse()
        .ok()
        .filter(|&v| allow_zero || v > T::from(0))
        .map(|v| match max {
            Some(m) if v > m => m,
            _ => v,
        })
        .unwrap_or(default)
}

/// Parse a positive integer, falling back to `default` when blank or invalid.
fn parse<T>(s: &str, default: T) -> T
where
    T: std::str::FromStr + PartialOrd + From<u8> + Copy,
{
    parse_num(s, default, None, false)
}

/// Handle a Builtin Tools tab event, mutating the working copies.
pub(super) fn update(state: &mut SettingsState, event: BuiltinToolsEvent) {
    match event {
        BuiltinToolsEvent::EditMaxIterations(v) => state.working_max_iterations = v,
        BuiltinToolsEvent::EditTaskMaxConcurrency(v) => state.working_task_max_concurrency = v,
        BuiltinToolsEvent::EditFillRatioThreshold(v) => state.working_fill_ratio_threshold = v,
        BuiltinToolsEvent::EditStreamStallTimeout(v) => state.working_stream_stall_timeout = v,
        BuiltinToolsEvent::ToggleUseSystemProxyLlm(v) => state.working_use_system_proxy_llm = v,
        BuiltinToolsEvent::ToggleUseSystemProxyTools(v) => state.working_use_system_proxy_tools = v,
        BuiltinToolsEvent::EditToolLimit(field, v) => {
            *state.working_tool_limits.get_mut(field) = v;
        }
        BuiltinToolsEvent::TaskModelSelectProvider(tier, id) => {
            if let Some(provider) = state.working_models.providers.get(&id)
                && let Some(model) = provider.models.first()
            {
                let mut cfg = state.working_task_models.get_config(tier).clone();
                cfg.provider_id = id;
                cfg.strict_mode = provider.strict_mode;
                cfg.apply_model(model);
                state.working_task_models.set_config(tier, cfg);
            }
        }
        BuiltinToolsEvent::TaskModelSelectModel(tier, id) => {
            let cfg = state.working_task_models.get_config(tier).clone();
            if let Some(model) = state
                .working_models
                .providers
                .get(&cfg.provider_id)
                .and_then(|p| p.models.iter().find(|m| m.id == id))
            {
                let mut cfg = cfg;
                cfg.apply_model(model);
                state.working_task_models.set_config(tier, cfg);
            }
        }
        BuiltinToolsEvent::TaskModelInherit(tier, inherit) => {
            if inherit {
                state
                    .working_task_models
                    .set_config(tier, ModelConfig::default());
            } else if state.working_task_models.get_config(tier).is_empty() {
                // Pre-fill with the first provider/model so the pickers
                // have a concrete starting point.
                if let Some(provider_id) = state.working_models.providers.keys().next().cloned() {
                    state.update(SettingsEvent::BuiltinTools(
                        BuiltinToolsEvent::TaskModelSelectProvider(tier, provider_id),
                    ));
                }
            }
        }
        BuiltinToolsEvent::SaveBuiltinTools => {
            // Normalize fields to their parsed values, falling back to the defaults.
            let max_iters = state.parsed_max_iterations();
            state.working_max_iterations = max_iters.to_string();
            let max_sub_agents = state.parsed_task_max_concurrency();
            state.working_task_max_concurrency = max_sub_agents.to_string();
            let fill_ratio = state.parsed_fill_ratio_threshold();
            state.working_fill_ratio_threshold = fill_ratio.to_string();
            let stall = state.parsed_stream_stall_timeout();
            state.working_stream_stall_timeout = stall.to_string();
            let limits = state.parsed_tool_limits();
            state.working_tool_limits = ToolLimitStrings::from_limits(&limits);
            state.save_feedback = Some(SettingsTab::BuiltinTools);
        }
    }
}
