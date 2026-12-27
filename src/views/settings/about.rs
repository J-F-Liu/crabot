//! About page: logo, version, homepage link, and update check.

use std::sync::{Arc, OnceLock};

use gpui_kit::base::v_flex;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, Image, ImageFormat, IntoElement as _, ObjectFit,
    ParentElement as _, Styled as _, WeakEntity, Window, div, img, px,
};

use super::{SettingsEvent, SettingsState, settings_event_message, settings_heading};
use crate::app_view::{AppView, Bindings};
use crate::widgets::{on_bool_message, on_message};
use gpui_kit::StyledImage as _;
use gpui_kit::component::Disableable as _;

/// The heading/display name of the application.
const APP_NAME: &str = "Crabot";
/// Current version from Cargo.toml.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub repository URL.
pub(crate) const HOMEPAGE: &str = "https://github.com/J-F-Liu/crabot";

/// Embedded logo decoded once from the compiled-in assets.
fn logo_image() -> Option<Arc<Image>> {
    static LOGO: OnceLock<Option<Arc<Image>>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let file = crate::setup::ASSETS.get_file("images/logo.png")?;
        Some(Arc::new(Image::from_bytes(
            ImageFormat::Png,
            file.contents().to_vec(),
        )))
    })
    .clone()
}

// ── Events ──────────────────────────────────────────────────────────

/// Tracks the state of the update check on the About tab.
#[derive(Debug, Clone)]
pub(crate) enum UpdateCheck {
    /// No check has been performed and no cached result is known.
    Idle,
    /// An update check is in progress.
    Checking,
    /// The latest check found no newer version.
    UpToDate,
    /// A newer version is available.
    Available(String),
}

/// Events for the About tab.
#[derive(Debug, Clone)]
pub(crate) enum AboutEvent {
    /// User manually requested an update check.
    CheckForUpdate,
    /// Result of a manual update check.
    UpdateCheckResult(Option<String>),
    /// Open the project homepage in the browser.
    OpenHomepage,
    /// Toggle auto-check-updates preference.
    ToggleAutoCheckUpdates(bool),
}

/// Renders the About page with logo, version info, homepage link,
/// update check button, and auto-check toggle.
pub(super) fn about_page(
    state: &SettingsState,
    root: &WeakEntity<AppView>,
    _bindings: &Bindings,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = state.language;

    let mut header_col = v_flex().items_center().gap_2();
    if let Some(logo) = logo_image() {
        header_col = header_col.child(
            img(logo)
                .w(px(80.0))
                .h(px(80.0))
                .object_fit(ObjectFit::Contain),
        );
    }
    header_col = header_col
        .child(
            Label::new(APP_NAME)
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().primary),
        )
        .child(Label::new(format!("{} {VERSION}", lang.tr("Version"))))
        .child(
            Button::new("about-homepage")
                .ghost()
                .small()
                .label(HOMEPAGE)
                .on_click(on_message(
                    root,
                    settings_event_message(SettingsEvent::About(AboutEvent::OpenHomepage)),
                )),
        );

    let checking = matches!(state.update_check, UpdateCheck::Checking);
    let check_btn = Button::new("about-check-updates")
        .outline()
        .small()
        .label(lang.tr("Check for Updates"))
        .loading(checking)
        .disabled(checking)
        .on_click(on_message(
            root,
            settings_event_message(SettingsEvent::About(AboutEvent::CheckForUpdate)),
        ));

    let update_status: AnyElement = match &state.update_check {
        UpdateCheck::Checking => div()
            .text_color(cx.theme().muted_foreground)
            .child(lang.tr("Checking…"))
            .into_any_element(),
        UpdateCheck::UpToDate => div()
            .text_color(cx.theme().muted_foreground)
            .child(lang.tr("You're up to date!"))
            .into_any_element(),
        UpdateCheck::Available(version) => div()
            .text_color(cx.theme().success)
            .child(
                lang.tr("v{version} available")
                    .replace("{version}", version),
            )
            .into_any_element(),
        UpdateCheck::Idle => div().into_any_element(),
    };

    let auto_check = Switch::new("about-auto-check")
        .label(lang.tr("Automatically check for new versions on startup"))
        .checked(state.auto_check_updates)
        .on_change(on_bool_message(root, |v| {
            settings_event_message(SettingsEvent::About(AboutEvent::ToggleAutoCheckUpdates(v)))
        }));

    v_flex()
        .w_full()
        .gap_4()
        .child(settings_heading(lang.tr("About")))
        .child(div().w_full().flex().justify_center().child(header_col))
        .child(
            GroupBox::new()
                .id("settings-about-updates")
                .title(lang.tr("Updates"))
                .outline()
                .w_full()
                .child(
                    v_flex()
                        .w_full()
                        .gap_3()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(check_btn)
                                .child(update_status),
                        )
                        .child(auto_check),
                ),
        )
        .into_any_element()
}

// ── Update ─────────────────────────────────────────────────────────

/// Handle an About tab event, mutating the update-check state.
pub(super) fn update(state: &mut SettingsState, event: AboutEvent) {
    match event {
        AboutEvent::CheckForUpdate => {
            state.update_check = UpdateCheck::Checking;
        }
        AboutEvent::UpdateCheckResult(latest) => {
            state.update_check = match latest {
                Some(version) => UpdateCheck::Available(version),
                None => UpdateCheck::UpToDate,
            };
        }
        AboutEvent::ToggleAutoCheckUpdates(v) => {
            state.auto_check_updates = v;
        }
        AboutEvent::OpenHomepage => {} // handled in app/settings.rs
    }
}
