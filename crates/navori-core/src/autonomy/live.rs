//! The real [`Facts`] of `navori merge`: git, `gh`, the sealed review, the receipt and the store.
//!
//! Nothing here decides. Each method reads one fact the way the rest of navori already reads it:
//! the review through `check_sealed_evidence` and `correlate_review`, the receipt through the
//! read-only `check_receipt` (never the writing one: it would fetch and write in the PR worktree),
//! the `knownReds` from `origin/<base>`, and the decision row through the store lock.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use super::consent::{self, State};
use super::decisions::{self, Entry, Signer};
use super::director::{self, LeaseState, Session};
use super::github::{Gh, GhError, Pr, WorkflowRun};
use super::merge::{
    Condition, Facts, LeaseOutcome, Policy, ReceiptState, Record, Refusal, ReviewState, Role,
    Worktree,
};
use super::{
    Autonomy, CONFIG_FILE, KnownRed, MergeMethod, Mode, identity, known_reds_of_base, sha256_hex,
    store_root,
};
use crate::config;
use crate::diagnose::receipt::{CheckOptions, GateMismatch, check_receipt, governing_full_gate};
use crate::diagnose::receipt_ci::{CiBacking, RealExec, SystemClock, evaluate_ci_receipt};
use crate::handoff::ownership::has_lone_surrogate;
use crate::handoff::review::parse_sidecar;
use crate::handoff::review_evidence::{
    EvidenceOptions, SealedCheck, check_sealed_evidence, correlate_review,
};
use crate::js_json::{self, JsValue};
use crate::process::{Env, ProcessRunner};
use crate::state_files::{Refusal as StateRefusal, artifact_path, resolve_state_root};

/// Reads the facts of one `navori merge` run.
pub struct Live<'a> {
    /// The checkout the command runs in.
    pub checkout: &'a Path,
    /// An absolute `HOME`, or `None` (then nothing is granted).
    pub home: Option<&'a Path>,
    /// The running binary. Consent binds the navori version, not the binary, so nothing reads it.
    pub exe: Option<&'a Path>,
    /// The whole environment children run under.
    pub env: &'a Env,
    /// Runs `gh` and the receipt's git calls.
    pub runner: &'a dyn ProcessRunner,
    /// The calling session, when the engine exports one.
    pub session: Option<Session>,
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn offline(error: &GhError, what: &str) -> Refusal {
    match error {
        GhError::Failed => Refusal::offline(what),
        GhError::Malformed(why) => Refusal::offline(&format!("{what} ({why})")),
    }
}

/// The worktrees of `git worktree list --porcelain -z`, the main checkout first.
fn parse_worktrees(bytes: &[u8]) -> Vec<Worktree> {
    let mut out: Vec<Worktree> = Vec::new();
    let mut current: Option<Worktree> = None;
    for field in bytes.split(|b| *b == 0) {
        let field = String::from_utf8_lossy(field);
        if field.is_empty() {
            out.extend(current.take());
        } else if let Some(path) = field.strip_prefix("worktree ") {
            out.extend(current.take());
            current = Some(Worktree {
                path: PathBuf::from(path),
                branch: None,
                head: String::new(),
                linked: !out.is_empty(),
                clean: false,
            });
        } else if let Some(worktree) = current.as_mut() {
            if let Some(head) = field.strip_prefix("HEAD ") {
                head.clone_into(&mut worktree.head);
            } else if let Some(branch) = field.strip_prefix("branch ") {
                worktree.branch = Some(
                    branch
                        .strip_prefix("refs/heads/")
                        .unwrap_or(branch)
                        .to_owned(),
                );
            }
        }
    }
    out.extend(current);
    out
}

/// Whether `git status` shows anything outside `.navori/state`.
fn is_clean(path: &Path) -> bool {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args([
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
        ])
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return false;
    };
    output.status.success()
        && output
            .stdout
            .split(|b| *b == 0)
            .filter(|entry| !entry.is_empty())
            .all(|entry| {
                String::from_utf8_lossy(entry)
                    .get(3..)
                    .is_some_and(|path| path.starts_with(".navori/state/"))
            })
}

/// `qualityGate.full` of a worktree's config, `""` when none is configured; `None` when it is not
/// text.
fn gate_of(data: &JsValue) -> Option<String> {
    config::full_gate(data).ok().map(Option::unwrap_or_default)
}

/// `qualityGate.full` of `navori.config.json` at `reference` (a commit-ish): `Ok(None)` only when
/// the commit has no config or no gate. A ref that does not resolve, a git failure and a config
/// that cannot be read are errors, never "no gate": the gate that governs a receipt is the base's,
/// and a base that cannot be read must not let a branch pick its own (#2110).
fn gate_at(dir: &Path, reference: &str, label: &str) -> Result<Option<String>, String> {
    let commit = super::git_text(
        dir,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{reference}^{{commit}}"),
        ],
    )
    .filter(|sha| !sha.is_empty())
    .ok_or_else(|| format!("{label} cannot be resolved: fetch it"))?;
    let listed = super::git_text(dir, &["ls-tree", "--name-only", &commit, "--", CONFIG_FILE])
        .ok_or_else(|| format!("git cannot list {CONFIG_FILE} of {label}"))?;
    if listed.is_empty() {
        return Ok(None);
    }
    let bytes = super::git_bytes(dir, &["show", &format!("{commit}:{CONFIG_FILE}")])
        .ok_or_else(|| format!("git cannot read {CONFIG_FILE} of {label}"))?;
    let config = config::read(&bytes)
        .map_err(|_| format!("{CONFIG_FILE} of {label} is outside what navori models"))?;
    let gate = config::full_gate(&config.data)
        .map_err(|_| format!("{CONFIG_FILE} of {label}: qualityGate.full is not text"))?;
    Ok(gate.filter(|gate| !gate.trim().is_empty()))
}

fn read_gate(cwd: &Path) -> Result<String, String> {
    let bytes = std::fs::read(cwd.join(CONFIG_FILE))
        .map_err(|error| format!("{CONFIG_FILE} of the worktree cannot be read: {error}"))?;
    let config = config::read(&bytes)
        .map_err(|_| format!("{CONFIG_FILE} of the worktree is outside what navori models"))?;
    gate_of(&config.data).ok_or_else(|| format!("{CONFIG_FILE}: qualityGate.full is not text"))
}

impl Live<'_> {
    /// The receipt of `feature`, read only. With `pr`, a `--gate-ran ci` receipt is accepted only
    /// when the `navori receipt ci` evaluation passes for that PR's head (#2145); otherwise it is
    /// refused naming the cause.
    fn receipt_state(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
        pr: Option<u64>,
    ) -> Result<ReceiptState, Refusal> {
        let cwd = worktree.path.to_string_lossy().into_owned();
        let unavailable = |why: String| Ok(ReceiptState::Unavailable(why));
        let root = match resolve_state_root(&cwd, &cwd, feature, None) {
            Ok(root) => root,
            Err(StateRefusal::Message(why)) => return unavailable(why),
            Err(StateRefusal::Unmodeled) => {
                return unavailable("the state root is not readable".to_owned());
            }
        };
        let gate = match read_gate(&worktree.path) {
            Ok(gate) => gate,
            Err(why) => return unavailable(why),
        };
        // The gate a receipt proves is the base's (#2110): `origin/<base>` as `role_checked`
        // last fetched it. A branch that changed it merges through the owner; a base that moved
        // after the fork leaves the receipt stale, the same cause `receipt sign` reports.
        let reference = format!("origin/{base}");
        let base_gate = match gate_at(&worktree.path, &reference, &reference) {
            Ok(gate) => gate,
            Err(why) => return unavailable(why),
        };
        let mut base_moved = false;
        let governing = governing_full_gate(base_gate.as_deref(), &gate, || {
            let fork = super::git_text(&worktree.path, &["merge-base", "HEAD", &reference])
                .filter(|sha| !sha.is_empty())
                .ok_or_else(|| {
                    format!("the fork point of this branch and {reference} cannot be found")
                })?;
            gate_at(&worktree.path, &fork, "the fork point")
        });
        match governing {
            Err(why) => return unavailable(why),
            Ok(Err(GateMismatch::BaseMoved)) => {
                // Only a ci receipt may go on: its gate is the CI run, not the base's gate.
                if pr.is_none() {
                    return Ok(ReceiptState::Stale(vec!["gate".to_owned()]));
                }
                base_moved = true;
            }
            Ok(Err(GateMismatch::BranchChanged)) => {
                return unavailable(format!(
                    "this branch changes qualityGate.full (it differs from {reference}): the owner merges it"
                ));
            }
            Ok(Ok(_)) => {}
        }
        let options = CheckOptions {
            cwd: &root.cwd,
            process_cwd: &root.cwd,
            feature,
            target: base,
            dir: &root.dir,
            gate: &gate,
            include_consumed: true,
            deadline: None,
            current_content: None,
            runner: self.runner,
            env: self.env,
        };
        let Some(result) = check_receipt(&options) else {
            return unavailable("the receipt cannot be checked natively".to_owned());
        };
        if result.status == "error" {
            return unavailable(result.error.unwrap_or_else(|| "receipt error".to_owned()));
        }
        if result.status != "ok" {
            return Ok(ReceiptState::Findings {
                uncovered: result.uncovered,
                drift: result.drift.into_iter().map(|d| d.path).collect(),
            });
        }
        let is_ci = result.gate_kind == Some("ci");
        if base_moved && !is_ci {
            return Ok(ReceiptState::Stale(vec!["gate".to_owned()]));
        }
        if let Some(pr) = pr.filter(|_| is_ci) {
            // A ci receipt ran no local gate, so the receipt never vouches for it: the merge
            // takes it only when the `navori receipt ci` evaluation passes for this PR's head
            // (#2145), never because the PR checks are green. A gate item is the only stale
            // thing that evaluation answers for.
            if result.stale.iter().any(|item| *item != "gate") {
                return Ok(ReceiptState::Stale(
                    result.stale.into_iter().map(str::to_owned).collect(),
                ));
            }
            if let CiBacking::Refused(cause) =
                evaluate_ci_receipt(options, pr, &RealExec, &SystemClock)
            {
                return unavailable(format!(
                    "the ci receipt is not backed by a green CI run: {cause}"
                ));
            }
        } else if is_ci {
            // Without a PR there is no CI run to read: a ci receipt vouches for nothing here (#2168).
            return unavailable(
                "a ci receipt is backed only by its PR's CI run, and no PR was given to read it"
                    .to_owned(),
            );
        } else if !result.fresh {
            return Ok(ReceiptState::Stale(
                result.stale.into_iter().map(str::to_owned).collect(),
            ));
        }
        let file = if result.consumed {
            "receipt.consumed.txt"
        } else {
            "receipt.txt"
        };
        let hash = artifact_path(&root, file)
            .ok()
            .and_then(|path| std::fs::read(path).ok())
            .map(|bytes| sha256_hex(&bytes));
        match hash {
            Some(hash) => Ok(ReceiptState::Ok { hash }),
            None => unavailable(format!("{file} cannot be read")),
        }
    }

    fn gh(&self) -> Gh<'_> {
        Gh {
            runner: self.runner,
            env: self.env,
            cwd: self.checkout,
        }
    }

    /// The store directory of this repo.
    ///
    /// # Errors
    /// [`Condition::Consent`] without an absolute `HOME` or a repo identity.
    pub fn store(&self) -> Result<PathBuf, Refusal> {
        let home = self.home.ok_or_else(|| {
            Refusal::new(
                Condition::Consent,
                "HOME is not an absolute path: nothing is granted",
            )
        })?;
        let id = identity(self.checkout).map_err(|_| {
            Refusal::new(
                Condition::Consent,
                "this is not a git repository with an origin remote",
            )
        })?;
        Ok(store_root(home).join(id.repo_id()))
    }

    /// Who the calling command signs as.
    #[must_use]
    pub fn signer(&self) -> Signer {
        Signer {
            engine: self
                .session
                .as_ref()
                .map_or("unknown", |s| s.engine)
                .to_owned(),
            session: self
                .session
                .as_ref()
                .map_or_else(String::new, |s| s.id.clone()),
            checkout: self.checkout.to_string_lossy().into_owned(),
        }
    }
}

/// The paths a PR changes, from git and not from `gh` (which caps `files` at 100): fetches
/// `refs/pull/<n>/head`, checks it is the head commit that was reviewed, and lists
/// `origin/<base>...<head>` without rename detection, so both sides of a rename count.
fn pr_changed_paths(
    checkout: &Path,
    base: &str,
    number: u64,
    head_oid: &str,
) -> Result<Vec<String>, Refusal> {
    let fail = |why: String| Err(Refusal::new(Condition::Policy, why));
    let reference = format!("refs/pull/{number}/head");
    if !git_ok(checkout, &["fetch", "--quiet", "origin", &reference]) {
        return fail(format!(
            "cannot fetch {reference}: the files the PR changes cannot be listed"
        ));
    }
    if super::git_text(checkout, &["rev-parse", "FETCH_HEAD"]).as_deref() != Some(head_oid) {
        return fail(format!(
            "{reference} is not the reviewed head {head_oid}: the PR moved"
        ));
    }
    let range = format!("origin/{base}...{head_oid}");
    let Some(bytes) = super::git_bytes(
        checkout,
        &["diff", "--name-only", "--no-renames", "-z", &range],
    ) else {
        return fail(format!(
            "git diff {range} failed: the changed files cannot be listed"
        ));
    };
    Ok(bytes
        .split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

impl Live<'_> {
    /// The role facts. With `fetch`, the integration branches are fetched once the consent looks
    /// valid, so the `knownReds` are checked against a fresh base (`navori merge`); without
    /// it nothing touches the network (`director log`).
    ///
    /// # Errors
    /// [`Condition::Offline`] when the fetch fails.
    pub fn role_checked(&self, fetch: bool) -> Result<Role, Refusal> {
        let missing = |note: &str| Role {
            state: State::Missing,
            level: Mode::Off,
            note: Some(note.to_owned()),
            deletion_error: None,
            at_director_checkout: false,
            director_checkout: self.checkout.to_string_lossy().into_owned(),
            lease: LeaseOutcome::None,
        };
        let Some(home) = self.home else {
            return Ok(missing("HOME is not an absolute path: nothing is granted"));
        };
        let Ok(id) = identity(self.checkout) else {
            return Ok(missing(
                "this is not a git repository with an origin remote: without it there is no autonomy",
            ));
        };
        let mut done = consent::reconcile(self.checkout, home);
        if fetch && done.effective.state == State::Valid {
            if let Ok(Some(autonomy)) = super::read(self.checkout) {
                for branch in &autonomy.integration_branches {
                    if !git_ok(self.checkout, &["fetch", "--quiet", "origin", branch]) {
                        return Err(Refusal::offline(&format!(
                            "git fetch origin {branch} failed"
                        )));
                    }
                }
            }
            // The knownReds of the base must be checked against a fresh base.
            done = consent::reconcile(self.checkout, home);
        }
        let at_checkout = !id.linked && id.toplevel == id.main_checkout;
        let checkout = id.main_checkout.to_string_lossy().into_owned();
        let lease = match &self.session {
            None => LeaseOutcome::NoSession,
            Some(session) if done.effective.state == State::Valid && at_checkout => {
                let dir = store_root(home).join(id.repo_id());
                match director::state(&dir, session, &checkout, jiff::Timestamp::now()) {
                    LeaseState::Mine(_) => LeaseOutcome::Mine,
                    LeaseState::Foreign(lease) => LeaseOutcome::Foreign(lease.session),
                    LeaseState::None => LeaseOutcome::None,
                }
            }
            Some(_) => LeaseOutcome::None,
        };
        Ok(Role {
            state: done.effective.state,
            level: done.effective.level,
            note: None,
            deletion_error: done.deletion_error,
            at_director_checkout: at_checkout,
            director_checkout: checkout,
            lease,
        })
    }
}

impl Facts for Live<'_> {
    fn role(&self) -> Result<Role, Refusal> {
        self.role_checked(true)
    }

    fn renew_lease(&self) -> Result<(), Refusal> {
        let (Some(session), Ok(id)) = (&self.session, identity(self.checkout)) else {
            return Err(Refusal::new(
                Condition::Lease,
                "no session to renew the lease for",
            ));
        };
        let dir = self.store()?;
        director::renew(
            &dir,
            session,
            &id.main_checkout.to_string_lossy(),
            jiff::Timestamp::now(),
        )
        .map(|_| ())
        .map_err(|error| Refusal::new(Condition::Lease, error.to_string()))
    }

    fn autonomy(&self) -> Result<Autonomy, Refusal> {
        match super::read(self.checkout) {
            Ok(Some(autonomy)) => Ok(autonomy),
            Ok(None) => Err(Refusal::new(
                Condition::Config,
                "navori.config.json has no autonomy key",
            )),
            Err(error) => Err(Refusal::new(Condition::Config, error.to_string())),
        }
    }

    fn pr(&self, number: u64) -> Result<Pr, Refusal> {
        self.gh()
            .pr_view(number)
            .map_err(|error| offline(&error, &format!("gh pr view {number} failed")))
    }

    fn worktrees(&self) -> Result<Vec<Worktree>, Refusal> {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.checkout)
            .args(["worktree", "list", "--porcelain", "-z"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|error| Refusal::new(Condition::Worktree, format!("git failed: {error}")))?;
        if !output.status.success() {
            return Err(Refusal::new(
                Condition::Worktree,
                "git worktree list failed",
            ));
        }
        let mut worktrees = parse_worktrees(&output.stdout);
        for worktree in &mut worktrees {
            worktree.clean = is_clean(&worktree.path);
        }
        Ok(worktrees)
    }

    fn review(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
    ) -> Result<ReviewState, Refusal> {
        let cwd = worktree.path.to_string_lossy().into_owned();
        let missing = |why: String| Ok(ReviewState::Missing(why));
        let root = match resolve_state_root(&cwd, &cwd, feature, None) {
            Ok(root) => root,
            Err(StateRefusal::Message(why)) => return missing(why),
            Err(StateRefusal::Unmodeled) => {
                return missing("the state root is not readable".to_owned());
            }
        };
        let name = format!("review_{feature}.json");
        let Ok(path) = artifact_path(&root, &name) else {
            return missing(format!("{name} is not a readable artifact"));
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return missing(format!("{name} not found"));
        };
        let Some(raw) = js_json::parse(&String::from_utf8_lossy(&bytes)) else {
            return missing(format!("{name} is not valid JSON"));
        };
        if has_lone_surrogate(&raw) {
            return missing(format!("{name} cannot be verified"));
        }
        let Some(sidecar) = parse_sidecar(&raw) else {
            return missing(format!("{name} is not a valid review sidecar"));
        };
        let approved =
            matches!(&sidecar.verdict, JsValue::String(verdict) if verdict.is("APPROVED"));
        if sidecar.feature != feature || !approved {
            return Ok(ReviewState::NotApproved);
        }
        let Ok(sealed) = check_sealed_evidence(&root, &sidecar, self.env) else {
            return missing("the sealed evidence cannot be verified".to_owned());
        };
        match sealed {
            SealedCheck::Failed(status) => return Ok(ReviewState::Unsealed(status.to_owned())),
            SealedCheck::Verified(status, _, target) => {
                if status != "sealed" {
                    return Ok(ReviewState::Unsealed(status.to_owned()));
                }
                if target.as_deref() != Some(base) {
                    return Ok(ReviewState::TargetMismatch(target));
                }
            }
        }
        let gate = match read_gate(&worktree.path) {
            Ok(gate) => gate,
            Err(why) => return missing(why),
        };
        let options = EvidenceOptions {
            target: base,
            gate: &gate,
            current_content: None,
            timeout: None,
        };
        let Ok(correlation) = correlate_review(&root, &sidecar, Some(&options), self.env) else {
            return missing("the review correlation cannot be verified".to_owned());
        };
        Ok(ReviewState::Checked {
            correlation: correlation.correlation.to_owned(),
            differs: correlation
                .differs
                .iter()
                .map(|d| (*d).to_owned())
                .collect(),
            hash: sha256_hex(&bytes),
        })
    }

    fn receipt(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
    ) -> Result<ReceiptState, Refusal> {
        self.receipt_state(worktree, feature, base, None)
    }

    fn receipt_for_pr(
        &self,
        worktree: &Worktree,
        feature: &str,
        base: &str,
        pr: u64,
    ) -> Result<ReceiptState, Refusal> {
        self.receipt_state(worktree, feature, base, Some(pr))
    }

    fn has_second_review(&self, pr: u64, sha: &str) -> Result<bool, Refusal> {
        let dir = self.store()?;
        decisions::has_second_review(&dir, pr, sha).map_err(|error| {
            Refusal::new(
                Condition::Journal,
                format!("cannot read {}: {error}", decisions::DECISIONS_FILE),
            )
        })
    }

    fn policy(&self, pr: &Pr) -> Result<Policy, Refusal> {
        let subtree = |reference: String| -> Result<Option<Value>, Refusal> {
            let Some(bytes) = super::git_bytes(self.checkout, &["show", &reference]) else {
                return Ok(None);
            };
            let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
                Refusal::new(
                    Condition::Policy,
                    format!("{reference} is not valid JSON: {error}"),
                )
            })?;
            Ok(value.get("autonomy").cloned())
        };
        let base = subtree(format!("origin/{}:{CONFIG_FILE}", pr.base))?;
        let head = subtree(format!("{}:{CONFIG_FILE}", pr.head_oid))?;
        Ok(Policy {
            flight_rules_touched: pr_changed_paths(
                self.checkout,
                &pr.base,
                pr.number,
                &pr.head_oid,
            )?
            .iter()
            .any(|path| path == super::flight_rules::FLIGHT_RULES_FILE),
            autonomy_changed: base != head,
        })
    }

    fn base_reds(&self, base: &str) -> Result<Vec<KnownRed>, Refusal> {
        known_reds_of_base(self.checkout, base).ok_or_else(|| {
            Refusal::new(
                Condition::Config,
                format!("origin/{base}:{CONFIG_FILE} cannot be read: no knownReds are tolerated"),
            )
        })
    }

    fn workflow_run(&self, id: u64) -> Result<WorkflowRun, Refusal> {
        self.gh()
            .workflow_run(id)
            .map_err(|error| offline(&error, &format!("gh api actions/runs/{id} failed")))
    }

    fn issue_is_open(&self, number: u64) -> Result<bool, Refusal> {
        self.gh()
            .issue_is_open(number)
            .map_err(|error| offline(&error, &format!("gh issue view {number} failed")))
    }

    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    fn record(&self, record: &Record) -> Result<(), Refusal> {
        let dir = self.store()?;
        let entry = Entry {
            at: super::now_rfc3339(),
            rule: "merge-integration".to_owned(),
            decision: record.decision.clone(),
            signer: self.signer(),
            evidence: record.evidence.clone(),
            pr: Some(record.pr),
            sha: Some(record.sha.clone()),
        };
        decisions::append(&dir, &entry).map_err(|error| {
            Refusal::new(
                Condition::Journal,
                format!("{error}: without the decision log there is no merge"),
            )
        })
    }

    fn merge(&self, pr: &Pr, method: MergeMethod) -> Result<(), Refusal> {
        self.gh()
            .pr_merge(pr.number, method, &pr.head_oid)
            .map_err(|_| {
                Refusal::new(
                    Condition::Merge,
                    format!(
                        "gh pr merge {} failed (GitHub refuses when the head moved or the rules are not met)",
                        pr.number
                    ),
                )
            })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    /// A checkout on branch `feat` cut from a pushed `dev`.
    fn world(name: &str) -> (PathBuf, PathBuf) {
        let root = crate::platform::paths::canonical_path(&std::env::temp_dir())
            .expect("tmp")
            .join(format!("navori-live-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).expect("repo");
        git(&root, &["init", "--bare", "-q", "origin.git"]);
        git(&repo, &["init", "-q", "-b", "dev"]);
        let origin = root.join("origin.git");
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().expect("utf8")],
        );
        std::fs::create_dir_all(repo.join(".navori")).expect("dir");
        std::fs::write(repo.join(".navori/flight-rules.json"), "{}").expect("rules");
        std::fs::write(repo.join("a.txt"), "a").expect("a");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "base"]);
        git(&repo, &["push", "-q", "origin", "dev"]);
        git(&repo, &["checkout", "-q", "-b", "feat"]);
        (root, repo)
    }

    /// Commits what is staged and publishes it as `refs/pull/5/head`.
    fn publish(repo: &Path) -> String {
        git(repo, &["commit", "-q", "-m", "pr", "--allow-empty"]);
        git(repo, &["push", "-q", "origin", "HEAD:refs/pull/5/head"]);
        super::super::git_text(repo, &["rev-parse", "HEAD"]).expect("head")
    }

    #[test]
    fn autonomy_live_gate_at_fails_closed_and_reads_absent_only_from_a_commit_without_a_gate() {
        let (root, repo) = world("gate-at");
        // A ref that does not resolve is an error, not "no gate": the base cannot be skipped.
        let err = gate_at(&repo, "origin/nope", "origin/nope").expect_err("unresolvable");
        assert!(err.contains("cannot be resolved"), "{err}");
        // A commit without a config has no gate.
        assert_eq!(gate_at(&repo, "origin/dev", "origin/dev"), Ok(None));
        let commit = |text: &str| {
            std::fs::write(repo.join(CONFIG_FILE), text).expect("config");
            git(&repo, &["add", "."]);
            git(&repo, &["commit", "-q", "-m", "config"]);
        };
        let schema = r#""name":"x","version":"1.0.0","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es""#;
        commit(&format!(r#"{{{schema}}}"#));
        assert_eq!(gate_at(&repo, "HEAD", "HEAD"), Ok(None));
        commit(&format!(
            r#"{{{schema},"qualityGate":{{"fast":"true","full":" "}}}}"#
        ));
        assert_eq!(gate_at(&repo, "HEAD", "HEAD"), Ok(None));
        commit(&format!(
            r#"{{{schema},"qualityGate":{{"fast":"true","full":"bun check"}}}}"#
        ));
        assert_eq!(
            gate_at(&repo, "HEAD", "HEAD"),
            Ok(Some("bun check".to_owned()))
        );
        commit("{ not json");
        assert!(gate_at(&repo, "HEAD", "HEAD").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autonomy_live_changed_paths_see_a_flight_rules_change_beyond_100_files() {
        let (root, repo) = world("many");
        for n in 0..120 {
            std::fs::write(repo.join(format!("-f{n:03}.txt")), "x").expect("file");
        }
        std::fs::write(repo.join(".navori/flight-rules.json"), "{\"v\":2}").expect("rules");
        git(&repo, &["add", "."]);
        let head = publish(&repo);
        let paths = pr_changed_paths(&repo, "dev", 5, &head).expect("paths");
        assert!(paths.len() > 100, "{}", paths.len());
        // `-` sorts before `.`, so the flight rules are the last of the 121 paths: past the 100
        // that `gh pr view --json files` returns.
        assert_eq!(
            paths.last().map(String::as_str),
            Some(".navori/flight-rules.json")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autonomy_live_changed_paths_catch_flight_rules_renamed_away() {
        let (root, repo) = world("rename");
        git(&repo, &["mv", ".navori/flight-rules.json", "moved.json"]);
        let head = publish(&repo);
        let paths = pr_changed_paths(&repo, "dev", 5, &head).expect("paths");
        assert!(
            paths.iter().any(|p| p == ".navori/flight-rules.json"),
            "{paths:?}"
        );
        assert!(paths.iter().any(|p| p == "moved.json"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autonomy_live_changed_paths_refuse_when_the_head_cannot_be_fetched_or_differs() {
        let (root, repo) = world("refuse");
        let head = publish(&repo);
        let other = "1".repeat(40);
        let refusal = pr_changed_paths(&repo, "dev", 5, &other).expect_err("differs");
        assert_eq!(refusal.condition, Condition::Policy);
        assert!(refusal.message.contains("not the reviewed head"));
        let refusal = pr_changed_paths(&repo, "dev", 6, &head).expect_err("no ref");
        assert_eq!(refusal.condition, Condition::Policy);
        assert!(refusal.message.contains("cannot fetch"));
        let refusal = pr_changed_paths(&repo, "nope", 5, &head).expect_err("diff fails");
        assert!(refusal.message.contains("git diff"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn autonomy_live_parses_worktrees_main_first_with_branches() {
        let text = "worktree /repo\0HEAD aaa\0branch refs/heads/dev\0\0worktree /repo/wt\0HEAD bbb\0branch refs/heads/feat/x\0\0worktree /repo/det\0HEAD ccc\0detached\0\0";
        let list = parse_worktrees(text.as_bytes());
        assert_eq!(list.len(), 3);
        assert!(!list[0].linked && list[1].linked && list[2].linked);
        assert_eq!(list[0].branch.as_deref(), Some("dev"));
        assert_eq!(list[1].branch.as_deref(), Some("feat/x"));
        assert_eq!(list[1].head, "bbb");
        assert_eq!(list[2].branch, None);
    }

    #[test]
    fn config_full_gate_tells_absent_text_and_not_text_apart() {
        let parse = |text: &str| js_json::parse(text).map(|v| config::full_gate(&v));
        assert_eq!(parse("{}"), Some(Ok(None)));
        assert_eq!(parse(r#"{"qualityGate":{"full":null}}"#), Some(Ok(None)));
        assert_eq!(
            parse(r#"{"qualityGate":{"full":" "}}"#),
            Some(Ok(Some(" ".to_owned())))
        );
        assert_eq!(
            parse(r#"{"qualityGate":{"full":3}}"#),
            Some(Err(config::NotText))
        );
        assert_eq!(parse(r#"{"qualityGate":3}"#), Some(Err(config::NotText)));
    }

    #[test]
    fn autonomy_live_reads_the_gate_from_the_config() {
        let parse = |text: &str| js_json::parse(text).map(|v| gate_of(&v));
        assert_eq!(parse("{}"), Some(Some(String::new())));
        assert_eq!(
            parse(r#"{"qualityGate":{"full":"bun check"}}"#),
            Some(Some("bun check".to_owned()))
        );
        assert_eq!(parse(r#"{"qualityGate":{"full":3}}"#), Some(None));
    }
}
