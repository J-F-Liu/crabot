//! GPUI rendering of tool calls, tool results, and the `ask` tool UI.

use crabot::chat::{Turn, streaming_tool_ids, tool_items};
use crabot::i18n::Lang;
use crabot::user::AttachmentKind;
use gpui_kit::base::{SelectableText, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, Styled as _, WeakEntity, div, img, px,
};

use super::center_pane::{PREVIEW_MAX_HEIGHT, PREVIEW_MAX_WIDTH};
use super::search_highlight::{SearchRef, highlighted_text};
use super::tool_view::{self, ArgRow, EditRow, TodoState};
use crate::app::session_state::{ASK_EXTEND_SECS, AskAction, AskRequest};
use crate::app::{AttachmentPreview, ConversationEvent, Message, PreviewContent, SessionTab};
use crate::app_view::{AppView, Bindings, FieldKey};
use crate::widgets::on_message;
use gpui_kit::StatefulInteractiveElement as _;
use gpui_kit::StyledImage as _;

/// Live-render window; the final result replaces this view on finish.
const STREAMING_RENDER_WINDOW: usize = 16 * 1024;
const TEXT_PREVIEW_MAX_HEIGHT: f32 = 260.0;

/// Last `window` bytes of `s` on a UTF-8 boundary, plus the bytes skipped.
fn tail_window(s: &str, window: usize) -> (&str, usize) {
    if s.len() <= window {
        return (s, 0);
    }
    let start = s.floor_char_boundary(s.len() - window);
    (&s[start..], start)
}

/// Selectable text with optional search highlighting and optional monospace font.
pub(crate) fn selectable_text(
    id: impl Into<ElementId>,
    text: impl Into<gpui_kit::SharedString>,
    size: f32,
    mono: bool,
    search: SearchRef<'_>,
    cx: &App,
) -> AnyElement {
    let text: gpui_kit::SharedString = text.into();
    let mut selectable = SelectableText::new(id, text.clone()).in_paint_order();
    if let Some(matcher) = search {
        selectable = selectable
            .highlights(matcher.text_highlights(text.as_str(), cx.theme().warning.opacity(0.35)));
    }
    let mut wrapper = div().w_full().text_size(px(size)).child(selectable);
    if mono {
        wrapper = wrapper.font_family(cx.theme().mono_font_family.clone());
    }
    wrapper.into_any_element()
}

fn ask_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    event: AskAction,
    root: &WeakEntity<AppView>,
) -> Button {
    Button::new(id)
        .label(label.into())
        .small()
        .on_click(on_message(
            root,
            Message::Conversation(ConversationEvent::AskAction(event)),
        ))
}

/// Interactive response controls for the builtin ask tool.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ask_view(
    request: &AskRequest,
    input: &str,
    custom_input: bool,
    seconds_left: u64,
    font_scale: f32,
    lang: Lang,
    root: &WeakEntity<AppView>,
    bindings: &Bindings,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let extend_label =
        lang.tr("Extend +{} min")
            .replacen("{}", &(ASK_EXTEND_SECS / 60).to_string(), 1);
    let countdown = h_flex()
        .gap_2()
        .items_center()
        .child(
            Label::new(lang.tr("⏳ {seconds_left}s left").replacen(
                "{seconds_left}",
                &seconds_left.to_string(),
                1,
            ))
            .text_color(muted),
        )
        .child(
            ask_button("ask-extend", extend_label, AskAction::Extend, root)
                .disabled(seconds_left == 0),
        );
    let header = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .child(Label::new(lang.tr("🤖 LLM asks:")))
        .child(countdown);

    let input_widget = || {
        if let Some(entity) = bindings.input(&FieldKey::AskAnswer) {
            Input::new(&entity).w_full().into_any_element()
        } else {
            div().into_any_element()
        }
    };

    let controls: AnyElement = if request.options.is_empty() {
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(div().flex_1().min_w_0().child(input_widget()))
            .child(
                ask_button("ask-ok", lang.tr("Ok"), AskAction::Ok, root)
                    .primary()
                    .disabled(input.is_empty()),
            )
            .child(ask_button(
                "ask-you-decide",
                lang.tr("You decide"),
                AskAction::YouDecide,
                root,
            ))
            .into_any_element()
    } else {
        let mut options_col = v_flex().w_full().gap_1();
        for (index, option) in request.options.iter().enumerate() {
            let check = if option == input { "✓" } else { " " };
            let label = format!("{check}  {option}");
            options_col = options_col.child(
                Button::new(("ask-option", index))
                    .label(label)
                    .ghost()
                    .small()
                    .on_click(on_message(
                        root,
                        Message::Conversation(ConversationEvent::AskAction(
                            AskAction::OptionSelected(option.clone()),
                        )),
                    )),
            );
        }
        if custom_input {
            options_col = options_col.child(
                h_flex()
                    .w_full()
                    .child(div().flex_1().min_w_0().child(input_widget())),
            );
        }
        let action_row = h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .justify_end()
            .child(
                ask_button("ask-ok", lang.tr("Ok"), AskAction::Ok, root)
                    .primary()
                    .disabled(input.is_empty()),
            )
            .child(ask_button(
                "ask-enter-answer",
                lang.tr("Enter my answer"),
                AskAction::EnterAnswer,
                root,
            ))
            .child(ask_button(
                "ask-you-decide",
                lang.tr("You decide"),
                AskAction::YouDecide,
                root,
            ));
        options_col.child(action_row).into_any_element()
    };

    v_flex()
        .w_full()
        .p_3()
        .gap_2()
        .child(header)
        .child(selectable_text(
            "ask-question",
            &request.question,
            14.0 * font_scale,
            false,
            None,
            cx,
        ))
        .child(controls)
        .into_any_element()
}

/// Completed ask tool result: question, read-only options, and the answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ask_result_view(
    args: &serde_json::Value,
    result: &Result<String, String>,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    row_key: u64,
    item_index: usize,
    cx: &App,
) -> AnyElement {
    let question = args
        .get("question")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let options: Vec<&str> = args
        .get("options")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let (answer, is_ok) = match result {
        Ok(s) => (s.as_str(), true),
        Err(e) => (e.as_str(), false),
    };
    let answer_label = lang.tr(if is_ok { "Answer" } else { "Error" });
    let answer_color = if is_ok {
        cx.theme().success
    } else {
        cx.theme().danger
    };

    let answer_row = |label: &str| {
        h_flex()
            .w_full()
            .gap_1()
            .child(Label::new(format!("{label}:")).text_color(answer_color))
            .child(selectable_text(
                format!("ask-res-a-{row_key}-{item_index}"),
                answer,
                13.0 * font_scale,
                false,
                search,
                cx,
            ))
    };

    let mut col = v_flex().w_full().gap_2().child(selectable_text(
        format!("ask-res-q-{row_key}-{item_index}"),
        question,
        14.0 * font_scale,
        false,
        search,
        cx,
    ));

    if !options.is_empty() {
        col = col.child(Label::new(if options.contains(&answer) {
            format!("{answer_label}:")
        } else {
            format!("{}:", lang.tr("Options"))
        }));
        for (i, option) in options.iter().enumerate() {
            let check = if *option == answer { "✓" } else { " " };
            col = col.child(selectable_text(
                format!("ask-res-opt-{row_key}-{item_index}-{i}"),
                format!("{check}  {option}"),
                13.0 * font_scale,
                false,
                search,
                cx,
            ));
        }
        if !options.contains(&answer) {
            col = col.child(answer_row(answer_label));
        }
    } else {
        col = col.child(answer_row(answer_label));
    }

    col.into_any_element()
}

fn diff_line(
    marker: &str,
    content: &str,
    font_scale: f32,
    search: SearchRef<'_>,
    id: String,
    cx: &App,
) -> AnyElement {
    div()
        .w_full()
        .font_family(cx.theme().mono_font_family.clone())
        .child(selectable_text(
            id,
            format!("{marker} {content}"),
            12.0 * font_scale,
            true,
            search,
            cx,
        ))
        .into_any_element()
}

/// Muted, search-highlighted timestamp for turn and tool headers.
pub(crate) fn timestamp_text(
    timestamp: &str,
    font_scale: f32,
    search: SearchRef<'_>,
    cx: &App,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .text_size(px(11.0 * font_scale))
        .text_color(cx.theme().muted_foreground)
        .child(highlighted_text(timestamp.to_owned(), search, cx))
        .into_any_element()
}

fn arg_row_element(
    row: ArgRow,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    uid: &mut u64,
    cx: &App,
) -> AnyElement {
    match row {
        ArgRow::Text { key, value } => h_flex()
            .w_full()
            .gap_2()
            .items_start()
            .child(
                div()
                    .flex_shrink_0()
                    .child(highlighted_text(format!("{key}:"), search, cx)),
            )
            .child(div().flex_1().min_w_0().child(selectable_text(
                next_uid(uid),
                &value,
                12.0 * font_scale,
                true,
                search,
                cx,
            )))
            .into_any_element(),
        ArgRow::OffsetLimit { offset, limit } => selectable_text(
            next_uid(uid),
            format!("offset: {offset}  limit: {limit}"),
            12.0 * font_scale,
            true,
            search,
            cx,
        ),
        ArgRow::Edits(edits) => {
            let mut col = v_flex().w_full().gap_1().child(
                Label::new(
                    lang.tr("{} edit(s)")
                        .replacen("{}", &edits.len().to_string(), 1),
                )
                .text_color(cx.theme().muted_foreground),
            );
            for (i, edit) in edits.into_iter().enumerate() {
                col = col.child(
                    Label::new(lang.tr("Edit #{}").replacen("{}", &(i + 1).to_string(), 1))
                        .id(("edit-row", i))
                        .text_color(cx.theme().muted_foreground),
                );
                match edit {
                    EditRow::Edit { old_text, new_text } => {
                        col = col
                            .child(diff_line(
                                "−",
                                &old_text,
                                font_scale,
                                search,
                                format!("diff-{}", next_uid(uid)),
                                cx,
                            ))
                            .child(diff_line(
                                "+",
                                &new_text,
                                font_scale,
                                search,
                                format!("diff-{}", next_uid(uid)),
                                cx,
                            ));
                    }
                    EditRow::Invalid(raw) => {
                        col = col.child(diff_line(
                            "⚠",
                            &raw,
                            font_scale,
                            search,
                            format!("diff-{}", next_uid(uid)),
                            cx,
                        ));
                    }
                }
            }
            col.into_any_element()
        }
        ArgRow::Todo(rows) => {
            let mut col = v_flex().w_full().gap_1();
            for row in rows {
                let tag = match row.state {
                    TodoState::Pending => Tag::secondary(),
                    TodoState::InProgress => Tag::info(),
                    TodoState::Completed => Tag::success(),
                    TodoState::Invalid => Tag::danger(),
                }
                .xsmall()
                .child(lang.tr(row.state.label_key()));
                col = col.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(div().flex_1().min_w_0().child(selectable_text(
                            next_uid(uid),
                            &row.content,
                            12.0 * font_scale,
                            true,
                            search,
                            cx,
                        )))
                        .child(tag),
                );
            }
            col.into_any_element()
        }
    }
}

fn arg_rows_view(
    rows: Vec<ArgRow>,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    uid: &mut u64,
    cx: &App,
) -> AnyElement {
    let mut col = v_flex().w_full().gap_1();
    for row in rows {
        let row_id = next_uid(uid);
        col = col.child(
            div()
                .id(format!("arg-row-{row_id}"))
                .w_full()
                .child(arg_row_element(row, font_scale, search, lang, uid, cx)),
        );
    }
    col.into_any_element()
}

/// Live view of a running tool's output buffer (tail window only, mono text).
fn streaming_result_text(
    buffer: &str,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    uid: &mut u64,
    cx: &App,
) -> AnyElement {
    let (shown, skipped) = tail_window(buffer, STREAMING_RENDER_WINDOW);
    let mut col = v_flex()
        .w_full()
        .gap_1()
        .child(Label::new(lang.tr("Running…")));
    if skipped > 0 {
        col = col.child(
            Label::new(
                lang.tr("… {skipped} bytes of earlier output hidden …")
                    .replacen("{skipped}", &skipped.to_string(), 1),
            )
            .text_color(cx.theme().muted_foreground),
        );
    }
    col.child(selectable_text(
        format!("stream-{}", next_uid(uid)),
        shown,
        13.0 * font_scale,
        true,
        search,
        cx,
    ))
    .into_any_element()
}

fn next_uid(uid: &mut u64) -> u64 {
    let value = *uid;
    *uid += 1;
    value
}

/// Tool result text (success or error).
fn result_text(
    result: &Result<String, String>,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    uid: &mut u64,
    cx: &App,
) -> AnyElement {
    let (display, is_ok) = match result {
        Ok(text) => (text.as_str(), true),
        Err(text) => (text.as_str(), false),
    };
    let mut col = v_flex().w_full().gap_1().child(
        Label::new(lang.tr(if is_ok { "Result" } else { "Error" })).text_color(if is_ok {
            cx.theme().primary
        } else {
            cx.theme().danger
        }),
    );
    let text = selectable_text(
        format!("{}-{}", if is_ok { "res" } else { "err" }, next_uid(uid)),
        display,
        13.0 * font_scale,
        true,
        search,
        cx,
    );
    col = col.child(if is_ok {
        text
    } else {
        div()
            .w_full()
            .text_color(cx.theme().danger)
            .child(text)
            .into_any_element()
    });
    col.into_any_element()
}

/// Picture path a successful tool result attached, if any.
fn attached_image_path(result: Option<&Result<String, String>>) -> Option<&str> {
    crabot::tools::image_result_path(result?.as_ref().ok()?)
}

/// Body of an expanded attachment or tool-image preview.
pub(crate) fn preview_body(
    preview: &AttachmentPreview,
    row_key: u64,
    item_index: usize,
    font_scale: f32,
    search: SearchRef<'_>,
    lang: Lang,
    cx: &App,
) -> AnyElement {
    let id_key = format!("{row_key}-{item_index}");
    match preview {
        AttachmentPreview::Loading(_) => Label::new(lang.tr("Loading…"))
            .id(format!("preview-loading-{id_key}"))
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
        AttachmentPreview::Failed(reason) => div()
            .w_full()
            .text_color(cx.theme().danger)
            .child(selectable_text(
                format!("preview-err-{id_key}"),
                lang.tr("Failed to load attachment: {reason}")
                    .replacen("{reason}", reason, 1),
                12.0 * font_scale,
                false,
                search,
                cx,
            ))
            .into_any_element(),
        AttachmentPreview::Ready(PreviewContent::Image {
            image,
            width,
            height,
        }) => {
            let w = (*width).max(1) as f32;
            let h = (*height).max(1) as f32;
            let scale = (PREVIEW_MAX_WIDTH / w).min(PREVIEW_MAX_HEIGHT / h).min(1.0);
            img(image.clone())
                .w(px(w * scale))
                .h(px(h * scale))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        }
        AttachmentPreview::Ready(PreviewContent::Text(content)) => div()
            .id(format!("preview-scroll-{id_key}"))
            .w_full()
            .max_h(px(TEXT_PREVIEW_MAX_HEIGHT))
            .overflow_y_scroll()
            .p_2()
            .font_family(cx.theme().mono_font_family.clone())
            .child(selectable_text(
                format!("preview-text-{id_key}"),
                content.as_ref(),
                12.0 * font_scale,
                true,
                search,
                cx,
            ))
            .into_any_element(),
    }
}

/// Render a Tool or Temp turn's items in the GPUI center pane.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tool_turn_block(
    msg: &Turn,
    flat_turn: usize,
    row_key: u64,
    tab: &SessionTab,
    lang: Lang,
    font_scale: f32,
    root: &WeakEntity<AppView>,
    cx: &App,
) -> AnyElement {
    let search = tab.search.matcher();
    let dialog_index = super::center_pane::dialog_index_for_flat_turn(&tab.session, flat_turn);
    let streaming_ids = dialog_index
        .map(|di| streaming_tool_ids(&tab.session.dialogs[di]))
        .unwrap_or_default();
    let items = tool_items(msg, &streaming_ids);
    let mut outer = v_flex().w_full().gap_2().p_2();
    if items.is_empty() {
        return outer.into_any_element();
    }

    let mut uid = row_key.wrapping_mul(4096);
    for (idx, (name, args, result, ts, streaming)) in items.into_iter().enumerate() {
        let badge_label = lang.tr("Tool - {name}").replacen("{name}", name, 1);
        let badge = Tag::secondary()
            .small()
            .child(highlighted_text(badge_label, search, cx));
        let completed = result.is_some() && !streaming;
        let (status_label, status_color) = match (result, streaming) {
            (Some(Ok(_)), false) => ("✓", cx.theme().success),
            (Some(Err(_)), false) => ("✗", cx.theme().danger),
            _ => ("⏳", cx.theme().muted_foreground),
        };
        let status_icon = Label::new(status_label).text_color(status_color);
        let tool_header = |badge: Tag, status_icon: Label, ts: &str, expanded: Option<bool>| {
            let mut header = h_flex().w_full().gap_2().items_center();
            if let Some(expanded) = expanded {
                let icon = if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                header = header.child(
                    Icon::from(icon)
                        .text_color(cx.theme().muted_foreground)
                        .size(px(14.0)),
                );
            }
            header
                .child(badge)
                .child(status_icon)
                .child(div().flex_1())
                .child(timestamp_text(ts, font_scale, search, cx))
        };
        let mut item_col = v_flex()
            .id(format!("tool-item-{row_key}-{idx}"))
            .w_full()
            .gap_2();

        if streaming {
            item_col = item_col
                .child(tool_header(badge, status_icon, ts, None))
                .child(arg_rows_view(
                    tool_view::arg_rows(name, args),
                    font_scale,
                    search,
                    lang,
                    &mut uid,
                    cx,
                ));
            if let Some(Ok(buffer)) = result {
                item_col = item_col.child(streaming_result_text(
                    buffer, font_scale, search, lang, &mut uid, cx,
                ));
            }
            outer = outer.child(item_col);
            continue;
        }

        if tool_view::renders_own_view(name) && completed {
            item_col = item_col
                .child(tool_header(badge, status_icon, ts, None))
                .child(ask_result_view(
                    args,
                    result.unwrap(),
                    font_scale,
                    search,
                    lang,
                    row_key,
                    idx,
                    cx,
                ));
            outer = outer.child(item_col);
            continue;
        }

        let expanded = completed && tab.expanded_turns.contains(&(flat_turn, idx));
        let mut header = tool_header(badge, status_icon, ts, completed.then_some(expanded))
            .id(format!("tool-header-{row_key}-{idx}"));
        if completed {
            header = header
                .cursor_pointer()
                .aria_label(lang.tr("Toggle tool details"))
                .on_click(on_message(
                    root,
                    Message::Conversation(ConversationEvent::ToggleTurnExpand(flat_turn, idx)),
                ));
        }
        item_col = item_col.child(header);

        if expanded {
            item_col = item_col
                .child(arg_rows_view(
                    tool_view::arg_rows(name, args),
                    font_scale,
                    search,
                    lang,
                    &mut uid,
                    cx,
                ))
                .child(result_text(
                    result.unwrap(),
                    font_scale,
                    search,
                    lang,
                    &mut uid,
                    cx,
                ));
        } else {
            item_col = item_col.child(arg_rows_view(
                tool_view::preview_rows(name, args),
                font_scale,
                search,
                lang,
                &mut uid,
                cx,
            ));
        }

        if let Some(path) = attached_image_path(result) {
            let preview = tab.attachment_previews.get(path);
            let label = lang.tr(if preview.is_some() {
                "Hide image"
            } else {
                "Show image"
            });
            let toggle_row = h_flex().w_full().gap_2().items_center().child(
                Button::new(format!("tool-image-{row_key}-{idx}"))
                    .label(label)
                    .icon(IconName::Eye)
                    .ghost()
                    .small()
                    .on_click(on_message(
                        root,
                        Message::Conversation(ConversationEvent::ToggleAttachmentPreview(
                            path.to_string(),
                            AttachmentKind::Image,
                        )),
                    )),
            );
            item_col = item_col.child(toggle_row);
            if let Some(preview) = preview {
                item_col = item_col.child(preview_body(
                    preview, row_key, idx, font_scale, search, lang, cx,
                ));
            }
        }
        outer = outer.child(item_col);
    }

    outer.into_any_element()
}
