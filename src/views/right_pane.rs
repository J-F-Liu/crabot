use std::collections::VecDeque;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, Window, div, px,
};

use crate::app::{App, LayoutEvent, Message, QueuedTask};
use crate::app_view::AppView;
use crate::widgets::{on_bool_message, on_message};
use crabot::i18n::Lang;
use crabot::model::TokenAmount;
use crabot::tools::{
    process,
    todo::{TodoItem, TodoStatus},
};
use gpui_kit::InteractiveElement as _;
use gpui_kit::StatefulInteractiveElement as _;

/// Identifies a collapsible right-pane section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneSection {
    ContextWindow,
    TokenUsage,
    Processes,
    TaskQueue,
    AccessedFiles,
    ModifiedFiles,
}

/// Expand/collapse state of the right-pane sections, shared across all
/// session tabs so switching sessions keeps the current layout.
#[derive(Debug)]
pub(crate) struct PaneSections {
    pub(crate) context_window: bool,
    pub(crate) token_usage: bool,
    pub(crate) processes: bool,
    pub(crate) task_queue: bool,
    pub(crate) accessed_files: bool,
    pub(crate) modified_files: bool,
}

impl Default for PaneSections {
    fn default() -> Self {
        Self {
            context_window: true,
            token_usage: true,
            processes: true,
            task_queue: true,
            accessed_files: true,
            modified_files: true,
        }
    }
}

/// Inset label-value row with a right-aligned monospace value.
fn token_row(id: &'static str, label: &str, value: String, cx: &GpuiApp) -> AnyElement {
    h_flex()
        .id(id)
        .w_full()
        .justify_between()
        .gap_2()
        .child(Label::new(label.to_string()))
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .child(Label::new(value)),
        )
        .into_any_element()
}

/// Token-derived display value, or an em dash when usage is unknown.
fn token_text(tokens: Option<&TokenAmount>, value: impl FnOnce(&TokenAmount) -> String) -> String {
    tokens.map(value).unwrap_or_else(|| "—".to_string())
}

/// Collapsible default ghost header row posting `TogglePaneSection`.
fn section_header(
    id: &'static str,
    title: String,
    expanded: bool,
    section: PaneSection,
    root: &WeakEntity<AppView>,
) -> Button {
    Button::new(id)
        .ghost()
        .w_full()
        .icon(if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .label(title)
        .on_click(on_message(root, Message::TogglePaneSection(section)))
}

/// Collapsed/expanded title of the context-window section.
fn context_window_title(
    cw: Option<u32>,
    tokens: Option<&TokenAmount>,
    expanded: bool,
    lang: Lang,
) -> String {
    match (cw, tokens) {
        (Some(cw), Some(tokens)) if !expanded => lang
            .tr("Context window: {:.1}%")
            .replace("{:.1}%", &format!("{:.1}%", tokens.context_fill_ratio(cw))),
        (Some(cw), _) => lang
            .tr("Context window ({cw})")
            .replace("{cw}", &cw.to_string()),
        (None, _) => lang.tr("Context window").to_string(),
    }
}

/// Collapsed title of the token-usage section.
fn token_usage_title(expanded: bool, cost: &str, lang: Lang) -> String {
    if expanded {
        lang.tr("Token Usage").to_string()
    } else {
        lang.tr("Token Usage: {}").replace("{}", cost)
    }
}

/// Current ACP server status text and whether it is an error.
fn acp_status(acp: &crate::acp::AcpState, lang: Lang) -> (String, bool) {
    if acp.stdio {
        (lang.tr("stdio (host-spawned)").to_string(), false)
    } else {
        match (&acp.error, acp.running) {
            (Some(error), _) => (error.clone(), true),
            (None, true) => (format!("http://{}", acp.addr), false),
            (None, false) => (lang.tr("Starting…").to_string(), false),
        }
    }
}

fn todo_section(todo_items: &[TodoItem], lang: Lang, cx: &GpuiApp) -> Option<AnyElement> {
    if todo_items.is_empty() {
        return None;
    }
    let mut col = v_flex()
        .w_full()
        .px_3()
        .pb_2()
        .gap_1()
        .child(Label::new(lang.tr("Todo List").to_string()).font_weight(FontWeight::BOLD));
    for (idx, item) in todo_items.iter().enumerate() {
        let (icon, color) = match item.status {
            TodoStatus::Pending => ("⏳", cx.theme().muted_foreground),
            TodoStatus::InProgress => ("🔄", cx.theme().info),
            TodoStatus::Completed => ("✅", cx.theme().success),
        };
        col = col.child(
            div()
                .id(("todo-row", idx))
                .pl(px(item.depth as f32 * 16.0))
                .text_color(color)
                .child(Label::new(format!("{icon} {}", item.text))),
        );
    }
    Some(col.into_any_element())
}

fn process_section(processes: &[process::RunningProcess], lang: Lang, cx: &GpuiApp) -> AnyElement {
    let mut col = v_flex().w_full().px_3().pb_2().gap_1();
    for (idx, p) in processes.iter().enumerate() {
        let owner = p.tab.map_or_else(String::new, |n| {
            lang.tr("Session {n} · ").replace("{n}", &n.to_string())
        });
        col = col.child(
            div()
                .id(("process-row", idx))
                .w_full()
                .font_family(cx.theme().mono_font_family.clone())
                .child(Label::new(format!("{owner}{}: {}", p.pid, p.command))),
        );
    }
    col.into_any_element()
}

fn task_queue_section(task_queue: &VecDeque<QueuedTask>, lang: Lang) -> AnyElement {
    let mut col = v_flex().w_full().px_3().pb_2().gap_1();
    for (idx, queued) in task_queue.iter().enumerate() {
        let mut origin = crate::views::modal::localize_tab_label(&queued.parent_label, lang);
        if let Some(mode) = queued.request.mode.as_deref() {
            origin.push_str(" · ");
            origin.push_str(mode);
        }
        col = col.child(
            h_flex()
                .id(("task-row", idx))
                .w_full()
                .items_center()
                .gap_1()
                .child(Label::new(origin))
                .child(Label::new(queued.label())),
        );
    }
    col.into_any_element()
}

/// Right-pane GPUI view: ACP controls, compact summary, sections, and restart bar.
pub(crate) fn right_pane_view(
    app: &App,
    root: &WeakEntity<AppView>,
    _window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = app.settings.language;
    let tab = app.conversation.viewing();
    let session = &tab.session;
    let formatted_cost = session.formatted_cost();
    let latest_usage = session.latest_usage();
    let token_amount = latest_usage.as_ref();
    let todo_items: Vec<TodoItem> = tab
        .todo_items
        .lock()
        .map(|items| items.clone())
        .unwrap_or_default();
    let model = app.current_model();
    let context_window = model.map(|m| m.context_window);
    let cw = context_window.filter(|&cw| cw > 0);

    // Fixed top bar: title, ACP and dark-preview switches, and collapse-pane button.
    let collapse_tip = lang.tr("Hide right pane");
    let collapse_btn = Button::new("right-pane-collapse")
        .ghost()
        .xsmall()
        .icon(IconName::PanelRightClose)
        .accessibility_label(collapse_tip)
        .tooltip(collapse_tip)
        .on_click(on_message(
            root,
            Message::Layout(LayoutEvent::ToggleRightPane),
        ));
    let acp_switch = Switch::new("acp-server-switch")
        .checked(app.acp.enabled)
        .label(lang.tr("ACP Server"))
        .accessibility_label(lang.tr("ACP Server"))
        .on_change(on_bool_message(root, |v| {
            Message::Acp(crate::acp::AcpMessage::Toggle(v))
        }));
    let mut top_bar = v_flex().w_full().p_2().gap_1().child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(Label::new(lang.tr("Session Info").to_string()).font_weight(FontWeight::BOLD))
            .child(collapse_btn),
    );
    let dark_switch = Switch::new("dark-theme-switch")
        .checked(app.layout.live_theme.is_dark())
        .label(lang.tr("Dark theme"))
        .accessibility_label(lang.tr("Dark theme"))
        .on_change(on_bool_message(root, |v| {
            Message::Layout(LayoutEvent::ToggleTheme(v))
        }));
    top_bar = top_bar.child(
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(acp_switch)
            .child(dark_switch),
    );
    if app.acp.enabled {
        let (status, is_err) = acp_status(&app.acp, lang);
        let color = if is_err {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        top_bar = top_bar.child(div().text_color(color).child(Label::new(status)));
    }

    // Fixed compact summary bar above the single scroll area.
    let fill_text = match (cw, token_amount) {
        (Some(cw), Some(tokens)) => format!("{:.1}%", tokens.context_fill_ratio(cw)),
        _ => "—".to_string(),
    };
    let summary = format!("{} {fill_text} · {formatted_cost}", lang.tr("Context:"));
    let summary_bar = h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .child(Label::new(summary));

    let mut body = v_flex().w_full().pb(px(20.0)).gap_1();

    // Context window section.
    let expanded = app.pane_sections.context_window;
    let mut section = v_flex().w_full().child(section_header(
        "section-context-window",
        context_window_title(cw, token_amount, expanded, lang),
        expanded,
        PaneSection::ContextWindow,
        root,
    ));
    if expanded {
        let pct = match (cw, token_amount) {
            (Some(cw), Some(tokens)) => tokens.context_fill_ratio(cw),
            _ => 0.0,
        };
        section = section
            .child(
                div()
                    .w_full()
                    .px_3()
                    .child(Progress::new("context-fill-progress").value(pct.clamp(0.0, 100.0))),
            )
            .child(
                v_flex()
                    .w_full()
                    .px_3()
                    .gap_1()
                    .child(token_row(
                        "token-row-prompt",
                        lang.tr("Prompt tokens:"),
                        token_text(token_amount, |t| t.prompt.to_string()),
                        cx,
                    ))
                    .child(token_row(
                        "token-row-cached",
                        lang.tr("Cached tokens:"),
                        token_text(token_amount, |t| (t.cache_read + t.cache_write).to_string()),
                        cx,
                    ))
                    .child(if let Some(cw) = cw {
                        token_row(
                            "token-row-fill-ratio",
                            lang.tr("Fill ratio:"),
                            token_text(token_amount, |t| {
                                format!("{:.1}%", t.context_fill_ratio(cw))
                            }),
                            cx,
                        )
                    } else {
                        div().into_any_element()
                    }),
            );
    }
    body = body.child(section);

    // Cumulative token usage section.
    let expanded = app.pane_sections.token_usage;
    let mut section = v_flex().w_full().child(section_header(
        "section-token-usage",
        token_usage_title(expanded, &formatted_cost, lang),
        expanded,
        PaneSection::TokenUsage,
        root,
    ));
    if expanded {
        let mut rows = v_flex()
            .w_full()
            .px_3()
            .gap_1()
            .child(token_row(
                "token-row-input",
                lang.tr("Input tokens:"),
                session.tokens.input.to_string(),
                cx,
            ))
            .child(token_row(
                "token-row-output",
                lang.tr("Output tokens:"),
                session.tokens.output.to_string(),
                cx,
            ))
            .child(token_row(
                "token-row-cache-read",
                lang.tr("Cache read:"),
                session.tokens.cache_read.to_string(),
                cx,
            ));
        if session.tokens.cache_write > 0 {
            rows = rows.child(token_row(
                "token-row-cache-write",
                lang.tr("Cache write:"),
                session.tokens.cache_write.to_string(),
                cx,
            ));
        }
        rows = rows
            .child(token_row(
                "token-row-session-cost",
                lang.tr("Session cost:"),
                formatted_cost.clone(),
                cx,
            ))
            .child(token_row(
                "token-row-requests",
                lang.tr("Num Requests:"),
                session.requests.to_string(),
                cx,
            ));
        if let Some(time) = session.updated_at_time() {
            rows = rows.child(token_row(
                "token-row-last-response",
                lang.tr("Last Response:"),
                time,
                cx,
            ));
        }
        section = section.child(rows);
    }
    body = body.child(section);

    if let Some(todos) = todo_section(&todo_items, lang, cx) {
        body = body.child(todos);
    }

    // Running processes.
    let processes = &app.running_processes;
    if !processes.is_empty() {
        let expanded = app.pane_sections.processes;
        let title = if expanded {
            lang.tr("Running Processes").to_string()
        } else {
            lang.tr("Running Processes: {}")
                .replace("{}", &processes.len().to_string())
        };
        let mut section = v_flex().w_full().child(section_header(
            "section-processes",
            title,
            expanded,
            PaneSection::Processes,
            root,
        ));
        if expanded {
            section = section.child(process_section(processes, lang, cx));
        }
        body = body.child(section);
    }

    // Queued sub-agent spawns.
    let task_queue = &app.conversation.task_queue;
    if !task_queue.is_empty() {
        let expanded = app.pane_sections.task_queue;
        let title = if expanded {
            lang.tr("Task Queue").to_string()
        } else {
            lang.tr("Task Queue: {}")
                .replace("{}", &task_queue.len().to_string())
        };
        let mut section = v_flex().w_full().child(section_header(
            "section-task-queue",
            title,
            expanded,
            PaneSection::TaskQueue,
            root,
        ));
        if expanded {
            section = section.child(task_queue_section(task_queue, lang));
        }
        body = body.child(section);
    }

    // Accessed files.
    if !session.accessed.files.is_empty() {
        let expanded = app.pane_sections.accessed_files;
        let mut section = v_flex().w_full().child(section_header(
            "section-accessed-files",
            lang.tr("Accessed Files").to_string(),
            expanded,
            PaneSection::AccessedFiles,
            root,
        ));
        if expanded {
            let mut files = v_flex().w_full().px_3().gap_1();
            for (idx, p) in session.accessed.files.iter().enumerate() {
                files = files.child(
                    div()
                        .id(("accessed-row", idx))
                        .w_full()
                        .text_color(if session.accessed_this_round(p) {
                            cx.theme().primary
                        } else {
                            cx.theme().foreground
                        })
                        .child(Label::new(p.clone())),
                );
            }
            section = section.child(files);
        }
        body = body.child(section);
    }

    // Modified files.
    if !session.modified.files.is_empty() {
        let expanded = app.pane_sections.modified_files;
        let show_revert_all = !tab.snapshot_files.is_empty() && !tab.running();
        let header_left = section_header(
            "section-modified-files",
            lang.tr("Modified Files").to_string(),
            expanded,
            PaneSection::ModifiedFiles,
            root,
        );
        let mut header_row = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .px_2()
            .gap_2()
            .child(div().flex_1().min_w_0().child(header_left));
        if show_revert_all {
            header_row = header_row.child(
                Button::new("revert-all-btn")
                    .outline()
                    .xsmall()
                    .label(lang.tr("Revert All"))
                    .on_click(on_message(root, Message::RevertAll)),
            );
        }
        let mut section = v_flex().w_full().child(header_row);
        if expanded {
            let tip = lang.tr("Diff snapshot vs. current file in VS Code");
            let mut files = v_flex().w_full().px_3().gap_1();
            for (idx, p) in session.modified.files.iter().enumerate() {
                let snapshotted = tab.snapshot_files.contains(p);
                let path_el: AnyElement = if snapshotted {
                    Button::new(("diff-file", idx))
                        .ghost()
                        .xsmall()
                        .w_full()
                        .label(p.clone())
                        .tooltip(tip)
                        .accessibility_label(tip)
                        .on_click(on_message(root, Message::OpenDiff(p.clone())))
                        .into_any_element()
                } else {
                    Label::new(p.clone()).into_any_element()
                };
                let mut row = h_flex()
                    .id(("modified-row", idx))
                    .w_full()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(path_el));
                if snapshotted && !tab.running() {
                    row = row.child(
                        Button::new(("revert-file", idx))
                            .outline()
                            .xsmall()
                            .label(lang.tr("Revert"))
                            .on_click(on_message(root, Message::RevertFile(p.clone()))),
                    );
                }
                files = files.child(row);
            }
            section = section.child(files);
        }
        if let Some(err) = &tab.modified_files_error {
            section = section.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(cx.theme().danger)
                            .child(Label::new(err.clone())),
                    )
                    .child(
                        Button::new("dismiss-revert-error")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .accessibility_label(lang.tr("Dismiss"))
                            .tooltip(lang.tr("Dismiss"))
                            .on_click(on_message(root, Message::DismissRevertError)),
                    ),
            );
        }
        body = body.child(section);
    }

    let scroll = div()
        .id("right-pane-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .child(body);

    let footer = h_flex().w_full().justify_center().px_3().py_2().child(
        Button::new("right-pane-restart")
            .outline()
            .label(lang.tr("Restart"))
            .on_click(on_message(root, Message::RestartApp)),
    );

    v_flex()
        .w_full()
        .h_full()
        .child(top_bar)
        .child(summary_bar)
        .child(scroll)
        .child(footer)
        .into_any_element()
}
