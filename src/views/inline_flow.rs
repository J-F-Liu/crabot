//! Baseline-aligned wrapping layout for Markdown text and inline formulas.

use std::any::Any;
use std::borrow::Cow;
use std::ops::Range;

use iced::advanced::graphics::text::Paragraph as GraphicsParagraph;
use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::text::{
    Alignment as TextAlignment, Ellipsis, Fragment, Paragraph as _, Shaping, Target,
    Text as TextSpec,
};
use iced::advanced::widget::operation::{
    Focusable, Operation, Outcome, Scrollable, Text, TextInput,
};
use iced::advanced::widget::text::draw as draw_text;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::widget::{Meta, Widget};
use iced::advanced::{Renderer as _, Shell, overlay, renderer};
use iced::border::Radius;
use iced::widget::Id;
use iced::widget::markdown;
use iced::widget::text::{LineHeight, Span, Style as TextStyle, Wrapping};
use iced::{
    Border, Color, Element, Event, Font, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    alignment,
};

type StyledSpan = Span<'static, markdown::Uri>;
type LinkUri = markdown::Uri;

/// One logical item in the wrapping layout. Text runs are shaped whole and only
/// split into laid-out line slices, avoiding one widget per word.
#[derive(Debug, Clone)]
pub(crate) enum FlowKind {
    Text {
        spans: Vec<StyledSpan>,
        size: iced::Pixels,
        line_height: LineHeight,
    },
    Formula {
        width: f32,
        height: f32,
        baseline: f32,
    },
    Break,
}

pub(crate) struct FlowItem {
    pub content: Element<'static, crate::CenterPaneEvent>,
    pub kind: FlowKind,
    /// Logical text (formulas use delimited TeX source).
    pub text: String,
}

/// Lays out inline items left-to-right with wrapping.
pub(crate) struct InlineFlow {
    items: Vec<FlowItem>,
    blank_line_height: f32,
    text_style: fn(&Theme) -> TextStyle,
}

impl InlineFlow {
    pub(crate) fn new(
        items: Vec<FlowItem>,
        blank_line_height: f32,
        text_style: fn(&Theme) -> TextStyle,
    ) -> Self {
        Self {
            items,
            blank_line_height,
            text_style,
        }
    }
}

struct TextSlice {
    paragraph: GraphicsParagraph,
    spans: Vec<StyledSpan>,
    /// Widget-local top-left and paragraph size.
    pos: Point,
    size: Size,
    size_px: iced::Pixels,
    line_height: LineHeight,
    /// Widget-local line bounds `(top, bottom)`.
    line: (f32, f32),
}

enum Placed {
    Slice(usize),
    Formula {
        index: usize,
        bounds: Rectangle,
        line: (f32, f32),
    },
    /// Soft line-wrap boundary.
    Space,
    Break,
}

#[derive(Default)]
struct FlowState {
    slices: Vec<TextSlice>,
    placed: Vec<Placed>,
    /// Widget-local bounds and line bounds of placed formula children, by item index.
    formula_boxes: Vec<Option<(Rectangle, (f32, f32))>>,
    selected: Vec<bool>,
    hovered_link: Option<LinkUri>,
    pressed_link: Option<LinkUri>,
}

#[derive(Debug, Clone)]
struct Unit {
    item: usize,
    /// Byte range within the item's concatenated text; `None` for formulas/breaks.
    range: Option<Range<usize>>,
    width: f32,
    is_space: bool,
    is_break: bool,
    can_break_before: bool,
}

struct TextLine {
    units: Vec<usize>,
    hard: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Cjk,
    CjkPunctuation,
}

fn char_class(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if is_cjk_punctuation(ch) {
        CharClass::CjkPunctuation
    } else if is_cjk(ch) {
        CharClass::Cjk
    } else {
        CharClass::Word
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{2E80}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2FA1F}'
    )
}

fn is_cjk_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '\u{3001}'..='\u{3003}'
            | '\u{3008}'..='\u{301F}'
            | '\u{FF01}'..='\u{FF0F}'
            | '\u{FF1A}'..='\u{FF20}'
            | '\u{FF3B}'..='\u{FF40}'
            | '\u{FF5B}'..='\u{FF65}'
    )
}

/// Splits `text` into word/space/CJK wrap units without creating widgets.
/// Returns `(range, is_space, can_break_before)` tuples.
fn text_unit_ranges(text: &str) -> Vec<(Range<usize>, bool, bool)> {
    const CJK_GROUP_CHARS: usize = 4;
    let mut out: Vec<(Range<usize>, bool, bool)> = Vec::new();
    let mut pos = 0;

    while pos < text.len() {
        let start = pos;
        let ch = text[pos..].chars().next().expect("pos is in bounds");
        pos += ch.len_utf8();
        match char_class(ch) {
            CharClass::Space => {
                while pos < text.len() {
                    let next = text[pos..].chars().next().expect("pos is in bounds");
                    if char_class(next) != CharClass::Space {
                        break;
                    }
                    pos += next.len_utf8();
                }
                out.push((start..pos, true, false));
            }
            CharClass::Word => {
                while pos < text.len() {
                    let next = text[pos..].chars().next().expect("pos is in bounds");
                    if char_class(next) != CharClass::Word {
                        break;
                    }
                    pos += next.len_utf8();
                }
                out.push((start..pos, false, true));
            }
            CharClass::Cjk => {
                let mut count = 1;
                while pos < text.len() && count < CJK_GROUP_CHARS {
                    let next = text[pos..].chars().next().expect("pos is in bounds");
                    if char_class(next) != CharClass::Cjk {
                        break;
                    }
                    pos += next.len_utf8();
                    count += 1;
                }
                out.push((start..pos, false, true));
            }
            CharClass::CjkPunctuation => {
                if let Some((range, false, _)) = out.last_mut() {
                    range.end = pos;
                } else {
                    out.push((start..pos, false, false));
                }
            }
        }
    }
    out
}

fn slice_spans(spans: &[StyledSpan], range: Range<usize>) -> Vec<StyledSpan> {
    let mut out = Vec::new();
    let mut offset = 0;
    for span in spans {
        let text = span.text.as_ref();
        let end = offset + text.len();
        let start_in = range.start.max(offset);
        let end_in = range.end.min(end);
        if start_in < end_in {
            out.push(crate::views::search_highlight::span_slice(
                span,
                &text[start_in - offset..end_in - offset],
            ));
        }
        offset = end;
    }
    out
}

fn paragraph_with_spans(
    spans: &[StyledSpan],
    size: iced::Pixels,
    line_height: LineHeight,
    wrapping: Wrapping,
    max_width: f32,
) -> GraphicsParagraph {
    <GraphicsParagraph as iced::advanced::text::Paragraph>::with_spans(TextSpec {
        content: spans,
        bounds: Size::new(max_width, f32::INFINITY),
        size,
        line_height,
        font: Font::DEFAULT,
        align_x: TextAlignment::Left,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping,
        ellipsis: Ellipsis::None,
        hint_factor: None,
    })
}

fn paragraph_baseline(paragraph: &GraphicsParagraph) -> f32 {
    paragraph
        .buffer()
        .layout_runs()
        .next()
        .map_or(0.0, |run| run.line_y)
}

impl Meta for InlineFlow {}

impl Widget<crate::CenterPaneEvent, Theme, Renderer> for InlineFlow {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<FlowState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(FlowState::default())
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: Length::Fit,
            height: Length::Shrink,
        }
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children_custom(
            &mut self.items,
            |tree, item| tree.diff(&mut item.content),
            |item| Tree::new(&item.content),
        );
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        let max_width = if limits.infinite.width {
            f32::INFINITY
        } else {
            limits.max.width.max(0.0)
        };
        let slice_width = if max_width.is_finite() {
            max_width
        } else {
            f32::INFINITY
        };

        let mut units = Vec::new();
        let mut formula_metrics: Vec<Option<(f32, f32, f32)>> = vec![None; self.items.len()];

        for (index, (item, child_tree)) in self
            .items
            .iter_mut()
            .zip(tree.children.iter_mut())
            .enumerate()
        {
            child_tree.translation = Vector::ZERO;
            match &item.kind {
                FlowKind::Break => {
                    child_tree.size = Size::ZERO;
                    units.push(Unit {
                        item: index,
                        range: None,
                        width: 0.0,
                        is_space: false,
                        is_break: true,
                        can_break_before: false,
                    });
                }
                FlowKind::Text {
                    spans,
                    size,
                    line_height,
                } => {
                    child_tree.size = Size::ZERO;
                    let text: String = spans.iter().map(|span| span.text.as_ref()).collect();
                    if text.is_empty() {
                        continue;
                    }
                    let paragraph = paragraph_with_spans(
                        spans,
                        *size,
                        *line_height,
                        Wrapping::None,
                        f32::INFINITY,
                    );
                    let full_width = paragraph.min_bounds().width;
                    let mut glyphs: Vec<(usize, usize, f32, f32)> = paragraph
                        .buffer()
                        .layout_runs()
                        .next()
                        .into_iter()
                        .flat_map(|run| run.glyphs.iter())
                        .map(|g| (g.start, g.end, g.x, g.x + g.w))
                        .collect();
                    glyphs.sort_by_key(|g| g.0);
                    let mut glyph_index = 0usize;

                    for (range, is_space, can_break_before) in text_unit_ranges(&text) {
                        while glyph_index < glyphs.len() && glyphs[glyph_index].1 <= range.start {
                            glyph_index += 1;
                        }
                        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
                        let mut cursor = glyph_index;
                        while cursor < glyphs.len() && glyphs[cursor].0 < range.end {
                            let (start, end, x0, x1) = glyphs[cursor];
                            if end > range.start && start < range.end {
                                min_x = min_x.min(x0);
                                max_x = max_x.max(x1);
                            }
                            cursor += 1;
                        }
                        let width = if min_x.is_finite() && max_x >= min_x {
                            max_x - min_x
                        } else {
                            full_width
                        };
                        units.push(Unit {
                            item: index,
                            range: Some(range),
                            width,
                            is_space,
                            is_break: false,
                            can_break_before,
                        });
                    }
                }
                FlowKind::Formula {
                    width,
                    height,
                    baseline,
                } => {
                    let scale = if *width > max_width && *width > 0.0 {
                        max_width / width
                    } else {
                        1.0
                    };
                    let width = (width * scale).max(0.0);
                    let height = (height * scale).max(0.0);
                    let baseline = (baseline * scale).clamp(0.0, height);
                    let exact =
                        layout::Limits::new(Size::new(width, height), Size::new(width, height));
                    item.content.layout(child_tree, renderer, &exact);
                    formula_metrics[index] = Some((width, height, baseline));
                    units.push(Unit {
                        item: index,
                        range: None,
                        width,
                        is_space: false,
                        is_break: false,
                        can_break_before: true,
                    });
                }
            }
        }

        let lines = build_lines(&units, max_width);

        let mut y = 0.0f32;
        let mut content_width = 0.0f32;
        let mut slices: Vec<TextSlice> = Vec::new();
        let mut placed: Vec<Placed> = Vec::new();
        let mut formula_boxes = vec![None; self.items.len()];

        enum Piece {
            Text(usize, Range<usize>),
            Formula(usize),
        }
        enum Built {
            Text {
                paragraph: GraphicsParagraph,
                spans: Vec<StyledSpan>,
                size_px: iced::Pixels,
                line_height: LineHeight,
                size: Size,
                baseline: f32,
            },
            Formula {
                item: usize,
                size: Size,
                baseline: f32,
            },
        }
        impl Built {
            fn width(&self) -> f32 {
                match self {
                    Self::Text { size, .. } | Self::Formula { size, .. } => size.width,
                }
            }
            fn baseline(&self) -> f32 {
                match self {
                    Self::Text { baseline, .. } | Self::Formula { baseline, .. } => *baseline,
                }
            }
            fn descent(&self) -> f32 {
                match self {
                    Self::Text { size, baseline, .. } | Self::Formula { size, baseline, .. } => {
                        (size.height - *baseline).max(0.0)
                    }
                }
            }
        }

        for line in &lines {
            if line.hard {
                placed.push(Placed::Break);
            } else if !placed.is_empty() {
                placed.push(Placed::Space);
            }
            if line.units.is_empty() {
                y += self.blank_line_height;
                continue;
            }

            let mut pieces: Vec<Piece> = Vec::new();
            for &unit_index in &line.units {
                let unit = &units[unit_index];
                if let Some(range) = unit.range.clone() {
                    if let Some(Piece::Text(item, previous)) = pieces.last_mut()
                        && *item == unit.item
                        && previous.end == range.start
                    {
                        previous.end = range.end;
                        continue;
                    }
                    pieces.push(Piece::Text(unit.item, range));
                } else {
                    pieces.push(Piece::Formula(unit.item));
                }
            }

            let mut built = Vec::with_capacity(pieces.len());
            for piece in pieces {
                match piece {
                    Piece::Text(item, range) => {
                        let FlowKind::Text {
                            spans,
                            size,
                            line_height,
                        } = &self.items[item].kind
                        else {
                            continue;
                        };
                        let spans = slice_spans(spans, range);
                        if spans.is_empty() {
                            continue;
                        }
                        let paragraph = paragraph_with_spans(
                            &spans,
                            *size,
                            *line_height,
                            Wrapping::WordOrGlyph,
                            slice_width,
                        );
                        let paragraph_size = paragraph.min_bounds();
                        let baseline = paragraph_baseline(&paragraph);
                        built.push(Built::Text {
                            paragraph,
                            spans,
                            size_px: *size,
                            line_height: *line_height,
                            size: paragraph_size,
                            baseline,
                        });
                    }
                    Piece::Formula(item) => {
                        if let Some((width, height, baseline)) = formula_metrics[item] {
                            built.push(Built::Formula {
                                item,
                                size: Size::new(width, height),
                                baseline,
                            });
                        }
                    }
                }
            }
            if built.is_empty() {
                y += self.blank_line_height;
                continue;
            }

            let max_ascent = built.iter().map(Built::baseline).fold(0.0f32, f32::max);
            let max_descent = built.iter().map(Built::descent).fold(0.0f32, f32::max);
            let line_height = max_ascent + max_descent;
            let line_range = (y, y + line_height);
            let line_top = y;
            let mut line_x = 0.0f32;

            for piece in built {
                let width = piece.width();
                let pos = Point::new(line_x, line_top + max_ascent - piece.baseline());
                match piece {
                    Built::Text {
                        paragraph,
                        spans,
                        size_px,
                        line_height,
                        size,
                        ..
                    } => {
                        let slice_index = slices.len();
                        slices.push(TextSlice {
                            paragraph,
                            spans,
                            pos,
                            size,
                            size_px,
                            line_height,
                            line: line_range,
                        });
                        placed.push(Placed::Slice(slice_index));
                    }
                    Built::Formula { item, size, .. } => {
                        tree.children[item].translation = Vector::new(pos.x, pos.y);
                        let rect = Rectangle::new(pos, size);
                        formula_boxes[item] = Some((rect, line_range));
                        placed.push(Placed::Formula {
                            index: item,
                            bounds: rect,
                            line: line_range,
                        });
                    }
                }
                line_x += width;
            }
            content_width = content_width.max(line_x);
            y += line_height;
        }

        tree.size = limits.resolve(Length::Fit, Length::Shrink, Size::new(content_width, y));
        let state = tree.state.downcast_mut::<FlowState>();
        state.slices = slices;
        state.placed = placed;
        state.formula_boxes = formula_boxes;
        state.selected = vec![false; self.items.len()];
        state.hovered_link = None;
        state.pressed_link = None;
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some(clipped) = layout.bounds().intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<FlowState>();
        let appearance = (self.text_style)(theme);
        let selection_color = <Theme as iced::widget::text::Catalog>::selection(theme);

        for slice in &state.slices {
            let screen_pos = layout.position() + Vector::new(slice.pos.x, slice.pos.y);
            let bounds = Rectangle::new(screen_pos, slice.size);
            if !bounds.intersects(&clipped) {
                continue;
            }
            draw_slice_highlights(slice, renderer, screen_pos);
            draw_text(
                renderer,
                defaults,
                bounds,
                &slice.paragraph,
                appearance,
                selection_color,
                &clipped,
            );
            draw_slice_decorations(
                slice,
                renderer,
                screen_pos,
                appearance.color.unwrap_or(defaults.text_color),
                state.hovered_link.as_ref(),
            );
        }

        for (index, (item, (child_layout, child_tree))) in self
            .items
            .iter()
            .zip(layout.iter(&tree.children))
            .enumerate()
        {
            if state.formula_boxes[index].is_some()
                && matches!(item.kind, FlowKind::Formula { .. })
                && child_layout.bounds().intersects(&clipped)
            {
                item.content.draw(
                    child_tree,
                    renderer,
                    theme,
                    defaults,
                    child_layout,
                    cursor,
                    &clipped,
                );
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<FlowState>();
        operation.container(None, layout.bounds(), viewport);
        operation.traverse(&mut |operation| {
            {
                let mut text = FlowText {
                    items: &self.items,
                    slices: &mut state.slices,
                    placed: &state.placed,
                    selected: &mut state.selected,
                    origin: layout.position(),
                };
                operation.text(None, layout.bounds(), &mut text);
            }
            let mut proxy = NonTextOperation { inner: operation };
            for ((item, (child_layout, child_tree)), is_formula) in self
                .items
                .iter_mut()
                .zip(layout.iter_mut(children))
                .zip(state.formula_boxes.iter().map(Option::is_some))
            {
                if is_formula && matches!(item.kind, FlowKind::Formula { .. }) {
                    item.content
                        .operate(child_tree, child_layout, viewport, renderer, &mut proxy);
                }
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, crate::CenterPaneEvent>,
        viewport: &Rectangle,
    ) {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<FlowState>();
        for ((item, (child_layout, child_tree)), is_formula) in self
            .items
            .iter_mut()
            .zip(layout.iter_mut(children))
            .zip(state.formula_boxes.iter().map(Option::is_some))
        {
            if is_formula && matches!(item.kind, FlowKind::Formula { .. }) {
                item.content.update(
                    child_tree,
                    event,
                    child_layout,
                    cursor,
                    renderer,
                    shell,
                    viewport,
                );
            }
        }

        let slices = &state.slices;
        let link_at = |point: Point| -> Option<LinkUri> {
            for slice in slices {
                let local = Point::new(point.x - slice.pos.x, point.y - slice.pos.y);
                if local.x < 0.0
                    || local.y < 0.0
                    || local.x > slice.size.width
                    || local.y > slice.size.height
                {
                    continue;
                }
                if let Some(span_index) = slice.paragraph.hit_span(local)
                    && let Some(link) = slice.spans.get(span_index).and_then(|s| s.link.clone())
                {
                    return Some(link);
                }
            }
            None
        };
        let origin = layout.position();
        let cursor_local = cursor.position_from(origin);
        let hovered = cursor_local.and_then(&link_at);
        if hovered != state.hovered_link {
            state.hovered_link = hovered;
            shell.request_redraw();
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if !shell.is_event_captured() =>
            {
                state.pressed_link = cursor_local.and_then(&link_at);
                if state.pressed_link.is_some() {
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(pressed) = state.pressed_link.take()
                    && cursor_local.and_then(&link_at).as_ref() == Some(&pressed)
                {
                    shell.publish(crate::CenterPaneEvent::LinkClicked(pressed));
                    shell.capture_event();
                }
            }
            _ => {}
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
        let state = tree.state.downcast_ref::<FlowState>();
        let mut interaction = self
            .items
            .iter()
            .zip(layout.iter(&tree.children))
            .enumerate()
            .filter(|(index, _)| state.formula_boxes[*index].is_some())
            .map(|(_, (item, (child_layout, child_tree)))| {
                item.content
                    .mouse_interaction(child_tree, child_layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default();

        if interaction == mouse::Interaction::None
            && let Some(local) = cursor.position_in(layout.bounds())
        {
            for slice in &state.slices {
                let p = Point::new(local.x - slice.pos.x, local.y - slice.pos.y);
                if p.x >= 0.0
                    && p.y >= 0.0
                    && p.x <= slice.size.width
                    && p.y <= slice.size.height
                    && slice.paragraph.hit_glyph(p)
                {
                    let over_link = slice
                        .paragraph
                        .hit_span(p)
                        .and_then(|i| slice.spans.get(i))
                        .and_then(|s| s.link.as_ref())
                        .is_some();
                    interaction = if over_link {
                        mouse::Interaction::Pointer
                    } else {
                        mouse::Interaction::Text
                    };
                    break;
                }
            }
        }
        interaction
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'b, crate::CenterPaneEvent, Theme, Renderer>> {
        let visible = &tree.state.downcast_ref::<FlowState>().formula_boxes;
        self.items
            .iter_mut()
            .zip(layout.iter_mut(&mut tree.children))
            .zip(visible.iter())
            .filter(|(_, is_visible)| is_visible.is_some())
            .flat_map(|((item, (child_layout, child_tree)), _)| {
                item.content.overlay(
                    child_tree,
                    child_layout,
                    renderer,
                    viewport,
                    translation,
                    window,
                )
            })
            .collect()
    }
}

fn draw_slice_highlights(slice: &TextSlice, renderer: &mut Renderer, screen_pos: Point) {
    let offset = Vector::new(screen_pos.x, screen_pos.y);
    for (index, span) in slice.spans.iter().enumerate() {
        if let Some(highlight) = span.highlight {
            let regions = slice.paragraph.span_bounds(index);
            for (i, bounds) in regions.iter().enumerate() {
                let starts = i == 0;
                let ends = i + 1 == regions.len();
                let left = if starts { span.padding.left } else { 0.0 };
                let right = if ends { span.padding.right } else { 0.0 };
                let bounds = Rectangle::new(
                    bounds.position() - Vector::new(left, span.padding.top),
                    bounds.size() + Size::new(left + right, span.padding.y()),
                ) + offset;
                let radius = Radius {
                    top_left: highlight.border.radius.top_left * f32::from(starts),
                    bottom_left: highlight.border.radius.bottom_left * f32::from(starts),
                    top_right: highlight.border.radius.top_right * f32::from(ends),
                    bottom_right: highlight.border.radius.bottom_right * f32::from(ends),
                };
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: Border {
                            radius,
                            ..highlight.border
                        },
                        ..Default::default()
                    },
                    highlight.background,
                );
            }
        }
    }
}

fn draw_slice_decorations(
    slice: &TextSlice,
    renderer: &mut Renderer,
    screen_pos: Point,
    default_color: Color,
    hovered_link: Option<&LinkUri>,
) {
    let offset = Vector::new(screen_pos.x, screen_pos.y);
    for (index, span) in slice.spans.iter().enumerate() {
        let is_hovered_link = span.link.is_some() && span.link.as_ref() == hovered_link;
        if !(span.underline || span.strikethrough || is_hovered_link) {
            continue;
        }
        let regions = slice.paragraph.span_bounds(index);
        let size = span.size.unwrap_or(slice.size_px);
        let line_height = span
            .line_height
            .unwrap_or(slice.line_height)
            .to_absolute(size);
        let color = span.color.unwrap_or(default_color);
        let baseline = offset + Vector::new(0.0, size.0 + (line_height.0 - size.0) / 2.0);

        if span.underline || is_hovered_link {
            for bounds in &regions {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            bounds.position() + baseline,
                            Size::new(bounds.width, 1.0),
                        ),
                        ..Default::default()
                    },
                    color,
                );
            }
        }
        if span.strikethrough {
            for bounds in &regions {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle::new(
                            bounds.position() + baseline - Vector::new(0.0, size.0 / 2.0),
                            Size::new(bounds.width, 1.0),
                        ),
                        ..Default::default()
                    },
                    color,
                );
            }
        }
    }
}

/// Forwards non-text operations while swallowing text operations.
struct NonTextOperation<'a> {
    inner: &'a mut dyn Operation,
}

impl Operation for NonTextOperation<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        self.inner
            .traverse(&mut |inner| operate(&mut NonTextOperation { inner }));
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle, viewport: &Rectangle) {
        self.inner.container(id, bounds, viewport);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Size,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.inner
            .scrollable(id, bounds, content, translation, state);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        self.inner.focusable(id, bounds, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        self.inner.text_input(id, bounds, state);
    }

    fn text(&mut self, _id: Option<&Id>, _bounds: Rectangle, _state: &mut dyn Text) {}

    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        self.inner.custom(id, bounds, state);
    }

    fn finish(&self) -> Outcome<()> {
        self.inner.finish()
    }
}

struct FlowText<'a> {
    items: &'a [FlowItem],
    slices: &'a mut [TextSlice],
    placed: &'a [Placed],
    selected: &'a mut [bool],
    /// Widget-local origin (`layout.position()`).
    origin: Point,
}

#[derive(Clone, Copy)]
struct Selection {
    start: Point,
    end: Point,
    target: Target,
    collapsed: bool,
}

fn formula_covered(
    selection: Selection,
    bounds: Rectangle,
    start_in: bool,
    end_in: bool,
    line: (f32, f32),
) -> bool {
    let Selection {
        start,
        end,
        target,
        collapsed,
    } = selection;
    let (top, bottom) = line;
    let overlap = |lo: f32, hi: f32| hi > bounds.x && lo < bounds.x + bounds.width;
    if collapsed {
        return match target {
            Target::Character => false,
            Target::Word => start_in && (bounds.x..=bounds.x + bounds.width).contains(&start.x),
            Target::Line => start_in,
        };
    }
    if start_in && end_in {
        overlap(start.x.min(end.x), start.x.max(end.x))
    } else if (start.y < top && end.y > bottom) || (end.y < top && start.y > bottom) {
        true
    } else if start_in || end_in {
        let (inside_x, outside_y) = if start_in {
            (start.x, end.y)
        } else {
            (end.x, start.y)
        };
        if outside_y < top {
            overlap(f32::NEG_INFINITY, inside_x)
        } else {
            overlap(inside_x, f32::INFINITY)
        }
    } else {
        false
    }
}

fn build_lines(units: &[Unit], max_width: f32) -> Vec<TextLine> {
    let mut lines: Vec<TextLine> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut x = 0.0f32;
    let mut hard = false;

    for (unit_index, unit) in units.iter().enumerate() {
        if unit.is_break {
            lines.push(TextLine {
                units: std::mem::take(&mut current),
                hard,
            });
            x = 0.0;
            hard = true;
            continue;
        }
        if unit.is_space {
            if !current.is_empty() && x + unit.width <= max_width {
                current.push(unit_index);
                x += unit.width;
            }
            continue;
        }
        if x > 0.0 && x + unit.width > max_width && unit.can_break_before {
            lines.push(TextLine {
                units: std::mem::take(&mut current),
                hard,
            });
            x = 0.0;
            hard = false;
        }
        current.push(unit_index);
        x += unit.width;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(TextLine {
            units: current,
            hard,
        });
    }
    lines
}

/// Selects from an explicit anchor so cosmic-text's cached `last_click` cannot
/// reuse a point from an earlier gesture or another line slice.
fn select_range(paragraph: &mut GraphicsParagraph, start: Point, end: Point, target: Target) {
    if start != end {
        paragraph.select(start, start, Target::Character);
    }
    paragraph.select(start, end, target);
}

impl Text for FlowText<'_> {
    fn text(&self) -> Fragment<'_> {
        Cow::Owned(self.items.iter().map(|item| item.text.as_str()).collect())
    }

    fn select(&mut self, start: Point, end: Point, target: Target) {
        let start = start - Vector::new(self.origin.x, self.origin.y);
        let end = end - Vector::new(self.origin.x, self.origin.y);
        self.selected.fill(false);

        for slice in self.slices.iter_mut() {
            let (top, bottom) = slice.line;
            let pos = slice.pos;
            let width = slice.size.width;
            let start_in = start.y >= top && start.y <= bottom;
            let end_in = end.y >= top && end.y <= bottom;

            if start_in && end_in {
                if target != Target::Character && (start.x < pos.x || start.x > pos.x + width) {
                    slice.paragraph.deselect();
                    continue;
                }
                slice.paragraph.select(
                    Point::new(start.x - pos.x, start.y - pos.y),
                    Point::new(end.x - pos.x, end.y - pos.y),
                    target,
                );
            } else if (start.y < top && end.y > bottom) || (end.y < top && start.y > bottom) {
                slice.paragraph.select_all();
            } else if start_in || end_in {
                let local_top = top - pos.y;
                let local_bottom = bottom - pos.y;
                let mid_y = (local_top + local_bottom) / 2.0;
                let local = |p: Point, inside: bool| {
                    if inside {
                        Point::new(p.x - pos.x, mid_y)
                    } else if p.y < top {
                        Point::new(-1.0, mid_y)
                    } else {
                        Point::new(width + 1.0, mid_y)
                    }
                };
                select_range(
                    &mut slice.paragraph,
                    local(start, start_in),
                    local(end, end_in),
                    target,
                );
            } else {
                slice.paragraph.deselect();
            }
        }

        let selection = Selection {
            start,
            end,
            target,
            collapsed: start == end,
        };
        for entry in self.placed {
            if let Placed::Formula {
                index,
                bounds,
                line,
            } = *entry
            {
                let start_in = start.y >= line.0 && start.y <= line.1;
                let end_in = end.y >= line.0 && end.y <= line.1;
                if formula_covered(selection, bounds, start_in, end_in, line)
                    && let Some(flag) = self.selected.get_mut(index)
                {
                    *flag = true;
                }
            }
        }
    }

    fn select_all(&mut self) {
        for slice in self.slices.iter_mut() {
            slice.paragraph.select_all();
        }
        self.selected.fill(false);
        for entry in self.placed {
            if let Placed::Formula { index, .. } = *entry
                && let Some(flag) = self.selected.get_mut(index)
            {
                *flag = true;
            }
        }
    }

    fn deselect(&mut self) {
        for slice in self.slices.iter_mut() {
            slice.paragraph.deselect();
        }
        self.selected.fill(false);
    }

    fn copy(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut pending_sep = String::new();
        let mut has_text = false;

        for entry in self.placed {
            match entry {
                Placed::Break => {
                    if has_text {
                        while pending_sep.ends_with(' ') {
                            pending_sep.pop();
                        }
                        pending_sep.push('\n');
                    }
                }
                Placed::Space => {
                    if has_text && !pending_sep.ends_with('\n') && !pending_sep.ends_with(' ') {
                        pending_sep.push(' ');
                    }
                }
                Placed::Slice(index) => {
                    let text = self
                        .slices
                        .get_mut(*index)
                        .and_then(|slice| slice.paragraph.copy())
                        .filter(|text| !text.is_empty());
                    if let Some(text) = text {
                        if has_text {
                            out.push_str(&pending_sep);
                        }
                        pending_sep.clear();
                        out.push_str(&text);
                        has_text = true;
                    } else {
                        pending_sep.clear();
                    }
                }
                Placed::Formula { index, .. } => {
                    if self.selected.get(*index).copied().unwrap_or(false) {
                        if has_text {
                            out.push_str(&pending_sep);
                        }
                        pending_sep.clear();
                        out.push_str(&self.items[*index].text);
                        has_text = true;
                    }
                }
            }
        }
        has_text.then_some(out)
    }
}
