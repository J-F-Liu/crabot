//! Crabot's persisted configuration schema and RON validation.
//!
//! Shared by the GUI app and the `crabot-config-check` console checker so the
//! checker validates exactly the files the app loads without the GUI stack.
//! The checker is read-only; the app also persists state through
//! [`settings::Settings::save_merged`] and [`model::ModelList::save`].

pub mod config;
pub mod i18n;
pub mod model;
pub mod model_database;
pub mod palette;
pub mod settings;

pub use crabot_tools::setup::config_dir;
