use iced::{Task, widget, window};

use crabot::HashSetExt;
use crabot::chat::{Turn, TurnBody, markdown_to_plain};
use crabot::model::ModelConfig;
use crabot::session::{RENEW_HINT_PROMPT, Session, fix_history};
use crabot::user::{ATTACHMENT_ONLY_PROMPT, AttachmentKind, UserAttachment, UserPrompt, WorkMode};
use futures::{SinkExt, future::FutureExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::app::session_state::{
    self, AskAction, SessionEvent, SpawnKind, SuccessorSpawn, TASK_DROPPED, fail_task_spawn,
};
use crate::app::session_tab::{SessionTab, SourceBody, prune_stale_markdown_sources};
use crate::app::snapshot;
use crate::app::{
    App, AttachmentPreview, ConversationEvent, DeleteDialogConfirm, FocusedTarget, Message,
    PreviewContent, PromptOptions, TabBarScrollState,
};
use crate::system;
use crate::tools::process;
use crate::views::center_pane::{PREVIEW_MAX_HEIGHT, PREVIEW_MAX_WIDTH};
use crate::views::export;
use crate::views::model_config::MultiModelState;
use crate::views::session_list::{
    SessionEntry, append_older_entries, fetch_older_entries, insert_listed_entry, list_entries,
    mark_loading, relabel_actions, restore_load_earlier,
};
use crate::views::session_tabs::TAB_SCROLL_STEP;
use crate::views::{self, ASK_INPUT, SCROLL_STEP, reveal_ask, scroll_to_end};

/// Direction of tab-bar for scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabBarDirection {
    Left,
    Right,
}

/// Close the session-header actions popup menu, if open.
fn close_header_menu(app: &mut App) {
    app.conversation.header_menu_open = false;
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
    main: window::Id,
    level: rfd::MessageLevel,
    title: &str,
    description: &str,
) -> Task<Message> {
    let dialog = rfd::AsyncMessageDialog::new()
        .set_level(level)
        .set_title(title)
        .set_description(description);
    window::run(main, move |window| dialog.set_parent(window)).then(|dialog| {
        Task::perform(dialog.show(), |_| {
            Message::Conversation(ConversationEvent::ExportSessionHtmlDone(
                export::ExportOutcome::Cancelled,
            ))
        })
    })
}

/// Scroll the tab bar by `delta` pixels, clamping to valid range.
fn scroll_tab_bar(s: &mut TabBarScrollState, delta: f32) -> Task<Message> {
    let new_x = (s.offset + delta).clamp(0.0, s.max_offset());
    s.offset = new_x;
    crate::views::session_tabs::scroll_tab_bar_to(new_x).discard()
}

/// Pin the viewport, then deliver the event built for the viewing tab's number.
fn pin_scroll_then(
    app: &App,
    event: impl Fn(usize) -> ConversationEvent + Send + 'static,
) -> Task<Message> {
    let tab_number = app.conversation.viewing().number;
    views::pin_scroll()
        .then(move |()| Task::done(event(tab_number)))
        .map(Message::Conversation)
}

/// Set raw source for a `(turn, body)` to `show`, or clear all when `None`.
pub(crate) fn set_markdown_source(
    app: &App,
    change: Option<(usize, SourceBody, bool)>,
) -> Task<Message> {
    pin_scroll_then(app, move |tab_number| {
        ConversationEvent::ApplyMarkdownSource(tab_number, change)
    })
}

pub(crate) fn update(app: &mut App, event: ConversationEvent) -> Task<Message> {
    match event {
        ConversationEvent::NavigateSession(up) => {
            return navigate_session(app, up);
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
        ConversationEvent::ToggleHeaderActionsMenu => {
            app.conversation.header_menu_open = !app.conversation.header_menu_open;
        }
        ConversationEvent::CopySessionTitle => {
            close_header_menu(app);
            return iced::clipboard::write(localized_header_title(app)).discard();
        }
        ConversationEvent::Copy { text, markdown } => {
            let text = if markdown {
                markdown_to_plain(&text)
            } else {
                text
            };
            return iced::clipboard::write(text).discard();
        }
        ConversationEvent::ResendSessionHistory => {
            close_header_menu(app);
            return resend_session(app);
        }
        ConversationEvent::CloneSession => {
            close_header_menu(app);
            return clone_session(app);
        }
        ConversationEvent::CompactSession => {
            close_header_menu(app);
            return compact_session(app);
        }
        ConversationEvent::ExportSessionHtml => {
            close_header_menu(app);
            return export_session_html(app);
        }
        ConversationEvent::ExportSessionHtmlDone(outcome) => match outcome {
            export::ExportOutcome::Cancelled | export::ExportOutcome::Saved => {}
            export::ExportOutcome::SavedButNotOpened(error) => {
                let lang = app.settings.language;
                return show_message_dialog(
                    app.main_window,
                    rfd::MessageLevel::Warning,
                    lang.tr("Export saved"),
                    &error,
                );
            }
            export::ExportOutcome::Failed(error) => {
                let lang = app.settings.language;
                return show_message_dialog(
                    app.main_window,
                    rfd::MessageLevel::Error,
                    lang.tr("Export session failed"),
                    &error,
                );
            }
        },
        ConversationEvent::AppClosing => {
            app.conversation.stop();
            crate::acp::stop(app);
            app.save_settings();
            snapshot::cleanup_snapshots(app);
            process::shutdown();
            return iced::exit();
        }
        ConversationEvent::NewSession => {
            let options = app.new_tab_options();
            return new_session(app, options, String::new());
        }
        ConversationEvent::LoadSession(entry) => return load_session(app, entry),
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
            // Only apply if the workspace hasn't changed while the scan was in flight.
            if scan.workspace == app.prompt.workspace.1 {
                app.prompt.agents_md_exists = scan.agents_md_exists;
                app.prompt.agents_md.1 = scan.agents_md_content;
                if let Some(preferred) = scan.agents_md_preferred {
                    app.prompt.agents_md.0 = preferred && scan.agents_md_exists;
                }
            }
            return Task::none();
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
            tab.search.invalidate_offsets();
            app.layout.focused = None;
        }
        ConversationEvent::SetMarkdownSource(turn, body, show) => {
            return set_markdown_source(app, Some((turn, body, show)));
        }
        ConversationEvent::ApplyMarkdownSource(tab_number, change) => {
            if app.conversation.viewing_tab_number() != tab_number {
                return Task::none();
            }
            let tab = app.conversation.viewing_mut();
            if let Some((turn, body, show)) = change {
                tab.markdown_source_turns.set((turn, body), show);
                prune_stale_markdown_sources(&tab.session, &mut tab.markdown_source_turns);
            } else {
                tab.markdown_source_turns.clear();
            }
            tab.search.invalidate_offsets();
        }
        ConversationEvent::ToggleAttachmentPreview(path, kind) => {
            return toggle_attachment_preview(app, path, kind);
        }
        ConversationEvent::AttachmentPreviewLoaded(number, path, generation, result) => {
            let Some(pos) = app.conversation.tab_pos(number) else {
                // Tab closed while loading — drop the stale preview.
                return Task::none();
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
                tab.search.invalidate_offsets();
            }
        }
        ConversationEvent::ToggleDialogExpand(index) => {
            let tab = app.conversation.viewing();
            if !tab.expanded_dialogs.contains(&index) {
                // Pause following so stream chunks don't re-snap to the end while the dialog is open.
                tab.session_state.pause_auto_scroll();
            }
            app.layout.focused = None;
            // Pin the current offset before the layout changes, then toggle.
            return pin_scroll_then(app, move |tab_number| {
                ConversationEvent::ApplyDialogExpand(tab_number, index)
            });
        }
        ConversationEvent::ApplyDialogExpand(tab_number, index) => {
            if app.conversation.viewing_tab_number() != tab_number {
                return Task::none();
            }
            let tab = app.conversation.viewing_mut();
            let collapsing = tab.expanded_dialogs.contains(&index);
            tab.expanded_dialogs.set(index, !collapsing);
            if collapsing {
                // Collapsing a dialog also collapses its tool turns, so
                // re-expanding shows compact headers instead of full results.
                collapse_tool_turns(tab, Some(index));
            }
            tab.search.invalidate_offsets();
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
            tab.search.invalidate_offsets();
            app.layout.focused = None;
        }
        ConversationEvent::DialogHoverEnter(index) => {
            app.conversation.hovered_dialog = Some(index);
        }
        ConversationEvent::DialogHoverExit(index) => {
            if app.conversation.hovered_dialog == Some(index) {
                app.conversation.hovered_dialog = None;
            }
        }
        ConversationEvent::RequestDeleteDialog(index) => {
            let lang = app.settings.language;
            let tab = app.conversation.viewing();
            if tab.running() || index >= tab.session.dialogs.len() {
                return Task::none();
            }
            let dialog = &tab.session.dialogs[index];
            let title = views::dialog_header_title(dialog, index, lang);
            let ask = tab.session.dialog_is_ask(index);
            app.overlay.delete_dialog = Some(DeleteDialogConfirm {
                tab: tab.number,
                index,
                title,
                ask,
            });
            app.conversation.hovered_dialog = None;
        }
        ConversationEvent::SessionPickerFocused => {
            app.layout.focused = Some(FocusedTarget::SessionPicker);
        }
        ConversationEvent::DefocusSessionPicker => {
            app.layout.focused = None;
        }
        ConversationEvent::AskInputChanged(input) => {
            app.conversation.viewing_mut().session_state.ask_input = input;
        }
        ConversationEvent::TurnOffsetsMeasured(tab_number, generation, offsets, target_y) => {
            let Some(pos) = app.conversation.tab_pos(tab_number) else {
                // Tab was closed while measurement was in flight — discard.
                return Task::none();
            };
            let tab = &mut app.conversation.session_tabs[pos];
            tab.search.handle_offsets(generation, offsets);
            // Only scroll if the originating tab is still being viewed;
            // otherwise store the offsets silently so the next switch-to-tab
            // can use cached values without disrupting the current view.
            if pos == app.conversation.viewing {
                return views::scroll_to(target_y).discard();
            }
        }
        ConversationEvent::TabBarScrollLeftHold => {
            app.conversation.tab_bar_held_direction = Some(TabBarDirection::Left);
            return scroll_tab_bar(&mut app.conversation.tab_bar_scroll, -TAB_SCROLL_STEP);
        }
        ConversationEvent::TabBarScrollRightHold => {
            app.conversation.tab_bar_held_direction = Some(TabBarDirection::Right);
            return scroll_tab_bar(&mut app.conversation.tab_bar_scroll, TAB_SCROLL_STEP);
        }
        ConversationEvent::TabBarScrollTick => {
            let dir = match app.conversation.tab_bar_held_direction {
                Some(d) => d,
                None => return Task::none(),
            };
            let can_scroll = match dir {
                TabBarDirection::Left => app.conversation.tab_bar_scroll.can_scroll_left(),
                TabBarDirection::Right => app.conversation.tab_bar_scroll.can_scroll_right(),
            };
            if !can_scroll {
                return Task::none();
            }
            let delta = match dir {
                TabBarDirection::Left => -TAB_SCROLL_STEP,
                TabBarDirection::Right => TAB_SCROLL_STEP,
            };
            return scroll_tab_bar(&mut app.conversation.tab_bar_scroll, delta);
        }
        ConversationEvent::TabBarArrowEnter(dir) => {
            app.conversation.tab_bar_hovered_direction = Some(dir);
        }
        ConversationEvent::TabBarArrowExit => {
            app.conversation.tab_bar_hovered_direction = None;
        }
    }
    Task::none()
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
fn toggle_attachment_preview(app: &mut App, path: String, kind: AttachmentKind) -> Task<Message> {
    let workspace = app.prompt.workspace.1.clone();
    let tab = app.conversation.viewing_mut();
    let was_open = tab.attachment_previews.remove(&path).is_some();
    tab.search.invalidate_offsets();
    app.layout.focused = None;
    if was_open {
        return Task::none();
    }

    tab.preview_generation += 1;
    let generation = tab.preview_generation;
    tab.attachment_previews
        .insert(path.clone(), AttachmentPreview::Loading(generation));
    let tab_number = tab.number;

    let load_path = path.clone();
    Task::perform(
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
            Ok(PreviewContent::Image(
                iced::widget::image::Handle::from_rgba(preview.width, preview.height, preview.rgba),
            ))
        }
        AttachmentKind::Text => crabot::tools::read_text_attachment(&resolved).map(|text| {
            PreviewContent::Text(crabot::chat::attachment_text(path, text.as_deref()).into())
        }),
    }
}

/// Open a save dialog and export the viewing session to an HTML file.
fn export_session_html(app: &App) -> Task<Message> {
    let lang = app.settings.language;
    let tab = app.conversation.viewing();
    let title = localized_header_title(app);
    let file_name = export::default_export_filename(&title);
    let session = tab.session.clone();
    let expanded_dialogs = tab.expanded_dialogs.clone();
    let expanded_turns = tab.expanded_turns.clone();

    // Async save dialog (sync blocks the executor); rendering/writing run
    // off-thread via spawn_blocking.
    Task::perform(
        async move {
            let Some(handle) = rfd::AsyncFileDialog::new()
                .set_file_name(file_name)
                .save_file()
                .await
            else {
                return export::ExportOutcome::Cancelled;
            };
            let path = handle.path().to_path_buf();
            tokio::task::spawn_blocking(move || {
                let html = export::render_session_html(
                    &session,
                    &title,
                    lang,
                    &expanded_dialogs,
                    &expanded_turns,
                );
                if let Err(e) = std::fs::write(&path, html) {
                    return export::ExportOutcome::Failed(
                        lang.tr("Failed to write {}: {e}")
                            .replacen("{}", &path.display().to_string(), 1)
                            .replacen("{e}", &e.to_string(), 1),
                    );
                }
                match open::that(&path) {
                    Ok(()) => export::ExportOutcome::Saved,
                    Err(e) => export::ExportOutcome::SavedButNotOpened(
                        lang.tr("Wrote {} but could not open it in a browser: {e}")
                            .replacen("{}", &path.display().to_string(), 1)
                            .replacen("{e}", &e.to_string(), 1),
                    ),
                }
            })
            .await
            .unwrap_or_else(|e| {
                export::ExportOutcome::Failed(format!("{}: {e}", lang.tr("Export task failed")))
            })
        },
        |result| Message::Conversation(ConversationEvent::ExportSessionHtmlDone(result)),
    )
}

/// Push a tab onto the conversation, clear focus, and return its position.
fn push_tab(app: &mut App, tab: SessionTab) -> usize {
    let pos = app.conversation.session_tabs.len();
    app.conversation.session_tabs.push(tab);
    app.layout.focused = None;
    pos
}

/// New session tab that becomes the viewing one (user/renew/ACP tabs);
/// `parent` is the spawning session's id, empty for user tabs.
pub(crate) fn new_session(app: &mut App, options: PromptOptions, parent: String) -> Task<Message> {
    let pos = spawn_tab(app, options, parent);
    let options_task = app.set_viewing(pos);

    // Fresh tab has no saved scroll offset — scroll to top.
    views::scroll_to_start().discard().chain(options_task)
}

/// Create a tab with the next number and `parent`'s session id, then push it.
fn spawn_tab(app: &mut App, options: PromptOptions, parent: String) -> usize {
    let number = app.conversation.next_tab_number();
    let mut tab = SessionTab::new(number, options);
    tracing::debug!(tab = number, parent = %parent, "new session tab opened");
    tab.session.parent = parent;
    push_tab(app, tab)
}

/// Restore app state to match the tab at `pos`.
fn restore_viewing_tab(app: &mut App, pos: usize) -> Task<Message> {
    let scroll_offset = app.conversation.session_tabs[pos].scroll_offset;
    let options_task = app.set_viewing(pos);
    views::scroll_to(scroll_offset)
        .discard()
        .chain(options_task)
}

/// Show `session` in a new tab, surface it in the picker, and switch to it.
fn open_session_tab(app: &mut App, session: Session, options: PromptOptions) -> Task<Message> {
    let number = app.conversation.next_tab_number();
    let pos = push_tab(app, SessionTab::from_session(number, session, options));
    tracing::debug!(tab = number, "session opened in a new tab");
    surface_session_in_list(app, pos);
    restore_viewing_tab(app, pos)
}

/// `options` pointed at `session`'s stored model when it has one.
fn session_options(app: &App, mut options: PromptOptions, session: &Session) -> PromptOptions {
    if let Some(label) = session
        .model
        .as_ref()
        .and_then(|model| app.models.find_label(model))
    {
        options.selected_model = label;
    }
    options
}

/// Switch the viewing tab to the one with the given number.
pub(super) fn switch_tab(app: &mut App, number: usize) -> Task<Message> {
    close_header_menu(app);
    let Some(pos) = app.conversation.tab_pos(number) else {
        return Task::none();
    };
    if pos == app.conversation.viewing {
        return Task::none();
    }

    app.layout.focused = None;
    // Remove from pending-ask queue — the user is now viewing this tab.
    app.conversation.pending_ask_queue.retain(|&n| n != number);

    let restore_task = restore_viewing_tab(app, pos);

    restore_task.chain(reveal_pending_ask(app, pos))
}

/// Whether the tab at `pos` has a pending ask request awaiting an answer.
fn has_pending_ask(app: &App, pos: usize) -> bool {
    app.conversation.session_tabs[pos]
        .session_state
        .ask_request
        .is_some()
}

/// Scroll to and focus the ask controls of a tab with a pending question.
fn reveal_pending_ask(app: &App, pos: usize) -> Task<Message> {
    if has_pending_ask(app, pos) {
        reveal_ask().discard()
    } else {
        Task::none()
    }
}

/// Switch to the tab at the given 1-based position; digit 0 means the last tab.
fn switch_tab_by_digit(app: &mut App, digit: usize) -> Task<Message> {
    let tabs = &app.conversation.session_tabs;
    let number = if digit == 0 {
        tabs.last().map(|t| t.number)
    } else {
        tabs.get(digit - 1).map(|t| t.number)
    };
    match number {
        Some(n) => switch_tab(app, n),
        None => Task::none(),
    }
}

/// Close the tab with the given number.
///
/// Running tabs cannot be closed (the close button is disabled).
/// The last remaining tab is replaced with a fresh one.
fn close_tab(app: &mut App, number: usize) -> Task<Message> {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return Task::none();
    };
    if app.conversation.session_tabs[pos].running() {
        return Task::none();
    }
    let was_viewing = pos == app.conversation.viewing;
    // The last tab is replaced by a fresh one inheriting the closed tab's options.
    let replacement = (app.conversation.session_tabs.len() == 1).then(|| app.new_tab_options());
    // A child stopped with "No" still owes its parent a task result.
    session_state::cancel_pending_task(app, number);
    let removed_session = &app.conversation.session_tabs[pos].session;
    tracing::debug!(tab = number, session = %removed_session.id, "session tab closed");
    snapshot::cleanup(&removed_session.workspace, &removed_session.id);
    // Resolve any ACP feed still registered for this session so its handler cannot hang.
    crate::acp::end_session(&removed_session.id, false, Some("session closed".into()));
    app.conversation.session_tabs.remove(pos);
    // Clean up the pending-ask queue — the tab is gone. Queued task requests
    // need a waiting stream, and a streaming tab cannot be closed.
    app.conversation.pending_ask_queue.retain(|&n| n != number);

    if let Some(options) = replacement {
        app.conversation.viewing = spawn_tab(app, options, String::new());
    } else if pos < app.conversation.viewing {
        app.conversation.viewing -= 1;
    } else if app.conversation.viewing >= app.conversation.session_tabs.len() {
        app.conversation.viewing = app.conversation.session_tabs.len().saturating_sub(1);
    }

    app.layout.focused = None;

    // Restore the newly-viewed tab's state (options + scroll) if the closed tab was viewing.
    if was_viewing {
        return restore_viewing_tab(app, app.conversation.viewing);
    }
    Task::none()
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

fn load_session(app: &mut App, entry: SessionEntry) -> Task<Message> {
    if let Some(before) = entry.load_before() {
        return load_earlier_sessions(app, before.to_owned());
    }
    if !entry.is_session() {
        return Task::none();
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
        tab.search.invalidate_offsets();
        if existing != app.conversation.viewing {
            // Keep the picker focused so arrow-key navigation continues to work,
            // unless the target tab has a pending ask (whose input wins focus).
            let has_ask = has_pending_ask(app, existing);
            let task = switch_tab(app, app.conversation.session_tabs[existing].number);
            if !has_ask {
                app.layout.focused = Some(FocusedTarget::SessionPicker);
            }
            return task;
        }
        return Task::none();
    }

    let session = match Session::load(&entry.path) {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!("Failed to load session: {error}");
            return Task::none();
        }
    };
    let mut options = session_options(app, app.capture_options(), &session);
    // A loaded session restores the tools it last sent.
    options.seed_tools_from_session(&session);
    // A running tab keeps its stream, so the session opens in a new tab.
    if app.conversation.viewing_is_streaming() {
        return open_session_tab(app, session, options);
    }
    // An idle tab takes the session over, keeping its number.
    let number = app.conversation.viewing_tab_number();
    // The replaced tab may owe its parent a task result.
    session_state::cancel_pending_task(app, number);
    *app.conversation.viewing_mut() = SessionTab::from_session(number, session, options);
    // Refresh the live pane and scroll to the loaded session's start.
    restore_viewing_tab(app, app.conversation.viewing)
}

/// Load the next batch of older months into the session dropdown.
fn load_earlier_sessions(app: &mut App, before: String) -> Task<Message> {
    let workspace = app.prompt.workspace.1.clone();
    let lang = app.settings.language;
    // Repeat clicks and stale snapshots find no clickable row to swap.
    if !mark_loading(&mut app.conversation.session_list, &before, lang) {
        return Task::none();
    }
    if let Some(cached) = app.conversation.session_list_cache.get_mut(&workspace) {
        mark_loading(cached, &before, lang);
    }
    Task::perform(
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

fn navigate_session(app: &mut App, up: bool) -> Task<Message> {
    let viewing_is_streaming = app.conversation.viewing_is_streaming();
    let list_empty = app.conversation.session_list.is_empty();
    let is_picker_focused = app.layout.focused == Some(FocusedTarget::SessionPicker);

    // A pick opens a new tab while running, so arrows must not navigate.
    if !is_picker_focused || viewing_is_streaming || list_empty {
        let task = views::scroll_by(if up { -SCROLL_STEP } else { SCROLL_STEP });
        return if up {
            session_state::pause_and_scroll(app, task)
        } else {
            task.discard()
        };
    }

    let current = app
        .conversation
        .session_list
        .iter()
        .position(|entry| entry.id == app.conversation.viewing().session.id);

    // Find the next session entry, wrapping around the list.
    let next_idx = |idx: usize, up: bool| -> Option<usize> {
        let len = app.conversation.session_list.len();
        let step = |i: usize| {
            if up {
                i.checked_sub(1).unwrap_or(len - 1)
            } else {
                (i + 1) % len
            }
        };
        let start = step(idx);
        let mut i = start;
        loop {
            if app.conversation.session_list[i].is_session() {
                return Some(i);
            }
            i = step(i);
            if i == start {
                return None; // no sessions to navigate to
            }
        }
    };

    let entry = current
        .and_then(|idx| next_idx(idx, up))
        .map(|i| app.conversation.session_list[i].clone());
    entry.map_or_else(Task::none, |entry| {
        Task::done(Message::Conversation(ConversationEvent::LoadSession(entry)))
    })
}

// ── ask tool ───────────────────────────────────────────────────────

fn ask_action(app: &mut App, action: AskAction) -> Task<Message> {
    let result = match action {
        AskAction::OptionSelected(option) => {
            app.conversation.viewing_mut().session_state.ask_input = option;
            return Task::none();
        }
        AskAction::Extend => {
            app.conversation
                .viewing_mut()
                .session_state
                .extend_ask_deadline();
            return Task::none();
        }
        AskAction::Ok => Ok(app.conversation.viewing().session_state.ask_input.clone()),
        AskAction::YouDecide => Ok("No preference. Use your best judgment.".into()),
        AskAction::EnterAnswer => {
            let state = &mut app.conversation.viewing_mut().session_state;
            state.ask_custom_input = !state.ask_custom_input;
            return if state.ask_custom_input {
                widget::operation::focus(ASK_INPUT.clone())
            } else {
                Task::none()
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

/// Options for a successor spawned from `parent_pos`: the parent's pane state
/// with the spawn's own model, preamble, and workspace applied.
fn successor_options(
    app: &App,
    parent_pos: Option<usize>,
    spawn: &SuccessorSpawn,
) -> PromptOptions {
    let mut options = parent_pos.map_or_else(|| app.new_tab_options(), |pos| app.tab_options(pos));
    options.files_enabled = true;
    options.selected_model = spawn.selected_model.clone();
    options.selected_preamble = spawn.selected_preamble.clone();
    options.workspace = spawn.workspace.clone();
    options
}

/// Complete a renew spawn once its workspace scan has landed off-thread.
fn continue_renew_spawn(app: &mut App, spawn: SuccessorSpawn) -> Task<Message> {
    let parent_pos = app.conversation.tab_pos(spawn.number);
    let parent_id = parent_pos
        .map(|p| app.conversation.session_tabs[p].session.id.clone())
        .unwrap_or_default();
    let options = successor_options(app, parent_pos, &spawn);
    let new_task = new_session(app, options, parent_id);
    let tab_pos = app.conversation.viewing;
    let SpawnKind::Renew { mode } = &spawn.kind else {
        return Task::none();
    };
    let user_prompt = UserPrompt::new(*mode, spawn.prompt, spawn.workspace_tree);
    let launch_task = launch_dialog(app, tab_pos, &spawn.model, user_prompt, None);
    new_task.chain(launch_task)
}

/// Complete a task-tool spawn once its workspace scan and preamble read finish.
fn continue_task_spawn(app: &mut App, spawn: SuccessorSpawn) -> Task<Message> {
    // The scan is done: this spawn's reserved slot becomes the spawned tab.
    app.conversation.release_task_slot();
    let SpawnKind::Task {
        call_id,
        title,
        preamble,
    } = &spawn.kind
    else {
        return Task::none();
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
    let options = successor_options(app, Some(parent_pos), &spawn);
    let parent = &app.conversation.session_tabs[parent_pos];
    let parent_path = parent.task_path.clone();
    let parent_id = parent.session.id.clone();
    // Spawn in the background — the parent keeps the view; the new tab shows
    // a running indicator and can be clicked to inspect.
    let tab_pos = spawn_tab(app, options, parent_id);
    let tab_model_label = app.models.find_label(&spawn.model);
    {
        let tab = &mut app.conversation.session_tabs[tab_pos];
        let mut task_path = parent_path.unwrap_or_else(|| vec![spawn.number]);
        task_path.push(tab.number);
        tab.task_path = Some(task_path);
        tab.task_call_id = Some(call_id.clone());
        tab.pane.drop_task_filtered_tools();
        // The tab already carries `spawn.selected_model`; prefer its resolved label.
        if let Some(label) = tab_model_label {
            tab.pane.selected_model = label;
        }
        // Set the tool-provided title before the first save so the Meta line carries it.
        if let Some(title) = title.clone().filter(|t| !t.trim().is_empty()) {
            tab.session.title = title;
        }
    }
    // Compose from the tab's own options, not the live pane's.
    let tab_options = &app.conversation.session_tabs[tab_pos].pane;
    let system_prompt = preamble.as_deref().map(|preamble| {
        system::compose(
            &app.prompt,
            tab_options,
            Some(preamble),
            &app.tools.tool_registry,
        )
    });
    let user_prompt = UserPrompt::new(None, spawn.prompt, spawn.workspace_tree);
    launch_dialog(app, tab_pos, &spawn.model, user_prompt, system_prompt)
}

/// Handle search-bar events on the viewing tab.
fn search_event(app: &mut App, event: crate::views::SearchEvent) -> Task<Message> {
    let tab_number = app.conversation.viewing_tab_number();
    let tab = app.conversation.viewing_mut();
    views::search_bar::update_on(event, tab, tab_number).map(Message::Conversation)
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
    let raw = app.prompt.user_prompt.text();
    let content = crabot::tools::normalize_newlines(&raw);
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
    app.prompt.attachment_menu_expanded = false;
    app.prompt.recipe_dropdown_expanded = false;
    app.prompt.user_prompt.clear();
    (mode, with_tree, attachments)
}

/// Refuse attachments that disappeared after selection without clearing the prompt.
fn missing_attachment_guard(app: &App) -> Option<Task<Message>> {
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
        app.main_window,
        rfd::MessageLevel::Warning,
        lang.tr("Attachment not sent"),
        &body,
    ))
}

/// Refuse missing attachments or images unsupported by `model`.
fn attachment_send_guard(app: &App, model: &ModelConfig) -> Option<Task<Message>> {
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
            app.main_window,
            rfd::MessageLevel::Warning,
            lang.tr("Images not supported"),
            lang.tr(
                "The selected model does not accept image input. Remove the image attachments or choose a vision-capable model.",
            ),
        ));
    }
    None
}

pub(crate) fn send_prompt(app: &mut App) -> Task<Message> {
    if app
        .conversation
        .viewing()
        .multi_model
        .is_active(&app.models)
    {
        return send_multi_prompt(app);
    }
    let Some(content) = normalized_prompt_content(app) else {
        return Task::none();
    };
    let Some(model) = app.selected_model_config() else {
        return Task::none();
    };
    if app.prompt.workspace.1.as_os_str().is_empty() {
        app.overlay.show_workspace_dialog = true;
        return Task::none();
    }
    if let Some(task) = attachment_send_guard(app, &model) {
        return task;
    }

    // Idle send starts a new dialog: reset the snapshot scope so write/edit re-captures.
    if !app.conversation.viewing_is_streaming() {
        snapshot::clear_snapshots(app.conversation.viewing_mut());
    }

    let (mode, with_tree, attachments) = take_prompt_draft(app);
    let tab_number = app.conversation.viewing_tab_number();

    // Unchecked path: launch directly with no workspace tree.
    if !with_tree {
        return dispatch_prompt(
            app,
            app.conversation.viewing,
            &model,
            UserPrompt::new(mode, content, None).with_attachments(attachments),
        );
    }

    // Rebuild the tree at send time so the model sees the current workspace layout.
    let workspace = app.prompt.workspace.1.clone();
    Task::perform(
        async move {
            let files_tree = super::prompt::scan_files_tree(workspace).await;
            PendingSend {
                tab_number,
                content,
                mode,
                model,
                files_tree,
                attachments,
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
) -> Task<Message> {
    let tab = &mut app.conversation.session_tabs[tab_pos];
    if tab.running() {
        tab.session_state.inject_prompt(user_prompt);
        return Task::none();
    }
    launch_dialog(app, tab_pos, model, user_prompt, None)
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
}

/// Complete a checked-path send once the off-thread tree scan lands.
fn continue_send_with_fresh_tree(app: &mut App, pending: PendingSend) -> Task<Message> {
    let PendingSend {
        tab_number,
        content,
        mode,
        model,
        files_tree,
        attachments,
    } = pending;
    let Some(tab_pos) = app.conversation.tab_pos(tab_number) else {
        return Task::none();
    };
    let tree = (!files_tree.is_empty()).then_some(files_tree);
    dispatch_prompt(
        app,
        tab_pos,
        &model,
        UserPrompt::new(mode, content, tree).with_attachments(attachments),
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
fn send_multi_prompt(app: &mut App) -> Task<Message> {
    let targets: Vec<(String, ModelConfig)> = app
        .conversation
        .viewing()
        .multi_model
        .selected_sources(&app.models)
        .map(|(label, cfg)| (label.to_string(), cfg.clone()))
        .collect();
    if targets.is_empty() {
        return Task::none();
    }
    let Some(content) = normalized_prompt_content(app) else {
        return Task::none();
    };

    // Validate the whole batch before consuming the draft so failures are atomic.
    if app.prompt.workspace.1.as_os_str().is_empty() {
        app.overlay.show_workspace_dialog = true;
        return Task::none();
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
                app.main_window,
                rfd::MessageLevel::Warning,
                lang.tr("Images not supported"),
                &body,
            );
        }
    }

    let source_tab_number = app.conversation.viewing_tab_number();
    let reuse_empty_source = can_reuse_empty_tab(app.conversation.viewing());
    let multi_model = app.conversation.viewing().multi_model.clone();
    let (mode, with_tree, attachments) = take_prompt_draft(app);
    let options = app.capture_options();

    let mut pending = PendingMultiSend {
        source_tab_number,
        reuse_empty_source,
        multi_model,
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
    Task::perform(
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
    multi_model: MultiModelState,
    with_tree: bool,
    prompt: UserPrompt,
    targets: Vec<(String, ModelConfig)>,
    options: PromptOptions,
}

/// Restore a failed batch's draft, or report it on the source session if the editor has newer text.
fn restore_multi_draft(app: &mut App, pending: &PendingMultiSend) -> Task<Message> {
    if super::prompt::restore_draft(app, &pending.prompt) {
        app.prompt.files.enabled |= pending.with_tree;
        return Task::none();
    }
    if app
        .conversation
        .tab_pos(pending.source_tab_number)
        .is_none()
    {
        return Task::none();
    }
    let lang = app.settings.language;
    let reason = lang.tr(
        "⚠️ Multi-model prompt was **not executed** because a selected model became unavailable:",
    );
    let notice = session_state::unexecuted_prompt_notice(reason, &pending.prompt);
    session_state::session_event(app, pending.source_tab_number, SessionEvent::Notice(notice))
}

/// Create (or reuse for the first target) the target sessions and launch all streams.
fn launch_multi_sessions(app: &mut App, pending: PendingMultiSend) -> Task<Message> {
    if pending.targets.is_empty() {
        return Task::none();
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
            app.main_window,
            rfd::MessageLevel::Warning,
            lang.tr("Model unavailable"),
            &body,
        );
        return Task::batch([restore_multi_draft(app, &pending), dialog]);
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
        let pos = match reused {
            Some(pos) => {
                let tab = &mut app.conversation.session_tabs[pos];
                tab.pane.selected_model.clone_from(label);
                tab.pane.files_enabled = false;
                pos
            }
            None => {
                let options = PromptOptions {
                    selected_model: label.clone(),
                    files_enabled: false,
                    ..pending.options.clone()
                };
                spawn_tab(app, options, String::new())
            }
        };
        // Sending leaves the Multi tab's checked items unchanged on every target.
        app.conversation.session_tabs[pos].multi_model = pending.multi_model.clone();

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
            &pending.options,
        ));
    }

    // Switch to the first target only if the user is still on the source tab.
    if app.conversation.viewing != first_pos
        && app.conversation.viewing_tab_number() == pending.source_tab_number
    {
        tasks.push(views::scroll_to_end().discard());
        tasks.push(app.set_viewing(first_pos));
    }

    Task::batch(tasks)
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
) -> Task<Message> {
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
) -> Task<Message> {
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
pub(super) fn dispatch_pending(app: &mut App, tab_pos: usize) -> Task<Message> {
    let session_id = app.conversation.session_tabs[tab_pos].session.id.clone();
    // An ACP cancel drained during the terminal-event race window suppresses
    // the relaunch; resolve any feed it may have left behind.
    if crate::acp::take_cancelled(&session_id) {
        crate::acp::end_session(&session_id, true, None);
        return Task::none();
    }
    // Validate guards BEFORE taking the parked prompt so it isn't lost on
    // failure; a failed guard also resolves any ACP feed still waiting on
    // this session — an unresolved feed would hang its JSON-RPC handler.
    let model = match prompt_dispatch_guard(app, tab_pos, true) {
        Ok(model) => model,
        Err(message) => {
            crate::acp::end_session(&session_id, false, Some(message));
            return Task::none();
        }
    };
    let Some(user_prompt) = app.conversation.take_pending_prompt(tab_pos) else {
        return Task::none();
    };
    app.prompt.files.enabled = false;
    launch_dialog(app, tab_pos, &model, user_prompt, None)
}

/// Hand a discarded pending prompt back to the editor, or report it when the
/// editor already holds a newer draft.
fn cancel_pending_prompt(app: &mut App, number: usize) -> Task<Message> {
    let Some(pos) = app.conversation.tab_pos(number) else {
        return Task::none();
    };
    let Some(prompt) = app.conversation.take_pending_prompt(pos) else {
        return Task::none();
    };
    // Model guidance, not a draft: discard the renew hint instead of restoring it.
    if prompt.content == RENEW_HINT_PROMPT {
        return Task::none();
    }
    if super::prompt::restore_draft(app, &prompt) {
        return Task::none();
    }
    let notice = session_state::unexecuted_prompt_notice(
        "⚠️ The pending prompt was discarded and **not executed**:",
        &prompt,
    );
    session_state::session_event(app, number, SessionEvent::Notice(notice))
}

fn resend_session(app: &mut App) -> Task<Message> {
    // Empty sessions have nothing to resend — guard on content, not the UI title.
    if app.conversation.viewing_is_streaming() || app.conversation.viewing().session.is_empty() {
        return Task::none();
    }
    let Some(model) = app.selected_model_config() else {
        return Task::none();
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
fn clone_session(app: &mut App) -> Task<Message> {
    if !app.conversation.viewing().session.has_reply() {
        return Task::none();
    }
    derive_session(app, Session::fork, "cloned")
}

/// Compact the viewing session into a new tab; needs a completed reply and no active stream.
fn compact_session(app: &mut App) -> Task<Message> {
    if app.conversation.viewing_is_streaming() || !app.conversation.viewing().session.has_reply() {
        return Task::none();
    }
    derive_session(app, Session::compact, "compacted")
}

/// Derive a copy of the viewing session into a new tab and switch to it.
fn derive_session(app: &mut App, derive: fn(&Session) -> Session, verb: &str) -> Task<Message> {
    let (source_id, session) = {
        let view = app.conversation.viewing();
        (view.session.id.clone(), derive(&view.session))
    };
    tracing::debug!(source = %source_id, "session {verb}");
    // A derived tab keeps the live tool selection, including unsent edits.
    let options = session_options(app, app.new_tab_options(), &session);
    open_session_tab(app, session, options)
}

/// Delete a dialog and the history turns it owns, then repair tab UI state.
pub(crate) fn delete_dialog(app: &mut App, tab_number: usize, index: usize) -> Task<Message> {
    let Some(pos) = app.conversation.tab_pos(tab_number) else {
        return Task::none();
    };
    let tab = &mut app.conversation.session_tabs[pos];
    if tab.running() {
        return Task::none();
    }
    let before = tab.session.dialogs.len();
    let deleted_last = index + 1 == before;
    if !tab.session.delete_dialog(index) {
        return Task::none();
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
    tab.search.invalidate_offsets();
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
    app.conversation.hovered_dialog = None;
    Task::none()
}

// ── Stream orchestration ──────────────────────────────────────────

/// Apply the selected model to the tab's session, finalize its identity, and persist it.
fn prepare_session_tab(
    app: &mut App,
    tab_pos: usize,
    model_config: &ModelConfig,
    workspace: PathBuf,
) {
    let tab = &mut app.conversation.session_tabs[tab_pos];
    // Workspace first: the identity collision check needs the save path.
    tab.session.workspace = workspace;
    tab.session.finalize_identity();
    tab.session.model = Some(model_config.clone());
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
) -> Task<Message> {
    let Some(model) = app.models.get_model_info(model_config) else {
        return Task::none();
    };

    let workspace = options.workspace_or(&app.prompt.workspace.1);

    prepare_session_tab(app, tab_pos, model_config, workspace.clone());
    let tab_number = app.conversation.session_tabs[tab_pos].number;
    surface_session_in_list(app, tab_pos);

    // Needs `&app`, so build it before re-borrowing the tab below.
    let system_prompt = match system_prompt_override {
        Some(override_prompt) => override_prompt,
        None => system::build(&app.prompt, options, &app.tools.tool_registry),
    };

    // Re-borrow for the remaining setup.
    let tab = &mut app.conversation.session_tabs[tab_pos];
    // Session id captured by the stream callback for ACP feed routing.
    let session_id = tab.session.id.clone();
    // Backfill placeholders from this stream's first turn.
    tab.session_state.backfill_from = tab.session.total_turns();
    tab.session_state.set_auto_scroll(true);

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

    let config = crate::llm::SendConfig {
        model,
        workspace,
        session_id: tab.session.id.clone(),
        tab_number,
        system_prompt,
        user_prompt,
        tools,
        injected_prompt: tab.session_state.injected_prompt.clone(),
        ask_receiver: ask_rx,
        ask_deadline: tab.session_state.ask_deadline.clone(),
        task_receiver: task_rx,
        user_agent: crabot::app_title().to_string(),
        cancel_token: cancel_token.clone(),
        stream_gen,
        retry_signal: tab.session_state.retry_signal.clone(),
        max_iterations: app.settings.max_iterations,
        stream_stall_timeout_secs: app.settings.stream_stall_timeout,
        image_cache: tab.session_state.image_cache.clone(),
    };

    let mut history = tab.session.request_history();
    // Deepseek rejects tool-calls without a reasoning part — patch the request copy.
    if model_config.model_id.starts_with("deepseek") {
        fix_history(&mut history);
    }

    Task::batch([
        if tab_pos == app.conversation.viewing {
            scroll_to_end().discard()
        } else {
            Task::none()
        },
        Task::stream(iced::stream::channel(128, async move |sender| {
            let cancel = cancel_token.clone();
            let mut callback = {
                move |msg: SessionEvent| {
                    let cancel = cancel.clone();
                    let mut sender = sender.clone();
                    // Feed the ACP bridge while the stream runs (sync, non-blocking).
                    crate::acp::forward_event(&session_id, &msg);
                    async move {
                        let ok = sender
                            .send(Message::Conversation(ConversationEvent::SessionEvent(
                                tab_number, msg,
                            )))
                            .await
                            .is_ok();
                        if cancel.is_cancelled() { false } else { ok }
                    }
                    .boxed()
                }
            };
            crate::llm::send_stream(config, history, &mut callback).await;
        })),
    ])
}

/// Refresh the session list dropdown entries from disk.
pub(crate) fn refresh_session_list(workspace: PathBuf) -> Task<Message> {
    if workspace.as_os_str().is_empty() {
        return Task::none();
    }
    Task::perform(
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
