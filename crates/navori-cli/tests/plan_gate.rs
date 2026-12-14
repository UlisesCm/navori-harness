//! `navori plan gate` native (spec 0059 T11): audit is retired, so a session identity in the
//! environment and a session log left in the repo's audit directory change nothing. Each case
//! runs twice, with and without them, and must leave the same exit code, stdout, stderr and
//! dispatch-marker state, without ever reaching the TS CLI (a stub that records its call).

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.0.1","engines":["claude","codex"],"preset":"custom","language":"es","branchBase":"main","gitignoreHarness":"off","commits":"conventional-es","harness":{"planTiers":true},"qualityGate":{"fast":"bun run fast","full":"bun run check"}}"#;
const WORKPLAN: &str = r#"{"feature": "wp-ok", "level": 1, "classification": {"score": 0, "level": 0, "signals": []}, "objective": "o", "acceptance": [{"id": "A1", "description": "d", "command": "bun x", "expected": "exit 0"}], "files": [{"path": "src/a.ts", "new": false}], "progress": {"A1": "pendiente"}}"#;

/// A scratch directory outside every checkout: the gate resolves the repository from the working
/// directory and `repo_from_cwd` names the audit directory after it.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("navori-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

struct Case {
    name: &'static str,
    payload: &'static str,
    /// A level-0 dispatch marker the Codex claim consumes.
    marker: bool,
    exit: i32,
}

struct GateRun {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
    claimed: bool,
    stub_called: bool,
}

fn now_iso() -> Result<String, Box<dyn Error>> {
    let out = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%S.000Z"])
        .output()?;
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// One run of `navori plan gate`; `retired_audit_state` adds a session identity and an old
/// `session-old.log` under the audits root.
fn run(case: &Case, retired_audit_state: bool) -> Result<GateRun, Box<dyn Error>> {
    let dir = scratch(&format!(
        "plan-gate-{}-{retired_audit_state}",
        case.name.replace(' ', "-")
    ))?;
    let repo = dir.join("proj");
    let (home, audits) = (dir.join("home"), dir.join("audits"));
    fs::create_dir_all(repo.join("src"))?;
    fs::create_dir_all(repo.join(".navori/state/handoffs"))?;
    fs::create_dir_all(&home)?;
    fs::create_dir_all(&audits)?;
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()?;
    assert!(git.success(), "git init failed");
    fs::write(repo.join("navori.config.json"), CONFIG)?;
    fs::write(repo.join("src/a.ts"), "")?;
    let handoffs = repo.join(".navori/state/handoffs");
    fs::write(handoffs.join("workplan_wp-ok.json"), WORKPLAN)?;
    let marker = handoffs.join("dispatch_n0.json");
    if case.marker {
        fs::write(
            &marker,
            format!(
                r#"{{"feature": "n0", "opening": "nivel-0: src/a.ts n0 | verify: `bun x` → exit 0", "createdAt": "{}", "sessionId": "s1"}}"#,
                now_iso()?
            ),
        )?;
    }
    if retired_audit_state {
        fs::create_dir_all(audits.join("proj"))?;
        fs::write(audits.join("proj/session-old.log"), "old session\n")?;
    }
    let called = dir.join("ts-called");
    let ts = dir.join("ts.sh");
    install_executable(
        &ts,
        &format!("#!/bin/sh\n: > '{}'\nexit 42\n", called.display()),
        0o755,
    )?;
    let mut command = Command::new(BIN);
    command
        .args(["plan", "gate"])
        .current_dir(&repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if retired_audit_state {
        command.env("CLAUDE_CODE_SESSION_ID", "s1");
    }
    let mut child = command.spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(case.payload.as_bytes())?;
    let out = child.wait_with_output()?;
    let result = GateRun {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).replace(&dir.display().to_string(), "<dir>"),
        claimed: case.marker && !marker.exists(),
        stub_called: called.exists(),
    };
    fs::remove_dir_all(&dir)?;
    Ok(result)
}

#[test]
fn con_identidad_y_log_viejo_decide_nativo_igual_que_sin_log() -> TestResult {
    let cases = [
        Case {
            name: "allow",
            payload: r#"{"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{"subagent_type":"implementer","prompt":"workplan: wp-ok\nresto"}}"#,
            marker: false,
            exit: 0,
        },
        Case {
            name: "deny",
            payload: r#"{"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{"subagent_type":"implementer","prompt":"workplan: missing"}}"#,
            marker: false,
            exit: 2,
        },
        Case {
            name: "codex claim",
            payload: r#"{"hook_event_name":"PreToolUse","tool_name":"spawn_agent","tool_input":{"agent_type":"default","message":"gAAAAAxyz"},"session_id":"s1"}"#,
            marker: true,
            exit: 0,
        },
    ];
    let mut failures = Vec::new();
    for case in &cases {
        let without = run(case, false)?;
        let with = run(case, true)?;
        if with.stub_called
            || without.stub_called
            || with.code != Some(case.exit)
            || with.code != without.code
            || with.stdout != without.stdout
            || with.stderr != without.stderr
            || with.claimed != case.marker
            || with.claimed != without.claimed
            || (case.exit == 2) == with.stderr.is_empty()
        {
            failures.push(format!(
                "{}: exit {:?}/{:?}, stub called {}/{}, claim {}/{}\n  with stderr    {:?}\n  without stderr {:?}",
                case.name,
                with.code,
                without.code,
                with.stub_called,
                without.stub_called,
                with.claimed,
                without.claimed,
                with.stderr,
                without.stderr,
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

// -------------------------------------------------------------------------------------------
// Declared divergences and the Delegate-site ratchet (spec 0059, plan gate port).

/// One `navori plan gate` run over `repo`: its exit code and stderr.
fn gate(
    repo: &std::path::Path,
    payload: &str,
    codex: bool,
) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let home = repo.join("..").join("home");
    fs::create_dir_all(&home)?;
    let mut command = Command::new(BIN);
    command
        .args(["plan", "gate"])
        .current_dir(repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if codex {
        command.env("NAVORI_HOOK_ENGINE", "codex");
    }
    let mut child = command.spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(payload.as_bytes())?;
    let out = child.wait_with_output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn fresh_repo(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = scratch(name)?;
    let repo = dir.join("proj");
    fs::create_dir_all(repo.join(".navori/state/handoffs"))?;
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&repo)
        .status()?;
    assert!(git.success(), "git init failed");
    fs::write(repo.join("navori.config.json"), CONFIG)?;
    fs::canonicalize(&repo).map_err(Into::into)
}

// Divergence: plan-gate-dispatch-outcome-retired
#[test]
fn an_allowed_dispatch_logs_no_audit_event() -> TestResult {
    let repo = fresh_repo("plan-gate-no-outcome")?;
    let audits = repo.join("../audits");
    fs::create_dir_all(&audits)?;
    fs::write(
        repo.join(".navori/state/handoffs/workplan_wp-ok.json"),
        WORKPLAN,
    )?;
    let payload = r#"{"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"Agent","tool_input":{"subagent_type":"implementer","prompt":"workplan: wp-ok\nresto"}}"#;
    let home = repo.join("../home");
    fs::create_dir_all(&home)?;
    let mut child = Command::new(BIN)
        .args(["plan", "gate"])
        .current_dir(&repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .env("CLAUDE_CODE_SESSION_ID", "s1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(payload.as_bytes())?;
    let out = child.wait_with_output()?;
    assert_eq!(out.status.code(), Some(0), "an allowed dispatch exits 0");
    assert_eq!(
        fs::read_dir(&audits)?.count(),
        0,
        "the TS logged a `dispatch-outcome` after an allow; the native gate logs nothing"
    );
    fs::remove_dir_all(repo.join(".."))?;
    Ok(())
}

// Divergence: plan-gate-js-json-unmodeled
#[test]
fn a_payload_json_the_reader_does_not_model_stops_unmodeled() -> TestResult {
    let repo = fresh_repo("plan-gate-js-json")?;
    // A truncated emoji: `JSON.stringify` writes the lone surrogate as `\ud83d`, the TS reads it.
    let payload =
        r#"{"tool_input":{"subagent_type":"implementer","prompt":"workplan: x\n\ud83d"}}"#;
    let (code, stderr) = gate(&repo, payload, false)?;
    assert_eq!(code, Some(2), "fails closed: {stderr}");
    assert!(stderr.contains("plan-gate-unevaluable"), "{stderr}");
    fs::remove_dir_all(repo.join(".."))?;
    Ok(())
}

const LEVEL2: &str = r#"{"feature": "demo", "level": 2, "classification": {"score": 8, "level": 2, "signals": []}, "objective": "o", "acceptance": [{"id": "A1", "description": "d", "command": "bun x", "expected": "exit 0"}], "files": [{"path": "src/a.ts", "new": false}], "solution": {"path": "solution_demo.md", "verdict": "READY"}, "phases": [{"name": "p", "acceptance": ["A1"]}], "risks": [{"risk": "r", "rollback": "b"}], "progress": {"A1": "pendiente"}}"#;

// Divergence: plan-gate-codex-escalation-consume
#[test]
fn an_acknowledged_escalation_on_a_codex_dispatch_stops_unmodeled() -> TestResult {
    let repo = fresh_repo("plan-gate-codex-ack")?;
    let handoffs = repo.join(".navori/state/handoffs");
    fs::write(handoffs.join("workplan_demo.json"), LEVEL2)?;
    let claude = r#"{"tool_input":{"subagent_type":"implementer","prompt":"workplan: demo\ngo"}}"#;
    for round in 1..=2 {
        fs::write(
            handoffs.join("review_demo.md"),
            format!("**Final verdict:** CHANGES_REQUESTED\nround {round}\n"),
        )?;
        let (code, stderr) = gate(&repo, claude, false)?;
        // The second rejection reaches the cap at level 2: only an acknowledgement allows.
        assert_eq!(code, Some(if round == 1 { 0 } else { 2 }), "{stderr}");
    }
    let mut ack = Command::new(BIN);
    ack.args([
        "plan",
        "acknowledge",
        "demo",
        "--opening",
        "workplan: demo",
        "--decision",
        "approved for one attempt",
    ])
    .current_dir(&repo)
    .env_clear()
    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
    .env("HOME", repo.join("../home"));
    let ack = ack.output()?;
    assert!(
        ack.status.success(),
        "{}",
        String::from_utf8_lossy(&ack.stdout)
    );
    // A Codex dispatch: the encrypted message sends the gate to the marker.
    let marker = handoffs.join("dispatch_demo.json");
    fs::write(
        &marker,
        format!(
            r#"{{"feature": "demo", "opening": "workplan: demo", "createdAt": "{}"}}"#,
            now_iso()?
        ),
    )?;
    let codex = r#"{"tool_input":{"agent_type":"implementer","message":"gAAAAAxyz"}}"#;
    let (code, stderr) = gate(&repo, codex, true)?;
    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.contains("plan-gate-unevaluable"), "{stderr}");
    assert!(marker.exists(), "the stop happens before the claim");
    // The same acknowledged state allows on Claude: the TS allows the Codex dispatch too.
    let (code, stderr) = gate(&repo, claude, false)?;
    assert_eq!(code, Some(0), "{stderr}");
    fs::remove_dir_all(repo.join(".."))?;
    Ok(())
}

/// The `delegate("...")` and `Unreadable::Other("...")` sites of `plan/gate.rs`, each with the
/// TS outcome that decides whether the stop is a regression: `denies` (the TS denies too, only
/// the text differs), `race` (an I/O error or a race whose text is a Node message), `internal`
/// (a constant pattern that cannot fail to compile) or `declared:<id>` (the TS allows; the stop is
/// a declared divergence). Adding a `delegate(` site fails this table until it is classified.
const KEPT_SITES: &[(&str, &str)] = &[
    (
        "payload string with a lone surrogate",
        "declared:plan-gate-js-json-unmodeled",
    ),
    ("unreadable plan state", "race"),
    ("plan state changed during read", "race"),
    ("plan state is not UTF-8", "race"),
    (
        "workplan JSON the port cannot model",
        "declared:plan-gate-js-json-unmodeled",
    ),
    (
        "draft string Rust cannot represent",
        "declared:plan-gate-js-json-unmodeled",
    ),
    ("state artifact lstat failed", "race"),
    ("checkout refused", "race"),
    ("state directory refused", "denies"),
    ("unreadable receipt", "race"),
    ("unreadable dispatch directory", "race"),
    ("non-UTF-8 dispatch name", "race"),
    (
        "dispatch JSON outside the ported model",
        "declared:plan-gate-js-json-unmodeled",
    ),
    ("dispatch outside the ported schema", "denies"),
    ("dispatch vanished", "race"),
    ("dispatch rename failed", "race"),
    ("rejection history the port does not model", "denies"),
    ("escalation acknowledgement", "internal"),
    ("expected clause the port cannot parse", "internal"),
    ("classify rules failed to compile", "internal"),
    ("workplan vanished", "race"),
    ("workplan JSON error message", "denies"),
    (
        "workplan check output the port cannot model",
        "declared:plan-gate-js-json-unmodeled",
    ),
    (
        "specsDir with a lone surrogate",
        "declared:plan-gate-js-json-unmodeled",
    ),
    ("specsDir of another type", "internal"),
    ("spec name pattern failed to compile", "internal"),
    ("tasks patterns failed to compile", "internal"),
    ("config outside the ported model", "denies"),
    ("config warnings print once per read", "denies"),
    ("config JSON error message", "denies"),
    ("gate patterns failed to compile", "internal"),
    ("stdin is not UTF-8", "declared:plan-gate-js-json-unmodeled"),
    (
        "payload is not JSON the port models",
        "declared:plan-gate-js-json-unmodeled",
    ),
    ("unreadable config", "race"),
    (
        "escalation acknowledgement of a Codex dispatch",
        "declared:plan-gate-codex-escalation-consume",
    ),
    (
        "escalation consumption the port does not model",
        "declared:plan-gate-codex-escalation-consume",
    ),
];

#[test]
fn the_kept_delegate_sites_are_exactly_the_classified_ones() {
    let source = include_str!("../../navori-core/src/plan/gate.rs");
    // Only the code above the unit tests.
    let code = source.split("#[cfg(test)]").next().unwrap_or_default();
    let mut found: Vec<String> = Vec::new();
    for marker in ["delegate(\"", "Unreadable::Other(\""] {
        for part in code.split(marker).skip(1) {
            if let Some(why) = part.split('"').next() {
                found.push(why.to_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    let mut listed: Vec<String> = KEPT_SITES
        .iter()
        .map(|(why, _)| (*why).to_owned())
        .collect();
    listed.sort();
    assert_eq!(
        found, listed,
        "a Delegate site was added or removed: classify it in KEPT_SITES with its TS outcome"
    );
    let ids: &str = include_str!("../../../scripts/js/rust-oracle/divergences.json");
    for (_, outcome) in KEPT_SITES {
        assert!(
            ["denies", "race", "internal"].contains(outcome)
                || outcome
                    .strip_prefix("declared:")
                    .is_some_and(|id| ids.contains(&format!("\"id\": \"{id}\""))),
            "{outcome}"
        );
    }
}
