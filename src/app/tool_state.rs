use std::collections::{HashMap, HashSet};

use crate::app::{App, Message, ToolEvent};
use crabot::HashSetExt;
use crabot::tools;
use iced::Task;

/// Drop `removed` tool names from `enabled` and add `added` ones.
pub(crate) fn apply_names(enabled: &mut HashSet<String>, removed: &[String], added: &[String]) {
    enabled.retain(|name| !removed.contains(name));
    enabled.extend(added.iter().cloned());
}

/// Apply a tool-name change to every tab's option snapshot.
pub(crate) fn sync_tab_tool_names(app: &mut App, removed: &[String], added: &[String]) {
    for tab in &mut app.conversation.session_tabs {
        apply_names(&mut tab.pane.enabled_tools, removed, added);
    }
}

/// The new name of `name`, or itself when it is not renamed.
fn renamed(name: &str, renames: &HashMap<String, String>) -> String {
    renames
        .get(name)
        .cloned()
        .unwrap_or_else(|| name.to_string())
}

/// Move `enabled` entries onto their renamed names.
fn rename_tools(enabled: &mut HashSet<String>, renames: &HashMap<String, String>) {
    *enabled = enabled.iter().map(|name| renamed(name, renames)).collect();
}

/// Apply a tool-name mapping to every tab's option snapshot.
fn sync_tab_tool_renames(app: &mut App, renames: &HashMap<String, String>) {
    for tab in &mut app.conversation.session_tabs {
        rename_tools(&mut tab.pane.enabled_tools, renames);
    }
}

/// Whether the saved config needs a fresh connection and tool listing.
fn is_reconfigured(old: &tools::mcp::McpServer, new: &tools::mcp::McpServer) -> bool {
    old.transport != new.transport || old.qualify_tool_names != new.qualify_tool_names
}

/// Reload a reconfigured server, keeping its enabled state and tool picks.
fn reload_mcp_server(
    app: &mut App,
    old: &tools::mcp::McpServer,
    new: &tools::mcp::McpServer,
) -> Task<Message> {
    let tool_name = |tool: &tools::mcp::McpTool| {
        tools::mcp::tool_name(&new.name, new.qualify_tool_names, &tool.remote_name)
    };
    let group = app.tools.tool_registry.take_mcp_group(&old.name);
    let known = group.iter().map(&tool_name).collect();
    // Never move an enabled flag onto or off a name another tool still claims.
    let renames: HashMap<String, String> = group
        .iter()
        .map(|tool| (tool.name.clone(), tool_name(tool)))
        .filter(|(from, to)| {
            from != to
                && !app.tools.tool_registry.owns_name(from)
                && !app.tools.tool_registry.owns_name(to)
        })
        .collect();
    rename_tools(&mut app.tools.enabled_tools, &renames);
    sync_tab_tool_renames(app, &renames);
    tools::mcp::drop_connection(&old.name);
    app.tools.mcp_errors.remove(&old.name);
    app.tools.mcp_known_tools.insert(old.name.clone(), known);
    tracing::debug!(server = %old.name, renamed = renames.len(), "reloading MCP server");
    app.tools.start_discovery(new.clone())
}

/// Whether another tab has `server` enabled; the live pane holds this tab's.
fn used_by_other_tab(app: &App, server: &str) -> bool {
    app.conversation
        .session_tabs
        .iter()
        .enumerate()
        .any(|(pos, tab)| {
            pos != app.conversation.viewing && tab.pane.enabled_mcp_servers.contains(server)
        })
}

/// Mark `server` off for the viewing tab; a server another tab still uses
/// keeps its connection and discovery state.
fn disable_mcp_server(app: &mut App, server: &str) {
    app.tools.enabled_mcp_servers.set(server.to_string(), false);
    if used_by_other_tab(app, server) {
        return;
    }
    tools::mcp::drop_connection(server);
    app.tools.mcp_errors.remove(server);
    app.tools.mcp_pending.remove(server);
    // An in-flight discovery must not re-add the tools.
    app.tools.next_epoch(server);
}

/// Disable `server` when no checked tool keeps it on.
fn disable_if_no_tools(app: &mut App, server: &str) {
    let registry = &app.tools.tool_registry;
    if !registry.mcp_server_has_enabled_tools(server, &app.tools.enabled_tools) {
        disable_mcp_server(app, server);
    }
}

/// Uncheck a server's tools, keeping names another tool still claims.
fn clear_mcp_tools(app: &mut App, server: &str) {
    for name in app.tools.tool_registry.mcp_tool_names(server) {
        if !app.tools.tool_registry.owns_name_except(&name, server) {
            app.tools.enabled_tools.remove(&name);
        }
    }
}

/// Apply a saved MCP server list: drop removed servers, reload reconfigured
/// ones, and discover new ones.
pub(crate) fn apply_saved_mcp_servers(
    app: &mut App,
    old_servers: &[tools::mcp::McpServer],
    servers: &[tools::mcp::McpServer],
) -> Task<Message> {
    let mut tasks: Vec<Task<Message>> = Vec::new();
    for old in old_servers {
        match servers.iter().find(|s| s.name == old.name) {
            Some(new) if is_reconfigured(old, new) => {
                tasks.push(reload_mcp_server(app, old, new));
            }
            Some(_) => {}
            None => {
                let removed = app.tools.drop_mcp_server(&old.name);
                sync_tab_tool_names(app, &removed, &[]);
            }
        }
    }
    // New servers get listed like at boot; an empty card would only fail.
    for new in servers {
        let is_new = old_servers.iter().all(|old| old.name != new.name);
        if is_new && new.transport.has_target() {
            tracing::debug!(server = %new.name, "discovering new MCP server");
            tasks.push(app.tools.start_discovery(new.clone()));
        }
    }
    Task::batch(tasks)
}

pub(crate) fn update(app: &mut App, event: ToolEvent) -> Task<Message> {
    match event {
        ToolEvent::ToggleMcpServer(server, enabled) => {
            if enabled {
                app.tools.enabled_mcp_servers.set(server.clone(), true);
                return app.tools.ensure_connection(&server, true);
            }
            // Clear its tools so a stale check can't revive it on a switch.
            disable_mcp_server(app, &server);
            clear_mcp_tools(app, &server);
        }
        ToolEvent::ToggleAgentTool(tool_name, enabled) => {
            app.tools.enabled_tools.set(tool_name.clone(), enabled);
            let servers: Vec<String> = app
                .tools
                .tool_registry
                .mcp_servers_owning(&tool_name)
                .map(str::to_string)
                .collect();
            let mut tasks: Vec<Task<Message>> = Vec::new();
            for server in servers {
                if enabled {
                    // A checked tool turns the server on.
                    app.tools.enabled_mcp_servers.insert(server.clone());
                    tasks.push(app.tools.ensure_connection(&server, false));
                } else {
                    disable_if_no_tools(app, &server);
                }
            }
            return Task::batch(tasks);
        }
        ToolEvent::SetMcpServerTools(server, enabled) => {
            if enabled {
                let names = app.tools.tool_registry.mcp_tool_names(&server);
                app.tools.enabled_tools.extend(names);
            } else {
                clear_mcp_tools(app, &server);
                // The server follows its last checked tool off.
                disable_if_no_tools(app, &server);
            }
        }
        ToolEvent::CycleMcpColumns(server) => app.tools.tool_list_state.cycle_mcp_columns(&server),
        ToolEvent::ToggleMcpServerExpanded(server) => app
            .tools
            .tool_list_state
            .toggle_mcp_server_expanded(&server),
        ToolEvent::McpToolsDiscovered((server, epoch, result)) => {
            // Drop superseded results or servers removed meanwhile.
            let stale = app
                .tools
                .mcp_discovery_epoch
                .get(&server)
                .copied()
                .unwrap_or(0)
                > epoch
                || app.tools.tool_registry.find_mcp_server(&server).is_none();
            if stale {
                // A superseded attempt may still have retained its connection.
                tools::mcp::discard_connection(&server, epoch);
                return Task::none();
            }
            app.tools.mcp_pending.remove(&server);
            match result {
                Ok(discovered) => {
                    // Success clears failures.
                    app.tools.mcp_errors.remove(&server);
                    // Known tools keep their state; only new ones use saved defaults.
                    let known = app
                        .tools
                        .mcp_known_tools
                        .remove(&server)
                        .unwrap_or_else(|| app.tools.tool_registry.mcp_tool_names(&server));
                    let added: Vec<String> = discovered
                        .iter()
                        .map(|t| t.name.clone())
                        .filter(|n| !known.contains(n) && app.settings.is_tool_enabled(n))
                        .collect();
                    app.tools
                        .tool_registry
                        .register_mcp_group(server.clone(), discovered);
                    app.tools.enabled_tools.extend(added.iter().cloned());
                    sync_tab_tool_names(app, &[], &added);
                    // Checked tools keep the server on; free a connection no tab uses.
                    if app
                        .tools
                        .tool_registry
                        .mcp_server_has_enabled_tools(&server, &app.tools.enabled_tools)
                    {
                        app.tools.enabled_mcp_servers.insert(server.clone());
                    } else if !app.tools.enabled_mcp_servers.contains(&server) {
                        disable_mcp_server(app, &server);
                    }
                }
                Err(failure) => {
                    app.tools.enabled_mcp_servers.remove(&server);
                    tools::mcp::drop_connection(&server);
                    app.tools.mcp_known_tools.remove(&server);
                    // Keep the old group visible, annotated with the failure.
                    app.tools.mcp_errors.insert(server, failure);
                }
            }
        }
    }
    Task::none()
}
