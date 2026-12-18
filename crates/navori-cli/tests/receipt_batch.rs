//! `navori receipt batch` on the built binary: the refusals that read the real review of a member
//! worktree (the delta itself is pinned in `navori-core`, `diagnose::receipt_batch`).

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es"}"#;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct World {
    root: PathBuf,
}

impl World {
    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()?;
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// A bare origin, a clone on `batch/x` and a member worktree `wt-a` on `feat-a` with one commit
/// and NO review or receipt.
fn world() -> Result<World, Box<dyn Error>> {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = navori_core::platform::paths::canonical_path(&{
        let dir = std::env::temp_dir().join(format!("navori-batch-cli-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir)?;
        dir
    })?;
    let world = World { root };
    git(
        &world.root,
        &["init", "-q", "--bare", "-b", "dev", "origin.git"],
    )?;
    let repo = world.repo();
    fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "dev"])?;
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &world.root.join("origin.git").to_string_lossy(),
        ],
    )?;
    fs::write(repo.join("navori.config.json"), CONFIG)?;
    fs::write(repo.join(".gitignore"), ".navori/state/\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "base"])?;
    git(&repo, &["push", "-q", "-u", "origin", "dev"])?;
    git(&repo, &["checkout", "-q", "-b", "batch/x"])?;
    let wt = world.root.join("wt-a");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat-a",
            &wt.to_string_lossy(),
            "origin/dev",
        ],
    )?;
    fs::write(wt.join("f1.txt"), "one\n")?;
    git(&wt, &["add", "-A"])?;
    git(&wt, &["commit", "-q", "-m", "a"])?;
    Ok(world)
}

fn batch(world: &World, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(BIN)
        .args(["receipt", "batch", "batch-x"])
        .args(args)
        .arg("--cwd")
        .arg(world.repo())
        .env("NO_COLOR", "1")
        .output()?)
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A member with a commit and no review at all is refused on any host: `check_receipt` alone
/// would let a Claude host pass it.
#[test]
fn receipt_batch_a_member_without_a_review_is_refused() -> TestResult {
    let world = world()?;
    git(
        &world.repo(),
        &["merge", "-q", "--no-ff", "-m", "merge", "feat-a"],
    )?;
    let out = batch(&world, &["--member", "a=feat-a"])?;
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(
        stderr(&out).starts_with("ERROR: member a: no usable review"),
        "{}",
        stderr(&out)
    );
    assert!(out.stdout.is_empty());
    Ok(())
}

/// The command writes nothing: no manifest, no state in either worktree.
#[test]
fn receipt_batch_a_refusal_writes_no_state() -> TestResult {
    let world = world()?;
    git(
        &world.repo(),
        &["merge", "-q", "--no-ff", "-m", "merge", "feat-a"],
    )?;
    batch(&world, &["--member", "a=feat-a"])?;
    assert!(!world.repo().join(".navori/state").exists());
    assert!(!world.root.join("wt-a/.navori/state").exists());
    Ok(())
}

/// A member branch with no linked worktree cannot be read: the batch is checked before the
/// worktree is removed.
#[test]
fn receipt_batch_a_member_without_a_worktree_is_refused() -> TestResult {
    let world = world()?;
    let out = batch(&world, &["--member", "a=no-such-branch"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("member a: there is no single linked worktree on no-such-branch"),
        "{}",
        stderr(&out)
    );
    Ok(())
}

/// Usage errors and the group listing.
#[test]
fn receipt_batch_usage_and_group_listing() -> TestResult {
    let world = world()?;
    let missing = batch(&world, &[])?;
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("Missing required argument: --member"));
    let bad = batch(&world, &["--member", "no-equals"])?;
    assert_eq!(bad.status.code(), Some(1));
    assert!(stderr(&bad).contains("--member must be <slug>=<branch>"));
    let group = Command::new(BIN)
        .arg("receipt")
        .env("NO_COLOR", "1")
        .output()?;
    assert!(String::from_utf8_lossy(&group.stdout).contains("batch"));
    Ok(())
}
