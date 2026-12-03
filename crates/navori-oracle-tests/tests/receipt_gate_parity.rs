//! `receipt gate` (spec 0070 T5) against the real `receipt.ts`: the same fixture read by the TS
//! command and by `navori_core::plan::gate_decision::execute_gate` must print the same text and
//! `--json`, write the same stderr and exit 0. The scenarios cover `decideGate` /
//! `decideGateFromDisk` over `tasks.md` and `decideWorkplanGate` / its disk wrapper over the
//! workplan, every reason each can give.
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use navori_core::plan::gate_decision::{GateInvocation, execute_gate};
use serde_json::{Value, json};
use support::{Shared, cli_module};

const FEATURE: &str = "feat";
const STATE: &str = ".navori/state/handoffs";

fn prelude() -> String {
    format!(
        "const r = await import({:?}); const fs = await import('node:fs');",
        cli_module("commands/receipt.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "process.chdir(request.at); \
     const sub = r.receiptCommand.subCommands.gate; \
     let out = '', err = ''; const w = process.stdout.write, e = process.stderr.write; \
     process.stdout.write = (c) => { out += String(c); return true; }; \
     process.stderr.write = (c) => { err += String(c); return true; }; \
     process.exitCode = undefined; \
     try { await sub.run({ args: request.args }); } finally { process.stdout.write = w; process.stderr.write = e; } \
     const code = process.exitCode ?? 0; process.exitCode = undefined; \
     return { stdout: out, stderr: err, code };",
);

struct Tree {
    repo: PathBuf,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.repo);
    }
}

impl Tree {
    fn write(&self, name: &str, content: &str) {
        let path = self.repo.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, content).expect("write");
    }
}

fn config(extra: &Value) -> String {
    let mut base = json!({
        "name": "gate-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es",
        "qualityGate": { "fast": "bun run ok", "full": "bun run ok" },
    });
    if let (Some(map), Some(more)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in more {
            map.insert(key.clone(), value.clone());
        }
    }
    base.to_string()
}

/// A git checkout with a valid config.
fn checkout(extra: &Value) -> Tree {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("navori-gate-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).expect("mkdir");
    let repo = fs::canonicalize(&base).expect("canonical");
    let tree = Tree { repo };
    tree.write("navori.config.json", &config(extra));
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&tree.repo)
        .status()
        .expect("git init");
    assert!(status.success());
    tree
}

#[derive(Clone, Default)]
struct Call {
    feature: Option<&'static str>,
    spec: Option<&'static str>,
    milestone: Option<&'static str>,
    phase: Option<&'static str>,
    dir: Option<&'static str>,
    json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    stdout: String,
    stderr: String,
    code: i64,
}

fn ts(t: &Tree, c: &Call) -> Reply {
    let mut args = json!({ "feature": c.feature.unwrap_or(FEATURE), "spec": c.spec,
        "milestone": c.milestone, "phase": c.phase, "dir": c.dir,
        "json": c.json.then_some(true) });
    if let Some(map) = args.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    let reply = NODE
        .ask(&json!({ "at": t.repo.to_string_lossy(), "args": args }))
        .expect("TS receipt gate");
    Reply {
        stdout: reply["stdout"].as_str().unwrap_or_default().to_owned(),
        stderr: reply["stderr"].as_str().unwrap_or_default().to_owned(),
        code: reply["code"].as_i64().unwrap_or(-1),
    }
}

/// `None` when Rust hands the invocation to the TS.
fn rust(t: &Tree, c: &Call) -> Option<Reply> {
    let tree = t.repo.to_string_lossy().into_owned();
    let rendered = execute_gate(&GateInvocation {
        feature: c.feature.unwrap_or(FEATURE),
        dir: c.dir,
        cwd: None,
        spec: c.spec,
        milestone: c.milestone,
        phase: c.phase,
        json: c.json,
        process_cwd: &tree,
    })?;
    Some(Reply {
        stdout: rendered.stdout,
        stderr: rendered.stderr,
        code: i64::from(rendered.code),
    })
}

/// Text and `--json` agree; returns the text reply.
fn same(t: &Tree, c: &Call) -> Reply {
    let mut text = None;
    for json in [false, true] {
        let call = Call { json, ..c.clone() };
        let theirs = ts(t, &call);
        let ours = rust(t, &call).expect("Rust answers natively");
        assert_eq!(theirs, ours, "json={json}");
        assert_eq!(theirs.code, 0);
        text.get_or_insert(theirs);
    }
    text.expect("a reply")
}

fn spec_call(spec: &'static str, milestone: &'static str) -> Call {
    Call {
        spec: Some(spec),
        milestone: Some(milestone),
        ..Call::default()
    }
}

const TASKS_SINGLE: &str = "## E1 — One\nEstimated LOC: 100\n\n### M1 — a\n- **A1** — a · `x` → ok\n- [x] **T1** (R1) — a · effect: behavior · test: `a.test.ts`::\"a\"\n\n### M2 — b\n- **A2** — b · `x` → ok\n- [ ] **T2** (R1) — b · effect: behavior · test: `b.test.ts`::\"b\"\n\n### M3 — c\n- **A3** — c · `x` → ok\n- [ ] **T3** (R1) — c · effect: behavior · test: `c.test.ts`::\"c\"\n";
const TASKS_DONE: &str = "## E1 — One\nEstimated LOC: 100\n\n### M1 — a\n- [x] **T1** (R1) — a\n\n### M2 — b\n- [x] **T2** (R1) — b\n";
const TASKS_SPLIT: &str = "## E1 — One\nEstimated LOC: 2000\n\n### M1 — a\n- [x] **T1** (R1) — a\n\n### M2 — b\n- [ ] **T2** (R1) — b\n\n## E2 — Two\nEstimated LOC: 100\n\n### M3 — c\n- [ ] **T3** (R1) — c\n";
const TASKS_TWO: &str = "## E1 — One\nEstimated LOC: 10\n\n### M1 — a\n- [x] **T1** (R1) — a\n\n## E2 — Two\nEstimated LOC: 10\n\n### M2 — b\n- [ ] **T2** (R1) — b\n";

fn reason(reply: &Reply) -> String {
    reply.stdout.trim_end().to_owned()
}

#[test]
fn spec_decisions_cover_every_reason() {
    let t = checkout(&json!({}));
    t.write("specs/single/tasks.md", TASKS_SINGLE);
    t.write("specs/done/tasks.md", TASKS_DONE);
    t.write("specs/split/tasks.md", TASKS_SPLIT);
    t.write("specs/legacy/tasks.md", "- [ ] a\n- [x] b\n");
    let reasons: Vec<String> = [
        ("single", "M1"),
        ("single", "M2"),
        ("single", "M3"),
        ("single", "M9"),
        ("done", "M1"),
        ("done", "M2"),
        ("split", "M1"),
        ("split", "M2"),
        ("split", "M3"),
        ("legacy", "M1"),
        ("missing", "M1"),
        ("..", "M1"),
        ("a/b", "M1"),
    ]
    .iter()
    .map(|(spec, milestone)| reason(&same(&t, &spec_call(spec, milestone))))
    .collect();
    assert_eq!(
        reasons,
        [
            "scoped (pending-later-work)",
            "scoped (pending-later-work)",
            "full (closing-milestone)",
            "full (unknown-milestone)",
            "full (unit-complete)",
            "full (closing-milestone)",
            "scoped (pending-later-work)",
            "full (closing-milestone)",
            "full (closing-milestone)",
            "full (legacy-format)",
            "full (tasks-unreadable)",
            "full (tasks-unreadable)",
            "full (tasks-unreadable)",
        ]
    );
}

#[test]
fn thresholds_and_the_specs_directory_come_from_the_config() {
    // `splitMinTasks: 1` turns two small deliveries into a split spec.
    let t =
        checkout(&json!({ "sdd": { "deliveries": { "splitMinTasks": 1 }, "specsDir": "docs/s" } }));
    t.write("docs/s/two/tasks.md", TASKS_TWO);
    let split = same(&t, &spec_call("two", "M1"));
    assert_eq!(reason(&split), "full (closing-milestone)");
    let plain = checkout(&json!({ "sdd": { "specsDir": "docs/s" } }));
    plain.write("docs/s/two/tasks.md", TASKS_TWO);
    assert_eq!(
        reason(&same(&plain, &spec_call("two", "M1"))),
        "scoped (pending-later-work)"
    );
    // The default directory is not searched when `specsDir` points elsewhere.
    plain.write("specs/other/tasks.md", TASKS_SINGLE);
    assert_eq!(
        reason(&same(&plain, &spec_call("other", "M1"))),
        "full (tasks-unreadable)"
    );
}

#[test]
fn config_warnings_reach_stderr_once() {
    let t = checkout(&json!({ "bogusKey": 1 }));
    t.write("specs/single/tasks.md", TASKS_SINGLE);
    let reply = same(&t, &spec_call("single", "M1"));
    assert!(!reply.stderr.is_empty(), "the fixture must warn");
}

#[test]
fn an_unreadable_config_or_tasks_decides_full() {
    let t = checkout(&json!({}));
    t.write("specs/single/tasks.md", TASKS_SINGLE);
    // A `tasks.md` that is a directory: `readFileSync` throws.
    fs::create_dir_all(t.repo.join("specs/dir/tasks.md")).expect("mkdir");
    assert_eq!(
        reason(&same(&t, &spec_call("dir", "M1"))),
        "full (tasks-unreadable)"
    );
    // A bad feature slug is thrown by `resolveStateRoot` and caught.
    let bad = Call {
        feature: Some("Bad Slug"),
        ..spec_call("single", "M1")
    };
    assert_eq!(reason(&same(&t, &bad)), "full (tasks-unreadable)");
    // An invalid config throws inside the `try` and decides `full`, now answered natively
    // (M5a): not JSON, truncated, or carrying a retired key.
    for config in [
        "{ not json".to_owned(),
        String::new(),
        "{\"models\":{\"leader\":\"x\"}".to_owned(),
        json!({ "models": { "leader": "x" } }).to_string(),
    ] {
        t.write("navori.config.json", &config);
        let theirs = ts(&t, &spec_call("single", "M1"));
        assert_eq!(reason(&theirs), "full (tasks-unreadable)");
        assert_eq!(
            reason(&same(&t, &spec_call("single", "M1"))),
            "full (tasks-unreadable)"
        );
    }
    // Bytes that are not UTF-8 decode with U+FFFD, as in Node.
    let valid = config(&json!({}));
    let at = valid.find("\"full\":\"").expect("full") + 8;
    let mut raw = valid.into_bytes();
    raw.insert(at, 0xFF);
    fs::write(t.repo.join("navori.config.json"), raw).expect("write");
    assert_eq!(
        reason(&same(&t, &spec_call("single", "M1"))),
        reason(&ts(&t, &spec_call("single", "M1")))
    );
}

fn plan(progress: &Value, phases: &Value) -> String {
    let mut plan = json!({
        "feature": FEATURE, "level": 3,
        "classification": { "score": 1, "level": 3, "signals": [] },
        "objective": "o",
        "acceptance": [
            { "id": "A1", "description": "d", "command": "c", "expected": "e" },
            { "id": "A2", "description": "d", "command": "c", "expected": "e" },
            { "id": "A3", "description": "d", "command": "c", "expected": "e" },
        ],
        "progress": progress,
    });
    if !phases.is_null() {
        plan["phases"] = phases.clone();
    }
    plan.to_string()
}

fn phases() -> Value {
    json!([
        { "name": "one", "acceptance": ["A1"] },
        { "name": "two", "acceptance": ["A2"] },
        { "name": "three", "acceptance": ["A3"] },
    ])
}

fn phase_call(phase: Option<&'static str>) -> Call {
    Call {
        phase,
        ..Call::default()
    }
}

fn write_plan(t: &Tree, text: &str) {
    t.write(&format!("{STATE}/workplan_{FEATURE}.json"), text);
}

#[test]
fn workplan_decisions_cover_every_reason() {
    let t = checkout(&json!({}));
    let reasons = |t: &Tree, calls: &[Option<&'static str>]| -> Vec<String> {
        calls
            .iter()
            .map(|p| reason(&same(t, &phase_call(*p))))
            .collect()
    };
    // No file at all.
    assert_eq!(reasons(&t, &[None]), ["full (workplan-missing)"]);
    // A `plan classify` draft, and broken or invalid files.
    write_plan(&t, r#"{"feature":"feat","files":[{"path":"a.ts"}]}"#);
    assert_eq!(reasons(&t, &[None]), ["full (workplan-draft)"]);
    write_plan(&t, "{ broken");
    assert_eq!(reasons(&t, &[None]), ["full (workplan-unreadable)"]);
    write_plan(&t, r#"{"feature":"feat"}"#);
    assert_eq!(reasons(&t, &[None]), ["full (workplan-unreadable)"]);
    write_plan(&t, "[1,2]");
    assert_eq!(reasons(&t, &[None]), ["full (workplan-unreadable)"]);
    // Without phases.
    write_plan(&t, &plan(&json!({}), &Value::Null));
    assert_eq!(reasons(&t, &[None, Some("1")]), ["full (no-phases)"; 2]);
    write_plan(&t, &plan(&json!({}), &json!([])));
    assert_eq!(reasons(&t, &[None]), ["full (no-phases)"]);
    // Phases, nothing done: no completed phase without a reference, scoped with one.
    write_plan(&t, &plan(&json!({}), &phases()));
    assert_eq!(
        reasons(
            &t,
            &[
                None,
                Some("1"),
                Some("one"),
                Some("2"),
                Some("three"),
                Some("3")
            ]
        ),
        [
            "full (no-completed-phase)",
            "scoped (pending-later-work)",
            "scoped (pending-later-work)",
            "scoped (pending-later-work)",
            "full (closing-phase)",
            "full (closing-phase)",
        ]
    );
    assert_eq!(
        reasons(&t, &[Some("9"), Some("zero"), Some("0"), Some("01")]),
        ["full (unknown-phase)"; 4]
    );
    // The last fully done phase is the reference when none is named.
    write_plan(&t, &plan(&json!({ "A1": "cumplido" }), &phases()));
    assert_eq!(reasons(&t, &[None]), ["scoped (pending-later-work)"]);
    write_plan(
        &t,
        &plan(&json!({ "A1": "cumplido", "A3": "cumplido" }), &phases()),
    );
    assert_eq!(reasons(&t, &[None]), ["full (closing-phase)"]);
    // Everything later done: the unit is complete.
    write_plan(
        &t,
        &plan(
            &json!({ "A1": "cumplido", "A2": "cumplido", "A3": "cumplido" }),
            &phases(),
        ),
    );
    assert_eq!(
        reasons(&t, &[Some("1"), Some("two")]),
        ["full (unit-complete)"; 2]
    );
}

#[test]
fn a_spec_without_a_milestone_reads_the_workplan() {
    let t = checkout(&json!({}));
    write_plan(&t, &plan(&json!({}), &phases()));
    let only_spec = Call {
        spec: Some("s"),
        phase: Some("1"),
        ..Call::default()
    };
    assert_eq!(reason(&same(&t, &only_spec)), "scoped (pending-later-work)");
    let only_milestone = Call {
        milestone: Some("M1"),
        phase: Some("1"),
        ..Call::default()
    };
    assert_eq!(
        reason(&same(&t, &only_milestone)),
        "scoped (pending-later-work)"
    );
}

#[test]
fn state_directories_and_odd_plans_follow_the_ts() {
    let t = checkout(&json!({}));
    // `--dir` selects another state directory.
    t.write(
        &format!("custom/workplan_{FEATURE}.json"),
        &plan(&json!({}), &phases()),
    );
    let custom = Call {
        dir: Some("custom"),
        phase: Some("1"),
        ..Call::default()
    };
    assert_eq!(reason(&same(&t, &custom)), "scoped (pending-later-work)");
    let escaping = Call {
        dir: Some("../x"),
        ..Call::default()
    };
    assert_eq!(reason(&same(&t, &escaping)), "full (tasks-unreadable)");
    // A workplan with a `source` projection is judged by the TS.
    let mut with_source: Value = serde_json::from_str(&plan(&json!({}), &phases())).expect("json");
    with_source["source"] = json!({});
    write_plan(&t, &with_source.to_string());
    let theirs = ts(&t, &phase_call(Some("1")));
    assert_eq!(theirs.code, 0);
    assert!(rust(&t, &phase_call(Some("1"))).is_none());
    // A lone surrogate is out of Rust's reach too.
    write_plan(
        &t,
        &plan(&json!({}), &phases()).replace("\"objective\":\"o\"", "\"objective\":\"\\ud800\""),
    );
    assert!(rust(&t, &phase_call(Some("1"))).is_none());
}
