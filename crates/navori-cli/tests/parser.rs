//! citty-compatible parsing and help (D2), checked against `cli-surface.golden.json`.

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsString;
use std::process::Command;

use navori_cli::parser::parse;

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/cli/src/__tests__/fixtures/cli-surface.golden.json"
);

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn flags(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// The golden squashes runs of spaces to two (the column padding depends on the scratch dir
/// length there); the byte-exact check lives in the differential oracle.
fn squash(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0;
    for c in text.chars() {
        if c == ' ' {
            run += 1;
            if run <= 2 {
                out.push(c);
            }
        } else {
            run = 0;
            out.push(c);
        }
    }
    out
}

/// Roots that exist only in the native binary (spec 0073): the pinned TS lacks them, so the golden
/// does not list them. The oracle declares the difference (`autonomy-help-roots`); here the actual
/// help is compared without them.
const NATIVE_ONLY_ROOTS: &[&str] = &["autonomy", "merge", "director", "worktree"];

/// Roots the pinned TS still lists but this binary hides because `navori audit`, `navori ticket` and
/// `navori registry` are retired (each answers exit 1 before the manifest). The golden is the TS's
/// help, so it is compared without them; the oracle declares the difference (`surface:--help`).
const RETIRED_ROOTS: &[&str] = &["audit", "ticket", "registry"];

/// `text` without `roots`: their name in the USAGE line and their row.
fn without_roots(text: &str, roots: &[&str]) -> String {
    let mut out = text.to_owned();
    for root in roots {
        out = out.replace(&format!("|{root}"), "");
    }
    out.lines()
        .filter(|line| {
            !roots
                .iter()
                .any(|root| line.starts_with(&format!("  {root}  ")))
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// `text` without the native-only roots.
fn without_native_roots(text: &str) -> String {
    without_roots(text, NATIVE_ONLY_ROOTS)
}

/// The golden `--help` stdout with the TS version swapped for the one of this binary.
fn golden_root_help() -> Result<String, Box<dyn Error>> {
    let golden: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(GOLDEN)?)?;
    let case = golden["cases"]
        .as_array()
        .and_then(|cases| {
            cases
                .iter()
                .find(|c| c["args"] == serde_json::json!(["--help"]))
        })
        .ok_or("no --help case in the golden file")?;
    let stdout = case["stdout"]
        .as_str()
        .ok_or("--help case without stdout")?;
    let (head, tail) = stdout
        .split_once(" (navori v")
        .ok_or("unexpected golden help header")?;
    let (_ts_version, rest) = tail
        .split_once(')')
        .ok_or("unexpected golden help header")?;
    let help = format!("{head} (navori v{}){rest}", navori_core::VERSION);
    // The workspace line lost "+ tickets" with `navori ticket` (same declared difference), and the
    // master line lost "v1 read-only" with the v1 subcommands (master-plan-v1-retired).
    Ok(without_roots(&help, RETIRED_ROOTS)
        .replace("(cross-repo config + tickets)", "(cross-repo config)")
        .replace(
            "Master-plan project flow (v2 plan; v1 read-only)",
            "Master-plan project flow (v2 plan)",
        ))
}

// Covers: R5
// Divergence: autonomy-help-roots
#[test]
fn root_help_matches_cli_surface_golden() -> Result<(), Box<dyn Error>> {
    let expected = golden_root_help()?;
    assert_eq!(
        without_native_roots(&squash(&navori_cli::help::root_help(navori_core::VERSION))),
        expected
    );

    let out = Command::new(env!("CARGO_BIN_EXE_navori-rust"))
        .arg("--help")
        .output()?;
    assert!(out.status.success());
    assert_eq!(
        without_native_roots(&squash(&String::from_utf8(out.stdout)?)),
        expected
    );
    assert!(out.stderr.is_empty());
    Ok(())
}

// Covers: R5
#[test]
fn version_and_help_are_selected_only_as_the_sole_argument() {
    assert_eq!(parse(&os(&["--version"])).path, ["--version"]);
    assert_eq!(parse(&os(&["--help"])).path, ["--help"]);
    assert_eq!(parse(&os(&["-h"])).path, ["--help"]);
    let with_other = parse(&os(&["--version", "x"]));
    assert!(with_other.path.is_empty());
    assert_eq!(with_other.flags, flags(&["version"]));
}

// Covers: R5
#[test]
fn extracts_path_and_normalized_flags() {
    let inv = parse(&os(&[
        "spec",
        "check",
        "--json",
        "--no-color",
        "--engine=claude",
        "-v",
        "extra",
    ]));
    assert_eq!(inv.path, ["spec", "check"]);
    assert_eq!(inv.flags, flags(&["json", "color", "engine", "v"]));
}

// Covers: R5
#[test]
fn a_value_after_an_option_never_extends_the_path() {
    let inv = parse(&os(&["render", "--engine", "claude", "sync"]));
    assert_eq!(inv.path, ["render"]);
    assert_eq!(inv.flags, flags(&["engine"]));
}

// Covers: R5
#[test]
fn empty_argv_has_an_empty_invocation() {
    let inv = parse(&[]);
    assert!(inv.path.is_empty() && inv.flags.is_empty());
}
