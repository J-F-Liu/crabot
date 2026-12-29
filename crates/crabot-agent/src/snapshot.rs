//! Per-session file snapshots backing the Revert buttons: the first
//! `write`/`edit` on a file stores its pre-image in `.agent/snapshots/{session_id}`
//! (`{hash}.existed`, or an empty `{hash}.created` for new files), Revert
//! restores or deletes it, and a diff compares it against the current copy.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::chat::ToolCall;
use crate::tools::{arg_path, resolve_path_partial, workspace_key};

fn snapshots_root(workspace: &Path) -> PathBuf {
    workspace.join(".agent").join("snapshots")
}

fn snapshot_dir(workspace: &Path, session_id: &str) -> PathBuf {
    snapshots_root(workspace).join(session_id)
}

/// Diff-side copies live beside the snapshots, so removing one never blocks the other.
fn diffs_root(workspace: &Path) -> PathBuf {
    workspace.join(".agent").join("diffs")
}

/// Stable per-file filename — hash of the canonical key, so capture and
/// revert agree without any path sanitization.
fn key_file(key: &str) -> String {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Canonical key for a tool path — same resolution at capture and revert.
fn canonical_key(workspace: &Path, path: &str) -> Option<String> {
    resolve_path_partial(path, workspace)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Snapshot paths for a canonical key — `existed` holds the original content,
/// `created` (empty) marks a file the session created.
fn snapshot_paths(dir: &Path, key: &str) -> (PathBuf, PathBuf) {
    let hash = key_file(key);
    (
        dir.join(format!("{hash}.existed")),
        dir.join(format!("{hash}.created")),
    )
}

/// Capture the original content of `path` — first capture wins.
/// Returns `false` (no Revert button) for unresolvable paths or binary files.
fn capture_into(workspace: &Path, session_id: &str, path: &str) -> bool {
    let Some(key) = canonical_key(workspace, path) else {
        return false;
    };
    let dir = snapshot_dir(workspace, session_id);
    let (existed_file, created_file) = snapshot_paths(&dir, &key);
    if existed_file.exists() || created_file.exists() {
        return true;
    }
    // `existed` → Revert restores content; `created` → Revert deletes the file.
    let (file, content) = match std::fs::read_to_string(&key) {
        Ok(content) => (existed_file, content),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (created_file, String::new()),
        Err(_) => return false,
    };
    if let Err(error) = std::fs::create_dir_all(&dir) {
        tracing::warn!(path = %key, "failed to create snapshot dir: {error}");
        return false;
    }
    // `create_new` → first writer wins; a racing capture keeps the original pre-image.
    let mut f = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return true,
        Err(error) => {
            tracing::warn!(path = %key, "failed to open snapshot file: {error}");
            return false;
        }
    };
    if let Err(error) = f.write_all(content.as_bytes()) {
        // No snapshot means no Revert button — worth surfacing in the log.
        tracing::warn!(path = %key, "failed to write snapshot, revert unavailable: {error}");
        let _ = std::fs::remove_file(&file);
        return false;
    }
    true
}

/// Snapshot `write`/`edit` targets off the UI thread, returning each target's
/// workspace key. Awaited before execution so the pre-image read wins.
pub async fn capture_tool_targets(
    workspace: PathBuf,
    session_id: String,
    tcs: &[ToolCall],
) -> Vec<String> {
    if workspace.as_os_str().is_empty() {
        return Vec::new();
    }
    // Only `write`/`edit` modify files — extract their target paths first.
    let paths: Vec<String> = tcs
        .iter()
        .filter(|tc| matches!(tc.name.as_str(), "write" | "edit"))
        .filter_map(|tc| arg_path(&tc.args).map(str::to_string))
        .collect();
    if paths.is_empty() {
        return Vec::new();
    }
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter(|p| capture_into(&workspace, &session_id, p))
            .map(|p| workspace_key(&p, &workspace))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Why a revert could not restore a file; the driver localizes the message.
#[derive(Debug)]
pub enum SnapshotError {
    /// The tool path could not be resolved inside the workspace.
    UnresolvedPath { path: String },
    /// Reading the stored pre-image failed.
    Read { path: String, error: io::Error },
    /// Creating the restored file's parent directory failed.
    CreateDir { error: io::Error },
    /// Writing the restored content failed.
    Restore { path: String, error: io::Error },
    /// Deleting a session-created file failed.
    Delete { path: String, error: io::Error },
    /// No snapshot exists for the path.
    Missing { path: String },
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnresolvedPath { path } => write!(f, "failed to resolve path '{path}'"),
            Self::Read { path, error } => {
                write!(f, "failed to read snapshot for '{path}': {error}")
            }
            Self::CreateDir { error } => write!(f, "failed to create parent dir: {error}"),
            Self::Restore { path, error } => write!(f, "failed to restore '{path}': {error}"),
            Self::Delete { path, error } => write!(f, "failed to delete '{path}': {error}"),
            Self::Missing { path } => write!(f, "no snapshot for '{path}'"),
        }
    }
}

impl std::error::Error for SnapshotError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { error, .. }
            | Self::CreateDir { error }
            | Self::Restore { error, .. }
            | Self::Delete { error, .. } => Some(error),
            Self::UnresolvedPath { .. } | Self::Missing { .. } => None,
        }
    }
}

/// Restore the original content of `path` (Revert action).
pub fn restore(workspace: &Path, session_id: &str, path: &str) -> Result<(), SnapshotError> {
    let key = canonical_key(workspace, path)
        .ok_or_else(|| SnapshotError::UnresolvedPath { path: path.into() })?;
    let dir = snapshot_dir(workspace, session_id);
    let (existed_file, created_file) = snapshot_paths(&dir, &key);
    if existed_file.exists() {
        let content =
            std::fs::read_to_string(&existed_file).map_err(|error| SnapshotError::Read {
                path: path.into(),
                error,
            })?;
        if let Some(parent) = Path::new(&key).parent() {
            std::fs::create_dir_all(parent).map_err(|error| SnapshotError::CreateDir { error })?;
        }
        std::fs::write(&key, content).map_err(|error| SnapshotError::Restore {
            path: path.into(),
            error,
        })?;
        let _ = std::fs::remove_file(&existed_file);
    } else if created_file.exists() {
        match std::fs::remove_file(&key) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(SnapshotError::Delete {
                    path: path.into(),
                    error,
                });
            }
        }
        let _ = std::fs::remove_file(&created_file);
    } else {
        return Err(SnapshotError::Missing { path: path.into() });
    }
    Ok(())
}

/// Delete the session's snapshots and diff-side copies (tab closed / scope reset).
pub fn cleanup(workspace: &Path, session_id: &str) {
    if workspace.as_os_str().is_empty() {
        return;
    }
    for dir in [
        snapshot_dir(workspace, session_id),
        diff_root(workspace, session_id),
    ] {
        if let Err(e) = std::fs::remove_dir_all(&dir)
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::debug!(session = %session_id, dir = %dir.display(), "failed to clean up: {e}");
        }
    }
}

/// Empty a workspace's snapshot and diff roots while keeping the roots
/// themselves; attempts both roots even when one fails.
pub fn clear_workspace(workspace: &Path) -> io::Result<()> {
    let mut first_error = None;
    for root in [snapshots_root(workspace), diffs_root(workspace)] {
        if let Err(error) = clear_dir(&root) {
            tracing::debug!(root = %root.display(), "failed to clean up: {error}");
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Empty a directory but keep it — removes every entry (dirs recursively).
fn clear_dir(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Snapshot content file of `path` plus its current on-disk location; `None`
/// when either side is gone (nothing to diff).
pub fn diff_sides(workspace: &Path, session_id: &str, path: &str) -> Option<(PathBuf, PathBuf)> {
    let key = canonical_key(workspace, path)?;
    let current = PathBuf::from(&key);
    let (existed_file, created_file) = snapshot_paths(&snapshot_dir(workspace, session_id), &key);
    // `created` is the empty marker of a file this session introduced.
    let source = [existed_file, created_file]
        .into_iter()
        .find(|p| p.exists())?;
    current.exists().then_some((source, current))
}

/// Directory holding diff-side copies; cleaned up with the session snapshots.
pub fn diff_root(workspace: &Path, session_id: &str) -> PathBuf {
    diffs_root(workspace).join(session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;
    use std::fs;

    fn call(name: &str, path: &str) -> ToolCall {
        ToolCall {
            name: name.into(),
            call_id: Some("call".into()),
            args: serde_json::json!({ "path": path }),
        }
    }

    #[test]
    fn capture_failure_returns_false() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        fs::write(workspace.join("existing.txt"), "before").unwrap();
        fs::create_dir_all(workspace.join(".agent")).unwrap();
        // A file where the snapshot root belongs makes `create_dir_all` fail.
        fs::write(workspace.join(".agent/snapshots"), "not a directory").unwrap();
        assert!(!capture_into(workspace, "session", "existing.txt"));
    }

    #[test]
    fn clear_workspace_empties_snapshot_and_diff_roots() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        let snapshots = workspace.join(".agent/snapshots/session");
        let diffs = workspace.join(".agent/diffs/session");
        fs::create_dir_all(&snapshots).unwrap();
        fs::create_dir_all(&diffs).unwrap();
        fs::write(snapshots.join("a.existed"), "before").unwrap();
        fs::write(diffs.join("b"), "diff").unwrap();

        clear_workspace(workspace).unwrap();

        assert!(workspace.join(".agent/snapshots").is_dir());
        assert!(workspace.join(".agent/diffs").is_dir());
        assert_eq!(
            fs::read_dir(workspace.join(".agent/snapshots"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            fs::read_dir(workspace.join(".agent/diffs"))
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn captures_restores_created_files_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        let existing = workspace.join("existing.txt");
        fs::write(&existing, "before").unwrap();

        let keys = capture_tool_targets(
            workspace.to_path_buf(),
            "session".into(),
            &[call("write", "existing.txt"), call("write", "created.txt")],
        )
        .await;
        assert_eq!(keys, vec!["existing.txt", "created.txt"]);

        fs::write(&existing, "after").unwrap();
        fs::write(workspace.join("created.txt"), "new").unwrap();
        restore(workspace, "session", "existing.txt").unwrap();
        restore(workspace, "session", "created.txt").unwrap();
        assert_eq!(fs::read_to_string(&existing).unwrap(), "before");
        assert!(!workspace.join("created.txt").exists());

        cleanup(workspace, "session");
        assert!(!workspace.join(".agent/snapshots/session").exists());
        assert!(matches!(
            restore(workspace, "session", "existing.txt"),
            Err(SnapshotError::Missing { .. })
        ));
    }
}
