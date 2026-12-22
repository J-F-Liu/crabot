pub mod center_pane;
pub mod export;
pub mod icons;
pub mod inline_flow;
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
pub mod styles;
pub mod system_prompt;
pub mod tab_bar;
pub mod theme;
pub mod tool_list;
pub mod tool_message;
pub mod tool_view;
pub mod update;
pub mod user_prompt;

/// Height of the top bar shared by the center tab bar and the right pane header.
pub(crate) const PANE_HEADER_HEIGHT: f32 = 30.0;

// Re-export the style functions for external callers.
pub(crate) use styles::{
    muted_dropdown_style, primary_button, primary_checkbox, primary_toggler, secondary_button,
    secondary_dropdown_style,
};

// Re-export the pane constructors and helpers used by `App::view` / `App::update`.
pub(crate) use center_pane::{
    ASK_INPUT, SCROLL_STEP, SEARCH_INPUT, center_pane, dialog_header_title, measure_turn_offsets,
    pin_scroll, reveal_ask, scroll_by, scroll_page_down, scroll_page_up, scroll_to, scroll_to_end,
    scroll_to_start,
};
pub(crate) use left_pane::left_pane;
pub(crate) use modal::{
    delete_dialog_modal, revert_all_modal, stop_subtask_modal, workspace_modal,
};
pub(crate) use right_pane::{PanePinned, PaneSection, PaneSections, right_pane};
pub(crate) use search_bar::SearchEvent;
pub(crate) use settings::{
    NEW_LABEL_INPUT_ID, NEW_MODEL_ID_INPUT_ID, NEW_PROVIDER_NAME_INPUT_ID, SettingsEvent,
    SettingsState, settings_dialog,
};
pub(crate) use styles::DividerState;
pub(crate) use styles::divider;
pub(crate) use system_prompt::{build_md_file_options, build_workspace_options};
pub(crate) use tab_bar::{scrollable_tab_bar, segmented_tab_bar};
