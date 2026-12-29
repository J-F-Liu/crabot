//! Native window shaping and click-through for `send_input` screen notice windows.

use crabot::tools::notice::Frame;
use gpui_kit::{App, Window};

/// Native Wayland cannot clip frames; X11/XWayland and other backends can.
pub(crate) fn supports_overlay(window: &Window) -> bool {
    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        matches!(
            HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()),
            Ok(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_))
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        true
    }
}

/// Place the notice window in native screen coordinates and apply its shape/passthrough.
pub(crate) fn present_window(window: &Window, cx: &App, frame: Frame) {
    shape::apply(window, cx, frame);
}

/// Show a shaped notice window without activating it or stealing focus.
pub(crate) fn show_window(window: &Window) {
    shape::show(window);
}

/// Hide a notice window synchronously, before input actions are allowed to start.
pub(crate) fn hide_window(window: &Window) {
    shape::hide(window);
}

#[cfg(windows)]
mod shape {
    use gpui_kit::{App, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, SW_HIDE,
        SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use crabot::tools::notice::{BORDER, Frame};

    /// Native window handle; UFCS avoids GPUI's inherent `window_handle()`.
    fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub(super) fn apply(window: &Window, _cx: &App, frame: Frame) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: the handle belongs to this live GPUI window; Win32 APIs only style/clip it.
        unsafe {
            let native = frame.native();
            let wanted = (
                pixel(native.x),
                pixel(native.y),
                pixel(native.width),
                pixel(native.height),
            );
            let mut current = RECT::default();
            GetWindowRect(hwnd, &mut current);
            let placed = (
                current.left,
                current.top,
                current.right - current.left,
                current.bottom - current.top,
            );
            if placed != wanted {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    wanted.0,
                    wanted.1,
                    wanted.2,
                    wanted.3,
                    SWP_NOACTIVATE,
                );
            } else {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let wanted_style = style | WS_EX_TOOLWINDOW as isize | WS_EX_NOACTIVATE as isize;
            if wanted_style != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted_style);
            }

            let mut client = RECT::default();
            if GetClientRect(hwnd, &mut client) == 0 {
                return;
            }
            let scale = client.right as f32 / frame.rect.width.max(1.0);
            let thickness = pixel(BORDER * scale).max(1);
            let ring = CreateRectRgn(0, 0, client.right, client.bottom);
            if ring.is_null() {
                return;
            }
            let hole = CreateRectRgn(
                thickness,
                thickness,
                client.right - thickness,
                client.bottom - thickness,
            );
            if !hole.is_null() {
                CombineRgn(ring, ring, hole, RGN_DIFF);
                DeleteObject(hole);
            }
            if frame.announce {
                let label = frame.label();
                let capsule = CreateRectRgn(
                    pixel(label.x * scale),
                    pixel(label.y * scale),
                    pixel((label.x + label.width) * scale),
                    pixel((label.y + label.height) * scale),
                );
                if !capsule.is_null() {
                    CombineRgn(ring, ring, capsule, RGN_OR);
                    DeleteObject(capsule);
                }
            }
            if SetWindowRgn(hwnd, ring, 1) == 0 {
                DeleteObject(ring);
            }
        }
    }

    pub(super) fn show(window: &Window) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: hwnd belongs to this live window on this thread; already positioned and
        // clipped while hidden. Synchronous ShowWindow keeps show/hide order deterministic.
        unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    }

    pub(super) fn hide(window: &Window) {
        let Some(hwnd) = hwnd(window) else {
            return;
        };
        // SAFETY: hwnd belongs to this live window on this thread. Unlike GPUI's
        // ShowWindowAsync in Drop, ShowWindow synchronously clears WS_VISIBLE.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
    }

    fn pixel(value: f32) -> i32 {
        value.round() as i32
    }
}

#[cfg(target_os = "linux")]
mod shape {
    use std::sync::Mutex;

    use gpui_kit::{App, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
    use x11rb::protocol::xproto::{
        ClipOrdering, ConfigureWindowAux, ConnectionExt as _, Rectangle,
    };
    use x11rb::rust_connection::RustConnection;

    use crabot::tools::notice::{BORDER, Frame};

    static CONNECTION: Mutex<Option<RustConnection>> = Mutex::new(None);

    fn window_id(window: &Window) -> Option<u32> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Xlib(raw) => Some(raw.window as u32),
            RawWindowHandle::Xcb(raw) => Some(raw.window.get()),
            _ => None,
        }
    }

    pub(super) fn apply(window: &Window, _cx: &App, frame: Frame) {
        let Some(id) = window_id(window) else {
            return;
        };
        with_connection(|connection| {
            let native = frame.native();
            let _ = connection.configure_window(
                id,
                &ConfigureWindowAux::new()
                    .x(native.x as i32)
                    .y(native.y as i32)
                    .width(native.width as u32)
                    .height(native.height as u32),
            );
            let _ = connection.flush();
            let Ok(cookie) = connection.get_geometry(id) else {
                return;
            };
            let Ok(geometry) = cookie.reply() else {
                return;
            };
            let scale = f32::from(geometry.width) / frame.rect.width.max(1.0);
            let (width, height) = (geometry.width as i16, geometry.height as i16);
            let thickness = ((BORDER * scale).round() as i16)
                .max(1)
                .min(width / 2)
                .min(height / 2);
            let bar = |x: i16, y: i16, width: i16, height: i16| Rectangle {
                x,
                y,
                width: width as u16,
                height: height as u16,
            };
            let mut rects = vec![
                bar(0, 0, width, thickness),
                bar(0, height - thickness, width, thickness),
                bar(0, 0, thickness, height),
                bar(width - thickness, 0, thickness, height),
            ];
            if frame.announce {
                let label = frame.label();
                let span = |value: f32| (value * scale).round().max(0.0) as u16;
                rects.push(Rectangle {
                    x: (label.x * scale).round() as i16,
                    y: (label.y * scale).round() as i16,
                    width: span(label.width),
                    height: span(label.height),
                });
            }
            let _ = connection.shape_rectangles(
                SO::SET,
                SK::BOUNDING,
                ClipOrdering::UNSORTED,
                id,
                0,
                0,
                &rects,
            );
            // Empty INPUT shape makes every mouse click pass through to the target app.
            let empty: [Rectangle; 0] = [];
            let _ = connection.shape_rectangles(
                SO::SET,
                SK::INPUT,
                ClipOrdering::UNSORTED,
                id,
                0,
                0,
                &empty,
            );
            let _ = connection.flush();
        });
    }

    pub(super) fn show(window: &Window) {
        let Some(id) = window_id(window) else {
            return;
        };
        with_connection(|connection| {
            let _ = connection.map_window(id);
            let _ = connection.flush();
        });
    }

    pub(super) fn hide(window: &Window) {
        let Some(id) = window_id(window) else {
            return;
        };
        with_connection(|connection| {
            let _ = connection.unmap_window(id);
            // Round-trip so the server has processed the unmap before `go` wakes input actions.
            if let Ok(cookie) = connection.get_input_focus() {
                let _ = cookie.reply();
            } else {
                let _ = connection.flush();
            }
        });
    }

    fn with_connection(f: impl FnOnce(&RustConnection)) {
        let mut connection = crabot::lock(&CONNECTION);
        if connection.is_none() {
            *connection = x11rb::connect(None).ok().map(|(connection, _)| connection);
        }
        if let Some(connection) = connection.as_ref() {
            f(connection);
        }
    }
}

/// macOS has no window region: transparent window draws its own ring and ignores clicks.
#[cfg(target_os = "macos")]
mod shape {
    use gpui_kit::{App, Window};
    use objc2_app_kit::{NSFloatingWindowLevel, NSView, NSWindow};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use crabot::tools::notice::Frame;

    pub(super) fn apply(window: &Window, cx: &App, frame: Frame) {
        with_ns_window(window, |ns_window| {
            // GPUI creates `titlebar: None` panels with a transparent-but-titled style mask and
            // titlebar container; hide that container and disable the default shadow so only
            // our ring and label draw on the transparent window.
            window.set_native_titlebar_visibility(false);
            ns_window.setHasShadow(false);
            ns_window.setIgnoresMouseEvents(true);
            ns_window.setLevel(NSFloatingWindowLevel);

            // `frame.rect` is in points in Quartz's top-left global space (primary top-left
            // `(0, 0)`); AppKit frames use points with bottom-left origin at the primary
            // screen's bottom-left corner. `FullSizeContentView` makes frame size == content.
            let primary_height = cx
                .primary_display()
                .map_or(frame.rect.height as f64, |display| {
                    f64::from(display.bounds().size.height.as_f32())
                });
            let x = f64::from(frame.rect.x);
            let y = primary_height - f64::from(frame.rect.y) - f64::from(frame.rect.height);
            let w = f64::from(frame.rect.width.max(1.0));
            let h = f64::from(frame.rect.height.max(1.0));
            let current = ns_window.frame();
            if (current.origin.x - x).abs() > 0.5
                || (current.origin.y - y).abs() > 0.5
                || (current.size.width - w).abs() > 0.5
                || (current.size.height - h).abs() > 0.5
            {
                let mut target = current;
                target.origin.x = x;
                target.origin.y = y;
                target.size.width = w;
                target.size.height = h;
                ns_window.setFrame_display(target, false);
            }
        });
    }

    pub(super) fn show(window: &Window) {
        with_ns_window(window, |ns_window| {
            // Same non-key ordering GPUI uses for `focus: false` popups.
            ns_window.orderFront(None);
        });
    }

    pub(super) fn hide(window: &Window) {
        with_ns_window(window, |ns_window| {
            // `orderOut:` removes the window from the screen synchronously.
            ns_window.orderOut(None);
        });
    }

    fn with_ns_window(window: &Window, f: impl FnOnce(&NSWindow)) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
            return;
        };
        // SAFETY: `ns_view` is the live NSView backing this GPUI window on the main thread.
        let view: &NSView = unsafe { &*(raw.ns_view.as_ptr() as *const NSView) };
        if let Some(ns_window) = view.window() {
            f(&ns_window);
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod shape {
    use crabot::tools::notice::Frame;
    use gpui_kit::{App, Window};

    pub(super) fn apply(_window: &Window, _cx: &App, _frame: Frame) {}

    pub(super) fn show(_window: &Window) {}

    pub(super) fn hide(_window: &Window) {}
}
