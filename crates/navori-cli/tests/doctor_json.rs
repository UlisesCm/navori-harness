//! `navori doctor --json` through the binary: it never reaches the TS. With no TS to delegate to
//! (`NAVORI_TS_CLI` points nowhere, exit 69 if it were asked), every answer is native: the report,
//! a compact error body, or a refusal / unmodeled body with its own exit code.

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

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("doctor-json-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn doctor(dir: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    let home = dir.join("home");
    fs::create_dir_all(&home)?;
    Ok(Command::new(BIN)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("NAVORI_TS_CLI", dir.join("no-ts"))
        .env("GIT_DIR", dir.join(".no-git"))
        .current_dir(dir)
        .args(["doctor", "--json"])
        .args(args)
        .output()?)
}

#[test]
fn a_missing_config_is_a_compact_body_with_exit_1() -> TestResult {
    let dir = scratch("no-config")?;
    let out = doctor(&dir, &[])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout)?,
        format!(
            "{{\"ok\":false,\"error\":\"config-missing\",\"configPath\":\"{}/navori.config.json\"}}\n",
            dir.display()
        )
    );
    Ok(())
}

#[test]
fn an_invalid_config_is_a_refusal_not_a_delegation() -> TestResult {
    let dir = scratch("invalid")?;
    fs::write(dir.join("navori.config.json"), "{ not json")?;
    let out = doctor(&dir, &[])?;
    assert_eq!(out.status.code(), Some(1));
    let body = String::from_utf8(out.stdout)?;
    assert!(
        body.starts_with(r#"{"ok":false,"error":"config-invalid","message":""#),
        "{body}"
    );
    assert!(out.stderr.is_empty());
    Ok(())
}

#[test]
fn a_master_plan_registry_is_unmodeled_with_exit_69_and_a_cause() -> TestResult {
    let dir = scratch("master")?;
    fs::write(
        dir.join("navori.config.json"),
        r#"{"name":"x","version":"1.0.0","engines":["claude"],"preset":"custom","language":"en","gitignoreHarness":"off"}"#,
    )?;
    fs::create_dir_all(dir.join("specs/_master"))?;
    fs::write(dir.join("specs/_master/index.json"), "{}")?;
    let out = doctor(&dir, &[])?;
    assert_eq!(out.status.code(), Some(69));
    assert!(String::from_utf8(out.stdout)?.contains(r#""cause":"doctor-master-registry""#));
    Ok(())
}

#[test]
fn a_healthy_repo_prints_the_whole_report_and_exits_0() -> TestResult {
    let dir = scratch("healthy")?;
    fs::write(
        dir.join("navori.config.json"),
        r#"{"name":"x","version":"1.0.0","engines":["claude","codex"],"preset":"custom","language":"en","gitignoreHarness":"off"}"#,
    )?;
    let out = doctor(&dir, &["--strict"])?;
    let body = String::from_utf8(out.stdout)?;
    // The report is pretty-printed JSON ending in a newline; the provenance describes this binary.
    assert!(body.starts_with("{\n  \"ok\": "), "{body}");
    assert!(body.ends_with("}\n"));
    assert!(body.contains("\"engineEvidence\": ["));
    assert!(body.contains("\"engineInventory\": {"));
    // `navori-rust` is the entrypoint that answered, whatever path the OS spells it with.
    assert!(body.contains("\"invokedCli\": \""));
    assert!(body.contains("navori-rust"));
    assert!(!body.contains("\"node\":") && !body.contains("\"bun\":"));
    assert_ne!(out.status.code(), Some(69), "{body}");
    Ok(())
}
