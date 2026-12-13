//! `navori receipt gate --feature <f> [--spec <s> --milestone <m> | --phase <p>]`, native (spec
//! 0070 T5): the read-only gate decision, printed as `<gateKind> (<reason>)` or as JSON, and always
//! exit 0. The decisions live in [`navori_core::spec::gate`] and
//! [`navori_core::plan::gate_decision`]; this file is argv and the process. Anything citty might
//! read differently or that Rust does not model returns `None` before any output, and the
//! invocation goes to the TS.

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::plan::gate_decision::{GateInvocation, execute_gate};

use crate::handoff::parse_leaf;
use crate::native_io::Output;
use crate::receipt_usage::{GATE, RECEIPT_PARENT, before_separator, help_usage, missing_option};
use crate::{NativeCall, Outcome};

/// The string options `receipt gate` declares (`--feature` is one of them, not a positional).
const GATE_STRINGS: &[&str] = &[
    "feature",
    "target",
    "dir",
    "cwd",
    "spec",
    "milestone",
    "phase",
];

/// `receipt gate`.
#[must_use]
pub fn run_gate(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(run(call.args), crate::cause::CauseId::ReceiptGate)
}

fn run(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let process_cwd = std::env::current_dir().ok()?;
    let out = execute(&argv, process_cwd.to_str()?)?;
    Some(out.emit())
}

/// The buffered result of one invocation; `None` hands it to the TS.
fn execute(argv: &[&str], process_cwd: &str) -> Option<Output> {
    let [receipt, name, rest @ ..] = argv else {
        return None;
    };
    if (*receipt, *name) != ("receipt", "gate") {
        return None;
    }
    if let Some(usage) = help_usage(rest, &GATE, RECEIPT_PARENT) {
        return Some(usage);
    }
    // citty stops at `--`; an undeclared positional is ignored.
    let options = parse_leaf(before_separator(rest), GATE_STRINGS)?;
    let Some(feature) = options.get("feature") else {
        return Some(missing_option(&GATE, RECEIPT_PARENT, "feature"));
    };
    let rendered = execute_gate(&GateInvocation {
        feature,
        dir: options.get("dir"),
        cwd: options.get("cwd"),
        spec: options.get("spec"),
        milestone: options.get("milestone"),
        phase: options.get("phase"),
        json: options.json,
        process_cwd,
    })?;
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
        for delegated in [
            &["receipt", "gate", "--feature"][..],
            &["receipt", "gate", "--feature", "f", "--phase"],
            &["receipt", "sign", "--feature", "f"],
        ] {
            assert!(execute(delegated, "/").is_none(), "{delegated:?}");
        }
    }

    #[test]
    fn usage_is_answered_like_citty() {
        for argv in [&["receipt", "gate"][..], &["receipt", "gate", "f", "extra"]] {
            let out = execute(argv, "/").expect("usage");
            assert_eq!(out.code, 1);
            assert_eq!(out.stderr, "Missing required argument: --feature\n");
        }
        let help = execute(&["receipt", "gate", "--feature", "f", "--help"], "/").expect("help");
        assert_eq!((help.code, help.stderr.as_str()), (0, ""));
    }

    #[test]
    fn an_invalid_feature_decides_full_and_exits_zero() {
        let out = execute(&["receipt", "gate", "--feature", "Bad Slug"], "/");
        let Some(out) = out else {
            unreachable!("a refused state root is a decision, not a delegation");
        };
        assert_eq!(out.stdout, "full (tasks-unreadable)\n");
        assert_eq!(out.code, 0);
    }
}
