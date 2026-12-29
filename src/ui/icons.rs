//! Application asset source (custom Lucide icons + kit defaults) and icon helpers.

use std::borrow::Cow;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    AssetSource, ParentElement as _, Result as GpuiResult, SharedString, Styled as _, px,
};

use crate::app::Message;
use crate::ui::app_view::AppView;
use crate::ui::widgets::{on_message, text_button_variant};
use gpui_kit::WeakEntity;

/// Bundled default asset source fallback (101 Lucide icons used by components).
const KIT_ASSETS: gpui_kit::assets::Assets = gpui_kit::assets::Assets;

/// Lucide "copy" icon.
pub(crate) const COPY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>"##;
/// Lucide "image" icon.
pub(crate) const IMAGE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/></svg>"##;
/// Lucide "code" (`</>`) icon.
pub(crate) const CODE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"##;
/// Lucide "refresh-cw" icon.
pub(crate) const RESEND: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>"##;
/// Lucide "download" icon.
pub(crate) const DOWNLOAD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" x2="12" y1="15" y2="3"/></svg>"##;
/// Lucide "trash-2" delete icon.
pub(crate) const TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>"##;
/// Lucide "chevrons-right" icon.
pub(crate) const CHEVRONS_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 17 5-5-5-5"/><path d="m13 17 5-5-5-5"/></svg>"##;
/// Lucide "chevrons-down" icon.
pub(crate) const CHEVRONS_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m17 6-5 5-5-5"/><path d="m17 13-5 5-5-5"/></svg>"##;
/// Lucide "git-fork" icon.
pub(crate) const FORK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><circle cx="18" cy="6" r="3"/><path d="M18 12v2a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2v-2"/><line x1="12" x2="12" y1="9" y2="12"/></svg>"##;

/// Placeholder image used instead of loading Markdown document image URLs.
pub(crate) const IMAGE_PLACEHOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 24 24" fill="none" stroke="#888888" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/></svg>"##;

/// Custom asset path keys served by [`AppAssets`].
pub(crate) mod paths {
    pub(crate) const IMAGE_PLACEHOLDER: &str = "icons/crabot/image-placeholder.svg";
    pub(crate) const COPY: &str = "icons/crabot/copy.svg";
    pub(crate) const CODE: &str = "icons/crabot/code.svg";
    pub(crate) const DOWNLOAD: &str = "icons/crabot/download.svg";
    pub(crate) const TRASH: &str = "icons/crabot/trash.svg";
    pub(crate) const FORK: &str = "icons/crabot/fork.svg";
    pub(crate) const RESEND: &str = "icons/crabot/resend.svg";
    pub(crate) const CHEVRONS_RIGHT: &str = "icons/crabot/chevrons-right.svg";
    pub(crate) const CHEVRONS_DOWN: &str = "icons/crabot/chevrons-down.svg";
}

const EXTRA_ASSETS: &[(&str, &[u8])] = &[
    (paths::IMAGE_PLACEHOLDER, IMAGE_PLACEHOLDER),
    (paths::COPY, COPY),
    (paths::CODE, CODE),
    (paths::DOWNLOAD, DOWNLOAD),
    (paths::TRASH, TRASH),
    (paths::FORK, FORK),
    (paths::RESEND, RESEND),
    (paths::CHEVRONS_RIGHT, CHEVRONS_RIGHT),
    (paths::CHEVRONS_DOWN, CHEVRONS_DOWN),
];

fn custom_asset(path: &str) -> Option<&'static [u8]> {
    EXTRA_ASSETS
        .iter()
        .find_map(|(key, bytes)| (*key == path).then_some(*bytes))
}

/// Asset source combining Crabot's own icons/placeholders with gpui-kit defaults.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = custom_asset(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        KIT_ASSETS.load(path)
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        let mut list = KIT_ASSETS.list(path)?;
        for (key, _) in EXTRA_ASSETS {
            if key.starts_with(path) {
                list.push(SharedString::from(*key));
            }
        }
        list.sort();
        list.dedup();
        Ok(list)
    }
}

/// Build an `Icon` from raw SVG bytes (no asset path needed).
pub(crate) fn icon_data(bytes: &[u8]) -> Icon {
    Icon::default().data(bytes)
}

/// Filled triangle matching the old expand/collapse indicators.
const TRIANGLE_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="#000" d="M1.5 2.5h9L6 10z"/></svg>"##;
const TRIANGLE_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12"><path fill="#000" d="M2.5 1.5v9L10 6z"/></svg>"##;

/// Disclosure triangle: `▼` when expanded, `▶` when collapsed.
pub(crate) fn disclosure_icon(expanded: bool) -> Icon {
    icon_data(if expanded {
        TRIANGLE_DOWN
    } else {
        TRIANGLE_RIGHT
    })
    .size(px(10.0))
}

/// Chevron icon for expandable sections.
pub(crate) fn chevron_icon(expanded: bool) -> IconName {
    if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    }
}

/// Standard small ghost icon button; caller chains `.on_click(...)` or `.dropdown_menu(...)`.
pub(crate) fn icon_button(id: impl Into<gpui_kit::ElementId>, icon: impl Into<Icon>) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        .xsmall()
        .accessibility_label("Action")
}

/// Standard small ghost icon button that posts `msg` to the root view when clicked.
pub(crate) fn msg_icon_button(
    id: impl Into<gpui_kit::ElementId>,
    icon: impl Into<Icon>,
    tip: impl Into<SharedString>,
    root: &WeakEntity<AppView>,
    msg: Message,
) -> Button {
    let tip_str: SharedString = tip.into();
    icon_button(id, icon)
        .accessibility_label(tip_str.clone())
        .tooltip(tip_str)
        .on_click(on_message(root, msg))
}

/// Chevron button that collapses or expands a section.
pub(crate) fn chevron_button(
    id: impl Into<gpui_kit::ElementId>,
    expanded: bool,
    lang: crabot::i18n::Lang,
    root: &WeakEntity<AppView>,
    msg: Message,
) -> Button {
    let tip = lang.tr(if expanded { "Collapse" } else { "Expand" });
    msg_icon_button(id, chevron_icon(expanded), tip, root, msg)
}

/// Triangle button that collapses or expands a section.
pub(crate) fn disclosure_button(
    id: impl Into<gpui_kit::ElementId>,
    expanded: bool,
    lang: crabot::i18n::Lang,
    root: &WeakEntity<AppView>,
    msg: Message,
    cx: &gpui_kit::App,
) -> Button {
    let tip = lang.tr(if expanded { "Collapse" } else { "Expand" });
    Button::new(id)
        .custom(text_button_variant(
            cx,
            cx.theme().foreground,
            cx.theme().primary,
        ))
        .small()
        .h(px(20.0))
        .px(px(4.0))
        .accessibility_label(tip)
        .tooltip(tip)
        .child(disclosure_icon(expanded))
        .on_click(on_message(root, msg))
}
