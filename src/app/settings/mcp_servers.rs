//! MCP Servers tab events and state transitions.

use indexmap::IndexMap;

use super::state::{SettingsState, numbered_name, remove_expanded, toggle_expanded, unique_name};
use super::types::SettingsTab;
use crate::tools::mcp::{McpServer, McpTransport};

/// Events for the MCP Servers tab.
#[derive(Debug, Clone)]
pub(crate) enum McpEvent {
    /// Expand/collapse the MCP server card at the given index.
    ToggleMcp(usize),
    /// Append a new blank MCP server and expand its card.
    NewMcp,
    DeleteMcp(usize),
    EditMcpName(usize, String),
    /// Switch a server's transport kind ("stdio" or "http").
    EditMcpTransport(usize, String),
    /// Edit the spawn command of a stdio server.
    EditMcpCmd(usize, String),
    /// Edit the URL of an HTTP server.
    EditMcpUrl(usize, String),
    ToggleMcpQualify(usize, bool),
    /// Add a key/value entry to the active transport's option map
    /// (env vars for stdio servers, HTTP headers for http servers).
    AddMcpMapEntry(usize),
    DeleteMcpMapEntry(usize, usize),
    EditMcpMapKey(usize, usize, String),
    EditMcpMapValue(usize, usize, String),
    /// Persist MCP servers to disk.
    SaveMcp,
}

/// Handle an MCP Servers tab event, mutating `state.working_mcp`.
pub(super) fn update(state: &mut SettingsState, event: McpEvent) {
    match event {
        McpEvent::ToggleMcp(index) => {
            toggle_expanded(&mut state.expanded_mcp, index);
        }
        McpEvent::NewMcp => {
            let name = unique_name("new_server", |n| {
                state.working_mcp.servers.iter().any(|s| s.name == n)
            });
            state.working_mcp.servers.push(McpServer {
                name,
                transport: McpTransport::Stdio {
                    cmd: String::new(),
                    env_vars: IndexMap::new(),
                },
                qualify_tool_names: false,
                prompt: String::new(),
            });
            state.expanded_mcp = Some(state.working_mcp.servers.len() - 1);
        }
        McpEvent::DeleteMcp(index) => {
            if index < state.working_mcp.servers.len() {
                state.working_mcp.servers.remove(index);
            }
            state.expanded_mcp = remove_expanded(state.expanded_mcp, index);
            state.mcp_map_row_uids.clear();
        }
        McpEvent::EditMcpName(index, v) => {
            if let Some(s) = state.mcp_mut(index) {
                s.name = v;
            }
        }
        McpEvent::EditMcpTransport(index, kind) => {
            if let Some(s) = state.mcp_mut(index) {
                let new_transport = match (kind.as_str(), &s.transport) {
                    ("http", McpTransport::Stdio { .. }) => Some(McpTransport::Http {
                        url: String::new(),
                        headers: IndexMap::new(),
                    }),
                    ("stdio", McpTransport::Http { .. }) => Some(McpTransport::Stdio {
                        cmd: String::new(),
                        env_vars: IndexMap::new(),
                    }),
                    _ => None,
                };
                if let Some(transport) = new_transport {
                    s.transport = transport;
                    state.mcp_map_row_uids.remove_key(&index);
                }
            }
        }
        McpEvent::EditMcpCmd(index, v) => {
            if let Some(s) = state.mcp_mut(index)
                && let McpTransport::Stdio { cmd, .. } = &mut s.transport
            {
                *cmd = v;
            }
        }
        McpEvent::EditMcpUrl(index, v) => {
            if let Some(s) = state.mcp_mut(index)
                && let McpTransport::Http { url, .. } = &mut s.transport
            {
                *url = v;
            }
        }
        McpEvent::ToggleMcpQualify(index, v) => {
            if let Some(s) = state.mcp_mut(index) {
                s.qualify_tool_names = v;
            }
        }
        McpEvent::AddMcpMapEntry(index) => {
            if let Some(s) = state.mcp_mut(index) {
                let (map, base) = match &mut s.transport {
                    McpTransport::Stdio { env_vars, .. } => (env_vars, "KEY"),
                    McpTransport::Http { headers, .. } => (headers, "HEADER"),
                };
                let key = numbered_name(base, map.len() + 1, |k| map.contains_key(k));
                map.insert(key, String::new());
            }
        }
        McpEvent::DeleteMcpMapEntry(server_index, index) => {
            if let Some(map) = state.mcp_map_mut(server_index)
                && index < map.len()
            {
                map.shift_remove_index(index);
                state.mcp_map_row_uids.remove(&server_index, index);
            }
        }
        McpEvent::EditMcpMapKey(server_index, index, new_key) => {
            // Rename the key in place, keeping the entry's position so
            // the row (and its input focus) doesn't jump while typing.
            // Renames that would collide with an existing key are ignored.
            if let Some(map) = state.mcp_map_mut(server_index)
                && index < map.len()
                && !map.contains_key(&new_key)
                && let Some((_, value)) = map.shift_remove_index(index)
            {
                let last = map.len();
                map.insert(new_key, value);
                map.move_index(last, index);
            }
        }
        McpEvent::EditMcpMapValue(server_index, index, v) => {
            if let Some(map) = state.mcp_map_mut(server_index)
                && let Some((_, value)) = map.get_index_mut(index)
            {
                *value = v;
            }
        }
        McpEvent::SaveMcp => {
            state.mcp_map_row_uids.clear();
            // Drop servers left with a blank name — they cannot be connected.
            state
                .working_mcp
                .servers
                .retain(|s| !s.name.trim().is_empty());
            for s in &mut state.working_mcp.servers {
                s.name = s.name.trim().to_string();
                // Drop key/value entries with a blank key.
                match &mut s.transport {
                    McpTransport::Stdio { env_vars, .. } => {
                        env_vars.retain(|k, _| !k.trim().is_empty());
                    }
                    McpTransport::Http { headers, .. } => {
                        headers.retain(|k, _| !k.trim().is_empty());
                    }
                }
            }
            // Deduplicate server names — keep the first occurrence of each name.
            // Duplicate names would corrupt the connection map and enable state.
            let mut seen = std::collections::HashSet::new();
            state
                .working_mcp
                .servers
                .retain(|s| seen.insert(s.name.clone()));
            // Collapse the card — indices may have shifted after pruning.
            state.expanded_mcp = None;
            state.save_feedback = Some(SettingsTab::McpServers);
        }
    }
}
