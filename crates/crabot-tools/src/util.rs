//! Small shared utilities: mutex locking, text truncation, bounded output
//! capture, broadcast ticks, the error envelope, and the HTTP user agent.

use std::sync::{Mutex, MutexGuard, OnceLock};

/// Lock a mutex, recovering the payload if the holder panicked.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Truncate to `max_chars` characters, appending `…` only when shortened.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

// ── App title (HTTP user agent) ─────────────────────────────────────

static APP_TITLE: OnceLock<&'static str> = OnceLock::new();

/// Set the app title used as the HTTP User-Agent; the host app calls this
/// once at startup. Falls back to a bare "Crabot" when unset (e.g. in tests).
pub fn set_app_title(title: &'static str) {
    let _ = APP_TITLE.set(title);
}

/// The configured app title, or "Crabot" before the host sets one.
pub(crate) fn app_title() -> &'static str {
    APP_TITLE.get().copied().unwrap_or("Crabot")
}

// ── Error envelope ───────────────────────────────────────────────────

/// Error-prefix marker for tool results, so the reload path can tell success from failure.
pub const ERROR_ENVELOPE: &str = "Error: ";

/// Wrap in [`ERROR_ENVELOPE`], skipping if already present (case-insensitive).
pub fn envelope_error(e: &str) -> String {
    if is_enveloped_error(e) {
        e.to_string()
    } else {
        format!("{ERROR_ENVELOPE}{e}")
    }
}

/// True if `s` starts with [`ERROR_ENVELOPE`] (case-insensitive, space after colon required).
pub fn is_enveloped_error(s: &str) -> bool {
    s.get(..ERROR_ENVELOPE.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(ERROR_ENVELOPE))
}

/// Remove [`ERROR_ENVELOPE`] from `s`; non-enveloped strings are returned unchanged.
pub fn strip_error_envelope(s: &str) -> &str {
    s.strip_prefix(ERROR_ENVELOPE).unwrap_or(s)
}

// ── Broadcast ticks ─────────────────────────────────────────────────

/// Stream yielding one tick on subscribe plus one tick per broadcast ping on
/// `sender`, so a subscriber stays consistent even if it missed a ping while
/// unsubscribed. Lagged pings coalesce. Safe to subscribe permanently.
pub fn broadcast_ticks(
    sender: &tokio::sync::broadcast::Sender<()>,
) -> futures::stream::BoxStream<'static, ()> {
    use futures::StreamExt;
    use tokio::sync::broadcast::error::RecvError;
    let changes = futures::stream::unfold(sender.subscribe(), |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(()) => return Some(((), rx)),
                // Coalesce lagged pings instead of ending the stream.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return None,
            }
        }
    });
    futures::stream::iter([()]).chain(changes).boxed()
}

// ── Bounded output capture ─────────────────────────────────────────

/// Retains the first and last `keep` bytes of a stream and counts the total,
/// so runaway output (e.g. `yes`) costs at most `2 * keep` bytes of memory.
/// The stream is reconstructed losslessly whenever it fits within `2 * keep`
/// bytes.
pub struct BoundedCapture {
    keep: usize,
    /// First `keep` bytes of the stream.
    head: Vec<u8>,
    /// Rolling window of the last `keep` bytes.
    tail: Vec<u8>,
    /// True total bytes pushed, kept or discarded.
    total: usize,
}

impl BoundedCapture {
    pub fn new(keep: usize) -> Self {
        Self {
            keep,
            head: Vec::new(),
            tail: Vec::new(),
            total: 0,
        }
    }

    pub fn push(&mut self, chunk: &[u8]) {
        self.total += chunk.len();
        let room = self.keep.saturating_sub(self.head.len());
        self.head.extend_from_slice(&chunk[..chunk.len().min(room)]);
        self.tail.extend_from_slice(chunk);
        let excess = self.tail.len().saturating_sub(self.keep);
        self.tail.drain(..excess);
    }

    /// Total bytes pushed so far, kept or discarded.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Bytes discarded because the stream exceeded `2 * keep`. `0` when the
    /// stream is still fully retained.
    pub fn skipped(&self) -> usize {
        self.total.saturating_sub(2 * self.keep)
    }

    /// head + tail with the overlap dropped, no truncation marker. Used for
    /// lossless reconstruction and partial-output error messages.
    pub fn materialize(&self) -> Vec<u8> {
        let mut out = self.head.clone();
        // Bytes counted in both head and tail when the stream is short.
        let overlap = (self.head.len() + self.tail.len()).saturating_sub(self.total);
        out.extend_from_slice(&self.tail[overlap..]);
        out
    }

    /// Reconstruct the stream: lossless when `total <= 2 * keep`, otherwise
    /// head + truncation marker (with the true byte count) + tail.
    pub fn into_bytes(self) -> Vec<u8> {
        let skipped = self.skipped();
        if skipped == 0 {
            return self.materialize();
        }
        let marker = crate::truncation_marker(skipped, self.total, Some(("cap", self.keep)));
        let mut out = Vec::with_capacity(self.head.len() + self.tail.len() + marker.len());
        out.extend_from_slice(&self.head);
        out.extend_from_slice(marker.as_bytes());
        out.extend_from_slice(&self.tail);
        out
    }
}

// ── Truncation notice marker ────────────────────────────────────────

/// Head+tail truncation notice: `... [N bytes truncated (T total, L V)] ...`,
/// with an optional `, {label} {value}` limit suffix. The live-stream marker
/// is deliberately separate (`streaming_truncation_marker`).
pub fn truncation_marker(skipped: usize, total: usize, limit: Option<(&str, usize)>) -> String {
    let limit = limit.map_or(String::new(), |(label, value)| format!(", {label} {value}"));
    format!("\n\n... [{skipped} bytes truncated ({total} total{limit})] ...\n\n")
}
