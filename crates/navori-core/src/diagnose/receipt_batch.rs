//! `navori receipt batch` (issue #2132): which paths of a `batch/<area>` branch NO member
//! branch's sealed review approved with the same bytes. Read-only: it prints that **delta** and
//! writes nothing (no manifest, no receipt line); `receipt sign` and `navori merge` do not read it.
//!
//! A batch path is **covered** only if, for every member whose receipt records it, the batch's
//! blob AND mode (read from git at the member head and at the batch `HEAD`) equal that member's.
//! Everything else is delta: a path no member touched, one a member recorded with other bytes or
//! another mode (a conflict resolution, an edit after the merge, a shared file resolved to one
//! side), a path under a critical area (the member's approval predates the base the batch
//! integrated) and a lockfile (it fingerprints the gate inputs).
//!
//! The seal is a seatbelt, not a boundary (`autonomy/merge.rs`): the director's second review of
//! the full diff stays the control that does not rely on this list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::receipt::{
    CheckOptions, Git, LOCKFILES, PROGRESS_DIRS, Step, Stop, inspect, parse_receipt, refusal,
};
use crate::autonomy::director::{receipt_problem, review_problem};
use crate::autonomy::merge::{ReceiptState, ReviewState};
use crate::autonomy::sha256_hex;
use crate::diagnose::critical_coverage::entry_matches;
use crate::process::{Env, ProcessRunner};
use crate::state_files::{artifact_path, resolve_state_root};

/// One `--member <slug>=<branch>` after its worktree was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberInput {
    /// The member's feature slug (its review and receipt are `review_<slug>.json`, `receipt.txt`).
    pub feature: String,
    /// Its branch.
    pub branch: String,
    /// The single linked worktree on that branch.
    pub worktree: PathBuf,
    /// The worktree's `HEAD`: the commit its review and receipt are about.
    pub head: String,
}

/// The inputs of one run.
#[derive(Clone, Copy)]
pub struct BatchOptions<'a> {
    /// The batch feature slug (printed only).
    pub feature: &'a str,
    /// The batch worktree.
    pub cwd: &'a str,
    /// The base the members and the batch were reviewed against.
    pub target: &'a str,
    /// `project.criticalPaths` and `project.criticalAreas` entries.
    pub criticals: &'a [String],
    /// Where git runs.
    pub runner: &'a dyn ProcessRunner,
    /// The environment git runs under.
    pub env: &'a Env,
}

/// Why a path is in the delta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// No member records it.
    Untouched,
    /// The batch's bytes differ from what these members recorded.
    Differs(Vec<String>),
    /// Same bytes as these members recorded, another file mode.
    Mode(Vec<String>),
    /// It is under a critical area: a member's approval predates the batch's base.
    Critical,
    /// A lockfile.
    Lockfile,
}

impl Reason {
    fn text(&self) -> String {
        match self {
            Self::Untouched => "no member touched it".to_owned(),
            Self::Differs(members) => format!("bytes differ from {}", members.join(", ")),
            Self::Mode(members) => format!("file mode differs from {}", members.join(", ")),
            Self::Critical => "critical area".to_owned(),
            Self::Lockfile => "lockfile".to_owned(),
        }
    }

    fn key(&self) -> &'static str {
        match self {
            Self::Untouched => "untouched",
            Self::Differs(_) => "differs",
            Self::Mode(_) => "mode",
            Self::Critical => "critical",
            Self::Lockfile => "lockfile",
        }
    }
}

/// A member as the report names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberLine {
    /// Its slug.
    pub feature: String,
    /// Its branch.
    pub branch: String,
    /// The head its evidence is about.
    pub head: String,
    /// Hash of the receipt read.
    pub receipt: String,
}

/// The result of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchReport {
    /// The batch feature.
    pub feature: String,
    /// The target.
    pub target: String,
    /// `origin/<target>` as last fetched.
    pub target_sha: String,
    /// The batch `HEAD`.
    pub head: String,
    /// The members, in argument order.
    pub members: Vec<MemberLine>,
    /// Covered paths with the members that approved them.
    pub covered: Vec<(String, Vec<String>)>,
    /// Delta paths with their reason.
    pub delta: Vec<(String, Reason)>,
}

/// A path's state in a commit: `mode` + `blob`, or absent. `Unconfirmed` is a member record the
/// member's own tree contradicts: it never equals a batch state.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Absent,
    File { mode: String, blob: String },
    Unconfirmed,
}

/// `git ls-tree -r -z <rev>`: path to `(mode, blob)`, blobs only.
fn ls_tree(git: &Git<'_>, rev: &str) -> Step<HashMap<String, (String, String)>> {
    let text = git.run(&["ls-tree", "-r", "-z", rev], true)?;
    let mut out = HashMap::new();
    for entry in text.split('\0').filter(|e| !e.is_empty()) {
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| Stop::Message("unreadable git ls-tree record".into()))?;
        let mut parts = meta.split(' ');
        if let (Some(mode), Some("blob"), Some(blob)) = (parts.next(), parts.next(), parts.next()) {
            out.insert(path.to_owned(), (mode.to_owned(), blob.to_owned()));
        }
    }
    Ok(out)
}

fn as_state(tree: &HashMap<String, (String, String)>, path: &str) -> State {
    tree.get(path)
        .map_or(State::Absent, |(mode, blob)| State::File {
            mode: mode.clone(),
            blob: blob.clone(),
        })
}

/// The path of one `git status --porcelain=v1 --no-renames -z` entry: `XY<space>path`, so the
/// path starts at byte 3. Rename entries (which carry a second path) are excluded by
/// `--no-renames`; changing either flag breaks this slice.
fn dirty_path(entry: &str) -> Option<&str> {
    entry.get(3..)
}

fn message(stop: Stop) -> String {
    match stop {
        Stop::Message(message) => message,
        Stop::Unmodeled => "git failed".to_owned(),
    }
}

/// The member's receipt bytes, read once: `receipt.txt`, else the consumed one (`navori merge`
/// reads both).
fn read_receipt_bytes(member: &MemberInput) -> Result<Vec<u8>, String> {
    let cwd = member.worktree.to_string_lossy().into_owned();
    let root =
        resolve_state_root(&cwd, &cwd, &member.feature, None).map_err(|r| message(refusal(r)))?;
    for name in ["receipt.txt", "receipt.consumed.txt"] {
        let path = artifact_path(&root, name).map_err(|r| message(refusal(r)))?;
        if let Ok(bytes) = std::fs::read(path) {
            return Ok(bytes);
        }
    }
    Err("receipt is absent".to_owned())
}

/// Whether a path is under a critical entry.
fn critical(criticals: &[String], path: &str) -> bool {
    criticals
        .iter()
        .map(|entry| entry.trim())
        .any(|entry| !entry.is_empty() && entry_matches(entry, path))
}

/// What `navori merge` would ask of this member's evidence: an APPROVED, sealed review that
/// correlates with its worktree (a base-only drift tolerated) and a receipt that is ok and fresh.
/// Returns the receipt's hash. Deliberately not `check_receipt` alone: that one lets a Claude host
/// pass with no review at all.
///
/// # Errors
/// What is wrong, in the words of `navori director verify`.
pub fn member_evidence(review: &ReviewState, receipt: &ReceiptState) -> Result<String, String> {
    if let Some(problem) = review_problem(review) {
        return Err(problem);
    }
    if let Some(problem) = receipt_problem(receipt) {
        return Err(problem);
    }
    match receipt {
        ReceiptState::Ok { hash } => Ok(hash.clone()),
        _ => Err("the receipt is not ok".to_owned()),
    }
}

/// The delta of the batch at `options.cwd`.
///
/// `validate` is the member evidence check ([`member_evidence`] over the live review and receipt);
/// it returns the hash of the receipt it validated, and the receipt parsed here must hash the
/// same (one read: a re-sign in between is refused).
///
/// # Errors
/// A one-line reason: no members, a dirty batch worktree, a member that is not an ancestor of
/// the batch `HEAD` or whose evidence is refused, or a git failure.
pub fn batch_delta(
    options: &BatchOptions<'_>,
    members: &[MemberInput],
    validate: &dyn Fn(&MemberInput) -> Result<String, String>,
) -> Result<BatchReport, String> {
    if members.is_empty() {
        return Err("no members: pass --member <slug>=<branch> at least once".to_owned());
    }
    let check = CheckOptions {
        cwd: options.cwd,
        process_cwd: options.cwd,
        feature: options.feature,
        target: options.target,
        dir: "",
        gate: "",
        include_consumed: true,
        deadline: None,
        current_content: None,
        runner: options.runner,
        env: options.env,
    };
    let git = Git::new(Path::new(options.cwd), &check);
    let dirty = git
        .run(&["status", "--porcelain=v1", "--no-renames", "-z"], true)
        .map_err(message)?;
    if let Some(path) = dirty
        .split('\0')
        .filter_map(dirty_path)
        .find(|path| !PROGRESS_DIRS.iter().any(|dir| path.starts_with(dir)))
    {
        return Err(format!(
            "the batch worktree has uncommitted changes ({path}): commit them first, the delta is read from HEAD"
        ));
    }
    let state = inspect(&git, options.cwd, options.target, false).map_err(message)?;
    let batch_tree = ls_tree(&git, "HEAD").map_err(message)?;

    let mut lines = Vec::new();
    let mut records: Vec<(String, HashMap<String, State>)> = Vec::new();
    for member in members {
        let at = |why: String| format!("member {}: {why}", member.feature);
        if records
            .iter()
            .any(|(feature, _)| *feature == member.feature)
        {
            return Err(at("given twice".to_owned()));
        }
        if member.head == state.head_sha {
            return Err(at(
                "its head is the batch HEAD: nothing was merged on top of it".to_owned(),
            ));
        }
        if git
            .run(
                &["merge-base", "--is-ancestor", &member.head, "HEAD"],
                false,
            )
            .is_err()
        {
            return Err(at(format!(
                "its head {} is not an ancestor of the batch HEAD: it was not merged as reviewed",
                member.head
            )));
        }
        let validated = validate(member).map_err(at)?;
        let bytes = read_receipt_bytes(member).map_err(at)?;
        if sha256_hex(&bytes) != validated {
            return Err(at("its receipt changed while it was read".to_owned()));
        }
        let (header, receipt) = parse_receipt(&bytes).map_err(|stop| at(message(stop)))?;
        if header.feature != member.feature {
            return Err(at(format!(
                "its receipt belongs to feature \"{}\"",
                header.feature
            )));
        }
        let tree = ls_tree(&git, &member.head).map_err(message)?;
        let states = receipt
            .into_iter()
            .map(|(path, blob)| {
                let actual = as_state(&tree, &path);
                let state = match (&actual, blob.as_str()) {
                    (State::Absent, "deleted") => State::Absent,
                    (State::File { blob: have, .. }, want) if have == want => actual,
                    _ => State::Unconfirmed,
                };
                (path, state)
            })
            .collect();
        lines.push(MemberLine {
            feature: member.feature.clone(),
            branch: member.branch.clone(),
            head: member.head.clone(),
            receipt: validated,
        });
        records.push((member.feature.clone(), states));
    }

    let mut covered = Vec::new();
    let mut delta = Vec::new();
    for path in &state.paths {
        let batch = as_state(&batch_tree, path);
        let recorders: Vec<(&String, &State)> = records
            .iter()
            .filter_map(|(feature, states)| states.get(path).map(|s| (feature, s)))
            .collect();
        if recorders.is_empty() {
            delta.push((path.clone(), Reason::Untouched));
            continue;
        }
        let names = |pick: &dyn Fn(&State) -> bool| -> Vec<String> {
            recorders
                .iter()
                .filter(|(_, s)| pick(s))
                .map(|(feature, _)| (*feature).clone())
                .collect()
        };
        let mode_only = |s: &State| match (s, &batch) {
            (State::File { mode: a, blob: x }, State::File { mode: b, blob: y }) => {
                x == y && a != b
            }
            _ => false,
        };
        let differing = names(&|s| *s != batch);
        if !differing.is_empty() {
            let modes = names(&mode_only);
            delta.push((
                path.clone(),
                if modes.len() == differing.len() {
                    Reason::Mode(modes)
                } else {
                    Reason::Differs(differing)
                },
            ));
        } else if critical(options.criticals, path) {
            delta.push((path.clone(), Reason::Critical));
        } else if LOCKFILES.contains(&path.as_str()) {
            delta.push((path.clone(), Reason::Lockfile));
        } else {
            covered.push((path.clone(), names(&|_| true)));
        }
    }
    Ok(BatchReport {
        feature: options.feature.to_owned(),
        target: options.target.to_owned(),
        target_sha: state.target_sha,
        head: state.head_sha,
        members: lines,
        covered,
        delta,
    })
}

fn short(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

impl BatchReport {
    /// The text the reviewer reads.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "receipt batch {}: HEAD {} against origin/{} {}\n",
            self.feature,
            short(&self.head),
            self.target,
            short(&self.target_sha)
        );
        for member in &self.members {
            out.push_str(&format!(
                "member {}={}@{} (receipt {})\n",
                member.feature,
                member.branch,
                short(&member.head),
                short(&member.receipt)
            ));
        }
        out.push_str(&format!(
            "covered: {} path(s) approved with the same bytes and mode by every member that records them\n",
            self.covered.len()
        ));
        if self.delta.is_empty() {
            out.push_str("delta: none; the review still covers how the branches interact\n");
        } else {
            out.push_str(&format!(
                "delta: {} path(s) no member's sealed review covers; the batch review reads them\n",
                self.delta.len()
            ));
            for (path, reason) in &self.delta {
                out.push_str(&format!("  {path}  ({})\n", reason.text()));
            }
        }
        out
    }

    /// The same facts as JSON.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "formatVersion": 1,
            "feature": self.feature,
            "target": self.target,
            "targetSha": self.target_sha,
            "head": self.head,
            "members": self.members.iter().map(|m| json!({
                "feature": m.feature,
                "branch": m.branch,
                "head": m.head,
                "receipt": m.receipt,
            })).collect::<Vec<_>>(),
            "covered": self.covered.iter().map(|(path, members)| json!({
                "path": path,
                "members": members,
            })).collect::<Vec<_>>(),
            "delta": self.delta.iter().map(|(path, reason)| json!({
                "path": path,
                "reason": reason.key(),
                "members": match reason {
                    Reason::Differs(m) | Reason::Mode(m) => m.clone(),
                    _ => Vec::new(),
                },
            })).collect::<Vec<_>>(),
        })
    }
}

/// The critical entries of the config at `cwd`; `None` when it cannot be read (the caller refuses:
/// an unreadable config must not read as "no critical areas").
#[must_use]
pub fn critical_entries_at(cwd: &str) -> Option<Vec<String>> {
    let bytes = std::fs::read(format!("{cwd}/navori.config.json")).ok()?;
    let config = crate::config::read(String::from_utf8_lossy(&bytes).as_bytes()).ok()?;
    Some(super::critical_coverage::critical_entries(&config))
}

#[cfg(test)]
#[path = "receipt_batch_tests.rs"]
mod tests;
