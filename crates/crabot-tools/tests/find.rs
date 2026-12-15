mod common;

use std::path::Path;
use std::sync::Arc;

use common::{TempDir, run_tool};
use crabot_tools::GlobFilter;
use crabot_tools::find::FindTool;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn filter(patterns: &[&str]) -> GlobFilter {
    GlobFilter::new(patterns, Path::new("/workspace")).unwrap()
}

fn find(workspace: &Path, args: Value) -> Result<String, String> {
    run_tool(
        Arc::new(FindTool),
        args,
        workspace,
        CancellationToken::new(),
    )
}

/// True when `rel` is kept by the filter.
fn kept(pattern: &str, rel: &str) -> bool {
    !filter(&[pattern]).excluded(rel)
}

#[test]
fn bare_pattern_matches_basename_anywhere() {
    assert!(kept("*.rs", "mod.rs"));
    assert!(kept("*.rs", "src/tools/mod.rs"));
    assert!(!kept("*.rs", "src/mod.rst"));
    assert!(!kept("*.rs", "src/tools/mod"));
}

#[test]
fn exact_basename_matches_everywhere() {
    assert!(kept("Cargo.toml", "Cargo.toml"));
    assert!(kept("Cargo.toml", "sub/dir/Cargo.toml"));
    assert!(!kept("Cargo.toml", "src/Cargo.toml.bak"));
}

#[test]
fn star_does_not_cross_separators() {
    assert!(kept("src/*.rs", "src/main.rs"));
    assert!(!kept("src/*.rs", "src/tools/mod.rs"));
}

#[test]
fn backslashes_are_treated_as_separators() {
    assert!(kept(r"src\*.rs", "src/main.rs"));
    assert!(!kept(r"src\*.rs", "src/tools/mod.rs"));
}

#[test]
fn double_star_crosses_separators() {
    assert!(kept("src/**/*.rs", "src/a.rs"));
    assert!(kept("src/**/*.rs", "src/tools/mod.rs"));
    assert!(kept("src/**/*.rs", "src/a/b/c.rs"));
    assert!(!kept("src/**/*.rs", "tests/foo.rs"));
}

#[test]
fn leading_bang_excludes_matches() {
    assert!(!kept("!*.rs", "src/a.rs"));
    // Negation only: everything else is still kept.
    assert!(kept("!*.rs", "src/a.txt"));
    // A comment line is dropped, so the filter stays pure negation.
    let commented = filter(&["# a comment", "!*.rs"]);
    assert!(commented.excluded("src/a.rs"));
    assert!(!commented.excluded("src/a.txt"));
}

#[test]
fn directory_exclude_matches_files_beneath_it() {
    let f = filter(&["!target/"]);
    assert!(f.excluded("target/a.rs"));
    assert!(f.excluded("src/target/a.rs"));
    assert!(!f.excluded("src/a.rs"));

    let f = filter(&["!target"]);
    assert!(f.excluded("target/a.rs"));

    // Parent checks must not turn a whitelist into an exclusion for its matches.
    assert!(!filter(&["*.rs"]).excluded("src/a.rs"));
    assert!(filter(&["*.rs"]).excluded("src/a.txt"));
}

#[test]
fn whitelist_and_negation_combine() {
    let f = filter(&["*.rs", "!test*.rs"]);
    assert!(!f.excluded("src/main.rs"));
    assert!(f.excluded("src/test_util.rs"));
    assert!(f.excluded("src/lib.txt"));
}

#[test]
fn escaped_leading_bang_and_hash_match_literally() {
    // `\!` / `\#` keep gitignore's escape instead of becoming separators.
    // Unmatched files being dropped (`other.txt`, `notes.txt`) also shows these
    // are whitelist patterns, not negations.
    assert!(kept(r"\!important", "!important"));
    assert!(!kept(r"\!important", "other.txt"));
    assert!(kept(r"\#notes.txt", "#notes.txt"));
    assert!(!kept(r"\#notes.txt", "notes.txt"));
}

#[test]
fn empty_and_comment_patterns_are_errors() {
    let workspace = Path::new("/workspace");
    for pattern in ["", "   ", "#*.rs", "# a comment"] {
        assert!(
            GlobFilter::new(&[pattern], workspace).is_err(),
            "{pattern:?} must not compile to a filter that matches nothing"
        );
    }
}

#[test]
fn matching_is_case_insensitive_unless_pattern_has_uppercase() {
    assert!(kept("*.rs", "src/A.RS"));
    assert!(!kept("*.RS", "src/a.rs"));
    assert!(kept("*.RS", "src/A.RS"));
    // globset folds ASCII only, so an Ä in the pattern must not switch to
    // case-sensitive matching.
    assert!(kept("*Ä*.rs", "FOOÄBAR.RS"));
}

#[test]
fn invalid_glob_is_an_error() {
    assert!(GlobFilter::new(&["[abc"], Path::new("/workspace")).is_err());
}

#[test]
fn glob_re_includes_hidden_and_ignored_directories() {
    let tmp = TempDir::new("find_ignore").unwrap();
    tmp.write(".git/skip.rs", b"").unwrap();
    tmp.write(".gitignore", b"ignored_dir/\nignored.rs\n")
        .unwrap();
    tmp.write(".hidden/deep.rs", b"").unwrap();
    tmp.write("ignored_dir/deep.rs", b"").unwrap();
    tmp.write("ignored.rs", b"").unwrap();
    tmp.write("keep.rs", b"").unwrap();
    tmp.write("keep.txt", b"").unwrap();

    let out = find(&tmp.path, json!({ "pattern": "*.rs" })).unwrap();
    assert_eq!(
        out,
        ".hidden/deep.rs\nignored.rs\nignored_dir/deep.rs\nkeep.rs"
    );
}

#[test]
fn missing_path_error_names_the_path() {
    let tmp = TempDir::new("find_missing_path").unwrap();
    let error = find(&tmp.path, json!({ "pattern": "*.rs", "path": "missing" })).unwrap_err();
    assert_eq!(error, "Path does not exist: missing");
}

#[test]
fn a_file_path_is_rejected() {
    // The walker never filters its own root, so a file target would bypass the
    // pattern; `path` must be a directory.
    let tmp = TempDir::new("find_file_path").unwrap();
    let path = tmp.write("keep.rs", b"").unwrap();
    let error = find(
        &tmp.path,
        json!({ "pattern": "*.rs", "path": path.to_string_lossy() }),
    )
    .unwrap_err();
    assert!(error.contains("Path is not a directory"), "{error}");
}
