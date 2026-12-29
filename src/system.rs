//! App-side prompt glue: workspace scans, date refresh, and prompt file picker options.
//!
//! Prompt assembly and section names live in `crabot-agent::prompt`; the pure
//! functions are re-exported here for legacy `crate::system::*` paths.

use std::path::{Path, PathBuf};

use crabot::prompt::PromptSettings;

use crate::app::task::AppTask;
use crate::app::{App, ConversationEvent, Message, PromptOptions, PromptWorkspaceState};

pub(crate) use crabot::prompt::{
    AGENTS_MD, DATE, FilepathEntry, PREAMBLE, SKILLS, WORKSPACE, WORKSPACE_TREE, current_date,
};

use crabot::tools::ToolRegistry;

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

/// Drop skill names with no matching file in `options`.
pub(crate) fn retain_available_skills(options: &[FilepathEntry], selected: &mut Vec<String>) {
    selected.retain(|name| options.iter().any(|entry| &entry.display == name));
}

/// Prompt fields consumed by `crabot-agent`'s prompt assembly.
fn settings(options: &PromptOptions) -> PromptSettings<'_> {
    PromptSettings {
        selected_preamble: &options.selected_preamble,
        preamble_enabled: options.preamble_enabled,
        skills_enabled: options.skills_enabled,
        selected_skills: &options.selected_skills,
        workspace_enabled: options.workspace_enabled,
        workspace: &options.workspace,
        agents_md: &options.agents_md,
        agents_md_enabled: options.agents_md_enabled,
        date_enabled: options.date_enabled,
        workmode_enabled: options.workmode_enabled,
        enabled_mcp_servers: &options.enabled_mcp_servers,
    }
}

/// Build the prompt for `options`, reading the selected preamble and skills.
pub(crate) fn build(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    registry: &ToolRegistry,
) -> String {
    crabot::prompt::build(
        &settings(options),
        &state.preamble_options,
        &state.skills_options,
        &state.date.1,
        registry,
    )
}

/// Like [`build`], but with a caller-provided preamble (`None` omits it).
pub(crate) fn compose(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    preamble: Option<&str>,
    registry: &ToolRegistry,
) -> String {
    crabot::prompt::compose(
        &settings(options),
        preamble,
        &state.skills_options,
        &state.date.1,
        registry,
    )
}

/// Refresh the Date field after a date rollover.
pub(crate) fn refresh_date(app: &mut App) {
    let today = current_date();
    if app.prompt.date.1 != today {
        app.prompt.date.1 = today;
    }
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
                tokio::task::spawn_blocking(move || crabot::prompt::load_agents_md(&path))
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
