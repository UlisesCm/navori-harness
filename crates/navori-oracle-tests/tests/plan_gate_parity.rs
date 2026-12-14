//! `navori_core::plan::gate::evaluate` against the real `evaluatePlanGate` (spec 0059 D33, R56,
//! R57) for the inputs the plan gate port decides differently on purpose: the `matches:` judge,
//! the malformed rejection history, and the divergences the recorded oracle cannot show
//! (`navori-core/tests/plan_gate_ts_parity.rs` replays the 367 recorded TS answers).
#![allow(
    clippy::expect_used,
    clippy::disallowed_methods,
    reason = "test fixtures build checkouts on disk"
)]

mod support;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use navori_core::plan::gate::{Context, Outcome, evaluate};
use serde_json::json;
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const g = await import({:?});",
        cli_module("lib/plan/gate.ts")
    )
}

/// The TS decision (`allow` | `deny`) and its reason, for an implementer spawn.
static NODE: Shared = Shared::new(
    prelude,
    "const r = g.evaluatePlanGate({ cwd: request.cwd, tool_input: { subagent_type: 'implementer', prompt: request.prompt } }, Date.now()); \
     return { decision: r.decision, reason: r.decision === 'deny' ? r.reason : null };",
);

const CONFIG: &str =
    r#"{"name":"gate-demo","engines":["claude"],"preset":"custom","harness":{"planTiers":true}}"#;

fn repo(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("navori-gate-oracle-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create repo");
    let dir = fs::canonicalize(&dir).expect("canonical repo");
    let init = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&dir)
        .status()
        .expect("git init");
    assert!(init.success());
    fs::write(dir.join("navori.config.json"), CONFIG).expect("config");
    fs::write(dir.join("README.md"), "# demo\n").expect("readme");
    dir
}

/// The Rust denial reason, `None` for an allow.
fn rust(root: &Path, prompt: &str) -> Option<String> {
    let payload = json!({
        "cwd": root.to_string_lossy(),
        "tool_input": { "subagent_type": "implementer", "prompt": prompt },
    });
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let ctx = Context {
        process_cwd: root,
        env: &env,
        now_ms: 1.0e12,
        pid: std::process::id(),
    };
    match evaluate(payload.to_string().as_bytes(), false, &ctx).outcome {
        Outcome::Allow => None,
        Outcome::Deny(reason) => Some(reason),
        Outcome::Delegate(why) => panic!("the gate stopped unmodeled: {why}"),
    }
}

fn ts(root: &Path, prompt: &str) -> Result<(bool, Option<String>), String> {
    let answer = NODE.ask(&json!({ "cwd": root.to_string_lossy(), "prompt": prompt }))?;
    Ok((
        answer["decision"] == "deny",
        answer["reason"].as_str().map(str::to_owned),
    ))
}

fn nivel0(pattern: &str) -> String {
    format!("nivel-0: README.md demo | verify: `true` → matches: {pattern}\nfix it")
}

#[test]
fn the_matches_judge_denies_what_js_rejects_and_allows_what_it_proves_valid() -> Result<(), String>
{
    let root = repo("matches");
    for pattern in [
        "/a+/",
        "/ok/i",
        "/^ok \\d{2,3}$/",
        "/(?:a|b)+c?/",
        "/[a-z0-9_-]+/",
        "/a{/",
        "/\\d+(?:\\.\\d+)?/",
    ] {
        let prompt = nivel0(pattern);
        assert!(!ts(&root, &prompt)?.0, "ts allows {pattern}");
        assert_eq!(rust(&root, &prompt), None, "rust allows {pattern}");
    }
    // The old judge let these through (`Some(true)`); JS rejects them and now so does Rust.
    for pattern in [
        "/a**/",
        "/^*/",
        "/$+/",
        "/\\b*/",
        "/^{2}/",
        "/a+*/",
        "/a{2}{3}/",
        "/a*??/",
        "/[a--b]/",
        "/]/u",
        "/\\-/u",
        "/[]a]/u",
        "/(/",
        "/)/",
        "/[/",
        "/a{2,1}/",
    ] {
        let prompt = nivel0(pattern);
        assert!(ts(&root, &prompt)?.0, "ts denies {pattern}");
        assert!(rust(&root, &prompt).is_some(), "rust denies {pattern}");
    }
    // Divergence `plan-gate-matches-uncertain`: JS compiles these, the validator cannot prove it.
    if support::declared("plan-gate-matches-uncertain") {
        for pattern in [
            "/(?=a)b/",
            "/(?<n>a)\\k<n>/",
            "/\\p{L}+/u",
            "/(a)\\1/",
            "/\\cA/",
        ] {
            let prompt = nivel0(pattern);
            assert!(!ts(&root, &prompt)?.0, "ts allows {pattern}");
            assert!(
                rust(&root, &prompt)
                    .is_some_and(|r| r.contains(navori_core::plan::expected::MATCHES_UNCERTAIN)),
                "rust denies {pattern} as uncertain"
            );
        }
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn a_malformed_history_line_is_denied_by_both_with_different_text() -> Result<(), String> {
    let root = repo("history");
    fs::create_dir_all(root.join(".claude/progress")).expect("progress dir");
    fs::write(
        root.join(".claude/progress/workplan_demo.gate.jsonl"),
        "{\"kind\":\"reset\",\"approvedBy\":\"agent\"}\n",
    )
    .expect("history");
    let prompt = "nivel-0: README.md demo | verify: `true` → exit 0\nfix it";
    let (denied, reason) = ts(&root, prompt)?;
    assert!(denied, "ts denies the malformed history");
    // Divergence `plan-gate-history-zod-text`: zod's raw issue dump against Rust's own sentence.
    if support::declared("plan-gate-history-zod-text") {
        assert!(reason.is_some_and(|r| r.starts_with('[')));
        assert!(
            rust(&root, prompt)
                .is_some_and(|r| r.contains("has an entry that is neither a rejection"))
        );
    }
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

/// The divergences that no input of this oracle can show against the pinned TS: each names the
/// Rust test that pins the new behaviour (`scripts/js/rust-oracle/divergences.json`).
#[test]
fn the_remaining_declared_divergences_are_pinned_by_their_rust_tests() {
    // The audit event the TS logs after an allow, a Codex dispatch of an acknowledged escalation,
    // and JSON the shared reader does not model: `navori-cli/tests/plan_gate.rs`.
    assert!(support::declared("plan-gate-dispatch-outcome-retired"));
    assert!(support::declared("plan-gate-codex-escalation-consume"));
    assert!(support::declared("plan-gate-js-json-unmodeled"));
}
