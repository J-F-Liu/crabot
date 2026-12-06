//! Console-only configuration checker for `~/.crabot`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crabot_config::{config, config_dir};

const USAGE: &str = "\
Usage: crabot-config-check [--] [DIR]

Check Crabot's RON configuration files without starting the GUI or modifying
them. Files Crabot will create on first launch are reported as MISSING and do
not fail the check.

Arguments:
  DIR  Configuration directory to check [default: ~/.crabot]

Options:
  -h, --help     Print this help
  -V, --version  Print the version
  --             Stop option parsing; the next argument is DIR

Exit status:
  0  every existing file loads as intended
  1  a file is unreadable or invalid, or defines something Crabot cannot use
  2  the command line or DIR is unusable
";

/// One parsed command line.
enum Command {
    Check { dir: PathBuf, explicit: bool },
    Help,
    Version,
}

fn main() -> ExitCode {
    match parse_args(std::env::args_os().skip(1)) {
        Ok(Command::Check { dir, explicit }) => check(&dir, explicit),
        Ok(Command::Help) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("crabot-config-check {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}\n");
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Check `dir`, printing every finding to stdout; an explicit directory must
/// exist, while the default one is created on first launch.
fn check(dir: &Path, explicit: bool) -> ExitCode {
    if !dir.exists() && explicit {
        eprintln!("error: {} does not exist", dir.display());
        return ExitCode::from(2);
    }
    if dir.exists() && !dir.is_dir() {
        eprintln!("error: {} is not a directory", dir.display());
        return ExitCode::from(2);
    }
    let report = config::validate_config_dir(dir);
    if report.is_valid() {
        let summary = if report.missing.len() == config::CONFIG_FILES.len() {
            format!(
                "no configuration files in {} yet; Crabot will create the defaults on first launch.",
                dir.display()
            )
        } else {
            format!(
                "configuration in {} is valid ({}).",
                dir.display(),
                config::CONFIG_FILES.join(", ")
            )
        };
        println!("OK: {summary}");
    } else {
        println!("INVALID: configuration in {}:", dir.display());
        for error in &report.errors {
            println!("  - {error}");
        }
    }
    if !report.missing.is_empty() || !report.warnings.is_empty() {
        println!();
    }
    for path in &report.missing {
        println!(
            "MISSING: {} (Crabot will create it on first launch)",
            path.display()
        );
    }
    for warning in &report.warnings {
        println!("WARN: {warning}");
    }
    if report.is_valid() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Parse `--help`, `--version`, and an optional configuration directory.
fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let mut dir = None;
    let mut options_done = false;
    for arg in args {
        if !options_done && let Some(option) = arg.to_str() {
            match option {
                "--" => {
                    options_done = true;
                    continue;
                }
                "-h" | "--help" => return Ok(Command::Help),
                "-V" | "--version" => return Ok(Command::Version),
                _ if option.starts_with('-') && option != "-" => {
                    return Err(format!("unknown option '{option}'"));
                }
                _ => {}
            }
        }
        if dir.replace(PathBuf::from(arg)).is_some() {
            return Err("only one directory can be checked".to_string());
        }
    }
    let explicit = dir.is_some();
    Ok(Command::Check {
        dir: dir.unwrap_or_else(config_dir),
        explicit,
    })
}
