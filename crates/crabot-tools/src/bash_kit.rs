//! In-process bashkit interpreter for the `bash` tool.
//!
//! External commands are bridged to host executables via [`HostCommand`]
//! — no real bash process, so the same path works natively on Windows. Scripts
//! the interpreter cannot faithfully handle (parse errors, dynamic command
//! names, `eval`/`exec`/`source`, path-based or glob-shaped names, a declaration
//! operand bashkit mis-splits) make [`analyze_script`] return
//! [`ScriptIssue::Fallback`], falling back to real `bash -c`.
//!
//! Wrapper builtins (`timeout`, `xargs`, `find -exec`, and the runners `env`,
//! `nice`, `sudo`, `flock`, `busybox`, `stdbuf`) hide commands in their arguments;
//! [`analyze_script`] extracts those names. `watch`/`parallel` stubs never run
//! commands, so those scripts fall back too. The wrapper list mirrors the
//! interpreter's: a wrapper it starts answering itself must be extracted here.
//!
//! [`HOST_PREFERRED`] hands host-tool builtins back to the host, and `which`/
//! `type` skip the rootfs's per-builtin `/bin` stubs (see [`is_command_file`]).
//!
//! `uname` is bridged to the host's own binary (MSYS's included) rather than
//! answered by bashkit's virtual `Linux … sandbox` builtin; a Windows host
//! without one reports its own facts (see `super::uname`).
//!
//! A bridged name is resolved through `PATH`+`PATHEXT` before spawning — the
//! script's `$PATH` (native form) first, then the host's — so shell shims a
//! bare name hides (`npx` → `npx.cmd`) run like in real bash.
//!
//! Detaching a process is a request this tool cannot serve — background jobs
//! still end with the script, and the process group is killed on timeout — so
//! [`detach_request`] refuses those scripts with a `process` tool hint.
//!
//! Windows path translation is bidirectional, MSYS2-style:
//! [`crate::convert_args_for_host`] rewrites VFS paths in bridged-command args
//! to native form before spawning, and [`rewrite_host_paths`] rewrites
//! host-style paths in builtin args to VFS form (`E:/...` → `/e/...`).
//! `$PATH` is seeded MSYS-style too (`/c/...`, `:`) and translated back on spawn.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::future::IntoFuture;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio_util::sync::CancellationToken;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bashkit::analysis::{AnalyzedCommand, CommandPlacement, ScriptAnalysis, analyze_with_limits};
use bashkit::parser::{
    Assignment, AssignmentValue, Command as ShellCommand, CompoundCommand, ListOperator, Parser,
    SimpleCommand, Word, WordPart,
};
use bashkit::{
    Bash, Builtin, BuiltinContext, Command, CommandContext, CommandInput, CommandOutput,
    CommandStatus, ExecResult, ExecutionLimits, FileSystem, HttpLimits, InMemoryFs, MountableFs,
    NetworkAllowlist, PosixFs, RealFs, RealFsMode, async_trait, normalize_path, vfs_join,
};
use encoding_rs::{Encoding, UTF_8};

use super::access::FileAccess;
use super::job::ProcessJob;
use super::mount_table;
use super::protected_fs::{LargeFileLog, MAX_TRACKED_FILES, MountRule, ProtectedFs, WriteLog};
use super::{
    ByteDecoder, CANCEL_REASON, ChunkForwarder, OutStream, OutputSink, ToolOutput,
    WHOLE_CARGO_REGISTRY_MESSAGE, cargo_home, is_whole_cargo_registry, resolve_path,
    timeout_message,
};
use crate::lock;

/// Per-stream output cap (head-only backstop; crabot's own truncation is the visible limit).
const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;

/// Per-request live intermediate budget; also covers the 2×4MiB capture reservation.
const MAX_LIVE_INTERMEDIATE_BYTES: u64 = 64_000_000;

/// Grace for a script that trips the guard on its final stderr output.
const GUARD_FINISH_GRACE: Duration = Duration::from_millis(250);

/// Commands the embedded interpreter answers.
#[cfg(feature = "python")]
const PYTHON_NAMES: [&str; 2] = ["python", "python3"];

/// Whether the host has a working `python`/`python3`.
#[cfg(feature = "python")]
fn host_python_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        PYTHON_NAMES.iter().copied().any(|name| {
            let mut cmd = std::process::Command::new(name);
            cmd.arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            super::detach_child(&mut cmd);
            cmd.status().is_ok_and(|s| s.success())
        })
    })
}

/// Cached set of every builtin this bashkit build can dispatch.
pub(crate) fn builtin_names() -> &'static HashSet<String> {
    static NAMES: OnceLock<HashSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        // `Bash::new()` skips builder-registered builtins.
        Bash::new()
            .builtin_names()
            .into_iter()
            .chain(embedded_python())
            .collect()
    })
}

/// Names the embedded interpreter answers when the host has no Python.
fn embedded_python() -> Vec<String> {
    #[cfg(feature = "python")]
    if !host_python_available() {
        return PYTHON_NAMES.map(String::from).to_vec();
    }
    Vec::new()
}

/// Names whose in-process stand-in cannot serve a real workspace, so the host
/// binary wins where one exists: `make` (recipes run in the sandbox),
/// `openssl` (only `rand`), `man` (builtin help), `ps`/`free`/`nproc`
/// (sandbox values, unlike crabot's own `uname`/`hostname`/`TZ`), and
/// `stdbuf` (its in-process buffering only reaches bashkit builtins, not
/// bridged host commands).
const HOST_PREFERRED: [&str; 7] = ["make", "openssl", "man", "ps", "free", "nproc", "stdbuf"];

/// The [`HOST_PREFERRED`] names this host resolves; the rest keep bashkit's answer.
fn host_preferred() -> &'static HashSet<&'static str> {
    static NAMES: OnceLock<HashSet<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let lists = super::host_path_lists(None);
        let cwd = std::env::current_dir().unwrap_or_default();
        HOST_PREFERRED
            .iter()
            .copied()
            .filter(|name| super::resolve_command(name, &lists, &cwd) != Path::new(name))
            .collect()
    })
}

/// Whether `which`, `type`, the path rewrite, and the bridge agree that `name`
/// is answered in-process.
fn is_interpreter_builtin(name: &str) -> bool {
    builtin_names().contains(name) && !host_preferred().contains(name)
}

/// Static analysis result: names to bridge plus the argument table the
/// Windows path rewrite reads.
pub(crate) struct ScriptPlan {
    external_names: Vec<String>,
    analysis: ScriptAnalysis,
}

/// Why a script cannot run through the in-process interpreter.
pub(crate) enum ScriptIssue {
    /// Use host bash, retaining any parse for output-encoding detection.
    Fallback(Option<ScriptAnalysis>),
    /// Refuse the script with this agent-facing message.
    Refused(&'static str),
}

/// Analyze for in-process execution, distinguishing host fallback from refusal.
pub(crate) fn analyze_script(script: &str, workspace: &Path) -> Result<ScriptPlan, ScriptIssue> {
    let analysis =
        analyze_with_limits(script, 100, 100_000).map_err(|_| ScriptIssue::Fallback(None))?;
    if let Some(message) = whole_cargo_registry_search(&analysis, workspace) {
        return Err(ScriptIssue::Refused(message));
    }
    if analysis.is_opaque() || splits_declaration_operand(script) {
        return Err(ScriptIssue::Fallback(Some(analysis)));
    }
    let mut names = Vec::new();
    if scan_bridgable_commands(&analysis, &mut names).is_err() {
        return Err(ScriptIssue::Fallback(Some(analysis)));
    }
    Ok(ScriptPlan {
        external_names: names,
        analysis,
    })
}

/// Wrapper builtins: their args hide another command, which analysis reports
/// as its own `AnalyzedCommand`.
const WRAPPER_BUILTINS: &[&str] = &[
    "env", "timeout", "xargs", "nice", "sudo", "flock", "busybox", "stdbuf",
];

/// Collect host bridges, or `Err(())` when faithful in-process execution is impossible.
fn scan_bridgable_commands(analysis: &ScriptAnalysis, names: &mut Vec<String>) -> Result<(), ()> {
    for command in &analysis.commands {
        let Some(name) = command.name.as_deref() else {
            continue; // dynamic names already made the analysis opaque
        };
        // Unsupported: opaque payload, path-based (`./s.sh`), glob-shaped (`$TOOL`).
        if is_unbridgeable(name) {
            return Err(());
        }
        // Extract commands hidden in wrapper arguments for host bridging.
        match name {
            "find" => collect_find_commands(command, names)?,
            "watch" => return Err(()),    // never runs its command
            "parallel" => return Err(()), // dry-run stub only
            _ if WRAPPER_BUILTINS.contains(&name) => collect_wrapped_command(command, names)?,
            _ => {}
        }
        push_external(name, names);
    }
    Ok(())
}

// ── Detach requests (`&`, `nohup`) ─────────────────────────────────

/// Commands that hand a process past the call — see [`detach_request`].
/// `disown` starts nothing, and `screen`/`tmux` have non-detaching uses.
const DETACH_WRAPPERS: [&str; 3] = ["nohup", "setsid", "daemonize"];

/// How a script asks for a process outliving the `bash` call.
#[derive(PartialEq, Eq, Debug)]
pub(crate) enum Detach {
    /// `cmd &` — the background operator.
    Background,
    /// A detaching wrapper (`nohup`, `setsid`, `daemonize`).
    Wrapper(&'static str),
}

impl Detach {
    /// Agent-facing refusal: what was detected, why it cannot work here, and
    /// the `process` call to use instead.
    pub(crate) fn message(self) -> String {
        let what = match self {
            Detach::Background => "`&` background job".to_string(),
            Detach::Wrapper(name) => format!("`{name}`"),
        };
        format!(
            "The bash tool refused this command ({what}) and did not run it: a backgrounded \
             process runs synchronously here and is killed when the call ends or times out. \
             Use the process tool instead — {{\"action\": \"start\", \"command\": \"...\"}} \
             returns a pid for `logs`, `status`, `input`, and `stop`."
        )
    }
}

/// The detach request in `script`, if any: a `&` background operator or a
/// detaching wrapper in command position.
///
/// Unparsable scripts yield `None` (real bash reports the syntax error).
pub(crate) fn detach_request(script: &str) -> Option<Detach> {
    // Cheap prescan: most scripts contain neither a `&` nor a wrapper name.
    if !script.contains('&') && !DETACH_WRAPPERS.iter().any(|name| script.contains(name)) {
        return None;
    }
    let parsed = Parser::new(script).parse().ok()?;
    detach_in_commands(&parsed.commands)
}

// ── Cargo registry search guard ─────────────────────────────────────

/// GNU grep long options that consume the next word or an `=value`.
const GREP_VALUE_LONG: &[&str] = &[
    "after-context",
    "before-context",
    "binary-files",
    "context",
    "devices",
    "directories",
    "exclude",
    "exclude-dir",
    "exclude-from",
    "file",
    "group-separator",
    "include",
    "label",
    "max-count",
    "regexp",
];

/// Short grep options whose value may be attached or separate.
const GREP_VALUE_SHORT: &[char] = &['A', 'B', 'C', 'D', 'X', 'd', 'e', 'f', 'm'];

/// ripgrep's value-taking long options.
const RG_VALUE_LONG: &[&str] = &[
    "after-context",
    "before-context",
    "color",
    "colors",
    "context",
    "context-separator",
    "dfa-size-limit",
    "encoding",
    "engine",
    "field-context-separator",
    "field-match-separator",
    "file",
    "glob",
    "hostname-bin",
    "iglob",
    "ignore-file",
    "max-columns",
    "max-count",
    "max-depth",
    "max-filesize",
    "path-separator",
    "pre",
    "pre-glob",
    "regexp",
    "regex-size-limit",
    "replace",
    "sort",
    "sortr",
    "threads",
    "type",
    "type-add",
    "type-clear",
    "type-not",
];

/// ripgrep's value-taking short options.
const RG_VALUE_SHORT: &[char] = &[
    'A', 'B', 'C', 'E', 'M', 'T', 'e', 'f', 'g', 'j', 'm', 'r', 't',
];

/// Search tools whose file operands the registry guard checks.
const SEARCH_TOOLS: &[&str] = &["grep", "egrep", "fgrep", "rg"];

/// Refuse a script that greps a whole cargo registry root.
fn whole_cargo_registry_search(
    analysis: &ScriptAnalysis,
    workspace: &Path,
) -> Option<&'static str> {
    let cargo_home = cargo_home(workspace);
    analysis
        .commands
        .iter()
        .any(|command| command_searches_registry(command, workspace, &cargo_home))
        .then_some(WHOLE_CARGO_REGISTRY_MESSAGE)
}

/// True when the command runs a search tool — directly or hidden in a wrapper
/// (`env grep …`, `timeout rg …`, `find REGISTRY -exec grep …`) — over a whole
/// registry directory.
fn command_searches_registry(
    command: &AnalyzedCommand,
    workspace: &Path,
    cargo_home: &Path,
) -> bool {
    let mut argvs = Vec::new();
    collect_search_tool_argvs(command, 0, &mut argvs);
    if argvs
        .iter()
        .any(|argv| argv_searches_registry(argv, workspace, cargo_home))
    {
        return true;
    }
    // `find REGISTRY -exec grep …` — the registry path is find's own operand.
    command.name.as_deref() == Some("find")
        && !argvs.is_empty()
        && walk_find(&command.args)
            .roots
            .into_iter()
            .any(|root| is_registry_operand(root, workspace, cargo_home))
}

/// Argvs (command word first) of every search tool a command may execute.
fn collect_search_tool_argvs(
    command: &AnalyzedCommand,
    depth: usize,
    out: &mut Vec<Vec<Option<String>>>,
) {
    if depth > 8 {
        return; // wrapper nesting is never this deep; bail out
    }
    let Some(name) = command.name.as_deref() else {
        return;
    };
    if SEARCH_TOOLS.contains(&name) {
        let mut argv = Vec::with_capacity(command.args.len() + 1);
        argv.push(command.name.clone());
        argv.extend(command.args.iter().cloned());
        out.push(argv);
        return;
    }
    if name == "find" {
        for template in walk_find(&command.args).templates {
            collect_search_tool_argvs(&inner_command(command, &template), depth + 1, out);
        }
        return;
    }
    if let Some(args) = command.literal_args()
        && let Wrapped::Command(start) = wrapper_command(name, &args)
    {
        let inner = inner_command(command, &command.args[start..]);
        collect_search_tool_argvs(&inner, depth + 1, out);
    }
}

/// A synthetic command view over `argv`, whose first entry is the command word.
fn inner_command(command: &AnalyzedCommand, argv: &[Option<String>]) -> AnalyzedCommand {
    AnalyzedCommand {
        name: argv.first().cloned().flatten(),
        args: argv.get(1..).unwrap_or_default().to_vec(),
        context: command.context,
        assignments: Vec::new(),
    }
}

/// Whether a search-tool argv (command word first) takes a registry directory
/// as one of its file operands.
fn argv_searches_registry(argv: &[Option<String>], workspace: &Path, cargo_home: &Path) -> bool {
    let Some(name) = argv.first().and_then(|arg| arg.as_deref()) else {
        return false;
    };
    let (long, short) = match name {
        "grep" | "egrep" | "fgrep" => (GREP_VALUE_LONG, GREP_VALUE_SHORT),
        "rg" => (RG_VALUE_LONG, RG_VALUE_SHORT),
        _ => return false,
    };
    search_file_operands(&argv[1..], long, short)
        .into_iter()
        .any(|arg| is_registry_operand(arg, workspace, cargo_home))
}

/// A walk over a find command's args: `-exec` templates, literal search
/// roots, and whether every predicate is one bashkit understands.
struct FindWalk<'a> {
    templates: Vec<Vec<Option<String>>>,
    roots: Vec<&'a str>,
    known: bool,
}

/// Walk a find expression, mirroring `collect_find_commands`' predicate table.
fn walk_find(args: &[Option<String>]) -> FindWalk<'_> {
    let mut walk = FindWalk {
        templates: Vec::new(),
        roots: Vec::new(),
        known: true,
    };
    let mut i = 0;
    while i < args.len() {
        let Some(arg) = args[i].as_deref() else {
            i += 1; // dynamic word — nothing checkable
            continue;
        };
        match arg {
            "-exec" | "-execdir" => {
                let mut template = Vec::new();
                i += 1;
                while i < args.len() && !matches!(args[i].as_deref(), Some(";" | "\\;" | "+")) {
                    template.push(args[i].clone());
                    i += 1;
                }
                if !template.is_empty() {
                    walk.templates.push(template);
                }
                i += 1; // terminator (or end — find reports the error first)
            }
            "-name" | "-path" | "-type" | "-maxdepth" | "-mindepth" | "-printf" => i += 2,
            "-print" | "-print0" | "-not" | "!" => i += 1,
            _ if arg.len() > 1 && arg.starts_with('-') => {
                walk.known = false; // unknown predicate — bashkit fails first
                i += 1;
            }
            _ => {
                walk.roots.push(arg);
                i += 1;
            }
        }
    }
    walk
}

/// Literal file operands, skipping options, their values, and the pattern.
fn search_file_operands<'a>(
    args: &'a [Option<String>],
    long_values: &[&str],
    short_values: &[char],
) -> Vec<&'a str> {
    let mut operands: Vec<Option<&str>> = Vec::new();
    let mut pattern_from_option = false;
    let mut paths_only = false;
    let mut skip_next = false;
    let mut end_options = false;

    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let Some(arg) = arg.as_deref() else {
            operands.push(None);
            continue;
        };
        if !end_options && arg == "--" {
            end_options = true;
            continue;
        }
        if !end_options && arg.starts_with("--") {
            let (name, value) = arg[2..]
                .split_once('=')
                .map_or((&arg[2..], None), |(name, value)| (name, Some(value)));
            if long_values.contains(&name) {
                pattern_from_option |= matches!(name, "regexp" | "file");
                skip_next = value.is_none();
            }
            paths_only |= name == "files";
            continue;
        }
        if !end_options && arg.len() > 1 && arg.starts_with('-') {
            let mut chars = arg[1..].chars().peekable();
            while let Some(c) = chars.next() {
                if c.is_ascii_digit() {
                    break; // `-NUM` context
                }
                if short_values.contains(&c) {
                    pattern_from_option |= matches!(c, 'e' | 'f');
                    if chars.peek().is_none() {
                        skip_next = true;
                    }
                    break;
                }
            }
            continue;
        }
        operands.push(Some(arg));
    }

    let skip_pattern = usize::from(!pattern_from_option && !paths_only);
    operands.into_iter().skip(skip_pattern).flatten().collect()
}

/// Whether an argument resolves to a whole cargo registry directory.
fn is_registry_operand(arg: &str, workspace: &Path, cargo_home: &Path) -> bool {
    let path = match arg.strip_prefix("~/").or_else(|| arg.strip_prefix("~\\")) {
        Some(rest) => home_host_path().map_or_else(|| PathBuf::from(arg), |home| home.join(rest)),
        None => PathBuf::from(arg),
    };
    resolve_path(&path.to_string_lossy(), workspace)
        .is_ok_and(|path| path.is_dir() && is_whole_cargo_registry(&path, cargo_home))
}

/// First detach request among `commands`, in source order.
fn detach_in_commands(commands: &[ShellCommand]) -> Option<Detach> {
    commands.iter().find_map(detach_in_command)
}

/// Detach request inside one command, recursing into every nested body.
fn detach_in_command(command: &ShellCommand) -> Option<Detach> {
    match command {
        ShellCommand::Simple(cmd) => detach_in_simple(cmd),
        ShellCommand::Pipeline(pipeline) => detach_in_commands(&pipeline.commands),
        // Source order: the leftmost signal names the message.
        ShellCommand::List(list) => detach_in_command(&list.first).or_else(|| {
            list.rest.iter().find_map(|(op, cmd)| match op {
                ListOperator::Background => Some(Detach::Background),
                _ => detach_in_command(cmd),
            })
        }),
        ShellCommand::Compound(compound, redirects) => compound_bodies(compound)
            .into_iter()
            .find_map(detach_in_commands)
            .or_else(|| detach_in_words(redirects.iter().map(|redirect| &redirect.target))),
        ShellCommand::Function(def) => detach_in_command(&def.body),
    }
}

/// Every command list a compound command holds, in source order.
fn compound_bodies(compound: &CompoundCommand) -> Vec<&[ShellCommand]> {
    match compound {
        CompoundCommand::If(stmt) => [&stmt.condition, &stmt.then_branch]
            .into_iter()
            .chain(
                stmt.elif_branches
                    .iter()
                    .flat_map(|(condition, body)| [condition, body]),
            )
            .chain(stmt.else_branch.iter())
            .map(Vec::as_slice)
            .collect(),
        CompoundCommand::For(stmt) => vec![&stmt.body],
        CompoundCommand::ArithmeticFor(stmt) => vec![&stmt.body],
        CompoundCommand::While(stmt) => vec![&stmt.condition, &stmt.body],
        CompoundCommand::Until(stmt) => vec![&stmt.condition, &stmt.body],
        CompoundCommand::Case(stmt) => stmt
            .cases
            .iter()
            .map(|item| item.commands.as_slice())
            .collect(),
        CompoundCommand::Select(stmt) => vec![&stmt.body],
        CompoundCommand::Subshell(commands) | CompoundCommand::BraceGroup(commands) => {
            vec![commands.as_slice()]
        }
        // The single command `time`/`coproc` wraps counts as a body of its own.
        CompoundCommand::Time(stmt) => stmt
            .command
            .as_deref()
            .map(std::slice::from_ref)
            .into_iter()
            .collect(),
        CompoundCommand::Coproc(stmt) => vec![std::slice::from_ref(&stmt.body)],
        CompoundCommand::Arithmetic(_) | CompoundCommand::Conditional(_) => Vec::new(),
    }
}

/// Detach request in a simple command: a wrapper name in command position, or
/// a command/process substitution in any word it carries — arguments, prefix
/// assignments (`LOG=$(nohup server &)`), and redirect targets.
fn detach_in_simple(cmd: &SimpleCommand) -> Option<Detach> {
    detach_wrapper(&cmd.name).map(Detach::Wrapper).or_else(|| {
        detach_in_words(std::iter::once(&cmd.name).chain(&cmd.args))
            .or_else(|| cmd.assignments.iter().find_map(detach_in_assignment))
            .or_else(|| detach_in_words(cmd.redirects.iter().map(|redirect| &redirect.target)))
    })
}

/// Detach request inside an assignment value (`LOG=$(nohup server &)`).
fn detach_in_assignment(assignment: &Assignment) -> Option<Detach> {
    match &assignment.value {
        AssignmentValue::Scalar(word) => detach_in_word(word),
        AssignmentValue::Array(words) => detach_in_words(words),
    }
}

/// First detach request among `words`, in source order.
fn detach_in_words<'a>(words: impl IntoIterator<Item = &'a Word>) -> Option<Detach> {
    words.into_iter().find_map(detach_in_word)
}

/// The detaching wrapper a word names, when every part of it is literal.
fn detach_wrapper(word: &Word) -> Option<&'static str> {
    let text = literal_text(word)?;
    DETACH_WRAPPERS.into_iter().find(|wrapper| *wrapper == text)
}

/// The text a word holds, when every part of it is literal.
fn literal_text(word: &Word) -> Option<String> {
    word.parts
        .iter()
        .map(|part| match part {
            WordPart::Literal(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Detach request inside a word's command and process substitutions.
fn detach_in_word(word: &Word) -> Option<Detach> {
    word.parts.iter().find_map(|part| match part {
        WordPart::CommandSubstitution(commands)
        | WordPart::ProcessSubstitution { commands, .. } => detach_in_commands(commands),
        _ => None,
    })
}

// ── Declaration operands the interpreter mis-splits ────────────────

/// Builtins whose `name=value` operand goes through `interpreter/declare.rs`.
const DECLARATION_BUILTINS: [&str; 5] = ["export", "readonly", "declare", "typeset", "local"];

/// Whether a declaration builtin gets a mixed-quote operand
/// (`export PATH="/x":$PATH`) that the interpreter splits on `IFS`, truncating
/// it where bash keeps it whole — such scripts take the real-`bash` route.
///
/// Drop this guard once the interpreter keeps the operand whole again.
fn splits_declaration_operand(script: &str) -> bool {
    // Cheap prescan: a script naming no declaration builtin cannot assign one.
    if !DECLARATION_BUILTINS
        .iter()
        .any(|name| script.contains(name))
    {
        return false;
    }
    // A syntax error is `analyze_with_limits`' to report, not this walk's.
    Parser::new(script)
        .parse()
        .is_ok_and(|parsed| operand_splits_in_commands(&parsed.commands))
}

/// Whether any command, nested bodies included, carries a mis-split operand.
fn operand_splits_in_commands(commands: &[ShellCommand]) -> bool {
    commands.iter().any(command_splits_operand)
}

/// Whether one command carries a mis-split declaration operand.
fn command_splits_operand(command: &ShellCommand) -> bool {
    match command {
        ShellCommand::Simple(cmd) => simple_splits_operand(cmd),
        ShellCommand::Pipeline(pipeline) => operand_splits_in_commands(&pipeline.commands),
        ShellCommand::List(list) => {
            command_splits_operand(&list.first)
                || list.rest.iter().any(|(_, cmd)| command_splits_operand(cmd))
        }
        ShellCommand::Compound(compound, _) => compound_bodies(compound)
            .into_iter()
            .any(operand_splits_in_commands),
        ShellCommand::Function(def) => command_splits_operand(&def.body),
    }
}

/// Whether a declaration builtin's operand list holds a mis-split value.
fn simple_splits_operand(cmd: &SimpleCommand) -> bool {
    literal_text(&cmd.name).is_some_and(|name| {
        DECLARATION_BUILTINS.contains(&name.as_str()) && cmd.args.iter().any(operand_would_split)
    })
}

/// `name=…'…'$x`: the operand shape whose mixed quoting sends bashkit's
/// expansion down the splitting path its declaration rule skips.
fn operand_would_split(word: &Word) -> bool {
    let assignment = matches!(
        word.parts.first(),
        Some(WordPart::Literal(text)) if text.contains('=')
    );
    let quoted = |index: usize| word.part_quoted.get(index).copied().unwrap_or(word.quoted);
    let (mut quoted_part, mut unquoted_expansion) = (false, false);
    for (index, part) in word.parts.iter().enumerate() {
        if quoted(index) {
            quoted_part = true;
        } else if !matches!(part, WordPart::Literal(_)) {
            unquoted_expansion = true;
        }
    }
    // `x=/a:'b c'` keeps its value; `x="/a":$b` splits.
    assignment && quoted_part && unquoted_expansion
}

/// Names that must never be bridged: opaque builtins (`command`/`exec`),
/// interpreter re-entries (`eval`/`source`/`.`/`bash`/`sh`), and path-based or
/// glob-shaped names. `[` is exempt — its name is literally `[`.
///
/// Wrappers that are not builtins (`doas`, `setsid`) are bridged themselves
/// and spawn the wrapped command like real bash.
fn is_unbridgeable(name: &str) -> bool {
    matches!(
        name,
        "command" | "exec" | "eval" | "source" | "." | "bash" | "sh"
    ) || name.contains('/')
        || (name != "[" && name.contains(['$', '`', '*', '?', '[']))
}

/// Append `name` once, unless the interpreter answers it.
fn push_external(name: &str, names: &mut Vec<String>) {
    if !is_interpreter_builtin(name) && !names.iter().any(|n| n == name) {
        names.push(name.to_string());
    }
}

/// Register a wrapped command name; a non-literal or unbridgeable one falls back.
fn push_wrapped_arg(arg: Option<&str>, names: &mut Vec<String>) -> Result<(), ()> {
    let Some(cmd) = arg else {
        return Ok(()); // no command — wrapper default or bashkit's own error
    };
    if is_unbridgeable(cmd) {
        return Err(()); // cannot bridge — fall back
    }
    push_external(cmd, names);
    Ok(())
}

/// What a wrapper builtin runs: the command at an args index, nothing, or
/// something only real bash can run (`Wrapped::Unknown`).
enum Wrapped {
    Command(usize),
    Nothing,
    Unknown,
}

/// The command a wrapper builtin runs, by name; `Unknown` for anything else.
/// The parsers below mirror the bridged builtins' own argument handling.
fn wrapper_command(name: &str, args: &[&str]) -> Wrapped {
    match name {
        // `timeout [OPTION] DURATION COMMAND [ARG]...`
        "timeout" => wrapped_after_options(args, &TIMEOUT_OPTS, 1),
        // `stdbuf OPTION... COMMAND [ARG]...`
        "stdbuf" => {
            if requests_help(args) {
                Wrapped::Nothing
            } else {
                wrapped_after_options(args, &STDBUF_OPTS, 0)
            }
        }
        // `xargs [OPTION]... [COMMAND [ARG]...]`
        "xargs" => wrapped_after_options(args, &XARGS_OPTS, 0),
        // `env [-i] [-u NAME] [NAME=VALUE]... [COMMAND [ARG]...]`
        "env" => {
            if requests_help(args) {
                return Wrapped::Nothing; // help prints; nothing runs
            }
            match skip_options(args, &ENV_OPTS) {
                Err(()) => Wrapped::Unknown,
                // Assignment-only operands configure the child; the first
                // other one is the COMMAND.
                Ok(i) => match args[i..].iter().position(|arg| !is_env_assignment(arg)) {
                    Some(p) => Wrapped::Command(i + p),
                    None => Wrapped::Nothing,
                },
            }
        }
        "nice" => nice_command(args),
        "sudo" => sudo_command(args),
        "flock" => flock_command(args),
        // `busybox APPLET [ARG]...` — the applet runs as a builtin of that name.
        "busybox" => match args.first().copied() {
            None | Some("--list" | "--list-full" | "-l" | "--help" | "--version") => {
                Wrapped::Nothing
            }
            Some(_) => Wrapped::Command(0),
        },
        _ => Wrapped::Unknown,
    }
}

/// Whether the wrapper's first operand asks for help or its version.
fn requests_help(args: &[&str]) -> bool {
    matches!(args.first().copied(), Some("--help" | "--version"))
}

/// The wrapped command after `opts` and `offset` leading operands.
fn wrapped_after_options(args: &[&str], opts: &WrapperOpts, offset: usize) -> Wrapped {
    match skip_options(args, opts) {
        Ok(i) => wrapped_at(args, i + offset),
        Err(()) => Wrapped::Unknown,
    }
}

/// `Command(i)` when a command word sits at `i`, else `Nothing`.
fn wrapped_at(args: &[&str], i: usize) -> Wrapped {
    match args.get(i) {
        Some(cmd) if !cmd.is_empty() => Wrapped::Command(i),
        _ => Wrapped::Nothing,
    }
}

/// Register the command a wrapper builtin hides in its arguments; fall back
/// when that command cannot run faithfully in-process.
fn collect_wrapped_command(command: &AnalyzedCommand, names: &mut Vec<String>) -> Result<(), ()> {
    let args = command.literal_args().ok_or(())?;
    match wrapper_command(command.name.as_deref().ok_or(())?, &args) {
        Wrapped::Command(i) => {
            // busybox dispatches on the applet basename (`busybox /bin/grep`).
            let mut cmd = args.get(i).copied();
            if command.name.as_deref() == Some("busybox") {
                cmd = cmd.map(|c| c.rsplit('/').next().unwrap_or(c));
            }
            push_wrapped_arg(cmd, names)
        }
        Wrapped::Nothing => Ok(()),
        Wrapped::Unknown => Err(()),
    }
}

/// `NAME=VALUE` as `env` reads one: any non-empty name before the `=`.
fn is_env_assignment(arg: &str) -> bool {
    arg.split_once('=')
        .is_some_and(|(name, _)| !name.is_empty())
}

/// `nice [-n N] [--adjustment=N] [COMMAND [ARG]...]` — what it runs.
fn nice_command(args: &[&str]) -> Wrapped {
    if requests_help(args) {
        return Wrapped::Nothing; // help prints; nothing runs
    }
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if *arg == "--" {
            return wrapped_at(args, i + 1);
        }
        if matches!(*arg, "-n" | "--adjustment") {
            i += 2; // flag and its value
        } else if is_nice_adjustment(arg) {
            i += 1; // `-n5`, `--adjustment=5`, `-5`
        } else if arg.starts_with('-') && arg.len() > 1 {
            return Wrapped::Unknown; // unknown option — bashkit would run it as the command
        } else {
            return wrapped_at(args, i); // COMMAND
        }
    }
    Wrapped::Nothing // no command — nice just sets the priority
}

/// A `nice` adjustment: `-n5`, `--adjustment=5`, or bare `-5`.
fn is_nice_adjustment(arg: &str) -> bool {
    fn digits(value: &str) -> bool {
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
    }
    arg.strip_prefix("--adjustment=").is_some()
        || arg.strip_prefix("-n").is_some_and(digits)
        || arg.strip_prefix('-').is_some_and(digits)
}

/// `sudo [-OPTIONS] [VAR=VALUE]... COMMAND [ARG]...` — what it runs.
/// `-s`/`-i` hand it to a shell instead, and only real bash can run that.
fn sudo_command(args: &[&str]) -> Wrapped {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        match *arg {
            "--" => {
                i += 1;
                break;
            }
            // Options with a value.
            "-u" | "--user" | "-g" | "--group" | "-C" | "--close-from" | "-p" | "--prompt"
            | "-h" | "--host" | "-r" | "--role" | "-t" | "--type" | "-U" | "--other-user"
            | "-D" | "--chdir" | "-T" | "--command-timeout" => i += 2,
            // A login/interactive shell — fall back rather than script it here.
            "-s" | "--shell" | "-i" | "--login" => return Wrapped::Unknown,
            // The policy or timestamp maintenance alone: nothing runs.
            "-l" | "--list" => return Wrapped::Nothing,
            "-v" | "--validate" | "-k" | "--reset-timestamp" | "-K" | "--remove-timestamp"
                if args.len() == i + 1 =>
            {
                return Wrapped::Nothing;
            }
            a if a.starts_with("--") && a.len() > 2 => i += 1,
            a if a.starts_with('-') && a.len() > 1 => {
                // Clustered short flags (`-nE`); a value flag at the end of
                // the cluster takes the next operand (`-nu root`).
                if a[1..].contains(['s', 'i']) {
                    return Wrapped::Unknown;
                }
                let last = a.as_bytes()[a.len() - 1];
                i += if b"ugCphrtUDT".contains(&last) { 2 } else { 1 };
            }
            _ => break, // COMMAND or VAR=VALUE
        }
    }
    // Leading `VAR=VALUE` operands go to the command's environment, not to it.
    let rest = args.get(i..).unwrap_or_default();
    let start = rest.iter().take_while(|arg| is_var_assignment(arg)).count();
    wrapped_at(args, i + start)
}

/// `NAME=VALUE` as `sudo` reads one: a shell identifier before the `=`.
fn is_var_assignment(arg: &str) -> bool {
    arg.split_once('=').is_some_and(|(name, _)| {
        let mut chars = name.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// `flock [OPTIONS] FILE|FD [COMMAND]` — what it runs; `-c`/`--command`
/// hands a shell string to real bash instead.
fn flock_command(args: &[&str]) -> Wrapped {
    if requests_help(args) {
        return Wrapped::Nothing; // help prints; nothing runs
    }
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        match *arg {
            "--" => {
                i += 1;
                break;
            }
            "-s" | "--shared" | "-x" | "--exclusive" | "-u" | "--unlock" | "-n" | "--nb"
            | "--nonblock" | "-o" | "--close" | "-F" | "--no-fork" | "--verbose" => i += 1,
            "-w" | "--wait" | "--timeout" | "-E" | "--conflict-exit-code" => i += 2,
            a if a.starts_with("--wait=")
                || a.starts_with("--timeout=")
                || a.starts_with("--conflict-exit-code=") =>
            {
                i += 1
            }
            a if a.starts_with('-') && a.len() > 1 && a != "-c" => return Wrapped::Unknown,
            _ => break, // FILE|FD
        }
    }
    match args.get(i + 1).copied() {
        Some("-c" | "--command") => Wrapped::Unknown, // a shell string
        _ => wrapped_at(args, i + 1),
    }
}

/// Option surface of a bashkit wrapper builtin, mirroring its parser.
struct WrapperOpts {
    /// Flags with a separate value (`-k 5`, `--max-procs 4`).
    with_value: &'static [&'static str],
    /// Prefixes of attached-value flags (`-n5`, `--max-procs=4`).
    attached: &'static [&'static str],
    /// Flags consumed as-is (`--preserve-status`, `-0`).
    plain: &'static [&'static str],
    /// Skip unknown flags (timeout); otherwise they make bashkit error out.
    lenient: bool,
}

const TIMEOUT_OPTS: WrapperOpts = WrapperOpts {
    with_value: &["-k", "-s"],
    attached: &[],
    plain: &["--preserve-status"],
    lenient: true,
};

const STDBUF_OPTS: WrapperOpts = WrapperOpts {
    with_value: &["-i", "-o", "-e", "--input", "--output", "--error"],
    attached: &["-i", "-o", "-e", "--input=", "--output=", "--error="],
    plain: &[],
    lenient: false,
};

const ENV_OPTS: WrapperOpts = WrapperOpts {
    with_value: &["-u", "--unset", "-C", "--chdir"],
    attached: &["-u", "-C", "--unset=", "--chdir="],
    plain: &["-i", "--ignore-environment", "-0", "--null"],
    lenient: false,
};

const XARGS_OPTS: WrapperOpts = WrapperOpts {
    with_value: &["-I", "-n", "-d", "-P", "--max-procs", "--process-slot-var"],
    attached: &[
        "-I",
        "-n",
        "-d",
        "-P",
        "--max-procs=",
        "--process-slot-var=",
    ],
    plain: &["-0", "--help", "--version"],
    lenient: false,
};

/// Scan past `--` and the wrapper's option/value args; returns the first
/// operand's index. `Err` when an unknown option would make bashkit fail first.
fn skip_options(args: &[&str], opts: &WrapperOpts) -> Result<usize, ()> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i];
        if arg == "--" {
            return Ok(i + 1); // end of options
        }
        if let Some(long) = arg.strip_prefix("--") {
            match long_option(long, opts)? {
                Some(next_word) => i += 1 + usize::from(next_word),
                None if opts.lenient => i += 1, // timeout skips unknown flags
                None => return Err(()),         // unknown option — bashkit errors; fall back
            }
        } else if opts.with_value.contains(&arg) {
            i += 2; // flag + value
        } else if opts.attached.iter().any(|f| arg.starts_with(f)) {
            i += 1; // attached value (`-n5`)
        } else if opts.plain.contains(&arg) {
            i += 1;
        } else if arg.len() > 1 && arg.starts_with('-') {
            if !opts.lenient {
                return Err(()); // unknown option — bashkit errors; fall back
            }
            if arg.as_bytes()[1].is_ascii_digit() {
                break; // negative-looking DURATION (timeout)
            }
            i += 1; // timeout skips unknown flags
        } else {
            break; // COMMAND position
        }
    }
    Ok(i)
}

/// Match `--name[=value]` like GNU getopt (exact name or unambiguous prefix).
/// `Ok(Some(next_word))` says whether the value is the following word; `None`
/// when no option matches.
fn long_option(long: &str, opts: &WrapperOpts) -> Result<Option<bool>, ()> {
    let (name, inline) = long
        .split_once('=')
        .map_or((long, false), |(name, _)| (name, true));
    if name.is_empty() {
        return Ok(None);
    }
    let mut known: Vec<(&str, bool)> = Vec::new();
    for (flags, takes_value) in [
        (opts.with_value, true),
        (opts.attached, true),
        (opts.plain, false),
    ] {
        for flag in flags {
            let Some(flag) = flag.strip_prefix("--") else {
                continue;
            };
            let flag = flag.strip_suffix('=').unwrap_or(flag);
            if !known.iter().any(|(known, _)| *known == flag) {
                known.push((flag, takes_value));
            }
        }
    }
    let matched = if let Some(exact) = known.iter().find(|(flag, _)| *flag == name) {
        *exact
    } else {
        let mut hits = known.iter().filter(|(flag, _)| flag.starts_with(name));
        match (hits.next(), hits.next()) {
            (Some(only), None) => *only,
            (Some(_), Some(_)) => return Err(()), // ambiguous prefix — bashkit errors; fall back
            _ => return Ok(None),
        }
    };
    if matched.1 {
        Ok(Some(!inline))
    } else if inline {
        Err(()) // a flag takes no `=value`
    } else {
        Ok(Some(false))
    }
}

/// `find [PATH]... [EXPRESSION]` — register the command of every
/// `-exec`/`-execdir` template (first template arg, up to `;`/`\;`/`+`).
/// Unknown predicates make bashkit fail before dispatching → fall back.
fn collect_find_commands(command: &AnalyzedCommand, names: &mut Vec<String>) -> Result<(), ()> {
    if command.literal_args().is_none() {
        return Err(()); // dynamic args — fall back
    }
    let walk = walk_find(&command.args);
    if !walk.known {
        return Err(()); // unknown predicate (`-delete`, `-ok`, …)
    }
    for template in &walk.templates {
        let cmd = template.first().and_then(|arg| arg.as_deref());
        push_wrapped_arg(cmd, names)?;
    }
    Ok(())
}

/// Execute `command` through the in-process bashkit interpreter.
///
/// `plan.external_names` are bridged to host executables; `timeout` and
/// `cancel` cover the whole script. `sink` streams live output, errors keep
/// partial output, and the result reports the files printed and changed.
///
/// # Panics
///
/// Uses `Handle::block_on`: call only from `spawn_blocking`.
pub(crate) fn execute(
    command: &str,
    workspace: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    plan: ScriptPlan,
    sink: Option<OutputSink>,
) -> ToolOutput {
    // Legacy host output is transcoded to UTF-8, so the script decoder is UTF-8.
    let forwarder = Arc::new(Mutex::new(
        ChunkForwarder::new(sink, UTF_8).watch_stderr_repeats(),
    ));
    let stderr_notices = Arc::new(Mutex::new(StderrNoticeFilter::default()));

    // One mount table for the rewrite, the VFS, and the host-command bridge.
    let home_mount = real_home_mount();
    let mount_specs = mounts(workspace, home_mount.as_ref());
    // Windows: rewrite host-style paths in builtin args to VFS form.
    let script = rewrite_host_paths(command, &plan.analysis, &mount_specs);
    // The report still needs the mounts after `build_bash` takes them.
    let report_mounts = mount_specs.clone();

    let handle = tokio::runtime::Handle::current();
    let (vfs, writes, large_files) = match handle.block_on(build_vfs(
        workspace,
        &mount_specs,
        real_username().as_deref(),
    )) {
        Ok(vfs) => vfs,
        Err(error) => return ToolOutput::new(Err(error)),
    };
    // Every host command joins this job, so an abort takes its whole tree.
    let job = ProcessJob::create();
    let mut bash = build_bash(
        workspace,
        timeout,
        &plan,
        mount_specs,
        home_mount,
        vfs,
        job.clone(),
    );

    let result = handle.block_on(async {
        // Flush time-due chunks while output is quiet.
        let _ticker = FlushTicker(tokio::spawn(flush_ticker(Arc::clone(&forwarder))));
        // A default token never fires, so `None` needs no separate branch.
        let abort = lock(&forwarder).abort_token().unwrap_or_default();
        let push = |stream: OutStream, forwarder: Arc<Mutex<ChunkForwarder>>| {
            move |bytes: Vec<u8>| {
                let forwarder = Arc::clone(&forwarder);
                async move {
                    lock(&forwarder).push(stream, &bytes);
                    Ok::<(), bashkit::Error>(())
                }
            }
        };
        let forward_stderr = Arc::clone(&forwarder);
        let stderr_filter = Arc::clone(&stderr_notices);
        let mut execution = bash
            .execute(&script)
            .capture(MAX_STREAM_BYTES)
            .stdout_fn(push(OutStream::Stdout, Arc::clone(&forwarder)))
            .stderr_fn(move |bytes: Vec<u8>| {
                let forwarder = Arc::clone(&forward_stderr);
                let filtered = lock(&stderr_filter).push(&bytes);
                async move {
                    if !filtered.is_empty() {
                        lock(&forwarder).push(OutStream::Stderr, &filtered);
                    }
                    Ok::<(), bashkit::Error>(())
                }
            })
            .into_future();
        let map_exec = |result: bashkit::Result<ExecResult>| {
            result.map_err(|error| script_error(error, &forwarder, timeout, &large_files))
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(error_with_partial(&forwarder, CANCEL_REASON)),
            result = &mut execution => map_exec(result),
            _ = abort.cancelled() => {
                // Let a script that is already finishing win over its abort.
                let finished = tokio::time::timeout(GUARD_FINISH_GRACE, &mut execution).await;
                if cancel.is_cancelled() {
                    Err(error_with_partial(&forwarder, CANCEL_REASON))
                } else {
                    match finished {
                        Ok(result) => map_exec(result),
                        Err(_) => Err(repeated_output_error(&forwarder)),
                    }
                }
            }
            // Backstop in case an interpreter path misses its own deadline.
            _ = tokio::time::sleep(timeout + Duration::from_secs(1)) => {
                Err(error_with_partial(&forwarder, &timeout_message(timeout)))
            }
        }
    });
    // Only an aborted or errored script can leave host commands behind.
    if result.is_err()
        && let Some(job) = &job
    {
        job.terminate();
    }
    let result = result.map(|result| format_exec_result(&result));

    // Flush carried/coalesced bytes; the aborted ticker may still hold the lock.
    let trailing = lock(&stderr_notices).finish();
    if let Some(mut guard) = super::try_lock_for(&forwarder, Duration::from_millis(200)) {
        if !trailing.is_empty() {
            guard.push(OutStream::Stderr, &trailing);
        }
        guard.finish();
    }
    let files = FileAccess {
        read: printed_files(&plan.analysis, workspace, &report_mounts),
        modified: writes.modified(),
    };
    ToolOutput::with_files(result, files)
}

/// Map an interpreter failure to the tool error, keeping partial output.
fn script_error(
    error: bashkit::Error,
    forwarder: &Arc<Mutex<ChunkForwarder>>,
    timeout: Duration,
    large_files: &LargeFileLog,
) -> String {
    use bashkit::{Error, ExecutionBudgetExceeded as Budget, LimitExceeded};
    match error {
        Error::Cancelled
        | Error::ResourceLimit(LimitExceeded::ExecutionBudget(Budget::Cancelled)) => {
            error_with_partial(forwarder, CANCEL_REASON)
        }
        Error::ResourceLimit(LimitExceeded::Timeout(_))
        | Error::ResourceLimit(LimitExceeded::ExecutionBudget(Budget::Deadline { .. })) => {
            error_with_partial(forwarder, &timeout_message(timeout))
        }
        error @ Error::ResourceLimit(LimitExceeded::ExecutionBudget(
            Budget::LiveBytes { .. } | Budget::InputBytes { .. },
        )) => {
            let reason = error.to_string() + &large_files.report();
            error_with_partial(forwarder, &reason)
        }
        error => error.to_string(),
    }
}

/// The guard's abort reason plus captured partial output.
fn repeated_output_error(forwarder: &Arc<Mutex<ChunkForwarder>>) -> String {
    let reason = lock(forwarder)
        .abort_reason()
        .expect("the abort token only fires with a reason")
        .to_string();
    error_with_partial(forwarder, &reason)
}

/// Timeout/cancel error plus captured output (bare reason if the lock is held).
fn error_with_partial(forwarder: &Arc<Mutex<ChunkForwarder>>, reason: &str) -> String {
    let Some(guard) = super::try_lock_for(forwarder, super::CAPTURE_GRACE) else {
        return reason.to_string();
    };
    let mut msg = reason.to_string();
    guard.append_partial_output(&mut msg);
    msg
}

/// Periodically tick the forwarder while the script runs.
async fn flush_ticker(forwarder: Arc<Mutex<ChunkForwarder>>) {
    loop {
        tokio::time::sleep(super::COALESCE_MS).await;
        lock(&forwarder).tick();
    }
}

/// Abort-on-drop guard so the ticker never outlives the script (including
/// when the enclosing future is dropped on timeout/cancel).
struct FlushTicker(tokio::task::JoinHandle<()>);

impl Drop for FlushTicker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Encoding for a bridged command, from its name and literal arguments.
fn host_encoding(plan: &ScriptPlan, program: &str) -> &'static Encoding {
    let args = plan
        .analysis
        .commands
        .iter()
        .filter(|command| command.name.as_deref() == Some(program))
        .flat_map(|command| command.args.iter().flatten().map(String::as_str));
    super::host_command_encoding(program, args)
}

/// Build a bashkit `Bash` with crabot's mounts, env, and host-command bridges.
fn build_bash(
    workspace: &Path,
    timeout: Duration,
    plan: &ScriptPlan,
    mount_specs: Vec<RealMount>,
    home_mount: Option<RealMount>,
    vfs: Arc<dyn FileSystem>,
    job: Option<Arc<ProcessJob>>,
) -> Bash {
    let workspace_vfs = super::convert_path_to_unix_style(workspace);
    let shared_mounts: Arc<[RealMount]> = Arc::from(mount_specs);

    // Mounts and policy come from `build_vfs`; bashkit wraps them with RootFs,
    // MountableFs, and FollowFs.
    let mut builder = Bash::builder().cwd(PathBuf::from(&workspace_vfs)).fs(vfs);

    builder = builder.limits(
        ExecutionLimits::default()
            .timeout(timeout)
            .max_commands(1_000_000)
            .max_live_intermediate_bytes(MAX_LIVE_INTERMEDIATE_BYTES)
            .max_stdout_bytes(MAX_STREAM_BYTES)
            .max_stderr_bytes(MAX_STREAM_BYTES),
    );

    // Real host identity — whoami/hostname/uname -n report the actual host.
    if let Some(username) = real_username() {
        builder = builder.username(username);
    }
    if let Some(hostname) = real_hostname() {
        builder = builder.hostname(hostname);
    }

    // curl/wget (http_client feature): open policy like the `fetch` tool,
    // limits raised to bashkit's cap (600s / 64 MB).
    builder = builder
        .network(NetworkAllowlist::allow_all().block_private_ips(false))
        .http_limits(HttpLimits {
            timeout: Duration::from_secs(600),
            max_response_bytes: 64 * 1024 * 1024,
        });

    // Route sandbox curl/wget through the system proxy when applied.
    if let Some(transport) = super::proxy::system_proxy_transport() {
        builder = builder.http_transport(transport);
    }

    // Seed env from host, minus HOME (seeded from the VFS home mount so `~`
    // expands to a POSIX path) and secrets (`*API_KEY` names). `PATH` is seeded
    // MSYS-style below, always as `PATH` whatever spelling the host uses.
    let mut host_path = None;
    for (key, value) in std::env::vars() {
        if super::is_path_env_key(&key) {
            host_path = Some(value);
        } else if key != "HOME" && !super::is_secret_env_key(&key) {
            builder = builder.env(key, value);
        }
    }
    if let Some(path) = host_path {
        builder = builder.env("PATH", super::convert_path_list_to_posix(&path));
    }
    if let Some(home) = &home_mount {
        builder = builder.env("HOME", home.vfs_path.to_string_lossy().into_owned());
    }

    // Seed bash platform variables — hosts without bash (native Windows)
    // export none of these. Seeded after host vars, so they always win.
    let (ostype, machine) = platform_labels();
    builder = builder
        .env("OSTYPE", ostype)
        .env("HOSTTYPE", std::env::consts::ARCH)
        .env("MACHTYPE", format!("{}-{machine}", std::env::consts::ARCH));
    // What the host bash exports — MSYS tools read their platform here.
    #[cfg(windows)]
    if let Some(msystem) = super::uname::host_msystem() {
        builder = builder.env("MSYSTEM", msystem);
    }

    // Real CPython 3.14 in a Wasm sandbox, only where the host has none: a fresh
    // instance per call, capped by `CPythonLimits` and the script deadline.
    #[cfg(feature = "python")]
    if !host_python_available() {
        builder =
            builder.cpython_with_limits(bashkit::CPythonLimits::default().max_duration(timeout));
    }

    // bashkit's own `which`/`type` search its virtual `/bin` and `/usr/bin`
    // stubs; these two report what actually runs — replace both.
    let lookup = Arc::new(CommandLookup {
        mounts: Arc::clone(&shared_mounts),
        functions: plan.analysis.functions.iter().cloned().collect(),
    });
    builder = builder
        .builtin(
            "which",
            Box::new(WhichBuiltin {
                lookup: Arc::clone(&lookup),
            }),
        )
        .builtin("type", Box::new(TypeBuiltin { lookup }));

    // Bridge each host command; bashkit's own `uname` reports a virtual platform.
    let host_command = |program: String| {
        let encoding = host_encoding(plan, &program);
        HostCommand {
            fallback: super::console_fallback(encoding),
            encoding,
            program,
            mounts: Arc::clone(&shared_mounts),
            home: home_mount.clone(),
            job: job.clone(),
        }
    };
    for name in &plan.external_names {
        builder = builder.command(name.clone(), host_command(name.clone()));
    }
    // Unix always has `uname`; Windows may not, so the fallback covers it.
    #[cfg(windows)]
    {
        let host = super::uname::host_uname()
            .map(|path| host_command(path.to_string_lossy().into_owned()));
        builder = builder.command("uname", super::uname::Uname::new(host));
    }
    #[cfg(not(windows))]
    if let Some(uname) = super::uname::host_uname() {
        builder = builder.command("uname", host_command(uname.to_string_lossy().into_owned()));
    }

    builder.build()
}

/// Host command bridged into the interpreter as a streaming command.
pub(crate) struct HostCommand {
    /// Program to spawn: a `PATH` name or the resolved host `uname` path.
    program: String,
    /// Re-encode child output from this encoding; `UTF_8` passes through.
    encoding: &'static Encoding,
    /// Console code page for UTF-8 commands whose output is legacy.
    fallback: Option<&'static Encoding>,
    /// VFS mount table, shared with `build_bash` via Arc.
    mounts: Arc<[RealMount]>,
    /// Seeded home mount; maps the interpreter's VFS HOME to the host path.
    home: Option<RealMount>,
    /// Job object owning every host process this script spawns.
    job: Option<Arc<ProcessJob>>,
}

/// Mirror the script env into the child: native `PATH`, remapped HOME, no secrets.
fn apply_child_env(
    cmd: &mut std::process::Command,
    env: &HashMap<String, String>,
    path: Option<&str>,
    home: Option<&RealMount>,
) {
    cmd.env_clear();
    for (key, value) in env {
        // The script's `PATH` is applied below; HOME maps back to its host path.
        if super::is_path_env_key(key) {
            continue;
        }
        if key == "HOME"
            && let Some(home) = home
            && value.as_str() == home.vfs_path.to_string_lossy()
        {
            // Only the seeded VFS spelling remaps; a script-assigned HOME passes through.
            cmd.env("HOME", &home.host_path);
        } else if !super::is_secret_env_key(key) {
            cmd.env(key, value);
        }
    }
    if let Some(path) = path {
        cmd.env("PATH", super::convert_path_list_to_native(path));
    }
    // No host home: keep the inherited HOME as a fallback.
    if home.is_none()
        && let Some(home_dir) = std::env::var_os("HOME")
    {
        cmd.env("HOME", home_dir);
    }
}

impl HostCommand {
    /// Build the child command, or the reason it cannot run.
    fn prepare(&self, ctx: &CommandContext<'_>) -> Result<tokio::process::Command, String> {
        let cwd = resolve_cwd(ctx.cwd, &self.mounts)?;
        let path = ctx.env.get("PATH").map(String::as_str);
        let paths = path_lists_for_host(path);
        let mut cmd =
            tokio::process::Command::new(super::resolve_command(&self.program, &paths, &cwd));
        let args = super::convert_args_for_host(ctx.args);
        cmd.args(args.iter())
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        apply_child_env(cmd.as_std_mut(), ctx.env, path, self.home.as_ref());
        super::detach_child(cmd.as_std_mut());
        Ok(cmd)
    }
}

#[async_trait]
impl Command for HostCommand {
    async fn execute(&self, ctx: CommandContext<'_>) -> bashkit::Result<CommandStatus> {
        let diagnostic = ctx.stderr.clone();
        let name = ctx.name;
        let mut cmd = match self.prepare(&ctx) {
            Ok(cmd) => cmd,
            Err(error) => {
                let _ = diagnostic.write_all(error.as_bytes()).await;
                return Ok(CommandStatus::with_code(1));
            }
        };
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                let message = if error.kind() == std::io::ErrorKind::NotFound {
                    format!("bash: {name}: command not found\n")
                } else {
                    format!("bash: {name}: {error}\n")
                };
                let _ = diagnostic.write_all(message.as_bytes()).await;
                return Ok(CommandStatus::with_code(127));
            }
        };
        if let (Some(job), Some(pid)) = (self.job.as_ref(), child.id()) {
            job.try_assign(pid);
        }

        let status = match wait_with_pipes(
            &mut child,
            ctx.stdin.clone(),
            ctx.stdout.clone(),
            ctx.stderr.clone(),
            self.encoding,
            self.fallback,
        )
        .await
        {
            Ok(status) => status,
            Err(bashkit::Error::Io(error)) => {
                let message = format!("bash: {name}: {error}\n");
                let _ = diagnostic.write_all(message.as_bytes()).await;
                return Ok(CommandStatus::with_code(1));
            }
            Err(error) => return Err(error),
        };
        Ok(CommandStatus::with_code(super::exit_code_of(&status)))
    }
}

/// Wait for `child` while pumping its stdio, so a full pipe can't block it.
async fn wait_with_pipes(
    child: &mut tokio::process::Child,
    stdin: CommandInput,
    stdout: CommandOutput,
    stderr: CommandOutput,
    encoding: &'static Encoding,
    fallback: Option<&'static Encoding>,
) -> bashkit::Result<std::process::ExitStatus> {
    let mut guard = KillTree(child.id());
    let mut feed = Box::pin(feed_stdin(stdin, child.stdin.take()));
    let mut out = Box::pin(pump(child.stdout.take(), stdout, encoding, fallback));
    let mut err = Box::pin(pump(child.stderr.take(), stderr, encoding, fallback));

    let (mut feed_done, mut out_done, mut err_done) = (false, false, false);
    let status = loop {
        tokio::select! {
            status = child.wait() => break status,
            result = &mut feed, if !feed_done => {
                feed_done = true;
                result?;
            }
            result = &mut out, if !out_done => {
                out_done = true;
                result?;
            }
            result = &mut err, if !err_done => {
                err_done = true;
                result?;
            }
        }
    };
    guard.0 = None; // reaped: never signal a reused pid
    drop(feed);
    // A grandchild may still hold the pipes open after the child exits.
    let drained = tokio::time::timeout(Duration::from_secs(2), async {
        if !out_done {
            out.as_mut().await?;
        }
        if !err_done {
            err.as_mut().await?;
        }
        Ok::<(), bashkit::Error>(())
    })
    .await;
    if let Ok(result) = drained {
        result?;
    }
    status.map_err(bashkit::Error::Io)
}

/// Kill the child's process tree if the command is dropped before reaping.
struct KillTree(Option<u32>);

impl Drop for KillTree {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            super::kill_process_tree(pid);
        }
    }
}

/// Feed the shell's stdin into the child; a closed child ends it.
async fn feed_stdin(
    input: CommandInput,
    mut stdin: Option<tokio::process::ChildStdin>,
) -> bashkit::Result<()> {
    use tokio::io::AsyncWriteExt;

    let Some(stdin) = stdin.as_mut() else {
        return Ok(());
    };
    while let Some(chunk) = input.read_chunk().await? {
        if stdin.write_all(&chunk).await.is_err() {
            break; // child closed stdin
        }
    }
    Ok(())
}

/// Copy a child pipe into a shell stream; a closed reader stops it.
async fn pump<R>(
    reader: Option<R>,
    out: CommandOutput,
    encoding: &'static Encoding,
    fallback: Option<&'static Encoding>,
) -> bashkit::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let Some(reader) = reader else {
        return Ok(());
    };
    if fallback.is_none() && encoding == UTF_8 {
        return pump_raw(reader, &out).await;
    }
    let decoder = match fallback {
        Some(fallback) => ByteDecoder::auto(fallback),
        None => ByteDecoder::fixed(encoding),
    };
    pump_decoded(reader, &out, decoder).await
}

/// Pass bytes through untouched (already UTF-8).
async fn pump_raw<R>(mut reader: R, out: &CommandOutput) -> bashkit::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut buf = [0u8; 8192];
    loop {
        let read = reader.read(&mut buf).await?;
        if read == 0 || !write_output(out, &buf[..read]).await? {
            return Ok(());
        }
    }
}

/// Re-encode child output into UTF-8 for the shell stream.
async fn pump_decoded<R>(
    mut reader: R,
    out: &CommandOutput,
    mut decoder: ByteDecoder,
) -> bashkit::Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut buf = [0u8; 8192];
    loop {
        let read = reader.read(&mut buf).await?;
        if read == 0 {
            let text = decoder.finish();
            let _ = write_output(out, text.as_bytes()).await?;
            return Ok(());
        }
        let text = decoder.feed(&buf[..read]);
        if !write_output(out, text.as_bytes()).await? {
            return Ok(());
        }
    }
}

/// Write one chunk; `false` when the reader closed its end.
async fn write_output(out: &CommandOutput, bytes: &[u8]) -> bashkit::Result<bool> {
    if bytes.is_empty() {
        return Ok(true);
    }
    match out.write_all(bytes).await {
        Ok(()) => Ok(true),
        Err(bashkit::Error::Io(error)) if error.kind() == std::io::ErrorKind::BrokenPipe => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

// ── Introspection builtins (`which`, `type`) ────────────────────────
//
// bashkit answers from its virtual `/bin` stubs; these resolve through the
// script's `$PATH` (probing `PATHEXT`), then the host search, printing VFS paths.

/// What a command name resolves to, in the shell's lookup order.
enum CommandKind {
    Function,
    Keyword,
    Builtin,
    /// A file, as the VFS spells it.
    File(String),
}

impl CommandKind {
    /// The word `type -t` prints.
    fn label(&self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Keyword => "keyword",
            Self::Builtin => "builtin",
            Self::File(_) => "file",
        }
    }

    /// The line `type` prints.
    fn describe(&self, name: &str) -> String {
        match self {
            Self::Function => format!("{name} is a function"),
            Self::Keyword => format!("{name} is a shell keyword"),
            Self::Builtin => format!("{name} is a shell builtin"),
            Self::File(path) => format!("{name} is {path}"),
        }
    }
}

/// Command lookup shared by [`WhichBuiltin`] and [`TypeBuiltin`].
struct CommandLookup {
    /// VFS mount table, shared with [`HostCommand`].
    mounts: Arc<[RealMount]>,
    /// Functions the script defines — bashkit's analysis collects them, since
    /// a custom builtin cannot see the interpreter's own table.
    functions: HashSet<String>,
}

impl CommandLookup {
    /// The kind the interpreter dispatches itself; `None` when a file has to
    /// be found.
    fn dispatched(&self, name: &str) -> Option<CommandKind> {
        if self.functions.contains(name) {
            Some(CommandKind::Function)
        } else if is_keyword(name) {
            Some(CommandKind::Keyword)
        } else if is_interpreter_builtin(name) {
            Some(CommandKind::Builtin)
        } else {
            None
        }
    }

    /// The operand as the VFS spells it: a native Windows path
    /// (`C:\tools\tool.exe`) resolves through the mount table, everything else
    /// passes through. [`rewrite_host_paths`] converts most host-shaped args,
    /// but `type`'s operands are protected from it — the lookup owns those.
    fn vfs_operand<'a>(&self, name: &'a str) -> Cow<'a, str> {
        #[cfg(windows)]
        if let Some(vfs) = host_arg_to_vfs(name, &self.mounts) {
            return Cow::Owned(vfs);
        }
        Cow::Borrowed(name)
    }

    /// Every file `name` resolves to, in search order; `all` keeps looking
    /// past the first hit (`which -a`).
    async fn files(&self, name: &str, ctx: &BuiltinContext<'_>, all: bool) -> Vec<String> {
        let extensions = path_extensions(ctx.env);
        let operand = self.vfs_operand(name);
        let name = operand.as_ref();
        // A path-shaped operand names one file (`./tool`, `/tools/tool`).
        if name.contains('/') {
            let (dir, file) = split_operand(name, ctx.cwd);
            return self
                .probe(&dir, &file, &extensions, &ctx.fs)
                .await
                .into_iter()
                .collect();
        }
        let path = ctx
            .variables
            .get("PATH")
            .or_else(|| ctx.env.get("PATH"))
            .map(String::as_str);
        let mut found = Vec::new();
        for dir in path_dirs(path, ctx.cwd) {
            if let Some(file) = self.probe(&dir, name, &extensions, &ctx.fs).await {
                found.push(file);
                if !all {
                    break;
                }
            }
        }
        // Last in search order is the host search a bridged command spawns
        // through: it still reaches what no mount covers (`/usr/bin` on
        // Windows). `-a` lists it too, minus a file the VFS already found under
        // another spelling of the same file (`/tmp/x` vs `/c/…/Temp/x`).
        if (found.is_empty() || all)
            && let Some(file) = self.host_file(name, path, ctx)
            && !found
                .iter()
                .any(|seen| same_file(seen, &file, &self.mounts))
        {
            found.push(file);
        }
        found
    }

    /// The first runnable `name` in `dir`, in VFS spelling ([`vfs_join`] keeps
    /// `/` separators, bashkit #2425): the name itself, then its `PATHEXT`
    /// spellings (`npx` → `npx.cmd`) when it has none.
    async fn probe(
        &self,
        dir: &Path,
        name: &str,
        extensions: &[String],
        fs: &Arc<dyn FileSystem>,
    ) -> Option<String> {
        let mut spellings = vec![name.to_string()];
        if Path::new(name).extension().is_none() {
            spellings.extend(extensions.iter().map(|ext| format!("{name}{ext}")));
        }
        for spelling in spellings {
            let candidate = vfs_join(dir, &spelling);
            if is_command_file(&candidate, &self.mounts, fs).await {
                return Some(super::convert_path_to_unix_style(&candidate));
            }
        }
        None
    }

    /// The host executable `name` resolves to, in VFS spelling; `None` when the
    /// host search finds nothing.
    fn host_file(
        &self,
        name: &str,
        path: Option<&str>,
        ctx: &BuiltinContext<'_>,
    ) -> Option<String> {
        // An unmounted cwd has no host answer either — the bridge refused to
        // spawn there ([`HostCommand`]) — and a stand-in cwd would only
        // resolve relative `$PATH` entries against the wrong directory.
        let cwd = resolve_cwd(ctx.cwd, &self.mounts).ok()?;
        let paths = path_lists_for_host(path);
        let resolved = super::resolve_command(name, &paths, &cwd);
        let host = resolved.to_string_lossy();
        // `resolve_command` echoes a name it could not resolve: a bare name
        // resolves through `$PATH` alone, so the echo means a miss; a path-shaped
        // operand (UNC, root-relative) is echoed only when it is not there.
        if host == name && (is_bare_name(name) || !resolved.is_file()) {
            return None;
        }
        // Windows: the mount table spells a native path best (`E:\x` → `/tmp/x`);
        // the conversion below covers what it does not map (`E:\x` → `/e/x`).
        #[cfg(windows)]
        if let Some(vfs) = host_arg_to_vfs(&host, &self.mounts) {
            return Some(vfs);
        }
        Some(super::convert_path_to_unix_style(&resolved))
    }
}

/// `which` — a file on the script's `$PATH` (a bridged host command reports the
/// executable that runs), else a name the interpreter dispatches itself.
struct WhichBuiltin {
    lookup: Arc<CommandLookup>,
}

#[async_trait]
impl Builtin for WhichBuiltin {
    async fn execute(&self, ctx: BuiltinContext<'_>) -> bashkit::Result<ExecResult> {
        let (options, names) = split_options(ctx.args);
        // Only `-a`/`--all` change the answer; the other options are ignored.
        let all = options.iter().any(|o| matches!(*o, "-a" | "--all"));
        let mut output = String::new();
        let mut all_found = true;
        for name in names {
            let mut files = self.lookup.files(name, &ctx, all).await;
            if files.is_empty() {
                // No file, but the interpreter may run it itself (`json`, a
                // function): report the name, as bashkit's `which` did.
                if self.lookup.dispatched(name).is_none() {
                    all_found = false;
                    continue;
                }
                files.push(name.to_string());
            }
            for file in &files {
                // `-a` prints a line per match; a path prints as the VFS spells it.
                let _ = writeln!(output, "{file}");
            }
        }
        Ok(ExecResult {
            stdout: output.into(),
            exit_code: if all_found { 0 } else { 1 },
            ..Default::default()
        })
    }
}

/// The usage line `type` errors carry.
const TYPE_USAGE: &str = "type [-afptP] name [name ...]";

/// `type` — describe a command: the interpreter's builtins, keywords, and
/// functions, or the file `$PATH` resolves to.
struct TypeBuiltin {
    lookup: Arc<CommandLookup>,
}

#[async_trait]
impl Builtin for TypeBuiltin {
    async fn execute(&self, ctx: BuiltinContext<'_>) -> bashkit::Result<ExecResult> {
        // `-t` kind word, `-p`/`-P` file, `-a` all matches, `-f` no functions.
        let (options, names) = split_options(ctx.args);
        let mut type_only = false;
        let mut path_only = false;
        let mut show_all = false;
        let mut no_functions = false;
        for option in options {
            for c in option[1..].chars() {
                match c {
                    't' => type_only = true,
                    'p' | 'P' => path_only = true,
                    'a' => show_all = true,
                    'f' => no_functions = true,
                    _ => {
                        return Ok(ExecResult::err(
                            format!(
                                "bash: type: -{c}: invalid option\ntype: usage: {TYPE_USAGE}\n"
                            ),
                            1,
                        ));
                    }
                }
            }
        }
        if names.is_empty() {
            return Ok(ExecResult::err(
                format!("bash: type: usage: {TYPE_USAGE}\n"),
                1,
            ));
        }

        let mut output = String::new();
        let mut errors = String::new();
        let mut all_found = true;
        for name in names {
            let mut kinds: Vec<CommandKind> = Vec::new();
            // `-p`/`-P` take the file alone (`-f` drops functions).
            if !path_only
                && let Some(kind) = self.lookup.dispatched(name)
                && !(no_functions && matches!(kind, CommandKind::Function))
            {
                kinds.push(kind);
            }
            if kinds.is_empty() || show_all {
                kinds.extend(
                    self.lookup
                        .files(name, &ctx, show_all)
                        .await
                        .into_iter()
                        .map(CommandKind::File),
                );
            }
            let Some(first) = kinds.first() else {
                all_found = false;
                // Bash reports a plain lookup failure only; `-t`/`-p` stay silent.
                if !type_only && !path_only {
                    let _ = writeln!(errors, "bash: type: {name}: not found");
                }
                continue;
            };
            if type_only {
                let _ = writeln!(output, "{}", first.label());
            } else {
                for kind in &kinds {
                    let _ = writeln!(output, "{}", kind.describe(name));
                }
            }
        }

        Ok(ExecResult {
            stdout: output.into(),
            stderr: errors.into(),
            exit_code: if all_found { 0 } else { 1 },
            ..Default::default()
        })
    }
}

/// Split args into option words and operands; `--` ends the options.
fn split_options(args: &[String]) -> (Vec<&str>, Vec<&str>) {
    let mut options = Vec::new();
    let mut operands = Vec::new();
    let mut terminated = false;
    for arg in args {
        if terminated || !arg.starts_with('-') || arg == "-" {
            operands.push(arg.as_str());
        } else if arg == "--" {
            terminated = true;
        } else {
            options.push(arg.as_str());
        }
    }
    (options, operands)
}

/// `PATH` directories in order; a relative entry resolves against the cwd.
fn path_dirs(path: Option<&str>, cwd: &Path) -> Vec<PathBuf> {
    let Some(path) = path else {
        return Vec::new();
    };
    path.split(':')
        .filter(|dir| !dir.is_empty())
        .map(|dir| vfs_join(cwd, dir))
        .collect()
}

/// Extensions probed on Windows (`cargo` → `cargo.exe`), from the script's
/// `PATHEXT`; empty on Unix, where a name is the file name.
fn path_extensions(env: &HashMap<String, String>) -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    env.get("PATHEXT")
        .map_or(".COM;.EXE;.BAT;.CMD", String::as_str)
        .split(';')
        .filter(|ext| ext.len() > 1 && ext.starts_with('.'))
        .map(str::to_ascii_lowercase) // the filesystem ignores case
        .collect()
}

/// Whether the VFS candidate is a runnable file: inside a mount, not a directory,
/// and executable (Windows: the host resolver decides instead).
async fn is_command_file(vfs: &Path, mounts: &[RealMount], fs: &Arc<dyn FileSystem>) -> bool {
    // A memory-only VFS file has nothing to spawn.
    let Some(host) = resolve_vfs(vfs, mounts) else {
        return false;
    };
    let Ok(meta) = fs.stat(vfs).await else {
        return false;
    };
    if meta.file_type.is_dir() {
        return false;
    }
    // The default rootfs answers `/bin`/`/usr/bin` with a per-builtin stub;
    // without the host file behind it, there is nothing to spawn.
    if !host.is_file() {
        return false;
    }
    if cfg!(windows) {
        // `which_in` applies the rule `PATH` probing uses for an absolute path:
        // a real executable image — the VFS cannot tell a PE from data. It also
        // appends `PATHEXT` spellings and re-cases the match from the directory
        // listing, so compare names: an extensionless file is a command only when
        // its own image runs, not a sibling's.
        which::which_in(&host, None::<&str>, Path::new(".")).is_ok_and(|found| {
            match (found.file_name(), host.file_name()) {
                (Some(found), Some(candidate)) => {
                    host_eq(&found.to_string_lossy(), &candidate.to_string_lossy())
                }
                _ => false,
            }
        })
    } else {
        meta.mode & 0o111 != 0
    }
}

/// Whether `name` is a plain command name — no path separator, so `$PATH` is the
/// only place it resolves; `which_in` resolves every other shape as a path.
fn is_bare_name(name: &str) -> bool {
    !name.contains('/') && (!cfg!(windows) || !name.contains('\\'))
}

/// Whether two VFS spellings name the same file: the mount table can reach one
/// file from several roots (`/tmp/x` and `/c/…/Temp/x`).
fn same_file(a: &str, b: &str, mounts: &[RealMount]) -> bool {
    if a == b {
        return true;
    }
    match (
        resolve_vfs(Path::new(a), mounts),
        resolve_vfs(Path::new(b), mounts),
    ) {
        (Some(a), Some(b)) => host_eq(&a.to_string_lossy(), &b.to_string_lossy()),
        _ => false,
    }
}

/// Whether two host-visible names are the same; the host filesystem ignores
/// case on Windows.
fn host_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Directory and file name of a path-shaped operand (`./tool`, `/tools/tool`);
/// a relative directory resolves against the cwd.
fn split_operand(name: &str, cwd: &Path) -> (PathBuf, String) {
    let path = Path::new(name);
    let file = path
        .file_name()
        .map(|file| file.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = match path.parent() {
        Some(parent) if parent.has_root() => parent.to_path_buf(),
        Some(parent) if !parent.as_os_str().is_empty() => vfs_join(cwd, parent),
        _ => cwd.to_path_buf(),
    };
    (dir, file)
}

/// Whether `name` is a shell keyword — a copy of bashkit's private
/// `interpreter::is_keyword`, so `type` agrees with the dispatch.
fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "if" | "then"
            | "else"
            | "elif"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "case"
            | "esac"
            | "in"
            | "function"
            | "select"
            | "time"
            | "{"
            | "}"
            | "[["
            | "]]"
            | "!"
    )
}

/// Translate the bashkit VFS cwd to the real host path via the mount table.
fn resolve_cwd(vfs_cwd: &Path, mount_specs: &[RealMount]) -> Result<PathBuf, String> {
    resolve_vfs(vfs_cwd, mount_specs)
        .ok_or_else(|| format!("host command outside mapped cwd: {}", vfs_cwd.display()))
}

/// Resolve a VFS absolute path through the mount table; `None` when unmapped.
fn resolve_vfs(vfs: &Path, mount_specs: &[RealMount]) -> Option<PathBuf> {
    mount_table::host_path_of(vfs, mount_specs, false)
}

/// `PATH` lists a command is resolved through: the script's own, then the
/// host's — the system environment.
fn path_lists_for_host(path: Option<&str>) -> Vec<String> {
    path.map(super::convert_path_list_to_native)
        .into_iter()
        .chain(super::host_path_lists(None))
        .collect()
}

/// Rewrite host-style paths in builtin args to VFS form. A string is replaced
/// only when EVERY remaining occurrence is a convertible builtin arg — the
/// census counts arg occurrences, so heredoc bodies, comments, and protected
/// positions (patterns, output text, bridged commands) skip the string.
/// Longest first: rewriting `E:/x/y` removes the occurrence of `E:/x` inside
/// it, so a shorter arg that is a string prefix of a longer one still
/// converts (`cat E:/x/y E:/x`).
#[cfg(windows)]
fn rewrite_host_paths<'a>(
    script: &'a str,
    analysis: &ScriptAnalysis,
    mounts: &[RealMount],
) -> Cow<'a, str> {
    // Fast path: every convertible host path contains a drive `:`.
    if !script.contains(':') {
        return Cow::Borrowed(script);
    }
    let mut convertible: Vec<_> = classify_args(analysis)
        .into_iter()
        .filter(|(_, (class, _))| *class == Convert)
        .collect();
    convertible.sort_by_key(|(arg, _)| std::cmp::Reverse(arg.len()));
    let mut rewritten = script.to_string();
    for (arg, (_, count)) in convertible {
        if rewritten.matches(&arg).count() != count {
            continue;
        }
        if let Some(vfs) = host_arg_to_vfs(&arg, mounts) {
            rewritten = rewritten.replace(&arg, &vfs);
        }
    }
    if rewritten == script {
        Cow::Borrowed(script)
    } else {
        Cow::Owned(rewritten)
    }
}

/// Identity on Unix: VFS paths are the real host paths, so nothing rewrites.
#[cfg(not(windows))]
fn rewrite_host_paths<'a>(
    script: &'a str,
    _analysis: &ScriptAnalysis,
    _mounts: &[RealMount],
) -> Cow<'a, str> {
    Cow::Borrowed(script)
}

/// Per-string census: class (`Protect` wins) and occurrence count.
#[cfg(windows)]
type ArgCensus = HashMap<String, (ArgClass, usize)>;

/// Per-argument classification for the rewrite.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgClass {
    /// May be rewritten to VFS form (host-shaped builtin file operand).
    Convert,
    /// Never rewritten.
    Protect,
}

#[cfg(windows)]
use ArgClass::{Convert, Protect};

/// Census of every literal argument: `Protect` on any occurrence wins.
#[cfg(windows)]
fn classify_args(analysis: &ScriptAnalysis) -> ArgCensus {
    let mut census = HashMap::new();
    for command in &analysis.commands {
        let Some(name) = command.name.as_deref() else {
            continue; // dynamic names already made the analysis opaque
        };
        // A wrapper's args repeat its command's; that command's own entry
        // decides whether its operands convert (builtin) or stay native (host).
        if is_interpreter_builtin(name) && WRAPPER_BUILTINS.contains(&name) {
            continue;
        }
        // Bridged host commands keep native paths; protect-all builtins take
        // no file operands.
        if !is_interpreter_builtin(name) || PROTECT_ALL_BUILTINS.contains(&name) {
            for arg in command.args.iter().flatten() {
                add_census(&mut census, arg, Protect);
            }
        } else if name == "find" {
            classify_find_args(command, &mut census);
        } else if let Some(opts) = pattern_first_opts(name) {
            classify_pattern_first_args(command, &opts, &mut census);
        } else {
            classify_convert_all_args(command, &mut census);
        }
    }
    // Redirects are opened by the interpreter itself (VFS), even for bridged
    // commands, so their paths always convert.
    for redirect in &analysis.redirects {
        if let Some(path) = &redirect.path {
            add_census(&mut census, path, Convert);
        }
    }
    census
}

/// Record one literal argument occurrence; `Protect` on any occurrence wins.
#[cfg(windows)]
fn add_census(census: &mut ArgCensus, arg: &str, class: ArgClass) {
    let entry = census.entry(arg.to_string()).or_insert((Convert, 0));
    entry.1 += 1;
    if class == Protect {
        entry.0 = Protect;
    }
}

/// Builtins whose args are output/format text or variable handling — never
/// rewritten, even when host-path-shaped.
#[cfg(windows)]
const PROTECT_ALL_BUILTINS: &[&str] = &[
    "echo", "printf", "test", "[", "expr", // output/format text
    // (`watch`/`parallel` need no entry: their stubs fail analysis first)
    "read", "declare", "typeset", "local", "export", "unset", "set", "shopt", "return", "exit",
    "wait", "kill", "sleep", "seq", "true", "false", "shift", "let", "alias", "unalias", "type",
    "hash", "help", "history", "umask", "ulimit", // variables & flow control
];

/// Option table of a pattern-first builtin: the first bare operand is the
/// pattern/program (protected), later operands are files (converted).
#[cfg(windows)]
struct PatternFirstOpts {
    /// `(flag, class)` — the next arg is the flag's value (pattern source,
    /// non-path value, or file).
    value: &'static [(&'static str, ArgClass)],
    /// `(prefix, class)` — attached value (`--flag=<value>`).
    attached: &'static [(&'static str, ArgClass)],
    /// Of the above, the flags supplying the pattern/program: once one is
    /// seen, the first bare operand is a file.
    program: &'static [&'static str],
}

#[cfg(windows)]
fn pattern_first_opts(name: &str) -> Option<PatternFirstOpts> {
    let opts = match name {
        "grep" | "rg" => PatternFirstOpts {
            value: &[
                ("-e", Protect),
                ("--regexp", Protect),
                ("-A", Protect),
                ("-B", Protect),
                ("-C", Protect),
                ("-m", Protect),
                ("--after-context", Protect),
                ("--before-context", Protect),
                ("--context", Protect),
                ("--max-count", Protect),
                ("-f", Convert),
                ("--file", Convert),
            ],
            attached: &[
                ("--regexp=", Protect),
                ("--include=", Protect),
                ("--exclude=", Protect),
                ("--exclude-dir=", Protect),
                ("--color=", Protect),
                ("--file=", Convert),
            ],
            program: &["-e", "--regexp", "-f", "--file", "--regexp=", "--file="],
        },
        "sed" => PatternFirstOpts {
            value: &[
                ("-e", Protect),
                ("--expression", Protect),
                ("-f", Convert),
                ("--file", Convert),
            ],
            attached: &[
                ("--expression=", Protect),
                ("--in-place=", Protect),
                ("--file=", Convert),
            ],
            program: &[
                "-e",
                "--expression",
                "-f",
                "--file",
                "--expression=",
                "--file=",
            ],
        },
        "awk" => PatternFirstOpts {
            value: &[
                ("-F", Protect),
                ("-v", Protect),
                ("--assign", Protect),
                ("-f", Convert),
                ("--file", Convert),
            ],
            attached: &[("--field-separator=", Protect), ("--file=", Convert)],
            program: &["-f", "--file", "--file="],
        },
        // No `jq` arm: the jq feature is off in this build, so jq is bridged
        // (args protected) — re-add if the feature is ever enabled.
        _ => return None,
    };
    Some(opts)
}

/// Scan a pattern-first builtin's args: flags consume their values with the
/// flag's class; the first bare operand is the pattern/program, later bare
/// operands are files.
#[cfg(windows)]
fn classify_pattern_first_args(
    command: &AnalyzedCommand,
    opts: &PatternFirstOpts,
    census: &mut ArgCensus,
) {
    let mut program_supplied = false;
    let mut operand_seen = false;
    let args = command.args.as_slice();
    let mut i = 0;
    while i < args.len() {
        let Some(arg) = args[i].as_deref() else {
            i += 1;
            continue;
        };
        if let Some((_, class)) = opts.value.iter().find(|(flag, _)| *flag == arg) {
            program_supplied |= opts.program.contains(&arg);
            if let Some(value) = args.get(i + 1).and_then(|a| a.as_deref()) {
                add_census(census, value, *class);
            }
            i += 2;
            continue;
        }
        if let Some((prefix, class)) = opts
            .attached
            .iter()
            .find(|(prefix, _)| arg.starts_with(prefix))
        {
            program_supplied |= opts.program.contains(prefix);
            add_census(census, &arg[prefix.len()..], *class);
            i += 1;
            continue;
        }
        if arg.starts_with('-') {
            i += 1; // plain flag
            continue;
        }
        // Bare operand: the first is the pattern/program, later ones are
        // files — unless a pattern flag already supplied it.
        let class = if operand_seen || program_supplied {
            Convert
        } else {
            Protect
        };
        operand_seen = true;
        add_census(census, arg, class);
        i += 1;
    }
}

/// `find [PATH]... [EXPRESSION]` — search paths convert, predicates protect;
/// `-exec`/`-execdir` templates have their own command entry, so skip them.
#[cfg(windows)]
fn classify_find_args(command: &AnalyzedCommand, census: &mut ArgCensus) {
    let mut expression = false;
    let mut in_exec = false;
    for arg in command.args.iter().flatten() {
        if in_exec {
            in_exec = !matches!(arg.as_str(), ";" | "\\;" | "+");
            continue;
        }
        if matches!(arg.as_str(), "-exec" | "-execdir") {
            expression = true;
            in_exec = true;
            continue;
        }
        expression |= arg.starts_with('-') || matches!(arg.as_str(), "!" | "(" | ")");
        add_census(census, arg, if expression { Protect } else { Convert });
    }
}

/// Attached-value flags whose value is a file path (`--file=<path>`, …).
#[cfg(windows)]
const ATTACHED_PATH_FLAGS: &[&str] = &[
    "--file=",
    "--files-from=",
    "--exclude-from=",
    "--output=",
    "--log-file=",
];

/// `key=value` and `--flag=value` args are data (protected), except the
/// attached path-flag allowlist above, whose value converts.
#[cfg(windows)]
fn classify_convert_all_args(command: &AnalyzedCommand, census: &mut ArgCensus) {
    for arg in command.args.iter().flatten() {
        if let Some(value) = ATTACHED_PATH_FLAGS.iter().find_map(|f| arg.strip_prefix(f)) {
            add_census(census, value, Convert);
        } else if arg.contains('=') {
            add_census(census, arg, Protect);
        } else {
            add_census(census, arg, Convert);
        }
    }
}

/// VFS spelling of a host-style path arg: deepest mount-table match first
/// (canonical case and routing), MSYS drive form (`C:\x` → `/c/x`) as
/// fallback. `None` for non-host shapes and unmounted UNC paths.
#[cfg(windows)]
fn host_arg_to_vfs(arg: &str, mounts: &[RealMount]) -> Option<String> {
    let drive = super::is_drive_path(arg);
    if !drive && !arg.starts_with("\\\\") {
        return None; // VFS-shaped, relative, or otherwise not a host path
    }
    if let Some(vfs) = mounted_vfs(arg, mounts) {
        return Some(vfs);
    }
    // Unmounted drives still convert, MSYS-style; unmounted UNC has no VFS
    // spelling. `convert_path_to_unix_style` also maps verbatim `\\?\C:\`.
    drive.then(|| super::convert_path_to_unix_style(Path::new(arg)))
}

/// Deepest case-insensitive mount match for a host path; returns the VFS
/// spelling (canonical mount path + original-case remainder).
#[cfg(windows)]
fn mounted_vfs(arg: &str, mounts: &[RealMount]) -> Option<String> {
    let lower = arg.to_ascii_lowercase().replace('\\', "/");
    let mut best: Option<(&RealMount, usize, &str)> = None;
    for mount in mounts {
        let host = mount
            .host_path
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('\\', "/");
        let host = host.trim_end_matches('/');
        let Some(rest) = lower.strip_prefix(host) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue; // component boundary: `d:\tmp2` is not under `d:\tmp`
        }
        if best.is_none_or(|(_, depth, _)| host.len() > depth) {
            best = Some((mount, host.len(), &arg[host.len()..]));
        }
    }
    let (mount, _, rest) = best?;
    let rest = rest.trim_start_matches(['/', '\\']);
    if rest.is_empty() {
        return Some(mount.vfs_path.to_string_lossy().into_owned());
    }
    Some(format!(
        "{}/{}",
        mount.vfs_path.to_string_lossy(),
        rest.replace('\\', "/")
    ))
}

/// Build the real mounts plus the path policy.
///
/// Mounting by hand (instead of bashkit's `mount_real_*`) keeps the policy above
/// every backend. An unmountable workspace fails the call; other mounts are
/// skipped with a warning.
async fn build_vfs(
    workspace: &Path,
    mount_specs: &[RealMount],
    username: Option<&str>,
) -> Result<(Arc<dyn FileSystem>, Arc<WriteLog>, Arc<LargeFileLog>), String> {
    let root = InMemoryFs::new();
    root.add_dir(format!("/home/{}", username.unwrap_or("sandbox")), 0o755);
    let mountable = MountableFs::new(Arc::new(root));

    let mut rules = Vec::with_capacity(mount_specs.len());
    // Canonical host of the workspace mount: the base for the path policy.
    let mut workspace_host: Option<PathBuf> = None;
    for mount in mount_specs {
        // A missing workspace must fail, not silently write to memory.
        let is_workspace = mount.host_path == workspace;
        let host = match tokio::fs::canonicalize(&mount.host_path).await {
            Ok(host) => host,
            Err(error) if is_workspace => {
                return Err(workspace_error(workspace, "access", error));
            }
            Err(error) => {
                tracing::warn!(
                    "skipping unmountable path {}: {error}",
                    mount.host_path.display()
                );
                continue;
            }
        };
        let mode = if mount.writable {
            RealFsMode::ReadWrite
        } else {
            RealFsMode::ReadOnly
        };
        let real = match RealFs::open(&host, mode).await {
            Ok(real) => real,
            Err(error) if is_workspace => {
                return Err(workspace_error(workspace, "mount", error));
            }
            Err(error) => {
                tracing::warn!("failed to mount {}: {error}", mount.host_path.display());
                continue;
            }
        };
        let backend: Arc<dyn FileSystem> = Arc::new(PosixFs::new(real));
        if let Err(error) = mountable.mount(&mount.vfs_path, backend) {
            if is_workspace {
                return Err(workspace_error(workspace, "mount", error));
            }
            tracing::warn!("failed to mount at {}: {error}", mount.vfs_path.display());
            continue;
        }
        if is_workspace {
            workspace_host = Some(host.clone());
        }
        rules.push(MountRule {
            vfs: mount.vfs_path.clone(),
            host,
        });
    }

    // Fail closed: the policy must not guess the workspace's host spelling.
    let base = workspace_host.ok_or_else(|| {
        format!(
            "bash: workspace {} is missing from the mount table",
            workspace.display()
        )
    })?;
    let writes = Arc::new(WriteLog::new(base.clone()));
    let large_files = Arc::new(LargeFileLog::new(base.clone()));
    let fs: Arc<dyn FileSystem> = Arc::new(ProtectedFs::new(
        Arc::new(mountable),
        rules,
        &base,
        Arc::clone(&writes),
        Arc::clone(&large_files),
    ));
    Ok((fs, writes, large_files))
}

/// Commands that print the files they name; `sed` needs its own option walk.
const PRINT_COMMANDS: &[&str] = &["cat", "head", "tail", "less", "more", "nl", "tac"];

/// Replayed shell cwd; `current` is `None` once a dynamic `cd` hides it.
#[derive(Clone)]
struct Cwd {
    current: Option<PathBuf>,
    previous: Option<PathBuf>,
}

impl Cwd {
    /// Replay one literal `cd`; a dynamic or invalid target hides the cwd.
    fn apply_cd(&mut self, command: &AnalyzedCommand, mounts: &[RealMount], home: Option<&Path>) {
        let next = command
            .literal_args()
            .and_then(|args| match cd_target(&args)? {
                CdTarget::Home => home.map(Path::to_path_buf),
                CdTarget::Previous => self.previous.clone(),
                CdTarget::Dir(dir) => operand_host_path(dir, self.current.as_deref(), mounts, home),
            });
        self.previous = self.current.take();
        self.current = next;
    }
}

/// Files printed by content commands, replaying literal `cd`s in source order.
/// Variables, globs, and non-literal `cd` targets remain unsupported.
fn printed_files(analysis: &ScriptAnalysis, workspace: &Path, mounts: &[RealMount]) -> Vec<String> {
    let Ok(root) = dunce::canonicalize(workspace) else {
        return Vec::new();
    };
    let home = home_host_path();
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut direct = Cwd {
        current: Some(root.clone()),
        previous: None,
    };
    // A substitution runs in a child shell: its cwd changes must not leak out.
    let mut substitution: Option<Cwd> = None;
    for command in &analysis.commands {
        // A function body may never run.
        if command.context == CommandPlacement::FunctionBody {
            continue;
        }
        let substituted = command.context == CommandPlacement::Substitution;
        let scope = if substituted {
            substitution.get_or_insert_with(|| direct.clone())
        } else {
            &mut direct
        };
        if command.name.as_deref() == Some("cd") {
            scope.apply_cd(command, mounts, home.as_deref());
        } else if let Some(operands) = file_operands(command) {
            for arg in operands {
                let Some(path) = arg_file(
                    arg,
                    scope.current.as_deref(),
                    mounts,
                    home.as_deref(),
                    &root,
                ) else {
                    continue;
                };
                if files.len() < MAX_TRACKED_FILES && seen.insert(path.clone()) {
                    files.push(path);
                }
            }
        }
        if !substituted {
            substitution = None;
        }
    }
    files
}

/// Destination of a literal `cd`.
enum CdTarget<'a> {
    Home,
    Previous,
    Dir(&'a str),
}

/// Target of a literal `cd`; `None` for a usage error or unknown option.
fn cd_target<'a>(args: &[&'a str]) -> Option<CdTarget<'a>> {
    let mut operand = None;
    let mut previous = false;
    let mut options = true;
    for arg in args {
        if options {
            match *arg {
                "--" => options = false,
                "-L" | "-P" | "-e" | "-@" => {}
                "-" => {
                    previous = true;
                    options = false;
                }
                flag if flag.starts_with('-') => return None,
                dir => {
                    operand = Some(dir);
                    options = false;
                }
            }
        } else if operand.replace(*arg).is_some() {
            return None;
        }
    }
    match (previous, operand) {
        (true, None) => Some(CdTarget::Previous),
        (true, Some(_)) => None,
        (false, None) => Some(CdTarget::Home),
        (false, Some(dir)) => Some(CdTarget::Dir(dir)),
    }
}

/// Host path of a literal operand, expanding `~` and resolving mounts/`base`.
fn operand_host_path(
    arg: &str,
    base: Option<&Path>,
    mounts: &[RealMount],
    home: Option<&Path>,
) -> Option<PathBuf> {
    if arg.is_empty() {
        return None;
    }
    if arg.starts_with('~') {
        return tilde_path(arg, home);
    }
    let path = Path::new(arg);
    if arg.starts_with('/') {
        mount_table::host_path_of(&normalize_path(path), mounts, cfg!(windows))
    } else if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        base.map(|base| base.join(path))
    }
}

/// `~`/`~/…` from the seeded HOME; `None` for `~user` or a missing home.
fn tilde_path(arg: &str, home: Option<&Path>) -> Option<PathBuf> {
    let rest = match arg.strip_prefix('~')? {
        "" => "",
        rest => rest.strip_prefix('/')?,
    };
    home.map(|home| home.join(rest))
}

/// File operands of a tracked printing command, or `None` when untracked.
fn file_operands(command: &AnalyzedCommand) -> Option<Vec<&str>> {
    match command.name.as_deref()? {
        "sed" => sed_file_operands(&command.args),
        name if PRINT_COMMANDS.contains(&name) => Some(plain_file_operands(&command.args)),
        _ => None,
    }
}

/// File operands of a command with plain `-x`/`--` option handling.
fn plain_file_operands(args: &[Option<String>]) -> Vec<&str> {
    let mut operands = Vec::new();
    let mut options = true;
    for arg in args.iter().flatten() {
        if options {
            if arg == "--" {
                options = false;
                continue;
            }
            if arg.starts_with('-') {
                continue;
            }
        }
        operands.push(arg.as_str());
    }
    operands
}

/// `sed` file operands, mirroring bashkit's grammar; `None` for a dynamic argv,
/// `-i`, or an unknown option. Without `-e`/`-f` the first operand is the script.
fn sed_file_operands(args: &[Option<String>]) -> Option<Vec<&str>> {
    let mut operands = Vec::new();
    let mut script_option = false;
    let mut end_options = false;
    let mut args = args.iter().map(|arg| arg.as_deref());
    while let Some(arg) = args.next() {
        let arg = arg?;
        if arg == "-" {
            continue; // stdin, never a workspace file
        }
        if end_options || !arg.starts_with('-') {
            operands.push(arg);
        } else if arg == "--" {
            end_options = true;
        } else if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = long
                .split_once('=')
                .map_or((long, false), |(name, _)| (name, true));
            match name {
                // The edit is tracked as a write; nothing is printed.
                "in-place" => return None,
                "expression" | "file" | "line-length" => {
                    script_option |= name != "line-length";
                    if !attached {
                        args.next()?;
                    }
                }
                "quiet" | "silent" | "regexp-extended" | "separate" | "null-data"
                | "zero-terminated" | "unbuffered" | "debug" | "posix" | "sandbox"
                | "follow-symlinks" => {}
                _ => return None,
            }
        } else {
            let mut flags = arg[1..].chars();
            while let Some(flag) = flags.next() {
                match flag {
                    'i' => return None,
                    'e' | 'f' | 'l' => {
                        script_option |= flag != 'l';
                        // An attached value (`-e1p`) leaves the next word alone.
                        if flags.next().is_none() {
                            args.next()?;
                        }
                        break;
                    }
                    'n' | 'E' | 'r' | 's' | 'z' | 'u' => {}
                    _ => return None,
                }
            }
        }
    }
    let skip = usize::from(!script_option);
    Some(operands.into_iter().skip(skip).collect())
}

/// Workspace-relative path of a literal operand under `root`, via `cwd`.
fn arg_file(
    arg: &str,
    cwd: Option<&Path>,
    mounts: &[RealMount],
    home: Option<&Path>,
    root: &Path,
) -> Option<String> {
    let host = operand_host_path(arg, cwd, mounts, home)?;
    let host = dunce::canonicalize(host).ok()?;
    let relative = host.strip_prefix(root).ok().filter(|_| host.is_file())?;
    let path = super::convert_path_to_unix_style(relative);
    (!path.is_empty()).then_some(path)
}

fn workspace_error(workspace: &Path, step: &str, error: impl std::fmt::Display) -> String {
    format!(
        "bash: cannot {step} workspace {}: {error}",
        workspace.display()
    )
}

/// VFS mount table shared by the VFS, `HostCommand`, and the path policy.
/// `paths::vfs_special_to_host` mirrors the `/tmp` and drive/UNC roots here.
fn mounts(workspace: &Path, home: Option<&RealMount>) -> Vec<RealMount> {
    let mut list = vec![
        RealMount::rw(workspace, super::convert_path_to_unix_style(workspace)),
        // Shared tmp dir: the file tools and the `bash -c` fallback agree here.
        RealMount::rw(super::tmp_host_dir(), "/tmp"),
    ];
    if let Some(home) = home {
        list.insert(1, home.clone());
    }
    list.extend(readonly_roots());
    list
}

/// Read-only fallback mounts, appended last: `/` on Unix, every present
/// drive at its drive-letter path (`/c`, `/d`, …) on Windows — no `/`
/// catch-all there, so unmapped paths error instead of being mangled.
#[cfg(unix)]
fn readonly_roots() -> Vec<RealMount> {
    vec![RealMount::ro("/", "/")]
}

/// Every present drive mounted read-only at its drive-letter VFS path
/// (`C:\` → `/c`), like `convert_path_to_unix_style` produces.
#[cfg(windows)]
fn readonly_roots() -> Vec<RealMount> {
    present_drive_letters()
        .into_iter()
        .map(|letter| {
            RealMount::ro(
                format!("{letter}:\\"),
                format!("/{}", letter.to_ascii_lowercase()),
            )
        })
        .collect()
}

/// Letters of every drive present on this host with a usable root.
/// `GetDriveTypeW` never probes media, so drives that still fail to open
/// (empty card readers, stale network shares) are filtered by bashkit's
/// build-time canonicalize.
#[cfg(windows)]
fn present_drive_letters() -> Vec<char> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};

    const DRIVE_UNKNOWN: u32 = 0;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    // SAFETY: GetLogicalDrives takes no arguments; bit i is drive 'A' + i.
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|&i| mask & (1 << i) != 0)
        .map(|i| char::from(b'A' + i as u8))
        .filter(|&letter| {
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
            // SAFETY: `root` is a valid drive root; the result is a plain u32.
            let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
            !matches!(kind, DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR)
        })
        .collect()
}

/// A real host directory mounted into the VFS (see [`mounts`]).
#[derive(Clone)]
struct RealMount {
    host_path: PathBuf,
    vfs_path: PathBuf,
    writable: bool,
}

impl RealMount {
    fn rw(host_path: impl Into<PathBuf>, vfs_path: impl Into<PathBuf>) -> Self {
        Self {
            host_path: host_path.into(),
            vfs_path: vfs_path.into(),
            writable: true,
        }
    }

    fn ro(host_path: impl Into<PathBuf>, vfs_path: impl Into<PathBuf>) -> Self {
        Self {
            host_path: host_path.into(),
            vfs_path: vfs_path.into(),
            writable: false,
        }
    }
}

impl mount_table::MountPoint for RealMount {
    fn vfs_root(&self) -> &Path {
        &self.vfs_path
    }

    fn host_root(&self) -> &Path {
        &self.host_path
    }
}

/// Resolve the real host home directory and its POSIX VFS mount path.
fn real_home_mount() -> Option<RealMount> {
    let host_home = home_host_path()?;
    let vfs_path = super::convert_path_to_unix_style(&host_home);
    Some(RealMount::rw(host_home, vfs_path))
}

/// Real host username: `USER` (Unix/MSYS) or `USERNAME` (native Windows).
fn real_username() -> Option<String> {
    ["USER", "USERNAME"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

/// Real host hostname via the OS (`gethostname` / `GetComputerNameW`).
pub(crate) fn real_hostname() -> Option<String> {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .filter(|h| !h.is_empty())
}

/// Bash's `OSTYPE` and the vendor+OS half of `MACHTYPE` for the host
/// (`msys`/`pc-msys` on Windows, `darwin`/`apple-darwin` on macOS, …).
fn platform_labels() -> (&'static str, &'static str) {
    match std::env::consts::OS {
        "windows" => ("msys", "pc-msys"),
        "macos" => ("darwin", "apple-darwin"),
        "linux" => ("linux-gnu", "pc-linux-gnu"),
        "freebsd" => ("freebsd", "pc-freebsd"),
        _ => ("unknown", "unknown"),
    }
}

/// Resolve the real host home directory, preferring `$HOME` then `USERPROFILE`.
fn home_host_path() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        // Git Bash exports HOME as an MSYS path like `/c/Users/...`.
        #[cfg(windows)]
        if let Some(win) = super::vfs_to_host_path(&home)
            && win.is_dir()
        {
            return Some(win);
        }
        let p = PathBuf::from(&home);
        if p.is_absolute() && p.is_dir() {
            return Some(p);
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(&profile);
        if p.is_absolute() && p.is_dir() {
            return Some(p);
        }
    }
    None
}

/// bashkit's banner when `sed`/`awk` lossily decode non-UTF-8 input;
/// dropped so legacy-encoded files don't turn clean exits into a `STDERR:` block.
const LOSSY_INPUT_NOTICE: &str =
    "warning: input is not valid UTF-8; invalid bytes were replaced with U+FFFD";

fn is_lossy_input_notice(line: &[u8]) -> bool {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    line.strip_prefix(b"sed: ")
        .or_else(|| line.strip_prefix(b"awk: "))
        .is_some_and(|rest| rest == LOSSY_INPUT_NOTICE.as_bytes())
}

/// Drop lossy-input notice lines from complete stderr text.
fn strip_lossy_input_notices(text: &str) -> Cow<'_, str> {
    if !text.contains(LOSSY_INPUT_NOTICE) {
        return Cow::Borrowed(text);
    }
    let mut filter = StderrNoticeFilter::default();
    let mut bytes = filter.push(text.as_bytes());
    bytes.extend(filter.finish());
    Cow::Owned(String::from_utf8_lossy(&bytes).into_owned())
}

/// Line-buffers streamed stderr to drop the notice across arbitrary chunk splits.
#[derive(Default)]
struct StderrNoticeFilter {
    partial: Vec<u8>,
}

impl StderrNoticeFilter {
    fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.partial.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        while let Some(pos) = self.partial[start..].iter().position(|&b| b == b'\n') {
            let end = start + pos + 1;
            if !is_lossy_input_notice(&self.partial[start..end]) {
                out.extend_from_slice(&self.partial[start..end]);
            }
            start = end;
        }
        self.partial.drain(..start);
        out
    }

    fn finish(&mut self) -> Vec<u8> {
        if is_lossy_input_notice(&self.partial) {
            Vec::new()
        } else {
            std::mem::take(&mut self.partial)
        }
    }
}

/// Format an `ExecResult` as UTF-8 text, surfacing bashkit's head truncation.
fn format_exec_result(result: &ExecResult) -> String {
    let stdout = super::decode_plain(result.stdout.as_bytes(), UTF_8);
    let stderr = super::decode_plain(result.stderr.as_bytes(), UTF_8);
    let stderr = strip_lossy_input_notices(&stderr);
    let mut output = super::combine_output(&stdout, &stderr, result.exit_code);
    if result.stdout_truncated || result.stderr_truncated {
        if !output.is_empty() {
            output.push('\n');
        }
        let _ = std::fmt::Write::write_fmt(
            &mut output,
            format_args!(
                "[bashkit truncated output at {MAX_STREAM_BYTES} bytes per stream — tail lost]"
            ),
        );
    }
    super::truncate_output(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrapped command name `wrapper_command` resolves, or `None`/`Err`.
    fn wrapped(name: &str, args: &[&str]) -> Result<Option<String>, ()> {
        match wrapper_command(name, args) {
            Wrapped::Command(i) => Ok(args.get(i).map(|arg| arg.to_string())),
            Wrapped::Nothing => Ok(None),
            Wrapped::Unknown => Err(()),
        }
    }

    #[test]
    fn stdbuf_wrapper_resolves_value_options() {
        for args in [
            &["-oL", "git", "status"][..],
            &["-o", "L", "git", "status"][..],
            &["--output=L", "git", "status"][..],
            &["--output", "L", "git", "status"][..],
            &["--out=L", "git", "status"][..],
            &["--out", "L", "git", "status"][..],
            &["-i0", "--error", "L", "--", "git", "status"][..],
        ] {
            assert_eq!(wrapped("stdbuf", args), Ok(Some("git".into())), "{args:?}");
        }
        assert_eq!(wrapped("stdbuf", &["--help"]), Ok(None));
        assert_eq!(wrapped("stdbuf", &["--version"]), Ok(None));
        assert_eq!(wrapped("stdbuf", &["--bogus", "git"]), Err(()));
        assert_eq!(wrapped("stdbuf", &["-x", "git"]), Err(()));
    }

    #[test]
    fn long_option_prefix_must_be_unambiguous() {
        const OPTS: WrapperOpts = WrapperOpts {
            with_value: &["--output", "--out-file"],
            attached: &["--output=", "--out-file="],
            plain: &["--verbose"],
            lenient: false,
        };
        assert_eq!(skip_options(&["--outp=x", "cmd"], &OPTS), Ok(1));
        assert_eq!(skip_options(&["--ver", "cmd"], &OPTS), Ok(1));
        assert_eq!(skip_options(&["--o", "cmd"], &OPTS), Err(()));
        assert_eq!(skip_options(&["--verbose=x", "cmd"], &OPTS), Err(()));
        assert_eq!(skip_options(&["--unknown", "cmd"], &OPTS), Err(()));
    }

    #[test]
    fn lenient_wrapper_skips_unknown_long_options() {
        assert_eq!(
            skip_options(&["--unknown", "5", "cmd"], &TIMEOUT_OPTS),
            Ok(1)
        );
        assert_eq!(skip_options(&["--pres", "5", "cmd"], &TIMEOUT_OPTS), Ok(1));
    }
}
