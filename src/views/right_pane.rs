use std::collections::{BTreeMap, VecDeque};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, IconName, Side, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, FontWeight, IntoElement as _, ParentElement as _, ScrollHandle,
    Styled as _, WeakEntity, Window, div, px, relative,
};

use crate::app::{App, LayoutEvent, Message, QueuedTask};
use crate::app_view::AppView;
use crate::widgets::{keyed_scroll_handle, on_bool_message, on_message, text_button_variant};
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
    CalledTools,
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
    pub(crate) called_tools: bool,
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
            called_tools: true,
            processes: true,
            task_queue: true,
            accessed_files: true,
            modified_files: true,
        }
    }
}

/// Right-pane headers scrolled past the top, mirrored as pinned summaries.
#[derive(Default)]
pub(crate) struct PanePinned {
    context_window: bool,
    token_usage: bool,
}

impl PanePinned {
    /// Whether `section` is pinned.
    fn pinned(&self, section: PaneSection) -> bool {
        match section {
            PaneSection::ContextWindow => self.context_window,
            PaneSection::TokenUsage => self.token_usage,
            _ => false,
        }
    }

    /// Pin or unpin a section.
    fn set(&mut self, section: PaneSection, pinned: bool) {
        match section {
            PaneSection::ContextWindow => self.context_window = pinned,
            PaneSection::TokenUsage => self.token_usage = pinned,
            _ => {}
        }
    }
}

/// Insets shared by all right-pane content rows.
const CONTENT_LEFT: f32 = 16.0;
const CONTENT_RIGHT: f32 = 20.0;

/// Inset label-value row with a right-aligned monospace value.
fn token_row(id: &'static str, label: &str, value: String, cx: &GpuiApp) -> AnyElement {
    h_flex()
        .id(id)
        .w_full()
        .justify_between()
        .gap_2()
        .pl(px(CONTENT_LEFT))
        .pr(px(CONTENT_RIGHT))
        .child(
            Label::new(label.to_string())
                .id(format!("{id}-label"))
                .text_size(px(16.0))
                .line_height(relative(1.375)),
        )
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .child(
                    Label::new(value)
                        .id(format!("{id}-value"))
                        .text_size(px(16.0))
                        .line_height(relative(1.375)),
                ),
        )
        .into_any_element()
}

/// Token-derived display value, or an em dash when usage is unknown.
fn token_text(tokens: Option<&TokenAmount>, value: impl FnOnce(&TokenAmount) -> String) -> String {
    tokens.map(value).unwrap_or_else(|| "—".to_string())
}

/// Full-width 1px divider between right-pane sections.
fn section_rule(cx: &GpuiApp) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(cx.theme().border)
        .into_any_element()
}

/// Inset row column shared by right-pane file and process lists.
fn content_column() -> gpui_kit::Div {
    v_flex()
        .w_full()
        .pl(px(CONTENT_LEFT))
        .pr(px(CONTENT_RIGHT))
        .gap(px(2.0))
}

/// Section wrapper with a vertically spaced header and body slot.
fn pane_section(header: impl gpui_kit::IntoElement) -> gpui_kit::Div {
    v_flex().w_full().gap(px(8.0)).child(header)
}

fn pane_action_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<gpui_kit::SharedString>,
    message: Message,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> Button {
    Button::new(id)
        .secondary()
        .border_1()
        .border_color(cx.theme().border)
        .xsmall()
        .label(label)
        .on_click(on_message(root, message))
}

/// Collapsible header row: bold title left, chevron right.
fn section_header(
    id: &'static str,
    title: String,
    expanded: bool,
    section: PaneSection,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> Button {
    let foreground = cx.theme().foreground;
    Button::new(id)
        .custom(text_button_variant(
            cx,
            cx.theme().muted_foreground,
            cx.theme().primary,
        ))
        .small()
        .w_full()
        .pl(px(CONTENT_LEFT))
        .pr(px(CONTENT_RIGHT))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Label::new(title)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(14.0))
                        .line_height(relative(1.375))
                        .text_color(foreground),
                )
                .child(super::icons::disclosure_icon(expanded)),
        )
        .on_click(on_message(root, Message::TogglePaneSection(section)))
}

/// Mirror a section header as a pinned summary once it crosses the viewport top.
fn pin_on_scroll(
    header: impl gpui_kit::IntoElement,
    section: PaneSection,
    scroll_handle: &ScrollHandle,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let scroll_handle = scroll_handle.clone();
    let root = root.clone();
    div()
        .w_full()
        .on_children_prepainted(move |bounds, window, cx| {
            let Some(header) = bounds.first() else {
                return;
            };
            let pinned = header.top() < scroll_handle.bounds().top();
            let unchanged = root
                .read_with(cx, |view, _| view.app.pane_pinned.pinned(section) == pinned)
                .unwrap_or(true);
            if unchanged {
                return;
            }
            let root = root.clone();
            window.defer(cx, move |_, cx| {
                let _ = root.update(cx, |view, vcx| {
                    view.app.pane_pinned.set(section, pinned);
                    vcx.notify();
                });
            });
        })
        .child(header)
        .into_any_element()
}

/// Visual mirror of a section header while pinned; plain text keeps it out of a11y.
fn pinned_header(title: String, cx: &GpuiApp) -> AnyElement {
    div()
        .w_full()
        .pl(px(CONTENT_LEFT))
        .pr(px(CONTENT_RIGHT))
        .py(px(3.0))
        .font_weight(FontWeight::BOLD)
        .text_size(px(14.0))
        .line_height(relative(1.375))
        .text_color(cx.theme().foreground)
        .child(title)
        .into_any_element()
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

/// Semantic color family of the ACP server status line.
enum AcpStatusKind {
    Info,
    Success,
    Error,
    Muted,
}

/// Current ACP server status text and its color family.
fn acp_status(acp: &crate::acp::AcpState, lang: Lang) -> (String, AcpStatusKind) {
    if acp.stdio {
        (
            lang.tr("stdio (host-spawned)").to_string(),
            AcpStatusKind::Info,
        )
    } else {
        match (&acp.error, acp.running) {
            (Some(error), _) => (error.clone(), AcpStatusKind::Error),
            (None, true) => (format!("http://{}", acp.addr), AcpStatusKind::Success),
            (None, false) => (lang.tr("Starting…").to_string(), AcpStatusKind::Muted),
        }
    }
}

/// 14px body label shared by right-pane rows.
fn body_label(text: impl Into<gpui_kit::SharedString>) -> Label {
    Label::new(text)
        .text_size(px(14.0))
        .line_height(relative(1.375))
}

fn todo_section(todo_items: &[TodoItem], lang: Lang, cx: &GpuiApp) -> Option<AnyElement> {
    if todo_items.is_empty() {
        return None;
    }
    let mut col = content_column().child(
        Label::new(lang.tr("Todo List").to_string())
            .font_weight(FontWeight::BOLD)
            .text_size(px(14.0)),
    );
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
                .child(body_label(format!("{icon} {}", item.text))),
        );
    }
    Some(col.into_any_element())
}

fn process_section(processes: &[process::RunningProcess], lang: Lang, cx: &GpuiApp) -> AnyElement {
    let mut col = content_column();
    for (idx, p) in processes.iter().enumerate() {
        let owner = p.tab.map_or_else(String::new, |n| {
            lang.tr("Session {n} · ").replace("{n}", &n.to_string())
        });
        col = col.child(
            div()
                .id(("process-row", idx))
                .w_full()
                .font_family(cx.theme().mono_font_family.clone())
                .child(body_label(format!("{owner}{}: {}", p.pid, p.command))),
        );
    }
    col.into_any_element()
}

fn task_queue_section(task_queue: &VecDeque<QueuedTask>, lang: Lang, cx: &GpuiApp) -> AnyElement {
    let mut col = content_column();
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
                .child(body_label(origin).text_color(cx.theme().muted_foreground))
                .child(body_label(queued.label())),
        );
    }
    col.into_any_element()
}

/// Per-tool call-count rows ordered by tool name for stable positions.
fn called_tools_section(counts: &BTreeMap<String, usize>, cx: &GpuiApp) -> AnyElement {
    let mut col = content_column();
    for (idx, (name, count)) in counts.iter().enumerate() {
        col = col.child(
            h_flex()
                .id(("called-tool-row", idx))
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(14.0))
                        .line_height(relative(1.375))
                        .child(name.clone()),
                )
                .child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(body_label(count.to_string())),
                ),
        );
    }
    col.into_any_element()
}

/// Right-pane GPUI view: ACP controls, compact summary, sections, and restart bar.
pub(crate) fn right_pane_view(
    app: &App,
    root: &WeakEntity<AppView>,
    window: &mut Window,
    cx: &mut GpuiApp,
) -> AnyElement {
    let lang = app.settings.language;
    let scroll_handle = keyed_scroll_handle(window, cx, "right-pane-scroll-state");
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

    // Fixed top bar: ACP and dark-preview switches, matching the tab-bar height.
    let acp_switch = Switch::new("acp-server-switch")
        .small()
        .label_side(Side::Left)
        .checked(app.acp.enabled)
        .label(lang.tr("ACP Server"))
        .accessibility_label(lang.tr("ACP Server"))
        .on_change(on_bool_message(root, |v| {
            Message::Acp(crate::acp::AcpMessage::Toggle(v))
        }));
    let dark_switch = Switch::new("dark-theme-switch")
        .small()
        .label_side(Side::Left)
        .checked(app.layout.live_theme.is_dark())
        .label(lang.tr("Dark theme"))
        .accessibility_label(lang.tr("Dark theme"))
        .on_change(on_bool_message(root, |v| {
            Message::Layout(LayoutEvent::ToggleTheme(v))
        }));
    let top_bar = h_flex()
        .w_full()
        .h(px(super::PANE_HEADER_HEIGHT))
        .px(px(8.0))
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(acp_switch)
        .child(dark_switch);

    let mut body = v_flex().w_full().gap(px(8.0)).pt(px(8.0)).pb(px(20.0));

    if app.acp.enabled {
        let (status, kind) = acp_status(&app.acp, lang);
        let colors = super::theme::active_colors(cx);
        let color: gpui_kit::Hsla = match kind {
            AcpStatusKind::Info => colors.info.into(),
            AcpStatusKind::Success => colors.success.into(),
            AcpStatusKind::Error => colors.danger_text.into(),
            AcpStatusKind::Muted => cx.theme().muted_foreground,
        };
        body = body.child(
            div()
                .w_full()
                .pl(px(CONTENT_LEFT))
                .pr(px(CONTENT_RIGHT))
                .child(
                    Label::new(status)
                        .text_size(px(12.0))
                        .line_height(relative(1.375))
                        .text_color(color),
                ),
        );
    }

    // Context window section.
    let expanded = app.pane_sections.context_window;
    let mut section = pane_section(pin_on_scroll(
        section_header(
            "section-context-window",
            context_window_title(cw, token_amount, expanded, lang),
            expanded,
            PaneSection::ContextWindow,
            root,
            cx,
        ),
        PaneSection::ContextWindow,
        &scroll_handle,
        root,
    ));
    if expanded {
        section = section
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
            ));
        if let Some(cw) = cw {
            section = section.child(token_row(
                "token-row-fill-ratio",
                lang.tr("Fill ratio:"),
                token_text(token_amount, |t| {
                    format!("{:.1}%", t.context_fill_ratio(cw))
                }),
                cx,
            ));
        }
    }
    body = body.child(section);

    // Cumulative token usage section.
    body = body.child(section_rule(cx));
    let expanded = app.pane_sections.token_usage;
    let mut section = pane_section(pin_on_scroll(
        section_header(
            "section-token-usage",
            token_usage_title(expanded, &formatted_cost, lang),
            expanded,
            PaneSection::TokenUsage,
            root,
            cx,
        ),
        PaneSection::TokenUsage,
        &scroll_handle,
        root,
    ));
    if expanded {
        section = section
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
            section = section.child(token_row(
                "token-row-cache-write",
                lang.tr("Cache write:"),
                session.tokens.cache_write.to_string(),
                cx,
            ));
        }
        section = section
            .child(token_row(
                "token-row-session-cost",
                lang.tr("Session cost:"),
                formatted_cost.clone(),
                cx,
            ))
            .child(section_rule(cx))
            .child(token_row(
                "token-row-requests",
                lang.tr("Num Requests:"),
                session.requests.to_string(),
                cx,
            ));
        if let Some(time) = session.updated_at_time() {
            section = section.child(token_row(
                "token-row-last-response",
                lang.tr("Last Response:"),
                time,
                cx,
            ));
        }
    }
    body = body.child(section);

    // Called tools.
    let tool_counts = session.tool_call_counts();
    if !tool_counts.is_empty() {
        let expanded = app.pane_sections.called_tools;
        let mut section = pane_section(section_header(
            "section-called-tools",
            lang.tr("Called Tools").to_string(),
            expanded,
            PaneSection::CalledTools,
            root,
            cx,
        ));
        if expanded {
            section = section.child(called_tools_section(tool_counts, cx));
        }
        body = body.child(section_rule(cx)).child(section);
    }

    if let Some(todos) = todo_section(&todo_items, lang, cx) {
        body = body.child(section_rule(cx)).child(todos);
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
        let mut section = pane_section(section_header(
            "section-processes",
            title,
            expanded,
            PaneSection::Processes,
            root,
            cx,
        ));
        if expanded {
            section = section.child(process_section(processes, lang, cx));
        }
        body = body.child(section_rule(cx)).child(section);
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
        let mut section = pane_section(section_header(
            "section-task-queue",
            title,
            expanded,
            PaneSection::TaskQueue,
            root,
            cx,
        ));
        if expanded {
            section = section.child(task_queue_section(task_queue, lang, cx));
        }
        body = body.child(section_rule(cx)).child(section);
    }

    // Accessed files.
    if !session.accessed.files.is_empty() {
        let expanded = app.pane_sections.accessed_files;
        let mut section = pane_section(section_header(
            "section-accessed-files",
            lang.tr("Accessed Files").to_string(),
            expanded,
            PaneSection::AccessedFiles,
            root,
            cx,
        ));
        if expanded {
            let mut files = content_column();
            for (idx, p) in session.accessed.files.iter().enumerate() {
                let recent = session.accessed_this_round(p);
                files = files.child(
                    div().id(("accessed-row", idx)).w_full().py(px(1.0)).child(
                        Label::new(p.clone())
                            .text_size(px(13.0))
                            .line_height(relative(1.375))
                            .font_weight(if recent {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(cx.theme().primary),
                    ),
                );
            }
            section = section.child(files);
        }
        body = body.child(section_rule(cx)).child(section);
    }

    // Modified files.
    if !session.modified.files.is_empty() {
        let expanded = app.pane_sections.modified_files;
        let show_revert_all = !tab.snapshot_files.is_empty() && !tab.running();
        let header: AnyElement = if show_revert_all {
            h_flex()
                .w_full()
                .pl(px(CONTENT_LEFT))
                .pr(px(16.0))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Label::new(lang.tr("Modified Files").to_string())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(14.0)),
                )
                .child(pane_action_button(
                    "revert-all-btn",
                    lang.tr("Revert All"),
                    Message::RevertAll,
                    root,
                    cx,
                ))
                .into_any_element()
        } else {
            section_header(
                "section-modified-files",
                lang.tr("Modified Files").to_string(),
                expanded,
                PaneSection::ModifiedFiles,
                root,
                cx,
            )
            .into_any_element()
        };
        let mut section = pane_section(header);
        if expanded || show_revert_all {
            let tip = lang.tr("Diff snapshot vs. current file in VS Code");
            let mut files = content_column();
            for (idx, p) in session.modified.files.iter().enumerate() {
                let recent = session.modified_this_round(p);
                let bold = if recent {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                };
                let snapshotted = tab.snapshot_files.contains(p);
                let path_el: AnyElement = if snapshotted {
                    Button::new(("diff-file", idx))
                        .ghost()
                        .xsmall()
                        .w_full()
                        .px(px(0.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.0))
                                .font_weight(bold)
                                .text_color(cx.theme().primary)
                                .child(p.clone()),
                        )
                        .tooltip(tip)
                        .accessibility_label(tip)
                        .on_click(on_message(root, Message::OpenDiff(p.clone())))
                        .into_any_element()
                } else {
                    div()
                        .w_full()
                        .min_w_0()
                        .py(px(1.0))
                        .child(
                            Label::new(p.clone())
                                .text_size(px(13.0))
                                .line_height(relative(1.375))
                                .font_weight(bold)
                                .text_color(cx.theme().primary),
                        )
                        .into_any_element()
                };
                let mut row = h_flex()
                    .id(("modified-row", idx))
                    .w_full()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(path_el));
                if snapshotted && !tab.running() {
                    row = row.child(pane_action_button(
                        ("revert-file", idx),
                        lang.tr("Revert"),
                        Message::RevertFile(p.clone()),
                        root,
                        cx,
                    ));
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
                    .pl(px(CONTENT_LEFT))
                    .pr(px(16.0))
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
        body = body.child(section_rule(cx)).child(section);
    }

    let pinned_bar = {
        let context_pinned = app.pane_pinned.pinned(PaneSection::ContextWindow);
        let usage_pinned = app.pane_pinned.pinned(PaneSection::TokenUsage);
        if context_pinned || usage_pinned {
            let mut bar = v_flex()
                .id("right-pane-pinned")
                .block_mouse_except_scroll()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .gap(px(2.0))
                .bg(cx.theme().sidebar);
            if context_pinned {
                bar = bar.child(pinned_header(
                    context_window_title(cw, token_amount, false, lang),
                    cx,
                ));
            }
            if usage_pinned {
                bar = bar.child(pinned_header(
                    token_usage_title(false, &formatted_cost, lang),
                    cx,
                ));
            }
            Some(bar.child(section_rule(cx)).into_any_element())
        } else {
            None
        }
    };

    let mut scroll_area = div().relative().flex_1().min_h_0().w_full().child(
        div()
            .id("right-pane-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .child(body),
    );
    if let Some(pinned_bar) = pinned_bar {
        scroll_area = scroll_area.child(pinned_bar);
    }

    let footer = h_flex()
        .w_full()
        .justify_center()
        .pt(px(8.0))
        .pb(px(12.0))
        .child(
            Button::new("right-pane-restart")
                .primary()
                .label(lang.tr("Restart"))
                .on_click(on_message(root, Message::RestartApp)),
        );

    v_flex()
        .w_full()
        .h_full()
        .child(top_bar)
        .child(scroll_area)
        .child(footer)
        .into_any_element()
}
