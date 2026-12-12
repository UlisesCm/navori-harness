//! `navori master accept|reject` of the master plan v2 (spec 0063), port of
//! `lib/masterplan/accept.ts`: appends the user's QA verdicts to `acceptance.jsonl` on the
//! orphan branch `navori/acceptance` with git plumbing only (HEAD, index and working tree are
//! never touched), moves the local ref with compare-and-swap and pushes it.
//!
//! Differences from the pin: a branch that exists but cannot be read is an error, never an empty
//! log that would publish a record without the earlier verdicts (D2, C3); the branch names and
//! refs come through [`super::state`]'s validated, fully qualified forms (C1).

use std::path::Path;

use crate::handoff::review::iso_now;
use crate::spec::text::{is_space, trim};

use super::git::{self, REMOTE};
use super::plan::canonical_slice_id;
use super::state::{
    Fetch, LOCAL_REF, LOG_BRANCH, LOG_FILE, LogEntry, PlanState, REMOTE_REF, ReadOptions,
    SliceState, Verdict, parse_log, read_plan_state, rev_commit, show_at,
};
use super::{PlanStateError, Result, err};

/// `VerdictOptions`.
#[derive(Debug, Clone)]
pub struct VerdictOptions {
    /// What the user decided.
    pub verdict: Verdict,
    /// The IDs, as typed.
    pub ids: Vec<String>,
    /// `--evidence`: an external URL (accept).
    pub evidence: Option<String>,
    /// Every `--notes` (reject).
    pub notes: Vec<String>,
    /// `--approved-by`; must be `user`.
    pub approved_by: Option<String>,
    /// `false` skips every fetch (offline).
    pub fetch: bool,
}

/// What a recorded verdict left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    /// The entries appended, one per ID.
    pub entries: Vec<LogEntry>,
    /// The branch reached `origin`.
    pub published: bool,
    /// Why not, when it did not.
    pub reason: String,
}

/// `/^https?:\/\/\S+$/`.
fn is_http_url(value: &str) -> bool {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .is_some_and(|rest| !rest.is_empty() && !rest.chars().any(is_space))
}

/// `/^[SD]\d+$/`.
fn is_id(id: &str) -> bool {
    id.strip_prefix(['S', 'D'])
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// `validate(state, options, ids)`: every ID may take the verdict in `state`, or the whole batch
/// fails on the first that cannot.
fn validate(state: &PlanState, options: &VerdictOptions, ids: &[String]) -> Result<()> {
    let rejecting = options.verdict == Verdict::Rejected;
    let evidence = options.evidence.as_deref().filter(|e| !e.is_empty());
    if !rejecting && !options.notes.is_empty() {
        return err("--notes solo aplica a reject");
    }
    if rejecting && evidence.is_some() {
        return err("--evidence solo aplica a accept");
    }
    if evidence.is_some_and(|e| !is_http_url(e)) {
        return err("--evidence debe ser una URL http(s)");
    }
    if rejecting && !options.notes.iter().any(|n| !trim(n).is_empty()) {
        return err("reject requiere al menos un --notes con la tarea pendiente");
    }
    if ids.is_empty() {
        return err("indica al menos un ID (S<n> o D<n>)");
    }
    if let Some(wrong) = ids.iter().find(|id| !is_id(id)) {
        return err(format!("{wrong}: el ID debe ser S<n> o D<n>"));
    }
    let decisions = ids.iter().filter(|id| id.starts_with('D')).count();
    if decisions > 0 && decisions < ids.len() {
        return err("D<n> se acepta aparte: no lo mezcles con slices");
    }
    if decisions > 0 && rejecting {
        return err("una decisión no se rechaza: solo se acepta");
    }
    let mut seen: Vec<&String> = Vec::new();
    if ids.iter().any(|id| {
        let repeated = seen.contains(&id);
        seen.push(id);
        repeated
    }) {
        return err("hay IDs repetidos");
    }
    for id in ids {
        if id.starts_with('D') {
            match state.decisions.iter().find(|d| d.id == *id) {
                None => return err(format!("{id} no está en las decisiones del plan")),
                Some(d) if d.approved => return err(format!("{id} ya está aceptada")),
                Some(_) => {}
            }
            continue;
        }
        let Some(slice) = state.slices.iter().find(|s| s.id == *id) else {
            return err(format!("{id} no está en el índice"));
        };
        if !rejecting && slice.state != SliceState::Integrado {
            return err(format!(
                "{id} está {}: solo se acepta un slice integrado",
                slice.state.as_str()
            ));
        }
        if rejecting && matches!(slice.state, SliceState::Pendiente | SliceState::Aceptado) {
            return err(format!(
                "{id} está {}: no hay nada que rechazar",
                slice.state.as_str()
            ));
        }
    }
    Ok(())
}

/// The lines of `acceptance.jsonl` at `sha` (none for an empty `sha` or a commit without the
/// file). A commit that holds the file and cannot be read is an error (D2, C3).
fn lines_at(cwd: &Path, sha: &str) -> Result<Vec<String>> {
    if sha.is_empty() {
        return Ok(Vec::new());
    }
    Ok(show_at(cwd, sha, LOG_FILE)?
        .unwrap_or_default()
        .split('\n')
        .filter(|l| !trim(l).is_empty())
        .map(str::to_owned)
        .collect())
}

/// `git <args>` that must succeed: `must(args, input)`.
fn must(cwd: &Path, args: &[&str], input: &str) -> Result<String> {
    let run = git::run(cwd, args, git::LOCAL, Some(input.as_bytes()));
    if run.ok {
        Ok(trim(&run.stdout).to_owned())
    } else {
        err(format!("git falló: {}", trim(&run.stderr)))
    }
}

enum Attempt {
    Done(Recorded),
    /// The push lost the race: the local branch was put back, rebuild on the new remote base.
    Retry,
}

/// One validate → write → push round on top of the freshest known log.
fn attempt(
    cwd: &Path,
    options: &VerdictOptions,
    ids: &[String],
    final_round: bool,
) -> Result<Attempt> {
    let fetched = options.fetch
        && git::run(
            cwd,
            &[
                "fetch",
                "--quiet",
                "origin",
                "--",
                &format!("+{LOCAL_REF}:{REMOTE_REF}"),
            ],
            REMOTE,
            None,
        )
        .ok;
    let remote = rev_commit(cwd, REMOTE_REF)?.unwrap_or_default();
    let local = rev_commit(cwd, LOCAL_REF)?.unwrap_or_default();
    let base = if remote.is_empty() { &local } else { &remote };
    let base_lines = lines_at(cwd, base)?;
    let unpublished: Vec<String> = if remote.is_empty() {
        Vec::new()
    } else {
        lines_at(cwd, &local)?
            .into_iter()
            .filter(|l| !base_lines.contains(l))
            .collect()
    };
    let merged: Vec<String> = base_lines.iter().cloned().chain(unpublished).collect();
    let merged_refs: Vec<&str> = merged.iter().map(String::as_str).collect();
    let state = read_plan_state(
        cwd,
        &ReadOptions {
            fetch: if !final_round && options.fetch {
                Fetch::Yes
            } else {
                Fetch::No
            },
            log: Some(parse_log(&merged_refs)?),
            ..ReadOptions::default()
        },
    )?;
    validate(&state, options, ids)?;

    let acceptance = format!("refs/remotes/origin/{}", state.acceptance.branch);
    let commit = rev_commit(cwd, &acceptance)?.unwrap_or_default();
    let at = iso_now();
    let entries: Vec<LogEntry> = ids
        .iter()
        .map(|id| LogEntry {
            id: id.clone(),
            verdict: options.verdict,
            at: at.clone(),
            env: state.acceptance.env.clone(),
            commit: commit.clone(),
            evidence: options
                .evidence
                .clone()
                .filter(|e| !e.is_empty() && options.verdict == Verdict::Accepted),
            notes: (options.verdict == Verdict::Rejected).then(|| {
                options
                    .notes
                    .iter()
                    .map(|n| trim(n).to_owned())
                    .filter(|n| !n.is_empty())
                    .collect()
            }),
        })
        .collect();
    let mut content = merged
        .iter()
        .cloned()
        .chain(entries.iter().map(LogEntry::line))
        .collect::<Vec<_>>()
        .join("\n");
    content.push('\n');
    let blob = must(cwd, &["hash-object", "-w", "--stdin"], &content)?;
    let tree = must(
        cwd,
        &["mktree"],
        &format!("100644 blob {blob}\t{LOG_FILE}\n"),
    )?;
    let verb = if options.verdict == Verdict::Accepted {
        "accept"
    } else {
        "reject"
    };
    let message = format!("{verb} {}", ids.join(" "));
    let mut commit_args = vec![
        "-c",
        "user.name=navori",
        "-c",
        "user.email=navori@localhost",
        "commit-tree",
        &tree,
    ];
    if !base.is_empty() {
        commit_args.extend(["-p", base]);
    }
    commit_args.extend(["-m", &message]);
    let written = must(cwd, &commit_args, "")?;
    // Compare-and-swap: fails closed if the local branch moved since we read it.
    must(cwd, &["update-ref", LOCAL_REF, &written, &local], "")?;
    let push = git::run(
        cwd,
        &[
            "push",
            "--quiet",
            "origin",
            &format!("{written}:refs/heads/{LOG_BRANCH}"),
        ],
        REMOTE,
        None,
    );
    if push.ok {
        return Ok(Attempt::Done(Recorded {
            entries,
            published: true,
            reason: String::new(),
        }));
    }
    if !final_round {
        // Rebuild from scratch on the new remote base: put the local branch back.
        if local.is_empty() {
            must(cwd, &["update-ref", "-d", LOCAL_REF, &written], "")?;
        } else {
            must(cwd, &["update-ref", LOCAL_REF, &local, &written], "")?;
        }
        return Ok(Attempt::Retry);
    }
    let detail = trim(&push.stderr).lines().last().unwrap_or("").to_owned();
    let reason = if fetched || !remote.is_empty() {
        if detail.is_empty() {
            "push rechazado".to_owned()
        } else {
            detail
        }
    } else {
        format!("sin conexión o sin remoto ({detail})")
    };
    Ok(Attempt::Done(Recorded {
        entries,
        published: false,
        reason,
    }))
}

/// `recordVerdicts(cwd, options)`: records accept/reject verdicts for the IDs; `approved_by` must
/// be `user`.
///
/// # Errors
/// [`PlanStateError`]: a missing `--approved-by user`, an invalid batch, an unreadable log, a
/// failing git call. Nothing is written when the batch is invalid.
pub fn record_verdicts(cwd: &Path, options: &VerdictOptions) -> Result<Recorded> {
    if options.approved_by.as_deref() != Some("user") {
        return err(
            "accept/reject registran el veredicto del usuario: requieren --approved-by user",
        );
    }
    let ids: Vec<String> = options
        .ids
        .iter()
        .map(|id| canonical_slice_id(id))
        .collect();
    // One retry when the push loses the race (the remote moved after the fetch).
    match attempt(cwd, options, &ids, false)? {
        Attempt::Done(recorded) => Ok(recorded),
        Attempt::Retry => match attempt(cwd, options, &ids, true)? {
            Attempt::Done(recorded) => Ok(recorded),
            Attempt::Retry => Err(PlanStateError(
                "no se pudo registrar el veredicto".to_owned(),
            )),
        },
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::masterplan::plan::PlanAcceptance;
    use crate::masterplan::state::{DecisionStatus, SliceStatus};

    fn state() -> PlanState {
        let slice = |id: &str, state: SliceState| SliceStatus {
            id: id.to_owned(),
            outcome: "a → b".to_owned(),
            spec: String::new(),
            state,
            no_env: false,
            notes: Vec::new(),
            evidence: None,
        };
        let decision = |id: &str, approved: bool| DecisionStatus {
            id: id.to_owned(),
            text: "x".to_owned(),
            approved,
        };
        PlanState {
            acceptance: PlanAcceptance {
                env: "qa".to_owned(),
                url: String::new(),
                branch: "qa".to_owned(),
                target: "main".to_owned(),
                wip: 1.0,
            },
            slices: vec![
                slice("S1", SliceState::Integrado),
                slice("S2", SliceState::Pendiente),
                slice("S3", SliceState::EnCurso),
                slice("S4", SliceState::Aceptado),
            ],
            counted: Vec::new(),
            decisions: vec![decision("D1", false), decision("D2", true)],
            warnings: Vec::new(),
        }
    }

    fn options(verdict: Verdict, notes: &[&str], evidence: Option<&str>) -> VerdictOptions {
        VerdictOptions {
            verdict,
            ids: Vec::new(),
            evidence: evidence.map(str::to_owned),
            notes: notes.iter().map(|n| (*n).to_owned()).collect(),
            approved_by: Some("user".to_owned()),
            fetch: false,
        }
    }

    fn ids(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| (*i).to_owned()).collect()
    }

    fn why(verdict: Verdict, notes: &[&str], evidence: Option<&str>, items: &[&str]) -> String {
        let options = options(verdict, notes, evidence);
        validate(&state(), &options, &ids(items))
            .expect_err("invalid")
            .0
    }

    #[test]
    fn a_batch_is_valid_only_if_every_id_is() {
        let accept = options(Verdict::Accepted, &[], None);
        assert!(validate(&state(), &accept, &ids(&["S1"])).is_ok());
        assert!(validate(&state(), &accept, &ids(&["D1"])).is_ok());
        let reject = options(Verdict::Rejected, &["fix"], None);
        assert!(validate(&state(), &reject, &ids(&["S1", "S3"])).is_ok());
        for (verdict, notes, items, message) in [
            (
                Verdict::Accepted,
                &[][..],
                &["S1", "S2"][..],
                "S2 está pendiente: solo se acepta un slice integrado",
            ),
            (
                Verdict::Rejected,
                &["x"],
                &["S4"],
                "S4 está aceptado: no hay nada que rechazar",
            ),
            (
                Verdict::Rejected,
                &["x"],
                &["S2"],
                "S2 está pendiente: no hay nada que rechazar",
            ),
            (Verdict::Accepted, &[], &["S9"], "S9 no está en el índice"),
            (Verdict::Accepted, &[], &["D2"], "D2 ya está aceptada"),
            (
                Verdict::Accepted,
                &[],
                &["D9"],
                "D9 no está en las decisiones del plan",
            ),
            (
                Verdict::Rejected,
                &["x"],
                &["D1"],
                "una decisión no se rechaza: solo se acepta",
            ),
            (Verdict::Accepted, &[], &["S1", "S1"], "hay IDs repetidos"),
            (
                Verdict::Accepted,
                &[],
                &["X1"],
                "X1: el ID debe ser S<n> o D<n>",
            ),
            (
                Verdict::Accepted,
                &[],
                &[],
                "indica al menos un ID (S<n> o D<n>)",
            ),
        ] {
            assert_eq!(why(verdict, notes, None, items), message);
        }
    }

    #[test]
    fn notes_and_evidence_belong_to_their_verdict() {
        assert_eq!(
            why(Verdict::Accepted, &["x"], None, &["S1"]),
            "--notes solo aplica a reject"
        );
        assert_eq!(
            why(Verdict::Rejected, &["x"], Some("https://e.test"), &["S1"]),
            "--evidence solo aplica a accept"
        );
        assert_eq!(
            why(Verdict::Rejected, &["  "], None, &["S1"]),
            "reject requiere al menos un --notes con la tarea pendiente"
        );
        for url in ["ftp://x", "https://", "https://a b", "HTTPS://x", "x"] {
            assert_eq!(
                why(Verdict::Accepted, &[], Some(url), &["S1"]),
                "--evidence debe ser una URL http(s)",
                "{url}"
            );
        }
        let ok = options(Verdict::Accepted, &[], Some("http://e.test/a?b=1"));
        assert!(validate(&state(), &ok, &ids(&["S1"])).is_ok());
    }
}
