use crate::app::task::AppTask;
use crate::app::update::{self, UpdateCheckOutcome, UpdateDownloadState};
use crate::app::{App, Message, OverlayEvent};

pub(crate) fn update(app: &mut App, event: OverlayEvent) -> AppTask {
    match event {
        OverlayEvent::VersionCheckResult(outcome) => {
            if let UpdateCheckOutcome::Available(version) = &outcome {
                app.settings.last_update_version = Some(version.clone());
                app.save_settings();
                app.overlay.update_banner_dismissed = false;
            }
            app.overlay.update_check = Some(outcome.clone());
            // Keep an open About tab in sync with the result.
            app.settings_dialog.update_check = Some(outcome);
            app.settings_dialog.update_checking = false;
        }
        OverlayEvent::DismissUpdateBanner => {
            app.overlay.update_banner_dismissed = true;
            app.overlay.download_state = UpdateDownloadState::Idle;
        }
        OverlayEvent::OpenReleaseNotes => {
            if let Err(error) = open::that(update::RELEASES_URL) {
                tracing::warn!("Failed to open release notes: {error}");
            }
        }
        OverlayEvent::InstallUpdate => {
            app.overlay.download_state = UpdateDownloadState::InProgress {
                downloaded: 0,
                total: None,
            };
            let (tx, rx) = tokio::sync::mpsc::channel::<Message>(64);
            let handle = crate::app::task::tokio_handle();
            let producer = handle.spawn(async move {
                let progress_sender = tx.clone();
                // Forward progress only when the displayed value changes, so
                // the UI isn't flooded with a message per chunk.
                let mut last_pct: Option<u32> = None;
                let mut last_bytes: u64 = 0;
                let result = update::check_and_download(move |downloaded, total| {
                    let pct = update::progress_percent(downloaded, total);
                    let changed = match pct {
                        Some(p) => Some(p) != last_pct,
                        None => downloaded.saturating_sub(last_bytes) >= 512 * 1024,
                    };
                    if changed {
                        last_pct = pct;
                        last_bytes = downloaded;
                        let _ = progress_sender.try_send(Message::Overlay(
                            OverlayEvent::UpdateProgress { downloaded, total },
                        ));
                    }
                })
                .await;
                let _ = tx
                    .send(Message::Overlay(OverlayEvent::UpdateReady(result)))
                    .await;
            });
            return AppTask::stream(rx, producer);
        }
        OverlayEvent::UpdateProgress { downloaded, total } => {
            app.overlay.download_state = UpdateDownloadState::InProgress { downloaded, total };
        }
        OverlayEvent::UpdateReady(result) => {
            app.overlay.download_state = result.map_or_else(
                UpdateDownloadState::Failed,
                UpdateDownloadState::ReadyToRestart,
            );
        }
        OverlayEvent::RestartFromUpdate => {
            if let UpdateDownloadState::ReadyToRestart(path) = &app.overlay.download_state {
                let path = path.clone();
                // Snapshot exe path before rename — on Linux /proc/self/exe follows the rename.
                let current_exe = std::env::current_exe().ok();
                app.settings.last_update_version = None;
                app.save_settings();
                if let Err(failure) = update::install_update(&path) {
                    app.overlay.download_state = UpdateDownloadState::Failed(failure);
                    return AppTask::none();
                }
                // Clean up and exit; the GPUI quit flag closes the event loop.
                app.shutdown_cleanup();
                // Spawn the new binary (now at the original path) and exit.
                match current_exe {
                    Some(exe) => {
                        tracing::info!(exe = %exe.display(), "restarting into updated crabot");
                        if let Err(e) = crate::app::spawn_detached(&exe, &[]) {
                            tracing::error!("failed to spawn updated executable: {e}");
                        }
                    }
                    None => {
                        tracing::error!("cannot determine current exe for restart after update")
                    }
                }
                app.quit_requested = true;
                return AppTask::none();
            }
        }
        OverlayEvent::EmptyWorkspaceConfirm(path) => {
            app.overlay.show_workspace_dialog = false;
            let Some(path) = path else {
                return AppTask::none();
            };
            return AppTask::batch([
                crate::app::prompt::apply_workspace(app, path),
                crate::app::conversation::send_prompt(app),
            ]);
        }
        OverlayEvent::RevertAllConfirm(confirmed) => {
            app.overlay.show_revert_all_confirm = false;
            if confirmed {
                return crate::app::snapshot::revert_all(app);
            }
        }
        OverlayEvent::DeleteDialogConfirm(confirmed) => {
            if let Some(confirm) = app.overlay.delete_dialog.take()
                && confirmed
            {
                return crate::app::conversation::delete_dialog(app, confirm.tab, confirm.index);
            }
        }
        OverlayEvent::DeleteSessionConfirm(confirmed) => {
            if let Some(confirm) = app.overlay.delete_session.take()
                && confirmed
            {
                return crate::app::conversation::delete_session(app, confirm);
            }
        }
        OverlayEvent::SubtaskConfirm { id, report } => {
            return crate::app::session_state::answer_subtask_confirm(app, id, report);
        }
    }
    AppTask::none()
}
