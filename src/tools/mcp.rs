//! MCP (Model Context Protocol) client manager.
//!
//! Auto-discovers tools from configured MCP servers defined in
//! `~/.crabot/mcp.ron` and makes them available as `Tool` implementations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use indexmap::IndexMap;
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, ContentBlock, Implementation,
    ResourceContents,
};
use rmcp::service::{Peer, RoleClient, RunningService, ServiceExt as _};
use rmcp::transport::child_process::TokioChildProcess;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransport;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use shell_words::split;

use super::{Tool, tool_limits};

// ── Configuration types ──────────────────────────────────────────────

/// Transport method for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpTransport {
    /// Stdio transport (spawns a child process).
    Stdio {
        /// The command to spawn (e.g. "npx -y @org/server").
        cmd: String,
        /// Extra environment variables for the child process.
        #[serde(default)]
        env_vars: IndexMap<String, String>,
    },
    /// Streamable HTTP transport.
    Http {
        /// The server URL (e.g. "http://localhost:8000/mcp").
        url: String,
        /// Custom HTTP headers to include with every request.
        #[serde(default)]
        headers: IndexMap<String, String>,
    },
}

impl McpTransport {
    /// Whether the transport has a command or URL to connect to.
    pub fn has_target(&self) -> bool {
        match self {
            McpTransport::Stdio { cmd, .. } => !cmd.trim().is_empty(),
            McpTransport::Http { url, .. } => !url.trim().is_empty(),
        }
    }
}

/// A single MCP server definition in `~/.crabot/mcp.ron`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServer {
    /// Human-readable identifier for this server.
    pub name: String,
    /// Transport method used to communicate with the MCP server.
    pub transport: McpTransport,
    /// If true, tool names are prefixed with `{server_name}_`.
    pub qualify_tool_names: bool,
}

/// Persistable list of configured MCP servers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpList {
    pub servers: Vec<McpServer>,
}

impl McpList {
    /// Path to `~/.crabot/mcp.ron`.
    pub fn path() -> PathBuf {
        crate::setup::config_dir().join("mcp.ron")
    }

    /// Load from disk; a missing or unparsable file is replaced by the bundled
    /// defaults after an unparsable one is moved aside (and its `.bak` tried).
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    /// Load `path`, restoring or seeding the file when it disappeared.
    fn load_from(path: &Path) -> Self {
        if let Some(list) = crate::atomic::load_ron(path) {
            // A recovered `.bak` leaves the primary file missing.
            if !path.is_file()
                && let Err(e) = crate::atomic::save_ron(path, &list, mcp_pretty_config())
            {
                tracing::warn!(path = %path.display(), "failed to restore mcp.ron: {e}");
            }
            return list;
        }
        let defaults = crate::setup::default_mcp();
        if let Err(e) = crate::atomic::write_atomic(path, defaults.as_bytes()) {
            tracing::warn!(path = %path.display(), "failed to seed default mcp.ron: {e}");
        }
        ron::from_str(defaults).unwrap_or_default()
    }

    /// Save the server list to disk as RON text.
    pub fn save(&self) {
        let path = Self::path();
        if let Err(e) = crate::atomic::save_ron(&path, self, mcp_pretty_config()) {
            tracing::error!(path = %path.display(), "failed to save mcp.ron: {e}");
        }
    }
}

/// RON formatting for `mcp.ron`, keeping URLs and commands unescaped.
fn mcp_pretty_config() -> ron::ser::PrettyConfig {
    ron::ser::PrettyConfig::default().escape_strings(false)
}

// ── McpTool: wraps a remote MCP tool as a local `Tool` ───────────────

/// A tool discovered from an MCP server, implementing the local `Tool` trait.
///
/// Tool calls are dispatched to the remote server via the retained `Peer`.
#[derive(Clone)]
pub struct McpTool {
    /// Qualified name (e.g. `"filesystem_read_file"` or bare name).
    /// This is what the LLM sees and uses when calling the tool.
    pub name: String,
    /// Original tool name, used in execute requests to the remote server.
    pub remote_name: String,
    /// A human-readable title for the tool, if provided by the server.
    pub title: Option<String>,
    /// Description from the remote tool.
    pub description: String,
    /// JSON Schema for the tool's input parameters.
    pub schema: Value,
    /// Handle for calling the remote server.
    peer: Peer<RoleClient>,
}

/// LLM-facing tool name: `{server}_{remote}` when qualifying, else `remote`.
pub fn tool_name(server_name: &str, qualify: bool, remote_name: &str) -> String {
    if qualify {
        format!("{server_name}_{remote_name}")
    } else {
        remote_name.to_string()
    }
}

impl McpTool {
    fn new(
        server_name: &str,
        qualify: bool,
        remote: rmcp::model::Tool,
        peer: Peer<RoleClient>,
    ) -> Self {
        let remote_name = remote.name.to_string();
        let name = tool_name(server_name, qualify, &remote_name);
        let description = remote
            .description
            .unwrap_or_else(|| "No description provided.".into());
        // Convert `Arc<JsonObject>` → `Value`
        let schema = Value::Object(remote.input_schema.as_ref().clone());

        Self {
            name,
            remote_name,
            title: remote.title,
            description: description.into_owned(),
            schema,
            peer,
        }
    }
    /// Display label: the MCP `title` if provided, otherwise the bare name.
    pub fn title(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.remote_name)
    }
}

impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn schema(&self) -> Value {
        self.schema.clone()
    }

    fn execute_inner(
        &self,
        args: &Value,
        _workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        // Strict-mode schemas coerce free-form objects to strings; restore
        // them from their JSON encoding before forwarding to the server.
        let mut args = args.clone();
        super::decode_stringified_args(&self.schema, &mut args);
        let arguments: Map<String, Value> = args.as_object().cloned().unwrap_or_default();

        let params = CallToolRequestParams::new(self.remote_name.clone()).with_arguments(arguments);

        let peer = self.peer.clone();
        let handle = tokio::runtime::Handle::current();
        let name = self.name.clone();

        let result: Result<rmcp::model::CallToolResult, String> =
            tokio::task::block_in_place(move || {
                let call_timeout = Duration::from_millis(tool_limits().mcp_call_timeout_ms);
                let call_secs = call_timeout.as_secs();
                handle.block_on(async move {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => {
                            Err(format!("Tool '{name}' cancelled by user"))
                        }
                        result = tokio::time::timeout(call_timeout, peer.call_tool(params)) => {
                            match result {
                                Ok(Ok(result)) => Ok(result),
                                Ok(Err(e)) => Err(e.to_string()),
                                Err(_) => Err(format!(
                                    "Tool '{name}' timed out after {call_secs}s",
                                )),
                            }
                        }
                    }
                })
            });

        let result = result?;

        if result.is_error == Some(true) {
            let text = result
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            return Err(if text.is_empty() {
                format!("Tool '{}' returned an error", self.name)
            } else {
                text
            });
        }

        Ok(format_call_tool_result(&result))
    }
}

/// Format a `CallToolResult` into a human-readable string.
fn format_call_tool_result(result: &rmcp::model::CallToolResult) -> String {
    let mut out = String::new();
    for block in &result.content {
        match block {
            ContentBlock::Text(t) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&t.text);
            }
            ContentBlock::Image(_) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str("[image content]");
            }
            ContentBlock::Audio(_) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str("[audio content]");
            }
            ContentBlock::Resource(r) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                let mime = match &r.resource {
                    ResourceContents::TextResourceContents { mime_type, .. } => {
                        mime_type.as_deref().unwrap_or("text/plain")
                    }
                    ResourceContents::BlobResourceContents { mime_type, .. } => {
                        mime_type.as_deref().unwrap_or("application/octet-stream")
                    }
                    _ => "unknown",
                };
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!("[embedded resource: mime={mime}]"),
                );
            }
            ContentBlock::ResourceLink(r) => {
                if !out.is_empty() {
                    out.push('\n');
                }
                let _ = std::fmt::Write::write_fmt(
                    &mut out,
                    format_args!("[resource link: {}]", r.uri),
                );
            }
            _ => {}
        }
    }

    if out.is_empty()
        && let Some(ref sc) = result.structured_content
    {
        out = sc.to_string();
    }

    if out.is_empty() {
        out = "(empty result)".to_string();
    }

    super::truncate_output(out)
}

// ── Connection manager ───────────────────────────────────────────────

/// Retained MCP connections, kept alive for the lifetime of the process.
///
/// Each [`McpConnection`] owns a `RunningService` whose `DropGuard` cancels the
/// background JSON-RPC task and closes the transport (killing stdio child
/// processes) when dropped. The [`Peer`] handles stored inside each [`McpTool`]
/// are *not* enough to keep a connection alive — they only hold an `mpsc`
/// sender whose receiver lives in the dropped service task. Without retaining
/// the connections here, every discovered tool would be dead on arrival, with
/// all `call_tool` requests failing as `TransportClosed`.
///
/// The `u64` is the epoch of the discovery that produced the connection, so a
/// superseded attempt cannot replace a newer one.
static MCP_CONNECTIONS: LazyLock<Mutex<HashMap<String, (u64, McpConnection)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// State for an MCP connection.
pub struct McpConnection {
    /// Keep the service alive so the connection persists.
    _service: RunningService<RoleClient, ClientConfig>,
    /// Peer handle for making tool calls / listing tools.
    pub peer: Peer<RoleClient>,
}

impl McpConnection {
    pub fn peer(&self) -> Peer<RoleClient> {
        self.peer.clone()
    }

    /// List all tools from this server's peer, handling pagination automatically.
    pub async fn list_tools(&self) -> Result<Vec<rmcp::model::Tool>, rmcp::service::ServiceError> {
        self.peer.list_all_tools().await
    }
}

/// Retain `conn` for `server` unless a newer discovery already installed one.
fn retain_connection(server: &str, epoch: u64, conn: McpConnection) {
    let mut connections = crate::lock(&MCP_CONNECTIONS);
    if connections
        .get(server)
        .is_some_and(|(current, _)| *current > epoch)
    {
        return; // `conn` drops here, killing its service.
    }
    connections.insert(server.to_string(), (epoch, conn));
}

/// Drop the connection for `server_name`, killing its child process if any.
pub fn drop_connection(server_name: &str) {
    crate::lock(&MCP_CONNECTIONS).remove(server_name);
}

/// Drop `server`'s connection when it was produced by the discovery `epoch`.
pub fn discard_connection(server: &str, epoch: u64) {
    let mut connections = crate::lock(&MCP_CONNECTIONS);
    if connections
        .get(server)
        .is_some_and(|(current, _)| *current <= epoch)
    {
        connections.remove(server);
    }
}

/// Whether a live connection exists for `server_name`.
pub fn has_connection(server_name: &str) -> bool {
    crate::lock(&MCP_CONNECTIONS).contains_key(server_name)
}

/// Build a `ClientConfig` for the MCP handshake.
fn make_client_config() -> ClientConfig {
    ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::from_build_env(),
    )
}

/// Why discovery failed; shown in the UI instead of raw error text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverFailure {
    /// Empty, unparsable, or missing command.
    BadCommand,
    /// Server process could not be spawned.
    Spawn,
    /// Transport connect or handshake failed.
    Connect,
    /// `tools/list` request failed.
    List,
    /// Server advertised no tools.
    Empty,
    /// Connect or listing timed out.
    Timeout,
}

/// Discovery outcome: tools on success, failure category otherwise.
pub type DiscoverResult = Result<Vec<McpTool>, DiscoverFailure>;

/// Failed connect attempt: `(UI category, log detail)`.
type ConnectError = (DiscoverFailure, String);

impl DiscoverFailure {
    fn with(self, detail: impl Into<String>) -> ConnectError {
        (self, detail.into())
    }
}

/// Wrap a live service as a retained connection.
fn connection(service: RunningService<RoleClient, ClientConfig>) -> McpConnection {
    McpConnection {
        peer: service.peer().clone(),
        _service: service,
    }
}

impl McpServer {
    /// Categorized connect attempt.
    async fn connect(&self) -> Result<McpConnection, ConnectError> {
        match &self.transport {
            McpTransport::Stdio { cmd, env_vars } => connect_stdio(cmd, env_vars).await,
            McpTransport::Http { url, headers } => connect_http(self, url, headers).await,
        }
    }
}

async fn connect_stdio(
    command: &str,
    env_vars: &IndexMap<String, String>,
) -> Result<McpConnection, ConnectError> {
    use DiscoverFailure as F;
    let parts = split(command)
        .map_err(|e| F::BadCommand.with(format!("Failed to parse '{command}': {e}")))?;
    let (exe, args) = parts
        .split_first()
        .ok_or_else(|| F::BadCommand.with("Empty command"))?;
    // Resolve via PATH so bare names like `npx` work (esp. Windows `.cmd` shims).
    let mut cmd = rmcp::transport::which_command(exe)
        .map_err(|e| F::BadCommand.with(format!("Command '{exe}' not found: {e}")))?;
    cmd.args(args);
    for (k, v) in env_vars {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW: no console flash.
    // Builder forces stderr to null; `::new()` would inherit into our console.
    let transport = TokioChildProcess::builder(cmd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|(proc, _)| proc)
        .map_err(|e| F::Spawn.with(format!("Spawn failed: {e}")))?;
    let service = make_client_config()
        .serve(transport)
        .await
        .map_err(|e| F::Connect.with(format!("Handshake failed: {e}")))?;
    Ok(connection(service))
}

async fn connect_http(
    server: &McpServer,
    url: &str,
    headers: &IndexMap<String, String>,
) -> Result<McpConnection, ConnectError> {
    use http::{HeaderName, HeaderValue};
    let mut custom_headers: HashMap<HeaderName, HeaderValue> =
        HashMap::with_capacity(headers.len());
    for (k, v) in headers {
        let name = match HeaderName::from_bytes(k.as_bytes()) {
            Ok(name) => name,
            Err(e) => {
                tracing::warn!(server = %server.name, header = %k, "dropping invalid MCP header name: {e}");
                continue;
            }
        };
        let value = match HeaderValue::from_str(v) {
            Ok(value) => value,
            Err(e) => {
                tracing::warn!(server = %server.name, header = %k, "dropping invalid MCP header value: {e}");
                continue;
            }
        };
        custom_headers.insert(name, value);
    }
    let config =
        rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(url)
            .custom_headers(custom_headers);
    let transport = StreamableHttpClientTransport::from_config(config);
    let service = make_client_config()
        .serve(transport)
        .await
        .map_err(|e| DiscoverFailure::Connect.with(format!("Handshake failed: {e}")))?;
    Ok(connection(service))
}

/// Connect to one MCP server and discover its tools, reporting `(server_name, outcome)`.
/// `epoch` identifies the attempt so a superseded one cannot retain its connection.
pub async fn discover_mcp_server(server: McpServer, epoch: u64) -> (String, DiscoverResult) {
    use DiscoverFailure as F;
    let name = server.name.clone();
    let timeout = Duration::from_millis(tool_limits().mcp_connect_timeout_ms);
    let secs = timeout.as_secs();
    let conn = match tokio::time::timeout(timeout, server.connect()).await {
        Ok(Ok(conn)) => conn,
        Ok(Err((failure, detail))) => {
            tracing::warn!("MCP '{name}' connect failed: {detail}");
            return (name, Err(failure));
        }
        Err(_) => {
            tracing::warn!("MCP '{name}' connect timed out after {secs}s");
            return (name, Err(F::Timeout));
        }
    };
    match tokio::time::timeout(timeout, conn.list_tools()).await {
        Ok(Ok(tools)) if tools.is_empty() => {
            tracing::warn!("MCP '{name}' advertised no tools");
            (name, Err(F::Empty))
        }
        Ok(Ok(tools)) => {
            let peer = conn.peer();
            let qualify = server.qualify_tool_names;
            let discovered = tools
                .into_iter()
                .map(|t| McpTool::new(&name, qualify, t, peer.clone()))
                .collect::<Vec<_>>();
            tracing::debug!(server = %name, tools = discovered.len(), "MCP tools discovered");
            // Retain the connection; only a newer discovery may replace it.
            retain_connection(&name, epoch, conn);
            (name, Ok(discovered))
        }
        Ok(Err(e)) => {
            tracing::warn!("MCP '{name}' tools/list failed: {e}");
            (name, Err(F::List))
        }
        Err(_) => {
            tracing::warn!("MCP '{name}' tools/list timed out after {secs}s");
            (name, Err(F::Timeout))
        }
    }
}

// ── Tests ──────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &McpList) -> Vec<&str> {
        list.servers
            .iter()
            .map(|server| server.name.as_str())
            .collect()
    }

    #[test]
    fn load_reseeds_default_servers_after_quarantine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.ron");
        std::fs::write(&path, "(servers: [(name: \"legacy\")])").unwrap();

        let list = McpList::load_from(&path);

        let defaults: McpList = ron::from_str(crate::setup::default_mcp()).unwrap();
        assert!(!defaults.servers.is_empty());
        assert_eq!(names(&list), names(&defaults));
        let seeded: McpList = ron::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(names(&seeded), names(&defaults));
        assert!(
            std::fs::read_dir(dir.path())
                .unwrap()
                .flatten()
                .any(|entry| { entry.file_name().to_string_lossy().contains("mcp.invalid-") })
        );
    }
}
