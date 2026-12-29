//! Single-active-overlay coordinator bridging domain flags and GPUI `Dialog`s.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::label::Label;
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{
    App as GpuiApp, Entity, FontWeight, ParentElement as _, Styled as _, WeakEntity, Window, div,
    px, relative,
};

use crabot::i18n::Lang;

use crate::ui::theme::active_colors;

use crate::app::settings::types::{SettingsEvent, settings_event_message};
use crate::app::{App, Message};
use crate::ui::app_view::AppView;
use crate::ui::modal::{self, ModalKind, ModalSpec};
use crate::ui::settings::SettingsDialogContent;
use crate::ui::widgets::{dispatch_deferred, on_message};

#[derive(Clone, PartialEq, Eq)]
enum OverlayKey {
    Settings,
    Modal(ModalKind, Lang, String),
}

#[derive(Default)]
pub(crate) struct OverlayCoordinator {
    shown: Option<(OverlayKey, DialogId)>,
}

impl OverlayCoordinator {
    pub(crate) fn close_current(&mut self, window: &mut Window, cx: &mut GpuiApp) {
        if let Some((_, id)) = self.shown.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    pub(crate) fn sync(
        &mut self,
        app: &App,
        root: &WeakEntity<AppView>,
        settings_view: &Entity<SettingsDialogContent>,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) {
        let lang = app.settings.language;

        let desired = if app.settings_dialog.open {
            Some((OverlayKey::Settings, None))
        } else {
            let spec = if app.overlay.show_workspace_dialog {
                Some(modal::workspace_spec(
                    &app.overlay.default_workspace_path,
                    lang,
                ))
            } else if app.overlay.show_revert_all_confirm {
                Some(modal::revert_all_spec(lang))
            } else if let Some(confirm) = &app.overlay.delete_dialog {
                Some(modal::delete_dialog_spec(confirm, lang))
            } else if let Some(confirm) = &app.overlay.delete_session {
                Some(modal::delete_session_spec(confirm, lang))
            } else {
                app.overlay
                    .subtask_confirms
                    .front()
                    .map(|confirm| modal::subtask_confirm_spec(confirm, lang))
            };
            spec.map(|spec| {
                // Subtask confirmations are immutable per id; only language changes their text.
                let context = match spec.kind {
                    ModalKind::SubtaskConfirm(_) => String::new(),
                    _ => spec.body.clone(),
                };
                (OverlayKey::Modal(spec.kind, lang, context), Some(spec))
            })
        };

        let desired_key = desired.as_ref().map(|(key, _)| key.clone());
        let current_key = self.shown.as_ref().map(|(key, _)| key.clone());
        if current_key != desired_key {
            self.close_current(window, cx);
        }

        let Some((key, spec)) = desired else {
            return;
        };
        if self.shown.is_some() {
            return;
        }

        let id = match key {
            OverlayKey::Settings => {
                let settings_view = settings_view.clone();
                let root = root.clone();
                window.open_dialog(cx, move |dialog, _, cx| {
                    let lang = root
                        .upgrade()
                        .map(|r| r.read(cx).app.settings.language)
                        .unwrap_or_default();
                    let root_cancel = root.clone();
                    let colors = active_colors(cx);
                    let title = Label::new(lang.tr("Settings"))
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(18.0))
                        .text_color(colors.accent)
                        .line_height(relative(1.375));
                    let close = Button::new("settings-close-btn")
                        .secondary()
                        .small()
                        .icon(IconName::Close)
                        .w(px(32.0))
                        .h(px(24.0))
                        .border_1()
                        .border_color(colors.border)
                        .rounded(px(6.0))
                        .accessibility_label(lang.tr("Close"))
                        .on_click(on_message(
                            &root,
                            settings_event_message(SettingsEvent::Close),
                        ));
                    dialog
                        .close_button(false)
                        .title(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .pb(px(4.0))
                                .child(title)
                                .child(close),
                        )
                        .bg(colors.dialog)
                        .border_color(colors.dialog)
                        .w(px(900.0))
                        .px(px(20.0))
                        .pt(px(20.0))
                        .pb(px(20.0))
                        .centered()
                        .child(settings_view.clone())
                        .on_ok(|_, _, _| {
                            // Settings has no confirm action; Enter belongs to the focused field.
                            false
                        })
                        .on_cancel(move |_, window, app_cx| {
                            dispatch_deferred(
                                &root_cancel,
                                window,
                                app_cx,
                                vec![settings_event_message(SettingsEvent::Close)],
                            );
                            true
                        })
                })
            }
            OverlayKey::Modal(_, _, _) => {
                let Some(spec) = spec else {
                    return;
                };
                open_modal_dialog(spec, root.clone(), window, cx)
            }
        };
        self.shown = Some((key, id));
    }
}

fn open_modal_dialog(
    spec: ModalSpec,
    root: WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> DialogId {
    let ModalSpec {
        title,
        body,
        ok_label,
        cancel_label,
        ok_danger,
        ok_event,
        cancel_event,
        ..
    } = spec;
    window.open_dialog(cx, move |dialog, _window, cx| {
        let colors = active_colors(cx);
        let title_label = Label::new(title.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(18.0))
            .line_height(relative(1.375))
            .text_color(colors.accent);
        let rule = div().w_full().h(px(1.0)).bg(colors.accent);

        let cancel_btn = Button::new("modal-cancel-btn")
            .secondary()
            .text_size(px(16.0))
            .border_1()
            .border_color(colors.border)
            .label(cancel_label.clone())
            .on_click(on_message(&root, Message::Overlay(cancel_event.clone())));

        let ok_base = Button::new("modal-ok-btn")
            .text_size(px(16.0))
            .label(ok_label.clone())
            .on_click(on_message(&root, Message::Overlay(ok_event.clone())));
        let ok_btn = if ok_danger {
            ok_base.danger()
        } else {
            ok_base.primary()
        };

        let ok_confirm_root = root.clone();
        let ok_confirm_event = ok_event.clone();
        let cancel_root = root.clone();
        let cancel_clone = cancel_event.clone();

        dialog
            .close_button(false)
            .overlay_closable(false)
            .bg(colors.dialog)
            .border_color(colors.dialog)
            .w(px(400.0))
            .p(px(20.0))
            .centered()
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap(px(10.0))
                    .child(title_label)
                    .child(rule)
                    .child(
                        div()
                            .w_full()
                            .text_size(px(14.0))
                            .line_height(relative(1.375))
                            .child(
                                gpui_kit::base::SelectableText::new(
                                    ("modal-body", 0usize),
                                    body.clone(),
                                )
                                .in_paint_order(),
                            ),
                    ),
            )
            .footer(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap(px(20.0))
                    .child(ok_btn)
                    .child(cancel_btn),
            )
            .on_ok(move |_, window, app_cx| {
                dispatch_deferred(
                    &ok_confirm_root,
                    window,
                    app_cx,
                    vec![Message::Overlay(ok_confirm_event.clone())],
                );
                false
            })
            .on_cancel(move |_, window, app_cx| {
                dispatch_deferred(
                    &cancel_root,
                    window,
                    app_cx,
                    vec![Message::Overlay(cancel_clone.clone())],
                );
                true
            })
    })
}
