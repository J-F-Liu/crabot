//! Static HTML export for the currently-viewed session, mirroring the center
//! pane's layout and collapse state with native `<details>` elements.
//! Session images are embedded as `data:` URIs; Markdown local paths are
//! deliberately never resolved so LLM-authored text cannot read local files.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::Engine as _;
use crabot::chat::{Dialog, Turn, TurnBody, markdown_options, streaming_tool_ids, tool_items};
use crabot::i18n::Lang;
use crabot::session::Session;
use crabot::tools::ImageBudget;
use crabot::user::AttachmentKind;
use pulldown_cmark::{Event, Tag, html};
use serde_json::Value;

use super::theme;
use super::tool_view::{self, ArgRow, EditRow, TodoRow, TodoState};

/// Write a formatted string into `out`, ignoring the infallible `fmt::Error`.
macro_rules! w {
    ($out:expr, $($arg:tt)*) => {{
        let _ = write!($out, $($arg)*);
    }};
}

/// Content-Security-Policy for the exported page: no scripts, no remote
/// fetches (images included) — the file is opened in a real browser with
/// LLM-derived content, so it must not execute anything or phone home.
const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:";

/// Outcome of an HTML export attempt.
#[derive(Debug, Clone)]
pub(crate) enum ExportOutcome {
    /// The save dialog was cancelled.
    Cancelled,
    /// The file was written and opened in the default browser.
    Saved,
    /// The file was written but could not be opened in a browser.
    SavedButNotOpened(String),
    /// The export failed (e.g. the file could not be written).
    Failed(String),
}

/// Shared rendering context for a single export pass.
struct RenderCtx<'a> {
    expanded_dialogs: &'a HashSet<usize>,
    expanded_turns: &'a HashSet<(usize, usize)>,
    lang: Lang,
    images: ImageEmbedder<'a>,
}

/// Export budget: sharp enough to read, small enough to keep pages portable.
const EXPORT_IMAGE_BUDGET: ImageBudget = ImageBudget {
    max_pixels: 2_000_000,
    max_side: 1600,
    max_bytes: 1_500_000,
};

/// Resolves session image paths and embeds each file once as a `data:` URI.
struct ImageEmbedder<'a> {
    workspace: &'a Path,
    cache: RefCell<HashMap<PathBuf, Option<Rc<str>>>>,
}

impl<'a> ImageEmbedder<'a> {
    fn new(workspace: &'a Path) -> Self {
        Self {
            workspace,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// `data:` URI for a session image path; `None` when it cannot be embedded.
    /// Failures are cached too, so repeats skip disk I/O.
    fn data_uri(&self, path: &str) -> Option<Rc<str>> {
        let resolved = crabot::tools::resolve_path(path, self.workspace)
            .inspect_err(|error| {
                tracing::warn!(path, %error, "export image path could not be resolved");
            })
            .ok()?;
        let cached = self.cache.borrow().get(&resolved).cloned();
        if let Some(uri) = cached {
            return uri;
        }
        let uri = encode_data_uri(&resolved);
        self.cache.borrow_mut().insert(resolved, uri.clone());
        uri
    }
}

/// Encode one image file within [`EXPORT_IMAGE_BUDGET`] as a `data:` URI.
fn encode_data_uri(path: &Path) -> Option<Rc<str>> {
    let encoded = crabot::tools::encode_for_request(path, &EXPORT_IMAGE_BUDGET)
        .inspect_err(|error| {
            tracing::warn!(path = %path.display(), %error, "failed to encode image for export");
        })
        .ok()?;
    let payload = base64::engine::general_purpose::STANDARD.encode(&encoded.data);
    Some(Rc::from(format!(
        "data:{};base64,{payload}",
        encoded.media_type
    )))
}

/// Render the whole session as a standalone HTML document.
pub(crate) fn render_session_html(
    session: &Session,
    title: &str,
    lang: Lang,
    expanded_dialogs: &HashSet<usize>,
    expanded_turns: &HashSet<(usize, usize)>,
) -> String {
    let ctx = RenderCtx {
        expanded_dialogs,
        expanded_turns,
        lang,
        images: ImageEmbedder::new(&session.workspace),
    };
    let mut body = String::new();

    // ── header ────────────────────────────────────────────────────
    w!(body, "<header class=\"session-header\">");
    w!(body, "<h1>{}</h1>", escape_html(title));
    let mut meta = Vec::new();
    if let Some(model) = session.model.as_ref() {
        meta.push(
            lang.tr("Model: {model_id}")
                .replacen("{model_id}", &escape_html(&model.model_id), 1)
                .to_string(),
        );
    }
    let created_at = session.created_at_text();
    meta.push(
        lang.tr("Created: {}")
            .replacen("{}", &escape_html(&created_at), 1)
            .to_string(),
    );
    if !meta.is_empty() {
        w!(
            body,
            "<div class=\"session-meta\">{}</div>",
            meta.join(" · ")
        );
    }
    w!(body, "</header>");

    // ── dialogs ───────────────────────────────────────────────────
    w!(body, "<div class=\"dialogs\">");
    let mut flat_idx = 0usize;
    for (di, dialog) in session.dialogs.iter().enumerate() {
        render_dialog(dialog, di, &mut flat_idx, &ctx, &mut body);
    }
    w!(body, "</div>");

    let style_css = theme_css();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n<title>{}</title>\n<style>{STYLE}{style_css}</style>\n</head>\n<body>\n<main class=\"session\">{body}</main>\n</body>\n</html>\n",
        escape_html(title),
    )
}

/// CSS variables for the active palette.
fn theme_css() -> String {
    let variables = [
        ("--bg", theme::color_bg()),
        ("--card", theme::color_card()),
        ("--header-bg", theme::color_header_bg()),
        ("--surface", theme::color_surface()),
        ("--text", theme::color_text_strong()),
        ("--muted", theme::color_muted()),
        ("--border", theme::color_border()),
        ("--primary", theme::color_accent()),
        ("--mode-badge-bg", theme::color_accent().scale_alpha(0.12)),
        ("--success", theme::color_success()),
        ("--danger", theme::color_danger_text()),
        (
            "--error-box-border",
            theme::color_danger_text().scale_alpha(0.4),
        ),
        ("--tool-accent", theme::color_tool_accent()),
        ("--user-bg", theme::color_user_bg()),
        ("--assistant-bg", theme::color_assistant_bg()),
        ("--tool-bg", theme::color_tool_bg()),
        ("--tool-content-bg", theme::color_tool_content_bg()),
        ("--tool-content-border", theme::color_tool_content_border()),
        ("--diff-del-bg", theme::color_diff_bg_del()),
        ("--diff-add-bg", theme::color_diff_bg_add()),
        ("--reasoning-bg", theme::color_reasoning_bg()),
        ("--reasoning-border", theme::color_reasoning_border()),
        ("--user-badge", theme::color_role_user()),
        ("--tool-badge", theme::color_role_tool()),
        ("--info", theme::color_info()),
        ("--code-bg", theme::color_code_bg()),
        ("--code-border", theme::color_code_border()),
        ("--code-text", theme::color_code_text()),
    ];
    let mut css = String::from(":root{");
    for (name, color) in variables {
        w!(css, "{name}:{};", css_color(color));
    }
    css.push('}');
    css
}

fn css_color(color: iced::Color) -> String {
    let r = (color.r * 255.0).round() as u8;
    let g = (color.g * 255.0).round() as u8;
    let b = (color.b * 255.0).round() as u8;
    if color.a >= 1.0 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("rgba({r},{g},{b},{})", color.a)
    }
}

/// Derive a filesystem-safe default file name from the session title.
pub(crate) fn default_export_filename(title: &str) -> String {
    let mut name: String = title
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect();
    name = name.trim().trim_matches('.').to_string();
    name = name.chars().take(120).collect();
    // Truncation can leave a trailing dot, which is invalid on some filesystems.
    name = name.trim_matches('.').to_string();
    if name.is_empty() {
        "session.html".to_string()
    } else {
        format!("{name}.html")
    }
}

// ── dialog rendering ──────────────────────────────────────────────

fn render_dialog(
    dialog: &Dialog,
    di: usize,
    flat_idx: &mut usize,
    ctx: &RenderCtx<'_>,
    out: &mut String,
) {
    let collapsed = !ctx.expanded_dialogs.contains(&di);
    let indicator = if collapsed { "⊞" } else { "⊟" };
    let title = dialog.display_title(di);
    let turn_count = dialog.turns.len();
    let turn_label = if turn_count == 1 {
        ctx.lang
            .tr("{} turn")
            .replacen("{}", &turn_count.to_string(), 1)
    } else {
        ctx.lang
            .tr("{} turns")
            .replacen("{}", &turn_count.to_string(), 1)
    };

    let open = if collapsed { "" } else { " open" };
    w!(out, "<details class=\"dialog\"{open}>");
    w!(out, "<summary class=\"dialog-header\">");
    w!(out, "<span class=\"indicator\">{indicator}</span>");
    if let Some(mode) = dialog.mode.as_ref() {
        w!(
            out,
            "<span class=\"mode-badge\">{}</span>",
            escape_html(mode.label(ctx.lang))
        );
    }
    w!(
        out,
        "<span class=\"dialog-title\">{}</span>",
        escape_html(&title)
    );
    w!(out, "<span class=\"turn-count\">{turn_label}</span>");
    w!(out, "</summary>");

    // Always emit the body so the native `<details>` element can expand a
    // collapsed dialog; the `open` attribute controls initial visibility.
    let streaming_ids = streaming_tool_ids(dialog);
    w!(out, "<div class=\"dialog-body\">");
    for turn in &dialog.turns {
        let i = *flat_idx;
        *flat_idx += 1;
        render_turn(turn, i, &streaming_ids, ctx, out);
    }
    w!(out, "</div>");
    w!(out, "</details>");
}

// ── turn rendering ────────────────────────────────────────────────

fn render_turn(
    turn: &Turn,
    i: usize,
    streaming_ids: &HashSet<&str>,
    ctx: &RenderCtx<'_>,
    out: &mut String,
) {
    match &turn.body {
        TurnBody::Tool(_) | TurnBody::Temp(_) => {
            render_tool_turn(turn, i, streaming_ids, ctx, out);
        }
        TurnBody::Text(_) => render_text_turn(turn, i, ctx, out),
        TurnBody::Attachment(_) => render_attachment_turn(turn, ctx, out),
    }
}

fn render_text_turn(turn: &Turn, i: usize, ctx: &RenderCtx<'_>, out: &mut String) {
    let TurnBody::Text(tc) = &turn.body else {
        unreachable!("render_text_turn called on non-Text turn")
    };

    let role_label = turn.role_label();
    // Bubble and badge CSS classes both match the lowercased role label.
    let css_class = role_label.to_lowercase();
    let has_content = !tc.content.trim().is_empty();
    // Display label follows the UI language; the CSS class stays English.
    let display_label = ctx.lang.tr(role_label);

    w!(out, "<div class=\"bubble {css_class}\">");
    if let Some(reasoning) = tc.reasoning.as_deref() {
        // Reasoning defaults to expanded, so membership inverts.
        let expanded = !ctx.expanded_turns.contains(&(i, 0));
        let indicator = if expanded { "▼" } else { "⏵" };
        let open = if expanded { " open" } else { "" };
        w!(out, "<details class=\"reasoning\"{open}>");
        w!(out, "<summary class=\"turn-header\">");
        render_turn_header(
            display_label,
            &css_class,
            Some(indicator),
            &turn.timestamp,
            out,
        );
        w!(out, "</summary>");
        w!(
            out,
            "<div class=\"reasoning-body markdown\">{}</div>",
            markdown_to_html(reasoning)
        );
        w!(out, "</details>");
    } else {
        w!(out, "<div class=\"turn-header\">");
        render_turn_header(display_label, &css_class, None, &turn.timestamp, out);
        w!(out, "</div>");
    }
    let distinct = if tc.reasoning.is_some() && has_content {
        " content-distinct"
    } else {
        ""
    };
    w!(
        out,
        "<div class=\"content markdown{distinct}\">{}</div>",
        markdown_to_html(&tc.content)
    );
    w!(out, "</div>");
}

fn render_attachment_turn(turn: &Turn, ctx: &RenderCtx<'_>, out: &mut String) {
    let TurnBody::Attachment(items) = &turn.body else {
        unreachable!("render_attachment_turn called on non-Attachment turn")
    };

    w!(out, "<div class=\"bubble user attachment\">");
    w!(out, "<div class=\"turn-header\">");
    render_turn_header(
        ctx.lang.tr("Attachment"),
        "user",
        None,
        &turn.timestamp,
        out,
    );
    w!(out, "</div>");
    w!(out, "<ul class=\"attachment-list\">");
    for item in items {
        let name = item.display_name();
        let uri = if item.kind == AttachmentKind::Image {
            ctx.images.data_uri(&item.path)
        } else {
            None
        };
        w!(out, "<li>");
        match uri {
            Some(uri) => {
                render_image_details("attachment-preview", item.kind.icon(), name, &uri, out)
            }
            None => w!(
                out,
                "<span class=\"attachment-icon\">{}</span>{}",
                item.kind.icon(),
                escape_html(name)
            ),
        }
        w!(out, "</li>");
    }
    w!(out, "</ul></div>");
}

fn render_badge(role_label: &str, badge_class: &str, out: &mut String) {
    w!(
        out,
        "<span class=\"badge badge-{badge_class}\">{}</span>",
        escape_html(role_label)
    );
}

/// Badge + optional indicator + timestamp, without the wrapping header tag.
fn render_turn_header(
    role_label: &str,
    badge_class: &str,
    indicator: Option<&str>,
    timestamp: &str,
    out: &mut String,
) {
    render_badge(role_label, badge_class, out);
    if let Some(indicator) = indicator {
        w!(out, "<span class=\"indicator\">{indicator}</span>");
    }
    w!(
        out,
        "<span class=\"timestamp\">{}</span>",
        escape_html(timestamp)
    );
}

fn render_tool_turn(
    turn: &Turn,
    i: usize,
    streaming_ids: &HashSet<&str>,
    ctx: &RenderCtx<'_>,
    out: &mut String,
) {
    let items = tool_items(turn, streaming_ids);
    if items.is_empty() {
        return;
    }

    w!(out, "<div class=\"bubble tool\">");
    for (idx, (name, args, result, ts, streaming)) in items.into_iter().enumerate() {
        if idx > 0 {
            w!(out, "<div class=\"tool-spacer\"></div>");
        }

        let badge = ctx.lang.tr("Tool - {name}").replacen("{name}", name, 1);
        let completed = result.is_some() && !streaming;
        let (status_icon, status_class) = match (result, streaming) {
            (Some(Ok(_)), false) => ("✓", "ok"),
            (Some(Err(_)), false) => ("✗", "err"),
            _ => ("⏳", "pending"),
        };

        // Running tool: header + args + live output, no expand/collapse.
        if streaming {
            w!(out, "<div class=\"tool-header\">");
            render_tool_header(&badge, status_icon, status_class, ts, None, out);
            w!(out, "</div>");
            render_args_rows(&tool_view::arg_rows(name, args), ctx.lang, out);
            if let Some(Ok(buffer)) = result {
                render_streaming_result(buffer, ctx.lang, out);
            }
            continue;
        }

        // Completed ask tool: question + answer without expand/collapse.
        if tool_view::renders_own_view(name) && completed {
            w!(out, "<div class=\"tool-header\">");
            render_tool_header(&badge, status_icon, status_class, ts, None, out);
            w!(out, "</div>");
            render_ask_result(args, result.unwrap(), ctx.lang, out);
            continue;
        }

        let expanded = completed && ctx.expanded_turns.contains(&(i, idx));
        let indicator = if expanded { "▼" } else { "⏵" };

        if completed {
            let open = if expanded { " open" } else { "" };
            w!(out, "<details class=\"tool-item\"{open}>");
            w!(out, "<summary class=\"tool-header\">");
            render_tool_header(&badge, status_icon, status_class, ts, Some(indicator), out);
            w!(out, "</summary>");
            w!(out, "<div class=\"tool-detail\">");
            render_args_rows(&tool_view::arg_rows(name, args), ctx.lang, out);
            render_result(result.unwrap(), ctx.lang, out);
            w!(out, "</div>");
            w!(out, "</details>");
            // Shown only while the adjacent `<details>` is collapsed.
            w!(out, "<div class=\"tool-preview\">");
            render_args_rows(&tool_view::preview_rows(name, args), ctx.lang, out);
            w!(out, "</div>");
            render_tool_image(result, ctx, out);
        } else {
            // Pending call: plain header + compact args, no expand control.
            w!(out, "<div class=\"tool-header\">");
            render_tool_header(&badge, status_icon, status_class, ts, None, out);
            w!(out, "</div>");
            render_args_rows(&tool_view::preview_rows(name, args), ctx.lang, out);
        }
    }
    w!(out, "</div>");
}

/// Badge + status + optional indicator + timestamp, without the wrapping
/// header tag — callers must wrap the output in a `.tool-header` element.
fn render_tool_header(
    badge: &str,
    status_icon: &str,
    status_class: &str,
    ts: &str,
    indicator: Option<&str>,
    out: &mut String,
) {
    render_badge(badge, "tool", out);
    w!(
        out,
        "<span class=\"status status-{status_class}\">{status_icon}</span>"
    );
    if let Some(indicator) = indicator {
        w!(out, "<span class=\"indicator\">{indicator}</span>");
    }
    w!(out, "<span class=\"timestamp\">{}</span>", escape_html(ts));
}

// ── tool arguments / results ──────────────────────────────────────

fn render_args_rows(rows: &[ArgRow], lang: Lang, out: &mut String) {
    for row in rows {
        match row {
            ArgRow::Text { key, value } => render_arg_row(key, value, out),
            ArgRow::OffsetLimit { offset, limit } => {
                render_arg_line(&format!("offset: {offset}  limit: {limit}"), out);
            }
            ArgRow::Edits(edits) => render_edits_table(edits, lang, out),
            ArgRow::Todo(items) => render_todo_table(items, lang, out),
        }
    }
}

fn render_arg_row(key: &str, value: &str, out: &mut String) {
    w!(
        out,
        "<div class=\"arg-row\"><span class=\"arg-key\">{}:</span><span class=\"arg-value\">{}</span></div>",
        escape_html(key),
        escape_html(value)
    );
}

fn render_arg_line(value: &str, out: &mut String) {
    w!(
        out,
        "<div class=\"arg-row\"><span class=\"arg-value\">{}</span></div>",
        escape_html(value)
    );
}

fn render_edits_table(edits: &[EditRow], lang: Lang, out: &mut String) {
    w!(out, "<div class=\"edits\">");
    let count = lang
        .tr("{} edit(s)")
        .replacen("{}", &edits.len().to_string(), 1);
    w!(
        out,
        "<div class=\"edits-header\"><span class=\"arg-key\">{}:</span><span class=\"arg-value muted\">{}</span></div>",
        escape_html(tool_view::EDITS_ARG),
        count
    );
    for (idx, edit) in edits.iter().enumerate() {
        let index = lang
            .tr("Edit #{}")
            .replacen("{}", &(idx + 1).to_string(), 1);
        w!(
            out,
            "<div class=\"edit-block\"><span class=\"edit-index\">{index}</span>"
        );
        match edit {
            EditRow::Edit { old_text, new_text } => {
                render_diff_row("−", "del", old_text, out);
                render_diff_row("+", "add", new_text, out);
            }
            EditRow::Invalid(raw) => render_diff_row("⚠", "del", raw, out),
        }
        w!(out, "</div>");
    }
    w!(out, "</div>");
}

fn render_diff_row(marker: &str, class: &str, content: &str, out: &mut String) {
    w!(
        out,
        "<div class=\"diff-row diff-{class}\"><span class=\"diff-marker\">{marker}</span><span class=\"diff-content\">{}</span></div>",
        escape_html(content)
    );
}

fn render_todo_table(items: &[TodoRow], lang: Lang, out: &mut String) {
    w!(out, "<div class=\"todo-table\">");
    w!(
        out,
        "<div class=\"todo-header\"><span class=\"todo-text\">{}</span><span class=\"todo-status\">{}</span></div>",
        lang.tr("Text"),
        lang.tr("Status")
    );
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            w!(out, "<div class=\"todo-divider\"></div>");
        }
        let class = match item.state {
            TodoState::Pending => "todo-pending",
            TodoState::InProgress => "todo-in-progress",
            TodoState::Completed => "todo-completed",
            TodoState::Invalid => "todo-invalid",
        };
        let status = lang.tr(item.state.label_key());
        w!(
            out,
            "<div class=\"todo-row\"><span class=\"todo-text\">{}</span><span class=\"todo-status {class}\">{status}</span></div>",
            escape_html(&item.content)
        );
    }
    w!(out, "</div>");
}

fn render_result(result: &Result<String, String>, lang: Lang, out: &mut String) {
    let (display, is_ok) = match result {
        Ok(s) => (s.as_str(), true),
        Err(e) => (e.as_str(), false),
    };
    let (label, class) = if is_ok {
        (lang.tr("Result"), "ok")
    } else {
        (lang.tr("Error"), "err")
    };
    render_result_box(label, class, display, out);
}

fn render_streaming_result(buffer: &str, lang: Lang, out: &mut String) {
    render_result_box(lang.tr("Running…"), "ok", buffer, out);
}

fn render_result_box(label: &str, class: &str, text: &str, out: &mut String) {
    w!(
        out,
        "<div class=\"result-box {class}\"><div class=\"result-label\">{label}</div><pre class=\"result-text\">{}</pre></div>",
        escape_html(text)
    );
}

/// Collapsible image block shared by attachments and tool-result images.
fn render_image_details(class: &str, icon: &str, name: &str, uri: &str, out: &mut String) {
    let name = escape_html(name);
    w!(
        out,
        "<details class=\"{class}\"><summary><span class=\"attachment-icon\">{icon}</span>{name}</summary><img src=\"{uri}\" alt=\"{name}\" loading=\"lazy\"></details>"
    );
}

/// Collapsible picture attached by a successful tool result, mirroring the center pane.
fn render_tool_image(
    result: Option<&Result<String, String>>,
    ctx: &RenderCtx<'_>,
    out: &mut String,
) {
    let Some(Ok(text)) = result else {
        return;
    };
    let Some(path) = crabot::tools::image_result_path(text) else {
        return;
    };
    let Some(uri) = ctx.images.data_uri(path) else {
        return;
    };
    let name = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);
    render_image_details("tool-image", "🖼️", name, &uri, out);
}

fn render_ask_result(args: &Value, result: &Result<String, String>, lang: Lang, out: &mut String) {
    let question = args
        .get("question")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let options: Vec<&str> = args
        .get("options")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let (answer, is_ok) = match result {
        Ok(s) => (s.as_str(), true),
        Err(e) => (e.as_str(), false),
    };
    let label = if is_ok {
        lang.tr("Answer")
    } else {
        lang.tr("Error")
    };
    let class = if is_ok { "ok" } else { "err" };

    w!(out, "<div class=\"ask-result\">");
    w!(
        out,
        "<div class=\"ask-question\">{}</div>",
        escape_html(question)
    );
    if options.is_empty() {
        render_ask_answer(label, class, answer, out);
    } else {
        let matched = options.contains(&answer);
        let header = if matched {
            format!("{label}:")
        } else {
            lang.tr("Options:").to_string()
        };
        w!(out, "<div class=\"result-label {class}\">{header}</div>");
        w!(out, "<div class=\"ask-options\">");
        for &opt in &options {
            let check = if opt == answer { "✓" } else { " " };
            w!(
                out,
                "<div class=\"ask-option\"><span class=\"ask-check\">{check}</span><span class=\"ask-option-text\">{}</span></div>",
                escape_html(opt)
            );
        }
        w!(out, "</div>");
        if !matched {
            render_ask_answer(label, class, answer, out);
        }
    }
    w!(out, "</div>");
}

fn render_ask_answer(label: &str, class: &str, answer: &str, out: &mut String) {
    w!(
        out,
        "<div class=\"ask-answer\"><span class=\"result-label {class}\">{label}: </span><span>{}</span></div>",
        escape_html(answer)
    );
}

// ── markdown / escaping ───────────────────────────────────────────

/// Escape table-cell math pipes and linkify bare URLs (matching the center
/// pane), then render Markdown to HTML with raw HTML and unsafe destinations
/// neutralized.
fn markdown_to_html(text: &str) -> String {
    let source = crabot::chat::markdown_source(text);
    let parser =
        pulldown_cmark::Parser::new_ext(&source, markdown_options()).map(|event| match event {
            Event::Html(text) => Event::Html(escape_html(&text).into()),
            Event::InlineHtml(text) => Event::InlineHtml(escape_html(&text).into()),
            Event::InlineMath(formula) => Event::Html(math_html(&formula, false).into()),
            Event::DisplayMath(formula) => Event::Html(math_html(&formula, true).into()),
            // Neutralize unsafe destinations; CSP can't restrict link navigation.
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => Event::Start(Tag::Link {
                link_type,
                dest_url: if is_safe_link_dest(&dest_url) {
                    dest_url
                } else {
                    "#".into()
                },
                title,
                id,
            }),
            // Markdown images are never resolved from disk (LLM-authored
            // paths must not read local files); remote http(s) images are
            // blocked by the page CSP.
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => Event::Start(Tag::Image {
                link_type,
                dest_url: if is_safe_image_dest(&dest_url) {
                    dest_url
                } else {
                    "".into()
                },
                title,
                id,
            }),
            other => other,
        });
    let mut html = String::new();
    html::push_html(&mut html, parser);
    html
}

/// Render a formula as inline SVG for the exported page, falling back to source.
fn math_html(source: &str, display: bool) -> String {
    let rgba = super::math::color_rgba(theme::color_text_strong());
    match crabot::math::render_formula(source, display, 14.0, rgba) {
        Ok(rendered) => {
            if display {
                format!("<span class=\"math math-display\">{}</span>", rendered.svg)
            } else {
                let descent = (rendered.height - rendered.baseline).max(0.0);
                format!(
                    "<span class=\"math math-inline\" style=\"vertical-align: -{descent}px\">{}</span>",
                    rendered.svg
                )
            }
        }
        Err(_) => {
            let raw = crabot::math::delimited_source(source, display);
            format!(
                "<span class=\"math math-fallback\">{}</span>",
                escape_html(&raw)
            )
        }
    }
}

/// Only `http(s)` link destinations are kept; everything else (`javascript:`,
/// `file:`, `data:`, …) is rewritten to a no-op fragment.
fn is_safe_link_dest(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

/// Image destinations may additionally be `data:` URIs (no network fetch).
fn is_safe_image_dest(url: &str) -> bool {
    is_safe_link_dest(url) || url.starts_with("data:")
}

/// Escape `& < > " '` for HTML text and quoted attributes.
fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    let _ = pulldown_cmark_escape::escape_html(&mut escaped, text);
    escaped
}

// ── styles ────────────────────────────────────────────────────────

const STYLE: &str = r#"
* { box-sizing: border-box; }
body {
  margin: 0;
  background: var(--bg);
  color: var(--text);
  font: 14px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
}
.session { max-width: 860px; margin: 0 auto; padding: 24px 16px 48px; }

.session-header {
  background: var(--header-bg);
  border: 1px solid var(--border);
  padding: 6px 14px;
  margin-bottom: 12px;
}
.session-header h1 {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  white-space: pre-wrap;
  word-break: break-word;
}
.session-meta { margin-top: 4px; font-size: 12px; color: var(--muted); }

.dialogs { display: flex; flex-direction: column; gap: 8px; }

.dialog { background: var(--card); border-radius: 10px; overflow: hidden; }
.dialog > summary { list-style: none; }
.dialog > summary::-webkit-details-marker { display: none; }
.dialog-header { display: flex; align-items: center; gap: 8px; padding: 8px 12px; cursor: pointer; }
.dialog-header .indicator { color: var(--primary); font-size: 10px; }
.dialog-title { font-weight: 700; font-size: 13px; word-break: break-word; }
.turn-count {
  margin-left: auto;
  background: var(--surface);
  color: var(--muted);
  border-radius: 10px;
  padding: 2px 8px;
  font-size: 10px;
  white-space: nowrap;
}
.mode-badge {
  background: var(--mode-badge-bg);
  color: var(--primary);
  font-size: 11px;
  font-weight: 600;
  border-radius: 8px;
  padding: 2px 8px;
  white-space: nowrap;
}
.dialog-body { display: flex; flex-direction: column; gap: 8px; padding: 8px 10px 10px; }

.bubble { border-radius: 12px; padding: 8px 10px; }
.bubble.user { background: var(--user-bg); }
.bubble.assistant, .bubble.system { background: var(--assistant-bg); }
.bubble.tool { background: var(--tool-bg); border-radius: 8px; }
.attachment-list { list-style: none; margin: 8px 0 0; padding: 0; display: flex; flex-direction: column; gap: 4px; }
.attachment-list li { font-size: 13px; }
.attachment-icon { margin-right: 6px; }
.attachment-preview > summary, .tool-image > summary {
  list-style: none;
  cursor: pointer;
}
.attachment-preview > summary::-webkit-details-marker,
.tool-image > summary::-webkit-details-marker { display: none; }
.attachment-preview > summary::before,
.tool-image > summary::before {
  content: "▸";
  color: var(--muted);
  font-size: 10px;
  margin-right: 6px;
}
.attachment-preview[open] > summary::before,
.tool-image[open] > summary::before { content: "▾"; }
.tool-image > summary { color: var(--tool-accent); font-size: 12px; }
.attachment-preview img, .tool-image img {
  display: block;
  margin-top: 6px;
  max-width: 100%;
  max-height: 360px;
  height: auto;
  border: 1px solid var(--border);
  border-radius: 6px;
}

.turn-header { display: flex; align-items: center; gap: 6px; }
.turn-header .indicator { color: var(--primary); font-size: 10px; }
.timestamp { margin-left: auto; font-size: 11px; color: var(--muted); white-space: nowrap; }

.badge { font-size: 12px; font-weight: 700; white-space: nowrap; }
.badge-user { color: var(--user-badge); }
.badge-assistant { color: var(--primary); }
.badge-system { color: var(--muted); }
.badge-tool { color: var(--tool-badge); }

.content { margin-top: 8px; }
.content.content-distinct { border: 1px solid var(--primary); border-radius: 6px; padding: 10px; }

.reasoning > summary { list-style: none; }
.reasoning > summary::-webkit-details-marker { display: none; }
.reasoning-body {
  background: var(--reasoning-bg);
  border: 1px solid var(--reasoning-border);
  border-radius: 6px;
  padding: 10px;
  margin-top: 8px;
  font-size: 13px;
}

.markdown > :first-child { margin-top: 0; }
.markdown > :last-child { margin-bottom: 0; }
.markdown p { margin: 0 0 8px; }
.markdown pre {
  background: var(--code-bg);
  color: var(--code-text);
  border: 1px solid var(--code-border);
  border-radius: 6px;
  padding: 8px 10px;
  overflow-x: auto;
  margin: 0 0 8px;
}
.markdown code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 13px;
}
.markdown pre code { background: none; padding: 0; }
.markdown :not(pre) > code { background: transparent; padding: 0; }
.markdown table { border-collapse: collapse; margin: 0 0 8px; }
.markdown th, .markdown td { border: 1px solid var(--border); padding: 4px 8px; }
.markdown a { color: var(--primary); }
.markdown .math svg { max-width: 100%; height: auto; }
.markdown .math-inline { display: inline-block; line-height: 0; max-width: 100%; overflow-x: auto; }
.markdown .math-inline svg { display: block; max-width: none; }
.markdown .math-display { display: block; overflow-x: auto; text-align: center; margin: 8px 0; }
.markdown .math-fallback { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; color: var(--muted); }
.markdown h1, .markdown h2, .markdown h3, .markdown h4, .markdown h5, .markdown h6 {
  font-size: 1em;
  margin: 8px 0;
}

.tool-spacer { height: 8px; }
.tool-header { display: flex; align-items: center; gap: 6px; }
.tool-item > summary { list-style: none; cursor: pointer; }
.tool-item > summary::-webkit-details-marker { display: none; }
.tool-header .indicator { color: var(--tool-accent); font-size: 10px; }
.status { font-size: 12px; }
.status.ok { color: var(--success); font-weight: 700; }
.status.err { color: var(--danger); font-weight: 700; }
.status.pending { color: var(--muted); }

.tool-detail { display: flex; flex-direction: column; gap: 6px; margin-top: 8px; }
.tool-preview { display: none; flex-direction: column; gap: 4px; margin-top: 8px; }
details.tool-item:not([open]) + .tool-preview { display: flex; }

.arg-row { display: flex; gap: 8px; align-items: baseline; padding: 0 10px; }
.arg-key { color: var(--tool-accent); font-weight: 700; font-size: 12px; white-space: nowrap; }
.arg-value {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
}
.arg-value.muted { color: var(--muted); }

.edits { display: flex; flex-direction: column; gap: 6px; }
.edits-header { display: flex; gap: 8px; }
.edits-header .arg-key { color: var(--muted); }
.edit-block { display: flex; flex-direction: column; gap: 4px; }
.edit-index { font-size: 11px; color: var(--muted); }
.diff-row { display: flex; gap: 6px; align-items: baseline; border-radius: 4px; padding: 2px 8px; }
.diff-row.diff-del { background: var(--diff-del-bg); }
.diff-row.diff-add { background: var(--diff-add-bg); }
.diff-marker { font-weight: 700; font-size: 13px; }
.diff-del .diff-marker { color: var(--danger); }
.diff-add .diff-marker { color: var(--success); }
.diff-content {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
}

.todo-table { border: 1px solid var(--tool-content-border); border-radius: 4px; padding: 4px; }
.todo-header, .todo-row { display: flex; gap: 8px; align-items: baseline; padding: 2px; }
.todo-header { font-size: 11px; color: var(--muted); font-weight: 700; }
.todo-text {
  flex: 1;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-word;
}
.todo-status { width: 96px; flex: none; font-size: 12px; font-weight: 700; }
.todo-pending { color: var(--muted); }
.todo-in-progress { color: var(--info); }
.todo-completed { color: var(--success); }
.todo-invalid { color: var(--danger); }
.todo-divider { height: 1px; background: var(--tool-content-border); }

.result-box { border: 1px solid var(--tool-content-border); border-radius: 6px; padding: 8px 10px; }
.result-box.ok { background: var(--tool-content-bg); }
.result-box.err { background: var(--diff-del-bg); border-color: var(--error-box-border); }
.result-label { font-size: 11px; font-weight: 700; }
.result-box.ok .result-label { color: var(--tool-accent); }
.result-box.err .result-label { color: var(--danger); }
.result-text {
  margin: 4px 0 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace;
  font-size: 13px;
  white-space: pre-wrap;
  word-break: break-word;
}

.ask-result {
  background: var(--tool-content-bg);
  border: 1px solid var(--tool-content-border);
  border-radius: 4px;
  padding: 10px 14px;
  margin-top: 8px;
}
.ask-question { margin-bottom: 8px; white-space: pre-wrap; }
.ask-options { display: flex; flex-direction: column; gap: 2px; }
.ask-option { display: flex; gap: 6px; }
.ask-check { width: 16px; flex: none; }
.ask-answer { margin-top: 4px; }
.ask-result .result-label.ok { color: var(--success); }
.ask-result .result-label.err { color: var(--danger); }
"#;
