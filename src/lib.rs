// Deadlock trap: a mutex guard in an `if let` scrutinee is held for the whole branch.
#![warn(clippy::significant_drop_in_scrutinee)]

// The GUI-free agent core lives in its own crate so tests and examples build
// without the GUI stack; re-exported here to keep the legacy module paths.
pub use crabot_agent::{
    chat, config_options, event, export, llm, math, prompt, search, session, snapshot, system,
    tool_view, user, workspace,
};

// The config schema lives in its own crate so the console checker builds
// without the GUI stack; re-exported here to keep the legacy module paths.
pub use crabot_config::{config, i18n, model, model_database, palette, settings};

// The tool infrastructure lives in its own crate so tool tests build without
// the GUI stack; re-exported here to keep the legacy `crate::tools::*` paths.
pub use crabot_tools as tools;
pub use crabot_tools::atomic;
pub use crabot_tools::{BoundedCapture, broadcast_ticks, lock, truncate_chars};

pub mod setup;

use std::collections::HashSet;
use std::hash::Hash;

pub fn app_title() -> &'static str {
    concat!("Crabot v", env!("CARGO_PKG_VERSION"))
}

pub trait HashSetExt<T> {
    fn set(&mut self, value: T, enabled: bool);
}

impl<T: Eq + Hash> HashSetExt<T> for HashSet<T> {
    fn set(&mut self, value: T, enabled: bool) {
        if enabled {
            self.insert(value);
        } else {
            self.remove(&value);
        }
    }
}
