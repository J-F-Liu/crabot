use std::collections::{HashMap, HashSet};

use crabot::i18n::Lang;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::{
    AnyElement, App as GpuiApp, ElementId, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, div, px,
};

use super::icons;
use crate::app::{Message, PromptEvent, ToolEvent, ToolState};
use crate::app_view::AppView;
use crate::tools::mcp::{DiscoverFailure, McpTool};
use crate::widgets::{CheckboxExt as _, on_bool_message, on_message, text_button_variant};
use crabot::settings::McpServerSetting;

pub const BUILTIN_TOOLS: &str = "Builtin Tools";
pub const CUSTOM_TOOLS: &str = "Custom Tools";
pub const MCP_TOOLS: &str = "MCP Tools";

/// Left-pane section state, plus the MCP tool grid preferences.
#[derive(Debug, Clone)]
pub(crate) struct ToolListState {
    pub builtin_expanded: bool,
    pub custom_expanded: bool,
    pub mcp_expanded: bool,
    /// Per-server MCP tool grid width; absent means the 3-column default.
    mcp_columns: HashMap<String, usize>,
    /// MCP servers whose tool grids are collapsed; absent means expanded.
    mcp_collapsed_servers: HashSet<String>,
}

impl Default for ToolListState {
    fn default() -> Self {
        Self {
            builtin_expanded: true,
            custom_expanded: true,
            mcp_expanded: true,
            mcp_columns: HashMap::new(),
            mcp_collapsed_servers: HashSet::new(),
        }
    }
}

impl ToolListState {
    /// Restore per-server MCP grid widths and collapse flags from settings.
    pub(crate) fn with_mcp_prefs<'a, S: AsRef<str> + 'a>(
        servers: impl IntoIterator<Item = (S, &'a McpServerSetting)>,
    ) -> Self {
        let mut state = Self::default();
        for (server, setting) in servers {
            let server = server.as_ref().to_string();
            state.mcp_columns.insert(server.clone(), setting.columns);
            if setting.collapsed {
                state.mcp_collapsed_servers.insert(server);
            }
        }
        state
    }

    /// Write one server's grid width and collapse flag back into its setting.
    pub(crate) fn save_mcp_prefs(&self, server: &str, setting: &mut McpServerSetting) {
        setting.columns = self.mcp_columns_for(server);
        setting.collapsed = !self.mcp_server_expanded(server);
    }

    /// Grid width for one MCP server, clamped to 1..=3 columns.
    pub(crate) fn mcp_columns_for(&self, server: &str) -> usize {
        self.mcp_columns
            .get(server)
            .copied()
            .unwrap_or(TOOL_GRID_COLS)
            .clamp(1, TOOL_GRID_COLS)
    }

    /// Advance one MCP server's grid 1 → 2 → 3 → 1 columns.
    pub(crate) fn cycle_mcp_columns(&mut self, server: &str) {
        let next = self.mcp_columns_for(server) % TOOL_GRID_COLS + 1;
        self.mcp_columns.insert(server.to_string(), next);
    }

    /// Whether one MCP server's tool grid is expanded.
    pub(crate) fn mcp_server_expanded(&self, server: &str) -> bool {
        !self.mcp_collapsed_servers.contains(server)
    }

    /// Toggle one MCP server's tool grid.
    pub(crate) fn toggle_mcp_server_expanded(&mut self, server: &str) {
        if !self.mcp_collapsed_servers.remove(server) {
            self.mcp_collapsed_servers.insert(server.to_string());
        }
    }

    /// Forget one server's grid width and collapse state; it was removed.
    pub(crate) fn forget_server(&mut self, server: &str) {
        self.mcp_columns.remove(server);
        self.mcp_collapsed_servers.remove(server);
    }

    /// Handle a `ToggleExpanded` message for tool-list section titles.
    pub(crate) fn update(&mut self, name: &str) {
        match name {
            BUILTIN_TOOLS => {
                self.builtin_expanded = !self.builtin_expanded;
            }
            CUSTOM_TOOLS => {
                self.custom_expanded = !self.custom_expanded;
            }
            MCP_TOOLS => {
                self.mcp_expanded = !self.mcp_expanded;
            }
            _ => {}
        }
    }
}

/// Default and maximum number of columns used for tool checkboxes.
const TOOL_GRID_COLS: usize = 3;

/// Distribute items into `columns` columns (row-major: fill across, then down).
fn distribute_into_columns<T: Copy>(items: &[T], columns: usize) -> Vec<Vec<T>> {
    let columns = columns.max(1);
    let n_rows = items.len().div_ceil(columns);
    let mut cols: Vec<Vec<T>> = (0..columns).map(|_| Vec::with_capacity(n_rows)).collect();
    for (i, item) in items.iter().enumerate() {
        cols[i % columns].push(*item);
    }
    cols
}

fn small_secondary_button(id: impl Into<ElementId>, label: String, cx: &GpuiApp) -> Button {
    Button::new(id)
        .secondary()
        .small()
        .h(px(21.0))
        .px(px(8.0))
        .text_size(px(12.0))
        .border_1()
        .border_color(cx.theme().border)
        .label(label)
}

/// Clickable header row for a collapsible section.
fn section_header(
    title: &'static str,
    expanded: bool,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> Button {
    let foreground = cx.theme().foreground;
    Button::new(ElementId::from(format!("tools-section-{title}")))
        .custom(text_button_variant(cx, foreground, cx.theme().primary))
        .small()
        .w_full()
        .h(px(20.0))
        .px(px(0.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    Label::new(lang.tr(title).to_string())
                        .text_size(px(14.0))
                        .line_height(gpui_kit::relative(1.375))
                        .text_color(foreground),
                )
                .child(icons::disclosure_icon(expanded)),
        )
        .on_click(on_message(
            root,
            Message::Prompt(PromptEvent::ToggleExpanded(title)),
        ))
}

pub(crate) fn tool_list_view(
    tools: &ToolState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let state = &tools.tool_list_state;
    let registry = &tools.tool_registry;
    let mut col = v_flex().w_full().gap_2();

    if let Some(section) = tools_section_view(
        BUILTIN_TOOLS,
        state.builtin_expanded,
        &tools.enabled_tools,
        &registry.builtin_names,
        lang,
        root,
        cx,
    ) {
        col = col.child(section);
    }
    if let Some(section) = tools_section_view(
        CUSTOM_TOOLS,
        state.custom_expanded,
        &tools.enabled_tools,
        &registry.custom_names,
        lang,
        root,
        cx,
    ) {
        col = col.child(section);
    }
    col = col.child(mcp_tools_section_view(tools, lang, root, cx));
    col.into_any_element()
}

fn tools_section_view(
    title: &'static str,
    expanded: bool,
    selected: &HashSet<String>,
    names: &[String],
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> Option<AnyElement> {
    if names.is_empty() {
        return None;
    }
    let header = section_header(title, expanded, lang, root, cx);
    if !expanded {
        return Some(header.into_any_element());
    }
    let items: Vec<(&str, Option<&str>)> = names.iter().map(|n| (n.as_str(), None)).collect();
    Some(
        v_flex()
            .w_full()
            .gap_1()
            .child(header)
            .child(tool_grid(
                items,
                selected,
                true,
                TOOL_GRID_COLS,
                title,
                root,
            ))
            .into_any_element(),
    )
}

fn tool_grid(
    items: Vec<(&str, Option<&str>)>,
    selected: &HashSet<String>,
    enabled: bool,
    columns: usize,
    key_prefix: &str,
    root: &WeakEntity<AppView>,
) -> AnyElement {
    let cols = distribute_into_columns(&items, columns);
    let mut row = h_flex().w_full().items_start().gap(px(12.0)).pl_2();
    for (col_idx, col_items) in cols.into_iter().enumerate() {
        let mut col = v_flex().flex_shrink_0().gap(px(6.0));
        for (name, title) in col_items {
            let name_owned = name.to_string();
            let label = title.unwrap_or(name).to_string();
            col = col.child(
                Checkbox::new(ElementId::from(format!("{key_prefix}-{col_idx}-{name}")))
                    .label(label)
                    .text_size(px(16.0))
                    .center_label()
                    .whitespace_nowrap()
                    .checked(selected.contains(name))
                    .disabled(!enabled)
                    .on_change(on_bool_message(root, move |v| {
                        Message::Tools(ToolEvent::ToggleAgentTool(name_owned.clone(), v))
                    })),
            );
        }
        row = row.child(col);
    }
    row.into_any_element()
}

fn mcp_tools_section_view(
    tools: &ToolState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let state = &tools.tool_list_state;
    let groups = &tools.tool_registry.mcp;
    let header = section_header(MCP_TOOLS, state.mcp_expanded, lang, root, cx);
    if !state.mcp_expanded
        || (groups.is_empty() && tools.mcp_errors.is_empty() && tools.mcp_pending.is_empty())
    {
        return v_flex().w_full().child(header).into_any_element();
    }

    let mut missing: Vec<&str> = tools
        .mcp_errors
        .keys()
        .chain(tools.mcp_pending.iter())
        .filter(|name| !groups.iter().any(|(g, _)| g == *name))
        .map(String::as_str)
        .collect();
    missing.sort_unstable();
    missing.dedup();

    let mut body = v_flex().w_full().gap_1().pl_1();
    for (server, tools_opt) in groups
        .iter()
        .map(|(s, t)| (s.as_str(), Some(t.as_slice())))
        .chain(missing.into_iter().map(|s| (s, None)))
    {
        body = body.child(mcp_server_group_view(
            state, server, tools_opt, tools, lang, root, cx,
        ));
    }

    v_flex()
        .w_full()
        .gap_1()
        .child(header)
        .child(body)
        .into_any_element()
}

fn mcp_server_group_view(
    state: &ToolListState,
    server: &str,
    tools_opt: Option<&[McpTool]>,
    tools: &ToolState,
    lang: Lang,
    root: &WeakEntity<AppView>,
    cx: &GpuiApp,
) -> AnyElement {
    let selected = &tools.enabled_tools;
    let error = tools.mcp_errors.get(server).copied();
    let pending = tools.mcp_pending.contains(server);
    let enabled = tools.enabled_mcp_servers.contains(server);
    let label = match (pending, error) {
        (true, Some(_)) => format!("{server} ({})", lang.tr("Reconnect...")),
        (true, None) => format!("{server} ({})", lang.tr("Connecting...")),
        (false, Some(failure)) => format!("{server} ({})", failure_label(failure, lang)),
        (false, None) => server.to_string(),
    };
    let server_name = server.to_string();
    let server_cb = Checkbox::new(ElementId::from(format!("mcp-server-{server}")))
        .label(label)
        .text_size(px(16.0))
        .center_label()
        .checked(enabled)
        .on_change(on_bool_message(root, move |v| {
            Message::Tools(ToolEvent::ToggleMcpServer(server_name.clone(), v))
        }));

    let mut header = h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(server_cb));
    let Some(server_tools) = tools_opt.filter(|t| !t.is_empty()) else {
        return header.into_any_element();
    };

    let expanded = state.mcp_server_expanded(server);
    let columns = state.mcp_columns_for(server);
    let all_selected = server_tools.iter().all(|t| selected.contains(&t.name));
    let bulk_label = if all_selected {
        "Deselect All"
    } else {
        "Select All"
    };
    let bulk_server = server.to_string();
    let cols_server = server.to_string();
    let exp_server = server.to_string();

    header = header
        .child(
            small_secondary_button(
                ElementId::from(format!("mcp-bulk-{server}")),
                lang.tr(bulk_label).to_string(),
                cx,
            )
            .disabled(!enabled)
            .on_click(on_message(
                root,
                Message::Tools(ToolEvent::SetMcpServerTools(bulk_server, !all_selected)),
            )),
        )
        .child(
            small_secondary_button(
                ElementId::from(format!("mcp-cols-{server}")),
                if columns == 1 {
                    lang.tr("1 col").to_string()
                } else {
                    lang.tr("{} cols").replacen("{}", &columns.to_string(), 1)
                },
                cx,
            )
            .tooltip(lang.tr("Grid columns: click to cycle").to_string())
            .on_click(on_message(
                root,
                Message::Tools(ToolEvent::CycleMcpColumns(cols_server)),
            )),
        )
        .child(icons::chevron_button(
            format!("mcp-expand-{server}"),
            expanded,
            lang,
            root,
            Message::Tools(ToolEvent::ToggleMcpServerExpanded(exp_server)),
        ));

    if !expanded {
        return header.into_any_element();
    }

    let items: Vec<(&str, Option<&str>)> = server_tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.title.as_deref()))
        .collect();
    v_flex()
        .w_full()
        .gap_1()
        .child(header)
        .child(tool_grid(
            items,
            selected,
            enabled,
            columns,
            &format!("mcp-tool-{server}"),
            root,
        ))
        .into_any_element()
}

/// Short, translated label for a discovery failure category.
fn failure_label(failure: DiscoverFailure, lang: Lang) -> &'static str {
    let key = match failure {
        DiscoverFailure::BadCommand => "command not found",
        DiscoverFailure::Spawn => "failed to launch",
        DiscoverFailure::Connect => "connection failed",
        DiscoverFailure::List => "tool listing failed",
        DiscoverFailure::Empty => "no tools",
        DiscoverFailure::Timeout => "timed out",
    };
    lang.tr(key)
}
