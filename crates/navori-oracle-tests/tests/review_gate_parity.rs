//! `navori_core::handoff::review_gate::run_review_gate` against the real `runReviewGate` and
//! `gate.ts` (spec 0070 T2): the same scenario run by the TS and by Rust on the same checkout,
//! with the review and gate state restored in between, must give the same output, exit code,
//! reservation and `review_<feature>.<nonce>.gate.json` bytes. A run recorded by one side must
//! correlate when the other side seals and verifies the review (R2).
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use navori_core::handoff::review::parse_sidecar;
use navori_core::handoff::review_edit_binding::Host;
use navori_core::handoff::review_evidence::{SealedCheck, check_sealed_evidence};
use navori_core::handoff::review_gate::{ReviewGate, Reviewed, run_review_gate};
use navori_core::handoff::review_produce::{Request, begin_review, seal_review};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use navori_core::state_files::resolve_state_root;
use regex::Regex;
use serde_json::{Value, json};
use support::{Shared, cli_module};

const DIR: &str = ".navori/state/handoffs";
const FEATURE: &str = "feat";
const OK: &str = "bun run ok";
const USAGE: &str = "navori gate: review correlation requires full --review-feature <feature> --review-nonce <nonce> --target <branch>\n";

fn prelude() -> String {
    format!(
        "const v = await import({:?}); const g = await import({:?}); const sc = await import({:?}); \
         const s = await import({:?}); const fs = await import('node:fs');",
        cli_module("lib/handoff/review-evidence.ts"),
        cli_module("commands/gate.ts"),
        cli_module("lib/handoff/review-schema.ts"),
        cli_module("lib/primitives/state-root.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "for (const [k, val] of Object.entries(request.env)) { if (val === null) delete process.env[k]; else process.env[k] = val; } \
     process.chdir(request.tree); \
     const o = { cwd: request.tree, feature: request.feature, dir: '.navori/state/handoffs', target: request.target, gate: request.gate }; \
     if (request.op === 'begin') return v.beginReview(o); \
     if (request.op === 'seal') return v.sealReview({ ...o, nonce: request.nonce }); \
     if (request.op === 'run') return await v.runReviewGate({ cwd: request.tree, feature: request.feature, nonce: request.nonce, target: request.target, dir: undefined, gate: request.gate }); \
     if (request.op === 'check') { \
       const root = s.resolveStateRoot(o); \
       const p = sc.ReviewSidecarSchema.safeParse(JSON.parse(fs.readFileSync(root.path + '/review_' + request.feature + '.json', 'utf8'))); \
       if (!p.success) return { sealed: 'invalid-sidecar' }; \
       return { sealed: v.checkSealedEvidence(root, p.data).status, correlation: v.correlateReview(root, p.data, o).correlation }; } \
     let out = '', err = ''; const w = process.stdout.write, e = process.stderr.write; \
     process.stdout.write = (c) => { out += String(c); return true; }; \
     process.stderr.write = (c) => { err += String(c); return true; }; \
     process.exitCode = undefined; \
     try { await g.gateCommand.run({ args: request.args }); } finally { process.stdout.write = w; process.stderr.write = e; } \
     const code = process.exitCode ?? 0; process.exitCode = undefined; \
     return { stdout: out, stderr: err, code };",
);

struct Tree {
    base: PathBuf,
    repo: PathBuf,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

impl Tree {
    fn text(&self) -> String {
        self.repo.to_string_lossy().into_owned()
    }

    fn handoffs(&self) -> PathBuf {
        self.repo.join(DIR)
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
}

const PACKAGE: &str =
    r#"{"scripts":{"ok":"echo hello","bad":"exit 3","mutate":"echo x >> a.txt"}}"#;

fn config(full: &str) -> String {
    json!({
        "name": "review-gate-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun",
        "qualityGate": { "fast": OK, "full": full },
    })
    .to_string()
}

/// A committed checkout on `feat` whose full gate is `full`.
fn checkout(full: &str) -> Tree {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("navori-reviewgate-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).expect("mkdir");
    let base = fs::canonicalize(&base).expect("canonical");
    let repo = base.join("repo");
    fs::create_dir_all(&repo).expect("mkdir");
    fs::write(repo.join("a.txt"), "a\n").expect("write");
    fs::write(repo.join("package.json"), PACKAGE).expect("write");
    fs::write(repo.join("bun.lock"), "lock\n").expect("write");
    fs::write(repo.join("navori.config.json"), config(full)).expect("write");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "x"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["checkout", "-q", "-b", "feat"]);
    fs::create_dir_all(repo.join(DIR)).expect("mkdir");
    Tree { base, repo }
}

fn env_ts() -> Value {
    json!({ "CODEX_THREAD_ID": null, "CODEX_HOME": null, "CLAUDE_CODE_SESSION_ID": null })
}

fn env_rust() -> Vec<(OsString, OsString)> {
    process_env()
        .into_iter()
        .filter(|(k, _)| {
            !matches!(
                k.to_str(),
                Some("CODEX_THREAD_ID" | "CODEX_HOME" | "CLAUDE_CODE_SESSION_ID")
            )
        })
        .collect()
}

fn ts(t: &Tree, op: &str, full: &str, extra: Value) -> Value {
    let mut request = json!({ "op": op, "tree": t.text(), "feature": FEATURE, "gate": full,
        "target": "main", "env": env_ts() });
    if let (Some(map), Some(more)) = (request.as_object_mut(), extra.as_object()) {
        map.extend(more.clone());
    }
    NODE.ask(&request).expect("TS answers")
}

fn begin_ts(t: &Tree, full: &str) -> String {
    let reply = ts(t, "begin", full, json!({}));
    assert_eq!(reply["status"], "begun", "{reply}");
    reply["nonce"].as_str().expect("nonce").to_owned()
}

fn rust_request<'a>(
    tree: &'a str,
    env: &'a [(OsString, OsString)],
    root: &'a navori_core::state_files::StateRoot,
    full: &'a str,
) -> Request<'a> {
    Request {
        host: Host {
            process_cwd: tree,
            env,
            runner: &RealRunner,
        },
        cwd: &root.cwd,
        feature: FEATURE,
        dir: &root.dir,
        target: "main",
        gate: full,
    }
}

fn begin_rust(t: &Tree, full: &str) -> String {
    let tree = t.text();
    let env = env_rust();
    let root = resolve_state_root(&tree, &tree, FEATURE, Some(DIR)).expect("root");
    let begun = begin_review(&rust_request(&tree, &env, &root, full)).expect("native");
    match begun {
        navori_core::handoff::review_produce::Begin::Begun { nonce, .. } => nonce,
        other => panic!("{other:?}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Ran {
    stdout: String,
    stderr: String,
    code: i64,
}

fn run_ts(t: &Tree, full: &str, nonce: &str, target: &str) -> Ran {
    let reply = ts(t, "run", full, json!({ "nonce": nonce, "target": target }));
    Ran {
        stdout: reply["stdout"].as_str().unwrap_or_default().to_owned(),
        stderr: reply["stderr"].as_str().unwrap_or_default().to_owned(),
        code: reply["exitCode"].as_i64().unwrap_or(-1),
    }
}

/// `None` when Rust hands the invocation to the TS.
fn run_rust(t: &Tree, full: &str, nonce: &str, target: &str) -> Option<Ran> {
    let tree = t.text();
    let env = env_rust();
    let reviewed = run_review_gate(&ReviewGate {
        host: Host {
            process_cwd: &tree,
            env: &env,
            runner: &RealRunner,
        },
        cwd: &tree,
        feature: FEATURE,
        nonce,
        target,
        dir: None,
        gate: full,
        now_millis: None,
    });
    match reviewed {
        Reviewed::Delegate => None,
        Reviewed::Done(done) => {
            assert!(done.warnings.is_empty(), "{:?}", done.warnings);
            Some(Ran {
                stdout: done.stdout,
                stderr: done.stderr,
                code: i64::from(done.exit_code),
            })
        }
    }
}

type Files = BTreeMap<String, String>;

fn files(t: &Tree) -> Files {
    let mut out = Files::new();
    if let Ok(entries) = fs::read_dir(t.handoffs()) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Ok(text) = fs::read_to_string(entry.path()) {
                out.insert(name, text);
            }
        }
    }
    out
}

fn gate_logs(t: &Tree) -> usize {
    fs::read_dir(t.repo.join(".navori/state/gate")).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .count()
    })
}

/// Puts the review state, the gate state and the working tree back.
fn reset(t: &Tree, before: &Files, a_txt: &str) {
    let now = files(t);
    for name in now.keys().filter(|n| !before.contains_key(*n)) {
        let _ = fs::remove_file(t.handoffs().join(name));
    }
    for (name, text) in before {
        if now.get(name) != Some(text) {
            fs::write(t.handoffs().join(name), text).expect("restore");
        }
    }
    let _ = fs::remove_dir_all(t.repo.join(".navori/state/gate"));
    fs::write(t.repo.join("a.txt"), a_txt).expect("restore");
}

fn normalize(text: &str, nonce: &str) -> String {
    let text = text.replace(nonce, "<nonce>");
    let stamps = Regex::new(r#"("(?:startedAt|finishedAt|sealedAt)":\s*)"[^"]*""#).expect("regex");
    let pid = Regex::new(r#""executorPid":\d+"#).expect("regex");
    let log = Regex::new(r"full-\d{8}T\d{9}Z").expect("regex");
    let text = stamps.replace_all(&text, r#"$1"<ts>""#).into_owned();
    let text = pid.replace_all(&text, r#""executorPid":0"#).into_owned();
    log.replace_all(&text, "full-<ts>").into_owned()
}

fn normalize_all(ran: &Ran, files: &Files, nonce: &str) -> (Ran, Files) {
    (
        Ran {
            stdout: normalize(&ran.stdout, nonce),
            stderr: normalize(&ran.stderr, nonce),
            code: ran.code,
        },
        files
            .iter()
            .map(|(k, v)| (normalize(k, nonce), normalize(v, nonce)))
            .collect(),
    )
}

/// Runs the gate for `nonce` on the TS and on Rust from the same state and asserts the same
/// output, exit code and review files; returns the TS answer and the files it left.
fn same_run(t: &Tree, full: &str, nonce: &str, target: &str) -> (Ran, Files) {
    let before = files(t);
    let a_txt = fs::read_to_string(t.repo.join("a.txt")).expect("read");
    let ts_ran = run_ts(t, full, nonce, target);
    let ts_files = files(t);
    let ts_logs = gate_logs(t);
    reset(t, &before, &a_txt);
    let rust = run_rust(t, full, nonce, target).expect("Rust answers natively");
    let rust_files = files(t);
    let rust_logs = gate_logs(t);
    reset(t, &before, &a_txt);
    let (ts_n, ts_f) = normalize_all(&ts_ran, &ts_files, nonce);
    let (rust_n, rust_f) = normalize_all(&rust, &rust_files, nonce);
    assert_eq!(ts_n, rust_n, "output and exit code");
    assert_eq!(ts_f, rust_f, "review files");
    assert_eq!(ts_logs, rust_logs, "gate logs");
    (ts_ran, ts_files)
}

const UNSEEN: &str = "01234567-89ab-4def-8123-456789abcdef";

#[test]
fn a_green_run_records_the_same_run() {
    let t = checkout(OK);
    let nonce = begin_ts(&t, OK);
    let (ran, files) = same_run(&t, OK, &nonce, "main");
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(
        ran.stdout.starts_with("navori gate full: exit 0 — log "),
        "{ran:?}"
    );
    let record = files
        .get(&format!("review_feat.{nonce}.gate.json"))
        .expect("gate run");
    assert!(
        record.starts_with(&format!(
            "{{\"v\":1,\"feature\":\"feat\",\"nonce\":\"{nonce}\",\"cwd\":\"{}\",\"target\":\"main\",\"fingerprint\":\"",
            t.text()
        )),
        "{record}"
    );
    assert!(
        record.contains("\"exitCode\":0,\"log\":\".navori/state/gate/full-"),
        "{record}"
    );
    assert!(record.ends_with("\"}\n"), "{record}");
    assert!(!record.contains("executorSession"), "{record}");
}

#[test]
fn the_session_of_the_runner_is_recorded_like_the_ts() {
    let t = checkout(OK);
    let nonce = begin_ts(&t, OK);
    // `CODEX_THREAD_ID || CLAUDE_CODE_SESSION_ID`: both sides read the same environment.
    let before = files(&t);
    let reply = NODE
        .ask(&json!({ "op": "run", "tree": t.text(), "feature": FEATURE, "gate": OK, "target": "main",
            "nonce": nonce, "env": { "CODEX_THREAD_ID": "", "CODEX_HOME": null, "CLAUDE_CODE_SESSION_ID": "claude-7" } }))
        .expect("TS");
    assert_eq!(reply["exitCode"], 0, "{reply}");
    let record = files(&t)
        .remove(&format!("review_feat.{nonce}.gate.json"))
        .expect("record");
    assert!(
        record.contains("\"executorSession\":\"claude-7\""),
        "{record}"
    );
    reset(&t, &before, "a\n");
    let mut env = env_rust();
    env.push(("CLAUDE_CODE_SESSION_ID".into(), "claude-7".into()));
    env.push(("CODEX_THREAD_ID".into(), "".into()));
    let tree = t.text();
    let reviewed = run_review_gate(&ReviewGate {
        host: Host {
            process_cwd: &tree,
            env: &env,
            runner: &RealRunner,
        },
        cwd: &tree,
        feature: FEATURE,
        nonce: &nonce,
        target: "main",
        dir: None,
        gate: OK,
        now_millis: None,
    });
    assert!(
        matches!(reviewed, Reviewed::Done(ref d) if d.exit_code == 0),
        "{reviewed:?}"
    );
    let rust_record = files(&t)
        .remove(&format!("review_feat.{nonce}.gate.json"))
        .expect("record");
    assert_eq!(normalize(&record, &nonce), normalize(&rust_record, &nonce));
}

#[test]
fn the_gate_refuses_like_the_ts_before_it_runs() {
    let t = checkout(OK);
    let (ran, _) = same_run(&t, OK, "not-a-uuid", "main");
    assert_eq!(
        ran.stderr,
        "navori gate full: invalid review nonce\n".trim_end_matches('\n')
    );
    assert_eq!(ran.code, 2);
    let (ran, _) = same_run(&t, OK, UNSEEN, "main");
    assert!(
        ran.stderr
            .ends_with("review begin stamp is missing, invalid or for another target"),
        "{ran:?}"
    );
    let nonce = begin_ts(&t, OK);
    let (ran, _) = same_run(&t, OK, &nonce, "dev");
    assert!(ran.stderr.ends_with("for another target"), "{ran:?}");
    // A gate command that is not the stamped one: the gate hash changed.
    let (ran, _) = same_run(&t, "bun run ok2", &nonce, "main");
    assert!(
        ran.stderr
            .ends_with("review content, base, inputs or gate changed since begin"),
        "{ran:?}"
    );
    // The content changed after begin.
    fs::write(t.repo.join("a.txt"), "changed\n").expect("edit");
    let (ran, files) = same_run(&t, OK, &nonce, "main");
    assert!(
        ran.stderr
            .ends_with("review content, base, inputs or gate changed since begin"),
        "{ran:?}"
    );
    assert!(
        !files.keys().any(|k| k.ends_with(".gate.json")),
        "{files:?}"
    );
}

#[test]
fn a_sealed_review_and_a_second_run_are_refused_like_the_ts() {
    let t = checkout(OK);
    let nonce = begin_ts(&t, OK);
    // A second attempt finds the reservation (here the whole record) of the first.
    let first = run_ts(&t, OK, &nonce, "main");
    assert_eq!(first.code, 0, "{first:?}");
    // The first run's log is not part of what the next two runs compare.
    let _ = fs::remove_dir_all(t.repo.join(".navori/state/gate"));
    let (ran, _) = same_run(&t, OK, &nonce, "main");
    assert!(
        ran.stderr.contains("EEXIST: file already exists, open '"),
        "{ran:?}"
    );
    // Sealed: begin a new review, seal it, and the run for its nonce is refused.
    let sealed = begin_ts(&t, OK);
    fs::write(
        t.handoffs().join("review_feat.json"),
        json!({ "feature": FEATURE, "verdict": "CHANGES_REQUESTED", "findings": [] }).to_string(),
    )
    .expect("sidecar");
    let reply = ts(&t, "seal", OK, json!({ "nonce": sealed }));
    assert_eq!(reply["status"], "validated", "{reply}");
    let (ran, _) = same_run(&t, OK, &sealed, "main");
    assert!(
        ran.stderr
            .ends_with("review is already sealed; begin a new review"),
        "{ran:?}"
    );
}

#[test]
fn a_red_gate_leaves_its_reservation_and_the_ts_judges_the_seal() {
    let t = checkout("bun run bad");
    let nonce = begin_ts(&t, "bun run bad");
    let (ran, left) = same_run(&t, "bun run bad", &nonce, "main");
    assert_eq!(ran.code, 3, "{ran:?}");
    assert_eq!(
        left.get(&format!("review_feat.{nonce}.gate.json"))
            .map(String::as_str),
        Some(""),
        "{left:?}"
    );
    // Leave the reservation (the TS side) and ask both sides to seal an APPROVED review.
    assert_eq!(run_ts(&t, "bun run bad", &nonce, "main").code, 3);
    fs::write(
        t.handoffs().join("review_feat.json"),
        json!({ "feature": FEATURE, "verdict": "APPROVED", "findings": [] }).to_string(),
    )
    .expect("sidecar");
    let before = files(&t);
    let reply = ts(&t, "seal", "bun run bad", json!({ "nonce": nonce }));
    assert_eq!(reply["status"], "error", "{reply}");
    assert_eq!(files(&t), before, "a refused seal writes nothing");
    let tree = t.text();
    let env = env_rust();
    let root = resolve_state_root(&tree, &tree, FEATURE, Some(DIR)).expect("root");
    let request = rust_request(&tree, &env, &root, "bun run bad");
    assert!(
        seal_review(&request, &nonce).is_err(),
        "the TS answers a reservation"
    );
    assert_eq!(files(&t), before);
}

#[test]
fn an_edit_during_the_gate_is_refused_like_the_ts() {
    let t = checkout("bun run mutate");
    let nonce = begin_ts(&t, "bun run mutate");
    let (ran, files) = same_run(&t, "bun run mutate", &nonce, "main");
    assert_eq!(ran.code, 2, "{ran:?}");
    assert!(
        ran.stderr
            .ends_with("review content changed during the gate"),
        "{ran:?}"
    );
    assert_eq!(
        files
            .get(&format!("review_feat.{nonce}.gate.json"))
            .map(String::as_str),
        Some(""),
        "{files:?}"
    );
}

/// What each side says of the sidecar the other sealed.
fn verify(t: &Tree) -> (Value, String) {
    let reply = ts(t, "check", OK, json!({}));
    let tree = t.text();
    let root = resolve_state_root(&tree, &tree, FEATURE, Some(DIR)).expect("root");
    let raw = fs::read_to_string(t.handoffs().join("review_feat.json")).expect("sidecar");
    let sidecar = navori_core::js_json::parse(&raw)
        .as_ref()
        .and_then(parse_sidecar)
        .expect("sidecar parses");
    let status = match check_sealed_evidence(&root, &sidecar, &process_env()).expect("modeled") {
        SealedCheck::Failed(status) | SealedCheck::Verified(status, ..) => status.to_owned(),
    };
    (reply, status)
}

#[test]
fn a_run_recorded_by_one_side_correlates_when_the_other_seals_and_verifies() {
    for (begin_rust, run_rust_side, seal_rust) in [
        (false, true, false),
        (true, false, true),
        (true, true, true),
        (false, false, true),
    ] {
        let t = checkout(OK);
        let nonce = if begin_rust {
            begin_rust_nonce(&t)
        } else {
            begin_ts(&t, OK)
        };
        let ran = if run_rust_side {
            run_rust(&t, OK, &nonce, "main").expect("native")
        } else {
            run_ts(&t, OK, &nonce, "main")
        };
        assert_eq!(ran.code, 0, "{ran:?}");
        fs::write(
            t.handoffs().join("review_feat.json"),
            json!({ "feature": FEATURE, "verdict": "APPROVED", "findings": [] }).to_string(),
        )
        .expect("sidecar");
        if seal_rust {
            let tree = t.text();
            let env = env_rust();
            let root = resolve_state_root(&tree, &tree, FEATURE, Some(DIR)).expect("root");
            let sealed =
                seal_review(&rust_request(&tree, &env, &root, OK), &nonce).expect("native");
            assert!(
                matches!(
                    sealed,
                    navori_core::handoff::review_produce::Seal::Validated(_)
                ),
                "{sealed:?}"
            );
        } else {
            let reply = ts(&t, "seal", OK, json!({ "nonce": nonce }));
            assert_eq!(reply["status"], "validated", "{reply}");
        }
        let sidecar: Value = serde_json::from_str(
            &fs::read_to_string(t.handoffs().join("review_feat.json")).expect("sidecar"),
        )
        .expect("json");
        assert!(
            sidecar["evidence"]["gateRun"]
                .as_str()
                .is_some_and(|d| d.len() == 64),
            "gateRun is embedded ({begin_rust}/{run_rust_side}/{seal_rust}): {sidecar}"
        );
        let (ts_check, rust_status) = verify(&t);
        assert_eq!(ts_check["sealed"], "sealed", "{ts_check}");
        assert_eq!(ts_check["correlation"], "correlated", "{ts_check}");
        assert_eq!(rust_status, "sealed");
    }
}

fn begin_rust_nonce(t: &Tree) -> String {
    begin_rust(t, OK)
}

// ---------------------------------------------------------------------------------------------
// gate.ts: the argv refusals

fn gate_cli(t: &Tree, kind: &str, extra: Value) -> Value {
    let mut args = json!({ "kind": kind, "cwd": t.text() });
    if let (Some(map), Some(more)) = (args.as_object_mut(), extra.as_object()) {
        map.extend(more.clone());
    }
    NODE.ask(
        &json!({ "op": "cli", "tree": t.text(), "feature": FEATURE, "gate": OK, "target": "main",
        "env": env_ts(), "args": args }),
    )
    .expect("TS gate")
}

#[test]
fn the_review_flags_are_refused_like_the_ts() {
    let t = checkout(OK);
    let usage = |reply: &Value| {
        assert_eq!(reply["stderr"], USAGE, "{reply}");
        assert_eq!(reply["code"], 2, "{reply}");
    };
    // Any one of the flags opens the review path, which wants a full gate and all three.
    usage(&gate_cli(&t, "full", json!({ "review-feature": "feat" })));
    usage(&gate_cli(&t, "full", json!({ "target": "main" })));
    usage(&gate_cli(
        &t,
        "full",
        json!({ "dir": ".navori/state/handoffs" }),
    ));
    usage(&gate_cli(
        &t,
        "fast",
        json!({ "review-feature": "feat", "review-nonce": UNSEEN, "target": "main" }),
    ));
    usage(&gate_cli(
        &t,
        "full",
        json!({ "review-feature": "feat", "review-nonce": UNSEEN, "target": "main", "index": true }),
    ));
    usage(&gate_cli(
        &t,
        "full",
        json!({ "review-feature": "feat", "review-nonce": UNSEEN, "target": "main", "clean": true }),
    ));
    // A feature that is not a slug is thrown by `resolveStateRoot` and printed by the command.
    let reply = gate_cli(
        &t,
        "full",
        json!({ "review-feature": "Bad", "review-nonce": UNSEEN, "target": "main" }),
    );
    assert_eq!(
        reply["stderr"], "navori gate: invalid feature slug: \"Bad\"\n",
        "{reply}"
    );
    assert_eq!(reply["code"], 2);
    // `--force` is ignored: the run refuses for the missing stamp, not for the flag.
    let reply = gate_cli(
        &t,
        "full",
        json!({ "review-feature": "feat", "review-nonce": UNSEEN, "target": "main", "force": true }),
    );
    assert_eq!(
        reply["stderr"],
        "navori gate full: review begin stamp is missing, invalid or for another target\n",
        "{reply}"
    );
}
