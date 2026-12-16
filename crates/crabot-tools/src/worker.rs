//! Spawn blocking tool work on a named worker thread.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::CANCEL_REASON;

/// Poll interval while waiting for a worker result.
const WORKER_POLL: Duration = Duration::from_millis(100);

/// Timeout detail for display-backed workers (window listing and capture).
pub(crate) const DISPLAY_HINT: &str = "; the display may be locked or unresponsive";

/// Spawn `task` on a thread labeled `label` (also used in errors); the task sends
/// its results through the returned channel. Callers poll the receiver so a
/// blocked task can be abandoned on cancel or timeout.
pub(crate) fn spawn_worker<T: Send + 'static>(
    label: &str,
    task: impl FnOnce(mpsc::Sender<T>) + Send + 'static,
) -> Result<mpsc::Receiver<T>, String> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name(label.into())
        .spawn(move || task(sender))
        .map_err(|error| format!("{label} failed: could not start the worker: {error}"))?;
    Ok(receiver)
}

/// Run one blocking task on a worker thread, returning early on cancel or
/// timeout; a timed-out task is detached and cannot be interrupted.
pub(crate) fn await_worker<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
    cancel: &CancellationToken,
    timeout: Duration,
    what: &str,
    hint: &str,
) -> Result<T, String> {
    if cancel.is_cancelled() {
        return Err(CANCEL_REASON.into());
    }
    let receiver = spawn_worker(what, move |sender| {
        let _ = sender.send(task());
    })?;

    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_cancelled() {
            return Err(CANCEL_REASON.into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining.min(WORKER_POLL)) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    tracing::warn!("{what} timed out after {}s", timeout.as_secs());
                    return Err(format!(
                        "{what} timed out after {}s{hint}",
                        timeout.as_secs()
                    ));
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!("{what} failed: the worker panicked"));
            }
        }
    }
}
