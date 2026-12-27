//! Search-match highlighting ranges for plain text and rendered Markdown.

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, StyledText};
use regex::Regex;

use crabot::search::matcher;

/// The active search, if any; `None` skips highlighting.
pub(crate) type SearchRef<'a> = Option<&'a SearchMatcher>;

/// Non-interactive text element with search-match backgrounds applied.
pub(crate) fn highlighted_text(
    text: impl Into<gpui_kit::SharedString>,
    search: SearchRef<'_>,
    cx: &App,
) -> StyledText {
    let text = text.into();
    let styled = StyledText::new(text.clone());
    match search {
        Some(matcher) => styled.with_highlights(
            matcher.text_highlights(text.as_str(), cx.theme().warning.opacity(0.35)),
        ),
        None => styled,
    }
}

/// Compiled case-insensitive literal search query.
#[derive(Debug)]
pub(crate) struct SearchMatcher {
    regex: Regex,
}

impl SearchMatcher {
    /// Matcher for `query`; `None` when the query is blank.
    pub(crate) fn new(query: &str) -> Option<Self> {
        Some(Self {
            regex: matcher(query)?,
        })
    }

    pub(crate) fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    /// UTF-8 byte ranges of every match in `text`.
    pub(crate) fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.regex
            .find_iter(text)
            .map(|m| m.start()..m.end())
            .collect()
    }

    /// `(range, style)` pairs for `SelectableText::highlights`.
    pub(crate) fn text_highlights(
        &self,
        text: &str,
        background: gpui_kit::Hsla,
    ) -> Vec<(Range<usize>, gpui_kit::HighlightStyle)> {
        let style = gpui_kit::HighlightStyle {
            background_color: Some(background),
            ..Default::default()
        };
        self.ranges(text)
            .into_iter()
            .map(|range| (range, style))
            .collect()
    }
}
