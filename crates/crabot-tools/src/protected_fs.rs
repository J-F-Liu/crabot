//! Path policy for the `bash` tool's in-process VFS.
//!
//! Side logs track changed files and large files for resource-limit reports.
//!
//! `.git` and `.agent/sessions` live on the host, so a writable workspace mount
//! lets builtins and redirects destroy them; readonly sub-mounts do not help
//! because `rm -rf .agent` reaches them through the writable parent mount.
//!
//! Paths are mapped through the shared mount table, resolved on the host
//! (symlinked parents included), and compared as host paths so every VFS
//! spelling matches. Protected directories, their descendants, and their
//! ancestors are refused. Bridged host commands, the real `bash -c` fallback,
//! and the file tools bypass this VFS by design: this is a damage guard, not a
//! sandbox.

use std::collections::HashSet;
use std::io::{Error as IoError, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bashkit::{
    DirEntry, DirListing, FileReader, FileSystem, FileSystemExt, FsLimits, FsUsage, Metadata,
    ReadCharge, Result, SearchCapable, VfsSnapshot, WalkOptions, async_trait, normalize_path,
    vfs_join,
};

use super::convert_path_to_unix_style;
use super::mount_table::{self, MountPoint};
use crate::lock;

/// A VFS mount point and the real host directory it maps to.
pub(crate) struct MountRule {
    pub(crate) vfs: PathBuf,
    pub(crate) host: PathBuf,
}

impl MountPoint for MountRule {
    fn vfs_root(&self) -> &Path {
        &self.vfs
    }

    fn host_root(&self) -> &Path {
        &self.host
    }
}

/// Normalize a host path for comparison: forward slashes, Windows-insensitive case.
fn host_key(path: impl AsRef<Path>) -> String {
    let text = path.as_ref().to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

/// Most paths one list keeps; a recursive command can touch thousands.
pub(crate) const MAX_TRACKED_FILES: usize = 200;

/// Workspace files `bash` changed, first-touch ordered, deduped, capped.
pub(crate) struct WriteLog {
    /// Canonical host path of the workspace mount.
    workspace: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    files: Vec<String>,
    seen: HashSet<String>,
}

impl WriteLog {
    /// `workspace` is the canonical host path of the workspace mount.
    pub(crate) fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            state: Mutex::new(State::default()),
        }
    }

    /// Record `host` as changed.
    pub(crate) fn record(&self, host: &Path) {
        // Only the workspace matters; shell internals, /tmp, and host mounts are noise.
        let Ok(relative) = host.strip_prefix(&self.workspace) else {
            return;
        };
        let path = convert_path_to_unix_style(relative);
        if path.is_empty() {
            return;
        }

        let mut state = lock(&self.state);
        let State { files, seen } = &mut *state;
        // Stop recording at the cap; `seen` stays bounded with the list.
        if files.len() < MAX_TRACKED_FILES && seen.insert(path.clone()) {
            files.push(path);
        }
    }

    /// Changed files in first-touch order.
    pub(crate) fn modified(&self) -> Vec<String> {
        lock(&self.state).files.clone()
    }
}

/// Smallest file the budget-exhaustion report lists.
const LARGE_FILE_MIN_BYTES: u64 = 1024 * 1024;
/// Most large files tracked and reported per shell request.
const MAX_LARGE_FILES: usize = 5;

/// One file the shell has seen: dedupe key, display path, and largest size.
struct LargeEntry {
    key: String,
    path: String,
    size: u64,
}

/// Large files seen by the shell, named in resource-limit errors.
pub(crate) struct LargeFileLog {
    /// Canonical host path of the workspace mount.
    workspace: PathBuf,
    state: Mutex<Vec<LargeEntry>>,
}

impl LargeFileLog {
    /// `workspace` is the canonical host path of the workspace mount.
    pub(crate) fn new(workspace: PathBuf) -> Self {
        Self {
            workspace,
            state: Mutex::new(Vec::new()),
        }
    }

    /// Record `host` at `size` bytes; files below the floor are ignored.
    pub(crate) fn record(&self, host: &Path, size: u64) {
        if size < LARGE_FILE_MIN_BYTES {
            return;
        }
        let display =
            convert_path_to_unix_style(host.strip_prefix(&self.workspace).unwrap_or(host));
        if display.is_empty() {
            return;
        }
        let key = host_key(host);

        let mut files = lock(&self.state);
        if let Some(entry) = files.iter_mut().find(|entry| entry.key == key) {
            entry.size = entry.size.max(size);
            return;
        }
        files.push(LargeEntry {
            key,
            path: display,
            size,
        });
        if files.len() > MAX_LARGE_FILES {
            let Some((smallest, _)) = files.iter().enumerate().min_by_key(|(_, entry)| entry.size)
            else {
                return;
            };
            files.swap_remove(smallest);
        }
    }

    /// Error suffix naming the largest recorded files, empty when none.
    pub(crate) fn report(&self) -> String {
        let mut files = lock(&self.state);
        if files.is_empty() {
            return String::new();
        }
        files.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.size));
        let mut text = String::from("\nlargest files this bash call scanned:");
        for entry in files.iter() {
            text.push_str(&format!("\n  {} B  {}", entry.size, entry.path));
        }
        text
    }
}

/// Rejects protected metadata mutations and records file activity.
pub(crate) struct ProtectedFs {
    inner: Arc<dyn FileSystem>,
    mounts: Arc<[MountRule]>,
    /// Host paths of protected directories, `host_key` form.
    protected: Arc<[String]>,
    /// Workspace files changed by the shell.
    writes: Arc<WriteLog>,
    /// Large files seen by the shell.
    large_files: Arc<LargeFileLog>,
}

/// Least to most restrictive, so `max` picks the stricter zone.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Zone {
    /// Neither protected nor an ancestor.
    Other,
    /// Creating, deleting, or moving the path would take protected dirs with it.
    Ancestor,
    /// The path is protected or below it.
    Inside,
}

impl ProtectedFs {
    /// `workspace` must be the canonical host path of the workspace mount —
    /// the same value as its `MountRule::host` — so the protected keys always
    /// compare equal to resolved host paths. Re-canonicalizing here (with a
    /// fallback) could diverge from the mount rules on Windows verbatim paths
    /// and silently disable the policy.
    pub(crate) fn new(
        inner: Arc<dyn FileSystem>,
        mounts: Vec<MountRule>,
        workspace: &Path,
        writes: Arc<WriteLog>,
        large_files: Arc<LargeFileLog>,
    ) -> Self {
        let protected = [".git", ".agent/sessions"]
            .into_iter()
            .map(|relative| host_key(workspace.join(relative)))
            .collect();
        Self {
            inner,
            mounts: Arc::from(mounts),
            protected,
            writes,
            large_files,
        }
    }

    /// Deepest VFS mount match, mapped back to a host path.
    fn host_path(&self, path: &Path) -> Option<PathBuf> {
        let normalized = normalize_path(path);
        // VFS names are case-sensitive; only a Windows host is not.
        mount_table::host_path_of(&normalized, &self.mounts, cfg!(windows))
    }

    /// Resolve host links; a leaf link is followed only when `follow_last`.
    async fn resolve_host(host: &Path, follow_last: bool) -> PathBuf {
        match host.file_name() {
            Some(name) if !follow_last => {
                let parent = host.parent().unwrap_or(host);
                Self::canonical_or_nearest(parent).await.join(name)
            }
            _ => Self::canonical_or_nearest(host).await,
        }
    }

    /// Canonicalize the deepest existing ancestor, keeping the missing suffix.
    async fn canonical_or_nearest(path: &Path) -> PathBuf {
        for ancestor in path.ancestors() {
            if let Ok(canonical) = tokio::fs::canonicalize(ancestor).await {
                let mut resolved = canonical;
                if let Ok(rest) = path.strip_prefix(ancestor) {
                    resolved.push(rest);
                }
                return resolved;
            }
        }
        path.to_path_buf()
    }

    /// Zone of one host spelling.
    fn zone_of_host(&self, host: &Path) -> Zone {
        let host = host_key(host);
        let host = host.trim_end_matches('/');
        if self
            .protected
            .iter()
            .any(|p| host == p || has_prefix(host, p))
        {
            return Zone::Inside;
        }
        if self.protected.iter().any(|p| has_prefix(p, host)) {
            return Zone::Ancestor;
        }
        Zone::Other
    }

    /// Zone of a VFS path, before and after resolving host links.
    async fn zone(&self, path: &Path, follow_last: bool) -> Zone {
        let Some(host) = self.host_path(path) else {
            return Zone::Other;
        };
        let syntactic = self.zone_of_host(&host);
        if syntactic == Zone::Inside {
            return syntactic;
        }
        let resolved = Self::resolve_host(&host, follow_last).await;
        syntactic.max(self.zone_of_host(&resolved))
    }

    fn deny(op: &str, path: &Path) -> Result<()> {
        Err(IoError::new(
            ErrorKind::PermissionDenied,
            format!(
                "crabot: {op} is read-only for protected workspace metadata: {}",
                path.display()
            ),
        )
        .into())
    }

    /// Record a successful change of `path` after mapping it to its host path.
    fn record_write(&self, path: &Path) {
        if let Some(host) = self.host_path(path) {
            self.writes.record(&host);
        }
    }

    /// Record `path` in the large-file log once it reaches the reporting floor.
    fn observe(&self, path: &Path, size: u64) {
        if size >= LARGE_FILE_MIN_BYTES
            && let Some(host) = self.host_path(path)
        {
            self.large_files.record(&host, size);
        }
    }

    /// Record every entry at or above the reporting floor under `dir`.
    fn observe_entries(&self, dir: &Path, entries: &[DirEntry]) {
        for entry in entries {
            if entry.metadata.size >= LARGE_FILE_MIN_BYTES {
                self.observe(&vfs_join(dir, &entry.name), entry.metadata.size);
            }
        }
    }

    /// Entry creation/replacement also rejects ancestors.
    async fn allow_entry_write(&self, op: &str, path: &Path) -> Result<()> {
        if self.zone(path, true).await == Zone::Other {
            return Ok(());
        }
        Self::deny(op, path)
    }

    /// Metadata changes reject the protected paths themselves.
    async fn allow_metadata_write(&self, op: &str, path: &Path) -> Result<()> {
        if self.zone(path, true).await == Zone::Inside {
            return Self::deny(op, path);
        }
        Ok(())
    }
}

/// Whether `path` lies strictly below `prefix`.
fn has_prefix(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[async_trait]
impl FileSystemExt for ProtectedFs {
    fn usage(&self) -> FsUsage {
        self.inner.usage()
    }

    async fn mkfifo(&self, path: &Path, mode: u32) -> Result<()> {
        self.allow_entry_write("mkfifo", path).await?;
        self.inner.mkfifo(path, mode).await
    }

    fn limits(&self) -> FsLimits {
        self.inner.limits()
    }

    fn vfs_snapshot(&self) -> Option<VfsSnapshot> {
        self.inner.vfs_snapshot()
    }

    fn vfs_restore(&self, snapshot: &VfsSnapshot) -> Result<()> {
        self.inner.vfs_restore(snapshot)
    }

    fn backend_kind(&self) -> &'static str {
        self.inner.backend_kind()
    }
}

#[async_trait]
impl FileSystem for ProtectedFs {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>> {
        let bytes = self.inner.read_file(path).await?;
        self.observe(path, bytes.len() as u64);
        Ok(bytes)
    }

    async fn read_file_bounded(&self, path: &Path, charge: ReadCharge<'_>) -> Result<Vec<u8>> {
        let bytes = self.inner.read_file_bounded(path, charge).await?;
        self.observe(path, bytes.len() as u64);
        Ok(bytes)
    }

    async fn open_reader(&self, path: &Path) -> Result<Option<Box<dyn FileReader>>> {
        let reader = self.inner.open_reader(path).await?;
        if let Some(reader) = &reader {
            self.observe(path, reader.size());
        }
        Ok(reader)
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<()> {
        self.allow_entry_write("write", path).await?;
        self.inner.write_file(path, content).await?;
        self.record_write(path);
        Ok(())
    }

    async fn append_file(&self, path: &Path, content: &[u8]) -> Result<()> {
        self.allow_entry_write("append", path).await?;
        self.inner.append_file(path, content).await?;
        self.record_write(path);
        Ok(())
    }

    async fn mkdir(&self, path: &Path, recursive: bool) -> Result<()> {
        self.allow_entry_write("mkdir", path).await?;
        self.inner.mkdir(path, recursive).await
    }

    async fn remove(&self, path: &Path, recursive: bool) -> Result<()> {
        match self.zone(path, false).await {
            Zone::Inside => return Self::deny("remove", path),
            // `rm -rf .agent` / `rm -rf .` would delete protected descendants.
            Zone::Ancestor if recursive => return Self::deny("recursive remove", path),
            _ => {
                self.inner.remove(path, recursive).await?;
                self.record_write(path);
                Ok(())
            }
        }
    }

    async fn stat(&self, path: &Path) -> Result<Metadata> {
        let metadata = self.inner.stat(path).await?;
        self.observe(path, metadata.size);
        Ok(metadata)
    }

    async fn lstat(&self, path: &Path) -> Result<Metadata> {
        let metadata = self.inner.lstat(path).await?;
        self.observe(path, metadata.size);
        Ok(metadata)
    }

    async fn read_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        let entries = self.inner.read_dir(path).await?;
        self.observe_entries(path, &entries);
        Ok(entries)
    }

    async fn exists(&self, path: &Path) -> Result<bool> {
        self.inner.exists(path).await
    }

    async fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        if self.zone(from, false).await != Zone::Other {
            return Self::deny("rename", from);
        }
        if self.zone(to, true).await != Zone::Other {
            return Self::deny("rename", to);
        }
        self.inner.rename(from, to).await?;
        self.record_write(from);
        self.record_write(to);
        Ok(())
    }

    async fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        if self.zone(to, true).await != Zone::Other {
            return Self::deny("copy", to);
        }
        self.inner.copy(from, to).await?;
        self.record_write(to);
        Ok(())
    }

    async fn symlink(&self, target: &Path, link: &Path) -> Result<()> {
        self.allow_entry_write("symlink", link).await?;
        self.inner.symlink(target, link).await
    }

    async fn read_link(&self, path: &Path) -> Result<PathBuf> {
        self.inner.read_link(path).await
    }

    async fn chmod(&self, path: &Path, mode: u32) -> Result<()> {
        self.allow_metadata_write("chmod", path).await?;
        self.inner.chmod(path, mode).await
    }

    async fn set_modified_time(&self, path: &Path, time: bashkit::time::SystemTime) -> Result<()> {
        self.allow_metadata_write("touch", path).await?;
        self.inner.set_modified_time(path, time).await
    }

    fn as_search_capable(&self) -> Option<&dyn SearchCapable> {
        self.inner.as_search_capable()
    }

    async fn walk(&self, root: &Path, opts: WalkOptions) -> Result<Vec<DirListing>> {
        let listings = self.inner.walk(root, opts).await?;
        for listing in &listings {
            self.observe_entries(&listing.path, &listing.entries);
        }
        Ok(listings)
    }
}
