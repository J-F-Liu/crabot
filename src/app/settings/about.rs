//! About-tab update-check events and transitions.

use super::state::SettingsState;

/// GitHub repository URL.
pub(crate) const HOMEPAGE: &str = "https://github.com/J-F-Liu/crabot";

/// Events for the About tab.
#[derive(Debug, Clone)]
pub(crate) enum AboutEvent {
    /// User manually requested an update check.
    CheckForUpdate,
    /// Open the project homepage in the browser.
    OpenHomepage,
    /// Toggle auto-check-updates preference.
    ToggleAutoCheckUpdates(bool),
}

/// Handle an About tab event, mutating the update-check state.
pub(super) fn update(state: &mut SettingsState, event: AboutEvent) {
    match event {
        AboutEvent::CheckForUpdate => {
            state.update_checking = true;
        }
        AboutEvent::ToggleAutoCheckUpdates(v) => {
            state.auto_check_updates = v;
        }
        AboutEvent::OpenHomepage => {} // handled in app/settings.rs
    }
}
