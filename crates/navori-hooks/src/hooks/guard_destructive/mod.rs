//! Pure text rules of guard-destructive.sh (spec 0057 T28, first increment).
//!
//! Ported so far, in the shell's order: empty command, the byte/line/heredoc ceilings, the
//! PII-egress Bash lane ([`pii_bash`], behind a [`pii_bash::Probe`] for the host facts), the
//! no-rule-token fast path and rules 1 (skip-verify), 1b (the progress ratchet on a commit, with
//! its landing and worktree resolution), 2 (force-push to base), 3 (recursive rm
//! over root/home/system/scratch root or a variable), 3b (`--no-preserve-root`), 4 (fork bomb),
//! 5 (block device), 6 and 6b (shell rewrites of managed files), 6d (copies onto exact
//! render-owned paths), 6c (the Pi arm: control plane, `pi --no-extensions`, shared `deny` and
//! `ask` rules) and 7 (whole-tree discards of uncommitted work), which is the whole base block.
//! Nothing here audits; host facts arrive in [`Host`] and repository state through a
//! [`Repo`] ([`crate::shell::repo::System`] is the one adapter that runs `git`). The partials
//! this script shares with other hooks (`hook-input`, `resolve-worktree`, `progress-ratchet`)
//! live in [`crate::shell`].
//!
//! The PII lane is measured only under the glibc locales. Under `Locale::Utf8` (macOS, bash 3.2)
//! a command that passes its gate is `Err(`[`pii_bash::UNMEASURED`]`)`: in shadow the CLI maps
//! it to `runner::unobserved()`, and outside shadow it is a fail-closed `safe_failure` (`ask` on
//! Claude, exit 2 on Codex and Pi), which is stricter than the shell. Promoting guard-destructive
//! to `active` on macOS therefore requires deferring the hook to the shell in `prepare` (as
//! before stdin) or making `pii_bash::eligible(Locale::Utf8)` true after measuring it. In
//! shadow it also hides every rule for those commands, not only the PII one.

pub mod copy_dest;
mod discard;
pub mod entry;
mod pi;
pub mod pii_bash;
pub(crate) mod rendered;
mod rules;
pub mod search;
mod tr;

pub use pi::ask_answer;
pub use rendered::Rendered;

use std::cell::OnceCell;

use crate::runner::Engine;
use crate::shell::Locale;
use crate::shell::hook_input::{self, Host};
use crate::shell::inert::Rules;
use crate::shell::pii_egress::{self, Code};
use crate::shell::repo::Repo;

/// What the ported rules decide for one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `block <message> <reason> [route]`: exit 2.
    Block {
        /// First argument of the shell's `block`.
        message: String,
        /// Allowlisted audit reason code.
        reason: &'static str,
        /// Route line, when the rule has a safe alternative.
        route: Option<&'static str>,
    },
    /// Exit 0 with nothing printed, audited as `skip`.
    Skip {
        /// The reason text the retired audit log carried for this skip.
        reason: &'static str,
    },
    /// Every rule of the base block let the command through (exit 0). The blocks after it
    /// (search lane, user section) still apply.
    Allow {
        /// The fast path saw only copy/move/install/link tokens (`nv_copy_only=1`): audited as
        /// `skip` ("no rule token in the command") unless `ask` is set.
        copy_only: bool,
        /// The first shared `ask` rule a Pi segment matched (`navori_pi_ask`). The exit trap
        /// answers `ask` with [`ask_answer`] when the script exits 0.
        ask: Option<String>,
    },
    /// Rule 1b blocked the commit and printed its own verdict: exit 2, audit reason
    /// `unspecified`, `stderr` exactly as the lane writes it.
    Ratchet {
        /// The lane's two lines.
        stderr: String,
    },
    /// The PII-egress lane blocked the request: exit 2, audit reason `pii-egress`, and the
    /// lane's own stderr (never the command). `code` is never `Clean`.
    PiiEgress {
        /// Why it blocked.
        code: Code,
    },
}

/// Command lengths as the shell counts them: characters, or bytes under `LC_ALL=C`.
fn length(cmd: &str, locale: Locale) -> usize {
    match locale {
        Locale::Utf8 | Locale::GnuUtf8 => cmd.chars().count(),
        Locale::C => cmd.len(),
    }
}

/// Evaluate the ported rules for an extracted command.
///
/// # Errors
/// Returns a description of a policy pattern that failed to compile, or of a host state the
/// model does not reproduce (rule 1b cannot enter the tree it measures: bash's own `cd` error,
/// with its script line number, is the shell's answer there).
pub fn evaluate(
    cmd: &str,
    rendered: &Rendered,
    engine: Engine,
    host: &Host,
    repo: &dyn Repo,
    locale: Locale,
    probe: &dyn pii_bash::Probe,
) -> Result<Outcome, String> {
    evaluate_in(
        cmd,
        rendered,
        engine,
        host,
        &Project::fixed(&host.project_dir),
        repo,
        locale,
        probe,
    )
}

/// [`evaluate`] with a [`Project`] the rules read only when they need it.
#[allow(
    clippy::too_many_arguments,
    reason = "the script's inputs, one per fact"
)]
fn evaluate_in(
    cmd: &str,
    rendered: &Rendered,
    engine: Engine,
    host: &Host,
    project: &Project<'_>,
    repo: &dyn Repo,
    locale: Locale,
    probe: &dyn pii_bash::Probe,
) -> Result<Outcome, String> {
    rules::evaluate(
        cmd,
        rendered,
        engine,
        host,
        project,
        repo,
        Rules::get(locale),
        probe,
    )
}

/// `nv_project_dir`, read when a rule needs it. Under Codex and Pi it costs a `git rev-parse`,
/// so a command that ends in the fast path, or that no rule reads it for, never pays for it.
pub(crate) struct Project<'a> {
    source: Source<'a>,
    cell: OnceCell<String>,
}

enum Source<'a> {
    /// Already known (`Host::project_dir`).
    Fixed(&'a str),
    /// `hook_input::project_dir`, on first read.
    Resolve {
        engine: Engine,
        claude_project_dir: Option<&'a str>,
        cwd: &'a str,
        repo: &'a dyn Repo,
    },
}

impl<'a> Project<'a> {
    /// A directory that is already known.
    pub(crate) fn fixed(dir: &'a str) -> Self {
        Self {
            source: Source::Fixed(dir),
            cell: OnceCell::new(),
        }
    }

    /// The directory `hook_input::project_dir` names, resolved on first read.
    pub(crate) fn lazy(
        engine: Engine,
        claude_project_dir: Option<&'a str>,
        cwd: &'a str,
        repo: &'a dyn Repo,
    ) -> Self {
        Self {
            source: Source::Resolve {
                engine,
                claude_project_dir,
                cwd,
                repo,
            },
            cell: OnceCell::new(),
        }
    }

    /// The project directory; the first call resolves it, the rest reuse that answer.
    pub(crate) fn get(&self) -> &str {
        match self.source {
            Source::Fixed(dir) => dir,
            Source::Resolve {
                engine,
                claude_project_dir,
                cwd,
                repo,
            } => self
                .cell
                .get_or_init(|| hook_input::project_dir(engine, claude_project_dir, cwd, repo)),
        }
    }
}

/// The whole script's answer: what the host sees and what the exit trap records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// Exit status, 0 or 2.
    pub status: i32,
    /// Exact stdout (the trap's `ask` answer, or nothing).
    pub stdout: String,
    /// Exact stderr.
    pub stderr: Vec<u8>,
    /// The retired audit verdict label; kept because the decision tests assert it.
    pub verdict: &'static str,
    /// The retired audit reason; kept because the decision tests assert it.
    pub reason: String,
}

/// The base block, the tgrep search lane after it (when the script carries it) and the exit
/// trap's `ask`, composed as the rendered script runs them. The user section is not modeled:
/// it must be empty.
///
/// # Errors
/// The errors of [`evaluate`] and [`search::evaluate`].
pub fn decide(
    cmd: &str,
    rendered: &Rendered,
    engine: Engine,
    host: &Host,
    repo: &dyn Repo,
    locale: Locale,
    probe: &dyn pii_bash::Probe,
) -> Result<Decision, String> {
    decide_in(
        cmd,
        rendered,
        engine,
        host,
        &Project::fixed(&host.project_dir),
        repo,
        locale,
        probe,
    )
}

/// [`decide`] with a [`Project`] the rules and the search lane read only when they need it.
#[allow(
    clippy::too_many_arguments,
    reason = "the script's inputs, one per fact"
)]
pub(crate) fn decide_in(
    cmd: &str,
    rendered: &Rendered,
    engine: Engine,
    host: &Host,
    project: &Project<'_>,
    repo: &dyn Repo,
    locale: Locale,
    probe: &dyn pii_bash::Probe,
) -> Result<Decision, String> {
    let blocked = |stderr: Vec<u8>, reason: &str| Decision {
        status: 2,
        stdout: String::new(),
        stderr,
        verdict: "block",
        reason: reason.to_owned(),
    };
    let (copy_only, ask) =
        match evaluate_in(cmd, rendered, engine, host, project, repo, locale, probe)? {
            // Its own stderr: the lane never prints the command, so it skips `block_stderr`.
            Outcome::PiiEgress { code } => {
                return Ok(Decision {
                    status: 2,
                    stdout: String::new(),
                    stderr: pii_egress::stderr(code).as_bytes().to_vec(),
                    verdict: "block",
                    reason: "pii-egress".to_owned(),
                });
            }
            Outcome::Block {
                message,
                reason,
                route,
            } => return Ok(blocked(block_stderr(cmd, &message, route, locale), reason)),
            Outcome::Ratchet { stderr } => return Ok(blocked(stderr.into_bytes(), "unspecified")),
            Outcome::Skip { reason } => {
                return Ok(Decision {
                    status: 0,
                    stdout: String::new(),
                    stderr: Vec::new(),
                    verdict: "skip",
                    reason: reason.to_owned(),
                });
            }
            Outcome::Allow { copy_only, ask } => (copy_only, ask),
        };
    let (mut verdict, mut reason) = if copy_only && ask.is_none() {
        ("skip", "no rule token in the command".to_owned())
    } else {
        ("allow", String::new())
    };
    let search = if rendered.search_lane {
        search::evaluate_in(cmd, host, project, repo, locale)?
    } else {
        search::Search::Pass
    };
    match search {
        search::Search::Block { stderr } => {
            return Ok(blocked(
                stderr.into_bytes(),
                "content search routed to the index",
            ));
        }
        search::Search::FailOpen => {
            verdict = "fail-open";
            reason = "search-index-unavailable".to_owned();
        }
        search::Search::Pass => {}
    }
    let mut stdout = String::new();
    if let Some(prefix) = ask {
        let (answer, why) = ask_answer(&prefix, locale);
        stdout = answer;
        verdict = "ask";
        reason = why;
    }
    Ok(Decision {
        status: 0,
        stdout,
        stderr: Vec::new(),
        verdict,
        reason,
    })
}

/// Exact stderr of the shell's `block`: reason, the command cut at 2000 characters (bytes under
/// `LC_ALL=C`), and the route when there is one.
#[must_use]
pub fn block_stderr(cmd: &str, message: &str, route: Option<&str>, locale: Locale) -> Vec<u8> {
    let mut out = format!("[navori] BLOCKED by guard-destructive: {message}\n[navori] command: ")
        .into_bytes();
    match locale {
        Locale::Utf8 | Locale::GnuUtf8 => {
            out.extend(cmd.chars().take(2000).collect::<String>().bytes());
        }
        Locale::C => out.extend_from_slice(&cmd.as_bytes()[..cmd.len().min(2000)]),
    }
    out.push(b'\n');
    if let Some(route) = route {
        out.extend(format!("[navori] route: {route}\n").bytes());
    }
    out
}
