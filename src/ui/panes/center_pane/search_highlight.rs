//! Search-match highlighting over rendered text.

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, StyledText};

use crate::app::search::{SearchMatcher, SearchRef};

/// Non-interactive text element with search-match backgrounds applied.
pub(crate) fn highlighted_text(
    text: impl Into<gpui_kit::SharedString>,
    search: SearchRef<'_>,
    cx: &App,
) -> StyledText {
    let text = text.into();
    let styled = StyledText::new(text.clone());
    match search {
        Some(matcher) => styled.with_highlights(text_highlights(
            matcher,
            text.as_str(),
            cx.theme().warning.opacity(0.35),
        )),
        None => styled,
    }
}

/// `(range, style)` pairs for `SelectableText::highlights`.
pub(crate) fn text_highlights(
    matcher: &SearchMatcher,
    text: &str,
    background: gpui_kit::Hsla,
) -> Vec<(Range<usize>, gpui_kit::HighlightStyle)> {
    let style = gpui_kit::HighlightStyle {
        background_color: Some(background),
        ..Default::default()
    };
    matcher
        .ranges(text)
        .into_iter()
        .map(|range| (range, style))
        .collect()
}
