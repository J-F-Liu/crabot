//! Child-process execution helpers: pipe plumbing, bounded stdin writes,
//! process-tree signaling, env sanitization, and exit/output formatting.

use interprocess::unnamed_pipe;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

use super::decode_plain_with_fallback;
use super::job::ProcessJob;
use super::limits::truncate_output;
use super::tool::{STDIN_CHUNK, STDIN_POLL_INTERVAL};

/// Create an unnamed pipe pair for capturing child process output.
///
/// `label` is used in the error message (e.g. `"stdout"`, `"stderr"`).
pub(crate) fn create_pipe_pair(
    label: &str,
) -> Result<(unnamed_pipe::Sender, unnamed_pipe::Recver), String> {
    unnamed_pipe::pipe().map_err(|e| format!("Failed to create {label} pipe: {e}"))
}

/// Outcome of a bounded stdin write ([`write_stdin_bounded`]).
#[derive(Debug)]
pub(crate) enum StdinWriteError {
    /// `cancel` fired before all bytes were written.
    Cancelled,
    /// `deadline` passed before all bytes were written (pipe full).
    TimedOut,
    /// I/O failure writing or flushing (reader closed the pipe, ...).
    Io(std::io::Error),
}

/// Write `payload` to a child's stdin in [`STDIN_CHUNK`] chunks, bounded by
/// `cancel` and `deadline`; retries `WouldBlock`/`Interrupted` and flushes at
/// the end. Only a non-blocking pipe (see [`set_pipe_nonblocking`]) is truly
/// bounded — a blocking stream may block inside a single `write`.
pub(crate) fn write_stdin_bounded(
    stream: &mut impl Write,
    payload: &[u8],
    cancel: &CancellationToken,
    deadline: Instant,
) -> Result<(), StdinWriteError> {
    let mut written = 0;
    while written < payload.len() {
        if cancel.is_cancelled() {
            return Err(StdinWriteError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(StdinWriteError::TimedOut);
        }
        let end = (written + STDIN_CHUNK).min(payload.len());
        match stream.write(&payload[written..end]) {
            Ok(0) => {
                return Err(StdinWriteError::Io(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "stdin pipe closed",
                )));
            }
            Ok(n) => written += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if is_would_block(&e) => std::thread::sleep(STDIN_POLL_INTERVAL),
            Err(e) => return Err(StdinWriteError::Io(e)),
        }
    }
    stream.flush().map_err(StdinWriteError::Io)
}

/// A signal to deliver to a process tree (see [`signal_process_tree`]).
/// `Display` yields the schema name used by the `process` tool's `stop` action.
#[derive(Clone, Copy, strum::Display)]
#[strum(serialize_all = "snake_case")]
pub(crate) enum ProcessSignal {
    Terminate,
    Kill,
    Interrupt,
}

/// Send `signal` to a process and its whole descendant tree.
///
/// Unix: the child must be started with `process_group(0)`; the `kill`
/// syscall is used directly because some `kill` binaries (e.g. util-linux ≥
/// 2.42) misparse `-<pid>` and never deliver. Windows: `interrupt` has no
/// portable Ctrl+C equivalent and degrades to a graceful terminate; `kill`
/// also passes `/F`.
pub(crate) fn signal_process_tree(pid: u32, signal: ProcessSignal) {
    #[cfg(unix)]
    {
        let sig = match signal {
            ProcessSignal::Terminate => libc::SIGTERM,
            ProcessSignal::Kill => libc::SIGKILL,
            ProcessSignal::Interrupt => libc::SIGINT,
        };
        // SAFETY: sending a signal to the child's own process group is
        // exactly this helper's purpose.
        unsafe {
            libc::kill(-(pid as i32), sig);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut args = vec!["/T".to_string()];
        if matches!(signal, ProcessSignal::Kill) {
            args.push("/F".to_string());
        }
        args.extend(["/PID".to_string(), pid.to_string()]);
        let _ = std::process::Command::new("taskkill")
            .args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    }
}

/// Forcibly kill a process and its entire descendant tree.
pub(crate) fn kill_process_tree(pid: u32) {
    signal_process_tree(pid, ProcessSignal::Kill);
}

/// A spawned child plus the job object owning its whole tree.
pub(crate) struct TrackedChild {
    pub(crate) child: std::process::Child,
    /// `Some` only where the OS offers job objects (Windows).
    job: Option<Arc<ProcessJob>>,
}

impl TrackedChild {
    /// Wrap a child spawned elsewhere; tree termination falls back to the OS.
    pub(crate) fn plain(child: std::process::Child) -> Self {
        Self { child, job: None }
    }

    /// Spawn `cmd` into a fresh job, where the OS has one.
    pub(crate) fn spawn(cmd: &mut std::process::Command) -> std::io::Result<Self> {
        let job = ProcessJob::create();
        let child = cmd.spawn()?;
        if let Some(job) = job.as_ref() {
            job.try_assign(child.id());
        }
        Ok(Self { child, job })
    }

    /// Kill the child (its tree when `kill_tree`) and reap it.
    pub(crate) fn terminate(&mut self, kill_tree: bool) {
        if kill_tree {
            kill_process_tree(self.child.id());
        } else {
            let _ = self.child.kill();
        }
        // The job also catches descendants that tree enumeration missed.
        if let Some(job) = &self.job {
            job.terminate();
        }
        let _ = self.child.wait();
    }
}

/// One live process's parent and, on Linux, process-group ids.
struct LiveProcess {
    pid: u32,
    ppid: u32,
    pgrp: Option<u32>,
}

/// Collect `pid` and its descendants, following ppid links and, on Linux, the
/// managed process group so wrapper-spawned GUIs survive reparenting.
pub(crate) fn process_tree_pids(pid: u32) -> HashSet<u32> {
    tree_from_processes(pid, live_processes())
}

/// Expand `pid` into its process group plus all ppid descendants; split out for tests.
fn tree_from_processes(pid: u32, processes: Vec<LiveProcess>) -> HashSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut tree = HashSet::from([pid]);
    for process in processes {
        children.entry(process.ppid).or_default().push(process.pid);
        if process.pgrp == Some(pid) {
            tree.insert(process.pid);
        }
    }
    let mut stack: Vec<u32> = tree.iter().copied().collect();
    while let Some(current) = stack.pop() {
        for &child in children.get(&current).into_iter().flatten() {
            if tree.insert(child) {
                stack.push(child);
            }
        }
    }
    tree
}

/// Live process facts; systems without `/proc` can match only `pid` itself.
#[cfg(all(unix, not(target_os = "linux")))]
fn live_processes() -> Vec<LiveProcess> {
    Vec::new()
}

/// Live processes from `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
fn live_processes() -> Vec<LiveProcess> {
    let mut processes = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return processes;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat"))
            && let Some(process) = parse_stat(pid, &stat)
        {
            processes.push(process);
        }
    }
    processes
}

/// Parse one `/proc/<pid>/stat` line; `comm` may contain spaces and parentheses, so fields follow the last ')'.
#[cfg(target_os = "linux")]
fn parse_stat(pid: u32, stat: &str) -> Option<LiveProcess> {
    let mut fields = stat
        .rfind(')')
        .map(|close| stat[close + 1..].split_whitespace().skip(1))?;
    let ppid = fields.next()?.parse().ok()?;
    let pgrp = fields.next()?.parse().ok()?;
    Some(LiveProcess {
        pid,
        ppid,
        pgrp: Some(pgrp),
    })
}

/// Live processes via a ToolHelp snapshot.
#[cfg(windows)]
fn live_processes() -> Vec<LiveProcess> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut processes = Vec::new();
    // SAFETY: the snapshot is closed on every path and `dwSize` is initialized.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return processes;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                processes.push(LiveProcess {
                    pid: entry.th32ProcessID,
                    ppid: entry.th32ParentProcessID,
                    pgrp: None,
                });
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    processes
}

/// Start the child as a process-group leader (Unix) so its whole tree can be
/// killed on timeout, and suppress the console window (Windows).
pub(crate) fn detach_child(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

/// Whether an env var name is a secret that must not reach bash execution
/// (names ending in `API_KEY`, e.g. `OPENAI_API_KEY`).
pub(crate) fn is_secret_env_key(key: &str) -> bool {
    key.ends_with("API_KEY")
}

/// Whether an env var name is `PATH` — Windows env blocks spell it `Path`.
pub(crate) fn is_path_env_key(key: &str) -> bool {
    key == "PATH" || (cfg!(windows) && key.eq_ignore_ascii_case("PATH"))
}

/// Strip secrets from a child command's inherited env: every variable whose
/// name ends in `API_KEY`.
pub(crate) fn sanitize_child_env(cmd: &mut std::process::Command) {
    for key in std::env::vars().map(|(k, _)| k) {
        if is_secret_env_key(&key) {
            cmd.env_remove(&key);
        }
    }
}

/// Resolve a bare command name the way a shell searches `PATH` — Windows
/// `PATHEXT` shims (`npx` → `npx.cmd`), the executable bit on Unix — through
/// `path_lists` in order. An unmatched name comes back unchanged, so the OS
/// reports the failure.
pub(crate) fn resolve_command(name: &str, path_lists: &[String], cwd: &Path) -> PathBuf {
    path_lists
        .iter()
        .find_map(|paths| which::which_in(name, Some(paths.as_str()), cwd).ok())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// `PATH` lists a bare host command is resolved through: an explicit override
/// (a tool's own env) first, then the host process's own value, both native.
pub(crate) fn host_path_lists(override_path: Option<&str>) -> Vec<String> {
    let host = std::env::var("PATH").ok();
    [override_path, host.as_deref()]
        .into_iter()
        .flatten()
        .map(super::convert_path_list_to_native)
        .collect()
}

/// Convert an unnamed pipe end (`Sender` or `Recver`) to `std::process::Stdio`.
#[cfg(unix)]
pub(crate) fn pipe_to_stdio<E: Into<std::os::unix::io::OwnedFd>>(end: E) -> std::process::Stdio {
    std::process::Stdio::from(end.into())
}

/// Convert an unnamed pipe end (`Sender` or `Recver`) to `std::process::Stdio`.
#[cfg(windows)]
pub(crate) fn pipe_to_stdio<E: Into<std::os::windows::io::OwnedHandle>>(
    end: E,
) -> std::process::Stdio {
    std::process::Stdio::from(end.into())
}

/// Set a pipe half to non-blocking mode.
///
/// No-op on Windows: `PIPE_NOWAIT` fails on read handles and is undefined on
/// write ends. Reads poll via [`peek_pipe_available`] instead, and a blocking
/// `WriteFile` errors once the read end closes, so the feeder cannot hang.
#[cfg(unix)]
pub(crate) fn set_pipe_nonblocking<E: interprocess::os::unix::unnamed_pipe::UnnamedPipeExt>(
    end: &E,
) -> Result<(), String> {
    end.set_nonblocking(true)
        .map_err(|e| format!("Failed to set non-blocking mode: {e}"))
}

/// Set any fd-carrying object (e.g. a `ChildStdin`) to non-blocking mode so
/// bounded writers poll instead of hanging on a full pipe. No-op stub on
/// Windows: cancellation there goes through the abandoned-write path instead.
#[cfg(unix)]
pub(crate) fn set_raw_fd_nonblocking<F: std::os::unix::io::AsRawFd>(f: &F) -> Result<(), String> {
    // SAFETY: the fd is live and owned by `f`; F_GETFL/F_SETFL only adjust status flags.
    unsafe {
        let fd = f.as_raw_fd();
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(format!(
                "Failed to set non-blocking mode: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn set_raw_fd_nonblocking<F>(_f: &F) -> Result<(), String> {
    Ok(())
}

/// Set a pipe half to non-blocking mode; no-op on Windows.
#[cfg(windows)]
pub(crate) fn set_pipe_nonblocking<E>(end: &E) -> Result<(), String> {
    let _ = end;
    Ok(())
}

/// Bytes currently buffered on a pipe read handle, or `None` when the peek
/// failed (broken pipe = EOF). Uses `PeekNamedPipe`, which needs only
/// `GENERIC_READ` — unlike `SetNamedPipeHandleState`.
#[cfg(windows)]
pub(crate) fn peek_pipe_available(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u32> {
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    let mut bytes_avail = 0u32;
    // SAFETY: `handle` is a live pipe read end; the out-pointers are valid.
    let ok = unsafe {
        PeekNamedPipe(
            handle,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut bytes_avail,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    Some(bytes_avail)
}

/// Map an `ExitStatus` to a bash-style exit code (`128 + signal` for signal
/// death). Falls back to -1 when neither is available.
pub(crate) fn exit_code_of(status: &std::process::ExitStatus) -> i32 {
    exit_code_of_impl(status, false)
}

/// Like [`exit_code_of`], but for MSYS/Cygwin statuses also decodes signal
/// death encoded as `code == signal << 8` (SIGTERM → 3840 → 143). This form
/// collides with native exit codes that are multiples of 256, so it must only
/// be used for output of a real MSYS/Cygwin `bash`, never native commands.
fn exit_code_of_impl(status: &std::process::ExitStatus, msys: bool) -> i32 {
    if let Some(code) = status.code() {
        // `code()` is ≤ 255 on Unix, so the `sig << 8` form can't occur there.
        if msys {
            let sig = code >> 8;
            if (1..=64).contains(&sig) && sig << 8 == code {
                return 128 + sig;
            }
        }
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    -1
}

/// Combine and truncate stdout/stderr, decoded with `encoding` as plain text;
/// `fallback` decodes invalid UTF-8 from native console tools.
/// Pass `msys = true` only for a real MSYS/Cygwin `bash`.
pub(crate) fn format_command_output(
    output: &std::process::Output,
    msys: bool,
    encoding: &'static encoding_rs::Encoding,
    fallback: Option<&'static encoding_rs::Encoding>,
) -> String {
    let stdout = decode_plain_with_fallback(&output.stdout, encoding, fallback);
    let stderr = decode_plain_with_fallback(&output.stderr, encoding, fallback);
    truncate_output(combine_output(
        &stdout,
        &stderr,
        exit_code_of_impl(&output.status, msys),
    ))
}

/// Combine stdout, `STDERR:`-prefixed stderr, and a non-zero exit code into
/// one untruncated string. Shared by the real-bash and bashkit paths.
pub(crate) fn combine_output(stdout: &str, stderr: &str, exit_code: i32) -> String {
    let mut result = String::new();
    if !stdout.is_empty() {
        result.push_str(stdout);
    }
    if !stderr.is_empty() {
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str("STDERR:\n");
        result.push_str(stderr);
    }
    if exit_code != 0 {
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(&format!("Exit code: {exit_code}"));
    }
    result
}

/// True when `e` means "no data available right now" (`WouldBlock`).
pub(crate) fn is_would_block(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock
}
