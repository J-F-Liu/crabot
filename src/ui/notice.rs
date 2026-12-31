//! Multi-window `NoticeController` for `send_input` frames; routes non-main closes by `WindowId`.

pub mod platform;
pub mod view;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crabot::i18n::Lang;
use crabot::tools::notice::{self, Command, Frame};
use futures::StreamExt as _;
use gpui_kit::{
    AnyWindowHandle, App as GpuiApp, AppContext, AsyncApp, Bounds, Context, WeakEntity,
    WindowBackgroundAppearance, WindowBounds, WindowId, WindowKind, WindowOptions, point, px, size,
};

use self::platform::NativeWindow;
use self::view::NoticeFrameView;
use crate::app::attention::{self, Owner};

/// Re-place frames after monitor/DPI changes settle.
const SETTLE_DELAYS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(1500)];

/// An open notice frame window and its native handle.
struct NoticeWindow {
    handle: AnyWindowHandle,
    native: NativeWindow,
    frame: Frame,
}

pub(crate) struct NoticeController {
    main_window: AnyWindowHandle,
    lang: Lang,
    windows: HashMap<WindowId, NoticeWindow>,
    opening: usize,
    generation: u64,
    go: Option<Sender<()>>,
    _event_task: Option<gpui_kit::Task<()>>,
}

impl NoticeController {
    pub(crate) fn new(main_window: AnyWindowHandle, lang: Lang, cx: &mut Context<Self>) -> Self {
        let mut stream = notice::events();
        let event_task = cx.spawn(async move |weak, cx: &mut AsyncApp| {
            'events: while stream.next().await.is_some() {
                for command in notice::take_commands() {
                    match command {
                        Command::Show { frames, go } => {
                            let release_after_close = frames.is_empty();
                            let Ok(closing) =
                                weak.update(&mut *cx, |this, vcx| this.show(frames, go, vcx))
                            else {
                                break 'events;
                            };
                            close_windows(cx, closing);
                            if release_after_close {
                                let _ = weak.update(&mut *cx, |this, vcx| this.release(vcx));
                            }
                        }
                        Command::Finish => {
                            let Ok(closing) = weak.update(&mut *cx, |this, _| this.finish()) else {
                                break 'events;
                            };
                            close_windows(cx, closing);
                            let _ = weak.update(&mut *cx, |this, vcx| this.finish_attention(vcx));
                        }
                    }
                }
            }
        });

        Self {
            main_window,
            lang,
            windows: HashMap::new(),
            opening: 0,
            generation: 0,
            go: None,
            _event_task: Some(event_task),
        }
    }

    pub(crate) fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    /// Clear bookkeeping for a non-main close; countdown hides and releases `go` itself.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn on_window_closed(&mut self, window_id: WindowId, _cx: &mut Context<Self>) {
        self.windows.remove(&window_id);
    }

    /// Close every notice window immediately (app shutdown).
    pub(crate) fn close_all_for_shutdown(&mut self, cx: &mut GpuiApp) {
        let windows = self.finish();
        remove_windows(cx, windows.into_iter().map(|window| window.handle));
        if attention::release_if_owned(Owner::Notice) {
            let main = self.main_window;
            let _ = main.update(cx, |_, w, _| attention::stop(w));
        }
    }

    fn is_live(&self, generation: u64) -> bool {
        generation == self.generation && self.go.is_some()
    }

    /// Replace any open frames and return the windows to close.
    fn show(
        &mut self,
        frames: Vec<Frame>,
        go: Sender<()>,
        cx: &mut Context<Self>,
    ) -> Vec<NoticeWindow> {
        let closing = self.take_windows();
        self.generation = self.generation.wrapping_add(1);
        self.go = Some(go);
        for frame in frames {
            self.opening += 1;
            self.open_one(frame, cx);
        }
        closing
    }

    fn open_one(&mut self, frame: Frame, cx: &mut Context<Self>) {
        let generation = self.generation;
        let lang = self.lang;
        let rect = frame.rect;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(rect.width.max(1.0)), px(rect.height.max(1.0))),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            // Create hidden for pre-show shaping (X11 maps in `Window::new`; builder shapes it).
            show: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            #[cfg(target_os = "macos")]
            window_background: WindowBackgroundAppearance::Transparent,
            #[cfg(not(target_os = "macos"))]
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };

        // Open directly on GPUI: `gpui_kit::open_window` adds an opaque Root background and
        // border insets that would cover or offset the frame. Capture native state in the
        // builder (X11 maps in `Window::new`; macOS setup precedes the first draw).
        let native_cell = Rc::new(Cell::new(None::<NativeWindow>));
        let native_in_builder = Rc::clone(&native_cell);
        let open_task = cx.open_window(options, move |window, cx| {
            let native = NativeWindow::capture(window, cx);
            // X11 maps in `Window::new`; shape immediately so it never shows unshaped.
            #[cfg(target_os = "linux")]
            if let Some(native) = native {
                native.present(frame);
            }
            native_in_builder.set(native);
            cx.new(|_| NoticeFrameView { frame, lang })
        });

        let weak = cx.entity().downgrade();
        // Detach rather than cancelling on supersede: late windows still close via the
        // generation check below instead of dropping an already-completed window handle.
        cx.spawn(async move |_weak_open, cx: &mut AsyncApp| {
            let Ok(window_handle) = open_task.await else {
                fail_open(&weak, cx, None, generation);
                return;
            };
            let handle: AnyWindowHandle = window_handle.into();
            let Some(native) = native_cell.take() else {
                fail_open(&weak, cx, Some(handle), generation);
                return;
            };
            let still_needed = weak
                .update(&mut *cx, |this, vcx| {
                    this.opened(handle, native, frame, generation, vcx)
                })
                .unwrap_or(false);
            if still_needed {
                // Native calls run unborrowed so synchronous Windows messages can re-enter GPUI.
                native.present(frame);
                native.show();
                // Showing may cross onto a display with another DPI, moving the window again.
                native.present(frame);
                let _ = handle.update(&mut *cx, |_, w, app_cx| w.bounds_changed(app_cx));
            } else {
                native.hide();
                remove_windows(cx, [handle]);
            }
        })
        .detach();
    }

    /// Returns `true` when the window was kept, `false` when it should be closed immediately.
    fn opened(
        &mut self,
        handle: AnyWindowHandle,
        native: NativeWindow,
        frame: Frame,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_live(generation) {
            // Notice finished or superseded while window was opening.
            return false;
        }
        self.windows.insert(
            handle.window_id(),
            NoticeWindow {
                handle,
                native,
                frame,
            },
        );
        self.finish_opening(generation, cx);
        true
    }

    /// Mark one pending window as settled and start the countdown once all are done.
    fn finish_opening(&mut self, generation: u64, cx: &mut Context<Self>) {
        self.opening = self.opening.saturating_sub(1);
        if self.opening == 0 && self.is_live(generation) {
            self.start_countdown(generation, cx);
        }
    }

    /// Count down while any frames are on screen, then release; release immediately if none opened.
    fn start_countdown(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.windows.is_empty() {
            self.release(cx);
            return;
        }
        self.schedule_timer(notice::COUNTDOWN, TimerKind::Countdown, generation, cx);
        for delay in SETTLE_DELAYS {
            self.schedule_timer(delay, TimerKind::Settle, generation, cx);
        }
    }

    fn schedule_timer(
        &self,
        delay: Duration,
        kind: TimerKind,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_weak_timer, cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            match kind {
                TimerKind::Countdown => {
                    let Some((closing, go)) = weak
                        .update(&mut *cx, |this, _| this.begin_countdown(generation))
                        .ok()
                        .flatten()
                    else {
                        return;
                    };
                    // Hide natively before `go`: GPUI close events are async and could leave
                    // frames visible while input actions run.
                    hide_windows(&closing);
                    release_go(go);
                    remove_windows(cx, closing.into_iter().map(|window| window.handle));
                    let _ = weak.update(&mut *cx, |this, vcx| this.flash_main(vcx));
                }
                TimerKind::Settle => {
                    let items = weak
                        .update(&mut *cx, |this, _| this.settle_items(generation))
                        .unwrap_or_default();
                    for (native, frame) in items {
                        native.present(frame);
                    }
                }
            }
        })
        .detach();
    }

    /// Take the windows and waiting sender once the countdown ends.
    fn begin_countdown(
        &mut self,
        generation: u64,
    ) -> Option<(Vec<NoticeWindow>, Option<Sender<()>>)> {
        if !self.is_live(generation) {
            return None;
        }
        Some((self.take_windows(), self.go.take()))
    }

    /// Frames to re-place after the window manager settled them.
    fn settle_items(&self, generation: u64) -> Vec<(NativeWindow, Frame)> {
        if !self.is_live(generation) {
            return Vec::new();
        }
        self.windows
            .values()
            .map(|window| (window.native, window.frame))
            .collect()
    }

    /// Drain open windows and clear pending-open bookkeeping.
    fn take_windows(&mut self) -> Vec<NoticeWindow> {
        self.opening = 0;
        self.windows.drain().map(|(_, window)| window).collect()
    }

    /// End the current notice, cancelling pending timers, and return its open windows.
    fn finish(&mut self) -> Vec<NoticeWindow> {
        self.generation = self.generation.wrapping_add(1);
        self.go = None;
        self.take_windows()
    }

    /// Leave one taskbar cue after the actions end, without taking focus.
    fn finish_attention(&mut self, cx: &mut Context<Self>) {
        if !attention::release_if_owned(Owner::Notice) {
            return;
        }
        let main = self.main_window;
        let _ = main.update(cx, |_, w, _| {
            attention::stop(w);
            if !w.is_window_active() {
                attention::request_once(w);
            }
        });
    }

    /// Start the taskbar flash and release the waiting call.
    fn release(&mut self, cx: &mut Context<Self>) {
        release_go(self.go.take());
        self.flash_main(cx);
    }

    /// Flash the main window unless a session's attention request is outstanding.
    fn flash_main(&mut self, cx: &mut Context<Self>) {
        if attention::owned_by(Owner::Session) {
            return;
        }
        let main = self.main_window;
        let _ = main.update(cx, |_, w, _| {
            if w.is_window_active() {
                return;
            }
            attention::claim(Owner::Notice);
            attention::request_until_focused(w);
        });
    }
}

/// Hide the windows natively while the App is unborrowed, then remove them from GPUI.
fn close_windows(cx: &mut AsyncApp, windows: Vec<NoticeWindow>) {
    hide_windows(&windows);
    remove_windows(cx, windows.into_iter().map(|window| window.handle));
}

fn hide_windows(windows: &[NoticeWindow]) {
    for window in windows {
        window.native.hide();
    }
}

fn remove_windows<C: AppContext>(cx: &mut C, handles: impl IntoIterator<Item = AnyWindowHandle>) {
    for handle in handles {
        let _ = handle.update(cx, |_, w, _| w.remove_window());
    }
}

fn release_go(go: Option<Sender<()>>) {
    if let Some(go) = go
        && go.send(()).is_err()
    {
        tracing::debug!("screen notice released after caller stopped waiting");
    }
}

/// Drop a window that failed to open or lost its native handle.
fn fail_open(
    weak: &WeakEntity<NoticeController>,
    cx: &mut AsyncApp,
    handle: Option<AnyWindowHandle>,
    generation: u64,
) {
    let _ = weak.update(&mut *cx, |this, vcx| {
        if generation == this.generation {
            this.finish_opening(generation, vcx);
        }
    });
    if let Some(handle) = handle {
        remove_windows(cx, [handle]);
    }
}

#[derive(Clone, Copy)]
enum TimerKind {
    Countdown,
    Settle,
}
