//! Absolute pointer coordinates across the virtual desktop.
//!
//! Windows pointer APIs use the thread's DPI-scaled desktop. Queries and moves
//! here temporarily use per-monitor awareness to keep physical pixels.

#[cfg(any(windows, test))]
use crate::Rect;
#[cfg(not(windows))]
use enigo::Coordinate;
use enigo::{Enigo, Mouse};

/// Move the pointer to absolute screen coordinates.
#[cfg(not(windows))]
pub(crate) fn move_pointer(enigo: &mut Enigo, x: i32, y: i32) -> Result<(), String> {
    enigo
        .move_mouse(x, y, Coordinate::Abs)
        .map_err(|error| format!("move to ({x}, {y}) failed: {error}"))
}

/// Move across the virtual desktop; enigo's Windows move only handles the primary monitor.
#[cfg(windows)]
pub(crate) fn move_pointer(_enigo: &mut Enigo, x: i32, y: i32) -> Result<(), String> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, mouse_event,
    };

    let _physical =
        PhysicalPixels::enter().map_err(|error| format!("move to ({x}, {y}) failed: {error}"))?;
    let desktop = virtual_desktop().ok_or("The display reports no usable virtual screen.")?;
    if !desktop.contains((x as f32, y as f32)) {
        return Err(format!(
            "move to ({x}, {y}) failed: outside the virtual screen \
             ({}, {}) {}x{}",
            desktop.x, desktop.y, desktop.width, desktop.height
        ));
    }
    let (dx, dy) = absolute(desktop, (x, y));
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    // SAFETY: `mouse_event` only injects a validated pointer move.
    unsafe {
        mouse_event(flags, dx, dy, 0, 0);
    }
    Ok(())
}

/// The pointer's absolute position, in physical pixels on Windows.
pub(crate) fn pointer_location(enigo: &Enigo) -> Option<(i32, i32)> {
    #[cfg(windows)]
    let _physical = PhysicalPixels::enter().ok()?;
    enigo.location().ok()
}

/// The virtual desktop, in physical screen pixels.
#[cfg(windows)]
fn virtual_desktop() -> Option<Rect> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    // SAFETY: `GetSystemMetrics` only reads display metrics.
    let (x, y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let desktop = Rect::new(x as f32, y as f32, width as f32, height as f32);
    desktop.is_usable().then_some(desktop)
}

/// Scale a point into the 0-65535 space injected moves use.
#[cfg(any(windows, test))]
#[allow(dead_code)] // Windows is the only caller.
fn absolute(desktop: Rect, (x, y): (i32, i32)) -> (i32, i32) {
    let axis = |value: i32, origin: f32, extent: f32| {
        let span = (extent as i64 - 1).max(1);
        let offset = i64::from(value) - i64::from(origin as i32);
        ((offset * 65_535 + span / 2) / span) as i32
    };
    (
        axis(x, desktop.x, desktop.width),
        axis(y, desktop.y, desktop.height),
    )
}

/// A per-monitor thread DPI context, restored when it drops.
#[cfg(windows)]
struct PhysicalPixels {
    /// Previous non-null thread context.
    previous: windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT,
}

#[cfg(windows)]
impl PhysicalPixels {
    fn enter() -> Result<Self, String> {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext,
        };

        // Prefer v2, falling back to v1 on Windows 10 before 1703.
        for context in [
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE,
        ] {
            // SAFETY: switches this thread's DPI awareness; `drop` restores it.
            let previous = unsafe { SetThreadDpiAwarenessContext(context) };
            if !previous.is_null() {
                return Ok(Self { previous });
            }
        }
        Err(format!(
            "this thread cannot be switched to per-monitor DPI awareness: {}",
            std::io::Error::last_os_error()
        ))
    }
}

#[cfg(windows)]
impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext;

        // SAFETY: `previous` is the non-null context returned by `enter`.
        unsafe {
            SetThreadDpiAwarenessContext(self.previous);
        }
    }
}
