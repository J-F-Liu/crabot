use std::path::{Path, PathBuf};

use crabot::system::{
    FilepathEntry, PREAMBLE, SKILLS, WORKSPACE, WORKSPACE_TREE, build_workspace_options,
    retain_available_skills,
};
use crabot::tools::ToolRegistry;
use crabot::user::{AttachmentKind, UserPrompt, add_attachments, validate_attachments};
use crabot::workspace;

use crate::app::conversation::{ensure_current_listed, refresh_session_list};
use crate::app::task::AppTask;
use crate::app::{
    App, ConversationEvent, Message, PromptEvent, PromptMenu, PromptOptions, PromptWorkspaceState,
};

/// File types offered by the attachment picker's text filter.
const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "rs", "toml", "json", "yaml", "yml", "xml", "html", "css", "js",
    "jsx", "ts", "tsx", "py", "go", "java", "c", "h", "cpp", "hpp", "cs", "rb", "php", "sh",
    "bash", "zsh", "ps1", "bat", "cmd", "sql", "csv", "log", "ini", "cfg", "conf", "lock", "env",
];

/// Native async file picker filtered to the attachment kind.
fn attachment_dialog(kind: AttachmentKind, title: &str) -> rfd::AsyncFileDialog {
    let dialog = rfd::AsyncFileDialog::new().set_title(title);
    match kind {
        AttachmentKind::Text => dialog
            .add_filter("Text files", TEXT_EXTENSIONS)
            .add_filter("All files", &["*"]),
        AttachmentKind::Image => dialog.add_filter("Image files", &crabot::tools::IMAGE_EXTENSIONS),
    }
}

pub(crate) fn update(app: &mut App, event: PromptEvent) -> AppTask {
    match event {
        PromptEvent::ToggleEnabled(name, enabled) => match name {
            WORKSPACE => app.prompt.workspace.0 = enabled,
            WORKSPACE_TREE => app.prompt.files.enabled = enabled,
            PREAMBLE => app.prompt.preamble_enabled = enabled,
            SKILLS => app.prompt.skills_enabled = enabled,
            _ => {
                if let Some(field) = app.prompt.get_mut(name) {
                    field.0 = enabled;
                }
            }
        },
        PromptEvent::ToggleExpanded(name) => {
            if name == WORKSPACE_TREE {
                app.prompt.files.expanded = !app.prompt.files.expanded;
                if app.prompt.files.expanded {
                    // Fetch a fresh tree each time the pane is expanded.
                    return request_files_tree(app);
                }
                // Drop the stale snapshot so re-expanding shows "Loading…".
                app.prompt.files.tree.clear();
            } else {
                app.tools.tool_list_state.update(name);
            }
        }
        PromptEvent::SelectWorkspace(entry) => {
            if entry.path.as_os_str().is_empty() {
                return AppTask::perform_window(|window| {
                    let dialog = rfd::AsyncFileDialog::new().set_parent(window);
                    async move {
                        let path = dialog
                            .pick_folder()
                            .await
                            .map(|handle| handle.path().to_path_buf());
                        Message::Prompt(PromptEvent::WorkspaceDialogResult(path))
                    }
                });
            }
            return apply_workspace(app, entry.path);
        }
        PromptEvent::WorkspaceDialogResult(Some(path)) => {
            return apply_workspace(app, path);
        }
        PromptEvent::WorkspaceDialogResult(None) => {}
        PromptEvent::SelectPreamble(entry) => {
            app.prompt.selected_preamble = entry.display;
        }
        PromptEvent::RefreshPreambleOptions => {
            app.prompt.preamble_options = build_md_file_options("preamble");
        }
        PromptEvent::ToggleSkill(name, enabled) => {
            let skills = &mut app.prompt.selected_skills;
            if enabled {
                if !skills.contains(&name) {
                    skills.push(name);
                }
            } else {
                skills.retain(|s| *s != name);
            }
        }
        PromptEvent::MenuOpenChanged(menu, open) => {
            match menu {
                PromptMenu::Skills => {
                    app.prompt.skills_menu_expanded = open;
                    if open {
                        refresh_skills_options(app);
                    }
                }
                PromptMenu::Recipe => app.prompt.recipe_dropdown_expanded = open,
            }
            if open {
                match menu {
                    PromptMenu::Skills => app.prompt.recipe_dropdown_expanded = false,
                    PromptMenu::Recipe => app.prompt.skills_menu_expanded = false,
                }
            }
        }
        PromptEvent::SelectWorkMode(mode) => {
            // Review mode works from diffs, so drop the workspace tree toggle.
            if mode != app.prompt.workmode && mode.is_review() {
                app.prompt.files.enabled = false;
            }
            app.prompt.workmode = mode;
        }
        PromptEvent::ToggleWorkMode(enabled) => {
            app.prompt.workmode_enabled = enabled;
        }
        PromptEvent::SelectRecipe(index) => {
            let mode_key = app.prompt.workmode.name.to_lowercase();
            let recipe = app
                .settings
                .prompt_recipes
                .get(&mode_key)
                .and_then(|recipes| recipes.get(index))
                .cloned();
            if let Some(recipe) = recipe {
                app.set_composer_text(recipe, true);
            }
            app.prompt.recipe_dropdown_expanded = false;
        }
        PromptEvent::AttachFile(kind) => {
            let title = match kind {
                AttachmentKind::Text => app.settings.language.tr("Attach text file"),
                AttachmentKind::Image => app.settings.language.tr("Attach image file"),
            }
            .to_string();
            return AppTask::perform_window(move |window| {
                let dialog = attachment_dialog(kind, &title).set_parent(window);
                async move {
                    let paths = dialog.pick_files().await.map(|files| {
                        files
                            .into_iter()
                            .map(|file| file.path().to_path_buf())
                            .collect::<Vec<_>>()
                    });
                    Message::Prompt(PromptEvent::AttachmentDialogResult(kind, paths))
                }
            });
        }
        PromptEvent::AttachmentDialogResult(kind, paths) => {
            let Some(paths) = paths.filter(|paths| !paths.is_empty()) else {
                return AppTask::none();
            };
            return validate_candidates(paths.into_iter().map(|path| (kind, path)));
        }
        PromptEvent::AttachmentsValidated(accepted, mut rejected) => {
            let lang = app.settings.language;
            rejected.extend(add_attachments(&mut app.prompt.attachments, accepted, lang));
            if !rejected.is_empty() {
                let body = format!(
                    "{}\n\n{}",
                    lang.tr("Some files were not attached:"),
                    rejected.join("\n")
                );
                return show_attachment_warning(app, &body);
            }
        }
        PromptEvent::DropHoverChanged(hover) => {
            if hover {
                app.prompt.mark_drop_hover();
            } else {
                app.prompt.clear_drop_hover();
            }
        }
        PromptEvent::PasteImages(images) => {
            return crate::app::paste::store_images(app, images);
        }
        PromptEvent::ClipboardImagesProcessed(results) => {
            let mut rejected = Vec::new();
            for result in results {
                match result {
                    Ok(attachment) => rejected.extend(add_attachments(
                        &mut app.prompt.attachments,
                        vec![attachment],
                        app.settings.language,
                    )),
                    Err(reason) => rejected.push(reason),
                }
            }
            if !rejected.is_empty() {
                return show_attachment_warning(app, &rejected.join("\n"));
            }
        }
        PromptEvent::RemoveAttachment(index) => {
            if index < app.prompt.attachments.len() {
                app.prompt.attachments.remove(index);
            }
        }
        PromptEvent::FileTreeReady(tree) => app.prompt.files.tree = tree,
        PromptEvent::SendPrompt => return crate::app::conversation::send_prompt(app),
    }
    AppTask::none()
}

/// Warn that an attachment was not added, with the caller-built reason list.
fn show_attachment_warning(app: &App, details: &str) -> AppTask {
    crate::app::conversation::show_message_dialog(
        rfd::MessageLevel::Warning,
        app.settings.language.tr("Attachment not added"),
        details,
    )
}

/// Hand a discarded pending prompt back to the editor; `false` when it already
/// holds a newer draft.
pub(crate) fn restore_draft(app: &mut App, prompt: &UserPrompt) -> bool {
    if !app.prompt.user_prompt.trim().is_empty() {
        return false;
    }
    app.set_composer_text(prompt.draft_text().to_string(), true);
    // `send_prompt` clears the tree toggle; restore it with the prompt.
    app.prompt.files.enabled |= prompt.workspace_tree.is_some();
    add_attachments(
        &mut app.prompt.attachments,
        prompt.attachments.clone(),
        app.settings.language,
    );
    true
}

/// Validate candidates in the background and deliver the accepted files.
pub(crate) fn validate_candidates(
    candidates: impl IntoIterator<Item = (AttachmentKind, PathBuf)>,
) -> AppTask {
    let candidates = candidates.into_iter().collect();
    AppTask::perform(
        tokio::task::spawn_blocking(move || validate_attachments(candidates)),
        |result| {
            let (accepted, rejected) = result.unwrap_or_else(|error| {
                (
                    Vec::new(),
                    vec![format!("attachment validation failed: {error}")],
                )
            });
            Message::Prompt(PromptEvent::AttachmentsValidated(accepted, rejected))
        },
    )
}

/// Rescan skill picker options on open and drop vanished live selections.
fn refresh_skills_options(app: &mut App) {
    let available = build_md_file_options("skills");
    retain_available_skills(&available, &mut app.prompt.selected_skills);
    app.prompt.skills_options = available;
}

// ── Workspace & prompt-file helpers ───────────────────────────────

/// Apply `path` as the workspace on explicit user selection: keep the
/// outgoing AGENTS.md preference, bump recents, and refresh the tree,
/// AGENTS.md content and session list.
pub(crate) fn apply_workspace(app: &mut App, path: PathBuf) -> AppTask {
    // Save current workspace preference before switching.
    let cur = &app.prompt.workspace.1;
    if !cur.as_os_str().is_empty() {
        let enabled = app.prompt.agents_md.0;
        app.settings.set_recent_workspace_enabled(cur, enabled);
    }

    let preferred = switch_workspace(app, &path);
    app.settings.recent_workspaces.retain(|(p, _)| p != &path);
    app.settings
        .recent_workspaces
        .insert(0, (path.clone(), preferred));
    app.settings.recent_workspaces.truncate(10);
    // Persist the recents immediately so a crash cannot lose the switch.
    app.save_settings();

    // The tree and AGENTS.md are scanned off the UI thread.
    scan_workspace_content(path.clone(), Some(preferred)).chain(session_list_task(app, path, false))
}

/// Make `path` the current prompt workspace: restore its AGENTS.md preference
/// (default on) and refresh the picker options. Returns that preference.
fn switch_workspace(app: &mut App, path: &Path) -> bool {
    let preferred = app
        .settings
        .recent_workspaces
        .iter()
        .find_map(|(p, e)| (p == path).then_some(*e))
        .unwrap_or(true);
    app.prompt.agents_md.0 = preferred;
    set_workspace_path(app, path);
    preferred
}

/// Point the pane at `path` and refresh the picker options; no scans.
fn set_workspace_path(app: &mut App, path: &Path) {
    app.prompt.workspace.1 = path.to_path_buf();
    app.prompt.files.tree.clear();
    app.prompt.workspace_options = build_workspace_options(&app.settings.recent_workspaces);
}

/// Switch the pane to a tab's workspace without touching its AGENTS.md toggle.
pub(crate) fn restore_workspace(app: &mut App, path: PathBuf) -> AppTask {
    set_workspace_path(app, &path);
    scan_workspace_content(path.clone(), None).chain(session_list_task(app, path, true))
}

/// Build picker options for a prompt file directory under the config dir.
pub(crate) fn build_md_file_options(subdir: &str) -> Vec<FilepathEntry> {
    crabot::system::build_md_file_options(&crabot::setup::config_dir().join(subdir))
}

/// Build the configured system prompt for `options`.
pub(crate) fn build_system_prompt(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    registry: &ToolRegistry,
) -> String {
    crabot::prompt::build(
        &options.prompt_settings(),
        &state.preamble_options,
        &state.skills_options,
        &state.date.1,
        registry,
    )
}

/// Like [`build_system_prompt`], but with a caller-provided preamble (`None` omits it).
pub(crate) fn compose_system_prompt(
    state: &PromptWorkspaceState,
    options: &PromptOptions,
    preamble: Option<&str>,
    registry: &ToolRegistry,
) -> String {
    crabot::prompt::compose(
        &options.prompt_settings(),
        preamble,
        &state.skills_options,
        &state.date.1,
        registry,
    )
}

impl PromptWorkspaceState {
    /// Refresh the Date field after a date rollover.
    pub(crate) fn refresh_date(&mut self) {
        let today = crabot::system::current_date();
        if self.date.1 != today {
            self.date.1 = today;
        }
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
                tokio::task::spawn_blocking(move || crabot::system::load_agents_md(&path))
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

/// Show `path`'s sessions: cached entries when `reuse_cache` and present,
/// else a fresh off-thread scan.
fn session_list_task(app: &mut App, path: PathBuf, reuse_cache: bool) -> AppTask {
    let cached = app.conversation.session_list_cache.get(&path).cloned();
    match cached {
        Some(entries) if reuse_cache => {
            app.conversation.session_list = entries;
            app.conversation.session_list_loading = false;
            ensure_current_listed(app);
            AppTask::none()
        }
        _ => {
            app.conversation.session_list.clear();
            app.conversation.session_list_loading = true;
            refresh_session_list(path)
        }
    }
}

/// Fetch a fresh files tree off the UI thread.
pub(crate) async fn scan_files_tree(workspace: PathBuf) -> String {
    let label = workspace.display().to_string();
    tokio::task::spawn_blocking(move || workspace::build_files_tree(&workspace))
        .await
        .inspect_err(|err| tracing::warn!("Files tree scan failed for {label}: {err}"))
        .unwrap_or_default()
}

/// Fetch a fresh files tree for the expanded preview pane.
pub(crate) fn request_files_tree(app: &App) -> AppTask {
    let workspace = app.prompt.workspace.1.clone();
    if workspace.as_os_str().is_empty() {
        return AppTask::none();
    }
    AppTask::perform(scan_files_tree(workspace), |tree| {
        Message::Prompt(PromptEvent::FileTreeReady(tree))
    })
}
