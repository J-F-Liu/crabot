//! Workspace files `bash` changed, recorded by `ProtectedFs`: relative,
//! first-touch ordered, deduped, capped. Reads are reported by the tools.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::convert_path_to_unix_style;
use crate::lock;

/// Most paths one list keeps; a recursive command can touch thousands.
pub(crate) const MAX_TRACKED_FILES: usize = 200;

/// Workspace-relative files a tool read or changed, in first-touch order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileAccess {
    /// Files whose content the model saw.
    #[serde(default)]
    pub read: Vec<String>,
    /// Files written, removed, renamed, or copied over.
    #[serde(default)]
    pub modified: Vec<String>,
}

impl FileAccess {
    /// True when nothing was recorded.
    pub fn is_empty(&self) -> bool {
        self.read.is_empty() && self.modified.is_empty()
    }
}

/// Thread-safe change collector shared by `ProtectedFs` and the tool call.
pub(crate) struct WriteLog {
    /// Canonical host path of the workspace mount.
    workspace: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    files: Vec<String>,
    seen: HashSet<String>,
}

impl WriteLog {
    /// Collect paths under `workspace` — its canonical host path.
    pub(crate) fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            state: Mutex::new(State::default()),
        }
    }

    /// Record `host` as changed.
    pub(crate) fn record(&self, host: &Path) {
        // Only the workspace matters; shell internals, /tmp, and host mounts are noise.
        let Ok(relative) = host.strip_prefix(&self.workspace) else {
            return;
        };
        let path = convert_path_to_unix_style(relative);
        if path.is_empty() {
            return;
        }

        let mut state = lock(&self.state);
        let State { files, seen } = &mut *state;
        // Stop recording at the cap; `seen` stays bounded with the list.
        if files.len() < MAX_TRACKED_FILES && seen.insert(path.clone()) {
            files.push(path);
        }
    }

    /// Changed files in first-touch order.
    pub(crate) fn modified(&self) -> Vec<String> {
        lock(&self.state).files.clone()
    }
}
