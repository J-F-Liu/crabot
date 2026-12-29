//! App-side snapshot glue: still holds the Revert buttons' `AppTask` plumbing
//! and per-workspace locks; the file store lives in `crabot-agent::snapshot`.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crabot::i18n::Lang;
use crabot::snapshot::{self, SnapshotError};

use super::session_tab::SessionTab;
use super::task::AppTask;
use super::{App, Message};

/// Outcome of a single background revert — `Ok(raw)` unlists the file, `Err` shows the message.
type RevertOutcome = Result<String, String>;

/// Advisory-lock file marking an instance as active on a workspace.
fn lock_file(workspace: &Path) -> PathBuf {
    workspace.join(".agent").join("snapshots.lock")
}

fn open_lock_file(workspace: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_file(workspace))
}

/// Shared workspace lock held for the lifetime of an instance on that workspace.
///
/// Every running instance holds a shared lock per active workspace; exit-time
/// cleanup probes an exclusive lock (after dropping its own) to detect whether
/// another instance is still alive.
pub(crate) struct WorkspaceLock {
    /// Held only to keep the shared lock alive until this guard is dropped.
    #[allow(dead_code)]
    file: File,
}

impl WorkspaceLock {
    /// Take the shared lock once; callers keep it until app exit.
    pub(crate) fn acquire_shared(workspace: &Path) -> io::Result<Self> {
        let file = open_lock_file(workspace)?;
        file.lock_shared()?;
        Ok(Self { file })
    }
}

/// Outcome of clearing snapshot roots at exit.
enum CleanupStatus {
    /// No other instance held the workspace lock; roots were cleared.
    Cleaned,
    /// Another instance still holds the shared lock; snapshots kept.
    Busy,
}

/// Clear a workspace's snapshot roots when no other instance still holds the
/// workspace lock. The caller must drop its own lock first.
fn cleanup_if_unused(workspace: &Path) -> io::Result<CleanupStatus> {
    let probe = open_lock_file(workspace)?;
    match probe.try_lock() {
        Ok(()) => {
            snapshot::clear_workspace(workspace)?;
            Ok(CleanupStatus::Cleaned)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(CleanupStatus::Busy),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Take the shared workspace lock once, held until app exit, so a concurrent
/// instance's cleanup knows this instance is alive. Called on first snapshot
/// in `workspace`; never-snapshotted workspaces stay unlocked.
pub(crate) fn retain_workspace_lock(app: &mut App, workspace: &Path) {
    if workspace.as_os_str().is_empty() || app.snapshot_locks.contains_key(workspace) {
        return;
    }
    match WorkspaceLock::acquire_shared(workspace) {
        Ok(lock) => {
            app.snapshot_locks.insert(workspace.to_path_buf(), lock);
        }
        Err(e) => {
            tracing::debug!(workspace = %workspace.display(), "failed to lock snapshots.lock: {e}")
        }
    }
}

/// Reset the snapshot scope for a new dialog — clears the in-memory Revert
/// set and this session's snapshots so the next `write`/`edit` re-captures.
pub(crate) fn clear_snapshots(tab: &mut SessionTab) {
    if !tab.snapshot_files.is_empty() {
        tab.snapshot_files.clear();
        tab.modified_files_error = None;
        snapshot::cleanup(&tab.session.workspace, &tab.session.id);
    }
}

/// Clear the snapshots of every locked workspace (app exit / restart). Draining
/// `snapshot_locks` releases our shared lock, then an exclusive-lock probe
/// decides whether another instance is still alive on that workspace.
/// Iterating locks (not just open tabs) also covers switched-away workspaces.
pub(crate) fn cleanup_snapshots(app: &mut App) {
    for (workspace, lock) in app.snapshot_locks.drain() {
        drop(lock);
        match cleanup_if_unused(&workspace) {
            Ok(CleanupStatus::Cleaned) => {}
            Ok(CleanupStatus::Busy) => tracing::debug!(
                workspace = %workspace.display(),
                "another crabot instance active, keeping snapshots"
            ),
            Err(e) => tracing::debug!(
                workspace = %workspace.display(),
                "failed to clean up snapshots: {e}"
            ),
        }
    }
}

// ── Background revert ──────────────────────────────────────────────

/// Localize a snapshot error for the right-pane Modified Files row.
fn localize_error(error: SnapshotError, lang: Lang) -> String {
    match error {
        SnapshotError::UnresolvedPath { path } => lang
            .tr("Failed to resolve path '{path}'")
            .replacen("{path}", &path, 1)
            .to_string(),
        SnapshotError::Read { path, error } => lang
            .tr("Failed to read snapshot for '{path}': {e}")
            .replacen("{path}", &path, 1)
            .replacen("{e}", &error.to_string(), 1)
            .to_string(),
        SnapshotError::CreateDir { error } => lang
            .tr("Failed to create parent dir: {e}")
            .replacen("{e}", &error.to_string(), 1)
            .to_string(),
        SnapshotError::Restore { path, error } => lang
            .tr("Failed to restore '{path}': {e}")
            .replacen("{path}", &path, 1)
            .replacen("{e}", &error.to_string(), 1)
            .to_string(),
        SnapshotError::Delete { path, error } => lang
            .tr("Failed to delete '{path}': {e}")
            .replacen("{path}", &path, 1)
            .replacen("{e}", &error.to_string(), 1)
            .to_string(),
        SnapshotError::Missing { path } => lang
            .tr("No snapshot for '{path}' — nothing to revert")
            .replacen("{path}", &path, 1)
            .to_string(),
    }
}

/// Restore one file and localize any failure.
fn revert_file(workspace: &Path, session_id: &str, raw: String, lang: Lang) -> RevertOutcome {
    snapshot::restore(workspace, session_id, &raw)
        .map(|()| raw)
        .map_err(|error| localize_error(error, lang))
}

/// Revert one file off the UI thread.
async fn revert_one(
    workspace: PathBuf,
    session_id: String,
    raw: String,
    lang: Lang,
) -> RevertOutcome {
    tokio::task::spawn_blocking(move || revert_file(&workspace, &session_id, raw, lang))
        .await
        .unwrap_or_else(|e| Err(revert_task_error(e, lang)))
}

/// Revert all `raws` off the UI thread; outcomes stay ordered for the UI.
async fn revert_many(
    workspace: PathBuf,
    session_id: String,
    raws: Vec<String>,
    lang: Lang,
) -> Vec<RevertOutcome> {
    tokio::task::spawn_blocking(move || {
        raws.into_iter()
            .map(|raw| revert_file(&workspace, &session_id, raw, lang))
            .collect()
    })
    .await
    .unwrap_or_else(|e| vec![Err(revert_task_error(e, lang))])
}

/// Localized error for a failed blocking revert task.
fn revert_task_error(error: tokio::task::JoinError, lang: Lang) -> String {
    lang.tr("Revert task failed: {e}")
        .replacen("{e}", &error.to_string(), 1)
        .to_string()
}

/// Revert a single file (Revert button) — restores in the background.
pub(crate) fn revert(app: &mut App, raw: String) -> AppTask {
    let lang = app.settings.language;
    let number = app.conversation.viewing_tab_number();
    let workspace = app.conversation.viewing().session.workspace.clone();
    let session_id = app.conversation.viewing().session.id.clone();
    if workspace.as_os_str().is_empty() {
        app.conversation.viewing_mut().modified_files_error = Some(
            lang.tr("No workspace set — cannot revert '{raw}'")
                .replacen("{raw}", &raw, 1)
                .to_string(),
        );
        return AppTask::none();
    }
    AppTask::perform(
        revert_one(workspace, session_id, raw, lang),
        move |outcome| Message::RevertDone(number, outcome),
    )
}

/// Open the Revert-All confirmation dialog. The owning tab is captured up
/// front so Ctrl+1..9 tab shortcuts still work under the modal.
pub(crate) fn request_revert_all(app: &mut App) -> AppTask {
    app.overlay.revert_all_tab = app.conversation.viewing_tab_number();
    app.overlay.show_revert_all_confirm = true;
    AppTask::none()
}

/// Execute the confirmed Revert All — restores every snapshotted file of the
/// owning tab in one background task.
pub(crate) fn revert_all(app: &mut App) -> AppTask {
    let number = app.overlay.revert_all_tab;
    let Some(pos) = app.conversation.tab_pos(number) else {
        return AppTask::none();
    };
    let workspace = app.conversation.session_tabs[pos].session.workspace.clone();
    let session_id = app.conversation.session_tabs[pos].session.id.clone();
    let raws: Vec<String> = app.conversation.session_tabs[pos]
        .snapshot_files
        .iter()
        .cloned()
        .collect();
    let lang = app.settings.language;
    if workspace.as_os_str().is_empty() {
        app.conversation.session_tabs[pos].modified_files_error = Some(
            lang.tr("No workspace set — cannot revert files.")
                .to_string(),
        );
        return AppTask::none();
    }
    AppTask::perform(
        revert_many(workspace, session_id, raws, lang),
        move |outcomes| Message::RevertAllDone(number, outcomes),
    )
}

/// Apply revert outcomes: unlist restored files, surface errors.
fn apply_outcomes(tab: &mut SessionTab, outcomes: Vec<RevertOutcome>) {
    let mut errors = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(raw) => {
                tab.snapshot_files.remove(&raw);
            }
            Err(e) => errors.push(e),
        }
    }
    tab.modified_files_error = (!errors.is_empty()).then(|| errors.join("\n"));
}

/// Apply the result of a single-file revert to the owning tab.
pub(crate) fn revert_done(app: &mut App, number: usize, outcome: RevertOutcome) -> AppTask {
    revert_all_done(app, number, vec![outcome])
}

/// Apply the results of a Revert All to the owning tab.
pub(crate) fn revert_all_done(
    app: &mut App,
    number: usize,
    outcomes: Vec<RevertOutcome>,
) -> AppTask {
    if let Some(pos) = app.conversation.tab_pos(number) {
        apply_outcomes(&mut app.conversation.session_tabs[pos], outcomes);
    }
    AppTask::none()
}
