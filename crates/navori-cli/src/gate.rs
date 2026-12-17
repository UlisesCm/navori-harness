//! `navori gate <kind>`, the router (spec 0070 M5a): `gate.ts` is one leaf with a positional kind,
//! so the manifest's `gate` node routes by it. `fast`/`full`, `probe` and `foreign` run in their
//! own modules; an unknown kind is answered here as `gate.ts` does.
//!
//! `gate` with no kind and `gate --help` print citty's usage, whose `--cwd` default is the
//! directory of the process (`ArgKind::StringDefaultCwd`). A directory that is not ASCII or
//! cannot be read is the TS's: citty pads with UTF-16 lengths and Node throws on a lost cwd.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use crate::cause::{CauseId, Refusal};
use crate::help::{ArgDef, ArgKind, CommandDef, Parent};
use crate::native_io::Output;
use crate::{NativeCall, Outcome, gate_foreign, gate_probe, gate_run};

const fn arg(name: &'static str, kind: ArgKind, description: &'static str) -> ArgDef {
    ArgDef {
        name,
        kind,
        description,
    }
}

/// The `gate` leaf of `commands/gate.ts`, as citty renders it.
const GATE_LEAF: CommandDef = CommandDef {
    name: "gate",
    description: "Run qualityGate.<fast|full>, or `foreign` for a registered destination repo (hooks only); full output goes to a log, stdout gets a verdict",
    args: &[
        arg("kind", ArgKind::Positional, "fast | full | probe | foreign"),
        arg(
            "force",
            ArgKind::Boolean,
            "Run even when a cached green matches",
        ),
        arg(
            "index",
            ArgKind::Boolean,
            "probe: key on the index (git pre-commit)",
        ),
        arg(
            "clean",
            ArgKind::Boolean,
            "probe: index, working tree and record must agree",
        ),
        arg("cwd", ArgKind::StringDefaultCwd, "Project root"),
        arg(
            "review-feature",
            ArgKind::String,
            "full: correlate this run to a review begin",
        ),
        arg(
            "review-nonce",
            ArgKind::String,
            "full: nonce returned by receipt review begin",
        ),
        arg(
            "target",
            ArgKind::String,
            "Review target branch (required with --review-feature)",
        ),
        arg(
            "dir",
            ArgKind::String,
            "Review state directory (with --review-feature)",
        ),
    ],
    sub_commands: &[],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

/// Flags of the `gate` leaf that take a value: a `--help` right after one is its value.
const VALUE_FLAGS: [&str; 5] = ["cwd", "dir", "target", "review-feature", "review-nonce"];

/// `gate <fast|full|probe|foreign> ... --help|-h` (#2129): the one `gate` leaf usage, the same
/// text `gate --help` prints, because citty has a single leaf for every kind. Only a standalone
/// token before `--` counts, never the value of a flag that takes one without `=`.
pub(crate) fn leaf_help(args: &[OsString]) -> Option<Output> {
    let [gate, kind, rest @ ..] = args else {
        return None;
    };
    if gate != "gate" || !matches!(kind.to_str()?, "fast" | "full" | "probe" | "foreign") {
        return None;
    }
    let mut takes_value = false;
    for token in rest {
        let token = token.to_str()?;
        if takes_value {
            takes_value = false;
            continue;
        }
        match token {
            "--" => return None,
            "--help" | "-h" => return usage_with(None),
            _ => {
                takes_value = token
                    .strip_prefix("--")
                    .is_some_and(|name| VALUE_FLAGS.contains(&name));
            }
        }
    }
    None
}

/// The usage output, where it can be rendered like the TS (see the module doc).
fn usage_with(error: Option<String>) -> Option<Output> {
    let cwd = std::env::current_dir().ok()?;
    cwd.to_str()?
        .is_ascii()
        .then(|| Output::usage(&GATE_LEAF, ROOT, error))
}

/// `gate` alone (citty's missing-positional error) or `gate --help`/`-h`, or a kind's `--help`;
/// `None` for anything else, or where the usage cannot be rendered like the TS.
fn usage(args: &[OsString]) -> Option<Output> {
    if let Some(output) = leaf_help(args) {
        return Some(output);
    }
    let cwd = std::env::current_dir().ok()?;
    if !cwd.to_str()?.is_ascii() {
        return None;
    }
    match args {
        [gate] if gate == "gate" => Some(Output::usage(
            &GATE_LEAF,
            ROOT,
            Some("Missing required positional argument: KIND".to_owned()),
        )),
        [gate, help] if gate == "gate" && (help == "--help" || help == "-h") => {
            Some(Output::usage(&GATE_LEAF, ROOT, None))
        }
        _ => None,
    }
}

/// What `gate.ts` prints for a kind it does not know.
fn unknown_kind(kind: &str) -> String {
    format!("navori gate: unknown kind \"{kind}\" (expected fast | full | probe | foreign)\n")
}

/// `gate` with the kind as its first argument; anything else is the TS's.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    if let Some(output) = usage(call.args) {
        return Outcome::Exit(output.emit());
    }
    match call.args {
        [gate, kind, rest @ ..] if gate == "gate" => route(call, kind, rest),
        _ => Outcome::Unmodeled(CauseId::GateArgs),
    }
}

fn route(call: &NativeCall<'_>, kind: &OsString, rest: &[OsString]) -> Outcome {
    let Some(kind) = kind.to_str() else {
        return Outcome::Unmodeled(CauseId::GateArgs);
    };
    // A kind with its own manifest entry reaches the `gate` node only when that entry is missing
    // or does not admit the flags (D3): this version stops with its own cause.
    let by_node = call.entry.path.len() == 1;
    match kind {
        "fast" | "full" | "probe" | "foreign" if by_node => {
            Outcome::Unmodeled(CauseId::GateRouting)
        }
        "fast" | "full" => gate_run::run(call),
        "probe" => gate_probe::run(call),
        "foreign" => gate_foreign::run(call),
        // A flag before the kind, or arguments after an unknown kind (`--cwd` could be what citty
        // reads as the kind): a usage refusal, never a guess at what was meant.
        kind if kind.starts_with('-') || !rest.is_empty() => Outcome::Refused(Refusal::usage(
            CauseId::GateUsage,
            format!("navori gate: expected the kind first, got \"{kind}\""),
            "Usage: navori gate <fast | full | probe | foreign> [flags]; see `navori gate --help`.",
        )),
        kind => {
            let _ = std::io::stderr()
                .lock()
                .write_all(unknown_kind(kind).as_bytes());
            Outcome::Exit(ExitCode::from(2))
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::{GATE_LEAF, ROOT, leaf_help, run, unknown_kind, usage};
    use crate::cause::CauseId;
    use crate::help::{Paint, render_usage};
    use crate::{NativeCall, Outcome};
    use navori_core::manifest::Manifest;
    use std::ffi::OsString;

    /// The usage of the TS (`NO_COLOR=1`, captured in a directory later replaced by `{cwd}`).
    const FIXTURE: &str = include_str!("../tests/fixtures/receipt_usage.json");

    /// Trailing blanks are padding that depends on the length of the directory.
    fn unpadded(text: &str) -> String {
        text.lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_kind_reached_through_the_gate_node_is_unmodeled() {
        // Only the group entry: each kind's own entry is missing, so the node stops (D3).
        let manifest =
            Manifest::parse(r#"{"schema":2,"commands":[{"path":["gate"]}]}"#).expect("manifest");
        let entry = &manifest.commands[0];
        for kind in ["fast", "full", "probe", "foreign"] {
            let args: Vec<OsString> = vec!["gate".into(), kind.into()];
            assert_eq!(
                run(&NativeCall { args: &args, entry }),
                Outcome::Unmodeled(CauseId::GateRouting),
                "{kind}"
            );
        }
    }

    #[test]
    fn the_unknown_kind_line_is_the_ts_one() {
        // `gate_router_parity` runs the TS for the same bytes.
        assert_eq!(
            unknown_kind("x"),
            "navori gate: unknown kind \"x\" (expected fast | full | probe | foreign)\n"
        );
    }

    #[test]
    fn leaf_help_prints_the_gate_usage_for_every_kind() {
        let cwd = std::env::current_dir().expect("cwd");
        assert!(cwd.to_str().expect("utf8").is_ascii());
        let expected = usage(&["gate".into(), "--help".into()]).expect("gate help");
        for kind in ["fast", "full", "probe", "foreign"] {
            for flag in ["--help", "-h"] {
                let args: Vec<OsString> = vec!["gate".into(), kind.into(), flag.into()];
                let help = leaf_help(&args).expect("leaf help");
                assert_eq!((help.code, help.stderr.as_str()), (0, ""), "{kind} {flag}");
                assert_eq!(help.stdout, expected.stdout, "{kind} {flag}");
            }
        }
        let later: Vec<OsString> = ["gate", "full", "--force", "--help"]
            .map(OsString::from)
            .into();
        assert!(leaf_help(&later).is_some());
        // A flag value, after `--`, or a plain run is not a help request.
        for other in [
            &["gate", "probe", "--cwd", "--help"][..],
            &["gate", "full", "--", "--help"],
            &["gate", "fast"],
            &["gate", "other", "--help"],
        ] {
            let args: Vec<OsString> = other.iter().map(OsString::from).collect();
            assert!(leaf_help(&args).is_none(), "{other:?}");
        }
    }

    #[test]
    fn the_usage_is_the_ts_one_with_the_process_directory_as_default() {
        let fixture: serde_json::Value = serde_json::from_str(FIXTURE).expect("fixture");
        let cwd = std::env::current_dir().expect("cwd");
        let cwd = cwd.to_str().expect("utf8");
        assert!(cwd.is_ascii(), "the test needs an ASCII directory");
        let expected = fixture["gate_leaf"]
            .as_str()
            .expect("gate")
            .replace("{cwd}", cwd);
        let rendered = format!(
            "{}\n\n",
            render_usage(&GATE_LEAF, ROOT, Paint { color: false })
        );
        assert_eq!(unpadded(&rendered), unpadded(&expected));
        let args: Vec<OsString> = vec!["gate".into(), "--help".into()];
        let help = usage(&args).expect("help");
        assert_eq!((help.code, help.stderr.as_str()), (0, ""));
        let bare = usage(&args[..1]).expect("missing kind");
        assert_eq!(bare.code, 1);
        assert_eq!(
            Some(bare.stderr.as_str()),
            fixture["gate_leaf_missing_kind_stderr"].as_str()
        );
        assert!(usage(&["gate".into(), "fast".into()]).is_none());
    }
}
