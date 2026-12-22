//! Integration tests for the markdown, URL and emoji helpers in `crabot::chat`.

use crabot::chat::{
    MarkdownContent, attachment_marker_items, attachment_marker_message, is_plain_text,
    markdown_options, markdown_source, markdown_to_plain, replace_emoji,
};
use crabot::user::{AttachmentKind, UserAttachment};
use iced::widget::markdown;
use pulldown_cmark::{Event, Parser};

#[test]
fn attachment_markers_round_trip() {
    let items = vec![
        UserAttachment::new(AttachmentKind::Text, "notes/read me.txt"),
        UserAttachment::new(AttachmentKind::Image, "shots/screen.png"),
    ];
    let msg = attachment_marker_message(&items).expect("non-empty attachments");
    assert_eq!(attachment_marker_items(&msg), Some(items));
    assert!(attachment_marker_message(&[]).is_none());
}

#[test]
fn ordinary_user_messages_are_not_attachment_markers() {
    assert!(attachment_marker_items(&genai::chat::ChatMessage::user("hello")).is_none());
    assert!(
        attachment_marker_items(&genai::chat::ChatMessage::user("[attachment: nope] x")).is_none()
    );
}

#[test]
fn wraps_bare_urls() {
    assert_eq!(
        markdown_source("Visit https://example.com now"),
        "Visit <https://example.com> now"
    );
    assert_eq!(
        markdown_source("http://a.org and https://b.io"),
        "<http://a.org> and <https://b.io>"
    );
}

#[test]
fn strips_trailing_punctuation() {
    assert_eq!(
        markdown_source("See https://x.com."),
        "See <https://x.com>."
    );
    assert_eq!(
        markdown_source("a, b, https://x.com,"),
        "a, b, <https://x.com>,"
    );
}

#[test]
fn keeps_balanced_parens() {
    assert_eq!(
        markdown_source("(https://en.wikipedia.org/wiki/Function_(mathematics))"),
        "(<https://en.wikipedia.org/wiki/Function_(mathematics)>)"
    );
}

#[test]
fn skips_code_regions() {
    assert_eq!(
        markdown_source("use `https://x.com` inline"),
        "use `https://x.com` inline"
    );
    assert_eq!(
        markdown_source("```rust\n// https://x.com\n```"),
        "```rust\n// https://x.com\n```"
    );
}

#[test]
fn skips_existing_link_constructs() {
    assert_eq!(
        markdown_source("[click](https://x.com) here"),
        "[click](https://x.com) here"
    );
    assert_eq!(
        markdown_source("<https://x.com> autolink"),
        "<https://x.com> autolink"
    );
    assert_eq!(
        markdown_source("![alt](https://x.com/img.png)"),
        "![alt](https://x.com/img.png)"
    );
    assert_eq!(
        markdown_source("<a href=\"https://x.com\">raw</a>"),
        "<a href=\"https://x.com\">raw</a>"
    );
}

#[test]
fn ignores_windows_paths_and_scheme_less() {
    assert_eq!(
        markdown_source(r"See C:\Users\foo\bar"),
        r"See C:\Users\foo\bar"
    );
    assert_eq!(
        markdown_source("check www.example.com"),
        "check www.example.com"
    );
}

#[test]
fn markdown_to_plain_keeps_visible_text() {
    assert_eq!(
        markdown_to_plain("**bold** and *em* with `code`"),
        "bold and em with code"
    );
    assert_eq!(
        markdown_to_plain("[click](https://x.com) here"),
        "click here"
    );
    assert_eq!(
        markdown_to_plain("go to https://x.com now"),
        "go to https://x.com now"
    );
    assert_eq!(markdown_to_plain("# Title\n\nBody"), "Title\nBody");
    assert_eq!(markdown_to_plain("- a\n- b"), "- a\n- b");
    assert_eq!(
        markdown_to_plain("- [x] done\n- [ ] todo"),
        "- [x] done\n- [ ] todo"
    );
    assert_eq!(markdown_to_plain("```rust\nlet x = 1;\n```"), "let x = 1;");
    assert_eq!(
        markdown_to_plain("| a | b |\n|---|---|\n| 1 | 2 |"),
        "a\tb\n1\t2"
    );
    assert_eq!(markdown_to_plain("first\nsecond"), "first\nsecond");
    assert_eq!(markdown_to_plain(""), "");
}

#[test]
fn markdown_to_plain_preserves_list_structure() {
    assert_eq!(
        markdown_to_plain("- a\n  - b\n    - c\n- d"),
        "- a\n  - b\n    - c\n- d"
    );
    assert_eq!(
        markdown_to_plain("1. one\n2. two\n   1. sub\n3. three"),
        "1. one\n2. two\n  1. sub\n3. three"
    );
    assert_eq!(markdown_to_plain("3. three\n4. four"), "3. three\n4. four");
    assert_eq!(
        markdown_to_plain("- a\n  1. one\n  2. two\n- b"),
        "- a\n  1. one\n  2. two\n- b"
    );
    assert_eq!(
        markdown_to_plain("- [x] done\n  - [ ] sub"),
        "- [x] done\n  - [ ] sub"
    );
}

#[test]
fn markdown_to_plain_skips_hidden_and_keeps_code_whitespace() {
    assert_eq!(markdown_to_plain("---\ntitle: x\n---\n\nbody"), "body");
    assert_eq!(markdown_to_plain("+++\ntitle = \"x\"\n+++\n\nbody"), "body");
    assert_eq!(
        markdown_to_plain("```\n    indented\n        deeper\n```"),
        "    indented\n        deeper"
    );
    assert_eq!(
        markdown_to_plain("Summary:\n\n- a\n- b"),
        "Summary:\n- a\n- b"
    );
}

#[test]
fn plain_text_needs_no_markdown_syntax() {
    // Text without Markdown syntax renders verbatim, keeping its own lines.
    assert!(is_plain_text("just one line"));
    assert!(is_plain_text("first line\nsecond line"));
    assert!(is_plain_text("first line\nsecond line\n\n"));
    assert!(is_plain_text(""));
    // A bare URL on a single line takes the Markdown path so it becomes a link,
    // but line breaks win once the text spans several lines.
    assert!(!is_plain_text("go to https://x.com now"));
    assert!(!is_plain_text("https://x.com"));
    assert!(is_plain_text("go to https://x.com\nand back"));

    // Inline constructs render differently, so they must go through Markdown.
    assert!(!is_plain_text("**bold**"));
    assert!(!is_plain_text("`code`"));
    assert!(!is_plain_text("first\n**second**"));
    assert!(!is_plain_text("first\n`code`"));
    assert!(!is_plain_text("first  \nsecond"));
    assert!(!is_plain_text("# heading\nbody"));
    assert!(!is_plain_text("- a\n- b"));

    // Blank lines already separate paragraphs when rendered, and escapes or
    // entities would show up raw in plain text.
    assert!(!is_plain_text("first\nsecond\n\nthird"));
    assert!(!is_plain_text("first\nsecond\\*"));
    assert!(!is_plain_text("first\nsecond &amp; third"));
}

#[test]
fn emoji_replacement_still_works() {
    assert_eq!(replace_emoji("Hello :wave:!"), "Hello 👋!");
    assert_eq!(replace_emoji("`x:wave:`"), "`x:wave:`");
}

#[test]
fn emoji_skipped_inside_link_constructs() {
    // The whole link span (text and destination) is protected, so a `:emoji:`
    // shortcode can never corrupt a link URL.
    assert_eq!(
        replace_emoji("[:wave:](https://x.com)"),
        "[:wave:](https://x.com)"
    );
    assert_eq!(
        replace_emoji("![alt :wave:](https://x.com/img.png)"),
        "![alt :wave:](https://x.com/img.png)"
    );
    // Emoji outside the link span is still replaced.
    assert_eq!(
        replace_emoji(":wave: [text](https://x.com) :wave:"),
        "👋 [text](https://x.com) 👋"
    );
}

#[test]
fn escapes_math_bars_and_keeps_non_ascii() {
    // A `|` inside a formula must not split a GFM table cell.
    let source = markdown_source("| formula | value |\n|---|---|\n| $r = ratio·|n·Ct|$ | 42 |");
    assert_eq!(
        source,
        "| formula | value |\n|---|---|\n| $r = ratio·\\|n·Ct\\|$ | 42 |"
    );
    // Non-ASCII text must pass through untouched.
    assert_eq!(markdown_source("café · 中文 👋"), "café · 中文 👋");
    // A `$` pair bracketing a table must not escape its separators.
    let table = "Prices: $5 today\n\n| a | b |\n|---|---|\n| x | y$ |";
    assert_eq!(markdown_source(table), table);
}

#[test]
fn emoji_then_links() {
    assert_eq!(
        markdown_source(&replace_emoji("See :point_right: https://x.com")),
        "See 👉 <https://x.com>"
    );
}

#[test]
fn escapes_code_bars_inside_tables() {
    // A table row is split on every unescaped `|`, even inside a code span, so
    // the bar has to be escaped or the rest of the cell is dropped.
    let source = markdown_source("| a | b |\n|---|---|\n| `x|y` | z |");
    assert_eq!(source, "| a | b |\n|---|---|\n| `x\\|y` | z |");
    // Escaping is idempotent.
    assert_eq!(
        markdown_source("| a | b |\n|---|---|\n| `x\\|y` | z |"),
        "| a | b |\n|---|---|\n| `x\\|y` | z |"
    );
    // Bars inside code spans outside a table stay untouched, an escaped one
    // would render as a literal backslash there.
    assert_eq!(markdown_source("code `x|y` here"), "code `x|y` here");
    // Blockquote and list tables are covered too, even though the parsed table
    // range starts after the `> ` marker.
    assert_eq!(
        markdown_source("> | a | b |\n> |---|---|\n> | `x|y` | z |"),
        "> | a | b |\n> |---|---|\n> | `x\\|y` | z |"
    );
}

#[test]
fn unmatched_backtick_run_stays_literal() {
    // An unmatched `` run is literal, so only the `c|d` span bar is escaped;
    // re-reading the run's suffix as a shorter opener would escape the real cell
    // separator instead and drop the `c|d` bar.
    let source = markdown_source("| a | b |\n|---|---|\n| `` x | `c|d` |");
    assert_eq!(source, "| a | b |\n|---|---|\n| `` x | `c\\|d` |");
}

#[test]
fn code_bar_no_longer_truncates_a_table_row() {
    let row = "| 闭式解正确 | 圆（`r = ratio·|n·Ct|`）反投影后满足原圆锥方程，残差 ~1e-16，说明 `ray`/`normal`/`ratio` 三者自洽 |";
    let source = markdown_source(&format!("| 项 | 证据 |\n|---|---|\n{row}\n"));
    // The parser now sees the whole row: both code bars survive and no cell text
    // is lost.
    let events: Vec<Event<'_>> = Parser::new_ext(&source, markdown_options()).collect();
    let code: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            Event::Code(text) => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(code, ["r = ratio·|n·Ct|", "ray", "normal", "ratio"]);
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            Event::Text(text) => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert!(
        text.contains("反投影后满足原圆锥方程，残差 ~1e-16"),
        "row tail dropped: {text:?}"
    );
}

#[test]
fn extracts_inline_and_display_math() {
    let content = MarkdownContent::from_markdown(
        "Energy $E = mc^2$ and then\n\n$$\\int_0^1 x\\,dx$$\n\nEnd.",
    );
    let math = content.math();
    assert_eq!(math.len(), 2);
    assert_eq!(math[0].source, "E = mc^2");
    assert!(!math[0].display);
    assert_eq!(math[1].source, "\\int_0^1 x\\,dx");
    assert!(math[1].display);
}

#[test]
fn leaves_currency_escapes_and_code_alone() {
    for source in [
        "Costs $5",
        "Costs $5 and $10",
        "escaped \\$x\\$",
        "code `$y$`",
        "```tex\n$z$\n```",
    ] {
        let content = MarkdownContent::from_markdown(source);
        assert!(content.math().is_empty(), "unexpected math in {source:?}");
    }
    assert!(is_plain_text("just text"));
    assert!(!is_plain_text("just $x$"));
}

#[test]
fn markdown_source_preserves_formula_pipes() {
    assert_eq!(markdown_source("$|x|$"), "$|x|$");

    let inline = MarkdownContent::from_markdown("$|x| + |y|$");
    assert_eq!(inline.math()[0].source, "|x| + |y|");

    let table = MarkdownContent::from_markdown("| formula | value |\n|---|---|\n| $|x|$ | 1 |");
    assert_eq!(table.math().len(), 1);
    assert_eq!(table.math()[0].source, "|x|");
}

#[test]
fn short_table_rows_still_escape_formula_pipes() {
    let source = markdown_source("| formula | value |\n|---|---|\n| $a|b$ |");
    assert_eq!(source, "| formula | value |\n|---|---|\n| $a\\|b$ |");

    let table = MarkdownContent::from_markdown("| formula | value |\n|---|---|\n| $a|b$ |");
    assert_eq!(table.math().len(), 1);
    assert_eq!(table.math()[0].source, "a|b");
}

#[test]
fn table_rows_do_not_pair_inline_spans_across_rows() {
    let markdown = "| a | b |\n|---|---|\n| stray ` tick | x |\n| `c|d` | y |";
    let source = markdown_source(markdown);
    assert!(
        source.contains("`c\\|d`"),
        "expected escaped pipe: {source:?}"
    );

    let events: Vec<Event<'_>> = Parser::new_ext(&source, markdown_options()).collect();
    let code: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            Event::Code(text) => Some(text.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(code, ["c|d"]);
}

#[test]
fn math_markers_survive_iced_markdown_parsing() {
    let content = MarkdownContent::from_markdown(
        "Inline $x$.\n\n$$y^2$$\n\n# Heading $z$\n\n| $w$ |\n|---|\n| cell |",
    );
    let theme = iced::Theme::Light;
    let highlighter = <iced::Theme as markdown::Catalog>::highlighter(&theme);
    let settings = markdown::Settings::with_text_size(14.0);
    let mut found = 0;
    let mut check_text = |text: &markdown::Text| {
        let spans = text.spans(settings, &theme, highlighter);
        for styled in spans.iter() {
            let mut from = 0;
            while let Some(hit) = content.find_marker(&styled.text, from) {
                found += 1;
                from = hit.end;
            }
        }
    };
    for item in content.items() {
        match item {
            markdown::Item::Paragraph(text) | markdown::Item::Heading(_, text) => {
                check_text(text);
            }
            markdown::Item::Table { columns, .. } => {
                for column in columns {
                    for item in &column.header {
                        if let markdown::Item::Paragraph(text) = item {
                            check_text(text);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    assert_eq!(found, content.math().len());
    assert_eq!(found, 4);
}

#[test]
fn malformed_math_is_still_extracted_for_fallback() {
    let content = MarkdownContent::from_markdown("broken $\\nope{x}$");
    assert_eq!(content.math().len(), 1);
    assert_eq!(content.math()[0].source, "\\nope{x}");
    assert!(!content.math()[0].display);
}

// ── image markers ───────────────────────────────────────────────────

/// Markers carry one path per line and round-trip through the parser.
#[test]
fn image_markers_round_trip() {
    use crabot::chat::{image_marker_message, image_marker_paths};
    use genai::chat::ChatMessage;

    let msg = image_marker_message(&["a.png".to_string(), "sub/b.jpg".to_string()]);
    assert_eq!(image_marker_paths(&msg).unwrap(), ["a.png", "sub/b.jpg"]);

    // A `]` inside the path survives — only the trailing one closes the marker.
    let odd = image_marker_message(&["we[ird].png".to_string()]);
    assert_eq!(image_marker_paths(&odd).unwrap(), ["we[ird].png"]);

    for msg in [
        ChatMessage::user("hello"),
        ChatMessage::assistant("[image: a.png]"),
        ChatMessage::user("[image: a.png] plus a question"),
        ChatMessage::user(""),
    ] {
        assert!(image_marker_paths(&msg).is_none(), "{msg:?}");
    }
}

/// Omission notices travel with the markers: the attached paths still parse,
/// and a message whose pictures were all dropped stops looking like a marker.
#[test]
fn image_markers_skip_omission_notices() {
    use crabot::chat::{image_marker_message, image_marker_paths, image_marker_text};
    use genai::chat::ChatMessage;

    let kept = image_marker_text(
        &["a.png".to_string()],
        &[(
            "b.png".to_string(),
            "this request's image budget is full".to_string(),
        )],
    );
    let msg = ChatMessage::user(kept);
    assert_eq!(image_marker_paths(&msg).unwrap(), ["a.png"]);

    let dropped = image_marker_text(
        &[],
        &[("b.png".to_string(), "it could not be encoded".to_string())],
    );
    assert!(image_marker_paths(&ChatMessage::user(dropped)).is_none());

    // An active marker still round-trips when nothing was dropped.
    let plain = image_marker_message(&["a.png".to_string()]);
    assert_eq!(image_marker_paths(&plain).unwrap(), ["a.png"]);
}
