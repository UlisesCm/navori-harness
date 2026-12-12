//! `receipt review begin|seal|preflight` (spec 0070 T3) against the real `receipt.ts`: the same
//! scenario run by the TS command and by `navori_core::handoff::review_produce` /
//! `review_edit_binding` on the same checkout, with the review state restored in between, must
//! print the same text and `--json`, exit with the same code and leave the same stamp, edit-binding
//! index and sealed sidecar bytes (nonce, timestamps and seal normalized). A review begun by one
//! side must be sealed and verified by the other (R2).
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use navori_core::handoff::review::parse_sidecar;
use navori_core::handoff::review_edit_binding::{Host, preflight_review_edits};
use navori_core::handoff::review_evidence::{
    EvidenceOptions, SealedCheck, check_sealed_evidence, correlate_review,
};
use navori_core::handoff::review_produce::{
    Request, begin_review, render_begin, render_preflight, render_resolve_error, render_seal,
    seal_review,
};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use navori_core::state_files::{Refusal, resolve_state_root};
use regex::Regex;
use serde_json::{Value, json};
use support::{Shared, cli_module};

const DIR: &str = ".navori/state/handoffs";
const GATE: &str = "bun run ok";
const FEATURE: &str = "feat";
const PRODUCER: &str = "0123abcd-0000-4000-8000-00000000aaaa";
const REVIEWER: &str = "0123abcd-0000-4000-8000-00000000dddd";
const ROOT: &str = "0123abcd-0000-4000-8000-00000000bbbb";
const PARENT: &str = "0123abcd-0000-4000-8000-00000000cccc";

fn prelude() -> String {
    format!(
        "const r = await import({:?}); const v = await import({:?}); const a = await import({:?}); \
         const sc = await import({:?}); const s = await import({:?}); const fs = await import('node:fs');",
        cli_module("commands/receipt.ts"),
        cli_module("lib/handoff/review-evidence.ts"),
        cli_module("lib/handoff/actor-provenance.ts"),
        cli_module("lib/handoff/review-schema.ts"),
        cli_module("lib/primitives/state-root.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "for (const [k, val] of Object.entries(request.env)) { if (val === null) delete process.env[k]; else process.env[k] = val; } \
     process.chdir(request.at); \
     const o = { cwd: request.tree, feature: request.feature, dir: '.navori/state/handoffs', target: 'main', gate: request.gate }; \
     if (request.op === 'attest') return a.attestHandoff({ cwd: request.tree, feature: request.feature, target: 'main', dir: o.dir }); \
     if (request.op === 'check') { \
       const root = s.resolveStateRoot(o); \
       const p = sc.ReviewSidecarSchema.safeParse(JSON.parse(fs.readFileSync(root.path + '/review_' + request.feature + '.json', 'utf8'))); \
       if (!p.success) return { sealed: 'invalid-sidecar' }; \
       return { sealed: v.checkSealedEvidence(root, p.data).status, correlation: v.correlateReview(root, p.data, o).correlation }; } \
     const sub = r.receiptCommand.subCommands.review.subCommands[request.sub]; \
     let out = '', err = ''; const w = process.stdout.write, e = process.stderr.write; \
     process.stdout.write = (c) => { out += String(c); return true; }; \
     process.stderr.write = (c) => { err += String(c); return true; }; \
     process.exitCode = undefined; \
     try { await sub.run({ args: request.args }); } finally { process.stdout.write = w; process.stderr.write = e; } \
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

fn config() -> String {
    json!({
        "name": "review-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun",
        "qualityGate": { "fast": GATE, "full": GATE },
    })
    .to_string()
}

/// A committed checkout on `feat` (with a local `origin/main`) and an empty handoffs directory.
fn checkout() -> Tree {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("navori-produce-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("repo/src")).expect("mkdir");
    let base = fs::canonicalize(&base).expect("canonical");
    let repo = base.join("repo");
    fs::write(repo.join("a.txt"), "a\n").expect("write");
    fs::write(repo.join("src/a.ts"), "a").expect("write");
    fs::write(repo.join("bun.lock"), "lock\n").expect("write");
    fs::write(repo.join("navori.config.json"), config()).expect("write");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "x"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&repo, &["checkout", "-q", "-b", "feat"]);
    fs::create_dir_all(repo.join(DIR)).expect("mkdir");
    Tree { base, repo }
}

/// Who runs: no native context, or a Codex thread.
#[derive(Clone)]
struct Who {
    thread: Option<&'static str>,
    home: Option<PathBuf>,
}

impl Who {
    fn plain() -> Self {
        Self {
            thread: None,
            home: None,
        }
    }

    fn codex(thread: &'static str, t: &Tree) -> Self {
        Self {
            thread: Some(thread),
            home: Some(t.base.join("codex")),
        }
    }

    fn ts_env(&self, path: Option<&str>) -> Value {
        json!({
            "CODEX_THREAD_ID": self.thread, "CODEX_HOME": self.home,
            "PATH": path.map_or_else(|| std::env::var("PATH").unwrap_or_default(), str::to_owned),
        })
    }

    fn rust_env(&self, path: Option<&str>) -> Vec<(OsString, OsString)> {
        let mut env: Vec<_> = process_env()
            .into_iter()
            .filter(|(k, _)| k != "CODEX_THREAD_ID" && k != "CODEX_HOME")
            .filter(|(k, _)| path.is_none() || k != "PATH")
            .collect();
        if let Some(thread) = self.thread {
            env.push(("CODEX_THREAD_ID".into(), thread.into()));
        }
        if let Some(home) = &self.home {
            env.push(("CODEX_HOME".into(), home.into()));
        }
        if let Some(path) = path {
            env.push(("PATH".into(), path.into()));
        }
        env
    }
}

/// The options of one `receipt review <sub>` call.
#[derive(Clone, Default)]
struct Args {
    feature: Option<&'static str>,
    dir: Option<&'static str>,
    cwd: Option<String>,
    nonce: Option<String>,
    host_cwd: Option<String>,
    /// Directory (relative to the checkout) the process runs in.
    at: Option<&'static str>,
    /// Replaces `PATH` for both sides.
    path: Option<String>,
    json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    stdout: String,
    code: i64,
}

fn ts_cli(t: &Tree, who: &Who, sub: &str, a: &Args) -> Reply {
    let tree = t.text();
    let at = a.at.map_or_else(|| tree.clone(), |d| format!("{tree}/{d}"));
    // An absent option is `undefined` for citty, not `null`.
    let mut cli = json!({ "feature": a.feature.unwrap_or(FEATURE), "dir": a.dir, "cwd": a.cwd,
        "nonce": a.nonce, "host-cwd": a.host_cwd, "json": a.json });
    if let Some(map) = cli.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    let reply = NODE
        .ask(&json!({
            "op": "cli", "sub": sub, "tree": tree, "at": at, "feature": a.feature.unwrap_or(FEATURE),
            "gate": GATE, "env": who.ts_env(a.path.as_deref()), "args": cli,
        }))
        .expect("TS receipt review");
    assert_eq!(reply["stderr"], "", "{reply}");
    Reply {
        stdout: reply["stdout"].as_str().unwrap_or_default().to_owned(),
        code: reply["code"].as_i64().unwrap_or(-1),
    }
}

/// `Err(())` when Rust hands the invocation to the TS.
fn rust_cli(t: &Tree, who: &Who, sub: &str, a: &Args) -> Result<Reply, &'static str> {
    let tree = t.text();
    let process_cwd = a.at.map_or_else(|| tree.clone(), |d| format!("{tree}/{d}"));
    let env = who.rust_env(a.path.as_deref());
    let host = Host {
        process_cwd: &process_cwd,
        env: &env,
        runner: &RealRunner,
    };
    let feature = a.feature.unwrap_or(FEATURE);
    let cwd = a.cwd.as_deref().unwrap_or(&process_cwd);
    let rendered = if sub == "preflight" {
        let host_cwd = a.host_cwd.as_deref().unwrap_or_default();
        let result =
            preflight_review_edits(&host, cwd, feature, host_cwd).map_err(|_| "delegated")?;
        render_preflight(&result, a.json)
    } else {
        let root = match resolve_state_root(cwd, &process_cwd, feature, a.dir) {
            Ok(root) => root,
            Err(Refusal::Message(message)) => {
                let r = render_resolve_error(&message, a.json);
                return Ok(Reply {
                    stdout: r.stdout,
                    code: i64::from(r.code),
                });
            }
            Err(Refusal::Unmodeled) => return Err("delegated"),
        };
        let request = Request {
            host,
            cwd: &root.cwd,
            feature,
            dir: &root.dir,
            target: "main",
            gate: GATE,
        };
        if sub == "seal" {
            let nonce = a.nonce.as_deref().unwrap_or_default();
            render_seal(
                &seal_review(&request, nonce).map_err(|_| "delegated")?,
                a.json,
            )
        } else {
            render_begin(&begin_review(&request).map_err(|_| "delegated")?, a.json)
        }
    };
    Ok(Reply {
        stdout: rendered.stdout,
        code: i64::from(rendered.code),
    })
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

/// Puts the handoffs directory back to `before`.
fn reset(t: &Tree, before: &Files) {
    let now = files(t);
    for name in now.keys().filter(|n| !before.contains_key(*n)) {
        let _ = fs::remove_file(t.handoffs().join(name));
    }
    for (name, text) in before {
        if now.get(name) != Some(text) {
            fs::write(t.handoffs().join(name), text).expect("restore");
        }
    }
}

/// Nonces, timestamps and the seal differ by run; everything else must be byte-equal.
fn normalize(text: &str) -> String {
    let uuid = Regex::new(r"review_[a-z]+\.([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\.(?:begin|gate)\.json")
        .expect("regex");
    let mut out = text.to_owned();
    for nonce in uuid
        .captures_iter(text)
        .map(|c| c[1].to_owned())
        .collect::<Vec<_>>()
    {
        out = out.replace(&nonce, "<nonce>");
    }
    let stamps = Regex::new(r#"("(?:startedAt|sealedAt)":\s*)"[^"]*""#).expect("regex");
    let seals = Regex::new(r#"("(?:seal|gateRun)":\s*)"[a-f0-9]{64}""#).expect("regex");
    let out = stamps.replace_all(&out, r#"$1"<ts>""#).into_owned();
    seals.replace_all(&out, r#"$1"<seal>""#).into_owned()
}

/// Normalizes a state listing together with the nonces its own names reveal.
fn normalize_files(files: &Files, stdout: &str) -> (Files, String) {
    let joined: String = files.keys().map(|k| format!("{k}\n")).collect();
    let nonce_of = |text: &str| {
        Regex::new(
            r"\.([0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})\.begin\.json",
        )
        .expect("regex")
        .captures(text)
        .map(|c| c[1].to_owned())
    };
    let nonce = nonce_of(&joined);
    let scrub = |text: &str| {
        let text = nonce
            .as_ref()
            .map_or_else(|| text.to_owned(), |n| text.replace(n, "<nonce>"));
        normalize(&text)
    };
    // Divergence: base-advance-neutral
    // Begin also writes the publish set file, which the pinned TS never does.
    let publish_file = support::declared("base-advance-neutral");
    (
        files
            .iter()
            .filter(|(k, _)| !(publish_file && k.ends_with(".publish.json")))
            .map(|(k, v)| (scrub(k), scrub(v)))
            .collect(),
        scrub(stdout),
    )
}

/// Runs `sub` on the TS and on Rust from the same state and asserts the same output, exit code
/// and files; returns the TS reply and the state it left (restored afterwards).
fn same(t: &Tree, who: &Who, sub: &str, a: &Args) -> (Reply, Files) {
    let before = files(t);
    let ts = ts_cli(t, who, sub, a);
    let ts_files = files(t);
    reset(t, &before);
    let rust = rust_cli(t, who, sub, a).expect("Rust answers natively");
    let rust_files = files(t);
    reset(t, &before);
    let (ts_norm, ts_out) = normalize_files(&ts_files, &ts.stdout);
    let (rust_norm, rust_out) = normalize_files(&rust_files, &rust.stdout);
    assert_eq!(
        ts.code, rust.code,
        "{sub} exit code\nTS: {ts:?}\nRust: {rust:?}"
    );
    assert_eq!(ts_out, rust_out, "{sub} stdout");
    assert_eq!(ts_norm, rust_norm, "{sub} files");
    (ts, ts_files)
}

fn args() -> Args {
    Args::default()
}

fn json_args() -> Args {
    Args {
        json: true,
        ..Args::default()
    }
}

fn sidecar(t: &Tree, verdict: &str) {
    let text =
        json!({ "feature": FEATURE, "verdict": verdict, "findings": [], "note": { "k": [1, 2] } });
    fs::write(t.handoffs().join("review_feat.json"), text.to_string()).expect("write sidecar");
}

fn nonce_in(stdout: &str) -> String {
    let found = Regex::new(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")
        .expect("regex")
        .find(stdout)
        .map(|m| m.as_str().to_owned());
    found.expect("a nonce in the output")
}

/// A native Codex session file for `thread`.
fn write_session(t: &Tree, thread: &str, role: &str) {
    let dir = t.base.join("codex/sessions/2026/11/01");
    fs::create_dir_all(&dir).expect("mkdir");
    let header = json!({ "type": "session_meta", "payload": { "id": thread, "session_id": ROOT,
        "parent_thread_id": PARENT, "cli_version": "0.162.1", "cwd": t.text(), "agent_role": role,
        "source": { "subagent": { "thread_spawn": { "parent_thread_id": PARENT, "agent_role": role } } } } });
    fs::write(
        dir.join(format!("rollout-x-{thread}.jsonl")),
        format!("{header}\n{{}}\n"),
    )
    .expect("session");
}

/// The producer attests the delivery (TS `attestHandoff`), so a reviewer can begin.
fn attest(t: &Tree) {
    let tree = t.text();
    write_session(t, PRODUCER, "implementer");
    let handoff = json!({ "feature": FEATURE, "status": "DONE", "worktree": tree, "branch": "feat",
        "commits": [], "filesTouched": ["src/a.ts"], "verification": { "command": "c", "exitCode": 0, "summary": "s" },
        "markdownRequests": [] });
    let plan = json!({ "feature": FEATURE, "level": 1, "classification": { "score": 0, "level": 0, "signals": [] },
        "objective": "o", "acceptance": [{ "id": "A1", "description": "d", "command": "bun x", "expected": "exit 0" }],
        "files": [{ "path": "src/a.ts", "new": false }] });
    fs::write(t.handoffs().join("impl_feat.json"), handoff.to_string()).expect("impl");
    fs::write(t.handoffs().join("workplan_feat.json"), plan.to_string()).expect("plan");
    fs::write(t.repo.join("src/a.ts"), "a2").expect("edit");
    let producer = Who::codex(PRODUCER, t);
    let reply = NODE
        .ask(
            &json!({ "op": "attest", "tree": tree, "at": tree, "feature": FEATURE, "gate": GATE,
            "env": producer.ts_env(None) }),
        )
        .expect("attest");
    assert_eq!(reply["status"], "attested", "{reply}");
}

// ---------------------------------------------------------------------------------------------

#[test]
fn begin_prints_and_stamps_like_the_ts() {
    let t = checkout();
    let (ts, files) = same(&t, &Who::plain(), "begin", &args());
    assert!(ts.stdout.starts_with("OK: begin nonce="), "{ts:?}");
    assert_eq!(ts.code, 0);
    let stamp = files
        .iter()
        .find(|(k, _)| k.ends_with(".begin.json"))
        .map(|(_, v)| v.clone())
        .expect("stamp");
    assert!(
        stamp.contains("\"target\":\"main\"") && stamp.contains("\"gate\":"),
        "{stamp}"
    );
    assert!(
        !stamp.contains("\"base\":null"),
        "origin/main is a base: {stamp}"
    );
    let (json, _) = same(&t, &Who::plain(), "begin", &json_args());
    assert!(json.stdout.contains("\"indexDiverges\":false"), "{json:?}");
}

#[test]
fn begin_reports_a_staged_edit_the_tree_does_not_have() {
    let t = checkout();
    fs::write(t.repo.join("a.txt"), "a2\n").expect("edit");
    git(&t.repo, &["add", "a.txt"]);
    fs::write(t.repo.join("a.txt"), "a3\n").expect("edit");
    let (ts, _) = same(&t, &Who::plain(), "begin", &json_args());
    assert!(ts.stdout.contains("\"indexDiverges\":true"), "{ts:?}");
}

#[test]
fn begin_refuses_like_the_ts() {
    let t = checkout();
    // A state directory outside the excluded ones.
    let (ts, _) = same(
        &t,
        &Who::plain(),
        "begin",
        &Args {
            dir: Some("docs"),
            ..args()
        },
    );
    assert!(
        ts.stdout
            .starts_with("ERROR: unsupported-state-dir: docs\nWHY: "),
        "{ts:?}"
    );
    assert_eq!(ts.code, 1);
    // Thrown by `resolveReceiptOptions`, printed by the command.
    for (feature, dir) in [
        ("Bad", None),
        ("feat", Some("../x")),
        ("feat", Some("/etc")),
    ] {
        let call = Args {
            feature: Some(feature),
            dir,
            json: dir.is_some(),
            ..args()
        };
        let (ts, _) = same(&t, &Who::plain(), "begin", &call);
        assert!(ts.stdout.contains("ERROR: "), "{ts:?}");
    }
    let outside = t.base.join("plain");
    fs::create_dir_all(&outside).expect("mkdir");
    let (ts, _) = same(
        &t,
        &Who::plain(),
        "begin",
        &Args {
            cwd: Some(outside.to_string_lossy().into_owned()),
            ..args()
        },
    );
    assert!(ts.stdout.contains("is not a Git checkout"), "{ts:?}");
    // A path whose name has a line break has no identity.
    fs::write(t.repo.join("bad\nname.txt"), "x").expect("write");
    let (ts, _) = same(&t, &Who::plain(), "begin", &args());
    assert!(
        ts.stdout
            .starts_with("ERROR: the content identity could not be computed\nWHY: "),
        "{ts:?}"
    );
}

#[test]
fn seal_validates_and_embeds_the_evidence_like_the_ts() {
    let t = checkout();
    let who = Who::plain();
    let begun = ts_cli(&t, &who, "begin", &json_args());
    let nonce = nonce_in(&begun.stdout);
    sidecar(&t, "APPROVED");
    let call = Args {
        nonce: Some(nonce.clone()),
        ..args()
    };
    let (ts, files) = same(&t, &who, "seal", &call);
    assert_eq!(ts.stdout, "OK: sealed (validated)\n");
    let sealed = files.get("review_feat.json").expect("sidecar");
    assert!(
        sealed.contains("\n  \"evidence\": {\n    \"v\": 1,"),
        "{sealed}"
    );
    assert!(sealed.ends_with("}\n"), "{sealed}");
    same(
        &t,
        &who,
        "seal",
        &Args {
            json: true,
            ..call.clone()
        },
    );
    // Not an APPROVED verdict: no gate run is looked for.
    sidecar(&t, "CHANGES_REQUESTED");
    same(&t, &who, "seal", &call);
}

#[test]
fn a_change_after_begin_is_sealed_as_changed_during_review() {
    let t = checkout();
    let who = Who::plain();
    let nonce = nonce_in(&ts_cli(&t, &who, "begin", &args()).stdout);
    sidecar(&t, "APPROVED");
    fs::write(t.repo.join("a.txt"), "changed\n").expect("edit");
    let call = Args {
        nonce: Some(nonce),
        ..args()
    };
    let (ts, files) = same(&t, &who, "seal", &call);
    assert_eq!(ts.code, 2, "{ts:?}");
    assert!(ts.stdout.starts_with("CHANGED-DURING-REVIEW: "), "{ts:?}");
    assert!(
        files["review_feat.json"].contains("\"sealedFingerprint\""),
        "{files:?}"
    );
    same(&t, &who, "seal", &Args { json: true, ..call });
}

#[test]
fn seal_refuses_in_the_ts_order() {
    let t = checkout();
    let who = Who::plain();
    let call = |nonce: &str| Args {
        nonce: Some(nonce.to_owned()),
        ..args()
    };
    let (ts, _) = same(&t, &who, "seal", &call("nope"));
    assert!(
        ts.stdout
            .starts_with("ERROR: --nonce is not a valid nonce\n"),
        "{ts:?}"
    );
    let (ts, _) = same(
        &t,
        &who,
        "seal",
        &call("01234567-89ab-4def-8123-456789abcdef"),
    );
    assert!(ts.stdout.contains("no begin stamp for nonce"), "{ts:?}");
    let nonce = nonce_in(&ts_cli(&t, &who, "begin", &args()).stdout);
    let stamp = t.handoffs().join(format!("review_feat.{nonce}.begin.json"));
    // No sidecar, a sidecar of another feature, one that does not parse as a sidecar.
    let (ts, _) = same(&t, &who, "seal", &call(&nonce));
    assert!(
        ts.stdout
            .contains("is missing, invalid or for another feature"),
        "{ts:?}"
    );
    for text in [
        json!({ "feature": "other", "verdict": "APPROVED", "findings": [] }).to_string(),
        json!({ "feature": "feat", "verdict": "", "findings": [] }).to_string(),
        json!([1]).to_string(),
        // M5a: text `JSON.parse` rejects is `undefined`, answered natively, not delegated.
        "not json".to_owned(),
        String::new(),
        "{\"feature\": \"feat\",}".to_owned(),
        "\u{feff}{}".to_owned(),
    ] {
        fs::write(t.handoffs().join("review_feat.json"), text).expect("write");
        let (ts, _) = same(&t, &who, "seal", &call(&nonce));
        assert!(
            ts.stdout
                .contains("is missing, invalid or for another feature"),
            "{ts:?}"
        );
    }
    // Already carries evidence.
    sidecar(&t, "APPROVED");
    let sealed = ts_cli(&t, &who, "seal", &call(&nonce));
    assert_eq!(sealed.code, 0, "{sealed:?}");
    let (ts, _) = same(&t, &who, "seal", &call(&nonce));
    assert!(
        ts.stdout.contains("the sidecar already carries evidence"),
        "{ts:?}"
    );
    // Older than its stamp.
    sidecar(&t, "APPROVED");
    let old = fs::File::options()
        .write(true)
        .open(t.handoffs().join("review_feat.json"))
        .expect("open");
    old.set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("mtime");
    drop(old);
    assert!(fs::metadata(&stamp).is_ok());
    let (ts, _) = same(&t, &who, "seal", &call(&nonce));
    assert!(
        ts.stdout
            .contains("the sidecar is older than the begin stamp"),
        "{ts:?}"
    );
    // The identity cannot be computed any more.
    sidecar(&t, "APPROVED");
    fs::write(t.repo.join("bad\nname.txt"), "x").expect("write");
    let (ts, _) = same(&t, &who, "seal", &call(&nonce));
    assert!(
        ts.stdout
            .contains("the content identity could not be computed"),
        "{ts:?}"
    );
}

/// What each side says of the sidecar the other sealed.
fn verify(t: &Tree, who: &Who) -> (Value, (String, String)) {
    let tree = t.text();
    let ts = NODE
        .ask(
            &json!({ "op": "check", "tree": tree, "at": tree, "feature": FEATURE, "gate": GATE,
            "env": who.ts_env(None) }),
        )
        .expect("TS check");
    let env = who.rust_env(None);
    let root = resolve_state_root(&tree, &tree, FEATURE, Some(DIR)).expect("root");
    let raw = fs::read_to_string(t.handoffs().join("review_feat.json")).expect("sidecar");
    let sidecar = navori_core::js_json::parse(&raw)
        .as_ref()
        .and_then(parse_sidecar)
        .expect("sidecar parses");
    let status = match check_sealed_evidence(&root, &sidecar, &env).expect("modeled") {
        SealedCheck::Failed(status) | SealedCheck::Verified(status, ..) => status.to_owned(),
    };
    let options = EvidenceOptions {
        target: "main",
        gate: GATE,
        current_content: None,
        timeout: None,
    };
    let correlation = correlate_review(&root, &sidecar, Some(&options), &env)
        .expect("modeled")
        .correlation
        .to_owned();
    (ts, (status, correlation))
}

#[test]
fn a_review_begun_by_one_side_is_sealed_and_verified_by_the_other() {
    for (begin_rust, seal_rust) in [(false, true), (true, false), (true, true)] {
        let t = checkout();
        let who = Who::plain();
        let begun = if begin_rust {
            rust_cli(&t, &who, "begin", &json_args()).expect("native")
        } else {
            ts_cli(&t, &who, "begin", &json_args())
        };
        let call = Args {
            nonce: Some(nonce_in(&begun.stdout)),
            ..args()
        };
        sidecar(&t, "APPROVED");
        let sealed = if seal_rust {
            rust_cli(&t, &who, "seal", &call).expect("native")
        } else {
            ts_cli(&t, &who, "seal", &call)
        };
        assert_eq!(
            sealed.stdout, "OK: sealed (validated)\n",
            "{begin_rust}/{seal_rust}"
        );
        let (ts, (status, correlation)) = verify(&t, &who);
        assert_eq!(
            ts["sealed"], "sealed",
            "TS reads {begin_rust}/{seal_rust}: {ts}"
        );
        assert_eq!(ts["correlation"], "correlated", "{ts}");
        assert_eq!(
            (status.as_str(), correlation.as_str()),
            ("sealed", "correlated")
        );
    }
}

#[test]
fn a_native_reviewer_binds_its_outputs_like_the_ts() {
    let t = checkout();
    attest(&t);
    write_session(&t, REVIEWER, "reviewer");
    let who = Who::codex(REVIEWER, &t);
    let (ts, files) = same(&t, &who, "begin", &json_args());
    assert!(
        ts.stdout.contains("\"editBinding\":\"supported\""),
        "{ts:?}"
    );
    let stamp = files
        .iter()
        .find(|(k, _)| k.ends_with(".begin.json"))
        .map(|(_, v)| v.clone())
        .expect("stamp");
    assert!(
        stamp.contains("\"reviewer\":{")
            && stamp.contains("\"ownership\":\"")
            && stamp.contains("\"editBinding\":{"),
        "{stamp}"
    );
    let index = files
        .get(&format!("review_feat.{REVIEWER}.edit.json"))
        .expect("edit index");
    assert!(
        index.starts_with("{\"v\":1,\"feature\":\"feat\",\"thread\":"),
        "{index}"
    );
    same(&t, &who, "begin", &args());
    // R2 with a reviewer's stamp: begun by one side, sealed by the other.
    for (begin_rust, seal_rust) in [(false, true), (true, false)] {
        let begun = if begin_rust {
            rust_cli(&t, &who, "begin", &json_args()).expect("native")
        } else {
            ts_cli(&t, &who, "begin", &json_args())
        };
        let call = Args {
            nonce: Some(nonce_in(&begun.stdout)),
            ..args()
        };
        sidecar(&t, "APPROVED");
        let before = files_of(&t);
        let (ts_seal, _) = same(&t, &who, "seal", &call);
        assert_eq!(ts_seal.stdout, "OK: sealed (validated)\n");
        let sealed = if seal_rust {
            rust_cli(&t, &who, "seal", &call).expect("native")
        } else {
            ts_cli(&t, &who, "seal", &call)
        };
        assert_eq!(sealed.stdout, "OK: sealed (validated)\n");
        let (ts, (status, correlation)) = verify(&t, &who);
        assert_eq!(
            (ts["sealed"].as_str(), ts["correlation"].as_str()),
            (Some("sealed"), Some("correlated")),
            "{ts}"
        );
        assert_eq!(
            (status.as_str(), correlation.as_str()),
            ("sealed", "correlated")
        );
        reset(&t, &before);
    }
}

fn files_of(t: &Tree) -> Files {
    files(t)
}

#[test]
fn a_reviewer_who_is_not_independent_is_refused_like_the_ts() {
    let t = checkout();
    attest(&t);
    // The producer's own thread cannot review its delivery.
    let (ts, _) = same(&t, &Who::codex(PRODUCER, &t), "begin", &args());
    assert!(
        ts.stdout
            .starts_with("ERROR: independent native review unavailable\nWHY: "),
        "{ts:?}"
    );
    // A Codex thread without a session file has no native identity.
    let (ts, _) = same(&t, &Who::codex(REVIEWER, &t), "begin", &json_args());
    assert!(
        ts.stdout.contains("independent native review unavailable"),
        "{ts:?}"
    );
    // A parallel authority is the TS's to judge.
    write_session(&t, REVIEWER, "reviewer");
    fs::write(t.handoffs().join("parallel_feat.json"), "{}").expect("write");
    assert!(rust_cli(&t, &Who::codex(REVIEWER, &t), "begin", &args()).is_err());
}

#[test]
fn a_seal_by_another_thread_or_a_changed_delivery_is_refused_like_the_ts() {
    let t = checkout();
    attest(&t);
    write_session(&t, REVIEWER, "reviewer");
    let who = Who::codex(REVIEWER, &t);
    let nonce = nonce_in(&ts_cli(&t, &who, "begin", &args()).stdout);
    sidecar(&t, "APPROVED");
    let call = Args {
        nonce: Some(nonce),
        ..args()
    };
    // The stamp belongs to the reviewer thread; the producer cannot seal it.
    let (ts, _) = same(&t, &Who::codex(PRODUCER, &t), "seal", &call);
    assert!(
        ts.stdout
            .contains("review ownership changed or unavailable"),
        "{ts:?}"
    );
    // The delivery changed: the ownership no longer binds these bytes.
    fs::write(t.repo.join("src/a.ts"), "a3").expect("edit");
    let (ts, _) = same(&t, &who, "seal", &call);
    assert!(
        ts.stdout
            .contains("review ownership changed or unavailable"),
        "{ts:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// preflight

/// The hook the TS checks the host for: the capability, the reader and the call.
fn write_hook(t: &Tree) {
    let source = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/_partials/review-edit-binding.sh"),
    )
    .expect("partial");
    let reader = source
        .split("<<'NV_REVIEW_EDIT_BINDING'\n")
        .nth(1)
        .and_then(|r| r.split("\nNV_REVIEW_EDIT_BINDING").next())
        .expect("reader");
    let hook = format!(
        "#!/bin/sh\n# navori:review-edit-binding/v1\n{reader}\nnv_review_edit_binding \"$navori_root\" \"$(payload_field agent_id)\"\n"
    );
    fs::create_dir_all(t.repo.join(".codex/hooks")).expect("mkdir");
    fs::write(t.repo.join(".codex/hooks/role-guard.sh"), hook).expect("hook");
}

fn preflight(t: &Tree) -> Args {
    Args {
        host_cwd: Some(t.text()),
        ..args()
    }
}

#[test]
fn preflight_answers_like_the_ts() {
    let t = checkout();
    let plain = Who::plain();
    // A feature slug that is not one.
    let (ts, _) = same(
        &t,
        &plain,
        "preflight",
        &Args {
            feature: Some("Bad"),
            ..preflight(&t)
        },
    );
    assert_eq!(ts.stdout, "error: invalid feature slug: \"Bad\"\n");
    assert_eq!(ts.code, 1);
    // The host is not a checkout.
    let outside = t.base.join("plain");
    fs::create_dir_all(&outside).expect("mkdir");
    let (ts, _) = same(
        &t,
        &plain,
        "preflight",
        &Args {
            host_cwd: Some(outside.to_string_lossy().into_owned()),
            json: true,
            ..args()
        },
    );
    assert!(ts.stdout.contains("is not a Git checkout"), "{ts:?}");
    // No hook, then a hook without the capability.
    let (ts, _) = same(&t, &plain, "preflight", &preflight(&t));
    assert!(
        ts.stdout.contains("ENOENT: no such file or directory"),
        "{ts:?}"
    );
    fs::create_dir_all(t.repo.join(".codex/hooks")).expect("mkdir");
    fs::write(t.repo.join(".codex/hooks/role-guard.sh"), "#!/bin/sh\n").expect("hook");
    let (ts, _) = same(&t, &plain, "preflight", &preflight(&t));
    assert!(ts.stdout.contains("unsupported-host-hook"), "{ts:?}");
    write_hook(&t);
    // Not run from the target checkout.
    fs::create_dir_all(t.repo.join("src")).expect("mkdir");
    let (ts, _) = same(
        &t,
        &plain,
        "preflight",
        &Args {
            at: Some("src"),
            ..preflight(&t)
        },
    );
    assert!(
        ts.stdout
            .contains("preflight requires the actual target checkout"),
        "{ts:?}"
    );
    // No native reviewer.
    let (ts, _) = same(&t, &plain, "preflight", &preflight(&t));
    assert!(
        ts.stdout
            .contains("independent native reviewer unavailable"),
        "{ts:?}"
    );
    write_session(&t, PRODUCER, "implementer");
    let (ts, _) = same(&t, &Who::codex(PRODUCER, &t), "preflight", &preflight(&t));
    assert!(
        ts.stdout
            .contains("independent native reviewer unavailable"),
        "{ts:?}"
    );
}

#[test]
fn preflight_runs_the_hook_reader_under_node_like_the_ts() {
    let t = checkout();
    write_hook(&t);
    write_session(&t, REVIEWER, "reviewer");
    let who = Who::codex(REVIEWER, &t);
    let (ts, _) = same(&t, &who, "preflight", &preflight(&t));
    assert!(
        ts.stdout.starts_with("ok: ") || ts.stdout.starts_with("error: "),
        "{ts:?}"
    );
    same(
        &t,
        &who,
        "preflight",
        &Args {
            json: true,
            ..preflight(&t)
        },
    );
    // Without `node` on the PATH only git is left to run.
    let bin = t.base.join("bin");
    fs::create_dir_all(&bin).expect("mkdir");
    let git_path = Command::new("which").arg("git").output().expect("which");
    let git_path = String::from_utf8_lossy(&git_path.stdout).trim().to_owned();
    std::os::unix::fs::symlink(git_path, bin.join("git")).expect("symlink");
    let (ts, _) = same(
        &t,
        &who,
        "preflight",
        &Args {
            path: Some(bin.to_string_lossy().into_owned()),
            ..preflight(&t)
        },
    );
    assert_eq!(ts.stdout, "error: node-unavailable-or-timeout\n");
}

#[test]
fn preflight_is_ok_once_the_reviewer_has_begun() {
    let t = checkout();
    attest(&t);
    write_session(&t, REVIEWER, "reviewer");
    let who = Who::codex(REVIEWER, &t);
    // The binding index exists only after a native begin; the hook is added afterwards so the
    // delivery the ownership binds is not touched.
    let begun = rust_cli(&t, &who, "begin", &json_args()).expect("native");
    assert!(
        begun.stdout.contains("\"editBinding\":\"supported\""),
        "{begun:?}"
    );
    write_hook(&t);
    let (ts, _) = same(&t, &who, "preflight", &preflight(&t));
    assert!(ts.stdout.starts_with("ok: "), "{ts:?}");
}
