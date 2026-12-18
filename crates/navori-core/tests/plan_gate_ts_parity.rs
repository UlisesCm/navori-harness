//! Parity of the Rust plan gate with the TS `evaluatePlanGate` over the 367 cases recorded in
//! `fixtures/plan_gate/ts_cases.json` (spec 0059 D33, R56, R57).
//!
//! Each case is materialized as a repo tree (blobs, links, dirs, mtimes = `nowMs` + offset, `git
//! init` when `.git` was recorded), run through [`navori_core::plan::gate::evaluate`] with the
//! recorded `nowMs` and engine, and compared on the decision, the deny reason and the tree
//! changes. The ratchet is exact: a divergence not listed in [`DECLARED`] fails, and a listed one
//! that now matches fails too.
//!
//! The 38 escalation cases (0-37) carry file names and references the TS hashed over the absolute
//! root it ran at. They were re-recorded at a fixed root per case (`root`, `/tmp/navori-plan-gate-
//! root-<n>`), and the tree is rebuilt at that exact path, so the TS digest stays the oracle and
//! nothing is recomputed with the Rust formula. The root must be its own canonical path (the gate
//! hashes the real path): that holds on Linux; where `/tmp` is a symlink (macOS) those cases are
//! skipped and counted, and Linux CI is the host that replays them.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    clippy::expect_used,
    reason = "test fixtures build trees on disk and assert on them"
)]
// Covers: R56, R57

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use navori_core::plan::gate::{Context, Outcome, evaluate};
use serde_json::Value;

/// Cases whose TS test mocks `consumeEscalation` to rewrite the dispatch marker in the middle of
/// the claim ("drift", "public replacement"): the fixture records the tree before and after, not
/// the injected mutation, so a static replay cannot reproduce them. The burn's re-checks are
/// pinned by `plan::escalation` instead.
const INJECTED: &[usize] = &[29, 31, 33, 35, 37];

/// Divergences from the TS that are declared on purpose: `(first case, last case, divergence id)`.
/// Every id is an entry of `scripts/js/rust-oracle/divergences.json`, and each case must differ in
/// the way [`has_declared_shape`] names, so a declared case cannot hide another kind of drift.
const DECLARED: &[(usize, usize, &str)] = &[
    // The validator cannot prove these `matches:` patterns valid (nivel-0 verify, then workplan
    // acceptance): the gate denies them, the TS compiles them.
    (261, 271, "plan-gate-matches-uncertain"),
    (291, 295, "plan-gate-matches-uncertain"),
    (297, 297, "plan-gate-matches-uncertain"),
    (320, 330, "plan-gate-matches-uncertain"),
    (350, 354, "plan-gate-matches-uncertain"),
    (356, 356, "plan-gate-matches-uncertain"),
    // The TS prints zod's raw issue dump for a malformed history line; Rust words its own denial.
    (117, 117, "plan-gate-history-zod-text"),
];

fn declared_id(index: usize) -> Option<&'static str> {
    DECLARED
        .iter()
        .find(|(first, last, _)| (*first..=*last).contains(&index))
        .map(|(_, _, id)| *id)
}

/// Whether Rust's denial has the shape the declared divergence `id` promises.
fn has_declared_shape(id: &str, rust_denial: Option<&str>) -> bool {
    let Some(reason) = rust_denial else {
        return false;
    };
    match id {
        "plan-gate-matches-uncertain" => {
            reason.contains(navori_core::plan::expected::MATCHES_UNCERTAIN)
        }
        "plan-gate-history-zod-text" => reason.contains("has an entry that is neither a rejection"),
        _ => false,
    }
}

const CONFIG_PLAN_TIERS: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.0.1","engines":["claude"],"preset":"custom","language":"es","branchBase":"main","gitignoreHarness":"off","commits":"conventional-es","harness":{"planTiers":true},"qualityGate":{"fast":"bun run fast","full":"bun run check"}}"#;

fn fixture() -> Value {
    let text = include_str!("fixtures/plan_gate/ts_cases.json");
    serde_json::from_str(text).expect("the fixture is JSON")
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("navori-parity-{}-{name}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear scratch");
    }
    fs::create_dir_all(&dir).expect("create scratch");
    fs::canonicalize(&dir).expect("canonical scratch")
}

/// An empty directory at exactly `path`, or at its canonical form when that differs.
fn at_root(path: &str) -> PathBuf {
    let dir = PathBuf::from(path);
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear recorded root");
    }
    fs::create_dir_all(&dir).expect("create recorded root");
    fs::canonicalize(&dir).expect("canonical recorded root")
}

/// Whether the recorded root of `case` is its own canonical path on this host.
fn root_replayable(case: &Value) -> bool {
    let Some(path) = case["root"].as_str() else {
        return true;
    };
    let root = at_root(path);
    let replayable = root == Path::new(path);
    let _ = fs::remove_dir_all(&root);
    replayable
}

fn git_init(root: &Path) {
    let status = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(root)
        .status()
        .expect("git init");
    assert!(status.success(), "git init failed");
}

/// Writes the recorded `before` tree under `root` and stamps the mtimes.
fn materialize(case: &Value, blobs: &Value, root: &Path) {
    let before = case["before"].as_object().expect("before is an object");
    let root_text = root.to_string_lossy();
    if before.contains_key(".git") {
        git_init(root);
    }
    let now_ms = case["nowMs"].as_f64().expect("nowMs");
    let mut stamps: Vec<(PathBuf, f64)> = Vec::new();
    for (rel, entry) in before {
        let path = root.join(rel);
        match entry["kind"].as_str().expect("kind") {
            "dir" => fs::create_dir_all(&path).expect("mkdir"),
            "file" => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).expect("mkdir parent");
                }
                let blob = entry["blob"].as_str().expect("blob id");
                let content = blobs[blob]
                    .as_str()
                    .expect("blob")
                    .replace("$ROOT", &root_text);
                fs::write(&path, content).expect("write blob");
                let offset = entry["mtimeOffsetMs"].as_f64().unwrap_or(0.0);
                stamps.push((path, now_ms + offset));
            }
            "link" => {
                let target = entry["target"]
                    .as_str()
                    .expect("target")
                    .replace("$ROOT", &root_text);
                std::os::unix::fs::symlink(target, &path).expect("symlink");
            }
            other => panic!("unknown kind {other}"),
        }
    }
    for (path, ms) in stamps {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open");
        file.set_modified(UNIX_EPOCH + Duration::from_millis(ms as u64))
            .expect("set mtime");
    }
}

/// Every file under `root` (not `.git`) with its content, keyed by relative path.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path.strip_prefix(root).expect("under root");
            if rel.starts_with(".git") {
                continue;
            }
            let meta = fs::symlink_metadata(&path).expect("lstat");
            if meta.is_dir() {
                walk(root, &path, out);
            } else if meta.is_file() {
                out.insert(
                    rel.to_string_lossy().into_owned(),
                    fs::read(&path).expect("read"),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// The stdin the TS hook received: the payload as JSON, or text no JSON parser accepts.
fn stdin_of(case: &Value, root: &Path) -> Vec<u8> {
    let payload = &case["payload"];
    if payload.as_str() == Some("<UNREADABLE_PAYLOAD>") {
        return b"{ not json".to_vec();
    }
    serde_json::to_string(payload)
        .expect("payload")
        .replace("$ROOT", &root.to_string_lossy())
        .into_bytes()
}

/// A written history line stamps the wall clock (`new Date().toISOString()`), not `nowMs`: the
/// stamp is not part of the comparison.
fn without_stamp(bytes: &[u8]) -> Vec<u8> {
    const KEY: &str = "\"ts\":\"";
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut rest: &str = &text;
    while let Some(at) = rest.find(KEY) {
        let start = at + KEY.len();
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find('"')
            .map_or("", |end| &rest[start + end..]);
    }
    out.push_str(rest);
    out.into_bytes()
}

fn normalized(changes: BTreeMap<String, Option<Vec<u8>>>) -> BTreeMap<String, Option<Vec<u8>>> {
    changes
        .into_iter()
        .map(|(path, content)| (path, content.map(|bytes| without_stamp(&bytes))))
        .collect()
}

/// `None` when Rust matches the TS on decision, reason and tree changes, else what differs.
fn compare(index: usize, case: &Value, blobs: &Value) -> Option<(String, Option<String>)> {
    let root = match case["root"].as_str() {
        Some(fixed) => at_root(fixed),
        None => scratch(&format!("c{index}")),
    };
    let rootless = case["rootless"].as_bool().unwrap_or(false);
    materialize(case, blobs, &root);
    let process_cwd = if rootless {
        // The TS ran with a process cwd that enables planTiers; the fixture records no tree for it.
        let cwd = scratch(&format!("c{index}-cwd"));
        git_init(&cwd);
        fs::write(cwd.join("navori.config.json"), CONFIG_PLAN_TIERS).expect("config");
        cwd
    } else {
        root.clone()
    };
    let before = snapshot(&root);
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let ctx = Context {
        process_cwd: &process_cwd,
        env: &env,
        now_ms: case["nowMs"].as_f64().expect("nowMs"),
        pid: std::process::id(),
    };
    let decision = evaluate(
        &stdin_of(case, &root),
        case["codex"].as_bool().unwrap_or(false),
        &ctx,
    );
    let after = snapshot(&root);
    let root_text = root.to_string_lossy();

    let want = &case["result"];
    let want_deny = want["decision"] == "deny";
    let mut diffs = Vec::new();
    match (&decision.outcome, want_deny) {
        (Outcome::Allow, false) => {}
        (Outcome::Deny(reason), true) => {
            let expected = want["reason"]
                .as_str()
                .unwrap_or("")
                .replace("$ROOT", &root_text);
            if *reason != expected {
                diffs.push(format!(
                    "reason differs\n  ts:   {expected}\n  rust: {reason}"
                ));
            }
        }
        (Outcome::Allow, true) => diffs.push("FAIL-OPEN: ts denies, rust allows".to_owned()),
        (Outcome::Deny(reason), false) => {
            diffs.push(format!("rust denies an allow: {reason}"));
        }
        (Outcome::Delegate(why), deny) => {
            diffs.push(format!(
                "rust delegates (`{why}`), ts {}",
                if deny { "denies" } else { "allows" }
            ));
        }
    }
    if !matches!(decision.outcome, Outcome::Delegate(_)) {
        let mut changed: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
        for (path, content) in &after {
            if before.get(path) != Some(content) {
                changed.insert(path.clone(), Some(content.clone()));
            }
        }
        for path in before.keys() {
            if !after.contains_key(path) {
                changed.insert(path.clone(), None);
            }
        }
        let recorded = want_effects(case, blobs, &root_text);
        let (changed, recorded) = (normalized(changed), normalized(recorded));
        if changed != recorded {
            let show = |m: &BTreeMap<String, Option<Vec<u8>>>| {
                m.iter()
                    .map(|(k, v)| match v {
                        Some(bytes) => format!("{k} = {}", String::from_utf8_lossy(bytes)),
                        None => format!("{k} removed"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n    ")
            };
            diffs.push(format!(
                "tree changes differ\n  ts:   {}\n  rust: {}",
                show(&recorded),
                show(&changed)
            ));
        }
    }
    let _ = fs::remove_dir_all(&root);
    if rootless {
        let _ = fs::remove_dir_all(&process_cwd);
    }
    let rust_denial = match &decision.outcome {
        Outcome::Deny(reason) => Some(reason.clone()),
        _ => None,
    };
    (!diffs.is_empty()).then(|| (diffs.join("\n"), rust_denial))
}

fn want_effects(case: &Value, blobs: &Value, root_text: &str) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    for (path, entry) in case["effects"].as_object().expect("effects") {
        let content = entry.get("blob").and_then(Value::as_str).map(|blob| {
            blobs[blob]
                .as_str()
                .expect("blob")
                .replace("$ROOT", root_text)
                .into_bytes()
        });
        out.insert(path.clone(), content);
    }
    out
}

fn declared_ids() -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/js/rust-oracle/divergences.json");
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("registry")).expect("registry JSON");
    registry
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_owned))
        .collect()
}

// Divergence: plan-gate-matches-uncertain
// Divergence: plan-gate-history-zod-text
#[test]
fn every_recorded_case_matches_the_ts_or_is_declared() {
    let fixture = fixture();
    let blobs = &fixture["blobs"];
    let cases = fixture["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 367, "the fixture is frozen");
    let known = declared_ids();
    for (_, _, id) in DECLARED {
        assert!(
            known.iter().any(|k| k == id),
            "divergence `{id}` is not in divergences.json"
        );
    }
    let mut undeclared = Vec::new();
    let mut stale = Vec::new();
    let mut matched = 0usize;
    let mut diverged = 0usize;
    let mut skipped = 0usize;
    let mut injected = 0usize;
    for (index, case) in cases.iter().enumerate() {
        if INJECTED.contains(&index) {
            injected += 1;
            continue;
        }
        if !root_replayable(case) {
            skipped += 1;
            continue;
        }
        let declared = declared_id(index);
        match (compare(index, case, blobs), declared) {
            (None, None) => matched += 1,
            (None, Some(_)) => stale.push(index),
            (Some((_, denial)), Some(id)) if has_declared_shape(id, denial.as_deref()) => {
                diverged += 1;
            }
            (Some((diff, _)), declared) => undeclared.push(format!(
                "case {index} ({}){}: {diff}",
                case["test"].as_str().unwrap_or(""),
                declared.map_or(String::new(), |id| format!(
                    " [declared `{id}`, wrong shape]"
                ))
            )),
        }
    }
    assert!(
        undeclared.is_empty(),
        "{} undeclared divergences ({matched} cases match):\n{}",
        undeclared.len(),
        undeclared.join("\n")
    );
    assert!(
        stale.is_empty(),
        "declared divergences that now match: {stale:?}"
    );
    // 367 recorded cases = matched + declared divergences + the ones whose root this host lacks.
    assert_eq!(
        matched + diverged + skipped + injected,
        367,
        "{matched} match, {diverged} declared"
    );
    assert!(
        skipped == 0 || !cfg!(target_os = "linux"),
        "{skipped} recorded roots are not replayable on Linux"
    );
    eprintln!(
        "{matched} match, {diverged} declared divergences, {skipped} skipped (root not canonical here), {injected} injected-mutation cases not replayable"
    );
}

#[test]
fn the_escalation_cases_are_exactly_the_ones_recorded_at_a_fixed_root() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().expect("cases");
    let named: Vec<usize> = cases
        .iter()
        .enumerate()
        .filter(|(_, case)| {
            ["before", "effects"].iter().any(|side| {
                case[side]
                    .as_object()
                    .is_some_and(|m| m.keys().any(|k| k.contains("escalation_")))
            })
        })
        .map(|(i, _)| i)
        .collect();
    let rooted: Vec<usize> = cases
        .iter()
        .enumerate()
        .filter(|(_, case)| case["root"].is_string())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(named, (0..38).collect::<Vec<_>>());
    assert_eq!(rooted, named);
}
