use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crabot::chat::{
    Dialog, MarkdownContent, MathFormula, Turn, TurnBody, streaming_tool_ids, tool_items,
};
use crabot::model::ModelConfig;
use crabot::session::{SearchHit, SearchHitKind, Session};
use crabot::user::{AttachmentKind, UserPrompt};
use genai::chat::ChatRole;
use iced::widget::markdown::Viewer as _;
use iced::widget::text::{LineHeight, Rich as RichText, Span, Wrapping};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length, Padding, Point, Rectangle, Size, Task,
    Theme, Vector, Widget,
    advanced::text::IntoFragment,
    advanced::widget::operate,
    advanced::widget::operation::{Operation, Outcome, Scrollable},
    alignment, font, mouse,
    widget::operation::{Animation, scrollable as scrollable_op},
    widget::scrollable::{AbsoluteOffset, Direction, RelativeOffset, Scrollbar},
    widget::{
        self, Space, button, column, container, hover, image, markdown, mouse_area, rich_text, row,
        span, stack, svg, text,
    },
};

use crate::app::session_state::SessionEvent;
use crate::app::{AttachmentPreview, ConversationState, PreviewContent, SessionTab, SourceBody};
use crate::llm::DialogPhase;
use crate::views::search_bar::SearchState;
use crate::widgets::popup_menu::PopupMenu;
use crate::widgets::scoped_scrollable::scrollable;
use crate::widgets::selection_scope::selection_scope;
use crate::{AskRequest, CenterPaneEvent, ConversationEvent};
use crabot::i18n::Lang;

use super::icons;
use super::inline_flow::{FlowItem, FlowKind, InlineFlow};
use super::math as math_render;
use super::search_highlight::{SearchRef, span_slice};
use super::session_tabs::localize_tab_label;
use super::styles::{
    assistant_bubble_style, bordered_bar_style, chip_style, content_box_style, icon_button_style,
    menu_container_style, menu_item_style, pane_center, reasoning_box_style, role_badge_style,
    sel_default, sel_markdown, sel_muted, session_header_style, tool_bubble_style,
    user_bubble_style,
};
use super::theme::{
    CRABOT_DIALOG_RADIUS, color_accent, color_card, color_code_bg, color_code_border,
    color_code_text, color_danger_text, color_muted, color_success, color_surface,
    color_text_strong, color_tool_accent, thin_vertical,
};
use super::tool_message::{
    arg_rows, ask_result_view, bold_font, highlighted_text, result_text, selectable,
};
use super::tool_view;

pub(crate) const MESSAGE_SCROLL: widget::Id = widget::Id::new("messages");
pub(crate) const SEARCH_INPUT: widget::Id = widget::Id::new("search-input");
pub(crate) const ASK_INPUT: widget::Id = widget::Id::new("ask-input");

/// Fraction of the viewport scrolled per page key (leaves 10% overlap for context).
const PAGE_SCROLL_FRACTION: f32 = 0.9;

/// Vertical pixels scrolled per arrow-key press on the message view.
pub(crate) const SCROLL_STEP: f32 = 40.0;

/// Upward nudge so rasterized formula SVGs align with text ink baselines.
const INLINE_FORMULA_RAISE: f32 = 1.0;

/// Tallest a header bar's label grows before it scrolls.
const HEADER_MAX_HEIGHT: f32 = 200.0;

/// Largest inline image preview bounds; the decode budget derives from these.
pub(crate) const PREVIEW_MAX_WIDTH: f32 = 480.0;
pub(crate) const PREVIEW_MAX_HEIGHT: f32 = 360.0;

/// Height a long text preview scrolls within.
const TEXT_PREVIEW_MAX_HEIGHT: f32 = 260.0;

/// Top clearance for a leading code block so hover actions clear its copy chip.
const HOVER_ACTION_PAD: f32 = 32.0;

/// Snap the message scroll to the end; a relative offset keeps it pinned as content grows.
pub(crate) fn scroll_to_end() -> Task<()> {
    scrollable_op::snap_to(
        MESSAGE_SCROLL.clone(),
        RelativeOffset::END,
        Animation::Instant,
    )
}

/// Follow the conversation to the ask controls and focus the answer input.
pub(crate) fn reveal_ask() -> Task<()> {
    scroll_to_end().chain(widget::operation::focus(ASK_INPUT.clone()))
}

/// Snap the message scroll to the start unconditionally.
pub(crate) fn scroll_to_start() -> Task<()> {
    scrollable_op::snap_to(
        MESSAGE_SCROLL.clone(),
        RelativeOffset::START,
        Animation::Instant,
    )
}

/// Scroll the message viewport vertically by `delta_y` pixels (positive = down).
pub(crate) fn scroll_by(delta_y: f32) -> Task<()> {
    scrollable_op::scroll_by(
        MESSAGE_SCROLL.clone(),
        AbsoluteOffset { x: 0.0, y: delta_y },
        Animation::Instant,
    )
}

/// Scroll the message viewport down by one page.
pub(crate) fn scroll_page_down(viewport_height: f32) -> Task<()> {
    scroll_by(viewport_height * PAGE_SCROLL_FRACTION)
}

/// Scroll the message viewport up by one page.
pub(crate) fn scroll_page_up(viewport_height: f32) -> Task<()> {
    scroll_by(-viewport_height * PAGE_SCROLL_FRACTION)
}

/// Measure each turn's content-relative y-offset (index `i` → turn `i`).
pub(crate) fn measure_turn_offsets(turn_ids: Vec<widget::Id>) -> Task<Vec<f32>> {
    struct MeasureAll {
        scrollable_id: widget::Id,
        turn_ids: Vec<widget::Id>, // turn_ids[i] = id for turn i
        scrollable_bounds: Option<Rectangle>,
        offsets: Vec<f32>,
    }

    impl Operation<Vec<f32>> for MeasureAll {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Vec<f32>>)) {
            operate(self);
        }

        fn container(&mut self, id: Option<&widget::Id>, bounds: Rectangle, _viewport: &Rectangle) {
            if let Some(id) = id
                && let Some(idx) = self.turn_ids.iter().position(|tid| tid == id)
                && let Some(sb) = self.scrollable_bounds
            {
                // `bounds` is absolute layout position without scroll translation —
                // iced applies translation separately, so `bounds.y - sb.y` is the
                // content-relative offset that `scroll_to(AbsoluteOffset { y })` expects.
                let y = bounds.y - sb.y;
                if idx >= self.offsets.len() {
                    self.offsets.resize(idx + 1, 0.0);
                }
                self.offsets[idx] = y;
            }
        }

        fn scrollable(
            &mut self,
            id: Option<&widget::Id>,
            bounds: Rectangle,
            _content: Size,
            _translation: Vector,
            _state: &mut dyn Scrollable,
        ) {
            if id == Some(&self.scrollable_id) {
                self.scrollable_bounds = Some(bounds);
            }
        }

        fn finish(&self) -> Outcome<Vec<f32>> {
            Outcome::Some(self.offsets.clone())
        }
    }

    operate(MeasureAll {
        scrollable_id: MESSAGE_SCROLL.clone(),
        turn_ids,
        scrollable_bounds: None,
        offsets: Vec::new(),
    })
}

/// Pin the message viewport to its current visual offset as an absolute one.
///
/// Unlike the stock scrollable operations, this reports completion, so callers
/// can sequence a layout change after the pin with [`Task::then`].
pub(crate) fn pin_scroll() -> Task<()> {
    struct PinScroll;

    impl Operation<()> for PinScroll {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
            operate(self);
        }

        fn scrollable(
            &mut self,
            id: Option<&widget::Id>,
            bounds: Rectangle,
            content: Size,
            translation: Vector,
            state: &mut dyn Scrollable,
        ) {
            if id == Some(&MESSAGE_SCROLL) {
                // `translation` is the current visual offset; store it as absolute.
                state.scroll_to(
                    AbsoluteOffset {
                        x: None,
                        y: Some(translation.y),
                    },
                    Animation::Instant,
                    bounds,
                    content,
                );
            }
        }

        fn finish(&self) -> Outcome<()> {
            // Completion drives the caller's chain; a stock op would never yield.
            Outcome::Some(())
        }
    }

    operate(PinScroll)
}

/// Scroll the message view to an absolute y-offset; `None` scrolls to top.
pub(crate) fn scroll_to(y: Option<f32>) -> Task<()> {
    match y {
        Some(y) => scrollable_op::scroll_to(
            MESSAGE_SCROLL.clone(),
            AbsoluteOffset {
                x: None,
                y: Some(y),
            },
            Animation::Instant,
        ),
        None => scroll_to_start(),
    }
}

// ── dialog styles ─────────────────────────────────────────────────

/// Dialog header title with a localized `Dialog N` fallback.
pub(crate) fn dialog_header_title(dialog: &Dialog, index: usize, lang: Lang) -> String {
    if dialog.title.is_empty() {
        lang.tr("Dialog {}")
            .replacen("{}", &(index + 1).to_string(), 1)
    } else {
        dialog.display_title(index)
    }
}

/// Hover-revealed delete action; its width is reserved when hidden.
fn dialog_delete_action(index: usize, visible: bool) -> Element<'static, CenterPaneEvent> {
    if !visible {
        return Space::new().width(14).height(14).boxed();
    }
    button(icons::svg_icon(icons::TRASH))
        .on_press(CenterPaneEvent::Conversation(
            ConversationEvent::RequestDeleteDialog(index),
        ))
        .padding(0)
        .style(icon_button_style)
        .boxed()
}

fn dialog_container_style(_theme: &Theme) -> container::Style {
    container::Style {
        // Match the center pane so dark themes do not stack an extra card layer.
        background: Some(color_card().into()),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: CRABOT_DIALOG_RADIUS.into(),
        },
        ..container::Style::default()
    }
}

// ── search match styles ───────────────────────────────────────────

/// Style for a turn that matches the search query (not the current match).
fn search_match_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(color_accent().scale_alpha(0.08).into()),
        border: Border {
            color: color_accent().scale_alpha(0.3),
            width: 1.0,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    }
}

/// Style for the currently-focused search match.
fn search_current_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(color_accent().scale_alpha(0.15).into()),
        border: Border {
            color: color_accent(),
            width: 2.0,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    }
}

/// Outline style for a search hit of `kind` at `flat_idx`; none when it doesn't match.
fn search_hit_style(
    state: &SearchState,
    kind: SearchHitKind,
    flat_idx: usize,
) -> fn(&Theme) -> container::Style {
    let is_hit = |h: &SearchHit| h.kind == kind && h.flat_idx == flat_idx;
    if state.results.get(state.current).is_some_and(is_hit) {
        search_current_style
    } else if state.results.iter().any(is_hit) {
        search_match_style
    } else {
        |_| container::Style::default()
    }
}

/// Small work-mode badge pill shown in dialog headers.
fn work_mode_badge<'a>(
    name: &'a str,
    font_scale: f32,
    search: SearchRef<'_>,
) -> Element<'a, CenterPaneEvent> {
    let semibold = Font {
        weight: font::Weight::Semibold,
        ..Font::DEFAULT
    };
    container(highlighted_text(name, search, 11.0 * font_scale, semibold))
        .padding([2, 8])
        .style(|_theme: &Theme| container::Style {
            background: Some(color_accent().scale_alpha(0.12).into()),
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            text_color: Some(color_accent()),
            ..container::Style::default()
        })
        .boxed()
}

/// Small turn-count pill.
fn turn_count_badge(
    count: usize,
    font_scale: f32,
    lang: Lang,
) -> Element<'static, CenterPaneEvent> {
    let label = lang
        .tr(if count == 1 { "{} turn" } else { "{} turns" })
        .replacen("{}", &count.to_string(), 1);
    container(text(label).size(10.0 * font_scale).center())
        .padding([2, 8])
        .style(|_theme: &Theme| container::Style {
            background: Some(color_surface().into()),
            border: Border {
                radius: 10.0.into(),
                ..Default::default()
            },
            text_color: Some(color_muted()),
            ..container::Style::default()
        })
        .boxed()
}

/// Shared context for building turn blocks.
struct TurnView<'a> {
    expanded_turns: &'a HashSet<(usize, usize)>,
    markdown_source_turns: &'a HashSet<(usize, SourceBody)>,
    attachment_previews: &'a HashMap<String, AttachmentPreview>,
    markdown_theme: &'a Theme,
    font_scale: f32,
    /// Active UI language for the fixed labels rendered inside turn blocks.
    lang: Lang,
    /// Active search, if any.
    search: SearchRef<'a>,
}

impl<'a> TurnView<'a> {
    /// Header timestamp — keyword-highlighted when it matches the search query.
    fn timestamp(&self, ts: &'a str) -> Element<'a, CenterPaneEvent> {
        let size = 11.0 * self.font_scale;
        if self.search.is_some_and(|search| search.is_match(ts)) {
            highlighted_text(ts, self.search, size, Font::DEFAULT)
        } else {
            text(ts).size(size).color(color_muted()).boxed()
        }
    }

    /// Whether `md` renders as Markdown for `key`, not plain text or raw source.
    fn renders_markdown(&self, key: (usize, SourceBody), md: Option<&MarkdownContent>) -> bool {
        md.is_some() && !self.markdown_source_turns.contains(&key)
    }

    /// Render `md` as Markdown unless `key` is shown as raw source.
    fn body(
        &self,
        key: (usize, SourceBody),
        md: Option<&'a MarkdownContent>,
        text: &'a str,
        size: f32,
        style: fn(&Theme) -> text::Style,
    ) -> Element<'a, CenterPaneEvent> {
        let show_markdown = self.renders_markdown(key, md);
        let Some(md) = md.filter(|_| show_markdown) else {
            return self.plain_body(text, size, style);
        };
        let body = markdown_element(md, size, self);
        if matches!(md.items().first(), Some(markdown::Item::CodeBlock { .. })) {
            container(body)
                .width(Length::Fill)
                .padding(Padding::new(0.0).top(HOVER_ACTION_PAD))
                .boxed()
        } else {
            body
        }
    }

    /// Source-toggle button for a Markdown body `key`; `None` for plain text.
    fn source_button(
        &self,
        key: (usize, SourceBody),
        md: Option<&MarkdownContent>,
    ) -> Option<Element<'a, CenterPaneEvent>> {
        md.is_some().then(|| {
            let source_shown = self.markdown_source_turns.contains(&key);
            let tip = if source_shown {
                self.lang.tr("Show rendered Markdown")
            } else {
                self.lang.tr("View Markdown source")
            };
            let event = ConversationEvent::SetMarkdownSource(key.0, key.1, !source_shown);
            icons::icon_action(icons::CODE, tip, event)
                .map(CenterPaneEvent::Conversation)
                .boxed()
        })
    }

    /// Selectable plain text styled for a turn body.
    fn plain_body(
        &self,
        text: &'a str,
        size: f32,
        style: fn(&Theme) -> text::Style,
    ) -> Element<'a, CenterPaneEvent> {
        selectable(text, self.search)
            .size(size * self.font_scale)
            .style(style)
            .boxed()
    }
}

// ── turn block builders ────────────────────────────────────────────

/// Colored role badge in a turn header. Tool-name badges highlight search
/// matches; role labels pass `None`. `badge_text` is caller-localized;
/// `style_label` stays English (style key).
fn role_badge<'a>(
    badge_text: impl IntoFragment<'a>,
    style_label: &'static str,
    font_scale: f32,
    search: SearchRef<'_>,
) -> Element<'a, CenterPaneEvent> {
    container(highlighted_text(
        badge_text,
        search,
        12.0 * font_scale,
        bold_font(),
    ))
    .padding([3, 0])
    .style(role_badge_style(style_label))
    .boxed()
}

/// Wrap a turn's content in its role-colored bubble.
fn wrap_bubble<'a>(
    content: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
    style: fn(&Theme) -> container::Style,
) -> Element<'a, CenterPaneEvent> {
    container(content)
        .width(Fill)
        .padding([8, 10])
        .style(style)
        .boxed()
}

/// Tool item header without an expand indicator (pending/streaming/ask items).
fn tool_header_row<'a>(
    badge: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
    status_text: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
    ts_text: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
) -> Element<'a, CenterPaneEvent> {
    row![
        badge,
        status_text,
        Space::new().width(Length::Fill),
        ts_text,
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .boxed()
}

/// Build a Tool turn block — completed (`Tool`) or pending (`Temp`) calls;
/// multiple calls from one response are grouped as stacked sub-items.
fn tool_turn_block<'a>(
    msg: &'a Turn,
    i: usize,
    ctx: &TurnView<'a>,
    streaming_ids: &HashSet<&str>,
) -> Element<'a, CenterPaneEvent> {
    let items = tool_items(msg, streaming_ids);
    if items.is_empty() {
        // No results yet — avoid rendering an empty bubble.
        return Space::new().height(0).boxed();
    }

    let mut elements: Vec<Element<'a, CenterPaneEvent>> = Vec::new();

    for (idx, (name, args, result, ts, streaming)) in items.into_iter().enumerate() {
        if idx > 0 {
            elements.push(Space::new().height(8).boxed());
        }

        // Localize the chrome only; `name` stays raw for search highlighting.
        let badge_label = ctx.lang.tr("Tool - {name}").replacen("{name}", name, 1);
        let badge = role_badge(badge_label, "Tool", ctx.font_scale, ctx.search);
        let completed = result.is_some() && !streaming;

        let (status_icon, status_color) = match (result, streaming) {
            (Some(Ok(_)), false) => ("✓", color_success()),
            (Some(Err(_)), false) => ("✗", color_danger_text()),
            _ => ("⏳", color_muted()),
        };

        let status_text = text(status_icon)
            .size(12.0 * ctx.font_scale)
            .color(status_color)
            .font(if completed {
                Font {
                    weight: font::Weight::Bold,
                    ..Font::DEFAULT
                }
            } else {
                Font::DEFAULT
            });

        let ts_text = ctx.timestamp(ts);

        // Running tool: header + args + live output, no expand/collapse
        // control; the placeholder is replaced by the final result on finish.
        if streaming {
            elements.push(tool_header_row(badge, status_text, ts_text));
            elements.extend(arg_rows(
                tool_view::arg_rows(name, args),
                ctx.font_scale,
                ctx.search,
                ctx.lang,
            ));
            if let Some(Ok(buffer)) = result {
                elements.push(super::tool_message::streaming_result_text(
                    buffer,
                    ctx.font_scale,
                    ctx.lang,
                ));
            }
            continue;
        }

        // Completed ask tool: render question + answer without expand/collapse.
        if tool_view::renders_own_view(name) && completed {
            elements.push(tool_header_row(badge, status_text, ts_text));
            elements.push(
                ask_result_view(args, result.unwrap(), ctx.font_scale, ctx.lang)
                    .map(CenterPaneEvent::Conversation)
                    .boxed(),
            );
            continue;
        }

        let expanded = completed && ctx.expanded_turns.contains(&(i, idx));
        let indicator = if expanded { "▼" } else { "⏵" };

        if completed {
            let header = row![
                badge,
                status_text,
                text(indicator)
                    .size(10.0 * ctx.font_scale)
                    .color(color_tool_accent()),
                Space::new().width(Length::Fill),
                ts_text,
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            elements.push(
                mouse_area(header)
                    .on_press(CenterPaneEvent::Conversation(
                        ConversationEvent::ToggleTurnExpand(i, idx),
                    ))
                    .interaction(mouse::Interaction::Pointer)
                    .boxed(),
            );
        } else {
            elements.push(tool_header_row(badge, status_text, ts_text));
        }

        if expanded {
            elements.extend(arg_rows(
                tool_view::arg_rows(name, args),
                ctx.font_scale,
                ctx.search,
                ctx.lang,
            ));
            elements.push(result_text(
                result.unwrap(),
                ctx.font_scale,
                ctx.search,
                ctx.lang,
            ));
        } else {
            elements.extend(arg_rows(
                tool_view::preview_rows(name, args),
                ctx.font_scale,
                ctx.search,
                ctx.lang,
            ));
        }

        // Any tool that attached a picture can preview it inline.
        if let Some(path) = attached_image_path(result) {
            let preview = ctx.attachment_previews.get(path);
            elements.push(image_toggle(path, preview.is_some(), ctx));
            if let Some(preview) = preview {
                elements.push(attachment_preview_body(preview, ctx));
            }
        }
    }

    wrap_bubble(column(elements).spacing(8).width(Fill), tool_bubble_style)
}

/// Picture path a successful tool result attached, if any.
fn attached_image_path(result: Option<&Result<String, String>>) -> Option<&str> {
    crabot::tools::image_result_path(result?.as_ref().ok()?)
}

/// Clickable row that toggles an inline preview.
fn preview_toggle<'a>(
    icon: &'static str,
    label: Element<'a, CenterPaneEvent>,
    expanded: bool,
    ctx: &TurnView<'a>,
    event: ConversationEvent,
) -> Element<'a, CenterPaneEvent> {
    mouse_area(
        row![
            text(icon).size(13.0 * ctx.font_scale),
            text(if expanded { "▾" } else { "▸" })
                .size(10.0 * ctx.font_scale)
                .color(color_muted()),
            label,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .on_press(CenterPaneEvent::Conversation(event))
    .interaction(mouse::Interaction::Pointer)
    .boxed()
}

/// Clickable row that expands the picture a tool call returned.
fn image_toggle<'a>(
    path: &'a str,
    expanded: bool,
    ctx: &TurnView<'a>,
) -> Element<'a, CenterPaneEvent> {
    let label = ctx
        .lang
        .tr(if expanded { "Hide image" } else { "Show image" });
    preview_toggle(
        "🖼️",
        text(label)
            .size(12.0 * ctx.font_scale)
            .color(color_tool_accent())
            .boxed(),
        expanded,
        ctx,
        ConversationEvent::ToggleAttachmentPreview(path.to_string(), AttachmentKind::Image),
    )
}

type StyledSpan = Span<'static, markdown::Uri>;

/// A contiguous styled text run or a formula extracted from one.
enum TextPart {
    Run(Arc<[StyledSpan]>),
    Formula {
        index: usize,
        color: Option<Color>,
        link: Option<markdown::Uri>,
    },
}

impl TextPart {
    fn formula_index(&self) -> Option<usize> {
        match self {
            Self::Formula { index, .. } => Some(*index),
            Self::Run(_) => None,
        }
    }
}

/// Markdown viewer; `markdown_theme` only styles spans, drawing uses the app theme.
struct CrabotViewer<'a> {
    markdown_theme: &'a Theme,
    content: &'a MarkdownContent,
    lang: Lang,
    /// Active search, if any.
    search: SearchRef<'a>,
}

impl<'a> CrabotViewer<'a> {
    /// Rich text for one Markdown run, search matches highlighted.
    fn text_run(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
    ) -> RichText<'static, markdown::Uri, CenterPaneEvent> {
        let spans = text.spans(settings, self.markdown_theme, self.highlighter());
        let highlighted = self
            .search
            .and_then(|search| search.highlight_markdown(&spans));
        rich_text(highlighted.unwrap_or(spans))
    }

    /// Selectable rich text with the app's markdown selection style.
    fn text_widget(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
        size: impl Into<iced::Pixels>,
    ) -> Element<'a, CenterPaneEvent> {
        let size = size.into();
        let spans = text.spans(settings, self.markdown_theme, self.highlighter());
        let highlighted = self
            .search
            .and_then(|search| search.highlight_markdown(&spans));
        let spans = highlighted.unwrap_or(spans);
        let has_math = spans
            .iter()
            .any(|span| self.content.find_marker(&span.text, 0).is_some());
        if !has_math {
            return styled_run(spans, size, settings.line_height, Wrapping::Word).boxed();
        }

        let parts = self.math_parts(&spans);
        let has_display = parts.iter().any(|part| {
            part.formula_index()
                .is_some_and(|index| self.content.math()[index].display)
        });
        if !has_display {
            let items = self.inline_items(parts, settings, size);
            return inline_flow(items, settings, size);
        }

        let mut blocks: Vec<Element<'static, CenterPaneEvent>> = Vec::new();
        let mut inline: Vec<TextPart> = Vec::new();
        for part in parts {
            if part
                .formula_index()
                .is_some_and(|index| self.content.math()[index].display)
            {
                self.flush_inline_parts(std::mem::take(&mut inline), settings, size, &mut blocks);
                let TextPart::Formula { index, color, link } = part else {
                    unreachable!("display part is a formula");
                };
                blocks.push(self.display_formula_widget(
                    &self.content.math()[index],
                    settings,
                    size,
                    color.unwrap_or_else(color_text_strong),
                    link,
                ));
            } else if !matches!(&part, TextPart::Run(run) if run_is_blank(run)) {
                inline.push(part);
            }
        }
        self.flush_inline_parts(inline, settings, size, &mut blocks);
        column(blocks)
            .spacing(settings.spacing.0)
            .width(Length::Fill)
            .boxed()
    }

    fn math_parts(&self, spans: &[StyledSpan]) -> Vec<TextPart> {
        let mut parts = Vec::new();
        let mut run: Vec<StyledSpan> = Vec::new();
        for span in spans {
            let source = span.text.as_ref();
            let mut cursor = 0;
            while let Some(hit) = self.content.find_marker(source, cursor) {
                if hit.start > cursor {
                    run.push(span_slice(span, &source[cursor..hit.start]));
                }
                if !run.is_empty() {
                    parts.push(TextPart::Run(std::mem::take(&mut run).into()));
                }
                parts.push(TextPart::Formula {
                    index: hit.formula,
                    color: span.color,
                    link: span.link.clone(),
                });
                cursor = hit.end;
            }
            if cursor < source.len() {
                run.push(if cursor == 0 {
                    span.clone()
                } else {
                    span_slice(span, &source[cursor..])
                });
            }
        }
        if !run.is_empty() {
            parts.push(TextPart::Run(run.into()));
        }
        parts
    }

    fn flush_inline_parts(
        &self,
        parts: Vec<TextPart>,
        settings: markdown::Settings,
        size: iced::Pixels,
        blocks: &mut Vec<Element<'static, CenterPaneEvent>>,
    ) {
        let items = self.inline_items(parts, settings, size);
        if !items.is_empty() {
            blocks.push(inline_flow(items, settings, size));
        }
    }

    fn inline_items(
        &self,
        parts: Vec<TextPart>,
        settings: markdown::Settings,
        size: iced::Pixels,
    ) -> Vec<FlowItem> {
        let mut items = Vec::new();
        for part in parts {
            match part {
                TextPart::Run(run) => {
                    append_text_flow_items(run, settings, size, &mut items);
                }
                TextPart::Formula { index, color, link } => {
                    items.push(self.inline_formula_item(
                        &self.content.math()[index],
                        settings,
                        size,
                        color.unwrap_or_else(color_text_strong),
                        link,
                    ));
                }
            }
        }
        items
    }

    fn inline_formula_item(
        &self,
        formula: &MathFormula,
        settings: markdown::Settings,
        size: iced::Pixels,
        color: Color,
        link: Option<markdown::Uri>,
    ) -> FlowItem {
        let text = crabot::math::delimited_source(&formula.source, false);
        if let Some(image) = math_render::formula(&formula.source, false, size.0, color) {
            FlowItem {
                content: formula_with_link(
                    svg(image.handle)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .boxed(),
                    link,
                ),
                kind: FlowKind::Formula {
                    width: image.width,
                    height: image.height,
                    baseline: image.baseline + INLINE_FORMULA_RAISE,
                },
                text,
            }
        } else {
            let mut fallback = span(text.clone()).font(Font::MONOSPACE).color(color);
            if let Some(url) = link {
                fallback = fallback.link(url);
            }
            FlowItem {
                content: Space::new().width(0).height(0).boxed(),
                kind: FlowKind::Text {
                    spans: vec![fallback],
                    size,
                    line_height: settings.line_height,
                },
                text,
            }
        }
    }

    fn display_formula_widget(
        &self,
        formula: &MathFormula,
        settings: markdown::Settings,
        size: iced::Pixels,
        color: Color,
        link: Option<markdown::Uri>,
    ) -> Element<'static, CenterPaneEvent> {
        let body: Element<'static, CenterPaneEvent> =
            if let Some(image) = math_render::formula(&formula.source, true, size.0, color) {
                svg(image.handle)
                    .width(Length::Fixed(image.width))
                    .height(Length::Fixed(image.height))
                    .boxed()
            } else {
                let raw = crabot::math::delimited_source(&formula.source, true);
                formula_fallback_text(raw, size, settings.line_height, color).boxed()
            };
        let body = formula_with_link(body, link);
        container(
            widget::scrollable(container(body).center_x(Length::Fill))
                .direction(Direction::Horizontal(Scrollbar::default())),
        )
        .width(Length::Fill)
        .boxed()
    }
}

fn inline_flow(
    items: Vec<FlowItem>,
    settings: markdown::Settings,
    size: iced::Pixels,
) -> Element<'static, CenterPaneEvent> {
    InlineFlow::new(
        items,
        settings.line_height.to_absolute(size).0,
        sel_markdown,
    )
    .boxed()
}

fn styled_run(
    spans: Arc<[StyledSpan]>,
    size: iced::Pixels,
    line_height: LineHeight,
    wrapping: Wrapping,
) -> RichText<'static, markdown::Uri, CenterPaneEvent> {
    rich_text(spans)
        .on_link_click(CenterPaneEvent::LinkClicked)
        .size(size)
        .line_height(line_height)
        .wrapping(wrapping)
        .selectable(true)
        .style(sel_markdown)
}

fn formula_with_link(
    content: Element<'static, CenterPaneEvent>,
    link: Option<markdown::Uri>,
) -> Element<'static, CenterPaneEvent> {
    match link {
        Some(url) => mouse_area(content)
            .on_press(CenterPaneEvent::LinkClicked(url))
            .interaction(mouse::Interaction::Pointer)
            .boxed(),
        None => content,
    }
}

fn formula_fallback_text(
    raw: String,
    size: iced::Pixels,
    line_height: LineHeight,
    color: Color,
) -> RichText<'static, markdown::Uri, CenterPaneEvent> {
    let spans: Arc<[StyledSpan]> = [span(raw).font(Font::MONOSPACE).color(color)].into();
    styled_run(spans, size, line_height, Wrapping::WordOrGlyph)
}

/// Splits styled spans on hard line breaks (`\n`, `\r\n`, or `\r`), preserving styles.
fn split_spans_on_newlines(spans: &[StyledSpan]) -> Vec<Vec<StyledSpan>> {
    let mut lines: Vec<Vec<StyledSpan>> = vec![Vec::new()];
    for span in spans {
        let text = span.text.as_ref();
        let mut cursor = 0;
        while cursor < text.len() {
            let Some(relative) = text[cursor..].find(['\n', '\r']) else {
                break;
            };
            let newline = cursor + relative;
            if newline > cursor {
                lines
                    .last_mut()
                    .expect("lines is non-empty")
                    .push(span_slice(span, &text[cursor..newline]));
            }
            let mut next = newline + 1;
            if text.as_bytes()[newline] == b'\r' && text.as_bytes().get(next) == Some(&b'\n') {
                next += 1;
            }
            lines.push(Vec::new());
            cursor = next;
        }
        if cursor < text.len() {
            lines
                .last_mut()
                .expect("lines is non-empty")
                .push(span_slice(span, &text[cursor..]));
        }
    }
    lines
}

fn append_text_flow_items(
    run: Arc<[StyledSpan]>,
    settings: markdown::Settings,
    size: iced::Pixels,
    items: &mut Vec<FlowItem>,
) {
    let lines = split_spans_on_newlines(&run);
    let last = lines.len().saturating_sub(1);
    for (index, spans) in lines.into_iter().enumerate() {
        if !spans.is_empty() {
            let text = spans.iter().map(|span| span.text.as_ref()).collect();
            items.push(FlowItem {
                content: Space::new().width(0).height(0).boxed(),
                kind: FlowKind::Text {
                    spans,
                    size,
                    line_height: settings.line_height,
                },
                text,
            });
        }
        if index != last {
            items.push(FlowItem {
                content: Space::new().width(0).height(0).boxed(),
                kind: FlowKind::Break,
                text: "\n".to_owned(),
            });
        }
    }
}

fn run_is_blank(run: &[StyledSpan]) -> bool {
    run.iter().all(|span| span.text.trim().is_empty())
}

impl<'a> markdown::Viewer<'a, CenterPaneEvent, Theme, iced::Renderer> for CrabotViewer<'a> {
    fn theme(&self) -> &Theme {
        self.markdown_theme
    }

    fn highlighter(&self) -> &dyn iced::advanced::text::Highlighter<iced::Code, Theme> {
        <Theme as markdown::Catalog>::highlighter(self.markdown_theme)
    }

    fn on_link_click(url: markdown::Uri) -> CenterPaneEvent {
        CenterPaneEvent::LinkClicked(url)
    }

    fn image(
        &self,
        settings: markdown::Settings,
        _url: &'a markdown::Uri,
        _title: &'a str,
        alt: &markdown::Text,
    ) -> impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a {
        container(self.text_widget(settings, alt, settings.text_size))
            .padding(settings.spacing.0)
            .class(<Theme as markdown::Catalog>::code_block())
    }

    fn code_block(
        &self,
        settings: markdown::Settings,
        _language: Option<&'a str>,
        code: &'a str,
        lines: &'a [markdown::Text],
    ) -> impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a {
        let block = container(
            scrollable(
                column(lines.iter().map(|line| {
                    self.text_run(settings, line)
                        .on_link_click(CenterPaneEvent::LinkClicked)
                        .font(settings.code_block_font)
                        .size(settings.code_block_size)
                        .selectable(true)
                        .style(sel_markdown)
                }))
                .padding(settings.code_block_size),
            )
            .direction(Direction::Horizontal(
                Scrollbar::default()
                    .width(settings.code_block_size / 2)
                    .scroller_width(settings.code_block_size / 2),
            )),
        )
        .width(Length::Fill)
        .padding(settings.code_block_size / 4)
        .style(|_theme: &Theme| container::Style {
            background: Some(color_code_bg().into()),
            border: Border {
                color: color_code_border(),
                width: 1.0,
                radius: 6.0.into(),
            },
            text_color: Some(color_code_text()),
            ..container::Style::default()
        });

        hover_copy(block, self.lang.tr("Copy code"), || {
            ConversationEvent::Copy {
                text: code.to_owned(),
                markdown: false,
            }
        })
    }

    fn heading(
        &self,
        settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
    ) -> impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a {
        let size = match level {
            markdown::HeadingLevel::H1 => settings.h1_size,
            markdown::HeadingLevel::H2 => settings.h2_size,
            markdown::HeadingLevel::H3 => settings.h3_size,
            markdown::HeadingLevel::H4 => settings.h4_size,
            markdown::HeadingLevel::H5 => settings.h5_size,
            markdown::HeadingLevel::H6 => settings.h6_size,
        };
        container(self.text_widget(
            markdown::Settings {
                font: Font {
                    weight: font::Weight::Bold,
                    ..settings.font
                },
                inline_code_font: Font {
                    weight: font::Weight::Bold,
                    ..settings.inline_code_font
                },
                inline_code_size: size * (settings.inline_code_size / settings.text_size),
                ..settings
            },
            text,
            size,
        ))
    }

    fn paragraph(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
    ) -> impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a {
        let size = settings.text_size;
        self.text_widget(settings, text, size)
    }
}

/// Overlay `content` with top-right action chips shown while hovered.
fn hover_actions<'a>(
    content: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
    actions: impl IntoIterator<Item = Element<'a, CenterPaneEvent>>,
) -> Element<'a, CenterPaneEvent> {
    let mut actions = actions.into_iter().peekable();
    if actions.peek().is_none() {
        return content.boxed();
    }
    let chip = container(row(actions).spacing(2))
        .padding(1)
        .style(chip_style);
    let overlay = container(chip)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::Start)
        .padding(4);
    hover(container(content).width(Length::Fill), overlay).boxed()
}

/// Overlay `content` with a top-right copy chip shown while hovered.
fn hover_copy<'a>(
    content: impl Widget<CenterPaneEvent, Theme, iced::Renderer> + 'a,
    tip: &'a str,
    on_copy: impl Fn() -> ConversationEvent + 'a,
) -> Element<'a, CenterPaneEvent> {
    hover_actions(
        content,
        [icons::icon_action_with(icons::COPY, tip, move || {
            CenterPaneEvent::Conversation(on_copy())
        })],
    )
}

/// Render Markdown as selectable rich text.
fn markdown_element<'a>(
    md: &'a MarkdownContent,
    text_size: f32,
    ctx: &TurnView<'a>,
) -> Element<'a, CenterPaneEvent> {
    let settings = markdown::Settings::with_text_size(text_size * ctx.font_scale);
    markdown::view_with(
        md.items(),
        settings,
        &CrabotViewer {
            markdown_theme: ctx.markdown_theme,
            content: md,
            lang: ctx.lang,
            search: ctx.search,
        },
    )
    .boxed()
}

/// Build a complete Text turn block (header + body + bubble).
fn text_turn_block<'a>(
    msg: &'a Turn,
    i: usize,
    ctx: &TurnView<'a>,
) -> Element<'a, CenterPaneEvent> {
    let TurnBody::Text(tc) = &msg.body else {
        unreachable!("text_turn_block called on non-Text turn")
    };

    let role_label = msg.role_label();
    let bubble_style: fn(&Theme) -> container::Style = match msg.role {
        ChatRole::User => user_bubble_style,
        _ => assistant_bubble_style,
    };
    // Only the displayed label is localized; `style_label` stays English
    // because `role_badge_style` keys its palette on it.
    let badge = role_badge(ctx.lang.tr(role_label), role_label, ctx.font_scale, None);
    let ts_text = ctx.timestamp(&msg.timestamp);
    let mut content_col: iced::widget::Column<Element<'a, CenterPaneEvent>> =
        column![].spacing(8).width(Fill);

    // ── header: badge + (indicator if reasoning) + timestamp ──
    if tc.reasoning.is_some() {
        // Reasoning by default is expanded so inverse membership.
        let expanded = !ctx.expanded_turns.contains(&(i, 0));
        let indicator = if expanded { "▼" } else { "⏵" };
        let header = row![
            badge,
            text(indicator)
                .size(10.0 * ctx.font_scale)
                .color(color_accent()),
            Space::new().width(Length::Fill),
            ts_text,
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        content_col = content_col.push(
            mouse_area(header)
                .on_press(CenterPaneEvent::Conversation(
                    ConversationEvent::ToggleTurnExpand(i, 0),
                ))
                .interaction(mouse::Interaction::Pointer)
                .boxed(),
        );
    } else {
        let header =
            row![badge, Space::new().width(Length::Fill), ts_text].align_y(Alignment::Center);
        content_col = content_col.push(header.boxed());
    }

    // ── body: reasoning + content ──
    // Accent-outline the answer only when reasoning is shown beside it.
    let distinguish_content = tc.reasoning.is_some() && !tc.content.trim().is_empty();
    if let Some(reasoning) = &tc.reasoning {
        // Default expanded; badge-row click toggles collapse.
        if !ctx.expanded_turns.contains(&(i, 0)) {
            let key = (i, SourceBody::Reasoning);
            let md = tc.reasoning_markdown();
            let reasoning_body = ctx.body(key, md, reasoning, 13.0, sel_muted);
            let reasoning_body = hover_actions(reasoning_body, ctx.source_button(key, md));
            content_col = content_col.push(
                container(reasoning_body)
                    .style(reasoning_box_style)
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 10.0,
                        right: 10.0,
                        bottom: 10.0,
                        left: 10.0,
                    })
                    .boxed(),
            );
        }
    }
    // Rendered Markdown, with search matches highlighted inline.
    let key = (i, SourceBody::Content);
    let content_md = tc.content_markdown();
    let content_body = ctx.body(key, content_md, &tc.content, 14.0, sel_default);
    let copy = (!tc.content.is_empty()).then(|| {
        // Strip Markdown unless the raw source view is shown.
        let markdown = ctx.renders_markdown(key, content_md);
        icons::icon_action_with(icons::COPY, ctx.lang.tr("Copy content"), move || {
            ConversationEvent::Copy {
                text: tc.content.clone(),
                markdown,
            }
        })
        .map(CenterPaneEvent::Conversation)
        .boxed()
    });
    let content_body = hover_actions(
        content_body,
        ctx.source_button(key, content_md).into_iter().chain(copy),
    );
    let content_body = if distinguish_content {
        container(content_body)
            .style(content_box_style)
            .width(Length::Fill)
            .padding(Padding {
                top: 10.0,
                right: 10.0,
                bottom: 10.0,
                left: 10.0,
            })
            .boxed()
    } else {
        container(content_body).width(Length::Fill).boxed()
    };
    content_col = content_col.push(content_body);

    wrap_bubble(content_col, bubble_style)
}

/// Build a single turn block (header + body) wrapped in its role-colored bubble.
fn turn_block<'a>(
    msg: &'a Turn,
    i: usize,
    ctx: &TurnView<'a>,
    streaming_ids: &HashSet<&str>,
) -> Element<'a, CenterPaneEvent> {
    match &msg.body {
        TurnBody::Tool(_) | TurnBody::Temp(_) => tool_turn_block(msg, i, ctx, streaming_ids),
        TurnBody::Text(_) => text_turn_block(msg, i, ctx),
        TurnBody::Attachment(_) => attachment_turn_block(msg, ctx),
    }
}

/// Build a compact block listing the files attached to a prompt.
fn attachment_turn_block<'a>(msg: &'a Turn, ctx: &TurnView<'a>) -> Element<'a, CenterPaneEvent> {
    let TurnBody::Attachment(items) = &msg.body else {
        unreachable!("attachment_turn_block called on non-Attachment turn")
    };

    let badge = role_badge(ctx.lang.tr("Attachment"), "User", ctx.font_scale, None);
    let header = row![
        badge,
        Space::new().width(Length::Fill),
        ctx.timestamp(&msg.timestamp),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let mut files = column![].spacing(4).width(Fill);
    for item in items {
        let preview = ctx.attachment_previews.get(&item.path);
        files = files.push(preview_toggle(
            item.kind.icon(),
            highlighted_text(
                item.display_name(),
                ctx.search,
                13.0 * ctx.font_scale,
                Font::DEFAULT,
            ),
            preview.is_some(),
            ctx,
            ConversationEvent::ToggleAttachmentPreview(item.path.clone(), item.kind),
        ));
        if let Some(preview) = preview {
            files = files.push(attachment_preview_body(preview, ctx));
        }
    }

    wrap_bubble(
        column![header, files].spacing(6).width(Fill),
        user_bubble_style,
    )
}

/// Body of an expanded attachment preview.
fn attachment_preview_body<'a>(
    preview: &'a AttachmentPreview,
    ctx: &TurnView<'a>,
) -> Element<'a, CenterPaneEvent> {
    match preview {
        AttachmentPreview::Loading(_) => text(ctx.lang.tr("Loading…"))
            .size(12.0 * ctx.font_scale)
            .color(color_muted())
            .boxed(),
        AttachmentPreview::Failed(reason) => text(
            ctx.lang
                .tr("Failed to load attachment: {reason}")
                .replacen("{reason}", reason, 1),
        )
        .size(12.0 * ctx.font_scale)
        .color(color_danger_text())
        .boxed(),
        AttachmentPreview::Ready(PreviewContent::Image(handle)) => {
            container(image(handle.clone()).border_radius(6.0))
                .width(Length::Fit.max(PREVIEW_MAX_WIDTH))
                .height(Length::Fit.max(PREVIEW_MAX_HEIGHT))
                .padding(4)
                .style(chip_style)
                .boxed()
        }
        AttachmentPreview::Ready(PreviewContent::Text(content)) => container(
            scrollable(
                selectable(content.as_ref(), ctx.search)
                    .size(12.0 * ctx.font_scale)
                    .font(Font::MONOSPACE)
                    .style(sel_default),
            )
            .direction(Direction::Vertical(
                Scrollbar::new().width(4).scroller_width(4),
            )),
        )
        .height(Length::Fit.max(TEXT_PREVIEW_MAX_HEIGHT))
        .width(Fill)
        .padding(8)
        .style(chip_style)
        .boxed(),
    }
}

pub(crate) fn center_pane<'a>(
    conversation: &'a ConversationState,
    markdown_theme: &'a Theme,
    font_scale: f32,
    lang: Lang,
    model: Option<&'a ModelConfig>,
    right_pane_collapsed: bool,
    selection_origin: Option<Point>,
) -> Element<'a, CenterPaneEvent> {
    let tab: &SessionTab = conversation.viewing();
    let dialogs: &[Dialog] = tab.session.dialogs.as_slice();
    let expanded_turns: &HashSet<(usize, usize)> = &tab.expanded_turns;
    let expanded_dialogs: &HashSet<usize> = &tab.expanded_dialogs;
    let status = conversation.status(lang);
    let phase = tab.session_state.phase();
    let stopping = tab.session_state.stop_requested();
    let pending_user_prompt: Option<&UserPrompt> = tab.session_state.pending_prompt.as_ref();
    let ask_request: Option<&AskRequest> = tab.session_state.ask_request.as_ref();
    let ask_input: &str = &tab.session_state.ask_input;
    let ask_custom_input = tab.session_state.ask_custom_input;
    let search_state: &SearchState = &tab.search;
    // Ensure turn widget IDs match the dialog layout for scroll-to-match.
    let total: usize = dialogs.iter().map(|d| d.turns.len()).sum();
    search_state.ensure_turn_ids(total);
    let turn_ids = search_state.turn_ids();
    // Query shown in the bar; highlighting uses `search_state.matcher()`.
    let search_query: &str = if search_state.visible {
        &search_state.query
    } else {
        ""
    };
    let search_results: &[SearchHit] = &search_state.results;
    // Running / retrying-in-background tab numbers for the status line.
    let mut running_tabs = Vec::new();
    let mut retrying_tabs = Vec::new();
    for bg_tab in conversation
        .running_positions()
        .filter(|&rp| rp != conversation.viewing)
        .map(|rp| &conversation.session_tabs[rp])
    {
        if bg_tab.retrying() {
            retrying_tabs.push(bg_tab.number);
        } else {
            running_tabs.push(bg_tab.number);
        }
    }
    let viewing_number = tab.number;
    // Move the right pane's usage summary into the status bar when collapsed.
    let usage = right_pane_collapsed.then(|| usage_summary(tab, model));
    // Set up shared context for turn block builders.
    let turn_ctx = TurnView {
        expanded_turns,
        markdown_source_turns: &tab.markdown_source_turns,
        attachment_previews: &tab.attachment_previews,
        markdown_theme,
        font_scale,
        lang,
        search: search_state.matcher(),
    };
    // Flatten dialogs into turns with a running flat index per dialog.
    let mut flat_idx: usize = 0;
    let hovered_dialog = conversation.hovered_dialog;
    let can_delete_dialogs = !tab.running();
    let dialog_blocks: Vec<Element<'_, CenterPaneEvent>> = dialogs
        .iter()
        .enumerate()
        .map(|(di, dialog)| {
            let dialog_start = flat_idx; // First flat turn index of this dialog.
            let collapsed = !expanded_dialogs.contains(&di);
            let indicator = if collapsed { "⊞" } else { "⊟" };
            let title = dialog_header_title(dialog, di, lang);
            let turn_count = dialog.turns.len();

            // ── clickable header ──────────────────────────────────
            let mut row_elements: Vec<Element<'_, CenterPaneEvent>> = vec![
                text(indicator)
                    .size(10.0 * font_scale)
                    .color(color_accent())
                    .boxed(),
            ];
            if let Some(mode) = &dialog.mode {
                row_elements.push(work_mode_badge(
                    mode.label(lang),
                    font_scale,
                    turn_ctx.search,
                ));
            }
            row_elements.push(highlighted_text(
                title,
                turn_ctx.search,
                13.0 * font_scale,
                bold_font(),
            ));
            let title_row = iced::widget::Row::with_children(row_elements)
                .width(Length::Fill)
                .spacing(8)
                .align_y(Alignment::Center);

            let delete_slot =
                dialog_delete_action(di, can_delete_dialogs && hovered_dialog == Some(di));

            let header_style =
                search_hit_style(search_state, SearchHitKind::DialogHeader, dialog_start);
            // The delete button sits outside the expand area so it only opens the modal.
            let expand_area = mouse_area(
                row![title_row, turn_count_badge(turn_count, font_scale, lang)]
                    .spacing(10)
                    .align_y(Alignment::Center)
                    .width(Fill),
            )
            .on_press(CenterPaneEvent::Conversation(
                ConversationEvent::ToggleDialogExpand(di),
            ))
            .interaction(mouse::Interaction::Pointer);
            let header = mouse_area(
                container(
                    row![expand_area, delete_slot]
                        .spacing(10)
                        .align_y(Alignment::Center)
                        .width(Fill),
                )
                .width(Fill)
                .padding([8, 12])
                .style(header_style),
            )
            .on_enter(CenterPaneEvent::Conversation(
                ConversationEvent::DialogHoverEnter(di),
            ))
            .on_exit(CenterPaneEvent::Conversation(
                ConversationEvent::DialogHoverExit(di),
            ))
            .interaction(mouse::Interaction::Pointer);

            // ── turn blocks (only built when expanded) ────────────
            let turn_blocks: Vec<Element<'_, CenterPaneEvent>> = if collapsed {
                flat_idx += dialog.turns.len();
                Vec::new()
            } else {
                // Pending calls already rendered by a live streaming placeholder.
                let streaming_ids = streaming_tool_ids(dialog);
                dialog
                    .turns
                    .iter()
                    .map(|msg| {
                        let i = flat_idx;
                        flat_idx += 1;
                        let block = turn_block(msg, i, &turn_ctx, &streaming_ids);
                        let style = search_hit_style(search_state, SearchHitKind::Turn, i);
                        container(block)
                            .width(Fill)
                            .padding(2)
                            .style(style)
                            .id(turn_ids[i].clone())
                            .boxed()
                    })
                    .collect()
            };

            // ── assemble dialog container ──────────────────────────
            let mut content = column![header];
            if !turn_blocks.is_empty() {
                content = content.push(
                    container(column(turn_blocks).spacing(8))
                        .padding(8.0)
                        .width(Fill)
                        .boxed(),
                );
            }
            container(content.spacing(0).width(Fill))
                .style(dialog_container_style)
                .clip(true)
                .boxed()
        })
        .collect();

    container(column![
        super::session_tabs::session_tabs(conversation, lang, right_pane_collapsed),
        selection_scope(
            session_header(tab.header_title(), conversation, lang),
            selection_origin,
        ),
        selection_scope(
            pending_header(pending_user_prompt, viewing_number, lang),
            selection_origin,
        ),
        if search_state.visible {
            super::search_bar::view(search_query, search_results, search_state.current, lang)
                .map(|event| CenterPaneEvent::Conversation(ConversationEvent::SearchEvent(event)))
                .boxed()
        } else {
            Space::new().width(0).height(0).boxed()
        },
        selection_scope(
            scrollable(
                column![
                    session_info(&tab.session, font_scale, conversation, lang),
                    column(dialog_blocks).spacing(8),
                ]
                .spacing(8)
                .padding(0),
            )
            .height(Fill)
            .direction(Direction::Vertical(
                Scrollbar::new().width(6).scroller_width(6)
            ))
            .id(MESSAGE_SCROLL.clone())
            .on_scroll(|scroll| CenterPaneEvent::SessionViewScrolled(scroll.viewport)),
            selection_origin,
        ),
        ask_request
            .map(|request| {
                selection_scope(
                    super::tool_message::ask_view(
                        request,
                        ask_input,
                        ask_custom_input,
                        tab.session_state.ask_seconds_left,
                        font_scale,
                        lang,
                    )
                    .map(CenterPaneEvent::Conversation),
                    selection_origin,
                )
            })
            .unwrap_or_else(|| Space::new().boxed()),
        status_line(
            status,
            phase,
            stopping,
            &running_tabs,
            &retrying_tabs,
            viewing_number,
            font_scale,
            lang,
            usage,
        ),
    ])
    .width(Fill)
    .height(Fill)
    .style(pane_center)
    .boxed()
}

// ── session header ──────────────────────────────────────────────────

/// Header bar with a collapsed actions popup (copy/resend/clone/compact/export).
fn session_header<'a>(
    prompt: &'a str,
    conversation: &'a ConversationState,
    lang: Lang,
) -> Element<'a, CenterPaneEvent> {
    // Localize the untitled placeholder; real session titles pass through.
    let title = if prompt == SessionTab::NEW_SESSION_TITLE {
        lang.tr(SessionTab::NEW_SESSION_TITLE)
    } else {
        prompt
    };
    header_bar(
        selectable(title, None)
            .size(14.0)
            .style(sel_default)
            .boxed(),
        header_actions_menu(conversation, lang),
        session_header_style,
    )
}

/// The "…" trigger and its copy/resend/clone/compact/export popup menu.
fn header_actions_menu(
    conversation: &ConversationState,
    lang: Lang,
) -> Element<'static, CenterPaneEvent> {
    let menu_open = conversation.header_menu_open;
    let idle = !conversation.viewing_is_streaming();
    let has_reply = conversation.viewing().session.has_reply();
    // `None` renders the item disabled (no on_press handler).
    let items = [
        (
            icons::COPY,
            lang.tr("Copy title"),
            Some(ConversationEvent::CopySessionTitle),
        ),
        (
            icons::RESEND,
            lang.tr("Resend session"),
            idle.then_some(ConversationEvent::ResendSessionHistory),
        ),
        (
            icons::FORK,
            lang.tr("Clone session"),
            has_reply.then_some(ConversationEvent::CloneSession),
        ),
        (
            icons::COMPACT,
            lang.tr("Compact session"),
            (idle && has_reply).then_some(ConversationEvent::CompactSession),
        ),
        (
            icons::DOWNLOAD,
            lang.tr("Export as HTML"),
            Some(ConversationEvent::ExportSessionHtml),
        ),
    ];

    let overlay = container(
        column(items.into_iter().map(|(icon, label, event)| {
            let enabled = event.is_some();
            let mut item = button(
                row![
                    icons::svg_icon_with_hover(icon, enabled),
                    text(label).size(13)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .width(Fill)
            .style(menu_item_style);
            if let Some(event) = event {
                item = item.on_press(CenterPaneEvent::Conversation(event));
            }
            item.boxed()
        }))
        .width(180)
        .padding([4, 0]),
    )
    .style(menu_container_style);

    let trigger = button(icons::svg_icon(icons::MORE_HORIZONTAL))
        .on_press(CenterPaneEvent::Conversation(
            ConversationEvent::ToggleHeaderActionsMenu,
        ))
        .padding([6, 8])
        .style(icon_button_style);

    PopupMenu::new(trigger, overlay, menu_open)
        .right_aligned()
        .gap(2.0)
        .on_dismiss(CenterPaneEvent::Conversation(
            ConversationEvent::ToggleHeaderActionsMenu,
        ))
        .boxed()
}

/// Displays model ID, the spawning parent session, and creation time.
fn session_info<'a>(
    session: &'a Session,
    font_scale: f32,
    conversation: &'a ConversationState,
    lang: Lang,
) -> Element<'a, CenterPaneEvent> {
    let model_id = session.model.as_ref().map(|m| m.model_id.as_str());
    let parent = session.parent.as_str();
    if model_id.is_none() && parent.is_empty() {
        return Space::new().width(0).height(0).boxed();
    }
    let mut info: iced::widget::Row<Element<'a, CenterPaneEvent>> =
        row![].spacing(8).align_y(Alignment::Center);
    if let Some(model_id) = model_id {
        let model = lang
            .tr("Model: {model_id}")
            .replacen("{model_id}", model_id, 1);
        info = info.push(
            selectable(model, None)
                .size(12.0 * font_scale)
                .style(sel_muted)
                .boxed(),
        );
    }
    if !parent.is_empty() {
        let source = parent_label(conversation, parent, lang);
        let spawned = lang.tr("Spawned from {}").replacen("{}", &source, 1);
        info = info.push(Space::new().width(Length::Fill).boxed()).push(
            selectable(spawned, None)
                .size(12.0 * font_scale)
                .style(sel_muted)
                .boxed(),
        );
    }
    let created = lang
        .tr("Created: {}")
        .replacen("{}", &session.created_at_text(), 1);
    let time_text = selectable(created, None)
        .size(12.0 * font_scale)
        .style(sel_muted)
        .boxed();
    container(
        info.push(Space::new().width(Length::Fill).boxed())
            .push(time_text)
            .width(Fill),
    )
    .padding(Padding {
        top: 4.0,
        right: 14.0,
        bottom: 4.0,
        left: 12.0,
    })
    .boxed()
}

/// Parent reference: the open tab's title ("2-workspace"), else the raw session id.
fn parent_label(conversation: &ConversationState, parent: &str, lang: Lang) -> String {
    conversation
        .session_tabs
        .iter()
        .find(|t| t.session.id == parent)
        .map(|t| localize_tab_label(&t.tab_title(), lang))
        .unwrap_or_else(|| lang.tr("session {}").replacen("{}", parent, 1))
}

/// Scrollable header label with a trailing action, e.g. the session menu or the
/// pending prompt's discard button.
fn header_bar<'a>(
    label: Element<'a, CenterPaneEvent>,
    action: Element<'a, CenterPaneEvent>,
    style: fn(&Theme) -> container::Style,
) -> Element<'a, CenterPaneEvent> {
    let label = scrollable(label)
        .direction(thin_vertical())
        .width(Fill)
        .height(Length::Shrink);
    let bar = row![
        container(label)
            .width(Fill)
            .height(Length::Fit.max(HEADER_MAX_HEIGHT)),
        action,
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    container(bar)
        .width(Fill)
        .padding([6, 14])
        .style(style)
        .boxed()
}

/// Pending prompt bar: muted, selectable text plus a button that hands the
/// prompt back to the editor.
fn pending_header<'a>(
    prompt: Option<&'a UserPrompt>,
    tab_number: usize,
    lang: Lang,
) -> Element<'a, CenterPaneEvent> {
    let Some(prompt) = prompt else {
        return Space::new().width(0).height(0).boxed();
    };
    header_bar(
        selectable(pending_prompt_text(prompt), None)
            .size(13.0)
            .style(sel_muted)
            .boxed(),
        icons::icon_action(
            icons::CLOSE,
            lang.tr("Discard pending prompt"),
            CenterPaneEvent::Conversation(ConversationEvent::CancelPendingPrompt(tab_number)),
        ),
        bordered_bar_style,
    )
}

/// Pending bar text: the prompt body plus its attached file names.
fn pending_prompt_text(prompt: &UserPrompt) -> String {
    let body = prompt.draft_text();
    let files = prompt.attachment_names();
    if files.is_empty() {
        return body.to_string();
    }
    let files = format!("📎 {files}");
    if body.is_empty() {
        files
    } else {
        format!("{body}\n{files}")
    }
}

// ── status line ───────────────────────────────────────────────────

/// One-line usage summary for the status bar's right edge, e.g.
/// `12.3% · $0.05`.
fn usage_summary(tab: &SessionTab, model: Option<&ModelConfig>) -> String {
    let mut parts = Vec::new();
    let latest_usage = tab.session.latest_usage();
    if let Some(cw) = model.map(|m| m.context_window).filter(|&cw| cw > 0)
        && let Some(tokens) = latest_usage.as_ref()
    {
        let ratio = tokens.context_fill_ratio(cw);
        parts.push(format!("{ratio:.1}%"));
    }
    parts.push(tab.session.formatted_cost());
    parts.join(" · ")
}

/// Status bar row: phase text, stop/retry actions, and background sessions.
#[allow(clippy::too_many_arguments)] // callers forward narrow state slices as-is
fn status_line(
    status_text: Cow<'static, str>,
    phase: DialogPhase,
    stopping: bool,
    running_tabs: &[usize],
    retrying_tabs: &[usize],
    viewing_number: usize,
    font_scale: f32,
    lang: Lang,
    usage: Option<String>,
) -> Element<'static, CenterPaneEvent> {
    let mut row: iced::widget::Row<Element<'static, CenterPaneEvent>> =
        row![].align_y(Alignment::Center).spacing(8);

    // Viewing tab status (already localized); stop button while streaming.
    row = row.push(
        text(status_text)
            .size(12.0 * font_scale)
            .color(color_muted())
            .boxed(),
    );
    // Streaming actions: stop while busy, retry during a countdown unless stopping.
    for (show, label, event) in [
        (phase != DialogPhase::Idle, "⏹ Stop", SessionEvent::Stop),
        (
            phase == DialogPhase::Retrying && !stopping,
            "🔄 Retry",
            SessionEvent::RetryNow,
        ),
    ] {
        if show {
            row = row.push(
                button(text(lang.tr(label)).size(11.0 * font_scale))
                    .on_press(CenterPaneEvent::Conversation(
                        ConversationEvent::SessionEvent(viewing_number, event),
                    ))
                    .padding([4, 10])
                    .style(icon_button_style)
                    .boxed(),
            );
        }
    }

    // Background running / retrying sessions indicator.
    for (tabs, single, many) in [
        (running_tabs, "Session {} running…", "Sessions {} running…"),
        (
            retrying_tabs,
            "Session {} retrying…",
            "Sessions {} retrying…",
        ),
    ] {
        if let Some(label) = background_tabs_label(tabs, single, many, lang) {
            row = row.push(
                text(label)
                    .size(12.0 * font_scale)
                    .color(color_muted())
                    .boxed(),
            );
        }
    }

    let bar = container(row)
        .width(Fill)
        .align_x(alignment::Horizontal::Center)
        .padding([6, 12])
        .style(bordered_bar_style);

    // Overlay the usage text so the centered status text keeps its position.
    let Some(usage) = usage else {
        return bar.boxed();
    };
    stack![
        bar,
        container(text(usage).size(12.0 * font_scale).color(color_muted()))
            .align_right(Fill)
            .center_y(Fill)
            .padding([0, 12])
    ]
    .boxed()
}

/// Label for background tab numbers, e.g. `Session 2 running…`; `None` if empty.
fn background_tabs_label(tabs: &[usize], single: &str, many: &str, lang: Lang) -> Option<String> {
    if tabs.is_empty() {
        return None;
    }
    let nums = tabs
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let template = if tabs.len() == 1 { single } else { many };
    Some(lang.tr(template).replacen("{}", &nums, 1))
}
