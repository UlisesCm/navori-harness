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
use super::github::{Gh, GhError, Pr};
use super::merge::{
    Condition, Facts, LeaseOutcome, Policy, ReceiptState, Record, Refusal, ReviewState, Role,
    Worktree,
};
use super::{
    Autonomy, CONFIG_FILE, KnownRed, MergeMethod, Mode, identity, known_reds_of_base, sha256_hex,
    store_root,
};
use crate::config;
use crate::diagnose::receipt::{CheckOptions, check_receipt};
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
    /// The running binary, for the `binary` consent hash.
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

/// `qualityGate.full` of a worktree's config, `""` when none is configured.
fn gate_of(data: &JsValue) -> Option<String> {
    let JsValue::Object(root) = data else {
        return None;
    };
    match root.get("qualityGate") {
        Some(JsValue::Object(gates)) => match gates.get("full") {
            None | Some(JsValue::Undefined | JsValue::Null) => Some(String::new()),
            Some(JsValue::String(text)) => text.to_rust(),
            Some(_) => None,
        },
        None | Some(JsValue::Undefined | JsValue::Null) => Some(String::new()),
        Some(_) => None,
    }
}

fn read_gate(cwd: &Path) -> Result<String, String> {
    let bytes = std::fs::read(cwd.join(CONFIG_FILE))
        .map_err(|error| format!("{CONFIG_FILE} of the worktree cannot be read: {error}"))?;
    let config = config::read(&bytes)
        .map_err(|_| format!("{CONFIG_FILE} of the worktree is outside what navori models"))?;
    gate_of(&config.data).ok_or_else(|| format!("{CONFIG_FILE}: qualityGate.full is not text"))
}

impl Live<'_> {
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

impl Live<'_> {
    /// The role facts. With `fetch`, the integration branches are fetched once the consent looks
    /// valid, so the `knownReds` hash is checked against a fresh base (`navori merge`); without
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
        let (Some(home), Some(exe)) = (self.home, self.exe) else {
            return Ok(missing("HOME is not an absolute path: nothing is granted"));
        };
        let Ok(id) = identity(self.checkout) else {
            return Ok(missing(
                "this is not a git repository with an origin remote: without it there is no autonomy",
            ));
        };
        let mut done = consent::reconcile(self.checkout, home, exe);
        if fetch && done.effective.state == State::Valid {
            // The knownReds hash must be checked against a fresh base.
            if let Ok(Some(autonomy)) = super::read(self.checkout) {
                for branch in &autonomy.integration_branches {
                    if !git_ok(self.checkout, &["fetch", "--quiet", "origin", branch]) {
                        return Err(Refusal::offline(&format!(
                            "git fetch origin {branch} failed"
                        )));
                    }
                }
            }
            done = consent::reconcile(self.checkout, home, exe);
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
        let Ok(sealed) = check_sealed_evidence(&root, &sidecar) else {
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
        let Some(result) = check_receipt(&CheckOptions {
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
        }) else {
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
        if !result.fresh {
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
            flight_rules_touched: pr
                .files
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
mod tests {
    use super::*;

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
