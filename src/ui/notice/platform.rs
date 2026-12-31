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

/// Captured native window handle and one-time setup for a notice frame.
///
/// Native calls run while the App is unborrowed: synchronous Windows messages
/// can re-enter GPUI and must be able to borrow the App.
#[derive(Clone, Copy)]
pub(crate) struct NativeWindow(imp::NativeWindow);

impl NativeWindow {
    /// Capture the native handle and one-time window setup from `window`.
    pub(crate) fn capture(window: &Window, cx: &App) -> Option<Self> {
        imp::capture(window, cx).map(Self)
    }

    /// Place the window in native screen coordinates and apply its shape/passthrough.
    pub(crate) fn present(self, frame: Frame) {
        imp::present(self.0, frame);
    }

    /// Show a shaped window without activating it or stealing focus.
    pub(crate) fn show(self) {
        imp::show(self.0);
    }

    /// Hide a window synchronously, before input actions are allowed to start.
    pub(crate) fn hide(self) {
        imp::hide(self.0);
    }
}

#[cfg(windows)]
mod imp {
    use gpui_kit::{App, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_DIFF,
        RGN_OR, SetWindowRgn,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, SW_HIDE,
        SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    use crabot::tools::notice::{BORDER, Frame, LABEL_RADIUS};

    #[derive(Clone, Copy)]
    pub(super) struct NativeWindow(HWND);

    /// Native window handle; UFCS avoids GPUI's inherent `window_handle()`.
    fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
            _ => None,
        }
    }

    fn window_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
        let mut rect = RECT::default();
        // SAFETY: hwnd belongs to a live notice window.
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            return None;
        }
        Some((
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ))
    }

    pub(super) fn capture(window: &Window, _cx: &App) -> Option<NativeWindow> {
        hwnd(window).map(NativeWindow)
    }

    pub(super) fn present(window: NativeWindow, frame: Frame) {
        let hwnd = window.0;
        // SAFETY: the handle belongs to a live notice window; Win32 APIs only style/clip it.
        unsafe {
            // Hide from Alt+Tab/taskbar and preserve the target's focus before measuring.
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let wanted_style = style | WS_EX_TOOLWINDOW as isize | WS_EX_NOACTIVATE as isize;
            if wanted_style != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted_style);
            }

            let native = frame.native();
            let client_rect = (
                pixel(native.x),
                pixel(native.y),
                pixel(native.width),
                pixel(native.height),
            );
            // Borderless windows still carry non-client insets: size the outer rect so the
            // client area matches the frame, re-applying after WM_DPICHANGED moves the window.
            for _ in 0..3 {
                let Some(inset) = client_metrics(hwnd) else {
                    return;
                };
                let outer = (
                    client_rect.0 - inset.left,
                    client_rect.1 - inset.top,
                    client_rect.2 + inset.border_width,
                    client_rect.3 + inset.border_height,
                );
                if window_rect(hwnd) == Some(outer) {
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                    break;
                }
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    outer.0,
                    outer.1,
                    outer.2,
                    outer.3,
                    SWP_NOACTIVATE,
                );
            }

            // Re-read after SetWindowPos: WM_NCCALCSIZE settles the client rect.
            let Some(client) = client_metrics(hwnd) else {
                return;
            };
            let scale = client.width as f32 / frame.rect.width.max(1.0);
            let thickness = pixel(BORDER * scale).max(1);
            // Window regions use window coordinates, while GPUI paints in client coordinates.
            let (left, top) = (client.left, client.top);
            let ring = CreateRectRgn(left, top, left + client.width, top + client.height);
            if ring.is_null() {
                return;
            }
            let hole = CreateRectRgn(
                left + thickness,
                top + thickness,
                left + client.width - thickness,
                top + client.height - thickness,
            );
            if !hole.is_null() {
                CombineRgn(ring, ring, hole, RGN_DIFF);
                DeleteObject(hole);
            }
            if frame.announce {
                let label = frame.label();
                // Follow the view's rounded capsule so no opaque corners show through.
                let corner = pixel(LABEL_RADIUS * 2.0 * scale);
                let capsule = CreateRoundRectRgn(
                    left + pixel(label.x * scale),
                    top + pixel(label.y * scale),
                    left + pixel((label.x + label.width) * scale),
                    top + pixel((label.y + label.height) * scale),
                    corner,
                    corner,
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

    /// Client area position inside the window and the non-client border widths.
    struct ClientMetrics {
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        border_width: i32,
        border_height: i32,
    }

    fn client_metrics(hwnd: HWND) -> Option<ClientMetrics> {
        let (window_x, window_y, window_width, window_height) = window_rect(hwnd)?;
        let mut client = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: hwnd belongs to a live window on this thread.
        if unsafe {
            GetClientRect(hwnd, &mut client) == 0 || ClientToScreen(hwnd, &mut origin) == 0
        } {
            return None;
        }
        let width = client.right - client.left;
        let height = client.bottom - client.top;
        Some(ClientMetrics {
            left: origin.x - window_x,
            top: origin.y - window_y,
            width,
            height,
            border_width: window_width - width,
            border_height: window_height - height,
        })
    }

    pub(super) fn show(window: NativeWindow) {
        // SAFETY: handle belongs to this live window on this thread; already positioned and
        // clipped while hidden. Synchronous ShowWindow keeps show/hide order deterministic.
        unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    }

    pub(super) fn hide(window: NativeWindow) {
        // SAFETY: handle belongs to this live window on this thread. Unlike GPUI's
        // ShowWindowAsync in Drop, ShowWindow synchronously clears WS_VISIBLE.
        unsafe { ShowWindow(window.0, SW_HIDE) };
    }

    fn pixel(value: f32) -> i32 {
        value.round() as i32
    }
}

#[cfg(target_os = "linux")]
mod imp {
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

    #[derive(Clone, Copy)]
    pub(super) struct NativeWindow(u32);

    static CONNECTION: Mutex<Option<RustConnection>> = Mutex::new(None);

    fn window_id(window: &Window) -> Option<u32> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Xlib(raw) => Some(raw.window as u32),
            RawWindowHandle::Xcb(raw) => Some(raw.window.get()),
            _ => None,
        }
    }

    pub(super) fn capture(window: &Window, _cx: &App) -> Option<NativeWindow> {
        window_id(window).map(NativeWindow)
    }

    pub(super) fn present(window: NativeWindow, frame: Frame) {
        let id = window.0;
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

    pub(super) fn show(window: NativeWindow) {
        let id = window.0;
        with_connection(|connection| {
            let _ = connection.map_window(id);
            let _ = connection.flush();
        });
    }

    pub(super) fn hide(window: NativeWindow) {
        let id = window.0;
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
mod imp {
    use std::ffi::c_void;

    use gpui_kit::{App, Window};
    use objc2_app_kit::{NSFloatingWindowLevel, NSView, NSWindow};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use crabot::tools::notice::Frame;

    #[derive(Clone, Copy)]
    pub(super) struct NativeWindow {
        /// NSView backing the GPUI window; its NSWindow is resolved on the main thread.
        ns_view: *mut c_void,
        primary_height: Option<f64>,
    }

    pub(super) fn capture(window: &Window, cx: &App) -> Option<NativeWindow> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
            return None;
        };
        // SAFETY: `ns_view` is the live NSView backing this GPUI window on the main thread.
        let view: &NSView = unsafe { &*(raw.ns_view.as_ptr() as *const NSView) };
        let ns_window = view.window()?;
        // `titlebar: None` panels carry a titled style mask and titlebar container; hide them
        // and the default shadow so only our ring and label draw on the transparent window.
        window.set_native_titlebar_visibility(false);
        ns_window.setHasShadow(false);
        ns_window.setIgnoresMouseEvents(true);
        ns_window.setLevel(NSFloatingWindowLevel);
        let primary_height = cx
            .primary_display()
            .map(|display| f64::from(display.bounds().size.height.as_f32()));
        Some(NativeWindow {
            ns_view: raw.ns_view.as_ptr(),
            primary_height,
        })
    }

    pub(super) fn present(window: NativeWindow, frame: Frame) {
        // `frame.rect` is top-left Quartz points; AppKit frames use bottom-left origin at
        // the primary screen. `FullSizeContentView` makes frame size equal content size.
        let primary_height = window.primary_height.unwrap_or(frame.rect.height as f64);
        let x = f64::from(frame.rect.x);
        let y = primary_height - f64::from(frame.rect.y) - f64::from(frame.rect.height);
        let w = f64::from(frame.rect.width.max(1.0));
        let h = f64::from(frame.rect.height.max(1.0));
        with_ns_window(window, |ns_window| {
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

    pub(super) fn show(window: NativeWindow) {
        with_ns_window(window, |ns_window| {
            // Same non-key ordering GPUI uses for `focus: false` popups.
            ns_window.orderFront(None);
        });
    }

    pub(super) fn hide(window: NativeWindow) {
        with_ns_window(window, |ns_window| {
            // `orderOut:` removes the window from the screen synchronously.
            ns_window.orderOut(None);
        });
    }

    fn with_ns_window(window: NativeWindow, f: impl FnOnce(&NSWindow)) {
        // SAFETY: `ns_view` is the live NSView backing this notice window on the main thread.
        let view: &NSView = unsafe { &*(window.ns_view as *const NSView) };
        if let Some(ns_window) = view.window() {
            f(&ns_window);
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use crabot::tools::notice::Frame;
    use gpui_kit::{App, Window};

    #[derive(Clone, Copy)]
    pub(super) struct NativeWindow;

    pub(super) fn capture(_window: &Window, _cx: &App) -> Option<NativeWindow> {
        Some(NativeWindow)
    }

    pub(super) fn present(_window: NativeWindow, _frame: Frame) {}

    pub(super) fn show(_window: NativeWindow) {}

    pub(super) fn hide(_window: NativeWindow) {}
}
