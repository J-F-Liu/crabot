//! Headless agent core: conversation view-model, session persistence, prompt
//! assembly (`prompt`), system-/user-prompt sections, workspace snapshots,
//! and the LLM tool-calling loop.
//!
//! This crate is free of the GUI stack; the root `crabot` package re-exports
//! its modules under `crabot::*` so legacy paths keep working.

// Deadlock trap: a mutex guard in an `if let` scrutinee is held for the whole branch.
#![warn(clippy::significant_drop_in_scrutinee)]

pub mod chat;
pub mod config_options;
pub mod event;
#[cfg(feature = "export")]
pub mod export;
pub mod llm;
#[cfg(feature = "math")]
pub mod math;
pub mod prompt;
pub mod search;
pub mod session;
pub mod snapshot;
pub mod system;
pub mod tool_view;
pub mod user;
pub mod workspace;

// Shared vocabulary under the legacy `crate::*` paths used by the modules.
pub use crabot_config::{i18n, model, settings};
pub use crabot_tools as tools;
pub use crabot_tools::{lock, truncate_chars};
