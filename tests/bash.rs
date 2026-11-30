//! Tests for the `bash` tool: the bashkit in-process interpreter route and
//! its `bash -c` fallback.

mod common;

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

use common::{TempDir, crabot_workspace, run_tool, test_runtime};
use tokio_util::sync::CancellationToken;

use crabot::tools::{
    ToolOutput, ToolRegistry, await_tool, convert_path_to_unix_style, tmp_host_dir,
};

// ── helpers ─────────────────────────────────────────────────

/// Normalize Git Bash's POSIX-style PATH to Windows form (once per process) so
/// children like `bash`, `cargo`, and `git` resolve under `CreateProcess`.
#[cfg(windows)]
fn fix_test_path() {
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
fn fix_test_path() {}

/// Drive root of `path` and its lowercase VFS letter (`D:\` → (`D:\`, `d`)).
#[cfg(windows)]
fn drive_root_of(path: &Path) -> (PathBuf, char) {
    let std::path::Component::Prefix(prefix) = path.components().next().unwrap() else {
        panic!("no drive prefix: {}", path.display());
    };
    let (std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d)) = prefix.kind() else {
        panic!("no disk prefix: {}", path.display());
    };
    let mut root = PathBuf::from(prefix.as_os_str());
    root.push("\\");
    (root, (d as char).to_ascii_lowercase())
}

/// Probe file in the drive root of `path`: host path + VFS path (`/d/name`).
#[cfg(windows)]
fn drive_probe(path: &Path, name: &str) -> (PathBuf, String) {
    let (root, letter) = drive_root_of(path);
    (root.join(name), format!("/{letter}/{name}"))
}

/// Registered bash tool plus the JSON args for `command`.
fn bash_tool(
    command: &str,
    timeout_ms: Option<u64>,
) -> (crabot::tools::ToolRef, serde_json::Value) {
    fix_test_path();
    let registry = ToolRegistry::new();
    let bash = registry.find_tool("bash").expect("bash tool registered");
    let mut args = serde_json::json!({ "command": command });
    if let Some(ms) = timeout_ms {
        args["timeout"] = serde_json::json!(ms);
    }
    (bash, args)
}

/// Run the `bash` tool exactly like the agent loop: blocking thread + runtime.
fn run_bash(command: &str, workspace: &Path, timeout_ms: Option<u64>) -> Result<String, String> {
    run_bash_with_cancel(command, workspace, timeout_ms, CancellationToken::new())
}

/// Like [`run_bash`], with a caller-controlled cancel token.
fn run_bash_with_cancel(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    cancel: CancellationToken,
) -> Result<String, String> {
    let (bash, args) = bash_tool(command, timeout_ms);
    run_tool(bash, args, workspace, cancel)
}

/// Like [`run_bash`] but streaming the command's output through
/// `execute_with_outputs`, forwarding capped chunks to `tx` as they are produced.
fn run_bash_streaming(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    tx: std::sync::mpsc::Sender<String>,
) -> Result<String, String> {
    run_bash_streaming_with_cancel(command, workspace, timeout_ms, CancellationToken::new(), tx)
}

/// Like [`run_bash_streaming`] with a caller-controlled cancel token.
fn run_bash_streaming_with_cancel(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    cancel: CancellationToken,
    tx: std::sync::mpsc::Sender<String>,
) -> Result<String, String> {
    run_bash_tracked(command, workspace, timeout_ms, cancel, Some(tx)).result
}

/// Run `bash` like the agent loop, reporting the workspace files the VFS touched.
fn run_bash_with_files(command: &str, workspace: &Path) -> ToolOutput {
    run_bash_tracked(command, workspace, None, CancellationToken::new(), None)
}

/// Run `bash` through `execute_with_outputs` on a blocking thread, capping
/// live output to `tx` and keeping the workspace file report.
fn run_bash_tracked(
    command: &str,
    workspace: &Path,
    timeout_ms: Option<u64>,
    cancel: CancellationToken,
    tx: Option<std::sync::mpsc::Sender<String>>,
) -> ToolOutput {
    let (bash, args) = bash_tool(command, timeout_ms);
    let workspace = workspace.to_path_buf();
    // Same live-output cap as the UI path (`llm::tool_call::call_tool_streaming`).
    let sink = tx.map(|tx| {
        crabot::tools::capping_sink(move |out| {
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

/// Spawn `run_bash_streaming` on a thread; returns its handle and the chunk receiver.
fn spawn_stream(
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
    let handle =
        std::thread::spawn(move || run_bash_streaming(&command, &workspace, timeout_ms, tx));
    (handle, rx)
}

/// Run a streaming command to completion, collecting all chunks.
fn stream_and_collect(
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

/// True when a host executable of `name` is resolvable (git-bash/Unix).
fn host_command_exists(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Assert `result` has at least `n` lines of 40-char hex SHA-1 (git hash-object).
fn assert_sha_lines(result: &str, n: usize) {
    let shas: Vec<&str> = result.lines().collect();
    assert!(shas.len() >= n, "unexpected: {result}");
    assert!(
        shas.iter()
            .all(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())),
        "unexpected: {result}"
    );
}

/// Write `name` into `dir` as a `.cmd` launcher (Windows) or an executable
/// shebang script (Unix) running `body`; returns its file name.
fn write_command(dir: &Path, name: &str, body: &str) -> String {
    #[cfg(windows)]
    let (file, script) = (format!("{name}.cmd"), format!("@echo off\n{body}\r\n"));
    #[cfg(unix)]
    let (file, script) = (name.to_string(), format!("#!/bin/sh\n{body}\n"));
    fs::write(dir.join(&file), script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join(&file), fs::Permissions::from_mode(0o755)).unwrap();
    }
    file
}

/// Write a `name` shim into `dir` that echoes `message`; returns its file name.
fn write_shim(dir: &Path, name: &str, message: &str) -> String {
    write_command(dir, name, &format!("echo {message}"))
}

/// `export PATH=…` putting `dirs` (VFS spelling) in front of `$PATH`.
/// Quoted whole: a mixed-quote operand (`'/dir':$PATH`) falls back to real bash,
/// where the interpreter's own `which`/`type` no longer answer.
fn prepend_path(dirs: &[&Path]) -> String {
    let dirs: Vec<String> = dirs
        .iter()
        .map(|dir| crabot::tools::convert_path_to_unix_style(dir))
        .collect();
    format!("export PATH=\"{}:$PATH\"", dirs.join(":"))
}

// ── bashkit syntax features ─────────────────────────────────

/// `cargo --version && git --version` — external-command bridge + `&&` list.
#[test]
fn bashkit_external_bridge_and_list() {
    let result = run_bash(
        "cargo --version && git --version",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("cargo "), "unexpected: {result}");
    assert!(result.contains("git version"), "unexpected: {result}");
}

/// `if cargo --version; then echo ok; fi` — exit code drives control flow.
#[test]
fn bashkit_if_control_flow() {
    let result = run_bash(
        "if cargo --version; then echo ok; fi",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("ok"), "unexpected: {result}");
}

// ── python (host interpreter, or the embedded sandbox) ───────

/// Host Python, or the embedded sandbox when the `python` feature is on.
fn python_available() -> bool {
    host_command_exists("python") || cfg!(feature = "python")
}

/// `python` runs the host interpreter, or the embedded sandbox.
#[test]
fn bashkit_python_builtin() {
    if !python_available() {
        return;
    }
    let result = run_bash("python -c 'print(1 + 2)'", &crabot_workspace(), None).unwrap();
    assert!(result.contains("3"), "unexpected: {result}");
}

/// `python3 --version` reports whichever interpreter is in use; a lone `python`
/// without `python3` fails like real bash.
#[test]
fn bashkit_python3_version() {
    let result = run_bash("python3 --version", &crabot_workspace(), None).unwrap();
    match (
        host_command_exists("python"),
        host_command_exists("python3"),
    ) {
        (_, true) => assert!(result.contains("Python "), "unexpected: {result}"),
        // No host interpreter: the embedded sandbox answers when compiled in.
        (false, false) => assert_eq!(
            result.contains("Python "),
            cfg!(feature = "python"),
            "unexpected: {result}"
        ),
        (true, false) => assert!(!result.contains("Python "), "unexpected: {result}"),
    }
}

/// Python file I/O reaches the workspace in both modes (host cwd vs the
/// sandbox's VFS-bridged `open()`); `rb` keeps the assertion locale-independent.
#[test]
fn bashkit_python_vfs_open() {
    if !python_available() {
        return;
    }
    let result = run_bash(
        "python -c \"print(open('README.md', 'rb').readline().strip())\"",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("Crabot"), "unexpected: {result}");
}

/// Python output must arrive in live chunks in both modes: pipe drains for
/// the host interpreter, the interpreter callback for the embedded sandbox.
#[test]
fn bashkit_python_streaming() {
    if !python_available() {
        return;
    }
    let (result, chunks) = stream_and_collect(
        "python -c 'for i in range(3): print(i)'",
        &crabot_workspace(),
        None,
    );
    result.unwrap();
    let joined = chunks.concat();
    assert!(
        joined.contains("0") && joined.contains("1") && joined.contains("2"),
        "unexpected: {joined}"
    );
}

// ── bashkit syntax features ─────────────────────────────────

/// Heredoc + `$(...)` command substitution — full syntax through bashkit.
#[test]
fn bashkit_heredoc_and_substitution() {
    let result = run_bash(
        "cat <<'EOF'\nhello heredoc\nEOF\necho \"cargo: $(cargo --version)\"",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("hello heredoc"), "unexpected: {result}");
    assert!(result.contains("cargo: cargo "), "unexpected: {result}");
}

/// `cargo --version 2>&1 | tail -1` — pipeline + stderr redirect.
#[test]
fn bashkit_pipe_and_stderr_redirect() {
    // git's usage output goes to stderr; 2>&1 merges it into the pipe.
    let full = run_bash(
        "LC_ALL=C git status --definitely-not-a-flag 2>&1",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(full.contains("usage: git status"), "unexpected: {full}");

    // Keep exactly the last two lines, minus the "Exit code: N" trailer.
    let body = full
        .rsplit_once("\nExit code: ")
        .map(|(head, _)| head)
        .unwrap_or(&full);
    let mut expected: Vec<&str> = body.lines().rev().take(2).collect();
    expected.reverse();
    let tail = run_bash(
        "LC_ALL=C git status --definitely-not-a-flag 2>&1 | tail -2",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(
        tail.lines().collect::<Vec<_>>(),
        expected,
        "unexpected: {tail}"
    );
}

/// Pipeline stdin reaches the host command (`echo x | git hash-object --stdin`).
#[test]
fn bashkit_host_stdin_pipe() {
    let result = run_bash(
        "echo hello stdin | git hash-object --stdin",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    // 40-hex sha1 of "hello stdin\n" (computed via `git hash-object --stdin`)
    assert!(
        result.trim() == "be898d232ab8a1d6a4f526cce1728fa15f46d81d",
        "unexpected sha: {result}"
    );
}

// ── real filesystem writes ──────────────────────────────────

/// `echo > file` and `cp` must write through to the REAL host filesystem.
#[test]
fn bashkit_real_file_writes() {
    let tmp = TempDir::new("bash_writes").unwrap();
    let result = run_bash(
        "echo hello > write_test.txt && mkdir sub && cp write_test.txt sub/copy.txt",
        &tmp.path,
        None,
    )
    .unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    let written = fs::read_to_string(tmp.join("write_test.txt")).unwrap();
    assert_eq!(written, "hello\n");
    let copied = fs::read_to_string(tmp.join("sub/copy.txt")).unwrap();
    assert_eq!(copied, "hello\n");
}

// ── read-only root enforcement ──────────────────────────────

/// Writes outside the workspace, home, and `/tmp` mounts must FAIL with a
/// readonly error — never fake-succeed into a throwaway overlay.
#[test]
fn bashkit_readonly_zone_write_fails() {
    let tmp = TempDir::new("bash_ro_write").unwrap();
    #[cfg(unix)]
    let probe_vfs = "/crabot_ro_probe.txt";
    #[cfg(windows)]
    let probe_vfs = drive_probe(&tmp.path, "crabot_ro_probe.txt").1;
    let result = run_bash(&format!("echo hello > {probe_vfs}"), &tmp.path, None).unwrap();
    assert!(
        result.contains("readonly"),
        "expected readonly error, got: {result}"
    );
    assert!(result.contains("Exit code:"), "unexpected: {result}");
}

/// `rm` on an EXISTING host file in the readonly zone fails (readonly error)
/// and the host file survives — no whiteout swallowing.
#[test]
fn bashkit_readonly_zone_rm_fails() {
    // Probe outside the writable mounts: `/var/tmp` on Unix, the
    // workspace's drive root on Windows (via its drive-letter mount).
    let name = format!("crabot_ro_probe_{}", std::process::id());
    #[cfg(unix)]
    let (probe_host, probe_vfs) = (
        Path::new("/var/tmp").join(&name),
        format!("/var/tmp/{name}"),
    );
    #[cfg(windows)]
    let (probe_host, probe_vfs) = drive_probe(&crabot_workspace(), &name);

    // Create the host file directly; skip if this dir isn't writable by us.
    if fs::write(&probe_host, b"probe").is_err() {
        return;
    }
    let result = run_bash(&format!("rm {probe_vfs}"), &crabot_workspace(), None).unwrap();
    assert!(
        result.contains("readonly"),
        "expected readonly error, got: {result}"
    );
    assert!(result.contains("Exit code:"), "unexpected: {result}");
    // The host file must survive the failed `rm`.
    assert_eq!(fs::read_to_string(&probe_host).unwrap(), "probe");
    let _ = fs::remove_file(&probe_host);
}

// ── file access report ──────────────────────────────────────

/// Printed files and mutations are reported with workspace-relative paths;
/// a copy reports only its target.
#[test]
fn bashkit_reports_workspace_file_changes() {
    let tmp = TempDir::new("bash_access").unwrap();
    tmp.write("read.txt", b"hello\n").unwrap();
    tmp.write("src.txt", b"source\n").unwrap();

    let ToolOutput { result, files, .. } = run_bash_with_files(
        "cat read.txt; printf new > written.txt; cp src.txt copied.txt; \
         mv copied.txt moved.txt; rm moved.txt",
        &tmp.path,
    );
    let text = result.expect("bash");
    assert!(text.contains("hello"), "unexpected: {text}");
    assert_eq!(files.read, ["read.txt"], "read report: {files:?}");
    for expected in ["written.txt", "copied.txt", "moved.txt"] {
        assert!(
            files.modified.iter().any(|p| p == expected),
            "{expected} missing from {files:?}"
        );
    }
    assert!(
        !files.modified.iter().any(|p| p == "src.txt"),
        "copy source listed: {files:?}"
    );
}

/// Content commands report their files once; copies, scans, dynamic arguments,
/// globs, missing files, and paths outside the workspace stay out.
#[test]
fn bashkit_access_reports_only_printed_files() {
    let tmp = TempDir::new("bash_access_filter").unwrap();
    tmp.write("src.txt", b"source\n").unwrap();
    tmp.write("read.txt", b"hello\n").unwrap();
    let outside = TempDir::new("bash_access_outside").unwrap();
    outside.write("secret.txt", b"secret\n").unwrap();
    let name = outside
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();

    let command = format!(
        "head -n 1 read.txt; tail read.txt; cat read.txt; less read.txt; \
         cp src.txt copied.txt; wc -l src.txt; grep source src.txt; \
         f=src.txt; cat $f; cat missing.txt; cat /tmp/{name}/secret.txt; cat *.txt"
    );
    let ToolOutput { result, files, .. } = run_bash_with_files(&command, &tmp.path);
    let text = result.expect("bash");
    assert!(text.contains("hello"), "unexpected: {text}");
    assert_eq!(files.read, ["read.txt"], "read report: {files:?}");
    assert_eq!(files.modified, ["copied.txt"], "modified report: {files:?}");
}

/// `sed` reports a printed file once; its script, `-i` targets, and dynamic arguments stay out.
#[test]
fn bashkit_access_reports_sed_printed_files() {
    let tmp = TempDir::new("bash_access_sed").unwrap();
    tmp.write("read.txt", b"hello\n").unwrap();
    tmp.write("edited.txt", b"hello\n").unwrap();
    tmp.write("dynamic.txt", b"hello\n").unwrap();

    let command = "sed -n '1p' read.txt; sed --expression='1p' read.txt; \
                   sed -i 's/hello/bye/' edited.txt; \
                   f=dynamic.txt; sed -n '1p' \"$f\"";
    let ToolOutput { result, files, .. } = run_bash_with_files(command, &tmp.path);

    let text = result.expect("bash");
    assert!(text.contains("hello"), "unexpected: {text}");
    assert_eq!(files.read, ["read.txt"], "read report: {files:?}");
    assert!(
        files.modified.iter().any(|p| p == "edited.txt"),
        "in-place target missing: {files:?}"
    );
}

/// Every literal `sed` form that prints a file reports it; an unknown option stays untracked.
#[test]
fn bashkit_access_reports_sed_option_forms() {
    let tmp = TempDir::new("bash_access_sed_options").unwrap();
    tmp.write("script.sed", b"s/hello/bye/\n").unwrap();
    for name in [
        "plain.txt",
        "expr.txt",
        "attached.txt",
        "script.txt",
        "dashdash.txt",
        "length.txt",
        "long-length.txt",
        "null.txt",
        "unknown.txt",
    ] {
        tmp.write(name, b"hello\n").unwrap();
    }

    let command = "sed -n '1p' plain.txt; sed -e '1p' expr.txt; \
                   sed -ne1p attached.txt; sed -f script.sed script.txt; \
                   sed -n -- '1p' dashdash.txt; sed -l 80 -n '1p' length.txt; \
                   sed --line-length=80 -n '1p' long-length.txt; \
                   sed --zero-terminated -n '1p' null.txt; \
                   sed --bogus -n '1p' unknown.txt";
    let ToolOutput { result, files, .. } = run_bash_with_files(command, &tmp.path);

    let text = result.expect("bash");
    assert!(text.contains("hello"), "unexpected: {text}");
    assert_eq!(
        files.read,
        [
            "plain.txt",
            "expr.txt",
            "attached.txt",
            "script.txt",
            "dashdash.txt",
            "length.txt",
            "long-length.txt",
            "null.txt",
        ],
        "read report: {files:?}"
    );
}

/// `.gitignore` no longer filters the report: a file the model `cat`ed is
/// listed, and writes stay listed.
#[test]
fn bashkit_access_keeps_git_ignored_files() {
    let tmp = TempDir::new("bash_access_ignored").unwrap();
    tmp.write(".gitignore", b"generated/\n").unwrap();
    tmp.write("generated/a.rs", b"generated\n").unwrap();

    let ToolOutput { result, files, .. } =
        run_bash_with_files("cat generated/a.rs; printf x > generated/b.rs", &tmp.path);
    let text = result.expect("bash");
    assert!(text.contains("generated"), "unexpected: {text}");
    assert_eq!(files.read, ["generated/a.rs"], "read report: {files:?}");
    assert_eq!(
        files.modified,
        ["generated/b.rs"],
        "modified report: {files:?}"
    );
}

// ── protected workspace metadata ────────────────────────────

/// Temp workspace with both protected trees populated.
fn protected_workspace(prefix: &str) -> TempDir {
    let tmp = TempDir::new(prefix).unwrap();
    tmp.write(".git/config", b"[core]\n").unwrap();
    tmp.write(".agent/sessions/keep.jsonl", b"keep\n").unwrap();
    tmp
}

/// `.git` and `.agent/sessions` are protected from shell builtins and redirects
/// by a path policy above every real mount, not by read-only sub-mounts.
#[test]
fn bashkit_protected_workspace_paths_are_readonly() {
    let tmp = protected_workspace("bash_protected");

    let result = run_bash(
        "cat .git/config; cat .agent/sessions/keep.jsonl",
        &tmp.path,
        None,
    )
    .unwrap();
    assert!(result.contains("[core]"), "unexpected: {result}");
    assert!(result.contains("keep"), "unexpected: {result}");

    for command in [
        "rm -r .git",
        "rm -r .agent/sessions",
        "printf x > .git/config",
        "echo x >> .git/config",
        "cp .git/config .git/config.bak",
        "touch .agent/sessions/new.jsonl",
        "cd .git && rm config",
    ] {
        let result = run_bash(command, &tmp.path, None).unwrap();
        assert!(
            result.contains("read-only"),
            "{command} unexpectedly succeeded: {result}"
        );
    }

    // `rm -f` swallows remove errors; the host files must still survive.
    let result = run_bash("rm -rf .git .agent/sessions", &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    assert!(tmp.join(".git/config").exists());
    assert!(tmp.join(".agent/sessions/keep.jsonl").exists());
}

/// A worktree `.git` file stays readable and protected, and a missing sessions
/// dir does not disable the policy (it is path-based, not mount-based).
#[test]
fn bashkit_protected_paths_need_no_metadata_dirs() {
    let tmp = TempDir::new("bash_protected_skip").unwrap();
    tmp.write(".git", b"gitdir: ../actual.git\n").unwrap();

    let result = run_bash("cat .git && echo ok", &tmp.path, None).unwrap();
    assert!(result.contains("gitdir:"), "unexpected: {result}");
    assert!(result.contains("ok"), "unexpected: {result}");
    assert!(!result.contains("Exit code"), "unexpected: {result}");

    let result = run_bash("printf x > .git", &tmp.path, None).unwrap();
    assert!(result.contains("read-only"), "unexpected: {result}");
    assert_eq!(
        fs::read_to_string(tmp.join(".git")).unwrap(),
        "gitdir: ../actual.git\n",
        "unexpected: {result}"
    );
}

/// Parent-directory deletes and moves cannot reach protected files through the
/// writable workspace mount.
#[test]
fn bashkit_protected_paths_survive_parent_ops() {
    for command in [
        "rm -rf .agent",
        "rm -rf .",
        "rm -rf .agent/sessions/..",
        "mv .agent .agent-old",
        "mv .git .git-old",
    ] {
        let tmp = protected_workspace("bash_protected_parent");

        // `; echo` proves the script actually ran rather than being rejected
        // before execution, which would also leave the files untouched.
        let script = format!("{command}; echo policy-probe-done");
        let result = run_bash(&script, &tmp.path, None).unwrap();
        assert!(
            result.contains("policy-probe-done"),
            "{command} did not run: {result}"
        );
        assert!(
            tmp.join(".git/config").exists(),
            "{command} removed .git/config: {result}"
        );
        assert!(
            tmp.join(".agent/sessions/keep.jsonl").exists(),
            "{command} removed the session: {result}"
        );
    }
}

/// The policy compares host paths, so an alternative VFS spelling of the same
/// directory (`/tmp/<workspace>` via the shared tmp mount) is protected too.
#[test]
fn bashkit_protected_paths_cover_other_mount_spellings() {
    let tmp = TempDir::new("bash_protected_spelling").unwrap();
    tmp.write(".git/config", b"[core]\n").unwrap();
    let name = tmp.path.file_name().unwrap().to_string_lossy();
    let command = format!("printf x > /tmp/{name}/.git/config");

    let result = run_bash(&command, &tmp.path, None).unwrap();
    assert!(result.contains("read-only"), "unexpected: {result}");
    assert_eq!(
        fs::read_to_string(tmp.join(".git/config")).unwrap(),
        "[core]\n",
        "unexpected: {result}"
    );
}

/// A protected directory created mid-script is already covered: no TOCTOU from
/// probing whether the directory exists at mount time.
#[test]
fn bashkit_protected_paths_cover_new_dirs() {
    let tmp = TempDir::new("bash_protected_new").unwrap();
    let command = "mkdir -p .agent/sessions && printf x > .agent/sessions/new.jsonl";

    let result = run_bash(command, &tmp.path, None).unwrap();
    assert!(result.contains("read-only"), "unexpected: {result}");
    assert!(
        !tmp.join(".agent/sessions/new.jsonl").exists(),
        "unexpected: {result}"
    );
}

/// The checks shared by the parent symlink/junction tests: reads pass, writes
/// and removes through `link` are refused, and the host tree survives.
#[cfg(any(unix, windows))]
fn assert_parent_link_protected(tmp: &TempDir) {
    let reads = run_bash("cat link/sessions/keep.jsonl", &tmp.path, None).unwrap();
    assert!(reads.contains("keep"), "unexpected: {reads}");

    // `rm -f` swallows the refusal; the host tree must survive.
    let result = run_bash("rm -rf link/sessions", &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    assert!(tmp.join(".agent/sessions/keep.jsonl").exists());

    for command in [
        "printf x > link/sessions/evil.jsonl",
        "mv link/sessions stolen",
    ] {
        let result = run_bash(command, &tmp.path, None).unwrap();
        assert!(
            result.contains("read-only"),
            "{command} unexpectedly succeeded: {result}"
        );
        assert!(tmp.join(".agent/sessions/keep.jsonl").exists());
        assert!(!tmp.join(".agent/sessions/evil.jsonl").exists());
        assert!(!tmp.join("stolen").exists());
    }
}

/// A symlinked parent must not smuggle a delete, write, or move into a
/// protected directory; `RealFs` follows the host link on its own.
#[cfg(unix)]
#[test]
fn bashkit_protected_paths_cover_parent_symlinks() {
    let tmp = TempDir::new("bash_protected_parent_link").unwrap();
    tmp.write(".agent/sessions/keep.jsonl", b"keep\n").unwrap();
    std::os::unix::fs::symlink(".agent", tmp.join("link")).unwrap();

    assert_parent_link_protected(&tmp);

    // Unlinking the link itself is fine; it never touched the target.
    let result = run_bash("rm link", &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    assert!(tmp.join(".agent/sessions/keep.jsonl").exists());
}

/// Windows: a directory junction is the host-side equivalent of a symlinked
/// parent, and `RealFs` follows it the same way.
#[cfg(windows)]
#[test]
fn bashkit_protected_paths_cover_parent_junctions() {
    let tmp = TempDir::new("bash_protected_parent_junction").unwrap();
    tmp.write(".agent/sessions/keep.jsonl", b"keep\n").unwrap();
    let link = tmp.join("link");
    let created = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(tmp.join(".agent"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !created {
        return; // junction creation is unavailable in this environment
    }

    assert_parent_link_protected(&tmp);
    let _ = fs::remove_dir(&link);
}

/// Replacing `.agent` before the app owns it would pre-create
/// `.agent/sessions`, so ancestor targets are refused too.
#[test]
fn bashkit_protected_paths_reject_ancestor_creation() {
    let tmp = TempDir::new("bash_protected_ancestor").unwrap();
    tmp.write("file", b"data\n").unwrap();
    tmp.mkdir("evil/sessions").unwrap();

    for command in [
        "printf pwn > .agent",
        "mkdir .agent",
        "cp file .agent",
        "mv evil .agent",
    ] {
        let result = run_bash(command, &tmp.path, None).unwrap();
        assert!(
            result.contains("read-only"),
            "{command} unexpectedly succeeded: {result}"
        );
        assert!(
            !tmp.join(".agent").exists(),
            "{command} created .agent: {result}"
        );
    }
}

/// Moves and copies into the protected paths are refused before the backend
/// sees them, as are moves out of them.
#[test]
fn bashkit_protected_paths_reject_metadata_targets() {
    let tmp = protected_workspace("bash_protected_targets");
    tmp.write("src.txt", b"data\n").unwrap();
    tmp.mkdir("sub").unwrap();

    for command in [
        "mv sub .git/sub",
        "cp src.txt .git/src.txt",
        "mv .agent/sessions stolen",
        "mv .git/config stolen-config",
    ] {
        let result = run_bash(command, &tmp.path, None).unwrap();
        assert!(
            result.contains("read-only"),
            "{command} unexpectedly succeeded: {result}"
        );
    }

    assert!(tmp.join(".git/config").exists());
    assert!(tmp.join(".agent/sessions/keep.jsonl").exists());
    assert!(tmp.join("sub").exists());
    assert!(!tmp.join("stolen").exists());
    assert!(!tmp.join("stolen-config").exists());
}

/// Windows: VFS paths are case-sensitive but the host filesystem is not.
#[cfg(windows)]
#[test]
fn bashkit_protected_paths_ignore_case() {
    let tmp = TempDir::new("bash_protected_case").unwrap();
    tmp.write(".git/config", b"[core]\n").unwrap();

    let result = run_bash("printf x > .GIT/config", &tmp.path, None).unwrap();
    assert_eq!(
        fs::read_to_string(tmp.join(".git/config")).unwrap(),
        "[core]\n",
        "unexpected: {result}"
    );
}

/// `FollowFs` follows a link in the final component before the write lands;
/// on Windows the VFS stores symlinks as files, so the junction test covers
/// the host-side path instead.
#[cfg(unix)]
#[test]
fn bashkit_protected_paths_cover_symlink_writes() {
    let tmp = TempDir::new("bash_protected_link").unwrap();
    tmp.write(".git/config", b"[core]\n").unwrap();
    let command = "ln -s .git/config link && printf x > link";

    let result = run_bash(command, &tmp.path, None).unwrap();
    assert!(
        fs::symlink_metadata(tmp.join("link")).is_ok(),
        "symlink was not created: {result}"
    );
    assert_eq!(
        fs::read_to_string(tmp.join(".git/config")).unwrap(),
        "[core]\n",
        "unexpected: {result}"
    );
}

/// Ordinary workspace writes, copies, and removes are unaffected.
#[test]
fn bashkit_protected_paths_allow_normal_writes() {
    let tmp = TempDir::new("bash_protected_normal").unwrap();
    tmp.write(".git/config", b"[core]\n").unwrap();
    let command = "mkdir sub && echo hello > sub/a.txt && cp sub/a.txt . && rm sub/a.txt";

    let result = run_bash(command, &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    assert_eq!(
        fs::read_to_string(tmp.join("a.txt")).unwrap(),
        "hello\n",
        "unexpected: {result}"
    );
}

/// `git` is a bridged host command; it bypasses the VFS by design and can still
/// write `.git`. The policy is not a sandbox boundary for host commands.
#[test]
fn bashkit_host_git_still_writes_git_dir() {
    fix_test_path();
    if !host_command_exists("git") {
        return;
    }
    let tmp = TempDir::new("bash_git_rw").unwrap();
    tmp.write("tracked.txt", b"tracked\n").unwrap();

    for command in ["git init -q", "git add tracked.txt"] {
        let result = run_bash(command, &tmp.path, None).unwrap();
        assert!(!result.contains("Exit code"), "{command} failed: {result}");
    }
    assert!(tmp.join(".git/index").exists());
}

/// Windows: the drive root is also readable at its drive-letter VFS path
/// (`/d/...` for `D:\`), consistent with the workspace's own VFS form.
/// Read-only enforcement there is covered by the readonly tests above.
#[cfg(windows)]
#[test]
fn bashkit_windows_drive_root_mounted_at_drive_letter() {
    let name = format!("crabot_drive_probe_{}", std::process::id());
    let (probe_host, probe_vfs) = drive_probe(&crabot_workspace(), &name);
    // Create the host file directly; skip if the drive root isn't writable.
    if fs::write(&probe_host, b"probe").is_err() {
        return;
    }
    let result = run_bash(&format!("cat {probe_vfs}"), &crabot_workspace(), None).unwrap();
    assert!(result.contains("probe"), "unexpected: {result}");
    let _ = fs::remove_file(&probe_host);
}

/// Windows: every present drive (not just the workspace's) is readable at
/// its drive-letter VFS path (`/c`, `/d`, …). Drives bashkit cannot open
/// (empty card readers, stale network shares) are skipped the same way by
/// both the test and the mount table, so only canonicalizable drives assert.
#[cfg(windows)]
#[test]
fn bashkit_windows_all_drives_mounted_at_drive_letters() {
    let mut asserted = 0;
    for letter in 'A'..='Z' {
        if std::fs::canonicalize(format!("{letter}:\\")).is_err() {
            continue; // no media — bashkit skips this drive too
        }
        asserted += 1;
        let vfs = format!("/{}", letter.to_ascii_lowercase());
        let result = run_bash(&format!("ls {vfs}"), &crabot_workspace(), None).unwrap();
        assert!(!result.contains("Exit code:"), "ls {vfs} failed: {result}");
    }
    assert!(asserted > 0, "no readable drives on this host");
}

/// `/tmp` is a real read-write mount: writes persist to the shared tmp dir
/// ([`tmp_host_dir`]), visible to later host commands.
#[test]
fn bashkit_tmp_mount_writes_to_real_dir() {
    let tmp = TempDir::new("bash_tmp").unwrap();
    let probe = format!("crabot_tmp_probe_{}", std::process::id());
    let result = run_bash(&format!("echo hello > /tmp/{probe}"), &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
    let host = tmp_host_dir().join(&probe);
    assert_eq!(fs::read_to_string(&host).unwrap(), "hello\n");
    let _ = fs::remove_file(&host);
}

/// Regression: the `read` tool resolves `/tmp` to the same host dir
/// ([`tmp_host_dir`]) as the `bash` tool's mount, so bash-written `/tmp/...`
/// files are readable by the file tools. Windows-only: on Unix the file
/// tools treat `/tmp` as a real path, which differs from the mount on
/// macOS where `temp_dir()` is `$TMPDIR`.
#[cfg(windows)]
#[test]
fn bashkit_tmp_written_file_readable_by_read_tool() {
    let tmp = TempDir::new("bash_tmp_read").unwrap();
    let probe = format!("crabot_tmp_read_{}", std::process::id());
    let result = run_bash(&format!("echo hello > /tmp/{probe}"), &tmp.path, None).unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");

    let registry = ToolRegistry::new();
    let read = registry.find_tool("read").expect("read tool registered");
    let args = serde_json::json!({ "path": format!("/tmp/{probe}") });
    let out = read
        .execute(&args, &tmp.path, &CancellationToken::new())
        .unwrap();
    assert!(out.contains("hello"), "read tool could not see /tmp: {out}");

    let _ = fs::remove_file(tmp_host_dir().join(&probe));
}

/// `cd /tmp` maps host commands to the [`tmp_host_dir`] mount — outside the
/// workspace repo, so `git` reports `fatal:`.
#[test]
fn bashkit_cd_tmp_does_not_fall_back_to_workspace() {
    let result = run_bash(
        "cd /tmp && LC_ALL=C git rev-parse --show-toplevel",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("fatal:"), "unexpected: {result}");
}

// ── host command environment ────────────────────────────────

/// Run a script against bridged host `git` with `GIT_CONFIG_GLOBAL` pointing
/// at a probe config (path single-quoted for bash); returns the output.
fn run_git_config_probe(script: impl Fn(&str) -> String) -> Result<String, String> {
    let tmp = TempDir::new("bash_env_probe").unwrap();
    let config = tmp.join("probe.gitconfig");
    fs::write(&config, "[probe]\n\tkey = probe-value\n").unwrap();
    let path = format!("'{}'", config.display());
    run_bash(&script(&path), &tmp.path, None)
}

/// `export VAR=...` must reach bridged host commands: `git` reads
/// `GIT_CONFIG_GLOBAL` from its environment.
#[test]
fn bashkit_export_reaches_host_command() {
    let result = run_git_config_probe(|path| {
        format!("export GIT_CONFIG_GLOBAL={path}\ngit config --get probe.key")
    })
    .unwrap();
    assert!(result.contains("probe-value"), "unexpected: {result}");
}

/// Prefix assignments (`VAR=value cmd`) must reach bridged host commands.
#[test]
fn bashkit_prefix_assignment_reaches_host_command() {
    let result =
        run_git_config_probe(|path| format!("GIT_CONFIG_GLOBAL={path} git config --get probe.key"))
            .unwrap();
    assert!(result.contains("probe-value"), "unexpected: {result}");
}

/// `unset VAR` must hide the var from bridged host commands, not just the
/// interpreter: `git` must not see a config exported and unset in the script.
#[test]
fn bashkit_unset_hides_env_from_host_command() {
    let result = run_git_config_probe(|path| {
        format!(
            "export GIT_CONFIG_GLOBAL={path}\nunset GIT_CONFIG_GLOBAL\ngit config --get probe.key"
        )
    })
    .unwrap();
    assert!(
        !result.contains("probe-value"),
        "unset var leaked to host command: {result}"
    );
    assert!(result.contains("Exit code: 1"), "unexpected: {result}");
}

// ── command lookup (`which`, `type`) ────────────────────────

/// `which <host tool>` reports the executable the bridge spawns — a VFS path the
/// script can keep using (`[ -f "$p" ]`), not the bare name bashkit printed.
#[test]
fn bashkit_which_resolves_host_command() {
    let result = run_bash(
        r#"p=$(which cargo); case "$p" in /*) echo "vfs $p";; *) echo "not a path: $p";; esac; [ -f "$p" ] && echo file-ok"#,
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("vfs /"), "unexpected: {result}");
    assert!(result.contains("cargo"), "unexpected: {result}");
    assert!(result.contains("file-ok"), "unexpected: {result}");
    assert!(!result.contains("Exit code"), "unexpected: {result}");
}

/// A script the sandbox itself puts on `$PATH` resolves to its VFS path — the
/// OS spelling too (`cargo` → `cargo.exe`, `npx` → `npx.cmd`) — and runs.
#[test]
fn bashkit_which_searches_vfs_path() {
    let tmp = TempDir::new("which_vfs_path").unwrap();
    let file = write_shim(&tmp.path, "mytool", "tool-ran");
    let dir = crabot::tools::convert_path_to_unix_style(&tmp.path);
    let result = run_bash(
        &format!("{}; which mytool; mytool", prepend_path(&[&tmp.path])),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(
        result.contains(&format!("{dir}/{file}")),
        "unexpected: {result}"
    );
    assert!(result.contains("tool-ran"), "unexpected: {result}");
}

/// A name only the interpreter dispatches (`json`) is still reported by name, so
/// `which <builtin>` works as an availability check — the rootfs `/bin` stubs
/// resolve on Unix, and only the bridge's host check rejects them.
#[test]
fn bashkit_which_reports_interpreter_names() {
    let result = run_bash("which json; which -a json", &crabot_workspace(), None).unwrap();
    assert_eq!(result.trim(), "json\njson", "unexpected: {result}");
}

/// A path the root filesystem answers alone names nothing the bridge can spawn.
#[test]
fn bashkit_which_skips_virtual_rootfs_stubs() {
    let result = run_bash(
        "which /usr/bin/json; echo rc=$?; type -P /usr/bin/json; echo t=$?",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result.trim(), "rc=1\nt=1", "unexpected: {result}");
}

/// `-a` lists every match, in `$PATH` order.
#[test]
fn bashkit_which_all_lists_every_match() {
    let first = TempDir::new("which_all_first").unwrap();
    let second = TempDir::new("which_all_second").unwrap();
    let file = write_shim(&first.path, "mytool", "first");
    write_shim(&second.path, "mytool", "second");

    let (a, b) = (
        crabot::tools::convert_path_to_unix_style(&first.path),
        crabot::tools::convert_path_to_unix_style(&second.path),
    );
    let result = run_bash(
        &format!(
            "{}; which -a mytool",
            prepend_path(&[&first.path, &second.path])
        ),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(
        result.lines().take(2).collect::<Vec<_>>(),
        [format!("{a}/{file}"), format!("{b}/{file}")],
        "unexpected: {result}"
    );
}

/// One file is listed once, however many roots the mount table reaches it from:
/// the host search's answer to `/tmp/x` is the file the VFS already reported.
#[test]
fn bashkit_which_all_reports_a_file_once() {
    let tmp = TempDir::new("which_all_alias").unwrap();
    let file = write_shim(&tmp.path, "mytool", "tool-ran");
    let name = tmp.path.file_name().unwrap().to_string_lossy().into_owned();
    let result = run_bash(
        // Through the `/tmp` mount, which is the same dir the host search lists.
        &format!("export PATH='/tmp/{name}'; which -a mytool"),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(
        result.lines().collect::<Vec<_>>(),
        [format!("/tmp/{name}/{file}")],
        "unexpected: {result}"
    );
}

/// `type` describes what runs: a file by path, a builtin and a function by
/// kind — `-t` prints the kind word, `-P`/`-p` the file alone.
#[test]
fn bashkit_type_resolves_files_builtins_and_functions() {
    let result = run_bash(
        "type cargo; type -t cargo; type -P cargo; type ls; type -t ls; type -t if; \
         f() { :; }; type f; type -t f",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("cargo is /"), "unexpected: {result}");
    assert!(
        result.contains("ls is a shell builtin"),
        "unexpected: {result}"
    );
    assert!(result.contains("f is a function"), "unexpected: {result}");
    // `-t` prints the kind word alone — a line of its own, not part of a description.
    let lines: Vec<&str> = result.lines().collect();
    for kind in ["file", "builtin", "keyword", "function"] {
        assert!(lines.contains(&kind), "missing {kind} line: {result}");
    }
}

/// `type -P <missing>` stays silent and exits 1, like bash; the plain form
/// reports the miss.
#[test]
fn bashkit_type_reports_missing_names() {
    let result = run_bash(
        "type -P nosuchtool; echo p=$?; type nosuchtool; echo t=$?",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(
        result.lines().next(),
        Some("p=1"),
        "-P must stay silent: {result}"
    );
    assert!(
        result.contains("bash: type: nosuchtool: not found"),
        "unexpected: {result}"
    );
    assert!(result.contains("t=1"), "unexpected: {result}");
}

/// Unix keeps honoring the executable bit: a file on `$PATH` that is not
/// executable is not a command.
#[cfg(unix)]
#[test]
fn bashkit_which_requires_the_executable_bit() {
    let tmp = TempDir::new("which_exec_bit").unwrap();
    fs::write(tmp.join("mytool"), "echo nope\n").unwrap();
    let result = run_bash(
        &format!("{}; which mytool; echo rc=$?", prepend_path(&[&tmp.path])),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result.trim(), "rc=1", "unexpected: {result}");
}

/// Windows cannot trust the mode bit: an extensionless file that is not a real
/// executable image is not a command — the host resolver decides, not the VFS.
#[cfg(windows)]
#[test]
fn bashkit_which_skips_extensionless_non_executable() {
    let tmp = TempDir::new("which_plain").unwrap();
    fs::write(tmp.join("plain"), "not a program\n").unwrap();
    let result = run_bash(
        &format!("{}; which plain; echo rc=$?", prepend_path(&[&tmp.path])),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result.trim(), "rc=1", "unexpected: {result}");
}

/// An extensionless file next to its `PATHEXT` spelling resolves to the one that
/// runs: the host resolver's own extension probe must not vouch for the bare name.
#[cfg(windows)]
#[test]
fn bashkit_which_prefers_the_runnable_spelling() {
    let tmp = TempDir::new("which_spelling").unwrap();
    fs::write(tmp.join("plain"), "not a program\n").unwrap();
    let file = write_shim(&tmp.path, "plain", "spelling-ran");
    let dir = crabot::tools::convert_path_to_unix_style(&tmp.path);
    let result = run_bash(
        &format!("export PATH='{dir}'; which plain; plain"),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(
        result.lines().next(),
        Some(format!("{dir}/{file}").as_str()),
        "unexpected: {result}"
    );
    assert!(result.contains("spelling-ran"), "unexpected: {result}");
}

/// A native `C:\…` operand resolves like its VFS spelling: `type`'s args are not
/// rewritten to VFS form, so it used to answer "not found".
#[cfg(windows)]
#[test]
fn bashkit_type_resolves_native_path_operand() {
    let tmp = TempDir::new("type_native_path").unwrap();
    let file = write_shim(&tmp.path, "mytool", "shim-ran");
    let native = tmp.join(&file);
    let result = run_bash(
        &format!("type '{}'; which '{}'", native.display(), native.display()),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    // The temp dir is mounted at `/tmp` — the deepest match for its host path.
    let tmp_name = tmp.path.file_name().unwrap().to_string_lossy();
    let vfs = format!("/tmp/{tmp_name}/{file}");
    assert!(
        result.contains(&format!("{} is {vfs}", native.display())),
        "unexpected: {result}"
    );
    assert!(
        result.lines().any(|line| line == vfs),
        "unexpected: {result}"
    );
}

/// A plain `PATH=…` (no `export`) reaches the bridged command's own environment:
/// real bash keeps `PATH` exported, so the child resolves its subprocesses
/// through the same list the script's shell searched.
#[test]
fn bashkit_unexported_path_reaches_host_command() {
    let tmp = TempDir::new("path_child_env").unwrap();
    // A shim that echoes the `PATH` the child was handed.
    #[cfg(windows)]
    let body = "echo %PATH%";
    #[cfg(unix)]
    let body = "printf '%s\\n' \"$PATH\"";
    write_command(&tmp.path, "pathprobe", body);
    let dir = crabot::tools::convert_path_to_unix_style(&tmp.path);
    let result = run_bash(
        &format!("PATH='{dir}':$PATH; pathprobe"),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    let name = tmp.path.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        result.contains(&name),
        "child PATH lacks the script dir: {result}"
    );
    assert!(!result.contains("not found"), "unexpected: {result}");
}

// ── cwd mapping ─────────────────────────────────────────────

/// `cd src && cargo check` — cwd persists via ctx.cwd, mapped to the host.
#[test]
fn bashkit_cd_then_cargo_check() {
    let result = run_bash(
        "cd src && cargo check --quiet",
        &crabot_workspace(),
        Some(120_000),
    )
    .unwrap();
    assert!(!result.contains("Exit code"), "unexpected: {result}");
}

/// `cd /` never falls back to the workspace: Unix `/` is the readonly host
/// root (git there is not in a repository), Windows `/` has no backend and
/// the host command errors instead.
#[test]
fn bashkit_cd_root_does_not_fall_back_to_workspace() {
    let result = run_bash(
        "cd / && LC_ALL=C git rev-parse --show-toplevel",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    #[cfg(unix)]
    assert!(result.contains("fatal:"), "unexpected: {result}");
    #[cfg(windows)]
    assert!(
        result.contains("outside mapped cwd"),
        "unexpected: {result}"
    );
}

/// A UTF-8 builtin and a legacy-code-page PowerShell command in one script:
/// neither should be decoded with the other's encoding.
#[cfg(windows)]
#[test]
fn mixed_utf8_and_powershell_output_decodes_both() {
    if which::which("powershell").is_err() {
        return;
    }
    let tmp = TempDir::new("mixed_encoding").unwrap();
    tmp.write("中文文件.kb", b"x").unwrap();
    let dir = crabot::tools::convert_path_to_unix_style(&tmp.path);
    let result = run_bash(
        &format!(
            "ls '{dir}'; powershell.exe -NoProfile -NonInteractive -Command \"Write-Output '中文'\""
        ),
        &crabot_workspace(),
        Some(30_000),
    )
    .unwrap();
    assert!(
        result.lines().any(|line| line.contains("中文文件.kb")),
        "ls output was decoded with PowerShell's code page: {result}"
    );
}

/// Native Windows console tools write localized messages in the console OEM
/// code page; the host-command bridge must transcode them to UTF-8.
#[cfg(windows)]
#[test]
fn native_console_tool_output_uses_oem_code_page() {
    let result = run_bash("taskkill /PID 999999 /F", &crabot_workspace(), Some(30_000)).unwrap();
    assert!(!result.contains('\u{FFFD}'), "unexpected: {result}");
    assert!(
        result.contains("没有找到进程") || result.contains("not found"),
        "unexpected: {result}"
    );
}

/// Merely mentioning `powershell` in a fallback script keeps UTF-8 decoding.
#[test]
fn fallback_bash_stays_utf8_when_powershell_is_mentioned() {
    let result = run_bash(
        "eval \"echo 中文; echo powershell\"",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("中文"), "unexpected: {result}");
    assert!(!result.contains('\u{FFFD}'), "unexpected: {result}");
}

// ── exit codes & timeouts ───────────────────────────────────

/// Non-zero exit codes are reported like the bash -c path.
#[test]
fn bashkit_exit_code_reporting() {
    let tmp = TempDir::new("bash_exit").unwrap();
    let result = run_bash("LC_ALL=C git status", &tmp.path, None).unwrap();
    assert!(result.contains("fatal:"), "unexpected: {result}");
    assert!(result.contains("Exit code: 128"), "unexpected: {result}");
}

/// `git -C <vfs-workspace>` — VFS absolute args are rewritten to host paths
/// (MSYS2-style), so native git accepts them.
#[test]
fn bashkit_converts_vfs_path_args_for_host_git() {
    if !host_command_exists("git") {
        return;
    }
    let ws = crabot_workspace();
    let vfs = crabot::tools::convert_path_to_unix_style(&ws);
    let result = run_bash(
        &format!("git -C '{vfs}' rev-parse --show-toplevel"),
        &ws,
        None,
    )
    .unwrap();
    assert!(!result.contains("fatal:"), "unexpected: {result}");
    assert!(!result.contains("cannot change"), "unexpected: {result}");
    let name = ws.file_name().unwrap().to_string_lossy().into_owned();
    assert!(result.contains(&name), "unexpected: {result}");
}

/// `git --git-dir=<vfs>/.git` — the `--opt=<vfs-path>` form converts too.
#[test]
fn bashkit_converts_attached_vfs_path_args() {
    if !host_command_exists("git") {
        return;
    }
    let ws = crabot_workspace();
    let vfs = crabot::tools::convert_path_to_unix_style(&ws);
    let result = run_bash(
        &format!("git --git-dir='{vfs}/.git' rev-parse --is-bare-repository"),
        &ws,
        None,
    )
    .unwrap();
    assert!(result.contains("false"), "unexpected: {result}");
}

/// `git -C /tmp` — the [`tmp_host_dir`] mount, so git reports `not a git
/// repository` instead of `cannot change to '/tmp'`.
#[test]
fn bashkit_converts_tmp_vfs_path_args() {
    if !host_command_exists("git") {
        return;
    }
    let ws = crabot_workspace();
    let result = run_bash("LC_ALL=C git -C /tmp rev-parse --show-toplevel", &ws, None).unwrap();
    assert!(!result.contains("cannot change"), "unexpected: {result}");
    assert!(
        result.contains("not a git repository"),
        "unexpected: {result}"
    );
}

/// Windows: host-style drive paths in builtin arguments are rewritten to VFS
/// form (`E:/...` → `/e/...`) — the inverse of the bridged-command
/// conversion. `grep` (a bashkit builtin) reads both a drive-root probe file
/// via its drive-letter mount and a temp-dir file via the home mount.
#[cfg(windows)]
#[test]
fn bashkit_builtins_convert_host_path_args() {
    let ws = crabot_workspace();
    let needle = "crabot-host-path-probe-marker";

    // Probe file in the drive root (read-only drive-letter mount).
    let name = format!("crabot_hostpath_probe_{}.txt", std::process::id());
    let (probe_host, probe_vfs) = drive_probe(&ws, &name);
    if fs::write(&probe_host, format!("{needle}\n")).is_ok() {
        let host_form = probe_host.to_string_lossy().replace('\\', "/");
        let result = run_bash(&format!("grep '{needle}' '{host_form}'"), &ws, None).unwrap();
        assert!(result.contains(needle), "host form failed: {result}");
        assert!(!result.contains("No such file"), "unexpected: {result}");
        // The VFS form works the same (control).
        let result = run_bash(&format!("grep '{needle}' '{probe_vfs}'"), &ws, None).unwrap();
        assert!(result.contains(needle), "VFS form failed: {result}");
        let _ = fs::remove_file(&probe_host);
    }

    // File under the temp dir (read-write home mount path).
    let dir = TempDir::new("hostpath").unwrap();
    let file = dir.join("probe.txt");
    fs::write(&file, format!("{needle}\n")).unwrap();
    let host_form = file.to_string_lossy().replace('\\', "/");
    let result = run_bash(&format!("grep '{needle}' '{host_form}'"), &ws, None).unwrap();
    assert!(
        result.contains(needle),
        "host form under temp failed: {result}"
    );
}

/// Windows: when one builtin operand is a string prefix of another
/// (`.../probe` vs `.../probe.txt`), both still convert — the rewrite
/// replaces longer paths first, so the shorter one's occurrence inside the
/// longer path no longer inflates its census count.
#[cfg(windows)]
#[test]
fn bashkit_builtins_convert_prefix_overlapping_args() {
    let ws = crabot_workspace();
    let dir = TempDir::new("hostpath_prefix").unwrap();
    let short = dir.join("probe");
    let long = dir.join("probe.txt");
    fs::write(&short, "short\n").unwrap();
    fs::write(&long, "long\n").unwrap();
    let short_host = short.to_string_lossy().replace('\\', "/");
    let long_host = long.to_string_lossy().replace('\\', "/");
    // Longer path first in the command: without longest-first replacement the
    // shorter arg keeps its host form and `cat` fails to find it.
    let result = run_bash(&format!("cat '{long_host}' '{short_host}'"), &ws, None).unwrap();
    assert!(
        result.contains("short") && result.contains("long"),
        "unexpected: {result}"
    );
    assert!(!result.contains("No such file"), "unexpected: {result}");
}

/// Windows: output positions and bridged commands keep host-style paths
/// verbatim — the rewrite only touches builtin file operands.
#[cfg(windows)]
#[test]
fn bashkit_builtins_leave_output_args_verbatim() {
    let ws = crabot_workspace();
    let result = run_bash("echo 'E:/virtual/unchanged'", &ws, None).unwrap();
    assert!(
        result.contains("E:/virtual/unchanged"),
        "unexpected: {result}"
    );
    assert!(
        !result.contains("/e/virtual/unchanged"),
        "unexpected: {result}"
    );
}

/// A builtin returning `ExecResult::err` does NOT stop the script: like real
/// bash, the next `;`-separated command still runs and its exit code wins.
#[test]
fn bashkit_err_does_not_stop_script() {
    let result = run_bash(
        "definitely-not-a-command-xyz; echo after",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("after"), "unexpected: {result}");
    assert!(
        result.contains("definitely-not-a-command-xyz"),
        "spawn error not surfaced: {result}"
    );
    assert!(!result.contains("Exit code"), "unexpected: {result}");
}

/// A failing builtin as the last command: its 127 (bash's command-not-found
/// convention) becomes the script's final exit code, with bash's wording.
#[test]
fn bashkit_spawn_failure_exit_code() {
    let result = run_bash("definitely-not-a-command-xyz", &crabot_workspace(), None).unwrap();
    assert!(result.contains("Exit code: 127"), "unexpected: {result}");
    assert!(
        result.contains("definitely-not-a-command-xyz: command not found"),
        "unexpected: {result}"
    );
}

/// Signal death is reported like real bash (`128 + signal`, SIGTERM → 143):
/// the inner `sh` kills its own PID via its builtin `kill`. Interpreter
/// reentry, so this runs through the real `bash -c` fallback.
#[test]
fn nested_sh_signal_death_exit_code() {
    let result = run_bash("sh -c 'kill -TERM $$'", &crabot_workspace(), None).unwrap();
    assert!(result.contains("Exit code: 143"), "unexpected: {result}");
}

/// The real-bash fallback reports the same 128+SIG convention (`eval` forces
/// the fallback route). The command after `kill` never runs.
#[test]
fn real_bash_signal_death_exit_code() {
    let result = run_bash(
        "eval \"kill -TERM $$\"; echo unreachable",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("Exit code: 143"), "unexpected: {result}");
    assert!(!result.contains("unreachable"), "unexpected: {result}");
}

/// Cancellation aborts the WHOLE script: the outer `select!` in
/// `bash_kit::execute` drops the interpreter, so no command after the
/// cancelled one runs — same as real bash, where the process group is killed.
#[test]
fn bashkit_cancel_aborts_whole_script() {
    // Cancel mid-run: this must hit the outer `select!` (not the pre-execute
    // wrapper check), which drops the script future before `echo after` runs.
    let cancel = CancellationToken::new();
    let flipper = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        flipper.cancel();
    });
    let err = run_bash_with_cancel("sleep 100; echo after", &crabot_workspace(), None, cancel)
        .unwrap_err();
    assert!(err.contains("Cancelled by user"), "unexpected: {err}");
    assert!(
        !err.contains("after"),
        "script continued after cancel: {err}"
    );
}

/// Cancellation mid-script keeps output produced before the cancel: the
/// cancel fires only after the first chunk proves the script started, so
/// build-time jitter can't cancel before anything was captured.
#[test]
fn bashkit_cancel_includes_partial_output() {
    let workspace = crabot_workspace();
    let cancel = CancellationToken::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn({
        let cancel = cancel.clone();
        move || {
            run_bash_streaming_with_cancel("echo before; sleep 100", &workspace, None, cancel, tx)
        }
    });
    // First chunk ⇒ the script is running; cancel mid-`sleep 100`.
    let _ = rx.recv_timeout(std::time::Duration::from_secs(10));
    cancel.cancel();
    let err = handle
        .join()
        .expect("streaming thread panicked")
        .unwrap_err();
    assert!(err.contains("Cancelled by user"), "unexpected: {err}");
    assert!(err.contains("--- partial stdout ---"), "unexpected: {err}");
    assert!(err.contains("before"), "unexpected: {err}");
}

// ── streaming output ────────────────────────────────────────

/// External commands (`git` → `HostCommand`) stream their output through the
/// command's pipe pumps, and the final result must still contain everything.
#[test]
fn bashkit_streaming_external_output() {
    // Three slow git invocations; each hash line streams while the script is
    // still running (the sleeps stretch the timeline).
    let script = "git rev-parse --short HEAD; sleep 0.5; git rev-parse --short HEAD; sleep 0.5; git rev-parse --short HEAD";
    let (result, chunks) = stream_and_collect(script, &crabot_workspace(), Some(20_000));
    let result = result.unwrap();
    assert!(chunks.len() >= 2, "expected live chunks, got: {chunks:?}");
    // Live stream equals the final result (modulo CRLF normalization); this
    // relies on `git rev-parse` writing only to stdout.
    let joined: String = chunks.concat();
    assert_eq!(
        result.replace("\r\n", "\n"),
        joined,
        "streamed output diverges from final result"
    );
}

/// `eval` forces the real `bash -c` fallback; its pipe drain must stream too.
#[test]
fn real_bash_streaming_output() {
    let tmp = TempDir::new("bash_stream_real").unwrap();
    let script = "eval 'for i in 1 2 3; do echo $i; sleep 0.3; done'";
    let (result, chunks) = stream_and_collect(script, &tmp.path, Some(10_000));
    let result = result.unwrap();
    assert!(chunks.len() >= 2, "expected live chunks, got: {chunks:?}");
    let joined: String = chunks.concat();
    assert!(
        joined.contains("1\n2\n3"),
        "lines not streamed in order: {joined:?}"
    );
    assert_eq!(result.lines().last(), Some("3"), "unexpected: {result}");
}

/// Output emitted before a quiet stretch must stream live via the
/// time-based flush — not wait for the command to finish.
#[test]
fn real_bash_streaming_quiet_stretch() {
    let tmp = TempDir::new("bash_stream_quiet").unwrap();
    // `eval` forces the real `bash -c` route; `early` must flush from the
    // poll-loop tick during the sleep, not at process exit.
    let start = std::time::Instant::now();
    let (handle, rx) = spawn_stream("eval 'echo early; sleep 1.5'", &tmp.path, Some(10_000));
    let first = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("no live chunk");
    let first_at = start.elapsed();
    let result = handle.join().expect("streaming thread panicked");
    let total = start.elapsed();
    assert!(result.unwrap().contains("early"));
    assert!(first.contains("early"), "unexpected first chunk: {first:?}");
    // The live flush lands well before the ~1.5s command finish.
    assert!(
        first_at + std::time::Duration::from_millis(300) < total,
        "first chunk at {first_at:?} was not live (total {total:?})"
    );
}

/// Runaway output must not flood the sink: forwarded bytes stay within the
/// configured cap (plus the marker) while the final result still carries the
/// truncation marker.
#[test]
fn bashkit_streaming_output_capped() {
    let tmp = TempDir::new("bash_stream_cap").unwrap();
    // `eval` forces the real `bash -c` route; pure builtins emit ~300KB.
    let script = "eval 'i=0; while [ $i -lt 20000 ]; do echo 0123456789-$i; i=$((i+1)); done'";
    let (result, chunks) = stream_and_collect(script, &tmp.path, Some(20_000));
    let result = result.unwrap();
    let forwarded: usize = chunks.iter().map(String::len).sum();
    let cap = crabot::tools::tool_limits().max_output_bytes;
    let marker_len = crabot::tools::streaming_truncation_marker(cap).len();
    assert!(
        forwarded <= cap + marker_len,
        "forwarded {forwarded} > cap {cap} + marker {marker_len}"
    );
    assert!(
        chunks.concat().contains("streaming output truncated"),
        "expected truncation marker in live output"
    );
    assert!(
        result.contains("truncated"),
        "expected truncation marker in: {result}"
    );
}

// ── wrapper commands (env, xargs, find -exec, watch) ──
//
// Commands hidden in wrapper arguments must be extracted or the script falls
// back to real bash.

/// Attached option values (`-n1`) parse like bashkit's; each chunk runs the
/// bridged host command.
#[test]
fn bashkit_xargs_attached_option_runs_host_command() {
    let result = run_bash(
        "printf '%s\\n' README.md Cargo.toml | xargs -n1 git hash-object",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_sha_lines(&result, 2);
}

/// `xargs git` — the wrapped name must be bridged; input items become the
/// trailing args (`git --version`).
#[test]
fn bashkit_xargs_runs_host_command() {
    let result = run_bash(
        "printf '%s\\n' --version | xargs git",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("git version"), "unexpected: {result}");
}

/// Wrapped bashkit builtins stay in-process (`echo` needs no bridge).
#[test]
fn bashkit_xargs_builtin_command_stays_in_process() {
    let result = run_bash("printf 'a b\\n' | xargs echo", &crabot_workspace(), None).unwrap();
    assert!(result.contains("a b"), "unexpected: {result}");
}

/// `xargs $CMD` — a dynamic wrapped name falls back to real bash.
#[test]
fn bashkit_xargs_dynamic_command_falls_back() {
    let result = run_bash(
        "CMD=git; printf '%s\\n' --version | xargs $CMD",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("git version"), "unexpected: {result}");
}

/// `xargs -r` (GNU) is unknown to bashkit's parser — fall back to real bash.
#[test]
fn bashkit_xargs_unknown_option_falls_back() {
    let result = run_bash(
        "printf '%s\\n' --version | xargs -r git",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("git version"), "unexpected: {result}");
}

/// `find -exec` — the wrapped name must be bridged.
#[test]
fn bashkit_find_exec_runs_host_command() {
    let result = run_bash(
        "find . -maxdepth 1 -name Cargo.toml -exec git hash-object {} \\;",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_sha_lines(&result, 1);
}

/// `find -exec … +` batch mode — one invocation with all matches; the count
/// is workspace-dependent, so just check the hashes are all valid.
#[test]
fn bashkit_find_exec_batch_runs_host_command() {
    let result = run_bash(
        "find . -maxdepth 1 -name '*.toml' -exec git hash-object {} +",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_sha_lines(&result, 1);
}

/// `env CMD` — the interpreter runs the wrapped command in a scratch
/// environment; the wrapped name is bridged like any other.
#[test]
fn bashkit_env_runs_host_command() {
    let result = run_bash("env FOO=bar git --version", &crabot_workspace(), None).unwrap();
    assert!(result.contains("git version"), "unexpected: {result}");
}

/// `nice`, `sudo`, `flock` and `busybox` run the wrapped command through the
/// interpreter, so its name must still be bridged (not left to the `$PATH` search).
#[test]
fn bashkit_runner_builtins_run_host_commands() {
    for script in [
        "nice -n 5 git --version",
        "sudo git --version",
        "flock /tmp/crabot-runner.lock git --version",
        "busybox git --version",
    ] {
        let result = run_bash(script, &crabot_workspace(), None).unwrap();
        assert!(result.contains("git version"), "{script}: {result}");
    }
}

/// Where the host has the real `make`/`openssl`, its answer wins — the sandbox
/// `make` runs recipes in the sandbox, and `openssl` implements only `rand`.
#[test]
fn bashkit_host_preferred_tools_run_the_host_binary() {
    if host_command_exists("make") {
        // The sandbox's own `make --version` says it is a "bashkit sandboxed subset".
        let result = run_bash("make --version", &crabot_workspace(), None).unwrap();
        assert!(result.contains("GNU Make"), "unexpected: {result}");
        assert!(!result.contains("bashkit"), "unexpected: {result}");
    }
    if host_command_exists("openssl") {
        // The sandbox's `openssl` implements `rand` alone.
        let result = run_bash("openssl version", &crabot_workspace(), None).unwrap();
        assert!(result.contains("OpenSSL"), "unexpected: {result}");
        assert!(!result.contains("Exit code"), "unexpected: {result}");
    }
}

/// Concurrent pipeline stages stop the producer when `head -1` closes the pipe.
#[test]
fn bashkit_pipeline_stops_the_producer() {
    let result = run_bash(
        "while :; do echo x; done | head -1",
        &crabot_workspace(),
        Some(5000),
    )
    .unwrap();
    assert_eq!(result.trim(), "x", "unexpected: {result}");
}

/// A bridged command's stdout is routed through shell redirects (VFS file).
#[test]
fn bashkit_host_command_redirect_writes_the_file() {
    let result = run_bash(
        "git rev-parse HEAD > /tmp/crabot_host_redirect.txt; cat /tmp/crabot_host_redirect.txt",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_sha_lines(&result, 1);
}

/// A bridged command reads the pipeline's live stdin.
#[test]
fn bashkit_host_command_reads_piped_stdin() {
    let result = run_bash(
        "printf 'crabot\\n' | git hash-object --stdin",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_sha_lines(&result, 1);
}

/// Output larger than the OS pipe buffer must keep draining, piped or redirected.
#[test]
fn bashkit_host_command_large_output() {
    const PIPE: &str = "git cat-file blob HEAD:assets/models.json | wc -c";
    const FILE: &str = "git cat-file blob HEAD:assets/models.json > /tmp/crabot_host_large.txt; \
                        wc -c < /tmp/crabot_host_large.txt";
    for script in [PIPE, FILE] {
        let result = run_bash(script, &crabot_workspace(), Some(20_000)).unwrap();
        let bytes: usize = result.trim().parse().expect("wc -c byte count");
        assert!(
            bytes > 64 * 1024,
            "{script}: expected the whole file, got {bytes}"
        );
    }
}

/// A `&` before a closing keyword (`if …; then cmd & fi`) is a detach request.
#[test]
fn bashkit_background_before_a_closing_keyword_is_refused() {
    let err = run_bash(
        "if true; then sleep 30 & fi; echo done",
        &crabot_workspace(),
        Some(1000),
    )
    .unwrap_err();
    assert!(err.contains("process tool"), "unexpected: {err}");
}

/// `env` print mode stays in-process and still sees exported variables.
#[test]
fn bashkit_env_print_shows_interpreter_env() {
    let result = run_bash(
        "export CRABOT_ENV_TEST=hello; env",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(
        result.lines().any(|l| l == "CRABOT_ENV_TEST=hello"),
        "unexpected: {result}"
    );
}

/// `watch`'s stub never runs the command; the script falls back to real bash.
/// Host `watch` times out or exits early without a terminal, but its output
/// must show the wrapped command.
#[test]
fn bashkit_watch_runs_host_command() {
    if !host_command_exists("watch") {
        eprintln!("skipping: no host `watch` executable");
        return;
    }
    let (result, chunks) =
        stream_and_collect("watch -n 1 git --version", &crabot_workspace(), Some(3000));
    let text = format!("{}{}", chunks.concat(), result.unwrap_or_else(|e| e));
    assert!(text.contains("git version"), "unexpected: {text}");
}

// ── PATH translation ────────────────────────────────────────

/// The interpreter seeds `$PATH` in MSYS form — a `:`-separated list of POSIX
/// paths, like a real Git Bash — not the host's native `;`-separated value.
#[test]
fn bashkit_path_is_msys_style() {
    let result = run_bash("echo \"$PATH\"", &crabot_workspace(), None).unwrap();
    let path = std::env::var("PATH").unwrap();
    let expected = crabot::tools::convert_path_list_to_posix(&path);
    assert_eq!(result.trim(), expected, "unexpected: {result}");
    #[cfg(windows)]
    assert!(
        !result.contains([';', '\\']),
        "native PATH leaked: {result}"
    );
}

/// Native `...\System32` path of this host, for `PATH` round trips.
#[cfg(windows)]
fn system32_native() -> String {
    std::env::var("SystemRoot")
        .map(|root| format!("{root}\\System32"))
        .unwrap_or_else(|_| "C:\\Windows\\System32".to_string())
}

/// MSYS spelling of the same dir (`C:\Windows\System32` → `/c/Windows/System32`).
#[cfg(windows)]
fn system32_posix() -> String {
    crabot::tools::convert_path_to_unix_style(Path::new(&system32_native()))
}

/// Assert `where cmd` finds `cmd.exe` with `path_value` as the script `PATH`:
/// `where` resolves through its own environment, so only a native list works.
#[cfg(windows)]
fn assert_where_finds_cmd(path_value: &str) {
    let result = run_bash(
        &format!("PATH='{path_value}' where cmd"),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(
        result.to_lowercase().contains("cmd.exe"),
        "unexpected: {result}"
    );
}

/// The seeded MSYS `PATH` reaches a host child in native form.
#[cfg(windows)]
#[test]
fn bashkit_host_command_gets_native_path() {
    assert_where_finds_cmd(&system32_posix());
}

/// A native `PATH` a script assigns itself keeps its drive colon when handed to
/// a host child (`C:\x` must not split into `C` and `\x`).
#[cfg(windows)]
#[test]
fn bashkit_native_script_path_reaches_host_command() {
    assert_where_finds_cmd(&system32_native());
}

/// A mixed `PATH` — a multi-entry POSIX list plus a native entry appended —
/// converts entry-wise: the probe dir is reachable only through the POSIX half.
#[cfg(windows)]
#[test]
fn bashkit_mixed_separator_path_reaches_host_command() {
    let tmp = TempDir::new("path_mixed").unwrap();
    fs::write(tmp.join("crabot_probe.cmd"), "@echo off\r\necho probe\r\n").unwrap();
    let dir = crabot::tools::convert_path_to_unix_style(&tmp.path);
    let path = format!("{dir}:{};C:\\Windows", system32_posix());
    let result = run_bash(
        &format!("PATH=\"{path}\" where crabot_probe.cmd"),
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert!(result.contains("crabot_probe.cmd"), "unexpected: {result}");
}

/// On Unix the interpreter's `PATH` is the host's own value, so a child sees it
/// verbatim.
#[cfg(unix)]
#[test]
fn bashkit_host_command_gets_host_path() {
    let result = run_bash("printenv PATH", &crabot_workspace(), None).unwrap();
    assert_eq!(
        result.trim(),
        std::env::var("PATH").unwrap(),
        "unexpected: {result}"
    );
}

// ── fallback to real bash ───────────────────────────────────

/// `eval "cargo --version"` — opaque payload falls back to real `bash -c`.
#[test]
fn bashkit_eval_falls_back_to_real_bash() {
    let result = run_bash("eval \"cargo --version\"", &crabot_workspace(), None).unwrap();
    assert!(result.contains("cargo "), "unexpected: {result}");
}

/// `export PATH="/a b":$PATH` — bashkit splits the operand on `IFS`, so the
/// script takes the real-`bash` route and the value keeps its space.
#[test]
fn bashkit_mixed_quote_declaration_operand_keeps_its_value() {
    let result = run_bash(
        r#"export CRABOT_SPLIT='/a b':$PATH; echo "[${CRABOT_SPLIT%%:*}]""#,
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result.trim(), "[/a b]", "unexpected: {result}");
}

/// Dynamic command name (`$TOOL`) falls back to real `bash -c`.
#[test]
fn bashkit_dynamic_name_falls_back_to_real_bash() {
    let result = run_bash("TOOL=cargo; $TOOL --version", &crabot_workspace(), None).unwrap();
    assert!(result.contains("cargo "), "unexpected: {result}");
}

/// Syntax bashkit cannot parse falls back to real `bash -c` unchanged.
#[test]
fn bashkit_parse_error_falls_back() {
    let result = run_bash("echo 'unterminated", &crabot_workspace(), None).unwrap();
    assert!(
        result.contains("unexpected EOF") || result.contains("EOF"),
        "unexpected: {result}"
    );
}

// ── `uname` reports the host ────────────────────────────────

/// The interpreter answers with the host's platform — bashkit's builtin would
/// report a virtual `Linux … 5.15.0-sandbox … GNU/Linux` one instead.
#[test]
fn bashkit_uname_reports_the_host() {
    let result = run_bash("uname -a", &crabot_workspace(), None).unwrap();
    assert!(!result.contains("sandbox"), "unexpected: {result}");
    let hostname = hostname::get().unwrap().to_string_lossy().into_owned();
    assert!(result.contains(&hostname), "unexpected: {result}");
    // A Windows host is not Linux, even though the interpreter runs MSYS.
    #[cfg(windows)]
    assert!(
        result.contains("_NT-") && !result.contains("GNU/Linux"),
        "unexpected: {result}"
    );
}

// ── plain-text output (ANSI stripping) ──────────────────────

/// Styling escapes are dropped; tabs and the text survive (`tools::ansi`).
#[test]
fn strips_ansi_styling() {
    let result = run_bash(
        r"printf '\033[31mred\033[0m\ttext\n'",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result, "red\ttext\n");
}

/// Progress redraws collapse to the frame a terminal would leave on screen.
#[test]
fn collapses_progress_redraws() {
    let result = run_bash(
        r"printf '10%%\r50%%\r100%%\ndone\n'",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result, "100%\ndone\n");
}

/// OSC strings (window title, hyperlink target) vanish with their payload.
#[test]
fn drops_osc_sequences() {
    let result = run_bash(
        r"printf '\033]0;title\007\033]8;;https://example.com\007link\033]8;;\007\n'",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result, "link\n");
}

/// The live stream shown while a command runs is plain text too, even when a
/// sequence is split across reads.
#[test]
fn streaming_output_is_plain_text() {
    let (result, chunks) = stream_and_collect(
        r"printf '\033[32mstep 1\033[0m\n10%%\r20%%\r30%%\n'",
        &crabot_workspace(),
        None,
    );
    assert_eq!(result.unwrap(), "step 1\n30%\n");
    assert_eq!(chunks.concat(), "step 1\n30%\n");
}

/// The common progress pattern: `\r`, erase, restyle, reprint, newline.
#[test]
fn progress_erase_restyle_reprint() {
    let result = run_bash(
        r"printf '50%%\r\033[2K\033[32m100%%\033[0m\n'",
        &crabot_workspace(),
        None,
    )
    .unwrap();
    assert_eq!(result, "100%\n");
}

// ── cargo registry guard ────────────────────────────────────

#[test]
fn bash_refuses_grep_over_the_whole_cargo_registry() {
    let tmp = TempDir::new("registry_grep").unwrap();
    let root = tmp.mkdir(".cargo/registry/src/rsproxy.cn-test").unwrap();
    let command = format!("grep -r needle '{}'", convert_path_to_unix_style(&root));

    let error = run_bash(&command, &tmp.path, None).unwrap_err();
    assert_eq!(error, "Never search whole cargo registry");
}

#[test]
fn bash_refuses_rg_files_over_the_whole_cargo_registry() {
    let tmp = TempDir::new("registry_rg_files").unwrap();
    let root = tmp.mkdir(".cargo/registry/src/rsproxy.cn-test").unwrap();
    let command = format!("rg --files '{}'", convert_path_to_unix_style(&root));

    let error = run_bash(&command, &tmp.path, None).unwrap_err();
    assert_eq!(error, "Never search whole cargo registry");
}

#[test]
fn bash_allows_grep_in_a_crate_directory_under_the_registry() {
    let tmp = TempDir::new("registry_grep_crate").unwrap();
    let dir = tmp.join(".cargo/registry/src/rsproxy.cn-test/serde-1.0.0");
    tmp.write(
        ".cargo/registry/src/rsproxy.cn-test/serde-1.0.0/lib.rs",
        b"needle\n",
    )
    .unwrap();
    let dir = convert_path_to_unix_style(&dir);

    for command in [
        format!("grep -r needle '{dir}'"),
        format!("env grep -r needle '{dir}'"),
        format!("find '{dir}' -type f -exec grep needle {{}} +"),
    ] {
        let result = run_bash(&command, &tmp.path, None).unwrap();
        assert!(result.contains("needle"), "{command}\n{result}");
    }
}

#[test]
fn bash_refuses_wrapped_grep_over_the_whole_cargo_registry() {
    let tmp = TempDir::new("registry_grep_wrapped").unwrap();
    let root = tmp.mkdir(".cargo/registry/src/rsproxy.cn-test").unwrap();
    let registry = convert_path_to_unix_style(&root);
    let commands = [
        format!("env grep -r needle '{registry}'"),
        format!("nice grep -r needle '{registry}'"),
        format!("sudo grep -r needle '{registry}'"),
        format!("flock /tmp/crabot-guard.lk grep -r needle '{registry}'"),
        format!("busybox grep -r needle '{registry}'"),
        format!("timeout 10 grep -r needle '{registry}'"),
        format!("env timeout 10 grep -r needle '{registry}'"),
        format!("xargs grep -r needle '{registry}'"),
    ];

    for command in commands {
        let error = run_bash(&command, &tmp.path, None).unwrap_err();
        assert_eq!(error, "Never search whole cargo registry", "{command}");
    }
}

#[test]
fn bash_refuses_find_exec_grep_over_the_whole_cargo_registry() {
    let tmp = TempDir::new("registry_find_exec").unwrap();
    let root = tmp.mkdir(".cargo/registry/src/rsproxy.cn-test").unwrap();
    let registry = convert_path_to_unix_style(&root);
    let commands = [
        format!("find '{registry}' -type f -exec grep needle {{}} +"),
        format!("find '{registry}' -type f -execdir grep needle {{}} ;"),
    ];

    for command in commands {
        let error = run_bash(&command, &tmp.path, None).unwrap_err();
        assert_eq!(error, "Never search whole cargo registry", "{command}");
    }
}

#[test]
fn bash_allows_registry_path_in_grep_pattern_and_option_values() {
    let tmp = TempDir::new("registry_grep_args").unwrap();
    let root = tmp.mkdir(".cargo/registry/src/rsproxy.cn-test").unwrap();
    let registry = convert_path_to_unix_style(&root);
    let haystack = format!("{registry}\nneedle\n");
    let file = tmp.write("haystack.txt", haystack.as_bytes()).unwrap();
    let file = convert_path_to_unix_style(&file);

    let result = run_bash(&format!("grep -e '{registry}' '{file}'"), &tmp.path, None).unwrap();
    assert!(result.contains(&registry), "{result}");

    let result = run_bash(&format!("grep '{registry}' '{file}'"), &tmp.path, None).unwrap();
    assert!(result.contains(&registry), "{result}");

    let workspace = convert_path_to_unix_style(&tmp.path);
    let result = run_bash(
        &format!("grep -r needle '{workspace}' --exclude-dir '{registry}'"),
        &tmp.path,
        None,
    )
    .unwrap();
    assert!(result.contains("needle"), "{result}");
}
