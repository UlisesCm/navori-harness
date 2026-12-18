//! citty's usage output for the `receipt` command tree (spec 0070 M5a): `--help`, a missing
//! required argument, the group handlers (`receipt`, `receipt review`) and an unknown
//! subcommand. The tables mirror `commands/receipt.ts`; `receipt_usage_parity` pins the bytes
//! against the TS.

use std::ffi::OsString;
use std::process::ExitCode;

use crate::handoff::PROTOTYPE_KEYS;
use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};
/// The parent citty passes to `receipt sign|ci|gate|check|review`.
pub(crate) const RECEIPT_PARENT: Parent<'static> = Parent {
    name: "receipt",
    version: None,
};
/// The parent citty passes to `receipt review begin|seal|preflight`.
pub(crate) const REVIEW_PARENT: Parent<'static> = Parent {
    name: "review",
    version: None,
};

const fn arg(name: &'static str, kind: ArgKind, description: &'static str) -> ArgDef {
    ArgDef {
        name,
        kind,
        description,
    }
}

const FEATURE_OPT: ArgDef = arg("feature", ArgKind::RequiredString, "");
const TARGET: ArgDef = arg("target", ArgKind::String, "");
const DIR: ArgDef = arg("dir", ArgKind::String, "");
const CWD: ArgDef = arg("cwd", ArgKind::String, "");
const JSON: ArgDef = arg("json", ArgKind::Boolean, "");
const FEATURE_POS: ArgDef = arg("feature", ArgKind::Positional, "Feature slug");
const SPEC: ArgDef = arg("spec", ArgKind::String, "Spec directory (with --milestone)");
const PHASE: ArgDef = arg(
    "phase",
    ArgKind::String,
    "Workplan phase (name or 1-based index)",
);

pub(crate) const SIGN: CommandDef = CommandDef {
    name: "sign",
    description: "Write a receipt for the current publish set",
    args: &[
        FEATURE_OPT,
        TARGET,
        DIR,
        CWD,
        JSON,
        SPEC,
        arg("milestone", ArgKind::String, "Milestone id, e.g. M3"),
        PHASE,
        arg(
            "gate-ran",
            ArgKind::String,
            "Gate the cycle ran: scoped, full, or docs (Markdown under specs/ or docs/ over a current full receipt)",
        ),
    ],
    sub_commands: &[],
};

pub(crate) const CI: CommandDef = CommandDef {
    name: "ci",
    description: "Verify the full-suite CI run on HEAD before marking the PR ready",
    args: &[
        FEATURE_OPT,
        TARGET,
        DIR,
        CWD,
        JSON,
        arg("pr", ArgKind::RequiredString, "PR number"),
        arg(
            "wait",
            ArgKind::String,
            "Seconds to wait for a pending run (default 1200)",
        ),
    ],
    sub_commands: &[],
};

pub(crate) const GATE: CommandDef = CommandDef {
    name: "gate",
    description: "Decide whether a milestone's or workplan phase's review cycle needs the scoped or the full gate",
    args: &[
        FEATURE_OPT,
        TARGET,
        DIR,
        CWD,
        JSON,
        SPEC,
        arg("milestone", ArgKind::String, "Milestone id"),
        PHASE,
    ],
    sub_commands: &[],
};

pub(crate) const CHECK: CommandDef = CommandDef {
    name: "check",
    description: "Check the current publish set against a receipt",
    args: &[
        FEATURE_OPT,
        TARGET,
        DIR,
        CWD,
        JSON,
        arg(
            "include-consumed",
            ArgKind::Boolean,
            "Fall back to receipt.consumed.txt when receipt.txt is absent",
        ),
    ],
    sub_commands: &[],
};

/// Native only (#2132): the frozen TS has no `receipt batch`.
pub(crate) const BATCH: CommandDef = CommandDef {
    name: "batch",
    description: "Print the paths of a batch branch that no member branch's sealed review covers",
    args: &[
        FEATURE_POS,
        arg(
            "member",
            ArgKind::String,
            "Member as <slug>=<branch> (repeat the flag for each member)",
        ),
        TARGET,
        CWD,
        JSON,
    ],
    sub_commands: &[],
};

pub(crate) const BEGIN: CommandDef = CommandDef {
    name: "begin",
    description: "Stamp the content identity; prints the nonce",
    args: &[FEATURE_POS, TARGET, DIR, CWD, JSON],
    sub_commands: &[],
};

pub(crate) const SEAL: CommandDef = CommandDef {
    name: "seal",
    description: "Seal the written sidecar with its evidence",
    args: &[
        FEATURE_POS,
        TARGET,
        DIR,
        CWD,
        JSON,
        arg("nonce", ArgKind::RequiredString, "Nonce printed by begin"),
    ],
    sub_commands: &[],
};

pub(crate) const PREFLIGHT: CommandDef = CommandDef {
    name: "preflight",
    description: "Check native review output binding and host hook compatibility",
    args: &[
        FEATURE_POS,
        arg("cwd", ArgKind::String, "Actual target checkout"),
        arg("json", ArgKind::Boolean, "Print structured diagnostics"),
        arg(
            "host-cwd",
            ArgKind::RequiredString,
            "Native hook event's host checkout",
        ),
    ],
    sub_commands: &[],
};

const REVIEW_DESCRIPTION: &str =
    "Producer evidence for review_<feature>.json: begin before the diff, seal after";

const REVIEW: CommandDef = CommandDef {
    name: "review",
    description: REVIEW_DESCRIPTION,
    args: &[],
    sub_commands: &[
        (
            "preflight",
            "Check native review output binding and host hook compatibility",
        ),
        ("begin", "Stamp the content identity; prints the nonce"),
        ("seal", "Seal the written sidecar with its evidence"),
    ],
};

const RECEIPT: CommandDef = CommandDef {
    name: "receipt",
    description: "Sign or check the reviewed content receipt",
    args: &[],
    sub_commands: &[
        ("sign", "Write a receipt for the current publish set"),
        (
            "ci",
            "Verify the full-suite CI run on HEAD before marking the PR ready",
        ),
        (
            "gate",
            "Decide whether a milestone's or workplan phase's review cycle needs the scoped or the full gate",
        ),
        ("review", REVIEW_DESCRIPTION),
        ("check", "Check the current publish set against a receipt"),
        // Keep it last: the TS parity test renders the group without this row.
        (
            "batch",
            "Print the paths of a batch branch that no member branch's sealed review covers",
        ),
    ],
};

/// `--help` or `-h` anywhere in the arguments: citty shows the leaf's usage and exits 0.
pub(crate) fn help_usage(rest: &[&str], def: &CommandDef, parent: Parent<'_>) -> Option<Output> {
    rest.iter()
        .any(|a| *a == "--help" || *a == "-h")
        .then(|| Output::usage(def, parent, None))
}

/// The tokens citty parses: those before the first `--` (the rest are undeclared positionals).
pub(crate) fn before_separator<'a, 'b>(rest: &'b [&'a str]) -> &'b [&'a str] {
    rest.iter()
        .position(|a| *a == "--")
        .map_or(rest, |at| &rest[..at])
}

/// citty's usage error for a missing required `--<name>` option.
pub(crate) fn missing_option(def: &CommandDef, parent: Parent<'_>, name: &str) -> Output {
    Output::usage(
        def,
        parent,
        Some(format!("Missing required argument: --{name}")),
    )
}

/// citty's usage error for the missing positional `FEATURE`.
pub(crate) fn missing_feature(def: &CommandDef, parent: Parent<'_>) -> Output {
    Output::usage(
        def,
        parent,
        Some("Missing required positional argument: FEATURE".to_owned()),
    )
}

/// `receipt`.
#[must_use]
pub fn run_receipt(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(
        group(call.args, &["receipt"], &RECEIPT, ROOT),
        crate::cause::CauseId::ReceiptUsage,
    )
}

/// `receipt review`.
#[must_use]
pub fn run_review(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(
        group(call.args, &["receipt", "review"], &REVIEW, RECEIPT_PARENT),
        crate::cause::CauseId::ReceiptUsage,
    )
}

/// A group command alone, with `--help`, or with an unknown subcommand; a known subcommand is its
/// own entry's, so it returns `None`.
fn group(
    args: &[OsString],
    path: &[&str],
    def: &CommandDef,
    parent: Parent<'_>,
) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let rest = argv.strip_prefix(path)?;
    if rest.contains(&"--") {
        return None;
    }
    let is_help = |a: &&str| *a == "--help" || *a == "-h";
    let help = rest.iter().any(is_help);
    let at = rest.iter().position(|a| !a.starts_with('-'));
    if rest[..at.unwrap_or(rest.len())].iter().any(|a| !is_help(a)) {
        return None;
    }
    let Some(at) = at else {
        let error = (!help).then(|| "No command specified.".to_owned());
        return Some(Output::usage(def, parent, error).emit());
    };
    let name = rest[at];
    if PROTOTYPE_KEYS.contains(&name) || def.sub_commands.iter().any(|(sub, _)| *sub == name) {
        return None;
    }
    let error = (!help).then(|| {
        let paint = Paint {
            color: !citty_no_color(),
        };
        format!("Unknown command {}", paint.cyan(name))
    });
    Some(Output::usage(def, parent, error).emit())
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::help::render_usage;

    /// `--help` of each command in the tree, captured from the TS with `NO_COLOR=1`.
    const FIXTURE: &str = include_str!("../tests/fixtures/receipt_usage.json");

    // Divergence: receipt-batch-surface
    #[test]
    fn every_usage_is_the_ts_one_byte_for_byte() {
        let expected: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        let plain = Paint { color: false };
        // The group lists `batch` (native only, #2132) after the TS's five subcommands.
        let ts_receipt = CommandDef {
            sub_commands: &RECEIPT.sub_commands[..RECEIPT.sub_commands.len() - 1],
            ..RECEIPT
        };
        assert_eq!(
            RECEIPT.sub_commands.last().map(|(name, _)| *name),
            Some("batch")
        );
        let cases: [(&str, &CommandDef, Parent<'_>); 9] = [
            ("receipt", &ts_receipt, ROOT),
            ("review", &REVIEW, RECEIPT_PARENT),
            ("sign", &SIGN, RECEIPT_PARENT),
            ("check", &CHECK, RECEIPT_PARENT),
            ("ci", &CI, RECEIPT_PARENT),
            ("gate", &GATE, RECEIPT_PARENT),
            ("begin", &BEGIN, REVIEW_PARENT),
            ("seal", &SEAL, REVIEW_PARENT),
            ("preflight", &PREFLIGHT, REVIEW_PARENT),
        ];
        for (name, def, parent) in cases {
            let rendered = format!("{}\n\n", render_usage(def, parent, plain));
            assert_eq!(Some(rendered.as_str()), expected[name].as_str(), "{name}");
        }
    }
}
