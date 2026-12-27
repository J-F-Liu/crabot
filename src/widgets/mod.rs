//! Shared GPUI widget helpers and default-style callback builders.

use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::SelectState;
use gpui_kit::{App as GpuiApp, SharedString, WeakEntity, Window};

use crate::app::Message;
use crate::app_view::AppView;

/// Uniform item type for single-selection `Select` controls.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectOption {
    pub(crate) value: String,
    pub(crate) title: String,
    pub(crate) disabled: bool,
}

impl SelectOption {
    pub(crate) fn new(value: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            disabled: false,
        }
    }
}

impl SearchableListItem for SelectOption {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.title.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

pub(crate) type PlainSelectState = SelectState<SearchableVec<SelectOption>>;
pub(crate) type PlainSelect = gpui_kit::component::select::Select<SearchableVec<SelectOption>>;

/// Post one domain `Message` after the current component callback returns.
///
/// Deferring avoids re-entering component internals (Select, Popover, menus) or
/// borrowing the root view twice. Signature fits `Button`/`ListItem` `on_click`.
pub(crate) fn on_message(
    root: &WeakEntity<AppView>,
    msg: Message,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut GpuiApp) + 'static {
    let root = root.clone();
    move |_, window, cx| {
        dispatch_deferred(&root, window, cx, vec![msg.clone()]);
    }
}

/// Post one domain `Message` directly (for immediate actions like switch toggles).
pub(crate) fn on_bool_message(
    root: &WeakEntity<AppView>,
    make: impl Fn(bool) -> Message + 'static,
) -> impl Fn(&bool, &mut Window, &mut GpuiApp) + 'static {
    let root = root.clone();
    move |checked, window, cx| {
        dispatch_deferred(&root, window, cx, vec![make(*checked)]);
    }
}

/// Dispatch a batch of messages after the current GPUI callback returns.
pub(crate) fn dispatch_deferred(
    root: &WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
    batch: Vec<Message>,
) {
    let root = root.clone();
    window.defer(cx, move |window, cx| {
        let _ = root.update(cx, |view, vcx| view.dispatch_batch(batch, window, vcx));
    });
}
