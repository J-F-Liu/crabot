//! Resolve a crate's source directory from `Cargo.lock` and the cargo cache.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use semver::Version;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    CANCEL_REASON, Tool, cargo_home, convert_path_to_unix_style, detach_child, required_str,
    sanitize_child_env,
};

/// Find the local source directory of a dependency in the cargo cache.
pub struct CrateSourceTool;

impl Tool for CrateSourceTool {
    fn name(&self) -> &str {
        "crate_source"
    }

    fn description(&self) -> &str {
        "Locate the local source directory of a crate listed in the workspace's Cargo.lock, without scanning the cache. Supports registry, Git, and path dependencies. Use this tool before inspecting dependency source code. If the crate is not listed in Cargo.lock, or the project has no lockfile, return the newest cached source directory instead. If the source is missing, run cargo fetch and retry."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "crate": {
                    "type": "string",
                    "description": "Name of the crate to locate (e.g. 'bevy', 'serde', 'nalgebra'); 'name@version' picks an exact or partial locked version. Without a version, the crate must be locked exactly once."
                }
            },
            "required": ["crate"]
        })
    }

    fn execute_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let spec = required_str(args, "crate")?.trim();
        if spec.is_empty() {
            return Err("Missing 'crate' argument".into());
        }
        let path = resolve(spec, workspace, &cargo_home(workspace), cancel)?;
        // Keep the Unix-style path the previous custom tool returned.
        Ok(convert_path_to_unix_style(&path))
    }
}

/// A requested crate and an optional exact or partial version.
struct CrateSpec<'a> {
    name: &'a str,
    version: Option<&'a str>,
}

impl<'a> CrateSpec<'a> {
    fn parse(spec: &'a str) -> Self {
        if let Some((name, version)) = spec.split_once('@')
            && !name.is_empty()
        {
            return Self {
                name,
                version: (!version.is_empty()).then_some(version),
            };
        }
        Self {
            name: spec,
            version: None,
        }
    }

    fn accepts(&self, version: &Version) -> bool {
        self.version
            .is_none_or(|wanted| version_matches(version, wanted))
    }
}

fn resolve(
    spec: &str,
    workspace: &Path,
    cargo_home: &Path,
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    let requested = CrateSpec::parse(spec);
    check_cancel(cancel)?;

    let Some(lock_path) = find_lock(workspace) else {
        return cached_fallback(spec, &requested, None, workspace, cargo_home, cancel);
    };
    let lock = fs::read_to_string(&lock_path)
        .map_err(|e| format!("crate_source: failed to read {}: {e}", lock_path.display()))?;
    let locked: Vec<LockedPackage> = parse_lock(&lock)
        .into_iter()
        .filter(|package| names_equal(&package.name, requested.name))
        .filter(|package| {
            Version::parse(&package.version).is_ok_and(|version| requested.accepts(&version))
        })
        .collect();
    if locked.is_empty() {
        return cached_fallback(
            spec,
            &requested,
            Some(&lock_path),
            workspace,
            cargo_home,
            cancel,
        );
    }
    if locked.len() > 1 {
        let mut versions: Vec<&str> = locked
            .iter()
            .map(|package| package.version.as_str())
            .collect();
        versions.sort_by_key(|version| Version::parse(version).ok());
        return Err(format!(
            "crate_source: {spec} matches multiple locked versions ({}); specify crate@version",
            versions.join(", ")
        ));
    }

    let package = &locked[0];
    let path = locate_locked(package, workspace, cargo_home, cancel);
    check_cancel(cancel)?;
    path.ok_or_else(|| source_unavailable(package))
}

fn check_cancel(cancel: &CancellationToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err(CANCEL_REASON.into())
    } else {
        Ok(())
    }
}

fn source_unavailable(package: &LockedPackage) -> String {
    let message = format!(
        "crate_source: {} {} is locked but its source directory was not found",
        package.name, package.version
    );
    match package.source.as_deref() {
        Some(source) if is_crates_io(source) => format!(
            "{message}; run `cargo fetch` or download https://crates.io/api/v1/crates/{}/{}/download",
            package.name, package.version
        ),
        Some(_) => format!("{message}; run `cargo fetch` first"),
        None => format!(
            "{message}; it is a path dependency, so check that its `path` in Cargo.toml points to an existing crate"
        ),
    }
}

/// Source of a crate no lock lists: its newest cached copy, else an error.
fn cached_fallback(
    spec: &str,
    requested: &CrateSpec,
    lock_path: Option<&Path>,
    workspace: &Path,
    cargo_home: &Path,
    cancel: &CancellationToken,
) -> Result<PathBuf, String> {
    let cached = cached_registry_copies(cargo_home, requested, cancel);
    check_cancel(cancel)?;
    cached
        .into_iter()
        .next()
        .ok_or_else(|| not_resolved(spec, lock_path, workspace))
}

/// Error for a crate neither the lock nor the cargo cache provides.
fn not_resolved(spec: &str, lock_path: Option<&Path>, workspace: &Path) -> String {
    let searched = match lock_path {
        Some(lock) => convert_path_to_unix_style(lock),
        None => format!(
            "the cargo cache (no Cargo.lock in {} or any parent)",
            convert_path_to_unix_style(workspace)
        ),
    };
    format!(
        "crate_source: {spec} is not in {searched}; check the spelling or a renamed dependency, or run `cargo fetch` in the project that depends on it"
    )
}

fn is_crates_io(source: &str) -> bool {
    source.starts_with("registry+https://github.com/rust-lang/crates.io-index")
        || source.starts_with("sparse+https://index.crates.io")
}

fn locate_locked(
    package: &LockedPackage,
    workspace: &Path,
    cargo_home: &Path,
    cancel: &CancellationToken,
) -> Option<PathBuf> {
    match package.source.as_deref() {
        Some(source) if source.starts_with("registry+") || source.starts_with("sparse+") => {
            find_registry_dir(cargo_home, &package.name, &package.version)
        }
        Some(source) if source.starts_with("git+") => find_git_checkout(cargo_home, source)
            .and_then(|root| find_locked_package(&root, &package.name, &package.version, 8)),
        Some(source) if !source.starts_with("path+") => None,
        _ => find_path_dependency(workspace, package, cancel),
    }
}

fn find_lock(workspace: &Path) -> Option<PathBuf> {
    workspace
        .ancestors()
        .map(|dir| dir.join("Cargo.lock"))
        .find(|path| path.is_file())
}

#[derive(Default)]
struct LockedPackage {
    name: String,
    version: String,
    source: Option<String>,
}

fn parse_lock(text: &str) -> Vec<LockedPackage> {
    text.split("[[package]]")
        .skip(1)
        .map(|section| {
            let mut package = LockedPackage::default();
            for line in section.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    break;
                }
                if let Some(value) = lock_value(line, "name") {
                    package.name = value;
                } else if let Some(value) = lock_value(line, "version") {
                    package.version = value;
                } else if let Some(value) = lock_value(line, "source") {
                    package.source = Some(value);
                }
            }
            package
        })
        .filter(|package| !package.name.is_empty() && !package.version.is_empty())
        .collect()
}

fn lock_value(line: &str, key: &str) -> Option<String> {
    let value = line.strip_prefix(key)?.strip_prefix(" = ")?.trim();
    Some(value.strip_prefix('"')?.strip_suffix('"')?.to_string())
}

/// Match an exact version or a partial `1` / `1.2` prefix.
fn version_matches(version: &Version, wanted: &str) -> bool {
    if let Ok(exact) = Version::parse(wanted) {
        return version == &exact;
    }
    let parts: Vec<&str> = wanted.split('.').collect();
    if parts.len() > 3 {
        return false;
    }
    let mut numbers = [0_u64; 3];
    for (index, part) in parts.iter().enumerate() {
        let Ok(number) = part.parse::<u64>() else {
            return false;
        };
        numbers[index] = number;
    }
    version.major == numbers[0]
        && (parts.len() < 2 || version.minor == numbers[1])
        && (parts.len() < 3 || version.patch == numbers[2])
}

fn names_equal(left: &str, right: &str) -> bool {
    left == right || left.replace('-', "_") == right.replace('-', "_")
}

/// The `-` and `_` spellings cargo treats as the same crate name.
fn name_spellings(name: &str) -> Vec<String> {
    let mut spellings = vec![name.to_string()];
    for spelling in [name.replace('-', "_"), name.replace('_', "-")] {
        if !spellings.contains(&spelling) {
            spellings.push(spelling);
        }
    }
    spellings
}

/// Immediate subdirectories of `path`.
fn subdirs(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn registry_src_roots(cargo_home: &Path) -> Vec<PathBuf> {
    subdirs(&cargo_home.join("registry").join("src"))
}

/// Source directory of a locked registry package in the cargo cache.
fn find_registry_dir(cargo_home: &Path, name: &str, version: &str) -> Option<PathBuf> {
    let requested = CrateSpec {
        name,
        version: Some(version),
    };
    registry_src_roots(cargo_home).into_iter().find_map(|root| {
        registry_candidates(&root, &requested)
            .into_iter()
            .next()
            .map(|(_, path)| path)
    })
}

/// Cached registry sources of a crate no lock lists, newest first.
fn cached_registry_copies(
    cargo_home: &Path,
    requested: &CrateSpec,
    cancel: &CancellationToken,
) -> Vec<PathBuf> {
    let mut found: Vec<(Version, PathBuf)> = Vec::new();
    for root in registry_src_roots(cargo_home) {
        if cancel.is_cancelled() {
            break;
        }
        found.extend(registry_candidates(&root, requested));
    }
    found.sort_by(|left, right| right.0.cmp(&left.0));
    found.dedup_by(|left, right| left.0 == right.0);
    found.into_iter().map(|(_, path)| path).collect()
}

/// The directory really holds this package, not a coincidental name prefix.
fn manifest_matches(path: &Path, name: &str) -> bool {
    manifest_package(&path.join("Cargo.toml")).is_some_and(|(found, _)| names_equal(&found, name))
}

/// `(version, dir)` candidates in one `registry/src` root; only name matches
/// read their manifest.
fn registry_candidates(root: &Path, requested: &CrateSpec) -> Vec<(Version, PathBuf)> {
    let spellings = name_spellings(requested.name);
    if let Some(wanted) = requested.version
        && let Ok(exact) = Version::parse(wanted)
    {
        return spellings
            .iter()
            .map(|name| root.join(format!("{name}-{wanted}")))
            .filter(|path| manifest_matches(path, requested.name))
            .map(|path| (exact.clone(), path))
            .collect();
    }
    let prefixes: Vec<String> = spellings.iter().map(|name| format!("{name}-")).collect();
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let rest = prefixes
                .iter()
                .find_map(|prefix| name.strip_prefix(prefix.as_str()))?;
            let version = Version::parse(rest).ok()?;
            if !requested.accepts(&version) {
                return None;
            }
            let path = entry.path();
            manifest_matches(&path, requested.name).then_some((version, path))
        })
        .collect()
}

fn git_checkout_dirs(cargo_home: &Path) -> Vec<PathBuf> {
    subdirs(&cargo_home.join("git").join("checkouts"))
        .into_iter()
        .flat_map(|repo| subdirs(&repo))
        .collect()
}

fn find_git_checkout(cargo_home: &Path, source: &str) -> Option<PathBuf> {
    let short = source.rsplit_once('#')?.1.get(..7)?;
    git_checkout_dirs(cargo_home).into_iter().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(short))
    })
}

fn find_path_dependency(
    workspace: &Path,
    package: &LockedPackage,
    cancel: &CancellationToken,
) -> Option<PathBuf> {
    // `--no-deps` covers workspace members without resolving the whole graph.
    if let Some(path) = cargo_metadata_dir(workspace, &package.name, &package.version, true) {
        return Some(path);
    }
    if cancel.is_cancelled() {
        return None;
    }
    // A path dependency outside the workspace needs the full graph.
    cargo_metadata_dir(workspace, &package.name, &package.version, false)
}

fn cargo_metadata_dir(
    workspace: &Path,
    name: &str,
    wanted: &str,
    no_deps: bool,
) -> Option<PathBuf> {
    let mut command = Command::new("cargo");
    command
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if no_deps {
        command.arg("--no-deps");
    }
    sanitize_child_env(&mut command);
    detach_child(&mut command);

    let metadata: Value = serde_json::from_slice(&command.output().ok()?.stdout).ok()?;
    let packages = metadata.get("packages")?.as_array()?;
    metadata_package_dir(packages, name, wanted)
        .or_else(|| metadata_path_dependency_dir(packages, name, wanted))
}

/// Workspace members are listed as full `packages` entries.
fn metadata_package_dir(packages: &[Value], name: &str, wanted: &str) -> Option<PathBuf> {
    packages.iter().find_map(|package| {
        let package_name = package.get("name")?.as_str()?;
        let package_version = package.get("version")?.as_str()?;
        if !names_equal(package_name, name) {
            return None;
        }
        if let Ok(version) = Version::parse(package_version)
            && !wanted.is_empty()
            && !version_matches(&version, wanted)
        {
            return None;
        }
        let manifest = package.get("manifest_path")?.as_str()?;
        Path::new(manifest).parent().map(Path::to_path_buf)
    })
}

/// Path dependencies outside the workspace appear only in members' `dependencies` lists.
fn metadata_path_dependency_dir(packages: &[Value], name: &str, wanted: &str) -> Option<PathBuf> {
    packages
        .iter()
        .filter_map(|package| package.get("dependencies")?.as_array())
        .flatten()
        .filter_map(|dependency| dependency.get("path")?.as_str())
        .find_map(|path| {
            let dir = Path::new(path);
            let (found_name, found_version) = manifest_package(&dir.join("Cargo.toml"))?;
            if !names_equal(&found_name, name) {
                return None;
            }
            let version_ok = found_version
                .as_deref()
                .and_then(|found| Version::parse(found).ok())
                .is_none_or(|found| wanted.is_empty() || version_matches(&found, wanted));
            version_ok.then(|| dir.to_path_buf())
        })
}

/// Locate the locked package inside an exact git checkout.
fn find_locked_package(
    root: &Path,
    name: &str,
    version: &str,
    max_depth: usize,
) -> Option<PathBuf> {
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .standard_filters(true)
        .max_depth(Some(max_depth))
        .filter_entry(|entry| {
            !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !matches!(
                    entry.file_name().to_str(),
                    Some("target" | ".git" | ".agent" | "node_modules")
                )
        });
    for entry in builder.build().flatten() {
        if entry.file_name() != "Cargo.toml" {
            continue;
        }
        let Some((found_name, found_version)) = manifest_package(entry.path()) else {
            continue;
        };
        if !names_equal(&found_name, name) {
            continue;
        }
        if found_version
            .as_deref()
            .is_some_and(|found| found != version)
        {
            continue;
        }
        return entry.path().parent().map(Path::to_path_buf);
    }
    None
}

/// Read `name` and an optional `version` from a manifest's `[package]` section.
fn manifest_package(path: &Path) -> Option<(String, Option<String>)> {
    let text = fs::read_to_string(path).ok()?;
    let mut name = String::new();
    let mut version = None;
    let mut in_package = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some(value) = toml_string(line, "name") {
            name = value;
        } else if let Some(value) = toml_string(line, "version") {
            version = Some(value);
        }
    }
    (!name.is_empty()).then_some((name, version))
}

fn toml_string(line: &str, key: &str) -> Option<String> {
    let value = line
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim();
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .or_else(|| {
            value
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix('\''))
        })?;
    Some(value.to_string())
}
