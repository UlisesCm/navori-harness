//! `navori_core::codex_approval` against the real `lib/codex/approval-route.ts`: the same payload
//! must give the same reason, the same deny line and the same request file (ids and timestamps
//! aside), and a request written by one side must be relayed by the other with the same answer.
//!
//! Declared differences: a lone UTF-16 surrogate in the payload (the TS accepts it) is not
//! generated; the process-level worker, deadline and stdin cap live in `navori-cli`.

mod support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use navori_core::codex_approval::{
    Context, FORBIDDEN_KEYS, Pending, Reason, relay_approval, request_approval,
};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const r = await import({:?});",
        cli_module("lib/codex/approval-route.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "if (request.op === 'request') { const res = r.requestApproval(request.raw); \
       return { json: JSON.stringify(res), deny: JSON.stringify(r.approvalDeny(res)) }; }\n\
     if (request.op === 'relay') { const res = r.relayApproval(request.id, request.cwd); \
       return { json: JSON.stringify(res) }; }\n\
     throw new Error('unknown op');",
);

fn git_ok(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output();
    assert!(out.is_ok_and(|o| o.status.success()), "git {args:?}");
}

/// A checkout on `feat/x` with `body.md` and a local `origin/main`, under a symlink-free path.
fn fixture(tag: &str) -> PathBuf {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join(format!(
        "navori-approval-parity-{}-{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).unwrap_or_default();
    git_ok(&dir, &["init", "-q", "-b", "feat/x"]);
    std::fs::write(dir.join("body.md"), "body\n").unwrap_or_default();
    std::fs::write(dir.join("sub/x.md"), "x\n").unwrap_or_default();
    git_ok(&dir, &["add", "-A"]);
    git_ok(&dir, &["commit", "-q", "-m", "x"]);
    git_ok(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    dir
}

static SHARED: LazyLock<PathBuf> = LazyLock::new(|| fixture("shared"));

fn env() -> Vec<(OsString, OsString)> {
    std::env::vars_os().collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0))
}

fn rust_request(raw: &str) -> Pending {
    let env = env();
    let cwd = std::env::current_dir().unwrap_or_default();
    request_approval(
        raw.as_bytes(),
        &Context {
            env: &env,
            process_cwd: &cwd,
            deadline: Instant::now() + Duration::from_secs(20),
            now_ms: now_ms(),
        },
    )
}

fn rust_relay(id: &str, dir: &Path) -> Pending {
    let env = env();
    let cwd = std::env::current_dir().unwrap_or_default();
    relay_approval(
        id,
        &dir.display().to_string(),
        &Context {
            env: &env,
            process_cwd: &cwd,
            deadline: Instant::now() + Duration::from_secs(20),
            now_ms: now_ms(),
        },
    )
}

/// What the TS answered: `(pending json, deny json)`.
fn ts_request(raw: &str) -> Result<(String, String), String> {
    let reply = NODE.ask(&json!({ "op": "request", "raw": raw }))?;
    Ok((
        reply["json"].as_str().unwrap_or_default().to_owned(),
        reply["deny"].as_str().unwrap_or_default().to_owned(),
    ))
}

fn ts_relay(id: &str, dir: &Path) -> Result<String, String> {
    let reply = NODE.ask(&json!({ "op": "relay", "id": id, "cwd": dir }))?;
    Ok(reply["json"].as_str().unwrap_or_default().to_owned())
}

fn id_of(json_line: &str) -> Option<String> {
    serde_json::from_str::<Value>(json_line)
        .ok()?
        .get("requestId")?
        .as_str()
        .map(str::to_owned)
}

fn request_file(dir: &Path, id: &str) -> String {
    std::fs::read_to_string(dir.join(format!(".navori/state/handoffs/approval_{id}.json")))
        .unwrap_or_default()
}

/// A request file with its id and timestamp replaced, so two requests compare byte for byte.
fn normalized(text: &str, id: &str) -> String {
    let text = text.replace(id, "ID");
    match text.split_once("\"createdAt\":") {
        Some((head, tail)) => {
            let digits = tail.chars().take_while(char::is_ascii_digit).count();
            format!("{head}\"createdAt\":0{}", &tail[digits..])
        }
        None => text,
    }
}

fn replace_id(text: &str, id: Option<&str>) -> String {
    id.map_or_else(|| text.to_owned(), |id| text.replace(id, "ID"))
}

const REPOS: [&str; 6] = [
    "acme/app",
    "acme/app",
    "acme/app",
    "bad",
    "a/b/c",
    "ac.me/x_y",
];
const BASES: [&str; 7] = ["main", "main", "origin/main", "ma..in", "-x", "", "feat/x"];
const HEADS: [&str; 5] = ["feat/x", "feat/x", "feat/x", "other", "feat/../x"];
const TITLES: [&str; 8] = ["t", "Add x", "it's", "a \"q\"", "", "a  b", "Add x", "é ü"];
const BODIES: [&str; 8] = [
    "body.md",
    "body.md",
    "sub/x.md",
    "missing.md",
    "/etc/passwd",
    "../x",
    "./body.md",
    "sub//x.md",
];

/// A value as a shell token: bare when safe, else quoted by `style`.
fn token(value: &str, style: usize) -> String {
    let bare = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_graphic() && !"'\"".contains(c));
    match (bare, style % 3) {
        (true, 0) | (true, 1) => value.to_owned(),
        (_, 1) => format!("'{value}'"),
        _ => format!("\"{value}\""),
    }
}

fn pick<'a>(pool: &'a [&'a str], i: usize) -> &'a str {
    pool[i % pool.len()]
}

fn command() -> impl Strategy<Value = String> {
    let prefix = prop::sample::select(vec![
        "gh pr create",
        "gh pr create",
        "gh pr create",
        "gh pr create",
        "gh pr create",
        "gh pr create",
        "gh pr  create",
        "gh pr merge",
        "gh",
        "\"gh pr create\"",
        " gh pr create ",
    ]);
    // Index 0 of every pool is the valid value: most cases are valid, so the checks past parsing run.
    let idx = || prop_oneof![7 => Just(0usize), 3 => 0usize..64];
    let style = || prop_oneof![7 => Just(0usize), 3 => 0usize..3];
    let flags = (idx(), idx(), idx(), idx(), idx());
    let styles = (style(), style(), style(), style(), style());
    let draft = prop::sample::select(vec![false, false, true]);
    let extras = prop_oneof![
        8 => Just(Vec::<&str>::new()),
        2 => prop::collection::vec(
        prop::sample::select(vec![
            "--web",
            "--draft",
            ";",
            "$(id)",
            "--repo",
            "--title 'x",
            "&& true",
            "`x`",
            "--",
        ]),
            1..2,
        ),
    ];
    let drop = prop::sample::select(vec![
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(0),
        Some(1),
        Some(2),
        Some(3),
        Some(4),
    ]);
    (prefix, flags, styles, draft, extras, drop, any::<u64>()).prop_map(
        |(prefix, f, s, draft, extras, drop, seed)| {
            let mut parts: Vec<String> = vec![
                format!("--repo {}", token(pick(&REPOS, f.0), s.0)),
                format!("--base {}", token(pick(&BASES, f.1), s.1)),
                format!("--head {}", token(pick(&HEADS, f.2), s.2)),
                format!("--title {}", token(pick(&TITLES, f.3), s.3)),
                format!("--body-file {}", token(pick(&BODIES, f.4), s.4)),
            ];
            if let Some(i) = drop {
                parts.remove(i);
            }
            if draft {
                parts.push("--draft".to_owned());
            }
            parts.extend(extras.iter().map(|e| (*e).to_owned()));
            // A deterministic shuffle from the seed keeps shrinking simple.
            let len = parts.len();
            for i in (1..len).rev() {
                let j = usize::try_from(
                    seed.rotate_left(u32::try_from(i).unwrap_or(0) * 7) % (i as u64 + 1),
                )
                .unwrap_or(0);
                if seed % 5 == 0 {
                    parts.swap(i, j);
                }
            }
            format!("{prefix} {}", parts.join(" "))
        },
    )
}

fn payload(dir: &Path, command: &str, kind: usize) -> String {
    let mut value = json!({
        "cwd": dir,
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "session_id": "s1",
        "agent_id": "a1",
    });
    match kind {
        1 => value[FORBIDDEN_KEYS[command.len() % FORBIDDEN_KEYS.len()]] = json!(true),
        2 => value["tool_name"] = json!("Read"),
        3 => {
            value.as_object_mut().map(|o| o.remove("cwd"));
        }
        4 => value["cwd"] = json!(dir.join("sub")),
        5 => value["tool_input"]["extra"] = json!(1),
        6 => value["session_id"] = Value::Null,
        7 => value["tool_name"] = json!("exec_command"),
        _ => {}
    }
    value.to_string()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(250))]

    // Covers: R66
    #[test]
    fn request_matches_request_approval(command in command(), kind in prop::sample::select(vec![0usize, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7])) {
        let dir: &Path = &SHARED;
        let raw = payload(dir, &command, kind);
        let (ts_json, ts_deny) = ts_request(&raw).map_err(TestCaseError::fail)?;
        let rust = rust_request(&raw);
        let ts_id = id_of(&ts_json);
        prop_assert_eq!(ts_id.is_some(), rust.request_id.is_some(), "{} / {}", &ts_json, rust.to_json());
        prop_assert_eq!(
            replace_id(&ts_json, ts_id.as_deref()),
            replace_id(&rust.to_json(), rust.request_id.as_deref())
        );
        prop_assert_eq!(
            replace_id(&ts_deny, ts_id.as_deref()),
            replace_id(&rust.deny_json(), rust.request_id.as_deref())
        );
        if let (Some(a), Some(b)) = (&ts_id, &rust.request_id) {
            prop_assert_eq!(
                normalized(&request_file(dir, a), a),
                normalized(&request_file(dir, b), b)
            );
        }
    }
}

// Covers: R66
#[test]
fn oversized_payload_matches() {
    let big = format!("{{\"pad\":\"{}\"}}", "x".repeat(70_000));
    let (ts_json, ts_deny) = ts_request(&big).unwrap_or_default();
    let rust = rust_request(&big);
    assert_eq!(ts_json, rust.to_json());
    assert_eq!(ts_deny, rust.deny_json());
    assert_eq!(rust.reason, Reason::OversizedInput);
    for raw in ["", "not json", "[]", "null", "{}"] {
        let (ts_json, ts_deny) = ts_request(raw).unwrap_or_default();
        let rust = rust_request(raw);
        assert_eq!(ts_json, rust.to_json(), "{raw}");
        assert_eq!(ts_deny, rust.deny_json(), "{raw}");
    }
}

const COMMAND: &str = "gh pr create --repo acme/app --base main --head feat/x --title 'Add x' --body-file body.md --draft";

fn ts_request_id(dir: &Path) -> String {
    let (json_line, _) = ts_request(&payload(dir, COMMAND, 0)).unwrap_or_default();
    id_of(&json_line).unwrap_or_default()
}

fn rust_request_id(dir: &Path) -> String {
    rust_request(&payload(dir, COMMAND, 0))
        .request_id
        .unwrap_or_default()
}

// Covers: R66
#[test]
fn a_request_by_either_side_is_relayed_by_the_other_with_the_same_answer() {
    let dir: &Path = &SHARED;
    // TS request, relayed by Rust (claims), then by the TS (already claimed).
    let a = ts_request_id(dir);
    let b = ts_request_id(dir);
    assert!(!a.is_empty() && !b.is_empty());
    let rust_first = rust_relay(&a, dir).to_json();
    let ts_first = ts_relay(&b, dir).unwrap_or_default();
    assert_eq!(
        replace_id(&rust_first, Some(&a)),
        replace_id(&ts_first, Some(&b))
    );
    assert!(rust_first.contains("\"mediation\":\"claimed\""));
    let ts_second = ts_relay(&a, dir).unwrap_or_default();
    let rust_second = rust_relay(&b, dir).to_json();
    assert_eq!(
        replace_id(&ts_second, Some(&a)),
        replace_id(&rust_second, Some(&b))
    );
    assert!(ts_second.contains("\"mediation\":\"already-claimed\""));

    // Rust request, relayed by the TS, and back.
    let c = rust_request_id(dir);
    let d = rust_request_id(dir);
    assert!(!c.is_empty() && !d.is_empty());
    let ts_first = ts_relay(&c, dir).unwrap_or_default();
    let rust_first = rust_relay(&d, dir).to_json();
    assert_eq!(
        replace_id(&ts_first, Some(&c)),
        replace_id(&rust_first, Some(&d))
    );
    assert!(ts_first.contains("\"mediation\":\"claimed\""));
    assert!(
        rust_relay(&c, dir)
            .to_json()
            .contains("\"mediation\":\"already-claimed\"")
    );
    assert!(
        ts_relay(&d, dir)
            .unwrap_or_default()
            .contains("\"mediation\":\"already-claimed\"")
    );

    // The two sides write the same claim.
    let claim = |id: &str| {
        std::fs::read_to_string(dir.join(format!(".navori/state/handoffs/approval_{id}.claim")))
            .unwrap_or_default()
    };
    assert_eq!(claim(&a).len(), 64);
    assert_eq!(claim(&c).len(), 64);
}

fn tamper(dir: &Path, id: &str, edit: &dyn Fn(&mut Value)) {
    let path = dir.join(format!(".navori/state/handoffs/approval_{id}.json"));
    let mut value: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_default())
            .unwrap_or_default();
    edit(&mut value);
    std::fs::write(path, value.to_string()).unwrap_or_default();
}

// Covers: R66
#[test]
fn forged_and_stale_requests_get_the_same_reason() {
    let dir: &Path = &SHARED;
    let sha = "b".repeat(64);
    let now = i64::try_from(now_ms()).unwrap_or(0);
    type Edit = Box<dyn Fn(&mut Value)>;
    let edits: Vec<(&str, Edit)> = vec![
        ("none", Box::new(|_| {})),
        ("old", Box::new(|v| v["createdAt"] = json!(1))),
        (
            "future",
            Box::new(move |v| v["createdAt"] = json!(now + 600_000)),
        ),
        (
            "fifteen minutes and a bit",
            Box::new(move |v| v["createdAt"] = json!(now - 15 * 60_000 - 5_000)),
        ),
        ("float", Box::new(|v| v["createdAt"] = json!(1.5))),
        ("zero", Box::new(|v| v["createdAt"] = json!(0))),
        (
            "command digest",
            Box::new({
                let s = sha.clone();
                move |v| v["commandDigest"] = json!(s)
            }),
        ),
        (
            "fingerprint",
            Box::new({
                let s = sha.clone();
                move |v| v["fingerprint"] = json!(s)
            }),
        ),
        (
            "body digest",
            Box::new({
                let s = sha.clone();
                move |v| v["bodyDigest"] = json!(s)
            }),
        ),
        (
            "short digest",
            Box::new(|v| v["fingerprint"] = json!("abc")),
        ),
        ("head", Box::new(|v| v["head"] = json!("deadbeef"))),
        ("base null", Box::new(|v| v["base"] = Value::Null)),
        ("base other", Box::new(|v| v["base"] = json!("x"))),
        (
            "checkout",
            Box::new(|v| v["checkout"] = json!("/elsewhere")),
        ),
        ("title", Box::new(|v| v["fields"]["title"] = json!("other"))),
        (
            "repo invalid",
            Box::new(|v| v["fields"]["repo"] = json!("nope")),
        ),
        (
            "bodyFile traversal",
            Box::new(|v| v["fields"]["bodyFile"] = json!("../x")),
        ),
        (
            "draft string",
            Box::new(|v| v["fields"]["draft"] = json!("yes")),
        ),
        (
            "extra field key",
            Box::new(|v| v["fields"]["web"] = json!(true)),
        ),
        ("extra key", Box::new(|v| v["approved"] = json!(true))),
        ("source", Box::new(|v| v["source"] = json!("human"))),
        ("version", Box::new(|v| v["version"] = json!(2))),
        (
            "action",
            Box::new(|v| v["action"] = json!("github.pr.merge")),
        ),
        ("surface", Box::new(|v| v["surface"] = json!("x"))),
        ("host version", Box::new(|v| v["hostVersion"] = json!("1"))),
        ("origin key", Box::new(|v| v["origin"]["x"] = json!("1"))),
        (
            "origin number",
            Box::new(|v| v["origin"]["session"] = json!(1)),
        ),
        (
            "missing origin",
            Box::new(|v| {
                v.as_object_mut().map(|o| o.remove("origin"));
            }),
        ),
        (
            "missing base",
            Box::new(|v| {
                v.as_object_mut().map(|o| o.remove("base"));
            }),
        ),
        (
            "id",
            Box::new(|v| v["id"] = json!("223e4567-e89b-42d3-a456-426614174000")),
        ),
        ("id invalid", Box::new(|v| v["id"] = json!("not-a-uuid"))),
    ];
    for (name, edit) in &edits {
        let a = ts_request_id(dir);
        let b = ts_request_id(dir);
        tamper(dir, &a, edit.as_ref());
        tamper(dir, &b, edit.as_ref());
        let rust = rust_relay(&a, dir).to_json();
        let ts = ts_relay(&b, dir).unwrap_or_default();
        assert_eq!(
            replace_id(&rust, Some(&a)),
            replace_id(&ts, Some(&b)),
            "{name}"
        );
        // A refused relay leaves no claim, on either side.
        let claimed = |id: &str| {
            dir.join(format!(".navori/state/handoffs/approval_{id}.claim"))
                .exists()
        };
        assert_eq!(claimed(&a), claimed(&b), "{name}");
    }
}

// Covers: R66
#[test]
fn bad_ids_and_missing_requests_get_the_same_reason() {
    let dir: &Path = &SHARED;
    for id in [
        "",
        "x",
        "../../etc/passwd",
        "123e4567-e89b-42d3-a456-426614174000",
        "123E4567-E89B-42D3-A456-426614174000",
        "00000000-0000-0000-0000-000000000000",
        "123e4567-e89b-92d3-a456-426614174000",
        "123e4567-e89b-42d3-a456-42661417400\n",
    ] {
        let rust = rust_relay(id, dir).to_json();
        let ts = ts_relay(id, dir).unwrap_or_default();
        assert_eq!(rust, ts, "{id:?}");
    }
}

// Covers: R66
#[test]
fn a_changed_body_or_branch_makes_both_relays_stale() {
    let dir = fixture("mutated");
    let a = ts_request_id(&dir);
    let b = ts_request_id(&dir);
    std::fs::write(dir.join("body.md"), "changed\n").unwrap_or_default();
    assert_eq!(
        replace_id(&rust_relay(&a, &dir).to_json(), Some(&a)),
        replace_id(&ts_relay(&b, &dir).unwrap_or_default(), Some(&b)),
    );
    assert_eq!(rust_relay(&a, &dir).reason, Reason::StaleRequest);
    std::fs::write(dir.join("body.md"), "body\n").unwrap_or_default();
    git_ok(&dir, &["checkout", "-q", "-b", "other"]);
    assert_eq!(
        rust_relay(&a, &dir).reason,
        Reason::MalformedStaleOrUnavailable
    );
    assert_eq!(
        replace_id(&rust_relay(&a, &dir).to_json(), Some(&a)),
        replace_id(&ts_relay(&b, &dir).unwrap_or_default(), Some(&b)),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
