//! LLM stream lifecycle: acquisition, event forwarding, the stall watchdog,
//! and transient-failure retry classification.

use futures::StreamExt;
use std::borrow::Cow;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use genai::Client;
use genai::chat::{
    CacheControl, ChatMessage, ChatOptions, ChatRequest, ChatStream, ChatStreamEvent,
    MessageContent, StopReason, StreamEnd,
};
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::chat::assistant_msg_is_empty;
use crate::event::{AgentEvent, EventCallback, RetryInfo, RetrySignal};
use crate::model::ModelInfo;

/// Cooldown for rate limits and 5xx errors when the provider gives no `Retry-After`.
const PROVIDER_RETRY_DELAY: Duration = Duration::from_secs(60);
/// First wait after a transport failure / interrupted stream; doubles per attempt.
const TRANSPORT_RETRY_BASE: Duration = Duration::from_secs(2);
/// Stalled and empty responses already proved unproductive; retry promptly.
const NO_DATA_RETRY_DELAY: Duration = Duration::from_secs(2);
/// Longest provider-requested delay we wait automatically.
const MAX_RETRY_DELAY: Duration = Duration::from_secs(300);
/// Milliseconds variant of `Retry-After`, supported by OpenAI-style providers.
const RETRY_AFTER_MS: &str = "retry-after-ms";
/// Provider hint that overrides the status-code retry heuristic.
const X_SHOULD_RETRY: &str = "x-should-retry";
/// Max request attempts per turn (initial request + retries).
pub(super) const MAX_ATTEMPTS: u32 = 5;

// ── DialogPhase: tracks the current phase of an LLM interaction ────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogPhase {
    Idle,
    /// Establishing connection / sending request to the LLM server.
    LlmLoading,
    /// LLM is actively thinking / generating the response.
    LlmThinking,
    /// Locally executing a tool call.
    ToolExecuting,
    /// Waiting out the auto-retry countdown before the next attempt.
    Retrying,
}

// ── Cache management ───────────────────────────────────────────────

/// Move the rolling ephemeral cache breakpoint to the tail message.
/// Only touches `CacheControl::Ephemeral`; leaves other TTLs (e.g. `Ephemeral1h`) intact.
pub(super) fn mark_cache_tail(messages: &mut [ChatMessage]) {
    // Find and remove the most recent rolling ephemeral breakpoint (if any).
    if let Some(msg) = messages.iter_mut().rev().find(|msg| {
        msg.options.as_ref().and_then(|o| o.cache_control.as_ref())
            == Some(&CacheControl::Ephemeral)
    }) {
        msg.options.as_mut().unwrap().cache_control = None;
    }
    // Set the rolling breakpoint on the tail message.
    if let Some(last) = messages.last_mut() {
        last.options.get_or_insert_default().cache_control = Some(CacheControl::Ephemeral);
    }
}

// ── Retry classification ───────────────────────────────────────────

/// Whether an error code warrants an auto-retry (429 rate limit / 5xx server error).
fn is_retryable_code(code: u64) -> bool {
    code == 429 || (500..600).contains(&code)
}

/// Whether a transport failure is worth retrying.
fn is_retryable_reqwest(e: &reqwest::Error) -> bool {
    e.is_connect() || e.is_timeout() || e.is_request() || e.is_body() || e.is_decode()
}

/// Provider error type for an exhausted quota that retrying cannot fix.
const EXCEEDED_QUOTA_TYPE: &str = "exceeded_current_quota_error";

/// Whether the body names an exhausted quota (`error.type`, else top-level `type`).
fn is_exceeded_quota_body(body: &serde_json::Value) -> bool {
    body.pointer("/error/type")
        .and_then(serde_json::Value::as_str)
        .or_else(|| body.get("type").and_then(serde_json::Value::as_str))
        == Some(EXCEEDED_QUOTA_TYPE)
}

/// Raw text body carried by a failed provider response, when genai kept one.
fn response_body(e: &genai::Error) -> Option<&str> {
    match e {
        genai::Error::HttpError { body, .. } => Some(body),
        genai::Error::WebModelCall { webc_error, .. }
        | genai::Error::WebAdapterCall { webc_error, .. } => match webc_error {
            genai::webc::Error::ResponseFailedStatus { body, .. } => Some(body),
            _ => None,
        },
        _ => None,
    }
}

/// Whether a 429 says the quota is exhausted, so retrying cannot help.
fn is_exceeded_quota(e: &genai::Error) -> bool {
    e.status()
        .is_some_and(|status| status == reqwest::StatusCode::TOO_MANY_REQUESTS)
        && response_body(e)
            .and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok())
            .is_some_and(|body| is_exceeded_quota_body(&body))
}

/// Retry class for an SSE `error` payload, when its code is retryable.
/// The code may sit at the top level or under `error`, as a number or a string.
/// An exhausted-quota type is never retryable.
fn body_retry_class(body: &serde_json::Value) -> Option<RetryClass> {
    if is_exceeded_quota_body(body) {
        return None;
    }
    let code = body_error_code(body)?.trim().parse::<u64>().ok()?;
    is_retryable_code(code).then_some(RetryClass::ProviderBusy)
}

/// Why a failed request is worth another attempt; picks the backoff schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryClass {
    /// Transport failure or interrupted stream (no HTTP status).
    Transport,
    /// Provider rate limit, 5xx, or explicit retry request.
    ProviderBusy,
    /// Stream stalled or finished without content.
    NoData,
}

/// What the retry layer should do after a failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryDecision {
    Retry {
        class: RetryClass,
        delay: Duration,
    },
    /// The provider asked for a wait longer than we allow.
    TooLong {
        delay: Duration,
    },
    /// Fatal failure or attempts exhausted.
    GiveUp,
}

/// Decide whether to retry an attempt; `None` error means an empty/stalled stream.
pub(super) fn retry_decision(error: Option<&genai::Error>, attempt: u32) -> RetryDecision {
    if attempt >= MAX_ATTEMPTS {
        return RetryDecision::GiveUp;
    }
    let Some(error) = error else {
        return RetryDecision::Retry {
            class: RetryClass::NoData,
            delay: NO_DATA_RETRY_DELAY,
        };
    };
    // Stream errors may wrap the real HTTP failure; keep its headers and delay.
    if let genai::Error::WebStream { error: inner, .. } = error
        && let Some(nested) = inner.downcast_ref::<genai::Error>()
    {
        return retry_decision(Some(nested), attempt);
    }
    let headers = error.headers();
    // A 429 quota exhaustion never recovers by waiting, whatever the headers say.
    if is_exceeded_quota(error) {
        return RetryDecision::GiveUp;
    }
    // `x-should-retry` overrides the status heuristic in both directions.
    let class = match headers.and_then(should_retry_header) {
        Some(false) => return RetryDecision::GiveUp,
        Some(true) => RetryClass::ProviderBusy,
        None => match error.status() {
            Some(status) => {
                if !is_retryable_code(u64::from(status.as_u16())) {
                    return RetryDecision::GiveUp;
                }
                RetryClass::ProviderBusy
            }
            None => match transient_class(error) {
                Some(class) => class,
                None => return RetryDecision::GiveUp,
            },
        },
    };
    // A `Retry-After` header only picks the wait; it never makes a failure retryable.
    match headers.and_then(retry_after) {
        Some(delay) if delay > MAX_RETRY_DELAY => RetryDecision::TooLong { delay },
        Some(delay) => RetryDecision::Retry { class, delay },
        None => RetryDecision::Retry {
            class,
            delay: retry_delay(class, attempt),
        },
    }
}

/// Backoff used when the provider gives no `Retry-After`.
fn retry_delay(class: RetryClass, attempt: u32) -> Duration {
    match class {
        RetryClass::Transport => {
            TRANSPORT_RETRY_BASE.saturating_mul(1u32 << attempt.saturating_sub(1).min(16))
        }
        RetryClass::ProviderBusy => PROVIDER_RETRY_DELAY,
        RetryClass::NoData => NO_DATA_RETRY_DELAY,
    }
}

/// `Retry-After` in milliseconds, then seconds, then HTTP-date.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    if let Some(ms) = header_value(headers, RETRY_AFTER_MS).and_then(|v| v.parse::<u64>().ok()) {
        return Some(Duration::from_millis(ms));
    }
    let value = header_value(headers, RETRY_AFTER.as_str())?;
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let when = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let secs = (when.timestamp() - chrono::Utc::now().timestamp()).max(0) as u64;
    Some(Duration::from_secs(secs))
}

/// Read a header value as trimmed UTF-8 text.
fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

/// Parse `x-should-retry`; unknown values fall back to the status heuristic.
fn should_retry_header(headers: &HeaderMap) -> Option<bool> {
    match header_value(headers, X_SHOULD_RETRY)?
        .to_ascii_lowercase()
        .as_str()
    {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// Retry class for transport-level and SSE-body failures with no HTTP status to inspect.
fn transient_class(e: &genai::Error) -> Option<RetryClass> {
    let reqwest = match e {
        genai::Error::ChatResponse { body, .. } => return body_retry_class(body),
        genai::Error::WebAdapterCall { webc_error, .. }
        | genai::Error::WebModelCall { webc_error, .. } => match webc_error {
            genai::webc::Error::Reqwest(e) => e,
            _ => return None,
        },
        genai::Error::WebStream { error, .. } => match error.downcast_ref::<reqwest::Error>() {
            Some(e) => e,
            // Nested genai errors are unwrapped by `retry_decision`.
            None => {
                return error
                    .downcast_ref::<genai::webc::StreamTimeout>()
                    .is_some()
                    .then_some(RetryClass::Transport);
            }
        },
        _ => return None,
    };
    is_retryable_reqwest(reqwest).then_some(RetryClass::Transport)
}

// ── Failure status ─────────────────────────────────────────────────

/// Longest provider reason kept in a status label, in characters.
const MAX_REASON_CHARS: usize = 60;

/// Transport cause chain, outermost first, for failure logs.
pub(super) fn error_source_chain(error: &genai::Error) -> Option<String> {
    let error: &(dyn std::error::Error + 'static) = match error {
        genai::Error::WebStream { error, .. } => {
            if let Some(nested) = error.downcast_ref::<genai::Error>() {
                return error_source_chain(nested);
            }
            error.as_ref()
        }
        genai::Error::WebModelCall { webc_error, .. }
        | genai::Error::WebAdapterCall { webc_error, .. } => match webc_error {
            genai::webc::Error::Reqwest(error) => error,
            _ => return None,
        },
        _ => return None,
    };
    let mut chain = Vec::new();
    push_error_chain(error, &mut chain);
    Some(chain.join(" <- "))
}

/// Append an error and each `source()` until the root cause.
fn push_error_chain(mut error: &(dyn std::error::Error + 'static), chain: &mut Vec<String>) {
    loop {
        let text = error.to_string();
        if chain.last() != Some(&text) {
            chain.push(text);
        }
        match error.source() {
            Some(source) => error = source,
            None => break,
        }
    }
}

/// Status-bar label: HTTP status, transport failure, provider reason, or the error itself.
pub(super) fn failure_status(stage: FailureStage, error: &genai::Error) -> Cow<'static, str> {
    // Stream errors may wrap the real failure; label the inner error.
    if let genai::Error::WebStream { error: inner, .. } = error
        && let Some(nested) = inner.downcast_ref::<genai::Error>()
    {
        return failure_status(stage, nested);
    }
    if let Some(status) = error.status() {
        let code = match status.canonical_reason() {
            Some(reason) => format!("{} {reason}", status.as_u16()),
            None => format!("HTTP {}", status.as_u16()),
        };
        let reasoned = provider_reason(error).map(|reason| format!("{code}: {reason}"));
        return Cow::Owned(reasoned.unwrap_or(code));
    }
    if let Some(label) = static_label(stage, error) {
        return Cow::Borrowed(label);
    }
    if let Some(reason) = provider_reason(error) {
        return Cow::Owned(reason);
    }
    last_line(&error.to_string()).map_or(Cow::Borrowed("request failed"), Cow::Owned)
}

/// Provider-supplied explanation, when the failure carries one.
fn provider_reason(error: &genai::Error) -> Option<String> {
    match error {
        // The code only prefixes a reason that says something else.
        genai::Error::ChatResponse { body, .. } => {
            match (reason_from_body(body), body_error_code(body)) {
                (Some(reason), Some(code)) if !reason.eq_ignore_ascii_case(&code) => {
                    Some(format!("{code}: {reason}"))
                }
                (reason, code) => reason.or(code),
            }
        }
        genai::Error::HttpError { .. }
        | genai::Error::WebModelCall { .. }
        | genai::Error::WebAdapterCall { .. } => response_body(error).and_then(reason_from_text),
        genai::Error::ChatResponseGeneration { cause, .. }
        | genai::Error::WebStream { cause, .. } => last_line(cause),
        _ => None,
    }
}

/// Fixed label for transport failures and shapes that explain themselves.
fn static_label(stage: FailureStage, error: &genai::Error) -> Option<&'static str> {
    match error {
        genai::Error::NoChatResponse { .. } => Some("empty response"),
        genai::Error::StreamParse { .. } => Some("invalid stream data"),
        genai::Error::InvalidJsonResponseElement { .. } => Some("invalid response"),
        genai::Error::RequiresApiKey { .. }
        | genai::Error::NoAuthData { .. }
        | genai::Error::NoAuthResolver { .. } => Some("missing API key"),
        genai::Error::ClientBuildFail { .. } => Some("client setup failed"),
        genai::Error::WebModelCall { webc_error, .. }
        | genai::Error::WebAdapterCall { webc_error, .. } => match webc_error {
            genai::webc::Error::Reqwest(e) => reqwest_label(e, stage),
            genai::webc::Error::ResponseFailedNotJson { .. }
            | genai::webc::Error::ResponseFailedInvalidJson { .. } => Some("invalid response"),
            _ => None,
        },
        // A stalled or dropped stream wraps the transport error.
        genai::Error::WebStream { error: inner, .. } => {
            if inner.downcast_ref::<genai::webc::StreamTimeout>().is_some() {
                Some("response timeout")
            } else {
                inner
                    .downcast_ref::<reqwest::Error>()
                    .and_then(|e| reqwest_label(e, stage))
            }
        }
        _ => None,
    }
}

/// Transport label; a mid-stream drop surfaces as a body or decode error.
fn reqwest_label(e: &reqwest::Error, stage: FailureStage) -> Option<&'static str> {
    if e.is_timeout() {
        Some("response timeout")
    } else if e.is_decode() || e.is_body() {
        match stage {
            FailureStage::MidStream => Some("stream interrupted"),
            FailureStage::Setup | FailureStage::FirstPoll => Some("connection error"),
        }
    } else if e.is_connect() || e.is_request() {
        Some("connection error")
    } else {
        None
    }
}

/// Reason inside a provider error body — under `error` (Anthropic) or at the
/// top level (OpenAI): a message-like field, a code, or a bare string.
fn reason_from_body(body: &serde_json::Value) -> Option<String> {
    const FIELDS: [&str; 9] = [
        "/error/message",
        "/message",
        "/error/detail",
        "/error/msg",
        "/error/type",
        "/type",
        "/error",
        "/error/code",
        "/code",
    ];
    FIELDS
        .iter()
        .find_map(|pointer| body.pointer(pointer).and_then(serde_json::Value::as_str))
        .or_else(|| body.as_str())
        .and_then(first_line)
}

/// Reason from a raw response body: JSON when it parses, else its first line.
fn reason_from_text(text: &str) -> Option<String> {
    let text = text.trim();
    // An HTML page says less than the HTTP status it arrived with.
    if text.starts_with('<') {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(body) => reason_from_body(&body),
        Err(_) => first_line(text),
    }
}

/// First non-empty line of `text` — a summary precedes the details.
fn first_line(text: &str) -> Option<String> {
    text.lines().map(short).find(|line| !line.is_empty())
}

/// Last non-empty line of `text` — genai puts the cause after the context.
fn last_line(text: &str) -> Option<String> {
    text.lines().rev().map(short).find(|line| !line.is_empty())
}

/// Collapse whitespace and truncate to the status-bar budget.
fn short(text: &str) -> String {
    let mut compact = String::with_capacity(text.len().min(MAX_REASON_CHARS * 4));
    for word in text.split_whitespace() {
        if !compact.is_empty() {
            compact.push(' ');
        }
        compact.push_str(word);
    }
    if let Some((cut, _)) = compact.char_indices().nth(MAX_REASON_CHARS) {
        compact.truncate(cut);
        compact.push('…');
    }
    compact
}

/// Provider error code carried at the top level or under `error`.
fn body_error_code(body: &serde_json::Value) -> Option<String> {
    match body.get("code").or_else(|| body.pointer("/error/code"))? {
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

// ── Streaming attempt ──────────────────────────────────────────────

/// Loop-invariant inputs shared by every streaming attempt.
pub(super) struct StreamCtx<'a> {
    pub(super) client: &'a Client,
    pub(super) model: &'a ModelInfo,
    pub(super) session_id: &'a str,
    pub(super) chat_options: &'a ChatOptions,
    pub(super) cancel_token: &'a CancellationToken,
    /// Stream generation id stamped on retry ticks to drop stale ones.
    pub(super) stream_gen: u64,
    /// UI trigger that skips the auto-retry countdown.
    pub(super) retry_signal: &'a RetrySignal,
}

/// A successfully established LLM stream plus its first event (if any).
struct AcquiredStream {
    stream: ChatStream,
    /// First event already pulled from the stream, if any.
    first: Option<ChatStreamEvent>,
}

/// Where a failed attempt surfaced — used to label the error and pick retry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureStage {
    /// `exec_chat_stream` failed while setting up the request.
    Setup,
    /// The first stream poll failed (HTTP status / connection error).
    FirstPoll,
    /// The stream had started and failed while forwarding events.
    MidStream,
}

/// Establish the stream, racing the request and first poll against cancellation.
/// Returns `Ok(None)` if cancelled, `Err((stage, e))` on failure.
async fn try_acquire_stream(
    ctx: &StreamCtx<'_>,
    chat_req: &ChatRequest,
) -> Result<Option<AcquiredStream>, (FailureStage, genai::Error)> {
    let stream_result = tokio::select! {
        biased;
        _ = ctx.cancel_token.cancelled() => return Ok(None),
        res = ctx.client.exec_chat_stream(&ctx.model.model_id, chat_req.clone(), Some(ctx.chat_options)) => res,
    };
    let mut stream = match stream_result {
        Ok(chat_res) => chat_res.stream,
        Err(e) => return Err((FailureStage::Setup, e)),
    };

    // SSE adapters emit a synthetic Start before the request is sent; HTTP
    // errors (429/5xx/connect) surface on the poll after it. Pull past Start
    // so the first real event (or error) decides acquisition success.
    let first = loop {
        let ev = tokio::select! {
            biased;
            _ = ctx.cancel_token.cancelled() => return Ok(None),
            ev = stream.next() => ev,
        };
        match ev {
            Some(Ok(ChatStreamEvent::Start)) => continue,
            other => break other,
        }
    };
    Ok(Some(AcquiredStream {
        stream,
        first: first
            .transpose()
            .map_err(|e| (FailureStage::FirstPoll, e))?,
    }))
}

/// Outcome of one streaming attempt.
pub(super) enum AttemptOutcome {
    /// Stream finished; the captured assistant message (text, tool calls, reasoning).
    Finished { msg: ChatMessage, truncated: bool },
    /// Stream finished but captured nothing (no text, reasoning, or tool calls);
    /// retried by the caller like a transient failure.
    Empty,
    /// Cancelled by the user or the UI channel closing.
    Cancelled,
    /// Failure; `stage` records where it surfaced.
    Failed {
        stage: FailureStage,
        error: genai::Error,
    },
    /// Stall watchdog fired; retried by the caller like a transient failure.
    Stalled,
}

/// Rebuild the assistant message from a completed stream without duplicating
/// provider continuation metadata.
fn finished_message(end: StreamEnd) -> ChatMessage {
    let has_tool_calls = end
        .captured_content
        .as_ref()
        .is_some_and(|content| !content.tool_calls().is_empty());
    if has_tool_calls {
        // Provider handoff helper: keeps thought signatures and paired reasoning
        // blocks in content, and never appends the reasoning a second time.
        return end
            .into_assistant_message_for_tool_use()
            .expect("tool calls imply captured content");
    }

    let StreamEnd {
        captured_content,
        captured_reasoning_content,
        ..
    } = end;
    let mut msg = ChatMessage::assistant(
        captured_content.unwrap_or_else(|| MessageContent::from_text(String::new())),
    );
    // Duplicating paired reasoning breaks Anthropic's signature pairing.
    if !msg.content.contains_reasoning_content() {
        msg = msg.with_reasoning_content(captured_reasoning_content.filter(|r| !r.is_empty()));
    }
    msg
}

/// Wrap a completed stream's capture into an assistant message; an empty
/// response becomes a retryable `Empty` outcome instead of a finished turn.
fn attempt_finished(ctx: &StreamCtx<'_>, end: StreamEnd) -> AttemptOutcome {
    let truncated = end
        .captured_stop_reason
        .as_ref()
        .is_some_and(|reason| matches!(reason, StopReason::MaxTokens(_)));
    let msg = finished_message(end);
    if assistant_msg_is_empty(&msg) {
        tracing::info!(
            model = %ctx.model.model_id,
            session = %ctx.session_id,
            "received empty assistant message"
        );
        AttemptOutcome::Empty
    } else {
        AttemptOutcome::Finished { msg, truncated }
    }
}

/// Terminal error message for a failed attempt, labeled by where it surfaced.
pub(super) fn failure_message(stage: FailureStage, error: &genai::Error, attempt: u32) -> String {
    let attempts = format!("{attempt} attempt{}", if attempt == 1 { "" } else { "s" });
    match stage {
        FailureStage::Setup => {
            format!("Failed to start the LLM request after {attempts}: {error}")
        }
        FailureStage::FirstPoll => {
            format!("The LLM request failed after {attempts}: {error}")
        }
        // Mid-stream failures keep the bare format.
        FailureStage::MidStream => format!("stream error: {error}"),
    }
}

/// Emit the thinking phase once, then `event`; false = cancelled.
async fn emit_chunk(
    on_event: &mut EventCallback<'_>,
    thinking_signaled: &mut bool,
    event: AgentEvent,
) -> bool {
    if !*thinking_signaled {
        *thinking_signaled = true;
        if !on_event(AgentEvent::PhaseChange(DialogPhase::LlmThinking)).await {
            return false;
        }
    }
    on_event(event).await
}

/// Sleep until `deadline`, or wait forever when the stall watchdog is off.
async fn stall_sleep(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
        None => std::future::pending::<()>().await,
    }
}

/// Run one streaming attempt: acquire, then forward events until End, failure,
/// or cancellation. The caller owns the session history and terminal events.
pub(super) async fn stream_attempt(
    ctx: &StreamCtx<'_>,
    chat_req: &ChatRequest,
    stall_timeout_secs: u64,
    on_event: &mut EventCallback<'_>,
) -> AttemptOutcome {
    let (mut stream, mut pending_event) = match try_acquire_stream(ctx, chat_req).await {
        Ok(Some(acquired)) => (acquired.stream, acquired.first),
        Ok(None) => return AttemptOutcome::Cancelled,
        Err((stage, error)) => return AttemptOutcome::Failed { stage, error },
    };

    // Stall watchdog: Anthropic heartbeats every ~15-30s, so silence past
    // the window means the stream died. Any event resets the deadline.
    let stall_timeout = Duration::from_secs(stall_timeout_secs);
    let mut stall_deadline =
        (stall_timeout > Duration::ZERO).then(|| Instant::now() + stall_timeout);
    let mut thinking_signaled = false;

    // First event was already pulled; race the rest against cancellation
    // and the stall watchdog.
    loop {
        let event = match pending_event.take() {
            Some(event) => Some(Ok(event)),
            None => tokio::select! {
                // Biased so ties resolve deterministically: cancel > stream data > stall timeout.
                biased;
                _ = ctx.cancel_token.cancelled() => return AttemptOutcome::Cancelled,
                ev = stream.next() => ev,
                _ = stall_sleep(stall_deadline) => return AttemptOutcome::Stalled,
            },
        };
        let Some(event) = event else { break };
        // Any event is proof of life — reset the stall deadline.
        stall_deadline = stall_deadline.map(|_| Instant::now() + stall_timeout);

        // Forward content/reasoning chunks; End returns the captured content.
        let session_event = match event {
            // Skip empty chunks, so a UI placeholder isn't created for them.
            Ok(ChatStreamEvent::Chunk(chunk)) if !chunk.content.is_empty() => {
                Some(AgentEvent::Content(chunk.content))
            }
            Ok(ChatStreamEvent::ReasoningChunk(chunk)) if !chunk.content.is_empty() => {
                Some(AgentEvent::Reasoning(chunk.content))
            }
            Ok(ChatStreamEvent::End(end)) => {
                tracing::debug!(
                    model = %ctx.model.model_id,
                    "LLM stream ended, usage: {:?}",
                    end.captured_usage
                );
                let usage = end.captured_usage.clone();
                if !on_event(AgentEvent::TokenUsage(usage)).await {
                    return AttemptOutcome::Cancelled;
                }
                return attempt_finished(ctx, end);
            }
            // Ignore Start, Heartbeat, ThoughtSignature, ToolCallChunk, empty chunks.
            Ok(_) => None,
            Err(error) => {
                return AttemptOutcome::Failed {
                    stage: FailureStage::MidStream,
                    error,
                };
            }
        };
        let Some(session_event) = session_event else {
            continue;
        };
        if !emit_chunk(on_event, &mut thinking_signaled, session_event).await {
            return AttemptOutcome::Cancelled;
        }
    }
    // Stream closed without an End event — nothing was captured.
    AttemptOutcome::Empty
}

// ── Retry pause ────────────────────────────────────────────────────

/// Details of one retry wait: failure label, retry class, and delay.
pub(super) struct RetryWait {
    pub(super) attempt: u32,
    pub(super) class: RetryClass,
    pub(super) delay: Duration,
    pub(super) reason: String,
    pub(super) status: Cow<'static, str>,
    /// Transport error cause chain, when the failure carried one.
    pub(super) source_chain: Option<String>,
}

/// Count down `delay` in 1s ticks so Stop and Retry stay responsive.
/// Ticks enter `Retrying`; `PhaseChange(LlmLoading)` and terminal events exit it.
pub(super) async fn pause_before_retry(
    wait: RetryWait,
    on_event: &mut EventCallback<'_>,
    ctx: &StreamCtx<'_>,
) -> bool {
    let RetryWait {
        attempt,
        class,
        delay,
        reason,
        status,
        source_chain,
    } = wait;
    // Drop a click that landed after an earlier countdown had already ended.
    ctx.retry_signal.take();
    // The countdown UI works in whole seconds.
    let delay_secs = delay.as_millis().div_ceil(1000).clamp(1, u32::MAX as u128) as u32;
    tracing::warn!(
        attempt,
        model = %ctx.model.model_id,
        class = ?class,
        error = %reason,
        source_chain = ?source_chain,
        "transient LLM failure, retrying in {delay_secs}s"
    );
    for seconds_left in (1..=delay_secs).rev() {
        if !on_event(AgentEvent::RetryCountdown {
            stream_gen: ctx.stream_gen,
            info: RetryInfo {
                attempt: attempt + 1,
                max_attempts: MAX_ATTEMPTS,
                seconds_left,
                status: status.clone(),
            },
        })
        .await
        {
            return false;
        }
        tokio::select! {
            biased;
            _ = ctx.cancel_token.cancelled() => return false,
            _ = ctx.retry_signal.wait() => {
                tracing::info!(attempt, seconds_left, "retry countdown skipped by user");
                break;
            }
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
    // Countdown finished — clear the stale countdown status before the next attempt.
    on_event(AgentEvent::PhaseChange(DialogPhase::LlmLoading)).await
}
