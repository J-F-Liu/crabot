//! The [`Tool`] trait, its type aliases, and the constants shared by tool
//! implementations and the LLM loop.

use genai::chat::Tool as GenaiTool;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::access::FileAccess;
use super::image::PreparedImage;
use super::schema::make_strict_schema;

/// Coalesce small chunks until this many bytes accumulate before flushing.
pub const COALESCE_BYTES: usize = 4 * 1024;
/// Coalesce small chunks for at most this long before flushing.
pub const COALESCE_MS: Duration = Duration::from_millis(100);

/// User-cancel reason shared by tools and the LLM loop.
pub const CANCEL_REASON: &str = "Cancelled by user";

/// How long timeout/cancel errors wait for a detached host command's final
/// drain (the forwarder lock) before reporting without partial output.
#[cfg(feature = "bashkit")]
pub(crate) const CAPTURE_GRACE: Duration = Duration::from_secs(2);

/// Grace before a forced kill; cancellation skips it and callers drain output.
pub(crate) const KILL_GRACE: Duration = Duration::from_millis(500);

/// Stdin chunk size for [`write_stdin_bounded`](super::write_stdin_bounded):
/// a cancelled/timed-out input stops within one chunk.
pub(crate) const STDIN_CHUNK: usize = 16 * 1024;
/// Sleep between `WouldBlock` retries on non-blocking stdin pipes.
pub(crate) const STDIN_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub type ToolRef = Arc<dyn Tool>;

/// Sink for incremental tool output (e.g. bash stdout/stderr chunks).
pub type OutputSink = Arc<dyn Fn(&str) + Send + Sync>;

/// Prefix of an image tool result, e.g. `[Image] shot.png (image/png, 3.5 KB, 1920x1080)`.
const IMAGE_RESULT_PREFIX: &str = "[Image] ";

/// A local image a tool wants delivered to the model with its text result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageAttachment {
    /// Workspace-relative (or absolute) path — shown to the model and re-read
    /// when the request is built.
    pub path: String,
    /// MIME type, e.g. `image/png`.
    pub media_type: String,
    /// Width of the image the model receives, after any downscale.
    pub width: u32,
    /// Height of the image the model receives, after any downscale.
    pub height: u32,
    /// Encoded size of the file on disk.
    pub bytes: u64,
    /// Intrinsic width, present only when the request carries a smaller image.
    pub source_width: Option<u32>,
    /// Intrinsic height, present only when the request carries a smaller image.
    pub source_height: Option<u32>,
}

impl ImageAttachment {
    /// Attachment facts for the image a request will carry.
    pub fn from_prepared(path: String, prepared: PreparedImage) -> Self {
        let (width, height) = (prepared.encoded.width, prepared.encoded.height);
        let downscaled = (width, height) != (prepared.probe.width, prepared.probe.height);
        Self {
            path,
            media_type: prepared.encoded.media_type,
            width,
            height,
            bytes: prepared.probe.bytes,
            source_width: downscaled.then_some(prepared.probe.width),
            source_height: downscaled.then_some(prepared.probe.height),
        }
    }

    /// Tool result naming the attached picture and its facts.
    pub fn result_text(&self) -> String {
        let scaled = match (self.source_width, self.source_height) {
            (Some(width), Some(height)) => format!(
                " (downscaled from {width}x{height} px; {})",
                scale_advice(width, height, self.width, self.height)
            ),
            _ => String::new(),
        };
        format!(
            "{IMAGE_RESULT_PREFIX}{} ({}, {}, {}x{}{scaled})",
            self.path,
            self.media_type,
            human_bytes(self.bytes),
            self.width,
            self.height
        )
    }
}

/// Picture path named by an image tool result; `None` for any other result.
pub fn image_result_path(result: &str) -> Option<&str> {
    let header = result.lines().next()?;
    // `[Screenshot]` tags results recorded before the unified `[Image]` marker.
    let header = header
        .strip_prefix(IMAGE_RESULT_PREFIX)
        .or_else(|| header.strip_prefix("[Screenshot] "))?;
    // The facts come last, so a path containing ` (image/` still parses.
    let path = header
        .rsplit_once(" (image/")
        .map_or(header, |(path, _)| path);
    (!path.is_empty()).then_some(path)
}

/// Coordinate advice mapping the attached image back onto the original file;
/// a single multiplier is named only when both axes round to the same ratio.
fn scale_advice(source_width: u32, source_height: u32, width: u32, height: u32) -> String {
    if width == 0 || height == 0 {
        return "coordinates map 1:1 to the file".to_string();
    }
    let x = format!("{:.2}", source_width as f64 / width as f64);
    let y = format!("{:.2}", source_height as f64 / height as f64);
    if x == y {
        format!("multiply coordinates by {x} to locate features in the original file")
    } else {
        format!(
            "multiply x coordinates by {x} and y coordinates by {y} to locate features \
             in the original file"
        )
    }
}

/// Format a byte count as `12 B` / `48.2 KB` / `3.5 MB`.
pub(crate) fn human_bytes(bytes: u64) -> String {
    const UNITS: [(&str, u64); 3] = [("MB", 1 << 20), ("KB", 1 << 10), ("B", 1)];
    let (unit, size) = UNITS
        .iter()
        .find(|(_, size)| bytes >= *size)
        .unwrap_or(&UNITS[2]);
    if *size == 1 {
        format!("{bytes} B")
    } else {
        format!("{:.1} {unit}", bytes as f64 / *size as f64)
    }
}

/// Everything one tool call produced: text plus any side outputs.
#[derive(Debug)]
pub struct ToolOutput {
    /// `Ok(output)` or `Err(message)` — becomes the tool response text.
    pub result: Result<String, String>,
    /// Pictures to deliver to the model alongside the result.
    pub images: Vec<ImageAttachment>,
    /// Workspace files the tool read or changed (e.g. bash's printed files).
    pub files: FileAccess,
}

impl ToolOutput {
    /// A plain text result with no side outputs.
    pub fn new(result: Result<String, String>) -> Self {
        Self {
            result,
            images: Vec::new(),
            files: FileAccess::default(),
        }
    }

    /// A text result plus the pictures it attaches.
    pub fn with_images(result: Result<String, String>, images: Vec<ImageAttachment>) -> Self {
        Self {
            images,
            ..Self::new(result)
        }
    }

    /// A text result plus the workspace files it touched.
    pub fn with_files(result: Result<String, String>, files: FileAccess) -> Self {
        Self {
            files,
            ..Self::new(result)
        }
    }
}

/// Join a spawned tool task, mapping a panic to an error message.
pub async fn await_tool<T>(handle: tokio::task::JoinHandle<T>) -> Result<T, String> {
    handle
        .await
        .map_err(|e| format!("Tool execution panicked: {e}"))
}

/// Trait implemented by every tool (built-in or custom).
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn schema(&self) -> Value;

    /// Run the tool, checking cancellation first (see [`execute_with_outputs`](Self::execute_with_outputs)).
    fn execute(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        self.execute_with_outputs(args, workspace, cancel, None)
            .result
    }

    /// Implement this instead of [`execute`](Self::execute).
    fn execute_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String>;

    /// Like [`execute`](Self::execute) but forwards live output to `sink`.
    fn execute_streaming(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        sink: &OutputSink,
    ) -> Result<String, String> {
        self.execute_with_outputs(args, workspace, cancel, Some(sink))
            .result
    }

    /// Live-output variant backing [`execute_streaming`](Self::execute_streaming).
    fn execute_streaming_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        _sink: &OutputSink,
    ) -> Result<String, String> {
        self.execute_inner(args, workspace, cancel)
    }

    /// Single entry point: checks cancellation, then runs the tool with all outputs.
    fn execute_with_outputs(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        sink: Option<&OutputSink>,
    ) -> ToolOutput {
        if cancel.is_cancelled() {
            return ToolOutput::new(Err(CANCEL_REASON.into()));
        }
        self.execute_with_outputs_inner(args, workspace, cancel, sink)
    }

    /// Override for side outputs (images, files); defaults to a text-only result.
    fn execute_with_outputs_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        sink: Option<&OutputSink>,
    ) -> ToolOutput {
        match sink {
            Some(sink) => {
                ToolOutput::new(self.execute_streaming_inner(args, workspace, cancel, sink))
            }
            None => ToolOutput::new(self.execute_inner(args, workspace, cancel)),
        }
    }

    /// Full tool declaration suitable for genai ChatRequest.
    fn tool_declaration(&self, strict: bool) -> GenaiTool {
        let mut schema = self.schema();
        if strict {
            make_strict_schema(&mut schema);
        }
        let tool = GenaiTool::new(self.name())
            .with_description(self.description())
            .with_schema(schema);
        if strict { tool.with_strict(true) } else { tool }
    }
}
