//! The machine-wide heavy-job lock (#1944) against real git repos in a tempdir. Nothing sleeps:
//! the wait hook frees the lock, so a waiter's timing never decides a result.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use navori_core::heavy_lock::{
    Acquired, HOLDER_VAR, Holder, REPORT_EVERY, acquire, acquire_timed, waiting_message,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Repo(PathBuf);

impl Repo {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("navori-heavy-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("repo dir");
        let dir = fs::canonicalize(dir).expect("canonical");
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("git init");
        assert!(status.success());
        Self(dir)
    }

    fn lock(&self) -> PathBuf {
        self.0.join(".git/navori-heavy.lock")
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect()
}

fn body(pid: u32) -> String {
    format!(
        "{{\"v\":1,\"pid\":{pid},\"job\":\"oracle:rust\",\"worktree\":\"/wt-a\",\"since\":\"2026-12-06T10:00:00.000Z\"}}\n"
    )
}

fn plant(repo: &Repo, text: &str) {
    fs::create_dir_all(repo.lock().parent().expect("parent")).expect("lock dir");
    fs::write(repo.lock(), text).expect("plant");
}

fn no_wait() -> impl FnMut(&Holder) {
    |_| panic!("must not wait")
}

/// The pid of a process that has exited and been reaped.
fn dead_pid() -> u32 {
    let mut child = Command::new("true")
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn");
    let pid = child.id();
    child.wait().expect("reap");
    pid
}

#[test]
fn a_free_lock_is_held_with_a_json_body_and_released_on_drop() {
    let repo = Repo::new();
    let Acquired::Held(guard) = acquire(&repo.0, "gate full", &[], &mut no_wait()) else {
        panic!("not held");
    };
    let text = fs::read_to_string(repo.lock()).expect("lock body");
    assert!(text.ends_with('\n'));
    let value: serde_json::Value = serde_json::from_str(text.trim()).expect("json");
    assert_eq!(value["v"], 1);
    assert_eq!(value["pid"], std::process::id());
    assert_eq!(value["job"], "gate full");
    assert_eq!(
        value["worktree"],
        navori_core::platform::paths::to_key(&repo.0).as_str()
    );
    let since = value["since"].as_str().expect("since");
    assert!(since.len() == 24 && since.ends_with('Z') && since.as_bytes()[19] == b'.');
    assert_eq!(guard.pid(), std::process::id());
    drop(guard);
    assert!(!repo.lock().exists());
    let leftovers: Vec<_> = fs::read_dir(repo.0.join(".git"))
        .expect("dir")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| name.to_string_lossy().starts_with("navori"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_live_holder_is_named_to_the_wait_hook_and_the_lock_is_taken_once_freed() {
    let repo = Repo::new();
    plant(&repo, &body(std::process::id()));
    let mut seen: Vec<Holder> = Vec::new();
    let lock = repo.lock();
    let mut wait = |holder: &Holder| {
        seen.push(holder.clone());
        fs::remove_file(&lock).expect("free");
    };
    let outcome = acquire(&repo.0, "gate full", &[], &mut wait);
    assert!(matches!(outcome, Acquired::Held(_)));
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].pid, std::process::id());
    assert_eq!(seen[0].job, "oracle:rust");
    assert_eq!(seen[0].worktree, "/wt-a");
    assert_eq!(
        waiting_message(&seen[0]),
        format!(
            "navori heavy-lock: waiting for \"oracle:rust\" (pid {}, worktree /wt-a, since 10:00:00) — NAVORI_HEAVY_LOCK=off to skip",
            std::process::id()
        )
    );
}

#[test]
fn the_wait_for_the_same_holder_is_reported_every_five_minutes() {
    let repo = Repo::new();
    plant(&repo, &body(std::process::id()));
    let lock = repo.lock();
    let clock = std::cell::Cell::new(Duration::ZERO);
    let mut polls = 0;
    let mut lines: Vec<String> = Vec::new();
    let acquired = acquire_timed(
        &repo.0,
        "oracle:rust",
        &env(&[]),
        &mut |_| {
            polls += 1;
            clock.set(clock.get() + Duration::from_secs(120));
            if polls == 6 {
                fs::remove_file(&lock).expect("free");
            }
        },
        &mut || clock.get(),
        &mut |line| lines.push(line.to_owned()),
    );
    assert!(matches!(acquired, Acquired::Held(_)));
    // Waited 0, 2, 4 (no report), 6 (report), 8, 10 (no report), then free at 12.
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("waiting for"));
    assert_eq!(
        lines[1],
        format!(
            "navori heavy-lock: still waiting for \"oracle:rust\" (pid {}) after 6 min",
            std::process::id()
        )
    );
    assert_eq!(REPORT_EVERY, Duration::from_secs(300));
}

#[test]
fn a_dead_holder_is_stolen_without_waiting() {
    let repo = Repo::new();
    plant(&repo, &body(dead_pid()));
    let Acquired::Held(_guard) = acquire(&repo.0, "gate full", &[], &mut no_wait()) else {
        panic!("not stolen");
    };
    let text = fs::read_to_string(repo.lock()).expect("body");
    assert!(text.contains(&format!("\"pid\":{}", std::process::id())));
}

#[test]
fn an_unparseable_body_is_stale() {
    let repo = Repo::new();
    plant(&repo, "garbage\n");
    assert!(matches!(
        acquire(&repo.0, "gate full", &[], &mut no_wait()),
        Acquired::Held(_)
    ));
}

#[test]
fn a_foreign_version_is_stale() {
    let repo = Repo::new();
    plant(
        &repo,
        &body(std::process::id()).replace("\"v\":1", "\"v\":2"),
    );
    assert!(matches!(
        acquire(&repo.0, "gate full", &[], &mut no_wait()),
        Acquired::Held(_)
    ));
}

#[test]
fn the_holder_variable_matching_the_file_passes_through_and_leaves_it_untouched() {
    let repo = Repo::new();
    let text = body(std::process::id());
    plant(&repo, &text);
    let vars = env(&[(HOLDER_VAR, &std::process::id().to_string())]);
    assert!(matches!(
        acquire(&repo.0, "gate full", &vars, &mut no_wait()),
        Acquired::Nested
    ));
    assert_eq!(fs::read_to_string(repo.lock()).expect("body"), text);
}

#[test]
fn a_holder_variable_that_does_not_match_the_file_is_ignored() {
    let repo = Repo::new();
    plant(&repo, &body(std::process::id()));
    let vars = env(&[(HOLDER_VAR, "1")]);
    let lock = repo.lock();
    let mut waited = false;
    let mut wait = |_: &Holder| {
        waited = true;
        fs::remove_file(&lock).expect("free");
    };
    assert!(matches!(
        acquire(&repo.0, "gate full", &vars, &mut wait),
        Acquired::Held(_)
    ));
    assert!(waited);
}

#[test]
fn the_variable_with_a_free_lock_does_not_skip_it() {
    let repo = Repo::new();
    let vars = env(&[(HOLDER_VAR, "1")]);
    assert!(matches!(
        acquire(&repo.0, "gate full", &vars, &mut no_wait()),
        Acquired::Held(_)
    ));
}

#[test]
fn off_and_ci_bypass_the_lock() {
    let repo = Repo::new();
    plant(&repo, &body(std::process::id()));
    for vars in [
        env(&[("NAVORI_HEAVY_LOCK", "off")]),
        env(&[("GITHUB_ACTIONS", "true")]),
    ] {
        assert!(matches!(
            acquire(&repo.0, "gate full", &vars, &mut no_wait()),
            Acquired::Unlocked
        ));
    }
}

#[test]
fn outside_git_the_job_runs_unlocked() {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("navori-heavy-nogit-{}-{n}", std::process::id()));
    fs::create_dir_all(&dir).expect("dir");
    let outcome = acquire(
        &dir,
        "gate full",
        &env(&[("GIT_CEILING_DIRECTORIES", "/")]),
        &mut no_wait(),
    );
    let _ = fs::remove_dir_all(&dir);
    assert!(matches!(outcome, Acquired::Unlocked));
}

#[test]
fn release_does_not_delete_a_file_owned_by_another_pid() {
    let repo = Repo::new();
    let Acquired::Held(guard) = acquire(&repo.0, "gate full", &[], &mut no_wait()) else {
        panic!("not held");
    };
    let theirs = body(std::process::id() + 1);
    fs::write(repo.lock(), &theirs).expect("overwrite");
    drop(guard);
    assert_eq!(fs::read_to_string(repo.lock()).expect("body"), theirs);
}

#[test]
fn a_worktree_shares_the_lock_of_its_main_checkout() {
    let repo = Repo::new();
    for args in [
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ][..],
        &["worktree", "add", "-q", "-b", "feat", "wt"][..],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&repo.0)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("git");
        assert!(status.success(), "{args:?}");
    }
    plant(&repo, &body(std::process::id()));
    let lock = repo.lock();
    let mut waited = false;
    let mut wait = |_: &Holder| {
        waited = true;
        fs::remove_file(&lock).expect("free");
    };
    let wt: &Path = &repo.0.join("wt");
    assert!(matches!(
        acquire(wt, "gate full", &[], &mut wait),
        Acquired::Held(_)
    ));
    assert!(waited);
}
