//! Multi-window controller for `send_input` screen feedback frames.
//!
//! Independent GPUI entity owned by `AppView`; routes non-main window closes by `WindowId`.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Duration;

use crabot::i18n::Lang;
use crabot::tools::notice::{self, Command, Frame};
use futures::StreamExt as _;
use gpui_kit::{
    AnyWindowHandle, App as GpuiApp, AppContext as _, AsyncApp, Bounds, Context,
    WindowBackgroundAppearance, WindowBounds, WindowId, WindowKind, WindowOptions, point, px, size,
};

use crate::app::attention::{self, Owner};
use crate::app::notice as notice_platform;
use crate::views::screen_notice::NoticeFrameView;

/// Re-place frames after monitor/DPI changes settle.
const SETTLE_DELAYS: [Duration; 2] = [Duration::from_millis(300), Duration::from_millis(1500)];

pub(crate) struct NoticeController {
    main_window: AnyWindowHandle,
    lang: Lang,
    frames: HashMap<WindowId, Frame>,
    handles: HashMap<WindowId, AnyWindowHandle>,
    opening: usize,
    generation: u64,
    go: Option<Sender<()>>,
    _event_task: Option<gpui_kit::Task<()>>,
}

impl NoticeController {
    pub(crate) fn new(main_window: AnyWindowHandle, lang: Lang, cx: &mut Context<Self>) -> Self {
        let weak = cx.entity().downgrade();
        let mut stream = notice::events();
        let event_task = cx.spawn(async move |_weak, cx: &mut AsyncApp| {
            while stream.next().await.is_some() {
                if weak
                    .update(&mut *cx, |this, vcx| this.handle_tick(vcx))
                    .is_err()
                {
                    break;
                }
            }
        });

        Self {
            main_window,
            lang,
            frames: HashMap::new(),
            handles: HashMap::new(),
            opening: 0,
            generation: 0,
            go: None,
            _event_task: Some(event_task),
        }
    }

    pub(crate) fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    /// Route a non-main window close from global `on_window_closed`; countdown
    /// hides windows and releases `go` itself, so this only clears bookkeeping.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn on_window_closed(&mut self, window_id: WindowId, _cx: &mut Context<Self>) {
        self.handles.remove(&window_id);
        self.frames.remove(&window_id);
    }

    /// Close every notice window immediately (app shutdown).
    pub(crate) fn close_all_for_shutdown(&mut self, cx: &mut GpuiApp) {
        self.generation = self.generation.wrapping_add(1);
        self.go = None;
        self.close_open_handles(cx);
        if attention::release_if_owned(Owner::Notice) {
            let main = self.main_window;
            let _ = main.update(cx, |_, w, _| attention::stop(w));
        }
    }

    fn is_live(&self, generation: u64) -> bool {
        generation == self.generation && self.go.is_some()
    }

    fn handle_tick(&mut self, cx: &mut Context<Self>) {
        for command in notice::take_commands() {
            match command {
                Command::Show { frames, go } => self.show(frames, go, cx),
                Command::Finish => self.finish(cx),
            }
        }
        cx.notify();
    }

    fn show(&mut self, frames: Vec<Frame>, go: Sender<()>, cx: &mut Context<Self>) {
        self.go = None;
        self.close_open_handles(cx);
        self.generation = self.generation.wrapping_add(1);
        self.go = Some(go);

        for frame in frames {
            self.opening += 1;
            self.open_one(frame, cx);
        }
        if self.opening == 0 {
            self.release(cx);
        }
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
            // Create hidden so `present_window` can shape before it is shown (Windows/macOS).
            // X11 maps in `Window::new`; shaping still runs immediately in the builder below.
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

        // Open directly on GPUI rather than `gpui_kit::open_window`: the kit wraps content
        // in a component Root with an opaque background and window-border insets, which
        // would cover the framed screen on transparent macOS windows and offset X11 regions.
        let open_task = cx.open_window(options, move |window, cx| {
            notice_platform::present_window(window, cx, frame);
            cx.new(|_| NoticeFrameView { frame, lang })
        });

        let weak = cx.entity().downgrade();
        // Detach rather than cancelling on supersede: late windows still close via the
        // generation check below instead of dropping an already-completed window handle.
        cx.spawn(async move |_weak_open, cx: &mut AsyncApp| {
            if let Ok(window_handle) = open_task.await {
                let any_handle: AnyWindowHandle = window_handle.into();
                let window_id = any_handle.window_id();
                let still_needed = weak
                    .update(&mut *cx, |this, vcx| {
                        this.opened(window_id, any_handle, frame, generation, vcx)
                    })
                    .unwrap_or(false);
                if !still_needed {
                    let _ = any_handle.update(&mut *cx, |_, w, _| {
                        notice_platform::hide_window(w);
                        w.remove_window();
                    });
                }
            } else {
                // Open failed: reduce pending count for this generation only.
                let _ = weak.update(&mut *cx, |this, vcx| {
                    if generation == this.generation {
                        this.finish_opening(generation, vcx);
                    }
                });
            }
        })
        .detach();
    }

    /// Returns `true` when the window was kept, `false` when it should be closed immediately.
    fn opened(
        &mut self,
        window_id: WindowId,
        any_handle: AnyWindowHandle,
        frame: Frame,
        generation: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.generation || self.go.is_none() {
            // Notice finished or superseded while window was opening.
            return false;
        }
        let presented = any_handle
            .update(cx, |_, w, app_cx| {
                notice_platform::present_window(w, app_cx, frame);
                notice_platform::show_window(w);
            })
            .is_ok();
        if !presented {
            self.finish_opening(generation, cx);
            return false;
        }
        self.frames.insert(window_id, frame);
        self.handles.insert(window_id, any_handle);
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
        if self.handles.is_empty() {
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
            let _ = weak.update(&mut *cx, |this, vcx| match kind {
                TimerKind::Countdown => this.countdown(generation, vcx),
                TimerKind::Settle => this.settle(generation, vcx),
            });
        })
        .detach();
    }

    fn settle(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self.is_live(generation) {
            return;
        }
        let items: Vec<(AnyWindowHandle, Frame)> = self
            .handles
            .iter()
            .filter_map(|(id, handle)| self.frames.get(id).map(|frame| (*handle, *frame)))
            .collect();
        for (handle, frame) in items {
            let _ = handle.update(cx, |_, w, app_cx| {
                notice_platform::present_window(w, app_cx, frame)
            });
        }
    }

    fn countdown(&mut self, generation: u64, cx: &mut Context<Self>) {
        if !self.is_live(generation) {
            return;
        }
        // Hide natively before sending `go`; GPUI's window drop and OS close events are
        // asynchronous and would otherwise let input actions run while frames are visible.
        self.close_open_handles(cx);
        self.release(cx);
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if let Some(go) = self.go.take()
            && go.send(()).is_err()
        {
            tracing::debug!("screen notice released after caller stopped waiting");
        }
        if attention::owned_by(Owner::Session) {
            return;
        }
        let main = self.main_window;
        let _ = main.update(cx, |_, w, _| {
            if w.is_window_active() {
                return;
            }
            attention::claim(Owner::Notice);
            #[cfg(windows)]
            attention::win32::flash_until_focused(w);
            #[cfg(not(windows))]
            w.request_attention();
        });
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.go = None;
        self.close_open_handles(cx);
        if attention::release_if_owned(Owner::Notice) {
            let main = self.main_window;
            let _ = main.update(cx, |_, w, _| {
                attention::stop(w);
                if !w.is_window_active() {
                    #[cfg(windows)]
                    attention::win32::flash(w);
                    #[cfg(not(windows))]
                    w.request_attention();
                }
            });
        }
    }

    /// Hide current frame windows natively and remove them from GPUI.
    ///
    /// Windows still opening are never shown and close in `opened` via generation/`go` checks.
    fn close_open_handles(&mut self, cx: &mut GpuiApp) {
        self.opening = 0;
        let old_handles: Vec<AnyWindowHandle> = self.handles.drain().map(|(_, h)| h).collect();
        self.frames.clear();
        for handle in old_handles {
            let _ = handle.update(cx, |_, w, _| {
                notice_platform::hide_window(w);
                w.remove_window();
            });
        }
    }
}

#[derive(Clone, Copy)]
enum TimerKind {
    Countdown,
    Settle,
}
