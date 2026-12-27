//! Version-check banner for newer GitHub releases.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use gpui_kit::base::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _};
use gpui_kit::{
    AnyElement, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, div, px,
};
use semver::Version;

use crate::app::{Message, OverlayEvent};
use crate::widgets::on_message;
use crabot::i18n::Lang;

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
    /// Failed — check stderr for details.
    Failed,
}

/// Query GitHub for the latest stable release of Crabot.
/// Returns `Some(version)` if a newer version exists, `None` otherwise.
pub(crate) async fn check_for_updates() -> Option<String> {
    let client = reqwest::Client::builder()
        .user_agent(crabot::app_title())
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    // `/releases/latest` redirects (302) to `/releases/tag/v{version}`.
    let response = client
        .get(format!("{RELEASES_URL}/latest"))
        .send()
        .await
        .ok()?;
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)?
        .to_str()
        .ok()?;
    // GitHub tags are prefixed with "v" (e.g. "v0.4.2"); strip it before parsing.
    let tag = location.rsplit('/').next()?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let latest = Version::parse(version).ok()?;
    let current = Version::parse(CURRENT_VERSION).ok()?;
    (latest > current).then(|| latest.to_string())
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
fn platform_asset_name() -> Result<String, String> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let ext = if os == "windows" { "zip" } else { "tar.gz" };
    // GitHub release asset naming: crabot-{os}-{arch}.{ext}
    match (os, arch) {
        ("windows", "x86_64")
        | ("linux", "x86_64")
        | ("macos", "x86_64")
        | ("macos", "aarch64") => Ok(format!("crabot-{os}-{arch}.{ext}")),
        _ => Err(format!("Unsupported platform: {os}-{arch}")),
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
) -> Result<PathBuf, String> {
    let version = check_for_updates()
        .await
        .ok_or_else(|| "No newer version available".to_string())?;
    download_and_extract(version, on_progress).await
}

/// Download `version`, extract it to a temp dir, and return the executable path.
pub(crate) async fn download_and_extract(
    version: String,
    mut on_progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<PathBuf, String> {
    tracing::info!(version = %version, "downloading crabot update");
    let asset_name = platform_asset_name()?;
    let url = asset_download_url(&version, &asset_name);

    // Stream the body chunk-by-chunk so the UI can report download progress.
    let mut response = reqwest::Client::builder()
        .user_agent(crabot::app_title())
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?
        .get(&url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let total = response.content_length();
    let mut downloaded = 0;
    let mut bytes = Vec::with_capacity(total.unwrap_or(0).min(64 * 1024 * 1024) as usize);
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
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
    .map_err(|e| e.to_string())??;

    // Keep the dir alive: the exe path must stay valid until restart.
    let exe = find_executable(extract_dir.path())?;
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
pub(crate) fn install_update(new_exe: &Path) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let target_dir = parent_dir(&current)?;
    // Companion files sit beside the archive's exe, which marks the package root.
    let source_dir = parent_dir(new_exe)?;

    let mut backup = current.clone().into_os_string();
    backup.push(".old");
    let backup = PathBuf::from(backup);
    if let Err(e) = std::fs::remove_file(&backup)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %backup.display(), "failed to remove stale backup: {e}");
    }
    rename_file(&current, &backup)?;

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
            Err(e)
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

/// Renders the "new version available" banner at the top of the window.
pub(crate) fn update_banner(
    latest: &str,
    download_state: &UpdateDownloadState,
    lang: Lang,
    root: &WeakEntity<crate::app_view::AppView>,
) -> AnyElement {
    let message = lang
        .tr("🆕  Crabot v{latest} is available! (current: v{CURRENT_VERSION})")
        .replace("{latest}", latest)
        .replace("{CURRENT_VERSION}", CURRENT_VERSION);
    let notes_btn = Button::new("update-release-notes")
        .ghost()
        .small()
        .label(lang.tr("View Release Notes"))
        .on_click(on_message(
            root,
            Message::Overlay(OverlayEvent::OpenReleaseNotes),
        ));

    let action: AnyElement = match download_state {
        UpdateDownloadState::Idle => Button::new("update-install")
            .primary()
            .small()
            .label(lang.tr("Install New Version"))
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::InstallUpdate),
            ))
            .into_any_element(),
        UpdateDownloadState::Failed => Button::new("update-retry")
            .small()
            .label(lang.tr("Update Failed"))
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::InstallUpdate),
            ))
            .into_any_element(),
        UpdateDownloadState::InProgress { downloaded, total } => {
            let prefix = lang.tr("⏳ Downloading…");
            let percent = progress_percent(*downloaded, *total);
            let label = match percent {
                Some(pct) => format!("{prefix} {pct}%"),
                None => format!("{prefix} {:.1} MB", *downloaded as f64 / 1_048_576.0),
            };
            let bar = match percent {
                Some(pct) => Progress::new("update-progress")
                    .w(px(100.0))
                    .value(pct as f32),
                None => Progress::new("update-progress").w(px(100.0)).loading(true),
            };
            h_flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("update-downloading")
                        .small()
                        .label(label)
                        .disabled(true),
                )
                .child(bar)
                .into_any_element()
        }
        UpdateDownloadState::ReadyToRestart(_) => Button::new("update-restart")
            .primary()
            .small()
            .label(lang.tr("Restart to Update"))
            .on_click(on_message(
                root,
                Message::Overlay(OverlayEvent::RestartFromUpdate),
            ))
            .into_any_element(),
    };

    let dismiss = Button::new("update-dismiss")
        .ghost()
        .xsmall()
        .icon(IconName::Close)
        .accessibility_label(lang.tr("Dismiss"))
        .tooltip(lang.tr("Dismiss"))
        .on_click(on_message(
            root,
            Message::Overlay(OverlayEvent::DismissUpdateBanner),
        ));

    div()
        .w_full()
        .p_2()
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Label::new(message)))
                .child(notes_btn)
                .child(action)
                .child(dismiss),
        )
        .into_any_element()
}
