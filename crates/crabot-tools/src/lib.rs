//! Tool infrastructure: the [`Tool`] trait, the [`ToolRegistry`], shared
//! helpers, and the built-in/custom/MCP tool implementations.
//!
//! The implementation lives in per-concern submodules; this file re-exports
//! their items at the crate root so the built-in tools can address shared
//! helpers as `crate::<item>`. The host app re-exports this crate as
//! `crabot::tools`, keeping its legacy paths intact.

// Deadlock trap: a mutex guard in an `if let` scrutinee is held for the whole branch.
#![warn(clippy::significant_drop_in_scrutinee)]

mod access;
mod ansi; // terminal-text filter; used by `decoder`
/// Crash-safe config file I/O, shared with the host app's config modules.
pub mod atomic;
/// In-process bashkit interpreter (default `bashkit` feature); `pub` for
/// `tests/bash.rs`.
#[cfg(feature = "bashkit")]
pub mod bash_kit;
pub mod custom;
mod decoder;
pub mod mcp;
/// Config directory and embedded default tool/MCP configs.
pub mod setup;
mod text_encoding;
mod util;

// ── Submodules ─────────────────────────────────────────────────────
/// Background accessibility backend for `computer_use`.
pub(crate) mod a11y;
mod capture;
mod cargo_registry;
mod context;
mod coords;
mod exec;
mod focus;
mod foreground;
mod glob;
mod guard;
mod http;
pub mod image;
mod job;
mod limits;
#[cfg(feature = "bashkit")]
mod mount_table;
mod normalize;
pub mod notice;
mod paths;
mod pointer;
#[cfg(feature = "bashkit")]
mod protected_fs;
mod proxy;
mod registry;
mod schema;
mod tool;
#[cfg(feature = "bashkit")]
mod uname; // host's own `uname`, replacing bashkit's virtual Linux
mod window;
mod worker;

/// One file per tool; the files address shared helpers via `crate::`.
pub mod builtin;
/// Re-export the tools at the legacy `crate::<tool>` paths.
/// `computer_use` is left out: its module would shadow the `computer_use` crate.
pub use builtin::{
    ask, bash, crate_source, edit, fetch, find, process, read, renew, screenshot, search,
    send_input, task, todo, write,
};

pub use renew::move_renews_to_end;
pub use task::{TASK_MODES, TaskRequest, TaskTier, task_request_from_call};

// ── util ────────────────────────────────────────────────────────────
pub use util::{
    BoundedCapture, ERROR_ENVELOPE, broadcast_ticks, envelope_error, is_enveloped_error, lock,
    set_app_title, strip_error_envelope, truncate_chars, truncation_marker,
};
pub(crate) use util::{
    CANCEL_POLL, MAX_CANDIDATES, action_failure, app_title, cancelled_action, count_actions,
    is_unset_text, lock_or_cancel, parse_u32_value, parse_window_id, quoted_fields,
    remaining_actions, sleep_or_cancel,
};

pub use context::{current_tab_number, with_tab_scope};
pub(crate) use decoder::{
    ChunkDecoder, PlainTextDecoder, decode_bytes, decode_plain_with_fallback,
};
pub(crate) use text_encoding::{argv_encoding, console_fallback, script_encoding};

// ── access ──────────────────────────────────────────────────────────
pub use access::FileAccess;

// ── tool ────────────────────────────────────────────────────────────
pub(crate) use tool::human_bytes;
pub use tool::{
    CANCEL_REASON, COALESCE_BYTES, COALESCE_MS, ImageAttachment, OutputSink, Tool, ToolOutput,
    ToolRef, await_tool, image_result_path,
};

// ── schema ──────────────────────────────────────────────────────────
pub(crate) use schema::{ActionSpec, actions_schema, parse_action_list};
pub use schema::{decode_stringified_args, make_strict_schema};

// ── registry ────────────────────────────────────────────────────────
pub use registry::BUILTIN_NAMES;
pub use registry::{ToolRegistry, build_tools, unknown_tool_message};

// ── cargo registry ──────────────────────────────────────────────────
pub(crate) use cargo_registry::{
    WHOLE_CARGO_REGISTRY_MESSAGE, cargo_home, is_whole_cargo_registry,
};

// ── paths ───────────────────────────────────────────────────────────
#[cfg(windows)]
pub(crate) use paths::unix_style_to_windows_path;
pub use paths::{
    arg_path, convert_path_list_to_posix, convert_path_to_unix_style, normalize_newlines,
    read_text_attachment, read_text_with_limit, resolve_path, resolve_path_partial, tmp_host_dir,
    workspace_key,
};
pub(crate) use paths::{
    arg_str, arg_u64, candidate_path, canonical_workspace, convert_args_for_host,
    convert_path_list_to_native, make_workspace_relative, required_path, required_str,
    resolve_optional_path,
};

// ── glob ────────────────────────────────────────────────────────────
pub use glob::{GLOB_SYNTAX_HELP, GlobFilter};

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
pub use http::ensure_http_url;

// ── exec ────────────────────────────────────────────────────────────
#[cfg(windows)]
pub(crate) use exec::peek_pipe_available;
pub(crate) use exec::{
    ProcessSignal, StdinWriteError, TrackedChild, create_pipe_pair, detach_child, exit_code_of,
    format_command_output, host_path_lists, is_path_env_key, pipe_to_stdio, process_tree_pids,
    resolve_command, sanitize_child_env, set_raw_fd_nonblocking, signal_process_tree,
    write_stdin_bounded,
};

// ── capture ─────────────────────────────────────────────────────────
pub(crate) use capture::wait_with_timeout;
pub use capture::{ChunkForwarder, OutStream};

// ── interpreter-only helpers ────────────────────────────────────────
// `bash_kit` addresses shared helpers as `crate::<item>`.
#[cfg(all(windows, feature = "bashkit"))]
pub(crate) use paths::{is_drive_path, vfs_to_host_path};
#[cfg(feature = "bashkit")]
pub(crate) use {
    capture::{timeout_message, try_lock_for},
    decoder::{ByteDecoder, decode_plain},
    exec::{combine_output, is_secret_env_key, kill_process_tree},
    text_encoding::host_command_encoding,
    tool::CAPTURE_GRACE,
};

// ── foreground ──────────────────────────────────────────────────────
pub(crate) use foreground::focused_window_id;

// ── pointer ─────────────────────────────────────────────────────────
pub(crate) use pointer::{move_pointer, pointer_location};

// ── window ──────────────────────────────────────────────────────────
pub use window::Rect;
pub(crate) use window::{
    WindowFacts, all_window_facts, app_text, format_windows, format_windows_matching,
    position_text, window_facts, window_facts_by_id, window_list_header, window_title,
};

// ── worker ──────────────────────────────────────────────────────────
pub(crate) use worker::{DISPLAY_HINT, await_worker, spawn_worker};
