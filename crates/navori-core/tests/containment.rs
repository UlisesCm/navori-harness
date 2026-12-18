//! Path containment of the commit step: a path that resolves outside the repository (or a link at
//! a destination) is refused before anything is backed up or written; the backup store stays
//! apart from the repository; the whole-plan preflight names every path an apply touches.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
#![allow(
    clippy::expect_used,
    reason = "a failed fixture step is the test failing"
)]

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use navori_core::backup::{BackupStore, local_now, repo_and_store_fs};
use navori_core::commit::{CommitError, CommitInput, commit_writes};
use navori_core::config;
use navori_core::contain::{Kind, RepoRoot, Scope};
use navori_core::fs::{FileId, Fs, Op, RealFs, RecordingFs};
use navori_core::markers::InjectStatus;
use navori_core::render::collect::{DiskView, PendingWrite};
use navori_core::render::command::{Apply, RenderOptions, plan_render, run_render};
use navori_core::render::context::Lang;
use navori_core::render::monorepo::WorkspaceMode;
use navori_core::render::retirements::PendingRemoval;

/// `base/{repo,outside,store}`, canonical, removed on drop.
struct Fixture {
    base: PathBuf,
    repo: PathBuf,
    outside: PathBuf,
    store: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("navori-contain-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for dir in ["repo", "outside", "store"] {
            std::fs::create_dir_all(base.join(dir)).expect("fixture dir");
        }
        let base = std::fs::canonicalize(&base).expect("canonical");
        Self {
            repo: base.join("repo"),
            outside: base.join("outside"),
            store: base.join("store"),
            base,
        }
    }

    fn fs(&self) -> (RealFs, RealFs) {
        let backups = BackupStore::new(Ok(self.store.clone()), 1);
        repo_and_store_fs(&self.repo, &backups).expect("scoped filesystems")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn write_of(rel: &str) -> PendingWrite {
    PendingWrite {
        rel_path: rel.to_owned(),
        content: "new\n".to_owned(),
        status: InjectStatus::Updated,
        chmod_exec: false,
    }
}

fn removal_of(rel: &str) -> PendingRemoval {
    PendingRemoval {
        rel_path: rel.to_owned(),
        recursive: false,
    }
}

fn commit(
    fixture: &Fixture,
    pending: &mut [PendingWrite],
    removals: &[PendingRemoval],
    best_effort: bool,
) -> Result<navori_core::commit::Committed, CommitError> {
    let (mut repo, mut store) = fixture.fs();
    let mut backups = BackupStore::new(Ok(fixture.store.clone()), 1);
    let now = local_now();
    let input = CommitInput {
        cwd: &fixture.repo,
        backup_exclude: &[],
        dry_run: false,
        write_last: None,
        engine_label: None,
        removals_best_effort: best_effort,
        lang: Lang::En,
        now: &now,
    };
    commit_writes(
        &mut repo,
        &mut store,
        &mut backups,
        pending,
        removals,
        &input,
    )
}

fn is_empty_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

#[test]
fn commit_containment_refuses_a_linked_dir_before_any_backup_or_write() {
    let f = Fixture::new("commit-linked");
    std::fs::create_dir_all(f.repo.join(".claude")).expect("dir");
    symlink(&f.outside, f.repo.join(".claude/scripts")).expect("link");
    std::fs::write(f.outside.join("check.sh"), "keep\n").expect("outside file");
    let mut pending = vec![write_of("CLAUDE.md"), write_of(".claude/scripts/check.sh")];
    let result = commit(&f, &mut pending, &[], false);
    let Err(CommitError::Write {
        message,
        backup_path,
    }) = result
    else {
        panic!("the batch must be refused: {result:?}");
    };
    assert!(backup_path.is_none());
    assert!(message.contains(".claude/scripts/check.sh"), "{message}");
    assert_eq!(
        std::fs::read_to_string(f.outside.join("check.sh")).expect("read"),
        "keep\n"
    );
    assert!(
        !f.repo.join("CLAUDE.md").exists(),
        "nothing else is written"
    );
    assert!(is_empty_dir(&f.store), "no backup was taken");
}

// Divergence: path-containment
#[test]
fn commit_containment_dangling_leaf_refuses_the_whole_batch() {
    let f = Fixture::new("commit-dangling");
    symlink(f.outside.join("missing"), f.repo.join("a.md")).expect("link");
    let mut pending = vec![write_of("b.md"), write_of("a.md")];
    let result = commit(&f, &mut pending, &[], false);
    assert!(
        matches!(result, Err(CommitError::Write { .. })),
        "{result:?}"
    );
    assert!(!f.repo.join("b.md").exists());
    assert!(
        !f.outside.join("missing").exists(),
        "nothing created behind the link"
    );
    assert!(
        std::fs::symlink_metadata(f.repo.join("a.md"))
            .expect("lstat")
            .is_symlink(),
        "the link is left alone"
    );
    assert!(is_empty_dir(&f.store));
}

#[test]
fn commit_containment_removals_never_follow_a_linked_dir() {
    for best_effort in [false, true] {
        let f = Fixture::new(&format!("commit-remove-{best_effort}"));
        std::fs::create_dir_all(f.repo.join(".claude")).expect("dir");
        std::fs::write(f.outside.join("old.sh"), "keep\n").expect("outside file");
        symlink(&f.outside, f.repo.join(".claude/scripts")).expect("link");
        let result = commit(
            &f,
            &mut [],
            &[removal_of(".claude/scripts/old.sh")],
            best_effort,
        );
        if best_effort {
            assert!(
                result.is_ok(),
                "a refused best-effort removal is skipped: {result:?}"
            );
        } else {
            assert!(
                matches!(result, Err(CommitError::Write { .. })),
                "{result:?}"
            );
        }
        assert!(
            f.outside.join("old.sh").is_file(),
            "best_effort={best_effort}"
        );
    }
}

#[test]
fn backup_containment_copy_skips_nested_links() {
    let f = Fixture::new("backup-links");
    std::fs::create_dir_all(f.repo.join(".claude/agents")).expect("dir");
    std::fs::write(f.repo.join(".claude/agents/a.md"), "mine\n").expect("file");
    std::fs::write(f.outside.join("secret.txt"), "not the repo's\n").expect("outside file");
    symlink(&f.outside, f.repo.join(".claude/linked")).expect("dir link");
    symlink(
        f.outside.join("secret.txt"),
        f.repo.join(".claude/file-link"),
    )
    .expect("file link");
    let (mut repo, mut store) = f.fs();
    let _ = &mut repo;
    let mut backups = BackupStore::new(Ok(f.store.clone()), 1);
    let handle = backups
        .create(
            &mut store,
            &f.repo,
            &[".claude".to_owned()],
            &[],
            &local_now(),
        )
        .expect("backup");
    assert_eq!(handle.files, vec![".claude/agents/a.md".to_owned()]);
    assert!(!handle.path.join(".claude/linked").exists());
    assert!(!handle.path.join(".claude/file-link").exists());
}

#[test]
fn apply_containment_unresolved_store_does_not_fail_a_render_that_needs_no_backup() {
    let f = Fixture::new("store-unresolved");
    let backups = BackupStore::new(Err("no home directory".to_owned()), 1);
    let (mut repo, mut store) = repo_and_store_fs(&f.repo, &backups).expect("lazy store");
    repo.mkdir_all(&f.repo.join("dir"))
        .expect("the repo side works");
    let refused = store.mkdir_all(&f.base.join("elsewhere"));
    assert!(refused.is_err(), "the unresolved store admits nothing");
}

#[test]
fn apply_containment_refuses_backup_root_equal_inside_or_containing_the_repo() {
    let f = Fixture::new("store-overlap");
    let roots = [
        f.repo.clone(),
        f.repo.join(".navori/backups"),
        f.base.clone(),
        PathBuf::from("/"),
    ];
    for root in roots {
        let backups = BackupStore::new(Ok(root.clone()), 1);
        let result = repo_and_store_fs(&f.repo, &backups);
        assert!(result.is_err(), "{} must be refused", root.display());
    }
}

#[test]
fn render_containment_managed_dir_linked_into_backup_root_is_refused() {
    let f = Fixture::new("linked-into-store");
    std::fs::create_dir_all(f.repo.join(".claude")).expect("dir");
    symlink(&f.store, f.repo.join(".claude/hooks")).expect("link");
    let mut pending = vec![write_of(".claude/hooks/guard.sh")];
    let result = commit(&f, &mut pending, &[], false);
    assert!(
        matches!(result, Err(CommitError::Write { .. })),
        "{result:?}"
    );
    assert!(
        is_empty_dir(&f.store),
        "the store was not written through the link"
    );
}

#[test]
fn render_containment_backup_root_itself_a_link_still_works() {
    let f = Fixture::new("store-is-link");
    let real = f.base.join("real-store");
    std::fs::create_dir_all(&real).expect("real store");
    let linked = f.base.join("linked-store");
    symlink(&real, &linked).expect("link");
    std::fs::write(f.repo.join("a.md"), "old\n").expect("file");
    let backups = BackupStore::new(Ok(linked.clone()), 1);
    let (mut repo, mut store) = repo_and_store_fs(&f.repo, &backups).expect("scoped");
    let mut backups = BackupStore::new(Ok(linked), 1);
    let mut pending = vec![write_of("a.md")];
    let now = local_now();
    let input = CommitInput {
        cwd: &f.repo,
        backup_exclude: &[],
        dry_run: false,
        write_last: None,
        engine_label: None,
        removals_best_effort: false,
        lang: Lang::En,
        now: &now,
    };
    let done = commit_writes(
        &mut repo,
        &mut store,
        &mut backups,
        &mut pending,
        &[],
        &input,
    )
    .expect("commit");
    assert!(done.backup_path.is_some());
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.md")).expect("read"),
        "new\n"
    );
    assert_eq!(std::fs::read_dir(&real).expect("store").count(), 1);
}

#[test]
fn containment_wrappers_forward_admit() {
    let f = Fixture::new("admit");
    let repo = RepoRoot::new(&f.repo).expect("root");
    let recorder = RecordingFs::scoped(Scope::Repo(repo));
    assert!(recorder.admit(&f.repo.join("a.md"), Kind::Write).is_ok());
    assert!(
        recorder
            .admit(&f.outside.join("a.md"), Kind::Write)
            .is_err()
    );
}

/// A real filesystem that records which creation call the atomic writer used.
struct Spy {
    inner: RealFs,
    created: Vec<&'static str>,
}

impl Fs for Spy {
    fn admit(&self, path: &Path, kind: Kind) -> std::io::Result<()> {
        self.inner.admit(path, kind)
    }
    fn create(&mut self, path: &Path, mode: u32) -> std::io::Result<FileId> {
        self.created.push("create");
        self.inner.create(path, mode)
    }
    fn create_new(&mut self, path: &Path, mode: u32) -> std::io::Result<FileId> {
        self.created.push("create_new");
        self.inner.create_new(path, mode)
    }
    fn write(&mut self, file: FileId, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.write(file, bytes)
    }
    fn fsync(&mut self, file: FileId) -> std::io::Result<()> {
        self.inner.fsync(file)
    }
    fn close(&mut self, file: FileId) -> std::io::Result<()> {
        self.inner.close(file)
    }
    fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.inner.rename(from, to)
    }
    fn remove(&mut self, path: &Path, recursive: bool) -> std::io::Result<()> {
        self.inner.remove(path, recursive)
    }
    fn mkdir_all(&mut self, path: &Path) -> std::io::Result<()> {
        self.inner.mkdir_all(path)
    }
    fn copy(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.inner.copy(from, to)
    }
    fn chmod(&mut self, path: &Path, mode: u32) -> std::io::Result<()> {
        self.inner.chmod(path, mode)
    }
    fn append(&mut self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        self.inner.append(path, bytes)
    }
    fn remove_empty_dir(&mut self, path: &Path) -> std::io::Result<()> {
        self.inner.remove_empty_dir(path)
    }
}

#[test]
fn containment_atomic_temp_is_created_exclusively() {
    let f = Fixture::new("atomic-temp");
    let mut spy = Spy {
        inner: f.fs().0,
        created: Vec::new(),
    };
    navori_core::fs::write_file_atomic(&mut spy, &f.repo.join("a.md"), "x").expect("write");
    assert_eq!(spy.created, vec!["create_new"]);
    // The scoped writer refuses a destination that is a link and leaves no temporary behind.
    symlink(f.outside.join("t"), f.repo.join("l.md")).expect("link");
    let scope = Scope::Repo(RepoRoot::new(&f.repo).expect("root"));
    assert!(navori_core::atomic::write_file_atomic(&scope, &f.repo.join("l.md"), b"x").is_err());
    let names: Vec<String> = std::fs::read_dir(&f.repo)
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.contains(".navori.tmp.")),
        "{names:?}"
    );
}

const MONOREPO: &str = r#"{
  "name": "demo",
  "preset": "custom",
  "language": "en",
  "engines": ["claude", "codex"],
  "monorepo": {
    "enabled": true,
    "tool": "pnpm",
    "workspaceHarness": "full",
    "workspaces": [{ "name": "api", "path": "apps/api", "preset": "custom" }]
  }
}"#;

#[test]
fn containment_preflight_targets_cover_every_recorded_repo_mutation() {
    let f = Fixture::new("targets");
    std::fs::create_dir_all(f.repo.join("apps/api")).expect("workspace");
    std::fs::write(f.repo.join("navori.config.json"), MONOREPO).expect("config");
    let config = config::read(MONOREPO.as_bytes()).expect("config parses");
    let options = RenderOptions {
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    let view = DiskView(&f.repo);
    let plan = plan_render(&view, &config, &f.repo, &options).expect("plan");
    let targets: Vec<PathBuf> = plan
        .mutation_targets(&f.repo)
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    assert!(!targets.is_empty());

    let root = RepoRoot::new(&f.repo).expect("root");
    let mut repo = RecordingFs::scoped(Scope::Repo(root));
    let mut store = RecordingFs::default();
    let mut backups = BackupStore::new(Ok(f.store.clone()), 1);
    let now = local_now();
    let mut apply = Apply::new(&mut repo, &mut store, &mut backups, &now);
    run_render(&view, &config, &f.repo, &options, Some(&mut apply)).expect("apply");

    let temporary = |path: &Path| {
        path.file_name()
            .is_some_and(|n| n.to_string_lossy().contains(".navori.tmp."))
    };
    let mut touched: Vec<&Path> = Vec::new();
    for op in &repo.ops {
        match op {
            Op::Create { path, .. }
            | Op::Remove { path, .. }
            | Op::Chmod { path, .. }
            | Op::Append { path, .. }
            | Op::RemoveDir { path } => touched.push(path),
            Op::Rename { to, .. } | Op::Copy { to, .. } => touched.push(to),
            Op::Write { .. } | Op::Fsync { .. } | Op::Close { .. } | Op::MkdirAll { .. } => {}
        }
    }
    let missing: Vec<&&Path> = touched
        .iter()
        .filter(|path| !temporary(path) && !targets.iter().any(|t| t == **path))
        .collect();
    assert!(missing.is_empty(), "not in the preflight: {missing:?}");
    assert!(
        touched.iter().any(|p| p.ends_with("apps/api/CLAUDE.md")),
        "the workspace was written"
    );
}

#[test]
fn a_root_that_does_not_exist_yet_resolves_through_its_deepest_ancestor() {
    let f = Fixture::new("missing-root");
    let root = RepoRoot::new_or_missing(&f.repo.join("a").join("b")).expect("root");
    assert_eq!(
        root.path(),
        std::fs::canonicalize(&f.repo)
            .expect("canon")
            .join("a")
            .join("b")
    );
    assert!(
        RepoRoot::new(&f.repo.join("a")).is_err(),
        "strict stays strict"
    );
}
