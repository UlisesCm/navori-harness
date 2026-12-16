//! `runReviewGate` (`lib/handoff/review-evidence.ts`, spec 0042 D5, spec 0070 T2): `navori gate
//! full --review-feature <f> --review-nonce <n> --target <t>` runs the full gate for one review
//! and records `review_<feature>.<nonce>.gate.json`, the CLI-owned proof that the finished run
//! covered the stamped content. It goes through [`crate::gate::run::run_gate`], which answers
//! from a recorded green `full` for the same bytes (the gate file then carries `cached: true`,
//! spec 0075) unless `qualityGate.reuseGreen` is false.
//!
//! The call is handed to the TS only before anything is written. The one exception is
//! [`run_gate`] itself answering `Delegate` after the empty reservation exists: the reservation
//! is this call's own file, nothing else was written, so it is removed and the TS reserves it
//! again. After the chain has run, every refusal is native.

use std::io;
use std::path::Path;

use super::native_actor::env_var;
use super::review::{iso_now, parse_sidecar};
use super::review_edit_binding::Host;
use super::review_evidence::{
    EvidenceOptions, IdentityFields, Stamp, current_identity_full, neutral_advance_of,
    parse_evidence, read_stamp, review_gate_check, same_identity, sha256, uuid,
};
use crate::fs::{Fs as _, Syscall, node_message};
use crate::gate::run::{GateDone, GateKind, GateOutcome, GateRun, run_gate};
use crate::js_json::{JsObject, JsValue};
use crate::lockfile::LockOptions;
use crate::posix::resolve;
use crate::state_files::{
    Refusal, StateRoot, StateWrite, artifact_path, plan_state_dirs, plan_state_write,
    resolve_state_root, write_state_file,
};

/// What `navori gate full --review-*` needs.
#[derive(Clone, Copy)]
pub struct ReviewGate<'a> {
    /// Process, environment and runner.
    pub host: Host<'a>,
    /// The checkout root `resolveStateRoot` returned in the command.
    pub cwd: &'a str,
    /// `--review-feature`.
    pub feature: &'a str,
    /// `--review-nonce`.
    pub nonce: &'a str,
    /// `--target`.
    pub target: &'a str,
    /// `--dir`, as given.
    pub dir: Option<&'a str>,
    /// `qualityGate.full`, `""` when none.
    pub gate: &'a str,
    /// `options.now` of the gate run, in Unix milliseconds; `None` reads the clock.
    pub now_millis: Option<i64>,
}

/// Answer of [`run_review_gate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reviewed {
    /// The TS runs the invocation; nothing it would redo was left behind.
    Delegate,
    /// The run finished (or was refused).
    Done(GateDone),
}

fn refused(warnings: Vec<String>, message: &str) -> Reviewed {
    Reviewed::Done(GateDone {
        warnings,
        exit_code: 2,
        stdout: String::new(),
        stderr: format!("navori gate full: {message}"),
        cached: None,
    })
}

/// The first line of the gate's stdout that is its completed-run sentinel: the capture of
/// `/^navori gate full: exit 0 — log (.+)$/m`.
fn completed_log(stdout: &str) -> Option<&str> {
    const PREFIX: &str = "navori gate full: exit 0 — log ";
    stdout
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .find_map(|line| line.strip_prefix(PREFIX).filter(|log| !log.is_empty()))
}

/// `process.env.CODEX_THREAD_ID || process.env.CLAUDE_CODE_SESSION_ID || undefined`.
fn executor_session(host: &Host<'_>) -> Option<String> {
    ["CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .filter_map(|name| env_var(host.env, name))
        .filter_map(|value| value.to_str())
        .find(|value| !value.is_empty())
        .map(str::to_owned)
}

/// The identity the gate run covers: the stamp's own when the content is unchanged, the current
/// one when the base advanced neutrally (#2025); `None` when anything else changed.
fn matched_identity(
    req: &ReviewGate<'_>,
    root: &StateRoot,
    stamp: &Stamp,
) -> Option<IdentityFields> {
    let options = EvidenceOptions {
        target: req.target,
        gate: req.gate,
        current_content: None,
        timeout: None,
    };
    let current = current_identity_full(root, &options, req.host.env)?.identity;
    if same_identity(&stamp.shape.identity, &current) {
        Some(stamp.shape.identity.clone())
    } else if neutral_advance_of(&root.cwd, req.host.env, stamp, &current) {
        Some(current)
    } else {
        None
    }
}

/// Whether `review_<feature>.json` already carries this review's evidence. `None` when the TS
/// answers differently from what Rust reads exactly.
fn already_sealed(root: &StateRoot, feature: &str, nonce: &str) -> Result<bool, Refusal> {
    let path = artifact_path(root, &format!("review_{feature}.json"))?;
    let Ok(meta) = std::fs::metadata(&path) else {
        return Ok(false);
    };
    if meta.is_dir() {
        return Ok(false);
    }
    let raw = super::ownership::read_json(&path).map_err(|_| Refusal::Unmodeled)?;
    let evidence = raw
        .as_ref()
        .and_then(parse_sidecar)
        .and_then(|sidecar| sidecar.evidence)
        .as_ref()
        .and_then(parse_evidence);
    Ok(evidence.is_some_and(|e| e.nonce == nonce))
}

/// Everything decided before the reservation.
struct Ready {
    root: StateRoot,
    stamp: Stamp,
    path: String,
    mkdirs: Vec<String>,
    record: StateWrite,
}

/// The checks `runReviewGate` makes before it reserves the run. `Err` is the answer.
fn prepare(req: &ReviewGate<'_>) -> Result<Ready, Reviewed> {
    let say = |message: &str| refused(Vec::new(), message);
    if !uuid(req.nonce) {
        return Err(say("invalid review nonce"));
    }
    let root = resolve_state_root(req.cwd, req.host.process_cwd, req.feature, req.dir)
        .map_err(|r| thrown(&r))?;
    let stamp = match read_stamp(&root, req.feature, req.nonce) {
        Err(_) => return Err(Reviewed::Delegate),
        Ok(stamp) => stamp,
    };
    let stamp = match stamp {
        Some(stamp) if stamp.target.as_deref() == Some(req.target) => stamp,
        _ => {
            return Err(say(
                "review begin stamp is missing, invalid or for another target",
            ));
        }
    };
    if matched_identity(req, &root, &stamp).is_none() || stamp.shape.identity.gate.is_none() {
        return Err(say(
            "review content, base, inputs or gate changed since begin",
        ));
    }
    if already_sealed(&root, req.feature, &stamp.nonce).map_err(|r| thrown(&r))? {
        return Err(say("review is already sealed; begin a new review"));
    }
    let mkdirs = plan_state_dirs(&root).map_err(|r| thrown(&r))?;
    let name = format!("review_{}.{}.gate.json", req.feature, req.nonce);
    let path = artifact_path(&root, &name).map_err(|r| thrown(&r))?;
    // Planned now so a stale temporary (which the TS's `wx` refuses) delegates before anything.
    let record = match plan_state_write(&root, &name, std::process::id()) {
        Ok(Ok(write)) => write,
        Ok(Err(message)) => return Err(say(&message)),
        Err(_) => return Err(Reviewed::Delegate),
    };
    Ok(Ready {
        root,
        stamp,
        path,
        mkdirs,
        record,
    })
}

/// A refusal of the state-root helpers: the TS's message, or its answer is not modeled.
fn thrown(refusal: &Refusal) -> Reviewed {
    match refusal {
        Refusal::Message(message) => refused(Vec::new(), message),
        Refusal::Unmodeled => Reviewed::Delegate,
    }
}

/// `ensureStateDirectory(root)` and the exclusive reservation of the run; `Err` is the message
/// Node throws.
fn reserve(ready: &Ready) -> Result<(), String> {
    let mut fs = crate::state_files::state_fs(&ready.root)?;
    for dir in &ready.mkdirs {
        fs.mkdir_all(Path::new(dir))
            .map_err(|e| node_message(&e, Syscall::Mkdir, Path::new(dir), None))?;
    }
    let open = |e: io::Error| node_message(&e, Syscall::Open, Path::new(&ready.path), None);
    let file = fs.create_new(Path::new(&ready.path), 0o644).map_err(open)?;
    fs.close(file).map_err(open)
}

/// The `ReviewGate` record, keys in the order `runReviewGate` writes them.
fn record_value(
    req: &ReviewGate<'_>,
    id: &IdentityFields,
    window: (&str, &str),
    log: (&str, &str),
    cached: Option<&str>,
) -> JsValue {
    let text = JsValue::string;
    let mut o = JsObject::new();
    o.insert("v", JsValue::Number(1.0));
    o.insert("feature", text(req.feature));
    o.insert("nonce", text(req.nonce));
    o.insert("cwd", text(req.cwd));
    o.insert("target", text(req.target));
    o.insert("fingerprint", text(&id.fingerprint));
    o.insert("base", id.base.as_deref().map_or(JsValue::Null, text));
    o.insert("gate", id.gate.as_deref().map_or(JsValue::Null, text));
    o.insert("inputs", text(&id.inputs));
    o.insert("startedAt", text(window.0));
    o.insert("finishedAt", text(window.1));
    o.insert(
        "executorPid",
        JsValue::Number(f64::from(std::process::id())),
    );
    if let Some(session) = executor_session(&req.host) {
        o.insert("executorSession", text(&session));
    }
    o.insert("exitCode", JsValue::Number(0.0));
    o.insert("log", text(log.0));
    o.insert("logHash", text(log.1));
    if let Some(at) = cached {
        // Spec 0075: answered by a recorded green for these exact bytes; `log` is that run's.
        o.insert("cached", JsValue::Bool(true));
        o.insert("cachedAt", text(at));
    }
    JsValue::Object(o)
}

/// `runReviewGate(options)`: runs the full gate for a begun review and records the run.
#[must_use]
pub fn run_review_gate(req: &ReviewGate<'_>) -> Reviewed {
    let ready = match prepare(req) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    if let Err(message) = reserve(&ready) {
        return refused(Vec::new(), &message);
    }
    let started_at = iso_now();
    let ran = run_gate(&GateRun {
        kind: GateKind::Full,
        // Spec 0075: a green `full` for these exact bytes and command answers; a red is never
        // recorded, so it never matches. `qualityGate.reuseGreen: false` forces the run.
        force: false,
        cwd: Path::new(&ready.root.cwd),
        process_cwd: Path::new(req.host.process_cwd),
        env: req.host.env,
        now_millis: req.now_millis,
        lock: LockOptions::default(),
    });
    let done = match ran {
        GateOutcome::Done(done) => done,
        GateOutcome::Delegate(_) => {
            // Nothing but the empty reservation exists: take it back so the TS can reserve it.
            if let Ok(mut fs) = crate::state_files::state_fs(&ready.root) {
                let _ = fs.remove(Path::new(&ready.path), false);
            }
            return Reviewed::Delegate;
        }
    };
    if done.exit_code != 0 {
        return Reviewed::Done(done);
    }
    finish(req, &ready, &started_at, done)
}

/// The part of `runReviewGate` after a green run: re-check, record and self-check. A refusal
/// leaves the reservation in place, as the TS does.
fn finish(req: &ReviewGate<'_>, ready: &Ready, started_at: &str, done: GateDone) -> Reviewed {
    let say = |message: &str| refused(done.warnings.clone(), message);
    let Some(identity) = matched_identity(req, &ready.root, &ready.stamp) else {
        return say("review content changed during the gate");
    };
    let cached = done.cached.as_deref();
    let Some(log) = cached
        .map(|hit| hit.log.as_str())
        .or_else(|| completed_log(&done.stdout))
    else {
        return say("gate returned no completed run log");
    };
    let log_path = resolve(&ready.root.cwd, log);
    let bytes = match std::fs::read(&log_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return say(&node_message(&e, Syscall::Open, Path::new(&log_path), None));
        }
    };
    let record = record_value(
        req,
        &identity,
        (started_at, &iso_now()),
        (log, &sha256(&bytes)),
        cached.map(|hit| hit.ts.as_str()),
    );
    let Some(content) = record.stringify(None) else {
        return say("review gate unavailable");
    };
    let written = crate::state_files::state_fs(&ready.root)
        .and_then(|mut fs| write_state_file(&mut fs, &ready.record, &format!("{content}\n")));
    if let Err(message) = written {
        return say(&message);
    }
    // The TS re-verifies what it just wrote and refuses with the failed check's message. A
    // throw it does not word itself (zod, filesystem) keeps the generic one.
    match review_gate_check(&ready.root, &ready.stamp, Some(req.target), req.host.env) {
        Ok(Ok(_)) => Reviewed::Done(done),
        Ok(Err(Some(message))) => say(&message),
        _ => say("gate run does not match this review"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic, reason = "test fixture")]

    use super::super::review_produce::test_repo::{DIR, Repo};
    use super::super::review_produce::{Begin, Request, begin_review};
    use super::{Host, ReviewGate, Reviewed, completed_log, prepare};
    use crate::process::RealRunner;

    /// `prepare` for a review begun on the fixture: `Ok` when the gate run may start.
    fn review_gate_ready(repo: &Repo, nonce: &str) -> Result<(), Reviewed> {
        let host = Host {
            process_cwd: &repo.cwd,
            env: &repo.env,
            runner: &RealRunner,
        };
        let req = ReviewGate {
            host,
            cwd: &repo.cwd,
            feature: "f",
            nonce,
            target: "main",
            dir: Some(DIR),
            gate: "true",
            now_millis: None,
        };
        prepare(&req).map(drop)
    }

    fn review_gate_begin(repo: &Repo) -> String {
        let req = Request {
            host: Host {
                process_cwd: &repo.cwd,
                env: &repo.env,
                runner: &RealRunner,
            },
            cwd: &repo.cwd,
            feature: "f",
            dir: DIR,
            target: "main",
            gate: "true",
        };
        match begin_review(&req).expect("modeled") {
            Begin::Begun { nonce, .. } => nonce,
            Begin::Error(message) => panic!("begin failed: {message}"),
        }
    }

    // Divergence: base-advance-neutral
    #[test]
    fn review_gate_runs_after_a_neutral_base_advance() {
        let repo = Repo::new("gate-neutral");
        let nonce = review_gate_begin(&repo);
        assert!(review_gate_ready(&repo, &nonce).is_ok());
        repo.advance_dev("c.txt", "dev\n");
        assert!(review_gate_ready(&repo, &nonce).is_ok());
    }

    #[test]
    fn review_gate_refuses_an_advance_that_touches_the_pr_or_a_lockfile() {
        for (label, path) in [("gate-overlap", "a.txt"), ("gate-lock", "bun.lock")] {
            let repo = Repo::new(label);
            let nonce = review_gate_begin(&repo);
            repo.advance_dev(path, "dev\n");
            assert!(review_gate_ready(&repo, &nonce).is_err(), "{path}");
        }
    }

    #[test]
    fn the_log_is_read_from_the_sentinel_line_like_the_regex() {
        let line = "navori gate full: exit 0 — log .navori/state/gate/full-1.log";
        assert_eq!(
            completed_log(&format!("x\n{line}\nsha")),
            Some(".navori/state/gate/full-1.log")
        );
        assert_eq!(completed_log("navori gate full: exit 0 — log "), None);
        assert_eq!(completed_log(" navori gate full: exit 0 — log a"), None);
        assert_eq!(
            completed_log("navori gate full: exit 0 — log a\rb"),
            Some("a")
        );
    }
}
