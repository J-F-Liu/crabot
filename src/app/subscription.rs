use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use futures::Stream;
use iced::event;
use iced::keyboard;
use iced::mouse;
use iced::time;
use iced::window;
use iced::{Event, Point, Subscription};

use crabot::settings::FONT_SCALE_STEP;
use crabot::tools::process;

use super::{App, ConversationEvent, LayoutEvent, Message, PromptEvent};

/// Last Ctrl state, kept off `App` (non-capturing closure) and synced with
/// `layout.ctrl_held` via messages.
static CTRL_HELD: AtomicBool = AtomicBool::new(false);

/// Last `CursorMoved` position, kept off `App` (non-capturing closure) to drop duplicates before they flood the subscription channel.
static LAST_CURSOR: Mutex<Option<Point>> = Mutex::new(None);

/// Cached for event callbacks, which cannot capture `App`.
static MAIN_WINDOW: OnceLock<window::Id> = OnceLock::new();

pub(crate) fn set_main_window(id: window::Id) {
    let _ = MAIN_WINDOW.set(id);
}

/// Whether `window` is the application's main window.
fn is_main_window(window: window::Id) -> bool {
    MAIN_WINDOW.get() == Some(&window)
}

/// Interval between auto-repeat scroll ticks while an arrow is held.
const SCROLL_REPEAT_MS: u64 = 50;

/// Cap per sleep, so waking from OS suspend re-checks the date within an hour.
const MAX_SLEEP_SPAN: std::time::Duration = std::time::Duration::from_secs(3600);

/// Emits once at each local midnight so date-dependent UI can roll over.
fn midnight_events() -> impl Stream<Item = Message> {
    futures::stream::unfold((), |()| async {
        let start = chrono::Local::now().date_naive();
        while chrono::Local::now().date_naive() == start {
            tokio::time::sleep(until_next_midnight().min(MAX_SLEEP_SPAN)).await;
        }
        Some((Message::DateTick, ()))
    })
}

/// Time from now until the next local midnight (at least one second).
fn until_next_midnight() -> std::time::Duration {
    let now = chrono::Local::now();
    let midnight = (now.date_naive() + chrono::Days::new(1)).and_time(chrono::NaiveTime::MIN);
    (midnight - now.naive_local())
        .to_std()
        .unwrap_or_default()
        .max(std::time::Duration::from_secs(1))
}

/// Map one raw OS/input event to a domain [`Message`], if it needs one.
fn map_event(event: Event, status: event::Status) -> Option<Message> {
    match event {
        Event::Mouse(mouse::Event::CursorMoved { position }) => {
            let mut last = crabot::lock(&LAST_CURSOR);
            (last.replace(position) != Some(position))
                .then_some(Message::Layout(LayoutEvent::CursorMoved(position)))
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
            Some(Message::Layout(LayoutEvent::LeftPressed {
                ignored: status == event::Status::Ignored,
            }))
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::Layout(LayoutEvent::LeftReleased))
        }
        Event::Window(window::Event::Resized(size)) => {
            Some(Message::Layout(LayoutEvent::WindowResized(size)))
        }
        Event::Window(window::Event::Moved(pos)) => {
            Some(Message::Layout(LayoutEvent::WindowMoved(pos)))
        }
        Event::Window(window::Event::Focused) => {
            Some(Message::Layout(LayoutEvent::WindowFocusChanged(true)))
        }
        Event::Window(window::Event::Unfocused) => {
            Some(Message::Layout(LayoutEvent::WindowFocusChanged(false)))
        }
        Event::Window(window::Event::FileHovered(_)) => {
            Some(Message::Prompt(PromptEvent::FilesHovered))
        }
        Event::Window(window::Event::FilesHoveredLeft) => {
            Some(Message::Prompt(PromptEvent::FilesHoveredLeft))
        }
        Event::Window(window::Event::FileDropped(path)) => {
            Some(Message::Prompt(PromptEvent::FileDropped(path)))
        }
        // Handle Escape even when captured so overlays close in one keypress.
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) => Some(Message::Layout(LayoutEvent::EscapePressed)),
        // Track Ctrl even when a widget captured the event (Ctrl+Click on links).
        // Must precede the command()-guarded shortcut arm, which would swallow a
        // bare Control KeyPressed; ModifiersChanged drives the state, and
        // emission is deduplicated to avoid redundant view rebuilds.
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            let held = modifiers.command();
            (held != CTRL_HELD.swap(held, Ordering::Relaxed))
                .then_some(Message::Layout(LayoutEvent::CtrlHeld(held)))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Control),
            ..
        }) => (!CTRL_HELD.swap(true, Ordering::Relaxed))
            .then_some(Message::Layout(LayoutEvent::CtrlHeld(true))),
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: keyboard::Key::Named(keyboard::key::Named::Control),
            ..
        }) => CTRL_HELD
            .swap(false, Ordering::Relaxed)
            .then_some(Message::Layout(LayoutEvent::CtrlHeld(false))),
        // Skip keyboard shortcuts when a widget already captured the
        // event (e.g. dropdown overlay handling arrow-key navigation).
        Event::Keyboard(_) if status == event::Status::Captured => None,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            ..
        }) => Some(Message::Conversation(ConversationEvent::NavigateSession(
            true,
        ))),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowDown),
            ..
        }) => Some(Message::Conversation(ConversationEvent::NavigateSession(
            false,
        ))),
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
            if modifiers.command() =>
        {
            match key.as_ref() {
                keyboard::Key::Character("f") => Some(Message::Conversation(
                    ConversationEvent::SearchEvent(crate::views::SearchEvent::ToggleSearch),
                )),
                keyboard::Key::Character("e") => Some(Message::Conversation(
                    ConversationEvent::ToggleAllDialogsExpand,
                )),
                keyboard::Key::Character("=") => {
                    Some(Message::Layout(LayoutEvent::Zoom(FONT_SCALE_STEP)))
                }
                keyboard::Key::Character("-") => {
                    Some(Message::Layout(LayoutEvent::Zoom(-FONT_SCALE_STEP)))
                }
                keyboard::Key::Character(
                    digit @ ("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"),
                ) => {
                    // Ctrl+1–9 → Nth tab; Ctrl+0 → last tab (common convention).
                    let digit = (digit.as_bytes()[0] - b'0') as usize;
                    Some(Message::Conversation(ConversationEvent::SwitchTabByDigit(
                        digit,
                    )))
                }
                keyboard::Key::Character("n") => {
                    Some(Message::Conversation(ConversationEvent::NewSession))
                }
                keyboard::Key::Character("w") => {
                    Some(Message::Conversation(ConversationEvent::CloseCurrentTab))
                }
                _ => None,
            }
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Shift),
            ..
        }) => Some(Message::Layout(LayoutEvent::ShiftHeld(true))),
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: keyboard::Key::Named(keyboard::key::Named::Shift),
            ..
        }) => Some(Message::Layout(LayoutEvent::ShiftHeld(false))),
        // Message-view scroll shortcuts (Home/End/PageUp/PageDown/Space).
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Home),
            ..
        }) => Some(Message::Layout(LayoutEvent::ScrollToHome)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::End),
            ..
        }) => Some(Message::Layout(LayoutEvent::ScrollToEnd)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::PageUp),
            ..
        }) => Some(Message::Layout(LayoutEvent::ScrollPageUp)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::PageDown),
            ..
        }) => Some(Message::Layout(LayoutEvent::ScrollPageDown)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Space),
            ..
        }) => Some(Message::Layout(LayoutEvent::ScrollPageDown)),
        _ => None,
    }
}

/// Global event subscription mapping raw OS/input events to domain [`Message`]s.
pub(crate) fn subscription(state: &App) -> Subscription<Message> {
    let event_sub = event::listen_with(|event, status, id| {
        if is_main_window(id) {
            return map_event(event, status);
        }
        // The notice waits for its frames to report that they closed.
        matches!(event, Event::Window(window::Event::Closed))
            .then_some(Message::Notice(super::notice::NoticeEvent::Closed(id)))
    });

    // Only subscribe to the auto-repeat timer while an arrow is held,
    // avoiding unnecessary timer ticks when idle.
    let repeat_sub = if state.conversation.tab_bar_held_direction.is_some() {
        time::every(std::time::Duration::from_millis(SCROLL_REPEAT_MS))
            .map(|_| Message::Conversation(ConversationEvent::TabBarScrollTick))
    } else {
        Subscription::none()
    };
    // Only watch a live drag highlight, so a lost OS event cannot leave it on.
    let drop_hover_sub = if state.prompt.drop_hover_at.is_some() {
        time::every(std::time::Duration::from_secs(1))
            .map(|_| Message::Prompt(PromptEvent::DropHoverCheck))
    } else {
        Subscription::none()
    };
    Subscription::batch([
        event_sub,
        // Closing an overlay is not closing the application.
        window::close_requests().filter_map(|id| {
            is_main_window(id).then_some(Message::Conversation(ConversationEvent::AppClosing))
        }),
        repeat_sub,
        drop_hover_sub,
        // Refresh the Date field when the local date rolls over at midnight.
        Subscription::run(midnight_events),
        // Redraw Markdown formulas as background renders finish.
        Subscription::run(crate::views::math::events).map(|()| Message::MathRendered),
        // One tick per process start/exit; each tick refreshes the cached
        // process list in App state (plus one initial snapshot tick).
        Subscription::run(process::events).map(|_| Message::ProcessTick),
        // One tick per ACP command queued by the server handlers; each tick
        // drains the queue in App::update (plus one initial drain tick).
        Subscription::run(crate::acp::events)
            .map(|_| Message::Acp(crate::acp::AcpMessage::CommandTick)),
        // Drain queued screen-notice commands, including one initial tick.
        Subscription::run(crabot::tools::notice::events)
            .map(|()| Message::Notice(super::notice::NoticeEvent::Tick)),
    ])
}
