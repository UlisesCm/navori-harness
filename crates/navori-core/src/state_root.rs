//! The read-only half of `primitives/state-root.ts`: the physical checkout root and the symlink
//! checks a state directory or artifact must pass before it is read.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use crate::platform::paths::canonical_path;
use crate::posix::js_trim;
use crate::process::Env;

/// Why a state root was refused (the TS throws; every caller treats it as a failure).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A component of the requested `cwd` is a symlink.
    Symlinked,
    /// `git rev-parse --show-toplevel` fails in the requested `cwd`.
    NotGit,
    /// The requested `cwd` is not inside the checkout git reports.
    Outside,
    /// A component of a state directory under the checkout is a symlink (`containedDir`).
    SymlinkedDir,
    /// Anything else the TS throws a Node or git error for (lstat, spawn, realpath, traversal).
    Other,
}

impl Refused {
    /// The message `checkoutRoot(cwd)` throws, for the refusals whose text is deterministic;
    /// `None` for [`Refused::Other`], whose text is a Node error message.
    #[must_use]
    pub fn checkout_message(self, cwd: &str) -> Option<String> {
        match self {
            Self::Symlinked => Some(format!("symlinked --cwd is not allowed: {cwd}")),
            Self::NotGit => Some(format!("--cwd is not a Git checkout: {cwd}")),
            Self::Outside => Some(format!("--cwd is outside its Git checkout: {cwd}")),
            Self::SymlinkedDir | Self::Other => None,
        }
    }
}

/// Lexical `path.resolve(base, path)` on native paths.
fn lexical(base: &Path, path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            // The drive (Windows) and the root stay: dropping them re-anchors the path on the
            // process's current drive.
            Component::RootDir | Component::Prefix(_) => out.push(component.as_os_str()),
            Component::CurDir => {}
        }
    }
    if out.has_root() {
        out
    } else {
        Path::new("/").join(out)
    }
}

/// `checkoutRoot(cwd)`: rejects any symlinked component of the requested path, asks git for the
/// top level and returns its real path, which must contain the requested directory.
///
/// `process_cwd` resolves a relative `cwd`; git runs with exactly `env`.
///
/// # Errors
/// [`Refused`] wherever the TS throws.
pub fn checkout_root(cwd: &Path, process_cwd: &Path, env: &Env) -> Result<PathBuf, Refused> {
    let requested = lexical(process_cwd, cwd);
    let mut current = PathBuf::new();
    for component in requested.components() {
        current.push(component);
        if !matches!(component, Component::Normal(_)) {
            continue;
        }
        let meta = fs::symlink_metadata(&current).map_err(|_| Refused::Other)?;
        if meta.file_type().is_symlink() {
            return Err(Refused::Symlinked);
        }
    }
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&requested)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| Refused::Other)?;
    if !output.status.success() {
        return Err(Refused::NotGit);
    }
    let top = String::from_utf8_lossy(&output.stdout);
    let canonical = canonical_path(Path::new(js_trim(&top))).map_err(|_| Refused::Other)?;
    let physical = canonical_path(&requested).map_err(|_| Refused::Other)?;
    if physical.starts_with(&canonical) {
        Ok(canonical)
    } else {
        Err(Refused::Outside)
    }
}

/// `hasSymlinkAncestor(root, target)`: true when `target` escapes `root` or any component below
/// `root` that exists (following links) is itself a symlink.
///
/// # Errors
/// [`Refused`] where `lstat` of an existing component fails.
pub fn has_symlink_ancestor(root: &Path, target: &Path) -> Result<bool, Refused> {
    let Ok(rest) = target.strip_prefix(root) else {
        return Ok(true);
    };
    let mut current = root.to_path_buf();
    for component in rest.components() {
        match component {
            Component::Normal(part) => current.push(part),
            Component::CurDir => continue,
            _ => return Ok(true),
        }
        if fs::metadata(&current).is_ok()
            && fs::symlink_metadata(&current)
                .map_err(|_| Refused::Other)?
                .file_type()
                .is_symlink()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `containedDir(root, value)` for a relative `value` without `..`: the directory, or [`Refused`]
/// when a component is a symlink.
///
/// # Errors
/// [`Refused`] when the TS would throw.
pub fn contained_dir(root: &Path, value: &str) -> Result<PathBuf, Refused> {
    if value.starts_with('/') || value.split(['/', '\\']).any(|part| part == "..") {
        return Err(Refused::Other);
    }
    let path = lexical(root, Path::new(value));
    if has_symlink_ancestor(root, &path)? {
        return Err(Refused::SymlinkedDir);
    }
    Ok(path)
}
