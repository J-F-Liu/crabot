//! Abort `bash` after three consecutive copies of a complete stderr line or
//! block of up to 32 lines. Blank blocks are ignored; stdout and stderr
//! redirected into stdout are not watched.

use std::collections::VecDeque;

use tokio_util::sync::CancellationToken;

use crate::truncate_chars;

/// Same complete output block this many times in a row aborts the command.
const REPEAT_LIMIT: usize = 3;
/// Largest multi-line block considered by the exact-repeat check.
const MAX_BLOCK_LINES: usize = 32;
/// Longer lines are ignored rather than compared by a truncated prefix.
const MAX_LINE: usize = 8 * 1024;
/// Longest block excerpt shown in the abort message.
const MAX_EXCERPT: usize = 160;

/// Watches decoded stderr for exact repeated line blocks.
#[derive(Default)]
pub(crate) struct OutputGuard {
    token: CancellationToken,
    message: Option<String>,
    /// Text after the last newline, carried into the next chunk.
    carry: String,
    /// Whether the carried line exceeded [`MAX_LINE`] and is being discarded.
    discarding: bool,
    /// Recent complete lines, bounded to the largest detectable repetition.
    history: VecDeque<String>,
}

impl OutputGuard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Fires when the guard trips.
    pub(crate) fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    /// Why the run should be aborted, once it should.
    pub(crate) fn reason(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Feed one decoded stderr chunk.
    pub(crate) fn push(&mut self, text: &str) {
        if self.message.is_some() || text.is_empty() {
            return;
        }
        let mut rest = text;
        while let Some(end) = rest.find('\n') {
            let (line, tail) = rest.split_at(end);
            rest = &tail[1..];
            self.keep(line);
            if self.discarding {
                self.carry.clear();
                self.discarding = false;
                self.history.clear();
            } else {
                let line = std::mem::take(&mut self.carry);
                self.line(line);
            }
            if self.message.is_some() {
                return;
            }
        }
        self.keep(rest);
    }

    /// Carry a complete line, or discard one that exceeds the memory bound.
    fn keep(&mut self, fragment: &str) {
        if self.discarding {
            return;
        }
        if fragment.len() > MAX_LINE.saturating_sub(self.carry.len()) {
            self.carry.clear();
            self.discarding = true;
        } else {
            self.carry.push_str(fragment);
        }
    }

    /// Add one complete line and check whether its suffix repeats one block.
    fn line(&mut self, line: String) {
        self.history.push_back(line);
        if self.history.len() > MAX_BLOCK_LINES * REPEAT_LIMIT {
            self.history.pop_front();
        }

        let history = self.history.make_contiguous();
        let max_period = MAX_BLOCK_LINES.min(history.len() / REPEAT_LIMIT);
        for period in 1..=max_period {
            let copies = &history[history.len() - period * REPEAT_LIMIT..];
            if copies.iter().all(String::is_empty) {
                continue;
            }
            let first = &copies[..period];
            if !copies.chunks_exact(period).all(|copy| copy == first) {
                continue;
            }
            let excerpt = truncate_chars(&first.join("\n"), MAX_EXCERPT);
            self.trip(format!(
                "Repeated output detected ({}× in a row) — command aborted.\n  {excerpt}",
                REPEAT_LIMIT
            ));
            return;
        }
    }

    /// Stop counting and cancel the token.
    fn trip(&mut self, reason: String) {
        self.message = Some(reason);
        self.token.cancel();
    }
}
