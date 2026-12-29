//! System prompt assembly, section identifiers, and prompt file options.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::tools::{ToolRegistry, convert_path_to_unix_style};

/// Minimal prompt used when no section contributes any text.
const DEFAULT_PROMPT: &str = "You are a helpful software engineer assistant.";

pub const PREAMBLE: &str = "Preamble";
pub const SKILLS: &str = "Skills";
pub const WORKSPACE: &str = "Workspace";
pub const AGENTS_MD: &str = "AGENTS.md";
pub const WORKSPACE_TREE: &str = "Workspace tree";
pub const DATE: &str = "Date";

/// A picker entry for a workspace or a markdown file section (preamble / skill).
#[derive(Debug, Clone)]
pub struct FilepathEntry {
    pub display: String,
    pub path: PathBuf,
}

impl std::fmt::Display for FilepathEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display)
    }
}

impl PartialEq for FilepathEntry {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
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
        .then(|| load_prompt_file(preamble_options, settings.selected_preamble));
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
        push_section(&mut prompt, include_str!("../assets/workmode.md"));
    }
    if settings.skills_enabled {
        push_section(
            &mut prompt,
            &load_prompt_files(skills_options, settings.selected_skills),
        );
    }
    // Enabled MCP servers inject their usage guidance into the prompt.
    for server in &registry.mcp_servers {
        if settings.enabled_mcp_servers.contains(&server.name) {
            push_section(&mut prompt, &server.prompt);
        }
    }
    if settings.workspace_enabled && settings.workspace.is_dir() {
        let path = convert_path_to_unix_style(settings.workspace);
        push_section(&mut prompt, &format!("Current Workspace: {path}"));
    }
    if settings.agents_md_enabled {
        push_section(&mut prompt, settings.agents_md);
    }
    if settings.date_enabled && !date.is_empty() {
        push_section(&mut prompt, &format!("Current Date: {date}"));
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

/// Today's local date in the format shown in the Date field.
pub fn current_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Read `AGENTS.md` from the workspace root, returning (exists, content).
pub fn load_agents_md(workspace: &Path) -> (bool, String) {
    if !workspace.as_os_str().is_empty() {
        let path = workspace.join("AGENTS.md");
        if path.is_file() {
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            return (true, content);
        }
    }
    (false, String::new())
}

/// Read a prompt file from disk by looking up the display name in the options.
/// Missing files or empty selections yield an empty string.
pub fn load_prompt_file(options: &[FilepathEntry], selected: &str) -> String {
    options
        .iter()
        .find(|e| e.display == selected)
        .and_then(|e| {
            std::fs::read_to_string(&e.path)
                .inspect_err(|err| {
                    tracing::warn!("Failed to read prompt file {}: {err}", e.path.display());
                })
                .ok()
        })
        .unwrap_or_default()
}

/// Read each selected file in order, separating non-empty contents by a blank line.
pub fn load_prompt_files(options: &[FilepathEntry], selected: &[String]) -> String {
    let mut joined = String::new();
    for name in selected {
        let content = load_prompt_file(options, name);
        if content.is_empty() {
            continue;
        }
        if !joined.is_empty() {
            if joined.ends_with('\n') {
                joined.push('\n');
            } else {
                joined.push_str("\n\n");
            }
        }
        joined.push_str(&content);
    }
    joined
}
