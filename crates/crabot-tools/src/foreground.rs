//! The foreground window, queried directly from each platform.

use tokio_util::sync::CancellationToken;

/// The foreground window's id, when the platform reports it. The id is in the
/// space XCap uses, so a listed window can be passed back as a `window_id`.
pub(crate) fn focused_window_id(cancel: &CancellationToken) -> Option<u32> {
    #[cfg(not(target_os = "linux"))]
    let _ = cancel;

    #[cfg(windows)]
    {
        windows::foreground_id()
    }
    #[cfg(target_os = "linux")]
    {
        x11::foreground_id(cancel)
    }
    #[cfg(target_os = "macos")]
    {
        macos::foreground_id()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// The foreground window's handle; Crabot's own windows included, which XCap filters out.
#[cfg(windows)]
mod windows {
    pub(super) fn foreground_id() -> Option<u32> {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        // SAFETY: reading the foreground handle touches no window state.
        let hwnd = unsafe { GetForegroundWindow() };
        // XCap truncates HWND to u32; `focus` sign-extends it back.
        (!hwnd.is_null()).then_some(hwnd as isize as u32)
    }
}

/// The window manager's `_NET_ACTIVE_WINDOW`; `None` without an EWMH desktop.
#[cfg(target_os = "linux")]
mod x11 {
    use tokio_util::sync::CancellationToken;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};

    /// Longest an unresponsive X11 server may hold up a foreground query.
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

    pub(super) fn foreground_id(cancel: &CancellationToken) -> Option<u32> {
        crate::await_worker(
            active_window,
            cancel,
            TIMEOUT,
            "Foreground window query",
            crate::DISPLAY_HINT,
        )
        .unwrap_or_else(|error| {
            tracing::debug!("could not read the foreground window id: {error}");
            None
        })
    }

    fn active_window() -> Result<Option<u32>, String> {
        let (conn, screen) =
            x11rb::connect(None).map_err(|error| format!("no X11 display: {error}"))?;
        let root = conn.setup().roots[screen].root;
        let property = conn
            .intern_atom(false, b"_NET_ACTIVE_WINDOW")
            .map_err(|error| error.to_string())?
            .reply()
            .map_err(|error| error.to_string())?
            .atom;
        let reply = conn
            .get_property(false, root, property, AtomEnum::WINDOW, 0, 1)
            .map_err(|error| error.to_string())?
            .reply()
            .map_err(|error| error.to_string())?;
        Ok(reply
            .value32()
            .and_then(|mut ids| ids.next())
            .filter(|&id| id != 0))
    }
}

/// The frontmost application's topmost window in the CoreGraphics window list.
#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use objc2_app_kit::NSWorkspace;
    use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFString};
    use objc2_core_graphics::{
        CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowNumber, kCGWindowOwnerPID,
    };

    pub(super) fn foreground_id() -> Option<u32> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = i64::from(app.processIdentifier());
        let options =
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        // SAFETY: the CoreGraphics window keys are immutable constants.
        let (owner_pid_key, number_key) = unsafe { (kCGWindowOwnerPID, kCGWindowNumber) };
        // On-screen windows come front to back.
        let windows = CGWindowListCopyWindowInfo(options, 0)?;
        for index in 0..windows.count() {
            // SAFETY: CoreGraphics fills the array with CFDictionary entries.
            let entry = unsafe { windows.value_at_index(index) }.cast::<CFDictionary>();
            let Some(entry) = (unsafe { entry.as_ref() }) else {
                continue;
            };
            if number(entry, owner_pid_key) != Some(pid) {
                continue;
            }
            if let Some(id) = number(entry, number_key) {
                return Some(id as u32);
            }
        }
        None
    }

    /// A `CFNumber` entry from a window dictionary.
    fn number(dict: &CFDictionary, key: &CFString) -> Option<i64> {
        // SAFETY: a present value for these window keys is a CFNumber.
        unsafe {
            let value = dict
                .value((key as *const CFString).cast::<c_void>())
                .cast::<CFNumber>()
                .as_ref()?;
            let mut out: i64 = 0;
            value
                .value(CFNumberType::SInt64Type, (&mut out as *mut i64).cast())
                .then_some(out)
        }
    }
}
