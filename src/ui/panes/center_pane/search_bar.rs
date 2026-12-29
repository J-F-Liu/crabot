//! Center-pane search bar GPUI view.

use gpui_kit::base::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::search::{SearchEvent, search_msg};
use crate::ui::app_view::{AppView, Bindings, FieldKey};
use crate::ui::widgets::on_message;
use crabot::i18n::Lang;
use crabot::session::SearchHit;

/// Search bar displayed between the session header and the conversation list.
pub(crate) fn search_bar_view(
    query: &str,
    results: &[SearchHit],
    current: usize,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
) -> AnyElement {
    let total = results.len();
    let label = if query.is_empty() {
        String::new()
    } else if total == 0 {
        "0/0".to_string()
    } else {
        format!("{}/{}", current + 1, total)
    };

    let mut bar = h_flex()
        .w_full()
        .p_2()
        .gap_2()
        .items_center()
        .child(Icon::from(IconName::Search).size(px(14.0)));

    if let Some(input_state) = bindings.input(&FieldKey::Search) {
        bar = bar.child(
            div().flex_1().min_w_0().child(
                Input::new(&input_state)
                    .small()
                    .aria_label(lang.tr("Search…")),
            ),
        );
    }

    if !label.is_empty() {
        bar = bar.child(gpui_kit::component::label::Label::new(label).text_size(px(12.0)));
    }

    let prev = Button::new("search-prev")
        .icon(IconName::ChevronUp)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Previous match"))
        .tooltip(lang.tr("Previous match"))
        .on_click(on_message(root, search_msg(SearchEvent::Navigate(-1))));
    let next = Button::new("search-next")
        .icon(IconName::ChevronDown)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Next match"))
        .tooltip(lang.tr("Next match"))
        .on_click(on_message(root, search_msg(SearchEvent::Navigate(1))));
    let close = Button::new("search-close")
        .icon(IconName::Close)
        .ghost()
        .xsmall()
        .accessibility_label(lang.tr("Close search"))
        .tooltip(lang.tr("Close search"))
        .on_click(on_message(root, search_msg(SearchEvent::ToggleSearch)));

    bar.child(prev).child(next).child(close).into_any_element()
}
