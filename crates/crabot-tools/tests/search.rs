mod common;

use std::sync::Arc;

use common::{TempDir, run_tool};
use crabot_tools::search::{NO_FILTERED_FILES_MESSAGE, SearchTool};
use crabot_tools::{CANCEL_REASON, Tool, group_repeated_paths, make_strict_schema};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn search(tmp: &TempDir, args: Value) -> Result<String, String> {
    run_tool(
        Arc::new(SearchTool),
        args,
        &tmp.path,
        CancellationToken::new(),
    )
}

/// Search `tmp`, unwrapping a reply that must succeed.
fn ok(tmp: &TempDir, args: Value) -> String {
    search(tmp, args).unwrap()
}

/// A `needle` search with `extra` arguments merged in.
fn needle(tmp: &TempDir, extra: Value) -> String {
    let mut args = json!({ "pattern": "needle" });
    if let (Some(base), Value::Object(extra)) = (args.as_object_mut(), extra) {
        base.extend(extra);
    }
    ok(tmp, args)
}

/// A `pattern: "x"` search with one argument, for invalid-input cases.
fn bad(key: &str, value: impl Into<Value>) -> Value {
    let mut args = json!({ "pattern": "x" });
    args[key] = value.into();
    args
}

/// A temp workspace named after the running test, holding `files` (`path`, `contents`).
fn workspace(files: &[(&str, &str)]) -> TempDir {
    let name = std::thread::current()
        .name()
        .unwrap_or("search")
        .to_string();
    let tmp = TempDir::new(&name).unwrap();
    for (path, body) in files {
        tmp.write(path, body.as_bytes()).unwrap();
    }
    tmp
}

/// Native path of `name` in `tmp`, for single-file targets.
fn path_of(tmp: &TempDir, name: &str) -> String {
    tmp.join(name).to_string_lossy().into_owned()
}

#[test]
fn files_with_matches_lists_only_matching_paths_sorted() {
    let tmp = workspace(&[
        ("src/a.rs", "needle\n"),
        ("src/b.rs", "needle\nneedle\n"),
        ("src/c.txt", "needle\n"),
        ("src/d.txt", "nothing\n"),
    ]);
    let out = needle(&tmp, json!({ "output_mode": "files_with_matches" }));
    assert_eq!(out, "src/a.rs\nsrc/b.rs\nsrc/c.txt\n");
}

#[test]
fn count_mode_reports_per_file_and_total() {
    let tmp = workspace(&[
        ("a.rs", "needle\nneedle\nx\nneedle\n"),
        ("b.rs", "none\n"),
        ("c.rs", "needle\n"),
    ]);
    let out = needle(&tmp, json!({ "output_mode": "count" }));
    assert_eq!(out, "a.rs:3\nc.rs:1\nTotal: 4 matches in 2 files\n");
}

#[test]
fn count_total_covers_every_file_when_paging() {
    let tmp = workspace(&[("a.rs", "needle\nneedle\n"), ("b.rs", "needle\n")]);
    let out = needle(&tmp, json!({ "output_mode": "count", "offset": 1 }));
    assert_eq!(out, "b.rs:1\nTotal: 3 matches in 2 files\n");
}

#[test]
fn count_total_covers_all_files_when_truncated() {
    let tmp = workspace(&[
        ("a.rs", "needle\nneedle\n"),
        ("b.rs", "needle\n"),
        ("c.rs", "needle\nneedle\nneedle\n"),
    ]);
    let out = needle(&tmp, json!({ "output_mode": "count", "head_limit": 1 }));
    assert_eq!(
        out,
        "a.rs:2\n... [output truncated at 1 entry; more matches exist — use offset=1 to continue] ...\nTotal: 6 matches in 3 files\n"
    );
}

#[test]
fn single_file_modes_always_name_the_file() {
    let tmp = workspace(&[("a.txt", "needle\nneedle\n")]);
    let path = path_of(&tmp, "a.txt");

    let count = json!({ "path": path, "output_mode": "count" });
    assert_eq!(needle(&tmp, count), "a.txt:2\nTotal: 2 matches in 1 file\n");

    let files = json!({ "path": path, "output_mode": "files_with_matches" });
    assert_eq!(needle(&tmp, files), "a.txt\n");
}

#[test]
fn glob_filter_restricts_the_search() {
    let tmp = workspace(&[
        ("src/a.rs", "needle\n"),
        ("src/b.txt", "needle\n"),
        ("docs/c.md", "needle\n"),
    ]);
    for (glob, expected) in [
        ("*.rs", "src/a.rs\n"),
        ("src/**/*.rs", "src/a.rs\n"),
        ("!*.md", "src/a.rs\nsrc/b.txt\n"),
    ] {
        let args = json!({ "output_mode": "files_with_matches", "glob": glob });
        assert_eq!(needle(&tmp, args), expected, "glob {glob}");
    }
}

#[test]
fn directory_exclude_glob_excludes_files_beneath_it() {
    let tmp = workspace(&[
        ("src/a.rs", "needle\n"),
        ("target/b.rs", "needle\n"),
        ("gen/c.rs", "needle\n"),
    ]);
    for (glob, expected) in [
        ("!target/", "gen/c.rs\nsrc/a.rs\n"),
        ("!gen", "src/a.rs\ntarget/b.rs\n"),
    ] {
        let args = json!({ "output_mode": "files_with_matches", "glob": glob });
        assert_eq!(needle(&tmp, args), expected, "glob {glob}");
    }
}

#[test]
fn glob_excluding_everything_reports_filtered_empty_result() {
    let tmp = workspace(&[("a.txt", "needle\n")]);
    let out = needle(&tmp, json!({ "glob": "*.py" }));
    assert_eq!(out, NO_FILTERED_FILES_MESSAGE);
}

#[test]
fn glob_re_includes_gitignored_and_hidden_files() {
    let tmp = workspace(&[
        (".git/inside.rs", "needle\n"),
        (".gitignore", "ignored.rs\nignored_dir/\n"),
        ("ignored.rs", "needle\n"),
        ("ignored_dir/nested.rs", "needle\n"),
        ("keep.txt", "needle\n"),
        (".hidden.rs", "needle\n"),
        (".hidden/nested.rs", "needle\n"),
    ]);
    let plain = needle(&tmp, json!({ "output_mode": "files_with_matches" }));
    assert_eq!(plain, "keep.txt\n");

    let globbed = json!({ "output_mode": "files_with_matches", "glob": "*.rs" });
    assert_eq!(
        needle(&tmp, globbed),
        ".hidden.rs\n.hidden/nested.rs\nignored.rs\nignored_dir/nested.rs\n"
    );
}

#[test]
fn glob_anchors_workspace_relative_with_subdir_path() {
    let tmp = workspace(&[
        ("src/a.rs", "needle\n"),
        ("src/b.txt", "needle\n"),
        ("other/c.rs", "needle\n"),
    ]);
    let args = json!({
        "path": path_of(&tmp, "src"),
        "output_mode": "files_with_matches",
        "glob": "src/**/*.rs"
    });
    assert_eq!(needle(&tmp, args), "src/a.rs\n");
}

#[test]
fn single_file_target_respects_glob_filter() {
    let tmp = workspace(&[("a.txt", "needle\n")]);
    let path = path_of(&tmp, "a.txt");

    let out = needle(&tmp, json!({ "path": path, "glob": "*.rs" }));
    assert_eq!(out, NO_FILTERED_FILES_MESSAGE);

    let out = needle(&tmp, json!({ "path": path, "glob": "*.txt" }));
    assert_eq!(out, "1:needle\n");
}

#[test]
fn empty_glob_is_rejected() {
    let tmp = TempDir::new("search_bad_glob").unwrap();
    let err = search(&tmp, bad("glob", "#*.txt")).unwrap_err();
    assert!(err.starts_with("Glob pattern error:"), "{err}");
}

#[test]
fn multiline_match_counts_as_one_entry() {
    let tmp = workspace(&[("a.txt", "start\nmiddle\nend\n")]);
    let args = json!({ "pattern": "start\\nmiddle", "head_limit": 1, "multiline": true });
    assert_eq!(ok(&tmp, args), "a.txt:1:start\na.txt:2:middle\n");
}

#[test]
fn adjacent_multiline_matches_merge_into_one_entry() {
    let tmp = workspace(&[("a.txt", "one\ntwo\nthree\n")]);
    let out = json!({ "pattern": "one\\ntwo|three", "multiline": true });
    assert_eq!(ok(&tmp, out), "a.txt:1:one\na.txt:2:two\na.txt:3:three\n");

    let count = json!({ "pattern": "one\\ntwo|three", "output_mode": "count", "multiline": true });
    assert_eq!(ok(&tmp, count), "a.txt:1\nTotal: 1 match in 1 file\n");
}

#[test]
fn type_filter_restricts_to_a_ripgrep_file_type() {
    let tmp = workspace(&[("a.rs", "needle\n"), ("b.txt", "needle\n")]);
    let args = json!({ "output_mode": "files_with_matches", "type": "rust" });
    assert_eq!(needle(&tmp, args), "a.rs\n");

    let err = search(&tmp, bad("type", "definitelynotatype")).unwrap_err();
    assert!(
        err.starts_with("Unknown file type 'definitelynotatype'"),
        "{err}"
    );
    assert!(err.contains("Known types include"), "{err}");
}

#[test]
fn glob_and_type_filters_both_apply() {
    let tmp = workspace(&[("a.rs", "needle\n"), ("b.py", "needle\n")]);
    // A whitelist glob and a type filter must both accept a file.
    for (glob, expected) in [("*.rs", NO_FILTERED_FILES_MESSAGE), ("*.py", "b.py\n")] {
        let args = json!({ "output_mode": "files_with_matches", "glob": glob, "type": "py" });
        assert_eq!(needle(&tmp, args), expected, "glob {glob}");
    }
}

#[test]
fn anchors_match_per_line_without_multiline() {
    let tmp = workspace(&[("a.txt", "foo\n123\nbar\n"), ("blank.txt", "x\n\ny\n")]);
    let numbered = json!({ "pattern": "^\\d+$", "path": path_of(&tmp, "a.txt") });
    assert_eq!(ok(&tmp, numbered), "2:123\n");

    let empty = json!({ "pattern": "^$", "path": path_of(&tmp, "blank.txt") });
    assert_eq!(ok(&tmp, empty), "2:\n");
}

#[test]
fn multiline_spans_lines_and_numbers_each_line() {
    let tmp = workspace(&[("a.txt", "start\nmiddle\nend\n")]);
    let path = path_of(&tmp, "a.txt");
    for (pattern, multiline, expected) in [
        ("start\\nmiddle", true, "1:start\n2:middle\n"),
        // Off by default: a line-based search never sees the newline.
        ("start\\nmiddle", false, "No matches found."),
        // '.' needs (?s) to cross lines; '^'/'$' stay per-line anchors.
        ("start.*end", true, "No matches found."),
        ("(?s)start.*end", true, "1:start\n2:middle\n3:end\n"),
        ("^middle$", true, "2:middle\n"),
    ] {
        let args = json!({ "pattern": pattern, "path": path, "multiline": multiline });
        assert_eq!(ok(&tmp, args), expected, "{pattern} multiline={multiline}");
    }
}

#[test]
fn offset_and_head_limit_page_through_sorted_results() {
    let tmp = workspace(&[("a.txt", "hit1\nhit2\nhit3\n"), ("b.txt", "hit4\n")]);
    // An explicit head_limit sorts even in content mode.
    let full = ok(&tmp, json!({ "pattern": "hit", "head_limit": 100 }));
    assert_eq!(
        full,
        "a.txt:1:hit1\na.txt:2:hit2\na.txt:3:hit3\nb.txt:1:hit4\n"
    );

    let page = ok(
        &tmp,
        json!({ "pattern": "hit", "offset": 1, "head_limit": 2 }),
    );
    assert_eq!(
        page,
        "a.txt:2:hit2\na.txt:3:hit3\n... [output truncated at 2 entries; more matches may exist — use offset=3 to continue] ...\n"
    );
    let next = ok(
        &tmp,
        json!({ "pattern": "hit", "offset": 3, "head_limit": 2 }),
    );
    assert_eq!(next, "b.txt:1:hit4\n");
}

#[test]
fn head_limit_is_clamped_to_search_max_entries() {
    let hits = "hit\n".repeat(600);
    let tmp = workspace(&[("a.txt", &hits)]);
    let out = ok(&tmp, json!({ "pattern": "hit", "head_limit": 1000 }));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 501);
    assert_eq!(
        lines[500],
        "... [output truncated at 500 entries; more matches exist — use offset=500 to continue] ..."
    );
}

#[test]
fn unsorted_content_truncation_does_not_suggest_offset() {
    let hits = "hit\n".repeat(600);
    let tmp = workspace(&[("a.txt", &hits)]);
    let out = ok(&tmp, json!({ "pattern": "hit" }));
    let trailer = out.lines().last().unwrap();
    assert!(
        trailer.contains("re-run with head_limit to page"),
        "{trailer}"
    );
    assert!(!trailer.contains("offset="), "{trailer}");
}

#[test]
fn huge_multiline_entry_is_bounded_by_output_limit() {
    let body = "x\n".repeat(100_000);
    let tmp = workspace(&[("a.txt", &body)]);
    let out = ok(&tmp, json!({ "pattern": "(?s).*", "multiline": true }));
    let trailer = out.lines().last().unwrap();
    assert!(trailer.contains("output truncated at 1 entry"), "{trailer}");
    // A byte cut names the byte limit and does not offer a paging offset.
    assert!(trailer.contains("byte limit"), "{trailer}");
    assert!(!trailer.contains("offset="), "{trailer}");
    assert!(
        out.len() <= 100 * 1024,
        "output grew to {} bytes",
        out.len()
    );
    assert!(
        out.len() > 90 * 1024,
        "output collapsed to {} bytes",
        out.len()
    );
}

#[test]
fn long_line_is_clipped_with_a_marker() {
    let body = "x".repeat(200_000);
    let tmp = workspace(&[("a.txt", &body)]);
    let out = ok(&tmp, json!({ "pattern": "x+" }));
    let clipped = out.split('\n').next().unwrap();
    assert!(clipped.starts_with("a.txt:1:x"), "{}", &clipped[..40]);
    assert!(clipped.ends_with('…'), "the cut line must be marked");
    assert!(out.contains("byte limit"));
    assert!(
        out.len() <= 100 * 1024,
        "output grew to {} bytes",
        out.len()
    );
}

#[test]
fn count_total_with_offset_past_the_end() {
    let tmp = workspace(&[("a.rs", "needle\nneedle\n"), ("b.rs", "needle\n")]);
    let out = needle(&tmp, json!({ "output_mode": "count", "offset": 2 }));
    assert_eq!(
        out,
        "No entries at this offset (only 2 matching files).\nTotal: 3 matches in 2 files\n"
    );
}

#[test]
fn offset_past_the_end_reports_no_entries() {
    let tmp = workspace(&[("a.txt", "hit\n")]);
    let out = ok(&tmp, json!({ "pattern": "hit", "offset": 5 }));
    assert_eq!(out, "No entries at this offset (only 1 entry).");
}

#[test]
fn missing_path_error_names_the_path() {
    let tmp = TempDir::new("search_missing_path").unwrap();
    let err = search(&tmp, json!({ "pattern": "x", "path": "missing.txt" })).unwrap_err();
    assert_eq!(err, "Path does not exist: missing.txt");
}

#[test]
fn multiline_skips_files_over_the_heap_limit() {
    let tmp = workspace(&[("small.txt", "needle\n")]);
    let big = tmp.path.join("big.txt");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();

    let out = ok(&tmp, json!({ "pattern": "needle", "multiline": true }));
    assert_eq!(
        out,
        "small.txt:1:needle\n... [1 file skipped: over 64 MiB for multiline search] ...\n"
    );

    let err = search(
        &tmp,
        json!({
            "pattern": "needle",
            "multiline": true,
            "path": big.to_string_lossy(),
        }),
    )
    .unwrap_err();
    assert!(
        err.contains("over the 64 MiB multiline heap limit"),
        "{err}"
    );
}

#[test]
fn empty_workspace_with_a_filter_still_reports_no_matches() {
    let tmp = workspace(&[]);
    let out = needle(&tmp, json!({ "glob": "*.rs" }));
    assert_eq!(out, "No matches found.");
}

#[test]
fn count_without_paging_lists_the_page_sorted_and_totals_every_file() {
    // One more matching file than the default entry cap: the page shows the first
    // `head_limit` files the walk met, sorted, while the total stays exact.
    let files: Vec<(String, &str)> = (0..501)
        .map(|i| (format!("f{i:03}.txt"), "needle\n"))
        .collect();
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, body)| (path.as_str(), *body))
        .collect();
    let tmp = workspace(&borrowed);

    let out = needle(&tmp, json!({ "output_mode": "count" }));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 502, "{out}");
    let entries: Vec<&str> = lines[..500].to_vec();
    let mut sorted = entries.clone();
    sorted.sort_unstable();
    assert_eq!(entries, sorted, "the page must be listed in path order");
    assert!(
        lines[500].contains("output truncated at 500 entries"),
        "{}",
        lines[500]
    );
    assert_eq!(lines[501], "Total: 501 matches in 501 files");
}

#[test]
fn single_file_path_aliases_are_accepted() {
    let tmp = workspace(&[("a.txt", "needle\n")]);
    let path = path_of(&tmp, "a.txt");
    for key in ["path", "file_path", "file"] {
        let mut args = json!({ "pattern": "needle" });
        args[key] = json!(path);
        assert_eq!(ok(&tmp, args), "1:needle\n", "{key}");
    }
}

#[test]
fn strict_schema_allows_null_optional_enum() {
    let mut schema = SearchTool.schema();
    make_strict_schema(&mut schema);
    let mode = &schema["properties"]["output_mode"];
    assert!(mode["type"].as_array().unwrap().iter().any(|v| v == "null"));
    assert!(mode["enum"].as_array().unwrap().iter().any(Value::is_null));
}

#[test]
fn strict_mode_null_optional_args_use_defaults() {
    let tmp = workspace(&[("a.txt", "needle\n")]);
    let out = ok(
        &tmp,
        json!({
            "pattern": "needle",
            "path": null,
            "output_mode": null,
            "glob": null,
            "type": null,
            "multiline": null,
            "offset": null,
            "head_limit": null
        }),
    );
    assert_eq!(out, "a.txt:1:needle\n");
}

#[test]
fn cancelled_search_reports_cancellation() {
    let tmp = workspace(&[("a.txt", "needle\n")]);
    let token = CancellationToken::new();
    token.cancel();

    // The shared entry point refuses to run on an already-cancelled token.
    let args = json!({ "pattern": "needle" });
    let err = run_tool(Arc::new(SearchTool), args, &tmp.path, token).unwrap_err();
    assert_eq!(err, CANCEL_REASON);
}

#[test]
fn count_and_path_outputs_are_not_regrouped() {
    assert!(group_repeated_paths("a.rs:2\nb.rs:1\nTotal: 3 matches in 2 files\n").is_none());
    assert!(group_repeated_paths("a.rs\nb.rs\n").is_none());
}

#[test]
fn invalid_arguments_are_rejected() {
    let tmp = TempDir::new("search_args").unwrap();
    for (args, expected) in [
        (bad("output_mode", "lines"), "Invalid 'output_mode' 'lines'"),
        (bad("head_limit", 0), "'head_limit' must be >= 1"),
        (bad("offset", -1), "'offset' must be a non-negative integer"),
        (bad("glob", json!(["*.rs"])), "'glob' must be a string"),
        (bad("type", 3), "'type' must be a string"),
        (bad("output_mode", 1), "'output_mode' must be a string"),
        (bad("multiline", "true"), "'multiline' must be a boolean"),
    ] {
        let err = search(&tmp, args).unwrap_err();
        assert!(err.contains(expected), "{err}");
    }
}
