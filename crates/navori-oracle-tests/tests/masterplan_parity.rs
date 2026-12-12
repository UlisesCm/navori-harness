//! `navori_core::masterplan` against the real `lib/masterplan/{plan,state}.ts`: `parsePlan`,
//! `checkPlan`, `marksOf` and `canonicalSliceId` over generated texts, and `readPlanState` and
//! `checkIncoming` as JSON over real git repositories (a bare `origin` and a clone).
//!
//! Where the Rust diverges on purpose (C1 refspec validation, C2 acceptance fetch and descendant
//! read, C3 failing `show`, C8 refs read), the fixtures stay on the ground both sides share, and
//! `masterplan::tests` pins the new behaviour.
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use navori_core::masterplan::plan::{Plan, canonical_slice_id, check_plan, parse_plan};
use navori_core::masterplan::state::{
    Fetch, IncomingOptions, IncomingResult, ReadOptions, check_incoming, marks_of, read_plan_state,
};
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const plan = await import({:?}); const state = await import({:?});",
        cli_module("lib/masterplan/plan.ts"),
        cli_module("lib/masterplan/state.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    r"
const unwrap = (fn) => { try { return { ok: fn() }; } catch (e) { return { error: String(e.message) }; } };
if (request.kind === 'plan') {
  return request.texts.map((text) => ({
    parsed: plan.parsePlan(text),
    findings: plan.checkPlan(text),
  }));
}
if (request.kind === 'marks') return request.messages.map((m) => state.marksOf(m));
if (request.kind === 'canon') return request.ids.map((id) => plan.canonicalSliceId(id));
const realNow = Date.now;
Date.now = () => request.now * 1000;
try {
  if (request.kind === 'state') {
    return unwrap(() => JSON.parse(JSON.stringify(state.readPlanState(request.cwd, { fetch: false }))));
  }
  if (request.kind === 'incoming') {
    return unwrap(() =>
      JSON.parse(JSON.stringify(state.checkIncoming(request.cwd, request.ref, request.base, {
        fetch: false, branch: request.branch ?? undefined, title: request.title ?? undefined,
      }))));
  }
} finally { Date.now = realNow; }
throw new Error('unknown request');
",
);

/// A fixed `Date.now()` for both sides.
const NOW: i64 = 1_800_000_000;

// ---------------------------------------------------------------------------------------------
// Generated texts.

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[usize::try_from(self.next() % items.len() as u64).unwrap_or(0)]
    }
}

const PLAN_LINES: &[&str] = &[
    "# Plan: demo",
    "## Objetivo",
    "## Goal",
    "## Aceptación",
    "## Aceptacion",
    "## Acceptance",
    "## Slices",
    "## Decisiones",
    "## Decisions",
    "## `Slices`",
    "## SLICES ",
    "##",
    "## ",
    "Usuarios pagan.",
    "",
    "   ",
    "- Entorno: qa — https://qa.example.test",
    "- Environment: staging - http://s.test/x ",
    "- Entorno: https://a.test",
    "* Rama de aceptación: `qa`",
    "- Acceptance branch: qa",
    "- Rama destino: main",
    "- Target branch: `main`",
    "- WIP: 2",
    "- WIP: 0",
    "- WIP: -3",
    "- wip: 1e3",
    "- WIP: abc",
    "- Otra: cosa",
    "-   : sin clave",
    "- Entorno:",
    "| ID | Actor → resultado | Spec | Commit |",
    "| id | Outcome | spec | commit |",
    "| ID | Resultado |",
    "|---|---|---|---|",
    "| S1 | Cliente → paga | `specs/a/spec.md` | abcd123 |",
    "| S01 | Cliente → ve |  |  |",
    "| s2 | todo el backend de pagos |",
    "| S3 | Only the API → x |",
    "| S1 | dup → dup |",
    "| X9 | a → b |",
    "|  | a → b |",
    "| S4 | sin flecha |",
    "| S5 | a → b | | xyz |",
    "| S6 | a → b | | ABCDEF0123 |",
    "| D1 | Usar stripe |",
    "| d02 | Otra |",
    "palabra palabra palabra palabra palabra palabra palabra palabra palabra palabra",
];

fn plan_text(rng: &mut Lcg) -> String {
    let count = 3 + rng.next() % 14;
    let separator = rng.pick(&["\n", "\n", "\n", "\r\n"]);
    let mut lines: Vec<String> = Vec::new();
    for _ in 0..count {
        lines.push(rng.pick(PLAN_LINES).to_owned());
    }
    if rng.next().is_multiple_of(40) {
        lines.push("palabra ".repeat(1300));
    }
    let mut text = lines.join(separator);
    if rng.next().is_multiple_of(3) {
        text.push('\n');
    }
    text
}

/// A JS number as JSON: `1`, not `1.0`; infinities are `null`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "integral values within i64 only"
)]
fn number(n: f64) -> Value {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 9.0e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

fn plan_json(plan: &Plan) -> Value {
    json!({
        "goal": plan.goal,
        "acceptance": {
            "env": plan.acceptance.env,
            "url": plan.acceptance.url,
            "branch": plan.acceptance.branch,
            "target": plan.acceptance.target,
            "wip": number(plan.acceptance.wip),
        },
        "slices": plan.slices.iter().map(|s| json!({
            "id": s.id, "outcome": s.outcome, "spec": s.spec, "commit": s.commit,
        })).collect::<Vec<_>>(),
        "decisions": plan.decisions.iter().map(|d| json!({"id": d.id, "text": d.text})).collect::<Vec<_>>(),
    })
}

#[test]
fn parse_and_check_agree_with_the_pin() {
    let mut rng = Lcg(0x5eed_0001);
    let mut texts: Vec<String> = (0..4000).map(|_| plan_text(&mut rng)).collect();
    texts.push(String::new());
    texts.push("## Slices\n| a |\n".to_owned());
    let reply = NODE
        .ask(&json!({ "kind": "plan", "texts": texts }))
        .expect("node answers");
    let replies = reply.as_array().expect("an array");
    assert_eq!(replies.len(), texts.len());
    let mut mismatches = Vec::new();
    for (text, expected) in texts.iter().zip(replies) {
        let findings: Vec<Value> = check_plan(text)
            .iter()
            .map(|f| {
                json!({
                    "severity": match f.severity {
                        navori_core::masterplan::plan::Severity::Error => "error",
                        navori_core::masterplan::plan::Severity::Warning => "warning",
                    },
                    "message": f.message,
                })
            })
            .collect();
        let ours = json!({ "parsed": plan_json(&parse_plan(text)), "findings": findings });
        if &ours != expected && mismatches.len() < 5 {
            mismatches.push(format!("{text:?}\n  ts   {expected}\n  rust {ours}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

const MESSAGE_PARTS: &[&str] = &[
    "feat: pay",
    "Slice: S1",
    "slice: s02",
    "  - Slice: S3  ",
    "* Slice:S4",
    "Slice: S0",
    "Slice: S5 extra",
    "see Slice: S6",
    "[S7]",
    "[s8] and [S9]",
    "[S0]",
    "on slice/S10-pay",
    "Slice/s11-x",
    "xslice/S12-y",
    "_slice/S13-y",
    "slice/S14",
    "",
    "   ",
    "\u{2028}Slice: S15",
    "Slice: S16\u{2029}",
    "Slice: S17 \t ",
    "Slice: S007",
    "Slice: S1\u{1f}Slice: S99",
];

#[test]
fn marks_agree_with_the_pin() {
    let mut rng = Lcg(0x5eed_0002);
    let messages: Vec<String> = (0..6000)
        .map(|_| {
            let count = 1 + rng.next() % 6;
            let separator = rng.pick(&["\n", "\r\n", "\n\n", "\r", " "]);
            (0..count)
                .map(|_| rng.pick(MESSAGE_PARTS))
                .collect::<Vec<_>>()
                .join(separator)
        })
        .collect();
    let reply = NODE
        .ask(&json!({ "kind": "marks", "messages": messages }))
        .expect("node answers");
    let replies = reply.as_array().expect("an array");
    let mut mismatches = Vec::new();
    for (message, expected) in messages.iter().zip(replies) {
        let ours = json!(marks_of(message));
        if &ours != expected && mismatches.len() < 5 {
            mismatches.push(format!("{message:?}\n  ts   {expected}\n  rust {ours}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn canonical_ids_agree_with_the_pin() {
    let mut ids: Vec<String> = Vec::new();
    for prefix in ["S", "s", "D", "d", "X", " S", "S ", ""] {
        for body in [
            "", "0", "00", "000", "1", "01", "001", "10", "0x", "00x", "007", "0a1", "ß1",
        ] {
            ids.push(format!("{prefix}{body}"));
        }
    }
    let reply = NODE
        .ask(&json!({ "kind": "canon", "ids": ids }))
        .expect("node answers");
    for (id, expected) in ids.iter().zip(reply.as_array().expect("an array")) {
        assert_eq!(
            expected.as_str(),
            Some(canonical_slice_id(id).as_str()),
            "{id:?}"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Real repositories.

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Repo {
    root: PathBuf,
    work: PathBuf,
    clock: i64,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, date: Option<i64>, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    if let Some(date) = date {
        command
            .env("GIT_COMMITTER_DATE", format!("{date} +0000"))
            .env("GIT_AUTHOR_DATE", format!("{date} +0000"));
    }
    let out = command.output().expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

const PLAN: &str = "# Plan: x\n\n## Objetivo\n\nUsuarios pagan.\n\n## Aceptación\n\n- Entorno: qa — https://qa.example.test\n- Rama de aceptación: qa\n- Rama destino: main\n- WIP: 2\n\n## Slices\n\n| ID | Actor → resultado | Spec | Commit |\n|---|---|---|---|\n| S1 | Cliente → paga | | |\n| S2 | Cliente → ve | | |\n| S3 | Cliente → borra | | |\n\n## Decisiones\n\n| ID | Decisión |\n|---|---|\n| D1 | Usar stripe |\n";

impl Repo {
    /// An origin with `main` and `qa` at the plan commit, a clone, and a clock that starts 10 days
    /// before [`NOW`] (dates relative to it, never to the real time: C10).
    fn new(plan: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("navori-mpp-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let root = fs::canonicalize(root).expect("canonical");
        git(&root, None, &["init", "--bare", "-q", "origin.git"]);
        git(&root, None, &["clone", "-q", "origin.git", "work"]);
        let work = root.join("work");
        fs::create_dir_all(work.join("specs/_plan")).expect("plan dir");
        fs::write(work.join("specs/_plan/PLAN.md"), plan).expect("plan");
        let mut repo = Self {
            root,
            work,
            clock: NOW - 10 * 86_400,
        };
        git(&repo.work, None, &["add", "."]);
        repo.commit("plan");
        git(&repo.work, None, &["branch", "-M", "main"]);
        repo.push(&["main", "main:qa"]);
        repo
    }

    fn commit(&mut self, message: &str) -> String {
        self.clock += 3_600;
        git(
            &self.work,
            Some(self.clock),
            &["commit", "-q", "--allow-empty", "-m", message],
        );
        git(&self.work, None, &["rev-parse", "HEAD"])
    }

    fn push(&self, refspecs: &[&str]) {
        let mut args = vec!["push", "-q", "origin"];
        args.extend_from_slice(refspecs);
        git(&self.work, None, &args);
        git(&self.work, None, &["fetch", "-q", "origin"]);
    }

    fn cwd(&self) -> &str {
        self.work.to_str().expect("utf-8")
    }
}

fn ask_state(repo: &Repo) -> Value {
    NODE.ask(&json!({ "kind": "state", "cwd": repo.cwd(), "now": NOW }))
        .expect("node answers")
}

fn rust_state(repo: &Repo) -> Value {
    match read_plan_state(
        &repo.work,
        &ReadOptions {
            fetch: Fetch::No,
            now_secs: Some(NOW as f64),
            ..ReadOptions::default()
        },
    ) {
        Ok(state) => json!({
            "ok": serde_json::from_str::<Value>(&state.to_js().stringify(None).expect("json"))
                .expect("parses"),
        }),
        Err(error) => json!({ "error": error.0 }),
    }
}

fn same_state(repo: &Repo, label: &str) {
    let ts = ask_state(repo);
    let rust = rust_state(repo);
    assert_eq!(rust, ts, "{label}\n  ts   {ts}\n  rust {rust}");
}

#[test]
fn the_state_agrees_with_the_pin_across_a_slice_lifecycle() {
    let mut repo = Repo::new(PLAN);
    same_state(&repo, "fresh");

    repo.commit("feat: pay\n\nSlice: S1");
    repo.push(&["main"]);
    same_state(&repo, "S1 on the target only");

    repo.push(&["main:qa"]);
    same_state(&repo, "S1 integrated");

    git(
        &repo.work,
        None,
        &["checkout", "-q", "-b", "slice/s02-view"],
    );
    repo.commit("feat: view [S2]");
    repo.push(&["slice/s02-view"]);
    same_state(&repo, "S2 only on its branch");

    repo.commit("feat: ghost\n\nSlice: S9");
    git(&repo.work, None, &["checkout", "-q", "main"]);
    git(
        &repo.work,
        None,
        &["merge", "-q", "--ff-only", "slice/s02-view"],
    );
    repo.push(&["main", "main:qa"]);
    same_state(&repo, "an orphan mark and two integrated");
}

#[test]
fn the_state_agrees_with_the_pin_with_a_log() {
    let mut repo = Repo::new(PLAN);
    repo.commit("feat: pay\n\nSlice: S1");
    repo.commit("feat: view\n\nSlice: S2");
    repo.push(&["main", "main:qa"]);
    let acc = git(&repo.work, None, &["rev-parse", "origin/qa"]);
    let line = |id: &str, verdict: &str, extra: &str| {
        format!(
            r#"{{"id":"{id}","verdict":"{verdict}","at":"2026-01-01T00:00:00.000Z","env":"qa","commit":"{acc}","by":"user"{extra}}}"#
        )
    };
    let lines = [
        line("S1", "accepted", r#","evidence":"https://e.test/1""#),
        line("S2", "rejected", r#","notes":["fix total","retest"]"#),
        line("D1", "accepted", ""),
    ];
    fs::write(repo.root.join("log.tmp"), lines.join("\n") + "\n").expect("log");
    let blob = git(&repo.work, None, &["hash-object", "-w", "../log.tmp"]);
    let tree = {
        use std::io::Write as _;
        let mut child = Command::new("git")
            .arg("mktree")
            .current_dir(&repo.work)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("mktree");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(format!("100644 blob {blob}\tacceptance.jsonl\n").as_bytes())
            .expect("write");
        String::from_utf8_lossy(&child.wait_with_output().expect("wait").stdout)
            .trim()
            .to_owned()
    };
    let commit = git(&repo.work, None, &["commit-tree", &tree, "-m", "log"]);
    git(
        &repo.work,
        None,
        &["update-ref", "refs/heads/navori/acceptance", &commit],
    );
    same_state(&repo, "accepted, rejected and a decision");

    // Rework S2 on the acceptance branch: the rejection is lifted.
    repo.commit("fix: total\n\nSlice: S2");
    repo.push(&["main", "main:qa"]);
    same_state(&repo, "rework after the rejection");
}

#[test]
fn the_state_agrees_with_the_pin_on_a_plan_that_names_a_commit() {
    let mut repo = Repo::new(PLAN);
    let old = repo.commit("feat: before the marks");
    repo.push(&["main", "main:qa"]);
    let plan = PLAN.replace(
        "| S3 | Cliente → borra | | |",
        &format!("| S3 | Cliente → borra | | `{old}` |"),
    );
    fs::write(repo.work.join("specs/_plan/PLAN.md"), plan).expect("plan");
    same_state(&repo, "a legacy commit in the index");
    let missing = PLAN.replace(
        "| S3 | Cliente → borra | | |",
        "| S3 | Cliente → borra | | `deadbeef` |",
    );
    fs::write(repo.work.join("specs/_plan/PLAN.md"), missing).expect("plan");
    same_state(&repo, "a commit that does not exist");
    let not_hex = PLAN.replace(
        "| S3 | Cliente → borra | | |",
        "| S3 | Cliente → borra | | `zzzz` |",
    );
    fs::write(repo.work.join("specs/_plan/PLAN.md"), not_hex).expect("plan");
    same_state(&repo, "a commit that is not hex");
}

#[test]
fn the_state_agrees_with_the_pin_where_it_fails_closed() {
    let repo = Repo::new(PLAN);
    let plan = PLAN.replace("Rama de aceptación: qa", "Rama de aceptación: ausente");
    fs::write(repo.work.join("specs/_plan/PLAN.md"), plan).expect("plan");
    same_state(&repo, "an unresolvable branch");

    let repo = Repo::new(PLAN);
    let mut more = Repo::new(PLAN);
    more.commit("more history");
    more.push(&["main"]);
    let url = format!("file://{}", more.root.join("origin.git").display());
    git(
        &repo.root,
        None,
        &["clone", "-q", "--depth", "1", &url, "shallow"],
    );
    let shallow = Repo {
        root: PathBuf::new(),
        work: repo.root.join("shallow"),
        clock: 0,
    };
    same_state(&shallow, "a shallow clone");
}

fn incoming_json(result: &IncomingResult) -> Value {
    let mut value = json!({
        "ok": result.ok,
        "incoming": result.incoming,
        "newSlices": result.new_slices,
        "counted": result.counted,
        "limit": number(result.limit),
        "base": result.base,
    });
    if result.no_plan {
        value["noPlan"] = json!(true);
    }
    if let Some(id) = &result.title_missing {
        value["titleMissing"] = json!(id);
    }
    value
}

fn ask_incoming(repo: &Repo, base: &str, branch: Option<&str>, title: Option<&str>) {
    let ts = NODE
        .ask(&json!({
            "kind": "incoming", "cwd": repo.cwd(), "now": NOW, "ref": "HEAD",
            "base": base, "branch": branch, "title": title,
        }))
        .expect("node answers");
    let rust = match check_incoming(
        &repo.work,
        "HEAD",
        base,
        &IncomingOptions {
            read: ReadOptions {
                fetch: Fetch::No,
                now_secs: Some(NOW as f64),
                ..ReadOptions::default()
            },
            branch: branch.map(str::to_owned),
            title: title.map(str::to_owned),
        },
    ) {
        Ok(result) => json!({ "ok": incoming_json(&result) }),
        Err(error) => json!({ "error": error.0 }),
    };
    assert_eq!(
        rust, ts,
        "{base} {branch:?} {title:?}\n  ts   {ts}\n  rust {rust}"
    );
}

#[test]
fn the_wip_gate_agrees_with_the_pin() {
    let mut repo = Repo::new(PLAN);
    repo.commit("feat: pay\n\nSlice: S1");
    repo.push(&["main", "main:qa"]);
    repo.commit("feat: view\n\nSlice: S2");
    repo.push(&["main"]);
    git(&repo.work, None, &["checkout", "-q", "-b", "slice/S3-del"]);
    repo.commit("feat: delete\n\nSlice: S3");
    ask_incoming(&repo, "main", None, None);
    ask_incoming(&repo, "main", Some("slice/S3-del"), None);
    ask_incoming(&repo, "main", Some("slice/S3-del"), Some("feat: delete"));
    ask_incoming(
        &repo,
        "main",
        Some("slice/S3-del"),
        Some("feat: delete [S3]"),
    );
    ask_incoming(&repo, "main", Some("feature/x"), Some("fix [S1] [S4]"));
    ask_incoming(&repo, "ausente", None, None);
    // A base with no plan.
    git(&repo.work, None, &["checkout", "-q", "-b", "empty", "main"]);
    git(&repo.work, None, &["rm", "-q", "-r", "specs"]);
    repo.commit("no plan");
    repo.push(&["empty"]);
    ask_incoming(&repo, "empty", None, None);
}

// ---------------------------------------------------------------------------------------------
// Declared divergences: the pinned TS answers these differently on purpose-built inputs, which
// the generated fixtures above never produce; the Rust tests named in the registry pin them.

#[test]
fn the_master_divergences_are_registered() {
    let state_reads = support::declared("master-state-reads");
    let heading = support::declared("master-plan-heading");
    let verdicts = support::declared("master-verdicts-fail-closed");
    let errors = support::declared("master-errors-one-line");
    let migrate = support::declared("master-migrate-tolerant");
    assert!(state_reads && heading && verdicts && errors && migrate);
}
