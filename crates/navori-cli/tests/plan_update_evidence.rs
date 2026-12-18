//! `navori plan update --progress A1=cumplido` from an identified session (Claude child, Pi or
//! Codex): the host-recorded run is compared with the criterion (`evidenceRequired` +
//! `validateEvidence`). The scenarios mirror the Pi first-class receipts suite; the runs are the
//! built binary under a clean environment, never the TS CLI.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use navori_core::plan::evidence::{
    Fingerprint, FingerprintOptions, Git, fingerprint_tree, process_env, read_head,
};
use navori_core::process::RealRunner;
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
const DIR: &str = ".navori/state/handoffs";
const COMMAND: &str = "bun run --cwd packages/cli test first-class";

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "plan-update-evidence-{name}-{}",
        std::process::id()
    ));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(fs::canonicalize(dir)?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

/// A committed checkout with the workplan `demo` (criterion A1) and a config declaring `engines`.
struct World {
    root: PathBuf,
    repo: PathBuf,
    home: PathBuf,
}

impl World {
    fn new(name: &str, engines: &str) -> Result<Self, Box<dyn Error>> {
        let root = scratch(name)?;
        let repo = root.join("repo");
        let home = root.join("home");
        fs::create_dir_all(repo.join(DIR))?;
        fs::create_dir_all(&home)?;
        git(&repo, &["init", "-q", "-b", "main"])?;
        fs::write(
            repo.join("navori.config.json"),
            format!(r#"{{"name":"pi","engines":{engines},"preset":"custom"}}"#),
        )?;
        let plan = json!({
            "feature": "demo",
            "level": 1,
            "classification": {"score": 2, "level": 1, "signals": []},
            "objective": "Close from Pi.",
            "acceptance": [{"id": "A1", "description": "d", "command": COMMAND, "expected": "exit0"}],
            "outOfScope": [],
            "files": [],
            "progress": {"A1": "pendiente"},
            "decisions": [],
        });
        fs::write(repo.join(DIR).join("workplan_demo.json"), plan.to_string())?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "x"])?;
        Ok(Self { root, repo, home })
    }

    fn plan_path(&self) -> PathBuf {
        self.repo.join(DIR).join("workplan_demo.json")
    }

    fn plan_bytes(&self) -> Result<String, Box<dyn Error>> {
        Ok(fs::read_to_string(self.plan_path())?)
    }

    /// Records one run of `COMMAND`, as the host does; `overrides` replaces fields of the line.
    fn record_run(&self, overrides: Value) -> TestResult {
        let env = process_env();
        let g = Git {
            runner: &RealRunner,
            env: &env,
            deadline: None,
        };
        let Fingerprint::Ok(tree) = fingerprint_tree(
            &g,
            &self.repo,
            FingerprintOptions {
                stage_path: None,
                legacy: false,
            },
        ) else {
            return Err("fingerprint failed".into());
        };
        let here = self.repo.to_string_lossy().into_owned();
        let mut line = json!({
            "ts": "2026-10-09T10:00:00Z",
            "feature": "demo",
            "id": "A1",
            "command": COMMAND,
            "tree": here,
            "cwd": here,
            "head": read_head(&g, &self.repo),
            "worktreeTree": tree,
            "dirty": true,
            "sessionId": "pi-session-1",
        });
        if let (Some(line), Value::Object(extra)) = (line.as_object_mut(), overrides) {
            line.extend(extra);
        }
        fs::write(
            self.repo.join(DIR).join("workplan_demo.evidence.jsonl"),
            format!("{line}\n"),
        )?;
        Ok(())
    }

    /// `plan update demo --progress A1=cumplido --json` under a clean environment plus `env`.
    fn update(&self, env: &[(&str, &str)]) -> std::io::Result<Output> {
        let mut command = Command::new(BIN);
        command
            .args([
                "plan",
                "update",
                "demo",
                "--progress",
                "A1=cumplido",
                "--json",
            ])
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null());
        for (key, value) in env {
            command.env(key, value);
        }
        command.output()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const PI: &[(&str, &str)] = &[("PI_SESSION_ID", "pi-session-1")];

fn written(world: &World) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&world.plan_bytes()?)?)
}

#[test]
fn a_valid_recorded_run_closes_the_criterion_with_recorded_evidence() -> TestResult {
    let world = World::new("valid", r#"["pi"]"#)?;
    world.record_run(json!({}))?;
    let out = world.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let plan = written(&world)?;
    assert_eq!(plan["progress"]["A1"], "cumplido");
    assert_eq!(plan["evidence"]["A1"]["kind"], "recorded");
    assert_eq!(plan["evidence"]["A1"]["command"], COMMAND);
    Ok(())
}

#[test]
fn a_run_in_another_checkout_is_named_with_the_command_to_go_on() -> TestResult {
    let world = World::new("other-checkout", r#"["pi"]"#)?;
    let linked = world.root.join("linked");
    git(
        &world.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            linked.to_str().ok_or("utf8")?,
        ],
    )?;
    let linked = fs::canonicalize(&linked)?;
    // #1625: the linked worktree has no acceptance index, so a run there records nothing.
    let out = world.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no run recorded"), "{stderr}");
    assert!(
        stderr.contains("no acceptance index for demo")
            && stderr.contains(&linked.display().to_string())
            && stderr.contains("navori plan render demo --cwd"),
        "{stderr}"
    );
    // A run recorded in the linked worktree is named, with the update to run there.
    let line = json!({"ts": "2026-10-09T10:00:00Z", "feature": "demo", "id": "A1",
        "command": COMMAND, "tree": linked, "cwd": linked, "head": "x", "worktreeTree": "x",
        "dirty": true, "sessionId": "pi-session-1"});
    fs::write(
        linked.join(DIR).join("workplan_demo.evidence.jsonl"),
        format!("{line}\n"),
    )?;
    let out = world.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "navori plan update demo --progress A1=cumplido --cwd {}",
            linked.display()
        )),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn a_missing_foreign_or_stale_run_is_rejected_with_the_reason_and_writes_nothing() -> TestResult {
    let world = World::new("rejected", r#"["pi"]"#)?;
    let other = World::new("rejected-other", r#"["pi"]"#)?;
    let other_dir = other.repo.to_string_lossy().into_owned();
    let before = world.plan_bytes()?;
    type Arrange<'a> = Option<Value>;
    let cases: [(&str, Arrange<'_>); 4] = [
        ("no run recorded", None),
        (
            "recorded for a different command",
            Some(json!({"command": "something else"})),
        ),
        ("tree changed", Some(json!({"head": "deadbeef"}))),
        (
            "not this feature's checkout",
            Some(json!({"tree": other_dir, "cwd": other_dir})),
        ),
    ];
    for (why, arrange) in cases {
        if let Some(overrides) = arrange {
            world.record_run(overrides)?;
        }
        let out = world.update(PI)?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{why}: {stderr}");
        assert!(stderr.contains(why), "{why}: {stderr}");
        assert_eq!(before, world.plan_bytes()?, "{why}: nothing is written");
    }
    Ok(())
}

#[test]
fn a_tree_edited_after_a_valid_run_is_rejected_as_changed() -> TestResult {
    let world = World::new("stale", r#"["pi"]"#)?;
    let before = world.plan_bytes()?;
    world.record_run(json!({}))?;
    fs::write(world.repo.join("edited.txt"), "after the run\n")?;
    let out = world.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("tree changed since the run"), "{stderr}");
    assert_eq!(before, world.plan_bytes()?);
    Ok(())
}

#[test]
fn a_session_whose_engine_is_not_declared_is_not_held_to_evidence() -> TestResult {
    // A Pi session of a repo that does not render pi.
    let claude = World::new("not-declared", r#"["claude"]"#)?;
    let out = claude.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("WARNING: A1 marked cumplido without evidence"));
    assert_eq!(written(&claude)?["evidence"]["A1"]["kind"], "unevidenced");
    // A Claude child session keeps its own branch: the stray Pi id does not make it a Pi one.
    let pi = World::new("claude-priority", r#"["pi"]"#)?;
    let out = pi.update(&[("CLAUDE_CODE_CHILD_SESSION", "1"), PI[0]])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert_eq!(written(&pi)?["evidence"]["A1"]["kind"], "unevidenced");
    Ok(())
}

#[test]
fn a_human_terminal_stays_unevidenced() -> TestResult {
    let world = World::new("human", r#"["pi"]"#)?;
    let out = world.update(&[])?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(written(&world)?["evidence"]["A1"]["kind"], "unevidenced");
    Ok(())
}

#[test]
fn an_unreadable_config_in_an_identified_session_fails_closed() -> TestResult {
    let world = World::new("bad-config", r#"["pi"]"#)?;
    fs::write(world.repo.join("navori.config.json"), "{not json")?;
    let before = world.plan_bytes()?;
    let out = world.update(PI)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no valid evidence"), "{stderr}");
    assert_eq!(before, world.plan_bytes()?);
    Ok(())
}

#[test]
fn a_rejection_in_json_mode_names_the_criterion_and_its_reason() -> TestResult {
    let world = World::new("json", r#"["pi"]"#)?;
    let out = world.update(PI)?;
    assert_eq!(out.status.code(), Some(1));
    let line: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(line["updated"], false);
    assert_eq!(line["id"], "A1");
    assert_eq!(
        line["error"]["what"],
        "A1 not marked cumplido — no valid evidence"
    );
    assert_eq!(line["error"]["command"], COMMAND);
    assert!(line["error"]["why"].as_str().is_some_and(|w| !w.is_empty()));
    assert!(line["error"]["fix"].as_str().is_some_and(|w| !w.is_empty()));
    assert_eq!(line["error"].as_object().map(|o| o.len()), Some(4));
    Ok(())
}
