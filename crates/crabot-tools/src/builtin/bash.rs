use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use serde_json::{Value, json};

#[cfg(feature = "bashkit")]
use crate::bash_kit;
use crate::{
    ChunkForwarder, OutputSink, Tool, ToolOutput, host_path_lists, required_str, resolve_command,
    script_encoding, tool_limits, wait_with_timeout,
};

pub struct BashTool;

impl Tool for BashTool {
    fn name(&self) -> &str {
        "bash"
    }

    fn description(&self) -> &str {
        "Run Bash commands in the workspace for builds, tests, Git, package managers, and CLI tools. Default timeout is 120 seconds; `timeout` is in milliseconds. Do not background work (`&`, `nohup`, `setsid`); use `process` for anything that must outlive the call. A timeout, cancellation, or repeated-stderr abort kills the whole process tree. Use `read`, `write`, `search`, and `find` for file operations. Be aware `grep -r` uses GNU semantics and does not respect `.gitignore` or skip hidden/build directories, use `search` or `rg` instead. `compgen -b` lists built-ins; `help <cmd>` describes one. `/tmp` is the shared system temp dir in shell words, redirects, and file tools; inside code run by native programs (e.g. Python), use `tempfile.gettempdir()` or `$TEMP` instead of a literal `/tmp`."
    }

    fn schema(&self) -> Value {
        let limits = tool_limits();
        let default_desc = fmt_timeout(limits.command_timeout_ms);
        let max_desc = fmt_timeout(limits.max_command_timeout_ms);
        json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Bash shell command to execute. Returns combined stdout and stderr."
                },
                "timeout": {
                    "type": "integer",
                    "description": format!("Timeout in milliseconds for the command. Defaults to {} ({default_desc}) if not provided. Values below 1000 are clamped up; maximum is {} ({max_desc}).", limits.command_timeout_ms, limits.max_command_timeout_ms),
                    "minimum": 1000,
                    "maximum": limits.max_command_timeout_ms
                }
            },
            "required": ["command"]
        })
    }

    fn execute_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        self.execute_with_outputs_inner(args, workspace, cancel, None)
            .result
    }

    fn execute_with_outputs_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
        sink: Option<&OutputSink>,
    ) -> ToolOutput {
        run(args, workspace, cancel, sink.map(Arc::clone))
    }
}

/// Run `command`, reporting the workspace files it printed and changed.
fn run(
    args: &Value,
    workspace: &Path,
    cancel: &CancellationToken,
    sink: Option<OutputSink>,
) -> ToolOutput {
    let command = match required_str(args, "command") {
        Ok(command) => command,
        Err(error) => return ToolOutput::new(Err(error)),
    };
    let limits = tool_limits();
    let timeout = Duration::from_millis(
        crate::arg_u64(args, "timeout")
            .map(|v| v.clamp(1000, limits.max_command_timeout_ms))
            .unwrap_or(limits.command_timeout_ms),
    );
    run_script(command, workspace, timeout, cancel, sink)
}

/// Interpreter route: bashkit when it can run the script, else `bash -c`.
#[cfg(feature = "bashkit")]
fn run_script(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    sink: Option<OutputSink>,
) -> ToolOutput {
    // Refuse detaches before running: a backgrounded process would burn the
    // whole timeout and be killed on the way out.
    if let Some(detach) = bash_kit::detach_request(command) {
        return ToolOutput::new(Err(detach.message()));
    }
    // Prefer bashkit's in-process interpreter; fall back to `bash -c` for
    // scripts it cannot faithfully execute.
    match bash_kit::analyze_script(command, workspace) {
        Ok(plan) => bash_kit::execute(command, workspace, timeout, cancel, plan, sink),
        Err(bash_kit::ScriptIssue::Refused(message)) => ToolOutput::new(Err(message.into())),
        Err(bash_kit::ScriptIssue::Fallback(analysis)) => {
            tracing::info!("bashkit falling back to host bash: {}", command);
            ToolOutput::new(execute_real_bash(
                command,
                workspace,
                timeout,
                cancel,
                script_encoding(command, analysis.as_ref()),
                sink,
            ))
        }
    }
}

/// Host route: no interpreter compiled in, so every script runs `bash -c`.
#[cfg(not(feature = "bashkit"))]
fn run_script(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    sink: Option<OutputSink>,
) -> ToolOutput {
    ToolOutput::new(execute_real_bash(
        command,
        workspace,
        timeout,
        cancel,
        script_encoding(command),
        sink,
    ))
}

/// Fallback: run the command through a real `bash -c` process.
fn execute_real_bash(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    encoding: &'static encoding_rs::Encoding,
    sink: Option<OutputSink>,
) -> Result<String, String> {
    let (stdout_tx, stdout_rx) = crate::create_pipe_pair("stdout")?;
    let (stderr_tx, stderr_rx) = crate::create_pipe_pair("stderr")?;

    // Resolve through `PATH` so a shimmed `bash` and a Git-Bash-style launcher
    // `PATH` both work.
    let bash = resolve_command("bash", &host_path_lists(None), workspace);
    let mut cmd = std::process::Command::new(bash);
    // Drop secrets (names ending in `API_KEY`) and rustup's recursion counter
    // (rustup proxies abort past their counter max).
    crate::sanitize_child_env(&mut cmd);
    cmd.arg("-c")
        .arg(command)
        .current_dir(workspace)
        .stdout(crate::pipe_to_stdio(stdout_tx))
        .stderr(crate::pipe_to_stdio(stderr_tx));

    crate::detach_child(&mut cmd);

    let child = crate::TrackedChild::spawn(&mut cmd)
        .map_err(|e| format!("Failed to execute command: {e}"))?;

    let mut forwarder = ChunkForwarder::new(sink, encoding).watch_stderr_repeats();
    let result = wait_with_timeout(
        child,
        Some(stdout_rx),
        Some(stderr_rx),
        timeout,
        timeout,
        true, // bash runs in its own process group → kill the whole group
        encoding,
        None, // mixed script output: keep the script-wide encoding
        cancel,
        Some(&mut forwarder),
    );
    // Flush carried/coalesced bytes on every path (success, timeout, cancel,
    // repeated-stderr abort).
    forwarder.finish();
    let output = result?;
    // The fallback runs a real (MSYS/Cygwin on Windows) bash, whose signal
    // deaths use the `signal << 8` exit-code encoding.
    Ok(crate::format_command_output(&output, true, encoding, None))
}

/// Render a timeout in milliseconds as a human-readable duration, e.g.
/// `120000` → `"2 minutes"`, `90000` → `"90s"`.
fn fmt_timeout(ms: u64) -> String {
    if ms.is_multiple_of(60_000) {
        format!("{} minutes", ms / 60_000)
    } else {
        format!("{}s", ms / 1000)
    }
}
