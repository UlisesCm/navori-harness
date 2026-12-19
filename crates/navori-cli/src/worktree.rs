//! `navori worktree reclaim [--dry-run]`, native only (spec 0082, R6).
//!
//! Removes the agent worktrees under `<main>/.claude/worktrees` whose work is already merged, with
//! the bar of `worktree-reclaim.sh` plus a head check: the tree is clean (untracked included),
//! nothing is unpushed, and the PR `gh` reports as MERGED has the local `HEAD` as its head, so a
//! commit made after the merge keeps the worktree. It removes with `git worktree remove` (never
//! a recursive delete), then deletes the local branch (safe: merged at that very head). The
//! worktree's ignored `.navori/state` (written by navori's own flow) is first moved to
//! `<main>/.navori/state/archive-wt-<name>/`; if that fails the worktree stays.
//! Every kept worktree is named with its reason. Without `gh`, nothing is removed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use navori_core::contain::{RepoRoot, Scope};
use navori_core::fs_write::{self, Scoped};
use navori_core::plan::evidence::process_env;
use navori_core::process::{Env, ProcessRunner, RealRunner, Request};
use serde_json::Value;

use crate::backup::parse_leaf;
use crate::help::{ArgDef, ArgKind, CommandDef, Parent};
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

/// Merged PRs asked of `gh` in the single call.
const MERGED_LIMIT: &str = "500";
const TIMEOUT: Duration = Duration::from_secs(60);

const RECLAIM: CommandDef = CommandDef {
    name: "reclaim",
    description: "Remove the merged, clean and pushed worktrees under .claude/worktrees (main checkout only)",
    args: &[ArgDef {
        name: "dry-run",
        kind: ArgKind::Boolean,
        description: "List what would be removed and kept; change nothing",
    }],
    sub_commands: &[],
};

const WORKTREE: CommandDef = CommandDef {
    name: "worktree",
    description: "Housekeeping of the agent worktrees",
    args: &[],
    sub_commands: &[("reclaim", RECLAIM.description)],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const WORKTREE_PARENT: Parent<'static> = Parent {
    name: "worktree",
    version: None,
};

/// `worktree` alone: its usage. A subcommand reaches the group only when its own manifest entry
/// is missing, so it is stopped like any unlisted implementation.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    if call.args.get(1).is_some_and(|arg| arg == "reclaim") {
        return Outcome::Unmodeled(crate::cause::CauseId::NativeArgv);
    }
    let help = call.args.iter().skip(1).any(|a| a == "--help" || a == "-h");
    let error = (!help).then(|| "No command specified.".to_owned());
    Outcome::Exit(Output::usage(&WORKTREE, ROOT, error).emit())
}

/// `worktree reclaim`.
#[must_use]
pub fn run_reclaim(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(execute(call.args).emit())
}

fn fail(stderr: String) -> Output {
    Output {
        stderr,
        code: 1,
        ..Output::default()
    }
}

fn execute(args: &[OsString]) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // `worktree reclaim ...`: skip the two path words.
    let rest: Vec<&str> = argv.iter().skip(2).map(String::as_str).collect();
    if rest.iter().any(|a| *a == "--help" || *a == "-h") {
        return Output::usage(&RECLAIM, WORKTREE_PARENT, None);
    }
    let Some(options) = parse_leaf(&rest, &[], &["dry-run"]) else {
        return Output::usage(
            &RECLAIM,
            WORKTREE_PARENT,
            Some("Invalid arguments.".to_owned()),
        );
    };
    let Ok(cwd) = std::env::current_dir() else {
        return fail("navori worktree reclaim: cannot read the current directory\n".to_owned());
    };
    let env = process_env();
    match reclaim(&RealRunner, &env, &cwd, &cwd, options.flag("dry-run")) {
        Ok(done) => Output {
            stdout: done.report,
            stderr: done
                .prune_error
                .as_ref()
                .map(|why| format!("navori worktree reclaim: git worktree prune failed: {why}\n"))
                .unwrap_or_default(),
            code: u8::from(done.prune_error.is_some()),
        },
        Err(reason) => fail(format!("navori worktree reclaim: {reason}\n")),
    }
}

/// One worktree of `git worktree list --porcelain`.
struct Entry {
    path: PathBuf,
    head: String,
    branch: Option<String>,
    /// `git worktree lock` was set on it.
    locked: bool,
}

fn git(runner: &dyn ProcessRunner, env: &Env, dir: &Path, args: &[&str]) -> Result<String, String> {
    let request = Request {
        program: "git",
        args,
        cwd: dir,
        env,
        input: None,
        timeout: TIMEOUT,
    };
    match runner.run_captured(&request) {
        Ok(out) if out.status.success() => {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        }
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        Err(error) => Err(format!("{error:?}")),
    }
}

fn canon(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn parse_entries(porcelain: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in porcelain.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.push(Entry {
                path: canon(Path::new(path)),
                head: String::new(),
                branch: None,
                locked: false,
            });
        } else if let Some(entry) = entries.last_mut() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                head.clone_into(&mut entry.head);
            } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
                entry.branch = Some(branch.to_owned());
            } else if line == "locked" || line.starts_with("locked ") {
                entry.locked = true;
            }
        }
    }
    entries
}

/// The merged PRs `gh` reports: `(headRefName, headRefOid)`.
fn merged_prs(
    runner: &dyn ProcessRunner,
    env: &Env,
    main: &Path,
) -> Result<Vec<(String, String)>, String> {
    let args = [
        "pr",
        "list",
        "--state",
        "merged",
        "--json",
        "headRefName,headRefOid,number",
        "--limit",
        MERGED_LIMIT,
    ];
    let request = Request {
        program: "gh",
        args: &args,
        cwd: main,
        env,
        input: None,
        timeout: TIMEOUT,
    };
    let out = match runner.run(&request) {
        Ok(out) if out.status.success() => out,
        _ => {
            return Err(
                "gh did not answer (missing, offline or not signed in); nothing was removed"
                    .to_owned(),
            );
        }
    };
    let value: Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| "gh answered something unexpected; nothing was removed".to_owned())?;
    let items = value
        .as_array()
        .ok_or_else(|| "gh answered something unexpected; nothing was removed".to_owned())?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some((
                item.get("headRefName")?.as_str()?.to_owned(),
                item.get("headRefOid")?.as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// Why `entry` must stay, or `None` when it passes the whole bar.
fn keep_reason(
    runner: &dyn ProcessRunner,
    env: &Env,
    entry: &Entry,
    cwd: &Path,
    merged: &[(String, String)],
) -> Option<String> {
    if cwd.starts_with(&entry.path) {
        return Some("it is the current directory".to_owned());
    }
    if entry.locked {
        return Some("locked (git worktree lock)".to_owned());
    }
    let Some(branch) = &entry.branch else {
        return Some("detached HEAD".to_owned());
    };
    match git(
        runner,
        env,
        &entry.path,
        &["status", "--porcelain", "--untracked-files=all"],
    ) {
        Ok(status) if status.is_empty() => {}
        Ok(_) => return Some("uncommitted or untracked changes".to_owned()),
        Err(_) => return Some("cannot read its git status".to_owned()),
    }
    // `git worktree remove` deletes ignored files without `--force`; an ignored root `.env*` may
    // hold the only copy of a secret. `.navori/state` is archived before removal instead.
    match git(
        runner,
        env,
        &entry.path,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
            "--",
            ":(glob).env*",
        ],
    ) {
        Ok(status) if status.lines().any(|l| l.starts_with("!!")) => {
            return Some("ignored env file".to_owned());
        }
        Ok(_) => {}
        Err(_) => return Some("cannot read its ignored files".to_owned()),
    }
    let for_branch: Vec<&String> = merged
        .iter()
        .filter(|(name, _)| name == branch)
        .map(|(_, oid)| oid)
        .collect();
    // The merged PR's head is on the forge, so the branch holds nothing unique even when the
    // forge deleted its remote branch after the merge and the upstream is gone (#2165).
    if for_branch.iter().any(|oid| **oid == entry.head) {
        return None;
    }
    if git(
        runner,
        env,
        &entry.path,
        &["rev-parse", "--abbrev-ref", "@{upstream}"],
    )
    .is_err()
    {
        return Some("no upstream: its commits may exist nowhere else".to_owned());
    }
    match git(
        runner,
        env,
        &entry.path,
        &["rev-list", "--count", "@{upstream}..HEAD"],
    ) {
        Ok(count) if count == "0" => {}
        Ok(count) => return Some(format!("{count} commit(s) not pushed")),
        Err(_) => return Some("cannot compare it with its upstream".to_owned()),
    }
    if for_branch.is_empty() {
        return Some("its PR is not merged".to_owned());
    }
    Some("commits after the merge: its HEAD is not the merged PR head".to_owned())
}

/// The `n`-th archive name: `archive-wt-<name>` for 1, `archive-wt-<name>-<n>` after.
fn archive_candidate(main: &Path, name: &str, n: u32) -> PathBuf {
    let base = main.join(".navori/state");
    if n <= 1 {
        base.join(format!("archive-wt-{name}"))
    } else {
        base.join(format!("archive-wt-{name}-{n}"))
    }
}

/// The number of the first archive name that does not exist yet.
fn first_free(main: &Path, name: &str) -> u32 {
    (1_u32..)
        .find(|n| std::fs::symlink_metadata(archive_candidate(main, name, *n)).is_err())
        .unwrap_or(1)
}

/// The first `archive-wt-<name>[-N]` under `<main>/.navori/state` that does not exist yet.
fn archive_dest(main: &Path, name: &str) -> PathBuf {
    archive_candidate(main, name, first_free(main, name))
}

/// Every entry under `dir` as `(relative path, is a file)`, sorted; a symlink is an error (it
/// would be followed by the copy and could leave the tree).
fn signature(dir: &Path, rel: &Path, out: &mut Vec<(PathBuf, bool)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        let rel = rel.join(entry.file_name());
        if meta.is_dir() {
            out.push((rel.clone(), false));
            signature(&entry.path(), &rel, out)?;
        } else if meta.is_file() {
            out.push((rel, true));
        } else {
            return Err(std::io::Error::other(format!(
                "{} is not a regular file or directory",
                entry.path().display()
            )));
        }
    }
    out.sort();
    Ok(())
}

fn copy_tree(scoped: &Scoped<'_>, from: &Path, to: &Path) -> std::io::Result<()> {
    scoped.create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(scoped, &entry.path(), &target)?;
        } else {
            scoped.copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Whether `copy` has the same tree as `source`: the same entries and the same bytes.
fn same_tree(source: &Path, copy: &Path) -> std::io::Result<bool> {
    let (mut from, mut to) = (Vec::new(), Vec::new());
    signature(source, Path::new(""), &mut from)?;
    signature(copy, Path::new(""), &mut to)?;
    if from != to {
        return Ok(false);
    }
    for (rel, is_file) in &from {
        if *is_file && std::fs::read(source.join(rel))? != std::fs::read(copy.join(rel))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// How the copy fallback ended without archiving.
enum CopyFailure {
    /// `dest` already existed: nothing was touched, try the next name.
    Taken,
    Failed(String),
}

/// Copies `source` into a `dest` this call creates exclusively, verifies it by content and only
/// then removes the source. A failed copy removes `dest` (created here), never the source.
fn copy_archive(scoped: &Scoped<'_>, source: &Path, dest: &Path) -> Result<(), CopyFailure> {
    match scoped.create_dir(dest) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(CopyFailure::Taken),
        Err(e) => return Err(CopyFailure::Failed(e.to_string())),
    }
    let copied = copy_tree(scoped, source, dest).and_then(|()| {
        if same_tree(source, dest)? {
            Ok(())
        } else {
            Err(std::io::Error::other("the copy does not match the source"))
        }
    });
    if let Err(error) = copied {
        let _ = scoped.remove_dir_all(dest);
        return Err(CopyFailure::Failed(error.to_string()));
    }
    scoped
        .remove_dir_all(source)
        .map_err(|e| CopyFailure::Failed(format!("{e}; a verified copy is at {}", dest.display())))
}

/// Moves `<worktree>/.navori/state` to the first free `archive-wt-<name>[-N]` and returns it.
/// `rename` first; only when it crosses devices, copy exclusively, verify and remove the source.
/// Any other failure keeps the source; a name taken meanwhile moves on to the next.
fn archive_state(main: &Path, source: &Path, name: &str) -> Result<PathBuf, String> {
    let scope = RepoRoot::new(main)
        .map(Scope::Repo)
        .map_err(|e| e.to_string())?;
    let scoped = fs_write::scoped(&scope);
    archive_with(&scoped, main, source, name, &|from, to| {
        scoped.rename(from, to)
    })
}

fn archive_with(
    scoped: &Scoped<'_>,
    main: &Path,
    source: &Path,
    name: &str,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<PathBuf, String> {
    use std::io::ErrorKind;
    scoped
        .create_dir_all(main.join(".navori/state"))
        .map_err(|e| e.to_string())?;
    let start = first_free(main, name);
    for n in start..start.saturating_add(1000) {
        let dest = archive_candidate(main, name, n);
        match rename(source, &dest) {
            Ok(()) => return Ok(dest),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                match copy_archive(scoped, source, &dest) {
                    Ok(()) => return Ok(dest),
                    Err(CopyFailure::Taken) => {}
                    Err(CopyFailure::Failed(why)) => return Err(why),
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("no free archive name".to_owned())
}

/// What one reclaim run did, plus the failure of its final `git worktree prune`, if any.
pub struct Reclaimed {
    /// One line per worktree and the totals.
    pub report: String,
    /// Set when pruning failed after worktrees were already removed.
    pub prune_error: Option<String>,
}

/// The report of one reclaim run over the worktrees of the repo at `repo`, which must be its
/// main checkout; `cwd` is the process's directory, whose worktree is never removed.
///
/// # Errors
/// The reason nothing was done: not a repo, a linked worktree, or `gh` did not answer.
pub fn reclaim(
    runner: &dyn ProcessRunner,
    env: &Env,
    repo: &Path,
    cwd: &Path,
    dry_run: bool,
) -> Result<Reclaimed, String> {
    let abs = ["rev-parse", "--path-format=absolute"];
    let git_dir = git(runner, env, repo, &[abs[0], abs[1], "--git-dir"])
        .map_err(|_| "not inside a git repository".to_owned())?;
    let common = git(runner, env, repo, &[abs[0], abs[1], "--git-common-dir"])
        .map_err(|_| "not inside a git repository".to_owned())?;
    let listing = git(runner, env, repo, &["worktree", "list", "--porcelain"])?;
    let entries = parse_entries(&listing);
    let main = entries
        .first()
        .map(|entry| entry.path.clone())
        .ok_or_else(|| "cannot find the main checkout".to_owned())?;
    if canon(Path::new(&git_dir)) != canon(Path::new(&common)) {
        return Err(format!(
            "run it from the main checkout ({}), not from a linked worktree",
            main.display()
        ));
    }
    let root = main.join(".claude/worktrees");
    let cwd = canon(cwd);
    let targets: Vec<&Entry> = entries
        .iter()
        .skip(1)
        .filter(|entry| entry.path.starts_with(&root))
        .collect();
    if targets.is_empty() {
        return Ok(Reclaimed {
            report: "No worktrees under .claude/worktrees.\n".to_owned(),
            prune_error: None,
        });
    }
    let merged = merged_prs(runner, env, &main)?;
    let (mut removed, mut kept) = (0_usize, 0_usize);
    let mut out = String::new();
    for entry in targets {
        let shown = entry.path.display();
        if let Some(reason) = keep_reason(runner, env, entry, &cwd, &merged) {
            kept += 1;
            out.push_str(&format!("kept {shown}: {reason}\n"));
            continue;
        }
        let branch = entry.branch.as_deref().unwrap_or_default();
        let state = entry.path.join(".navori/state");
        let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
        let archive = std::fs::symlink_metadata(&state)
            .is_ok()
            .then(|| archive_dest(&main, &name));
        if dry_run {
            removed += 1;
            out.push_str(&format!("would remove {shown} ({branch})"));
            if let Some(dest) = &archive {
                out.push_str(&format!(
                    "; would archive .navori/state to {}",
                    dest.display()
                ));
            }
            out.push('\n');
            continue;
        }
        let mut archived = String::new();
        if archive.is_some() {
            match archive_state(&main, &state, &name) {
                Ok(dest) => {
                    archived = format!("; .navori/state archived to {}", dest.display());
                }
                Err(why) => {
                    kept += 1;
                    out.push_str(&format!(
                        "kept {shown}: cannot archive .navori/state: {why}\n"
                    ));
                    continue;
                }
            }
        }
        let path = entry.path.to_string_lossy();
        if let Err(why) = git(runner, env, &main, &["worktree", "remove", &path]) {
            kept += 1;
            out.push_str(&format!(
                "kept {shown}: git worktree remove refused ({why}){archived}\n"
            ));
            continue;
        }
        removed += 1;
        match git(runner, env, &main, &["branch", "-D", branch]) {
            Ok(_) => out.push_str(&format!(
                "removed {shown} (branch {branch} deleted){archived}\n"
            )),
            Err(why) => out.push_str(&format!(
                "removed {shown} (branch {branch} NOT deleted: {why}){archived}\n"
            )),
        }
    }
    let prune_error = if !dry_run && removed > 0 {
        git(runner, env, &main, &["worktree", "prune"]).err()
    } else {
        None
    };
    let verb = if dry_run { "would remove" } else { "removed" };
    out.push_str(&format!("{verb} {removed}, kept {kept}\n"));
    Ok(Reclaimed {
        report: out,
        prune_error,
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A main checkout with `<wt>/.navori/state/a.txt`; returns `(main, source)`.
    fn fixture(tag: &str) -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
        let main = std::fs::canonicalize(std::env::temp_dir())?
            .join(format!("navori-archive-{tag}-{}", std::process::id()));
        if main.exists() {
            std::fs::remove_dir_all(&main)?;
        }
        let source = main.join(".claude/worktrees/w/.navori/state");
        std::fs::create_dir_all(source.join("sub"))?;
        std::fs::write(source.join("a.txt"), "a")?;
        std::fs::write(source.join("sub/b.txt"), "b")?;
        Ok((main, source))
    }

    fn run(
        main: &Path,
        source: &Path,
        rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<PathBuf, String> {
        let scope = RepoRoot::new(main)
            .map(Scope::Repo)
            .map_err(|e| e.to_string())?;
        archive_with(&fs_write::scoped(&scope), main, source, "w", rename)
    }

    #[test]
    fn another_rename_error_keeps_the_source_and_creates_nothing() -> TestResult {
        let (main, source) = fixture("other")?;
        let denied = |_: &Path, _: &Path| Err(Error::from(ErrorKind::PermissionDenied));
        assert!(run(&main, &source, &denied).is_err());
        assert!(source.join("a.txt").exists());
        assert!(!archive_candidate(&main, "w", 1).exists());
        std::fs::remove_dir_all(&main)?;
        Ok(())
    }

    #[test]
    fn crossing_devices_copies_verifies_and_removes_the_source() -> TestResult {
        let (main, source) = fixture("cross")?;
        let cross = |_: &Path, _: &Path| Err(Error::from(ErrorKind::CrossesDevices));
        let dest = run(&main, &source, &cross)?;
        assert_eq!(dest, archive_candidate(&main, "w", 1));
        assert_eq!(std::fs::read_to_string(dest.join("sub/b.txt"))?, "b");
        assert!(!source.exists());
        std::fs::remove_dir_all(&main)?;
        Ok(())
    }

    #[test]
    fn a_name_taken_meanwhile_moves_on_and_never_touches_the_existing_directory() -> TestResult {
        let (main, source) = fixture("taken")?;
        let first = archive_candidate(&main, "w", 1);
        let calls = std::cell::Cell::new(0_u32);
        // The first name appears after `first_free` ran: the copy must not merge into it.
        let cross = |_: &Path, _: &Path| {
            calls.set(calls.get() + 1);
            std::fs::create_dir_all(&first)
                .and_then(|()| std::fs::write(first.join("old"), "x"))?;
            Err(Error::from(ErrorKind::CrossesDevices))
        };
        let dest = run(&main, &source, &cross)?;
        assert_eq!(dest, archive_candidate(&main, "w", 2));
        assert_eq!(std::fs::read_to_string(first.join("old"))?, "x");
        assert!(!first.join("a.txt").exists());
        assert_eq!(std::fs::read_to_string(dest.join("a.txt"))?, "a");
        std::fs::remove_dir_all(&main)?;
        Ok(())
    }

    #[test]
    fn a_differing_copy_is_detected_by_content() -> TestResult {
        let (main, source) = fixture("bytes")?;
        let copy = main.join("copy");
        std::fs::create_dir_all(copy.join("sub"))?;
        std::fs::write(copy.join("a.txt"), "a")?;
        std::fs::write(copy.join("sub/b.txt"), "X")?;
        assert!(!same_tree(&source, &copy)?);
        std::fs::write(copy.join("sub/b.txt"), "b")?;
        assert!(same_tree(&source, &copy)?);
        std::fs::remove_dir_all(&main)?;
        Ok(())
    }
}
