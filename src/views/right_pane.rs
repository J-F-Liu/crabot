use std::borrow::Cow;
use std::collections::VecDeque;

use iced::{
    Alignment, Color, Element, Fill, Font, Length, Padding, Widget, alignment, font, padding,
    widget::{Space, button, column, container, opaque, row, rule, stack, text, toggler},
};

use super::PANE_HEADER_HEIGHT;
use super::icons;
use super::session_tabs::localize_tab_label;
use super::styles::{
    link_button, pane_side, primary_button, primary_toggler, secondary_button, sel_primary,
};
use super::theme::{
    THIN_SCROLLBAR_WIDTH, color_danger_text, color_info, color_muted, color_success,
    thin_horizontal, thin_vertical,
};
use crate::RightPaneEvent;
use crate::acp::AcpState;
use crate::app::{QueuedTask, SessionTab};
use crate::widgets::scoped_scrollable::scrollable;
use crate::widgets::scroll_pin::scroll_pin;
use crabot::i18n::Lang;
use crabot::model::{ModelConfig, TokenAmount};
use crabot::tools::{
    process,
    todo::{TodoItem, TodoStatus},
};

const MONO: Font = Font {
    family: font::Family::Monospace,
    ..Font::DEFAULT
};

/// Identifies a collapsible right-pane section.
#[derive(Clone, Copy)]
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

/// Right-pane headers scrolled past the top, mirrored as pinned summaries.
#[derive(Debug, Default)]
pub(crate) struct PanePinned {
    context_window: bool,
    token_usage: bool,
}

impl PanePinned {
    /// Whether `section` is pinned.
    pub(crate) fn pinned(&self, section: PaneSection) -> bool {
        match section {
            PaneSection::ContextWindow => self.context_window,
            PaneSection::TokenUsage => self.token_usage,
            _ => false,
        }
    }

    /// Pin or unpin a section.
    pub(crate) fn set(&mut self, section: PaneSection, pinned: bool) {
        match section {
            PaneSection::ContextWindow => self.context_window = pinned,
            PaneSection::TokenUsage => self.token_usage = pinned,
            _ => {}
        }
    }
}

const BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

/// `label` with a right-aligned trailing widget (used for token rows and Revert buttons).
fn with_trailing<'a>(
    label: impl Widget<RightPaneEvent, iced::Theme, iced::Renderer> + 'a,
    trailing: impl Widget<RightPaneEvent, iced::Theme, iced::Renderer> + 'a,
) -> Element<'a, RightPaneEvent> {
    row![label, Space::new().width(Length::Fill), trailing]
        .align_y(Alignment::Center)
        .boxed()
}

/// Inset label-value row with the value right-aligned.
fn token_row<'a>(label: &'a str, value: String) -> Element<'a, RightPaneEvent> {
    inset(with_trailing(
        text(label).size(16),
        text(value).size(16).font(MONO),
    ))
}

/// Token-derived display value, or an em dash when usage is unknown.
fn token_text(tokens: Option<&TokenAmount>, value: impl FnOnce(&TokenAmount) -> String) -> String {
    tokens.map(value).unwrap_or_else(|| "—".to_string())
}

fn section_header(title: Cow<'static, str>) -> Element<'static, RightPaneEvent> {
    text(title).size(14).font(BOLD).boxed()
}

/// Horizontal padding shared by content rows and pinned mirrors.
fn content_padding() -> Padding {
    padding::left(16).right(20)
}

/// Pad scrolled content horizontally; rules stay full-width.
fn inset<'a>(
    content: impl Widget<RightPaneEvent, iced::Theme, iced::Renderer> + 'a,
) -> Element<'a, RightPaneEvent> {
    container(content)
        .width(Fill)
        .padding(content_padding())
        .boxed()
}

/// Full-width section rule that stops before the thin scrollbar.
fn pane_rule() -> Element<'static, RightPaneEvent> {
    container(rule::horizontal(1))
        .width(Fill)
        .padding(padding::right(THIN_SCROLLBAR_WIDTH))
        .boxed()
}

/// Small text button used for the Revert / Revert All actions.
fn revert_button(label: &'static str, event: RightPaneEvent) -> Element<'static, RightPaneEvent> {
    button(text(label).size(12))
        .on_press(event)
        .style(secondary_button)
        .padding([2, 8])
        .boxed()
}

/// Section header with a trailing expand/collapse chevron.
fn collapsible_header(
    title: Cow<'static, str>,
    expanded: bool,
    section: PaneSection,
    lang: Lang,
) -> Element<'static, RightPaneEvent> {
    with_trailing(
        section_header(title),
        collapse_toggle(expanded, section, lang),
    )
}

/// Mirror a header as a pinned summary once it crosses the viewport top.
fn sticky_header(
    header: Element<'static, RightPaneEvent>,
    section: PaneSection,
) -> Element<'static, RightPaneEvent> {
    scroll_pin(
        header,
        RightPaneEvent::SectionPinned(section, true),
        RightPaneEvent::SectionPinned(section, false),
    )
}

/// Collapsed header mirror displayed while its section is scrolled away.
fn pinned_header(title: Cow<'static, str>) -> Element<'static, RightPaneEvent> {
    container(section_header(title))
        .width(Fill)
        .padding(content_padding().vertical(3))
        .boxed()
}

/// Collapsed/expanded title of the context-window section.
fn context_window_title(
    cw: Option<u32>,
    tokens: Option<&TokenAmount>,
    expanded: bool,
    lang: Lang,
) -> Cow<'static, str> {
    match (cw, tokens) {
        (Some(cw), Some(tokens)) if !expanded => Cow::Owned(
            lang.tr("Context window: {:.1}%")
                .replace("{:.1}%", &format!("{:.1}%", tokens.context_fill_ratio(cw))),
        ),
        (Some(cw), _) => Cow::Owned(
            lang.tr("Context window ({cw})")
                .replace("{cw}", &cw.to_string()),
        ),
        (None, _) => Cow::Borrowed(lang.tr("Context window")),
    }
}

/// Collapsed title of the token-usage section.
fn token_usage_title(expanded: bool, cost: &str, lang: Lang) -> Cow<'static, str> {
    if expanded {
        Cow::Borrowed(lang.tr("Token Usage"))
    } else {
        Cow::Owned(lang.tr("Token Usage: {}").replace("{}", cost))
    }
}

/// Current ACP server status and its display color.
fn acp_status(acp: &AcpState, lang: Lang) -> (String, Color) {
    if acp.stdio {
        // Host-spawned transport — no HTTP address to show.
        (lang.tr("stdio (host-spawned)").to_string(), color_info())
    } else {
        match (&acp.error, acp.running) {
            (Some(error), _) => (error.clone(), color_danger_text()),
            (None, true) => (format!("http://{}", acp.addr), color_success()),
            (None, false) => (lang.tr("Starting…").to_string(), color_muted()),
        }
    }
}

/// Expand/collapse chevron button used by collapsible sections.
fn collapse_toggle(
    expanded: bool,
    section: PaneSection,
    lang: Lang,
) -> Element<'static, RightPaneEvent> {
    icons::chevron_action(expanded, lang, RightPaneEvent::ToggleSection(section))
}

/// Row font — bold marks a file touched in the current round.
fn path_font(bold: bool) -> Font {
    if bold { BOLD } else { Font::DEFAULT }
}

/// Selectable row for a single file path.
fn file_row<'a>(path: &'a str, bold: bool) -> Element<'a, RightPaneEvent> {
    container(
        text(path)
            .size(13)
            .font(path_font(bold))
            .style(sel_primary)
            .selectable(true),
    )
    .padding([1, 0])
    .boxed()
}

/// Clickable path that opens the snapshot ↔ current diff in VS Code.
fn diff_row<'a>(path: &'a str, tip: &'static str, bold: bool) -> Element<'a, RightPaneEvent> {
    icons::with_tooltip(
        button(text(path).size(13).font(path_font(bold)))
            .on_press(RightPaneEvent::OpenDiff(path.to_string()))
            .style(link_button)
            .width(Fill)
            .padding(padding::vertical(1).right(4))
            .boxed(),
        tip,
    )
}

/// Build the todo-list section, returning `None` when the list is empty.
fn todo_section(todo_items: &[TodoItem], lang: Lang) -> Option<Element<'static, RightPaneEvent>> {
    if todo_items.is_empty() {
        return None;
    }
    let rows: Vec<Element<'static, RightPaneEvent>> = todo_items
        .iter()
        .map(|item| {
            let indent = item.depth as u16 * 16;
            let (icon, color) = match item.status {
                TodoStatus::Pending => ("⏳", color_muted()),
                TodoStatus::InProgress => ("🔄", color_info()),
                TodoStatus::Completed => ("✅", color_success()),
            };
            container(text(format!("{icon} {}", item.text)).size(14).color(color))
                .padding(padding::left(indent as f32))
                .boxed()
        })
        .collect();
    Some(
        column![
            section_header(Cow::Borrowed(lang.tr("Todo List"))),
            column(rows).spacing(3),
        ]
        .spacing(8)
        .boxed(),
    )
}

/// Row list that scrolls horizontally only when a row outgrows the pane.
fn row_list<'a>(rows: Vec<Element<'a, RightPaneEvent>>) -> Element<'a, RightPaneEvent> {
    scrollable(column(rows).spacing(3))
        .direction(thin_horizontal())
        .width(Length::Fill)
        .spacing(2)
        .boxed()
}

/// Running-processes rows: one per process tagged with its owning session.
fn process_section(
    processes: &[process::RunningProcess],
    lang: Lang,
) -> Element<'static, RightPaneEvent> {
    let rows: Vec<Element<'static, RightPaneEvent>> = processes
        .iter()
        .map(|p| {
            // Processes started outside the LLM loop (tool playground) carry
            // no owner tag; tab numbers match the tab-bar "Session N" labels.
            let owner = p.tab.map_or_else(String::new, |n| {
                lang.tr("Session {n} · ").replace("{n}", &n.to_string())
            });
            container(
                text(format!("{owner}{}: {}", p.pid, p.command))
                    .size(14)
                    .font(MONO),
            )
            .padding([1, 0])
            .boxed()
        })
        .collect();
    row_list(rows)
}

/// Queued sub-agent spawns, oldest first, tagged with their originating session.
fn task_queue_section<'a>(
    task_queue: &'a VecDeque<QueuedTask>,
    lang: Lang,
) -> Element<'a, RightPaneEvent> {
    let rows: Vec<Element<'a, RightPaneEvent>> = task_queue
        .iter()
        .map(|queued| {
            // Owner tag as in the process rows, with the task's mode when it has one.
            let mut origin = localize_tab_label(&queued.parent_label, lang);
            if let Some(mode) = queued.request.mode.as_deref() {
                origin.push_str(" · ");
                origin.push_str(mode);
            }
            container(
                row![
                    text(origin).size(14).color(color_muted()),
                    text(queued.label()).size(14),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([1, 0])
            .boxed()
        })
        .collect();
    row_list(rows)
}

/// The pane entry takes many narrow state slices; the signature is shared
/// with `app.rs`, so keep the parameter list as-is.
#[allow(clippy::too_many_arguments)]
pub(crate) fn right_pane<'a>(
    pane_width: f32,
    model: Option<&ModelConfig>,
    tab: &'a SessionTab,
    sections: &PaneSections,
    pinned: &PanePinned,
    processes: &[process::RunningProcess],
    task_queue: &'a VecDeque<QueuedTask>,
    dark_mode: bool,
    acp: &AcpState,
    lang: Lang,
) -> Element<'a, RightPaneEvent> {
    let session = &tab.session;
    let formatted_cost = session.formatted_cost();
    let latest_usage = session.latest_usage();
    let token_amount = latest_usage.as_ref();
    let todo_items: Vec<TodoItem> = tab
        .todo_items
        .lock()
        .map(|items| items.clone())
        .unwrap_or_default();
    let context_window = model.map(|m| m.context_window);
    let mut items: Vec<Element<'_, RightPaneEvent>> = Vec::new();

    // ── context window ──
    items.push(pane_rule());
    // Kept in the scrolled body so the header rule never moves when ACP is on.
    if acp.enabled {
        let (status, color) = acp_status(acp, lang);
        items.push(inset(text(status).size(12).color(color)));
    }
    let cw = context_window.filter(|&cw| cw > 0);
    let expanded = sections.context_window;
    // Collapsed shows only the fill ratio; expanded shows the raw size.
    items.push(inset(sticky_header(
        collapsible_header(
            context_window_title(cw, token_amount, expanded, lang),
            expanded,
            PaneSection::ContextWindow,
            lang,
        ),
        PaneSection::ContextWindow,
    )));
    if expanded {
        items.push(token_row(
            lang.tr("Prompt tokens:"),
            token_text(token_amount, |t| t.prompt.to_string()),
        ));
        items.push(token_row(
            lang.tr("Cached tokens:"),
            token_text(token_amount, |t| (t.cache_read + t.cache_write).to_string()),
        ));
        if let Some(cw) = cw {
            items.push(token_row(
                lang.tr("Fill ratio:"),
                token_text(token_amount, |t| {
                    format!("{:.1}%", t.context_fill_ratio(cw))
                }),
            ));
        }
    }

    // ── cumulative token usage and cost ──
    items.push(pane_rule());
    let expanded = sections.token_usage;
    items.push(inset(sticky_header(
        collapsible_header(
            token_usage_title(expanded, &formatted_cost, lang),
            expanded,
            PaneSection::TokenUsage,
            lang,
        ),
        PaneSection::TokenUsage,
    )));
    if expanded {
        items.push(token_row(
            lang.tr("Input tokens:"),
            session.tokens.input.to_string(),
        ));
        items.push(token_row(
            lang.tr("Output tokens:"),
            session.tokens.output.to_string(),
        ));
        items.push(token_row(
            lang.tr("Cache read:"),
            session.tokens.cache_read.to_string(),
        ));
        if session.tokens.cache_write > 0 {
            items.push(token_row(
                lang.tr("Cache write:"),
                session.tokens.cache_write.to_string(),
            ));
        }
        items.push(token_row(lang.tr("Session cost:"), formatted_cost.clone()));
        items.push(pane_rule());
        items.push(token_row(
            lang.tr("Num Requests:"),
            session.requests.to_string(),
        ));
        if let Some(time) = session.updated_at_time() {
            items.push(token_row(lang.tr("Last Response:"), time));
        }
    }

    // ── todo items ──
    if let Some(section) = todo_section(&todo_items, lang) {
        items.push(pane_rule());
        items.push(inset(section));
    }

    // ── running processes ──
    if !processes.is_empty() {
        let expanded = sections.processes;
        items.push(pane_rule());
        items.push(inset(collapsible_header(
            if expanded {
                Cow::Borrowed(lang.tr("Running Processes"))
            } else {
                // Collapsed shows only the live count.
                Cow::from(
                    lang.tr("Running Processes: {}")
                        .replace("{}", &processes.len().to_string()),
                )
            },
            expanded,
            PaneSection::Processes,
            lang,
        )));
        if expanded {
            items.push(inset(process_section(processes, lang)));
        }
    }

    // ── queued sub-agent spawns ──
    if !task_queue.is_empty() {
        let expanded = sections.task_queue;
        // Collapsed shows only the waiting count.
        let header = if expanded {
            Cow::Borrowed(lang.tr("Task Queue"))
        } else {
            Cow::from(
                lang.tr("Task Queue: {}")
                    .replace("{}", &task_queue.len().to_string()),
            )
        };
        items.push(pane_rule());
        items.push(inset(collapsible_header(
            header,
            expanded,
            PaneSection::TaskQueue,
            lang,
        )));
        if expanded {
            items.push(inset(task_queue_section(task_queue, lang)));
        }
    }

    // ── accessed files ──
    if !session.accessed.files.is_empty() {
        let expanded = sections.accessed_files;
        items.push(pane_rule());
        items.push(inset(collapsible_header(
            Cow::Borrowed(lang.tr("Accessed Files")),
            expanded,
            PaneSection::AccessedFiles,
            lang,
        )));
        if expanded {
            let files: Vec<_> = session
                .accessed
                .files
                .iter()
                .map(|p| file_row(p, session.accessed_this_round(p)))
                .collect();
            items.push(inset(column(files).spacing(2).boxed()));
        }
    }

    // ── modified files ──
    if !session.modified.files.is_empty() {
        let expanded = sections.modified_files;
        items.push(pane_rule());
        // Revert All needs snapshots and an idle session; then always expanded.
        let show_revert_all = !tab.snapshot_files.is_empty() && !tab.running();
        let trailing: Element<RightPaneEvent> = if show_revert_all {
            revert_button(lang.tr("Revert All"), RightPaneEvent::RevertAll)
        } else {
            collapse_toggle(expanded, PaneSection::ModifiedFiles, lang)
        };
        items.push(inset(with_trailing(
            section_header(Cow::Borrowed(lang.tr("Modified Files"))),
            trailing,
        )));
        if expanded || show_revert_all {
            let tip = lang.tr("Diff snapshot vs. current file in VS Code");
            let files: Vec<_> = session
                .modified
                .files
                .iter()
                .map(|p| {
                    let bold = session.modified_this_round(p);
                    // No pre-image means neither a diff nor a Revert button.
                    let snapshotted = tab.snapshot_files.contains(p);
                    let path_row = if snapshotted {
                        diff_row(p, tip, bold)
                    } else {
                        file_row(p, bold)
                    };
                    if snapshotted && !tab.running() {
                        row![
                            path_row,
                            revert_button(lang.tr("Revert"), RightPaneEvent::RevertFile(p.clone())),
                        ]
                        .align_y(Alignment::Center)
                        .boxed()
                    } else {
                        path_row
                    }
                })
                .collect();
            items.push(inset(column(files).spacing(2).boxed()));
        }
        if let Some(err) = &tab.modified_files_error {
            items.push(inset(
                container(with_trailing(
                    text(err.as_str()).size(12).color(color_danger_text()),
                    revert_button("\u{00d7}", RightPaneEvent::DismissRevertError),
                ))
                .padding(padding::top(2)),
            ));
        }
    }

    let col = column(items).spacing(8).width(Fill);

    // ── collapsed mirrors of headers scrolled past the top ──
    let mut pinned_rows: Vec<Element<'_, RightPaneEvent>> = Vec::new();
    if pinned.pinned(PaneSection::ContextWindow) {
        pinned_rows.push(pinned_header(context_window_title(
            cw,
            token_amount,
            false,
            lang,
        )));
    }
    if pinned.pinned(PaneSection::TokenUsage) {
        pinned_rows.push(pinned_header(token_usage_title(
            false,
            &formatted_cost,
            lang,
        )));
    }
    if !pinned_rows.is_empty() {
        // Mirror the section rule above the rows and close with a bottom rule.
        pinned_rows.insert(0, rule::horizontal(1).boxed());
        pinned_rows.push(rule::horizontal(1).boxed());
    }
    // Block clicks on the mirror and leave the thin scrollbar uncovered.
    let pinned_bar = row![
        opaque(
            container(column(pinned_rows).spacing(2))
                .width(Fill)
                .style(pane_side),
        ),
        Space::new().width(THIN_SCROLLBAR_WIDTH),
    ]
    .width(Fill);

    // ── top toggles ──
    fn toggle_group(
        label: &'static str,
        active: bool,
        on_toggle: impl Fn(bool) -> RightPaneEvent + 'static,
    ) -> Element<'static, RightPaneEvent> {
        row![
            text(label).size(13),
            Space::new().width(6),
            toggler(active)
                .on_toggle(on_toggle)
                .style(primary_toggler)
                .size(14),
        ]
        .align_y(Alignment::Center)
        .boxed()
    }
    let toggles = row![
        toggle_group(
            lang.tr("ACP Server"),
            acp.enabled,
            RightPaneEvent::ToggleAcpServer,
        ),
        Space::new().width(Fill),
        toggle_group(
            lang.tr("Dark theme"),
            dark_mode,
            RightPaneEvent::ToggleTheme,
        ),
    ]
    .align_y(Alignment::Center)
    .padding(padding::right(16).left(16));
    // Match the tab bar's height for a continuous top edge.
    let header = container(toggles)
        .width(Fill)
        .height(Length::Fixed(PANE_HEADER_HEIGHT))
        .align_y(alignment::Vertical::Center);

    let footer = container(
        button(text(lang.tr("Restart")).size(14))
            .on_press(RightPaneEvent::Restart)
            .style(primary_button)
            .width(Length::Shrink),
    )
    .width(Fill)
    .align_x(alignment::Horizontal::Center)
    .padding(padding::bottom(12));

    // Keep the scrollable's tree slot stable so pinning never resets its offset.
    let scrolled: Element<'_, RightPaneEvent> =
        scrollable(container(col).padding(padding::bottom(20)))
            .direction(thin_vertical())
            .height(Fill)
            .boxed();
    let body: Element<'_, RightPaneEvent> = stack![scrolled, pinned_bar.boxed()]
        .width(Fill)
        .height(Fill)
        .clip(true)
        .boxed();

    container(column![header, body, footer])
        .width(Length::Fixed(pane_width))
        .height(Fill)
        .style(pane_side)
        .boxed()
}
