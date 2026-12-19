//! `navori worktree reclaim` (spec 0082, R6) on the built binary, with a recorded `gh` on `PATH`
//! (a script that answers `pr list --state merged` from a file), a local bare origin and real
//! linked worktrees under `<main>/.claude/worktrees`.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use navori_core::process::RealRunner;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    cmd
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = git_cmd(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = git_cmd(dir).args(args).stderr(Stdio::null()).output()?;
    assert!(out.status.success(), "git {args:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// Installs `body` as an executable through `/bin/cp`, so no descriptor open for writing here is
/// inherited by a forked child (ETXTBSY on exec).
fn executable(path: &Path, body: &str) -> TestResult {
    let staged = path.with_extension("staged");
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    fs::remove_file(&staged)?;
    assert!(status.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

struct World {
    repo: PathBuf,
    bin: PathBuf,
    stub: PathBuf,
    /// `(branch, headRefOid)` of the PRs the recorded `gh` reports as merged.
    merged: Vec<(String, String)>,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
            .join(format!("reclaim-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (repo, bin, stub) = (root.join("repo"), root.join("bin"), root.join("stub"));
        for dir in [&repo, &bin, &stub] {
            fs::create_dir_all(dir)?;
        }
        git(&root, &["init", "--bare", "-q", "origin.git"])?;
        git(&repo, &["init", "-q", "-b", "dev"])?;
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                root.join("origin.git").to_str().ok_or("utf8")?,
            ],
        )?;
        fs::write(repo.join("README"), "x\n")?;
        git(&repo, &["add", "."])?;
        git(&repo, &["commit", "-q", "-m", "init"])?;
        git(&repo, &["push", "-q", "origin", "dev"])?;
        let world = Self {
            repo,
            bin,
            stub,
            merged: Vec::new(),
        };
        world.gh_merged()?;
        Ok(world)
    }

    fn wt(&self, name: &str) -> PathBuf {
        self.repo.join(".claude/worktrees").join(name)
    }

    /// A worktree on `feat/<name>` with one commit, pushed with its upstream set. Returns its head.
    fn worktree(&self, name: &str) -> Result<String, Box<dyn Error>> {
        let path = self.wt(name);
        git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &format!("feat/{name}"),
                path.to_str().ok_or("utf8")?,
                "dev",
            ],
        )?;
        fs::write(path.join("f.txt"), format!("{name}\n"))?;
        git(&path, &["add", "f.txt"])?;
        git(&path, &["commit", "-q", "-m", name])?;
        git(
            &path,
            &["push", "-q", "-u", "origin", &format!("feat/{name}")],
        )?;
        git_out(&path, &["rev-parse", "HEAD"])
    }

    /// The recorded `gh`: answers `pr list` from `prs.json`, anything else fails.
    fn gh_merged(&self) -> TestResult {
        let items: Vec<String> = self
            .merged
            .iter()
            .enumerate()
            .map(|(n, (branch, oid))| {
                format!(
                    r#"{{"number":{},"headRefName":"{branch}","headRefOid":"{oid}"}}"#,
                    n + 1
                )
            })
            .collect();
        fs::write(self.stub.join("prs.json"), format!("[{}]", items.join(",")))?;
        let body = format!(
            "#!/bin/sh\n\
             echo \"$@\" >> '{stub}/gh.log'\n\
             case \"$1 $2\" in\n\
               \"pr list\") cat '{stub}/prs.json' ;;\n\
               *) exit 1 ;;\n\
             esac\n",
            stub = self.stub.display()
        );
        executable(&self.bin.join("gh"), &body)
    }

    fn merged_at(&mut self, name: &str, oid: &str) -> TestResult {
        self.merged.push((format!("feat/{name}"), oid.to_owned()));
        self.gh_merged()
    }

    fn command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new(BIN);
        cmd.current_dir(dir)
            .env_clear()
            .env("HOME", &self.stub)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, dir: &Path, args: &[&str]) -> (bool, String, String) {
        let out = self
            .command(dir)
            .args(["worktree", "reclaim"])
            .args(args)
            .output()
            .unwrap_or_else(|error| panic!("cannot run the binary: {error}"));
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn branch_exists(&self, name: &str) -> bool {
        git_cmd(&self.repo)
            .args([
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/feat/{name}"),
            ])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// The line of `out` that mentions the worktree `name`.
fn line<'a>(out: &'a str, name: &str) -> &'a str {
    out.lines()
        .find(|l| l.contains(&format!(".claude/worktrees/{name}")))
        .unwrap_or_else(|| panic!("no line for {name} in:\n{out}"))
}

#[test]
fn merged_clean_pushed_same_head_is_removed_and_its_branch_deleted() -> TestResult {
    let mut world = World::new("ok")?;
    let head = world.worktree("ok")?;
    world.merged_at("ok", &head)?;
    let (ok, out, err) = world.run(&world.repo, &[]);
    assert!(ok, "{err}");
    assert!(line(&out, "ok").starts_with("removed "), "{out}");
    assert!(!world.wt("ok").exists());
    assert!(!world.branch_exists("ok"));
    assert!(out.contains("removed 1, kept 0"), "{out}");
    let listing = git_out(&world.repo, &["worktree", "list"])?;
    assert!(!listing.contains("worktrees/ok"), "pruned: {listing}");
    Ok(())
}

#[test]
fn every_unsafe_shape_is_kept_and_named_while_the_safe_one_goes() -> TestResult {
    let mut world = World::new("mix")?;
    for name in [
        "ok",
        "dirty",
        "untracked",
        "unpushed",
        "after",
        "open",
        "noup",
        "gone",
        "locked",
    ] {
        let head = world.worktree(name)?;
        if name != "open" {
            world.merged_at(name, &head)?;
        }
    }
    // Dirty: a tracked file edited.
    fs::write(world.wt("dirty").join("f.txt"), "changed\n")?;
    // Untracked file only.
    fs::write(world.wt("untracked").join("new.txt"), "n\n")?;
    // A commit that was not pushed.
    fs::write(world.wt("unpushed").join("g.txt"), "g\n")?;
    git(&world.wt("unpushed"), &["add", "g.txt"])?;
    git(&world.wt("unpushed"), &["commit", "-q", "-m", "late"])?;
    // A commit made and pushed AFTER the merge: clean, pushed, but the head differs.
    fs::write(world.wt("after").join("h.txt"), "h\n")?;
    git(&world.wt("after"), &["add", "h.txt"])?;
    git(&world.wt("after"), &["commit", "-q", "-m", "after merge"])?;
    git(&world.wt("after"), &["push", "-q"])?;
    // No upstream at all, and a local commit past the merged head.
    git(&world.wt("noup"), &["branch", "--unset-upstream"])?;
    fs::write(world.wt("noup").join("i.txt"), "i\n")?;
    git(&world.wt("noup"), &["add", "i.txt"])?;
    git(&world.wt("noup"), &["commit", "-q", "-m", "local only"])?;
    // The forge deleted the remote branch after the merge and the remote was pruned (#2165).
    git(
        &world.repo,
        &["push", "-q", "origin", "--delete", "feat/gone"],
    )?;
    git(&world.repo, &["fetch", "-q", "--prune", "origin"])?;
    // Locked by its owner: never touched, even when everything else passes.
    git(
        &world.repo,
        &[
            "worktree",
            "lock",
            world.wt("locked").to_str().ok_or("utf8")?,
        ],
    )?;

    let (ok, out, err) = world.run(&world.repo, &[]);
    assert!(ok, "{err}");
    assert!(line(&out, "ok").starts_with("removed "), "{out}");
    assert!(line(&out, "dirty").contains("kept") && line(&out, "dirty").contains("uncommitted"));
    assert!(line(&out, "untracked").contains("untracked"));
    assert!(line(&out, "unpushed").contains("1 commit(s) not pushed"));
    assert!(line(&out, "after").contains("commits after the merge"));
    assert!(line(&out, "open").contains("PR is not merged"));
    assert!(line(&out, "noup").contains("no upstream"));
    assert!(line(&out, "gone").starts_with("removed "), "{out}");
    assert!(line(&out, "locked").contains("locked"), "{out}");
    assert!(out.contains("removed 2, kept 7"), "{out}");
    assert!(!world.wt("ok").exists());
    assert!(!world.wt("gone").exists());
    for name in [
        "dirty",
        "untracked",
        "unpushed",
        "after",
        "open",
        "noup",
        "locked",
    ] {
        assert!(world.wt(name).exists(), "{name} must stay");
        assert!(world.branch_exists(name), "{name} branch must stay");
    }
    Ok(())
}

#[test]
fn ignored_state_and_ignored_env_files_keep_the_worktree_but_build_caches_do_not() -> TestResult {
    let mut world = World::new("ign")?;
    for name in ["ok", "state", "env", "cache"] {
        let head = world.worktree(name)?;
        world.merged_at(name, &head)?;
    }
    fs::write(
        world.repo.join(".gitignore"),
        ".navori/state/\n.env*\ntarget/\n",
    )?;
    git(&world.repo, &["add", ".gitignore"])?;
    git(&world.repo, &["commit", "-q", "-m", "ignore"])?;
    for name in ["state", "env", "cache"] {
        fs::write(
            world.wt(name).join(".gitignore"),
            ".navori/state/\n.env*\ntarget/\n",
        )?;
        git(&world.wt(name), &["add", ".gitignore"])?;
        git(&world.wt(name), &["commit", "-q", "-m", "ignore"])?;
        git(&world.wt(name), &["push", "-q"])?;
    }
    // Heads moved: refresh the recorded PRs to the new heads.
    world.merged.clear();
    for name in ["state", "env", "cache"] {
        let head = git_out(&world.wt(name), &["rev-parse", "HEAD"])?;
        world.merged_at(name, &head)?;
    }
    let ok_head = git_out(&world.wt("ok"), &["rev-parse", "HEAD"])?;
    world.merged_at("ok", &ok_head)?;
    fs::create_dir_all(world.wt("state").join(".navori/state/handoffs"))?;
    fs::write(
        world.wt("state").join(".navori/state/handoffs/x.json"),
        "{}",
    )?;
    fs::write(world.wt("env").join(".env.local"), "K=v\n")?;
    fs::create_dir_all(world.wt("cache").join("target"))?;
    fs::write(world.wt("cache").join("target/obj"), "o")?;

    let (ok, out, err) = world.run(&world.repo, &[]);
    assert!(ok, "{err}");
    assert!(line(&out, "state").contains("ignored state"), "{out}");
    assert!(line(&out, "env").contains("ignored env file"), "{out}");
    assert!(line(&out, "cache").starts_with("removed "), "{out}");
    assert!(line(&out, "ok").starts_with("removed "), "{out}");
    assert!(
        world
            .wt("state")
            .join(".navori/state/handoffs/x.json")
            .exists()
    );
    assert!(world.wt("env").join(".env.local").exists());
    assert!(!world.wt("cache").exists());
    Ok(())
}

#[test]
fn the_current_directory_worktree_is_kept_and_named() -> TestResult {
    let mut world = World::new("cwd")?;
    let head = world.worktree("here")?;
    world.merged_at("here", &head)?;
    let env: Vec<(OsString, OsString)> = vec![
        (
            "PATH".into(),
            format!("{}:/usr/bin:/bin", world.bin.display()).into(),
        ),
        ("HOME".into(), world.stub.clone().into()),
    ];
    let report = navori_cli::worktree::reclaim(
        &RealRunner,
        &env,
        &world.repo,
        &world.wt("here").join("sub"),
        false,
    )?
    .report;
    assert!(
        line(&report, "here").contains("current directory"),
        "{report}"
    );
    assert!(world.wt("here").exists());
    Ok(())
}

#[test]
fn without_gh_nothing_is_removed_and_it_exits_non_zero() -> TestResult {
    let mut world = World::new("nogh")?;
    let head = world.worktree("ok")?;
    world.merged_at("ok", &head)?;
    executable(&world.bin.join("gh"), "#!/bin/sh\nexit 1\n")?;
    let (ok, out, err) = world.run(&world.repo, &[]);
    assert!(!ok);
    assert!(err.contains("gh did not answer"), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(world.wt("ok").exists());
    assert!(world.branch_exists("ok"));

    fs::remove_file(world.bin.join("gh"))?;
    let (ok, _, err) = world.run(&world.repo, &[]);
    assert!(!ok);
    assert!(err.contains("gh did not answer"), "{err}");
    assert!(world.wt("ok").exists());
    Ok(())
}

#[test]
fn from_a_linked_worktree_it_refuses_and_names_the_main_checkout() -> TestResult {
    let mut world = World::new("linked")?;
    let head = world.worktree("ok")?;
    world.merged_at("ok", &head)?;
    let (ok, out, err) = world.run(&world.wt("ok"), &[]);
    assert!(!ok);
    assert!(err.contains("main checkout"), "{err}");
    assert!(err.contains(world.repo.to_str().ok_or("utf8")?), "{err}");
    assert!(out.is_empty());
    assert!(world.wt("ok").exists());
    Ok(())
}

#[test]
fn dry_run_lists_what_would_go_and_changes_nothing() -> TestResult {
    let mut world = World::new("dry")?;
    let head = world.worktree("ok")?;
    world.merged_at("ok", &head)?;
    world.worktree("open")?;
    let (ok, out, err) = world.run(&world.repo, &["--dry-run"]);
    assert!(ok, "{err}");
    assert!(line(&out, "ok").starts_with("would remove "), "{out}");
    assert!(line(&out, "open").starts_with("kept "), "{out}");
    assert!(out.contains("would remove 1, kept 1"), "{out}");
    assert!(world.wt("ok").exists());
    assert!(world.branch_exists("ok"));
    Ok(())
}

#[test]
fn it_calls_gh_once_for_all_the_worktrees() -> TestResult {
    let mut world = World::new("once")?;
    for name in ["a", "b", "c"] {
        let head = world.worktree(name)?;
        world.merged_at(name, &head)?;
    }
    let (ok, _, err) = world.run(&world.repo, &[]);
    assert!(ok, "{err}");
    let log = fs::read_to_string(world.stub.join("gh.log"))?;
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("pr list --state merged"), "{log}");
    Ok(())
}

#[test]
fn status_show_untracked_files_no_does_not_hide_untracked_or_ignored_state() -> TestResult {
    let mut world = World::new("shownone")?;
    for name in ["untracked", "state"] {
        world.worktree(name)?;
    }
    for name in ["untracked", "state"] {
        fs::write(world.wt(name).join(".gitignore"), ".navori/state/\n")?;
        git(&world.wt(name), &["add", ".gitignore"])?;
        git(&world.wt(name), &["commit", "-q", "-m", "ignore"])?;
        git(&world.wt(name), &["push", "-q"])?;
    }
    for name in ["untracked", "state"] {
        let head = git_out(&world.wt(name), &["rev-parse", "HEAD"])?;
        world.merged_at(name, &head)?;
    }
    fs::write(world.wt("untracked").join("new.txt"), "n\n")?;
    fs::create_dir_all(world.wt("state").join(".navori/state"))?;
    fs::write(world.wt("state").join(".navori/state/x.json"), "{}")?;
    // Shared by every worktree: would hide untracked files from a plain `git status`.
    git(&world.repo, &["config", "status.showUntrackedFiles", "no"])?;

    let (ok, out, err) = world.run(&world.repo, &[]);
    assert!(ok, "{err}");
    assert!(line(&out, "untracked").contains("untracked"), "{out}");
    assert!(line(&out, "state").contains("ignored state"), "{out}");
    assert!(world.wt("untracked").join("new.txt").exists());
    assert!(world.wt("state").join(".navori/state/x.json").exists());
    Ok(())
}
