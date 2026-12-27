//! Markdown math and safe-image plugins for the gpui-kit Markdown viewer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use crabot::lock;
use gpui_kit::StyledImage as _;
use gpui_kit::base::ScrollableMask;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    TextViewState, markdown_ast,
};
use gpui_kit::{
    AnyElement, App, Axis, Entity, Image, ImageFormat, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement, Resource, ScrollHandle, SharedUri,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, img, px,
};

const MAX_CACHED_FORMULAS: usize = 256;
const INLINE_MATH_PLUGIN: &str = "inline-math";
const BLOCK_MATH_PLUGIN: &str = "block-math";
const SAFE_IMAGE_PLUGIN: &str = "crabot-safe-image";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FormulaKey {
    source: String,
    display: bool,
    font_size_bits: u32,
    rgba: [u8; 4],
}

impl FormulaKey {
    fn new(data: &MathNodeData, font_size: f32, color: gpui_kit::Hsla) -> Self {
        Self {
            source: data.source.clone(),
            display: data.display,
            font_size_bits: font_size.to_bits(),
            rgba: crate::views::theme::rgba_u8(color.into()),
        }
    }
}

#[derive(Clone)]
struct FormulaImage {
    image: Arc<Image>,
    width: f32,
    height: f32,
    baseline: f32,
}

#[derive(Clone)]
enum CacheEntry {
    Pending,
    Ready(Arc<FormulaImage>),
    Failed,
}

struct CacheSlot {
    entry: CacheEntry,
    last_used: u64,
    waiters: Vec<WeakEntity<TextViewState>>,
}

#[derive(Default)]
pub(crate) struct FormulaCache {
    entries: HashMap<FormulaKey, CacheSlot>,
    tick: u64,
}

impl FormulaCache {
    /// Look up `key`, registering `view` to be notified if a render completes.
    fn lookup_wait(
        &mut self,
        key: &FormulaKey,
        view: &WeakEntity<TextViewState>,
    ) -> Option<CacheEntry> {
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        let slot = self.entries.get_mut(key)?;
        slot.last_used = now;
        if matches!(slot.entry, CacheEntry::Pending) {
            register_waiter(&mut slot.waiters, view);
        }
        Some(slot.entry.clone())
    }

    /// Insert a pending entry if absent and register `view` when it is pending.
    /// Returns false when the entry already exists.
    fn insert_pending(&mut self, key: FormulaKey, view: &WeakEntity<TextViewState>) -> bool {
        if let Some(slot) = self.entries.get_mut(&key) {
            if matches!(slot.entry, CacheEntry::Pending) {
                register_waiter(&mut slot.waiters, view);
            }
            return false;
        }
        self.evict_to_make_room();
        self.tick = self.tick.wrapping_add(1);
        self.entries.insert(
            key,
            CacheSlot {
                entry: CacheEntry::Pending,
                last_used: self.tick,
                waiters: vec![view.clone()],
            },
        );
        true
    }

    fn complete(
        &mut self,
        key: &FormulaKey,
        image: Option<Arc<FormulaImage>>,
    ) -> Vec<WeakEntity<TextViewState>> {
        let state = match image {
            Some(image) => CacheEntry::Ready(image),
            None => CacheEntry::Failed,
        };
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if let Some(slot) = self.entries.get_mut(key) {
            slot.entry = state;
            slot.last_used = now;
            std::mem::take(&mut slot.waiters)
        } else {
            self.evict_to_make_room();
            self.entries.insert(
                key.clone(),
                CacheSlot {
                    entry: state,
                    last_used: now,
                    waiters: Vec::new(),
                },
            );
            Vec::new()
        }
    }

    fn evict_to_make_room(&mut self) {
        while self.entries.len() >= MAX_CACHED_FORMULAS {
            // Only ready/failed entries are evictable: pending entries own waiters that
            // must be notified when their render completes.
            let candidate = self
                .entries
                .iter()
                .filter(|(_, slot)| !matches!(slot.entry, CacheEntry::Pending))
                .min_by_key(|(_, slot)| slot.last_used)
                .map(|(key, _)| key.clone());
            let Some(candidate) = candidate else {
                break;
            };
            self.entries.remove(&candidate);
        }
    }
}

fn register_waiter(waiters: &mut Vec<WeakEntity<TextViewState>>, view: &WeakEntity<TextViewState>) {
    waiters.retain(|waiter| waiter.upgrade().is_some());
    if !waiters
        .iter()
        .any(|waiter| waiter.entity_id() == view.entity_id())
    {
        waiters.push(view.clone());
    }
}

#[derive(Clone)]
struct MathNodeData {
    source: String,
    display: bool,
}

#[derive(Clone)]
pub(crate) struct InlineMathPlugin {
    cache: Arc<Mutex<FormulaCache>>,
    view: WeakEntity<TextViewState>,
}

#[derive(Clone)]
pub(crate) struct BlockMathPlugin {
    cache: Arc<Mutex<FormulaCache>>,
    view: WeakEntity<TextViewState>,
}

pub(crate) fn math_plugins(
    view: &Entity<TextViewState>,
    cache: &Arc<Mutex<FormulaCache>>,
) -> (InlineMathPlugin, BlockMathPlugin) {
    (
        InlineMathPlugin {
            cache: Arc::clone(cache),
            view: view.downgrade(),
        },
        BlockMathPlugin {
            cache: Arc::clone(cache),
            view: view.downgrade(),
        },
    )
}

fn contains_unescaped_dollar(text: &str) -> bool {
    let mut escaped = false;
    for ch in text.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '$' {
            return true;
        }
    }
    false
}

/// Delimiter info for a `markdown-rs` inline-math node: `(display, fallback text, markdown)`.
/// Re-applies the old single-dollar whitespace rules (e.g. `Costs $5 and $10` is prose)
/// and accepts `$$` delimiters as display math.
fn inline_math_parts(source: Option<&str>, value: &str) -> Option<(bool, String, String)> {
    match source {
        Some(raw) if raw.starts_with("$$") && raw.ends_with("$$") && raw.len() > 4 => {
            let body = &raw[2..raw.len() - 2];
            if value.trim().is_empty() || body.contains("$$") {
                return None;
            }
            Some((
                true,
                crabot::math::delimited_source(value, true),
                raw.to_string(),
            ))
        }
        Some(raw) if raw.starts_with('$') && raw.ends_with('$') && raw.len() > 2 => {
            let body = &raw[1..raw.len() - 1];
            if value.is_empty()
                || body.starts_with(char::is_whitespace)
                || body.ends_with(char::is_whitespace)
                || contains_unescaped_dollar(body)
            {
                return None;
            }
            Some((
                false,
                crabot::math::delimited_source(value, false),
                raw.to_string(),
            ))
        }
        Some(_) => None,
        None => {
            if value.is_empty()
                || value.starts_with(char::is_whitespace)
                || value.ends_with(char::is_whitespace)
            {
                return None;
            }
            let fallback = crabot::math::delimited_source(value, false);
            Some((false, fallback.clone(), fallback))
        }
    }
}

impl MarkdownPlugin for InlineMathPlugin {
    fn name(&self) -> &str {
        INLINE_MATH_PLUGIN
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::InlineMath(math) = node else {
            return None;
        };
        let (display, fallback, markdown) = inline_math_parts(cx.node_source(node), &math.value)?;
        Some(
            MarkdownNode::new(
                INLINE_MATH_PLUGIN,
                MathNodeData {
                    source: math.value.clone(),
                    display,
                },
            )
            .text(fallback)
            .accessibility_label(format!("Formula: {}", math.value))
            .markdown(markdown),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<MathNodeData>()?;
        let key = FormulaKey::new(
            data,
            f32::from(context.font_size()),
            context.text_style().color,
        );
        let cached = lock(&self.cache).lookup_wait(&key, &self.view);
        match cached {
            Some(CacheEntry::Ready(formula)) => Some(formula_inline_element(&formula)),
            Some(CacheEntry::Pending | CacheEntry::Failed) => None,
            None => {
                schedule_formula_render(&self.cache, &self.view, key, cx);
                None
            }
        }
    }
}

impl MarkdownPlugin for BlockMathPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        BLOCK_MATH_PLUGIN
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        match node {
            markdown_ast::Node::Math(math) => {
                let raw = cx
                    .node_source(node)
                    .map(str::to_string)
                    .unwrap_or_else(|| crabot::math::delimited_source(&math.value, true));
                Some(block_math_node(math.value.clone(), raw))
            }
            markdown_ast::Node::Paragraph(_) => {
                let raw = cx.node_source(node)?;
                let body = block_math_source(raw)?;
                Some(block_math_node(body.to_string(), raw.to_string()))
            }
            _ => None,
        }
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fallback_text = node.as_text().to_string();
        let Some(data) = node.data::<MathNodeData>() else {
            return block_fallback(&fallback_text);
        };
        let font_size = f32::from(window.text_style().font_size.to_pixels(window.rem_size()));
        let key = FormulaKey::new(data, font_size, window.text_style().color);
        let cached = lock(&self.cache).lookup_wait(&key, &self.view);
        match cached {
            Some(CacheEntry::Ready(formula)) => {
                let width = formula.width.max(1.0);
                block_formula_element(node, &formula, width, window, cx)
            }
            Some(CacheEntry::Pending | CacheEntry::Failed) => block_fallback(&fallback_text),
            None => {
                schedule_formula_render(&self.cache, &self.view, key, cx);
                block_fallback(&fallback_text)
            }
        }
    }
}

fn block_math_node(source: String, raw: String) -> MarkdownNode {
    MarkdownNode::new(
        BLOCK_MATH_PLUGIN,
        MathNodeData {
            source: source.clone(),
            display: true,
        },
    )
    .text(crabot::math::delimited_source(&source, true))
    .accessibility_label(format!("Formula: {source}"))
    .markdown(raw)
}

fn block_math_source(source: &str) -> Option<&str> {
    let source = source.trim();
    let body = source.strip_prefix("$$")?.strip_suffix("$$")?.trim();
    (!body.is_empty() && !body.contains("$$")).then_some(body)
}

fn block_formula_element(
    node: &MarkdownNode,
    formula: &FormulaImage,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let start = node.source_range().map_or(0, |range| range.start);
    let scroll_id = ("block-math-scroll", start);
    let state_id = ("block-math-scroll-state", start);
    let scroll_handle = window
        .use_keyed_state(state_id, cx, |_, _| ScrollHandle::default())
        .read(cx)
        .clone();
    div()
        .w_full()
        .min_w_0()
        .py_1()
        .relative()
        .child(
            div()
                .id(scroll_id)
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .track_scroll(&scroll_handle)
                .child(
                    div()
                        .min_w_full()
                        .w(px(width))
                        .flex()
                        .justify_center()
                        .child(
                            img(formula.image.clone())
                                .w(px(width))
                                .h(px(formula.height.max(1.0)))
                                .object_fit(ObjectFit::Contain),
                        ),
                ),
        )
        .child(ScrollableMask::new(Axis::Horizontal, &scroll_handle).id(scroll_id))
        .child(
            div()
                .absolute()
                .inset_0()
                .child(Scrollbar::horizontal(&scroll_handle).id(("block-math-scrollbar", start))),
        )
        .into_any_element()
}

fn block_fallback(text: &str) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .py_1()
        .child(text.to_string())
        .into_any_element()
}

fn formula_inline_element(formula: &FormulaImage) -> InlineElement {
    InlineElement::new(
        img(formula.image.clone())
            .w(px(formula.width))
            .h(px(formula.height))
            .object_fit(ObjectFit::Contain),
    )
    .with_baseline(px(formula.baseline))
}

fn render_formula_image(
    source: &str,
    display: bool,
    font_size: f32,
    rgba: [u8; 4],
) -> Option<FormulaImage> {
    let rendered = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crabot::math::render_formula(source, display, font_size, rgba)
    })) {
        Ok(Ok(rendered)) => rendered,
        Ok(Err(error)) => {
            tracing::debug!(source, %error, "formula render failed");
            return None;
        }
        Err(_) => {
            tracing::warn!(source, "formula renderer panicked");
            return None;
        }
    };
    Some(FormulaImage {
        image: Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            rendered.svg.into_bytes(),
        )),
        width: rendered.width,
        height: rendered.height,
        baseline: rendered.baseline,
    })
}

fn schedule_formula_render(
    cache: &Arc<Mutex<FormulaCache>>,
    view: &WeakEntity<TextViewState>,
    key: FormulaKey,
    cx: &mut App,
) {
    let inserted = lock(cache).insert_pending(key.clone(), view);
    if !inserted {
        return;
    }
    let weak_cache: Weak<Mutex<FormulaCache>> = Arc::downgrade(cache);
    let view = view.clone();
    // Defer out of measurement so RaTeX runs on the background executor only once.
    cx.defer(move |cx| {
        let Some(cache) = weak_cache.upgrade() else {
            return;
        };
        let still_needed = {
            let mut guard = lock(&cache);
            let Some(slot) = guard.entries.get_mut(&key) else {
                return;
            };
            if !matches!(slot.entry, CacheEntry::Pending) {
                return;
            }
            slot.waiters.retain(|waiter| waiter.upgrade().is_some());
            let needed = !slot.waiters.is_empty();
            if !needed {
                guard.entries.remove(&key);
            }
            needed
        };
        if !still_needed {
            return;
        }
        drop(cache);

        let task_key = key.clone();
        let task = cx.background_executor().spawn(async move {
            render_formula_image(
                &task_key.source,
                task_key.display,
                f32::from_bits(task_key.font_size_bits),
                task_key.rgba,
            )
            .map(Arc::new)
        });
        cx.spawn(async move |cx| {
            let rendered = task.await;
            let mut waiters = if let Some(cache) = weak_cache.upgrade() {
                lock(&cache).complete(&key, rendered)
            } else {
                Vec::new()
            };
            if !waiters
                .iter()
                .any(|waiter| waiter.entity_id() == view.entity_id())
            {
                waiters.push(view);
            }
            for waiter in waiters {
                let _ = waiter.update(cx, |view, cx| {
                    view.invalidate_inline_layout(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    });
}

#[derive(Clone)]
struct SafeImageData {
    alt: String,
}

#[derive(Clone)]
pub(crate) struct SafeImagePlugin;

impl MarkdownPlugin for SafeImagePlugin {
    fn name(&self) -> &str {
        SAFE_IMAGE_PLUGIN
    }

    fn parse(
        &self,
        node: &markdown_ast::Node,
        cx: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown_ast::Node::Image(image) = node else {
            return None;
        };
        let alt = image_alt_text(&image.alt);
        Some(
            MarkdownNode::new(SAFE_IMAGE_PLUGIN, SafeImageData { alt: alt.clone() })
                .text(alt.clone())
                .accessibility_label(format!("Image: {alt}"))
                .markdown(cx.node_source(node).unwrap_or("").to_string()),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<SafeImageData>()?;
        Some(InlineElement::new(div().child(data.alt.clone())))
    }
}

fn image_alt_text(alt: &str) -> String {
    if alt.trim().is_empty() {
        "[Image]".to_string()
    } else {
        alt.to_string()
    }
}

pub(crate) fn safe_image_source() -> impl Fn(&SharedUri) -> ImageSource + Send + Sync + 'static {
    |_uri: &SharedUri| {
        ImageSource::Resource(Resource::Embedded(
            crate::views::icons::paths::IMAGE_PLACEHOLDER.into(),
        ))
    }
}
