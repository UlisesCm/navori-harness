//! SIGINT and SIGTERM sent to navori alone while a gate step runs (spec 0070 A1): the TS
//! (`navori gate fast` under Node) and `run_gate` must both forward the signal to the step's
//! process group, print the `killed by <NAME>` verdict and exit `128 + n`, long before the step
//! would have finished on its own.
//!
//! The Rust side runs in a re-executed copy of this test binary (`NAVORI_SIGNAL_RUNNER`), so a
//! real process receives a real signal without needing the manifest flip of M5b. The TS side is
//! the frozen TS of the pin (the checkout has no TS CLI of its own).
#![allow(clippy::expect_used, reason = "test assertions")]

#[allow(
    dead_code,
    reason = "shared module: this binary uses only the frozen root"
)]
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use navori_core::gate::run::{GateKind, GateOutcome, GateRun, run_gate};
use navori_core::lockfile::LockOptions;
use navori_core::plan::evidence::process_env;

const STATE: &str = ".navori/state/gate";
const RUNNER_ENV: &str = "NAVORI_SIGNAL_RUNNER";
/// `bun run slow` is `sleep 8`: it outlives every assertion window unless the signal reaches it.
const STEP: &str = "bun run slow";

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn checkout(tag: &str) -> Repo {
    let dir = std::env::temp_dir().join(format!("navori-sig-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    let dir = fs::canonicalize(&dir).expect("canonical");
    let config = serde_json::json!({
        "name": "sig", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun",
        "qualityGate": { "fast": STEP, "full": STEP },
    });
    fs::write(dir.join("navori.config.json"), config.to_string()).expect("config");
    fs::write(dir.join("a.txt"), "a\n").expect("write");
    fs::write(
        dir.join("package.json"),
        r#"{"scripts":{"slow":"echo step-started && sleep 8"}}"#,
    )
    .expect("package");
    fs::write(dir.join("bun.lock"), "lock\n").expect("lock");
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }
    Repo(dir)
}

/// Not a test: the Rust side of the comparison, only when re-executed with the repo in the env.
#[test]
fn rust_runner() {
    let Some(repo) = std::env::var_os(RUNNER_ENV) else {
        return;
    };
    let repo = PathBuf::from(repo);
    let env = process_env();
    let request = GateRun {
        kind: GateKind::Fast,
        force: true,
        cwd: &repo,
        process_cwd: &repo,
        env: &env,
        now_millis: None,
        lock: LockOptions::default(),
    };
    let GateOutcome::Done(done) = run_gate(&request) else {
        std::process::exit(99);
    };
    println!("\n{}", done.stdout);
    std::process::exit(done.exit_code);
}

struct Finished {
    code: Option<i32>,
    stdout: String,
    elapsed: Duration,
}

/// Whether a gate log under `state` holds the step's `step-started` marker.
fn step_started(state: &Path) -> bool {
    fs::read_dir(state).is_ok_and(|dir| {
        dir.flatten().any(|entry| {
            fs::read_to_string(entry.path()).is_ok_and(|log| log.contains("step-started\n"))
        })
    })
}

/// Runs `command`, waits until the step is running, signals the process alone and collects how
/// it ended.
fn signalled(mut command: Command, repo: &Path, signal: &str) -> Finished {
    let started = Instant::now();
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .expect("spawn");
    let pid = child.id();
    let deadline = Instant::now() + Duration::from_secs(20);
    // The step echoes its marker into the gate log right before `sleep 8`: signal only then, so
    // a loaded machine cannot make the signal arrive before the step exists.
    while !step_started(&repo.join(STATE)) {
        assert!(Instant::now() < deadline, "the step never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let sent = Command::new("kill")
        .args(["-s", signal, &pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success());
    let output = child.wait_with_output().expect("wait");
    Finished {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        elapsed: started.elapsed(),
    }
}

/// The verdict with the log's timestamp removed (`.../fast-20260102T030405678Z.log`).
fn masked(stdout: &str) -> String {
    stdout
        .trim_end()
        .split('\n')
        .map(|line| {
            let Some(at) = line.find("fast-2") else {
                return line.to_owned();
            };
            let end = line[at..].find(".log").map_or(line.len(), |i| at + i);
            format!("{}fast-<ts>{}", &line[..at], &line[end..])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn log_text(repo: &Path) -> String {
    let mut logs: Vec<PathBuf> = fs::read_dir(repo.join(STATE))
        .expect("state dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .collect();
    logs.sort();
    fs::read_to_string(logs.first().expect("a log")).expect("log")
}

fn compare(signal: &str, code: i32, name: &str) {
    let index = support::frozen_root().join("packages/cli/src/index.ts");
    let ts_repo = checkout(&format!("ts-{signal}"));
    let mut ts = Command::new("node");
    ts.args(["--no-warnings"])
        .arg(&index)
        .args(["gate", "fast", "--force", "--cwd"])
        .arg(&ts_repo.0);
    let ts_end = signalled(ts, &ts_repo.0, signal);

    let rust_repo = checkout(&format!("rs-{signal}"));
    let mut rust = Command::new(std::env::current_exe().expect("test binary"));
    rust.args(["--exact", "rust_runner", "--nocapture", "--test-threads=1"])
        .env(RUNNER_ENV, &rust_repo.0);
    let rust_end = signalled(rust, &rust_repo.0, signal);

    for (side, end) in [("TS", &ts_end), ("Rust", &rust_end)] {
        assert_eq!(end.code, Some(code), "{side} exit code");
        assert!(
            end.elapsed < Duration::from_secs(7),
            "{side}: the step was not signalled"
        );
    }
    let note = format!("killed by {name}");
    assert!(masked(&ts_end.stdout).contains(&note), "{}", ts_end.stdout);
    // The harness chatter of the re-executed test binary is not part of the verdict.
    let rust_verdict: String = rust_end
        .stdout
        .lines()
        .filter(|l| l.starts_with("navori gate") || l.starts_with("killed by"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(masked(&ts_end.stdout), masked(&rust_verdict));
    assert_eq!(
        log_text(&ts_repo.0),
        log_text(&rust_repo.0),
        "the log keeps the same note"
    );
}

#[test]
fn sigterm_to_navori_alone_ends_the_gate_like_the_ts() {
    compare("TERM", 143, "SIGTERM");
}

#[test]
fn sigint_to_navori_alone_ends_the_gate_like_the_ts() {
    compare("INT", 130, "SIGINT");
}
