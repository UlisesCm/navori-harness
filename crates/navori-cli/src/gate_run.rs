//! `navori gate <fast|full> [--force] [--cwd <dir>]`, native (spec 0070 T1): runs
//! `qualityGate.<kind>` with the full output in a log and a compact verdict on stdout, reusing a
//! recorded green. The decision lives in [`navori_core::gate::run::run_gate`]; this file is argv,
//! environment and output.
//!
//! With `--review-feature`, `--review-nonce` and `--target` (spec 0070 T2) the run is bound to a
//! review and goes through [`navori_core::handoff::review_gate::run_review_gate`]. Anything citty
//! might read differently, `--index`/`--clean` outside a review (they belong to `gate probe`), or
//! that Rust does not model returns `None` before any output, and the invocation goes to the TS.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::cause::CauseId;
use lexopt::Arg;
use navori_core::gate::run::{GateDone, GateKind, GateOutcome, GateRun, run_gate};
use navori_core::handoff::review_edit_binding::Host;
use navori_core::handoff::review_gate::{ReviewGate, Reviewed, run_review_gate};
use navori_core::lockfile::LockOptions;
use navori_core::state_files::{Refusal, resolve_state_root};

use crate::handoff::receipt_target_gate;
use crate::native_io::read_config;

/// What the TS command reads from the flags.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    force: bool,
    cwd: Option<OsString>,
    review_feature: Option<OsString>,
    review_nonce: Option<OsString>,
    target: Option<OsString>,
    dir: Option<OsString>,
    index: bool,
    clean: bool,
}

impl Options {
    /// Any of `--review-feature`, `--review-nonce`, `--target`, `--dir`: `gate.ts`'s review path.
    fn review(&self) -> bool {
        self.review_feature.is_some()
            || self.review_nonce.is_some()
            || self.target.is_some()
            || self.dir.is_some()
    }
}

/// The value of a string flag, or `None` when citty might read it differently (empty, or one
/// that looks like an option).
fn value_of(parser: &mut lexopt::Parser) -> Option<OsString> {
    let value = parser.value().ok()?;
    let text = value.as_encoded_bytes();
    (!text.is_empty() && !text.starts_with(b"-")).then_some(value)
}

/// A bare boolean flag (`--force`, `--index`, `--clean`): `--flag=value` is not certain.
fn bare(parser: &mut lexopt::Parser) -> Option<()> {
    parser.optional_value().is_none().then_some(())
}

/// Flags after `gate <kind>`; `None` for any shape whose citty reading is not certain.
fn parse(rest: &[OsString]) -> Option<Options> {
    let mut options = Options::default();
    let mut parser = lexopt::Parser::from_args(rest.iter().cloned());
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        let slot = match name {
            "force" => {
                bare(&mut parser)?;
                options.force = true;
                continue;
            }
            "index" => {
                bare(&mut parser)?;
                options.index = true;
                continue;
            }
            "clean" => {
                bare(&mut parser)?;
                options.clean = true;
                continue;
            }
            "cwd" => &mut options.cwd,
            "review-feature" => &mut options.review_feature,
            "review-nonce" => &mut options.review_nonce,
            "target" => &mut options.target,
            "dir" => &mut options.dir,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(value_of(&mut parser)?);
    }
    // `--index`/`--clean` mean something only to `gate probe`: a plain run keeps them in the TS.
    if (options.index || options.clean) && !options.review() {
        return None;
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

/// Runs `args` (`gate fast|full …`), or stops with the cause that this version cannot answer.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    if let Some(help) = crate::gate::leaf_help(call.args) {
        return crate::Outcome::Exit(help.emit());
    }
    match run_args(call.args) {
        Ok(code) => crate::Outcome::Exit(code),
        Err(id) => crate::Outcome::Unmodeled(id),
    }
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

fn run_args(args: &[OsString]) -> Result<ExitCode, CauseId> {
    let kind = kind_of(args).ok_or(CauseId::GateArgs)?;
    let options = args.get(2..).and_then(parse).ok_or(CauseId::GateArgs)?;
    let process_cwd = std::env::current_dir().map_err(|_| CauseId::GateRun)?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    if options.review() {
        return run_review(kind, &options, &process_cwd, &env).ok_or(CauseId::GateReview);
    }
    let cwd = options
        .cwd
        .as_ref()
        .map_or_else(|| process_cwd.clone(), PathBuf::from);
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
        GateOutcome::Delegate(_) => Err(CauseId::GateRun),
        GateOutcome::Done(done) => {
            print(&done);
            Ok(exit(done.exit_code))
        }
    }
}

const REVIEW_USAGE: &str = "navori gate: review correlation requires full --review-feature <feature> --review-nonce <nonce> --target <branch>\n";

/// `gate full --review-*`: the review path of `gate.ts`.
fn run_review(
    kind: GateKind,
    options: &Options,
    process_cwd: &Path,
    env: &[(OsString, OsString)],
) -> Option<ExitCode> {
    let (Some(feature), Some(nonce), Some(target)) = (
        &options.review_feature,
        &options.review_nonce,
        &options.target,
    ) else {
        return refuse_usage();
    };
    if kind != GateKind::Full || options.index || options.clean {
        return refuse_usage();
    }
    run_bound(
        options,
        process_cwd,
        env,
        [feature.to_str()?, nonce.to_str()?, target.to_str()?],
    )
}

/// The one-line refusal when the flags do not name a full gate bound to a review.
fn refuse_usage() -> Option<ExitCode> {
    let _ = std::io::stderr().write_all(REVIEW_USAGE.as_bytes());
    Some(exit(2))
}

/// The bound run: `resolveStateRoot`, the config's `qualityGate.full`, then the review gate.
fn run_bound(
    options: &Options,
    process_cwd: &Path,
    env: &[(OsString, OsString)],
    [feature, nonce, target]: [&str; 3],
) -> Option<ExitCode> {
    let process_cwd_text = process_cwd.to_str()?;
    let cwd = match &options.cwd {
        Some(cwd) => cwd.to_str()?,
        None => process_cwd_text,
    };
    let dir = match &options.dir {
        Some(dir) => Some(dir.to_str()?),
        None => None,
    };
    let root = match resolve_state_root(cwd, process_cwd_text, feature, dir) {
        Ok(root) => root,
        Err(Refusal::Message(message)) => {
            let _ = std::io::stderr().write_all(format!("navori gate: {message}\n").as_bytes());
            return Some(exit(2));
        }
        Err(Refusal::Unmodeled) => return None,
    };
    let config = read_config(&root.cwd)??;
    let (_, gate) = receipt_target_gate(&config, Some(target))?;
    let runner = navori_core::process::RealRunner;
    let reviewed = run_review_gate(&ReviewGate {
        host: Host {
            process_cwd: process_cwd_text,
            env,
            runner: &runner,
        },
        cwd: &root.cwd,
        feature,
        nonce,
        target,
        dir,
        gate: &gate,
        now_millis: None,
    });
    match reviewed {
        Reviewed::Delegate => None,
        Reviewed::Done(mut done) => {
            // `readConfig` printed its warnings before the run did.
            let mut warnings = config.warnings;
            warnings.append(&mut done.warnings);
            done.warnings = warnings;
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
                ..Options::default()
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
            &["--review-feature"],
            &["--review-feature", "f", "--review-feature", "g"],
            &["--target", ""],
            &["--dir", "-d"],
            &["--index"],
            &["--clean"],
            &["--index=false", "--target", "main"],
            &["-f"],
        ] {
            assert_eq!(parse(&argv(delegated)), None, "{delegated:?}");
        }
    }

    #[test]
    fn the_review_flags_are_read_with_their_values() {
        let options = parse(&argv(&[
            "--review-feature",
            "f",
            "--review-nonce=n",
            "--target",
            "main",
            "--dir",
            "d",
            "--force",
        ]))
        .expect("parsed");
        assert!(options.review() && options.force);
        assert_eq!(options.review_feature, Some("f".into()));
        assert_eq!(options.review_nonce, Some("n".into()));
        assert_eq!(options.target, Some("main".into()));
        assert_eq!(options.dir, Some("d".into()));
        // `--index` with a review flag is the TS's usage refusal, not a delegation.
        assert!(parse(&argv(&["--target", "main", "--index"])).is_some());
    }

    #[test]
    fn the_usage_refusal_is_the_ts_line() {
        // `review_gate_parity` pins the same text against `gate.ts`.
        assert_eq!(
            super::REVIEW_USAGE,
            "navori gate: review correlation requires full --review-feature <feature> --review-nonce <nonce> --target <branch>\n"
        );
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
        assert!(run_args(&argv(&["gate", "probe"])).is_err());
    }
}
