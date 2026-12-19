//! The chain runner, the private log and `prepare_foreign`, with shell stubs on a temporary
//! `PATH` and real git repos in a tempdir.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::ffi::OsString;
use std::fs::{self, File};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use super::{
    ChainOp, ChainResult, FOREIGN_LOG_PREFIX, GateKind, GateOutcome, GateRun, Prepared,
    parse_chain, prepare_foreign, private_log, prune_foreign_logs, run_chain, run_foreign,
    run_gate, timestamp, tmpdir,
};
use crate::lockfile::LockOptions;
use crate::platform::signals::name as signal_name;
use crate::process::RealRunner;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("navori-run-{label}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(fs::canonicalize(dir).expect("canonical temp dir"))
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn text(&self, rel: &str) -> String {
        self.path(rel).to_string_lossy().into_owned()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn os(key: &str, value: &str) -> (OsString, OsString) {
    (OsString::from(key), OsString::from(value))
}

#[cfg(unix)]
/// Install the stub as an executable that this process never held open for writing.
/// Tests run on parallel threads that fork: a write descriptor open here at that moment lives
/// on in the forked child until its exec, and running the stub in that window fails with
/// ETXTBSY ("Text file busy"). `/bin/cp` writes the file in its own process, which never forks.
fn install_executable(path: &Path, body: &str) {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".staged");
    let staged = PathBuf::from(staged);
    fs::write(&staged, body).expect("stage stub");
    let status = Command::new("/bin/cp")
        .arg(&staged)
        .arg(path)
        .status()
        .expect("cp");
    fs::remove_file(&staged).expect("unstage stub");
    assert!(status.success(), "cp exited with {status}");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[cfg(unix)]
fn stub(dir: &Path, name: &str, body: &str) {
    fs::create_dir_all(dir).expect("stub dir");
    install_executable(&dir.join(name), &format!("#!/bin/sh\n{body}\n"));
}

/// A stub `PATH` first, then the system's, so `sh` and `git` still resolve.
fn stub_env(bin: &Path) -> Vec<(OsString, OsString)> {
    let system = std::env::var("PATH").unwrap_or_default();
    vec![os("PATH", &format!("{}:{system}", bin.display()))]
}

fn log_file(temp: &Temp) -> (File, PathBuf) {
    let path = temp.path("chain.log");
    (File::create(&path).expect("create log"), path)
}

fn run(temp: &Temp, gate: &str) -> (ChainResult, String) {
    let (log, path) = log_file(temp);
    let env = stub_env(&temp.path("bin"));
    let result = run_chain(gate, &temp.text(""), &log, &env);
    (result, fs::read_to_string(path).expect("read log"))
}

#[test]
fn parse_chain_keeps_the_operator_before_each_step() {
    let steps = parse_chain("  a x ;b&&  c ||d  ");
    let got: Vec<(ChainOp, &str)> = steps.iter().map(|s| (s.op, s.text.as_str())).collect();
    assert_eq!(
        got,
        vec![
            (ChainOp::Seq, "a x"),
            (ChainOp::Seq, "b"),
            (ChainOp::And, "c"),
            (ChainOp::Or, "d"),
        ]
    );
    assert_eq!(parse_chain("one").len(), 1);
}

#[cfg(unix)]
#[test]
fn chain_operators_follow_the_shell_semantics() {
    let temp = Temp::new("ops");
    let bin = temp.path("bin");
    for name in ["bad", "one", "two", "three", "four"] {
        stub(&bin, name, &format!("echo {name}"));
    }
    stub(&bin, "bad", "echo bad; exit 3");
    let (result, log) = run(&temp, "bad && one ; two || three ; bad || four");
    assert_eq!(log, "bad\ntwo\nbad\nfour\n");
    assert_eq!(
        result,
        ChainResult {
            code: 0,
            signal: None
        }
    );
    let (result, _) = run(&temp, "one && bad");
    assert_eq!(result.exit_code(), 3);
}

#[cfg(unix)]
#[test]
fn a_missing_cd_target_is_noted_in_order_and_fails_the_step() {
    let temp = Temp::new("cd");
    let bin = temp.path("bin");
    stub(&bin, "one", "echo one");
    stub(&bin, "two", "echo two");
    stub(&bin, "where", "pwd -P");
    fs::create_dir_all(temp.path("sub")).expect("sub");
    let (result, log) = run(&temp, "one; cd nodir; two");
    assert_eq!(
        log,
        "one\n[navori gate] cd: nodir: no such directory\ntwo\n"
    );
    assert_eq!(result.code, 0);
    let (result, _) = run(&temp, "cd nodir");
    assert_eq!(result.code, 1);
    let (result, log) = run(&temp, "cd nodir && two");
    assert_eq!((result.code, log.contains("two")), (1, false));
    let (_, log) = run(&temp, "cd sub && where");
    assert_eq!(log, format!("{}\n", temp.text("sub")));
}

#[test]
fn a_missing_binary_is_127() {
    let temp = Temp::new("missing");
    fs::create_dir_all(temp.path("bin")).expect("bin");
    let (result, _) = run(&temp, "no-such-binary-xyz arg");
    assert_eq!(
        result,
        ChainResult {
            code: 127,
            signal: None
        }
    );
}

#[cfg(unix)]
#[test]
fn a_step_killed_by_sigkill_is_129_and_stops_the_chain() {
    let temp = Temp::new("kill");
    let bin = temp.path("bin");
    stub(&bin, "die", "echo dying; kill -KILL $$");
    stub(&bin, "after", "echo after");
    let (result, log) = run(&temp, "die; after");
    assert_eq!(result.signal, Some("SIGKILL"));
    assert_eq!(result.exit_code(), 129);
    assert_eq!(log, "dying\n");
}

#[cfg(unix)]
#[test]
fn run_foreign_reports_the_signal_in_stdout_and_in_the_log() {
    let temp = Temp::new("foreign-kill");
    let bin = temp.path("bin");
    stub(&bin, "die", "kill -KILL $$");
    let log = private_log(&temp.0, jiff::Timestamp::UNIX_EPOCH).expect("log");
    let path = log.path.clone();
    let env = stub_env(&bin);
    let verdict = run_foreign("die", &temp.text(""), log, &env);
    assert_eq!(verdict.exit_code, 129);
    assert_eq!(
        verdict.stdout,
        format!(
            "navori gate foreign: exit 129 — log {}\nkilled by SIGKILL",
            path.display()
        )
    );
    assert!(
        fs::read_to_string(&path)
            .expect("read log")
            .ends_with("\n[navori gate] killed by SIGKILL\n")
    );
}

#[cfg(unix)]
#[test]
fn signal_exit_codes_and_names_follow_node() {
    let exit = |signal| ChainResult { code: 1, signal }.exit_code();
    assert_eq!(exit(Some("SIGINT")), 130);
    assert_eq!(exit(Some("SIGTERM")), 143);
    assert_eq!(exit(Some("SIGKILL")), 129);
    assert_eq!(exit(Some("")), 129);
    assert_eq!(exit(None), 1);
    assert_eq!(signal_name(9), Some("SIGKILL"));
    assert_eq!(signal_name(2), Some("SIGINT"));
    assert_eq!(signal_name(15), Some("SIGTERM"));
    // No name in Node's table: the signal is still a signal, with an empty name (DV8: Node
    // itself reports such a child as `close(0, null)`; Rust fails closed instead).
    assert_eq!(signal_name(40), None);
    assert_eq!(signal_name(0), None);
}

#[cfg(unix)]
#[test]
fn a_signal_without_a_name_gives_an_empty_one() {
    let temp = Temp::new("rtsig");
    stub(
        &temp.path("bin"),
        "rt",
        "kill -s 40 $$ 2>/dev/null || kill -40 $$",
    );
    let (result, log) = run(&temp, "rt");
    if result.signal.is_some() {
        assert_eq!(result.signal, Some(""));
        assert_eq!(result.exit_code(), 129);
    } else {
        // The shell cannot raise signal 40 here; the table test above covers the mapping.
        eprintln!("shell cannot raise signal 40: {log:?}");
    }
}

#[cfg(unix)]
#[test]
fn steps_see_the_whole_environment_they_are_given() {
    let temp = Temp::new("env");
    let bin = temp.path("bin");
    stub(&bin, "show", "echo \"cfg=$GIT_CONFIG_GLOBAL home=$HOME\"");
    let (log, path) = log_file(&temp);
    let mut env = stub_env(&bin);
    env.push(os("GIT_CONFIG_GLOBAL", "/dev/null"));
    let result = run_chain("show", &temp.text(""), &log, &env);
    assert_eq!(result.code, 0);
    // `HOME` was not handed over, so the step does not have it either.
    assert_eq!(
        fs::read_to_string(path).expect("read"),
        "cfg=/dev/null home=\n"
    );
}

#[cfg(unix)]
#[test]
fn tmpdir_follows_os_tmpdir() {
    let tmp = |vars: &[(&str, &str)]| {
        let env: Vec<_> = vars.iter().map(|(k, v)| os(k, v)).collect();
        tmpdir(&env)
    };
    assert_eq!(tmp(&[]), PathBuf::from("/tmp"));
    assert_eq!(tmp(&[("TMPDIR", "/var/x/")]), PathBuf::from("/var/x"));
    assert_eq!(tmp(&[("TMPDIR", "/tmp//")]), PathBuf::from("/tmp/"));
    assert_eq!(tmp(&[("TMPDIR", "/")]), PathBuf::from("/"));
    assert_eq!(tmp(&[("TMPDIR", ""), ("TMP", "/a")]), PathBuf::from("/a"));
    assert_eq!(tmp(&[("TMP", "/a"), ("TEMP", "/b")]), PathBuf::from("/a"));
    assert_eq!(tmp(&[("TEMP", "/b/")]), PathBuf::from("/b"));
    assert_eq!(tmp(&[("TMPDIR", "/t"), ("TMP", "/a")]), PathBuf::from("/t"));
}

#[test]
fn timestamp_is_to_iso_string_without_separators() {
    let now: jiff::Timestamp = "2026-01-02T03:04:05.678Z".parse().expect("parse");
    assert_eq!(timestamp(now), "20260102T030405678Z");
    assert_eq!(
        timestamp(jiff::Timestamp::UNIX_EPOCH),
        "19700101T000000000Z"
    );
}

#[cfg(unix)]
#[test]
fn the_private_log_is_0700_and_0600_with_a_random_suffix() {
    let temp = Temp::new("private");
    let now: jiff::Timestamp = "2026-01-02T03:04:05.678Z".parse().expect("parse");
    let first = private_log(&temp.0, now).expect("log");
    let second = private_log(&temp.0, now).expect("log");
    assert_ne!(first.dir, second.dir);
    let name = first
        .dir
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    let suffix = name.strip_prefix(FOREIGN_LOG_PREFIX).expect("prefix");
    assert_eq!(suffix.len(), 6);
    assert!(suffix.chars().all(|c| c.is_ascii_alphanumeric()));
    assert_eq!(first.path, first.dir.join("fast-20260102T030405678Z.log"));
    let mode = |path: &Path| fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(&first.dir), 0o700);
    assert_eq!(mode(&first.path), 0o600);
}

fn set_age(path: &Path, age_secs: u64) {
    let file = File::open(path).expect("open dir");
    file.set_modified(SystemTime::now() - Duration::from_secs(age_secs))
        .expect("mtime");
}

#[cfg(unix)]
#[test]
fn prune_keeps_the_newest_twenty_own_directories() {
    let temp = Temp::new("prune");
    let uid = fs::metadata(&temp.0).expect("meta").uid();
    for n in 0..23u64 {
        let dir = temp.path(&format!("{FOREIGN_LOG_PREFIX}d{n:05}"));
        fs::create_dir(&dir).expect("dir");
        fs::write(dir.join("fast.log"), "x").expect("file");
        set_age(&dir, 1000 + n * 10); // d00000 is the newest
    }
    let stranger = temp.path("other-dir");
    fs::create_dir(&stranger).expect("other");
    set_age(&stranger, 99_999);
    let outside = temp.path("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("keep"), "x").expect("keep");
    let link = temp.path(&format!("{FOREIGN_LOG_PREFIX}link"));
    std::os::unix::fs::symlink(&outside, &link).expect("symlink");
    let file = temp.path(&format!("{FOREIGN_LOG_PREFIX}file"));
    fs::write(&file, "x").expect("file");
    let skip = temp.path(&format!("{FOREIGN_LOG_PREFIX}skipped"));
    fs::create_dir(&skip).expect("skip");
    set_age(&skip, 500_000);

    prune_foreign_logs(&temp.0, 20, Some(uid), &skip);

    let alive = |n: u64| temp.path(&format!("{FOREIGN_LOG_PREFIX}d{n:05}")).exists();
    assert!((0..20).all(alive), "the 20 newest stay");
    assert!((20..23).all(|n| !alive(n)), "the 3 oldest go");
    assert!(stranger.exists() && skip.exists() && file.exists());
    assert!(fs::symlink_metadata(&link).is_ok());
    assert!(outside.join("keep").exists(), "a symlink is not followed");
}

#[cfg(unix)]
#[test]
fn prune_ignores_directories_of_other_owners() {
    let temp = Temp::new("prune-uid");
    let uid = fs::metadata(&temp.0).expect("meta").uid();
    for n in 0..3 {
        fs::create_dir(temp.path(&format!("{FOREIGN_LOG_PREFIX}{n}"))).expect("dir");
    }
    prune_foreign_logs(&temp.0, 0, Some(uid.wrapping_add(1)), &temp.path("none"));
    assert!((0..3).all(|n| temp.path(&format!("{FOREIGN_LOG_PREFIX}{n}")).exists()));
    prune_foreign_logs(&temp.0, 0, Some(uid), &temp.path("none"));
    assert!((0..3).all(|n| !temp.path(&format!("{FOREIGN_LOG_PREFIX}{n}")).exists()));
}

// ---- prepare_foreign ----

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

fn init_repo(dir: &Path, config: &str) {
    fs::create_dir_all(dir).expect("repo dir");
    git(dir, &["init", "-q"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "x"]);
    fs::write(dir.join("navori.config.json"), config).expect("config");
}

fn register(home: &Path, repo: &str) {
    let dir = home.join(".navori/workspaces/ws");
    fs::create_dir_all(&dir).expect("workspace dir");
    fs::write(
        dir.join("workspace.json"),
        format!("{{\"name\":\"ws\",\"repos\":[{{\"name\":\"repo\",\"path\":\"{repo}\"}}]}}"),
    )
    .expect("write workspace");
}

struct World {
    temp: Temp,
    env: Vec<(OsString, OsString)>,
}

impl World {
    #[cfg(unix)]
    fn new(label: &str) -> Self {
        let temp = Temp::new(label);
        fs::create_dir_all(temp.path("home")).expect("home");
        fs::create_dir_all(temp.path("tmp")).expect("tmp");
        let bin = temp.path("bin");
        stub(&bin, "npm", "echo ran npm $*");
        let mut env = stub_env(&bin);
        env.push(os("HOME", &temp.text("home")));
        env.push(os("TMPDIR", &temp.text("tmp")));
        env.push(os("GIT_CONFIG_GLOBAL", "/dev/null"));
        env.push(os("GIT_CONFIG_NOSYSTEM", "1"));
        Self { temp, env }
    }

    fn prepare(&self, cwd: &str) -> Prepared {
        prepare_foreign(
            &self.env,
            &self.temp.text(""),
            cwd,
            jiff::Timestamp::UNIX_EPOCH,
            &RealRunner,
        )
    }
}

const BASE: &str = r#""$schema":"https://ulisescm.github.io/navori-harness/schema/navori.config.v1.json","name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"es","branchBase":"main","gitignoreHarness":"off","commits":"conventional-es""#;

/// A schema-valid config with the given `qualityGate` body (none when empty).
fn config(quality: &str) -> String {
    if quality.is_empty() {
        format!("{{{BASE}}}")
    } else {
        format!("{{{BASE},\"qualityGate\":{{{quality}}}}}")
    }
}

const OK: &str = r#""fast":"npm run fast","full":"npm run full""#;

fn refusal(prepared: Prepared) -> String {
    match prepared {
        Prepared::Refuse { message, .. } => message,
        other => format!("not a refusal: {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn an_unregistered_checkout_is_refused_before_its_config_is_read() {
    let world = World::new("unreg");
    init_repo(&world.temp.path("repo"), "{");
    let message = refusal(world.prepare("repo"));
    assert!(
        message.starts_with("navori gate foreign: refused — "),
        "{message}"
    );
    assert!(
        message.contains("is not registered in any navori workspace"),
        "{message}"
    );
    assert!(
        message.contains(&format!("--cwd {}' to opt in", world.temp.text("repo"))),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn an_unregistered_worktree_with_an_invalid_config_is_refused_as_unregistered() {
    let world = World::new("unreg-wt");
    let repo = world.temp.path("repo");
    init_repo(&repo, &config(OK));
    git(&repo, &["worktree", "add", "-q", "-b", "feat", "../wt"]);
    fs::write(world.temp.path("wt/navori.config.json"), "{").expect("config");
    let message = refusal(world.prepare("wt"));
    assert!(
        message.contains("is not registered in any navori workspace"),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn a_forged_commondir_is_refused_as_unregistered() {
    let world = World::new("forged");
    init_repo(&world.temp.path("repo"), &config(OK));
    register(&world.temp.path("home"), &world.temp.text("repo"));
    init_repo(&world.temp.path("evil"), "{");
    fs::write(
        world.temp.path("evil/.git/commondir"),
        format!("{}\n", world.temp.text("repo/.git")),
    )
    .expect("forge");
    let message = refusal(world.prepare("evil"));
    assert!(message.contains("is not registered"), "{message}");
}

#[cfg(unix)]
#[test]
fn a_registered_checkout_with_an_invalid_config_delegates() {
    let world = World::new("invalid");
    init_repo(&world.temp.path("repo"), "{");
    register(&world.temp.path("home"), &world.temp.text("repo"));
    assert!(matches!(world.prepare("repo"), Prepared::Delegate(_)));
}

#[cfg(unix)]
#[test]
fn a_registered_checkout_whose_config_cannot_be_read_is_refused_with_node_s_text() {
    let world = World::new("unreadable");
    init_repo(&world.temp.path("repo"), &config(OK));
    register(&world.temp.path("home"), &world.temp.text("repo"));
    // A directory in place of the file (`EISDIR`), and the file gone (`ENOENT`); the path is the
    // canonical toplevel, as `resolve(top, "navori.config.json")` is in the TS.
    let top = fs::canonicalize(world.temp.path("repo")).expect("canonical");
    let file = top.join("navori.config.json");
    fs::remove_file(&file).expect("rm");
    let shown = file.to_string_lossy().into_owned();
    assert_eq!(
        refusal(world.prepare("repo")),
        format!(
            "navori gate foreign: refused — cannot read navori.config.json (Cannot read {shown}: ENOENT: no such file or directory, open '{shown}')"
        )
    );
    fs::create_dir(&file).expect("mkdir");
    assert_eq!(
        refusal(world.prepare("repo")),
        format!(
            "navori gate foreign: refused — cannot read navori.config.json (Cannot read {shown}: EISDIR: illegal operation on a directory, read)"
        )
    );
}

#[cfg(unix)]
#[test]
fn a_directory_outside_git_is_refused_with_the_cwd_as_given() {
    let world = World::new("nogit");
    let message = refusal(world.prepare("home"));
    assert_eq!(
        message,
        "navori gate foreign: refused — --cwd is not a Git checkout: home"
    );
}

#[cfg(unix)]
#[test]
fn the_refusals_follow_the_ts_order() {
    let world = World::new("order");
    let home = world.temp.path("home");
    let repo = world.temp.path("repo");
    register(&home, &world.temp.text("repo"));
    let cases = [
        (
            config(r#""fast":"  ","full":"x","nativeHooks":true"#),
            "qualityGate.fast is not set",
        ),
        (config(""), "qualityGate.fast is not set"),
        (
            config(r#""fast":"npm run fast","full":"ok","nativeHooks":true"#),
            "qualityGate.nativeHooks is true",
        ),
        (
            config(r#""fast":"make test","full":"ok","nativeHooks":false"#),
            "is not a plain command chain; run it by hand in the destination: make test",
        ),
    ];
    init_repo(&repo, "{}");
    for (config, expected) in cases {
        fs::write(repo.join("navori.config.json"), &config).expect("config");
        let message = refusal(world.prepare("repo"));
        assert!(message.contains(expected), "{config}: {message}");
    }
}

#[cfg(unix)]
#[test]
fn a_registered_checkout_runs_its_chain_and_leaves_a_private_log() {
    let world = World::new("ready");
    init_repo(&world.temp.path("repo"), &config(OK));
    register(&world.temp.path("home"), &world.temp.text("repo"));
    let prepared = world.prepare("repo");
    let Prepared::Ready {
        warnings,
        gate,
        top,
        log,
    } = prepared
    else {
        panic!("not ready: {prepared:?}");
    };
    assert!(warnings.is_empty());
    assert_eq!(gate, "npm run fast");
    assert_eq!(top, world.temp.text("repo"));
    assert!(log.dir.starts_with(world.temp.path("tmp")));
    let verdict = run_foreign(&gate, &top, log, &world.env);
    assert_eq!(verdict.exit_code, 0);
    assert!(
        verdict
            .stdout
            .starts_with("navori gate foreign: exit 0 — log "),
        "{}",
        verdict.stdout
    );
    assert!(
        verdict.stdout.contains("ran npm run fast"),
        "{}",
        verdict.stdout
    );
}

#[cfg(unix)]
#[test]
fn a_worktree_of_a_registered_repo_is_ready() {
    let world = World::new("ready-wt");
    let repo = world.temp.path("repo");
    init_repo(&repo, &config(OK));
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "config"]);
    git(&repo, &["worktree", "add", "-q", "-b", "feat", "../wt"]);
    register(&world.temp.path("home"), &world.temp.text("repo"));
    let prepared = world.prepare("wt");
    let Prepared::Ready { top, .. } = prepared else {
        panic!("not ready: {prepared:?}");
    };
    assert_eq!(top, world.temp.text("wt"));
}

// ---- run_gate and the heavy-job lock (#1944) ----

#[cfg(unix)]
/// A world whose `npm` prints the holder variable and exits 1 when it is unset.
fn heavy_world(label: &str) -> (World, PathBuf) {
    let world = World::new(label);
    stub(
        &world.temp.path("bin"),
        "npm",
        "printenv NAVORI_HEAVY_LOCK_HOLDER",
    );
    let repo = world.temp.path("repo");
    init_repo(&repo, &config(OK));
    (world, repo)
}

/// Runs `kind` in `repo` and returns `(exit code, stdout)`.
fn gate(world: &World, repo: &Path, kind: GateKind) -> (i32, String) {
    let req = GateRun {
        kind,
        force: false,
        cwd: repo,
        process_cwd: &world.temp.path(""),
        env: &world.env,
        now_millis: None,
        lock: LockOptions::default(),
    };
    match run_gate(&req) {
        GateOutcome::Done(done) => (
            done.exit_code,
            format!("{}{}{:?}", done.stdout, done.stderr, done.warnings),
        ),
        GateOutcome::Delegate(why) => panic!("delegated: {why}"),
    }
}

#[cfg(unix)]
#[test]
fn gate_full_exports_its_pid_to_the_chain_and_releases_the_lock() {
    let (world, repo) = heavy_world("heavy-full");
    let (code, stdout) = gate(&world, &repo, GateKind::Full);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains(&std::process::id().to_string()), "{stdout}");
    assert!(!repo.join(".git/navori-heavy.lock").exists());
    // The frozen TS the oracle compares with leaves nothing in `.git`; a released lock must not either.
    assert!(!repo.join(".git/navori").exists());
}

#[cfg(unix)]
#[test]
fn gate_fast_neither_takes_the_lock_nor_exports_the_holder() {
    let (world, repo) = heavy_world("heavy-fast");
    // `printenv` of an unset variable exits 1.
    let (code, _stdout) = gate(&world, &repo, GateKind::Fast);
    assert_eq!(code, 1, "{_stdout}");
    assert!(!repo.join(".git/navori-heavy.lock").exists());
}

#[cfg(unix)]
#[test]
fn a_cache_hit_never_touches_the_lock() {
    let (world, repo) = heavy_world("heavy-hit");
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    // A stale lock is what a run would replace and then remove; a hit leaves it as it is.
    let stale = repo.join(".git/navori-heavy.lock");
    let body = "{\"v\":1,\"pid\":0,\"job\":\"x\",\"worktree\":\"/w\",\"since\":\"2026-12-06T10:00:00.000Z\"}\n";
    fs::write(&stale, body).expect("plant");
    let (code, stdout) = gate(&world, &repo, GateKind::Full);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("cached"), "{stdout}");
    assert_eq!(fs::read_to_string(&stale).expect("body"), body);
}

// ---- gate probe --full and reuseGreen (spec 0075) ----

fn commit_all(repo: &Path) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "all"]);
}

fn probe_full(world: &World, repo: &Path) -> Option<crate::gate::cache::Hit> {
    let env = crate::gate::cache::probe_env(world.env.clone());
    crate::gate::cache::probe_full_clean(repo, &world.temp.path(""), &env)
}

#[cfg(unix)]
/// A committed repo (clean tree) whose config carries `quality`.
fn clean_world(label: &str, quality: &str) -> (World, PathBuf) {
    let world = World::new(label);
    let repo = world.temp.path("repo");
    init_repo(&repo, &config(quality));
    commit_all(&repo);
    (world, repo)
}

#[cfg(unix)]
#[test]
fn probe_full_hits_after_a_green_full_on_a_clean_tree() {
    let (world, repo) = clean_world("pf-hit", OK);
    assert!(probe_full(&world, &repo).is_none(), "no record yet");
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    let hit = probe_full(&world, &repo).expect("hit");
    assert_eq!(hit.kind, "full");
}

#[cfg(unix)]
#[test]
fn probe_full_misses_on_a_dirty_tree() {
    let (world, repo) = clean_world("pf-dirty", OK);
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    fs::write(repo.join("new.txt"), "x").expect("dirty");
    assert!(probe_full(&world, &repo).is_none());
}

#[cfg(unix)]
#[test]
fn probe_full_misses_on_a_staged_change_and_hits_once_committed() {
    let (world, repo) = clean_world("pf-staged", OK);
    fs::write(repo.join("staged.txt"), "x").expect("change");
    git(&repo, &["add", "staged.txt"]);
    // Working tree == index == record, yet HEAD was never gated.
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    assert!(probe_full(&world, &repo).is_none(), "staged only");
    git(&repo, &["commit", "-q", "-m", "staged"]);
    assert!(probe_full(&world, &repo).is_some(), "committed tree");
}

#[cfg(unix)]
#[test]
fn probe_full_misses_on_an_unborn_head() {
    let world = World::new("pf-unborn");
    let repo = world.temp.path("repo");
    fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("navori.config.json"), config(OK)).expect("config");
    git(&repo, &["add", "-A"]);
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    assert!(probe_full(&world, &repo).is_none());
}

#[cfg(unix)]
#[test]
fn probe_full_never_answers_from_a_fast_green() {
    let (world, repo) = clean_world("pf-fast", OK);
    assert_eq!(gate(&world, &repo, GateKind::Fast).0, 0);
    assert!(probe_full(&world, &repo).is_none());
}

#[cfg(unix)]
#[test]
fn reuse_green_false_runs_every_time_and_probes_miss() {
    let quality = format!("{OK},\"reuseGreen\":false");
    let (world, repo) = clean_world("pf-off", &quality);
    for _ in 0..2 {
        let (code, stdout) = gate(&world, &repo, GateKind::Full);
        assert_eq!(code, 0, "{stdout}");
        assert!(!stdout.contains("cached"), "{stdout}");
    }
    assert!(probe_full(&world, &repo).is_none());
}

#[cfg(unix)]
#[test]
fn reuse_green_defaults_to_true() {
    let (world, repo) = clean_world("pf-on", OK);
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    assert!(gate(&world, &repo, GateKind::Full).1.contains("cached"));
}

// ---- the outcome of a full run (#2110) ----

fn forced(world: &World, repo: &Path, force: bool) -> (i32, String) {
    let req = GateRun {
        kind: GateKind::Full,
        force,
        cwd: repo,
        process_cwd: &world.temp.path(""),
        env: &world.env,
        now_millis: None,
        lock: LockOptions::default(),
    };
    match run_gate(&req) {
        GateOutcome::Done(done) => (done.exit_code, done.stdout),
        GateOutcome::Delegate(why) => panic!("delegated: {why}"),
    }
}

#[cfg(unix)]
// Divergence: gate-full-last-full-state
#[test]
fn a_red_full_run_drops_the_full_green_of_its_bytes_and_writes_last_full() {
    let world = World::new("last-full");
    let rc = world.temp.path("rc");
    stub(
        &world.temp.path("bin"),
        "npm",
        &format!("exit $(cat {})", rc.display()),
    );
    let repo = world.temp.path("repo");
    init_repo(&repo, &config(OK));
    let last = repo.join(".navori/state/gate/last-full.json");
    let results = repo.join(".navori/state/gate/results.json");

    fs::write(&rc, "0").expect("rc");
    assert_eq!(forced(&world, &repo, false).0, 0);
    assert!(
        fs::read_to_string(&results)
            .expect("results")
            .contains("\"kind\":\"full\"")
    );
    assert!(
        fs::read_to_string(&last)
            .expect("last")
            .contains("\"exitCode\":0")
    );

    // A red on the same bytes: the verdict is unchanged, the green is gone, the slot says red.
    fs::write(&rc, "1").expect("rc");
    let (code, stdout) = forced(&world, &repo, true);
    assert_eq!(code, 1, "{stdout}");
    assert!(!stdout.contains("last-full"), "{stdout}");
    assert!(
        !fs::read_to_string(&results)
            .expect("results")
            .contains("\"kind\":\"full\"")
    );
    let slot = fs::read_to_string(&last).expect("last");
    assert!(
        slot.contains("\"exitCode\":1") && slot.contains("\"log\":\".navori/state/gate/full-"),
        "{slot}"
    );

    // Without the dropped green a plain run executes again instead of answering cached.
    fs::write(&rc, "0").expect("rc");
    let (code, stdout) = forced(&world, &repo, false);
    assert_eq!(code, 0, "{stdout}");
    assert!(!stdout.contains("cached"), "{stdout}");
    assert!(
        fs::read_to_string(&last)
            .expect("last")
            .contains("\"exitCode\":0")
    );
}

// ---- gate identity under a hook (#1990) ----

#[cfg(unix)]
#[test]
fn a_green_recorded_under_a_temporary_index_is_the_plain_runs_green() {
    // `git commit <path>` runs the pre-commit hook with GIT_INDEX_FILE on a temporary index that
    // lacks a tracked-but-ignored file; the record must key on the same bytes a plain run sees.
    let (mut world, repo) = clean_world("idx", OK);
    fs::write(repo.join(".gitignore"), "kept.txt\n").expect("ignore");
    fs::write(repo.join("kept.txt"), "k").expect("kept");
    git(&repo, &["add", "-f", ".gitignore", "kept.txt"]);
    git(&repo, &["commit", "-q", "-m", "kept"]);
    let temp_index = world.temp.path("tmp/next-index");
    let reset = Command::new("git")
        .current_dir(&repo)
        .env("GIT_INDEX_FILE", &temp_index)
        .args(["read-tree", "HEAD"])
        .status()
        .expect("read-tree");
    assert!(reset.success());
    let rm = Command::new("git")
        .current_dir(&repo)
        .env("GIT_INDEX_FILE", &temp_index)
        .args(["rm", "-q", "--cached", "kept.txt"])
        .status()
        .expect("rm");
    assert!(rm.success());
    let plain_env = world.env.clone();
    world
        .env
        .push(os("GIT_INDEX_FILE", &temp_index.to_string_lossy()));
    assert_eq!(gate(&world, &repo, GateKind::Fast).0, 0);
    world.env = plain_env;
    let (code, out) = gate(&world, &repo, GateKind::Fast);
    assert_eq!(code, 0);
    assert!(out.contains("cached"), "{out}");
}

#[cfg(unix)]
#[test]
fn fast_and_full_greens_never_satisfy_each_other() {
    let (world, repo) = clean_world("kinds", OK);
    assert_eq!(gate(&world, &repo, GateKind::Fast).0, 0);
    let (_, full) = gate(&world, &repo, GateKind::Full);
    assert!(!full.contains("cached"), "{full}");
    let (world, repo) = clean_world("kinds2", OK);
    assert_eq!(gate(&world, &repo, GateKind::Full).0, 0);
    let (_, fast) = gate(&world, &repo, GateKind::Fast);
    assert!(!fast.contains("cached"), "{fast}");
}
