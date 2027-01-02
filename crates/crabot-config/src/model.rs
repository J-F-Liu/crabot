//! Persisted model/provider schema and the values shared with the GUI runtime.

use arrayvec::ArrayString;
use chrono::{Datelike, Timelike};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

// ── ModelList ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelList {
    /// All known providers, keyed by `provider_id`.
    pub providers: IndexMap<String, Provider>,
    /// All known model configs, keyed by the config label.
    pub models: IndexMap<String, ModelConfig>,
}

impl ModelList {
    pub fn ensure_valid_label(&self, label: &str) -> String {
        if self.models.contains_key(label) {
            return label.to_owned();
        }
        match self.models.keys().next() {
            Some(label) => label.clone(),
            None if label.is_empty() => "Model".to_owned(),
            None => label.to_owned(),
        }
    }

    /// Label matching `config` exactly (including thinking), else by provider and model id.
    pub fn find_label(&self, config: &ModelConfig) -> Option<String> {
        self.models
            .iter()
            .find(|(_, cfg)| *cfg == config)
            .or_else(|| {
                self.models.iter().find(|(_, cfg)| {
                    cfg.provider_id == config.provider_id && cfg.model_id == config.model_id
                })
            })
            .map(|(label, _)| label.clone())
    }

    pub fn get_config(&self, label: &str) -> Option<&ModelConfig> {
        self.models
            .get(label)
            .or_else(|| self.models.values().next())
    }

    pub fn get_config_mut(&mut self, label: &str) -> Option<&mut ModelConfig> {
        if !label.is_empty() && !self.models.contains_key(label) {
            self.models
                .insert(label.to_string(), ModelConfig::default());
        }
        self.models.get_mut(label)
    }

    pub fn get_provider(&self, label: &str) -> Option<&Provider> {
        let config = self.get_config(label)?;
        self.providers.get(&config.provider_id)
    }

    pub fn get_model(&self, config: &ModelConfig) -> Option<&Model> {
        let provider = self.providers.get(&config.provider_id)?;
        provider
            .models
            .iter()
            .find(|model| model.id == config.model_id)
    }

    /// Whether `config` selects an existing provider/model.
    pub fn is_usable(&self, config: &ModelConfig) -> bool {
        !config.is_empty() && self.get_model(config).is_some()
    }

    /// Whether `label` names a configured model that still resolves.
    pub fn is_usable_label(&self, label: &str) -> bool {
        self.models
            .get(label)
            .is_some_and(|config| self.is_usable(config))
    }

    pub fn get_model_info(&self, config: &ModelConfig) -> Option<ModelInfo> {
        let provider = self.providers.get(&config.provider_id)?;
        let model = provider.models.iter().find(|m| m.id == config.model_id)?;
        Some(ModelInfo {
            base_url: provider.base_url.clone(),
            api_type: provider.api_type.clone(),
            api_key: provider.api_key.clone(),
            auth: provider.auth.clone(),
            headers: provider.headers.clone(),
            extra_body: provider.extra_body.clone(),
            strict: config.strict_mode,
            model_id: model.id.clone(),
            max_tokens: model.max_tokens,
            thinking: model.thinking && config.thinking_level != THINKING_NONE,
            thinking_level: config.thinking_level.clone(),
            vision: model.supports_vision(),
        })
    }

    /// Persist to `~/.crabot/models.ron`.
    ///
    /// Loading lives in [`load_models`], which seeds the bundled
    /// `assets/models.ron` on first boot.
    pub fn save(&self) {
        save_models_to_ron(self);
    }
}

// ── Provider ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Provider {
    pub name: String,
    pub base_url: String,
    pub api_type: String,
    pub auth: String,
    pub api_key: String,
    #[serde(default)]
    pub strict_mode: bool,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Extra request-body JSON merged into every provider payload.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub extra_body: String,
    pub models: Vec<Model>,
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

// ── Model ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub thinking: bool,
    pub thinking_levels: Vec<String>,
    pub input: Vec<String>,
    pub context_window: u32,
    pub max_tokens: u32,
    pub cost: Cost,
    /// All pricing offers (different currencies / providers).
    #[serde(default, skip)]
    pub offers: Vec<Cost>,
}

impl Model {
    pub fn supports_vision(&self) -> bool {
        self.input
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case("image"))
    }
}

impl std::fmt::Display for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name)
    }
}

impl PartialEq for Model {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

// ── ModelConfig / TaskModels ────────────────────────────────────────

/// Thinking picker value that disables thinking.
pub const THINKING_NONE: &str = "none";
/// Thinking-level choice keeping thinking on for a model that offers no levels.
pub const THINKING_DEFAULT: &str = "default";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelConfig {
    pub provider_id: String,
    pub model_id: String,
    pub thinking_level: String,
    #[serde(default)]
    pub context_window: u32,
    #[serde(default)]
    pub strict_mode: bool,
}

impl ModelConfig {
    /// Whether the config selects no provider/model — used to signal
    /// "inherit the parent session's model" in `TaskModels`.
    pub fn is_empty(&self) -> bool {
        self.provider_id.is_empty() || self.model_id.is_empty()
    }

    /// Overlay `model`'s defaults (id, thinking level, context window).
    pub fn apply_model(&mut self, model: &Model) {
        self.model_id = model.id.clone();
        self.thinking_level = model.thinking_levels.first().cloned().unwrap_or_default();
        self.context_window = model.context_window;
    }
}

/// Whether `level` is selectable for `model` (`none` is always valid).
fn thinking_level_offered(level: &str, model: &Model) -> bool {
    if level == THINKING_NONE {
        return true;
    }
    if !model.thinking {
        return false;
    }
    if level.is_empty() {
        return model.thinking_levels.is_empty();
    }
    model.thinking_levels.iter().any(|offered| offered == level)
}

/// Keep `level` when `model` offers it, else fall back to its default level.
pub fn clamp_thinking_level(level: &str, model: &Model) -> String {
    if thinking_level_offered(level, model) {
        return level.to_string();
    }
    if model.thinking {
        model.thinking_levels.first().cloned().unwrap_or_default()
    } else {
        String::new()
    }
}

/// Selectable thinking-level choice ids for `model`: `none` always, then its
/// levels, or `default` for a thinking model without explicit levels.
pub fn thinking_choices(model: Option<&Model>) -> Vec<String> {
    let mut choices = vec![THINKING_NONE.to_string()];
    if let Some(model) = model.filter(|model| model.thinking) {
        if model.thinking_levels.is_empty() {
            choices.push(THINKING_DEFAULT.to_string());
        } else {
            choices.extend(
                model
                    .thinking_levels
                    .iter()
                    .filter(|level| *level != THINKING_NONE)
                    .cloned(),
            );
        }
    }
    choices
}

/// Choice id matching the stored `thinking_level`, clamped to what `model` offers.
pub fn thinking_choice(thinking_level: &str, model: Option<&Model>) -> String {
    let Some(model) = model.filter(|model| model.thinking) else {
        return THINKING_NONE.to_string();
    };
    let level = clamp_thinking_level(thinking_level, model);
    if level == THINKING_NONE {
        THINKING_NONE.to_string()
    } else if level.is_empty() {
        THINKING_DEFAULT.to_string()
    } else {
        level
    }
}

/// Stored `thinking_level` for a choice id; `None` when `model` does not offer it.
pub fn thinking_level_for_choice(choice: &str, model: Option<&Model>) -> Option<String> {
    if !thinking_choices(model).iter().any(|item| item == choice) {
        return None;
    }
    Some(if choice == THINKING_DEFAULT {
        String::new()
    } else {
        choice.to_string()
    })
}

/// Model-config label plus per-session request overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// Model-config label in [`ModelList::models`].
    pub label: String,
    /// Thinking level; `none` disables thinking, empty uses the model default.
    pub thinking_level: String,
    /// Strict tool-parameter schemas.
    pub strict_mode: bool,
}

impl ModelChoice {
    /// Build a choice from explicit values, clamping the thinking level.
    pub fn new(models: &ModelList, label: &str, thinking_level: String, strict_mode: bool) -> Self {
        let mut choice = Self {
            label: label.to_string(),
            thinking_level,
            strict_mode,
        };
        choice.sanitize(models);
        choice
    }

    /// Build a choice from the label's persisted preset.
    pub fn from_label(models: &ModelList, label: &str) -> Self {
        let (thinking_level, strict_mode) = models
            .get_config(label)
            .map(|c| (c.thinking_level.clone(), c.strict_mode))
            .unwrap_or_default();
        Self::new(models, label, thinking_level, strict_mode)
    }

    /// Build a choice from an existing request config.
    pub fn from_config(models: &ModelList, label: &str, cfg: &ModelConfig) -> Self {
        let thinking_level = models
            .get_model(cfg)
            .map(|model| clamp_thinking_level(&cfg.thinking_level, model))
            .unwrap_or_else(|| cfg.thinking_level.clone());
        Self {
            label: label.to_string(),
            thinking_level,
            strict_mode: cfg.strict_mode,
        }
    }

    /// Resolve to the request config, overlaying the choice on the label preset.
    pub fn resolve(&self, models: &ModelList) -> Option<ModelConfig> {
        let mut cfg = models.get_config(&self.label)?.clone();
        cfg.thinking_level.clone_from(&self.thinking_level);
        cfg.strict_mode = self.strict_mode;
        if let Some(model) = models.get_model(&cfg) {
            cfg.thinking_level = clamp_thinking_level(&cfg.thinking_level, model);
        }
        Some(cfg)
    }

    /// Clamp the thinking level to one the selected model offers.
    pub fn sanitize(&mut self, models: &ModelList) {
        if let Some(cfg) = self.resolve(models) {
            self.thinking_level = cfg.thinking_level;
        }
    }
}

/// Difficulty tiers for the `task` tool, each mapped to a [`TaskModels`] entry.
/// Defined with the tool's schema; re-exported for the model configuration.
pub use crabot_tools::TaskTier;

/// Sub-agent models for the `task` tool, one per tier; an empty config inherits
/// the parent session's model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskModels {
    pub easy: ModelConfig,
    pub hard: ModelConfig,
}

impl TaskModels {
    /// The configured model for a tier.
    pub fn get_config(&self, tier: TaskTier) -> &ModelConfig {
        match tier {
            TaskTier::Easy => &self.easy,
            TaskTier::Hard => &self.hard,
        }
    }

    /// Set the model config for a difficulty tier.
    pub fn set_config(&mut self, tier: TaskTier, config: ModelConfig) {
        match tier {
            TaskTier::Easy => self.easy = config,
            TaskTier::Hard => self.hard = config,
        }
    }
}

/// Resolved connection/runtime info for one configured model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub base_url: String,
    pub api_type: String,
    pub api_key: String,
    /// `apiKey` (send the key) or `none` (no auth); other values fall back to genai.
    pub auth: String,
    pub headers: BTreeMap<String, String>,
    /// Provider-specific request-body JSON, merged by genai's `extra_body`.
    pub extra_body: String,
    pub strict: bool,
    pub model_id: String,
    /// Output token cap; 0 means unset (provider/genai default applies).
    pub max_tokens: u32,
    pub thinking: bool,
    pub thinking_level: String,
    /// Whether the model accepts image input (from its input modalities).
    pub vision: bool,
}

// ── Cost / TokenAmount ──────────────────────────────────────────────

pub type Currency = ArrayString<8>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    #[serde(default)]
    pub currency: Currency,
    /// Double cost during Beijing-time peak hours (09:00–12:00, 14:00–18:00).
    #[serde(default, skip_serializing_if = "is_false")]
    pub double_on_peak_hour: bool,
    /// Offer source (e.g. "openrouter", "litellm", "bailian").
    #[serde(default, skip)]
    pub source: String,
}

impl Cost {
    /// Calculate cost breakdown from token usage.
    /// Prices are per million tokens; token counts are raw integers.
    pub fn calculate(&self, tokens: &TokenAmount) -> f64 {
        let input_cost = tokens.input as f64 / 1_000_000.0 * self.input;
        let cached_read_cost = tokens.cache_read as f64 / 1_000_000.0 * self.cache_read;
        let cache_write_cost = tokens.cache_write as f64 / 1_000_000.0 * self.cache_write;
        let output_cost = tokens.output as f64 / 1_000_000.0 * self.output;
        let mut total = input_cost + cached_read_cost + cache_write_cost + output_cost;
        if self.double_on_peak_hour && is_beijing_peak_hour() {
            total *= 2.0;
        }
        total
    }
}

/// Accumulated token counts for a session or single response.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct TokenAmount {
    /// total input tokens (cached + uncached + cache-write)
    pub prompt: i32,
    /// fresh input tokens
    pub input: i32,
    pub output: i32,
    /// Thinking tokens included in `output`; displayed separately, not billed twice.
    #[serde(default)]
    pub reasoning: i32,
    pub cache_read: i32,
    #[serde(default)]
    pub cache_write: i32,
}

impl TokenAmount {
    /// Extract token counts from a `genai::chat::Usage`.
    pub fn from_genai(usage: &genai::chat::Usage) -> Self {
        let prompt_details = usage.prompt_tokens_details.as_ref();
        let cache_read = prompt_details.and_then(|d| d.cached_tokens).unwrap_or(0);
        let cache_write = prompt_details
            .and_then(|d| d.cache_creation_tokens)
            .unwrap_or(0);
        let prompt = usage.prompt_tokens.unwrap_or(0);
        let input = (prompt - cache_read - cache_write).max(0);
        let reasoning = usage
            .completion_tokens_details
            .as_ref()
            .and_then(|d| d.reasoning_tokens)
            .unwrap_or(0);
        Self {
            prompt,
            input,
            reasoning,
            cache_read,
            cache_write,
            output: usage.completion_tokens.unwrap_or(0),
        }
    }
    /// Estimated next-turn context use: last prompt plus latest output.
    pub fn context_fill_ratio(&self, context_window_size: u32) -> f32 {
        (self.prompt + self.output) as f32 * 100.0 / context_window_size as f32
    }
    /// Accumulate `incoming` into `self` in place.
    pub fn accumulate(&mut self, incoming: &TokenAmount) {
        self.prompt = incoming.prompt;
        self.input += incoming.input;
        self.reasoning += incoming.reasoning;
        self.cache_read += incoming.cache_read;
        self.cache_write += incoming.cache_write;
        self.output += incoming.output;
    }
}

/// Map common ISO 4217 currency codes to their symbols.
pub fn currency_symbol(currency: &str) -> &str {
    match currency {
        "USD" => "$",
        "CNY" => "¥",
        "EUR" => "€",
        "GBP" => "£",
        other => other,
    }
}

/// Peak hours in Beijing time (UTC+8): Mon–Fri 09:00–12:00 and 14:00–18:00.
fn is_beijing_peak_hour() -> bool {
    let beijing = chrono::Utc::now() + chrono::Duration::hours(8);
    // Weekday only: Mon = 0 … Fri = 4; Sat/Sun are always off-peak.
    beijing.weekday().num_days_from_monday() < 5
        && matches!(beijing.hour(), 9 | 10 | 11 | 14 | 15 | 16 | 17)
}

/// True when the field equals the default (`false`) and can be omitted from output.
fn is_false(value: &bool) -> bool {
    !*value
}

// ── RON save ────────────────────────────────────────────────────────

fn models_ron_path() -> PathBuf {
    crabot_tools::setup::config_dir().join("models.ron")
}

fn save_models_to_ron(list: &ModelList) {
    let path = models_ron_path();
    if let Err(e) = crabot_tools::atomic::save_ron(&path, list, ron::ser::PrettyConfig::default()) {
        tracing::error!(path = %path.display(), "failed to save models.ron: {e}");
    }
}

// ── Runtime helpers ────────────────────────────────────────────────

/// Load providers from `~/.crabot/models.ron`, seeding bundled defaults on
/// first boot or when the file is unreadable.
pub fn load_models() -> ModelList {
    let path = models_ron_path();
    if let Some(models) = crabot_tools::atomic::load_ron(&path) {
        return models;
    }
    let defaults = include_str!("../assets/models.ron");
    if let Err(e) = crabot_tools::atomic::write_atomic(&path, defaults.as_bytes()) {
        tracing::warn!(path = %path.display(), "failed to seed default models.ron: {e}");
    }
    ron::from_str(defaults).unwrap_or_default()
}

/// If `api_key` is an environment variable name, resolve it to the actual value.
/// Otherwise return the literal string as-is.
pub fn resolve_api_key(api_key: &str) -> String {
    std::env::var(api_key).unwrap_or_else(|_| api_key.to_string())
}

/// Fetch available model IDs from a provider's `/models` endpoint.
pub async fn fetch_available_models(
    base_url: &str,
    api_key: &str,
    user_agent: &str,
) -> Result<Vec<String>, String> {
    let api_key = resolve_api_key(api_key);
    let url = if base_url.ends_with('/') {
        format!("{}models", base_url)
    } else {
        format!("{}/models", base_url)
    };
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    let resp = client
        .get(&url)
        .header("Content-Type", "application/json")
        .bearer_auth(&api_key)
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;
    if !status.is_success() {
        let detail = body.chars().take(200).collect::<String>();
        return Err(format!("HTTP {status}: {detail}"));
    }
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Invalid JSON: {e}"))?;
    let models = json["data"]
        .as_array()
        .ok_or_else(|| "Invalid response format: missing 'data' array".to_string())?;
    let ids: Vec<String> = models
        .iter()
        .filter_map(|m| m["id"].as_str().map(String::from))
        .collect();
    Ok(ids)
}
