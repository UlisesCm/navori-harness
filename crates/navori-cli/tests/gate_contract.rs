//! The `navori gate` contract the retired TS suite (`commands/__tests__/gate.test.ts`) pinned:
//! the sentinel is the first stdout line and carries the exit code, an unknown kind exits 2 with
//! the one-line usage, and a missing `qualityGate.<kind>` is a refusal with exit 2.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

/// A committed git repo whose `navori.config.json` is `config`, with a `package.json` whose
/// `ok` script the gate step runs.
fn repo(name: &str, config: &str) -> Result<PathBuf, Box<dyn Error>> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("gate-contract-{name}-{}", std::process::id()));
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    fs::create_dir_all(&root)?;
    fs::write(
        root.join("package.json"),
        r#"{"name":"p","version":"1.0.0","scripts":{"ok":"echo hi"}}"#,
    )?;
    fs::write(root.join("navori.config.json"), config)?;
    for args in [
        vec!["init", "-q"],
        vec!["add", "-A"],
        vec![
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-qm",
            "base",
        ],
    ] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(&root)
            .status()?;
        assert!(status.success(), "git {args:?}");
    }
    Ok(root)
}

fn gate(root: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(BIN)
        .arg("gate")
        .args(args)
        .current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
}

#[test]
fn the_sentinel_is_the_first_stdout_line_and_carries_the_exit_code() -> TestResult {
    let root = repo(
        "sentinel",
        r#"{"name":"p","engines":["claude"],"preset":"custom","qualityGate":{"fast":"npm run ok","full":"npm run ok"}}"#,
    )?;
    let output = gate(&root, &["fast"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout)?;
    let first = stdout.lines().next().unwrap_or_default();
    assert!(
        first.starts_with("navori gate fast: exit 0 — log "),
        "{stdout}"
    );
    Ok(())
}

#[test]
fn an_unknown_kind_exits_2_with_the_one_line_usage() -> TestResult {
    let root = repo(
        "unknown",
        r#"{"name":"p","engines":["claude"],"preset":"custom"}"#,
    )?;
    let output = gate(&root, &["bogus"])?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr)?.lines().next(),
        Some("navori gate: unknown kind \"bogus\" (expected fast | full | probe | foreign)")
    );
    Ok(())
}

#[test]
fn a_missing_quality_gate_is_a_refusal_with_exit_2() -> TestResult {
    let root = repo(
        "missing",
        r#"{"name":"p","engines":["claude"],"preset":"custom"}"#,
    )?;
    let output = gate(&root, &["fast"])?;
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let said = format!(
        "{}{}",
        String::from_utf8(output.stdout)?,
        String::from_utf8(output.stderr)?
    );
    assert!(
        said.contains("refused — qualityGate.fast is not set in navori.config.json"),
        "{said}"
    );
    Ok(())
}
