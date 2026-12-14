//! A workplan whose JSON parses but whose schema rejects it is answered, never stopped as
//! unmodeled (exit 69): `plan check` reports `schema` findings (exit 2), `plan render` and
//! `plan update` print `invalid workplan: ...` and exit 1 without writing. The reasons are the
//! port's own wording; the paths follow the TS's.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
const DIR: &str = ".navori/state/handoffs";

/// A repo holding `workplan_demo.json` with `plan` as its bytes.
struct World {
    root: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(name: &str, plan: &Value) -> Result<Self, Box<dyn Error>> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("plan-invalid-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(DIR))?;
        // The state root resolves from the enclosing checkout: this repo must be its own.
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()?;
        assert!(init.success(), "git init failed");
        fs::write(
            repo.join("navori.config.json"),
            r#"{"name":"demo","engines":["claude"],"preset":"custom"}"#,
        )?;
        fs::write(repo.join(DIR).join("workplan_demo.json"), plan.to_string())?;
        Ok(Self { root, repo })
    }

    fn run(&self, args: &[&str]) -> std::io::Result<Output> {
        Command::new(BIN)
            .args(["plan"])
            .args(args)
            .arg("demo")
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    }

    fn plan_bytes(&self) -> Result<String, Box<dyn Error>> {
        Ok(fs::read_to_string(
            self.repo.join(DIR).join("workplan_demo.json"),
        )?)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A draft: the objective, criteria and files, but no `level` and no `classification`.
fn draft() -> Value {
    json!({
        "feature": "demo",
        "objective": "o",
        "acceptance": [{"id": "A1", "description": "d", "command": "c", "expected": "exit 0"}],
        "files": [],
        "progress": {"A1": "pendiente"},
    })
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn check_reports_one_schema_finding_per_missing_key() -> TestResult {
    let world = World::new("check", &draft())?;
    let out = world.run(&["check"])?;
    let (stdout, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(2), "{stdout}{stderr}");
    assert!(stdout.contains("schema: level: is required"), "{stdout}");
    assert!(
        stdout.contains("schema: classification: is required"),
        "{stdout}"
    );
    let json = world.run_json_check()?;
    assert_eq!(json["ok"], false);
    let findings = json["findings"].as_array().ok_or("findings")?;
    assert!(findings.iter().all(|f| f["rule"] == "schema"));
    let messages: Vec<&str> = findings
        .iter()
        .filter_map(|f| f["message"].as_str())
        .collect();
    assert!(
        messages.iter().any(|m| m.starts_with("level:")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.starts_with("classification:")),
        "{messages:?}"
    );
    Ok(())
}

impl World {
    fn run_json_check(&self) -> Result<Value, Box<dyn Error>> {
        let out = Command::new(BIN)
            .args(["plan", "check", "demo", "--json"])
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()?;
        assert_eq!(out.status.code(), Some(2));
        Ok(serde_json::from_slice(&out.stdout)?)
    }
}

#[test]
fn render_names_the_problems_and_writes_nothing() -> TestResult {
    let world = World::new("render", &draft())?;
    let out = world.run(&["render"])?;
    let (_, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("invalid workplan: level:"), "{stderr}");
    assert!(
        stderr.contains("invalid workplan: classification:"),
        "{stderr}"
    );
    assert!(!world.repo.join(DIR).join("workplan_demo.md").exists());
    Ok(())
}

#[test]
fn update_names_the_problems_and_leaves_the_workplan_untouched() -> TestResult {
    let world = World::new("update", &draft())?;
    let before = world.plan_bytes()?;
    let out = Command::new(BIN)
        .args(["plan", "update", "demo", "--progress", "A1=pendiente"])
        .current_dir(&world.repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", world.root.join("home"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?;
    let (_, stderr) = text(&out);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("invalid workplan: level:"), "{stderr}");
    assert_eq!(before, world.plan_bytes()?);
    assert!(!world.repo.join(DIR).join("workplan_demo.md").exists());
    Ok(())
}

#[test]
fn a_wrongly_typed_nested_value_is_named_and_never_stops_unmodeled() -> TestResult {
    let mut plan = draft();
    plan["level"] = json!(1);
    plan["classification"] = json!({"score": 2, "level": "high", "signals": []});
    plan["acceptance"] = json!("not an array");
    let world = World::new("nested", &plan)?;
    for verb in ["check", "render"] {
        let out = world.run(&[verb])?;
        let (stdout, stderr) = text(&out);
        let all = format!("{stdout}{stderr}");
        assert_ne!(out.status.code(), Some(69), "{verb}: {all}");
        assert!(all.contains("classification.level:"), "{verb}: {all}");
        assert!(all.contains("acceptance:"), "{verb}: {all}");
    }
    Ok(())
}

#[test]
fn an_invalid_acceptance_entry_is_named_by_index() -> TestResult {
    let mut plan = draft();
    plan["level"] = json!(1);
    plan["classification"] = json!({"score": 2, "level": 1, "signals": []});
    plan["acceptance"] = json!([
        {"id": "A1", "description": "d", "command": "c", "expected": "exit 0"},
        {"id": "nope"}
    ]);
    let world = World::new("index", &plan)?;
    let out = world.run(&["check"])?;
    let (stdout, _) = text(&out);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(stdout.contains("schema: acceptance.1:"), "{stdout}");
    Ok(())
}
