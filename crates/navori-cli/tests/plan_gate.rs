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
        .env("NAVORI_TS_CLI", &ts)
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
