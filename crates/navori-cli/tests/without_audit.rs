//! `plan update`, `plan escalation-reset` and `handoff log-review` run natively in every session.
//! They used to go to the TS whenever a session identity was in the environment, so it could
//! record an audit event; audit is retired, so an identity (and an old session log) changes
//! nothing. The "TS CLI" is a stub that would leave a record if it were called.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/js/rust-oracle/fixtures"
);

/// A scratch directory outside every checkout (the CLI resolves the project root upward from
/// its cwd); `HOME` and the audits root live in it.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Relative path and bytes of every file of a snapshot.
type Files = Vec<(String, Vec<u8>)>;

/// Every file under `dir`, relative, with its bytes: a snapshot to prove nothing was added.
fn snapshot(dir: &Path) -> Result<Files, Box<dyn Error>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let name = path.strip_prefix(dir)?.to_string_lossy().into_owned();
                out.push((name, fs::read(&path)?));
            }
        }
    }
    out.sort();
    Ok(out)
}

struct Run {
    output: Output,
    delegated: bool,
    audits_before: Vec<(String, Vec<u8>)>,
    audits_after: Vec<(String, Vec<u8>)>,
    repo: PathBuf,
}

/// Runs `args` in a copy of `fixture` named `proj`, with a session identity and an old session
/// log for that repo.
fn run(
    case: &str,
    fixture: &str,
    setup: &[(&str, &str)],
    args: &[&str],
) -> Result<Run, Box<dyn Error>> {
    let dir = scratch(case)?;
    let repo = dir.join("proj");
    copy_tree(&Path::new(FIXTURES).join(fixture), &repo)?;
    for (path, content) in setup {
        fs::write(repo.join(path), content)?;
    }
    let home = dir.join("home");
    for step in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--no-gpg-sign",
            "-m",
            "fixture",
        ],
    ] {
        let status = Command::new("git").args(step).current_dir(&repo).status()?;
        assert!(status.success(), "git {step:?} failed");
    }
    let audits = dir.join("audits");
    fs::create_dir_all(&home)?;
    fs::create_dir_all(audits.join("proj"))?;
    fs::write(audits.join("proj/session-old.log"), "old session\n")?;
    let ts = dir.join("ts.sh");
    let record = dir.join("record.txt");
    install_executable(&ts, "#!/bin/sh\necho \"$*\" > \"$OUT\"\nexit 42\n", 0o755)?;
    let audits_before = snapshot(&audits)?;
    let output = Command::new(BIN)
        .args(args)
        .current_dir(&repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .env("NAVORI_TS_CLI", &ts)
        .env("OUT", &record)
        .env("CLAUDE_CODE_SESSION_ID", "s1")
        .output()?;
    Ok(Run {
        delegated: record.exists(),
        audits_after: snapshot(&audits)?,
        output,
        audits_before,
        repo,
    })
}

fn assert_native(run: &Run, code: i32) {
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert!(!run.delegated, "delegated to the TS; stderr: {stderr}");
    assert_eq!(run.output.status.code(), Some(code), "stderr: {stderr}");
    assert_eq!(
        run.audits_before, run.audits_after,
        "the audits root changed"
    );
}

#[test]
fn plan_update_rejects_cumplido_natively_with_a_session_and_an_old_log() -> TestResult {
    let run = run(
        "without-audit-update-rejected",
        "plan-cmd",
        &[],
        &[
            "plan",
            "update",
            "ok",
            "--dir",
            "plans",
            "--progress",
            "A1=cumplido",
        ],
    )?;
    assert_native(&run, 1);
    let stderr = String::from_utf8_lossy(&run.output.stderr);
    assert!(
        stderr.contains("A1 not marked cumplido"),
        "stderr: {stderr}"
    );
    Ok(())
}

#[test]
fn plan_update_runs_natively_with_a_session_and_an_old_log() -> TestResult {
    let run = run(
        "without-audit-update",
        "plan-cmd",
        &[],
        &[
            "plan",
            "update",
            "ok",
            "--dir",
            "plans",
            "--progress",
            "A1=bloqueado",
        ],
    )?;
    assert_native(&run, 0);
    let workplan = fs::read_to_string(run.repo.join("plans/workplan_ok.json"))?;
    assert!(
        workplan.contains("bloqueado"),
        "the native run did not write the workplan"
    );
    Ok(())
}

#[test]
fn plan_escalation_reset_runs_natively_with_a_session_and_an_old_log() -> TestResult {
    let history = concat!(
        r#"{"ts":"2026-10-01T10:00:00.000Z","reviewHash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","verdict":"CHANGES_REQUESTED"}"#,
        "\n",
        r#"{"ts":"2026-10-02T10:00:00.000Z","reviewHash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","verdict":"CHANGES_REQUESTED"}"#,
        "\n",
    );
    let run = run(
        "without-audit-reset",
        "plan-cmd",
        &[("plans/workplan_lvl2.gate.jsonl", history)],
        &[
            "plan",
            "escalation-reset",
            "lvl2",
            "--dir",
            "plans",
            "--approved-by",
            "user",
            "--reason",
            "one more round",
        ],
    )?;
    assert_native(&run, 0);
    Ok(())
}

#[test]
fn handoff_log_review_runs_natively_for_changes_requested() -> TestResult {
    // `review_ok.json` is CHANGES_REQUESTED.
    let run = run(
        "without-audit-review-changes",
        "handoff-json",
        &[],
        &["handoff", "log-review", "ok", "--dir", "state"],
    )?;
    assert_native(&run, 0);
    assert!(run.repo.join("state/findings.jsonl").exists());
    Ok(())
}

#[test]
fn handoff_log_review_runs_natively_for_approved() -> TestResult {
    // `review_low.json` is APPROVED.
    let run = run(
        "without-audit-review-approved",
        "handoff-json",
        &[],
        &["handoff", "log-review", "low", "--dir", "state"],
    )?;
    assert_native(&run, 0);
    Ok(())
}
