//! Case-insensitive literal text search shared by session search and highlighting.

use regex::{Regex, RegexBuilder};

/// Case-insensitive literal matcher for `query`; `None` when it is blank.
pub fn matcher(query: &str) -> Option<Regex> {
    if query.trim().is_empty() {
        return None;
    }

    RegexBuilder::new(&regex::escape(query))
        .case_insensitive(true)
        .build()
        .ok()
}

/// Visit each `(piece, is_match)` of `text`, splitting at `pattern` matches.
pub fn for_each_piece<'a>(text: &'a str, pattern: &Regex, mut visit: impl FnMut(&'a str, bool)) {
    let mut last = 0;
    for m in pattern.find_iter(text) {
        if m.start() > last {
            visit(&text[last..m.start()], false);
        }
        visit(m.as_str(), true);
        last = m.end();
    }
    // The tail, or the whole text when nothing matched (even if empty).
    if last < text.len() || text.is_empty() {
        visit(&text[last..], false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matcher_is_case_insensitive_and_literal() {
        let pattern = matcher("a.b").unwrap();
        assert!(pattern.is_match("A.B"));
        assert!(!pattern.is_match("axb"));
        assert!(matcher("   ").is_none());
    }

    #[test]
    fn pieces_cover_the_text_in_order() {
        let pattern = matcher("bar").unwrap();
        let pieces = |text| {
            let mut pieces = Vec::new();
            for_each_piece(text, &pattern, |piece, hit| pieces.push((piece, hit)));
            pieces
        };
        assert_eq!(
            pieces("foo BAR baz"),
            [("foo ", false), ("BAR", true), (" baz", false)]
        );
        assert_eq!(pieces("BAR"), [("BAR", true)]);
        assert_eq!(pieces("none"), [("none", false)]);
        assert_eq!(pieces(""), [("", false)]);
    }
}
