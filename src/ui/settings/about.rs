//! About page: logo, version, homepage link, and update check.

use std::sync::{Arc, OnceLock};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, Hsla, Image, ImageFormat, IntoElement as _, ObjectFit,
    ParentElement as _, Styled as _, WeakEntity, Window, div, img, px, relative,
};

use crate::app::settings::about::{AboutEvent, HOMEPAGE};
use crate::app::settings::state::SettingsState;
use crate::app::settings::types::{SettingsEvent, settings_event_message};
use crate::app::update::UpdateCheckOutcome;
use crate::ui::app_view::{AppView, Bindings};
use crate::ui::theme::active_colors;
use crate::ui::widgets::{on_bool_message, on_message};
use gpui_kit::StyledImage as _;
use gpui_kit::component::Disableable as _;

/// The heading/display name of the application.
const APP_NAME: &str = "Crabot";
/// Current version from Cargo.toml.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Status text shown beside the update-check button.
fn status_line(text: impl Into<String>, color: impl Into<Hsla>) -> AnyElement {
    div()
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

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
    let c = active_colors(cx);

    let mut header_col = v_flex().items_center();
    if let Some(logo) = logo_image() {
        header_col = header_col.child(
            img(logo)
                .w(px(80.0))
                .h(px(80.0))
                .object_fit(ObjectFit::Contain),
        );
    }
    header_col = header_col
        .child(div().h(px(16.0)))
        .child(
            Label::new(APP_NAME)
                .font_weight(FontWeight::BOLD)
                .text_size(px(24.0))
                .line_height(relative(1.375))
                .text_color(c.accent),
        )
        .child(div().h(px(8.0)))
        .child(
            Label::new(format!("{} {VERSION}", lang.tr("Version")))
                .text_size(px(16.0))
                .line_height(relative(1.375))
                .text_color(c.text),
        )
        .child(div().h(px(8.0)))
        .child(
            Button::new("about-homepage")
                .text()
                .h(px(28.0))
                .px(px(10.0))
                .label(HOMEPAGE)
                .text_size(px(13.0))
                .line_height(relative(1.375))
                .text_color(c.text_muted)
                .on_click(on_message(
                    root,
                    settings_event_message(SettingsEvent::About(AboutEvent::OpenHomepage)),
                )),
        );

    let checking = state.update_checking;
    let check_btn = Button::new("about-check-updates")
        .secondary()
        .small()
        .h(px(28.0))
        .px(px(10.0))
        .text_size(px(13.0))
        .border_1()
        .border_color(c.border)
        .label(lang.tr("Check for Updates"))
        .loading(checking)
        .disabled(checking)
        .on_click(on_message(
            root,
            settings_event_message(SettingsEvent::About(AboutEvent::CheckForUpdate)),
        ));

    let update_status: AnyElement = if checking {
        status_line(lang.tr("Checking…"), cx.theme().muted_foreground)
    } else {
        match &state.update_check {
            Some(UpdateCheckOutcome::UpToDate) => {
                status_line(lang.tr("You're up to date!"), cx.theme().muted_foreground)
            }
            Some(UpdateCheckOutcome::Available(version)) => status_line(
                lang.tr("v{version} available")
                    .replace("{version}", version),
                cx.theme().success,
            ),
            Some(UpdateCheckOutcome::Failed(failure)) => status_line(
                lang.tr("Update check failed: {reason}")
                    .replace("{reason}", lang.tr(failure.label())),
                c.danger,
            ),
            None => div().into_any_element(),
        }
    };

    let auto_check = Switch::new("about-auto-check")
        .small()
        .checked(state.auto_check_updates)
        .accessibility_label(lang.tr("Automatically check for new versions on startup"))
        .on_change(on_bool_message(root, |v| {
            settings_event_message(SettingsEvent::About(AboutEvent::ToggleAutoCheckUpdates(v)))
        }));

    v_flex()
        .w_full()
        .items_center()
        .pr(px(24.0))
        .child(header_col)
        .child(div().h(px(24.0)))
        .child(
            h_flex()
                .items_center()
                .gap(px(12.0))
                .child(check_btn)
                .child(update_status),
        )
        .child(div().h(px(16.0)))
        .child(
            h_flex()
                .items_center()
                .gap(px(8.0))
                .child(auto_check)
                .child(
                    Label::new(lang.tr("Automatically check for new versions on startup"))
                        .text_size(px(13.0))
                        .line_height(relative(1.375)),
                ),
        )
        .into_any_element()
}
