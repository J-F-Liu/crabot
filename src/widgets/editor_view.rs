//! Editor widget reusing iced's native text editing state with an optional
//! vertical scrollbar. The editing, focus, key-binding, and input-method paths
//! intentionally mirror `iced::widget::text_editor` so upstream fixes can be
//! ported; scrollbar handling and measurement are the only additions.

use std::cell::{Ref, RefCell};

use iced::advanced::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::editor::{self, Editor as _};
use iced::advanced::text::parser::PlainText;
use iced::advanced::text::{self, LineHeight, Renderer as _, Text, Wrapping};
use iced::advanced::widget::tree::Tree;
use iced::advanced::widget::{self, Widget};
use iced::advanced::{Shell, clipboard};
use iced::widget::{scrollable, text_editor};
use iced::{
    Event, Font, Length, Padding, Pixels, Rectangle, Size, Theme, alignment, mouse, window,
};

use super::textarea::{EditorBuffer, RawEditor};

type MeasureParagraph = iced::advanced::graphics::text::Paragraph;
type MeasureBuffer = iced::advanced::graphics::text::cosmic_text::Buffer;
type EditorStyleFn<'a> = Box<dyn Fn(&Theme, text_editor::Status) -> text_editor::Style + 'a>;
type EditorKeyBindingFn<'a, Message> =
    Box<dyn Fn(text_editor::KeyPress) -> Option<text_editor::Binding<Message>> + 'a>;

const EDITOR_PADDING: f32 = 5.0;
/// Width of the vertical scrollbar track and thumb.
const SB_WIDTH: f32 = 4.0;
/// Gap between the scrollbar and the text area / inner edge.
const SB_MARGIN: f32 = 2.0;
/// Minimum thumb height so it stays grabbable with large inputs.
const SB_MIN_THUMB: f32 = 20.0;
/// Horizontal space reserved for the scrollbar when visible.
const SB_RESERVED: f32 = SB_WIDTH + SB_MARGIN * 2.0;
/// Minimum overflow before showing a scrollbar (avoids subpixel flicker).
const SB_EPSILON: f32 = 0.5;

#[derive(PartialEq)]
struct MeasureKey {
    buffer_id: u64,
    revision: u64,
    text_width: f32,
    font: Font,
    text_size: Pixels,
    line_height: LineHeight,
    wrapping: Wrapping,
    hint_factor: Option<f32>,
}

struct MeasureCache {
    key: MeasureKey,
    line_tops: Vec<f32>,
    /// Effective hint factor used to convert physical layout heights and
    /// scroll offsets into logical pixels.
    hint_factor: f32,
}

impl MeasureCache {
    fn height(&self) -> f32 {
        self.line_tops.last().copied().unwrap_or(0.0)
    }

    /// Current vertical scroll offset of the editor in logical pixels, using
    /// fully laid-out line offsets from the measurement paragraph.
    fn scroll_y(&self, editor: &RawEditor) -> f32 {
        let scroll = editor.buffer().scroll();
        let top = self
            .line_tops
            .get(scroll.line)
            .copied()
            .unwrap_or(self.height());
        top + scroll.vertical / self.hint_factor
    }
}

struct ViewState {
    editor: editor::State,
    scrollbar_grab: Option<f32>,
    scrollbar_lines_rest: f32,
    scrollbar_visible: bool,
    scrollbar_hovered: bool,
    measure: RefCell<Option<MeasureCache>>,
    buffer_id: u64,
}

impl ViewState {
    fn new(buffer_id: u64) -> Self {
        Self {
            editor: editor::State::new(),
            scrollbar_grab: None,
            scrollbar_lines_rest: 0.0,
            scrollbar_visible: false,
            scrollbar_hovered: false,
            measure: RefCell::new(None),
            buffer_id,
        }
    }
}

fn effective_hint_factor(text_size: Pixels, hint_factor: Option<f32>) -> f32 {
    iced::advanced::graphics::text::hint_factor(text_size, hint_factor).unwrap_or(1.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ScrollbarGeometry {
    track: Rectangle,
    thumb: Rectangle,
    hit: Rectangle,
    max_scroll: f32,
    scroll_y: f32,
}

/// Compute scrollbar geometry; `None` when content fits in the viewport.
fn scrollbar_geometry(
    bounds: Rectangle,
    padding: Padding,
    content_height: f32,
    viewport_height: f32,
    scroll_y: f32,
) -> Option<ScrollbarGeometry> {
    let max_scroll = content_height - viewport_height;
    if max_scroll <= SB_EPSILON || viewport_height <= 0.0 {
        return None;
    }

    let inner_right = bounds.x + bounds.width - padding.right;
    let track = Rectangle {
        x: inner_right - SB_MARGIN - SB_WIDTH,
        y: bounds.y + padding.top,
        width: SB_WIDTH,
        height: viewport_height,
    };
    let thumb_height = (track.height * (viewport_height / content_height))
        .max(SB_MIN_THUMB)
        .min(track.height);
    let travel = (track.height - thumb_height).max(0.0);
    let ratio = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let thumb = Rectangle {
        y: track.y + travel * ratio,
        height: thumb_height,
        ..track
    };
    let hit = Rectangle {
        x: track.x - SB_MARGIN,
        width: track.width + SB_MARGIN * 2.0,
        ..track
    };
    Some(ScrollbarGeometry {
        track,
        thumb,
        hit,
        max_scroll,
        scroll_y,
    })
}

/// Cumulative logical-pixel top offsets of each logical line; last is total height.
fn line_tops_from_buffer(buffer: &MeasureBuffer, hint: f32) -> Vec<f32> {
    let base = buffer.metrics().line_height;
    let mut tops = Vec::with_capacity(buffer.lines.len() + 1);
    let mut acc = 0.0;
    tops.push(0.0);
    for line in &buffer.lines {
        let height = line
            .layout_opt()
            .map(|layout| layout.iter().map(|v| v.line_height(base)).sum::<f32>())
            .unwrap_or(base);
        acc += height;
        tops.push(acc / hint);
    }
    tops
}

fn measure_line_tops(paragraph: &MeasureParagraph, hint: f32) -> Vec<f32> {
    line_tops_from_buffer(paragraph.buffer(), hint)
}

/// Whether the editor buffer was laid out with the same parameters as `key`
/// and every one of its lines has a layout available.
fn editor_layout_matches(editor: &RawEditor, key: &MeasureKey, hint_factor: f32) -> bool {
    (editor.bounds().width - key.text_width).abs() < 0.01
        && editor.font() == key.font
        && editor.text_size() == key.text_size
        && editor.line_height().to_absolute(editor.text_size())
            == key.line_height.to_absolute(key.text_size)
        && editor.hint_factor().unwrap_or(1.0) == hint_factor
        && editor
            .buffer()
            .lines
            .iter()
            .all(|line| line.layout_opt().is_some())
}

/// Height of one line in logical pixels (matching scroll offset units).
fn logical_line_height(editor: &RawEditor) -> f32 {
    editor.buffer().metrics().line_height / editor.hint_factor().unwrap_or(1.0)
}

/// Scroll offset in pixels mapped from a thumb position grabbed `grab` pixels
/// below the thumb's top edge; `None` when the thumb fills the track.
fn target_scroll_from_pointer(
    track: Rectangle,
    thumb_height: f32,
    pointer_y: f32,
    grab: f32,
    max_scroll: f32,
) -> Option<f32> {
    let travel = (track.height - thumb_height).max(0.0);
    if travel <= 0.0 {
        return None;
    }
    let top = (pointer_y - grab).clamp(track.y, track.y + travel);
    Some(((top - track.y) / travel).clamp(0.0, 1.0) * max_scroll.max(0.0))
}

/// Convert a pixel delta into whole lines to scroll, carrying the fractional
/// remainder so slow drags do not lose movement.
fn line_delta(delta_px: f32, line_height: f32, rest: f32) -> (i32, f32) {
    let total = delta_px / line_height.max(1.0) + rest;
    let lines = total.round() as i32;
    (lines, total - lines as f32)
}

fn rail_status(hovered: bool, dragged: bool) -> scrollable::Status {
    match (hovered, dragged) {
        (_, true) => scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged: false,
            is_vertical_scrollbar_dragged: true,
            is_horizontal_scrollbar_disabled: false,
            is_vertical_scrollbar_disabled: false,
        },
        (true, false) => scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered: false,
            is_vertical_scrollbar_hovered: true,
            is_horizontal_scrollbar_disabled: false,
            is_vertical_scrollbar_disabled: false,
        },
        (false, false) => scrollable::Status::Active {
            is_horizontal_scrollbar_disabled: false,
            is_vertical_scrollbar_disabled: false,
        },
    }
}

/// Multi-line editor view with native editing behavior and an optional scrollbar.
pub struct EditorView<'a, Message> {
    content: &'a RefCell<EditorBuffer>,
    on_edit: Box<dyn Fn(text_editor::Action) -> Message + 'a>,
    placeholder: Option<text::Fragment<'a>>,
    font: Option<Font>,
    width: Length,
    height: Length,
    style: EditorStyleFn<'a>,
    key_binding: Option<EditorKeyBindingFn<'a, Message>>,
    scrollbar: bool,
    last_status: Option<text_editor::Status>,
}

impl<'a, Message> EditorView<'a, Message> {
    pub fn new(
        content: &'a RefCell<EditorBuffer>,
        on_edit: impl Fn(text_editor::Action) -> Message + 'a,
    ) -> Self {
        Self {
            content,
            on_edit: Box::new(on_edit),
            placeholder: None,
            font: None,
            width: Length::Fill,
            height: Length::Fit,
            style: Box::new(text_editor::default),
            key_binding: None,
            scrollbar: false,
            last_status: None,
        }
    }

    /// Sets the height of the editor.
    #[must_use]
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets the placeholder text.
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl text::IntoFragment<'a>) -> Self {
        self.placeholder = Some(placeholder.into_fragment());
        self
    }

    /// Sets the font of the editor.
    #[must_use]
    pub fn font(mut self, font: impl Into<Font>) -> Self {
        self.font = Some(font.into());
        self
    }

    /// Enables a vertical scrollbar when content overflows.
    #[must_use]
    pub fn scrollbar(mut self, enabled: bool) -> Self {
        self.scrollbar = enabled;
        self
    }

    /// Sets the style function of the editor.
    #[must_use]
    pub fn style(
        mut self,
        style: impl Fn(&Theme, text_editor::Status) -> text_editor::Style + 'a,
    ) -> Self {
        self.style = Box::new(style);
        self
    }

    pub fn key_binding(
        mut self,
        key_binding: impl Fn(text_editor::KeyPress) -> Option<text_editor::Binding<Message>> + 'a,
    ) -> Self {
        self.key_binding = Some(Box::new(key_binding));
        self
    }

    fn text_inner_rect(&self, bounds: Rectangle, scrollbar_visible: bool) -> Rectangle {
        let padding = Padding::new(EDITOR_PADDING);
        let inner = bounds.shrink(padding);
        let gutter = if self.scrollbar && scrollbar_visible {
            SB_RESERVED
        } else {
            0.0
        };
        Rectangle::new(
            inner.position(),
            Size::new((inner.width - gutter).max(0.0), inner.height),
        )
    }

    /// Measures via an unbounded paragraph so every logical line is laid out;
    /// cached by buffer identity, text revision, and layout parameters. When
    /// the editor itself has already laid out every line (the common fitting-
    /// content case), its layouts are reused to avoid reshaping the document.
    fn measure<'s>(
        &self,
        state: &'s ViewState,
        renderer: &iced::Renderer,
        text_width: f32,
    ) -> Ref<'s, MeasureCache> {
        let content_ref = self.content.borrow();
        let key = MeasureKey {
            buffer_id: content_ref.id,
            revision: content_ref.revision,
            text_width,
            font: self.font.unwrap_or_else(|| renderer.font()),
            text_size: renderer.text_size(),
            line_height: renderer.line_height(),
            wrapping: Wrapping::default(),
            hint_factor: renderer.hint_factor(),
        };
        drop(content_ref);

        if !state
            .measure
            .borrow()
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            let hint_factor = effective_hint_factor(key.text_size, key.hint_factor);
            let line_tops = {
                let content = self.content.borrow();
                let editor = &content.editor;
                if editor_layout_matches(editor, &key, hint_factor) {
                    line_tops_from_buffer(editor.buffer(), hint_factor)
                } else {
                    let text = editor.text();
                    let paragraph = <MeasureParagraph as text::Paragraph>::with_text(Text {
                        content: text.as_str(),
                        bounds: Size::new(text_width.max(1.0), f32::INFINITY),
                        size: key.text_size,
                        line_height: key.line_height,
                        font: key.font,
                        align_x: text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: key.wrapping,
                        ellipsis: text::Ellipsis::None,
                        hint_factor: key.hint_factor,
                    });
                    measure_line_tops(&paragraph, hint_factor)
                }
            };
            *state.measure.borrow_mut() = Some(MeasureCache {
                key,
                line_tops,
                hint_factor,
            });
        }

        Ref::map(state.measure.borrow(), |c| {
            c.as_ref().expect("measure cache populated above")
        })
    }

    fn compute_scrollbar(
        &self,
        state: &ViewState,
        renderer: &iced::Renderer,
        bounds: Rectangle,
    ) -> Option<ScrollbarGeometry> {
        if !self.scrollbar {
            return None;
        }
        let text_inner = self.text_inner_rect(bounds, state.scrollbar_visible);
        let (content_height, scroll_y) = {
            let cache = self.measure(state, renderer, text_inner.width);
            (
                cache.height(),
                cache.scroll_y(&self.content.borrow().editor),
            )
        };
        scrollbar_geometry(
            bounds,
            Padding::new(EDITOR_PADDING),
            content_height,
            text_inner.height,
            scroll_y,
        )
    }

    /// Scrolls the internal buffer directly. Returns `true` if it moved.
    fn scroll_lines(&self, lines: i32) -> bool {
        if lines == 0 {
            return false;
        }
        let before = self.content.borrow().editor.buffer().scroll();
        self.content
            .borrow_mut()
            .editor
            .perform(text_editor::Action::Scroll { lines });
        let after = self.content.borrow().editor.buffer().scroll();
        before != after
    }

    fn drag_scrollbar_to(
        &self,
        state: &mut ViewState,
        sb: &ScrollbarGeometry,
        pointer_y: f32,
        grab: f32,
    ) {
        let Some(target) =
            target_scroll_from_pointer(sb.track, sb.thumb.height, pointer_y, grab, sb.max_scroll)
        else {
            return;
        };
        let line_height = logical_line_height(&self.content.borrow().editor).max(1.0);
        let (lines, rest) = line_delta(
            target - sb.scroll_y,
            line_height,
            state.scrollbar_lines_rest,
        );
        state.scrollbar_lines_rest = rest;
        let _ = self.scroll_lines(lines);
    }

    /// Handles scrollbar thumb drags and rail page clicks. Returns `true` if consumed.
    fn handle_scrollbar_event(
        &self,
        state: &mut ViewState,
        sb: Option<&ScrollbarGeometry>,
        event: &Event,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        // End an in-progress drag even if the scrollbar vanished mid-drag.
        if state.scrollbar_grab.is_some() {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    if let Some(sb) = sb {
                        if let Some(pos) = cursor.position()
                            && let Some(grab) = state.scrollbar_grab
                        {
                            self.drag_scrollbar_to(state, sb, pos.y, grab);
                        }
                        shell.request_redraw();
                    } else {
                        state.scrollbar_grab = None;
                        state.scrollbar_lines_rest = 0.0;
                    }
                    shell.capture_event();
                    return true;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.scrollbar_grab = None;
                    state.scrollbar_lines_rest = 0.0;
                    shell.request_redraw();
                    shell.capture_event();
                    return true;
                }
                _ => {}
            }
        }

        let Some(sb) = sb else {
            return false;
        };
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && let Some(pos) = cursor.position()
        {
            if sb.thumb.contains(pos) {
                if sb.thumb.height < sb.track.height {
                    state.scrollbar_grab = Some(pos.y - sb.thumb.y);
                    state.scrollbar_lines_rest = 0.0;
                    shell.request_redraw();
                }
                shell.capture_event();
                return true;
            }
            if sb.hit.contains(pos) {
                let line_h = logical_line_height(&self.content.borrow().editor).max(1.0);
                // Scrolling is pixel-based (`lines * line_height`), so moving
                // by the viewport height works even when logical lines wrap.
                let page_lines = (sb.track.height / line_h).round().max(1.0) as i32;
                let lines = if pos.y < sb.thumb.y {
                    -page_lines
                } else {
                    page_lines
                };
                let _ = self.scroll_lines(lines);
                state.scrollbar_lines_rest = 0.0;
                shell.request_redraw();
                shell.capture_event();
                return true;
            }
        }
        false
    }

    fn apply_update(&self, update: editor::Update<Message>, shell: &mut Shell<'_, Message>) {
        match update {
            // Wheel scrolls arrive through `editor::State` (reusing its delta
            // conversion and partial-scroll carry); apply them locally instead
            // of publishing to App so focus guards and undo stacks are untouched.
            editor::Update::Action(text_editor::Action::Scroll { lines }) => {
                // Always consume wheel scrolls, even when clamped or still
                // accumulating a sub-line delta, so the parent scrollable does
                // not scroll as well.
                let moved = self.scroll_lines(lines);
                shell.capture_event();
                if moved {
                    shell.request_redraw();
                }
            }
            editor::Update::Action(action) => {
                shell.publish((self.on_edit)(action));
                shell.capture_event();
            }
            editor::Update::Release => {}
            editor::Update::Custom(message) => {
                shell.publish(message);
                shell.capture_event();
            }
            editor::Update::Sequence(updates) => {
                for update in updates {
                    self.apply_update(update, shell);
                }
            }
            editor::Update::Copy(content) => {
                shell.write_clipboard(clipboard::Content::Text(content));
                shell.capture_event();
            }
            editor::Update::Paste => {
                shell.read_clipboard(clipboard::Kind::Text);
                shell.capture_event();
            }
            editor::Update::RedrawAt(at) => {
                shell.request_redraw_at(at);
            }
            editor::Update::Focus | editor::Update::Unfocus | editor::Update::InputMethod => {
                shell.request_redraw();
            }
        }
    }
}

impl<Message> widget::Meta for EditorView<'_, Message> {}

impl<'a, Message: 'a> Widget<Message, Theme, iced::Renderer> for EditorView<'a, Message> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<ViewState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(ViewState::new(self.content.borrow().id))
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        let buffer_id = self.content.borrow().id;
        let state = tree.state.downcast_mut::<ViewState>();
        if state.buffer_id != buffer_id {
            // A different text buffer now occupies this widget slot; avoid
            // carrying focus, drag state, or cached measurements across it.
            *state = ViewState::new(buffer_id);
        }
        let padding = Padding::new(EDITOR_PADDING);
        let mut show = self.scrollbar && state.scrollbar_visible;

        // Two passes suffice: reserving the gutter can only increase text
        // height, and releasing it can only decrease it.
        for _ in 0..2 {
            let outer = limits.width(self.width).height(self.height).shrink(padding);
            let gutter = if show { SB_RESERVED } else { 0.0 };
            let editor_size = Size::new(
                (outer.bounds().width - gutter).max(1.0),
                outer.bounds().height,
            );
            let min_bounds = {
                let mut inner = self.content.borrow_mut();
                inner.editor.update(
                    editor_size,
                    self.font.unwrap_or_else(|| renderer.font()),
                    renderer.text_size(),
                    renderer.line_height(),
                    Wrapping::default(),
                    text::Alignment::Default,
                    renderer.hint_factor(),
                    &mut PlainText,
                );
                inner.editor.min_bounds()
            };

            let resolved = outer.resolve(self.width, self.height, min_bounds);
            tree.size = resolved.expand(padding);

            if !self.scrollbar {
                state.scrollbar_visible = false;
                break;
            }

            let next_show = {
                let cache = self.measure(state, renderer, editor_size.width);
                cache.height() > resolved.height + SB_EPSILON
            };
            state.scrollbar_visible = next_show;
            if next_show == show {
                break;
            }
            show = next_show;
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<ViewState>();
        let bounds = layout.bounds();
        let padding = Padding::new(EDITOR_PADDING);
        let is_redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));

        if matches!(event, Event::Window(window::Event::Unfocused)) {
            state.scrollbar_grab = None;
            state.scrollbar_lines_rest = 0.0;
        }

        let sb = self.compute_scrollbar(state, renderer, bounds);
        if self.handle_scrollbar_event(state, sb.as_ref(), event, cursor, shell) {
            return;
        }

        let scrollbar_hovered = sb.as_ref().is_some_and(|sb| cursor.is_over(sb.hit));
        if state.scrollbar_hovered != scrollbar_hovered {
            state.scrollbar_hovered = scrollbar_hovered;
            shell.request_redraw();
        }

        // Scope the immutable buffer borrow before `apply_update`, which may
        // borrow the buffer mutably for local scroll actions.
        let update = {
            let content_ref = self.content.borrow();
            state.editor.update(
                &content_ref.editor,
                event,
                bounds,
                padding,
                cursor,
                self.key_binding
                    .as_deref()
                    .unwrap_or(&text_editor::Binding::from_key_press as _),
            )
        };
        if let Some(update) = update {
            self.apply_update(update, shell);
        }

        let status = {
            let is_hovered = cursor.is_over(bounds);
            if state.editor.is_focused() {
                text_editor::Status::Focused { is_hovered }
            } else if is_hovered {
                text_editor::Status::Hovered
            } else {
                text_editor::Status::Active
            }
        };

        if is_redraw {
            self.last_status = Some(status);
            let content_ref = self.content.borrow();
            shell.request_input_method(
                &state
                    .editor
                    .input_method(&content_ref.editor, bounds.shrink(padding).position()),
            );
        } else if self
            .last_status
            .is_some_and(|last_status| status != last_status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _defaults: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<ViewState>();
        let bounds = layout.bounds();
        let sb = self.compute_scrollbar(state, renderer, bounds);
        let text_bounds = self.text_inner_rect(bounds, sb.is_some());

        let style = (self.style)(
            theme,
            self.last_status.unwrap_or(text_editor::Status::Active),
        );

        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: style.border,
                ..renderer::Quad::default()
            },
            style.background,
        );

        if let Some(clip) = viewport.intersection(&text_bounds) {
            let content_ref = self.content.borrow();
            if content_ref.editor.is_empty()
                && let Some(placeholder) = &self.placeholder
            {
                renderer.fill_text(
                    Text {
                        content: placeholder.clone().into_owned(),
                        bounds: text_bounds.size(),
                        size: renderer.text_size(),
                        line_height: renderer.line_height(),
                        font: self.font.unwrap_or_else(|| renderer.font()),
                        align_x: text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: Wrapping::default(),
                        ellipsis: text::Ellipsis::None,
                        hint_factor: renderer.hint_factor(),
                    },
                    text_bounds.position(),
                    style.placeholder,
                    clip,
                );
            }

            state.editor.draw(
                &content_ref.editor,
                renderer,
                text_bounds.position(),
                clip,
                editor::Style {
                    value: style.value,
                    selection: style.selection,
                },
            );
        }

        if let Some(sb) = sb {
            let status = rail_status(cursor.is_over(sb.hit), state.scrollbar_grab.is_some());
            let rail = scrollable::default(theme, status).vertical_rail;

            if let Some(background) = rail.background {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: sb.track,
                        border: rail.border,
                        ..renderer::Quad::default()
                    },
                    background,
                );
            }
            renderer.fill_quad(
                renderer::Quad {
                    bounds: sb.thumb,
                    border: rail.scroller.border,
                    ..renderer::Quad::default()
                },
                rail.scroller.background,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<ViewState>();
        if state.scrollbar_grab.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if self
            .compute_scrollbar(state, renderer, layout.bounds())
            .is_some_and(|sb| cursor.is_over(sb.hit))
        {
            return mouse::Interaction::Grab;
        }

        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let state = tree.state.downcast_mut::<ViewState>();
        operation.focusable(None, layout.bounds(), &mut state.editor);
        operation.text_input(None, layout.bounds(), &mut self.content.borrow_mut().editor);
    }
}
