//! Repository name of a working directory.

/// Repo directory name of a hook `cwd`, folding nested Claude worktrees into their repo.
#[must_use]
pub fn repo_from_cwd(cwd: &str) -> Option<String> {
    let marker = "/.claude/worktrees";
    let cwd = if cwd.ends_with(marker) || cwd.contains("/.claude/worktrees/") {
        cwd.split_once(marker).map_or(cwd, |(root, _)| root)
    } else {
        cwd
    };
    let repo = cwd.trim_end_matches('/').rsplit('/').next()?;
    (!repo.is_empty()
        && repo != "."
        && repo != ".."
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
    .then(|| repo.to_owned())
}
