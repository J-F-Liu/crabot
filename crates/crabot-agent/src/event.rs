//! Engine-facing events and control handles shared between the agent loop and
//! its driver (GUI app or any other frontend).

use std::borrow::Cow;

use futures::future::BoxFuture;
use std::sync::atomic::{AtomicBool, Ordering};

use genai::chat::{ChatMessage, Tool as GenaiTool, Usage};

use crate::chat::{ToolCall, ToolResult};
use crate::i18n::Lang;
use crate::llm::DialogPhase;
use crate::tools::TaskRequest;

/// Seconds the builtin ask tool waits for user input before timing out.
pub const ASK_TIMEOUT_SECS: u64 = 180;

/// Auto-retry countdown shown in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryInfo {
    /// Attempt that runs after the countdown.
    pub attempt: u32,
    /// Total attempts (initial request + retries).
    pub max_attempts: u32,
    /// Seconds remaining until the next attempt.
    pub seconds_left: u32,
    /// Short label for the failure that triggered this retry, e.g. `response timeout`.
    pub status: Cow<'static, str>,
}

impl RetryInfo {
    /// Localized failure summary with remaining countdown.
    pub fn label(&self, lang: Lang) -> String {
        let countdown = lang
            .tr("Retry in {seconds} second{s} ({attempt}/{max})")
            .replace("{seconds}", &self.seconds_left.to_string())
            .replace("{s}", if self.seconds_left == 1 { "" } else { "s" })
            .replace("{attempt}", &self.attempt.to_string())
            .replace("{max}", &self.max_attempts.to_string());
        format!("❌ {} · {countdown}", lang.tr(&self.status))
    }
}

/// Driver → stream trigger that skips the auto-retry countdown.
#[derive(Debug, Default)]
pub struct RetrySignal {
    triggered: AtomicBool,
    notify: tokio::sync::Notify,
}

impl RetrySignal {
    /// Skip the remaining countdown and retry immediately.
    pub fn trigger(&self) {
        self.triggered.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    /// Consume a pending trigger.
    pub fn take(&self) -> bool {
        self.triggered.swap(false, Ordering::AcqRel)
    }

    /// Wait until a trigger is pending.
    pub async fn wait(&self) {
        while !self.take() {
            self.notify.notified().await;
        }
    }
}

/// Request displayed by the builtin ask tool.
#[derive(Debug, Clone)]
pub struct AskRequest {
    pub question: String,
    pub options: Vec<String>,
}

/// Events emitted from the streaming runtime channel.
#[derive(Debug, Clone)]
pub enum AgentEvent {
    ToolCalls(Vec<ToolCall>),
    /// Paths snapshotted before tool execution — populate the Revert list.
    SnapshotsCaptured(Vec<String>),
    AskRequest(AskRequest),
    /// Seconds remaining on the active ask-tool deadline (ticked every second).
    AskCountdown(u64),
    /// Prompt string for creating a new session to continue the task.
    RenewRequest(String),
    /// Spawn a sub-agent session; its final report answers the tool call.
    TaskRequest(TaskRequest),
    Content(String),
    Reasoning(String),
    ToolResult(ToolResult),
    /// Incremental output chunk from a running tool; `call_id` matches the
    /// pending call in the `Temp` turn.
    ToolOutput {
        call_id: Option<String>,
        chunk: String,
    },
    /// A user prompt injected during streaming.
    UserPrompt(String),
    /// A complete genai message — recorded in history and persisted immediately.
    MessageReady(ChatMessage),
    /// Tool declarations sent with the request — audit-only, written when they change.
    Tools(Vec<GenaiTool>),
    TokenUsage(Option<Usage>),
    /// Auto-retry countdown after a transient failure; enters `DialogPhase::Retrying`.
    RetryCountdown {
        /// Stream generation that produced this countdown; stale ticks are dropped.
        stream_gen: u64,
        /// Countdown detail for the upcoming attempt.
        info: RetryInfo,
    },
    /// Non-fatal warning appended to the conversation (not persisted to history).
    Notice(String),
    Done,
    /// A terminal failure; the run stopped without finishing.
    Error {
        message: String,
        /// Short status-bar label for the failure.
        status: Cow<'static, str>,
    },
    Cancelled,
    PhaseChange(DialogPhase),
}

impl AgentEvent {
    /// A terminal failure.
    pub fn error(message: impl Into<String>, status: impl Into<Cow<'static, str>>) -> Self {
        Self::Error {
            message: message.into(),
            status: status.into(),
        }
    }
}

/// Callback receiving agent events; returning `false` stops the run.
pub type EventCallback<'a> = dyn FnMut(AgentEvent) -> BoxFuture<'static, bool> + Send + 'a;
