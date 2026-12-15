use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ignore::types::{Types, TypesBuilder};
use tokio_util::sync::CancellationToken;

use serde_json::{Value, json};

// Why grep-searcher over a naive read_to_string + regex::is_match loop:
//
// - Matcher: same regex-automata engine as `regex`, so pattern semantics are
//   unchanged.
// - Streaming scan: memory-mapped / incremental buffered reads; no
//   whole-file String allocation per file.
// - Early exit: stops scanning the moment the line cap or cancel token fires,
//   without having read the rest of the file.
// - Reused buffer: one search buffer across all files instead of an
//   allocation per file.
// - Single continuous pass: one matcher run per file vs per-line is_match
//   calls, keeping SIMD prefilters hot.
// - Binary detection: quits on the first NUL byte in the same pass, like rg,
//   instead of silently failing read_to_string.
// - Lossy UTF-8: files with invalid UTF-8 are searched rather than skipped,
//   so matches are never silently dropped (no false negatives).
// - Line handling: CRLF stripping, line numbers, and BOM sniffing done by
//   fuzz-tested ripgrep code.

use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder};

use crate::{
    GlobFilter, Tool, WHOLE_CARGO_REGISTRY_MESSAGE, canonical_workspace, cargo_home,
    is_whole_cargo_registry, make_workspace_relative, required_str, resolve_optional_path,
    tool_limits,
};

/// Reply when `glob`/`type` excluded every candidate file.
pub const NO_FILTERED_FILES_MESSAGE: &str = "No files matched the glob/type filters.";

/// Largest file `multiline` reads onto the heap; bigger files are skipped.
const MULTILINE_HEAP_LIMIT: usize = 64 * 1024 * 1024;

/// [`MULTILINE_HEAP_LIMIT`] in MiB, for messages and schema text.
fn multiline_heap_mb() -> usize {
    MULTILINE_HEAP_LIMIT / (1024 * 1024)
}

/// Bytes held back from result lines for the trailers `finish` appends, so the
/// byte cap bounds the whole reply instead of triggering head/tail truncation.
const TRAILER_RESERVE: usize = 512;

fn max_search_entries() -> usize {
    tool_limits().search_max_entries.max(1)
}

/// Byte budget for result lines, leaving room for the trailers `finish` adds.
fn result_budget() -> usize {
    tool_limits()
        .max_output_bytes
        .saturating_sub(TRAILER_RESERVE)
        .max(1)
}

pub struct SearchTool;

impl Tool for SearchTool {
    fn name(&self) -> &str {
        "search"
    }

    fn description(&self) -> &str {
        "Search file contents with a regex. Narrow with `path`, `glob`, or `type`; choose lines, paths, or counts with `output_mode`."
    }

    fn schema(&self) -> Value {
        let max = max_search_entries();
        json!({
            "type": "object",
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Regular expression (RE2 syntax) to match against file contents."
                },
                "path": {
                    "type": "string",
                    "description": "File or directory to search (default: workspace root), respecting .gitignore rules."
                },
                "output_mode": {
                    "type": "string",
                    "enum": ["content", "files_with_matches", "count"],
                    "description": "`content` (default): matching lines; `files_with_matches`: paths; `count`: per-file counts and a total."
                },
                "glob": {
                    "type": "string",
                    "description": "Gitignore-style file glob, using `find` syntax."
                },
                "type": {
                    "type": "string",
                    "description": "File type, e.g. `rust`, `py`, `ts`, or `json`."
                },
                "multiline": {
                    "type": "boolean",
                    "description": "Allow matches across lines (default: false); use `(?s)` for `.` to match newlines."
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Entries to skip for paging (default: 0)."
                },
                "head_limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": format!("Maximum entries to return (default and cap: {max}).")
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
        execute_search(args, workspace, cancel)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum OutputMode {
    #[default]
    Content,
    FilesWithMatches,
    Count,
}

impl OutputMode {
    fn parse(args: &Value) -> Result<Self, String> {
        match arg_text(args, "output_mode")? {
            None | Some("content") => Ok(Self::Content),
            Some("files_with_matches") => Ok(Self::FilesWithMatches),
            Some("count") => Ok(Self::Count),
            Some(other) => Err(format!(
                "Invalid 'output_mode' '{other}' (expected \"content\", \"files_with_matches\", or \"count\")"
            )),
        }
    }
}

/// Why searching one file failed.
enum SearchFileError {
    /// The file exceeds the multiline heap limit, in bytes.
    TooLarge(u64),
    /// Any other read or search failure.
    Io(io::Error),
}

impl From<io::Error> for SearchFileError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// One file-mode entry held back until the page can be listed in path order.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct PendingEntry {
    /// Workspace-relative path; the page sorts by it.
    rel: String,
    /// Rendered line: `rel` for `files_with_matches`, `rel:count` for `count`.
    line: String,
}

/// Accumulates the current page of results and the flags that shape the trailer.
#[derive(Default)]
struct SearchState {
    mode: OutputMode,
    offset: usize,
    head_limit: usize,
    multiline: bool,
    /// Candidates were collected and sorted by path, so `offset` continuation stays
    /// consistent; plain runs keep traversal order.
    paged: bool,
    /// A glob or type filter ran, which changes the empty-result wording.
    filtered: bool,
    /// Entries encountered, including the ones skipped by `offset`.
    seen: usize,
    /// Entries emitted on this page.
    kept: usize,
    /// Matches in every scanned file (`count` mode total).
    total_matches: usize,
    /// Regular files met during the walk, before the filters judged them.
    walked: usize,
    /// Candidate files that passed the filters.
    candidates: usize,
    /// Candidate files that could not be searched.
    skipped: usize,
    /// Candidate files skipped for exceeding the multiline heap limit.
    too_large: usize,
    /// Walk entries (directories or files) that could not be read.
    unreadable: usize,
    /// File-mode entries awaiting display order, and the bytes they will occupy.
    pending: Vec<PendingEntry>,
    pending_bytes: usize,
    /// Output bytes buffered for result lines before further entries are dropped as truncated.
    output_limit: usize,
    /// Any match was seen, even one skipped by `offset`.
    matched_any: bool,
    /// A match beyond this page was seen.
    truncated: bool,
    /// Truncation came from the byte budget, not the entry cap.
    byte_limited: bool,
    /// The page filled up; more matches may exist.
    limit_reached: bool,
    cancelled: bool,
    out: String,
}

impl SearchState {
    /// True once the page is full: no further entry can be kept.
    fn full(&self) -> bool {
        self.kept >= self.head_limit
    }

    /// Whether another entry fits; marks the output truncated when it does not.
    fn has_room(&mut self) -> bool {
        if self.full() {
            self.truncated = true;
            return false;
        }
        true
    }

    /// Mark the search cancelled and return true when `cancel` fired.
    fn check_cancel(&mut self, cancel: &CancellationToken) -> bool {
        if cancel.is_cancelled() {
            self.cancelled = true;
        }
        self.cancelled
    }

    /// Whether the walk must stop before the next file.
    fn stop_walk(&mut self, cancel: &CancellationToken) -> bool {
        if self.check_cancel(cancel) {
            return true;
        }
        // `count` scans every candidate so the total covers all matching files.
        if self.mode == OutputMode::Count {
            return false;
        }
        if self.truncated {
            return true;
        }
        if self.full() {
            self.limit_reached = true;
            return true;
        }
        false
    }

    /// Account for one file-level entry (`files_with_matches` / `count`); `count`
    /// appends `:matches`. Entries are held back so the page lists in path order.
    fn push_entry(&mut self, rel: &str, count: Option<usize>) {
        self.seen += 1;
        // Totals cover every scanned file, so a paged `count` reports the real total.
        self.total_matches += count.unwrap_or(0);
        if self.seen <= self.offset {
            return;
        }
        if self.full() {
            self.truncated = true;
            return;
        }
        let line = match count {
            Some(matches) => format!("{rel}:{matches}"),
            None => rel.to_string(),
        };
        let bytes = line.len() + 1;
        if self.pending_bytes + bytes > self.output_limit {
            self.truncated = true;
            self.byte_limited = true;
            return;
        }
        self.pending_bytes += bytes;
        self.pending.push(PendingEntry {
            rel: rel.to_string(),
            line,
        });
        self.kept += 1;
    }

    /// Search one candidate file of a directory walk; failures are counted and
    /// logged like `find`'s.
    fn search_candidate(
        &mut self,
        searcher: &mut Searcher,
        matcher: &RegexMatcher,
        path: &Path,
        rel: &str,
        cancel: &CancellationToken,
    ) {
        match self.search_file(searcher, matcher, path, rel, false, cancel) {
            Ok(()) => {}
            Err(SearchFileError::TooLarge(bytes)) => {
                self.too_large += 1;
                tracing::debug!(bytes, %rel, "file over the multiline heap limit; skipped");
            }
            Err(SearchFileError::Io(err)) => {
                self.skipped += 1;
                tracing::debug!(%err, %rel, "file could not be searched");
            }
        }
    }

    /// Reasons some files or entries were left out, shared by one-line replies
    /// and output trailers.
    fn skip_notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.skipped > 0 {
            notes.push(format!(
                "{} could not be searched",
                count_label(self.skipped, "file", "files")
            ));
        }
        if self.too_large > 0 {
            notes.push(format!(
                "{} skipped: over {} MiB for multiline search",
                count_label(self.too_large, "file", "files"),
                multiline_heap_mb()
            ));
        }
        if self.unreadable > 0 {
            notes.push(format!(
                "{} could not be read",
                count_label(self.unreadable, "entry", "entries")
            ));
        }
        notes
    }

    /// Semicolon-prefixed notes for one-line replies (`; N files could not be searched`).
    fn skipped_note(&self) -> String {
        let notes = self.skip_notes();
        if notes.is_empty() {
            String::new()
        } else {
            format!("; {}", notes.join("; "))
        }
    }

    /// `N entry/entries` in content mode and `N matching file(s)` in file modes,
    /// counting every matching entry met (including ones skipped by `offset`).
    fn seen_label(&self) -> String {
        if self.mode == OutputMode::Content {
            count_label(self.seen, "entry", "entries")
        } else {
            count_label(self.seen, "matching file", "matching files")
        }
    }

    /// `N entries matched` in content mode and `N matching file(s)` in file modes.
    fn matched_label(&self) -> String {
        if self.mode == OutputMode::Content {
            format!("{} matched", self.seen_label())
        } else {
            self.seen_label()
        }
    }

    /// `Total: N matches in M files`, for `count` mode.
    fn total_line(&self) -> String {
        format!(
            "Total: {} in {}",
            count_label(self.total_matches, "match", "matches"),
            count_label(self.seen, "file", "files")
        )
    }

    /// Search one file in the current mode; one entry is a matching line or
    /// merged multiline block in `content` mode and a file in the other modes.
    fn search_file(
        &mut self,
        searcher: &mut Searcher,
        matcher: &RegexMatcher,
        path: &Path,
        rel: &str,
        single_file: bool,
        cancel: &CancellationToken,
    ) -> Result<(), SearchFileError> {
        // Multiline search reads the whole file onto the heap; skip oversized
        // files up front so the skip is reported with its cause.
        if self.multiline {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if size > MULTILINE_HEAP_LIMIT as u64 {
                return Err(SearchFileError::TooLarge(size));
            }
        }
        match self.mode {
            OutputMode::Content => {
                let prefix = if single_file {
                    String::new()
                } else {
                    format!("{rel}:")
                };
                let multiline = self.multiline;
                let mut sink = Lossy(|line_no, text| {
                    self.matched_any = true;
                    if self.check_cancel(cancel) || !self.has_room() {
                        return Ok(false);
                    }
                    self.seen += 1;
                    if self.seen > self.offset {
                        let output_limit = self.output_limit;
                        let complete = push_match(
                            &mut self.out,
                            &prefix,
                            line_no,
                            text,
                            multiline,
                            output_limit,
                        );
                        self.kept += 1;
                        if !complete {
                            self.truncated = true;
                            self.byte_limited = true;
                            return Ok(false);
                        }
                    }
                    Ok(true)
                });
                searcher.search_path(matcher, path, &mut sink)?;
                Ok(())
            }
            OutputMode::FilesWithMatches => {
                let mut hit = false;
                let mut sink = Lossy(|_, _| {
                    hit = true;
                    Ok(false)
                });
                searcher.search_path(matcher, path, &mut sink)?;
                if hit {
                    self.matched_any = true;
                    if !self.check_cancel(cancel) {
                        self.push_entry(rel, None);
                    }
                }
                Ok(())
            }
            OutputMode::Count => {
                let mut matches = 0usize;
                let mut sink = Lossy(|_, _| {
                    matches += 1;
                    Ok(!self.check_cancel(cancel))
                });
                searcher.search_path(matcher, path, &mut sink)?;
                if matches > 0 {
                    self.matched_any = true;
                    if !self.cancelled {
                        self.push_entry(rel, Some(matches));
                    }
                }
                Ok(())
            }
        }
    }

    /// Move the held-back file-mode entries into `out`, ordered by path. Their
    /// bytes were already charged to the budget when they were pushed.
    fn render_pending(&mut self, out: &mut String) {
        self.pending.sort();
        for entry in std::mem::take(&mut self.pending) {
            out.push_str(&entry.line);
            out.push('\n');
        }
    }

    /// Render the page plus its trailer.
    fn finish(mut self, cancel: &CancellationToken) -> String {
        if self.cancelled || cancel.is_cancelled() {
            let mut out = std::mem::take(&mut self.out);
            self.render_pending(&mut out);
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("... [search was cancelled]\n");
            return out;
        }
        // A filter only explains an empty result when the walk actually saw files.
        if self.filtered && self.candidates == 0 && self.walked > 0 {
            return NO_FILTERED_FILES_MESSAGE.into();
        }
        if !self.matched_any {
            return format!("No matches found{}.", self.skipped_note());
        }
        if self.kept == 0 {
            let mut reply = if self.offset > 0 {
                format!(
                    "No entries at this offset (only {}){}.",
                    self.seen_label(),
                    self.skipped_note()
                )
            } else {
                format!(
                    "No entries fit the output byte budget ({}){}; narrow the pattern or path.",
                    self.matched_label(),
                    self.skipped_note()
                )
            };
            if self.mode == OutputMode::Count {
                reply.push('\n');
                reply.push_str(&self.total_line());
                reply.push('\n');
            }
            return reply;
        }
        let mut out = std::mem::take(&mut self.out);
        // File-mode entries were held back so the page lists in path order even
        // when the walk did not pre-sort the candidates.
        self.render_pending(&mut out);
        if self.truncated || self.limit_reached {
            let next = self.offset + self.kept;
            let at = count_label(self.kept, "entry", "entries");
            let at = if self.byte_limited {
                format!("{at} (byte limit)")
            } else {
                at
            };
            let more = if self.truncated {
                "more matches exist"
            } else {
                "more matches may exist"
            };
            let hint = if self.byte_limited && self.mode == OutputMode::Count {
                "narrow the pattern or path".to_string()
            } else if self.byte_limited {
                // Paging would land on the same oversized entry, so narrow instead.
                "narrow the pattern, or switch to output_mode \"files_with_matches\" or \"count\""
                    .to_string()
            } else if self.paged {
                format!("use offset={next} to continue")
            } else {
                "narrow with glob/type/path, or re-run with head_limit to page (paging sorts results by path)"
                    .to_string()
            };
            let _ = writeln!(out, "... [output truncated at {at}; {more} — {hint}] ...");
        }
        if self.mode == OutputMode::Count {
            out.push_str(&self.total_line());
            out.push('\n');
        }
        for note in self.skip_notes() {
            let _ = writeln!(out, "... [{note}] ...");
        }
        out
    }
}

/// Append one content entry: `{prefix}{line}:{text}`. A multi-line entry is
/// split so every emitted line keeps its file line number, and a line clipped by
/// the byte budget ends with an ellipsis. Returns false when the entry was cut.
fn push_match(
    out: &mut String,
    prefix: &str,
    line_no: u64,
    text: &str,
    multiline: bool,
    output_limit: usize,
) -> bool {
    let mut write_line = |line_no: u64, line: &str| -> bool {
        if out.len() >= output_limit {
            return false;
        }
        let room = output_limit - out.len();
        let (line, cut) = if line.len() > room {
            (&line[..line.floor_char_boundary(room)], true)
        } else {
            (line, false)
        };
        let ellipsis = if cut { "…" } else { "" };
        let _ = writeln!(out, "{prefix}{line_no}:{line}{ellipsis}");
        !cut
    };
    if multiline {
        let text = text.strip_suffix('\n').unwrap_or(text);
        for (offset, line) in text.split('\n').enumerate() {
            if !write_line(line_no + offset as u64, line.trim_end_matches('\r')) {
                return false;
            }
        }
        true
    } else {
        write_line(line_no, text.trim_end_matches(['\r', '\n']))
    }
}

/// `N <unit>` with the matching singular or plural unit.
fn count_label(n: usize, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}

/// Optional non-negative integer arg; missing and `null` count as absent.
fn arg_count(args: &Value, key: &str) -> Result<Option<usize>, String> {
    let Some(value) = args.get(key).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let Some(n) = value.as_u64() else {
        return Err(format!("'{key}' must be a non-negative integer"));
    };
    usize::try_from(n)
        .map(Some)
        .map_err(|_| format!("'{key}' is too large"))
}

/// Optional string arg; missing and `null` count as absent, other types error.
fn arg_text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(value) if value.is_null() => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("'{key}' must be a string")),
    }
}

/// Optional boolean arg; missing and `null` count as absent, other types error.
fn arg_flag(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(value) if value.is_null() => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("'{key}' must be a boolean")),
    }
}

fn build_matcher(pattern: &str, multiline: bool) -> Result<RegexMatcher, String> {
    RegexMatcherBuilder::new()
        .multi_line(multiline)
        .build(pattern)
        .map_err(|e| format!("Invalid regex: {e}"))
}

/// A `TypesBuilder` preloaded with the bundled default file types.
fn default_types() -> TypesBuilder {
    let mut builder = TypesBuilder::new();
    builder.add_defaults();
    builder
}

/// Resolve a ripgrep file type name against the bundled type definitions.
fn build_types(name: &str) -> Result<Types, String> {
    let mut builder = default_types();
    builder.select(name);
    // The only failure is an unknown name; `unknown_type_message` explains it.
    builder.build().map_err(|_| unknown_type_message(name))
}

/// Every file type name bundled with `ignore`, parsed once.
fn known_types() -> &'static [String] {
    static KNOWN: OnceLock<Vec<String>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        default_types()
            .definitions()
            .into_iter()
            .map(|def| def.name().to_string())
            .collect()
    })
}

fn unknown_type_message(name: &str) -> String {
    let known = known_types();
    let needle = name.to_ascii_lowercase();
    let mut hints: Vec<&str> = known
        .iter()
        .map(String::as_str)
        .filter(|k| k.to_ascii_lowercase().contains(&needle))
        .take(10)
        .collect();
    if hints.is_empty() {
        hints = ["rust", "py", "js", "ts", "json", "md"]
            .into_iter()
            .filter(|common| known.iter().any(|k| k == common))
            .collect();
    }
    format!(
        "Unknown file type '{name}'. Known types include: {}",
        hints.join(", ")
    )
}

/// The optional `glob` and `type` filters. The walk carries only the glob's
/// traversal settings; `accepts` judges every candidate so both filters apply
/// and a single-file target is checked too.
struct Filters {
    glob: Option<GlobFilter>,
    types: Option<Types>,
}

impl Filters {
    /// Whether any filter is set, which changes the empty-result wording.
    fn any(&self) -> bool {
        self.glob.is_some() || self.types.is_some()
    }

    /// Whether a candidate file passes every filter. The walk only carries the
    /// glob's traversal settings, so both the glob and the type are judged here.
    fn accepts(&self, path: &Path, rel: &str) -> bool {
        let glob_ok = self.glob.as_ref().is_none_or(|glob| !glob.excluded(rel));
        let type_ok = self
            .types
            .as_ref()
            .is_none_or(|types| !types.matched(path, false).is_ignore());
        glob_ok && type_ok
    }

    /// Traversal settings only: files must reach `accepts` to be counted, so the
    /// walker never drops them with its own glob matcher.
    fn apply(&self, builder: &mut ignore::WalkBuilder) {
        if let Some(glob) = &self.glob {
            glob.configure_walk(builder);
        }
    }
}

/// Hand each accepted regular file `walk` yields to `visit` with its
/// workspace-relative path. `stop` is polled before each entry; unreadable
/// entries are counted, while a root IO error is surfaced like `find`'s.
fn for_each_candidate(
    walk: ignore::Walk,
    workspace: &Path,
    filters: &Filters,
    state: &mut SearchState,
    mut stop: impl FnMut(&mut SearchState) -> bool,
    mut visit: impl FnMut(&mut SearchState, PathBuf, String),
) -> Result<(), String> {
    for entry in walk {
        if stop(state) {
            break;
        }
        let path = match entry {
            Err(err) if err.depth() == Some(0) && !err.is_partial() => {
                return Err(format!("Walk error: {err}"));
            }
            Err(err) => {
                state.unreadable += 1;
                tracing::debug!(%err, "skipping unreadable entry while walking");
                continue;
            }
            Ok(entry) => {
                if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                    continue;
                }
                entry.into_path()
            }
        };
        state.walked += 1;
        let rel = make_workspace_relative(&path, workspace);
        if filters.accepts(&path, &rel) {
            state.candidates += 1;
            visit(state, path, rel);
        }
    }
    Ok(())
}

pub(super) fn execute_search(
    args: &Value,
    workspace: &Path,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let max_entries = max_search_entries();
    let canonical = canonical_workspace(workspace);
    let workspace = canonical.as_path();

    let pattern = required_str(args, "pattern")?;
    let mode = OutputMode::parse(args)?;
    let multiline = arg_flag(args, "multiline")?.unwrap_or(false);
    let offset = arg_count(args, "offset")?.unwrap_or(0);
    let head_limit_arg = arg_count(args, "head_limit")?;
    let head_limit = match head_limit_arg {
        Some(0) => return Err("'head_limit' must be >= 1".into()),
        Some(n) => n.min(max_entries),
        None => max_entries,
    };
    // Paging (an explicit `head_limit` or a non-zero `offset`) needs a stable
    // global order, so candidates are collected and sorted by path first;
    // everything else streams in traversal order.
    let paging = offset > 0 || head_limit_arg.is_some();

    let search_path = resolve_optional_path(args, workspace)?;

    if search_path.is_dir() && is_whole_cargo_registry(&search_path, &cargo_home(workspace)) {
        return Err(WHOLE_CARGO_REGISTRY_MESSAGE.into());
    }

    let glob_arg = arg_text(args, "glob")?;
    let type_arg = arg_text(args, "type")?;
    let filters = Filters {
        glob: glob_arg
            .map(|pattern| GlobFilter::new(&[pattern], workspace))
            .transpose()?,
        types: type_arg.map(build_types).transpose()?,
    };
    let filtered = filters.any();

    let matcher = build_matcher(pattern, multiline)?;
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .multi_line(multiline)
        .binary_detection(BinaryDetection::quit(b'\0'))
        // A multi-line search reads whole files onto the heap; keep it bounded.
        .heap_limit(multiline.then_some(MULTILINE_HEAP_LIMIT))
        .build();
    let mut state = SearchState {
        mode,
        offset,
        head_limit,
        multiline,
        paged: paging,
        filtered,
        output_limit: result_budget(),
        ..SearchState::default()
    };

    if search_path.is_file() {
        let rel = make_workspace_relative(&search_path, workspace);
        if !filters.accepts(&search_path, &rel) {
            return Ok(NO_FILTERED_FILES_MESSAGE.into());
        }
        state.candidates = 1;
        // An explicit file target surfaces its error instead of counting it skipped.
        state
            .search_file(&mut searcher, &matcher, &search_path, &rel, true, cancel)
            .map_err(|err| match err {
                SearchFileError::TooLarge(bytes) => format!(
                    "{rel} is {}, over the {} MiB multiline heap limit; disable multiline or search a smaller file",
                    crate::human_bytes(bytes),
                    multiline_heap_mb()
                ),
                SearchFileError::Io(err) => format!("Failed to read {rel}: {err}"),
            })?;
    } else if search_path.is_dir() {
        let mut builder = ignore::WalkBuilder::new(&search_path);
        filters.apply(&mut builder);
        if paging {
            // Collect first so results can be ordered by path across pages.
            let mut candidates: Vec<(PathBuf, String)> = Vec::new();
            for_each_candidate(
                builder.build(),
                workspace,
                &filters,
                &mut state,
                |state| state.check_cancel(cancel),
                |_, path, rel| candidates.push((path, rel)),
            )?;
            // Order pages by the displayed path, so they line up with what is
            // shown and with `find`'s output (not by native path components).
            candidates.sort_by(|(_, left), (_, right)| left.cmp(right));
            for (path, rel) in candidates {
                if state.stop_walk(cancel) {
                    break;
                }
                state.search_candidate(&mut searcher, &matcher, &path, &rel, cancel);
            }
        } else {
            for_each_candidate(
                builder.build(),
                workspace,
                &filters,
                &mut state,
                |state| state.stop_walk(cancel),
                |state, path, rel| {
                    state.search_candidate(&mut searcher, &matcher, &path, &rel, cancel);
                },
            )?;
        }
    } else {
        return Err(format!(
            "Path is not a regular file or directory: {}",
            make_workspace_relative(&search_path, workspace)
        ));
    }

    Ok(state.finish(cancel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn execute_search_reports_cancellation_inside_walk() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "crabot_search_cancel_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"needle\n").unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let out = execute_search(&json!({ "pattern": "needle" }), &dir, &cancel).unwrap();
        assert_eq!(out, "... [search was cancelled]\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn byte_budget_refusing_the_first_entry_reports_the_budget() {
        // A budget too small for even one file-mode line must not read as "no
        // entries at this offset" when no offset was given.
        let mut state = SearchState {
            mode: OutputMode::Count,
            head_limit: 10,
            output_limit: 4,
            filtered: true,
            matched_any: true,
            ..SearchState::default()
        };
        state.push_entry("a.rs", Some(1));
        let out = state.finish(&CancellationToken::new());
        assert!(
            out.starts_with(
                "No entries fit the output byte budget (1 matching file); narrow the pattern or path.\nTotal: 1 match in 1 file"
            ),
            "{out}"
        );
    }
}
