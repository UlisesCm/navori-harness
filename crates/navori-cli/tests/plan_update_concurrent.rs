//! `navori plan update` against a workplan another writer changes between the first read and the
//! write (#2057): the JSON is read again under the state lock, so a concurrent edit stacks, and a
//! criterion that changed after its evidence was validated refuses the update.
//!
//! The interleaving is forced, not raced: evidence validation runs `git` between the read and the
//! write, and a `git` shim first on `PATH` rewrites the workplan when the tree is fingerprinted.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::os::unix::fs::PermissionsExt;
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

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid"])
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?} failed").into())
    }
}

fn workplan(command: &str, decisions: &Value) -> Value {
    json!({
        "feature": "demo",
        "level": 1,
        "classification": {"score": 2, "level": 1, "signals": []},
        "objective": "Close from Pi.",
        "acceptance": [{"id": "A1", "description": "d", "command": command, "expected": "exit0"}],
        "outOfScope": [],
        "files": [],
        "progress": {"A1": "pendiente"},
        "decisions": decisions,
    })
}

/// A Pi repo with one open criterion, a valid recorded run of it, and a `git` shim that puts
/// `concurrent` in place of the workplan while the binary validates the evidence.
struct World {
    root: PathBuf,
    repo: PathBuf,
    path: String,
}

impl World {
    fn new(name: &str, concurrent: &Value) -> Result<Self, Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!(
            "navori-plan-concurrent-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let root = {
            fs::create_dir_all(&root)?;
            fs::canonicalize(&root)?
        };
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(DIR))?;
        fs::create_dir_all(root.join("home"))?;
        git(&repo, &["init", "-q", "-b", "main"])?;
        fs::write(
            repo.join("navori.config.json"),
            r#"{"name":"pi","engines":["pi"],"preset":"custom"}"#,
        )?;
        let plan = repo.join(DIR).join("workplan_demo.json");
        fs::write(&plan, workplan(COMMAND, &json!([])).to_string())?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "x"])?;

        let env = process_env();
        let g = Git {
            runner: &RealRunner,
            env: &env,
            deadline: None,
        };
        let Fingerprint::Ok(tree) = fingerprint_tree(
            &g,
            &repo,
            FingerprintOptions {
                stage_path: None,
                legacy: false,
            },
        ) else {
            return Err("fingerprint failed".into());
        };
        let here = repo.to_string_lossy().into_owned();
        let line = json!({
            "ts": "2026-10-09T10:00:00Z",
            "feature": "demo",
            "id": "A1",
            "command": COMMAND,
            "tree": here,
            "cwd": here,
            "head": read_head(&g, &repo),
            "worktreeTree": tree,
            "dirty": true,
            "sessionId": "pi-session-1",
        });
        fs::write(
            repo.join(DIR).join("workplan_demo.evidence.jsonl"),
            format!("{line}\n"),
        )?;

        // The other writer: the tree fingerprint's `git ls-files` runs once the criterion was
        // matched with its recorded run, so the swap lands after validation read the workplan.
        // Every call runs the real git.
        let shim = root.join("shim");
        fs::create_dir_all(&shim)?;
        let replacement = root.join("concurrent.json");
        fs::write(&replacement, concurrent.to_string())?;
        let real_path = std::env::var("PATH")?;
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *' ls-files '*)\n  if [ ! -e '{mark}' ]; then\n    : > '{mark}'\n    cp '{from}' '{to}'\n  fi ;;\nesac\nPATH='{real_path}' exec git \"$@\"\n",
            mark = root.join("swapped").display(),
            from = replacement.display(),
            to = plan.display(),
        );
        fs::write(shim.join("git"), script)?;
        fs::set_permissions(shim.join("git"), fs::Permissions::from_mode(0o755))?;
        let path = format!("{}:{real_path}", shim.display());
        Ok(Self { root, repo, path })
    }

    /// `plan update demo --progress A1=cumplido` from an identified Pi session.
    fn update(&self) -> std::io::Result<Output> {
        Command::new(BIN)
            .args(["plan", "update", "demo", "--progress", "A1=cumplido"])
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", &self.path)
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .env("PI_SESSION_ID", "pi-session-1")
            .stdin(Stdio::null())
            .output()
    }

    fn written(&self) -> Result<Value, Box<dyn Error>> {
        let text = fs::read_to_string(self.repo.join(DIR).join("workplan_demo.json"))?;
        Ok(serde_json::from_str(&text)?)
    }

    fn swapped(&self) -> bool {
        self.root.join("swapped").exists()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_concurrent_edit_that_keeps_the_criterion_is_stacked_not_overwritten() -> TestResult {
    let decision = json!([{"text": "added meanwhile", "date": "2026-10-09"}]);
    let world = World::new("stack", &workplan(COMMAND, &decision))?;
    let out = world.update()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        world.swapped(),
        "the shim never ran: the case proves nothing"
    );
    let plan = world.written()?;
    assert_eq!(plan["progress"]["A1"], "cumplido");
    assert_eq!(plan["evidence"]["A1"]["kind"], "recorded");
    assert_eq!(plan["decisions"], decision);
    Ok(())
}

#[test]
fn a_criterion_changed_after_validation_refuses_the_update_and_writes_nothing() -> TestResult {
    let other = workplan("bun run something-else", &json!([]));
    let world = World::new("changed", &other)?;
    let out = world.update()?;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        world.swapped(),
        "the shim never ran: the case proves nothing"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "ERROR: criterion changed concurrently; rerun\n"
    );
    assert_eq!(out.stdout, b"");
    // The other writer's workplan is intact: still open, with its own command.
    assert_eq!(world.written()?, other);
    assert!(
        !world.repo.join(DIR).join(".plan-update.lock").exists(),
        "the lock outlived the refusal"
    );
    Ok(())
}
