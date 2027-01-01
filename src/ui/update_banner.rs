//! Version-check banner for newer GitHub releases.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, Hsla, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::update::{CURRENT_VERSION, UpdateDownloadState, progress_percent};
use crate::app::{Message, OverlayEvent};
use crate::ui::app_view::AppView;
use crate::ui::widgets::on_message;
use crabot::i18n::Lang;

/// Renders the "new version available" banner at the top of the window.
pub(crate) fn update_banner(
    latest: &str,
    download_state: &UpdateDownloadState,
    danger: Hsla,
    lang: Lang,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let message = lang
        .tr("🆕  Crabot v{latest} is available! (current: v{CURRENT_VERSION})")
        .replace("{latest}", latest)
        .replace("{CURRENT_VERSION}", CURRENT_VERSION);
    let notes_btn = Button::new("update-release-notes")
        .ghost()
        .small()
        .label(lang.tr("View Release Notes"))
        .on_click(on_message(
            root,
            Message::Overlay(OverlayEvent::OpenReleaseNotes),
        ));

    let action: AnyElement = match download_state {
        UpdateDownloadState::Idle => Button::new("update-install")
            .primary()
            .small()
            .label(lang.tr("Install New Version"))
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::InstallUpdate),
            ))
            .into_any_element(),
        UpdateDownloadState::Failed(failure) => Button::new("update-retry")
            .small()
            .label(lang.tr("Update Failed"))
            .accessibility_label(
                lang.tr("Update failed: {reason}")
                    .replace("{reason}", lang.tr(failure.label())),
            )
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::InstallUpdate),
            ))
            .into_any_element(),
        UpdateDownloadState::InProgress { downloaded, total } => {
            let prefix = lang.tr("⏳ Downloading…");
            let percent = progress_percent(*downloaded, *total);
            let label = match percent {
                Some(pct) => format!("{prefix} {pct}%"),
                None => format!("{prefix} {:.1} MB", *downloaded as f64 / 1_048_576.0),
            };
            let bar = match percent {
                Some(pct) => Progress::new("update-progress")
                    .w(px(100.0))
                    .value(pct as f32),
                None => Progress::new("update-progress").w(px(100.0)).loading(true),
            };
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("update-downloading")
                        .small()
                        .label(label)
                        .disabled(true),
                )
                .child(bar)
                .into_any_element()
        }
        UpdateDownloadState::ReadyToRestart(_) => Button::new("update-restart")
            .primary()
            .small()
            .label(lang.tr("Restart to Update"))
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::RestartFromUpdate),
            ))
            .into_any_element(),
    };

    let dismiss = Button::new("update-dismiss")
        .ghost()
        .xsmall()
        .icon(IconName::Close)
        .accessibility_label(lang.tr("Dismiss"))
        .tooltip(lang.tr("Dismiss"))
        .on_click(on_message(
            root,
            Message::Overlay(OverlayEvent::DismissUpdateBanner),
        ));

    let mut message_col = v_flex().flex_1().min_w_0().child(Label::new(message));
    if let UpdateDownloadState::Failed(failure) = download_state {
        message_col = message_col.child(
            div()
                .min_w_0()
                .text_color(danger)
                .child(lang.tr(failure.label())),
        );
    }

    div()
        .w_full()
        .p_2()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(message_col)
                .child(notes_btn)
                .child(action)
                .child(dismiss),
        )
        .into_any_element()
}
