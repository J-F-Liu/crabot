//! Incremental output forwarding and bounded capture: [`ChunkForwarder`] for
//! live streaming plus [`wait_with_timeout`] for polling child processes.

use encoding_rs::Encoding;
use interprocess::unnamed_pipe;
use std::io::Read;
#[cfg(feature = "bashkit")]
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

use super::decode_plain_with_fallback;
use super::decoder::{ChunkDecoder, PlainTextDecoder};
#[cfg(unix)]
use super::exec::is_would_block;
use super::exec::{ProcessSignal, TrackedChild, set_pipe_nonblocking, signal_process_tree};
use super::guard::OutputGuard;
use super::limits::tool_limits;
use super::tool::{CANCEL_REASON, COALESCE_BYTES, COALESCE_MS, KILL_GRACE, OutputSink};
use crate::BoundedCapture;

/// Timeout error message used by both bash routes.
pub(crate) fn timeout_message(timeout: Duration) -> String {
    format!("Command timed out after {}ms", timeout.as_millis())
}

/// Lock `m`, polling for up to `budget`; `None` if it stays held.
#[cfg(feature = "bashkit")]
pub(crate) fn try_lock_for<T>(m: &Mutex<T>, budget: Duration) -> Option<MutexGuard<'_, T>> {
    let deadline = Instant::now() + budget;
    loop {
        match m.try_lock() {
            Ok(guard) => return Some(guard),
            // Poisoned still holds the payload — recover it like `lock`.
            Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Which output stream a chunk came from, for per-stream capture.
#[derive(Clone, Copy)]
pub enum OutStream {
    Stdout,
    Stderr,
}

/// Repeat watchdog with a separate decoder to keep stdout out of its history.
struct StderrGuard {
    decoder: PlainTextDecoder,
    guard: OutputGuard,
}

impl StderrGuard {
    fn new(encoding: &'static Encoding) -> Self {
        Self {
            decoder: PlainTextDecoder::new(encoding),
            guard: OutputGuard::new(),
        }
    }

    fn push(&mut self, bytes: &[u8], last: bool, texts: &mut Vec<String>) {
        decode_chunk(&mut self.decoder, bytes, last, texts);
        for text in texts.drain(..) {
            self.guard.push(&text);
        }
    }

    fn reason(&self) -> Option<&str> {
        self.guard.reason()
    }

    fn token(&self) -> CancellationToken {
        self.guard.token()
    }
}

/// Forwards pipe bytes to an [`OutputSink`] as coalesced plain-text chunks,
/// decoding with `encoding` and optionally guarding repeated stderr output.
pub struct ChunkForwarder {
    /// Live streaming sink; `None` when only the partial capture is needed.
    sink: Option<OutputSink>,
    encoding: &'static Encoding,
    decoder: PlainTextDecoder,
    /// Scratch for decoder chunks, drained into `pending`.
    texts: Vec<String>,
    /// Coalesced text awaiting flush.
    pending: String,
    last_flush: std::time::Instant,
    /// Captured stdout/stderr for partial-output messages.
    stdout_cap: BoundedCapture,
    stderr_cap: BoundedCapture,
    /// Exact-repeat watchdog for decoded stderr; see [`Self::watch_stderr_repeats`].
    guard: Option<StderrGuard>,
}

impl ChunkForwarder {
    pub fn new(sink: Option<OutputSink>, encoding: &'static Encoding) -> Self {
        let keep = per_stream_keep();
        Self {
            sink,
            encoding,
            decoder: PlainTextDecoder::new(encoding),
            texts: Vec::new(),
            pending: String::new(),
            last_flush: std::time::Instant::now(),
            stdout_cap: BoundedCapture::new(keep),
            stderr_cap: BoundedCapture::new(keep),
            guard: None,
        }
    }

    /// Watch stderr for exact repeated output.
    pub fn watch_stderr_repeats(mut self) -> Self {
        self.guard = Some(StderrGuard::new(self.encoding));
        self
    }

    /// Why the guard aborted the command, once it has.
    pub fn abort_reason(&self) -> Option<&str> {
        self.guard.as_ref().and_then(StderrGuard::reason)
    }

    /// Token firing when the stderr guard aborts, for `select!`-based callers.
    pub fn abort_token(&self) -> Option<CancellationToken> {
        self.guard.as_ref().map(StderrGuard::token)
    }

    /// Capture `bytes` on `stream`, then coalesce them for the sink.
    pub fn push(&mut self, stream: OutStream, bytes: &[u8]) {
        match stream {
            OutStream::Stdout => self.stdout_cap.push(bytes),
            OutStream::Stderr => {
                self.stderr_cap.push(bytes);
                if let Some(guard) = self.guard.as_mut() {
                    guard.push(bytes, false, &mut self.texts);
                }
            }
        }
        self.decode(bytes, false);
        self.tick();
    }

    /// Flush carried/coalesced bytes at the end of the stream.
    pub fn finish(&mut self) {
        self.decode(&[], true);
        if let Some(guard) = self.guard.as_mut() {
            guard.push(&[], true, &mut self.texts);
        }
        self.flush();
    }

    /// Decode `bytes` — flushing instead when `last` — and queue the text.
    fn decode(&mut self, bytes: &[u8], last: bool) {
        decode_chunk(&mut self.decoder, bytes, last, &mut self.texts);
        for text in self.texts.drain(..) {
            self.pending.push_str(&text);
        }
    }

    /// Flush a large or time-due buffer, including while output is quiet.
    pub fn tick(&mut self) {
        if self.pending.len() >= COALESCE_BYTES
            || (!self.pending.is_empty() && self.last_flush.elapsed() >= COALESCE_MS)
        {
            self.flush();
        }
    }

    /// Append the captured stdout/stderr to `msg`.
    pub fn append_partial_output(&self, msg: &mut String) {
        append_partial_output(msg, &self.stdout_cap, &self.stderr_cap, self.encoding, None);
    }

    fn flush(&mut self) {
        let Some(sink) = self.sink.as_ref() else {
            self.pending.clear(); // no sink — nothing to forward
            return;
        };
        if self.pending.is_empty() {
            return;
        }
        let s = std::mem::take(&mut self.pending);
        (sink)(&s);
        self.last_flush = std::time::Instant::now();
    }
}

fn decode_chunk(decoder: &mut PlainTextDecoder, bytes: &[u8], last: bool, texts: &mut Vec<String>) {
    texts.clear();
    if last {
        decoder.flush(texts);
    } else {
        decoder.feed(bytes, texts);
    }
}

/// Wait for `tracked`, returning bounded output or an error with partial output.
/// Timeout, cancel, and guard aborts kill and reap the child (its group if
/// `kill_tree`). `remaining` is the wait budget; `timeout_total` is reported.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wait_with_timeout(
    mut tracked: TrackedChild,
    stdout: Option<unnamed_pipe::Recver>,
    stderr: Option<unnamed_pipe::Recver>,
    remaining: Duration,
    timeout_total: Duration,
    kill_tree: bool,
    encoding: &'static Encoding,
    fallback: Option<&'static Encoding>,
    cancel: &CancellationToken,
    forwarder: Option<&mut ChunkForwarder>,
) -> Result<std::process::Output, String> {
    let pid = tracked.child.id();
    let mut output = OutputDrain::new(stdout, stderr, forwarder);

    // Non-blocking pipes avoid reader threads; setup failure must reap the child.
    if let Err(error) = output.set_nonblocking() {
        tracked.terminate(kill_tree);
        return Err(output.partial_error(
            format!("Failed to set pipe non-blocking mode: {error}"),
            encoding,
            fallback,
        ));
    }

    let deadline = Instant::now() + remaining;
    // Drain first so a full pipe cannot block the child.
    let outcome = loop {
        output.drain_both();
        if cancel.is_cancelled() {
            break Err(CANCEL_REASON.to_string());
        }
        match tracked.child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(_) if Instant::now() >= deadline => break Err(timeout_message(timeout_total)),
            // A finished command's repeated output is its result, not an abort.
            Ok(None) => match output.abort_reason() {
                Some(reason) => break Err(reason.to_string()),
                None => std::thread::sleep(Duration::from_millis(50)),
            },
            Err(error) => break Err(format!("Failed to wait on command: {error}")),
        }
    };

    let status = match outcome {
        Ok(status) => status,
        Err(reason) => {
            // Cancel is instant; other failures drain output during a short grace.
            if kill_tree && !cancel.is_cancelled() {
                signal_process_tree(pid, ProcessSignal::Terminate);
                let deadline = Instant::now() + KILL_GRACE;
                while Instant::now() < deadline && matches!(tracked.child.try_wait(), Ok(None)) {
                    output.drain_both();
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            tracked.terminate(kill_tree);
            return Err(output.partial_error(reason, encoding, fallback));
        }
    };

    // A grandchild may hold the write ends after the child exits; drain briefly.
    let drain_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (stdout_done, stderr_done) = output.drain_both();
        if (stdout_done && stderr_done) || Instant::now() >= drain_deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(output.finish(status))
}

struct OutputDrain<'a> {
    stdout: Option<unnamed_pipe::Recver>,
    stderr: Option<unnamed_pipe::Recver>,
    stdout_cap: BoundedCapture,
    stderr_cap: BoundedCapture,
    buffer: [u8; 8192],
    forwarder: Option<&'a mut ChunkForwarder>,
}

impl<'a> OutputDrain<'a> {
    fn new(
        stdout: Option<unnamed_pipe::Recver>,
        stderr: Option<unnamed_pipe::Recver>,
        forwarder: Option<&'a mut ChunkForwarder>,
    ) -> Self {
        let keep = per_stream_keep();
        Self {
            stdout,
            stderr,
            stdout_cap: BoundedCapture::new(keep),
            stderr_cap: BoundedCapture::new(keep),
            buffer: [0; 8192],
            forwarder,
        }
    }

    fn set_nonblocking(&self) -> Result<(), String> {
        [&self.stdout, &self.stderr]
            .into_iter()
            .flatten()
            .try_for_each(set_pipe_nonblocking)
    }

    fn abort_reason(&self) -> Option<&str> {
        self.forwarder
            .as_deref()
            .and_then(ChunkForwarder::abort_reason)
    }

    fn partial_error(
        &self,
        mut message: String,
        encoding: &'static Encoding,
        fallback: Option<&'static Encoding>,
    ) -> String {
        append_partial_output(
            &mut message,
            &self.stdout_cap,
            &self.stderr_cap,
            encoding,
            fallback,
        );
        message
    }

    /// Drain both pipes and flush time-due forwarded output.
    fn drain_both(&mut self) -> (bool, bool) {
        let stdout_done = self.drain(OutStream::Stdout);
        let stderr_done = self.drain(OutStream::Stderr);
        if let Some(forwarder) = self.forwarder.as_deref_mut() {
            forwarder.tick();
        }
        (stdout_done, stderr_done)
    }

    /// Drain available bytes; `true` on EOF or no reader.
    fn drain(&mut self, stream: OutStream) -> bool {
        let (reader, capture) = match stream {
            OutStream::Stdout => (&mut self.stdout, &mut self.stdout_cap),
            OutStream::Stderr => (&mut self.stderr, &mut self.stderr_cap),
        };
        let Some(reader) = reader.as_mut() else {
            return true;
        };
        drain_pipe_impl(
            reader,
            capture,
            &mut self.buffer,
            self.forwarder.as_deref_mut(),
            stream,
        )
    }

    fn finish(self, status: std::process::ExitStatus) -> std::process::Output {
        std::process::Output {
            status,
            stdout: self.stdout_cap.into_bytes(),
            stderr: self.stderr_cap.into_bytes(),
        }
    }
}

/// Append one chunk to `cap` and forward it for live streaming.
fn append_chunk(
    cap: &mut BoundedCapture,
    forwarder: &mut Option<&mut ChunkForwarder>,
    stream: OutStream,
    bytes: &[u8],
) {
    cap.push(bytes);
    if let Some(f) = forwarder.as_mut() {
        f.push(stream, bytes);
    }
}

/// Unix: the receiver is non-blocking, so read until `WouldBlock`.
#[cfg(unix)]
fn drain_pipe_impl(
    reader: &mut unnamed_pipe::Recver,
    cap: &mut BoundedCapture,
    tmp: &mut [u8],
    mut forwarder: Option<&mut ChunkForwarder>,
    stream: OutStream,
) -> bool {
    loop {
        match reader.read(tmp) {
            Ok(0) => return true, // EOF
            Ok(n) => append_chunk(cap, &mut forwarder, stream, &tmp[..n]),
            Err(ref e) if is_would_block(e) => return false,
            Err(_) => return true, // unexpected error ~ EOF
        }
    }
}

/// Windows: peek first, then read only the bytes already buffered so a
/// blocking `ReadFile` can never hang.
#[cfg(windows)]
fn drain_pipe_impl(
    reader: &mut unnamed_pipe::Recver,
    cap: &mut BoundedCapture,
    tmp: &mut [u8],
    mut forwarder: Option<&mut ChunkForwarder>,
    stream: OutStream,
) -> bool {
    use std::os::windows::io::AsRawHandle;
    loop {
        match super::exec::peek_pipe_available(reader.as_raw_handle()) {
            Some(0) => return false, // no data right now
            None => return true,     // broken pipe — EOF
            Some(_) => match reader.read(tmp) {
                Ok(0) => return true, // EOF
                Ok(n) => append_chunk(cap, &mut forwarder, stream, &tmp[..n]),
                Err(_) => return true, // unexpected error ~ EOF
            },
        }
    }
}

/// Per-stream capture window: half the output budget, rounded up.
fn per_stream_keep() -> usize {
    tool_limits().max_output_bytes.div_ceil(2)
}

/// Append partial stdout/stderr content to an error message.
fn append_partial_output(
    msg: &mut String,
    stdout: &BoundedCapture,
    stderr: &BoundedCapture,
    encoding: &'static Encoding,
    fallback: Option<&'static Encoding>,
) {
    for (name, cap) in [("stdout", stdout), ("stderr", stderr)] {
        if cap.total() == 0 {
            continue;
        }
        msg.push_str(&format!("\n--- partial {name} ---\n"));
        msg.push_str(&decode_plain_with_fallback(
            &cap.materialize(),
            encoding,
            fallback,
        ));
        let skipped = cap.skipped();
        if skipped > 0 {
            msg.push_str(&crate::truncation_marker(skipped, cap.total(), None));
        }
    }
}
