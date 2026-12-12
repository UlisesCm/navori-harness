//! git for the master plan, port of `gitRun` / `git` of `lib/masterplan/state.ts`: the repo's own
//! `git` in `cwd` without the variables a hook may leak (`GIT_DIR`, `GIT_WORK_TREE`,
//! `GIT_INDEX_FILE`), stderr kept, and a deadline.
//!
//! Unlike the pin, a failure keeps its cause: [`GitRun`] says whether the process timed out and
//! with which exit code, so a caller can tell an absent ref from a command that failed (C3), and a
//! timeout is never read as "nothing there" (C8).

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::process::{self, Failure};

/// The default budget of a local git call (`timeout = 15_000`).
pub const LOCAL: Duration = Duration::from_secs(15);
/// The budget of a call that talks to the remote (`30_000`).
pub const REMOTE: Duration = Duration::from_secs(30);

/// What a git call left behind.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitRun {
    /// `status === 0`.
    pub ok: bool,
    /// The budget ran out and git was killed.
    pub timed_out: bool,
    /// Exit code; `None` for a signal, a timeout or a git that did not start.
    pub code: Option<i32>,
    /// stdout, lossy UTF-8.
    pub stdout: String,
    /// stderr, lossy UTF-8 (the spawn error when git did not start).
    pub stderr: String,
}

/// The process environment without the repo-redirecting variables.
fn env() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(key, _)| {
            !["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]
                .iter()
                .any(|name| key == name)
        })
        .collect()
}

/// `gitRun(cwd, args, timeout, input)`.
#[must_use]
pub fn run(cwd: &Path, args: &[&str], timeout: Duration, input: Option<&[u8]>) -> GitRun {
    match process::run_captured("git", args, cwd, &env(), input, timeout) {
        Ok(out) => GitRun {
            ok: out.status.success(),
            timed_out: false,
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        },
        Err(Failure::Timeout) => GitRun {
            timed_out: true,
            stderr: "git timed out".to_owned(),
            ..GitRun::default()
        },
        Err(Failure::Spawn(error)) => GitRun {
            stderr: error.to_string(),
            ..GitRun::default()
        },
    }
}

/// `git(cwd, args)`: stdout of a successful command, `None` when it fails (or times out).
#[must_use]
pub fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let run = run(cwd, args, LOCAL, None);
    run.ok.then_some(run.stdout)
}

/// [`git`] with an explicit budget.
#[must_use]
pub fn git_within(cwd: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let run = run(cwd, args, timeout, None);
    run.ok.then_some(run.stdout)
}

/// Characters a branch name read from `PLAN.md` may never hold: they turn a name into a refspec
/// (`+`, `:`), a pattern (`*`, `?`, `[`) or a path (`\`), or split it (whitespace, controls).
fn has_forbidden(name: &str) -> bool {
    name.chars().any(|c| {
        matches!(c, '+' | ':' | '*' | '?' | '[' | '\\' | '~' | '^')
            || c.is_whitespace()
            || c.is_control()
    }) || name.contains("@{")
}

/// A branch name read from data (C1): not an option, not a refspec, and one `git check-ref-format
/// --branch` accepts unchanged (that command also expands `@{-1}`, which the explicit checks
/// above refuse first). `false` when git cannot answer.
#[must_use]
pub fn valid_branch_name(cwd: &Path, name: &str) -> bool {
    if name.is_empty() || name.starts_with('-') || has_forbidden(name) {
        return false;
    }
    let run = run(cwd, &["check-ref-format", "--branch", name], LOCAL, None);
    run.ok && run.stdout.trim_end_matches('\n') == name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_characters_are_refused_before_git_is_asked() {
        for name in [
            "",
            "-x",
            "--upload-pack=x",
            "+refs/heads/a:refs/heads/b",
            "a:b",
            "a*",
            "a?",
            "a[0]",
            "a\\b",
            "a b",
            "a\tb",
            "@{-1}",
            "a@{u}",
            "a~1",
            "a^",
        ] {
            assert!(
                name.is_empty() || name.starts_with('-') || has_forbidden(name),
                "{name:?}"
            );
        }
        assert!(!has_forbidden("feature/qa-1_x.y"));
    }

    #[test]
    fn git_drops_the_redirecting_variables() {
        let kept: Vec<_> = env().into_iter().map(|(k, _)| k).collect();
        assert!(!kept.iter().any(|k| k == "GIT_DIR"));
    }
}
