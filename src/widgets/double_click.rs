//! Emits a message on double-click while leaving the press available to text selection.

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::widget::operation::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::{Meta, Widget};
use iced::advanced::{Shell, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, Widget as _};

/// Emits `message` on a left double-click without capturing the press, so
/// native text selection inside `content` still works.
pub(crate) fn double_click<'a, Message: Clone + 'a>(
    content: impl Widget<Message, Theme, Renderer> + 'a,
    message: Message,
) -> Element<'a, Message> {
    DoubleClick {
        content: content.boxed(),
        message,
    }
    .boxed()
}

/// Local state of [`DoubleClick`].
#[derive(Default)]
struct State {
    previous_click: Option<mouse::Click>,
}

struct DoubleClick<'a, Message> {
    content: Element<'a, Message>,
    message: Message,
}

impl<Message> Meta for DoubleClick<'_, Message> {
    fn is_void(&self) -> bool {
        self.content.is_void()
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for DoubleClick<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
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
        self.content.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );

        // Let inner buttons and links handle their own presses.
        if shell.is_event_captured() {
            return;
        }
        let state: &mut State = tree.state.downcast_mut();
        if !cursor.is_over(layout.bounds()) {
            state.previous_click = None;
            return;
        }

        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && let Some(position) = cursor.position()
        {
            let click = mouse::Click::new(position, mouse::Button::Left, state.previous_click);
            if click.kind() == mouse::click::Kind::Double {
                shell.publish(self.message.clone());
                // The source view replaces the Markdown; restart the sequence.
                state.previous_click = None;
            } else {
                state.previous_click = Some(click);
            }
        }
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
