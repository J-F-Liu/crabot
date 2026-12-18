//! Absolute pointer coordinates in each platform's native screen units:
//! physical pixels on Windows (via a per-monitor DPI context), raw X on
//! Linux, and NSEvent points flipped to top-left on macOS.

#[cfg(any(windows, test))]
use crate::Rect;
#[cfg(windows)]
use crate::coords::UNIT;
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
             ({}, {}) {}x{} {UNIT}",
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

/// The pointer's absolute position in native screen units.
#[cfg(target_os = "macos")]
pub(crate) fn pointer_location(_enigo: &Enigo) -> Option<(i32, i32)> {
    let height = primary_screen_height()?;
    // NSEvent uses points with the origin at the primary screen's bottom-left.
    let point = objc2_app_kit::NSEvent::mouseLocation();
    Some(flip_y((point.x, point.y), height))
}

/// The pointer's absolute position in native screen units.
#[cfg(not(target_os = "macos"))]
pub(crate) fn pointer_location(enigo: &Enigo) -> Option<(i32, i32)> {
    #[cfg(windows)]
    let _physical = PhysicalPixels::enter().ok()?;
    enigo.location().ok()
}

/// Flip an event point's bottom-left y into the crate's top-left space.
#[cfg(any(target_os = "macos", test))]
fn flip_y((x, y): (f64, f64), primary_height: f32) -> (i32, i32) {
    (
        x.round() as i32,
        (f64::from(primary_height) - y).round() as i32,
    )
}

/// The primary display's height in points.
#[cfg(target_os = "macos")]
fn primary_screen_height() -> Option<f32> {
    let monitors = xcap::Monitor::all().ok()?;
    let monitor = monitors
        .iter()
        .find(|monitor| monitor.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())?;
    let height = monitor.height().ok()? as f32;
    (height > 0.0).then_some(height)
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

#[cfg(test)]
mod tests {
    use super::flip_y;

    #[test]
    fn flip_y_maps_bottom_left_to_top_left() {
        assert_eq!(flip_y((100.4, 100.4), 1080.0), (100, 980));
        assert_eq!(flip_y((0.0, 0.0), 1080.0), (0, 1080));
        assert_eq!(flip_y((1920.0, 1080.0), 1080.0), (1920, 0));
    }
}
