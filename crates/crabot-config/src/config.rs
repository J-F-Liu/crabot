//! Read-only validation of the RON configuration files under `~/.crabot`.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use http::{HeaderName, HeaderValue};
use serde::de::DeserializeOwned;

use crabot_tools::custom::ToolList;
use crabot_tools::mcp::{McpList, McpServer, McpTransport};
use crabot_tools::{BUILTIN_NAMES, ensure_http_url};

use crate::model::{ModelConfig, ModelList, THINKING_NONE, TaskTier};
use crate::settings::Settings;

const SETTINGS_FILE: &str = "settings.ron";
const MODELS_FILE: &str = "models.ron";
const TOOLS_FILE: &str = "tools.ron";
const MCP_FILE: &str = "mcp.ron";

/// Configuration files checked by [`validate_config_dir`].
pub const CONFIG_FILES: [&str; 4] = [SETTINGS_FILE, MODELS_FILE, TOOLS_FILE, MCP_FILE];

/// Outcome of [`validate_config_dir`].
#[derive(Debug, Default)]
pub struct Report {
    /// Problems that make Crabot reject a file or silently ignore part of it.
    pub errors: Vec<String>,
    /// Files that do not exist yet; Crabot seeds the bundled defaults instead.
    pub missing: Vec<PathBuf>,
    /// Findings Crabot tolerates, but the user probably wants to fix.
    pub warnings: Vec<String>,
}

impl Report {
    /// Whether every existing file loads as intended.
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// Record an error prefixed with `path`.
    fn error(&mut self, path: &Path, message: impl Into<String>) {
        self.errors
            .push(format!("{}: {}", path.display(), message.into()));
    }

    /// Record a warning prefixed with `path`.
    fn warn(&mut self, path: &Path, message: impl Into<String>) {
        self.warnings
            .push(format!("{}: {}", path.display(), message.into()));
    }
}

/// Check every configuration file in `dir` without modifying it.
///
/// A missing file is not an error: Crabot seeds the bundled defaults on first
/// launch, so it is listed in [`Report::missing`] instead.
pub fn validate_config_dir(dir: &Path) -> Report {
    let settings_path = dir.join(SETTINGS_FILE);
    let models_path = dir.join(MODELS_FILE);
    let tools_path = dir.join(TOOLS_FILE);
    let mcp_path = dir.join(MCP_FILE);
    let mut report = Report::default();

    let settings = read_ron::<Settings>(&settings_path, &mut report);
    let models = read_ron::<ModelList>(&models_path, &mut report);
    let tools = read_ron::<ToolList>(&tools_path, &mut report);
    let mcp = read_ron::<McpList>(&mcp_path, &mut report);

    if let Some(tools) = &tools {
        check_tools(tools, &tools_path, &mut report);
    }
    if let Some(mcp) = &mcp {
        check_mcp(mcp, &mcp_path, &mut report);
    }
    if let Some(models) = &models {
        check_models(models, &models_path, &mut report);
        if let Some(settings) = &settings {
            check_model_selection(settings, models, &settings_path, &mut report);
        }
    }
    if let Some(settings) = &settings {
        check_prompt_files(settings, dir, &settings_path, &mut report);
    }

    report
}

/// Read and deserialize one RON file, recording missing files separately.
fn read_ron<T: DeserializeOwned>(path: &Path, report: &mut Report) -> Option<T> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            report.missing.push(path.to_path_buf());
            return None;
        }
        Err(error) => {
            report.error(path, format!("cannot read: {error}"));
            return None;
        }
    };
    match parse_ron::<T>(&text) {
        Ok((value, ignored)) => {
            report_ignored(path, ignored, report);
            Some(value)
        }
        Err((error, ignored)) => {
            report_ignored(path, ignored, report);
            report.error(path, format!("invalid RON: {error}"));
            None
        }
    }
}

/// Record the fields serde ignored; a typo here is almost always a mistake.
fn report_ignored(path: &Path, ignored: Vec<String>, report: &mut Report) {
    for field in ignored {
        if is_legacy_model_thinking(&field) {
            continue;
        }
        report.error(path, format!("unknown field '{field}' (Crabot ignores it)"));
    }
}

/// Legacy `ModelConfig.thinking` bool, superseded by `thinking_level`.
fn is_legacy_model_thinking(field: &str) -> bool {
    if field == "task_models.easy.thinking" || field == "task_models.hard.thinking" {
        return true;
    }
    field.starts_with("models.") && field.ends_with(".thinking")
}

/// Deserialize RON text with the same default options as
/// [`crabot_tools::atomic::load_ron`], returning the value and the fields serde
/// ignored (also on failure, so a typo in a required field is reported next
/// to the missing-field error).
fn parse_ron<T: DeserializeOwned>(text: &str) -> Result<(T, Vec<String>), (String, Vec<String>)> {
    let mut deserializer =
        ron::Deserializer::from_str(text).map_err(|error| (error.to_string(), Vec::new()))?;
    let mut ignored = Vec::new();
    let result =
        serde_ignored::deserialize(&mut deserializer, |path| ignored.push(path.to_string()))
            .and_then(|value| deserializer.end().map(|()| value));
    match result {
        Ok(value) => Ok((value, ignored)),
        Err(error) => Err((deserializer.span_error(error).to_string(), ignored)),
    }
}

/// Validate custom tools: templates, unique names, and built-in shadowing.
fn check_tools(tools: &ToolList, path: &Path, report: &mut Report) {
    let mut names = HashSet::new();
    for tool in &tools.custom_tools {
        if let Err(error) = tool.validate() {
            report.error(path, error);
        }
        if tool.name.trim().is_empty() {
            continue;
        }
        if !names.insert(tool.name.as_str()) {
            report.error(path, format!("duplicate custom tool name '{}'", tool.name));
        }
        if BUILTIN_NAMES.contains(&tool.name.as_str()) {
            report.warn(
                path,
                format!(
                    "custom tool '{}' shadows a built-in tool and will be ignored",
                    tool.name
                ),
            );
        }
    }
}

/// Validate MCP servers: names, transports, and HTTP headers.
fn check_mcp(mcp: &McpList, path: &Path, report: &mut Report) {
    let mut names = HashSet::new();
    for server in &mcp.servers {
        let name = server.name.trim();
        if name.is_empty() {
            report.error(path, "MCP server has an empty name");
        } else if !names.insert(name) {
            report.error(path, format!("duplicate MCP server name '{name}'"));
        }
        if !server.transport.has_target() {
            report.error(path, format!("MCP server '{name}' has no command or URL"));
        } else if let Some(error) = mcp_target_error(server) {
            report.error(path, format!("MCP server '{name}' has {error}"));
        }
        if let McpTransport::Http { headers, .. } = &server.transport {
            for (header, value) in headers {
                if let Err(error) = HeaderName::from_bytes(header.as_bytes()) {
                    report.error(
                        path,
                        format!(
                            "MCP server '{name}' has an invalid header name '{header}': {error}"
                        ),
                    );
                }
                if let Err(error) = HeaderValue::from_str(value) {
                    report.error(
                        path,
                        format!("MCP server '{name}' has an invalid value for header '{header}': {error}"),
                    );
                }
            }
        }
    }
}

/// Why a present transport target is unusable: an invalid shell-style command
/// line or a URL that is unparseable or not HTTP(S).
fn mcp_target_error(server: &McpServer) -> Option<String> {
    match &server.transport {
        McpTransport::Stdio { cmd, .. } => shell_words::split(cmd)
            .err()
            .map(|error| format!("an invalid command: {error}")),
        McpTransport::Http { url, .. } => match reqwest::Url::parse(url) {
            Err(error) => Some(format!("an invalid URL: {error}")),
            Ok(url) => ensure_http_url(&url)
                .err()
                .map(|error| format!("an unusable URL: {error}")),
        },
    }
}

/// Validate provider model ids and every configured model's references.
fn check_models(models: &ModelList, path: &Path, report: &mut Report) {
    for (provider_id, provider) in &models.providers {
        let mut ids = HashSet::new();
        for model in &provider.models {
            if model.id.trim().is_empty() {
                report.error(
                    path,
                    format!("provider '{provider_id}' has a model with an empty id"),
                );
            } else if !ids.insert(model.id.as_str()) {
                report.error(
                    path,
                    format!(
                        "provider '{provider_id}' has duplicate model id '{}'",
                        model.id
                    ),
                );
            }
        }
    }

    for (label, config) in &models.models {
        if !config.is_empty() {
            check_model_config(config, &format!("model '{label}'"), models, path, report);
        }
    }
}

/// Validate the model selections stored in `settings.ron`.
fn check_model_selection(
    settings: &Settings,
    models: &ModelList,
    path: &Path,
    report: &mut Report,
) {
    if !settings.selected_model.is_empty() && !models.models.contains_key(&settings.selected_model)
    {
        report.warn(
            path,
            format!(
                "selected_model '{}' is not a model label; Crabot selects the first model",
                settings.selected_model
            ),
        );
    }
    for tier in TaskTier::ALL {
        let config = settings.task_models.get_config(tier);
        if !config.is_empty() {
            check_model_config(
                config,
                &format!("{} task model", tier.name()),
                models,
                path,
                report,
            );
        }
    }
}

/// Verify one model selection resolves to a provider and model, and its
/// thinking level is supported.
fn check_model_config(
    config: &ModelConfig,
    what: &str,
    models: &ModelList,
    path: &Path,
    report: &mut Report,
) {
    let Some(provider) = models.providers.get(&config.provider_id) else {
        report.error(
            path,
            format!(
                "{what} references unknown provider '{}'",
                config.provider_id
            ),
        );
        return;
    };
    let Some(model) = provider
        .models
        .iter()
        .find(|model| model.id == config.model_id)
    else {
        report.error(
            path,
            format!(
                "{what} references unknown model '{}' in provider '{}'",
                config.model_id, config.provider_id
            ),
        );
        return;
    };
    let level = config.thinking_level.as_str();
    if !level.is_empty() && !thinking_level_supported(level, &model.thinking_levels) {
        let supported = if model.thinking_levels.is_empty() {
            THINKING_NONE.to_string()
        } else {
            model.thinking_levels.join(", ")
        };
        report.error(
            path,
            format!(
                "{what} uses thinking level '{level}', but model '{}' supports [{supported}]",
                model.id
            ),
        );
    }
}

/// Whether `level` is `none` (the picker's "thinking off" value) or one of
/// `supported`, matched case-insensitively like the runtime.
fn thinking_level_supported(level: &str, supported: &[String]) -> bool {
    level.eq_ignore_ascii_case(THINKING_NONE)
        || supported
            .iter()
            .any(|supported| supported.eq_ignore_ascii_case(level))
}

/// Warn when a selected preamble or skill file no longer exists.
fn check_prompt_files(settings: &Settings, dir: &Path, path: &Path, report: &mut Report) {
    let files = std::iter::once(("preamble", "preamble", &settings.selected_preamble)).chain(
        settings
            .selected_skills
            .iter()
            .map(|skill| ("skill", "skills", skill)),
    );
    for (kind, dir_name, name) in files {
        let file = dir.join(dir_name).join(format!("{name}.md"));
        if !name.is_empty() && !file.is_file() {
            report.warn(
                path,
                format!("selected {kind} '{name}' has no file {}", file.display()),
            );
        }
    }
}
