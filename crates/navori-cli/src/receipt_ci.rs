//! `navori receipt ci --feature <f> --pr <n> [--wait <s>]`, native (spec 0070 T5): verifies the
//! full-suite CI run on HEAD so the main session may mark the PR ready. The verdict lives in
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
use crate::receipt_usage::{CI, RECEIPT_PARENT, before_separator, help_usage, missing_option};
use crate::{NativeCall, Outcome};

/// The string options `receipt ci` declares (`--feature` is one of them, not a positional).
const CI_STRINGS: &[&str] = &["feature", "target", "dir", "cwd", "pr", "wait"];

/// `receipt ci`.
#[must_use]
pub fn run_ci(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(run(call.args), crate::cause::CauseId::ReceiptCi)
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
    if (*receipt, *name) != ("receipt", "ci") {
        return None;
    }
    if let Some(usage) = help_usage(rest, &CI, RECEIPT_PARENT) {
        return Some(usage);
    }
    // citty stops at `--`; an undeclared positional is ignored. Required options are checked in
    // declaration order: `--feature`, then `--pr`.
    let options = parse_leaf(before_separator(rest), CI_STRINGS)?;
    let Some(feature) = options.get("feature") else {
        return Some(missing_option(&CI, RECEIPT_PARENT, "feature"));
    };
    let Some(pr) = options.get("pr") else {
        return Some(missing_option(&CI, RECEIPT_PARENT, "pr"));
    };
    let env = process_env();
    let rendered = execute_ci(
        &CiInvocation {
            feature,
            target: options.get("target"),
            dir: options.get("dir"),
            cwd: options.get("cwd"),
            json: options.json,
            pr,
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
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn run_args(argv: &[&str]) -> Option<Output> {
        execute(argv, "/", &RealExec, &SystemClock)
    }

    #[test]
    fn only_the_certain_shapes_run_here() {
        for delegated in [
            &["receipt", "ci", "--feature", "--pr", "1"][..],
            &["receipt", "ci", "--feature", "f", "--pr", "-1"],
            &["receipt", "gate", "--feature", "f", "--pr", "1"],
        ] {
            assert!(run_args(delegated).is_none(), "{delegated:?}");
        }
    }

    #[test]
    fn usage_is_answered_like_citty() {
        for (argv, missing) in [
            (&["receipt", "ci"][..], "--feature"),
            (&["receipt", "ci", "--pr", "1"], "--feature"),
            (&["receipt", "ci", "--feature", "f"], "--pr"),
            (
                &["receipt", "ci", "--feature", "f", "--", "--pr", "1"],
                "--pr",
            ),
        ] {
            let out = run_args(argv).expect("usage");
            assert_eq!(out.code, 1, "{argv:?}");
            assert_eq!(
                out.stderr,
                format!("Missing required argument: {missing}\n"),
                "{argv:?}"
            );
        }
        let help = run_args(&["receipt", "ci", "-h"]).expect("help");
        assert_eq!((help.code, help.stderr.as_str()), (0, ""));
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
