use iced::{Point, Task};

use crate::app::attention;
use crate::app::conversation;
use crate::app::session_state;
use crate::app::{App, LayoutEvent, Message, ModelSettingsEvent, TabBarScrollState};
use crate::views;
use crate::views::theme::{HANDLE, MIN_W};

/// Update application layout and global input state.
pub(crate) fn update(app: &mut App, event: LayoutEvent) -> Task<Message> {
    match event {
        LayoutEvent::CursorMoved(pos) => cursor_moved(app, pos),
        LayoutEvent::LeftPressed { ignored } => {
            app.layout.selection_origin = ignored.then_some(app.layout.cursor);
            if ignored {
                app.layout.focused = None;
            }
            return left_pressed(app);
        }
        LayoutEvent::LeftReleased => {
            // Scoping ends with the drag so copy operations see every selection.
            app.layout.selection_origin = None;
            left_released(app)
        }
        LayoutEvent::WindowResized(size) => {
            if size.width > 0.0 && size.height > 0.0 {
                app.layout.window_size = size;
                for tab in &mut app.conversation.session_tabs {
                    tab.search.invalidate_offsets();
                }
            }
        }
        LayoutEvent::WindowMoved(pos) => app.layout.window_pos = pos,
        LayoutEvent::WindowFocusChanged(focused) => {
            app.layout.window_focused = focused;
            if focused {
                // Regaining the focus already stopped any taskbar request.
                attention::forget();
            } else {
                app.prompt.clear_drop_hover();
            }
        }
        LayoutEvent::ShiftHeld(held) => app.layout.shift_held = held,
        LayoutEvent::CtrlHeld(held) => app.layout.ctrl_held = held,
        LayoutEvent::SessionViewScrolled(viewport) => {
            app.layout.scroll_viewport_height = viewport.bounds.height;
            let tab = app.conversation.viewing_mut();
            tab.scroll_offset = Some(viewport.absolute_offset().y);
            session_state::handle_scroll(&tab.session_state, viewport);
        }
        LayoutEvent::TabBarScrolled(viewport) => {
            app.conversation.tab_bar_scroll = TabBarScrollState::from_viewport(&viewport);
        }
        LayoutEvent::ScrollPageDown => {
            return views::scroll_page_down(app.layout.scroll_viewport_height).discard();
        }
        LayoutEvent::ScrollPageUp => {
            let height = app.layout.scroll_viewport_height;
            return session_state::pause_and_scroll(app, views::scroll_page_up(height));
        }
        LayoutEvent::ScrollToHome => {
            return session_state::pause_and_scroll(app, views::scroll_to_start());
        }
        LayoutEvent::ScrollToEnd => {
            app.conversation
                .viewing_mut()
                .session_state
                .set_auto_scroll(true);
            return views::scroll_to_end().discard();
        }
        LayoutEvent::EscapePressed => {
            app.prompt.clear_drop_hover();
            return escape(app);
        }
        LayoutEvent::Zoom(delta) => app.set_font_scale(app.settings.font_scale + delta),
        LayoutEvent::ToggleTheme(dark) => {
            // Preview only; the persisted appearance is untouched.
            app.set_dark(dark);
        }
        LayoutEvent::ToggleRightPane => toggle_right_pane(app),
    }
    Task::none()
}

/// Maximum width one side pane may take while leaving room for the other.
fn max_pane_width(window_width: f32, other_width: f32) -> f32 {
    (window_width - other_width - 2.0 * HANDLE - MIN_W).max(MIN_W)
}

/// Resize the right pane, collapsing near [`MIN_W`] and remembering the last visible width.
fn set_right_pane_width(app: &mut App, width: f32) {
    let max = max_pane_width(app.layout.window_size.width, app.settings.left_pane_width);
    let width = if width < MIN_W - 10.0 {
        0.0
    } else {
        width.min(max)
    };
    app.settings.right_pane_width = width;
    if width > 0.0 {
        app.layout.right_pane_restore_width = width;
    } else {
        // A hidden pane drops its scroll state; drop the pinned-header mirrors too.
        app.pane_pinned = Default::default();
    }
}

fn toggle_right_pane(app: &mut App) {
    if app.settings.right_pane_width > 0.0 {
        set_right_pane_width(app, 0.0);
        app.layout.right_divider.dragging = false;
        app.layout.right_divider.hovered = false;
    } else {
        set_right_pane_width(app, app.layout.right_pane_restore_width);
    }
}

fn cursor_moved(app: &mut App, pos: Point) {
    app.layout.cursor = pos;
    app.layout.left_divider.hovered =
        pos.x >= app.settings.left_pane_width && pos.x <= app.settings.left_pane_width + HANDLE;
    let right_x = app.layout.window_size.width - app.settings.right_pane_width - HANDLE;
    app.layout.right_divider.hovered =
        app.settings.right_pane_width > 0.0 && pos.x >= right_x && pos.x <= right_x + HANDLE;

    if app.layout.left_divider.dragging {
        let delta = pos.x - app.layout.left_divider.origin;
        let max = max_pane_width(app.layout.window_size.width, app.settings.right_pane_width);
        app.settings.left_pane_width = (app.layout.left_divider.start + delta).clamp(MIN_W, max);
    } else if app.layout.right_divider.dragging {
        let delta = pos.x - app.layout.right_divider.origin;
        set_right_pane_width(app, app.layout.right_divider.start - delta);
    }
}

fn left_pressed(app: &mut App) -> Task<Message> {
    let left_x = app.settings.left_pane_width;
    let right_x = app.layout.window_size.width - app.settings.right_pane_width - HANDLE;

    if app.layout.cursor.x >= left_x && app.layout.cursor.x <= left_x + HANDLE {
        app.layout.left_divider.dragging = true;
        app.layout.left_divider.origin = app.layout.cursor.x;
        app.layout.left_divider.start = app.settings.left_pane_width;
    } else if app.settings.right_pane_width > 0.0
        && app.layout.cursor.x >= right_x
        && app.layout.cursor.x <= right_x + HANDLE
    {
        app.layout.right_divider.dragging = true;
        app.layout.right_divider.origin = app.layout.cursor.x;
        app.layout.right_divider.start = app.settings.right_pane_width;
    }

    if app.settings_dialog.open && app.settings_dialog.is_adding_label() {
        return iced::widget::operation::is_focused(views::NEW_LABEL_INPUT_ID).map(|focused| {
            Message::ModelSettings(ModelSettingsEvent::Settings(views::SettingsEvent::Models(
                views::settings::ai_models::ModelsEvent::LabelInputFocus(focused),
            )))
        });
    }

    Task::none()
}

fn left_released(app: &mut App) {
    app.layout.left_divider.dragging = false;
    app.layout.right_divider.dragging = false;
    app.conversation.tab_bar_held_direction = None;
    if app.settings_dialog.is_label_dragging() {
        app.settings_dialog.update(views::SettingsEvent::Models(
            views::settings::ai_models::ModelsEvent::LabelDragEnd,
        ));
    }
}

fn escape(app: &mut App) -> Task<Message> {
    if app.settings_dialog.open {
        if app.settings_dialog.is_adding_label() {
            app.confirm_pending_label();
        } else {
            app.settings.auto_check_updates = app.settings_dialog.auto_check_updates;
            app.settings_dialog.open = false;
        }
    } else if app.conversation.viewing().search.visible {
        // Reuse the search-bar close path to keep the current match in view.
        let tab_number = app.conversation.viewing_tab_number();
        let tab = app.conversation.viewing_mut();
        return views::search_bar::update_on(views::SearchEvent::ToggleSearch, tab, tab_number)
            .map(Message::Conversation);
    } else if !app.conversation.viewing().markdown_source_turns.is_empty() {
        return conversation::toggle_markdown_source(app, None);
    }
    Task::none()
}
