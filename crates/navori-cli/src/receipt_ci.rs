//! `navori receipt ci --feature <f> --pr <n> [--wait <s>]`, native (spec 0070 T5): verifies the
//! full-suite CI run on HEAD so the publisher may mark the PR ready. The verdict lives in
//! [`navori_core::diagnose::receipt_ci`]; this file is argv and the process. Anything citty
//! might read differently or that Rust does not model returns `None` before any output or write,
//! and the invocation goes to the TS.

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::diagnose::receipt_ci::{
    CiInvocation, Clock, Exec, RealExec, SystemClock, execute_ci,
};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;

use crate::handoff::parse_leaf;
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

/// The string options `receipt ci` declares (`--feature` is one of them, not a positional).
const CI_STRINGS: &[&str] = &["feature", "target", "dir", "cwd", "pr", "wait"];

/// `receipt ci`.
#[must_use]
pub fn run_ci(call: &NativeCall<'_>) -> Outcome {
    crate::outcome(run(call.args))
}

fn run(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let process_cwd = std::env::current_dir().ok()?;
    let out = execute(&argv, process_cwd.to_str()?, &RealExec, &SystemClock)?;
    Some(out.emit())
}

/// The buffered result of one invocation; `None` hands it to the TS.
fn execute(argv: &[&str], process_cwd: &str, exec: &dyn Exec, clock: &dyn Clock) -> Option<Output> {
    let [receipt, name, rest @ ..] = argv else {
        return None;
    };
    if (*receipt, *name) != ("receipt", "ci") || rest.contains(&"--") {
        return None;
    }
    let options = parse_leaf(rest, CI_STRINGS)?;
    // An undeclared positional is citty's to read; a missing required `--feature` or `--pr` is
    // its usage error: all are the TS's.
    if options.feature.is_some() {
        return None;
    }
    let env = process_env();
    let rendered = execute_ci(
        &CiInvocation {
            feature: options.get("feature")?,
            target: options.get("target"),
            dir: options.get("dir"),
            cwd: options.get("cwd"),
            json: options.json,
            pr: options.get("pr")?,
            wait: options.get("wait"),
            process_cwd,
            env: &env,
            runner: &RealRunner,
        },
        exec,
        clock,
    )?;
    Some(Output {
        stdout: rendered.stdout,
        stderr: rendered.stderr,
        code: rendered.code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_args(argv: &[&str]) -> Option<Output> {
        execute(argv, "/", &RealExec, &SystemClock)
    }

    #[test]
    fn only_the_certain_shapes_run_here() {
        for delegated in [
            &["receipt", "ci"][..],
            &["receipt", "ci", "--feature", "f"],
            &["receipt", "ci", "--pr", "1"],
            &["receipt", "ci", "--feature", "f", "--pr", "1", "extra"],
            &["receipt", "ci", "--feature", "f", "--pr", "-1"],
            &["receipt", "ci", "--feature", "f", "--pr", "1", "--"],
            &["receipt", "gate", "--feature", "f", "--pr", "1"],
        ] {
            assert!(run_args(delegated).is_none(), "{delegated:?}");
        }
    }

    #[test]
    fn a_refused_state_root_is_an_error_result() {
        let out = run_args(&["receipt", "ci", "--feature", "Bad Slug", "--pr", "1"]);
        let Some(out) = out else {
            unreachable!("a refused state root is a result, not a delegation");
        };
        assert_eq!(out.code, 1);
        assert!(out.stdout.starts_with("error: invalid feature slug"));
    }
}
