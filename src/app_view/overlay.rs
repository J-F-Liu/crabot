//! Single-active-overlay coordinator bridging domain flags and GPUI `Dialog`s.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogFooter, DialogId};
use gpui_kit::{
    App as GpuiApp, Entity, ParentElement as _, Styled as _, WeakEntity, Window, div, px,
};

use crate::app::{App, Message};
use crate::app_view::AppView;
use crate::views::modal::{self, ModalKind, ModalSpec};
use crate::views::settings::{SettingsDialogContent, SettingsEvent, settings_event_message};
use crate::widgets::{dispatch_deferred, on_message};

#[derive(Clone, PartialEq, Eq)]
enum OverlayKey {
    Settings,
    Modal(ModalKind, String, String),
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
            } else {
                app.overlay
                    .stop_subtask
                    .as_ref()
                    .map(|confirm| modal::stop_subtask_spec(confirm, lang))
            };
            spec.map(|spec| {
                let key = OverlayKey::Modal(spec.kind, spec.title.clone(), spec.body.clone());
                (key, Some(spec))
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
                    dialog
                        .title(lang.tr("Settings"))
                        .w(px(1060.0))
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
    window.open_dialog(cx, move |dialog, _window, _cx| {
        let cancel_btn = Button::new("modal-cancel-btn")
            .label(cancel_label.clone())
            .on_click(on_message(&root, Message::Overlay(cancel_event.clone())));

        let ok_base = Button::new("modal-ok-btn")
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
            .title(title.clone())
            .w(px(500.0))
            .centered()
            .child(
                div().w_full().child(
                    gpui_kit::base::SelectableText::new(("modal-body", 0usize), body.clone())
                        .in_paint_order(),
                ),
            )
            .footer(DialogFooter::new().child(cancel_btn).child(ok_btn))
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
