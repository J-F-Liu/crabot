//! Root GPUI view (`AppView`) hosting domain `App` and all UI bindings/windows.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use futures::StreamExt as _;
use gpui_kit::base::{ElementExt as _, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App as GpuiApp, AppContext as _, AsyncWindowContext, Context, Entity,
    FocusHandle, Focusable as _, InteractiveElement as _, IntoElement as _, KeyBinding,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, WindowBounds, WindowId, div, px, relative,
};

use crate::app::attention::{self, Attention};
use crate::app::layout::SCROLL_STEP;
use crate::app::search::SearchEvent;
use crate::app::session_list::picker_session_row;
use crate::app::settings::types::SettingsEvent;
use crate::app::task::{self, AppTask, TaskEnv, UiCommand};
use crate::app::{
    App, ConversationEvent, LayoutEvent, Message, ModelSettingsEvent, PickerNav, PromptEvent,
    PromptMenu,
};
use crate::ui::notice::NoticeController;
use crate::ui::panes::center_pane::session_tabs;
use crate::ui::panes::{center_pane, left_pane, right_pane};
use crate::ui::settings::SettingsDialogContent;
use crate::ui::theme;
use crate::ui::update_banner as update;
use crate::ui::widgets::{SelectOption, dispatch_deferred};
use crabot::event::AgentEvent;
use crabot::settings::ThemePreset;

mod bindings;
pub(crate) mod fields;
mod list;
mod overlay;
mod selects;

pub(crate) use bindings::{BindingSubscriptions, Bindings};
pub(crate) use fields::{
    FieldKey, FieldKind, GroupSelectKey, ModelParamKind, SelectKey, SliderKey,
};

gpui_kit::actions!(
    crabot,
    [
        ToggleSearch,
        ToggleAllDialogsExpand,
        ZoomIn,
        ZoomOut,
        Digit0,
        Digit1,
        Digit2,
        Digit3,
        Digit4,
        Digit5,
        Digit6,
        Digit7,
        Digit8,
        Digit9,
        NewSession,
        CloseTab,
        SessionUp,
        SessionDown,
        SessionHome,
        SessionEnd,
        SessionPageUp,
        SessionPageDown,
        WorkspaceConfirm,
        EscapeWorkspace,
    ]
);

pub(crate) struct AppView {
    pub(crate) app: App,
    applied_theme: Option<ThemePreset>,
    titlebar: theme::NativeTitlebarState,
    applied_font_scale: f32,
    pub(crate) bindings: Bindings,
    pub(crate) subs: BindingSubscriptions,
    pub(crate) lists: HashMap<usize, list::TabListUi>,
    pub(crate) settings_view: Entity<SettingsDialogContent>,
    notice_controller: Entity<NoticeController>,
    weak_self: WeakEntity<AppView>,
    window_handle: AnyWindowHandle,
    pub(crate) focus_handle: FocusHandle,
    /// Focus handle on the session picker trigger/popover subtree.
    pub(crate) session_picker_focus: FocusHandle,
    /// Scroll position of the session picker popover list.
    pub(crate) session_list_scroll: ScrollHandle,
    /// Focus, scroll, and trigger width state for the workspace picker.
    pub(crate) workspace_picker: left_pane::WorkspacePickerState,
    resizable_state: Entity<ResizableState>,
    overlays: overlay::OverlayCoordinator,
    pending: VecDeque<Message>,
    dispatching: bool,
    shutdown_done: bool,
    pub(crate) composer_epoch: u64,
    pub(crate) input_placeholders: HashMap<FieldKey, String>,
    /// Last domain value reconciled into each non-composer input/textarea.
    /// Used to push external domain changes only, avoiding cursor/undo resets on
    /// normalization differences (e.g. newlines stripped by single-line inputs).
    pub(crate) reconciled_field_values: HashMap<FieldKey, String>,
    pub(crate) select_items_cache: HashMap<SelectKey, Vec<SelectOption>>,
    pub(crate) group_items_cache: HashMap<
        GroupSelectKey,
        Vec<gpui_kit::component::searchable_list::SearchableGroup<SelectOption>>,
    >,
    until_focused_attention: bool,
    attention_task: Option<gpui_kit::Task<()>>,
    hover_timer_running: bool,
    background_tasks: Vec<gpui_kit::Task<()>>,
    message_tx: tokio::sync::mpsc::UnboundedSender<Message>,
    _window_subs: Vec<Subscription>,
    _global_subs: Vec<Subscription>,
}

impl AppView {
    pub(crate) fn new(
        saved: crabot::settings::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (app, boot_task) = App::boot(saved);
        Self::build(app, boot_task, window, cx)
    }

    fn build(app: App, boot_task: AppTask, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let weak_self = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let main_window_id = window.window_handle().window_id();

        let composer_epoch = app.composer_undoable_epoch;
        let applied_font_scale = app.settings.font_scale;
        let (message_tx, mut message_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();

        // Refresh the date field immediately when the OS resumes from sleep.
        let wake_tx = message_tx.clone();
        let wake_sub = cx.on_system_wake(move |_cx: &mut GpuiApp| {
            let _ = wake_tx.send(Message::DateTick);
        });

        let settings_view = cx.new(|_| SettingsDialogContent::new(weak_self.clone()));
        let lang = app.settings.language;
        let notice_controller = cx.new(|cx| NoticeController::new(window_handle, lang, cx));
        let resizable_state = cx.new(|_| ResizableState::default());
        let focus_handle = cx.focus_handle();
        let session_picker_focus = cx.focus_handle();

        let mut app_view = Self {
            app,
            applied_theme: None,
            titlebar: theme::NativeTitlebarState::default(),
            applied_font_scale,
            bindings: Bindings::default(),
            subs: BindingSubscriptions::default(),
            lists: HashMap::new(),
            settings_view,
            notice_controller,
            weak_self: weak_self.clone(),
            window_handle,
            focus_handle,
            session_picker_focus,
            session_list_scroll: ScrollHandle::default(),
            workspace_picker: left_pane::WorkspacePickerState::new(cx.focus_handle()),
            resizable_state,
            overlays: overlay::OverlayCoordinator::default(),
            pending: VecDeque::new(),
            dispatching: false,
            shutdown_done: false,
            composer_epoch,
            input_placeholders: HashMap::new(),
            reconciled_field_values: HashMap::new(),
            select_items_cache: HashMap::new(),
            group_items_cache: HashMap::new(),
            until_focused_attention: false,
            attention_task: None,
            hover_timer_running: false,
            background_tasks: Vec::new(),
            message_tx,
            _window_subs: Vec::new(),
            _global_subs: Vec::new(),
        };

        // Window bounds (move + resize) and activation observers.
        let bounds_sub = cx.observe_window_bounds(window, |this, window, _cx| {
            let WindowBounds::Windowed(bounds) = window.window_bounds() else {
                return;
            };
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w > 0.0 && h > 0.0 {
                this.app.settings.window_size = (w, h);
                this.app.settings.window_pos =
                    (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            }
        });
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            let focused = window.is_window_active();
            if focused {
                attention::stop(window);
                this.clear_attention();
            }
            this.dispatch_batch(
                vec![Message::Layout(LayoutEvent::WindowFocusChanged(focused))],
                window,
                cx,
            );
        });
        // GPUI resets DWM dark mode to the OS value on ImmersiveColorSet; reapply after it.
        let appearance_sub = cx.observe_window_appearance(window, |this, window, _cx| {
            this.titlebar.sync(this.app.layout.live_theme, window);
        });
        // A focused widget removed from the tree leaves GPUI on its implicit root node,
        // outside this view's key context. Refocus our handle; dialogs restore modal focus.
        let focus_lost_sub = cx.on_focus_lost(window, |this, window, cx| {
            if !window.has_active_dialog(cx) {
                this.focus_handle.focus(window, cx);
                // Window::focus suppresses refresh during draw and GPUI does not
                // schedule a frame for focus-lost focus moves; defer a refresh.
                window.defer(cx, |window, _| window.refresh());
            }
        });
        // Close the picker when focus leaves its subtree so no other component takes Up/Down.
        let session_picker_focus_out = cx.on_focus_out(
            &app_view.session_picker_focus,
            window,
            |this, _, window, cx| {
                if this.app.conversation.session_menu_open {
                    dispatch_deferred(
                        &this.weak_self,
                        window,
                        cx,
                        vec![Message::Conversation(
                            ConversationEvent::SessionMenuOpenChanged(false),
                        )],
                    );
                }
            },
        );
        let workspace_picker_focus_out = cx.on_focus_out(
            &app_view.workspace_picker.focus,
            window,
            |this, _, window, cx| {
                if this.app.prompt.workspace_menu_expanded {
                    dispatch_menu_open_change(
                        &this.weak_self,
                        window,
                        cx,
                        PromptMenu::Workspace,
                        false,
                    );
                }
            },
        );
        app_view._window_subs = vec![
            bounds_sub,
            activation_sub,
            appearance_sub,
            focus_lost_sub,
            session_picker_focus_out,
            workspace_picker_focus_out,
        ];

        app_view._global_subs = register_global_hooks(cx, main_window_id, &weak_self);
        app_view._global_subs.push(wake_sub);
        // Composer and initial binding/list reconciliation.
        app_view.init_composer_state(window, cx);
        app_view.reconcile_ui(window, cx, true, list::ListDirty::All, true);

        // Root message pump draining up to 256 messages per batch.
        let pump_task = cx.spawn_in(window, async move |weak, cx: &mut AsyncWindowContext| {
            loop {
                let Some(first) = message_rx.recv().await else {
                    break;
                };
                let mut batch = vec![first];
                for _ in 0..255 {
                    match message_rx.try_recv() {
                        Ok(msg) => batch.push(msg),
                        Err(_) => break,
                    }
                }
                if weak
                    .update_in(&mut *cx, |view, window, vcx| {
                        view.dispatch_batch(batch, window, vcx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        app_view.background_tasks.push(pump_task);

        // Background process tick, ACP command tick, and midnight date rollover.
        let weak_proc = weak_self.clone();
        let proc_task = cx.spawn_in(window, async move |_, cx: &mut AsyncWindowContext| {
            let mut stream = crabot::tools::process::events();
            while stream.next().await.is_some() {
                if weak_proc
                    .update_in(&mut *cx, |view, window, vcx| {
                        view.dispatch_batch(vec![Message::ProcessTick], window, vcx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let weak_acp = weak_self.clone();
        let acp_task = cx.spawn_in(window, async move |_, cx: &mut AsyncWindowContext| {
            let mut stream = crate::acp::events();
            while stream.next().await.is_some() {
                if weak_acp
                    .update_in(&mut *cx, |view, window, vcx| {
                        view.dispatch_batch(
                            vec![Message::Acp(crate::acp::AcpMessage::CommandTick)],
                            window,
                            vcx,
                        );
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let weak_midnight = weak_self.clone();
        let midnight_task = cx.spawn_in(window, async move |_, cx: &mut AsyncWindowContext| {
            let mut date = chrono::Local::now().date_naive();
            loop {
                let sleep = crate::app::subscription::until_next_midnight()
                    .min(crate::app::subscription::MAX_SLEEP_SPAN);
                cx.background_executor().timer(sleep).await;
                let now = chrono::Local::now().date_naive();
                if now != date {
                    date = now;
                    if weak_midnight
                        .update_in(&mut *cx, |view, window, vcx| {
                            view.dispatch_batch(vec![Message::DateTick], window, vcx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        });
        app_view
            .background_tasks
            .extend([proc_task, acp_task, midnight_task]);

        // Focus root and start boot tasks after initial reconciliation.
        window.focus(&app_view.focus_handle, cx);
        let env = app_view.task_env();
        task::spawn_task(boot_task, env, cx);

        app_view
    }

    fn task_env(&self) -> TaskEnv {
        TaskEnv {
            root: self.weak_self.clone(),
            window_handle: self.window_handle,
            tokio: task::tokio_handle(),
            messages: self.message_tx.clone(),
        }
    }

    /// Stop the periodic attention refresh owned by `AppView`.
    fn clear_attention(&mut self) {
        self.until_focused_attention = false;
        self.attention_task = None;
    }

    fn reconcile_ui(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        bindings_dirty: bool,
        list_dirty: list::ListDirty,
        settings_dirty: bool,
    ) {
        let theme_changed = self.applied_theme != Some(self.app.layout.live_theme);
        if theme_changed {
            let preset = self.app.layout.live_theme;
            theme::apply_preset(preset, cx);
            self.titlebar.sync(preset, window);
            self.applied_theme = Some(preset);
            self.remeasure_all_lists(cx);
        }
        let font_scale = self.app.settings.font_scale;
        let font_scale_changed = (self.applied_font_scale - font_scale).abs() > 1e-4;
        if font_scale_changed {
            self.applied_font_scale = font_scale;
        }
        if bindings_dirty || font_scale_changed {
            self.reconcile_bindings(window, cx);
        }
        self.reconcile_lists(list_dirty, cx);
        if font_scale_changed {
            self.remeasure_all_lists(cx);
        }
        self.reconcile_content_reveal(cx);
        let lang = self.app.settings.language;
        self.notice_controller.update(cx, |nc, _| nc.set_lang(lang));
        if self.app.settings_dialog.open && (settings_dirty || font_scale_changed || theme_changed)
        {
            self.settings_view.update(cx, |_, vcx| vcx.notify());
        }
    }

    /// Keep the keyboard-selected session row visible inside the open picker.
    fn reveal_selected_session_in_picker(&self) {
        if !self.app.conversation.session_menu_open {
            return;
        }
        let current_id = &self.app.conversation.viewing().session.id;
        if let Some(row) = picker_session_row(
            &self.app.conversation.session_list,
            self.app.conversation.session_list_loading,
            current_id,
        ) {
            self.session_list_scroll.scroll_to_item(row);
        }
    }

    /// Keep the workspace picker's keyboard cursor visible.
    fn reveal_workspace_cursor_in_picker(&self) {
        if !self.app.prompt.workspace_menu_expanded {
            return;
        }
        let count = self.app.prompt.workspace_rows().new_row();
        let cursor = self.app.prompt.workspace_menu_cursor;
        self.workspace_picker
            .scroll
            .scroll_to_item(cursor.min(count.saturating_sub(1)));
    }

    /// Number of session picker rows visible in its viewport.
    fn picker_page_rows(&self) -> usize {
        let scroll = &self.session_list_scroll;
        scroll
            .bottom_item()
            .saturating_sub(scroll.top_item())
            .max(1)
    }

    /// Route a navigation key to the open picker or the conversation scroll.
    fn handle_session_key(
        &mut self,
        picker_nav: PickerNav,
        scroll: LayoutEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog_blocks(window, cx) {
            return;
        }
        if window.focused_input(cx).is_some() {
            cx.propagate();
            return;
        }
        if self.app.prompt.workspace_menu_expanded {
            self.dispatch_batch(
                vec![Message::Prompt(PromptEvent::NavigateWorkspace(picker_nav))],
                window,
                cx,
            );
            self.reveal_workspace_cursor_in_picker();
            return;
        }
        if !self.app.conversation.session_menu_open {
            self.dispatch_batch(vec![Message::Layout(scroll)], window, cx);
            return;
        }
        self.dispatch_batch(
            vec![Message::Conversation(ConversationEvent::NavigateSession(
                picker_nav,
            ))],
            window,
            cx,
        );
        self.reveal_selected_session_in_picker();
    }

    /// Pause tail-follow before a dialog expansion adds rows, keeping the viewport anchored.
    fn pause_follow_before_expand(&mut self, msg: &Message) {
        let Message::Conversation(ConversationEvent::ToggleDialogExpand(index)) = msg else {
            return;
        };
        let tab = self.app.conversation.viewing();
        if !tab.expanded_dialogs.contains(index)
            && let Some(ui) = self.lists.get(&tab.number)
        {
            ui.list_state.pause_following_tail();
        }
    }

    /// Non-reentrant FIFO batch dispatcher.
    pub(crate) fn dispatch_batch(
        &mut self,
        batch: Vec<Message>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending.extend(batch);
        if self.dispatching {
            return;
        }
        self.dispatching = true;

        loop {
            let mut tasks = Vec::new();
            let mut bindings_dirty = false;
            let mut list_dirty = list::ListDirty::None;
            let mut settings_dirty = false;
            while let Some(msg) = self.pending.pop_front() {
                self.pause_follow_before_expand(&msg);
                let (needs_bindings, dirty) = message_ui_dirty(&msg);
                bindings_dirty |= needs_bindings;
                list_dirty.merge(dirty);
                settings_dirty |= matches!(msg, Message::ModelSettings(_));
                tasks.push(self.app.update(msg));
            }

            self.reconcile_ui(window, cx, bindings_dirty, list_dirty, settings_dirty);
            self.overlays
                .sync(&self.app, &self.weak_self, &self.settings_view, window, cx);
            self.ensure_drop_hover_timer(window, cx);

            let env = self.task_env();
            for t in tasks {
                task::spawn_task(t, env.clone(), cx);
            }

            cx.notify();
            if self.pending.is_empty() {
                break;
            }
        }
        self.dispatching = false;

        if self.app.quit_requested && !self.shutdown_done {
            self.finish_shutdown(cx);
            cx.quit();
        }
    }

    /// Start the drop-highlight expiry timer while a file drag is over the window.
    fn ensure_drop_hover_timer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.app.prompt.drop_hover || self.hover_timer_running {
            return;
        }
        self.hover_timer_running = true;
        let weak = self.weak_self.clone();
        cx.spawn_in(window, async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let keep = weak
                    .update_in(&mut *cx, |view, window, vcx| {
                        if !view.app.prompt.drop_hover {
                            view.hover_timer_running = false;
                            return false;
                        }
                        if view.app.prompt.drop_hover_expired() {
                            view.hover_timer_running = false;
                            view.dispatch_batch(
                                vec![Message::Prompt(PromptEvent::DropHoverChanged(false))],
                                window,
                                vcx,
                            );
                            return false;
                        }
                        true
                    })
                    .unwrap_or_default();
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    /// Execute an immediate `UiCommand` on the main window.
    pub(crate) fn exec_ui(&mut self, cmd: UiCommand, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            UiCommand::ScrollConversation { tab_number, target } => {
                self.scroll_tab_list(tab_number, &target, cx);
            }
            UiCommand::FocusInput { focus, tab_number } => {
                if let Some(tab_number) = tab_number
                    && self.app.conversation.viewing_tab_number() != tab_number
                {
                    // Never steal focus for a tab the user has already switched away from.
                    return;
                }
                let key = fields::input_focus_field(focus);
                if key.kind() == FieldKind::Textarea {
                    if let Some(entity) = self.bindings.textarea(&key) {
                        let handle = entity.read(cx).focus_handle(cx);
                        handle.focus(window, cx);
                    }
                } else if let Some(entity) = self.bindings.input(&key) {
                    let handle = entity.read(cx).focus_handle(cx);
                    handle.focus(window, cx);
                }
            }
            UiCommand::CopyText(text) => {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
            }
            UiCommand::RemeasureAll => {
                self.remeasure_all_lists(cx);
            }
            UiCommand::Attention(command) => {
                self.exec_attention(command, window, cx);
            }
        }
        window.refresh();
    }

    fn exec_attention(
        &mut self,
        command: attention::AttentionCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use attention::AttentionCommand::*;
        match command {
            Raise(attention, generation) => {
                if !attention::is_current(generation) || window.is_window_active() {
                    return;
                }
                self.clear_attention();
                match attention {
                    Attention::Flash => attention::request_once(window),
                    Attention::UntilFocused => {
                        self.until_focused_attention = true;
                        attention::request_until_focused(window);
                        let task =
                            cx.spawn_in(window, async move |weak, cx: &mut AsyncWindowContext| {
                                loop {
                                    cx.background_executor()
                                        .timer(Duration::from_millis(1500))
                                        .await;
                                    let keep = weak
                                        .update_in(&mut *cx, |this, window, _vcx| {
                                            if this.until_focused_attention
                                                && !window.is_window_active()
                                            {
                                                attention::request_until_focused(window);
                                                true
                                            } else {
                                                this.until_focused_attention = false;
                                                false
                                            }
                                        })
                                        .unwrap_or(false);
                                    if !keep {
                                        break;
                                    }
                                }
                            });
                        self.attention_task = Some(task);
                    }
                }
            }
            Stop(generation) => {
                if !attention::is_current(generation) {
                    return;
                }
                self.clear_attention();
                attention::stop(window);
            }
        }
    }

    /// Idempotent domain/UI shutdown before quit.
    pub(crate) fn finish_shutdown(&mut self, cx: &mut Context<Self>) {
        if self.shutdown_done {
            return;
        }
        self.shutdown_done = true;
        self.until_focused_attention = false;
        if let Some(composer) = self.bindings.textarea(&FieldKey::Composer) {
            let draft = composer.read(cx).value().to_string();
            self.app.prompt.user_prompt = draft;
        }
        self.app.shutdown_cleanup();
        self.notice_controller.update(cx, |nc, ncx| {
            nc.close_all_for_shutdown(ncx);
        });
    }

    fn apply_resized_panes(&mut self, sizes: &[f32]) {
        let Some(&left) = sizes.first() else {
            return;
        };
        // Left keeps its width when the right pane is hidden (`.fixed()` + `.flex_none()`),
        // so `sizes[0]` is its preferred width in both layouts.
        if left >= crate::app::MIN_PANE_WIDTH - 1.0 {
            self.app.settings.left_pane_width = left;
        }
        // While the right pane is hidden its slot size is 0 and its siblings stretch over
        // its space; don't persist stretched sizes as the right pane's preference.
        if self.app.settings.right_pane_width <= 0.0 {
            return;
        }
        if let Some(&right) = sizes.get(2)
            && right >= crate::app::MIN_PANE_WIDTH - 1.0
        {
            self.app.settings.right_pane_width = right;
            self.app.layout.right_pane_restore_width = right.max(crate::app::MIN_PANE_WIDTH);
        }
    }

    fn apply_search(&mut self, event: SearchEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch_batch(
            vec![Message::Conversation(ConversationEvent::SearchEvent(event))],
            window,
            cx,
        );
    }

    fn bindable_actions(
        &self,
        el: gpui_kit::Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        let el = el
            .on_action(cx.listener(|this, _: &ToggleSearch, window, cx| {
                if dialog_blocks(window, cx) {
                    return;
                }
                this.apply_search(SearchEvent::ToggleSearch, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAllDialogsExpand, window, cx| {
                if dialog_blocks(window, cx) {
                    return;
                }
                this.dispatch_batch(
                    vec![Message::Conversation(
                        ConversationEvent::ToggleAllDialogsExpand,
                    )],
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| {
                this.dispatch_batch(
                    vec![Message::Layout(LayoutEvent::Zoom(
                        crabot::settings::FONT_SCALE_STEP,
                    ))],
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, window, cx| {
                this.dispatch_batch(
                    vec![Message::Layout(LayoutEvent::Zoom(
                        -crabot::settings::FONT_SCALE_STEP,
                    ))],
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &NewSession, window, cx| {
                if dialog_blocks(window, cx) {
                    return;
                }
                this.dispatch_batch(
                    vec![Message::Conversation(ConversationEvent::NewSession)],
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if dialog_blocks(window, cx) {
                    return;
                }
                this.dispatch_batch(
                    vec![Message::Conversation(ConversationEvent::CloseCurrentTab)],
                    window,
                    cx,
                );
            }));

        macro_rules! digit_handler {
            ($el:ident, $action:ty, $digit:expr) => {
                $el.on_action(cx.listener(|this, _: &$action, window, cx| {
                    if dialog_blocks(window, cx) {
                        return;
                    }
                    this.dispatch_batch(
                        vec![Message::Conversation(ConversationEvent::SwitchTabByDigit(
                            $digit,
                        ))],
                        window,
                        cx,
                    );
                }))
            };
        }

        let el = digit_handler!(el, Digit0, 0);
        let el = digit_handler!(el, Digit1, 1);
        let el = digit_handler!(el, Digit2, 2);
        let el = digit_handler!(el, Digit3, 3);
        let el = digit_handler!(el, Digit4, 4);
        let el = digit_handler!(el, Digit5, 5);
        let el = digit_handler!(el, Digit6, 6);
        let el = digit_handler!(el, Digit7, 7);
        let el = digit_handler!(el, Digit8, 8);
        let el = digit_handler!(el, Digit9, 9);

        macro_rules! session_key_handler {
            ($el:ident, $action:ty, $scroll:expr, $picker_nav:expr) => {
                $el.on_action(cx.listener(|this, _: &$action, window, cx| {
                    let nav = ($picker_nav)(&*this);
                    this.handle_session_key(nav, $scroll, window, cx);
                }))
            };
        }
        let el = session_key_handler!(
            el,
            SessionUp,
            LayoutEvent::ScrollBy(-SCROLL_STEP),
            |_: &AppView| PickerNav::Up
        );
        let el = session_key_handler!(
            el,
            SessionDown,
            LayoutEvent::ScrollBy(SCROLL_STEP),
            |_: &AppView| PickerNav::Down
        );
        let el = session_key_handler!(el, SessionHome, LayoutEvent::ScrollToHome, |_: &AppView| {
            PickerNav::First
        });
        let el = session_key_handler!(el, SessionEnd, LayoutEvent::ScrollToEnd, |_: &AppView| {
            PickerNav::Last
        });
        let el = session_key_handler!(
            el,
            SessionPageUp,
            LayoutEvent::ScrollPageUp,
            |this: &AppView| PickerNav::PageUp(this.picker_page_rows())
        );
        let el = session_key_handler!(
            el,
            SessionPageDown,
            LayoutEvent::ScrollPageDown,
            |this: &AppView| PickerNav::PageDown(this.picker_page_rows())
        );

        el.on_action(cx.listener(|this, _: &EscapeWorkspace, window, cx| {
            if dialog_blocks(window, cx) {
                return;
            }
            this.dispatch_batch(
                vec![Message::Layout(LayoutEvent::EscapePressed)],
                window,
                cx,
            );
        }))
    }
}

impl Render for AppView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let root = self.weak_self.clone();
        let lang = self.app.settings.language;
        let is_resizing = self.resizable_state.read(cx).is_resizing();
        let right_visible = self.app.settings.right_pane_width > 0.0;
        let left_width = self
            .app
            .settings
            .left_pane_width
            .max(crate::app::MIN_PANE_WIDTH);
        let right_width = if right_visible {
            self.app.settings.right_pane_width
        } else {
            self.app.layout.right_pane_restore_width
        }
        .max(crate::app::MIN_PANE_WIDTH);

        let weak_resize = self.weak_self.clone();
        let panes = h_resizable("main-panes")
            .with_state(&self.resizable_state)
            .on_resize(move |state, window, cx| {
                let sizes: Vec<f32> = state
                    .read(cx)
                    .sizes()
                    .iter()
                    .map(|p| f32::from(*p))
                    .collect();
                let weak = weak_resize.clone();
                window.defer(cx, move |_, app_cx| {
                    if let Some(view) = weak.upgrade() {
                        view.update(app_cx, |this, vcx| {
                            this.apply_resized_panes(&sizes);
                            vcx.notify();
                        });
                    }
                });
            })
            .child({
                let panel = resizable_panel()
                    // Keep the pane's width when the window resizes so the center stretches,
                    // and hold `left_pane_width` rather than stretching over a hidden right pane.
                    .fixed()
                    .flex_none()
                    .size_range(px(crate::app::MIN_PANE_WIDTH)..px(900.0))
                    .child({
                        let left_content = div().size_full().child(left_pane::left_pane_view(
                            &self.app,
                            &self.bindings,
                            left_pane::LeftPanePickers {
                                session_scroll: &self.session_list_scroll,
                                session_focus: &self.session_picker_focus,
                                workspace: &self.workspace_picker,
                            },
                            &self.weak_self,
                            window,
                            cx,
                        ));
                        div()
                            .size_full()
                            .bg(cx.theme().sidebar)
                            .child(left_content.contain_text_selection("left-selection"))
                    });
                if !is_resizing {
                    panel.size(px(left_width))
                } else {
                    panel
                }
            })
            .child(resizable_panel().child({
                v_flex()
                    .size_full()
                    .bg(cx.theme().background)
                    .min_w_0()
                    .min_h_0()
                    .child(session_tabs::session_tabs_bar(
                        &self.app.conversation,
                        right_visible,
                        lang,
                        &self.weak_self,
                        cx,
                    ))
                    .child(center_pane::session_header_block(
                        &self.app,
                        &self.weak_self,
                        &self.bindings,
                        cx,
                    ))
                    .child(div().flex_1().min_h_0().min_w_0().child({
                        let list_area = div().size_full().child(
                            self.render_conversation_list()
                                .unwrap_or_else(|| div().into_any_element()),
                        );
                        list_area.contain_text_selection("center-selection")
                    }))
                    .when_some(
                        center_pane::pending_ask_bar(
                            &self.app,
                            &self.weak_self,
                            &self.bindings,
                            cx,
                        ),
                        |col, bar| col.child(bar),
                    )
                    .child(center_pane::center_status_bar(
                        &self.app,
                        &self.weak_self,
                        cx,
                    ))
                    .into_any_element()
            }))
            .child({
                let panel = resizable_panel()
                    // Keep the pane's width when the window resizes so the center stretches.
                    .fixed()
                    .size_range(px(crate::app::MIN_PANE_WIDTH)..px(900.0))
                    .visible(right_visible)
                    .child(if right_visible {
                        let right_content = div().size_full().bg(cx.theme().sidebar).child(
                            right_pane::right_pane_view(&self.app, &self.weak_self, window, cx),
                        );
                        right_content
                            .contain_text_selection("right-selection")
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    });
                if !is_resizing {
                    panel.size(px(right_width))
                } else {
                    panel
                }
            });

        let root_el = div()
            .id("app-root")
            .role(gpui_kit::Role::Group)
            .track_focus(&self.focus_handle)
            .key_context("Workspace")
            .flex()
            .flex_col()
            .size_full()
            .line_height(relative(1.375))
            .child(match self.app.overlay.visible_update() {
                Some(latest) => update::update_banner(
                    latest,
                    &self.app.overlay.download_state,
                    cx.theme().danger,
                    lang,
                    &self.weak_self,
                ),
                None => div().into_any_element(),
            })
            .child(div().flex_1().min_h_0().min_w_0().child(panes))
            .on_drag_move::<gpui_kit::ExternalPaths>({
                let weak = root.clone();
                move |event, window, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if let Some(view) = weak.upgrade() {
                        let cur = view.read(cx).app.prompt.drop_hover;
                        if cur != inside {
                            view.update(cx, |this, vcx| {
                                this.dispatch_batch(
                                    vec![Message::Prompt(PromptEvent::DropHoverChanged(inside))],
                                    window,
                                    vcx,
                                );
                            });
                        } else if inside {
                            view.update(cx, |this, _| {
                                this.app.prompt.touch_drop_hover();
                            });
                        }
                    }
                }
            })
            .on_file_drop_exit({
                let weak = root.clone();
                move |_, window, cx| {
                    dispatch_deferred(
                        &weak,
                        window,
                        cx,
                        vec![Message::Prompt(PromptEvent::DropHoverChanged(false))],
                    );
                }
            })
            .on_drop::<gpui_kit::ExternalPaths>({
                let weak = root.clone();
                move |paths: &gpui_kit::ExternalPaths, window, cx| {
                    let all = paths.paths().to_vec();
                    dispatch_deferred(
                        &weak,
                        window,
                        cx,
                        vec![Message::Conversation(ConversationEvent::FilesDropped(all))],
                    );
                }
            });

        self.bindable_actions(root_el, cx)
    }
}

/// Returns `(bindings_dirty, list_dirty)` for a domain message.
fn message_ui_dirty(msg: &Message) -> (bool, list::ListDirty) {
    use crate::app::session_state::SessionEvent;
    use crate::app::{ConversationEvent, LayoutEvent, OverlayEvent, PromptEvent};

    match msg {
        // Zoom updates the font-scale slider; Escape toggles search or clears source views.
        Message::Layout(LayoutEvent::Zoom(_)) => (true, list::ListDirty::None),
        Message::Layout(LayoutEvent::EscapePressed) => (true, list::ListDirty::All),
        Message::Layout(_) => (false, list::ListDirty::None),
        Message::Prompt(PromptEvent::SendPrompt) => (true, list::ListDirty::All),
        Message::ModelSettings(ModelSettingsEvent::Settings(SettingsEvent::SetLanguage(_))) => {
            (true, list::ListDirty::All)
        }
        Message::Prompt(_) | Message::ModelSettings(_) | Message::DateTick => {
            (true, list::ListDirty::None)
        }
        Message::Conversation(ConversationEvent::SessionEvent(number, event)) => {
            let needs_bindings = matches!(
                event,
                SessionEvent::Agent(
                    AgentEvent::AskRequest(_)
                        | AgentEvent::ToolResult(_)
                        | AgentEvent::Done
                        | AgentEvent::Error { .. }
                        | AgentEvent::Cancelled
                )
            );
            // Only mark list rows dirty for events that change turns, dialogs, or
            // cached markdown flags; header/status-only events re-render via notify.
            let affects_rows = !matches!(
                event,
                SessionEvent::Agent(
                    AgentEvent::SnapshotsCaptured(_)
                        | AgentEvent::AskRequest(_)
                        | AgentEvent::AskCountdown(_)
                        | AgentEvent::RenewRequest(_)
                        | AgentEvent::TaskRequest(_)
                        | AgentEvent::Tools(_)
                        | AgentEvent::RetryCountdown { .. }
                ) | SessionEvent::RetryNow
                    | SessionEvent::Stop
            );
            let list_dirty = if affects_rows {
                list::ListDirty::Tab(*number)
            } else {
                list::ListDirty::None
            };
            (needs_bindings, list_dirty)
        }
        Message::Conversation(_) => (true, list::ListDirty::All),
        Message::Acp(crate::acp::AcpMessage::CommandTick) => (true, list::ListDirty::All),
        Message::Overlay(
            OverlayEvent::EmptyWorkspaceConfirm(_)
            | OverlayEvent::RevertAllConfirm(_)
            | OverlayEvent::DeleteDialogConfirm(_)
            | OverlayEvent::DeleteSessionConfirm(_)
            | OverlayEvent::SubtaskConfirm { .. },
        ) => (true, list::ListDirty::All),
        Message::Tools(_)
        | Message::Overlay(_)
        | Message::Acp(_)
        | Message::RestartApp
        | Message::RevertFile(_)
        | Message::RevertAll
        | Message::RevertDone(_, _)
        | Message::RevertAllDone(_, _)
        | Message::OpenDiff(_)
        | Message::DiffDone(_, _)
        | Message::DismissRevertError
        | Message::TogglePaneSection(_)
        | Message::ProcessTick => (false, list::ListDirty::None),
    }
}

/// Propagate global actions to an open dialog instead of handling them here.
fn dialog_blocks(window: &mut Window, cx: &mut Context<AppView>) -> bool {
    if window.has_active_dialog(cx) {
        cx.propagate();
        true
    } else {
        false
    }
}

fn register_global_hooks(
    cx: &mut Context<AppView>,
    main_window_id: WindowId,
    weak_self: &WeakEntity<AppView>,
) -> Vec<Subscription> {
    let quit_sub = cx.on_app_quit(|this, cx| {
        this.finish_shutdown(cx);
        async {}
    });
    let weak_closed = weak_self.clone();
    let closed_sub = cx.on_window_closed(move |app_cx: &mut GpuiApp, window_id: WindowId| {
        if window_id == main_window_id {
            if let Some(view) = weak_closed.upgrade() {
                view.update(app_cx, |this, vcx| this.finish_shutdown(vcx));
            }
            app_cx.quit();
        } else {
            // Notice windows are closed from inside NoticeController updates; defer the
            // route so the observer never re-leases an entity that is still being updated.
            let weak = weak_closed.clone();
            app_cx.defer(move |app_cx| {
                if let Some(view) = weak.upgrade() {
                    let notice = view.read(app_cx).notice_controller.clone();
                    notice.update(app_cx, |nc, ncx| nc.on_window_closed(window_id, ncx));
                }
            });
        }
    });
    vec![quit_sub, closed_sub]
}

/// Dispatch a menu open-state change only if the domain state still differs.
pub(crate) fn dispatch_menu_open_change(
    root: &WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
    menu: PromptMenu,
    open: bool,
) {
    let root = root.clone();
    window.defer(cx, move |window, cx| {
        let _ = root.update(cx, |view, vcx| {
            if view.app.prompt.is_menu_open(menu) != open {
                view.dispatch_batch(
                    vec![Message::Prompt(PromptEvent::MenuOpenChanged(menu, open))],
                    window,
                    vcx,
                );
            }
        });
    });
}

/// Bind root `Workspace` key bindings after `gpui_kit::init`.
pub(crate) fn bind_workspace_keys(cx: &mut GpuiApp) {
    let is_mac = cx.platform_info().is_mac();
    let ctx = Some("Workspace");

    macro_rules! kb {
        ($mac:literal, $other:literal, $act:expr) => {
            if is_mac {
                KeyBinding::new($mac, $act, ctx)
            } else {
                KeyBinding::new($other, $act, ctx)
            }
        };
    }

    let bindings = vec![
        kb!("cmd-f", "ctrl-f", ToggleSearch),
        kb!("cmd-e", "ctrl-e", ToggleAllDialogsExpand),
        kb!("cmd-=", "ctrl-=", ZoomIn),
        kb!("cmd--", "ctrl--", ZoomOut),
        kb!("cmd-0", "ctrl-0", Digit0),
        kb!("cmd-1", "ctrl-1", Digit1),
        kb!("cmd-2", "ctrl-2", Digit2),
        kb!("cmd-3", "ctrl-3", Digit3),
        kb!("cmd-4", "ctrl-4", Digit4),
        kb!("cmd-5", "ctrl-5", Digit5),
        kb!("cmd-6", "ctrl-6", Digit6),
        kb!("cmd-7", "ctrl-7", Digit7),
        kb!("cmd-8", "ctrl-8", Digit8),
        kb!("cmd-9", "ctrl-9", Digit9),
        kb!("cmd-n", "ctrl-n", NewSession),
        kb!("cmd-w", "ctrl-w", CloseTab),
        KeyBinding::new("up", SessionUp, ctx),
        KeyBinding::new("down", SessionDown, ctx),
        KeyBinding::new("home", SessionHome, ctx),
        KeyBinding::new("end", SessionEnd, ctx),
        KeyBinding::new("pageup", SessionPageUp, ctx),
        KeyBinding::new("pagedown", SessionPageDown, ctx),
        KeyBinding::new("enter", WorkspaceConfirm, Some("WorkspacePicker")),
        KeyBinding::new("escape", EscapeWorkspace, ctx),
    ];
    cx.bind_keys(bindings);
}
