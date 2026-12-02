//! Reports when content scrolls past its viewport's top edge.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::{Meta, Operation, Widget};
use iced::advanced::{Shell, overlay, renderer};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, Widget as _, mouse, window,
};

/// Emits messages when its content crosses the viewport's top edge.
struct ScrollPin<'a, Message> {
    content: Element<'a, Message>,
    on_pin: Message,
    on_unpin: Message,
}

#[derive(Debug)]
struct State {
    pinned: bool,
}

/// Wrap content to report when it crosses the viewport's top edge.
pub(crate) fn scroll_pin<'a, Message: Clone + 'a>(
    content: impl Widget<Message, Theme, Renderer> + 'a,
    on_pin: Message,
    on_unpin: Message,
) -> Element<'a, Message> {
    ScrollPin {
        content: content.boxed(),
        on_pin,
        on_unpin,
    }
    .boxed()
}

impl<Message> Meta for ScrollPin<'_, Message> {
    fn is_void(&self) -> bool {
        self.content.is_void()
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for ScrollPin<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State { pinned: false })
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        self.content.layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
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
        self.content.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .operate(&mut tree.children[0], layout, viewport, renderer, operation);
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
        // The viewport is scroll-translated: a top above it has crossed the edge.
        if let Event::Window(window::Event::RedrawRequested(_)) = event {
            let state = tree.state.downcast_mut::<State>();
            let pinned = crossed_top(layout.bounds(), *viewport);
            if pinned != state.pinned {
                state.pinned = pinned;
                let message = if pinned {
                    self.on_pin.clone()
                } else {
                    self.on_unpin.clone()
                };
                shell.publish(message);
            }
        }

        self.content.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        self.content.overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
            window,
        )
    }
}

/// Whether `bounds` starts above the viewport's top edge.
fn crossed_top(bounds: Rectangle, viewport: Rectangle) -> bool {
    bounds.y < viewport.y
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    fn rect(y: f32, height: f32) -> Rectangle {
        Rectangle::new(Point::new(0.0, y), Size::new(100.0, height))
    }

    #[test]
    fn pins_only_above_the_viewport_top() {
        let viewport = rect(100.0, 200.0);
        // Inside or below the viewport.
        assert!(!crossed_top(rect(120.0, 20.0), viewport));
        assert!(!crossed_top(rect(250.0, 20.0), viewport));
        // At or above the top edge.
        assert!(crossed_top(rect(99.0, 20.0), viewport));
        assert!(crossed_top(rect(40.0, 20.0), viewport));
    }
}
