//! ACP (Agent Client Protocol) server bridge over HTTP or host-spawned stdio.
//!
//! When enabled, crabot binds a loopback-only HTTP server speaking the
//! [Agent Client Protocol](https://agentclientprotocol.com) v1, so ACP clients
//! (Zed, VS Code ACP extensions, …) can create sessions, send prompts, and
//! stream assistant text. Each ACP session maps to a foreground session tab.
//! The bridge is three pieces:
//!
//! - `build_agent_connection` — the SDK `Agent` builder with JSON-RPC handlers.
//!   Long-running handlers (`session/prompt`) hand work to a spawned task so
//!   the dispatch loop stays free for `session/cancel`.
//! - A command queue (handler → UI thread) pinged through a broadcast channel;
//!   the permanent `events()` subscription tick drives `App::update`.
//! - Per-session feed channels (UI thread → handler): the stream callback in
//!   `conversation::start_dialog` calls `forward_event`, which fans each
//!   `Content`/terminal event out to every feed registered for that session.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use crate::app::task::AppTask;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AuthenticateRequest, AuthenticateResponse, CancelNotification, ContentBlock,
    ContentChunk, InitializeRequest, InitializeResponse, MessageId, NewSessionRequest,
    NewSessionResponse, PromptRequest, PromptResponse, SessionCapabilities, SessionId,
    SessionNotification, SessionOptionsCapabilities, SessionOptionsRequest, SessionOptionsResponse,
    SessionSystemPromptCapabilities, SessionSystemPromptModeCapabilities,
    SessionSystemPromptOverrideCapabilities, SessionUpdate, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, SetSessionModeRequest, SetSessionModeResponse, StopReason,
    SystemPrompt as AcpSystemPrompt, SystemPromptMode as AcpSystemPromptMode,
};
use agent_client_protocol::{Agent, Client, ConnectTo, Error, Handled, Stdio};
use agent_client_protocol_http::AcpHttpServer;
use futures::stream::BoxStream;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::app::conversation;
use crate::app::session_config as session_controls;
use crate::app::session_config::{ControlReply, OptionsQuery, SessionControlError};
use crate::app::session_list::tab_pos_for_session;
use crate::app::{App, Message};
use crabot::config_options::ConfigOptionView;
use crabot::event::AgentEvent;
use crabot::lock;
use crabot::prompt::SystemPromptSpec;
use crabot::user::UserPrompt;

mod session_config;

// ── Bridge state (handler thread ↔ UI thread) ─────────────────────

/// Commands from the ACP server handlers to the UI thread.
enum AcpCommand {
    NewSession {
        cwd: PathBuf,
        system_prompt: Option<SystemPromptSpec>,
        config_options: Vec<(String, String)>,
        reply: ControlReply<NewSessionReply>,
    },
    Prompt {
        session_id: String,
        text: String,
        feed: mpsc::UnboundedSender<AcpEvent>,
    },
    Cancel {
        session_id: String,
    },
    SetConfigOption {
        session_id: String,
        config_id: String,
        value: String,
        reply: ControlReply<Vec<ConfigOptionView>>,
    },
    QueryOptions {
        session_id: Option<String>,
        cwd: PathBuf,
        reply: ControlReply<Vec<ConfigOptionView>>,
    },
}

/// Reply payload for `session/new`.
struct NewSessionReply {
    session_id: String,
    config_options: Vec<ConfigOptionView>,
}

/// Session ids created by this ACP connection; guards cross-connection access.
#[derive(Clone, Default)]
struct ConnectionSessions(Arc<Mutex<HashSet<String>>>);

impl ConnectionSessions {
    fn insert(&self, session_id: &str) {
        lock(&self.0).insert(session_id.to_string());
    }

    fn contains(&self, session_id: &str) -> bool {
        lock(&self.0).contains(session_id)
    }
}

/// Build the protocol's unknown-session error (`-32002` + `data.sessionId`).
fn session_not_found(session_id: &str) -> Error {
    agent_client_protocol::v1::schema::Error::session_not_found(session_id.to_string()).into()
}

impl From<SessionControlError> for Error {
    fn from(error: SessionControlError) -> Self {
        match error {
            SessionControlError::NotFound(id) => session_not_found(&id),
            SessionControlError::InvalidParams(message) => Error::invalid_params().data(message),
            SessionControlError::Internal(message) => Error::internal_error().data(message),
        }
    }
}

/// Events streamed from a session tab back to a waiting ACP prompt handler.
#[derive(Clone)]
pub(crate) enum AcpEvent {
    /// Assistant text chunk, tagged with its ACP message id.
    Text {
        chunk: String,
        message_id: MessageId,
    },
    /// Assistant reasoning chunk, tagged with its ACP message id.
    Thought {
        chunk: String,
        message_id: MessageId,
    },
    /// Abort the turn with a JSON-RPC error.
    Error(String),
    /// The session has no open tab (closed in the UI, or unknown).
    SessionNotFound,
    /// The turn ended; `cancelled` maps to `StopReason::Cancelled`.
    Done { cancelled: bool },
}

static COMMAND_QUEUE: LazyLock<Mutex<VecDeque<AcpCommand>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static COMMAND_PING: LazyLock<broadcast::Sender<()>> = LazyLock::new(|| broadcast::channel(16).0);
/// Feeds registered per session id.
static FEED_REGISTRY: LazyLock<Mutex<HashMap<String, Vec<mpsc::UnboundedSender<AcpEvent>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Latest server's serve task, awaited by the next `start` so a rapid off→on
/// toggle cannot bind while the old listener still holds the port.
static SERVE_HANDLE: LazyLock<Mutex<Option<JoinHandle<()>>>> = LazyLock::new(|| Mutex::new(None));
/// Sessions whose turn an ACP client asked to cancel.
static CANCELLED_SESSIONS: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));
/// Current assistant message id per session — all chunks between two message
/// boundaries share it, so the ACP client renders them as one message and
/// starts a new message when the id changes.
static MESSAGE_STATE: LazyLock<Mutex<HashMap<String, MessageId>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static NEXT_MESSAGE_ID: AtomicU64 = AtomicU64::new(1);

fn push_command(command: AcpCommand) {
    lock(&COMMAND_QUEUE).push_back(command);
    let _ = COMMAND_PING.send(());
}

/// Queue a command and await its UI-thread reply as a protocol result.
async fn send_request<T>(command: impl FnOnce(ControlReply<T>) -> AcpCommand) -> Result<T, Error> {
    let (reply, reply_rx) = oneshot::channel();
    push_command(command(reply));
    match reply_rx.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(Error::internal_error().data("crabot closed the request")),
    }
}

/// Stream yielding one tick on subscribe plus one tick per queued command, so
/// the UI thread drains commands promptly.
pub(crate) fn events() -> BoxStream<'static, ()> {
    crabot::broadcast_ticks(&COMMAND_PING)
}

// ── ACP agent connection ──────────────────────────────────────────

/// ACP capabilities: v1 with system prompts (append/override) and session options.
fn agent_capabilities() -> AgentCapabilities {
    AgentCapabilities::new().session_capabilities(
        SessionCapabilities::new()
            .options(SessionOptionsCapabilities::new())
            .system_prompt(
                SessionSystemPromptCapabilities::new().mode(
                    SessionSystemPromptModeCapabilities::new()
                        .override_(SessionSystemPromptOverrideCapabilities::new()),
                ),
            ),
    )
}

/// Parse client `systemPrompt`; reject unsupported modes, non-text blocks, and blank content.
fn parse_system_prompt(
    prompt: Option<AcpSystemPrompt>,
) -> Result<Option<SystemPromptSpec>, String> {
    let Some(prompt) = prompt else {
        return Ok(None);
    };
    let mode = match prompt.mode {
        AcpSystemPromptMode::Append => crabot::prompt::SystemPromptMode::Append,
        AcpSystemPromptMode::Override => crabot::prompt::SystemPromptMode::Override,
        other => return Err(format!("unsupported systemPrompt mode: {other:?}")),
    };
    let content = prompt
        .content
        .iter()
        .map(text_block)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "systemPrompt only supports text content blocks".to_string())?
        .join("\n");
    if content.trim().is_empty() {
        return Err("systemPrompt content must not be empty".into());
    }
    Ok(Some(SystemPromptSpec { mode, content }))
}

/// Text of a text content block; `None` for other block kinds.
fn text_block(block: &ContentBlock) -> Option<&str> {
    match block {
        ContentBlock::Text(text) => Some(text.text.as_str()),
        _ => None,
    }
}

/// Build a fresh agent connection for each ACP client connection.
fn build_agent_connection() -> impl ConnectTo<Client> {
    let sessions = ConnectionSessions::default();
    let sessions_new = sessions.clone();
    let sessions_prompt = sessions.clone();
    let sessions_cancel = sessions.clone();
    let sessions_config = sessions.clone();
    Agent
        .v1()
        .name("crabot")
        // initialize — advertise v1 with session system prompt and options support.
        .on_receive_request(
            async |_req: InitializeRequest, responder, _cx| {
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(agent_capabilities()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        // authenticate — no auth methods advertised; acknowledge any call.
        .on_receive_request(
            async |_req: AuthenticateRequest, responder, _cx| {
                responder.respond(AuthenticateResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/new — create a crabot session tab in the foreground.
        .on_receive_request(
            async move |req: NewSessionRequest, responder, _cx| {
                let system_prompt = match parse_system_prompt(req.system_prompt) {
                    Ok(system_prompt) => system_prompt,
                    Err(message) => {
                        return responder.respond_with_error(Error::invalid_params().data(message));
                    }
                };
                let config_options = match session_config::parse_initial(req.config_options) {
                    Ok(config_options) => config_options,
                    Err(message) => {
                        return responder.respond_with_error(Error::invalid_params().data(message));
                    }
                };
                match send_request(|reply| AcpCommand::NewSession {
                    cwd: req.cwd,
                    system_prompt,
                    config_options,
                    reply,
                })
                .await
                {
                    Ok(reply) => {
                        sessions_new.insert(&reply.session_id);
                        responder.respond(
                            NewSessionResponse::new(SessionId::new(reply.session_id))
                                .config_options(Some(session_config::to_protocol(
                                    reply.config_options,
                                ))),
                        )
                    }
                    Err(error) => responder.respond_with_error(error),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/prompt — runs for the whole turn, so it must not block the
        // dispatch loop (otherwise `session/cancel` could never be processed).
        // Hand off to a spawned task that streams chunks back as notifications
        // and answers once the turn ends.
        .on_receive_request(
            async move |req: PromptRequest, responder, cx| {
                let session_id = req.session_id.to_string();
                if !sessions_prompt.contains(&session_id) {
                    responder.respond_with_error(session_not_found(&session_id))?;
                    return Ok(Handled::Yes);
                }
                let text: String = req
                    .prompt
                    .iter()
                    .filter_map(text_block)
                    .collect::<Vec<_>>()
                    .join("\n");
                let (feed_tx, mut feed_rx) = mpsc::unbounded_channel();
                cx.spawn({
                    let cx = cx.clone();
                    async move {
                        push_command(AcpCommand::Prompt {
                            session_id: session_id.clone(),
                            text,
                            feed: feed_tx,
                        });
                        let mut stop_reason = StopReason::EndTurn;
                        while let Some(event) = feed_rx.recv().await {
                            let update = match event {
                                AcpEvent::Text { chunk, message_id } => {
                                    SessionUpdate::AgentMessageChunk(
                                        ContentChunk::new(chunk.into()).message_id(message_id),
                                    )
                                }
                                AcpEvent::Thought { chunk, message_id } => {
                                    SessionUpdate::AgentThoughtChunk(
                                        ContentChunk::new(chunk.into()).message_id(message_id),
                                    )
                                }
                                AcpEvent::Error(message) => {
                                    let _ = responder
                                        .respond_with_error(Error::internal_error().data(message));
                                    return Ok(());
                                }
                                AcpEvent::SessionNotFound => {
                                    let _ = responder
                                        .respond_with_error(session_not_found(&session_id));
                                    return Ok(());
                                }
                                AcpEvent::Done { cancelled } => {
                                    if cancelled {
                                        stop_reason = StopReason::Cancelled;
                                    }
                                    break;
                                }
                            };
                            if cx
                                .send_notification(SessionNotification::new(
                                    SessionId::new(session_id.clone()),
                                    update,
                                ))
                                .is_err()
                            {
                                // Client went away — cancel the turn so it
                                // doesn't keep burning tokens; the response is
                                // dropped with the connection.
                                push_command(AcpCommand::Cancel {
                                    session_id: session_id.clone(),
                                });
                                break;
                            }
                        }
                        let _ = responder.respond(PromptResponse::new(stop_reason));
                        Ok(())
                    }
                })?;
                Ok(Handled::Yes)
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/options — advertise the options a new or existing session has.
        .on_receive_request(
            async move |req: SessionOptionsRequest, responder, _cx| {
                let session_id = req.session_id.map(|id| id.to_string());
                match send_request(|reply| AcpCommand::QueryOptions {
                    session_id,
                    cwd: req.cwd,
                    reply,
                })
                .await
                {
                    Ok(views) => responder.respond(
                        SessionOptionsResponse::new()
                            .config_options(Some(session_config::to_protocol(views))),
                    ),
                    Err(error) => responder.respond_with_error(error),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/set_config_option — update model, thinking level, or work mode.
        .on_receive_request(
            async move |req: SetSessionConfigOptionRequest, responder, _cx| {
                let session_id = req.session_id.to_string();
                if !sessions_config.contains(&session_id) {
                    return responder.respond_with_error(session_not_found(&session_id));
                }
                let value = match session_config::parse_value(&req.value) {
                    Ok(value) => value,
                    Err(message) => {
                        return responder.respond_with_error(Error::invalid_params().data(message));
                    }
                };
                match send_request(|reply| AcpCommand::SetConfigOption {
                    session_id,
                    config_id: req.config_id.to_string(),
                    value,
                    reply,
                })
                .await
                {
                    Ok(views) => responder.respond(SetSessionConfigOptionResponse::new(
                        session_config::to_protocol(views),
                    )),
                    Err(error) => responder.respond_with_error(error),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/set_mode — no session modes; acknowledge as a no-op.
        .on_receive_request(
            async |_req: SetSessionModeRequest, responder, _cx| {
                responder.respond(SetSessionModeResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        // session/cancel — stop the tab's stream.
        .on_receive_notification(
            async move |notif: CancelNotification, _cx| {
                let session_id = notif.session_id.to_string();
                if sessions_cancel.contains(&session_id) {
                    push_command(AcpCommand::Cancel { session_id });
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
}

// ── Stdio transport (host-spawned mode) ──────────────────────────

/// True in host-spawned stdio mode (`crabot acp`).
fn stdio_mode() -> bool {
    std::env::args().skip(1).any(|arg| arg == "acp")
}

/// Start the ACP agent over stdin/stdout; cancelled on toggle-off or exit.
/// Commands flow through the same queue as the HTTP server.
pub(crate) fn start_stdio(app: &mut App) -> AppTask {
    let token = CancellationToken::new();
    app.acp.shutdown = Some(token.clone());
    if let Some(old) = app.acp.stdio_handle.take() {
        old.abort();
    }
    let handle = crate::app::task::tokio_handle();
    let join = handle.spawn(async move {
        tokio::select! {
            result = build_agent_connection().connect_to(Stdio::new()) => {
                if let Err(error) = result {
                    tracing::error!("acp stdio connection failed: {error}");
                }
            }
            _ = token.cancelled() => tracing::info!("acp stdio connection closed"),
        }
    });
    app.acp.stdio_handle = Some(join);
    AppTask::none()
}

// ── Server lifecycle ──────────────────────────────────────────────

/// Live ACP server state shown in the right pane.
#[derive(Debug, Default)]
pub(crate) struct AcpState {
    /// User toggle state (persisted in settings, except in stdio mode).
    pub(crate) enabled: bool,
    /// Host-spawned `crabot acp` mode: the transport is stdio, not HTTP.
    pub(crate) stdio: bool,
    /// Whether the HTTP listener is up.
    pub(crate) running: bool,
    /// Last bound address, e.g. `127.0.0.1:8787`.
    pub(crate) addr: String,
    /// Bind failure message, if the server could not start.
    pub(crate) error: Option<String>,
    /// Cancels the active transport (HTTP server or stdio connection);
    /// dropping the HTTP serve future releases the port promptly.
    shutdown: Option<CancellationToken>,
    stdio_handle: Option<JoinHandle<()>>,
    /// Bumped on every start/stop; stale bind results from superseded cycles
    /// carry an older generation and are ignored.
    generation: u64,
}

impl AcpState {
    pub(crate) fn new(enabled: bool) -> Self {
        // In stdio mode the host drives the connection: the toggle starts on.
        let stdio = stdio_mode();
        Self {
            enabled: enabled || stdio,
            stdio,
            ..Default::default()
        }
    }
}

/// Messages routed to the ACP bridge.
#[derive(Clone)]
pub(crate) enum AcpMessage {
    Toggle(bool),
    /// At least one command is waiting in the queue (subscription tick).
    CommandTick,
    /// Bind result of the HTTP server; `generation` identifies the start/stop
    /// cycle that produced it.
    ServerStarted(u64, Result<String, String>),
}

pub(crate) fn update(app: &mut App, event: AcpMessage) -> AppTask {
    match event {
        AcpMessage::Toggle(enabled) => toggle(app, enabled),
        AcpMessage::CommandTick => drain_commands(app),
        AcpMessage::ServerStarted(generation, result) => {
            // Ignore bind results from a superseded start/stop cycle (e.g.
            // toggled off while the bind was in flight).
            if generation != app.acp.generation {
                return AppTask::none();
            }
            match result {
                Ok(addr) => {
                    app.acp.addr = addr;
                    app.acp.running = true;
                }
                Err(error) => {
                    app.acp.error = Some(error);
                    app.acp.shutdown = None;
                }
            }
            AppTask::none()
        }
    }
}

pub(crate) fn toggle(app: &mut App, enabled: bool) -> AppTask {
    if app.acp.enabled == enabled {
        return AppTask::none();
    }
    app.acp.enabled = enabled;
    // stdio mode is host-driven: no HTTP listener, nothing persisted.
    if app.acp.stdio {
        return if enabled {
            start_stdio(app)
        } else {
            stop(app);
            AppTask::none()
        };
    }
    app.settings.acp_server_enabled = enabled;
    // Persisted on exit via `App::save_settings`.
    if enabled {
        start_http(app)
    } else {
        stop(app);
        AppTask::none()
    }
}

/// Bind the loopback-only ACP HTTP server in the background. The address is
/// reported through [`AcpMessage::ServerStarted`].
pub(crate) fn start_http(app: &mut App) -> AppTask {
    app.acp.running = false;
    app.acp.error = None;
    app.acp.generation += 1;
    let generation = app.acp.generation;
    let port = app.settings.acp_server_port.max(1);
    let shutdown = CancellationToken::new();
    app.acp.shutdown = Some(shutdown.clone());
    AppTask::perform(
        async move {
            // Await the previous server task so a rapid off→on toggle never
            // binds while the old listener still holds the port. `stop` drops
            // the serve future immediately, so this completes promptly.
            let previous = lock(&SERVE_HANDLE).take();
            if let Some(previous) = previous {
                let _ = tokio::time::timeout(Duration::from_secs(3), previous).await;
            }
            let listener = match TcpListener::bind(("127.0.0.1", port)).await {
                Ok(listener) => listener,
                Err(error) => return Err(format!("bind 127.0.0.1:{port}: {error}")),
            };
            let addr = listener
                .local_addr()
                .map(|addr| addr.to_string())
                .unwrap_or_else(|_| format!("127.0.0.1:{port}"));
            let router = AcpHttpServer::new(build_agent_connection).into_router();
            *lock(&SERVE_HANDLE) = Some(tokio::spawn(async move {
                let serve = axum::serve(listener, router).into_future();
                tokio::pin!(serve);
                tokio::select! {
                    result = &mut serve => {
                        if let Err(error) = result {
                            tracing::error!("acp http server error: {error}");
                        }
                    }
                    // Abrupt shutdown: dropping the serve future releases the
                    // listener without waiting for open SSE connections.
                    _ = shutdown.cancelled_owned() => {}
                }
            }));
            Ok(addr)
        },
        move |result| Message::Acp(AcpMessage::ServerStarted(generation, result)),
    )
}

/// Stop the active transport and release any prompt handlers still waiting
/// on feeds.
pub(crate) fn stop(app: &mut App) {
    if let Some(token) = app.acp.shutdown.take() {
        token.cancel();
    }
    if let Some(join) = app.acp.stdio_handle.take() {
        join.abort();
    }
    app.acp.running = false;
    app.acp.error = None;
    // Invalidate bind results still in flight from the stopped server.
    app.acp.generation += 1;
    let registry = std::mem::take(&mut *lock(&FEED_REGISTRY));
    lock(&MESSAGE_STATE).clear();
    resolve_feeds(
        registry.into_values().flatten(),
        &AcpEvent::Done { cancelled: true },
    );
}

// ── Command processing (UI thread) ────────────────────────────────

/// Pop and handle every queued command; batch any spawned tasks.
pub(crate) fn drain_commands(app: &mut App) -> AppTask {
    let mut tasks = Vec::new();
    while let Some(command) = lock(&COMMAND_QUEUE).pop_front() {
        if let Some(task) = handle_command(app, command) {
            tasks.push(task);
        }
    }
    AppTask::batch(tasks)
}

fn handle_command(app: &mut App, command: AcpCommand) -> Option<AppTask> {
    match command {
        AcpCommand::NewSession {
            cwd,
            system_prompt,
            config_options,
            reply,
        } => new_session(app, cwd, system_prompt, config_options, reply),
        AcpCommand::Prompt {
            session_id,
            text,
            feed,
        } => prompt(app, session_id, text, feed),
        AcpCommand::Cancel { session_id } => {
            if let Some(pos) = tab_pos_for_session(app, &session_id) {
                // Resolve waiting prompt feeds and flag the session so a
                // pending-prompt relaunch in the terminal-event race window
                // is suppressed.
                end_session(&session_id, true, None);
                mark_cancelled(&session_id);
                app.conversation.session_tabs[pos].session_state.stop();
            }
            None
        }
        AcpCommand::SetConfigOption {
            session_id,
            config_id,
            value,
            reply,
        } => {
            let result = match tab_pos_for_session(app, &session_id) {
                Some(pos) => session_controls::apply_config_value(app, pos, &config_id, &value),
                None => Err(SessionControlError::NotFound(session_id)),
            };
            let _ = reply.send(result);
            None
        }
        AcpCommand::QueryOptions {
            session_id,
            cwd,
            reply,
        } => {
            match session_controls::query_config_options(app, session_id.as_deref(), &cwd) {
                Ok(OptionsQuery::Ready(views)) => {
                    let _ = reply.send(Ok(views));
                }
                Ok(OptionsQuery::File(path)) => session_controls::spawn_saved_config_options(
                    path,
                    cwd,
                    app.models.clone(),
                    app.settings.language,
                    reply,
                ),
                Err(error) => {
                    let _ = reply.send(Err(error));
                }
            }
            None
        }
    }
}

/// Create a foreground session tab for the ACP client.
///
/// The client's `cwd` becomes the app workspace whenever it differs from the
/// current one (saving the outgoing workspace's AGENTS.md preference); a
/// non-directory `cwd` is rejected instead of breaking the workspace.
fn new_session(
    app: &mut App,
    cwd: PathBuf,
    system_prompt: Option<SystemPromptSpec>,
    config_options: Vec<(String, String)>,
    reply: ControlReply<NewSessionReply>,
) -> Option<AppTask> {
    let workspace = app.prompt.workspace.1.clone();
    let adopt_task =
        if cwd.as_os_str().is_empty() || session_controls::same_directory(&cwd, &workspace) {
            None
        } else if !cwd.is_dir() {
            let _ = reply.send(Err(SessionControlError::InvalidParams(format!(
                "cwd is not a directory: {}",
                cwd.display()
            ))));
            return None;
        } else {
            Some(crate::app::prompt::apply_workspace(app, cwd))
        };
    // Inherit the left-pane options after the workspace adoption above, so the
    // new tab starts in the client's cwd.
    let options = app.new_tab_options();
    let new_tab_task = conversation::new_session(app, options, String::new());
    // The client holds this id now — finalize it before the first prompt.
    let pos = app.conversation.viewing;
    let tab = &mut app.conversation.session_tabs[pos];
    tab.session.system_prompt = system_prompt;
    tab.session.finalize_identity();
    let config_options = session_controls::apply_initial_config_values(app, pos, &config_options);
    let session_id = app.conversation.session_tabs[pos].session.id.clone();
    tracing::info!(session_id, "acp: new session tab");
    let _ = reply.send(Ok(NewSessionReply {
        session_id,
        config_options,
    }));
    Some(match adopt_task {
        Some(adopt_task) => adopt_task.chain(new_tab_task),
        None => new_tab_task,
    })
}

/// Register the prompt's feed on its session tab and launch or inject the
/// prompt. Validation failures go back through the feed so the waiting
/// handler can respond with a JSON-RPC error.
fn prompt(
    app: &mut App,
    session_id: String,
    text: String,
    feed: mpsc::UnboundedSender<AcpEvent>,
) -> Option<AppTask> {
    let Some(pos) = tab_pos_for_session(app, &session_id) else {
        let _ = feed.send(AcpEvent::SessionNotFound);
        return None;
    };
    let model = match conversation::prompt_dispatch_guard(app, pos, false) {
        Ok(model) => model,
        Err(message) => {
            let _ = feed.send(AcpEvent::Error(message));
            return None;
        }
    };
    lock(&FEED_REGISTRY)
        .entry(session_id)
        .or_default()
        .push(feed);
    let options = app.tab_options(pos);
    let mode = options.workmode_enabled.then_some(options.workmode);
    Some(conversation::dispatch_prompt(
        app,
        pos,
        &model,
        UserPrompt::new(mode, text, None),
    ))
}

// ── Stream tap ────────────────────────────────────────────────────

/// Return the current assistant message id for `session_id`, allocating a
/// fresh one on first use. Every content/reasoning chunk between two message
/// boundaries shares this id.
fn current_message_id(session_id: &str) -> MessageId {
    let mut state = lock(&MESSAGE_STATE);
    if let Some(id) = state.get(session_id) {
        return id.clone();
    }
    let n = NEXT_MESSAGE_ID.fetch_add(1, Ordering::Relaxed);
    let id = MessageId::new(format!("{session_id}-{n}"));
    state.insert(session_id.to_string(), id.clone());
    id
}

/// End the current assistant message so the next content chunk starts a new
/// one. Called on message boundaries (a completed LLM message or a terminal
/// event).
fn end_message(session_id: &str) {
    lock(&MESSAGE_STATE).remove(session_id);
}

/// Forward a session stream event to every ACP feed registered for the
/// session. Called from the stream callback in `conversation::start_dialog`;
/// never blocks (feeds are unbounded channels).
pub(crate) fn forward_event(session_id: &str, event: &AgentEvent) {
    // Plain UI sessions have no registered feed — skip message-id bookkeeping.
    if !lock(&FEED_REGISTRY).contains_key(session_id) {
        return;
    }
    let event = match event {
        AgentEvent::Content(chunk) => AcpEvent::Text {
            chunk: chunk.clone(),
            message_id: current_message_id(session_id),
        },
        AgentEvent::Reasoning(chunk) => AcpEvent::Thought {
            chunk: chunk.clone(),
            message_id: current_message_id(session_id),
        },
        AgentEvent::Done => {
            end_message(session_id);
            AcpEvent::Done { cancelled: false }
        }
        AgentEvent::Cancelled => {
            end_message(session_id);
            AcpEvent::Done { cancelled: true }
        }
        AgentEvent::Error { message, .. } => {
            end_message(session_id);
            AcpEvent::Error(message.clone())
        }
        // Warnings (e.g. a truncated reply) are shown as their own message
        // before the turn ends.
        AgentEvent::Notice(text) => {
            end_message(session_id);
            AcpEvent::Text {
                chunk: text.clone(),
                message_id: current_message_id(session_id),
            }
        }
        // `MessageReady` marks a recorded message boundary (system, user,
        // tool, or assistant); the next content chunk starts a new ACP message.
        AgentEvent::MessageReady(_) => {
            end_message(session_id);
            return;
        }
        _ => return,
    };
    let mut registry = lock(&FEED_REGISTRY);
    let Some(list) = registry.get_mut(session_id) else {
        return;
    };
    list.retain(|feed| feed.send(event.clone()).is_ok());
    // Terminal events end every prompt waiting on this session.
    if matches!(event, AcpEvent::Done { .. } | AcpEvent::Error(_)) {
        registry.remove(session_id);
    }
}

/// Resolve ACP feeds orphaned by the terminal-event race: the stream task
/// forwards terminal events and removes the registry entry *before* the UI
/// thread processes them, so a `session/prompt` drained in that window
/// registers a feed into a turn that will never run again. Called when a turn
/// ends cancelled/errored, when a relaunch is suppressed, on tab close, and on
/// `session/cancel`. `Done` turns are excluded because the pending-prompt path
/// relaunches the stream and adopts the feed.
pub(crate) fn end_session(session_id: &str, cancelled: bool, error: Option<String>) {
    let event = match error {
        Some(message) => AcpEvent::Error(message),
        None => AcpEvent::Done { cancelled },
    };
    let feeds = lock(&FEED_REGISTRY).remove(session_id);
    end_message(session_id);
    if let Some(feeds) = feeds {
        resolve_feeds(feeds, &event);
    }
}

/// Send a terminal event to every feed, best-effort.
fn resolve_feeds(
    feeds: impl IntoIterator<Item = mpsc::UnboundedSender<AcpEvent>>,
    event: &AcpEvent,
) {
    for feed in feeds {
        let _ = feed.send(event.clone());
    }
}

/// Flag a session whose turn an ACP client cancelled. [`take_cancelled`] is
/// consumed by `dispatch_pending` to suppress a late pending-prompt relaunch.
pub(crate) fn mark_cancelled(session_id: &str) {
    lock(&CANCELLED_SESSIONS).insert(session_id.to_string());
}

/// Remove and return the session's ACP cancel flag.
pub(crate) fn take_cancelled(session_id: &str) -> bool {
    lock(&CANCELLED_SESSIONS).remove(session_id)
}
