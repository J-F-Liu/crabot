//! About-tab update-check state and transitions.

use super::state::SettingsState;

/// GitHub repository URL.
pub(crate) const HOMEPAGE: &str = "https://github.com/J-F-Liu/crabot";

/// Tracks the state of the update check on the About tab.
#[derive(Debug, Clone)]
pub(crate) enum UpdateCheck {
    /// No check has been performed and no cached result is known.
    Idle,
    /// An update check is in progress.
    Checking,
    /// The latest check found no newer version.
    UpToDate,
    /// A newer version is available.
    Available(String),
}

/// Events for the About tab.
#[derive(Debug, Clone)]
pub(crate) enum AboutEvent {
    /// User manually requested an update check.
    CheckForUpdate,
    /// Result of a manual update check.
    UpdateCheckResult(Option<String>),
    /// Open the project homepage in the browser.
    OpenHomepage,
    /// Toggle auto-check-updates preference.
    ToggleAutoCheckUpdates(bool),
}

/// Handle an About tab event, mutating the update-check state.
pub(super) fn update(state: &mut SettingsState, event: AboutEvent) {
    match event {
        AboutEvent::CheckForUpdate => {
            state.update_check = UpdateCheck::Checking;
        }
        AboutEvent::UpdateCheckResult(latest) => {
            state.update_check = match latest {
                Some(version) => UpdateCheck::Available(version),
                None => UpdateCheck::UpToDate,
            };
        }
        AboutEvent::ToggleAutoCheckUpdates(v) => {
            state.auto_check_updates = v;
        }
        AboutEvent::OpenHomepage => {} // handled in app/settings.rs
    }
}
