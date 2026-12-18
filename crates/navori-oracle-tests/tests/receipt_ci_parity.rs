//! `receipt ci` (spec 0070 T5, R4) against the real `receipt-ci.ts`. The verdict is run by the TS
//! `verifyReceiptCi` and by `navori_core::diagnose::receipt_ci::verify_receipt_ci` on the same
//! checkout, with the same recorded `gh` answers and a fake clock that only advances when the
//! code sleeps; git runs for real against a local bare origin. The flags (`--pr`, `--wait`, the
//! text and `--json` output, the exit codes) go through the TS command with a `gh` stub on `PATH`
//! and `--wait 0`, against `execute_ci`. Nothing here touches the network.
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use navori_core::diagnose::receipt::CheckOptions;
use navori_core::diagnose::receipt_ci::{
    CiGateConfig, CiInvocation, CiRequest, Clock, Exec, ExecResult, RealExec, execute_ci,
    format_ci, verify_receipt_ci,
};
use navori_core::diagnose::receipt_sign::{Action, Invocation, execute};
use navori_core::gate::run::{GateKind, GateOutcome, GateRun, run_gate};
use navori_core::lockfile::LockOptions;
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use serde_json::{Value, json};
use support::{Shared, cli_module};

const DIR: &str = ".navori/state/handoffs";
const FEATURE: &str = "feat";
const GATE: &str = "bun run ok";
const PR: f64 = 123.0;
const AMBIENT: [&str; 8] = [
    "NAVORI_AUDIT_HOST",
    "NAVORI_AUDIT_SESSION_ID",
    "NAVORI_AUDIT_AGENT_ID",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_HOME",
    "NAVORI_AUDITS_ROOT",
];

fn lib_prelude() -> String {
    format!(
        "const m = await import({:?});",
        cli_module("lib/diagnose/receipt-ci.ts"),
    )
}

static LIB: Shared = Shared::new(
    lib_prelude,
    "for (const k of request.ambient) delete process.env[k]; \
     process.chdir(request.at); \
     const rules = request.gh.map((r) => ({ needle: r.needle, answers: r.answers, n: 0 })); \
     const calls = [], sleeps = []; \
     const exec = (cmd, args, cwd) => { \
       if (cmd !== 'gh') return m.realExec(cmd, args, cwd); \
       const line = args.join(' '); calls.push(line); \
       const rule = rules.find((r) => line.includes(r.needle)); \
       if (!rule) return { status: null, stdout: '', stderr: '', error: 'spawnSync gh ENOENT' }; \
       const a = rule.answers[Math.min(rule.n++, rule.answers.length - 1)]; \
       return { status: a.status, stdout: a.stdout, stderr: a.stderr, ...(a.error ? { error: a.error } : {}) }; \
     }; \
     let t = 1000000; \
     const out = await m.verifyReceiptCi( \
       { receipt: request.receipt, ci: request.ci, pr: request.pr, waitMs: request.waitMs, pollMs: request.pollMs }, \
       { exec, now: () => t, sleep: async (ms) => { sleeps.push(ms); t += ms; } }); \
     return { exitCode: out.exitCode, json: JSON.stringify(out.result), text: m.formatCi(out.result), sleeps, calls };",
);

fn cmd_prelude() -> String {
    format!(
        "const r = await import({:?});",
        cli_module("commands/receipt.ts"),
    )
}

static CMD: Shared = Shared::new(
    cmd_prelude,
    "for (const k of request.ambient) delete process.env[k]; \
     for (const [k, val] of Object.entries(request.env)) process.env[k] = val; \
     process.chdir(request.at); \
     const sub = r.receiptCommand.subCommands.ci; \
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

    fn write(&self, name: &str, content: &str) {
        let path = self.repo.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, content).expect("write");
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.repo, args)
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn commit_all(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "change"]);
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn ci_block(hooks_command: &str) -> Value {
    json!({
        "workflow": ".github/workflows/ci.yml", "jobs": ["test", "lint"],
        "untrustedPaths": ["package.json", "scripts/**", "a?.txt"],
        "hookPaths": ["hooks/*.sh"], "hooksCommand": hooks_command,
    })
}

fn config(ci: Option<&Value>, extra_gate: Option<(&str, &str)>) -> String {
    let mut gate = json!({ "fast": GATE, "full": GATE });
    if let Some(ci) = ci {
        gate["ci"] = ci.clone();
    }
    if let Some((key, value)) = extra_gate {
        gate[key] = json!(value);
    }
    json!({
        "name": "ci-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun", "qualityGate": gate,
    })
    .to_string()
}

/// A checkout on `feat` with a local bare origin; `main` holds the base files.
fn base_checkout(base_config: &str) -> Tree {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("navori-ci-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("repo")).expect("mkdir");
    let base = fs::canonicalize(&base).expect("canonical");
    let tree = Tree {
        repo: base.join("repo"),
        base,
    };
    tree.write("a.txt", "a\n");
    tree.write("bun.lock", "lock\n");
    tree.write(".gitignore", "yarn.lock\n.navori/\n");
    tree.write("package.json", "{\"scripts\":{\"ok\":\"echo hello\"}}\n");
    tree.write("navori.config.json", base_config);
    tree.git(&["init", "-q", "-b", "main"]);
    tree.git(&["add", "-A"]);
    tree.git(&["commit", "-q", "-m", "x"]);
    let bare = tree.base.join("origin.git");
    git_in(
        &tree.base,
        &["init", "-q", "--bare", "-b", "main", "origin.git"],
    );
    tree.git(&["remote", "add", "origin", &bare.to_string_lossy()]);
    tree.git(&["push", "-q", "origin", "main"]);
    tree.git(&["fetch", "-q", "origin"]);
    tree.git(&["checkout", "-q", "-b", "feat"]);
    fs::create_dir_all(tree.repo.join(DIR)).expect("mkdir");
    tree
}

fn env_without_ambient() -> Vec<(OsString, OsString)> {
    process_env()
        .into_iter()
        .filter(|(k, _)| !AMBIENT.iter().any(|a| k == a))
        .collect()
}

/// Signs the current publish set with `--gate-ran <kind>`.
fn sign(t: &Tree, kind: &'static str) {
    let env = env_without_ambient();
    let tree = t.text();
    if kind == "full" {
        // A full sign needs a green full gate on the same bytes (#2110).
        let req = GateRun {
            kind: GateKind::Full,
            force: false,
            cwd: &t.repo,
            process_cwd: &t.repo,
            env: &env,
            now_millis: None,
            lock: LockOptions::default(),
        };
        match run_gate(&req) {
            GateOutcome::Done(done) => assert_eq!(done.exit_code, 0, "{}", done.stdout),
            GateOutcome::Delegate(why) => panic!("the gate delegated: {why}"),
        }
    }
    let rendered = execute(&Invocation {
        action: Action::Sign,
        feature: FEATURE,
        target: None,
        dir: None,
        cwd: None,
        json: false,
        include_consumed: false,
        spec: None,
        milestone: None,
        gate_ran: Some(kind),
        phase: None,
        process_cwd: &tree,
        env: &env,
        runner: &RealRunner,
    })
    .expect("Rust signs natively");
    assert_eq!(rendered.code, 0, "{}", rendered.stdout);
}

/// A branch with a committed change, signed as a CI receipt: the usual starting point.
fn signed_branch(ci: &Value, files: &[(&str, &str)]) -> Tree {
    let t = base_checkout(&config(Some(ci), None));
    t.write("a.txt", "a2\n");
    t.write("c.txt", "c\n");
    for (name, content) in files {
        t.write(name, content);
    }
    t.commit_all();
    sign(&t, "ci");
    t
}

fn plain_ci() -> Value {
    ci_block("bun --version")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Answer {
    status: Option<i32>,
    stdout: String,
    stderr: String,
    error: Option<String>,
}

fn ok(stdout: &Value) -> Answer {
    Answer {
        status: Some(0),
        stdout: stdout.to_string(),
        stderr: String::new(),
        error: None,
    }
}

fn raw(stdout: &str) -> Answer {
    Answer {
        status: Some(0),
        stdout: stdout.to_owned(),
        stderr: String::new(),
        error: None,
    }
}

fn failed(status: Option<i32>, stderr: &str) -> Answer {
    Answer {
        status,
        stdout: String::new(),
        stderr: stderr.to_owned(),
        error: None,
    }
}

fn spawn_error() -> Answer {
    Answer {
        status: None,
        stdout: String::new(),
        stderr: String::new(),
        error: Some("spawnSync gh ENOENT".to_owned()),
    }
}

#[derive(Clone)]
struct Rule {
    needle: &'static str,
    answers: Vec<Answer>,
}

fn rule(needle: &'static str, answers: Vec<Answer>) -> Rule {
    Rule { needle, answers }
}

fn pr_view(head: &str, cross: &Value, base: &Value) -> Rule {
    rule(
        "pr view",
        vec![ok(
            &json!({ "headRefOid": head, "isCrossRepository": cross, "baseRefName": base }),
        )],
    )
}

fn good_pr(t: &Tree) -> Rule {
    pr_view(&t.head(), &json!(false), &json!("main"))
}

fn run(head: &str, id: u64, attempt: u64, status: &str, conclusion: Value) -> Value {
    json!({ "id": id, "run_attempt": attempt, "status": status, "conclusion": conclusion,
        "head_sha": head })
}

fn runs(runs: &[Value]) -> Rule {
    rule(
        "workflows/ci.yml/runs?head_sha=",
        vec![ok(&json!({ "workflow_runs": runs }))],
    )
}

fn jobs_of(id: u64, attempt: u64, jobs: &[(&str, Value)]) -> Rule {
    let needle: &'static str =
        Box::leak(format!("runs/{id}/attempts/{attempt}/jobs").into_boxed_str());
    let list: Vec<Value> = jobs
        .iter()
        .map(|(name, conclusion)| json!({ "name": name, "conclusion": conclusion }))
        .collect();
    rule(needle, vec![ok(&json!({ "jobs": list }))])
}

fn green(id: u64, attempt: u64) -> Rule {
    jobs_of(
        id,
        attempt,
        &[("test", json!("success")), ("lint", json!("success"))],
    )
}

struct FakeExec {
    rules: Vec<Rule>,
    counts: RefCell<Vec<usize>>,
    calls: RefCell<Vec<String>>,
}

impl FakeExec {
    fn new(rules: &[Rule]) -> Self {
        Self {
            rules: rules.to_vec(),
            counts: RefCell::new(vec![0; rules.len()]),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl Exec for FakeExec {
    fn run(&self, command: &str, args: &[&str], cwd: &str) -> Option<ExecResult> {
        if command != "gh" {
            return RealExec.run(command, args, cwd);
        }
        let line = args.join(" ");
        self.calls.borrow_mut().push(line.clone());
        let Some(index) = self.rules.iter().position(|r| line.contains(r.needle)) else {
            return Some(ExecResult {
                error: Some("spawnSync gh ENOENT".to_owned()),
                ..ExecResult::default()
            });
        };
        let answers = &self.rules[index].answers;
        let n = self.counts.borrow()[index];
        self.counts.borrow_mut()[index] += 1;
        let answer = &answers[n.min(answers.len() - 1)];
        Some(ExecResult {
            status: answer.status,
            stdout: answer.stdout.clone(),
            stderr: answer.stderr.clone(),
            error: answer.error.clone(),
        })
    }
}

struct FakeClock {
    now: Cell<f64>,
    sleeps: RefCell<Vec<f64>>,
}

impl Clock for FakeClock {
    fn now_ms(&self) -> f64 {
        self.now.get()
    }

    fn sleep_ms(&self, ms: f64) {
        self.sleeps.borrow_mut().push(ms);
        self.now.set(self.now.get() + ms);
    }
}

#[derive(Debug, PartialEq)]
struct Out {
    exit: i64,
    json: String,
    text: String,
    sleeps: Vec<f64>,
    calls: Vec<String>,
}

fn answers_json(rules: &[Rule]) -> Value {
    Value::Array(
        rules
            .iter()
            .map(|r| {
                json!({ "needle": r.needle, "answers": r.answers.iter().map(|a| json!({
                    "status": a.status, "stdout": a.stdout, "stderr": a.stderr, "error": a.error,
                })).collect::<Vec<_>>() })
            })
            .collect(),
    )
}

fn ts(t: &Tree, ci: &Value, rules: &[Rule], wait_ms: f64, poll_ms: f64) -> Result<Out, String> {
    let reply = LIB.ask(&json!({
        "at": t.text(), "ambient": AMBIENT,
        "receipt": { "cwd": t.text(), "feature": FEATURE, "target": "main", "dir": DIR, "gate": GATE },
        "ci": ci, "pr": PR, "waitMs": wait_ms, "pollMs": poll_ms, "gh": answers_json(rules),
    }))?;
    Ok(Out {
        exit: reply["exitCode"].as_i64().unwrap_or(-1),
        json: reply["json"].as_str().unwrap_or_default().to_owned(),
        text: reply["text"].as_str().unwrap_or_default().to_owned(),
        sleeps: reply["sleeps"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default(),
        calls: reply["calls"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

fn config_of(ci: &Value) -> CiGateConfig {
    let list = |key: &str| -> Vec<String> {
        ci[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    CiGateConfig {
        workflow: ci["workflow"].as_str().unwrap_or_default().to_owned(),
        jobs: list("jobs"),
        untrusted_paths: list("untrustedPaths"),
        hook_paths: list("hookPaths"),
        hooks_command: ci["hooksCommand"].as_str().unwrap_or_default().to_owned(),
    }
}

/// `None` when Rust hands the verification to the TS.
fn rust(t: &Tree, ci: &Value, rules: &[Rule], wait_ms: f64, poll_ms: f64) -> Option<Out> {
    let env = env_without_ambient();
    let (repo, config) = (t.text(), config_of(ci));
    let exec = FakeExec::new(rules);
    let clock = FakeClock {
        now: Cell::new(1_000_000.0),
        sleeps: RefCell::new(Vec::new()),
    };
    let request = CiRequest {
        receipt: CheckOptions {
            cwd: &repo,
            process_cwd: &repo,
            feature: FEATURE,
            target: "main",
            dir: DIR,
            gate: GATE,
            include_consumed: true,
            deadline: None,
            current_content: None,
            runner: &RealRunner,
            env: &env,
        },
        ci: &config,
        pr: PR,
        wait_ms,
        poll_ms,
    };
    let (code, result) = verify_receipt_ci(&request, &exec, &clock)?;
    Some(Out {
        exit: i64::from(code),
        json: result.to_js().stringify(None).expect("json"),
        text: format_ci(&result),
        sleeps: clock.sleeps.borrow().clone(),
        calls: exec.calls.borrow().clone(),
    })
}

fn same_with(t: &Tree, ci: &Value, rules: &[Rule], wait_ms: f64, poll_ms: f64) -> Out {
    let theirs = ts(t, ci, rules, wait_ms, poll_ms).expect("TS verifies");
    let ours = rust(t, ci, rules, wait_ms, poll_ms).expect("Rust answers natively");
    assert_eq!(theirs, ours);
    theirs
}

/// One-shot (`--wait 0`) verification, equal on both sides.
fn same(t: &Tree, rules: &[Rule]) -> Out {
    same_with(t, &plain_ci(), rules, 0.0, 30_000.0)
}

fn status_of(out: &Out) -> String {
    out.text.split(':').next().unwrap_or_default().to_owned()
}

/// A green run on `head`, the happy path every scenario varies.
fn happy(t: &Tree) -> Vec<Rule> {
    vec![
        good_pr(t),
        runs(&[run(&t.head(), 100, 1, "completed", json!("success"))]),
        green(100, 1),
    ]
}

fn with(mut rules: Vec<Rule>, replacement: Rule) -> Vec<Rule> {
    rules.retain(|r| r.needle != replacement.needle);
    rules.insert(0, replacement);
    rules
}

#[test]
fn a_green_run_is_ok_and_names_the_run() {
    let t = signed_branch(&plain_ci(), &[]);
    let out = same(&t, &happy(&t));
    assert_eq!((status_of(&out).as_str(), out.exit), ("ok", 0), "{out:?}");
    assert!(
        out.text.contains("CI run 100 attempt 1 is green on "),
        "{}",
        out.text
    );
    assert!(
        out.json.starts_with("{\"status\":\"ok\",\"reason\":"),
        "{}",
        out.json
    );
    // A state file under a progress directory does not dirty the tree.
    t.write(".navori/state/handoffs/note.json", "{}");
    t.write("progress/current.md", "x");
    assert_eq!(same(&t, &happy(&t)).exit, 0);
}

#[test]
fn a_dirty_tree_or_a_missing_head_has_no_evidence() {
    let t = signed_branch(&plain_ci(), &[]);
    t.write("stray.txt", "x");
    let out = same(&t, &happy(&t));
    assert_eq!(out.text, "no-evidence: working tree is not clean");
    assert_eq!(out.exit, 2);
    assert!(out.calls.is_empty(), "no gh call before the tree check");
    fs::remove_file(t.repo.join("stray.txt")).expect("rm");
    // Modified tracked files count as dirty.
    t.write("a.txt", "changed\n");
    assert_eq!(same(&t, &happy(&t)).exit, 2);
    t.write("a.txt", "a2\n");
    assert_eq!(same(&t, &happy(&t)).exit, 0);
    // Git reports an untracked directory as one `?? dir/` entry, so a progress file under
    // `.claude/` is dirty (`.claude/` is not a progress prefix) while `progress/` is not.
    t.write(".claude/progress/x.md", "x");
    assert_eq!(same(&t, &happy(&t)).exit, 2);
    fs::remove_dir_all(t.repo.join(".claude")).expect("rm");
    t.write("progress/current.md", "x");
    assert_eq!(same(&t, &happy(&t)).exit, 0);
}

#[test]
fn the_pr_must_match_head_base_and_repository() {
    let t = signed_branch(&plain_ci(), &[]);
    let head = t.head();
    let other = "0".repeat(40);
    let cases = [
        (pr_view(&other, &json!(false), &json!("main")), "PR head "),
        (
            pr_view(&head, &json!(false), &json!("dev")),
            "PR targets dev, not main",
        ),
        (
            pr_view(&head, &json!(true), &json!("main")),
            "PR comes from a fork",
        ),
        (
            pr_view(&head, &Value::Null, &json!("main")),
            "PR comes from a fork",
        ),
        (
            rule("pr view", vec![ok(&json!({ "isCrossRepository": false }))]),
            "PR head ? is not local HEAD",
        ),
        (
            rule(
                "pr view",
                vec![ok(
                    &json!({ "headRefOid": head, "isCrossRepository": false }),
                )],
            ),
            "PR targets ?, not main",
        ),
        (
            rule("pr view", vec![raw("not json")]),
            "gh pr view returned unreadable JSON",
        ),
        (
            rule("pr view", vec![raw("null")]),
            "gh pr view returned unreadable JSON",
        ),
        (
            rule("pr view", vec![raw("0")]),
            "gh pr view returned unreadable JSON",
        ),
        (rule("pr view", vec![raw("5")]), "PR comes from a fork"),
        (rule("pr view", vec![raw("[]")]), "PR comes from a fork"),
        (
            rule("pr view", vec![failed(Some(1), "no pull requests found\n")]),
            "gh unavailable or failed: no pull requests found",
        ),
        (
            rule("pr view", vec![failed(Some(4), "")]),
            "gh unavailable or failed: exit 4",
        ),
        (
            rule("pr view", vec![failed(None, "")]),
            "gh unavailable or failed: exit null",
        ),
        (
            rule("pr view", vec![spawn_error()]),
            "gh unavailable or failed: spawnSync gh ENOENT",
        ),
    ];
    for (view, needle) in cases {
        let out = same(&t, &with(happy(&t), view));
        assert!(out.text.contains(needle), "{needle}: {}", out.text);
        assert_eq!(out.exit, 2, "{}", out.text);
    }
    // Without any `gh` rule the program is missing: the same spawn failure.
    let none = same(&t, &[]);
    assert!(none.text.contains("spawnSync gh ENOENT"), "{}", none.text);
}

// Divergence: receipt-ci-gate-fresh
#[test]
fn the_receipt_must_be_a_current_ci_receipt() {
    let t = signed_branch(&plain_ci(), &[]);
    let receipt = t.repo.join(DIR).join("receipt.txt");
    let signed = fs::read_to_string(&receipt).expect("receipt");
    // Stale inputs: an ignored lockfile appears after signing.
    t.write("yarn.lock", "other\n");
    let theirs = ts(&t, &plain_ci(), &happy(&t), 0.0, 30_000.0).expect("TS verifies");
    assert!(
        theirs.text.contains("receipt is stale: gate, inputs"),
        "{}",
        theirs.text
    );
    let ours = rust(&t, &plain_ci(), &happy(&t), 0.0, 30_000.0).expect("native");
    if support::declared("receipt-ci-gate-fresh") {
        // A `gate=ci` receipt is not compared with the hash of `qualityGate.full` (#2145).
        assert!(
            ours.text.contains("receipt is stale: inputs"),
            "{}",
            ours.text
        );
    } else {
        assert_eq!(ours, theirs);
    }
    fs::remove_file(t.repo.join("yarn.lock")).expect("rm");
    // A receipt signed as full is not a CI receipt.
    fs::remove_file(&receipt).expect("rm");
    sign(&t, "full");
    let full = same(&t, &happy(&t));
    assert!(
        full.text.contains("not signed with --gate-ran ci"),
        "{}",
        full.text
    );
    // A drifted file.
    fs::write(&receipt, &signed).expect("restore");
    t.write("c.txt", "c-changed\n");
    t.commit_all();
    let drift = same(&t, &happy(&t));
    assert!(
        drift.text.contains("receipt does not match HEAD"),
        "{}",
        drift.text
    );
    // No receipt at all, and a consumed one that still counts.
    fs::remove_file(&receipt).expect("rm");
    let absent = same(&t, &happy(&t));
    assert!(
        absent.text.contains("receipt: receipt is absent"),
        "{}",
        absent.text
    );
    t.write("c.txt", "c\n");
    t.commit_all();
    fs::write(t.repo.join(DIR).join("receipt.consumed.txt"), &signed).expect("write");
    let consumed = same(&t, &happy(&t));
    assert_eq!(consumed.exit, 0, "{}", consumed.text);
}

#[test]
fn untrusted_paths_and_a_changed_quality_gate_are_refused() {
    for (files, needle) in [
        (
            &[("package.json", "{\"a\":1}\n")][..],
            "UNTRUSTED: package.json",
        ),
        (&[("scripts/x/y.sh", "x")], "UNTRUSTED: scripts/x/y.sh"),
        // `?` is a literal in these globs, not a wildcard.
        (&[("a?.txt", "x")], "UNTRUSTED: a?.txt"),
        (&[("a1.txt", "x")], "ok"),
        (&[("scripts", "x")], "ok"),
    ] {
        let t = signed_branch(&plain_ci(), files);
        let out = same(&t, &happy(&t));
        if needle == "ok" {
            assert_eq!(out.exit, 0, "{files:?}: {}", out.text);
        } else {
            assert_eq!(out.exit, 2, "{files:?}: {}", out.text);
            assert!(out.text.contains(needle), "{}", out.text);
            assert!(
                out.text
                    .starts_with("refused: the diff touches paths CI evidence cannot vouch for"),
                "{}",
                out.text
            );
            assert!(out.json.contains("\"untrusted\":["), "{}", out.json);
        }
    }
    // `qualityGate` changed on the branch: the config is a changed path nobody vouches for.
    let changed = base_checkout(&config(Some(&plain_ci()), None));
    changed.write(
        "navori.config.json",
        &config(Some(&plain_ci()), Some(("scoped", "bun run ok"))),
    );
    changed.commit_all();
    sign(&changed, "ci");
    let out = same(&changed, &happy(&changed));
    assert_eq!(out.exit, 2, "{}", out.text);
    assert!(
        out.text
            .contains("UNTRUSTED: navori.config.json (qualityGate changed or unreadable)"),
        "{}",
        out.text
    );
    // The same `qualityGate` with its keys in another order is the same gate.
    let reordered = base_checkout(&config(Some(&plain_ci()), None));
    let mut value: Value = serde_json::from_str(&config(Some(&plain_ci()), None)).expect("json");
    let gate = value["qualityGate"].take();
    let mut flipped = serde_json::Map::new();
    if let Some(map) = gate.as_object() {
        for (key, item) in map.iter().rev() {
            flipped.insert(key.clone(), item.clone());
        }
    }
    reordered.write(
        "navori.config.json",
        &format!(
            "{{\"name\":\"ci-parity\",\"qualityGate\":{},\"version\":\"1.0.0\",\"engines\":[\"claude\"],\"preset\":\"custom\",\"language\":\"en\",\"branchBase\":\"main\",\"prTarget\":\"main\",\"gitignoreHarness\":\"off\",\"commits\":\"conventional-es\",\"packageManager\":\"bun\"}}",
            Value::Object(flipped)
        ),
    );
    reordered.commit_all();
    sign(&reordered, "ci");
    let out = same(&reordered, &happy(&reordered));
    assert_eq!(out.exit, 0, "{}", out.text);
}

/// Moves `origin/main` one commit ahead of the branch's fork point, writing `files` there.
fn advance_origin(t: &Tree, files: &[(&str, &str)]) {
    let other = t.base.join("other");
    let origin = t.base.join("origin.git");
    git_in(
        &t.base,
        &[
            "clone",
            "-q",
            &origin.to_string_lossy(),
            &other.to_string_lossy(),
        ],
    );
    for (name, content) in files {
        fs::write(other.join(name), content).expect("write");
    }
    git_in(&other, &["add", "-A"]);
    git_in(&other, &["commit", "-q", "-m", "advance"]);
    git_in(&other, &["push", "-q", "origin", "main"]);
    t.git(&["fetch", "-q", "origin"]);
}

// Divergence: base-advance-neutral
#[test]
fn a_neutral_base_advance_keeps_the_ci_verdict() {
    // The target gained files the branch never touched, one of them an untrusted path: the branch
    // is judged from its fork point, so neither is blamed on it.
    let neutral = signed_branch(&plain_ci(), &[]);
    advance_origin(
        &neutral,
        &[("d.txt", "dev\n"), ("package.json", "{\"dev\":1}\n")],
    );
    let theirs = ts(&neutral, &plain_ci(), &happy(&neutral), 0.0, 30_000.0).expect("TS verifies");
    // The pinned TS refuses a branch behind its target already in its receipt check.
    assert_eq!(
        (status_of(&theirs).as_str(), theirs.exit),
        ("no-evidence", 2),
        "{}",
        theirs.text
    );
    assert!(
        theirs.text.contains("branch is behind origin/main"),
        "{}",
        theirs.text
    );
    let ours = rust(&neutral, &plain_ci(), &happy(&neutral), 0.0, 30_000.0).expect("native");
    if support::declared("base-advance-neutral") {
        assert_eq!(
            (status_of(&ours).as_str(), ours.exit),
            ("ok", 0),
            "{}",
            ours.text
        );
    } else {
        assert_eq!(ours, theirs);
    }

    // An advance that touched a file of the branch, or a lockfile, is not neutral.
    for files in [&[("a.txt", "dev edit\n")][..], &[("bun.lock", "lock2\n")]] {
        let t = signed_branch(&plain_ci(), &[]);
        advance_origin(&t, files);
        let ours = rust(&t, &plain_ci(), &happy(&t), 0.0, 30_000.0).expect("native");
        assert_eq!(
            (status_of(&ours).as_str(), ours.exit),
            ("no-evidence", 2),
            "{files:?}: {}",
            ours.text
        );
        assert!(
            ours.text.contains("behind origin/main") || ours.text.contains("not an ancestor"),
            "{files:?}: {}",
            ours.text
        );
    }
}

#[test]
fn changed_hook_paths_run_the_hooks_command() {
    let passing = signed_branch(&plain_ci(), &[("hooks/a.sh", "x")]);
    let out = same(&passing, &happy(&passing));
    assert_eq!(out.exit, 0, "{}", out.text);
    assert!(
        out.json
            .contains("\"hooks\":{\"paths\":[\"hooks/a.sh\"],\"ran\":true,\"exitCode\":0}"),
        "{}",
        out.json
    );
    let failing = signed_branch(
        &ci_block("bun run navori-no-such-script"),
        &[("hooks/a.sh", "x")],
    );
    let ci = ci_block("bun run navori-no-such-script");
    let out = same_with(&failing, &ci, &happy(&failing), 0.0, 30_000.0);
    assert_eq!(out.exit, 2, "{}", out.text);
    assert!(
        out.text
            .contains("shell hooks changed and the local hooks command failed (exit "),
        "{}",
        out.text
    );
    // A nested path is not matched by `*`.
    let nested = signed_branch(&plain_ci(), &[("hooks/sub/a.sh", "x")]);
    let out = same(&nested, &happy(&nested));
    assert!(out.json.contains("\"ran\":false"), "{}", out.json);
}

#[test]
fn the_run_listing_decides_the_verdict() {
    let t = signed_branch(&plain_ci(), &[]);
    let head = t.head();
    let stranger = "f".repeat(40);
    let done = |id: u64, attempt: u64, conclusion: &str| {
        run(&head, id, attempt, "completed", json!(conclusion))
    };
    let all = |value: &[Value]| {
        let mut rules = vec![good_pr(&t), runs(value)];
        for (id, attempt) in [(100, 1), (100, 2), (200, 1), (300, 1)] {
            rules.push(green(id, attempt));
        }
        rules
    };
    // No run, a pending run, a run of another SHA, an unreadable listing.
    let none = same(&t, &all(&[]));
    assert_eq!(none.text, "no-evidence: no CI run found for this SHA");
    let pending = same(&t, &all(&[run(&head, 100, 1, "in_progress", Value::Null)]));
    assert_eq!(
        pending.text,
        "no-evidence: the CI run is still pending past the deadline"
    );
    let other = same(
        &t,
        &all(&[run(&stranger, 100, 1, "completed", json!("success"))]),
    );
    assert_eq!(other.text, "no-evidence: no CI run found for this SHA");
    let garbage = same(
        &t,
        &with(happy(&t), rule("workflows/", vec![raw("<html>")])),
    );
    assert_eq!(garbage.text, "no-evidence: no CI run found for this SHA");
    let missing_key = same(
        &t,
        &with(happy(&t), rule("workflows/", vec![ok(&json!({}))])),
    );
    assert_eq!(missing_key.exit, 2);
    // Cancelled, then the attempt rules: only the highest attempt of a run counts.
    let cancelled = same(&t, &all(&[done(100, 1, "cancelled")]));
    assert_eq!(
        cancelled.text,
        "no-evidence: the CI run was cancelled or superseded"
    );
    let rerun = same(
        &t,
        &all(&[done(100, 1, "failure"), done(100, 2, "success")]),
    );
    assert_eq!(rerun.exit, 0, "{}", rerun.text);
    assert!(rerun.text.contains("attempt 2"), "{}", rerun.text);
    let superseded = same(
        &t,
        &[
            good_pr(&t),
            runs(&[done(100, 2, "failure"), done(100, 1, "success")]),
            jobs_of(
                100,
                2,
                &[("test", json!("failure")), ("lint", json!("success"))],
            ),
            green(100, 1),
        ],
    );
    assert_eq!(
        superseded.text,
        "no-evidence: required jobs not green: test=failure"
    );
    // The newest run decides; red over an older green, pending is awaited.
    let newest_red = same(
        &t,
        &[
            good_pr(&t),
            runs(&[done(100, 1, "success"), done(200, 1, "failure")]),
            green(100, 1),
            jobs_of(200, 1, &[("test", json!("failure")), ("lint", Value::Null)]),
        ],
    );
    assert_eq!(
        newest_red.text,
        "no-evidence: required jobs not green: test=failure, lint=missing"
    );
    let pending_newest = same(
        &t,
        &all(&[
            done(100, 1, "success"),
            run(&head, 200, 1, "queued", Value::Null),
        ]),
    );
    assert_eq!(
        pending_newest.text,
        "no-evidence: the CI run is still pending past the deadline"
    );
    // A required job that is not in the run is missing.
    let missing_job = same(
        &t,
        &with(happy(&t), jobs_of(100, 1, &[("test", json!("success"))])),
    );
    assert_eq!(
        missing_job.text,
        "no-evidence: required jobs not green: lint=missing"
    );
    // The tests-skipped runs (non-full label) are passed over for an older real run.
    let skipped = jobs_of(
        300,
        1,
        &[("test", json!("skipped")), ("lint", json!("success"))],
    );
    let passed_over = same(
        &t,
        &[
            good_pr(&t),
            runs(&[done(100, 1, "success"), done(300, 1, "success")]),
            green(100, 1),
            skipped.clone(),
        ],
    );
    assert!(
        passed_over.text.contains("CI run 100 attempt 1"),
        "{}",
        passed_over.text
    );
    // Every run skipped: the newest reports its skipped jobs.
    let all_skipped = same(
        &t,
        &[good_pr(&t), runs(&[done(300, 1, "success")]), skipped],
    );
    assert_eq!(
        all_skipped.text,
        "no-evidence: required jobs not green: test=skipped"
    );
    // A matrix job reported once, unexpanded, as skipped.
    let ci = json!({ "workflow": ".github/workflows/ci.yml", "jobs": ["test (1)", "lint"],
        "untrustedPaths": [], "hookPaths": [], "hooksCommand": "bun --version" });
    let matrix = same_with(
        &t,
        &ci,
        &[
            good_pr(&t),
            runs(&[done(100, 1, "success")]),
            jobs_of(
                100,
                1,
                &[("test", json!("skipped")), ("lint", json!("success"))],
            ),
        ],
        0.0,
        30_000.0,
    );
    assert_eq!(
        matrix.text,
        "no-evidence: required jobs not green: test (1)=skipped"
    );
    let matrix_failed = same_with(
        &t,
        &ci,
        &[
            good_pr(&t),
            runs(&[done(100, 1, "success")]),
            jobs_of(
                100,
                1,
                &[("test", json!("failure")), ("lint", json!("success"))],
            ),
        ],
        0.0,
        30_000.0,
    );
    assert_eq!(
        matrix_failed.text,
        "no-evidence: required jobs not green: test (1)=missing"
    );
}

/// Divergence from the frozen TS (#1968): Rust passes over a cancelled run while another run of
/// the SHA is not cancelled; the TS answers "cancelled" from the newest run.
#[test]
fn a_cancelled_run_gives_way_to_another_run_of_the_sha() {
    let t = signed_branch(&plain_ci(), &[]);
    let head = t.head();
    let rules = |listed: &[Value]| vec![good_pr(&t), runs(listed), green(100, 1)];
    let native = |listed: &[Value]| {
        rust(&t, &plain_ci(), &rules(listed), 0.0, 30_000.0).expect("Rust answers natively")
    };
    let cancelled = run(&head, 200, 1, "completed", json!("cancelled"));
    // The other run passed: it decides.
    let passed = native(&[
        cancelled.clone(),
        run(&head, 100, 1, "completed", json!("success")),
    ]);
    assert_eq!(passed.exit, 0, "{}", passed.text);
    assert!(passed.json.contains("\"runId\":100"), "{}", passed.json);
    // The other run is still going: it is awaited, not reported as cancelled.
    let pending = native(&[
        cancelled.clone(),
        run(&head, 100, 1, "in_progress", Value::Null),
    ]);
    assert_eq!(
        pending.text,
        "no-evidence: the CI run is still pending past the deadline"
    );
    // Every run cancelled: still cancelled.
    let all = native(&[
        cancelled,
        run(&head, 100, 1, "completed", json!("cancelled")),
    ]);
    assert_eq!(
        all.text,
        "no-evidence: the CI run was cancelled or superseded"
    );
}

#[test]
fn gh_failures_in_the_listings_carry_their_reason() {
    let t = signed_branch(&plain_ci(), &[]);
    for (rules, needle) in [
        (
            with(
                happy(&t),
                rule("workflows/", vec![failed(Some(1), "HTTP 404\n")]),
            ),
            "gh unavailable or failed: HTTP 404",
        ),
        (
            with(happy(&t), rule("workflows/", vec![spawn_error()])),
            "gh unavailable or failed: spawnSync gh ENOENT",
        ),
        (
            with(
                happy(&t),
                rule("attempts/1/jobs", vec![failed(Some(3), "")]),
            ),
            "gh unavailable or failed: exit 3",
        ),
    ] {
        let out = same(&t, &rules);
        assert!(out.text.contains(needle), "{needle}: {}", out.text);
        assert_eq!(out.exit, 2);
    }
}

#[test]
fn polling_sleeps_between_listings_until_the_deadline() {
    let t = signed_branch(&plain_ci(), &[]);
    let head = t.head();
    let pending = run(&head, 100, 1, "in_progress", Value::Null);
    let finished = run(&head, 100, 1, "completed", json!("success"));
    let listing = rule(
        "workflows/",
        vec![
            ok(&json!({ "workflow_runs": [pending] })),
            ok(&json!({ "workflow_runs": [pending] })),
            ok(&json!({ "workflow_runs": [finished] })),
        ],
    );
    let rules = [good_pr(&t), listing, green(100, 1)];
    let out = same_with(&t, &plain_ci(), &rules, 120_000.0, 30_000.0);
    assert_eq!(out.exit, 0, "{}", out.text);
    assert_eq!(out.sleeps, [30_000.0, 30_000.0]);
    // Never finishing: the deadline ends it after wait / poll sleeps.
    let stuck = [good_pr(&t), runs(std::slice::from_ref(&pending))];
    let out = same_with(&t, &plain_ci(), &stuck, 90_000.0, 30_000.0);
    assert_eq!(
        out.text,
        "no-evidence: the CI run is still pending past the deadline"
    );
    assert_eq!(out.sleeps, [30_000.0, 30_000.0, 30_000.0]);
    let none = same_with(
        &t,
        &plain_ci(),
        &[good_pr(&t), runs(&[])],
        45_000.0,
        30_000.0,
    );
    assert_eq!(none.text, "no-evidence: no CI run found for this SHA");
    assert_eq!(none.sleeps, [30_000.0, 30_000.0]);
    // Fractional waits and a poll longer than the wait.
    let odd = same_with(&t, &plain_ci(), &[good_pr(&t), runs(&[])], 0.5, 1.5);
    assert_eq!(odd.sleeps, [1.5]);
    // The jobs of a run that skipped the tests are fetched once across polls: the newer run is
    // passed over every time, the older one is still pending.
    let skipped_newer = run(&head, 300, 1, "completed", json!("success"));
    let cached = [
        good_pr(&t),
        runs(&[skipped_newer, pending.clone()]),
        jobs_of(
            300,
            1,
            &[("test", json!("skipped")), ("lint", json!("success"))],
        ),
    ];
    let out = same_with(&t, &plain_ci(), &cached, 60_000.0, 30_000.0);
    let fetched = out
        .calls
        .iter()
        .filter(|c| c.contains("runs/300/attempts/1/jobs"));
    assert_eq!(fetched.count(), 1, "{:?}", out.calls);
    assert_eq!(out.sleeps.len(), 2);
    let _ = finished;
}

/// The `receipt ci` command (`executeReceiptCi`'s catch included) with `replacement` over the
/// happy path, equal on both sides.
fn shaped(t: &Tree, replacement: Rule) -> Reply {
    let args = json!({ "feature": FEATURE, "pr": "123", "wait": "0" });
    same_command(t, &with(happy(t), replacement), &args)
}

#[test]
fn gh_answers_that_make_the_ts_throw_are_its_error_result() {
    let t = signed_branch(&plain_ci(), &[]);
    let head = t.head();
    let good = run(&head, 100, 1, "completed", json!("success")).to_string();
    let runs_of = |body: String| rule("workflows/", vec![raw(&body)]);
    for body in [
        r#"{"workflow_runs":[null]}"#.to_owned(),
        format!(r#"{{"workflow_runs":[{good},null]}}"#),
        r#"{"workflow_runs":{}}"#.to_owned(),
        r#"{"workflow_runs":"abc"}"#.to_owned(),
        r#"{"workflow_runs":5}"#.to_owned(),
        r#"{"workflow_runs":false}"#.to_owned(),
        r#"{"workflow_runs":true}"#.to_owned(),
    ] {
        let reply = shaped(&t, runs_of(body.clone()));
        assert_eq!(reply.code, 1, "{body}: {reply:?}");
        assert!(reply.stdout.starts_with("error: "), "{body}: {reply:?}");
    }
    // Entries that are not objects are filtered out by `run.head_sha === headSha`.
    let reply = shaped(
        &t,
        runs_of(format!(r#"{{"workflow_runs":[5,"a",[],{{}},{good}]}}"#)),
    );
    assert!(reply.stdout.starts_with("ok: CI run 100"), "{reply:?}");
    let jobs_of = |body: &str| rule("runs/100/attempts/1/jobs", vec![raw(body)]);
    let named = r#"{"name":"test","conclusion":"success"}"#;
    for body in [
        r#"{"jobs":{}}"#.to_owned(),
        r#"{"jobs":"abc"}"#.to_owned(),
        r#"{"jobs":0}"#.to_owned(),
        r#"{"jobs":[null]}"#.to_owned(),
        format!(r#"{{"jobs":[{named},null]}}"#),
        format!(r#"{{"jobs":[5,"x",[],{{}},{named}]}}"#),
        format!(r#"{{"jobs":[null,{named}]}}"#),
    ] {
        // Equal on both sides is the assertion (`shaped`).
        shaped(&t, jobs_of(&body));
    }
    // Shapes a property of the PR can take: its text is what the reason quotes.
    for view in [
        r#"{"headRefOid":5,"isCrossRepository":false,"baseRefName":"main"}"#,
        r#"{"headRefOid":true,"isCrossRepository":false,"baseRefName":"main"}"#,
        r#"{"headRefOid":{},"isCrossRepository":false,"baseRefName":"main"}"#,
        r#"{"isCrossRepository":false,"baseRefName":7}"#,
        r#"[1]"#,
        r#"5"#,
    ] {
        let reply = shaped(&t, rule("pr view", vec![raw(view)]));
        assert_eq!(reply.code, 2, "{view}: {reply:?}");
    }
}

#[test]
fn a_gh_answer_the_port_does_not_model_is_left_to_the_ts() {
    let t = signed_branch(&plain_ci(), &[]);
    // `String([1,2])` joins the items: left to the TS.
    let array_oid = with(
        happy(&t),
        rule(
            "pr view",
            vec![raw(
                r#"{"headRefOid":[1,2],"isCrossRepository":false,"baseRefName":"main"}"#,
            )],
        ),
    );
    let args = json!({ "feature": FEATURE, "pr": "123", "wait": "0" });
    assert_eq!(command(&t, &array_oid, &args).1.stdout, "delegated");
    let text_id = with(
        happy(&t),
        rule(
            "workflows/",
            vec![ok(
                &json!({ "workflow_runs": [{ "id": "7", "run_attempt": 1, "status": "completed",
                "conclusion": "success", "head_sha": t.head() }] }),
            )],
        ),
    );
    assert!(rust(&t, &plain_ci(), &text_id, 0.0, 30_000.0).is_none());
}

static EXEC: Shared = Shared::new(
    lib_prelude,
    "const r = m.realExec(request.command, request.args, request.cwd); \
     return { status: r.status, stdout: r.stdout, stderr: r.stderr, error: r.error ?? null };",
);

#[test]
fn the_exec_layer_reads_like_realexec() {
    let huge = "x".repeat(4 * 1024 * 1024);
    for (command, args, cwd) in [
        // ENOENT (program), EACCES (not executable), ENOTDIR (cwd is a file), E2BIG (arguments).
        ("/etc/hosts", vec!["x"], "/"),
        ("sh", vec!["-c", "exit 0"], "/etc/hosts"),
        ("sh", vec![huge.as_str()], "/"),
        ("navori-no-such-tool", vec!["x"], "/"),
        ("sh", vec!["-c", "printf out; printf err >&2; exit 3"], "/"),
        ("sh", vec!["-c", "kill -9 $$"], "/"),
        ("sh", vec!["-c", "exit 0"], "/navori-no-such-directory"),
        ("sh", vec!["-c", "printf '\\377ok'"], "/"),
    ] {
        let theirs = EXEC
            .ask(&json!({ "command": command, "args": args, "cwd": cwd }))
            .expect("TS exec");
        let ours = RealExec.run(command, &args, cwd).expect("modeled");
        assert_eq!(
            theirs["status"].as_i64().map(|s| s as i32),
            ours.status,
            "{command} {args:?}"
        );
        assert_eq!(
            theirs["stdout"].as_str(),
            Some(ours.stdout.as_str()),
            "{command} {args:?}"
        );
        assert_eq!(
            theirs["stderr"].as_str(),
            Some(ours.stderr.as_str()),
            "{command} {args:?}"
        );
        assert_eq!(
            theirs["error"].as_str(),
            ours.error.as_deref(),
            "{command} {args:?}"
        );
    }
}

// --- the command: flags, text/JSON, exit codes ---------------------------------------------

/// A `gh` stub on `PATH` that answers the first answer of each rule, like [`FakeExec`] would.
fn stub(dir: &Path, rules: &[Rule]) {
    fs::create_dir_all(dir).expect("mkdir");
    let mut script = String::from("#!/bin/sh\ncase \"$*\" in\n");
    for (i, r) in rules.iter().enumerate() {
        let a = &r.answers[0];
        fs::write(dir.join(format!("{i}.out")), &a.stdout).expect("write");
        fs::write(dir.join(format!("{i}.err")), &a.stderr).expect("write");
        script.push_str(&format!(
            "*'{}'*) cat '{d}/{i}.out'; cat '{d}/{i}.err' >&2; exit {};;\n",
            r.needle,
            a.status.unwrap_or(1),
            d = dir.display()
        ));
    }
    script.push_str("esac\nprintf 'no answer' >&2\nexit 1\n");
    let path = dir.join("gh");
    fs::write(&path, script).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[derive(Debug, PartialEq, Eq)]
struct Reply {
    stdout: String,
    stderr: String,
    code: i64,
}

/// The command on both sides with `args`; Rust answers through `execute_ci` over [`FakeExec`]
/// whose rules mirror the stub (anything else answers `no answer`, exit 1).
fn command(t: &Tree, rules: &[Rule], args: &Value) -> (Reply, Reply) {
    let dir = t.base.join("bin");
    stub(&dir, rules);
    let path = format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let theirs = CMD
        .ask(
            &json!({ "at": t.text(), "ambient": AMBIENT, "env": { "PATH": path }, "args": args,
            "sub": "ci" }),
        )
        .expect("TS receipt ci");
    let theirs = Reply {
        stdout: theirs["stdout"].as_str().unwrap_or_default().to_owned(),
        stderr: theirs["stderr"].as_str().unwrap_or_default().to_owned(),
        code: theirs["code"].as_i64().unwrap_or(-1),
    };
    let mut mirrored: Vec<Rule> = rules.to_vec();
    mirrored.push(Rule {
        needle: "",
        answers: vec![failed(Some(1), "no answer")],
    });
    let exec = FakeExec::new(&mirrored);
    let clock = FakeClock {
        now: Cell::new(0.0),
        sleeps: RefCell::new(Vec::new()),
    };
    let env = env_without_ambient();
    let repo = t.text();
    let get = |key: &str| args[key].as_str();
    let rendered = execute_ci(
        &CiInvocation {
            feature: get("feature").unwrap_or(FEATURE),
            target: get("target"),
            dir: None,
            cwd: None,
            json: args["json"].as_bool().unwrap_or(false),
            pr: get("pr").unwrap_or_default(),
            wait: get("wait"),
            process_cwd: &repo,
            env: &env,
            runner: &RealRunner,
        },
        &exec,
        &clock,
    );
    let ours = rendered.map_or(
        Reply {
            stdout: "delegated".to_owned(),
            stderr: String::new(),
            code: -1,
        },
        |r| Reply {
            stdout: r.stdout,
            stderr: r.stderr,
            code: i64::from(r.code),
        },
    );
    (theirs, ours)
}

fn same_command(t: &Tree, rules: &[Rule], args: &Value) -> Reply {
    let (theirs, ours) = command(t, rules, args);
    assert_eq!(theirs, ours, "{args}");
    theirs
}

#[test]
fn the_command_prints_text_json_and_exit_codes() {
    let t = signed_branch(&plain_ci(), &[]);
    let args = |pr: &str| json!({ "feature": FEATURE, "pr": pr, "wait": "0" });
    let ok = same_command(&t, &happy(&t), &args("123"));
    assert_eq!(
        (ok.code, ok.stdout.starts_with("ok: CI run 100")),
        (0, true),
        "{ok:?}"
    );
    let as_json = same_command(
        &t,
        &happy(&t),
        &json!({ "feature": FEATURE, "pr": "123", "wait": "0", "json": true }),
    );
    assert!(
        as_json.stdout.starts_with("{\"status\":\"ok\""),
        "{as_json:?}"
    );
    let pending = same_command(&t, &[good_pr(&t), runs(&[])], &args("123"));
    assert_eq!(pending.code, 2, "{pending:?}");
    // The `gh` stub answers `no answer` for everything else.
    let unavailable = same_command(&t, &[], &args("123"));
    assert_eq!(
        unavailable.stdout,
        "no-evidence: gh unavailable or failed: no answer\n"
    );
}

#[test]
fn pr_and_wait_parse_like_js_number() {
    let t = signed_branch(&plain_ci(), &[]);
    // Numbers JS accepts as a PR number reach `gh` as `String(pr)`.
    for pr in ["123", " 123 ", "0x7b", "1.23e2", "123.0", "+123"] {
        let reply = same_command(
            &t,
            &happy(&t),
            &json!({ "feature": FEATURE, "pr": pr, "wait": "0" }),
        );
        assert_eq!(reply.code, 0, "{pr:?}: {reply:?}");
    }
    for pr in ["abc", "0", "1.5", "1e400", "Infinity", "0b", "1_0", "12abc"] {
        let reply = same_command(
            &t,
            &happy(&t),
            &json!({ "feature": FEATURE, "pr": pr, "wait": "0" }),
        );
        assert_eq!(reply.code, 1, "{pr:?}: {reply:?}");
        assert_eq!(
            reply.stdout,
            format!("error: --pr must be a PR number, got \"{pr}\"\n")
        );
    }
    for wait in ["abc", "Infinity", "1e999", "0x"] {
        let reply = same_command(
            &t,
            &happy(&t),
            &json!({ "feature": FEATURE, "pr": "123", "wait": wait }),
        );
        assert_eq!(
            reply.stdout, "error: --wait must be seconds >= 0\n",
            "{wait:?}"
        );
    }
    // Zero-like waits are valid: one-shot.
    for wait in ["0", "0.0", "0x0", " "] {
        let reply = same_command(
            &t,
            &happy(&t),
            &json!({ "feature": FEATURE, "pr": "123", "wait": wait }),
        );
        assert_eq!(reply.code, 0, "{wait:?}: {reply:?}");
    }
}

#[test]
fn a_missing_ci_config_and_a_bad_state_root_are_error_results() {
    let t = base_checkout(&config(None, None));
    let undeclared = same_command(
        &t,
        &[],
        &json!({ "feature": FEATURE, "pr": "1", "wait": "0" }),
    );
    assert_eq!(
        undeclared.stdout,
        "error: qualityGate.ci is not declared in navori.config.json\n"
    );
    assert_eq!(undeclared.code, 1);
    // The `ci` check comes before the `--pr` check.
    let both = same_command(
        &t,
        &[],
        &json!({ "feature": FEATURE, "pr": "x", "wait": "0" }),
    );
    assert_eq!(both.stdout, undeclared.stdout);
    let slug = same_command(
        &t,
        &[],
        &json!({ "feature": "Bad Slug", "pr": "1", "wait": "0", "json": true }),
    );
    assert!(
        slug.stdout
            .starts_with("{\"status\":\"error\",\"reason\":\"invalid feature slug"),
        "{slug:?}"
    );
    assert_eq!(slug.code, 1);
}

#[test]
fn config_warnings_are_written_twice() {
    let t = signed_branch(&plain_ci(), &[]);
    let mut value: Value = serde_json::from_str(&config(Some(&plain_ci()), None)).expect("json");
    value["bogusKey"] = json!(1);
    t.write("navori.config.json", &value.to_string());
    // The config is part of the diff now: the receipt no longer matches, but the flags and the
    // warnings are still read before any of that.
    let reply = same_command(
        &t,
        &happy(&t),
        &json!({ "feature": FEATURE, "pr": "123", "wait": "0" }),
    );
    let lines = reply.stderr.lines().count();
    assert!(lines >= 2 && lines.is_multiple_of(2), "{}", reply.stderr);
}
