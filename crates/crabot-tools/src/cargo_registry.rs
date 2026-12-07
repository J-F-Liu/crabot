//! Cargo registry root checks shared by the search tools.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{candidate_path, convert_path_to_unix_style};

/// Agent-facing refusal for searching a whole cargo registry.
pub(crate) const WHOLE_CARGO_REGISTRY_MESSAGE: &str = "Never search whole cargo registry";

/// Cargo's home directory (`CARGO_HOME` or `~/.cargo`), resolved against `workspace`.
pub(crate) fn cargo_home(workspace: &Path) -> PathBuf {
    match std::env::var_os("CARGO_HOME").filter(|value| !value.is_empty()) {
        Some(value) => configured_home(&value, workspace),
        None => home::home_dir()
            .map(|home| home.join(".cargo"))
            .unwrap_or_else(|| workspace.join(".cargo")),
    }
}

/// `CARGO_HOME` as a host path: `~` expands, MSYS `/c/...` becomes a drive path.
fn configured_home(value: &OsStr, workspace: &Path) -> PathBuf {
    match value.to_str() {
        Some(text) => candidate_path(&expand_tilde(text), workspace),
        // A non-UTF-8 value is used verbatim, relative to the workspace.
        None => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            }
        }
    }
}

/// Expand a leading `~` or `~/` like a shell.
fn expand_tilde(text: &str) -> String {
    let Some(rest) = text.strip_prefix('~') else {
        return text.to_string();
    };
    if !rest.is_empty() && !rest.starts_with(['/', '\\']) {
        return text.to_string();
    }
    let Some(home) = home::home_dir() else {
        return text.to_string();
    };
    home.join(rest.trim_start_matches(['/', '\\']))
        .to_string_lossy()
        .into_owned()
}

/// True for a whole registry root, not a crate directory:
/// `registry`, `registry/src`, or `registry/src/<registry-id>`.
pub(crate) fn is_whole_cargo_registry(path: &Path, cargo_home: &Path) -> bool {
    let registry = cargo_home.join("registry");
    let src = registry.join("src");
    same_path(path, &registry)
        || same_path(path, &src)
        || path.parent().is_some_and(|parent| same_path(parent, &src))
        || standard_registry_path(path)
}

/// Compare canonical paths, ignoring Windows case differences.
fn same_path(left: &Path, right: &Path) -> bool {
    let canonical = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let left = convert_path_to_unix_style(&canonical(left));
    let right = convert_path_to_unix_style(&canonical(right));
    if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    }
}

/// Recognize the standard `.cargo/registry/...` layout, including MSYS paths.
fn standard_registry_path(path: &Path) -> bool {
    let path = convert_path_to_unix_style(path);
    let path = path.trim_end_matches('/');
    let path = if cfg!(windows) {
        path.to_ascii_lowercase()
    } else {
        path.to_string()
    };
    let Some((_, rest)) = path.split_once("/.cargo/registry") else {
        return false;
    };
    rest.is_empty()
        || rest == "/src"
        || rest
            .strip_prefix("/src/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}
