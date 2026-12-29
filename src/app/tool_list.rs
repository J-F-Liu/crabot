//! Left-pane tool-list section state and per-server MCP grid preferences.

use std::collections::{HashMap, HashSet};

use crabot::settings::McpServerSetting;

pub const BUILTIN_TOOLS: &str = "Builtin Tools";
pub const CUSTOM_TOOLS: &str = "Custom Tools";
pub const MCP_TOOLS: &str = "MCP Tools";

/// Default and maximum number of columns used for tool checkboxes.
pub(crate) const TOOL_GRID_COLS: usize = 3;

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
