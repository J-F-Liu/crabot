//! Taskbar attention for background sessions: a finished turn flashes once,
//! a pending `ask` or a failed run keeps flashing until the window is focused.

use std::sync::Mutex;

use gpui_kit::Window;

use super::task::{AppTask, UiCommand};

/// How long the taskbar keeps asking for attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Attention {
    /// A single one-shot request.
    Flash,
    /// Repeat flashing until the window regains focus.
    UntilFocused,
}

/// Who asked for the current taskbar attention request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    /// A session turn or a pending question.
    Session,
    /// The screen notice shown before `send_input` acts.
    Notice,
}

/// Window-side attention action executed by `AppView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttentionCommand {
    Raise(Attention, u64),
    Stop(u64),
}

struct AttentionState {
    owner: Option<Owner>,
    generation: u64,
}

/// The owner of the outstanding request, so one feature cannot cancel another's.
static STATE: Mutex<AttentionState> = Mutex::new(AttentionState {
    owner: None,
    generation: 0,
});

fn set_owner(owner: Option<Owner>) -> u64 {
    let mut state = crabot::lock(&STATE);
    state.owner = owner;
    state.generation = state.generation.wrapping_add(1);
    state.generation
}

/// Whether `generation` is still the latest attention request.
pub(crate) fn is_current(generation: u64) -> bool {
    crabot::lock(&STATE).generation == generation
}

/// Raise attention for an unfocused window.
pub(crate) fn raise(window_focused: bool, attention: Attention, owner: Owner) -> AppTask {
    if window_focused {
        return AppTask::none();
    }
    let generation = set_owner(Some(owner));
    AppTask::ui(UiCommand::Attention(AttentionCommand::Raise(
        attention, generation,
    )))
}

/// Drop `owner`'s state, returning the new generation when it owned attention.
fn clear_owner(owner: Owner) -> Option<u64> {
    let mut state = crabot::lock(&STATE);
    if state.owner != Some(owner) {
        return None;
    }
    state.owner = None;
    state.generation = state.generation.wrapping_add(1);
    Some(state.generation)
}

/// Drop the request `owner` raised; anyone else's request is left alone.
pub(crate) fn clear(owner: Owner) -> AppTask {
    clear_owner(owner)
        .map(|generation| AppTask::ui(UiCommand::Attention(AttentionCommand::Stop(generation))))
        .unwrap_or_else(AppTask::none)
}

/// Whether `owner` has an outstanding request.
pub(crate) fn owned_by(owner: Owner) -> bool {
    crabot::lock(&STATE).owner == Some(owner)
}

/// Forget the outstanding request after the window regained the focus, which
/// already stopped it.
pub(crate) fn forget() {
    set_owner(None);
}

/// Claim attention ownership directly (used by the standalone notice controller).
pub(crate) fn claim(owner: Owner) {
    set_owner(Some(owner));
}

/// Release `owner`'s claim if it still owns attention; returns whether released.
pub(crate) fn release_if_owned(owner: Owner) -> bool {
    clear_owner(owner).is_some()
}

/// Perform a one-shot platform attention request on `window`.
pub(crate) fn request_once(window: &Window) {
    #[cfg(windows)]
    win32::flash(window);
    #[cfg(not(windows))]
    window.request_attention();
}

/// Keep requesting attention until the window is focused or stopped.
pub(crate) fn request_until_focused(window: &Window) {
    #[cfg(windows)]
    win32::flash_until_focused(window);
    #[cfg(not(windows))]
    window.request_attention();
}

/// Stop any ongoing attention request on `window`.
pub(crate) fn stop(window: &Window) {
    #[cfg(windows)]
    win32::stop(window);
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
pub(crate) mod win32 {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_STOP, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
    };

    fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
            _ => None,
        }
    }

    fn flash_with(hwnd: HWND, flags: u32, count: u32) {
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: flags,
            uCount: count,
            dwTimeout: 0,
        };
        // SAFETY: the handle belongs to this window; the call only flashes its button.
        unsafe { FlashWindowEx(&info) };
    }

    /// Flash the window's taskbar button once, whatever else is on screen.
    pub(crate) fn flash(window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            flash_with(hwnd, FLASHW_TRAY, 1);
        }
    }

    /// Keep flashing until the window comes to the foreground or `stop` is called.
    pub(crate) fn flash_until_focused(window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            flash_with(hwnd, FLASHW_TRAY | FLASHW_TIMERNOFG, 0);
        }
    }

    pub(crate) fn stop(window: &Window) {
        if let Some(hwnd) = hwnd(window) {
            flash_with(hwnd, FLASHW_STOP, 0);
        }
    }
}
