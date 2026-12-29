//! Shared GPUI widget helpers and default-style callback builders.

use std::rc::Rc;

use gpui_kit::base::h_flex;
use gpui_kit::component::IndexPath;
use gpui_kit::component::button::ButtonCustomVariant;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode, ScrollbarStyles};
use gpui_kit::component::searchable_list::{
    SearchableGroup, SearchableListDelegate, SearchableListItem, SearchableVec,
};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Selectable, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App as GpuiApp, Context, DismissEvent, ElementId, Entity, Focusable as _,
    FontWeight, Hsla, IntoElement, ParentElement as _, RenderOnce, ScrollHandle, SharedString,
    Styled as _, Task, ViewElement, WeakEntity, Window, div, px,
};

use crate::app::Message;
use crate::ui::app_view::AppView;
use crate::ui::theme::input_background;

/// Uniform item type for single-selection `Select` controls.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelectOption {
    pub(crate) value: String,
    pub(crate) title: String,
    pub(crate) disabled: bool,
    indented: bool,
}

impl SelectOption {
    pub(crate) fn new(value: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
            disabled: false,
            indented: false,
        }
    }

    pub(crate) fn indented(mut self) -> Self {
        self.indented = true;
        self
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

/// Trailing gap keeping the row's check clear of the popup's overlay scrollbar.
const CHECK_CLEARANCE: f32 = 8.0;

/// Left inset matching gpui-kit 1.2.0's `list_size(Small)` row padding, which the only
/// grouped select (the Small playground tool picker) uses.
const GROUP_HEADER_INSET: f32 = 5.0;

/// `Select` delegate drawing its own rows and group titles. `render_item` replaces the
/// adapter's row, so matches highlight during search and `Select::check_icon` is ignored.
pub(crate) struct SelectDelegate<D> {
    inner: D,
    /// Last search query, used to highlight matches in the rows.
    query: String,
}

impl<D> SelectDelegate<D> {
    fn from_inner(inner: D) -> Self {
        Self {
            inner,
            query: String::new(),
        }
    }

    /// Row content with its own check slot; gpui-kit 1.2.0 also reserves an invisible check
    /// slot after `render_item` rows, so the check ends up further inside than this gap.
    fn option_row(
        &self,
        option: &SelectOption,
        checked: bool,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> AnyElement {
        let label = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .when(option.indented, |this| this.pl(px(16.0)))
            .child(option.render_highlighted(&self.query, window, cx));
        let check = Icon::new(IconName::Check)
            .xsmall()
            .flex_shrink_0()
            .when(!checked, |this| this.invisible());
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_x_1()
            .pr(px(CHECK_CLEARANCE))
            .child(label)
            .child(check)
            .into_any_element()
    }
}

impl SelectDelegate<SearchableVec<SelectOption>> {
    pub(crate) fn new(options: Vec<SelectOption>) -> Self {
        Self::from_inner(SearchableVec::new(options))
    }
}

impl SelectDelegate<SearchableVec<SearchableGroup<SelectOption>>> {
    pub(crate) fn new(groups: Vec<SearchableGroup<SelectOption>>) -> Self {
        Self::from_inner(SearchableVec::new(groups))
    }
}

impl<D> SearchableListDelegate for SelectDelegate<D>
where
    D: SearchableListDelegate<Item = SelectOption>,
{
    type Item = SelectOption;

    fn sections_count(&self, cx: &GpuiApp) -> usize {
        self.inner.sections_count(cx)
    }

    fn render_section_header(
        &self,
        section: usize,
        _window: &mut Window,
        cx: &mut GpuiApp,
    ) -> Option<AnyElement> {
        // gpui-kit 1.2.0 exposes filtered group titles only through the deprecated `section()`.
        #[allow(deprecated)]
        let title = self.inner.section(section)?;
        Some(
            div()
                .py_0p5()
                .px(px(GROUP_HEADER_INSET))
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .font_weight(FontWeight::BOLD)
                .child(title)
                .into_any_element(),
        )
    }

    fn items_count(&self, section: usize) -> usize {
        self.inner.items_count(section)
    }

    fn item(&self, ix: IndexPath) -> Option<&Self::Item> {
        self.inner.item(ix)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Self::Item: SearchableListItem<Value = V>,
        V: PartialEq,
    {
        self.inner.position(value)
    }

    fn render_item(
        &self,
        _ix: IndexPath,
        item: &Self::Item,
        checked: bool,
        window: &mut Window,
        cx: &mut GpuiApp,
    ) -> Option<AnyElement> {
        Some(self.option_row(item, checked, window, cx))
    }

    fn perform_search(&mut self, query: &str, window: &mut Window, cx: &mut GpuiApp) -> Task<()> {
        // The adapter trims before highlighting; keep the same text for the rows.
        self.query = query.trim().to_string();
        self.inner.perform_search(query, window, cx)
    }
}

pub(crate) type PlainSelectDelegate = SelectDelegate<SearchableVec<SelectOption>>;
pub(crate) type GroupSelectDelegate = SelectDelegate<SearchableVec<SearchableGroup<SelectOption>>>;

pub(crate) type PlainSelectState = SelectState<PlainSelectDelegate>;
pub(crate) type PlainSelect = Select<PlainSelectDelegate>;
pub(crate) type PlainFramedSelect = FramedSelect<PlainSelectDelegate>;

/// Fixed-height frame around a [`Select`] whose inner trigger is 5px shorter,
/// placing gpui-component's 6px popup gap 1px below the frame.
pub(crate) struct FramedSelect<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    state: Entity<SelectState<D>>,
    select: Select<D>,
    height: f32,
}

pub(crate) fn framed_select<D>(
    state: Entity<SelectState<D>>,
    select: Select<D>,
    height: f32,
) -> FramedSelect<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    FramedSelect {
        state,
        select,
        height,
    }
}

impl<D> IntoElement for FramedSelect<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl<D> RenderOnce for FramedSelect<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    fn render(self, window: &mut Window, cx: &mut GpuiApp) -> impl IntoElement {
        let outline_visible = self.state.read(cx).focus_handle(cx).is_focused(window);
        let inner_height = (self.height - 5.0).max(0.0);
        // Trim the inner trigger height; top padding keeps its label centered.
        let select = self
            .select
            .appearance(false)
            .h(px(inner_height))
            .border_0()
            .pt(px(5.0))
            .pb(px(0.0));
        let theme = cx.theme();
        let border_color = if outline_visible {
            theme.ring
        } else {
            theme.input
        };
        div()
            .relative()
            .w_full()
            .h(px(self.height))
            .bg(input_background(cx))
            .text_color(theme.foreground)
            .rounded(px(6.0))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(border_color),
            )
            .child(select)
    }
}

type MenuBuilder = dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu;

#[derive(Default)]
struct MenuPopoverState {
    menu: Option<Entity<PopupMenu>>,
}

/// Popover-backed dropdown menu matching the shared 1px popup offset.
pub(crate) struct MenuPopover<T> {
    id: ElementId,
    trigger: T,
    builder: Rc<MenuBuilder>,
}

pub(crate) fn menu_popover<T>(
    id: impl Into<ElementId>,
    trigger: T,
    builder: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> MenuPopover<T>
where
    T: Selectable + IntoElement + 'static,
{
    MenuPopover {
        id: id.into(),
        trigger,
        builder: Rc::new(builder),
    }
}

impl<T> IntoElement for MenuPopover<T>
where
    T: Selectable + IntoElement + 'static,
{
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl<T> RenderOnce for MenuPopover<T>
where
    T: Selectable + IntoElement + 'static,
{
    fn render(self, window: &mut Window, cx: &mut GpuiApp) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| MenuPopoverState::default());
        let builder = self.builder;
        Popover::new(self.id)
            .appearance(false)
            .overlay_closable(false)
            .anchor(Anchor::TopLeft)
            .offset(px(1.0))
            .trigger(self.trigger)
            .content(move |_, window, cx| match state.read(cx).menu.clone() {
                Some(menu) => menu,
                None => {
                    let builder = builder.clone();
                    let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                        builder(menu, window, cx)
                    });
                    state.update(cx, |state, _| state.menu = Some(menu.clone()));
                    let popover_state = cx.entity().downgrade();
                    let menu_state = state.downgrade();
                    window
                        .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                            if let Some(popover_state) = popover_state.upgrade() {
                                popover_state.update(cx, |state, cx| {
                                    state.dismiss(window, cx);
                                });
                            }
                            _ = menu_state.update(cx, |state, _| state.menu = None);
                        })
                        .detach();
                    menu.focus_handle(cx).focus(window, cx);
                    menu
                }
            })
    }
}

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

/// Keep scrollbar thumbs flush against the scroll area edge.
fn flush_scrollbar_styles(styles: ScrollbarStyles) -> ScrollbarStyles {
    styles
        .thumb(|style| style.inset(px(0.0)))
        .thumb_hover(|style| style.inset(px(0.0)))
        .thumb_active(|style| style.inset(px(0.0)))
}

/// Scrollbar kept visible whenever its content overflows, flush with the edge.
pub(crate) fn always_scrollbar(
    handle: &ScrollHandle,
    id: impl Into<ElementId>,
    axis: impl Into<ScrollbarAxis>,
) -> Scrollbar {
    Scrollbar::new(handle)
        .id(id)
        .axis(axis)
        .mode(ScrollbarMode::Always)
        .styles(flush_scrollbar_styles)
        .viewport_from_layout()
}

/// Scroll handle persisted in window state while its scroll area keeps rendering.
pub(crate) fn keyed_scroll_handle(
    window: &mut Window,
    cx: &mut GpuiApp,
    key: impl Into<ElementId>,
) -> ScrollHandle {
    window
        .use_keyed_state(key, cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone()
}

/// Text-like button appearance: `foreground` at rest, `hover` on hover.
pub(crate) fn text_button_variant(
    cx: &GpuiApp,
    foreground: Hsla,
    hover: Hsla,
) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .foreground(foreground)
        .hover_foreground(hover)
}

/// Center a checkbox indicator against its label's line box.
///
/// `Checkbox` computes its indicator offset for the built-in label sizes, so
/// a label that overrides `text_size` must center the row instead.
pub(crate) trait CheckboxExt: Sized {
    fn center_label(self) -> Self;
}

impl CheckboxExt for Checkbox {
    fn center_label(self) -> Self {
        self.items_center()
    }
}
