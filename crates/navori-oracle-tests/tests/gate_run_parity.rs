//! `navori_core::gate::run::run_gate` against the real `runGate` (spec 0070 T1, R1/R2): the same
//! scenario run by the TS and by Rust, on the same checkout with the gate state wiped in between,
//! must give the same verdicts, exit codes, log and `results.json`. A state written by one side
//! must be read by the other (mixed-side scripts compare against an all-TS script), and the lock
//! file must behave like `withFileLock` in both directions.
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use navori_core::gate::cache::{Context, Key, record_green, toolchain};
use navori_core::gate::run::{GateKind, GateOutcome, GateRun, run_gate};
use navori_core::lockfile::LockOptions;
use navori_core::plan::evidence::process_env;
use serde_json::{Value, json};
use support::{Shared, cli_module, first_difference};

const STATE: &str = ".navori/state/gate";
/// 2026-01-02T03:04:05.678Z.
const T0: i64 = 1_767_323_045_678;

fn prelude() -> String {
    format!(
        "const g = await import({:?});",
        cli_module("lib/gate/run.ts")
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "return await g.runGate({ cwd: request.cwd, kind: request.kind, force: request.force, now: new Date(request.now) });",
);

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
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
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
}

const PACKAGE: &str =
    r#"{"scripts":{"ok":"echo hello","ok2":"echo two","bad":"exit 3","mutate":"echo x >> a.txt"}}"#;

/// A committed checkout with `config` as `navori.config.json` (`None`: no config file).
fn checkout(config: Option<&str>) -> Repo {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("navori-gate-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).expect("mkdir");
    let dir = fs::canonicalize(&dir).expect("canonical");
    fs::write(dir.join("a.txt"), "a\n").expect("write");
    fs::write(dir.join("package.json"), PACKAGE).expect("write");
    fs::write(dir.join("sub/package.json"), PACKAGE).expect("write");
    fs::write(dir.join("bun.lock"), "lock\n").expect("write");
    if let Some(config) = config {
        fs::write(dir.join("navori.config.json"), config).expect("write");
    }
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "x"]);
    Repo(dir)
}

fn config(fast: &str, full: Option<&str>) -> String {
    // The schema requires both commands to be non-empty; blanks are what "not set" looks like.
    let gate = json!({ "fast": fast, "full": full.unwrap_or("bun run ok") });
    json!({
        "name": "gate-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun", "qualityGate": gate,
    })
    .to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Ts,
    Rust,
}

#[derive(Clone, Copy)]
enum Do {
    Run(Side, &'static str, bool),
    /// Appends a line to `a.txt`: new bytes, so a new fingerprint.
    Edit,
}

fn ts_run(repo: &Path, kind: &str, force: bool, now: i64) -> Value {
    let reply = NODE
        .ask(&json!({
            "cwd": repo, "kind": kind, "force": force, "now": now,
        }))
        .expect("TS runGate");
    json!({
        "exitCode": reply["exitCode"], "stdout": reply["stdout"], "stderr": reply["stderr"],
    })
}

fn rust_run(repo: &Path, kind: &str, force: bool, now: i64, lock: LockOptions) -> Value {
    let env = process_env();
    let request = GateRun {
        kind: if kind == "full" {
            GateKind::Full
        } else {
            GateKind::Fast
        },
        force,
        cwd: repo,
        process_cwd: repo,
        env: &env,
        now_millis: Some(now),
        lock,
    };
    match run_gate(&request) {
        GateOutcome::Done(done) => {
            assert!(done.warnings.is_empty(), "{:?}", done.warnings);
            json!({ "exitCode": done.exit_code, "stdout": done.stdout, "stderr": done.stderr })
        }
        GateOutcome::Delegate(why) => json!({ "delegate": why }),
    }
}

/// Every file under the gate state directory, by name.
fn snapshot(repo: &Path) -> Value {
    let mut files = serde_json::Map::new();
    if let Ok(entries) = fs::read_dir(repo.join(STATE)) {
        for entry in entries.flatten() {
            // Rust-only evidence for `receipt sign` (#2110): the pinned TS writes no such file.
            if support::declared("receipt-sign-requires-green-full")
                && entry.file_name() == "last-full.json"
            {
                continue;
            }
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            files.insert(
                entry.file_name().to_string_lossy().into_owned(),
                json!(text),
            );
        }
    }
    Value::Object(files)
}

fn wipe(repo: &Path) {
    let _ = fs::remove_dir_all(repo.join(STATE));
    let _ = fs::write(repo.join("a.txt"), "a\n");
}

/// Runs `script` and returns every reply plus the final state.
fn drive(repo: &Path, script: &[Do], force_side: Option<Side>) -> Value {
    wipe(repo);
    let mut replies = Vec::new();
    for (index, step) in script.iter().enumerate() {
        let now = T0 + 1000 * i64::try_from(index).expect("small");
        match *step {
            Do::Edit => {
                let mut text = fs::read_to_string(repo.join("a.txt")).expect("read");
                text.push_str(&format!("edit {index}\n"));
                fs::write(repo.join("a.txt"), text).expect("edit");
                replies.push(json!("edit"));
            }
            Do::Run(side, kind, force) => {
                let side = force_side.unwrap_or(side);
                replies.push(match side {
                    Side::Ts => ts_run(repo, kind, force, now),
                    Side::Rust => rust_run(repo, kind, force, now, LockOptions::default()),
                });
            }
        }
    }
    json!({ "replies": replies, "state": snapshot(repo) })
}

/// The all-TS run of `script` and the run with each step on its own side must be identical.
fn assert_parity(repo: &Path, script: &[Do]) {
    let ts = drive(repo, script, Some(Side::Ts));
    let mixed = drive(repo, script, None);
    assert!(ts == mixed, "{}", first_difference(&ts, &mixed));
}

fn on(side: Side, kind: &'static str) -> Do {
    Do::Run(side, kind, false)
}

#[test]
fn a_green_run_gives_the_same_verdict_log_and_record() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let script = [on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    assert_eq!(ts["replies"][0]["exitCode"], 0, "{ts}");
    assert!(ts["state"]["results.json"].is_string(), "{ts}");
    assert_parity(&repo.0, &script);
}

#[test]
fn a_second_run_reuses_the_green_and_force_reruns() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let script = [
        on(Side::Rust, "fast"),
        on(Side::Rust, "fast"),
        Do::Run(Side::Rust, "fast", true),
        on(Side::Rust, "fast"),
    ];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    let cached = ts["replies"][1]["stdout"].as_str().unwrap_or_default();
    assert!(
        cached.starts_with("navori gate fast: PASS (cached 2026-01-02T03:04:05.678Z"),
        "{cached}"
    );
    assert_parity(&repo.0, &script);
}

#[test]
fn a_red_run_keeps_its_exit_code_and_is_not_recorded() {
    let repo = checkout(Some(&config("bun run bad", None)));
    let script = [on(Side::Rust, "fast"), on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    assert_eq!(ts["replies"][0]["exitCode"], 3, "{ts}");
    assert!(ts["state"]["results.json"].is_null(), "{ts}");
    assert_parity(&repo.0, &script);
}

#[test]
fn a_missing_cd_target_fails_with_the_log_note() {
    let repo = checkout(Some(&config("cd nope && bun run ok", None)));
    let script = [on(Side::Rust, "fast")];
    assert_eq!(
        drive(&repo.0, &script, Some(Side::Ts))["replies"][0]["exitCode"],
        1
    );
    assert_parity(&repo.0, &script);
}

#[test]
fn an_edit_during_the_run_is_not_recorded() {
    let repo = checkout(Some(&config("bun run mutate", None)));
    let script = [on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    assert_eq!(ts["replies"][0]["exitCode"], 0, "{ts}");
    assert!(ts["state"]["results.json"].is_null(), "{ts}");
    assert_parity(&repo.0, &script);
}

#[test]
fn refusals_print_the_ts_message_and_run_nothing() {
    let cases = [
        // qualityGate.full is blank.
        (Some(config("bun run ok", Some("   "))), "full"),
        // Not a plain chain, with the whitespace the message trims.
        (Some(config("  bun run ok ; rm x  ", None)), "fast"),
        (Some(config("echo hi", None)), "fast"),
        // An empty chain.
        (Some(config("   ", None)), "fast"),
        // No navori.config.json at all.
        (None, "fast"),
    ];
    for (config, kind) in cases {
        let repo = checkout(config.as_deref());
        let script = [on(Side::Rust, kind)];
        let ts = drive(&repo.0, &script, Some(Side::Ts));
        assert_eq!(ts["replies"][0]["exitCode"], 2, "{ts}");
        assert!(
            ts["replies"][0]["stderr"]
                .as_str()
                .is_some_and(|s| s.contains("refused")),
            "{ts}"
        );
        assert_eq!(ts["state"], json!({}), "a refusal creates no state");
        assert_parity(&repo.0, &script);
    }
}

/// M5a: a `results.json` that is not JSON is an empty record for both sides, and the run rewrites it.
#[test]
fn an_invalid_record_is_an_empty_one_and_is_rewritten() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let run = |side: Side| {
        wipe(&repo.0);
        fs::create_dir_all(repo.0.join(STATE)).expect("mkdir");
        fs::write(repo.0.join(STATE).join("results.json"), "not json").expect("write");
        let reply = match side {
            Side::Ts => ts_run(&repo.0, "fast", false, T0),
            Side::Rust => rust_run(&repo.0, "fast", false, T0, LockOptions::default()),
        };
        json!({ "reply": reply, "state": snapshot(&repo.0) })
    };
    let ts = run(Side::Ts);
    assert_eq!(ts["reply"]["exitCode"], 0, "{ts}");
    assert!(
        ts["state"]["results.json"]
            .as_str()
            .is_some_and(|text| text.contains("\"entries\"")),
        "{ts}"
    );
    let rust = run(Side::Rust);
    assert!(ts == rust, "{}", first_difference(&ts, &rust));
}

/// M5a: a config that cannot be read answers with the TS refusal instead of delegating.
#[test]
fn an_unreadable_config_is_the_ts_refusal() {
    let repo = checkout(None);
    fs::create_dir(repo.0.join("navori.config.json")).expect("mkdir");
    let script = [on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    assert_eq!(ts["replies"][0]["exitCode"], 2, "{ts}");
    assert_parity(&repo.0, &script);
}

/// M5a: Node decodes a config that is not UTF-8 with U+FFFD; so does the port.
#[test]
fn a_config_that_is_not_utf8_reads_like_node() {
    let repo = checkout(None);
    let mut raw = config("bun run ok", None).into_bytes();
    let at = raw
        .windows(8)
        .position(|w| w == b"\"full\":\"")
        .expect("full present");
    // An unused string (`qualityGate.full`), so the replacement character reaches no check.
    raw.insert(at + 8, 0xFF);
    fs::write(repo.0.join("navori.config.json"), raw).expect("write");
    let script = [on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    assert_eq!(ts["replies"][0]["exitCode"], 0, "{ts}");
    assert_parity(&repo.0, &script);
}

/// M5a: the throws the TS leaves uncaught (a symlinked `--cwd`) end with exit 1 and no stdout.
#[test]
fn a_symlinked_cwd_is_an_uncaught_throw_with_exit_one() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let link = repo.0.join("link");
    std::os::unix::fs::symlink(repo.0.join("sub"), &link).expect("symlink");
    let env = process_env();
    let request = GateRun {
        kind: GateKind::Fast,
        force: false,
        cwd: &link,
        process_cwd: &repo.0,
        env: &env,
        now_millis: Some(T0),
        lock: LockOptions::default(),
    };
    match run_gate(&request) {
        GateOutcome::Done(done) => {
            assert_eq!(done.exit_code, 1);
            assert!(done.stdout.is_empty());
            assert!(
                done.stderr.contains("symlinked --cwd is not allowed"),
                "{}",
                done.stderr
            );
        }
        GateOutcome::Delegate(why) => panic!("delegated: {why}"),
    }
}

#[test]
fn a_green_full_satisfies_a_covered_fast() {
    let repo = checkout(Some(&config(
        "bun run ok",
        Some("bun run ok && bun run ok2"),
    )));
    let script = [on(Side::Rust, "full"), on(Side::Rust, "fast")];
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    let cached = ts["replies"][1]["stdout"].as_str().unwrap_or_default();
    assert!(cached.contains("from full"), "{cached}");
    assert_parity(&repo.0, &script);
}

/// R2, both directions: a record written by one side is reused by the other, and the files the
/// two leave behind are identical.
#[test]
fn each_side_reuses_what_the_other_recorded() {
    let repo = checkout(Some(&config(
        "bun run ok",
        Some("bun run ok && bun run ok2"),
    )));
    for script in [
        [on(Side::Ts, "fast"), on(Side::Rust, "fast")],
        [on(Side::Rust, "fast"), on(Side::Ts, "fast")],
        [on(Side::Ts, "full"), on(Side::Rust, "fast")],
        [on(Side::Rust, "full"), on(Side::Ts, "fast")],
    ] {
        let mixed = drive(&repo.0, &script, None);
        let cached = mixed["replies"][1]["stdout"].as_str().unwrap_or_default();
        assert!(cached.contains("PASS (cached"), "{mixed}");
        assert_parity(&repo.0, &script);
    }
}

/// The cap of 16 entries and the replacement of an entry with the same key, across both sides.
#[test]
fn the_record_keeps_the_last_sixteen_entries_for_both_sides() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let mut script = Vec::new();
    for round in 0..18 {
        script.push(Do::Edit);
        script.push(on(
            if round % 2 == 0 { Side::Rust } else { Side::Ts },
            "fast",
        ));
    }
    script.push(Do::Run(Side::Rust, "fast", true));
    let ts = drive(&repo.0, &script, Some(Side::Ts));
    let record: Value = serde_json::from_str(ts["state"]["results.json"].as_str().unwrap_or("{}"))
        .expect("results.json");
    assert_eq!(
        record["entries"].as_array().map(Vec::len),
        Some(16),
        "{record}"
    );
    assert_parity(&repo.0, &script);
}

fn seed_lock(repo: &Path, age: Duration) -> PathBuf {
    fs::create_dir_all(repo.join(STATE)).expect("state dir");
    let lock = repo.join(STATE).join("results.lock");
    let file = fs::File::create(&lock).expect("lock");
    file.set_modified(SystemTime::now() - age).expect("age");
    lock
}

/// `drive`, but with a stale lock left by a crashed holder before the run.
fn stale_run(repo: &Path, side: Side) -> Value {
    wipe(repo);
    let lock = seed_lock(repo, Duration::from_secs(120));
    let reply = match side {
        Side::Ts => ts_run(repo, "fast", false, T0),
        Side::Rust => rust_run(repo, "fast", false, T0, LockOptions::default()),
    };
    assert!(!lock.exists(), "the stale lock is released");
    json!({ "reply": reply, "state": snapshot(repo) })
}

#[test]
fn a_stale_lock_is_taken_over_like_the_ts_does() {
    let repo = checkout(Some(&config("bun run ok", None)));
    let ts = stale_run(&repo.0, Side::Ts);
    assert!(ts["state"]["results.json"].is_string(), "{ts}");
    let rust = stale_run(&repo.0, Side::Rust);
    assert!(ts == rust, "{}", first_difference(&ts, &rust));
}

#[test]
fn a_fresh_lock_is_waited_for_and_never_stolen() {
    let repo = checkout(Some(&config("bun run ok", None)));
    wipe(&repo.0);
    let lock = seed_lock(&repo.0, Duration::from_secs(1));
    let short = LockOptions {
        timeout: Duration::from_millis(300),
        stale: Duration::from_secs(30),
    };
    let reply = rust_run(&repo.0, "fast", false, T0, short);
    // The verdict is unaffected; the record is the part that was skipped, as in the TS timeout.
    assert_eq!(reply["exitCode"], 0, "{reply}");
    assert!(lock.exists(), "a fresh foreign lock is left alone");
    assert!(!repo.0.join(STATE).join("results.json").exists());
}

/// A lock a TS process holds blocks Rust until the TS releases it; Rust then records.
#[test]
fn a_lock_held_by_the_ts_blocks_the_rust_record_until_released() {
    let repo = checkout(Some(&config("bun run ok", None)));
    wipe(&repo.0);
    fs::create_dir_all(repo.0.join(STATE)).expect("state dir");
    let lock = repo.0.join(STATE).join("results.lock");
    let marker = repo.0.join("released.txt");
    let script = format!(
        "const l = await import({:?}); const fs = await import('node:fs'); \
         l.withFileLock({:?}, () => {{ l.sleepSync(2000); fs.writeFileSync({:?}, String(Date.now())); }});",
        cli_module("lib/primitives/lockfile.ts"),
        lock,
        marker,
    );
    let mut holder = Command::new("node")
        .args(["--input-type=module", "--no-warnings", "-e", &script])
        .stdin(Stdio::null())
        .spawn()
        .expect("node starts");
    let started = Instant::now();
    while !lock.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the TS never took the lock"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let reply = rust_run(&repo.0, "fast", false, T0, LockOptions::default());
    assert_eq!(reply["exitCode"], 0, "{reply}");
    assert!(holder.wait().expect("holder ends").success());
    let released: u128 = fs::read_to_string(&marker)
        .expect("marker")
        .trim()
        .parse()
        .expect("ms");
    let written = fs::metadata(repo.0.join(STATE).join("results.json"))
        .expect("Rust recorded after the TS released the lock")
        .modified()
        .expect("mtime")
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("after the epoch")
        .as_millis();
    assert!(
        written >= released,
        "recorded at {written} before the release at {released}"
    );
}

/// The key a recorded green is stored under needs the same toolchain probe the TS runs.
#[test]
fn record_green_alone_writes_the_ts_entry() {
    let repo = checkout(Some(&config("bun run ok", None)));
    wipe(&repo.0);
    let env = process_env();
    let ctx = Context {
        repo: &repo.0,
        process_cwd: &repo.0,
        env: &env,
    };
    let tools = toolchain(&ctx).expect("toolchain");
    let key = Key::new("fast", "bun run ok", "f".repeat(64).as_str(), &tools);
    let dir = repo.0.join(STATE);
    fs::create_dir_all(&dir).expect("state dir");
    fs::write(dir.join("fast.log"), "x\n").expect("log");
    let now = navori_core::gate::run::now();
    record_green(
        &repo.0,
        &key,
        &dir.join("fast.log"),
        now,
        LockOptions::default(),
    );
    let record: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("results.json")).expect("record"))
            .expect("json");
    assert_eq!(record["v"], 1);
    assert_eq!(record["entries"][0]["log"], ".navori/state/gate/fast.log");
    assert_eq!(record["entries"][0]["kind"], "fast");
    assert_eq!(record["entries"][0]["fingerprint"], "f".repeat(64));
}
