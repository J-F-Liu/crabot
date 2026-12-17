//! A wrapper around `iced::widget::scrollable` that keeps its scroll
//! translation from leaking into sibling widgets during widget operations.
//!
//! iced reports a scrollable's translation before traversing its children, and
//! `Select::traverse` restores that already-shifted value afterwards. Wrapping
//! the traversal here brackets the translation at this scrollable's boundary.
//! Use this `scrollable` for every scrollable so the isolation cannot be
//! forgotten at individual call sites.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::operation::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::{Meta, Widget};
use iced::advanced::{Shell, overlay, renderer};
use iced::mouse;
use iced::widget::Id;
use iced::widget::scrollable::{Action, Direction, Scroll};
use iced::{Event, Length, Rectangle, Renderer, Size, Theme, Vector};

/// Wraps an iced `Scrollable` so its scroll translation stays scoped to it.
pub(crate) struct ScopedScrollable<'a, Message, W> {
    inner: iced::widget::Scrollable<'a, Message, W, Theme>,
}

/// Creates a [`ScopedScrollable`]; see the module docs for why this replaces
/// `iced::widget::scrollable`.
pub(crate) fn scrollable<'a, Message, W>(content: W) -> ScopedScrollable<'a, Message, W> {
    ScopedScrollable {
        inner: iced::widget::scrollable(content),
    }
}

impl<'a, Message, W> ScopedScrollable<'a, Message, W> {
    /// Sets the direction of the scrollable.
    pub fn direction(mut self, direction: impl Into<Direction>) -> Self {
        self.inner = self.inner.direction(direction);
        self
    }

    /// Sets the widget id of the scrollable.
    pub fn id(mut self, id: impl Into<Id>) -> Self {
        self.inner = self.inner.id(id);
        self
    }

    /// Sets the width of the scrollable.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.inner = self.inner.width(width);
        self
    }

    /// Sets the height of the scrollable.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.inner = self.inner.height(height);
        self
    }

    /// Sets the scroll handler.
    pub fn on_scroll<T>(mut self, f: impl Fn(Scroll) -> T + 'a) -> Self
    where
        T: Into<Action<Message>>,
    {
        self.inner = self.inner.on_scroll(f);
        self
    }

    /// Embeds the scrollbar with the given spacing.
    pub fn spacing(mut self, spacing: impl Into<iced::Pixels>) -> Self {
        self.inner = self.inner.spacing(spacing);
        self
    }
}

impl<Message, W> Meta for ScopedScrollable<'_, Message, W> {
    fn is_void(&self) -> bool {
        self.inner.is_void()
    }
}

impl<Message, W> Widget<Message, Theme, Renderer> for ScopedScrollable<'_, Message, W>
where
    W: Widget<Message, Theme, Renderer>,
{
    fn tag(&self) -> tree::Tag {
        self.inner.tag()
    }

    fn state(&self) -> tree::State {
        self.inner.state()
    }

    fn diff(&mut self, tree: &mut Tree) {
        self.inner.diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.inner.size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        self.inner.layout(tree, renderer, limits);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.inner
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.traverse(&mut |operation| {
            self.inner
                .operate(tree, layout, viewport, renderer, operation);
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.inner
            .update(tree, event, layout, cursor, renderer, shell, viewport);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, Message, Theme, Renderer>> {
        self.inner
            .overlay(tree, layout, renderer, viewport, translation, window)
    }
}
