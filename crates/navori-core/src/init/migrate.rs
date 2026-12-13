//! The "replace" adoption backup of `init` (`lib/diagnose/migrate.ts`, spec 0068 M3): a copy of
//! the user's own harness into `~/.navori/migrations/<local timestamp>/<label>/`, and the removal
//! of the originals once the config is safely written.
//!
//! This is a critical area (it deletes the user's files), so the rules are the TS's and nothing
//! more:
//! - a path counts when it exists, following links (`existsSync`); a dangling top-level link is
//!   skipped, never listed and never removed;
//! - the copy follows links (`statSync`) and copies only files and directories; a link that
//!   dangles INSIDE a tree aborts the snapshot with an error, before anything is removed;
//! - the removal acts on the entry itself (`rmSync(recursive, force)`): a link is unlinked, its
//!   target is never touched, and no path is ever canonicalized.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use jiff::Zoned;

/// What `createMigrationBackup` copies, in this order.
pub const REPLACE_PATHS: [&str; 7] = [
    ".claude",
    "CLAUDE.md",
    "AGENTS.md",
    "CHECKPOINTS.md",
    "feature_list.json",
    "progress",
    "specs",
];

/// Children of `.claude/` that `replace` neither backs up nor removes (divergence
/// `init-replace-keeps-worktrees`): it holds live git worktrees with uncommitted work.
const KEPT_IN_CLAUDE: &[&str] = &["worktrees"];

/// `MigrationResult`: where the copy went and which top-level paths it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// `path`: `<home>/.navori/migrations/<timestamp>/<label>`.
    pub path: PathBuf,
    /// `movedPaths`: the repo-relative paths that existed, in [`REPLACE_PATHS`] order.
    pub moved: Vec<String>,
}

/// `timestamp()`: `YYYY-MM-DDTHH-MM-SS` in the local time zone of `now`.
#[must_use]
pub fn stamp(now: &Zoned) -> String {
    format!(
        "{}-{:02}-{:02}T{:02}-{:02}-{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

/// Whether the snapshot of `repo` is one the port reproduces: every top-level path that exists is
/// a file, a directory or a link to one (anything else, a socket or a pipe, is neither copied nor
/// reported by the port), and `label` stays inside the migrations store.
#[must_use]
pub fn snapshot_supported(repo: &Path, label: &str) -> bool {
    let label_ok = !label.is_empty()
        && Path::new(label)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    label_ok
        && REPLACE_PATHS
            .iter()
            .all(|rel| fs::metadata(repo.join(rel)).map_or(true, |m| m.is_file() || m.is_dir()))
}

/// `copyRecursive`: follows links, copies files and directories, silently skips anything else.
///
/// `skip` names top-level children of `src` left out (only used for `.claude/worktrees`).
fn copy_recursive(src: &Path, dest: &Path, skip: &[&str]) -> io::Result<()> {
    let meta = fs::metadata(src)?;
    if meta.is_dir() {
        crate::fs_write::create_dir_all(dest)?;
        for entry in fs::read_dir(src)? {
            let name = entry?.file_name();
            if skip.iter().any(|s| name == *s) {
                continue;
            }
            copy_recursive(&src.join(&name), &dest.join(&name), &[])?;
        }
    } else if meta.is_file() {
        if let Some(parent) = dest.parent() {
            crate::fs_write::create_dir_all(parent)?;
        }
        crate::fs_write::copy(src, dest)?;
    }
    Ok(())
}

/// `createMigrationSnapshot(repo, label, REPLACE_PATHS)` under `home` with the directory name
/// `stamp`. A directory that already exists (two runs in one second) is reused, as
/// `mkdirSync(recursive)` does, and its files are overwritten.
///
/// # Errors
/// The first I/O error, which the TS lets escape: nothing has been removed by then.
pub fn create_snapshot(home: &Path, repo: &Path, label: &str, stamp: &str) -> io::Result<Snapshot> {
    let dir = home
        .join(".navori")
        .join("migrations")
        .join(stamp)
        .join(label);
    crate::fs_write::create_dir_all(&dir)?;
    let mut moved = Vec::new();
    for rel in REPLACE_PATHS {
        let src = repo.join(rel);
        if !src.exists() {
            continue;
        }
        let skip: &[&str] = if rel == ".claude" {
            KEPT_IN_CLAUDE
        } else {
            &[]
        };
        copy_recursive(&src, &dir.join(rel), skip)?;
        moved.push(rel.to_owned());
    }
    Ok(Snapshot { path: dir, moved })
}

/// `removeOriginals(repo, moved)`: each listed path that still exists goes away. Called only after
/// the config has been written. A link is unlinked, a directory is removed with its contents, any
/// other entry is unlinked; an entry that is already gone is not an error (`force`).
///
/// # Errors
/// The first removal that fails for any reason other than the entry being absent.
pub fn remove_originals(repo: &Path, moved: &[String]) -> io::Result<()> {
    for rel in moved {
        let target = repo.join(rel);
        if !target.exists() {
            continue;
        }
        let result = match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_dir() && rel == ".claude" => remove_claude(&target),
            Ok(meta) if meta.is_dir() => crate::fs_write::remove_dir_all(&target),
            Ok(_) => crate::fs_write::remove_file(&target),
            Err(error) => Err(error),
        };
        match result {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

/// Removes `.claude` entry by entry, keeping [`KEPT_IN_CLAUDE`]; the directory itself goes only
/// when nothing is kept in it.
fn remove_claude(dir: &Path) -> io::Result<()> {
    let mut kept = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if KEPT_IN_CLAUDE.iter().any(|k| entry.file_name() == *k) {
            kept = true;
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(&path)?.is_dir() {
            crate::fs_write::remove_dir_all(&path)?;
        } else {
            crate::fs_write::remove_file(&path)?;
        }
    }
    if kept {
        Ok(())
    } else {
        crate::fs_write::remove_dir(dir)
    }
}
