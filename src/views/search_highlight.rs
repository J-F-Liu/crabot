//! Search-match highlighting for plain text and rendered Markdown.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use iced::widget::markdown;
use iced::widget::text::{IntoFragment, Span};
use regex::Regex;

use crabot::search::{for_each_piece, matcher};

use super::theme::color_search_highlight;

/// The active search, if any; `None` skips highlighting.
pub(super) type SearchRef<'a> = Option<&'a SearchMatcher>;

/// A styled Markdown text run.
type StyledRun = Arc<[Span<'static, markdown::Uri>]>;

/// Runs that keep a memoized highlight result; cleared when full.
const MAX_CACHED_RUNS: usize = 128;

/// Compiled search query; matches are highlighted while it is active.
#[derive(Debug)]
pub(super) struct SearchMatcher {
    regex: Regex,
    /// Highlighted runs, keyed by source run (data pointer + length).
    cache: RefCell<HashMap<(usize, usize), CachedRun>>,
}

#[derive(Debug)]
struct CachedRun {
    /// Keeps the keyed allocation alive so its address can't be reused.
    _source: StyledRun,
    /// `None` when the run has no match, so it is not rescanned.
    highlighted: Option<StyledRun>,
}

impl SearchMatcher {
    /// Matcher for `query`; `None` when the query is blank.
    pub(super) fn new(query: &str) -> Option<Self> {
        Some(Self {
            regex: matcher(query)?,
            cache: RefCell::new(HashMap::new()),
        })
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    /// Highlighted `run`, or `None` when no span matches.
    ///
    /// Results are memoized per run. Matches never cross span boundaries, so a
    /// phrase split by emphasis or inline code stays unhighlighted.
    pub(super) fn highlight_markdown(&self, run: &StyledRun) -> Option<StyledRun> {
        let key = (run.as_ptr() as usize, run.len());
        let mut cache = self.cache.borrow_mut();
        if let Some(cached) = cache.get(&key) {
            return cached.highlighted.clone();
        }

        let highlighted = highlight_spans(run, &self.regex);
        if cache.len() >= MAX_CACHED_RUNS {
            cache.clear();
        }
        cache.insert(
            key,
            CachedRun {
                _source: Arc::clone(run),
                highlighted: highlighted.clone(),
            },
        );
        highlighted
    }
}

/// Plain spans of `content`, matches highlighted when `search` is active.
pub(super) fn highlighted_spans<'a>(
    content: impl IntoFragment<'a>,
    search: SearchRef<'_>,
) -> Vec<Span<'a>> {
    let Some(search) = search else {
        return vec![Span::new(content)];
    };
    let regex = &search.regex;
    match content.into_fragment() {
        Cow::Borrowed(text) => split_plain(text, regex),
        Cow::Owned(text) if regex.is_match(&text) => split_plain(&text, regex)
            .into_iter()
            .map(Span::to_static)
            .collect(),
        Cow::Owned(text) => vec![Span::new(text)],
    }
}

/// New spans for `run` with matches highlighted; `None` when nothing matches.
fn highlight_spans(run: &[Span<'static, markdown::Uri>], regex: &Regex) -> Option<StyledRun> {
    if !run.iter().any(|span| regex.is_match(&span.text)) {
        return None;
    }

    let mut pieces = Vec::with_capacity(run.len());
    for span in run {
        if regex.is_match(&span.text) {
            for_each_piece(&span.text, regex, |piece, hit| {
                pieces.push(lit(span_slice(span, piece), hit));
            });
        } else {
            pieces.push(span.clone());
        }
    }
    Some(pieces.into())
}

/// Plain spans of `text`, matches highlighted.
fn split_plain<'a>(text: &'a str, regex: &Regex) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    for_each_piece(text, regex, |piece, hit| {
        spans.push(lit(Span::new(piece), hit));
    });
    spans
}

/// `span` with the search-highlight background when `hit`.
fn lit<Link>(span: Span<'_, Link>, hit: bool) -> Span<'_, Link> {
    if hit {
        span.background(color_search_highlight())
    } else {
        span
    }
}

/// Clone `span` with `text` as its content, preserving the span's styling.
fn span_slice(span: &Span<'static, markdown::Uri>, text: &str) -> Span<'static, markdown::Uri> {
    Span {
        text: Cow::Owned(text.to_owned()),
        ..span.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A styled run; each test allocation must stay distinct while cached.
    fn styled(text: &str) -> StyledRun {
        Arc::from(vec![Span::new(text.to_owned())])
    }

    fn highlight(search: &SearchMatcher, text: &str) -> StyledRun {
        search.highlight_markdown(&styled(text)).expect("a match")
    }

    #[test]
    fn markdown_run_splits_at_matches() {
        let spans = highlight(&SearchMatcher::new("BAR").unwrap(), "foo bar baz");
        let pieces: Vec<&str> = spans.iter().map(|span| span.text.as_ref()).collect();
        assert_eq!(pieces, ["foo ", "bar", " baz"]);
        assert!(spans[1].highlight.is_some());
    }

    #[test]
    fn markdown_highlight_is_memoized_per_run() {
        let search = SearchMatcher::new("bar").unwrap();
        let run = styled("foo bar");
        let first = search.highlight_markdown(&run).expect("a match");
        let second = search.highlight_markdown(&run).expect("a match");
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn non_matching_runs_are_memoized_too() {
        let search = SearchMatcher::new("absent").unwrap();
        let run = styled("foo bar");
        assert!(search.highlight_markdown(&run).is_none());
        assert!(search.highlight_markdown(&run).is_none());
        assert_eq!(search.cache.borrow().len(), 1);
    }

    #[test]
    fn equal_text_in_a_new_run_is_rebuilt() {
        let search = SearchMatcher::new("bar").unwrap();
        assert!(search.highlight_markdown(&styled("foo bar")).is_some());
        assert!(search.highlight_markdown(&styled("foo bar")).is_some());
        assert_eq!(search.cache.borrow().len(), 2);
    }
}
