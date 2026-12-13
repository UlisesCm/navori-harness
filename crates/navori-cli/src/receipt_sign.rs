//! `navori receipt sign|check --feature <f>`, native (spec 0070 T4): the receipt writes and the
//! output. The decision lives in
//! [`navori_core::diagnose::receipt_sign`]; this file is argv and the process. Anything citty
//! might read differently or that Rust does not model returns `None` before any output or write,
//! and the invocation goes to the TS.

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::diagnose::receipt_sign::{Action, Invocation, execute as run_receipt};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;

use crate::handoff::parse_leaf;
use crate::native_io::Output;
use crate::receipt_usage::{
    CHECK, RECEIPT_PARENT, SIGN, before_separator, help_usage, missing_option,
};
use crate::{NativeCall, Outcome};

/// The string options `sign` declares (`--feature` is one of them, not a positional).
const SIGN_STRINGS: &[&str] = &[
    "feature",
    "target",
    "dir",
    "cwd",
    "spec",
    "milestone",
    "phase",
    "gate-ran",
];
/// The string options `check` declares.
const CHECK_STRINGS: &[&str] = &["feature", "target", "dir", "cwd"];

/// `receipt sign`.
#[must_use]
pub fn run_sign(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(
        run(call.args, Action::Sign),
        crate::cause::CauseId::ReceiptSign,
    )
}

/// `receipt check`.
#[must_use]
pub fn run_check(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(
        run(call.args, Action::Check),
        crate::cause::CauseId::ReceiptSign,
    )
}

fn run(args: &[OsString], action: Action) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let process_cwd = std::env::current_dir().ok()?;
    let out = execute(&argv, action, process_cwd.to_str()?)?;
    Some(out.emit())
}

/// Removes the boolean `--include-consumed` (`check` only) from the tokens, so the shared leaf
/// parser, which has no such flag, reads the rest. A token that is the value of a string option
/// stays, and the parser then refuses it.
fn without_include_consumed<'a>(tokens: &[&'a str], strings: &[&str]) -> (Vec<&'a str>, bool) {
    let mut kept = Vec::with_capacity(tokens.len());
    let (mut found, mut expects_value) = (false, false);
    for token in tokens {
        if !expects_value && *token == "--include-consumed" {
            found = true;
            continue;
        }
        expects_value = !expects_value
            && token
                .strip_prefix("--")
                .is_some_and(|name| strings.contains(&name));
        kept.push(*token);
    }
    (kept, found)
}

/// The buffered result of one invocation; `None` hands it to the TS.
fn execute(argv: &[&str], action: Action, process_cwd: &str) -> Option<Output> {
    let [receipt, name, rest @ ..] = argv else {
        return None;
    };
    let (leaf, strings, def) = match action {
        Action::Sign => ("sign", SIGN_STRINGS, &SIGN),
        Action::Check => ("check", CHECK_STRINGS, &CHECK),
    };
    if (*receipt, *name) != ("receipt", leaf) {
        return None;
    }
    if let Some(usage) = help_usage(rest, def, RECEIPT_PARENT) {
        return Some(usage);
    }
    // citty stops at `--`; an undeclared positional is ignored.
    let rest = before_separator(rest);
    let (tokens, include_consumed) = if action == Action::Check {
        without_include_consumed(rest, strings)
    } else {
        (rest.to_vec(), false)
    };
    let options = parse_leaf(&tokens, strings)?;
    let Some(feature) = options.get("feature") else {
        return Some(missing_option(def, RECEIPT_PARENT, "feature"));
    };
    let env = process_env();
    let invocation = Invocation {
        action,
        feature,
        target: options.get("target"),
        dir: options.get("dir"),
        cwd: options.get("cwd"),
        json: options.json,
        include_consumed,
        spec: options.get("spec"),
        milestone: options.get("milestone"),
        gate_ran: options.get("gate-ran"),
        phase: options.get("phase"),
        process_cwd,
        env: &env,
        runner: &RealRunner,
    };
    let rendered = run_receipt(&invocation)?;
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

    #[test]
    fn only_the_certain_shapes_run_here() {
        let cwd = "/";
        for (action, delegated) in [
            (Action::Sign, &["receipt", "sign", "--feature"][..]),
            (
                Action::Sign,
                &["receipt", "sign", "--feature=a", "--feature=b"],
            ),
            (
                Action::Sign,
                &["receipt", "sign", "--feature", "f", "--include-consumed"],
            ),
            (
                Action::Sign,
                &["receipt", "sign", "--feature", "f", "--no-json"],
            ),
            (
                Action::Check,
                &["receipt", "check", "--feature", "f", "--gate-ran", "full"],
            ),
            (
                Action::Check,
                &[
                    "receipt",
                    "check",
                    "--feature",
                    "f",
                    "--include-consumed=false",
                ],
            ),
            (
                Action::Check,
                &[
                    "receipt",
                    "check",
                    "--target",
                    "--include-consumed",
                    "--feature",
                    "f",
                ],
            ),
            (Action::Check, &["receipt", "sign", "--feature", "f"]),
        ] {
            assert!(execute(delegated, action, cwd).is_none(), "{delegated:?}");
        }
    }

    #[test]
    fn usage_errors_are_answered_like_citty() {
        let usage = |argv: &[&str], action| execute(argv, action, "/");
        // Missing required `--feature`, with or without an undeclared positional.
        for argv in [&["receipt", "sign"][..], &["receipt", "sign", "f"]] {
            let out = usage(argv, Action::Sign).expect("usage");
            assert_eq!(out.code, 1);
            assert_eq!(out.stderr, "Missing required argument: --feature\n");
            assert!(
                out.stdout
                    .contains("receipt sign [OPTIONS] --feature=<feature>")
            );
        }
        // `--help` is usage with exit 0, wherever it sits; `--` ends the options.
        let help = usage(
            &["receipt", "check", "--feature", "f", "--help"],
            Action::Check,
        )
        .expect("help");
        assert_eq!((help.code, help.stderr.as_str()), (0, ""));
        let after =
            usage(&["receipt", "check", "--", "--feature", "f"], Action::Check).expect("usage");
        assert_eq!(after.code, 1);
    }

    #[test]
    fn include_consumed_is_a_flag_unless_it_is_a_value() {
        let strings = CHECK_STRINGS;
        let (kept, found) =
            without_include_consumed(&["--feature", "f", "--include-consumed", "--json"], strings);
        assert!(found);
        assert_eq!(kept, ["--feature", "f", "--json"]);
        let (kept, found) = without_include_consumed(&["--target", "--include-consumed"], strings);
        assert!(!found);
        assert_eq!(kept, ["--target", "--include-consumed"]);
    }

    #[test]
    fn a_flag_problem_is_answered_without_the_ts() {
        let out = execute(
            &["receipt", "sign", "--feature", "f", "--phase", "p"],
            Action::Sign,
            "/",
        );
        let Some(out) = out else {
            unreachable!("the flag check runs before any I/O");
        };
        assert_eq!(out.code, 1);
        assert!(out.stderr.starts_with("ERROR: --gate-ran is required"));
        assert!(out.stdout.is_empty());
    }
}
