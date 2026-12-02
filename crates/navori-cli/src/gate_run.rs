//! `navori gate <fast|full> [--force] [--cwd <dir>]`, native (spec 0070 T1): runs
//! `qualityGate.<kind>` with the full output in a log and a compact verdict on stdout, reusing a
//! recorded green. The decision lives in [`navori_core::gate::run::run_gate`]; this file is argv,
//! environment and output. Anything citty might read differently (the review flags, `--index`,
//! `--clean`, `--dir`, `--target`, which belong to `gate full --review-*` and `gate probe`) or that
//! Rust does not model returns `None` before any output, and the invocation goes to the TS.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lexopt::Arg;
use navori_core::gate::run::{GateDone, GateKind, GateOutcome, GateRun, run_gate};
use navori_core::lockfile::LockOptions;

/// What the TS command reads from the flags.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    force: bool,
    cwd: Option<OsString>,
}

/// Flags after `gate <kind>`; `None` for any shape whose citty reading is not certain.
fn parse(rest: &[OsString]) -> Option<Options> {
    let mut options = Options::default();
    let mut parser = lexopt::Parser::from_args(rest.iter().cloned());
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        match name {
            "force" => {
                if parser.optional_value().is_some() {
                    return None;
                }
                options.force = true;
            }
            "cwd" if options.cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.as_encoded_bytes();
                if text.is_empty() || text.starts_with(b"-") {
                    return None;
                }
                options.cwd = Some(value);
            }
            _ => return None,
        }
    }
    Some(options)
}

/// `fast` or `full`, as the second word of the argv.
fn kind_of(args: &[OsString]) -> Option<GateKind> {
    match args.get(1)?.to_str()? {
        "fast" => Some(GateKind::Fast),
        "full" => Some(GateKind::Full),
        _ => None,
    }
}

/// Runs `args` (`gate fast|full …`), or hands them to the TS.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::outcome(run_args(call.args))
}

fn exit(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// stdout and stderr as the TS prints them: a line each, only when not empty.
fn print(done: &GateDone) {
    let mut stderr = String::new();
    for line in &done.warnings {
        stderr.push_str(line);
        stderr.push('\n');
    }
    if !stderr.is_empty() {
        let _ = std::io::stderr().write_all(stderr.as_bytes());
    }
    if !done.stdout.is_empty() {
        let mut stdout = std::io::stdout().lock();
        let _ = stdout.write_all(format!("{}\n", done.stdout).as_bytes());
        let _ = stdout.flush();
    }
    if !done.stderr.is_empty() {
        let _ = std::io::stderr().write_all(format!("{}\n", done.stderr).as_bytes());
    }
}

fn run_args(args: &[OsString]) -> Option<ExitCode> {
    let kind = kind_of(args)?;
    let options = parse(args.get(2..)?)?;
    let process_cwd = std::env::current_dir().ok()?;
    let cwd = options
        .cwd
        .as_ref()
        .map_or_else(|| process_cwd.clone(), PathBuf::from);
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let request = GateRun {
        kind,
        force: options.force,
        cwd: Path::new(&cwd),
        process_cwd: &process_cwd,
        env: &env,
        now_millis: None,
        lock: LockOptions::default(),
    };
    match run_gate(&request) {
        GateOutcome::Delegate(_) => None,
        GateOutcome::Done(done) => {
            print(&done);
            Some(exit(done.exit_code))
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::{Options, kind_of, parse, run_args};
    use navori_core::gate::run::GateKind;
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn reads_only_the_flags_citty_reads_the_same_way() {
        assert_eq!(parse(&argv(&[])), Some(Options::default()));
        assert_eq!(
            parse(&argv(&["--force", "--cwd", "x"])),
            Some(Options {
                force: true,
                cwd: Some("x".into()),
            })
        );
        assert_eq!(
            parse(&argv(&["--cwd=y"])).and_then(|o| o.cwd),
            Some("y".into())
        );
        for delegated in [
            &["extra"][..],
            &["--force=false"],
            &["--no-force"],
            &["--cwd"],
            &["--cwd", "--force"],
            &["--cwd="],
            &["--cwd", "a", "--cwd", "b"],
            &["--review-feature", "f"],
            &["--review-nonce", "n"],
            &["--target", "dev"],
            &["--dir", "d"],
            &["--index"],
            &["--clean"],
            &["-f"],
        ] {
            assert_eq!(parse(&argv(delegated)), None, "{delegated:?}");
        }
    }

    #[test]
    fn only_fast_and_full_run_here() {
        assert_eq!(kind_of(&argv(&["gate", "fast"])), Some(GateKind::Fast));
        assert_eq!(kind_of(&argv(&["gate", "full"])), Some(GateKind::Full));
        for other in [
            &["gate", "probe"][..],
            &["gate", "foreign"],
            &["gate"],
            &["gate", "x"],
        ] {
            assert_eq!(kind_of(&argv(other)), None, "{other:?}");
        }
        assert!(run_args(&argv(&["gate", "fast", "--review-feature", "f"])).is_none());
        assert!(run_args(&argv(&["gate", "probe"])).is_none());
    }
}
