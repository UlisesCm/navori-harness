//! The master plan v2 (spec 0063) in Rust, ported from the pinned TS (`lib/masterplan/*`): the
//! one-page `PLAN.md` ([`plan`]), the slice state derived from git marks and the acceptance log
//! ([`state`], over [`git`]), and the verdicts (`accept`) that append to that log.
//!
//! Declared differences from the pin (the CLI gathers them in its `DIVERGENCES` block):
//! - a branch name read from `PLAN.md` is validated with `git check-ref-format --branch` and a
//!   refusal list (`+ : * ? [ \`, whitespace, a leading `-`), and git is handed `--` and explicit
//!   refspecs (C1);
//! - `status` and `check` fetch `navori/acceptance` too and read the descendant of the local and
//!   the remote ref; if they diverge, the read fails closed naming both (C2);
//! - an absent ref and a ref whose `git show` fails are different: the second is an error, never
//!   an empty log (C3);
//! - marks are read from `refs/heads/*` and `refs/remotes/origin/*` only, not from `--all`, and a
//!   timeout fails closed (C8);
//! - an unreadable log or config is one line naming the file, not a stack trace (D1).

pub mod accept;
pub mod git;
pub mod plan;
pub mod state;
pub mod v1;

#[cfg(test)]
mod tests;

use std::fmt;

/// `PlanStateError`: a failure the commands report as `[navori] <message>` with exit 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStateError(pub String);

impl fmt::Display for PlanStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PlanStateError {}

/// Result of the master plan reads.
pub type Result<T> = std::result::Result<T, PlanStateError>;

/// `PlanStateError(message)`.
pub(crate) fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(PlanStateError(message.into()))
}
