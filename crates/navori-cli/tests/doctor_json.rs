//! `navori doctor --json` through the binary: every answer is native: the report, a compact error
//! body, or a refusal / unmodeled body with its own exit code.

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

const MASTER_CONFIG: &str = r#"{"name":"x","version":"1.0.0","engines":["claude"],"preset":"custom","language":"en","gitignoreHarness":"off"}"#;

/// A repo with a v1 registry holding one `01-uno` stage; `workflow` is appended to its entry.
fn master_repo(
    name: &str,
    state: &str,
    workflow: &str,
    config: &str,
) -> Result<PathBuf, Box<dyn Error>> {
    let dir = scratch(name)?;
    fs::write(dir.join("navori.config.json"), config)?;
    fs::create_dir_all(dir.join("specs/_master/01-uno/context/raw"))?;
    fs::write(
        dir.join("specs/_master/index.json"),
        format!(
            r#"{{"version":1,"stages":[{{"number":1,"slug":"uno","dir":"01-uno","state":"{state}"{workflow}}}]}}"#
        ),
    )?;
    Ok(dir)
}

/// The `masterPlan` value of the report, from its key to the next one, after checking its place.
fn master_plan_of(body: &str) -> Result<&str, Box<dyn Error>> {
    let key = "\n  \"masterPlan\": ";
    let from = body.find(key).ok_or("no masterPlan key")?;
    let to = body
        .find("\n  \"codegraphWiring\": ")
        .ok_or("no codegraphWiring key")?;
    let before = body
        .find("\n  \"renderPending\": ")
        .ok_or("no renderPending key")?;
    assert!(before < from, "masterPlan follows renderPending");
    Ok(&body[from + key.len()..to])
}

#[test]
fn a_healthy_v1_stage_prints_the_report_with_an_empty_master_plan() -> TestResult {
    let dir = master_repo(
        "master-healthy",
        "activa",
        "",
        r#"{"name":"x","version":"1.0.0","engines":["claude"],"preset":"custom","language":"en","gitignoreHarness":"off","harness":{"masterPlan":true}}"#,
    )?;
    let stage = dir.join("specs/_master/01-uno");
    fs::write(stage.join("state.json"), "{}")?;
    fs::write(stage.join("context/raw/.gitignore"), "*\n")?;
    let out = doctor(&dir, &[])?;
    let body = String::from_utf8(out.stdout)?;
    assert_ne!(out.status.code(), Some(69), "{body}");
    assert_eq!(master_plan_of(&body)?, "[],");
    Ok(())
}

#[test]
fn a_broken_v1_stage_lists_its_diagnostics_in_the_ts_order() -> TestResult {
    let dir = master_repo("master-broken", "activa", "", MASTER_CONFIG)?;
    let out = doctor(&dir, &[])?;
    let body = String::from_utf8(out.stdout)?;
    assert_ne!(out.status.code(), Some(69), "{body}");
    assert_eq!(
        master_plan_of(&body)?,
        r#"[
    {
      "kind": "invalid-state",
      "detail": "01-uno: state.json missing; run master init to resume"
    },
    {
      "kind": "missing-raw-gitignore",
      "path": "specs/_master/01-uno/context/raw/.gitignore",
      "repair": "init"
    },
    {
      "kind": "flag-registry-desync",
      "repair": "init"
    }
  ],"#
    );
    Ok(())
}

#[test]
fn an_unreadable_registry_is_one_invalid_index_and_not_a_stop() -> TestResult {
    let dir = scratch("master-invalid")?;
    fs::write(dir.join("navori.config.json"), MASTER_CONFIG)?;
    fs::create_dir_all(dir.join("specs/_master"))?;
    fs::write(dir.join("specs/_master/index.json"), "{}")?;
    let out = doctor(&dir, &[])?;
    let body = String::from_utf8(out.stdout)?;
    assert_ne!(out.status.code(), Some(69), "{body}");
    let plan = master_plan_of(&body)?;
    assert!(plan.contains(r#""kind": "invalid-index""#), "{plan}");
    assert_eq!(plan.matches("\"kind\"").count(), 1);
    Ok(())
}

#[test]
fn a_deliveries_stage_with_parts_json_is_unmodeled_with_exit_69() -> TestResult {
    let dir = master_repo(
        "master-deliveries",
        "activa",
        r#","workflow":"deliveries""#,
        MASTER_CONFIG,
    )?;
    fs::write(dir.join("specs/_master/01-uno/parts.json"), "{}")?;
    let out = doctor(&dir, &[])?;
    assert_eq!(out.status.code(), Some(69));
    assert!(String::from_utf8(out.stdout)?.contains(r#""cause":"doctor-master-deliveries""#));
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
