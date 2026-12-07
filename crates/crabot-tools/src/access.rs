//! Workspace-relative files a tool reports: content it read, files it changed.

use serde::{Deserialize, Serialize};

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
