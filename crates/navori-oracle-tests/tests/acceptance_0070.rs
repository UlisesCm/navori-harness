//! Acceptance script of spec 0070 on the built `navori-rust` (A5, skeleton from M5a): the gate and
//! receipt commands run with the environment cleared and a `PATH` of `git`, `bun` and a `gh` stub
//! only, so any delegation to the TS (which needs `node`) fails the run.
//!
//! All ten steps of the script are written here: 1-3 and 10 (the gate), 4-5 (`receipt review`
//! begin and seal around a `gate full` bound to the review), 6 (`sign`/`check` with drift),
//! 7 (`receipt gate` for a level-1 plan) and 8-9 (`receipt ci` with a recorded `gh` and with a
//! failing one). The test PR of step 8 is a `gh` stub that answers what the real one answers for
//! a green run on HEAD; the origin is a local bare repository, so `receipt ci` fetches for real.
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN`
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
        let ci = serde_json::json!({ "workflow": "ci.yml", "jobs": ["test"], "untrustedPaths": [],
            "hookPaths": [], "hooksCommand": "bun run ok" });
        let gate = serde_json::json!({ "fast": "bun run ok", "full": full, "ci": ci });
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

const HANDOFFS: &str = ".navori/state/handoffs";

impl World {
    /// `git` of the world (`bin/git`), in the repo.
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new(self.root.join("bin/git"))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.repo())
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
        text(&out.stdout).trim().to_owned()
    }

    /// The receipt flow's start: a local bare `origin` with `main`, and a branch `feat` with one
    /// committed change over it and an empty handoffs directory.
    fn feature_branch(&self) {
        // As in any navori repo, the state directory is ignored: `git status` would otherwise
        // list `.navori/` as untracked and `receipt ci` refuses a tree that is not clean.
        fs::write(self.repo().join(".gitignore"), ".navori/state/\n").expect("gitignore");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "chore: ignore state"]);
        let origin = self.root.join("origin.git");
        let status = Command::new(self.root.join("bin/git"))
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&origin)
            .status()
            .expect("git runs");
        assert!(status.success());
        self.git(&["remote", "add", "origin", &origin.to_string_lossy()]);
        self.git(&["push", "-q", "origin", "main"]);
        self.git(&["fetch", "-q", "origin"]);
        self.git(&["checkout", "-q", "-b", "feat"]);
        fs::create_dir_all(self.repo().join("src")).expect("mkdir");
        fs::write(self.repo().join("src/a.ts"), "export const a = 1;\n").expect("write");
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "feat: a"]);
        fs::create_dir_all(self.repo().join(HANDOFFS)).expect("handoffs");
    }

    /// Replaces the `gh` stub with a script that answers the three calls of `receipt ci` as a
    /// green run on `head`.
    fn recorded_gh(&self, head: &str) {
        let view =
            format!(r#"{{"headRefOid":"{head}","isCrossRepository":false,"baseRefName":"main"}}"#);
        let runs = format!(
            r#"{{"workflow_runs":[{{"id":100,"run_attempt":1,"status":"completed","conclusion":"success","head_sha":"{head}"}}]}}"#
        );
        let jobs = r#"{"jobs":[{"name":"test","conclusion":"success"}]}"#;
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n\
             *'pr view'*) printf '%s' '{view}';;\n\
             *'workflows/ci.yml/runs?head_sha='*) printf '%s' '{runs}';;\n\
             *'runs/100/attempts/1/jobs'*) printf '%s' '{jobs}';;\n\
             *) exit 1;;\nesac\n"
        );
        let path = self.root.join("bin/gh");
        fs::write(&path, script).expect("gh stub");
        let _ = Command::new("chmod").arg("755").arg(path).status();
    }
}

/// The nonce `receipt review begin` prints (`OK: begin nonce=<uuid>`).
fn nonce_of(stdout: &str) -> String {
    stdout
        .trim()
        .strip_prefix("OK: begin nonce=")
        .unwrap_or_else(|| panic!("begin output: {stdout}"))
        .to_owned()
}

/// Steps 4 and 5: `review begin`, a sidecar, a `gate full` bound to that review, and `seal`.
#[test]
fn steps_4_and_5_a_review_is_begun_bound_to_a_gate_run_and_sealed() {
    let world = World::new("review", "bun run ok");
    world.feature_branch();
    let begun = world.run(&["receipt", "review", "begin", "feat", "--target", "main"]);
    assert_eq!(begun.status.code(), Some(0), "{}", text(&begun.stderr));
    let nonce = nonce_of(&text(&begun.stdout));
    let sidecar = serde_json::json!({ "feature": "feat", "verdict": "APPROVED", "findings": [] });
    fs::write(
        world.repo().join(HANDOFFS).join("review_feat.json"),
        sidecar.to_string(),
    )
    .expect("sidecar");
    let bound = world.run(&[
        "gate",
        "full",
        "--review-feature",
        "feat",
        "--review-nonce",
        &nonce,
        "--target",
        "main",
    ]);
    assert_eq!(bound.status.code(), Some(0), "{}", text(&bound.stderr));
    assert!(
        text(&bound.stdout).contains("navori gate full: exit 0"),
        "{}",
        text(&bound.stdout)
    );
    let sealed = world.run(&[
        "receipt", "review", "seal", "feat", "--nonce", &nonce, "--target", "main",
    ]);
    assert_eq!(sealed.status.code(), Some(0), "{}", text(&sealed.stderr));
    assert_eq!(text(&sealed.stdout), "OK: sealed (validated)\n");
    let written = fs::read_to_string(world.repo().join(HANDOFFS).join("review_feat.json"))
        .expect("sealed sidecar");
    assert!(written.contains("\"evidence\""), "{written}");
    // A nonce that no `begin` printed is not a review the run can be bound to.
    let wrong = world.run(&[
        "gate",
        "full",
        "--review-feature",
        "feat",
        "--review-nonce",
        "00000000-0000-4000-8000-000000000000",
        "--target",
        "main",
    ]);
    assert_ne!(wrong.status.code(), Some(0));
}

/// Step 6: `sign` writes the receipt, `check` is green, and an edit to a covered file is drift.
#[test]
fn step_6_a_receipt_is_signed_checked_and_reports_drift() {
    let world = World::new("receipt", "bun run ok");
    world.feature_branch();
    // A full sign needs a green full gate on these bytes (#2110).
    let gated = world.run(&["gate", "full"]);
    assert_eq!(gated.status.code(), Some(0), "{}", text(&gated.stderr));
    let signed = world.run(&["receipt", "sign", "--feature", "feat", "--target", "main"]);
    assert_eq!(signed.status.code(), Some(0), "{}", text(&signed.stderr));
    assert!(world.repo().join(HANDOFFS).join("receipt.txt").is_file());
    let checked = world.run(&["receipt", "check", "--feature", "feat", "--target", "main"]);
    assert_eq!(checked.status.code(), Some(0), "{}", text(&checked.stdout));
    fs::write(world.repo().join("src/a.ts"), "export const a = 2;\n").expect("edit");
    let drift = world.run(&["receipt", "check", "--feature", "feat", "--target", "main"]);
    assert_ne!(drift.status.code(), Some(0));
    let report = text(&drift.stdout);
    assert!(
        report.contains("DRIFT") && report.contains("src/a.ts"),
        "{report}"
    );
}

/// Step 7: `receipt gate` decides from the workplan of a level-1 plan.
#[test]
fn step_7_the_gate_decision_of_a_level_one_plan() {
    let world = World::new("decision", "bun run ok");
    world.feature_branch();
    let plan = serde_json::json!({ "feature": "feat", "level": 1,
        "classification": { "score": 0, "level": 0, "signals": [] }, "objective": "o",
        "acceptance": [
            { "id": "A1", "description": "d", "command": "bun run ok", "expected": "exit 0" },
            { "id": "A2", "description": "d", "command": "bun run ok", "expected": "exit 0" }],
        "files": [{ "path": "src/a.ts", "new": false }],
        "phases": [{ "name": "P1", "acceptance": ["A1"] }, { "name": "P2", "acceptance": ["A2"] }],
        "progress": { "A1": "cumplido" } });
    fs::write(
        world.repo().join(HANDOFFS).join("workplan_feat.json"),
        plan.to_string(),
    )
    .expect("plan");
    let decided = world.run(&["receipt", "gate", "--feature", "feat"]);
    assert_eq!(decided.status.code(), Some(0), "{}", text(&decided.stderr));
    // P1 is done and P2 still has A2 pending: the TS decides the scoped gate.
    assert_eq!(text(&decided.stdout), "scoped (pending-later-work)\n");
    let as_json = world.run(&["receipt", "gate", "--feature", "feat", "--json"]);
    assert!(text(&as_json.stdout).starts_with("{\"gateKind\":"));
}

/// Steps 8 and 9: `receipt ci` answers `ok` over a recorded green run, and the TS error shape
/// (`no-evidence`, exit 2, nothing marked ready) when `gh` fails.
#[test]
fn steps_8_and_9_receipt_ci_with_a_recorded_gh_and_with_gh_failing() {
    let world = World::new("ci", "bun run ok");
    world.feature_branch();
    let signed = world.run(&[
        "receipt",
        "sign",
        "--feature",
        "feat",
        "--target",
        "main",
        "--gate-ran",
        "ci",
    ]);
    assert_eq!(signed.status.code(), Some(0), "{}", text(&signed.stderr));
    let head = world.git(&["rev-parse", "HEAD"]);
    world.recorded_gh(&head);
    let args = [
        "receipt",
        "ci",
        "--feature",
        "feat",
        "--target",
        "main",
        "--pr",
        "7",
        "--wait",
        "0",
    ];
    let green = world.run(&args);
    assert_eq!(green.status.code(), Some(0), "{}", text(&green.stdout));
    assert_eq!(
        text(&green.stdout),
        format!("ok: CI run 100 attempt 1 is green on {head}\n")
    );
    let as_json = world.run(&[&args[..], &["--json"]].concat());
    assert!(
        text(&as_json.stdout).starts_with("{\"status\":\"ok\",\"reason\":"),
        "{}",
        text(&as_json.stdout)
    );
    // Step 9: no network, `gh` fails.
    fs::write(world.root.join("bin/gh"), "#!/bin/sh\nexit 1\n").expect("gh stub");
    let offline = world.run(&args);
    assert_eq!(offline.status.code(), Some(2), "{}", text(&offline.stdout));
    assert_eq!(
        text(&offline.stdout),
        "no-evidence: gh unavailable or failed: exit 1\n"
    );
}

/// Steps 1 and 2: a green run leaves the log and reuses the green; `--force` runs again.
#[test]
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
fn step_3_a_red_full_gate_reports_the_failure() {
    let world = World::new("red", "bun run bad");
    let out = world.run(&["gate", "full"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("log .navori/state/gate/full-"));
}

/// Step 10: without `qualityGate.full` the TS refuses with exit 2.
#[test]
fn step_10_a_missing_full_gate_is_the_ts_refusal() {
    let world = World::new("missing", "   ");
    let out = world.run(&["gate", "full"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("qualityGate.full is not set in navori.config.json"));
}

/// What a refused `receipt sign` printed, stdout and stderr together.
fn refusal(out: &Output) -> String {
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

/// #2110, #2108: `receipt sign` (flagless or `--gate-ran full`) refuses after a red full gate, and
/// nothing is written.
// Divergence: receipt-sign-requires-green-full
#[test]
fn step_3b_a_red_full_gate_blocks_the_full_sign() {
    let world = World::new("red-sign", "bun run bad");
    world.feature_branch();
    let red = world.run(&["gate", "full"]);
    assert_eq!(red.status.code(), Some(3));
    for extra in [&[][..], &["--gate-ran", "full"][..]] {
        let args = [
            &["receipt", "sign", "--feature", "feat", "--target", "main"][..],
            extra,
        ]
        .concat();
        let signed = world.run(&args);
        assert_eq!(signed.status.code(), Some(1), "{}", refusal(&signed));
        let report = refusal(&signed);
        assert!(
            report.contains(
                "the last full gate on these bytes exited 3 (log .navori/state/gate/full-"
            ),
            "{report}"
        );
    }
    assert!(!world.repo().join(HANDOFFS).join("receipt.txt").exists());
}

/// #2110: no full run in this checkout, then a green one, then an edit after it.
#[test]
fn step_6b_a_full_sign_needs_a_green_full_gate_on_the_same_bytes() {
    let world = World::new("sign-evidence", "bun run ok");
    world.feature_branch();
    let sign = || world.run(&["receipt", "sign", "--feature", "feat", "--target", "main"]);
    let missing = sign();
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        refusal(&missing).contains("no full gate ran in this checkout"),
        "{}",
        refusal(&missing)
    );
    assert_eq!(world.run(&["gate", "full"]).status.code(), Some(0));
    let ok = sign();
    assert_eq!(ok.status.code(), Some(0), "{}", refusal(&ok));
    fs::write(world.repo().join("src/a.ts"), "export const a = 3;\n").expect("edit");
    let other = sign();
    assert_eq!(other.status.code(), Some(1));
    assert!(
        refusal(&other).contains("the last full gate ran on other bytes"),
        "{}",
        refusal(&other)
    );
}

/// #2110: a branch that rewrites its own `qualityGate.full` cannot sign a full receipt.
#[test]
fn step_6c_a_branch_cannot_sign_with_its_own_gate() {
    let world = World::new("sign-gate", "bun run ok");
    world.feature_branch();
    let config = fs::read_to_string(world.repo().join("navori.config.json"))
        .expect("config")
        .replacen("\"full\":\"bun run ok\"", "\"full\":\"bun run bad\"", 1);
    fs::write(world.repo().join("navori.config.json"), config).expect("config");
    world.git(&["commit", "-q", "-am", "chore: own gate"]);
    let signed = world.run(&["receipt", "sign", "--feature", "feat", "--target", "main"]);
    assert_eq!(signed.status.code(), Some(1), "{}", refusal(&signed));
    assert!(
        refusal(&signed).contains("this branch changes qualityGate.full"),
        "{}",
        refusal(&signed)
    );
}
