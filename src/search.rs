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
