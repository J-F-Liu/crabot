pub mod center_pane;
pub mod icons;
pub mod left_pane;
pub mod math;
pub mod modal;
pub mod model_config;
pub mod right_pane;
pub mod screen_notice;
pub mod search_bar;
pub mod search_highlight;
pub mod session_list;
pub mod session_tabs;
pub mod settings;
pub mod system_prompt;
pub mod theme;
pub mod tool_list;
pub mod tool_message;
pub mod update;
pub mod user_prompt;

// Moved into `crabot-agent`; keep the legacy `crate::views::*` paths.
pub use crabot::{export, tool_view};

/// Height of the top bar shared by the center tab bar and the right pane header.
pub(crate) const PANE_HEADER_HEIGHT: f32 = 30.0;

pub(crate) use center_pane::{SCROLL_STEP, dialog_header_title};
pub(crate) use search_bar::SearchEvent;
pub(crate) use settings::{SettingsEvent, SettingsState};
