use std::path::Path;
use std::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use serde_json::{Value, json};

use crate::lock;
use crate::{
    GlobFilter, Tool, canonical_workspace, make_workspace_relative, required_str,
    resolve_optional_path, tool_limits,
};

pub struct FindTool;

impl Tool for FindTool {
    fn name(&self) -> &str {
        "find"
    }

    fn description(&self) -> &str {
        "List files matching a glob before reading or editing. Returns sorted, workspace-relative paths."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Gitignore-style glob, e.g. `*.rs` or `src/**/*.ts`. Bare patterns match basenames; `!` excludes."
                },
                "path": {
                    "type": "string",
                    "description": "Directory to search (default: workspace root)."
                }
            },
            "required": ["pattern"]
        })
    }

    fn execute_inner(
        &self,
        args: &Value,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        execute(args, workspace, cancel)
    }
}

pub(super) fn execute(
    args: &Value,
    workspace: &Path,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let max_lines = tool_limits().find_max_lines;
    let canonical = canonical_workspace(workspace);
    let workspace = canonical.as_path();

    let pattern_str = required_str(args, "pattern")?;
    // `resolve_optional_path` canonicalizes, so the target already exists.
    let search_path = resolve_optional_path(args, workspace)?;
    // The walker never filters its own root, so a file target would bypass the
    // pattern; only directories are accepted.
    if !search_path.is_dir() {
        return Err(format!(
            "Path is not a directory: {}",
            make_workspace_relative(&search_path, workspace)
        ));
    }

    let filter = GlobFilter::new(&[pattern_str], workspace)?;
    let (tx, rx) = mpsc::channel::<String>();
    let root_error = Mutex::new(None);
    // Capture references only: the visitor closures are moved onto worker threads.
    let (tx, root_error) = (&tx, &root_error);

    let mut builder = ignore::WalkBuilder::new(&search_path);
    filter.apply_to(&mut builder);
    builder.build_parallel().run(move || {
        Box::new(move |result| {
            if cancel.is_cancelled() {
                return ignore::WalkState::Quit;
            }
            match result {
                // Skip unreadable entries, except an IO error on the search root
                // itself, which makes the whole result unreliable.
                Err(err) => {
                    if err.depth() == Some(0) && !err.is_partial() {
                        *lock(root_error) = Some(err.to_string());
                        return ignore::WalkState::Quit;
                    }
                    tracing::debug!(%err, "skipping unreadable entry while walking");
                }
                Ok(entry) => {
                    if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                        return ignore::WalkState::Continue;
                    }
                    let rel = make_workspace_relative(entry.path(), workspace);
                    let _ = tx.send(rel);
                }
            }
            ignore::WalkState::Continue
        })
    });

    if cancel.is_cancelled() {
        return Err(crate::CANCEL_REASON.into());
    }
    let root_err = lock(root_error).take();
    if let Some(err) = root_err {
        return Err(format!("Walk error: {err}"));
    }

    let mut results: Vec<String> = rx.try_iter().collect();
    if results.is_empty() {
        return Ok("No files matched.".into());
    }
    results.sort();
    let total = results.len();
    if total > max_lines {
        let skipped = total - max_lines;
        results.truncate(max_lines);
        return Ok(format!(
            "{}\n\n... [{skipped} lines truncated ({total} total, shows first {max_lines})] ...",
            results.join("\n")
        ));
    }

    Ok(crate::truncate_output(results.join("\n")))
}
