//! System prompt assembly, section identifiers, and prompt file options.

use std::path::{Path, PathBuf};

use crabot::tools::ToolRegistry;

use crate::app::task::AppTask;
use crate::app::{App, ConversationEvent, Message, PromptOptions, PromptWorkspaceState};

/// Minimal prompt used when no section contributes any text.
const DEFAULT_PROMPT: &str = "You are a helpful software engineer assistant.";

pub(crate) const PREAMBLE: &str = "Preamble";
pub(crate) const SKILLS: &str = "Skills";
pub(crate) const WORKSPACE: &str = "Workspace";
pub(crate) const AGENTS_MD: &str = "AGENTS.md";
pub(crate) const WORKSPACE_TREE: &str = "Workspace tree";
pub(crate) const DATE: &str = "Date";

/// A picker entry for a workspace or a markdown file section (preamble / skill).
#[derive(Debug, Clone)]
pub(crate) struct FilepathEntry {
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

/// Build the prompt for `options`, reading the selected preamble and skills.
pub(crate) fn build(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    registry: &ToolRegistry,
) -> String {
    let preamble = options
        .preamble_enabled
        .then(|| load_prompt_file(&state.preamble_options, &options.selected_preamble));
    compose(state, options, preamble.as_deref(), registry)
}

/// Like [`build`], but with a caller-provided preamble (`None` omits it).
///
/// Every section can be disabled or empty, so the result always carries at
/// least [`DEFAULT_PROMPT`].
pub(crate) fn compose(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    preamble: Option<&str>,
    registry: &ToolRegistry,
) -> String {
    let mut prompt = String::new();
    if let Some(content) = preamble {
        push_section(&mut prompt, content);
    }
    if options.workmode_enabled
        && let Some(contents) = crabot::setup::ASSETS
            .get_file("workmode.md")
            .and_then(|file| file.contents_utf8())
    {
        push_section(&mut prompt, contents);
    }
    if options.skills_enabled {
        push_section(
            &mut prompt,
            &load_prompt_files(&state.skills_options, &options.selected_skills),
        );
    }
    // Enabled MCP servers inject their usage guidance into the prompt.
    for server in &registry.mcp_servers {
        if options.enabled_mcp_servers.contains(&server.name) {
            push_section(&mut prompt, &server.prompt);
        }
    }
    if options.workspace_enabled && options.workspace.is_dir() {
        let path = crabot::tools::convert_path_to_unix_style(&options.workspace);
        push_section(&mut prompt, &format!("Current Workspace: {path}"));
    }
    if options.agents_md_enabled {
        push_section(&mut prompt, &options.agents_md);
    }
    if options.date_enabled && !state.date.1.is_empty() {
        push_section(&mut prompt, &format!("Current Date: {}", state.date.1));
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
pub(crate) fn current_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Refresh the Date field after a date rollover.
pub(crate) fn refresh_date(app: &mut App) {
    let today = current_date();
    if app.prompt.date.1 != today {
        app.prompt.date.1 = today;
    }
}

/// Read `AGENTS.md` from the workspace root, returning (exists, content).
pub(crate) fn load_agents_md(workspace: &Path) -> (bool, String) {
    if !workspace.as_os_str().is_empty() {
        let path = workspace.join("AGENTS.md");
        if path.is_file() {
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            return (true, content);
        }
    }
    (false, String::new())
}

/// Result of an off-thread workspace scan: AGENTS.md presence and content.
#[derive(Debug, Clone)]
pub(crate) struct WorkspaceScan {
    pub(crate) workspace: PathBuf,
    pub(crate) agents_md_exists: bool,
    pub(crate) agents_md_content: String,
    /// When set (workspace switch), AGENTS.md is enabled only while the file
    /// exists; `None` (tab restore) leaves the toggle to the caller.
    pub(crate) agents_md_preferred: Option<bool>,
}

/// Scan AGENTS.md off the UI thread; the result is applied to the prompt
/// state via `WorkspaceContentReady` when it lands.
pub(crate) fn scan_workspace_content(
    workspace: PathBuf,
    agents_md_preferred: Option<bool>,
) -> AppTask {
    AppTask::perform(
        async move {
            let path = workspace.clone();
            let (agents_md_exists, agents_md_content) =
                tokio::task::spawn_blocking(move || load_agents_md(&path))
                    .await
                    .unwrap_or_default();
            WorkspaceScan {
                workspace,
                agents_md_exists,
                agents_md_content,
                agents_md_preferred,
            }
        },
        |scan| Message::Conversation(ConversationEvent::WorkspaceContentReady(Box::new(scan))),
    )
}

/// Build picker options for a prompt file directory (preamble / skills).
/// Each entry's display name is the file stem (extension omitted).
pub(crate) fn build_md_file_options(subdir: &str) -> Vec<FilepathEntry> {
    let dir = crabot::setup::config_dir().join(subdir);
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "md") {
                let display = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown")
                    .to_string();
                entries.push(FilepathEntry { display, path });
            }
        }
    }
    // `read_dir` order is unspecified; sort so rescans keep the menu stable.
    entries.sort_by(|a, b| a.display.cmp(&b.display));
    entries
}

/// Display label for a workspace path: the folder name, or "unknown".
pub(crate) fn workspace_display(path: &Path) -> String {
    crabot::workspace::folder_name(path).unwrap_or_else(|| "unknown".to_string())
}

pub(crate) fn build_workspace_options(recent: &[(PathBuf, bool)]) -> Vec<FilepathEntry> {
    use std::collections::HashMap;

    let mut entries: Vec<FilepathEntry> = recent
        .iter()
        .map(|(path, _)| FilepathEntry {
            display: workspace_display(path),
            path: path.clone(),
        })
        .collect();

    // Disambiguate duplicate folder names by prepending parent
    let mut counts: HashMap<String, usize> = HashMap::new();
    for e in &entries {
        *counts.entry(e.display.clone()).or_default() += 1;
    }
    for e in &mut entries {
        if counts[&e.display] > 1
            && let Some(parent) = e.path.parent()
            && let Some(parent_name) = parent.file_name().and_then(|n| n.to_str())
        {
            e.display = format!("{}/{}", parent_name, e.display);
        }
    }

    entries.push(FilepathEntry {
        display: "📁 Select new...".to_string(),
        path: PathBuf::new(),
    });

    entries
}

/// Read a prompt file from disk by looking up the display name in the options.
/// Missing files or empty selections yield an empty string.
pub(crate) fn load_prompt_file(options: &[FilepathEntry], selected: &str) -> String {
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
pub(crate) fn load_prompt_files(options: &[FilepathEntry], selected: &[String]) -> String {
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

/// Drop skill names with no matching file in `options`.
pub(crate) fn retain_available_skills(options: &[FilepathEntry], selected: &mut Vec<String>) {
    selected.retain(|name| options.iter().any(|entry| &entry.display == name));
}
