//! `receipt batch` on real git repos in a tempdir: a bare origin, a clone whose `batch/x` branch
//! merges member branches that live in linked worktrees, each with a hand-written receipt.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::{BatchOptions, MemberInput, Reason, batch_delta, dirty_path, member_evidence};
use crate::autonomy::merge::{ReceiptState, ReviewState};
use crate::autonomy::sha256_hex;
use crate::process::RealRunner;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct World {
    root: PathBuf,
}

impl World {
    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn repo(&self) -> PathBuf {
        self.path("repo")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false", "-c", "core.fsmonitor=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

/// A bare origin with `dev`, a clone on branch `batch/x` (the batch), and the base files.
fn world() -> World {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = crate::platform::paths::canonical_path(&{
        let dir = std::env::temp_dir().join(format!("navori-batch-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    })
    .expect("canonical");
    let world = World { root };
    git(
        &world.root,
        &["init", "-q", "--bare", "-b", "dev", "origin.git"],
    );
    let repo = world.repo();
    fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "-q", "-b", "dev"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &world.path("origin.git").to_string_lossy(),
        ],
    );
    for (rel, text) in [
        ("a.txt", "a\n"),
        ("b.txt", "b\n"),
        ("crit/c.txt", "c\n"),
        ("bun.lock", "lock\n"),
        (".gitignore", ".navori/state/\n"),
    ] {
        write(&repo, rel, text);
    }
    commit(&repo, "base");
    git(&repo, &["push", "-q", "-u", "origin", "dev"]);
    git(&repo, &["checkout", "-q", "-b", "batch/x"]);
    world
}

/// A member: a linked worktree on `feat-<slug>` from `origin/dev`.
fn member_wt(world: &World, slug: &str) -> PathBuf {
    let wt = world.path(&format!("wt-{slug}"));
    git(
        &world.repo(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("feat-{slug}"),
            &wt.to_string_lossy(),
            "origin/dev",
        ],
    );
    wt
}

/// Writes the member's receipt: `<blob>  <path>` of its HEAD, or `deleted` where it has none.
fn sign(wt: &Path, slug: &str, paths: &[&str]) {
    let mut text = format!("# navori-receipt v2 feature={slug}\n");
    for path in paths {
        let spec = format!("HEAD:{path}");
        let line = if Command::new("git")
            .arg("-C")
            .arg(wt)
            .args(["cat-file", "-e", &spec])
            .status()
            .expect("git")
            .success()
        {
            format!("{}  {path}\n", git(wt, &["rev-parse", &spec]))
        } else {
            format!("deleted  {path}\n")
        };
        text.push_str(&line);
    }
    write(wt, ".navori/state/handoffs/receipt.txt", &text);
}

fn input(wt: &Path, slug: &str) -> MemberInput {
    MemberInput {
        feature: slug.to_owned(),
        branch: format!("feat-{slug}"),
        worktree: wt.to_path_buf(),
        head: git(wt, &["rev-parse", "HEAD"]),
    }
}

/// The validator a test hands in: the evidence is fine, the receipt hash is that of the file.
fn hash_of_receipt(member: &MemberInput) -> Result<String, String> {
    let path = member.worktree.join(".navori/state/handoffs/receipt.txt");
    fs::read(path)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|e| e.to_string())
}

fn run(
    world: &World,
    members: &[MemberInput],
    criticals: &[&str],
    validate: &dyn Fn(&MemberInput) -> Result<String, String>,
) -> Result<super::BatchReport, String> {
    let cwd = world.repo().to_string_lossy().into_owned();
    let criticals: Vec<String> = criticals.iter().map(|c| (*c).to_owned()).collect();
    let env = crate::plan::evidence::process_env();
    batch_delta(
        &BatchOptions {
            feature: "batch-x",
            cwd: &cwd,
            target: "dev",
            criticals: &criticals,
            runner: &RealRunner,
            env: &env,
        },
        members,
        validate,
    )
}

fn merge(world: &World, branches: &[&str]) {
    for branch in branches {
        git(
            &world.repo(),
            &["merge", "-q", "--no-ff", "-m", "merge", branch],
        );
    }
}

fn delta_of(report: &super::BatchReport) -> Vec<(&str, Reason)> {
    report
        .delta
        .iter()
        .map(|(path, reason)| (path.as_str(), reason.clone()))
        .collect()
}

/// Two members touch different files and the batch is just their merge: nothing is left to read.
#[test]
fn receipt_batch_covered_paths_are_not_in_the_delta() {
    let world = world();
    let (a, b) = (member_wt(&world, "a"), member_wt(&world, "b"));
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    write(&b, "f2.txt", "two\n");
    commit(&b, "b");
    sign(&b, "b", &["f2.txt"]);
    merge(&world, &["feat-a", "feat-b"]);
    let report = run(
        &world,
        &[input(&a, "a"), input(&b, "b")],
        &[],
        &hash_of_receipt,
    )
    .expect("report");
    assert!(report.delta.is_empty(), "{:?}", report.delta);
    assert_eq!(
        report.covered,
        [
            ("f1.txt".to_owned(), vec!["a".to_owned()]),
            ("f2.txt".to_owned(), vec!["b".to_owned()]),
        ]
    );
    assert!(report.to_text().contains("delta: none"));
}

/// A file no member touched (a stray change made on the batch branch) is delta.
#[test]
fn receipt_batch_a_path_no_member_touched_is_delta() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    merge(&world, &["feat-a"]);
    write(&world.repo(), "stray.txt", "x\n");
    commit(&world.repo(), "stray");
    let report = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect("report");
    assert_eq!(delta_of(&report), [("stray.txt", Reason::Untouched)]);
    assert_eq!(report.covered.len(), 1);
}

/// An edit on the batch after the merge makes the path differ from the member's record.
#[test]
fn receipt_batch_a_post_merge_edit_is_delta() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    merge(&world, &["feat-a"]);
    write(&world.repo(), "f1.txt", "one, edited\n");
    commit(&world.repo(), "edit");
    let report = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect("report");
    assert_eq!(
        delta_of(&report),
        [("f1.txt", Reason::Differs(vec!["a".to_owned()]))]
    );
}

/// Two members edit the same file; the batch resolves the conflict with its own text: delta,
/// naming both.
#[test]
fn receipt_batch_a_conflict_resolution_is_delta() {
    let world = world();
    let (a, b) = (member_wt(&world, "a"), member_wt(&world, "b"));
    write(&a, "a.txt", "from a\n");
    commit(&a, "a");
    sign(&a, "a", &["a.txt"]);
    write(&b, "a.txt", "from b\n");
    commit(&b, "b");
    sign(&b, "b", &["a.txt"]);
    merge(&world, &["feat-a"]);
    let conflict = Command::new("git")
        .arg("-C")
        .arg(world.repo())
        .args(["merge", "-q", "--no-ff", "-m", "merge", "feat-b"])
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git");
    assert!(!conflict.status.success(), "the merge must conflict");
    write(&world.repo(), "a.txt", "from a and b\n");
    commit(&world.repo(), "resolve");
    let report = run(
        &world,
        &[input(&a, "a"), input(&b, "b")],
        &[],
        &hash_of_receipt,
    )
    .expect("report");
    assert_eq!(
        delta_of(&report),
        [(
            "a.txt",
            Reason::Differs(vec!["a".to_owned(), "b".to_owned()])
        )]
    );
}

/// Branch b is built on branch a: both receipts record a's file with the same bytes, which is
/// covered by both, not delta.
#[test]
fn receipt_batch_stacked_members_cover_the_shared_path() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    let b = world.path("wt-b");
    git(
        &world.repo(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat-b",
            &b.to_string_lossy(),
            "feat-a",
        ],
    );
    write(&b, "f2.txt", "two\n");
    commit(&b, "b");
    sign(&b, "b", &["f1.txt", "f2.txt"]);
    merge(&world, &["feat-b"]);
    let report = run(
        &world,
        &[input(&a, "a"), input(&b, "b")],
        &[],
        &hash_of_receipt,
    )
    .expect("report");
    assert!(report.delta.is_empty(), "{:?}", report.delta);
    assert_eq!(
        report.covered,
        [
            ("f1.txt".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
            ("f2.txt".to_owned(), vec!["b".to_owned()]),
        ]
    );
}

/// Same bytes, another mode: the blob alone would call it covered.
#[cfg(unix)]
#[test]
fn receipt_batch_a_mode_change_is_delta() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "x.sh", "echo\n");
    commit(&a, "a");
    sign(&a, "a", &["x.sh"]);
    merge(&world, &["feat-a"]);
    let script = world.repo().join("x.sh");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod");
    commit(&world.repo(), "chmod");
    let report = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect("report");
    assert_eq!(
        delta_of(&report),
        [("x.sh", Reason::Mode(vec!["a".to_owned()]))]
    );
}

/// A rename is a delete plus an add, and each side is recorded by the member.
#[test]
fn receipt_batch_a_rename_the_member_recorded_is_covered() {
    let world = world();
    let a = member_wt(&world, "a");
    git(&a, &["mv", "b.txt", "renamed.txt"]);
    commit(&a, "rename");
    sign(&a, "a", &["b.txt", "renamed.txt"]);
    merge(&world, &["feat-a"]);
    let report = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect("report");
    assert!(report.delta.is_empty(), "{:?}", report.delta);
    assert_eq!(report.covered.len(), 2);
}

/// One half of a rename resolved differently on the batch is delta.
#[test]
fn receipt_batch_a_rename_resolved_differently_is_delta() {
    let world = world();
    let a = member_wt(&world, "a");
    git(&a, &["mv", "b.txt", "renamed.txt"]);
    commit(&a, "rename");
    sign(&a, "a", &["b.txt", "renamed.txt"]);
    merge(&world, &["feat-a"]);
    write(&world.repo(), "b.txt", "back\n");
    commit(&world.repo(), "restore the old name");
    let report = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect("report");
    assert_eq!(
        delta_of(&report),
        [("b.txt", Reason::Differs(vec!["a".to_owned()]))]
    );
    assert_eq!(report.covered.len(), 1);
}

/// A critical-area path and a lockfile are delta even when a member approved the same bytes.
#[test]
fn receipt_batch_critical_paths_and_lockfiles_are_delta() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "crit/c.txt", "changed\n");
    write(&a, "bun.lock", "lock 2\n");
    write(&a, "plain.txt", "p\n");
    commit(&a, "a");
    sign(&a, "a", &["crit/c.txt", "bun.lock", "plain.txt"]);
    merge(&world, &["feat-a"]);
    let report = run(&world, &[input(&a, "a")], &["crit/"], &hash_of_receipt).expect("report");
    assert_eq!(
        delta_of(&report),
        [
            ("bun.lock", Reason::Lockfile),
            ("crit/c.txt", Reason::Critical)
        ]
    );
    assert_eq!(
        report.covered,
        [("plain.txt".to_owned(), vec!["a".to_owned()])]
    );
}

/// A member whose head the batch does not contain was not merged as reviewed.
#[test]
fn receipt_batch_a_member_that_is_not_an_ancestor_is_refused() {
    let world = world();
    let (a, b) = (member_wt(&world, "a"), member_wt(&world, "b"));
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    write(&b, "f2.txt", "two\n");
    commit(&b, "b");
    sign(&b, "b", &["f2.txt"]);
    merge(&world, &["feat-a"]);
    let refused = run(
        &world,
        &[input(&a, "a"), input(&b, "b")],
        &[],
        &hash_of_receipt,
    )
    .expect_err("b is not merged");
    assert!(
        refused.starts_with("member b: its head ") && refused.contains("not an ancestor"),
        "{refused}"
    );
}

/// A member at the batch HEAD would cover everything: refused.
#[test]
fn receipt_batch_a_member_at_the_batch_head_is_refused() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    git(&world.repo(), &["merge", "-q", "--ff-only", "feat-a"]);
    let refused = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect_err("refused");
    assert!(refused.contains("its head is the batch HEAD"), "{refused}");
}

/// The evidence check's refusal names the member and stops the run.
#[test]
fn receipt_batch_a_member_whose_evidence_is_refused_stops_the_run() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    merge(&world, &["feat-a"]);
    let refused = run(&world, &[input(&a, "a")], &[], &|_| {
        Err("no usable review: review_a.json not found".to_owned())
    })
    .expect_err("refused");
    assert_eq!(
        refused,
        "member a: no usable review: review_a.json not found"
    );
}

/// A receipt re-signed between the validation and the read is not the one validated.
#[test]
fn receipt_batch_a_receipt_that_changed_while_read_is_refused() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    merge(&world, &["feat-a"]);
    let refused =
        run(&world, &[input(&a, "a")], &[], &|_| Ok("0".repeat(64))).expect_err("refused");
    assert!(refused.contains("changed while it was read"), "{refused}");
}

/// No members, or an uncommitted batch, give no delta: it is read from HEAD.
#[test]
fn receipt_batch_needs_members_and_a_committed_batch() {
    let world = world();
    let a = member_wt(&world, "a");
    write(&a, "f1.txt", "one\n");
    commit(&a, "a");
    sign(&a, "a", &["f1.txt"]);
    merge(&world, &["feat-a"]);
    assert!(
        run(&world, &[], &[], &hash_of_receipt)
            .expect_err("no members")
            .contains("no members")
    );
    write(&world.repo(), "dirty.txt", "x\n");
    let refused = run(&world, &[input(&a, "a")], &[], &hash_of_receipt).expect_err("dirty");
    assert!(
        refused.contains("uncommitted changes (dirty.txt)"),
        "{refused}"
    );
}

/// What `navori merge` asks of a member: no review, an unsealed one, or a stale receipt refuse it.
#[test]
fn receipt_batch_member_evidence_needs_a_sealed_review_and_a_current_receipt() {
    let receipt = ReceiptState::Ok {
        hash: "h".to_owned(),
    };
    let checked = ReviewState::Checked {
        correlation: "correlated".to_owned(),
        differs: Vec::new(),
        hash: "r".to_owned(),
    };
    assert_eq!(member_evidence(&checked, &receipt), Ok("h".to_owned()));
    let base_only = ReviewState::Checked {
        correlation: "changed-after-review".to_owned(),
        differs: vec!["base".to_owned()],
        hash: "r".to_owned(),
    };
    assert_eq!(member_evidence(&base_only, &receipt), Ok("h".to_owned()));
    for review in [
        ReviewState::Missing("review_a.json not found".to_owned()),
        ReviewState::NotApproved,
        ReviewState::Unsealed("unsealed".to_owned()),
        ReviewState::TargetMismatch(Some("main".to_owned())),
    ] {
        assert!(member_evidence(&review, &receipt).is_err(), "{review:?}");
    }
    let other = ReviewState::Checked {
        correlation: "changed-after-review".to_owned(),
        differs: vec!["content".to_owned()],
        hash: "r".to_owned(),
    };
    assert!(member_evidence(&other, &receipt).is_err());
    for receipt in [
        ReceiptState::Unavailable("receipt is absent".to_owned()),
        ReceiptState::Stale(vec!["gate".to_owned()]),
        ReceiptState::Findings {
            uncovered: vec!["x".to_owned()],
            drift: Vec::new(),
        },
    ] {
        assert!(member_evidence(&checked, &receipt).is_err(), "{receipt:?}");
    }
}

#[test]
fn dirty_path_assumes_porcelain_v1_entries() {
    // `git status --porcelain=v1 --no-renames -z`: `XY<space>path`, NUL-terminated.
    let out = " M src/a.rs\0?? new file.txt\0A  b.rs\0";
    let paths: Vec<&str> = out.split('\0').filter_map(dirty_path).collect();
    assert_eq!(paths, ["src/a.rs", "new file.txt", "b.rs"]);
    assert_eq!(dirty_path(""), None);
}
