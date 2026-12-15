//! Gitignore-style glob filter shared by `find` and `search`'s `glob` argument.
//! Uses [`ignore`]'s override matcher (ripgrep's `-g`).

use std::ffi::OsStr;
use std::path::Path;

use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};

/// Glob syntax help shared by the `find` and `search` tool schemas.
pub const GLOB_SYNTAX_HELP: &str = "Bare patterns match file names at any depth; `**` crosses directories; patterns with '/' match workspace-relative paths; a leading '!' excludes matches (a directory name also excludes everything beneath it); '\\' is a path separator, so write a literal leading '#' or '!' as '\\#' or '\\!'. Matching is case-insensitive unless the pattern contains an uppercase character.";

/// A compiled set of glob patterns anchored at the workspace root.
#[derive(Clone)]
pub struct GlobFilter {
    overrides: Override,
    whitelists: bool,
}

impl GlobFilter {
    /// Compile `patterns` relative to `workspace`; backslashes are separators
    /// and matching is case-insensitive unless a pattern has ASCII uppercase.
    pub fn new(patterns: &[&str], workspace: &Path) -> Result<Self, String> {
        let mut builder = OverrideBuilder::new(workspace);
        for pattern in patterns {
            let pattern = normalize(pattern);
            let case_insensitive = !pattern.chars().any(|c| c.is_ascii_uppercase());
            builder
                .case_insensitive(case_insensitive)
                .map_err(glob_error)?;
            builder.add(&pattern).map_err(glob_error)?;
        }
        let overrides = builder.build().map_err(glob_error)?;
        // Comments and blank lines compile to no globs, so reject an empty filter.
        if overrides.is_empty() {
            return Err(
                "Glob pattern error: empty, blank, or '#'-prefixed patterns match nothing \
                 (write a literal leading '#' or '!' as '\\#' or '\\!')"
                    .into(),
            );
        }
        // Count compiled globs so dropped comments never look like whitelists.
        let whitelists = overrides.num_whitelists() > 0;
        Ok(Self {
            overrides,
            whitelists,
        })
    }

    /// Configure a walk that prunes non-matching files with the override matcher.
    /// A whitelist glob disables standard filters so it can reach hidden and
    /// gitignored files; `.git` stays skipped.
    pub(crate) fn apply_to(&self, builder: &mut WalkBuilder) {
        self.configure_walk(builder);
        builder.overrides(self.overrides.clone());
    }

    /// Traversal settings without the override matcher, for callers that judge
    /// each file with [`GlobFilter::excluded`].
    pub(crate) fn configure_walk(&self, builder: &mut WalkBuilder) {
        builder.standard_filters(!self.whitelists);
        if self.whitelists {
            builder.filter_entry(|entry| entry.file_name() != OsStr::new(".git"));
        }
    }

    /// Whether the file `rel` (workspace-relative, `/`-separated) is excluded.
    /// Ancestors are checked too, so `!target/` or `!target` excludes everything
    /// beneath it, matching gitignore and `find`.
    pub fn excluded(&self, rel: &str) -> bool {
        let path = Path::new(rel);
        if self.overrides.matched(path, false).is_ignore() {
            return true;
        }
        path.ancestors()
            .skip(1)
            .any(|dir| !dir.as_os_str().is_empty() && self.overrides.matched(dir, true).is_ignore())
    }
}

/// `\` is a path separator except a leading `\#`/`\!` gitignore escape.
fn normalize(pattern: &str) -> String {
    match pattern.strip_prefix('\\') {
        Some(rest) if rest.starts_with(['#', '!']) => format!("\\{}", rest.replace('\\', "/")),
        _ => pattern.replace('\\', "/"),
    }
}

fn glob_error(e: ignore::Error) -> String {
    format!("Glob pattern error: {e}")
}
