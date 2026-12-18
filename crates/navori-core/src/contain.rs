//! Path containment: the root-aware rule behind every repo-side write, mkdir, rename and delete.
//!
//! A [`Scope`] names the role of an operation and the canonical root it may touch:
//!
//! - [`Scope::Repo`]: the repository. Nothing under `<root>/.git` is admitted.
//! - [`Scope::Store`]: a dedicated directory outside the repository (backups, migration
//!   snapshots, the workspace registry).
//! - [`Scope::GitHooks`]: exactly `<root>/.git/hooks`, for the one hook `init` installs.
//! - [`Scope::Unscoped`]: writers that live outside every repository by design (home config,
//!   temporary files, locks). Its constructor is allowed only in the allowlist of
//!   `tests/containment_guard.rs`.
//!
//! [`admit`] decides one operand. It is called by [`crate::fs_write::scoped`] immediately before
//! the syscall, so a new write site cannot skip it:
//!
//! 1. The path must be absolute and free of `..`.
//! 2. A write must not target a link itself (a dangling one included). A removal unlinks the link
//!    without following it, so the leaf rule does not apply to removals.
//! 3. The deepest existing ancestor of the operand is canonicalized and must lie component-wise
//!    inside the scope root (and outside `<root>/.git` for a repo).
//!
//! Any doubt (an unreadable ancestor, a dangling link above the leaf, a failed canonicalization)
//! refuses: the check fails closed. The check sits next to the syscall, which resolves the path
//! again, so a concurrent change to the working tree can still slip in between: the window is
//! narrow, not zero. Canonical results are never cached, because a cache would widen it.
//!
//! A mount (bind or otherwise) inside the root is admitted: canonical paths do not show mounts.

use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::platform::fsmeta;
use crate::render::context::Lang;

/// The canonical root of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRoot(PathBuf);

impl RepoRoot {
    /// The repository at `path`, canonicalized once.
    ///
    /// # Errors
    /// `path` cannot be canonicalized (the check fails closed).
    pub fn new(path: &Path) -> io::Result<Self> {
        std::fs::canonicalize(path).map(Self)
    }

    /// A repository that may not exist yet: its deepest existing ancestor is canonicalized and the
    /// missing tail is appended, so nothing can be written outside that canonical form.
    ///
    /// # Errors
    /// No ancestor can be canonicalized (the check fails closed).
    pub fn new_or_missing(path: &Path) -> io::Result<Self> {
        resolve_lenient(path).map(Self)
    }

    /// The canonical root.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// The canonical root of a store: a directory outside every repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreRoot(PathBuf);

impl StoreRoot {
    /// The store at `path`. A store that does not exist yet is its deepest existing ancestor,
    /// canonicalized, plus the missing tail.
    ///
    /// # Errors
    /// A store that equals the repository, contains it, lies inside it, equals `$HOME` or has no
    /// parent (`/`, a drive root), or whose path cannot be resolved.
    pub fn new(path: &Path, repo: Option<&RepoRoot>) -> io::Result<Self> {
        let invalid = |why: &str| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "The backup directory must be a dedicated directory outside the repository, not the home or root directory: {} ({why})",
                    path.display()
                ),
            )
        };
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let resolved = resolve_lenient(&absolute)?;
        if resolved.parent().is_none() {
            return Err(invalid("no parent"));
        }
        if let Some(repo) = repo
            && (resolved.starts_with(repo.path()) || repo.path().starts_with(&resolved))
        {
            return Err(invalid("overlaps the repository"));
        }
        if let Some(home) = std::env::var_os("HOME").and_then(|h| std::fs::canonicalize(h).ok())
            && resolved == home
        {
            return Err(invalid("is the home directory"));
        }
        Ok(Self(resolved))
    }

    /// The canonical root.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// The canonical `<root>/.git/hooks` of a repository whose `.git` is a real directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHooksDir(PathBuf);

impl GitHooksDir {
    /// `<root>/.git/hooks`, when `<root>/.git` is a real directory (not a link, not a file).
    ///
    /// # Errors
    /// `<root>/.git` is not a real directory or cannot be resolved.
    pub fn new(repo: &RepoRoot) -> io::Result<Self> {
        let git = repo.path().join(".git");
        let meta = std::fs::symlink_metadata(&git)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the git directory is not a plain directory",
            ));
        }
        let git = std::fs::canonicalize(&git)?;
        Ok(Self(git.join("hooks")))
    }

    /// The hooks directory (it may not exist yet).
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// The role of an operation and the root it may touch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// The repository, minus `<root>/.git`.
    Repo(RepoRoot),
    /// A dedicated store outside the repository.
    Store(StoreRoot),
    /// `<root>/.git/hooks`.
    GitHooks(GitHooksDir),
    /// Outside every repository by design; the reason is the allowlist entry's.
    Unscoped(&'static str),
    /// Admits nothing: the stand-in for a store that could not be resolved and is never used
    /// unless a backup is actually taken (which reports the store's own error first).
    Closed,
}

/// What an operand is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `create`, `create_new`, `open_write`, `write`, `append`, `chmod`, a `copy` or `rename`
    /// destination: a link at the leaf is refused.
    Write,
    /// A `rename` source (a temporary the same call created): only its parent is checked.
    Source,
    /// `remove_file`, `remove_dir`, `remove_dir_all`, `remove_empty_dir`: unlinks without
    /// following, so only the parent is checked.
    Remove,
    /// `create_dir_all`: the directory itself is the anchor.
    Dir,
}

/// Why an operand was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The path resolves outside the scope root.
    Outside,
    /// The destination is a link.
    Link,
    /// The path lies inside the git directory.
    GitDir,
    /// The path could not be resolved (a relative or `..` path, an unreadable or dangling
    /// ancestor, a failed canonicalization).
    Unresolved,
}

/// A refused operand. It travels inside an [`io::Error`] of kind `PermissionDenied`; recover it
/// with [`refusal_of`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Why.
    pub reason: Reason,
    /// The operand, as given.
    pub path: PathBuf,
    /// The operand relative to the scope root (or as given when it is not under it).
    pub shown: String,
    /// A removal says "remove", everything else "write".
    pub removal: bool,
}

impl Refusal {
    /// The one-line message in `lang`, without the hint.
    #[must_use]
    pub fn message(&self, lang: Lang) -> String {
        crate::i18n::containment_refused(lang, self.removal, &self.shown, self.reason)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message(Lang::En))
    }
}

impl std::error::Error for Refusal {}

impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        Self::new(io::ErrorKind::PermissionDenied, refusal)
    }
}

/// The refusal an [`io::Error`] carries, if it is one.
#[must_use]
pub fn refusal_of(error: &io::Error) -> Option<&Refusal> {
    error.get_ref()?.downcast_ref::<Refusal>()
}

/// The deepest existing component of `path` canonicalized, plus the missing tail.
fn resolve_lenient(path: &Path) -> io::Result<PathBuf> {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut current = path;
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (current.parent(), current.file_name()) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "the path could not be resolved",
                    ));
                };
                tail.push(name);
                current = parent;
            }
            Err(error) => return Err(error),
        }
    }
    let mut resolved = std::fs::canonicalize(current)?;
    for name in tail.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

/// Whether the operand's path is absolute and free of `..` (and of a prefix-less relative form).
fn has_shape(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir))
}

fn refuse(scope_root: &Path, path: &Path, kind: Kind, reason: Reason) -> Refusal {
    let shown = path
        .strip_prefix(scope_root)
        .map_or_else(|_| path.display().to_string(), |p| p.display().to_string());
    Refusal {
        reason,
        path: path.to_path_buf(),
        shown,
        removal: kind == Kind::Remove,
    }
}

/// Decides whether `scope` may touch `path` as `kind`. See the module docs for the rule.
///
/// # Errors
/// A [`Refusal`] naming why.
pub fn admit(scope: &Scope, path: &Path, kind: Kind) -> Result<(), Refusal> {
    let root = match scope {
        Scope::Unscoped(_) => return Ok(()),
        Scope::Repo(root) => root.path(),
        Scope::Store(root) => root.path(),
        Scope::GitHooks(hooks) => hooks.path(),
        Scope::Closed => return Err(refuse(Path::new(""), path, kind, Reason::Unresolved)),
    };
    let refused = |reason: Reason| refuse(root, path, kind, reason);
    if !has_shape(path) {
        return Err(refused(Reason::Unresolved));
    }
    if kind == Kind::Write {
        match fsmeta::is_link(path) {
            Ok(false) => {}
            Ok(true) => return Err(refused(Reason::Link)),
            Err(_) => return Err(refused(Reason::Unresolved)),
        }
    }
    let anchor = if kind == Kind::Dir {
        Some(path)
    } else {
        path.parent()
    };
    let Some(mut current) = anchor else {
        return Err(refused(Reason::Unresolved));
    };
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let Some(parent) = current.parent() else {
                    return Err(refused(Reason::Unresolved));
                };
                current = parent;
            }
            Err(_) => return Err(refused(Reason::Unresolved)),
        }
    }
    let Ok(canonical) = std::fs::canonicalize(current) else {
        return Err(refused(Reason::Unresolved));
    };
    // The part that does not exist yet holds no link and no `..`: it sits verbatim below the
    // canonical anchor.
    let resolved = path
        .strip_prefix(current)
        .map_or(canonical.clone(), |tail| canonical.join(tail));
    match scope {
        Scope::Repo(repo) => {
            if !resolved.starts_with(repo.path()) {
                return Err(refused(Reason::Outside));
            }
            if resolved.starts_with(repo.path().join(".git")) {
                return Err(refused(Reason::GitDir));
            }
        }
        Scope::Store(store) => {
            if !resolved.starts_with(store.path()) {
                return Err(refused(Reason::Outside));
            }
        }
        Scope::GitHooks(hooks) => {
            // The hook step writes its file in the hooks directory, or creates that directory.
            let creates_dir = kind == Kind::Dir && resolved == hooks.0;
            let writes_file = kind != Kind::Dir && resolved.parent() == Some(hooks.0.as_path());
            if !(creates_dir || writes_file) {
                return Err(refused(Reason::Outside));
            }
        }
        Scope::Unscoped(_) | Scope::Closed => {}
    }
    Ok(())
}

/// Admits every target under `fs` before anything is touched. Every refused path gets one line
/// (deduplicated) and the whole report ends with a single hint, so a run that would write
/// through a link stops before its first backup or write.
///
/// # Errors
/// The report: one line per refused path, then the hint.
pub fn preflight(
    fs: &dyn crate::fs::Fs,
    targets: impl IntoIterator<Item = (PathBuf, Kind)>,
    lang: Lang,
) -> Result<(), String> {
    let mut lines: Vec<String> = Vec::new();
    for (path, kind) in targets {
        if let Err(error) = fs.admit(&path, kind) {
            let line = refusal_of(&error).map_or_else(|| error.to_string(), |r| r.message(lang));
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    lines.push(crate::i18n::containment_hint(lang).to_owned());
    Err(lines.join("\n"))
}

#[cfg(test)]
#[allow(
    clippy::mixed_attributes_style,
    reason = "unix-only: the tests link directories"
)]
mod tests {
    #![cfg(unix)]
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fresh `base/{repo,outside}` pair, canonical.
    struct Fixture {
        base: PathBuf,
        repo: PathBuf,
        outside: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let raw = std::env::temp_dir().join(format!(
                "navori-containment-{name}-{}-{}",
                std::process::id(),
                crate::atomic::random_uuid().unwrap()
            ));
            std::fs::create_dir_all(raw.join("repo")).unwrap();
            std::fs::create_dir_all(raw.join("outside")).unwrap();
            let base = std::fs::canonicalize(&raw).unwrap();
            Self {
                repo: base.join("repo"),
                outside: base.join("outside"),
                base,
            }
        }

        fn scope(&self) -> Scope {
            Scope::Repo(RepoRoot::new(&self.repo).unwrap())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn reason(result: Result<(), Refusal>) -> Option<Reason> {
        result.err().map(|r| r.reason)
    }

    #[test]
    fn containment_admits_a_plain_path_inside_the_root() {
        let fx = Fixture::new("plain");
        std::fs::create_dir_all(fx.repo.join(".claude")).unwrap();
        let scope = fx.scope();
        for kind in [Kind::Write, Kind::Source, Kind::Remove] {
            assert_eq!(
                admit(&scope, &fx.repo.join(".claude/hooks/a.sh"), kind),
                Ok(())
            );
        }
        assert_eq!(admit(&scope, &fx.repo.join(".claude/x"), Kind::Dir), Ok(()));
    }

    #[test]
    fn containment_refuses_a_parent_linked_outside_the_root() {
        let fx = Fixture::new("parent-out");
        std::fs::create_dir_all(fx.repo.join(".claude")).unwrap();
        symlink(&fx.outside, fx.repo.join(".claude/hooks")).unwrap();
        let scope = fx.scope();
        let file = fx.repo.join(".claude/hooks/a.sh");
        for kind in [Kind::Write, Kind::Source, Kind::Remove] {
            assert_eq!(reason(admit(&scope, &file, kind)), Some(Reason::Outside));
        }
        let missing_below = fx.repo.join(".claude/hooks/new/deep/a.sh");
        assert_eq!(
            reason(admit(&scope, &missing_below, Kind::Write)),
            Some(Reason::Outside)
        );
        assert_eq!(
            reason(admit(&scope, &fx.repo.join(".claude/hooks"), Kind::Dir)),
            Some(Reason::Outside)
        );
    }

    #[test]
    fn containment_admits_a_parent_linked_inside_the_root() {
        let fx = Fixture::new("parent-in");
        std::fs::create_dir_all(fx.repo.join("real")).unwrap();
        symlink(fx.repo.join("real"), fx.repo.join("alias")).unwrap();
        assert_eq!(
            admit(&fx.scope(), &fx.repo.join("alias/a.txt"), Kind::Write),
            Ok(())
        );
    }

    #[test]
    fn containment_refuses_a_write_to_a_dangling_leaf_link() {
        let fx = Fixture::new("dangling-leaf");
        symlink(fx.repo.join("missing-target"), fx.repo.join("a.md")).unwrap();
        assert_eq!(
            reason(admit(&fx.scope(), &fx.repo.join("a.md"), Kind::Write)),
            Some(Reason::Link)
        );
    }

    #[test]
    fn containment_refuses_a_write_to_an_inside_leaf_link() {
        let fx = Fixture::new("inside-leaf");
        std::fs::write(fx.repo.join("real.md"), "x").unwrap();
        symlink(fx.repo.join("real.md"), fx.repo.join("a.md")).unwrap();
        assert_eq!(
            reason(admit(&fx.scope(), &fx.repo.join("a.md"), Kind::Write)),
            Some(Reason::Link)
        );
    }

    #[test]
    fn containment_admits_removal_of_a_leaf_link_without_following() {
        let fx = Fixture::new("remove-leaf");
        std::fs::write(fx.outside.join("keep.md"), "x").unwrap();
        symlink(fx.outside.join("keep.md"), fx.repo.join("a.md")).unwrap();
        symlink(fx.outside.join("missing"), fx.repo.join("b.md")).unwrap();
        let scope = fx.scope();
        assert_eq!(admit(&scope, &fx.repo.join("a.md"), Kind::Remove), Ok(()));
        assert_eq!(admit(&scope, &fx.repo.join("b.md"), Kind::Remove), Ok(()));
    }

    #[test]
    fn containment_refuses_a_dangling_ancestor_link() {
        let fx = Fixture::new("dangling-ancestor");
        symlink(fx.repo.join("missing"), fx.repo.join("dir")).unwrap();
        let scope = fx.scope();
        for kind in [Kind::Write, Kind::Remove, Kind::Dir] {
            assert_eq!(
                reason(admit(&scope, &fx.repo.join("dir/a.md"), kind)),
                Some(Reason::Unresolved)
            );
        }
    }

    #[test]
    fn containment_admits_a_missing_tail_under_a_real_ancestor() {
        let fx = Fixture::new("missing-tail");
        let scope = fx.scope();
        assert_eq!(
            admit(&scope, &fx.repo.join("a/b/c/d.md"), Kind::Write),
            Ok(())
        );
        assert_eq!(admit(&scope, &fx.repo.join("a/b/c"), Kind::Dir), Ok(()));
    }

    #[test]
    fn containment_compares_canonical_roots_when_the_root_is_a_link() {
        let fx = Fixture::new("root-link");
        let alias = fx.base.join("repo-alias");
        symlink(&fx.repo, &alias).unwrap();
        let scope = Scope::Repo(RepoRoot::new(&alias).unwrap());
        assert_eq!(admit(&scope, &alias.join("a.md"), Kind::Write), Ok(()));
        assert_eq!(admit(&scope, &fx.repo.join("a.md"), Kind::Write), Ok(()));
    }

    #[test]
    fn containment_refuses_a_sibling_with_a_shared_name_prefix() {
        let fx = Fixture::new("prefix");
        let sibling = fx.base.join("repo-extra");
        std::fs::create_dir_all(&sibling).unwrap();
        assert_eq!(
            reason(admit(&fx.scope(), &sibling.join("a.md"), Kind::Write)),
            Some(Reason::Outside)
        );
    }

    #[test]
    fn containment_refuses_dotdot_and_relative_paths() {
        let fx = Fixture::new("dotdot");
        let scope = fx.scope();
        let escaping = fx.repo.join("../outside/a.md");
        assert_eq!(
            reason(admit(&scope, &escaping, Kind::Write)),
            Some(Reason::Unresolved)
        );
        assert_eq!(
            reason(admit(&scope, Path::new("a.md"), Kind::Write)),
            Some(Reason::Unresolved)
        );
        // A root given with `..` is canonicalized.
        let dotted = fx.repo.join("../repo");
        let root = RepoRoot::new(&dotted).unwrap();
        assert_eq!(root.path(), fx.repo.as_path());
    }

    #[test]
    fn containment_refuses_anchors_under_dot_git_dir_and_dot_git_file() {
        let fx = Fixture::new("dot-git");
        std::fs::create_dir_all(fx.repo.join(".git/hooks")).unwrap();
        let scope = fx.scope();
        assert_eq!(
            reason(admit(
                &scope,
                &fx.repo.join(".git/hooks/pre-commit"),
                Kind::Write
            )),
            Some(Reason::GitDir)
        );
        assert_eq!(
            reason(admit(&scope, &fx.repo.join(".git/config"), Kind::Remove)),
            Some(Reason::GitDir)
        );
        // A directory link that resolves into `.git` is refused as well.
        symlink(fx.repo.join(".git"), fx.repo.join("alias")).unwrap();
        assert_eq!(
            reason(admit(&scope, &fx.repo.join("alias/x"), Kind::Write)),
            Some(Reason::GitDir)
        );
        // A `.git` file (worktree, submodule) points elsewhere: nothing under it is admitted.
        let wt = fx.base.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../outside/gitdir\n").unwrap();
        let wt_scope = Scope::Repo(RepoRoot::new(&wt).unwrap());
        assert!(admit(&wt_scope, &wt.join(".git/hooks/pre-commit"), Kind::Write).is_err());
    }

    #[test]
    fn containment_git_hooks_scope_admits_only_the_hooks_dir() {
        let fx = Fixture::new("hooks");
        std::fs::create_dir_all(fx.repo.join(".git/hooks")).unwrap();
        let repo = RepoRoot::new(&fx.repo).unwrap();
        let hooks = Scope::GitHooks(GitHooksDir::new(&repo).unwrap());
        let dir = fx.repo.join(".git/hooks");
        let dir = std::fs::canonicalize(dir).unwrap();
        assert_eq!(admit(&hooks, &dir.join("pre-commit"), Kind::Write), Ok(()));
        assert_eq!(
            reason(admit(&hooks, &dir.join("..").join("config"), Kind::Write)),
            Some(Reason::Unresolved)
        );
        assert_eq!(
            reason(admit(&hooks, &fx.repo.join(".git/config"), Kind::Write)),
            Some(Reason::Outside)
        );
        assert_eq!(
            reason(admit(&hooks, &fx.repo.join("a.md"), Kind::Write)),
            Some(Reason::Outside)
        );
        // `.git` must be a real directory.
        let wt = fx.base.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: x\n").unwrap();
        assert!(GitHooksDir::new(&RepoRoot::new(&wt).unwrap()).is_err());
    }

    #[test]
    fn containment_store_refuses_repo_equal_ancestor_descendant_home_and_root() {
        let fx = Fixture::new("store");
        let repo = RepoRoot::new(&fx.repo).unwrap();
        for bad in [
            fx.repo.clone(),
            fx.base.clone(),
            fx.repo.join("backups"),
            PathBuf::from("/"),
        ] {
            assert!(
                StoreRoot::new(&bad, Some(&repo)).is_err(),
                "{}",
                bad.display()
            );
        }
        let ok = StoreRoot::new(&fx.outside.join("backups/deep"), Some(&repo)).unwrap();
        assert_eq!(ok.path(), fx.outside.join("backups/deep").as_path());
        if let Some(home) = std::env::var_os("HOME") {
            assert!(StoreRoot::new(Path::new(&home), Some(&repo)).is_err());
        }
    }

    #[test]
    fn containment_repo_scope_refuses_the_store_and_store_scope_refuses_the_repo() {
        let fx = Fixture::new("roles");
        let repo = RepoRoot::new(&fx.repo).unwrap();
        let store = StoreRoot::new(&fx.outside.join("store"), Some(&repo)).unwrap();
        let repo_scope = Scope::Repo(repo);
        let store_scope = Scope::Store(store);
        assert_eq!(
            reason(admit(&repo_scope, &fx.outside.join("store/a"), Kind::Write)),
            Some(Reason::Outside)
        );
        assert_eq!(
            reason(admit(&store_scope, &fx.repo.join("a.md"), Kind::Write)),
            Some(Reason::Outside)
        );
        assert_eq!(
            admit(&store_scope, &fx.outside.join("store/a/b"), Kind::Write),
            Ok(())
        );
    }

    #[test]
    fn containment_fails_closed_on_an_unreadable_ancestor() {
        use std::os::unix::fs::PermissionsExt as _;
        let fx = Fixture::new("unreadable");
        let locked = fx.repo.join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let probe = std::fs::symlink_metadata(locked.join("inner")).is_err();
        let result = admit(&fx.scope(), &locked.join("inner/a.md"), Kind::Write);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if probe {
            assert_eq!(reason(result), Some(Reason::Unresolved));
        }
        // Running as root reads everything: nothing to assert then.
    }

    #[test]
    fn containment_unscoped_admits_everything() {
        assert_eq!(
            admit(&Scope::Unscoped("test"), Path::new("relative"), Kind::Write),
            Ok(())
        );
    }

    #[test]
    fn containment_refusal_travels_in_an_io_error_with_a_neutral_message() {
        let fx = Fixture::new("message");
        symlink(&fx.outside, fx.repo.join("dir")).unwrap();
        let error: io::Error = admit(&fx.scope(), &fx.repo.join("dir/a.md"), Kind::Write)
            .unwrap_err()
            .into();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let refusal = refusal_of(&error).unwrap();
        assert_eq!(refusal.shown, "dir/a.md");
        assert_eq!(
            error.to_string(),
            "Refused to write dir/a.md: the path resolves outside the repository."
        );
    }
}
