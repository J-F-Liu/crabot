//! Overall prompt settings and assembly: joins the enabled sections into one
//! system prompt, falling back to a minimal default when none contributes.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::system;
use crate::tools::ToolRegistry;

// Keep the legacy `prompt::*` paths working for callers of the moved helpers.
pub use crate::system::{
    AGENTS_MD, DATE, FilepathEntry, PREAMBLE, SKILLS, WORKSPACE, WORKSPACE_TREE, current_date,
    load_agents_md, load_prompt_file, load_prompt_files,
};

/// Minimal prompt used when no section contributes any text.
const DEFAULT_PROMPT: &str = "You are a helpful software engineer assistant.";

/// How a client-provided system prompt combines with crabot's default prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemPromptMode {
    /// Add the client text after crabot's composed default prompt.
    Append,
    /// Replace crabot's composed default prompt with the client text.
    Override,
}

/// Client-provided system instructions attached to a session (ACP `systemPrompt`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPromptSpec {
    pub mode: SystemPromptMode,
    pub content: String,
}

impl SystemPromptSpec {
    /// Resolve the session's system prompt, calling `default` only when needed.
    pub fn resolve(&self, default: impl FnOnce() -> String) -> String {
        match self.mode {
            SystemPromptMode::Override => self.content.clone(),
            SystemPromptMode::Append => {
                let mut prompt = default();
                append_section(&mut prompt, &self.content);
                prompt
            }
        }
    }
}

/// Resolve the client-provided prompt over the default, if the session carries one.
pub fn resolve_system_prompt(
    spec: Option<&SystemPromptSpec>,
    default: impl FnOnce() -> String,
) -> String {
    match spec {
        Some(spec) => spec.resolve(default),
        None => default(),
    }
}

/// Append `content` as a trailing section after a blank line.
fn append_section(prompt: &mut String, content: &str) {
    if content.trim().is_empty() {
        return;
    }
    if !prompt.is_empty() && !prompt.ends_with("\n\n") {
        if !prompt.ends_with('\n') {
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    prompt.push_str(content);
}

/// Prompt-section settings consumed by [`build`] and [`compose`].
#[derive(Debug, Clone, Copy)]
pub struct PromptSettings<'a> {
    /// Preamble file name picked in the prompt options.
    pub selected_preamble: &'a str,
    /// Whether the preamble section joins the system prompt.
    pub preamble_enabled: bool,
    /// Whether the selected skills join the system prompt.
    pub skills_enabled: bool,
    /// Skill file names picked for this session, in selection order.
    pub selected_skills: &'a [String],
    /// Whether the workspace line joins the system prompt.
    pub workspace_enabled: bool,
    /// Workspace picked for this session.
    pub workspace: &'a Path,
    /// AGENTS.md content of `workspace` when the options were built.
    pub agents_md: &'a str,
    /// Whether the workspace's AGENTS.md joins the system prompt.
    pub agents_md_enabled: bool,
    /// Whether the current date joins the system prompt.
    pub date_enabled: bool,
    /// Whether the work mode section joins the system prompt.
    pub workmode_enabled: bool,
    /// Enabled MCP servers (connections themselves are shared).
    pub enabled_mcp_servers: &'a HashSet<String>,
}

/// Build the prompt for `settings`, reading the selected preamble and skills.
pub fn build(
    settings: &PromptSettings<'_>,
    preamble_options: &[FilepathEntry],
    skills_options: &[FilepathEntry],
    date: &str,
    registry: &ToolRegistry,
) -> String {
    let preamble = settings
        .preamble_enabled
        .then(|| system::load_prompt_file(preamble_options, settings.selected_preamble));
    compose(
        settings,
        preamble.as_deref(),
        skills_options,
        date,
        registry,
    )
}

/// Like [`build`], but with a caller-provided preamble (`None` omits it).
///
/// Every section can be disabled or empty, so the result always carries at
/// least [`DEFAULT_PROMPT`].
pub fn compose(
    settings: &PromptSettings<'_>,
    preamble: Option<&str>,
    skills_options: &[FilepathEntry],
    date: &str,
    registry: &ToolRegistry,
) -> String {
    let mut prompt = String::new();
    if let Some(content) = preamble {
        push_section(&mut prompt, content);
    }
    if settings.workmode_enabled {
        push_section(&mut prompt, crate::user::workmode_instructions());
    }
    if settings.skills_enabled {
        push_section(
            &mut prompt,
            &system::load_prompt_files(skills_options, settings.selected_skills),
        );
    }
    // Enabled MCP servers inject their usage guidance into the prompt.
    for server in &registry.mcp_servers {
        if settings.enabled_mcp_servers.contains(&server.name) {
            push_section(&mut prompt, &server.prompt);
        }
    }
    if settings.workspace_enabled
        && let Some(line) = system::workspace_line(settings.workspace)
    {
        push_section(&mut prompt, &line);
    }
    if settings.agents_md_enabled {
        push_section(&mut prompt, settings.agents_md);
    }
    if settings.date_enabled
        && let Some(line) = system::date_line(date)
    {
        push_section(&mut prompt, &line);
    }
    with_default(prompt)
}

/// Replace a blank composition with [`DEFAULT_PROMPT`], so no request carries
/// an empty system prompt.
fn with_default(prompt: String) -> String {
    if prompt.trim().is_empty() {
        DEFAULT_PROMPT.to_string()
    } else {
        prompt
    }
}

/// Append `content` plus a newline unless it is empty.
fn push_section(prompt: &mut String, content: &str) {
    if !content.is_empty() {
        prompt.push_str(content);
        prompt.push('\n');
    }
}
