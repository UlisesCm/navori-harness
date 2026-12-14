//! `navori handoff check` answers a producer handoff that is missing, unparsable or invalid with
//! `status:"findings"` and the check that failed (exit 2), never a deferral to another
//! implementation (exit 69) and never a silent pass. Outside a git checkout it stops with the
//! `--cwd is not a Git checkout` error (exit 1) and writes nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
const DIR: &str = ".navori/state/handoffs";
const CONFIG: &str = r#"{"name":"demo","engines":["claude"],"preset":"custom","harness":{"scribeOwnsMarkdown":true}}"#;

/// A scratch directory, a git checkout when `git` is set, holding the config and, when given,
/// `impl_demo.json` with `impl_json` as its bytes.
struct World {
    root: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(name: &str, git: bool, impl_json: Option<&str>) -> Result<Self, Box<dyn Error>> {
        // The target dir sits inside this checkout: a world with no git of its own lives in the
        // system temp dir, or the state root would resolve to the enclosing checkout.
        let base = if git {
            PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        } else {
            std::env::temp_dir()
        };
        let root = base.join(format!("handoff-findings-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(DIR))?;
        if git {
            let init = Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status()?;
            assert!(init.success(), "git init failed");
        }
        fs::write(repo.join("navori.config.json"), CONFIG)?;
        if let Some(bytes) = impl_json {
            fs::write(repo.join(DIR).join("impl_demo.json"), bytes)?;
        }
        Ok(Self { root, repo })
    }

    fn check(&self) -> std::io::Result<Output> {
        Command::new(BIN)
            .args(["handoff", "check", "demo", "--json"])
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    }

    /// Everything under the repo except the fixture's own files, to prove nothing was written.
    fn files(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut out = Vec::new();
        let mut stack = vec![self.repo.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.file_name().is_some_and(|name| name == ".git") {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push(path.strip_prefix(&self.repo)?.display().to_string());
                }
            }
        }
        out.sort();
        Ok(out)
    }
}

/// The one JSON line `--json` prints.
fn read_report(output: &Output) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// The `check` ids of the report's failures.
fn failed_checks(report: &Value) -> Vec<String> {
    report["failures"]
        .as_array()
        .map(|failures| {
            failures
                .iter()
                .filter_map(|failure| failure["check"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_handoff_missing_required_keys_is_findings_naming_every_missing_key() -> TestResult {
    let world = World::new(
        "missing-keys",
        true,
        Some(r#"{"feature":"demo","status":"DONE"}"#),
    )?;
    let output = world.check()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = read_report(&output)?;
    assert_eq!(report["status"], "findings");
    assert_eq!(failed_checks(&report), ["parse"]);
    let detail = report["failures"][0]["detail"].as_str().unwrap_or_default();
    for key in [
        "worktree",
        "branch",
        "commits",
        "filesTouched",
        "verification",
        "markdownRequests",
    ] {
        assert!(
            detail.contains(key),
            "the parse failure names {key}: {detail}"
        );
    }
    Ok(())
}

#[test]
fn a_malformed_head_and_unparsable_json_are_findings_too() -> TestResult {
    let bad_head = r#"{"feature":"demo","status":"DONE","worktree":"/x","branch":"b","commits":[],"head":"abc","filesTouched":[],"verification":{"command":"c","exitCode":0,"summary":"s"},"markdownRequests":[],"blockers":[]}"#;
    let world = World::new("bad-head", true, Some(bad_head))?;
    let output = world.check()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = read_report(&output)?;
    assert_eq!(report["status"], "findings");
    assert_eq!(failed_checks(&report), ["parse"]);

    let world = World::new("not-json", true, Some("{ not json"))?;
    let output = world.check()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = read_report(&output)?;
    assert_eq!(report["status"], "findings");
    assert_eq!(failed_checks(&report), ["parse"]);
    Ok(())
}

#[test]
fn an_absent_handoff_is_a_finding_and_writes_nothing() -> TestResult {
    let world = World::new("absent", true, None)?;
    let before = world.files()?;
    let output = world.check()?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let report = read_report(&output)?;
    assert_eq!(report["status"], "findings");
    assert_eq!(failed_checks(&report), ["exists"]);
    assert_eq!(world.files()?, before, "a check writes nothing");
    Ok(())
}

#[test]
fn outside_a_git_checkout_the_check_stops_with_the_error_and_writes_nothing() -> TestResult {
    let world = World::new(
        "no-git",
        false,
        Some(r#"{"feature":"demo","status":"DONE"}"#),
    )?;
    let before = world.files()?;
    let output = world.check()?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("is not a Git checkout"));
    assert!(
        output.stdout.is_empty(),
        "no verdict is printed: {output:?}"
    );
    assert_eq!(world.files()?, before, "a stopped check writes nothing");
    Ok(())
}
