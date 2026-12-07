//! `bash` through the host `bash -c` path: the only route when the `bashkit`
//! feature is off, and the fallback route when it is on.

mod common;

use std::time::Duration;

use common::{TempDir, crabot_workspace, run_bash, run_bash_with_cancel, stream_and_collect};
use tokio_util::sync::CancellationToken;

/// `eval` is opaque to the interpreter, so this always takes the host route.
fn host(script: &str) -> String {
    format!("eval '{script}'")
}

#[test]
fn host_echo() {
    let tmp = TempDir::new("bash_host_echo").unwrap();
    let result = run_bash(&host("echo hello"), &tmp.path, None).unwrap();
    assert!(result.contains("hello"), "unexpected: {result}");
}

#[test]
fn host_reports_a_nonzero_exit_code() {
    let tmp = TempDir::new("bash_host_exit").unwrap();
    let result = run_bash(&host("exit 7"), &tmp.path, None).unwrap();
    assert!(result.contains("Exit code: 7"), "unexpected: {result}");
}

/// Output streams while the script still runs, in order.
#[test]
fn host_streams_output() {
    let tmp = TempDir::new("bash_host_stream").unwrap();
    let (result, chunks) = stream_and_collect(
        &host("for i in 1 2 3; do echo $i; sleep 0.3; done"),
        &tmp.path,
        Some(10_000),
    );
    let result = result.unwrap();
    assert!(chunks.len() >= 2, "expected live chunks, got: {chunks:?}");
    let joined = chunks.concat();
    assert!(
        joined.contains("1\n2\n3"),
        "lines not streamed in order: {joined:?}"
    );
    assert_eq!(result.lines().last(), Some("3"), "unexpected: {result}");
}

#[test]
fn host_times_out_with_its_budget() {
    let tmp = TempDir::new("bash_host_timeout").unwrap();
    let err = run_bash(&host("sleep 100"), &tmp.path, Some(1000)).unwrap_err();
    assert!(
        err.contains("Command timed out after 1000ms"),
        "unexpected: {err}"
    );
}

#[test]
fn host_cancel_aborts_the_script() {
    let cancel = CancellationToken::new();
    let flipper = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        flipper.cancel();
    });
    let err = run_bash_with_cancel(
        &host("sleep 100; echo after"),
        &crabot_workspace(),
        None,
        cancel,
    )
    .unwrap_err();
    assert!(err.contains("Cancelled by user"), "unexpected: {err}");
    assert!(!err.contains("after"), "script continued: {err}");
}

#[test]
fn host_repeated_stderr_aborts() {
    let tmp = TempDir::new("bash_host_repeat").unwrap();
    let err = run_bash(&host("while true; do echo same >&2; done"), &tmp.path, None).unwrap_err();
    assert!(
        err.contains("Repeated output detected"),
        "unexpected: {err}"
    );
}
