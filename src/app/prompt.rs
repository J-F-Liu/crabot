use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crabot::user::{AttachmentKind, UserPrompt, add_attachments, validate_attachments};
use crabot::workspace;
use iced::Task;

use crate::app::conversation::{ensure_current_listed, refresh_session_list};
use crate::app::{App, FocusedTarget, Message, PromptEvent};
use crate::system;

pub(crate) fn update(app: &mut App, event: PromptEvent) -> Task<Message> {
    match event {
        PromptEvent::ToggleEnabled(name, enabled) => match name {
            system::WORKSPACE => app.prompt.workspace.0 = enabled,
            system::WORKSPACE_TREE => app.prompt.files.enabled = enabled,
            system::PREAMBLE => app.prompt.preamble_enabled = enabled,
            system::SKILLS => app.prompt.skills_enabled = enabled,
            _ => {
                if let Some(field) = app.prompt.get_mut(name) {
                    field.0 = enabled;
                }
            }
        },
        PromptEvent::ToggleExpanded(name) => {
            if name == system::WORKSPACE_TREE {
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
        PromptEvent::EditTextField(name, value) => {
            if let Some(field) = app.prompt.get_mut(name) {
                field.1 = value;
            }
        }
        PromptEvent::EditTextArea(target, message) => {
            if message.is_click() {
                app.layout.focused = Some(target);
            } else if app.layout.focused != Some(target) {
                return Task::none();
            }
            if target == FocusedTarget::UserPrompt {
                if message.is_enter() && !app.layout.shift_held {
                    return crate::app::conversation::send_prompt(app);
                }
                app.prompt
                    .user_prompt
                    .update(message, app.layout.shift_held);
            }
        }
        PromptEvent::SelectWorkspace(entry) => {
            if entry.path.as_os_str().is_empty() {
                return Task::perform(async { rfd::FileDialog::new().pick_folder() }, |path| {
                    Message::Prompt(PromptEvent::WorkspaceDialogResult(path))
                });
            }
            return apply_workspace(app, entry.path);
        }
        PromptEvent::WorkspaceDialogResult(Some(path)) => {
            return apply_workspace(app, path);
        }
        PromptEvent::WorkspaceDialogResult(None) => {}
        PromptEvent::SelectPreamble(entry) => {
            app.conversation.viewing_mut().pane.selected_preamble = entry.display;
        }
        PromptEvent::RefreshPreambleOptions => {
            app.prompt.preamble_options = system::build_md_file_options("preamble");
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
        PromptEvent::ToggleSkillsMenu => {
            if !app.prompt.skills_menu_expanded {
                // Rescan on open so on-disk changes show up without a restart.
                refresh_skills_options(app);
            }
            app.prompt.skills_menu_expanded = !app.prompt.skills_menu_expanded;
        }
        PromptEvent::DismissSkillsMenu => app.prompt.skills_menu_expanded = false,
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
        PromptEvent::ToggleRecipeDropdown => {
            toggle_dropdown(
                &mut app.prompt.recipe_dropdown_expanded,
                &mut app.prompt.attachment_menu_expanded,
            );
        }
        PromptEvent::SelectRecipe(index) => {
            let mode_key = app.prompt.workmode.name.to_lowercase();
            if let Some(recipes) = app.settings.prompt_recipes.get(&mode_key)
                && let Some(recipe) = recipes.get(index)
            {
                app.prompt.user_prompt.replace_text(recipe);
            }
            app.prompt.recipe_dropdown_expanded = false;
        }
        PromptEvent::DismissRecipeDropdown => app.prompt.recipe_dropdown_expanded = false,
        PromptEvent::ToggleAttachmentMenu => {
            toggle_dropdown(
                &mut app.prompt.attachment_menu_expanded,
                &mut app.prompt.recipe_dropdown_expanded,
            );
        }
        PromptEvent::DismissAttachmentMenu => app.prompt.attachment_menu_expanded = false,
        PromptEvent::AttachFile(kind) => {
            app.prompt.attachment_menu_expanded = false;
            let title = match kind {
                AttachmentKind::Text => app.settings.language.tr("Attach text file"),
                AttachmentKind::Image => app.settings.language.tr("Attach image file"),
            }
            .to_string();
            return Task::perform(kind.pick_files(title), move |paths| {
                Message::Prompt(PromptEvent::AttachmentDialogResult(kind, paths))
            });
        }
        PromptEvent::AttachmentDialogResult(kind, paths) => {
            let Some(paths) = paths.filter(|paths| !paths.is_empty()) else {
                return Task::none();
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
        PromptEvent::FilesHovered => app.prompt.drop_hover_at = Some(Instant::now()),
        PromptEvent::FilesHoveredLeft => app.prompt.clear_drop_hover(),
        PromptEvent::DropHoverCheck => {
            if app
                .prompt
                .drop_hover_at
                .is_some_and(|at| at.elapsed() >= DROP_HOVER_TIMEOUT)
            {
                app.prompt.clear_drop_hover();
            }
        }
        PromptEvent::FileDropped(path) => {
            app.prompt.clear_drop_hover();
            let schedule = app.prompt.pending_drops.is_empty();
            app.prompt.pending_drops.push(path);
            // One event per file; wait briefly to validate the drop as a batch.
            if schedule {
                return Task::perform(tokio::time::sleep(DROP_SETTLE), |_| {
                    Message::Prompt(PromptEvent::DroppedFilesReady)
                });
            }
        }
        PromptEvent::DroppedFilesReady => {
            let paths = std::mem::take(&mut app.prompt.pending_drops);
            if paths.is_empty() {
                return Task::none();
            }
            return validate_candidates(
                paths
                    .into_iter()
                    .map(|path| (AttachmentKind::from_path(&path), path)),
            );
        }
        PromptEvent::PasteClipboard => return crate::app::paste::paste(app),
        PromptEvent::ClipboardText(text) => {
            if let Some(text) = text
                && !text.is_empty()
            {
                crate::app::paste::insert_text(app, text);
            }
        }
        PromptEvent::ClipboardImage(result) => {
            let rejected = match result {
                Ok(attachment) => add_attachments(
                    &mut app.prompt.attachments,
                    vec![attachment],
                    app.settings.language,
                ),
                Err(reason) => vec![reason],
            };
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
    Task::none()
}

/// Delay that groups per-file drop events into one validation batch.
const DROP_SETTLE: Duration = Duration::from_millis(100);

/// Clear a highlight whose final OS event was lost (e.g. a cancelled drag).
const DROP_HOVER_TIMEOUT: Duration = Duration::from_secs(5);

/// Warn that an attachment was not added, with the caller-built reason list.
fn show_attachment_warning(app: &App, details: &str) -> Task<Message> {
    crate::app::conversation::show_message_dialog(
        app.main_window,
        rfd::MessageLevel::Warning,
        app.settings.language.tr("Attachment not added"),
        details,
    )
}

/// Hand a discarded pending prompt back to the editor; `false` when it already
/// holds a newer draft.
pub(crate) fn restore_draft(app: &mut App, prompt: &UserPrompt) -> bool {
    if !app.prompt.user_prompt.is_blank() {
        return false;
    }
    app.prompt.user_prompt.replace_text(prompt.draft_text());
    // `send_prompt` clears the tree toggle; restore it with the prompt.
    app.prompt.files.enabled |= prompt.workspace_tree.is_some();
    add_attachments(
        &mut app.prompt.attachments,
        prompt.attachments.clone(),
        app.settings.language,
    );
    true
}

/// Toggle one dropdown, collapsing the other so only one menu is open.
fn toggle_dropdown(target: &mut bool, other: &mut bool) {
    *target = !*target;
    if *target {
        *other = false;
    }
}

/// Validate candidates in the background and deliver the accepted files.
fn validate_candidates(
    candidates: impl IntoIterator<Item = (AttachmentKind, PathBuf)>,
) -> Task<Message> {
    let candidates = candidates.into_iter().collect();
    Task::perform(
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

/// Rescan the skill picker options on open; drop vanished selections (all tabs).
fn refresh_skills_options(app: &mut App) {
    let options = system::build_md_file_options("skills");
    system::retain_available_skills(&options, &mut app.prompt.selected_skills);
    for tab in &mut app.conversation.session_tabs {
        system::retain_available_skills(&options, &mut tab.pane.selected_skills);
    }
    app.prompt.skills_options = options;
}

// ── Workspace & prompt-file helpers ───────────────────────────────

/// Apply `path` as the workspace on explicit user selection: keep the
/// outgoing AGENTS.md preference, bump recents, and refresh the tree,
/// AGENTS.md content and session list.
pub(crate) fn apply_workspace(app: &mut App, path: PathBuf) -> Task<Message> {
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
    system::scan_workspace_content(path.clone(), Some(preferred))
        .chain(session_list_task(app, path, false))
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
    app.prompt.workspace_options = system::build_workspace_options(&app.settings.recent_workspaces);
}

/// Switch the pane to a tab's workspace without touching its AGENTS.md toggle.
pub(crate) fn restore_workspace(app: &mut App, path: PathBuf) -> Task<Message> {
    set_workspace_path(app, &path);
    system::scan_workspace_content(path.clone(), None).chain(session_list_task(app, path, true))
}

/// Show `path`'s sessions: cached entries when `reuse_cache` and present,
/// else a fresh off-thread scan.
fn session_list_task(app: &mut App, path: PathBuf, reuse_cache: bool) -> Task<Message> {
    let cached = app.conversation.session_list_cache.get(&path).cloned();
    match cached {
        Some(entries) if reuse_cache => {
            app.conversation.session_list = entries;
            app.conversation.session_list_loading = false;
            ensure_current_listed(app);
            Task::none()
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
pub(crate) fn request_files_tree(app: &App) -> Task<Message> {
    let workspace = app.prompt.workspace.1.clone();
    if workspace.as_os_str().is_empty() {
        return Task::none();
    }
    Task::perform(scan_files_tree(workspace), |tree| {
        Message::Prompt(PromptEvent::FileTreeReady(tree))
    })
}
