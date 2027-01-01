//! System-prompt sections: identifiers, content loading, and picker options.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::workspace::folder_name;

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

/// Build picker options for a prompt file directory (preamble / skills).
/// Each entry's display name is the file stem (extension omitted).
pub fn build_md_file_options(dir: &Path) -> Vec<FilepathEntry> {
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|e| e == "md") {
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
pub fn workspace_display(path: &Path) -> String {
    folder_name(path).unwrap_or_else(|| "unknown".to_string())
}

/// Label for the picker action that opens the workspace folder dialog.
pub const NEW_WORKSPACE_LABEL: &str = "📁 Select new...";

/// Picker options for the recent-workspace list.
pub fn build_workspace_options(recent: &[(PathBuf, bool)]) -> Vec<FilepathEntry> {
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

    entries
}

/// Drop skill names with no matching file in `options`.
pub fn retain_available_skills(options: &[FilepathEntry], selected: &mut Vec<String>) {
    selected.retain(|name| options.iter().any(|entry| &entry.display == name));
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

/// Format the workspace line when `workspace` is an existing directory.
pub fn workspace_line(workspace: &Path) -> Option<String> {
    workspace.is_dir().then(|| {
        let path = crate::tools::convert_path_to_unix_style(workspace);
        format!("Current Workspace: {path}")
    })
}

/// Format the date line when `date` is non-empty.
pub fn date_line(date: &str) -> Option<String> {
    (!date.is_empty()).then(|| format!("Current Date: {date}"))
}
