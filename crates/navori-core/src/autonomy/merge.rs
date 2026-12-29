//! `navori merge` (spec 0073 R4): the conditions under which the director may merge a PR into an
//! integration branch, evaluated over facts read right before acting.
//!
//! [`run`] walks the conditions in a fixed order and stops at the first that fails, naming it. It
//! reads every fact through [`Facts`], so a test answers with recorded gh and git facts and checks
//! that a refusal never reached `gh pr merge`. The real reader is [`super::live::Live`].
//!
//! The decision row is appended before the merge, under the store lock: if the log cannot be
//! written there is no merge. After the row, the PR is read once more, and a head or base that
//! moved refuses; `gh pr merge --match-head-commit` is the final guard on GitHub's side.
//!
//! Everything here is a seatbelt, not a boundary: the sealed review proves the integrity of what
//! was reviewed, not the independence of the reviewer, which is why every autonomous merge also
//! needs the director's own second review.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr as _;

use super::consent::State;
use super::github::{Check, CheckState, Pr, WorkflowRun};
use super::{Autonomy, KnownRed, MergeMethod, Mode};

/// The condition a refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// `gh` did not answer (or `git fetch` failed): "Sin conexion".
    Offline,
    /// No consent, a stale one, or a level below `orchestrated`.
    Consent,
    /// Not run from the director checkout.
    Checkout,
    /// No live lease of this session, or another session holds it.
    Lease,
    /// The project file or the key is invalid, or there is no key.
    Config,
    /// The PR is closed, a draft or from a fork.
    Pr,
    /// The base is not an integration branch.
    Base,
    /// No single clean linked worktree at the PR head.
    Worktree,
    /// No APPROVED, sealed review.
    Review,
    /// The review was sealed against another target.
    ReviewTarget,
    /// The review is of other content.
    ReviewContent,
    /// The receipt is missing, uncovered, drifted or stale.
    Receipt,
    /// No second review of the director for this PR and sha.
    SecondReview,
    /// The PR touches the flight rules or the autonomy subtree.
    Policy,
    /// A red check that is not in the `knownReds` of the base.
    RedOutside,
    /// A tolerated red whose entry expired.
    RedExpired,
    /// A tolerated red whose issue is closed.
    RedClosed,
    /// Checks still running.
    Pending,
    /// The PR has no checks at all.
    NoChecks,
    /// The check list may be truncated, so a red could be missing from it.
    ChecksUnreadable,
    /// The PR head or base moved while merging.
    Changed,
    /// The decision row could not be written.
    Journal,
    /// `gh pr merge` failed.
    Merge,
}

impl Condition {
    /// The id the refusal prints and tests match.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Consent => "consent",
            Self::Checkout => "director-checkout",
            Self::Lease => "director-lease",
            Self::Config => "config",
            Self::Pr => "pr-state",
            Self::Base => "integration-base",
            Self::Worktree => "worktree",
            Self::Review => "review",
            Self::ReviewTarget => "review-target",
            Self::ReviewContent => "review-content",
            Self::Receipt => "receipt",
            Self::SecondReview => "second-review",
            Self::Policy => "policy",
            Self::RedOutside => "red-outside-known-reds",
            Self::RedExpired => "red-expired",
            Self::RedClosed => "red-issue-closed",
            Self::Pending => "pending-checks",
            Self::NoChecks => "no-checks",
            Self::ChecksUnreadable => "checks-unreadable",
            Self::Changed => "changed",
            Self::Journal => "decision-log",
            Self::Merge => "merge-failed",
        }
    }
}

/// A merge that did not happen, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The first condition that failed.
    pub condition: Condition,
    /// What the user reads.
    pub message: String,
}

impl Refusal {
    /// A refusal naming `condition`.
    #[must_use]
    pub fn new(condition: Condition, message: impl Into<String>) -> Self {
        Self {
            condition,
            message: message.into(),
        }
    }

    /// "Sin conexion": `gh` (or the fetch) did not answer, so nothing is merged.
    #[must_use]
    pub fn offline(what: &str) -> Self {
        Self::new(
            Condition::Offline,
            format!("Sin conexion: {what}; nothing was merged"),
        )
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.condition.as_str(), self.message)
    }
}

impl std::error::Error for Refusal {}

/// What the lease says about the calling session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseOutcome {
    /// A live lease of this session.
    Mine,
    /// A live lease of another session.
    Foreign(String),
    /// No live lease.
    None,
    /// The session has no id (`CLAUDE_CODE_SESSION_ID` or `PI_SESSION_ID`).
    NoSession,
}

/// The role facts: consent, checkout and lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// The state of the consent.
    pub state: State,
    /// The consented level; `off` unless the consent is valid.
    pub level: Mode,
    /// Why there is no consent when the identity itself is missing.
    pub note: Option<String>,
    /// A stale consent that could not be deleted.
    pub deletion_error: Option<String>,
    /// The process runs in the main checkout (not a linked worktree).
    pub at_director_checkout: bool,
    /// The director checkout recorded at consent, or this checkout when there is none.
    pub director_checkout: String,
    /// The lease.
    pub lease: LeaseOutcome,
}

/// One worktree of the repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Its path.
    pub path: PathBuf,
    /// The branch checked out, without `refs/heads/`.
    pub branch: Option<String>,
    /// Its `HEAD`.
    pub head: String,
    /// A linked worktree (not the main checkout).
    pub linked: bool,
    /// No changes outside `.navori/state`.
    pub clean: bool,
}

/// What the PR worktree's sealed review says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewState {
    /// No readable `review_<feature>.json`, or one that cannot be verified.
    Missing(String),
    /// Its verdict is not `APPROVED` (or it belongs to another feature).
    NotApproved,
    /// Not a sealed producer evidence (invalid, missing, or changed during the review).
    Unsealed(String),
    /// Sealed against another target than the PR base.
    TargetMismatch(Option<String>),
    /// Sealed and correlated against the current content.
    Checked {
        /// `correlated`, `changed-after-review`, `unavailable`...
        correlation: String,
        /// The identity fields that changed, for `changed-after-review`.
        differs: Vec<String>,
        /// Hash of the sidecar, kept as evidence.
        hash: String,
    },
}

/// What the PR worktree's receipt says (read only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiptState {
    /// Absent or unreadable.
    Unavailable(String),
    /// Paths the receipt does not cover or whose bytes changed.
    Findings {
        /// Publish-set paths not in the receipt.
        uncovered: Vec<String>,
        /// Recorded paths that changed, vanished or reappeared.
        drift: Vec<String>,
    },
    /// The gate, the inputs or the format changed since it was signed.
    Stale(Vec<String>),
    /// Covers the delivery.
    Ok {
        /// Hash of the receipt file, kept as evidence.
        hash: String,
    },
}

/// Whether the PR touches what the director may not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// `.navori/flight-rules.json` is among the PR files.
    pub flight_rules_touched: bool,
    /// The `autonomy` subtree differs between the base and the head.
    pub autonomy_changed: bool,
}

/// The decision row, written before the merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// PR number.
    pub pr: u64,
    /// The head sha being merged.
    pub sha: String,
    /// What was decided.
    pub decision: String,
    /// The evidence lines.
    pub evidence: Vec<String>,
}

/// Everything `navori merge` reads or does. The real implementation talks to `git` and `gh`; a
/// test answers from recorded facts.
pub trait Facts {
    /// Consent, checkout and lease. A real reader fetches the integration branches here, once the
    /// consent looks valid, so the `knownReds` hash is checked against a fresh base.
    ///
    /// # Errors
    /// A [`Refusal`] when the facts cannot be read.
    fn role(&self) -> Result<Role, Refusal>;
    /// Renews the lease of this session.
    ///
    /// # Errors
    /// A [`Refusal`] when it cannot be renewed.
    fn renew_lease(&self) -> Result<(), Refusal>;
    /// The `autonomy` key of the project file.
    ///
    /// # Errors
    /// A [`Refusal`] for an invalid or missing key.
    fn autonomy(&self) -> Result<Autonomy, Refusal>;
    /// The PR, read from GitHub.
    ///
    /// # Errors
    /// [`Condition::Offline`] when `gh` fails.
    fn pr(&self, number: u64) -> Result<Pr, Refusal>;
    /// Every worktree of the repo, the main checkout first.
    ///
    /// # Errors
    /// A [`Refusal`] when git cannot list them.
    fn worktrees(&self) -> Result<Vec<Worktree>, Refusal>;
    /// The review of `feature` in `worktree`, against `base`.
    ///
    /// # Errors
    /// A [`Refusal`] when it cannot be read at all.
    fn review(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
    ) -> Result<ReviewState, Refusal>;
    /// The receipt of `feature` in `worktree`, against `base`. Read only.
    ///
    /// # Errors
    /// A [`Refusal`] when it cannot be read at all.
    fn receipt(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
    ) -> Result<ReceiptState, Refusal>;
    /// [`Facts::receipt`] for the receipt of PR `pr`: a `--gate-ran ci` receipt is judged by the
    /// same evaluation as `navori receipt ci`, not by the PR checks (#2145). The
    /// default knows no CI evidence.
    ///
    /// # Errors
    /// As [`Facts::receipt`].
    fn receipt_for_pr(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
        _pr: u64,
    ) -> Result<ReceiptState, Refusal> {
        self.receipt(worktree, feature, base)
    }
    /// Whether the log holds the director's second review of this PR at this sha.
    ///
    /// # Errors
    /// [`Condition::Journal`] when the log cannot be read.
    fn has_second_review(&self, pr: u64, sha: &str) -> Result<bool, Refusal>;
    /// Whether the PR touches the flight rules or the autonomy subtree.
    ///
    /// # Errors
    /// A [`Refusal`] when the base or head config cannot be compared.
    fn policy(&self, pr: &Pr) -> Result<Policy, Refusal>;
    /// The `knownReds` of `origin/<base>:navori.config.json`.
    ///
    /// # Errors
    /// [`Condition::Config`] when that copy cannot be read.
    fn base_reds(&self, base: &str) -> Result<Vec<KnownRed>, Refusal>;
    /// The Actions run `id`. Read only for a red check whose job is green in another run.
    ///
    /// # Errors
    /// [`Condition::Offline`] when `gh` fails.
    fn workflow_run(&self, id: u64) -> Result<WorkflowRun, Refusal>;
    /// Whether the tracking issue is open.
    ///
    /// # Errors
    /// [`Condition::Offline`] when `gh` fails.
    fn issue_is_open(&self, number: u64) -> Result<bool, Refusal>;
    /// The current instant.
    fn now(&self) -> jiff::Timestamp;
    /// Appends the decision row under the store lock.
    ///
    /// # Errors
    /// [`Condition::Journal`] when the lock or the write fails.
    fn record(&self, record: &Record) -> Result<(), Refusal>;
    /// Runs `gh pr merge <n> --<method> --match-head-commit <sha>`.
    ///
    /// # Errors
    /// [`Condition::Merge`] when it fails.
    fn merge(&self, pr: &Pr, method: MergeMethod) -> Result<(), Refusal>;
}

/// What `navori merge` is asked to merge.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// PR number.
    pub pr: u64,
    /// The feature slug the review and the receipt are named by.
    pub feature: &'a str,
}

/// A merge that happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// PR number.
    pub pr: u64,
    /// The head sha that was merged.
    pub sha: String,
    /// The base it went into.
    pub base: String,
    /// The method used.
    pub method: MergeMethod,
    /// The reds that were tolerated, as `workflow/job#issue`.
    pub tolerated: Vec<String>,
}

/// The role conditions: a valid consent at `orchestrated`, the director checkout and a live lease
/// of this session. `director log` asks the same of its caller.
///
/// # Errors
/// The [`Refusal`] naming the first role condition that fails.
pub fn check_role(role: &Role) -> Result<(), Refusal> {
    let who = |role: &Role| {
        format!(
            "only the director merges (director checkout {})",
            role.director_checkout
        )
    };
    match role.state {
        State::Missing => {
            let why = role.note.as_deref().unwrap_or(
                "no consent for this repo: run `navori autonomy consent` in the main checkout from an interactive terminal",
            );
            return Err(Refusal::new(Condition::Consent, why));
        }
        State::Stale(component) => {
            let mut message = if component.deletes() {
                format!(
                    "the consent is stale ({}) and was deleted: run `navori autonomy consent` in the main checkout from an interactive terminal",
                    component.as_str()
                )
            } else {
                format!(
                    "the consent does not apply here ({}): this checkout or this navori is wider than what was consented, and the stored consent is kept; run `navori autonomy status` to see why, and `navori autonomy consent` in the main checkout from an interactive terminal if you want to grant it",
                    component.as_str()
                )
            };
            if let Some(error) = &role.deletion_error {
                message.push_str(&format!(" ({error})"));
            }
            return Err(Refusal::new(Condition::Consent, message));
        }
        State::Valid => {}
    }
    if role.level < Mode::Orchestrated {
        return Err(Refusal::new(
            Condition::Consent,
            format!(
                "the consented level is {}: navori merge needs orchestrated",
                role.level.as_str()
            ),
        ));
    }
    if !role.at_director_checkout {
        return Err(Refusal::new(
            Condition::Checkout,
            format!(
                "{}: run it there. If no other session is the director, `navori director status` in that checkout takes the role",
                who(role)
            ),
        ));
    }
    match &role.lease {
        LeaseOutcome::Mine => Ok(()),
        LeaseOutcome::Foreign(session) => Err(Refusal::new(
            Condition::Lease,
            format!(
                "{}: there is already a director (session {session}); ask the director to merge",
                who(role)
            ),
        )),
        LeaseOutcome::None => Err(Refusal::new(
            Condition::Lease,
            format!(
                "{}: this session holds no live director lease. If no other session is the director, `navori director status` in that checkout takes the role",
                who(role)
            ),
        )),
        LeaseOutcome::NoSession => Err(Refusal::new(
            Condition::Lease,
            format!(
                "{}: this session has no id (CLAUDE_CODE_SESSION_ID or PI_SESSION_ID); ask the director to merge",
                who(role)
            ),
        )),
    }
}

fn check_pr(pr: &Pr, autonomy: &Autonomy) -> Result<(), Refusal> {
    let number = pr.number;
    if !pr.open {
        return Err(Refusal::new(
            Condition::Pr,
            format!("PR #{number} is not open"),
        ));
    }
    if pr.draft {
        return Err(Refusal::new(
            Condition::Pr,
            format!("PR #{number} is a draft"),
        ));
    }
    if pr.cross_repository {
        return Err(Refusal::new(
            Condition::Pr,
            format!("PR #{number} comes from a fork"),
        ));
    }
    if !autonomy.integration_branches.contains(&pr.base) {
        return Err(Refusal::new(
            Condition::Base,
            format!(
                "PR #{number} targets {}, which is not an integration branch ({})",
                pr.base,
                autonomy.integration_branches.join(", ")
            ),
        ));
    }
    Ok(())
}

/// The single clean linked worktree whose branch is the PR head, at the PR head commit.
fn pick_worktree<'a>(worktrees: &'a [Worktree], pr: &Pr) -> Result<&'a Worktree, Refusal> {
    let fail = |why: String| Refusal::new(Condition::Worktree, why);
    let mut matching = worktrees
        .iter()
        .filter(|w| w.linked && w.branch.as_deref() == Some(pr.head_ref.as_str()));
    let (Some(worktree), None) = (matching.next(), matching.next()) else {
        return Err(fail(format!(
            "there is no single linked worktree on {}: the reviewed head must live in exactly one",
            pr.head_ref
        )));
    };
    if worktree.head != pr.head_oid {
        return Err(fail(format!(
            "the worktree {} is at {} but the PR head is {}",
            worktree.path.display(),
            worktree.head,
            pr.head_oid
        )));
    }
    if !worktree.clean {
        return Err(fail(format!(
            "the worktree {} has uncommitted changes",
            worktree.path.display()
        )));
    }
    Ok(worktree)
}

fn check_review(state: &ReviewState, base: &str) -> Result<String, Refusal> {
    match state {
        ReviewState::Missing(why) => Err(Refusal::new(
            Condition::Review,
            format!("no APPROVED review recorded by navori: {why}"),
        )),
        ReviewState::NotApproved => Err(Refusal::new(
            Condition::Review,
            "the review is not APPROVED for this feature",
        )),
        ReviewState::Unsealed(status) => Err(Refusal::new(
            Condition::Review,
            format!("the review has no sealed producer evidence ({status})"),
        )),
        ReviewState::TargetMismatch(found) => Err(Refusal::new(
            Condition::ReviewTarget,
            format!(
                "the review was sealed against {}, not against {base}",
                found.as_deref().unwrap_or("no target")
            ),
        )),
        ReviewState::Checked {
            correlation,
            differs,
            hash,
        } => {
            let base_only = correlation == "changed-after-review" && differs == &["base"];
            if correlation == "correlated" || base_only {
                Ok(hash.clone())
            } else {
                let why = if differs.is_empty() {
                    String::new()
                } else {
                    format!(": {} differs", differs.join(", "))
                };
                Err(Refusal::new(
                    Condition::ReviewContent,
                    format!("the review is of other content ({correlation}{why})"),
                ))
            }
        }
    }
}

fn check_receipt(state: &ReceiptState) -> Result<String, Refusal> {
    let fail = |why: String| Err(Refusal::new(Condition::Receipt, why));
    match state {
        ReceiptState::Unavailable(why) => fail(format!("no receipt covers this delivery: {why}")),
        ReceiptState::Findings { uncovered, drift } => fail(format!(
            "the receipt does not cover the delivery (uncovered: {}; drift: {})",
            uncovered.join(", "),
            drift.join(", ")
        )),
        ReceiptState::Stale(what) => fail(format!("the receipt is stale ({})", what.join(", "))),
        ReceiptState::Ok { hash } => Ok(hash.clone()),
    }
}

fn is_expired(expires: &str, now: jiff::Timestamp) -> bool {
    if let Ok(date) = jiff::civil::Date::from_str(expires) {
        let today = now.to_zoned(jiff::tz::TimeZone::UTC).date();
        return date < today;
    }
    jiff::Timestamp::from_str(expires).map_or(true, |at| at <= now)
}

/// The page size of `statusCheckRollup` in `gh pr view`: a list this long may be truncated.
const MAX_READABLE_CHECKS: usize = 100;

/// Whether `run` ran the job of the red `check` and ended it green.
///
/// A matrix job cancelled before it expands reports its bare name, `probe` instead of
/// `probe (linux)`, so without a check of the exact name every expansion must be green. A check of
/// the exact name, skipped included, settles it alone: `test (e2e)` may be another job's name.
fn ran_green(pr: &Pr, check: &Check, run: u64) -> bool {
    let jobs = || {
        pr.checks
            .iter()
            .filter(move |c| c.run == Some(run) && c.workflow == check.workflow)
    };
    let is_expansion = |name: &str| {
        name.strip_prefix(check.job.as_str())
            .is_some_and(|rest| rest.starts_with(" (") && rest.ends_with(')'))
    };
    let mut same: Vec<&Check> = jobs().filter(|c| c.job == check.job).collect();
    if same.is_empty() {
        same = jobs().filter(|c| is_expansion(&c.job)).collect();
    }
    !same.is_empty() && same.iter().all(|c| c.succeeded)
}

/// The only event whose runs can cover each other, the one `receipt ci` lists: two `push` or
/// `workflow_dispatch` runs of one commit may differ in branch or inputs.
const COVERING_EVENT: &str = "pull_request";

/// Whether `check` is red only because its `pull_request` run was cancelled while another one of
/// the same workflow and commit finished green, as `receipt ci` decides it (#1968, #2199).
///
/// The run decides, not the check: an `if: always()` job of a cancelled run ends in `FAILURE`. The
/// other run must be green as a whole and must have run this same job, so a run that skipped it
/// covers nothing.
fn is_superseded(
    pr: &Pr,
    check: &Check,
    workflow_run: &mut dyn FnMut(u64) -> Result<WorkflowRun, Refusal>,
) -> Result<bool, Refusal> {
    let Some(id) = check.run else {
        return Ok(false);
    };
    let green: BTreeSet<u64> = pr
        .checks
        .iter()
        .filter_map(|c| c.run)
        .filter(|other| *other != id && ran_green(pr, check, *other))
        .collect();
    if green.is_empty() {
        return Ok(false);
    }
    let own = workflow_run(id)?;
    if own.conclusion.as_deref() != Some("cancelled")
        || own.head_sha != pr.head_oid
        || own.event != COVERING_EVENT
    {
        return Ok(false);
    }
    for other in green {
        let other = workflow_run(other)?;
        if other.conclusion.as_deref() == Some("success")
            && other.head_sha == pr.head_oid
            && other.workflow_id == own.workflow_id
            && other.event == own.event
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The reds a merge goes ahead with.
#[derive(Debug, Default)]
struct Tolerated {
    /// `knownReds` entries, as `<check>#<issue>`.
    known: Vec<String>,
    /// Cancelled runs another green run of the same commit covers.
    superseded: BTreeSet<u64>,
}

/// Checks the rollup against the `knownReds` of the base: every red must be an exact entry that
/// has not expired and whose issue is open, or belong to a superseded run ([`is_superseded`]);
/// pending checks wait; no checks is no green. Returns the tolerated reds.
fn check_checks(pr: &Pr, reds: &[KnownRed], facts: &dyn Facts) -> Result<Tolerated, Refusal> {
    let now = facts.now();
    if pr.checks.is_empty() {
        return Err(Refusal::new(
            Condition::NoChecks,
            format!(
                "PR #{} has no checks: without CI there is no green",
                pr.number
            ),
        ));
    }
    // `gh pr view` pages `statusCheckRollup` (like `files`), so a full page may hide more checks,
    // and a red among them would go unseen: refuse rather than judge a partial list.
    if pr.checks.len() >= MAX_READABLE_CHECKS {
        return Err(Refusal::new(
            Condition::ChecksUnreadable,
            format!(
                "PR #{} reports {} checks or more: cannot read all checks",
                pr.number, MAX_READABLE_CHECKS
            ),
        ));
    }
    let mut tolerated = Tolerated::default();
    let mut runs: BTreeMap<u64, WorkflowRun> = BTreeMap::new();
    let mut workflow_run = |id: u64| {
        if let Some(run) = runs.get(&id) {
            return Ok(run.clone());
        }
        let run = facts.workflow_run(id)?;
        runs.insert(id, run.clone());
        Ok(run)
    };
    for check in pr.checks.iter().filter(|c| c.state == CheckState::Failed) {
        if is_superseded(pr, check, &mut workflow_run)? {
            tolerated.superseded.extend(check.run);
            continue;
        }
        let name = if check.workflow.is_empty() {
            check.job.clone()
        } else {
            format!("{}/{}", check.workflow, check.job)
        };
        // A check with no workflow (GitHub-app check, commit status) matches only an entry with
        // no `workflow`, and the other way round.
        let Some(red) = reds.iter().find(|r| {
            r.workflow.as_deref().unwrap_or_default() == check.workflow && r.job == check.job
        }) else {
            return Err(Refusal::new(
                Condition::RedOutside,
                format!("{name} is red and is not in the knownReds of the base"),
            ));
        };
        if is_expired(&red.expires, now) {
            return Err(Refusal::new(
                Condition::RedExpired,
                format!(
                    "{name} is red and its knownReds entry expired on {}",
                    red.expires
                ),
            ));
        }
        if !facts.issue_is_open(red.issue)? {
            return Err(Refusal::new(
                Condition::RedClosed,
                format!("{name} is red and its issue #{} is closed", red.issue),
            ));
        }
        tolerated.known.push(format!("{name}#{}", red.issue));
    }
    if pr.checks.iter().any(|c| c.state == CheckState::Pending) {
        return Err(Refusal::new(
            Condition::Pending,
            format!("PR #{} still has pending checks: wait", pr.number),
        ));
    }
    Ok(tolerated)
}

/// Evaluates R4 and, when every condition holds, merges. Stops at the first condition that fails.
///
/// # Errors
/// The first [`Refusal`]; `gh pr merge` ran only when this returns `Ok`.
pub fn run(facts: &dyn Facts, request: &Request<'_>) -> Result<Merged, Refusal> {
    let role = facts.role()?;
    check_role(&role)?;
    facts.renew_lease()?;
    let autonomy = facts.autonomy()?;
    let pr = facts.pr(request.pr)?;
    check_pr(&pr, &autonomy)?;
    let worktrees = facts.worktrees()?;
    let worktree = pick_worktree(&worktrees, &pr)?;
    let review_hash = check_review(
        &facts.review(worktree, request.feature, &pr.base)?,
        &pr.base,
    )?;
    let receipt_hash =
        check_receipt(&facts.receipt_for_pr(worktree, request.feature, &pr.base, pr.number)?)?;
    if !facts.has_second_review(pr.number, &pr.head_oid)? {
        return Err(Refusal::new(
            Condition::SecondReview,
            format!(
                "no second review of the director for PR #{} at {}: review the diff in a fresh context, then run `navori director log --rule second-review --pr {} --sha {} --decision <verdict> --evidence <handoff path>`",
                pr.number, pr.head_oid, pr.number, pr.head_oid
            ),
        ));
    }
    let policy = facts.policy(&pr)?;
    if policy.flight_rules_touched || policy.autonomy_changed {
        return Err(Refusal::new(
            Condition::Policy,
            format!(
                "PR #{} changes {}: it is not eligible and goes to the owner's queue",
                pr.number,
                if policy.flight_rules_touched {
                    "the flight rules"
                } else {
                    "the autonomy key"
                }
            ),
        ));
    }
    let reds = facts.base_reds(&pr.base)?;
    let tolerated = check_checks(&pr, &reds, facts)?;
    let mut evidence = vec![
        format!("pr:#{}", pr.number),
        format!("sha:{}", pr.head_oid),
        format!("base:{}", pr.base),
        format!("method:{}", autonomy.merge_method.as_str()),
        format!("review:{review_hash}"),
        format!("receipt:{receipt_hash}"),
        "second-review:logged".to_owned(),
        format!("checks:{}", pr.checks.len()),
    ];
    evidence.extend(tolerated.known.iter().map(|red| format!("known-red:{red}")));
    evidence.extend(
        tolerated
            .superseded
            .iter()
            .map(|run| format!("superseded-run:{run}")),
    );
    facts.record(&Record {
        pr: pr.number,
        sha: pr.head_oid.clone(),
        decision: format!(
            "merge PR #{} at {} into {}",
            pr.number, pr.head_oid, pr.base
        ),
        evidence,
    })?;
    // The row above says a merge was decided. If it then does not happen, a second row says so.
    let not_merged = |refusal: Refusal| {
        let _ = facts.record(&Record {
            pr: pr.number,
            sha: pr.head_oid.clone(),
            decision: format!(
                "merge of PR #{} at {} did not happen: {}",
                pr.number, pr.head_oid, refusal.message
            ),
            evidence: vec![
                "outcome:not-merged".to_owned(),
                format!("condition:{}", refusal.condition.as_str()),
            ],
        });
        refusal
    };
    let again = facts.pr(pr.number).map_err(not_merged)?;
    if again.head_oid != pr.head_oid || again.base != pr.base {
        return Err(not_merged(Refusal::new(
            Condition::Changed,
            format!(
                "PR #{} moved while merging (head {} then {}, base {} then {}): run it again",
                pr.number, pr.head_oid, again.head_oid, pr.base, again.base
            ),
        )));
    }
    facts
        .merge(&pr, autonomy.merge_method)
        .map_err(not_merged)?;
    Ok(Merged {
        pr: pr.number,
        sha: pr.head_oid,
        base: pr.base,
        method: autonomy.merge_method,
        tolerated: tolerated.known,
    })
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::super::consent::Component;
    use std::cell::RefCell;

    use super::*;
    use crate::autonomy::github::Check;

    const SHA: &str = "1111111111111111111111111111111111111111";

    /// Recorded facts: each field is the answer; `calls` keeps what was invoked.
    struct Fake {
        role: Role,
        autonomy: Autonomy,
        pr: Pr,
        worktrees: Vec<Worktree>,
        review: ReviewState,
        receipt: ReceiptState,
        /// What the PR-scoped read answers instead of `receipt` (a ci receipt judged by CI).
        ci_receipt: Option<ReceiptState>,
        second_review: bool,
        policy: Policy,
        reds: Vec<KnownRed>,
        issues: BTreeMap<u64, bool>,
        runs: BTreeMap<u64, WorkflowRun>,
        offline_pr: bool,
        pr_after: Option<Pr>,
        journal_fails: bool,
        merge_fails: bool,
        policy_unreadable: bool,
        calls: RefCell<Vec<String>>,
    }

    fn red(workflow: &str, job: &str, issue: u64, expires: &str) -> KnownRed {
        KnownRed {
            workflow: (!workflow.is_empty()).then(|| workflow.to_owned()),
            job: job.to_owned(),
            issue,
            expires: expires.to_owned(),
        }
    }

    fn check(workflow: &str, job: &str, state: CheckState) -> Check {
        Check {
            workflow: workflow.to_owned(),
            job: job.to_owned(),
            state,
            succeeded: state == CheckState::Passed,
            run: None,
        }
    }

    fn in_run(run: u64, workflow: &str, job: &str, state: CheckState) -> Check {
        Check {
            run: Some(run),
            ..check(workflow, job, state)
        }
    }

    fn workflow_run(conclusion: Option<&str>) -> WorkflowRun {
        WorkflowRun {
            workflow_id: 5,
            head_sha: SHA.to_owned(),
            event: "pull_request".to_owned(),
            conclusion: conclusion.map(str::to_owned),
        }
    }

    /// Run 1 was cancelled (its `checks` job ends red) and run 2 of the same commit is green.
    fn cancelled_and_green() -> Fake {
        let mut fake = eligible();
        fake.pr.checks = vec![
            in_run(1, "CI", "gate", CheckState::Failed),
            in_run(1, "CI", "checks", CheckState::Failed),
            in_run(2, "CI", "gate", CheckState::Passed),
            in_run(2, "CI", "checks", CheckState::Passed),
        ];
        fake.runs = BTreeMap::from([
            (1, workflow_run(Some("cancelled"))),
            (2, workflow_run(Some("success"))),
        ]);
        fake
    }

    fn eligible() -> Fake {
        Fake {
            role: Role {
                state: State::Valid,
                level: Mode::Orchestrated,
                note: None,
                deletion_error: None,
                at_director_checkout: true,
                director_checkout: "/repo".to_owned(),
                lease: LeaseOutcome::Mine,
            },
            autonomy: Autonomy {
                mode: Mode::Orchestrated,
                delivery: crate::autonomy::Delivery::Pr,
                delivery_declared: false,
                integration_branches: vec!["dev".to_owned()],
                merge_method: MergeMethod::Squash,
                known_reds: Vec::new(),
            },
            pr: Pr {
                number: 9,
                open: true,
                draft: false,
                cross_repository: false,
                base: "dev".to_owned(),
                head_ref: "feat/x".to_owned(),
                head_oid: SHA.to_owned(),
                files: vec!["src/a.rs".to_owned()],
                checks: vec![check("CI", "build", CheckState::Passed)],
            },
            worktrees: vec![
                Worktree {
                    path: "/repo".into(),
                    branch: Some("dev".to_owned()),
                    head: "2".repeat(40),
                    linked: false,
                    clean: true,
                },
                Worktree {
                    path: "/repo/.claude/worktrees/x".into(),
                    branch: Some("feat/x".to_owned()),
                    head: SHA.to_owned(),
                    linked: true,
                    clean: true,
                },
            ],
            review: ReviewState::Checked {
                correlation: "correlated".to_owned(),
                differs: Vec::new(),
                hash: "rev-hash".to_owned(),
            },
            receipt: ReceiptState::Ok {
                hash: "rec-hash".to_owned(),
            },
            ci_receipt: None,
            second_review: true,
            policy: Policy {
                flight_rules_touched: false,
                autonomy_changed: false,
            },
            reds: vec![red("CI", "e2e", 3, "2999-01-01")],
            issues: BTreeMap::from([(3, true)]),
            runs: BTreeMap::new(),
            offline_pr: false,
            pr_after: None,
            journal_fails: false,
            merge_fails: false,
            policy_unreadable: false,
            calls: RefCell::new(Vec::new()),
        }
    }

    impl Facts for Fake {
        fn role(&self) -> Result<Role, Refusal> {
            Ok(self.role.clone())
        }
        fn renew_lease(&self) -> Result<(), Refusal> {
            self.calls.borrow_mut().push("renew".to_owned());
            Ok(())
        }
        fn autonomy(&self) -> Result<Autonomy, Refusal> {
            Ok(self.autonomy.clone())
        }
        fn pr(&self, _: u64) -> Result<Pr, Refusal> {
            if self.offline_pr {
                return Err(Refusal::offline("gh pr view failed"));
            }
            let reads = self.calls.borrow().iter().filter(|c| *c == "pr").count();
            self.calls.borrow_mut().push("pr".to_owned());
            Ok(match (&self.pr_after, reads) {
                (Some(after), 1..) => after.clone(),
                _ => self.pr.clone(),
            })
        }
        fn worktrees(&self) -> Result<Vec<Worktree>, Refusal> {
            Ok(self.worktrees.clone())
        }
        fn review(&self, _: &Worktree, _: &str, _: &str) -> Result<ReviewState, Refusal> {
            Ok(self.review.clone())
        }
        fn receipt(&self, _: &Worktree, _: &str, _: &str) -> Result<ReceiptState, Refusal> {
            Ok(self.receipt.clone())
        }
        fn receipt_for_pr(
            &self,
            _: &Worktree,
            _: &str,
            _: &str,
            pr: u64,
        ) -> Result<ReceiptState, Refusal> {
            self.calls.borrow_mut().push(format!("receipt-pr:{pr}"));
            Ok(self
                .ci_receipt
                .clone()
                .unwrap_or_else(|| self.receipt.clone()))
        }
        fn has_second_review(&self, _: u64, _: &str) -> Result<bool, Refusal> {
            Ok(self.second_review)
        }
        fn policy(&self, _: &Pr) -> Result<Policy, Refusal> {
            if self.policy_unreadable {
                return Err(Refusal::new(
                    Condition::Policy,
                    "the PR diff cannot be read",
                ));
            }
            Ok(self.policy)
        }
        fn base_reds(&self, _: &str) -> Result<Vec<KnownRed>, Refusal> {
            Ok(self.reds.clone())
        }
        fn workflow_run(&self, id: u64) -> Result<WorkflowRun, Refusal> {
            self.calls.borrow_mut().push(format!("run:{id}"));
            self.runs
                .get(&id)
                .cloned()
                .ok_or_else(|| Refusal::offline("gh api failed"))
        }
        fn issue_is_open(&self, number: u64) -> Result<bool, Refusal> {
            Ok(self.issues.get(&number).copied().unwrap_or(false))
        }
        fn now(&self) -> jiff::Timestamp {
            "2026-12-05T12:00:00Z".parse().expect("timestamp")
        }
        fn record(&self, record: &Record) -> Result<(), Refusal> {
            if self.journal_fails {
                return Err(Refusal::new(Condition::Journal, "cannot write the log"));
            }
            self.calls.borrow_mut().push("record".to_owned());
            if record.evidence.iter().any(|e| e == "outcome:not-merged") {
                self.calls.borrow_mut().push("not-merged".to_owned());
            }
            Ok(())
        }
        fn merge(&self, _: &Pr, _: MergeMethod) -> Result<(), Refusal> {
            if self.merge_fails {
                return Err(Refusal::new(Condition::Merge, "gh pr merge failed"));
            }
            self.calls.borrow_mut().push("merge".to_owned());
            Ok(())
        }
    }

    fn merged(fake: &Fake) -> bool {
        fake.calls.borrow().iter().any(|c| c == "merge")
    }

    /// Runs and asserts a refusal naming `condition` that never reached `gh pr merge`.
    fn refuses(mut fake: Fake, condition: Condition, change: impl FnOnce(&mut Fake)) -> Refusal {
        change(&mut fake);
        let result = run(
            &fake,
            &Request {
                pr: 9,
                feature: "x",
            },
        );
        let refusal = result.expect_err("must refuse");
        assert_eq!(refusal.condition, condition, "{refusal}");
        assert!(!merged(&fake), "gh pr merge must not run: {refusal}");
        refusal
    }

    #[test]
    fn autonomy_merge_eligible_pr_records_then_merges_with_the_method() {
        let fake = eligible();
        let done = run(
            &fake,
            &Request {
                pr: 9,
                feature: "x",
            },
        )
        .expect("merges");
        assert_eq!(
            (done.pr, done.sha.as_str(), done.base.as_str()),
            (9, SHA, "dev")
        );
        assert_eq!(done.method, MergeMethod::Squash);
        let calls = fake.calls.borrow().clone();
        let record = calls.iter().position(|c| c == "record").expect("recorded");
        let merge = calls.iter().position(|c| c == "merge").expect("merged");
        assert!(
            record < merge,
            "the decision row comes before the merge: {calls:?}"
        );
    }

    #[test]
    fn autonomy_merge_refuses_without_valid_consent_or_level() {
        refuses(eligible(), Condition::Consent, |f| {
            f.role.state = State::Missing
        });
        refuses(eligible(), Condition::Consent, |f| {
            f.role.state = State::Stale(Component::Version);
        });
        refuses(eligible(), Condition::Consent, |f| {
            f.role.state = State::Stale(Component::KnownReds);
        });
        refuses(eligible(), Condition::Consent, |f| {
            f.role.level = Mode::Routine
        });
    }

    #[test]
    fn autonomy_merge_refuses_outside_the_director_naming_the_role() {
        let other = refuses(eligible(), Condition::Checkout, |f| {
            f.role.at_director_checkout = false;
        });
        assert!(other.message.contains("director"), "{other}");
        let foreign = refuses(eligible(), Condition::Lease, |f| {
            f.role.lease = LeaseOutcome::Foreign("other-session".to_owned());
        });
        assert!(foreign.message.contains("director") && foreign.message.contains("other-session"));
        let free = refuses(eligible(), Condition::Lease, |f| {
            f.role.lease = LeaseOutcome::None
        });
        assert!(free.message.contains("`navori director status`"));
        refuses(eligible(), Condition::Lease, |f| {
            f.role.lease = LeaseOutcome::NoSession
        });
    }

    #[test]
    fn autonomy_merge_refuses_a_pr_that_is_not_eligible() {
        refuses(eligible(), Condition::Pr, |f| f.pr.open = false);
        refuses(eligible(), Condition::Pr, |f| f.pr.draft = true);
        refuses(eligible(), Condition::Pr, |f| f.pr.cross_repository = true);
        refuses(eligible(), Condition::Base, |f| {
            f.pr.base = "main".to_owned()
        });
        refuses(eligible(), Condition::Base, |f| {
            f.pr.base = "release".to_owned()
        });
    }

    #[test]
    fn autonomy_merge_refuses_without_a_single_clean_linked_worktree_at_the_head() {
        refuses(eligible(), Condition::Worktree, |f| {
            f.worktrees.truncate(1);
        });
        refuses(eligible(), Condition::Worktree, |f| {
            f.worktrees[1].head = "3".repeat(40);
        });
        refuses(eligible(), Condition::Worktree, |f| {
            f.worktrees[1].clean = false
        });
        refuses(eligible(), Condition::Worktree, |f| {
            let again = f.worktrees[1].clone();
            f.worktrees.push(again);
        });
        refuses(eligible(), Condition::Worktree, |f| {
            f.worktrees[0].branch = Some("feat/x".to_owned());
            f.worktrees.remove(1);
        });
    }

    #[test]
    fn autonomy_merge_refuses_a_review_that_is_missing_unsealed_or_of_other_content() {
        refuses(eligible(), Condition::Review, |f| {
            f.review = ReviewState::Missing("review_x.json not found".to_owned());
        });
        refuses(eligible(), Condition::Review, |f| {
            f.review = ReviewState::NotApproved
        });
        refuses(eligible(), Condition::Review, |f| {
            f.review = ReviewState::Unsealed("invalid".to_owned());
        });
        refuses(eligible(), Condition::ReviewTarget, |f| {
            f.review = ReviewState::TargetMismatch(Some("main".to_owned()));
        });
        let drift = |correlation: &str, differs: &[&str]| ReviewState::Checked {
            correlation: correlation.to_owned(),
            differs: differs.iter().map(|d| (*d).to_owned()).collect(),
            hash: "h".to_owned(),
        };
        for (correlation, differs) in [
            ("changed-after-review", vec!["fingerprint"]),
            ("changed-after-review", vec!["base", "gate"]),
            ("changed-after-review", vec!["inputs"]),
            ("changed-after-review", vec![]),
            ("unavailable", vec![]),
        ] {
            refuses(eligible(), Condition::ReviewContent, |f| {
                f.review = drift(correlation, &differs);
            });
        }
    }

    #[test]
    fn autonomy_merge_tolerates_a_base_only_drift_of_the_review() {
        let mut fake = eligible();
        fake.review = ReviewState::Checked {
            correlation: "changed-after-review".to_owned(),
            differs: vec!["base".to_owned()],
            hash: "h".to_owned(),
        };
        assert!(
            run(
                &fake,
                &Request {
                    pr: 9,
                    feature: "x"
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn autonomy_merge_refuses_a_receipt_that_is_uncovered_drifted_or_stale() {
        refuses(eligible(), Condition::Receipt, |f| {
            f.receipt = ReceiptState::Unavailable("receipt is absent".to_owned());
        });
        refuses(eligible(), Condition::Receipt, |f| {
            f.receipt = ReceiptState::Findings {
                uncovered: vec!["a.rs".to_owned()],
                drift: Vec::new(),
            };
        });
        refuses(eligible(), Condition::Receipt, |f| {
            f.receipt = ReceiptState::Findings {
                uncovered: Vec::new(),
                drift: vec!["b.rs".to_owned()],
            };
        });
        refuses(eligible(), Condition::Receipt, |f| {
            f.receipt = ReceiptState::Stale(vec!["gate".to_owned()]);
        });
    }

    #[test]
    fn autonomy_merge_asks_for_the_receipt_of_the_pr_and_takes_a_ci_receipt_backed_by_ci() {
        let mut fake = eligible();
        fake.receipt = ReceiptState::Stale(vec!["gate".to_owned()]);
        fake.ci_receipt = Some(ReceiptState::Ok {
            hash: "ci-hash".to_owned(),
        });
        run(
            &fake,
            &Request {
                pr: 9,
                feature: "x",
            },
        )
        .expect("a ci receipt backed by a green run merges");
        assert!(fake.calls.borrow().iter().any(|c| c == "receipt-pr:9"));
        assert!(merged(&fake));
    }

    #[test]
    fn autonomy_merge_refuses_a_ci_receipt_not_backed_by_ci_naming_the_cause() {
        for cause in [
            "the diff touches paths CI evidence cannot vouch for: run the local full gate: .github/ci.yml",
            "the diff touches paths CI evidence cannot vouch for: run the local full gate: navori.config.json (qualityGate changed or unreadable)",
            "required jobs not green: checks=failure",
            "no CI run found for this SHA",
        ] {
            let why = format!("the ci receipt is not backed by a green CI run: {cause}");
            let refusal = refuses(eligible(), Condition::Receipt, |f| {
                f.ci_receipt = Some(ReceiptState::Unavailable(why.clone()));
            });
            assert!(refusal.message.contains(cause), "{refusal}");
            assert!(!refusal.message.contains("stale"), "{refusal}");
        }
    }

    #[test]
    fn autonomy_merge_needs_a_second_review_even_when_the_same_session_sealed_the_review() {
        let refusal = refuses(eligible(), Condition::SecondReview, |f| {
            f.second_review = false
        });
        assert!(refusal.message.contains(SHA) && refusal.message.contains("director log"));
    }

    #[test]
    fn autonomy_merge_refuses_a_pr_that_touches_flight_rules_or_the_autonomy_key() {
        refuses(eligible(), Condition::Policy, |f| {
            f.policy.flight_rules_touched = true
        });
        refuses(eligible(), Condition::Policy, |f| {
            f.policy.autonomy_changed = true
        });
    }

    #[test]
    fn autonomy_merge_reds_must_be_exact_unexpired_and_tracked_by_an_open_issue() {
        refuses(eligible(), Condition::RedOutside, |f| {
            f.pr.checks.push(check("CI", "other", CheckState::Failed));
        });
        refuses(eligible(), Condition::RedOutside, |f| {
            f.pr.checks.push(check("Other", "e2e", CheckState::Failed));
        });
        refuses(eligible(), Condition::RedOutside, |f| {
            f.pr.checks.push(check("CI", "e2e", CheckState::Failed));
            f.reds.clear();
        });
        refuses(eligible(), Condition::RedExpired, |f| {
            f.pr.checks.push(check("CI", "e2e", CheckState::Failed));
            f.reds = vec![red("CI", "e2e", 3, "2026-12-04")];
        });
        refuses(eligible(), Condition::RedExpired, |f| {
            f.pr.checks.push(check("CI", "e2e", CheckState::Failed));
            f.reds = vec![red("CI", "e2e", 3, "2026-12-05T11:59:59Z")];
        });
        refuses(eligible(), Condition::RedClosed, |f| {
            f.pr.checks.push(check("CI", "e2e", CheckState::Failed));
            f.issues.insert(3, false);
        });
    }

    #[test]
    fn autonomy_merge_passes_over_a_cancelled_run_another_green_run_covers() {
        let fake = cancelled_and_green();
        let request = Request {
            pr: 9,
            feature: "x",
        };
        let done = run(&fake, &request).expect("merges");
        assert!(done.tolerated.is_empty());
        assert!(merged(&fake));
        // Each run is read once, however many of its jobs are red.
        let calls = fake.calls.borrow();
        assert_eq!(calls.iter().filter(|c| c.starts_with("run:")).count(), 2);
    }

    #[test]
    fn autonomy_merge_a_matrix_job_cancelled_before_expanding_is_covered_by_its_expansions() {
        let mut fake = cancelled_and_green();
        fake.pr.checks[0].job = "probe".to_owned();
        fake.pr.checks[2].job = "probe (linux-x64, ubuntu-latest)".to_owned();
        let request = Request {
            pr: 9,
            feature: "x",
        };
        run(&fake, &request).expect("merges");
        assert!(merged(&fake));
        // A longer name is another job, a reusable workflow's job is not an expansion, and an
        // expansion is covered neither by a different one nor by the bare name.
        for (red, green) in [
            ("probe", "probe-extra"),
            ("probe", "probe (a) / unit"),
            ("probe (a)", "probe (b)"),
            ("probe (a)", "probe"),
        ] {
            refuses(cancelled_and_green(), Condition::RedOutside, |f| {
                f.pr.checks[0].job = red.to_owned();
                f.pr.checks[2].job = green.to_owned();
            });
        }
        // The green run skipped `gate`, and `gate (e2e)` is another job. In the second case the
        // matrix has a leg that did not run.
        for skipped in ["gate", "gate (unit)"] {
            refuses(cancelled_and_green(), Condition::RedOutside, |f| {
                f.pr.checks[2].job = skipped.to_owned();
                f.pr.checks[2].succeeded = false;
                f.pr.checks
                    .push(in_run(2, "CI", "gate (e2e)", CheckState::Passed));
            });
        }
    }

    #[test]
    fn autonomy_merge_a_cancelled_run_without_a_green_twin_stays_red() {
        // The only run is cancelled.
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.pr.checks.truncate(2);
        });
        // The other run failed or is still pending.
        for conclusion in [Some("failure"), Some("cancelled"), None] {
            refuses(cancelled_and_green(), Condition::RedOutside, |f| {
                f.runs.insert(2, workflow_run(conclusion));
            });
        }
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.pr.checks[2] = in_run(2, "CI", "gate", CheckState::Pending);
            f.pr.checks[2].succeeded = false;
            f.runs.insert(2, workflow_run(None));
        });
        // The other run skipped the job.
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.pr.checks[2].succeeded = false;
        });
        // The red run was not cancelled: it failed.
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.runs.insert(1, workflow_run(Some("failure")));
        });
    }

    #[test]
    fn autonomy_merge_a_green_run_covers_only_its_workflow_event_and_commit() {
        // Another workflow, by name or by file.
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.pr.checks[2].workflow = "Other".to_owned();
        });
        let changed: [fn(&mut WorkflowRun); 3] = [
            |r| r.workflow_id = 6,
            |r| r.event = "push".to_owned(),
            |r| r.head_sha = "3".repeat(40),
        ];
        for change in changed {
            for id in [1, 2] {
                refuses(cancelled_and_green(), Condition::RedOutside, |f| {
                    f.runs.entry(id).and_modify(change);
                });
            }
        }
        // Two runs of the same event that is not `pull_request`.
        refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            for run in f.runs.values_mut() {
                run.event = "workflow_dispatch".to_owned();
            }
        });
        // A red of another workflow still blocks next to a covered cancelled run.
        let refusal = refuses(cancelled_and_green(), Condition::RedOutside, |f| {
            f.pr.checks
                .push(in_run(3, "Rust", "oracle", CheckState::Failed));
        });
        assert!(refusal.message.starts_with("Rust/oracle is red"));
        // Without the facts of the runs nothing is merged.
        refuses(cancelled_and_green(), Condition::Offline, |f| {
            f.runs.clear();
        });
    }

    #[test]
    fn autonomy_merge_workflowless_reds_match_only_workflowless_checks() {
        // App check run (empty workflowName) or StatusContext: both reach here with workflow "".
        let mut fake = eligible();
        fake.pr
            .checks
            .push(check("", "Workers Builds", CheckState::Failed));
        fake.reds = vec![red("", "Workers Builds", 3, "2999-01-01")];
        let done = run(
            &fake,
            &Request {
                pr: 9,
                feature: "x",
            },
        )
        .expect("merges");
        assert_eq!(done.tolerated, ["Workers Builds#3"]);
        // The same job name under a real workflow is not tolerated.
        let refusal = refuses(eligible(), Condition::RedOutside, |f| {
            f.pr.checks
                .push(check("CI", "Workers Builds", CheckState::Failed));
            f.reds = vec![red("", "Workers Builds", 3, "2999-01-01")];
        });
        assert!(refusal.message.starts_with("CI/Workers Builds is red"));
        // An entry with a workflow never tolerates a workflow-less check.
        let refusal = refuses(eligible(), Condition::RedOutside, |f| {
            f.pr.checks
                .push(check("", "Workers Builds", CheckState::Failed));
            f.reds = vec![red("CI", "Workers Builds", 3, "2999-01-01")];
        });
        assert!(refusal.message.starts_with("Workers Builds is red"));
        // Expiry and issue still apply, and the name drops the empty workflow.
        let refusal = refuses(eligible(), Condition::RedExpired, |f| {
            f.pr.checks
                .push(check("", "Workers Builds", CheckState::Failed));
            f.reds = vec![red("", "Workers Builds", 3, "2026-12-04")];
        });
        assert!(refusal.message.starts_with("Workers Builds is red"));
        let refusal = refuses(eligible(), Condition::RedClosed, |f| {
            f.pr.checks
                .push(check("", "Workers Builds", CheckState::Failed));
            f.reds = vec![red("", "Workers Builds", 3, "2999-01-01")];
            f.issues.insert(3, false);
        });
        assert!(refusal.message.starts_with("Workers Builds is red"));
    }

    #[test]
    fn autonomy_merge_tolerates_a_listed_red_through_the_day_it_expires() {
        let mut fake = eligible();
        fake.pr.checks.push(check("CI", "e2e", CheckState::Failed));
        fake.reds = vec![red("CI", "e2e", 3, "2026-12-05")];
        let done = run(
            &fake,
            &Request {
                pr: 9,
                feature: "x",
            },
        )
        .expect("merges");
        assert_eq!(done.tolerated, ["CI/e2e#3"]);
    }

    #[test]
    fn autonomy_merge_waits_on_pending_checks_and_refuses_zero_checks() {
        refuses(eligible(), Condition::Pending, |f| {
            f.pr.checks.push(check("CI", "slow", CheckState::Pending));
        });
        refuses(eligible(), Condition::NoChecks, |f| f.pr.checks.clear());
    }

    #[test]
    fn autonomy_merge_refuses_a_check_list_that_may_be_truncated() {
        refuses(eligible(), Condition::ChecksUnreadable, |f| {
            f.pr.checks = (0..MAX_READABLE_CHECKS)
                .map(|i| check("CI", &format!("job-{i}"), CheckState::Passed))
                .collect();
        });
    }

    #[test]
    fn autonomy_merge_without_gh_says_sin_conexion_and_does_not_merge() {
        let refusal = refuses(eligible(), Condition::Offline, |f| f.offline_pr = true);
        assert!(refusal.message.starts_with("Sin conexion"));
    }

    #[test]
    fn autonomy_merge_a_log_failure_refuses_before_the_merge() {
        refuses(eligible(), Condition::Journal, |f| f.journal_fails = true);
    }

    #[test]
    fn autonomy_merge_a_head_or_base_that_moved_after_the_log_refuses() {
        refuses(eligible(), Condition::Changed, |f| {
            let mut after = f.pr.clone();
            after.head_oid = "9".repeat(40);
            f.pr_after = Some(after);
        });
        refuses(eligible(), Condition::Changed, |f| {
            let mut after = f.pr.clone();
            after.base = "release".to_owned();
            f.pr_after = Some(after);
        });
    }

    #[test]
    fn autonomy_merge_an_unreadable_diff_refuses_without_merging() {
        refuses(eligible(), Condition::Policy, |f| {
            f.policy_unreadable = true
        });
    }

    #[test]
    fn autonomy_merge_a_refusal_after_the_row_appends_a_not_merged_row() {
        let request = Request {
            pr: 9,
            feature: "x",
        };
        let mut fake = eligible();
        let mut after = fake.pr.clone();
        after.head_oid = "9".repeat(40);
        fake.pr_after = Some(after);
        let refusal = run(&fake, &request).expect_err("refuses");
        assert_eq!(refusal.condition, Condition::Changed);
        let calls = fake.calls.borrow().clone();
        assert_eq!(
            calls.iter().filter(|c| *c == "record").count(),
            2,
            "{calls:?}"
        );
        assert!(calls.contains(&"not-merged".to_owned()));
        let mut fake = eligible();
        fake.merge_fails = true;
        let refusal = run(&fake, &request).expect_err("refuses");
        assert_eq!(refusal.condition, Condition::Merge);
        assert!(fake.calls.borrow().contains(&"not-merged".to_owned()));
        // A merge that happened leaves a single row.
        let fake = eligible();
        assert!(run(&fake, &request).is_ok());
        assert!(!fake.calls.borrow().contains(&"not-merged".to_owned()));
    }

    #[test]
    fn autonomy_merge_stops_at_the_first_condition_in_order() {
        // Role comes first: a missing consent hides every later problem.
        let refusal = refuses(eligible(), Condition::Consent, |f| {
            f.role.state = State::Missing;
            f.pr.draft = true;
            f.second_review = false;
        });
        assert!(refusal.message.contains("navori autonomy consent"));
        // A closed PR is named before a missing second review.
        refuses(eligible(), Condition::Pr, |f| {
            f.pr.open = false;
            f.second_review = false;
        });
    }

    #[test]
    fn autonomy_merge_expiry_reads_a_date_as_the_end_of_that_utc_day() {
        let now: jiff::Timestamp = "2026-12-05T23:59:59Z".parse().expect("timestamp");
        assert!(!is_expired("2026-12-05", now));
        assert!(is_expired("2026-12-04", now));
        assert!(is_expired("2026-12-05T23:59:59Z", now));
        assert!(!is_expired("2026-12-06T00:00:00Z", now));
    }
}
