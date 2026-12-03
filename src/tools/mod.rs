//! Tool infrastructure: the [`Tool`] trait, the [`ToolRegistry`], shared
//! helpers, and the built-in/custom/MCP tool implementations.
//!
//! The implementation lives in per-concern submodules; this file re-exports
//! their items at the legacy `crate::tools::<item>` paths so existing
//! consumers (including the builtin tools' `super::` references) stay intact.

mod access;
mod ansi; // terminal-text filter; used by `decoder`
/// In-process bashkit interpreter; `pub` for `tests/bash.rs`.
pub mod bash_kit;
pub mod custom;
mod decoder;
pub mod mcp;
mod text_encoding;

// ── Submodules ─────────────────────────────────────────────────────
mod capture;
mod cargo_registry;
mod context;
mod exec;
mod focus;
mod guard;
mod http;
pub mod image;
mod job;
mod limits;
mod mount_table;
mod normalize;
pub mod notice;
mod paths;
mod pointer;
mod protected_fs;
mod proxy;
mod registry;
mod schema;
mod tool;
mod uname; // host's own `uname`, replacing bashkit's virtual Linux
mod window;
mod worker;

/// One file per tool; `super::` inside them resolves via this module's re-exports.
pub mod builtin;
/// Re-export the tools at the legacy `crate::tools::<tool>` paths.
pub use builtin::{
    ask, bash, crate_source, edit, fetch, find, process, read, renew, screenshot, search,
    send_input, task, todo, write,
};

pub use renew::move_renews_to_end;
pub use task::{TASK_MODES, TaskRequest, task_request_from_call};

pub use context::{current_tab_number, with_tab_scope};
pub(crate) use decoder::{
    ByteDecoder, ChunkDecoder, PlainTextDecoder, decode_bytes, decode_plain,
    decode_plain_with_fallback,
};
pub(crate) use text_encoding::{
    argv_encoding, console_fallback, host_command_encoding, script_encoding,
};

// ── access ──────────────────────────────────────────────────────────
pub use access::FileAccess;

// ── tool ────────────────────────────────────────────────────────────
pub(crate) use tool::CAPTURE_GRACE;
pub use tool::{
    CANCEL_REASON, COALESCE_BYTES, COALESCE_MS, ImageAttachment, OutputSink, Tool, ToolOutput,
    ToolRef, await_tool, image_result_path,
};

// ── schema ──────────────────────────────────────────────────────────
pub use schema::{decode_stringified_args, make_strict_schema};

// ── registry ────────────────────────────────────────────────────────
pub(crate) use registry::BUILTIN_NAMES;
pub use registry::{ToolRegistry, build_tools, unknown_tool_message};

// ── cargo registry ──────────────────────────────────────────────────
pub(crate) use cargo_registry::{
    WHOLE_CARGO_REGISTRY_MESSAGE, cargo_home, is_whole_cargo_registry,
};

// ── paths ───────────────────────────────────────────────────────────
pub use paths::{
    arg_path, convert_path_list_to_posix, convert_path_to_unix_style, normalize_newlines,
    read_text_attachment, read_text_with_limit, resolve_path, resolve_path_partial, tmp_host_dir,
    workspace_key,
};
pub(crate) use paths::{
    arg_str, arg_u64, convert_path_list_to_native, make_workspace_relative, required_path,
    required_str,
};
#[cfg(windows)]
pub(crate) use paths::{
    convert_path_to_windows_style, drive_style_to_windows, is_drive_path, map_path_list,
};

// ── image ───────────────────────────────────────────────────────────
pub use image::{
    EncodedImage, IMAGE_EXTENSIONS, ImageBudget, PreparedImage, PreviewImage, RouteImages,
    decode_for_preview, encode_for_request, media_type_for_extension, prepare_for_request, probe,
    route_images, set_route_images, sniff_file, target_dimensions, unique_image_path,
};

// ── normalize ───────────────────────────────────────────────────────
pub use normalize::group_repeated_paths;

// ── limits ──────────────────────────────────────────────────────────
pub(crate) use limits::truncate_output;
pub use limits::{
    StreamingCap, ToolLimits, capping_sink, init_tool_limits, streaming_truncation_marker,
    tool_limits,
};

// ── proxy ───────────────────────────────────────────────────────────
pub use proxy::{configure_proxy, llm_proxy_enabled, tools_proxy_active};

// ── http ────────────────────────────────────────────────────────────
pub(crate) use http::ensure_http_url;

// ── exec ────────────────────────────────────────────────────────────
#[cfg(windows)]
pub(crate) use exec::peek_pipe_available;
pub(crate) use exec::{
    ProcessSignal, StdinWriteError, TrackedChild, combine_output, create_pipe_pair, detach_child,
    exit_code_of, format_command_output, host_path_lists, is_path_env_key, is_secret_env_key,
    kill_process_tree, pipe_to_stdio, process_tree_pids, resolve_command, sanitize_child_env,
    set_raw_fd_nonblocking, signal_process_tree, write_stdin_bounded,
};

// ── capture ─────────────────────────────────────────────────────────
pub use capture::{ChunkForwarder, OutStream};
pub(crate) use capture::{timeout_message, try_lock_for, wait_with_timeout};

// ── focus ───────────────────────────────────────────────────────────
#[cfg(windows)]
pub use focus::foreground;

// ── pointer ─────────────────────────────────────────────────────────
pub(crate) use pointer::{move_pointer, pointer_location};

// ── window ──────────────────────────────────────────────────────────
pub use window::Rect;
pub(crate) use window::{WindowFacts, window_facts};

// ── worker ──────────────────────────────────────────────────────────
pub(crate) use worker::spawn_worker;
