use crabot::HashSetExt;
use crabot::chat::{Dialog, Turn, TurnBody, markdown_to_plain};
use crabot::event::AgentEvent;
use crabot::i18n::Lang;
use crabot::model::{ModelChoice, ModelConfig};
use crabot::session::{RENEW_HINT_PROMPT, Session, fix_history};
use crabot::user::{ATTACHMENT_ONLY_PROMPT, AttachmentKind, UserAttachment, UserPrompt, WorkMode};
use futures::future::FutureExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::app::search::{self, SearchEvent};
use crate::app::session_list::{
    SessionEntry, append_older_entries, fetch_older_entries, first_session_entry,
    insert_listed_entry, last_session_entry, list_entries, mark_loading, relabel_actions,
    remove_listed_entry, restore_load_earlier, step_session_entry,
};
use crate::app::session_state::{
    self, AskAction, SessionEvent, SpawnKind, SuccessorSpawn, TASK_DROPPED, fail_task_spawn,
};
use crate::app::session_tab::{SessionTab, SourceBody, prune_stale_markdown_sources};
use crate::app::snapshot;
use crate::app::task::{AppTask, ScrollTarget, UiCommand};
use crate::app::{
    App, AttachmentPreview, ConversationEvent, DeleteDialogConfirm, DeleteSessionConfirm, Message,
    PickerNav, PreviewContent, PromptOptions,
};
use crabot::export;

/// Largest on-screen attachment preview width (px); decoded at twice this size on HiDPI.
pub(crate) const PREVIEW_MAX_WIDTH: f32 = 480.0;
/// Largest on-screen attachment preview height (px); decoded at twice this size on HiDPI.
pub(crate) const PREVIEW_MAX_HEIGHT: f32 = 360.0;

/// Dialog header title with a localized `Dialog N` fallback.
pub(crate) fn dialog_header_title(dialog: &Dialog, index: usize, lang: Lang) -> String {
    if dialog.title.is_empty() {
        lang.tr("Dialog {}")
            .replacen("{}", &(index + 1).to_string(), 1)
    } else {
        dialog.display_title(index)
    }
}

/// Index of the dialog containing the global flat turn index `flat_turn`.
pub(crate) fn dialog_index_for_flat_turn(session: &Session, flat_turn: usize) -> Option<usize> {
    let mut base = 0usize;
    for (di, dialog) in session.dialogs.iter().enumerate() {
        if flat_turn >= base && flat_turn < base + dialog.turns.len() {
            return Some(di);
        }
        base += dialog.turns.len();
    }
    None
}

/// Outcome of an HTML export attempt.
#[derive(Debug, Clone)]
pub(crate) enum ExportOutcome {
    /// The save dialog was cancelled.
    Cancelled,
    /// The file was written and opened in the default browser.
    Saved,
    /// The file was written but could not be opened in a browser.
    SavedButNotOpened(String),
    /// The export failed (e.g. the file could not be written).
    Failed(String),
}

/// Header title for copy/export, with the untitled placeholder localized.
fn localized_header_title(app: &App) -> String {
    let title = app.conversation.viewing().header_title();
    if title == SessionTab::NEW_SESSION_TITLE {
        app.settings.language.tr(title).to_string()
    } else {
        title.to_string()
    }
}

/// Show an async, main-window-parented message dialog; the result is ignored.
pub(crate) fn show_message_dialog(
    level: rfd::MessageLevel,
    title: &str,
    description: &str,
) -> AppTask {
    let title = title.to_string();
    let description = description.to_string();
    AppTask::perform_window_silent(move |window| {
        let dialog = rfd::AsyncMessageDialog::new()
            .set_level(level)
            .set_title(title)
            .set_description(description)
            .set_parent(window);
        async move {
            dialog.show().await;
        }
    })
}

/// Set raw source for a `(turn, body)` to `show`, or clear all when `None`.
pub(crate) fn set_markdown_source(
    app: &mut App,
    change: Option<(usize, SourceBody, bool)>,
) -> AppTask {
    let tab = app.conversation.viewing_mut();
    if let Some((turn, body, show)) = change {
        tab.markdown_source_turns.set((turn, body), show);
        prune_stale_markdown_sources(&tab.session, &mut tab.markdown_source_turns);
    } else {
        tab.markdown_source_turns.clear();
    }
    AppTask::none()
}

pub(crate) fn update(app: &mut App, event: ConversationEvent) -> AppTask {
    match event {
        ConversationEvent::NavigateSession(nav) => {
            return navigate_session(app, nav);
        }
        ConversationEvent::SessionEvent(number, event) => {
            return session_state::session_event(app, number, event);
        }
        ConversationEvent::CancelPendingPrompt(number) => {
            return cancel_pending_prompt(app, number);
        }
        ConversationEvent::SearchEvent(event) => {
            return search_event(app, event);
        }
        ConversationEvent::SessionMenuOpenChanged(open) => {
            app.conversation.session_menu_open = open;
        }
        ConversationEvent::CopySessionTitle => {
            return AppTask::ui(UiCommand::CopyText(localized_header_title(app)));
        }
        ConversationEvent::Copy { text, markdown } => {
            let text = if markdown {
                markdown_to_plain(&text)
            } else {
                text
            };
            return AppTask::ui(UiCommand::CopyText(text));
        }
        ConversationEvent::ResendSessionHistory => {
            return resend_session(app);
        }
        ConversationEvent::CloneSession => {
            return clone_session(app);
        }
        ConversationEvent::CompactSession => {
            return compact_session(app);
        }
        ConversationEvent::RequestDeleteSession => {
            request_delete_session(app);
        }
        ConversationEvent::ExportSessionHtml => {
            return export_session_html(app);
        }
        ConversationEvent::ExportSessionHtmlDone(outcome) => match outcome {
            ExportOutcome::Cancelled | ExportOutcome::Saved => {}
            ExportOutcome::SavedButNotOpened(error) => {
                let lang = app.settings.language;
                return show_message_dialog(
                    rfd::MessageLevel::Warning,
                    lang.tr("Export saved"),
                    &error,
                );
            }
            ExportOutcome::Failed(error) => {
                let lang = app.settings.language;
                return show_message_dialog(
                    rfd::MessageLevel::Error,
                    lang.tr("Export session failed"),
                    &error,
                );
            }
        },
        ConversationEvent::NewSession => {
            app.conversation.session_menu_open = false;
            let options = app.new_tab_options();
            return new_session(app, options, String::new());
        }
        ConversationEvent::LoadSession(entry) => return load_session(app, entry),
        ConversationEvent::LoadEarlierSessions(before) => {
            return load_earlier_sessions(app, before);
        }
        ConversationEvent::FilesDropped(paths) => {
            app.prompt.clear_drop_hover();
            if paths.is_empty() {
                return AppTask::none();
            }
            return crate::app::prompt::validate_candidates(
                paths
                    .into_iter()
                    .map(|p| (AttachmentKind::from_path(&p), p)),
            );
        }
        ConversationEvent::SwitchTab(number) => return switch_tab(app, number),
        ConversationEvent::SwitchTabByDigit(digit) => return switch_tab_by_digit(app, digit),
        ConversationEvent::CloseTab(number) => return close_tab(app, number),
        ConversationEvent::CloseCurrentTab => {
            let number = app.conversation.viewing_tab_number();
            return close_tab(app, number);
        }
        ConversationEvent::AskAction(action) => return ask_action(app, action),
        ConversationEvent::SessionListLoaded(workspace, mut entries) => {
            // The scan may predate a language switch, so relabel before storing.
            let lang = app.settings.language;
            relabel_actions(&mut entries, lang);
            if workspace == app.prompt.workspace.1 {
                app.conversation.session_list = entries.clone();
                app.conversation.session_list_loading = false;
            }
            app.conversation
                .session_list_cache
                .insert(workspace, entries);
            ensure_current_listed(app);
        }
        ConversationEvent::EarlierSessionsLoaded(workspace, batch) => {
            let lang = app.settings.language;
            if let Some(batch) = batch {
                update_session_lists(app, &workspace, |list| {
                    append_older_entries(list, &batch, lang);
                });
                ensure_current_listed(app);
            } else {
                update_session_lists(app, &workspace, |list| {
                    restore_load_earlier(list, lang);
                });
            }
        }
        ConversationEvent::WorkspaceContentReady(scan) => {
            // Cache every scan so background tabs and successors see fresh content.
            app.prompt
                .agents_md_cache
                .insert(scan.workspace.clone(), scan.agents_md_content.clone());
            // Only apply if the workspace hasn't changed while the scan was in flight.
            if scan.workspace == app.prompt.workspace.1 {
                app.prompt.agents_md_exists = scan.agents_md_exists;
                app.prompt.agents_md.1 = scan.agents_md_content;
                if let Some(preferred) = scan.agents_md_preferred {
                    app.prompt.agents_md.0 = preferred && scan.agents_md_exists;
                }
            }
            return AppTask::none();
        }
        ConversationEvent::TaskSpawnReady(spawn) => return continue_task_spawn(app, *spawn),
        ConversationEvent::RenewSpawnReady(spawn) => return continue_renew_spawn(app, *spawn),
        ConversationEvent::SendWithFreshTree(pending) => {
            return continue_send_with_fresh_tree(app, *pending);
        }
        ConversationEvent::SendMultiWithFreshTree(pending) => {
            return launch_multi_sessions(app, *pending);
        }
        ConversationEvent::ToggleTurnExpand(index, sub_index) => {
            let key = (index, sub_index);
            let tab = app.conversation.viewing_mut();
            let expanded = tab.expanded_turns.contains(&key);
            tab.expanded_turns.set(key, !expanded);
        }
        ConversationEvent::SetMarkdownSource(turn, body, show) => {
            return set_markdown_source(app, Some((turn, body, show)));
        }
        ConversationEvent::ToggleAttachmentPreview(path, kind) => {
            return toggle_attachment_preview(app, path, kind);
        }
        ConversationEvent::AttachmentPreviewLoaded(number, path, generation, result) => {
            let Some(pos) = app.conversation.tab_pos(number) else {
                // Tab closed while loading — drop the stale preview.
                return AppTask::none();
            };
            let tab = &mut app.conversation.session_tabs[pos];
            // A newer request for the same path wins; drop older results.
            if matches!(
                tab.attachment_previews.get(&path),
                Some(AttachmentPreview::Loading(current)) if *current == generation
            ) {
                let preview =
                    result.map_or_else(AttachmentPreview::Failed, AttachmentPreview::Ready);
                tab.attachment_previews.insert(path, preview);
            }
        }
        ConversationEvent::ToggleDialogExpand(index) => {
            let tab = app.conversation.viewing_mut();
            let collapsing = tab.expanded_dialogs.contains(&index);
            tab.expanded_dialogs.set(index, !collapsing);
            if collapsing {
                // Collapsing a dialog also collapses its tool turns, so
                // re-expanding shows compact headers instead of full results.
                collapse_tool_turns(tab, Some(index));
            }
        }
        ConversationEvent::ToggleAllDialogsExpand => {
            let tab = app.conversation.viewing_mut();
            if tab.expanded_dialogs.is_empty() {
                tab.expanded_dialogs.extend(0..tab.session.dialogs.len());
            } else {
                tab.expanded_dialogs.clear();
                // Collapsing every dialog also collapses every tool turn.
                collapse_tool_turns(tab, None);
            }
            return AppTask::none();
        }
        ConversationEvent::RequestDeleteDialog(index) => {
            let lang = app.settings.language;
            let tab = app.conversation.viewing();
            if tab.running() || index >= tab.session.dialogs.len() {
                return AppTask::none();
            }
            let dialog = &tab.session.dialogs[index];
            let title = dialog_header_title(dialog, index, lang);
            let ask = tab.session.dialog_is_ask(index);
            app.overlay.delete_dialog = Some(DeleteDialogConfirm {
                tab: tab.number,
                index,
                title,
                ask,
            });
        }
    }
    AppTask::none()
}

/// Decode at twice the on-screen size, keeping previews sharp on HiDPI displays.
const PREVIEW_SCALE: f32 = 2.0;

/// Decode bounds derived from the largest on-screen preview.
fn preview_decode_budget() -> (u32, u64) {
    let width = (PREVIEW_MAX_WIDTH * PREVIEW_SCALE).ceil() as u32;
    let height = (PREVIEW_MAX_HEIGHT * PREVIEW_SCALE).ceil() as u32;
    (width.max(height), u64::from(width) * u64::from(height))
}

/// Toggle an attachment preview, loading its content off-thread on first open.
fn toggle_attachment_preview(app: &mut App, path: String, kind: AttachmentKind) -> AppTask {
    let workspace = app.prompt.workspace.1.clone();
    let tab = app.conversation.viewing_mut();
    let was_open = tab.attachment_previews.remove(&path).is_some();
    if was_open {
        return AppTask::none();
    }

    tab.preview_generation += 1;
    let generation = tab.preview_generation;
    tab.attachment_previews
        .insert(path.clone(), AttachmentPreview::Loading(generation));
    let tab_number = tab.number;

    let load_path = path.clone();
    AppTask::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                load_attachment_preview(&load_path, kind, &workspace)
            })
            .await
            .map_err(|error| format!("attachment preview task failed: {error}"))?
        },
        move |result| {
            Message::Conversation(ConversationEvent::AttachmentPreviewLoaded(
                tab_number, path, generation, result,
            ))
        },
    )
}

/// Decode one preview; runs on the blocking pool.
fn load_attachment_preview(
    path: &str,
    kind: AttachmentKind,
    workspace: &Path,
) -> Result<PreviewContent, String> {
    // Picker paths are absolute; read-tool paths are usually workspace-relative.
    let resolved =
        crabot::tools::resolve_path(path, workspace).unwrap_or_else(|_| PathBuf::from(path));
    match kind {
        AttachmentKind::Image => {
            let (max_side, max_pixels) = preview_decode_budget();
            let preview = crabot::tools::decode_for_preview(&resolved, max_side, max_pixels)?;
            let rgba = image::RgbaImage::from_raw(preview.width, preview.height, preview.rgba)
                .ok_or_else(|| "invalid preview RGBA buffer size".to_string())?;
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(rgba)
                .write_to(&mut png, image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            Ok(PreviewContent::Image {
                image: Arc::new(gpui_kit::Image::from_bytes(
                    gpui_kit::ImageFormat::Png,
                    png.into_inner(),
                )),
                width: preview.width,
                height: preview.height,
            })
        }
        AttachmentKind::Text => crabot::tools::read_text_attachment(&resolved).map(|text| {
            PreviewContent::Text(crabot::chat::attachment_text(path, text.as_deref()).into())
        }),
    }
}

/// Open a save dialog and export the viewing session to an HTML file.
fn export_session_html(app: &App) -> AppTask {
    let lang = app.settings.language;
    let tab = app.conversation.viewing();
    let title = localized_header_title(app);
    let file_name = export::default_export_filename(&title);
    let session = tab.session.clone();
    let expanded_dialogs = tab.expanded_dialogs.clone();
    let expanded_turns = tab.expanded_turns.clone();
    let theme_preset = app.layout.live_theme;

    // Async save dialog (sync blocks the executor); rendering/writing run
    // off-thread via spawn_blocking.
    AppTask::perform_window(move |window| {
        let dialog = rfd::AsyncFileDialog::new()
            .set_file_name(file_name)
            .set_parent(window);
        async move {
            let Some(handle) = dialog.save_file().await else {
                return Message::Conversation(ConversationEvent::ExportSessionHtmlDone(
                    ExportOutcome::Cancelled,
                ));
            };
            let path = handle.path().to_path_buf();
            drop(handle);
            let outcome = tokio::task::spawn_blocking(move || {
                let html = export::render_session_html(
                    &session,
                    &title,
                    lang,
                    &expanded_dialogs,
                    &expanded_turns,
                    theme_preset,
                );
                if let Err(e) = std::fs::write(&path, html) {
                    return ExportOutcome::Failed(
                        lang.tr("Failed to write {}: {e}")
                            .replacen("{}", &path.display().to_string(), 1)
                            .replacen("{e}", &e.to_string(), 1),
                    );
                }
                match open::that(&path) {
                    Ok(()) => ExportOutcome::Saved,
                    Err(e) => ExportOutcome::SavedButNotOpened(
                        lang.tr("Wrote {} but could not open it in a browser: {e}")
                            .replacen("{}", &path.display().to_string(), 1)
                            .replacen("{e}", &e.to_string(), 1),
                    ),
                }
            })
            .await
            .unwrap_or_else(|e| {
                ExportOutcome::Failed(format!("{}: {e}", lang.tr("Export task failed")))
            });
            Message::Conversation(ConversationEvent::ExportSessionHtmlDone(outcome))
        }
    })
}

/// Push a tab onto the conversation and return its position.
fn push_tab(app: &mut App, tab: SessionTab) -> usize {
    let pos = app.conversation.session_tabs.len();
    app.conversation.session_tabs.push(tab);
    pos
}

/// New session tab that becomes the viewing one (user/renew/ACP tabs);
/// `parent` is the spawning session's id, empty for user tabs.
pub(crate) fn new_session(app: &mut App, options: PromptOptions, parent: String) -> AppTask {
    let pos = spawn_tab(app, &options, parent);
    activate_fresh_tab(app, pos)
}

/// Scroll a fresh tab to the top, focus its composer, and restore its options.
fn activate_fresh_tab(app: &mut App, pos: usize) -> AppTask {
    let tab_number = app.conversation.session_tabs[pos].number;
    let options_task = app.set_viewing(pos);

    // Fresh tab — scroll to top and focus immediately, independent of option scans.
    AppTask::batch([
        AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::Start)),
        AppTask::ui(UiCommand::focus(
            crate::app::InputFocus::Composer,
            Some(tab_number),
        )),
        options_task,
    ])
}

/// Create a tab with the next number and `parent`'s session id, then push it.
fn spawn_tab(app: &mut App, options: &PromptOptions, parent: String) -> usize {
    let number = app.conversation.next_tab_number();
    let mut tab = SessionTab::new(number, options);
    tracing::debug!(tab = number, parent = %parent, "new session tab opened");
    tab.session.parent = parent;
    push_tab(app, tab)
}

/// Restore app state to match the tab at `pos`.
fn restore_viewing_tab(app: &mut App, pos: usize) -> AppTask {
    app.set_viewing(pos)
}

/// Show `session` in a new tab, surface it in the picker, and switch to it.
fn open_session_tab(app: &mut App, session: Session) -> AppTask {
    let number = app.conversation.next_tab_number();
    let pos = push_tab(app, SessionTab::from_session(number, session));
    tracing::debug!(tab = number, "session opened in a new tab");
    surface_session_in_list(app, pos);
    let options_task = restore_viewing_tab(app, pos);
    AppTask::batch([
        AppTask::ui(UiCommand::scroll(number, ScrollTarget::Start)),
        options_task,
    ])
}

/// How a tab switch treats the session picker and pending ask focus.
#[derive(Clone, Copy)]
enum TabSwitch {
    /// Close the picker and reveal a pending ask on the target tab.
    Standard,
    /// Keyboard picker navigation: keep the open picker focused.
    Picker,
}

/// Switch the viewing tab to the one with the given number.
pub(super) fn switch_tab(app: &mut App, number: usize) -> AppTask {
    switch_tab_inner(app, number, TabSwitch::Standard)
}

fn switch_tab_inner(app: &mut App, number: usize, switch: TabSwitch) -> AppTask {
    if matches!(switch, TabSwitch::Standard) {
        app.conversation.session_menu_open = false;
    }
    let Some(pos) = app.conversation.tab_pos(number) else {
        return AppTask::none();
    };
    if pos == app.conversation.viewing {
        return AppTask::none();
    }

    // Remove from pending-ask queue — the user is now viewing this tab.
    app.conversation.pending_ask_queue.retain(|&n| n != number);

    let options_task = app.set_viewing(pos);
    match switch {
        TabSwitch::Standard => options_task.chain(reveal_pending_ask(app, pos)),
        TabSwitch::Picker => options_task,
    }
}

/// Whether the tab at `pos` has a pending ask request awaiting an answer.
fn has_pending_ask(app: &App, pos: usize) -> bool {
    app.conversation.session_tabs[pos]
        .session_state
        .ask_request
        .is_some()
}

/// Scroll to the pending `ask` tool row and focus the answer input.
fn reveal_pending_ask(app: &App, pos: usize) -> AppTask {
    if has_pending_ask(app, pos) {
        let tab_number = app.conversation.session_tabs[pos].number;
        AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::RevealAsk)).chain(AppTask::ui(
            UiCommand::focus(crate::app::InputFocus::AskAnswer, Some(tab_number)),
        ))
    } else {
        AppTask::none()
    }
}

/// Switch to the tab at the given 1-based position; digit 0 means the last tab.
fn switch_tab_by_digit(app: &mut App, digit: usize) -> AppTask {
    let tabs = &app.conversation.session_tabs;
    let number = if digit == 0 {
        tabs.last().map(|t| t.number)
    } else {
        tabs.get(digit - 1).map(|t| t.number)
    };
    match number {
        Some(n) => switch_tab(app, n),
        None => AppTask::none(),
    }
}

/// Close the tab with the given number.
///
/// Running tabs cannot be closed (the close button is disabled).
/// The last remaining tab is replaced with a fresh one.
fn close_tab(app: &mut App, number: usize) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return AppTask::none();
    };
    if app.conversation.session_tabs[pos].running() {
        return AppTask::none();
    }
    let was_viewing = pos == app.conversation.viewing;
    // The last tab is replaced by a fresh one inheriting the closed tab's options.
    let replacement = (app.conversation.session_tabs.len() == 1).then(|| app.new_tab_options());
    // A child stopped with "No" still owes its parent a task result.
    let confirm_front_changed = session_state::cancel_pending_task(app, number);
    let removed_session = &app.conversation.session_tabs[pos].session;
    tracing::debug!(tab = number, session = %removed_session.id, "session tab closed");
    crabot::snapshot::cleanup(&removed_session.workspace, &removed_session.id);
    // Resolve any ACP feed still registered for this session so its handler cannot hang.
    crate::acp::end_session(&removed_session.id, false, Some("session closed".into()));
    app.conversation.session_tabs.remove(pos);
    // Clean up the pending-ask queue — the tab is gone. Queued task requests
    // need a waiting stream, and a streaming tab cannot be closed.
    app.conversation.pending_ask_queue.retain(|&n| n != number);

    if let Some(options) = replacement {
        app.conversation.viewing = spawn_tab(app, &options, String::new());
    } else if pos < app.conversation.viewing {
        app.conversation.viewing -= 1;
    } else if app.conversation.viewing >= app.conversation.session_tabs.len() {
        app.conversation.viewing = app.conversation.session_tabs.len().saturating_sub(1);
    }

    // Restore the newly-viewed tab's state (options + scroll) if the closed tab was viewing.
    let restore_task = if was_viewing {
        restore_viewing_tab(app, app.conversation.viewing)
    } else {
        AppTask::none()
    };
    session_state::subtask_confirm_followup(app, restore_task, confirm_front_changed)
}

/// Remove tool-turn expansion keys from `expanded_turns`.
/// `dialog_index` of `None` covers every dialog.
fn collapse_tool_turns(tab: &mut SessionTab, dialog_index: Option<usize>) {
    let mut flat_idx: usize = 0;
    for (di, dialog) in tab.session.dialogs.iter().enumerate() {
        if dialog_index.is_none_or(|target| target == di) {
            for (offset, turn) in dialog.turns.iter().enumerate() {
                if let TurnBody::Tool(trs) = &turn.body {
                    for sub in 0..trs.len() {
                        tab.expanded_turns.remove(&(flat_idx + offset, sub));
                    }
                }
            }
        }
        flat_idx += dialog.turns.len();
    }
}

fn load_session(app: &mut App, entry: SessionEntry) -> AppTask {
    app.conversation.session_menu_open = false;
    load_session_entry(app, entry, TabSwitch::Standard)
}

/// Load or switch to `entry`; picker keyboard navigation keeps the open picker focused.
fn load_session_entry(app: &mut App, entry: SessionEntry, switch: TabSwitch) -> AppTask {
    if let Some(before) = entry.load_before() {
        return load_earlier_sessions(app, before.to_owned());
    }
    if !entry.is_session() {
        return AppTask::none();
    }
    // If the session is already open in a tab, just switch to it.
    if let Some(existing) = app
        .conversation
        .session_tabs
        .iter()
        .position(|t| t.session.id == entry.id)
    {
        let tab = &mut app.conversation.session_tabs[existing];
        tab.expanded_dialogs.clear();
        if existing != app.conversation.viewing {
            let number = app.conversation.session_tabs[existing].number;
            return switch_tab_inner(app, number, switch);
        }
        return AppTask::none();
    }

    let mut session = match Session::load(&entry.path) {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!("Failed to load session: {error}");
            return AppTask::none();
        }
    };
    app.seed_session_options(&mut session);
    // A running tab keeps its stream, so the session opens in a new tab.
    if app.conversation.viewing_is_streaming() {
        return open_session_tab(app, session);
    }
    // An idle tab takes the session over, keeping its number.
    let number = app.conversation.viewing_tab_number();
    // The replaced tab may owe its parent a task result.
    let confirm_front_changed = session_state::cancel_pending_task(app, number);
    *app.conversation.viewing_mut() = SessionTab::from_session(number, session);
    // Scroll to the loaded session's start before option scans; options_task must not delay it.
    let options_task = app.set_viewing(app.conversation.viewing);
    let load_task = AppTask::ui(UiCommand::scroll(number, ScrollTarget::Start)).chain(options_task);
    session_state::subtask_confirm_followup(app, load_task, confirm_front_changed)
}

/// Load the next batch of older months into the session dropdown.
fn load_earlier_sessions(app: &mut App, before: String) -> AppTask {
    let workspace = app.prompt.workspace.1.clone();
    let lang = app.settings.language;
    // Repeat clicks and stale snapshots find no clickable row to swap.
    if !mark_loading(&mut app.conversation.session_list, &before, lang) {
        return AppTask::none();
    }
    if let Some(cached) = app.conversation.session_list_cache.get_mut(&workspace) {
        mark_loading(cached, &before, lang);
    }
    AppTask::perform(
        async move {
            let path = workspace.clone();
            let label = workspace.display().to_string();
            let batch = tokio::task::spawn_blocking(move || fetch_older_entries(&path, &before))
                .await
                .inspect_err(|err| {
                    tracing::warn!(workspace = %label, "older session scan failed: {err}");
                })
                .ok();
            (workspace, batch)
        },
        |(workspace, batch)| {
            Message::Conversation(ConversationEvent::EarlierSessionsLoaded(workspace, batch))
        },
    )
}

/// Apply `f` to the active session list when it shows `workspace`, and to its cache.
fn update_session_lists(app: &mut App, workspace: &Path, f: impl Fn(&mut Vec<SessionEntry>)) {
    if workspace == app.prompt.workspace.1 {
        f(&mut app.conversation.session_list);
    }
    if let Some(cached) = app.conversation.session_list_cache.get_mut(workspace) {
        f(cached);
    }
}

/// Ensure the viewing session is listed in the picker and its workspace cache.
pub(crate) fn ensure_current_listed(app: &mut App) {
    surface_session_in_list(app, app.conversation.viewing);
}

fn navigate_session(app: &mut App, nav: PickerNav) -> AppTask {
    // Picking opens a new tab while running, so keys must not navigate then.
    if app.conversation.viewing_is_streaming() {
        return AppTask::none();
    }
    let entries = &app.conversation.session_list;
    let loading = app.conversation.session_list_loading;
    let current_id = &app.conversation.viewing().session.id;
    let entry = match nav {
        PickerNav::Up => step_session_entry(entries, loading, current_id, true, 1),
        PickerNav::Down => step_session_entry(entries, loading, current_id, false, 1),
        PickerNav::PageUp(rows) => step_session_entry(entries, loading, current_id, true, rows),
        PickerNav::PageDown(rows) => step_session_entry(entries, loading, current_id, false, rows),
        PickerNav::First => first_session_entry(entries),
        PickerNav::Last => last_session_entry(entries),
    };
    entry
        .filter(|entry| &entry.id != current_id)
        .map_or_else(AppTask::none, |entry| {
            load_session_entry(app, entry, TabSwitch::Picker)
        })
}

// ── ask tool ───────────────────────────────────────────────────────

fn ask_action(app: &mut App, action: AskAction) -> AppTask {
    let result = match action {
        AskAction::OptionSelected(option) => {
            app.conversation.viewing_mut().session_state.ask_input = option;
            return AppTask::none();
        }
        AskAction::Extend => {
            app.conversation
                .viewing_mut()
                .session_state
                .extend_ask_deadline();
            return AppTask::none();
        }
        AskAction::Ok => {
            let input = &app.conversation.viewing().session_state.ask_input;
            if input.is_empty() {
                return AppTask::none();
            }
            Ok(input.clone())
        }
        AskAction::YouDecide => Ok("No preference. Use your best judgment.".into()),
        AskAction::EnterAnswer => {
            let state = &mut app.conversation.viewing_mut().session_state;
            state.ask_custom_input = !state.ask_custom_input;
            return if state.ask_custom_input {
                let tab_number = app.conversation.viewing_tab_number();
                AppTask::ui(UiCommand::focus(
                    crate::app::InputFocus::AskAnswer,
                    Some(tab_number),
                ))
            } else {
                AppTask::none()
            };
        }
    };
    let _ = app
        .conversation
        .viewing_mut()
        .session_state
        .ask_sender
        .as_ref()
        .map(|sender| sender.send(result));
    app.conversation.viewing_mut().session_state.ask_request = None;

    // After answered, switch to the next pending tab that issued an ask.
    session_state::process_pending_ask_queue(app)
}

// ── successor spawns (renew / task tools) ─────────────────────────

/// Parent's recorded options with the spawn's model, preamble, and workspace.
fn successor_options(
    app: &App,
    parent_pos: Option<usize>,
    spawn: &SuccessorSpawn,
) -> PromptOptions {
    let mut options =
        parent_pos.map_or_else(|| app.new_tab_options(), |pos| app.committed_options(pos));
    options.files_enabled = true;
    options.model = ModelChoice::from_config(&app.models, &spawn.selected_model, &spawn.model);
    options.selected_preamble = spawn.selected_preamble.clone();
    options.workspace = spawn.workspace.clone();
    if options.agents_md_enabled {
        options.agents_md = app.agents_md_content(&options.workspace).to_string();
    }
    options
}

/// Complete a renew spawn once its workspace scan has landed off-thread.
fn continue_renew_spawn(app: &mut App, spawn: SuccessorSpawn) -> AppTask {
    let parent_pos = app.conversation.tab_pos(spawn.number);
    let parent_id = parent_pos
        .map(|p| app.conversation.session_tabs[p].session.id.clone())
        .unwrap_or_default();
    let options = successor_options(app, parent_pos, &spawn);
    let new_task = new_session(app, options, parent_id);
    let tab_pos = app.conversation.viewing;
    // Renew continues the same session: carry over a client-provided system prompt.
    if let Some(parent) = parent_pos.and_then(|pos| app.conversation.session_tabs.get(pos)) {
        let system_prompt = parent.session.system_prompt.clone();
        app.conversation.session_tabs[tab_pos].session.system_prompt = system_prompt;
    }
    let SpawnKind::Renew { mode } = &spawn.kind else {
        return AppTask::none();
    };
    let user_prompt = UserPrompt::new(*mode, spawn.prompt, spawn.workspace_tree);
    let launch_task = launch_dialog(app, tab_pos, &spawn.model, user_prompt, None);
    new_task.chain(launch_task)
}

/// Complete a task-tool spawn once its workspace scan and preamble read finish.
fn continue_task_spawn(app: &mut App, spawn: SuccessorSpawn) -> AppTask {
    // The scan is done: this spawn's reserved slot becomes the spawned tab.
    app.conversation.release_task_slot();
    let SpawnKind::Task {
        call_id,
        title,
        preamble,
    } = &spawn.kind
    else {
        return AppTask::none();
    };
    // The parent may have closed or stopped waiting while the scan ran.
    let Some(parent_pos) = app.conversation.waiting_task_pos(spawn.number, call_id) else {
        tracing::warn!(
            parent_tab = spawn.number,
            call_id = %call_id,
            "task spawn dropped: parent closed or no longer waiting"
        );
        fail_task_spawn(app, spawn.number, call_id, TASK_DROPPED.into());
        return session_state::process_task_queue(app);
    };
    let mut options = successor_options(app, Some(parent_pos), &spawn);
    options.drop_task_filtered_tools();
    // The tab already carries `spawn.selected_model`; prefer its resolved label.
    if let Some(label) = app.models.find_label(&spawn.model) {
        options.model.label = label;
    }
    let parent = &app.conversation.session_tabs[parent_pos];
    let parent_path = parent.task_path.clone();
    let parent_id = parent.session.id.clone();
    // Spawn in the background — the parent keeps the view; the new tab shows
    // a running indicator and can be clicked to inspect.
    let tab_pos = spawn_tab(app, &options, parent_id);
    {
        let tab = &mut app.conversation.session_tabs[tab_pos];
        let mut task_path = parent_path.unwrap_or_else(|| vec![spawn.number]);
        task_path.push(tab.number);
        tab.task_path = Some(task_path);
        tab.task_call_id = Some(call_id.clone());
        // Set the tool-provided title before the first save so the Meta line carries it.
        if let Some(title) = title.clone().filter(|t| !t.trim().is_empty()) {
            tab.session.title = title;
        }
    }
    // Compose from the spawned session's options, not the live pane's.
    let system_prompt = preamble.as_deref().map(|preamble| {
        super::prompt::compose_system_prompt(
            &app.prompt,
            &options,
            Some(preamble),
            &app.tools.tool_registry,
        )
    });
    let user_prompt = UserPrompt::new(None, spawn.prompt, spawn.workspace_tree);
    launch_dialog(app, tab_pos, &spawn.model, user_prompt, system_prompt)
}

/// Handle search-bar events on the viewing tab.
fn search_event(app: &mut App, event: SearchEvent) -> AppTask {
    let tab_number = app.conversation.viewing_tab_number();
    let tab = app.conversation.viewing_mut();
    search::update_on(event, tab, tab_number)
}

// ── send / resend ──────────────────────────────────────────────────

fn has_image_attachments(app: &App) -> bool {
    app.prompt
        .attachments
        .iter()
        .any(|item| item.kind == AttachmentKind::Image)
}

/// Normalized prompt text (or the attachment-only placeholder), if non-empty.
fn normalized_prompt_content(app: &App) -> Option<String> {
    let raw = app.prompt.user_prompt.as_str();
    let content = crabot::tools::normalize_newlines(raw);
    if content.trim().is_empty() {
        return if app.prompt.attachments.is_empty() {
            None
        } else {
            Some(ATTACHMENT_ONLY_PROMPT.to_string())
        };
    }
    Some(content.into_owned())
}

/// Consume the editor draft and return `(mode, with_tree, attachments)`.
fn take_prompt_draft(app: &mut App) -> (Option<WorkMode>, bool, Vec<UserAttachment>) {
    let mode = app.prompt.workmode_enabled.then_some(app.prompt.workmode);
    let with_tree = app.prompt.files.enabled;
    let attachments = std::mem::take(&mut app.prompt.attachments);
    app.prompt.files.enabled = false;
    app.prompt.recipe_dropdown_expanded = false;
    app.set_composer_text(String::new(), true);
    (mode, with_tree, attachments)
}

/// Refuse attachments that disappeared after selection without clearing the prompt.
fn missing_attachment_guard(app: &App) -> Option<AppTask> {
    let lang = app.settings.language;
    let missing = app
        .prompt
        .attachments
        .iter()
        .find(|item| !Path::new(&item.path).is_file())?;
    let body = lang
        .tr("{} is no longer available. Remove it and try again.")
        .replacen("{}", missing.display_name(), 1);
    Some(show_message_dialog(
        rfd::MessageLevel::Warning,
        lang.tr("Attachment not sent"),
        &body,
    ))
}

/// Refuse missing attachments or images unsupported by `model`.
fn attachment_send_guard(app: &App, model: &ModelConfig) -> Option<AppTask> {
    if let Some(task) = missing_attachment_guard(app) {
        return Some(task);
    }
    if has_image_attachments(app)
        && app
            .models
            .get_model(model)
            .is_some_and(|m| !m.supports_vision())
    {
        let lang = app.settings.language;
        return Some(show_message_dialog(
            rfd::MessageLevel::Warning,
            lang.tr("Images not supported"),
            lang.tr(
                "The selected model does not accept image input. Remove the image attachments or choose a vision-capable model.",
            ),
        ));
    }
    None
}

pub(crate) fn send_prompt(app: &mut App) -> AppTask {
    if app.prompt.multi_model.is_active(&app.models) {
        return send_multi_prompt(app);
    }
    let Some(content) = normalized_prompt_content(app) else {
        return AppTask::none();
    };
    let Some(model) = app.selected_model_config() else {
        return AppTask::none();
    };
    if app.prompt.workspace.1.as_os_str().is_empty() {
        app.overlay.show_workspace_dialog = true;
        return AppTask::none();
    }
    if let Some(task) = attachment_send_guard(app, &model) {
        return task;
    }

    // Idle send starts a new dialog: reset the snapshot scope so write/edit re-captures.
    if !app.conversation.viewing_is_streaming() {
        snapshot::clear_snapshots(app.conversation.viewing_mut());
    }

    let (mode, with_tree, attachments) = take_prompt_draft(app);
    let options = app.capture_options();
    let tab_number = app.conversation.viewing_tab_number();

    // Unchecked path: launch directly with no workspace tree.
    if !with_tree {
        return dispatch_prompt_with_options(
            app,
            app.conversation.viewing,
            &model,
            UserPrompt::new(mode, content, None).with_attachments(attachments),
            &options,
        );
    }

    // Rebuild the tree at send time so the model sees the current workspace layout.
    let workspace = app.prompt.workspace.1.clone();
    AppTask::perform(
        async move {
            let files_tree = super::prompt::scan_files_tree(workspace).await;
            PendingSend {
                tab_number,
                content,
                mode,
                model,
                files_tree,
                attachments,
                options,
            }
        },
        |pending| Message::Conversation(ConversationEvent::SendWithFreshTree(Box::new(pending))),
    )
}

/// Deliver a prompt to a tab: inject into a running dialog or launch a new one.
pub(crate) fn dispatch_prompt(
    app: &mut App,
    tab_pos: usize,
    model: &ModelConfig,
    user_prompt: UserPrompt,
) -> AppTask {
    let options = app.tab_options(tab_pos);
    dispatch_prompt_with_options(app, tab_pos, model, user_prompt, &options)
}

/// Like [`dispatch_prompt`], using `options` for a new dialog.
fn dispatch_prompt_with_options(
    app: &mut App,
    tab_pos: usize,
    model: &ModelConfig,
    user_prompt: UserPrompt,
    options: &PromptOptions,
) -> AppTask {
    let tab = &mut app.conversation.session_tabs[tab_pos];
    if tab.running() {
        tab.session_state.inject_prompt(user_prompt);
        return AppTask::none();
    }
    launch_dialog_with_options(app, tab_pos, model, user_prompt, None, options)
}

/// A validated prompt waiting for its fresh workspace-tree scan to finish.
#[derive(Clone)] // required by the Clone derive on ConversationEvent
pub(crate) struct PendingSend {
    tab_number: usize,
    content: String,
    mode: Option<WorkMode>,
    model: ModelConfig,
    files_tree: String,
    attachments: Vec<UserAttachment>,
    options: PromptOptions,
}

/// Complete a checked-path send once the off-thread tree scan lands.
fn continue_send_with_fresh_tree(app: &mut App, pending: PendingSend) -> AppTask {
    let PendingSend {
        tab_number,
        content,
        mode,
        model,
        files_tree,
        attachments,
        options,
    } = pending;
    let Some(tab_pos) = app.conversation.tab_pos(tab_number) else {
        return AppTask::none();
    };
    let tree = (!files_tree.is_empty()).then_some(files_tree);
    dispatch_prompt_with_options(
        app,
        tab_pos,
        &model,
        UserPrompt::new(mode, content, tree).with_attachments(attachments),
        &options,
    )
}

/// Whether `tab` is an idle, ordinary session with no dialogs yet.
fn can_reuse_empty_tab(tab: &SessionTab) -> bool {
    tab.task_path.is_none()
        && tab.session.is_empty()
        && !tab.running()
        && tab.session_state.pending_prompt.is_none()
}

/// Fan the editor's prompt out to the checked model configs in separate sessions.
fn send_multi_prompt(app: &mut App) -> AppTask {
    let targets: Vec<(String, ModelConfig)> = app
        .prompt
        .multi_model
        .selected_sources(&app.models)
        .map(|(label, cfg)| (label.to_string(), cfg.clone()))
        .collect();
    if targets.is_empty() {
        return AppTask::none();
    }
    let Some(content) = normalized_prompt_content(app) else {
        return AppTask::none();
    };

    // Validate the whole batch before consuming the draft so failures are atomic.
    if app.prompt.workspace.1.as_os_str().is_empty() {
        app.overlay.show_workspace_dialog = true;
        return AppTask::none();
    }
    if let Some(task) = missing_attachment_guard(app) {
        return task;
    }
    if has_image_attachments(app) {
        let non_vision: Vec<String> = targets
            .iter()
            .filter(|(_, model)| {
                app.models
                    .get_model(model)
                    .is_some_and(|m| !m.supports_vision())
            })
            .map(|(label, model)| format!("{label} ({})", model.model_id))
            .collect();
        if !non_vision.is_empty() {
            let lang = app.settings.language;
            let body = lang
                .tr("Some selected models do not accept image input: {}")
                .replacen("{}", &non_vision.join(", "), 1);
            return show_message_dialog(
                rfd::MessageLevel::Warning,
                lang.tr("Images not supported"),
                &body,
            );
        }
    }

    let source_tab_number = app.conversation.viewing_tab_number();
    let reuse_empty_source = can_reuse_empty_tab(app.conversation.viewing());
    let (mode, with_tree, attachments) = take_prompt_draft(app);
    let options = app.capture_options();

    let mut pending = PendingMultiSend {
        source_tab_number,
        reuse_empty_source,
        with_tree,
        prompt: UserPrompt::new(mode, content, None).with_attachments(attachments),
        targets,
        options,
    };
    if !with_tree {
        return launch_multi_sessions(app, pending);
    }

    // Scan once so every target session receives the same workspace tree.
    let workspace = app.prompt.workspace.1.clone();
    AppTask::perform(
        async move {
            let files_tree = super::prompt::scan_files_tree(workspace).await;
            pending.prompt.workspace_tree = (!files_tree.is_empty()).then_some(files_tree);
            pending
        },
        |pending| {
            Message::Conversation(ConversationEvent::SendMultiWithFreshTree(Box::new(pending)))
        },
    )
}

/// A validated multi-model prompt awaiting or ready for launch.
#[derive(Clone)]
pub(crate) struct PendingMultiSend {
    source_tab_number: usize,
    reuse_empty_source: bool,
    with_tree: bool,
    prompt: UserPrompt,
    targets: Vec<(String, ModelConfig)>,
    options: PromptOptions,
}

/// Restore a failed batch's draft, or report it on the source session if the editor has newer text.
fn restore_multi_draft(app: &mut App, pending: &PendingMultiSend) -> AppTask {
    if super::prompt::restore_draft(app, &pending.prompt) {
        app.prompt.files.enabled |= pending.with_tree;
        return AppTask::none();
    }
    if app
        .conversation
        .tab_pos(pending.source_tab_number)
        .is_none()
    {
        return AppTask::none();
    }
    let lang = app.settings.language;
    let reason = lang.tr(
        "⚠️ Multi-model prompt was **not executed** because a selected model became unavailable:",
    );
    let notice = session_state::unexecuted_prompt_notice(reason, &pending.prompt);
    session_state::session_event(
        app,
        pending.source_tab_number,
        SessionEvent::Agent(AgentEvent::Notice(notice)),
    )
}

/// Create (or reuse for the first target) the target sessions and launch all streams.
fn launch_multi_sessions(app: &mut App, pending: PendingMultiSend) -> AppTask {
    if pending.targets.is_empty() {
        return AppTask::none();
    }

    // Models may have been edited in Settings while the tree scan ran.
    let unavailable: Vec<String> = pending
        .targets
        .iter()
        .filter(|(_, model)| app.models.get_model(model).is_none())
        .map(|(label, _)| label.clone())
        .collect();
    if !unavailable.is_empty() {
        let lang = app.settings.language;
        let body =
            lang.tr("Unavailable model configs: {}")
                .replacen("{}", &unavailable.join(", "), 1);
        let dialog = show_message_dialog(
            rfd::MessageLevel::Warning,
            lang.tr("Model unavailable"),
            &body,
        );
        return AppTask::batch([restore_multi_draft(app, &pending), dialog]);
    }

    let mut first_pos = app.conversation.viewing;
    let mut tasks = Vec::with_capacity(pending.targets.len() + 2);
    for (index, (label, model_cfg)) in pending.targets.iter().enumerate() {
        let reusable_pos = if index == 0 && pending.reuse_empty_source {
            app.conversation.tab_pos(pending.source_tab_number)
        } else {
            None
        };
        let reused =
            reusable_pos.filter(|&pos| can_reuse_empty_tab(&app.conversation.session_tabs[pos]));
        let options = PromptOptions {
            model: ModelChoice::from_config(&app.models, label, model_cfg),
            files_enabled: false,
            ..pending.options.clone()
        };
        let pos = reused.unwrap_or_else(|| spawn_tab(app, &options, String::new()));

        if index == 0 {
            first_pos = pos;
        }
        // Clear pre-image scope left by dialogs deleted on a reused tab.
        snapshot::clear_snapshots(&mut app.conversation.session_tabs[pos]);
        tasks.push(launch_dialog_with_options(
            app,
            pos,
            model_cfg,
            pending.prompt.clone(),
            None,
            &options,
        ));
    }

    // Select the first target and sync the pane if still on the source tab.
    if app.conversation.viewing_tab_number() == pending.source_tab_number {
        if app.conversation.viewing != first_pos {
            let first_tab_number = app.conversation.session_tabs[first_pos].number;
            tasks.push(AppTask::ui(UiCommand::scroll(
                first_tab_number,
                ScrollTarget::End,
            )));
        }
        tasks.push(app.set_viewing(first_pos));
    }

    AppTask::batch(tasks)
}

/// Set up a new dialog from `content` on the given tab and start streaming.
/// `system_prompt_override` replaces the configured system prompt (used by the
/// task tool to inject a mode-specific sub-agent preamble).
fn launch_dialog(
    app: &mut App,
    tab_pos: usize,
    model: &ModelConfig,
    user_prompt: UserPrompt,
    system_prompt_override: Option<String>,
) -> AppTask {
    // Background tabs use saved options; the viewing tab uses the live pane.
    let options = app.tab_options(tab_pos);
    launch_dialog_with_options(
        app,
        tab_pos,
        model,
        user_prompt,
        system_prompt_override,
        &options,
    )
}

fn launch_dialog_with_options(
    app: &mut App,
    tab_pos: usize,
    model: &ModelConfig,
    user_prompt: UserPrompt,
    system_prompt_override: Option<String>,
    options: &PromptOptions,
) -> AppTask {
    let tab = &mut app.conversation.session_tabs[tab_pos];
    let dialog_index = tab.session.dialogs.len();
    tab.expanded_dialogs.clear();
    tab.expanded_dialogs.insert(dialog_index);
    // The newest dialog's title also heads the pane until the next send.
    let title = Session::derive_title(&user_prompt.content);
    tab.session.add_dialog(title.clone(), user_prompt.mode);
    tab.dialog_title = title;
    tab.session
        .push_turn(Turn::user(user_prompt.content.clone()));
    // `tab` borrow ends here (NLL); start_dialog takes a fresh &mut App.
    start_dialog(
        app,
        tab_pos,
        model,
        Some(user_prompt),
        system_prompt_override,
        options,
    )
}

/// Guards before dispatching a prompt to `tab_pos`: resolves the tab's model
/// and mirrors the early `start_dialog` bail-outs. On a missing workspace,
/// `interactive` dispatches also surface the workspace dialog.
pub(crate) fn prompt_dispatch_guard(
    app: &mut App,
    tab_pos: usize,
    interactive: bool,
) -> Result<ModelConfig, String> {
    let tab = &app.conversation.session_tabs[tab_pos];
    let Some(model) = session_state::tab_model_config(app, tab) else {
        return Err("no model configured for this session".into());
    };
    if app.prompt.workspace.1.as_os_str().is_empty() {
        if interactive {
            app.overlay.show_workspace_dialog = true;
        }
        return Err("no workspace configured".into());
    }
    // Mirror the model-info guard in `start_dialog`.
    if app.models.get_model_info(&model).is_none() {
        return Err("model unavailable".into());
    }
    Ok(model)
}

/// Auto-dispatch a prompt that was injected too late for the just-ended stream.
pub(super) fn dispatch_pending(app: &mut App, tab_pos: usize) -> AppTask {
    let session_id = app.conversation.session_tabs[tab_pos].session.id.clone();
    // An ACP cancel drained during the terminal-event race window suppresses
    // the relaunch; resolve any feed it may have left behind.
    if crate::acp::take_cancelled(&session_id) {
        crate::acp::end_session(&session_id, true, None);
        return AppTask::none();
    }
    // Validate guards BEFORE taking the parked prompt so it isn't lost on
    // failure; a failed guard also resolves any ACP feed still waiting on
    // this session — an unresolved feed would hang its JSON-RPC handler.
    let model = match prompt_dispatch_guard(app, tab_pos, true) {
        Ok(model) => model,
        Err(message) => {
            crate::acp::end_session(&session_id, false, Some(message));
            return AppTask::none();
        }
    };
    let Some(user_prompt) = app.conversation.take_pending_prompt(tab_pos) else {
        return AppTask::none();
    };
    app.prompt.files.enabled = false;
    launch_dialog(app, tab_pos, &model, user_prompt, None)
}

/// Hand a discarded pending prompt back to the editor, or report it when the
/// editor already holds a newer draft.
fn cancel_pending_prompt(app: &mut App, number: usize) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return AppTask::none();
    };
    let Some(prompt) = app.conversation.take_pending_prompt(pos) else {
        return AppTask::none();
    };
    // Model guidance, not a draft: discard the renew hint instead of restoring it.
    if prompt.content == RENEW_HINT_PROMPT {
        return AppTask::none();
    }
    if super::prompt::restore_draft(app, &prompt) {
        return AppTask::none();
    }
    let notice = session_state::unexecuted_prompt_notice(
        "⚠️ The pending prompt was discarded and **not executed**:",
        &prompt,
    );
    session_state::session_event(app, number, SessionEvent::Agent(AgentEvent::Notice(notice)))
}

fn resend_session(app: &mut App) -> AppTask {
    // Empty sessions have nothing to resend — guard on content, not the UI title.
    if app.conversation.viewing_is_streaming() || app.conversation.viewing().session.is_empty() {
        return AppTask::none();
    }
    let Some(model) = app.selected_model_config() else {
        return AppTask::none();
    };
    let tab_pos = app.conversation.viewing;
    let options = app.tab_options(tab_pos);
    let tab = app.conversation.viewing_mut();
    tab.expanded_dialogs.clear();
    if let Some(index) = tab.session.dialogs.len().checked_sub(1) {
        tab.expanded_dialogs.insert(index);
    }
    // `tab` borrow ends here (NLL); start_dialog takes a fresh &mut App.
    start_dialog(app, tab_pos, &model, None, None, &options)
}

/// Clone the viewing session into a new tab; needs a completed reply.
fn clone_session(app: &mut App) -> AppTask {
    if !app.conversation.viewing().session.has_reply() {
        return AppTask::none();
    }
    derive_session(app, Session::fork, "cloned")
}

/// Compact the viewing session into a new tab; needs a completed reply and no active stream.
fn compact_session(app: &mut App) -> AppTask {
    if app.conversation.viewing_is_streaming() || !app.conversation.viewing().session.has_reply() {
        return AppTask::none();
    }
    derive_session(app, Session::compact, "compacted")
}

/// Derive a copy of the viewing session into a new tab and switch to it.
fn derive_session(app: &mut App, derive: fn(&Session) -> Session, verb: &str) -> AppTask {
    let (source_id, session) = {
        let view = app.conversation.viewing();
        (view.session.id.clone(), derive(&view.session))
    };
    tracing::debug!(source = %source_id, "session {verb}");
    open_session_tab(app, session)
}

/// Ask the user to confirm deleting the viewing session from disk and resetting its tab.
fn request_delete_session(app: &mut App) {
    let tab = app.conversation.viewing();
    if tab.running() || tab.session.is_empty() {
        return;
    }
    let title = localized_header_title(app);
    app.overlay.delete_session = Some(DeleteSessionConfirm {
        tab: tab.number,
        session_id: tab.session.id.clone(),
        title,
    });
}

/// Delete a session's persisted file and replace its idle tab slot with a fresh empty session.
pub(crate) fn delete_session(app: &mut App, confirm: DeleteSessionConfirm) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(confirm.tab) else {
        return AppTask::none();
    };
    let tab = &app.conversation.session_tabs[pos];
    if tab.running() || tab.session.id != confirm.session_id {
        return AppTask::none();
    }
    let (workspace, session_id) = (tab.session.workspace.clone(), tab.session.id.clone());

    // Delete the file first; on failure keep the session and its owed reports untouched.
    if let Err(error) = tab.session.delete_file() {
        tracing::warn!(session = %session_id, "failed to delete session: {error}");
        let lang = app.settings.language;
        return show_message_dialog(
            rfd::MessageLevel::Error,
            lang.tr("Delete session failed"),
            &error,
        );
    }
    tracing::debug!(tab = confirm.tab, session = %session_id, "session deleted");
    let was_viewing = pos == app.conversation.viewing;
    let options = if was_viewing {
        app.new_tab_options()
    } else {
        app.committed_options(pos)
    };
    // The old slot may still owe its parent a task report.
    let confirm_front_changed = session_state::cancel_pending_task(app, confirm.tab);
    crabot::snapshot::cleanup(&workspace, &session_id);
    // Resolve leftover ACP feeds so their handlers cannot hang.
    crate::acp::end_session(&session_id, false, Some("session deleted".into()));
    app.conversation
        .pending_ask_queue
        .retain(|&n| n != confirm.tab);
    update_session_lists(app, &workspace, |list| {
        remove_listed_entry(list, &session_id)
    });

    app.conversation.session_tabs[pos] = SessionTab::new(confirm.tab, &options);
    let base_task = if was_viewing {
        activate_fresh_tab(app, pos)
    } else {
        AppTask::none()
    };
    session_state::subtask_confirm_followup(app, base_task, confirm_front_changed)
}

/// Delete a dialog and the history turns it owns, then repair tab UI state.
pub(crate) fn delete_dialog(app: &mut App, tab_number: usize, index: usize) -> AppTask {
    let Some(pos) = app.conversation.tab_pos(tab_number) else {
        return AppTask::none();
    };
    let tab = &mut app.conversation.session_tabs[pos];
    if tab.running() {
        return AppTask::none();
    }
    let before = tab.session.dialogs.len();
    let deleted_last = index + 1 == before;
    if !tab.session.delete_dialog(index) {
        return AppTask::none();
    }

    // A preamble split can keep the count unchanged; remap only when it dropped by one.
    if tab.session.dialogs.len() + 1 == before {
        tab.expanded_dialogs = std::mem::take(&mut tab.expanded_dialogs)
            .into_iter()
            .filter(|&dialog| dialog != index)
            .map(|dialog| if dialog > index { dialog - 1 } else { dialog })
            .collect();
    } else {
        tab.expanded_dialogs.clear();
    }
    // Flat turn indices shifted — cached expansion and source state are stale.
    tab.expanded_turns.clear();
    tab.markdown_source_turns.clear();
    let _ = tab.search.submit(&tab.session);
    // A loaded session has no dialog title from this run; leave its header alone.
    if deleted_last && !tab.dialog_title.is_empty() {
        tab.dialog_title = tab
            .session
            .dialogs
            .last()
            .map(|dialog| dialog.title.clone())
            .unwrap_or_default();
    }
    AppTask::none()
}

// ── Stream orchestration ──────────────────────────────────────────

/// Record model/options on the session, finalize its identity, and persist.
fn prepare_session_tab(
    app: &mut App,
    tab_pos: usize,
    model_config: &ModelConfig,
    workspace: PathBuf,
    options: &PromptOptions,
) {
    let tab = &mut app.conversation.session_tabs[tab_pos];
    // Workspace first: the identity collision check needs the save path.
    tab.session.workspace = workspace;
    tab.session.finalize_identity();
    tab.session.model = Some(model_config.clone());
    tab.session.options = Some(options.to_session_options());
    tab.session.save().ok();
}

/// Record the session in its workspace's list cache once, and surface it in
/// the active session list when its workspace matches the prompt's.
fn surface_session_in_list(app: &mut App, tab_pos: usize) {
    let session = &app.conversation.session_tabs[tab_pos].session;
    let Some(entry) = SessionEntry::from_session(session) else {
        return;
    };
    let workspace = session.workspace.clone();
    app.conversation
        .session_list_cache
        .entry(workspace.clone())
        .or_default();
    update_session_lists(app, &workspace, |list| {
        insert_listed_entry(list, entry.clone());
    });
}

/// Launch a dialog stream with `options`; `system_prompt_override` replaces the configured prompt.
fn start_dialog(
    app: &mut App,
    tab_pos: usize,
    model_config: &ModelConfig,
    user_prompt: Option<UserPrompt>,
    system_prompt_override: Option<String>,
    options: &PromptOptions,
) -> AppTask {
    let Some(model) = app.models.get_model_info(model_config) else {
        return AppTask::none();
    };

    let workspace = options.workspace_or(&app.prompt.workspace.1);

    prepare_session_tab(app, tab_pos, model_config, workspace.clone(), options);
    let tab_number = app.conversation.session_tabs[tab_pos].number;
    surface_session_in_list(app, tab_pos);

    // Needs `&app`, so build it before re-borrowing the tab below.
    let system_prompt = match system_prompt_override {
        Some(override_prompt) => override_prompt,
        None => {
            let client = &app.conversation.session_tabs[tab_pos].session.system_prompt;
            crabot::prompt::resolve_system_prompt(client.as_ref(), || {
                super::prompt::build_system_prompt(&app.prompt, options, &app.tools.tool_registry)
            })
        }
    };

    // A new run on this tab supersedes earlier undecided confirmations (implicit "No").
    let confirm_task = session_state::discard_subtask_confirms(app, tab_number);

    // Re-borrow for the remaining setup.
    let tab = &mut app.conversation.session_tabs[tab_pos];
    // Session id captured by the stream callback for ACP feed routing.
    let session_id = tab.session.id.clone();
    // Backfill placeholders from this stream's first turn.
    tab.session_state.backfill_from = tab.session.total_turns();

    // Fresh ask-response / task-report channels and a fresh ask deadline for this stream.
    let (ask_tx, ask_rx) = tokio::sync::mpsc::unbounded_channel();
    tab.session_state.ask_sender = Some(ask_tx);
    tab.session_state.ask_deadline = Arc::new(Mutex::new(Instant::now()));
    let (task_tx, task_rx) = tokio::sync::mpsc::unbounded_channel();
    tab.session_state.task_sender = Some(task_tx);

    let mut tools = app
        .tools
        .tool_registry
        .enabled_tools(&options.enabled_tools, &options.enabled_mcp_servers);
    // Bind the todo tool to this tab's own list so parallel sessions don't clobber each other's todos.
    if let Some(pos) = tools.iter().position(|t| t.name() == "todo") {
        tools[pos] = std::sync::Arc::new(crate::tools::todo::TodoTool::new(tab.todo_items.clone()));
    }
    // Sub-agent sessions spawned by the task tool cannot call renew.
    if tab.task_path.is_some() {
        tools.retain(|t| t.name() != "renew");
    }
    tab.end_status = None;
    tab.suppress_cancel_report = false;
    // Fresh token and retry/stop state per stream: stale state can't leak in.
    let (cancel_token, stream_gen) = tab.session_state.begin_stream();

    let request = crate::llm::AgentRequest {
        model,
        workspace,
        session_id: tab.session.id.clone(),
        system_prompt,
        user_prompt,
        tools,
        user_agent: crabot::app_title().to_string(),
        max_iterations: app.settings.max_iterations,
        stream_stall_timeout_secs: app.settings.stream_stall_timeout,
    };
    let control = crate::llm::RunControl {
        tab_number,
        injected_prompt: tab.session_state.injected_prompt.clone(),
        ask: crate::llm::AskChannel {
            receiver: ask_rx,
            deadline: tab.session_state.ask_deadline.clone(),
        },
        task_receiver: task_rx,
        cancel_token: cancel_token.clone(),
        stream_gen,
        retry_signal: tab.session_state.retry_signal.clone(),
        image_cache: tab.session_state.image_cache.clone(),
    };

    let mut history = tab.session.request_history();
    // Deepseek rejects tool-calls without a reasoning part — patch the request copy.
    if model_config.model_id.starts_with("deepseek") {
        fix_history(&mut history);
    }

    let scroll_task = if tab_pos == app.conversation.viewing {
        AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::End))
    } else {
        AppTask::none()
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Message>(128);
    let handle = crate::app::task::tokio_handle();
    let producer = handle.spawn(async move {
        let cancel = cancel_token.clone();
        let mut callback = move |msg: AgentEvent| {
            let cancel = cancel.clone();
            let tx = tx.clone();
            // Feed the ACP bridge while the stream runs (sync, non-blocking).
            crate::acp::forward_event(&session_id, &msg);
            let msg = SessionEvent::Agent(msg);
            async move {
                let ok = tx
                    .send(Message::Conversation(ConversationEvent::SessionEvent(
                        tab_number, msg,
                    )))
                    .await
                    .is_ok();
                if cancel.is_cancelled() { false } else { ok }
            }
            .boxed()
        };
        crate::llm::send_stream(request, control, history, &mut callback).await;
    });
    AppTask::batch([scroll_task, AppTask::stream(rx, producer), confirm_task])
}

/// Refresh the session list dropdown entries from disk.
pub(crate) fn refresh_session_list(workspace: PathBuf) -> AppTask {
    if workspace.as_os_str().is_empty() {
        return AppTask::none();
    }
    AppTask::perform(
        async move {
            let path = workspace.clone();
            let entries = tokio::task::spawn_blocking(move || list_entries(&path))
                .await
                .unwrap_or_default();
            (workspace, entries)
        },
        |(workspace, entries)| {
            Message::Conversation(ConversationEvent::SessionListLoaded(workspace, entries))
        },
    )
}
