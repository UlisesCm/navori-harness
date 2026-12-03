//! Acceptance script of spec 0070 on the built `navori-rust` (A5, skeleton from M5a): the gate and
//! receipt commands run with the environment cleared and a `PATH` of `git`, `bun` and a `gh` stub
//! only, so any delegation to the TS (which needs `node`) fails the run.
//!
//! Steps 1-3 and 10 (the gate) are written here. Steps 4-9 (`receipt review`, `sign`/`check`,
//! `gate`, `ci` with a recorded and a failing `gh`) are still to write.
//!
//! The tests are `#[ignore]`d until M5b: the binary delegates `gate fast|full` and `receipt` to
//! the TS until `crates/ported.json` selects them. Run them with `--include-ignored` after the
//! manifest change, on a binary built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN`
//! overrides the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PACKAGE: &str = r#"{"scripts":{"ok":"echo hello","bad":"exit 3"}}"#;

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// The directory of `tool` found on the caller's `PATH`.
fn tool_dir(tool: &str) -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH");
    std::env::split_paths(&path)
        .find(|dir| dir.join(tool).is_file())
        .unwrap_or_else(|| panic!("{tool} not on PATH"))
}

/// A world: a git checkout with a gate config, a `HOME`, and a `bin` with `git`, `bun` and `gh`.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str, full: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("navori-accept-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["repo", "home", "bin", "tmp"] {
            fs::create_dir_all(root.join(dir)).expect("mkdir");
        }
        for tool in ["git", "bun"] {
            symlink(tool_dir(tool).join(tool), root.join("bin").join(tool)).expect("symlink");
        }
        fs::write(root.join("bin/gh"), "#!/bin/sh\nexit 1\n").expect("gh stub");
        let _ = Command::new("chmod")
            .arg("755")
            .arg(root.join("bin/gh"))
            .status();
        let repo = root.join("repo");
        // The schema needs both commands to be strings; blank is how "not set" looks.
        let gate = serde_json::json!({ "fast": "bun run ok", "full": full });
        let config = serde_json::json!({
            "name": "accept", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
            "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
            "commits": "conventional-es", "packageManager": "bun", "qualityGate": gate,
        });
        fs::write(repo.join("navori.config.json"), config.to_string()).expect("config");
        fs::write(repo.join("package.json"), PACKAGE).expect("package");
        fs::write(repo.join("bun.lock"), "lock\n").expect("lock");
        let git = |args: &[&str]| {
            let status = Command::new(root.join("bin/git"))
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(&repo)
                .status()
                .expect("git runs");
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "x"]);
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        fs::canonicalize(self.root.join("repo")).expect("repo")
    }

    /// `navori-rust <args>` with the cleared environment and no `node`.
    fn run(&self, args: &[&str]) -> Output {
        Command::new(binary())
            .args(args)
            .env_clear()
            .env("PATH", self.root.join("bin"))
            .env("HOME", self.root.join("home"))
            .env("TMPDIR", self.root.join("tmp"))
            .current_dir(self.repo())
            .output()
            .expect("navori-rust runs")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Steps 1 and 2: a green run leaves the log and reuses the green; `--force` runs again.
#[test]
#[ignore = "runs after M5b, when crates/ported.json selects gate fast"]
fn steps_1_and_2_a_green_gate_is_recorded_reused_and_forced() {
    let world = World::new("green", "bun run ok");
    let first = world.run(&["gate", "fast"]);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stderr));
    assert!(text(&first.stdout).contains("navori gate fast: exit 0"));
    let logs = fs::read_dir(world.repo().join(".navori/state/gate")).expect("state dir");
    assert!(
        logs.flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".log"))
    );
    let again = world.run(&["gate", "fast"]);
    assert!(
        text(&again.stdout).contains("PASS (cached"),
        "{}",
        text(&again.stdout)
    );
    let forced = world.run(&["gate", "fast", "--force"]);
    assert!(
        !text(&forced.stdout).contains("cached"),
        "{}",
        text(&forced.stdout)
    );
}

/// Step 3: a red `gate full` keeps the exit code of the failing step and names the log.
#[test]
#[ignore = "runs after M5b, when crates/ported.json selects gate full"]
fn step_3_a_red_full_gate_reports_the_failure() {
    let world = World::new("red", "bun run bad");
    let out = world.run(&["gate", "full"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("log .navori/state/gate/full-"));
}

/// Step 10: without `qualityGate.full` the TS refuses with exit 2.
#[test]
#[ignore = "runs after M5b, when crates/ported.json selects gate full"]
fn step_10_a_missing_full_gate_is_the_ts_refusal() {
    let world = World::new("missing", "   ");
    let out = world.run(&["gate", "full"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("qualityGate.full is not set in navori.config.json"));
}
