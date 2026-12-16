//! The [`ToolRegistry`]: owned registry of all tools (built-in, custom, and
//! MCP-discovered), plus genai declaration and unknown-tool helpers.

use genai::chat::Tool as GenaiTool;
use std::collections::HashSet;
use std::sync::Arc;

use super::builtin::{
    ask, bash, computer_use, crate_source, edit, fetch, find, process, read, renew, screenshot,
    search, send_input, task, todo, write,
};
use super::tool::{Tool, ToolRef};
use super::{custom, mcp};

/// Declare the built-in tools once, generating [`BUILTIN_NAMES`] alongside them.
macro_rules! builtin_tools {
    ($todo:ident; $($name:literal => $tool:expr),+ $(,)?) => {
        /// Names of the built-in tools, in registry order.
        pub const BUILTIN_NAMES: &[&str] = &[$($name),+];

        /// The built-in tools, in registry order.
        fn builtin_tools($todo: &todo::TodoList) -> Vec<ToolRef> {
            vec![$($tool),+]
        }
    };
}

builtin_tools! {
    todo_items; // name of the generated fn's shared todo list parameter
    "read" => Arc::new(read::ReadTool),
    "write" => Arc::new(write::WriteTool),
    "edit" => Arc::new(edit::EditTool),
    "find" => Arc::new(find::FindTool),
    "search" => Arc::new(search::SearchTool),
    "bash" => Arc::new(bash::BashTool),
    "process" => Arc::new(process::ProcessTool),
    "ask" => Arc::new(ask::AskTool),
    "todo" => Arc::new(todo::TodoTool::new(Arc::clone(todo_items))),
    "task" => Arc::new(task::TaskTool),
    "renew" => Arc::new(renew::RenewTool),
    "fetch" => Arc::new(fetch::FetchTool),
    "screenshot" => Arc::new(screenshot::ScreenshotTool),
    "send_input" => Arc::new(send_input::SendInputTool),
    "computer_use" => Arc::new(computer_use::ComputerUseTool),
    "crate_source" => Arc::new(crate_source::CrateSourceTool),
}

/// Owned registry of all tools (built-in, custom, and MCP-discovered).
pub struct ToolRegistry {
    pub builtin: Vec<ToolRef>,
    pub custom: Vec<custom::CustomTool>,
    /// MCP tools grouped by server name: `(server_name, tools)`.
    pub mcp: Vec<(String, Vec<mcp::McpTool>)>,
    pub builtin_names: Vec<String>,
    pub custom_names: Vec<String>,
    pub mcp_servers: Vec<mcp::McpServer>,
    /// Shared todo list — written by the `todo` tool, read by the right pane.
    pub todo_items: todo::TodoList,
}

impl ToolRegistry {
    /// Create a new registry pre-populated with the sixteen built-in tools.
    pub fn new() -> Self {
        let todo_items = todo::create_todo_list(Vec::new());
        Self {
            builtin: builtin_tools(&todo_items),
            builtin_names: BUILTIN_NAMES.iter().map(|name| name.to_string()).collect(),
            custom: Vec::new(),
            mcp: Vec::new(),
            custom_names: Vec::new(),
            mcp_servers: Vec::new(),
            todo_items,
        }
    }

    /// Replace the custom tools, dropping names already owned by a built-in.
    pub fn register_custom(&mut self, mut tool_list: custom::ToolList) {
        tool_list.custom_tools.retain(|tool| {
            let shadowed = BUILTIN_NAMES.contains(&tool.name.as_str());
            if shadowed {
                tracing::warn!(
                    tool = %tool.name,
                    "ignoring custom tool that shadows a built-in tool"
                );
            }
            !shadowed
        });
        self.custom_names = tool_list.names();
        self.custom = tool_list.custom_tools;
    }

    /// Add or replace one MCP server's tools in the registry.
    pub fn register_mcp_group(&mut self, server_name: String, tools: Vec<mcp::McpTool>) {
        upsert_group(&mut self.mcp, server_name, tools);
    }

    /// Remove a server's tools from the registry, returning them.
    pub fn take_mcp_group(&mut self, server_name: &str) -> Vec<mcp::McpTool> {
        remove_group(&mut self.mcp, server_name).unwrap_or_default()
    }

    /// Look up an MCP server config by name.
    pub fn find_mcp_server(&self, server: &str) -> Option<mcp::McpServer> {
        self.mcp_servers.iter().find(|s| s.name == server).cloned()
    }

    /// Whether a built-in, custom, or other MCP server's tool claims `name`.
    /// Callers must already have removed the server's own group (`take_mcp_group`).
    pub fn owns_name(&self, name: &str) -> bool {
        self.claims_name(name, None)
    }

    /// [`Self::owns_name`] for callers that still hold the group named `server`.
    pub fn owns_name_except(&self, name: &str, server: &str) -> bool {
        self.claims_name(name, Some(server))
    }

    /// Whether a built-in, custom, or MCP tool other than `except_server` claims `name`.
    fn claims_name(&self, name: &str, except_server: Option<&str>) -> bool {
        BUILTIN_NAMES.contains(&name)
            || self.custom_names.iter().any(|n| n == name)
            || self
                .mcp
                .iter()
                .filter(|(server, _)| Some(server.as_str()) != except_server)
                .flat_map(|(_, tools)| tools.iter())
                .any(|tool| tool.name == name)
    }

    /// Tools listed for `server`, or `None` while it has no listing.
    fn mcp_group(&self, server: &str) -> Option<&[mcp::McpTool]> {
        self.mcp
            .iter()
            .find(|(name, _)| name == server)
            .map(|(_, tools)| tools.as_slice())
    }

    /// Names of the tools listed for `server`, empty when it is not listed yet.
    pub fn mcp_tool_names(&self, server: &str) -> HashSet<String> {
        self.mcp_group(server)
            .map(|tools| tools.iter().map(|t| t.name.clone()).collect())
            .unwrap_or_default()
    }

    /// Whether any of `server`'s own listed tools is in `enabled`; a name
    /// another built-in, custom, or MCP tool claims does not count.
    pub fn mcp_server_has_enabled_tools(&self, server: &str, enabled: &HashSet<String>) -> bool {
        self.mcp_group(server).is_some_and(|tools| {
            tools.iter().any(|tool| {
                enabled.contains(&tool.name) && !self.owns_name_except(&tool.name, server)
            })
        })
    }

    /// Servers that list `tool` as their own: a name a built-in, custom, or
    /// other MCP server also claims belongs to that tool's checkbox instead.
    pub fn mcp_servers_owning<'a>(&'a self, tool: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.mcp
            .iter()
            .filter(move |(server, tools)| {
                tools.iter().any(|t| t.name == tool) && !self.owns_name_except(tool, server)
            })
            .map(|(server, _)| server.as_str())
    }

    /// Return a clone of all custom tool names.
    pub fn custom_names(&self) -> Vec<String> {
        self.custom_names.to_vec()
    }

    /// Return names of all registered tools (built-in + custom + MCP).
    pub fn all_names(&self) -> impl Iterator<Item = &String> {
        self.builtin_names
            .iter()
            .chain(self.custom_names.iter())
            .chain(
                self.mcp
                    .iter()
                    .flat_map(|(_s, tools)| tools.iter().map(|t| &t.name)),
            )
    }

    /// Return a snapshot of the current todo list.
    pub fn snapshot_todo(&self) -> Vec<todo::TodoItem> {
        self.todo_items
            .lock()
            .map(|items| items.clone())
            .unwrap_or_default()
    }

    /// Collect every tool whose name appears in `enabled`.
    /// MCP tools are further filtered by `enabled_servers` (server name must be present).
    pub fn enabled_tools(
        &self,
        enabled: &HashSet<String>,
        enabled_servers: &HashSet<String>,
    ) -> Vec<ToolRef> {
        let mut tools: Vec<ToolRef> = Vec::new();
        for tool in self.builtin.iter() {
            if enabled.contains(tool.name()) {
                tools.push(Arc::clone(tool));
            }
        }
        for t in &self.custom {
            if enabled.contains(&t.name) {
                tools.push(Arc::new(t.clone()));
            }
        }
        for (server, group) in &self.mcp {
            if enabled_servers.contains(server) {
                for t in group {
                    if enabled.contains(&t.name) {
                        tools.push(Arc::new(t.clone()));
                    }
                }
            }
        }
        tools
    }

    /// Look up a tool by name across builtin, custom, and MCP groups.
    /// Returns a reference-counted tool for execution.
    pub fn find_tool(&self, name: &str) -> Option<ToolRef> {
        // Search builtin tools.
        for tool in self.builtin.iter() {
            if tool.name() == name {
                return Some(Arc::clone(tool));
            }
        }
        // Search custom tools.
        for tool in &self.custom {
            if tool.name() == name {
                return Some(Arc::new(tool.clone()));
            }
        }
        // Search MCP tools.
        for (_server, tools) in &self.mcp {
            for tool in tools {
                if tool.name() == name {
                    return Some(Arc::new(tool.clone()));
                }
            }
        }
        None
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Replace the group named `name` in `groups`, or append it.
fn upsert_group<T>(groups: &mut Vec<(String, Vec<T>)>, name: String, items: Vec<T>) {
    match groups.iter_mut().find(|(n, _)| *n == name) {
        Some(existing) => *existing = (name, items),
        None => groups.push((name, items)),
    }
}

/// Remove the group named `name` from `groups`, returning its items.
fn remove_group<T>(groups: &mut Vec<(String, Vec<T>)>, name: &str) -> Option<Vec<T>> {
    let pos = groups.iter().position(|(n, _)| n == name)?;
    Some(groups.remove(pos).1)
}

/// Build the genai tools list from a set of tool refs.
pub fn build_tools(tools: &[ToolRef], strict: bool) -> Vec<GenaiTool> {
    tools.iter().map(|t| t.tool_declaration(strict)).collect()
}

/// Build a helpful error message when an unknown tool is requested.
pub fn unknown_tool_message(name: &str) -> String {
    let hint = match name {
        "grep" => Some(
            "use the `search` tool instead; inside bash, prefer `rg` over `grep -r` because `grep -r` does not read `.gitignore`",
        ),
        "cat" => Some("use the read tool instead"),
        "ls" | "dir" => Some("use the find or bash tool instead"),
        "mv" | "cp" | "rm" | "mkdir" => Some("use the bash tool instead"),
        "curl" | "wget" => Some("use the fetch tool instead"),
        "git" => Some("use the bash tool instead"),
        _ => None,
    };

    match hint {
        Some(suggestion) => format!("Unknown tool: {name} — {suggestion}"),
        None => format!("Unknown tool: {name}"),
    }
}
