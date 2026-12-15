//! `plan classify` names who approves the result (#2091): a level 2 reached by score alone goes to
//! the coordinator, a level 2 forced by a hard floor goes to the user and names the floor(s).
//! Levels 0 and 1 print no `Approval:` line; `--json` carries `approval` and `floors` on every
//! result.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

/// Nine non-trivial files over four root dirs: score 4 + 2, plus 3 with `--critical-area`.
const MANY_FILES: &str =
    "src/a.ts,src/b.ts,lib/c.ts,lib/d.ts,pkg/e.ts,pkg/f.ts,pkg/g.ts,pkg/h.ts,app/i.ts";

/// A throwaway repo to run `plan classify` in.
struct World {
    root: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("plan-approval-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let repo = root.join("repo");
        fs::create_dir_all(&repo)?;
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()?;
        assert!(init.success(), "git init failed");
        fs::write(
            repo.join("navori.config.json"),
            r#"{"name":"demo","engines":["claude"],"preset":"custom"}"#,
        )?;
        Ok(Self { root, repo })
    }

    /// `plan classify demo <args>`: the exit code and stdout.
    fn classify(&self, args: &[&str]) -> Result<(Option<i32>, String), Box<dyn Error>> {
        let out = Command::new(BIN)
            .args(["plan", "classify", "demo"])
            .args(args)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()?;
        Ok((
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ))
    }

    fn json(&self, args: &[&str]) -> Result<Value, Box<dyn Error>> {
        let mut all = args.to_vec();
        all.push("--json");
        let (code, stdout) = self.classify(&all)?;
        assert_eq!(code, Some(0), "{stdout}");
        Ok(serde_json::from_str(&stdout)?)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
// Divergence: classify-approval
fn score_only_level_two_is_approved_by_the_coordinator() -> TestResult {
    let world = World::new("score")?;
    let args = ["--files", MANY_FILES, "--critical-area"];
    let (code, stdout) = world.classify(&args)?;
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("Level: 2"), "{stdout}");
    assert!(
        stdout.contains("Signals: ") && !stdout.contains("floor:"),
        "{stdout}"
    );
    let last = stdout.lines().last().unwrap_or_default();
    assert_eq!(last, "Approval: coordinator (level 2 by score)", "{stdout}");
    let json = world.json(&args)?;
    assert_eq!(json["level"], 2);
    assert_eq!(json["approval"], "coordinator");
    assert_eq!(json["floors"], serde_json::json!([]));
    Ok(())
}

#[test]
// Divergence: classify-approval
fn floor_level_two_is_approved_by_the_user_and_names_the_floors() -> TestResult {
    let world = World::new("floor")?;
    let args = ["--files", "src/a.ts", "--shared-contract", "--multi-repo"];
    let (code, stdout) = world.classify(&args)?;
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("Level: 2"), "{stdout}");
    let last = stdout.lines().last().unwrap_or_default();
    assert_eq!(last, "Approval: user (floor: multi-repo, shared-contract)");
    let json = world.json(&args)?;
    assert_eq!(json["level"], 2);
    assert_eq!(json["approval"], "user");
    assert_eq!(
        json["floors"],
        serde_json::json!(["multi-repo", "shared-contract"])
    );
    Ok(())
}

#[test]
fn level_one_prints_no_approval_line_but_json_labels_the_coordinator() -> TestResult {
    let world = World::new("level1")?;
    let args = ["--files", "src/a.ts,lib/b.ts"];
    let (code, stdout) = world.classify(&args)?;
    assert_eq!(code, Some(0), "{stdout}");
    assert!(stdout.contains("Level: 1"), "{stdout}");
    assert!(!stdout.contains("Approval:"), "{stdout}");
    let json = world.json(&args)?;
    assert_eq!(json["level"], 1);
    assert_eq!(json["approval"], "coordinator");
    assert_eq!(json["floors"], serde_json::json!([]));
    Ok(())
}
