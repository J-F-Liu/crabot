//! Text and path helpers shared by the built-in tools.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::decoder::decode_text_attachment;
use super::limits::tool_limits;

/// Convert Windows-style `\r\n` line endings to Unix `\n`.
pub fn normalize_newlines(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains('\r') {
        return std::borrow::Cow::Borrowed(s);
    }
    std::borrow::Cow::Owned(s.replace("\r\n", "\n"))
}

/// Read an attachment under the configured byte limit; `None` means binary.
pub fn read_text_attachment(path: &Path) -> Result<Option<String>, String> {
    read_text_with_limit(path, tool_limits().read_max_bytes.max(1))
}

/// Read up to `limit` bytes as text, decoding legacy charsets; `None` when
/// the bytes are not text. Overlong reads are truncated with a marker.
pub fn read_text_with_limit(path: &Path, limit: usize) -> Result<Option<String>, String> {
    let file = std::fs::File::open(path).map_err(|err| err.to_string())?;
    let mut bytes = Vec::with_capacity(limit.min(64 * 1024));
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    let truncated = bytes.len() > limit;
    if truncated {
        bytes.truncate(limit);
    }
    let Some(text) = decode_text_attachment(&bytes) else {
        return Ok(None);
    };
    let mut text = match normalize_newlines(&text) {
        std::borrow::Cow::Borrowed(_) => text,
        std::borrow::Cow::Owned(normalized) => normalized,
    };
    if truncated {
        text.push_str(&format!("\n\n[… attached file truncated at {limit} bytes]"));
    }
    Ok(Some(text))
}

pub(crate) fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|v| v.as_str())
}

/// Like `arg_str` but accepts common aliases for a path parameter.
pub fn arg_path(args: &Value) -> Option<&str> {
    const KEYS: &[&str] = &[
        "path",
        "file",
        "filename",
        "file_path",
        "filepath",
        "filePath",
    ];
    KEYS.iter().find_map(|k| arg_str(args, k))
}

pub(crate) fn arg_u64(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| v.as_u64())
}

/// Required string arg; a missing value yields `Missing '<key>' argument`.
pub(crate) fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("Missing '{key}' argument"))
}

/// Resolve the optional path argument (alias-aware, see [`arg_path`]), defaulting
/// to `workspace`.
pub(crate) fn resolve_optional_path(args: &Value, workspace: &Path) -> Result<PathBuf, String> {
    let Some(path) = arg_path(args) else {
        return Ok(workspace.to_path_buf());
    };
    resolve_path(path, workspace).map_err(|e| {
        let display = make_workspace_relative(&candidate_path(path, workspace), workspace);
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("Path does not exist: {display}")
        } else {
            format!("Failed to resolve path '{display}': {e}")
        }
    })
}

/// Required path arg (alias-aware, see [`arg_path`]); missing → `Missing 'path' argument`.
pub(crate) fn required_path(args: &Value) -> Result<&str, String> {
    arg_path(args).ok_or_else(|| "Missing 'path' argument".to_string())
}

/// Strip the workspace prefix and convert to Unix‑style display path.
pub(crate) fn make_workspace_relative(
    path: &std::path::Path,
    workspace: &std::path::Path,
) -> String {
    let rel = path.strip_prefix(workspace).unwrap_or(path);
    convert_path_to_unix_style(rel)
}

/// One right-pane key per file: workspace-relative with `/`, else unchanged.
/// Purely lexical, so `bash` reports and `read`/`write`/`edit` args agree.
pub fn workspace_key(path: &str, workspace: &Path) -> String {
    let text = convert_path_to_unix_style(Path::new(path));
    let root = convert_path_to_unix_style(workspace);
    let key = strip_root(&text, &root).unwrap_or(&text);
    key.strip_prefix("./").unwrap_or(key).to_string()
}

/// `text` below `root` (both `/`-separated); Windows compares case-insensitively.
fn strip_root<'a>(text: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return None;
    }
    let head = text.get(..root.len())?;
    let matches = if cfg!(windows) {
        head.eq_ignore_ascii_case(root)
    } else {
        head == root
    };
    if !matches {
        return None;
    }
    text[root.len()..].strip_prefix('/')
}

/// Convert a path to Unix‑style representation (reverse of `resolve_path`).
///
/// On Windows this turns `C:\Users\...` into `/c/Users/...`.
/// On Unix this is a no‑op (just ensures forward slashes).
pub fn convert_path_to_unix_style(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();

    #[cfg(windows)]
    {
        // If it already looks like a Unix‑style path, just normalise slashes.
        if s.starts_with('/') {
            return s.replace('\\', "/");
        }
        // Match a Windows absolute path like C:\...  or C:/...
        let mut comps = path.components();
        if let Some(std::path::Component::Prefix(p)) = comps.next()
            && let std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) = p.kind()
        {
            let drive_letter = (d as char).to_ascii_lowercase();
            let rest: String = comps
                .filter(|c| {
                    !matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::CurDir
                    )
                })
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            return format!("/{drive_letter}/{rest}");
        }
    }

    // On non-Windows (or non‑absolute Windows), just normalise backslashes.
    s.replace('\\', "/")
}

/// Convert a host `PATH` value to the MSYS list the `bash` tool's interpreter
/// exposes (and a real Git Bash shows): `C:\a;C:\b` → `/c/a:/c/b`. Identity on
/// Unix, where the host list already is the POSIX list in use.
#[cfg(windows)]
pub fn convert_path_list_to_posix(value: &str) -> String {
    map_path_list(value, ":", |entry| {
        convert_path_to_unix_style(std::path::Path::new(entry))
    })
}

/// Identity on Unix: the host `PATH` already is the POSIX list in use.
#[cfg(not(windows))]
pub fn convert_path_list_to_posix(value: &str) -> &str {
    value
}

/// Rewrite a host `PATH` value into the native list a child process needs:
/// Windows Git-Bash form (`/c/a:/c/b`) becomes `C:\a;C:\b`.
#[cfg(windows)]
pub fn convert_path_list_to_native(value: &str) -> String {
    map_path_list(value, ";", convert_posix_arg)
}

/// Identity on Unix: the host `PATH` already is the native list in use.
#[cfg(not(windows))]
pub fn convert_path_list_to_native(value: &str) -> String {
    value.to_string()
}

/// Rewrite every entry of a `PATH` value with `convert` and join them by `sep`.
#[cfg(windows)]
fn map_path_list(value: &str, sep: &str, convert: impl Fn(&str) -> String) -> String {
    split_env_path_list(value)
        .into_iter()
        .map(convert)
        .collect::<Vec<_>>()
        .join(sep)
}

/// Split a `PATH` value on both separators (`;` host, `:` POSIX — a launcher
/// can hand over a value mixing them), keeping a drive colon inside its entry.
#[cfg(windows)]
fn split_env_path_list(value: &str) -> Vec<&str> {
    let mut entries = Vec::new();
    let mut rest = value;
    while let Some(sep) = next_separator(rest) {
        entries.push(&rest[..sep]);
        rest = &rest[sep + 1..];
    }
    entries.push(rest);
    entries
}

/// Index of the next separator; the drive colon of a drive path (`C:\x`,
/// `\\?\C:\x`) belongs to its entry, so only a later colon splits.
#[cfg(windows)]
fn next_separator(entry: &str) -> Option<usize> {
    let drive_colon = if entry.starts_with(r"\\?\") { 5 } else { 1 };
    let drive = is_drive_path(entry);
    entry
        .char_indices()
        .find(|&(i, c)| matches!(c, ';' | ':') && !(drive && i == drive_colon))
        .map(|(i, _)| i)
}

/// Host drive path shape: `C:\x`, `C:/x`, or the verbatim `\\?\C:\x` form.
#[cfg(windows)]
pub(crate) fn is_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    let disk = |b: &[u8]| {
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
    };
    disk(b) || b.starts_with(br"\\?\") && disk(&b[4..])
}

/// Host dir mounted at `/tmp` by the `bash` tool and resolved by every file
/// tool: the system temp dir. On Windows a real (MSYS/Cygwin) `bash` mounts
/// it at `/tmp` too, so the in-process interpreter and the `bash -c` fallback
/// agree when `$TMPDIR` is unset; a custom `$TMPDIR` (systemd `PrivateTmp`,
/// Flatpak, macOS) breaks that agreement.
pub fn tmp_host_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// Build the (non‑canonicalized) target path for `path` relative to `workspace`.
///
/// Handles native absolute paths, Windows Unix‑style paths such as
/// `/c/Users/...`, and workspace‑relative paths.
pub(crate) fn candidate_path(path: &str, workspace: &std::path::Path) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    if p.is_absolute() {
        return p.to_path_buf();
    }

    // On Windows a path like "/c/Users/..." is Unix‑style absolute, but
    // `Path::is_absolute()` returns false without a drive prefix.
    #[cfg(windows)]
    {
        if let Some(native) = unix_style_to_windows_path(path) {
            return std::path::PathBuf::from(native);
        }
    }

    workspace.join(p)
}

/// Convert a Unix-style absolute path to native form with forward slashes
/// (`/d/x` → `D:/x`, `/tmp/x` → [`tmp_host_dir`]); `None` if not `/...`.
#[cfg(windows)]
pub(crate) fn unix_style_to_windows_path(path: &str) -> Option<String> {
    vfs_to_host_path(path).map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Convert a Unix-style absolute path to a native Windows path (`/tmp/...`,
/// `/d/...`, UNC `//server/share`, or root-relative); `None` if not `/...`.
#[cfg(windows)]
pub(crate) fn vfs_to_host_path(path: &str) -> Option<PathBuf> {
    path.starts_with('/').then(|| {
        vfs_special_to_host(path).unwrap_or_else(|| PathBuf::from(path.replace('/', "\\")))
    })
}

/// Convert VFS absolute prefixes with dedicated mounts (`/tmp`, `/d/...`,
/// UNC `//server/share`) to native Windows paths.
#[cfg(windows)]
fn vfs_special_to_host(path: &str) -> Option<PathBuf> {
    // `/tmpfoo` stays root-relative, like the `bash` tool's mount.
    if let Some(rest) = path.strip_prefix("/tmp")
        && (rest.is_empty() || rest.starts_with(['/', '\\']))
    {
        let mut host = tmp_host_dir();
        for segment in rest
            .trim_start_matches(['/', '\\'])
            .split(['/', '\\'])
            .filter(|s| !s.is_empty() && *s != ".")
        {
            host.push(segment);
        }
        return Some(host);
    }
    if let Some(win) = path.strip_prefix('/').and_then(drive_style_to_windows) {
        return Some(PathBuf::from(win));
    }
    // MSYS2 parity: `//d/x` is UNC `\\d\x`, not the drive form `/d/x`.
    if path.starts_with("//") {
        return Some(PathBuf::from(path.replace('/', "\\")));
    }
    None
}

/// Convert the drive-letter form `d/rest` (of a stripped `/d/rest` path) to
/// `D:\rest`; `None` when `d` is not a single ASCII letter.
#[cfg(windows)]
fn drive_style_to_windows(stripped: &str) -> Option<String> {
    let (drive, rest) = stripped.split_once('/')?;
    (drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic()).then(|| {
        format!(
            "{}:\\{}",
            drive.to_ascii_uppercase(),
            rest.replace('/', "\\")
        )
    })
}

/// Rewrite VFS paths in host-command args to native Windows paths
/// (`/tmp/...`, `/d/...`, `--opt=<path>`); globs pass through. Identity on Unix.
pub(crate) fn convert_args_for_host(args: &[String]) -> std::borrow::Cow<'_, [String]> {
    #[cfg(windows)]
    {
        std::borrow::Cow::Owned(args.iter().map(|arg| convert_arg_for_host(arg)).collect())
    }
    #[cfg(not(windows))]
    {
        std::borrow::Cow::Borrowed(args)
    }
}

/// Convert one argument's standalone path or `--opt=<path>` value.
#[cfg(windows)]
fn convert_arg_for_host(arg: &str) -> String {
    // Globs match VFS names, not host paths.
    if arg.contains(['*', '?']) {
        return arg.to_string();
    }
    match arg.split_once('=') {
        Some((flag, value)) if flag.starts_with("--") => {
            format!("{flag}={}", convert_posix_arg(value))
        }
        _ => convert_posix_arg(arg),
    }
}

/// Convert a POSIX path token to native Windows form, leaving other strings
/// unchanged. Bare `/x` stays untouched so Windows slash options remain usable.
#[cfg(windows)]
fn convert_posix_arg(value: &str) -> String {
    vfs_special_to_host(value)
        .map(|host| host.to_string_lossy().into_owned())
        .unwrap_or_else(|| value.to_string())
}

pub fn resolve_path(
    path: &str,
    workspace: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    dunce::canonicalize(candidate_path(path, workspace))
}

/// `workspace` with symlinks resolved, so workspace-relative display paths and
/// glob matching agree with canonicalized tool arguments. Falls back to the
/// given path when it cannot be canonicalized.
pub(crate) fn canonical_workspace(workspace: &Path) -> PathBuf {
    dunce::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf())
}

/// Like [`resolve_path`] but does not require the final path to exist.
///
/// Canonicalizes the nearest existing ancestor, then appends the remaining
/// (possibly non‑existent) tail components.
pub fn resolve_path_partial(
    path: &str,
    workspace: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let candidate = candidate_path(path, workspace);

    // Walk up from the candidate until we find an existing ancestor, then
    // re‑attach the missing tail components. The first iteration covers the
    // common case where the full path already exists.
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    let mut current = candidate.as_path();
    loop {
        if let Ok(canon) = dunce::canonicalize(current) {
            let mut result = canon;
            for seg in missing.iter().rev() {
                result.push(seg);
            }
            return Ok(result);
        }
        match current.parent() {
            Some(parent) => {
                if let Some(name) = current.file_name() {
                    missing.push(name);
                }
                current = parent;
            }
            // Reached the root without finding an existing ancestor — fall
            // back to the un‑canonicalized candidate.
            None => return Ok(candidate),
        }
    }
}
