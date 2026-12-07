//! Shared helpers for the integration tests.
#![allow(dead_code)] // every test binary compiles the full API but uses a slice

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, io, process};

use crabot_tools::{ToolOutput, ToolRef, ToolRegistry, await_tool};
use tokio_util::sync::CancellationToken;

/// A multi-thread runtime for tool execution (`spawn_blocking` needs it).
pub fn test_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("test runtime")
}

/// Run a tool on a blocking thread with a runtime context, like the agent loop.
pub fn run_tool(
    tool: ToolRef,
    args: serde_json::Value,
    workspace: &Path,
    cancel: CancellationToken,
) -> Result<String, String> {
    let workspace = workspace.to_path_buf();
    test_runtime()
        .block_on(async {
            await_tool(tokio::task::spawn_blocking(move || {
                tool.execute(&args, &workspace, &cancel)
            }))
            .await
        })
        .unwrap_or_else(Err)
}

/// Registered bash tool plus the JSON args for `command`.
pub fn bash_tool(command: &str, timeout_ms: Option<u64>) -> (ToolRef, serde_json::Value) {
    fix_test_path();
    let registry = ToolRegistry::new();
    let bash = registry.find_tool("bash").expect("bash tool registered");
    let mut args = serde_json::json!({ "command": command });
    if let Some(ms) = timeout_ms {
        args["timeout"] = serde_json::json!(ms);
    }
    (bash, args)
}

/// Run the `bash` tool like the agent loop: blocking thread + runtime.
pub fn run_bash(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
) -> Result<String, String> {
    run_bash_with_cancel(command, workspace, timeout_ms, CancellationToken::new())
}

/// Like [`run_bash`], with a caller-controlled cancel token.
pub fn run_bash_with_cancel(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    cancel: CancellationToken,
) -> Result<String, String> {
    let (bash, args) = bash_tool(command, timeout_ms);
    run_tool(bash, args, workspace, cancel)
}

/// Run `bash` through `execute_with_outputs`, forwarding capped output to `tx`.
pub fn run_bash_tracked(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    cancel: CancellationToken,
    tx: Option<std::sync::mpsc::Sender<String>>,
) -> ToolOutput {
    let (bash, args) = bash_tool(command, timeout_ms);
    let workspace = workspace.to_path_buf();
    let sink = tx.map(|tx| {
        crabot_tools::capping_sink(move |out| {
            let _ = tx.send(out);
        })
    });
    test_runtime()
        .block_on(async {
            await_tool(tokio::task::spawn_blocking(move || {
                bash.execute_with_outputs(&args, &workspace, &cancel, sink.as_ref())
            }))
            .await
        })
        .unwrap_or_else(|e| ToolOutput::new(Err(e)))
}

/// Spawn a streaming command; returns its handle and the chunk receiver.
pub fn spawn_stream(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
) -> (
    std::thread::JoinHandle<Result<String, String>>,
    std::sync::mpsc::Receiver<String>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let command = command.to_string();
    let workspace = workspace.to_path_buf();
    let handle = std::thread::spawn(move || {
        run_bash_tracked(
            &command,
            &workspace,
            timeout_ms,
            CancellationToken::new(),
            Some(tx),
        )
        .result
    });
    (handle, rx)
}

/// Run a streaming command to completion, collecting all chunks.
pub fn stream_and_collect(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
) -> (Result<String, String>, Vec<String>) {
    let (handle, rx) = spawn_stream(command, workspace, timeout_ms);
    let mut chunks = Vec::new();
    while let Ok(chunk) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
        chunks.push(chunk);
    }
    let result = handle.join().expect("streaming thread panicked");
    (result, chunks)
}

/// The repository root tools run against in tests (this crate sits two
/// levels below it in `crates/crabot-tools`).
pub fn crabot_workspace() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest)
        .to_path_buf()
}

/// Install rustls' provider for TLS tests (idempotent).
pub fn install_crypto_provider() {
    crabot_tools::setup::install_crypto_provider();
}

/// Normalize Git Bash's POSIX-style PATH to Windows form (once per process) so
/// children like `bash`, `cargo`, and `git` resolve under `CreateProcess`.
#[cfg(windows)]
pub fn fix_test_path() {
    use std::sync::OnceLock;
    static FIXED: OnceLock<()> = OnceLock::new();
    FIXED.get_or_init(|| {
        let raw = std::env::var("PATH").unwrap_or_default();
        let windows: Vec<String> = if raw.contains(';') {
            raw.split(';')
                .filter(|e| !e.is_empty())
                .map(str::to_owned)
                .collect()
        } else {
            raw.split(':')
                .filter_map(|entry| {
                    if entry.is_empty() {
                        return None;
                    }
                    let entry = entry.replace('/', "\\");
                    if let Some(rest) = entry.strip_prefix('\\') {
                        if let Some((drive, tail)) = rest.split_once('\\') {
                            let drive = drive.to_ascii_uppercase();
                            if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
                                return Some(format!("{drive}:\\{tail}"));
                            }
                        }
                        return None; // unmapped POSIX path (e.g. /mingw64)
                    }
                    Some(entry)
                })
                .collect()
        };
        // SAFETY: write-once via OnceLock, and every child-spawning path calls
        // `fix_test_path` first, so no PATH lookup can race the write.
        unsafe {
            std::env::set_var("PATH", windows.join(";"));
        }
    });
}

/// No-op on non-Windows: PATH is already in the correct format.
#[cfg(not(windows))]
pub fn fix_test_path() {}

/// A per-instance-unique temp dir, recursively removed on drop. `path` is
/// public so call sites stay terse.
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    /// Create `<temp>/crabot_test_<prefix>_<pid>_<n>`.
    pub fn new(prefix: &str) -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut path = env::temp_dir();
        path.push(format!(
            "crabot_test_{}_{}_{}",
            prefix,
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path); // clean any left-over
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    /// Join `name` onto the directory (no filesystem access).
    pub fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// Create `name` with `body`, making parent dirs as needed; returns its path.
    pub fn write(&self, name: &str, body: &[u8]) -> io::Result<PathBuf> {
        let p = self.join(name);
        fs::create_dir_all(p.parent().unwrap())?;
        fs::write(&p, body)?;
        Ok(p)
    }

    /// Create an empty file `name`.
    pub fn mkfile(&self, name: &str) -> io::Result<PathBuf> {
        self.write(name, b"")
    }

    /// Create directory `name` (and any missing parents); returns its path.
    pub fn mkdir(&self, name: &str) -> io::Result<PathBuf> {
        let p = self.join(name);
        fs::create_dir_all(&p)?;
        Ok(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
