use crate::app::search::{self, SearchEvent};
use crate::app::task::{AppTask, ScrollTarget, UiCommand};
use crate::app::{App, LayoutEvent, MIN_PANE_WIDTH};
use crate::app::{attention, conversation};

/// Keyboard arrow scroll step (px).
pub(crate) const SCROLL_STEP: f32 = 40.0;

/// Identifies a collapsible right-pane section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneSection {
    ContextWindow,
    TokenUsage,
    CalledTools,
    Processes,
    TaskQueue,
    AccessedFiles,
    ModifiedFiles,
}

/// Expand/collapse state of the right-pane sections, shared across all
/// session tabs so switching sessions keeps the current layout.
#[derive(Debug)]
pub(crate) struct PaneSections {
    pub(crate) context_window: bool,
    pub(crate) token_usage: bool,
    pub(crate) called_tools: bool,
    pub(crate) processes: bool,
    pub(crate) task_queue: bool,
    pub(crate) accessed_files: bool,
    pub(crate) modified_files: bool,
}

impl Default for PaneSections {
    fn default() -> Self {
        Self {
            context_window: true,
            token_usage: true,
            called_tools: true,
            processes: true,
            task_queue: true,
            accessed_files: true,
            modified_files: true,
        }
    }
}

/// Right-pane headers scrolled past the top, mirrored as pinned summaries.
#[derive(Default)]
pub(crate) struct PanePinned {
    context_window: bool,
    token_usage: bool,
}

impl PanePinned {
    /// Whether `section` is pinned.
    pub(crate) fn pinned(&self, section: PaneSection) -> bool {
        match section {
            PaneSection::ContextWindow => self.context_window,
            PaneSection::TokenUsage => self.token_usage,
            _ => false,
        }
    }

    /// Pin or unpin a section.
    pub(crate) fn set(&mut self, section: PaneSection, pinned: bool) {
        match section {
            PaneSection::ContextWindow => self.context_window = pinned,
            PaneSection::TokenUsage => self.token_usage = pinned,
            _ => {}
        }
    }
}

/// Update application layout and global input state.
pub(crate) fn update(app: &mut App, event: LayoutEvent) -> AppTask {
    match event {
        LayoutEvent::WindowFocusChanged(focused) => {
            app.layout.window_focused = focused;
            if focused {
                // Regaining the focus already stopped any taskbar request.
                attention::forget();
            } else {
                app.prompt.clear_drop_hover();
            }
        }
        LayoutEvent::ScrollPageDown => {
            let tab_number = app.conversation.viewing_tab_number();
            return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::PageDown));
        }
        LayoutEvent::ScrollPageUp => {
            let tab_number = app.conversation.viewing_tab_number();
            return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::PageUp));
        }
        LayoutEvent::ScrollToHome => {
            let tab_number = app.conversation.viewing_tab_number();
            return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::Start));
        }
        LayoutEvent::ScrollToEnd => {
            let tab_number = app.conversation.viewing_tab_number();
            return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::End));
        }
        LayoutEvent::ScrollBy(delta) => {
            let tab_number = app.conversation.viewing_tab_number();
            return AppTask::ui(UiCommand::scroll(tab_number, ScrollTarget::By(delta)));
        }
        LayoutEvent::EscapePressed => {
            app.prompt.clear_drop_hover();
            return escape(app);
        }
        LayoutEvent::Zoom(delta) => {
            app.set_font_scale(app.settings.font_scale + delta);
            return AppTask::ui(UiCommand::RemeasureAll);
        }
        LayoutEvent::ToggleRightPane => toggle_right_pane(app),
        LayoutEvent::ToggleTheme(dark) => {
            app.set_dark(dark);
            return AppTask::none();
        }
    }
    AppTask::none()
}

fn toggle_right_pane(app: &mut App) {
    if app.settings.right_pane_width > 0.0 {
        app.layout.right_pane_restore_width = app.settings.right_pane_width;
        app.settings.right_pane_width = 0.0;
    } else {
        app.settings.right_pane_width = app.layout.right_pane_restore_width.max(MIN_PANE_WIDTH);
    }
}

fn escape(app: &mut App) -> AppTask {
    if app.settings_dialog.open {
        // Dialog `on_cancel` handles closing the Settings dialog.
        AppTask::none()
    } else if app.conversation.viewing().search.visible {
        // Reuse the search-bar close path to keep the current match in view.
        let tab_number = app.conversation.viewing_tab_number();
        let tab = app.conversation.viewing_mut();
        search::update_on(SearchEvent::ToggleSearch, tab, tab_number)
    } else if !app.conversation.viewing().markdown_source_turns.is_empty() {
        conversation::set_markdown_source(app, None)
    } else {
        AppTask::none()
    }
}
