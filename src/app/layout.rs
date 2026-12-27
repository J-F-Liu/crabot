use crate::app::task::{AppTask, ScrollTarget, UiCommand};
use crate::app::{App, LayoutEvent, MIN_PANE_WIDTH};
use crate::app::{attention, conversation};
use crate::views;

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
        views::search_bar::update_on(views::SearchEvent::ToggleSearch, tab, tab_number)
    } else if !app.conversation.viewing().markdown_source_turns.is_empty() {
        conversation::set_markdown_source(app, None)
    } else {
        AppTask::none()
    }
}
