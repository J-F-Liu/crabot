//! Version check, download, and self-update installation.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::StatusCode;
use semver::Version;

/// Version of the running binary.
pub(crate) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// GitHub releases page opened from the banner.
pub(crate) const RELEASES_URL: &str = "https://github.com/J-F-Liu/crabot/releases";

/// Latest update-extraction dir: keeps the returned exe path alive until
/// restart; dropped after a successful install or replaced by the next update.
static EXTRACT_DIR: Mutex<Option<tempfile::TempDir>> = Mutex::new(None);

/// Download state machine for the "Install New Version" button.
#[derive(Clone)]
pub(crate) enum UpdateDownloadState {
    /// Not started.
    Idle,
    /// Download in progress; `total` is `None` without a Content-Length.
    InProgress { downloaded: u64, total: Option<u64> },
    /// Ready — button changes to "Restart to Update".
    ReadyToRestart(PathBuf),
    /// Failed; carries the user-visible category.
    Failed(UpdateFailure),
}

/// User-visible failure category; technical details stay in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateFailure {
    /// Connection to GitHub failed or was interrupted.
    Network,
    /// GitHub rejected the request due to rate limiting.
    RateLimited,
    /// GitHub returned an unexpected status, redirect, or version.
    UnexpectedResponse,
    /// No prebuilt update asset exists for this platform.
    UnsupportedPlatform,
    /// Saving, extracting, or installing the update failed.
    FileSystem,
    /// The running version is already the latest release.
    NoNewerVersion,
    /// Client setup or internal version parsing failed.
    Unknown,
}

impl UpdateFailure {
    /// English source string also serves as the i18n key and log label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Network => "Network error",
            Self::RateLimited => "Rate limited by GitHub",
            Self::UnexpectedResponse => "Unexpected GitHub response",
            Self::UnsupportedPlatform => "Unsupported platform",
            Self::FileSystem => "File operation failed",
            Self::NoNewerVersion => "Already up to date",
            Self::Unknown => "Unknown error",
        }
    }
}

impl std::fmt::Display for UpdateFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Map an HTTP status to a user-visible failure category.
fn failure_from_status(status: StatusCode) -> UpdateFailure {
    if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
        UpdateFailure::RateLimited
    } else {
        UpdateFailure::UnexpectedResponse
    }
}

/// Log the underlying error and return the user-visible failure category.
fn log_failure(
    context: &str,
    error: impl std::fmt::Display,
    failure: UpdateFailure,
) -> UpdateFailure {
    tracing::warn!("{context}: {error}");
    failure
}

/// Log an install failure detail and return the file-system category.
fn install_failed(error: impl std::fmt::Display) -> UpdateFailure {
    log_failure("install update failed", error, UpdateFailure::FileSystem)
}

/// Build a failed check outcome, logging the technical detail.
fn check_failed(
    context: &str,
    detail: impl std::fmt::Display,
    failure: UpdateFailure,
) -> UpdateCheckOutcome {
    UpdateCheckOutcome::Failed(log_failure(context, detail, failure))
}

/// Result of a release check, shared by the banner and the About tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateCheckOutcome {
    /// The latest release is not newer than the running version.
    UpToDate,
    /// A newer version is available.
    Available(String),
    /// The check failed; carries the user-visible category.
    Failed(UpdateFailure),
}

impl UpdateCheckOutcome {
    /// Newer version, when one was found.
    pub(crate) fn available(&self) -> Option<&str> {
        match self {
            Self::Available(version) => Some(version),
            _ => None,
        }
    }
}

/// Query GitHub for the latest stable release of Crabot.
pub(crate) async fn check_for_updates() -> UpdateCheckOutcome {
    let client = match reqwest::Client::builder()
        .user_agent(crabot::app_title())
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(e) => {
            return check_failed(
                "update check failed: HTTP client error",
                e,
                UpdateFailure::Unknown,
            );
        }
    };
    // `/releases/latest` redirects (302) to `/releases/tag/v{version}`.
    let response = match client.get(format!("{RELEASES_URL}/latest")).send().await {
        Ok(response) => response,
        Err(e) => return check_failed("update check failed", e, UpdateFailure::Network),
    };
    let status = response.status();
    if !status.is_redirection() {
        return check_failed(
            "update check failed",
            format_args!("GitHub responded with {status}"),
            failure_from_status(status),
        );
    }
    let Some(location) = response.headers().get(reqwest::header::LOCATION) else {
        return check_failed(
            "update check failed",
            "GitHub redirect has no Location header",
            UpdateFailure::UnexpectedResponse,
        );
    };
    let location = match location.to_str() {
        Ok(location) => location,
        Err(e) => {
            return check_failed(
                "update check failed: invalid Location header",
                e,
                UpdateFailure::UnexpectedResponse,
            );
        }
    };
    let latest = match version_from_location(location) {
        Ok(version) => version,
        Err(e) => {
            return check_failed("update check failed", e, UpdateFailure::UnexpectedResponse);
        }
    };
    let Ok(current) = Version::parse(CURRENT_VERSION) else {
        return check_failed(
            "update check failed",
            format_args!("invalid current version: {CURRENT_VERSION}"),
            UpdateFailure::Unknown,
        );
    };
    if latest > current {
        UpdateCheckOutcome::Available(latest.to_string())
    } else {
        UpdateCheckOutcome::UpToDate
    }
}

/// Parse the release version out of a `/releases/tag/v{version}` redirect URL.
fn version_from_location(location: &str) -> Result<Version, String> {
    let tag = location
        .rsplit('/')
        .next()
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| format!("unexpected redirect from GitHub: {location}"))?;
    // GitHub tags are prefixed with "v" (e.g. "v0.4.2"); strip it before parsing.
    let version = tag.strip_prefix('v').unwrap_or(tag);
    Version::parse(version).map_err(|e| format!("invalid release tag '{tag}': {e}"))
}

/// Compare two semver strings (e.g. "0.4.2" > "0.4.1").
/// Returns true if `a > b`.
pub(crate) fn version_gt(a: &str, b: &str) -> bool {
    match (Version::parse(a), Version::parse(b)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

// ── Self-update helpers ──────────────────────────────────────────

/// Asset file name for the current platform, e.g. "crabot-windows-x86_64.zip".
fn platform_asset_name() -> Result<String, UpdateFailure> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let ext = if os == "windows" { "zip" } else { "tar.gz" };
    // GitHub release asset naming: crabot-{os}-{arch}.{ext}
    match (os, arch) {
        ("windows", "x86_64")
        | ("linux", "x86_64")
        | ("macos", "x86_64")
        | ("macos", "aarch64") => Ok(format!("crabot-{os}-{arch}.{ext}")),
        _ => {
            tracing::warn!("unsupported platform: {os}-{arch}");
            Err(UpdateFailure::UnsupportedPlatform)
        }
    }
}

/// Full download URL for a release asset.
fn asset_download_url(version: &str, asset_name: &str) -> String {
    format!("{RELEASES_URL}/download/v{version}/{asset_name}")
}

/// Download percentage when the total is known and non-zero.
pub(crate) fn progress_percent(downloaded: u64, total: Option<u64>) -> Option<u32> {
    total
        .filter(|t| *t > 0)
        .map(|t| (downloaded.saturating_mul(100) / t).min(100) as u32)
}

/// Check for a newer version, then download and extract it, calling
/// `on_progress` with `(downloaded_bytes, total_bytes)` per body chunk.
pub(crate) async fn check_and_download(
    on_progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<PathBuf, UpdateFailure> {
    let version = match check_for_updates().await {
        UpdateCheckOutcome::Available(version) => version,
        UpdateCheckOutcome::UpToDate => return Err(UpdateFailure::NoNewerVersion),
        UpdateCheckOutcome::Failed(failure) => return Err(failure),
    };
    download_and_extract(version, on_progress).await
}

/// Download `version`, extract it to a temp dir, and return the executable path.
async fn download_and_extract(
    version: String,
    mut on_progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<PathBuf, UpdateFailure> {
    tracing::info!(version = %version, "downloading crabot update");
    let asset_name = platform_asset_name()?;
    let url = asset_download_url(&version, &asset_name);

    // Stream the body chunk-by-chunk so the UI can report download progress.
    let client = reqwest::Client::builder()
        .user_agent(crabot::app_title())
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| {
            log_failure(
                "update download failed: HTTP client error",
                e,
                UpdateFailure::Unknown,
            )
        })?;
    let mut response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| log_failure("update download failed", e, UpdateFailure::Network))?
        .error_for_status()
        .map_err(|e| {
            let failure = e
                .status()
                .map_or(UpdateFailure::Network, failure_from_status);
            log_failure("update download failed", e, failure)
        })?;
    let total = response.content_length();
    let mut downloaded = 0;
    let mut bytes = Vec::with_capacity(total.unwrap_or(0).min(64 * 1024 * 1024) as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| log_failure("update download failed", e, UpdateFailure::Network))?
    {
        downloaded += chunk.len() as u64;
        bytes.extend_from_slice(&chunk);
        on_progress(downloaded, total);
    }
    tracing::debug!(version = %version, bytes = bytes.len(), "update downloaded");

    // Extraction is blocking; the unique temp dir auto-cleans on failure
    // and when the next update replaces it.
    let extract_dir = tokio::task::spawn_blocking(move || {
        let dir = tempfile::Builder::new()
            .prefix("crabot-update-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let archive_path = dir.path().join(&asset_name);
        std::fs::write(&archive_path, &bytes).map_err(|e| e.to_string())?;
        if asset_name.ends_with(".zip") {
            extract_zip(&archive_path, dir.path())?;
        } else {
            extract_tar_gz(&archive_path, dir.path())?;
        }
        let _ = std::fs::remove_file(&archive_path);
        Ok::<_, String>(dir)
    })
    .await
    .map_err(|e| log_failure("update extraction failed", e, UpdateFailure::FileSystem))?
    .map_err(|e| log_failure("update extraction failed", e, UpdateFailure::FileSystem))?;

    // Keep the dir alive: the exe path must stay valid until restart.
    let exe = find_executable(extract_dir.path())
        .map_err(|e| log_failure("update extraction failed", e, UpdateFailure::FileSystem))?;
    *crabot::lock(&EXTRACT_DIR) = Some(extract_dir);
    Ok(exe)
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    zip.extract(dest).map_err(|e| e.to_string())?;
    Ok(())
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(gz);
    tar.unpack(dest).map_err(|e| e.to_string())?;
    Ok(())
}

/// Find the extracted executable inside the extraction directory.
fn find_executable(dir: &Path) -> Result<PathBuf, String> {
    let exe_name = if cfg!(windows) {
        "crabot.exe"
    } else {
        "crabot"
    };
    let bare_name = exe_name.trim_end_matches(".exe");
    for entry in walkdir(dir, 0) {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == exe_name || name == bare_name {
            return Ok(entry.path());
        }
    }
    Err(format!(
        "executable '{exe_name}' not found in {}",
        dir.display()
    ))
}

/// Parent directory, with the path included in the error.
fn parent_dir(path: &Path) -> Result<&Path, String> {
    path.parent()
        .ok_or_else(|| format!("no parent directory for {}", path.display()))
}

/// Rename `from` to `to`, reporting both paths on failure.
fn rename_file(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to)
        .map_err(|e| format!("failed to move {} to {}: {e}", from.display(), to.display()))
}

/// Copy `from` over `to`, reporting both paths on failure.
fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("failed to copy {} to {}: {e}", from.display(), to.display()))
}

/// Install an extracted update: copy every file beside the new exe into the
/// running exe's directory. The current exe is renamed to `.old` first because
/// Windows locks it; the next update removes that leftover.
pub(crate) fn install_update(new_exe: &Path) -> Result<(), UpdateFailure> {
    let current = std::env::current_exe().map_err(install_failed)?;
    let target_dir = parent_dir(&current).map_err(install_failed)?;

    let mut backup = current.clone().into_os_string();
    backup.push(".old");
    let backup = PathBuf::from(backup);
    if let Err(e) = std::fs::remove_file(&backup)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %backup.display(), "failed to remove stale backup: {e}");
    }
    // Companion files sit beside the archive's exe, which marks the package root.
    let source_dir = parent_dir(new_exe).map_err(install_failed)?;
    rename_file(&current, &backup).map_err(install_failed)?;

    let copied = copy_tree(source_dir, target_dir, new_exe)
        .and_then(|count| copy_file(new_exe, &current).map(|()| count));
    match copied {
        Ok(files) => {
            tracing::info!(
                dir = %target_dir.display(),
                files = files + 1,
                "installed update files"
            );
            let _ = crabot::lock(&EXTRACT_DIR).take();
            Ok(())
        }
        Err(e) => {
            // Restore the original so the running app stays functional.
            if let Err(restore) = rename_file(&backup, &current) {
                tracing::error!(
                    backup = %backup.display(),
                    exe = %current.display(),
                    "failed to restore the original executable: {restore}"
                );
            }
            Err(install_failed(e))
        }
    }
}

/// Copy every file under `src` into `dst`, preserving relative paths and
/// overwriting existing files; `skip` is left out. Returns the file count.
fn copy_tree(src: &Path, dst: &Path, skip: &Path) -> Result<usize, String> {
    let mut copied = 0;
    let entries = std::fs::read_dir(src)
        .map_err(|e| format!("failed to read directory {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry in {}: {e}", src.display()))?;
        let path = entry.path();
        let dest = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to inspect {}: {e}", path.display()))?;
        if file_type.is_dir() {
            std::fs::create_dir_all(&dest)
                .map_err(|e| format!("failed to create directory {}: {e}", dest.display()))?;
            copied += copy_tree(&path, &dest, skip)?;
        } else if file_type.is_file() && path != skip {
            copy_file(&path, &dest)?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Shallow recursive walk of a directory (max depth 3).
fn walkdir(dir: &Path, depth: u32) -> Vec<Result<std::fs::DirEntry, std::io::Error>> {
    let mut out = Vec::new();
    if depth > 3 {
        return out;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && depth < 3 {
                out.extend(walkdir(&e.path(), depth + 1));
            }
            out.push(Ok(e));
        }
    }
    out
}
