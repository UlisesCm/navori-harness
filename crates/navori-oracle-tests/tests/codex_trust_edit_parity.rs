//! `navori_core::codex_trust_edit` against the real `lib/codex/trust.ts` (`planTrustEdit`,
//! `isValidToml`, `projectCodexHooksMatch`): the bounded text edit must give the same text and
//! `changed` for any line soup, and the project check the same verdict for generated project
//! `config.toml` files. The semantic gate (`plan_trust_edit`) is stricter by design: whatever it
//! accepts must be exactly what the TS edit produced.
//!
//! Declared differences: the order between events in the project check (D2), the semantic gate
//! (C2) and the TOML parser (`toml` vs `smol-toml`, C7), which the generated documents avoid.

mod support;

use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use navori_core::codex_trust_edit::{
    TrustTarget, edit_text, is_valid_toml, plan_trust_edit, project_codex_hooks_match,
};
use navori_core::render::codex_hooks::ResolvedCodexHook;
use navori_core::render::codex_trust::{CodexTrustState, HookTrust, TrustStatus};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const t = await import({:?});",
        cli_module("lib/codex/trust.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "if (request.op === 'edit') return t.planTrustEdit(request.raw, request.state);\n\
     if (request.op === 'valid') return t.isValidToml(request.text);\n\
     if (request.op === 'match') return t.projectCodexHooksMatch(request.path, request.hooks, request.ws);\n\
     throw new Error('unknown op');",
);

static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    std::env::temp_dir().join(format!("navori-trust-edit-{}", std::process::id()))
});
static CASE: AtomicUsize = AtomicUsize::new(0);

const ROOTS: [&str; 5] = ["/w/repo", "/w/a \"b\"", "/w/é", "/w/a\\b", "/w/t\tab"];
const KEYS: [&str; 3] = [
    "/w/repo/.codex/config.toml:pre_tool_use:0:0",
    "/w/a \"b\"/.codex/config.toml:stop:1:0",
    "/w/é/.codex/config.toml:session_start:0:0",
];

fn status() -> impl Strategy<Value = TrustStatus> {
    prop::sample::select(vec![
        TrustStatus::Trusted,
        TrustStatus::Modified,
        TrustStatus::Untrusted,
    ])
}

/// One line of a global `config.toml`, by kind; the table lines name the generated root and keys.
fn line(kind: usize, root: &str, keys: &[String]) -> String {
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let key = keys.first().map_or("k", String::as_str);
    match kind {
        0 => String::new(),
        1 => "# comment".to_owned(),
        2 => "a = 1".to_owned(),
        3 => format!("[projects.{}]", quote(root)),
        4 => format!("  [projects.{}]  ", quote(root)),
        5 => format!("[hooks.state.{}]", quote(key)),
        6 => "trust_level = \"untrusted\"".to_owned(),
        7 => "trust_level = \"trusted\"".to_owned(),
        8 => "  trust_level   =   \"x\"  # c".to_owned(),
        9 => "trusted_hash = \"sha256:old\"".to_owned(),
        10 => "trusted_hash = \"sha256:h0\"".to_owned(),
        11 => "[other]".to_owned(),
        12 => "x = \"\"\"".to_owned(),
        13 => "\u{a0}trust_level = \"q\"".to_owned(),
        14 => "trust_level_x = 1".to_owned(),
        15 => "[[arr]]".to_owned(),
        16 => format!("\u{feff}[projects.{}]", quote(root)),
        _ => "trust_level= \"trusted\"".to_owned(),
    }
}

fn hook_entries(keys: &[String], statuses: &[TrustStatus]) -> Vec<HookTrust> {
    keys.iter()
        .zip(statuses)
        .enumerate()
        .map(|(i, (key, status))| HookTrust {
            script: format!("s{i}"),
            event: "PreToolUse".to_owned(),
            matcher: None,
            key: key.clone(),
            expected_hash: format!("sha256:h{i}"),
            status: *status,
        })
        .collect()
}

fn state_json(root: &str, project_trusted: bool, hooks: &[HookTrust]) -> Value {
    json!({
        "configTomlPath": "/x",
        "projectRoot": root,
        "projectTrusted": project_trusted,
        "hooks": hooks.iter().map(|h| json!({
            "script": h.script, "event": h.event, "key": h.key,
            "expectedHash": h.expected_hash, "status": h.status.as_str(),
        })).collect::<Vec<_>>(),
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    // Covers: R66
    #[test]
    fn edit_text_matches_plan_trust_edit(
        kinds in prop::collection::vec((0usize..18, any::<bool>()), 0..9),
        trailing in any::<bool>(),
        root in prop::sample::select(ROOTS.to_vec()),
        key_picks in prop::collection::vec(0usize..KEYS.len(), 0..3),
        project_trusted in any::<bool>(),
        statuses in prop::collection::vec(status(), 3),
    ) {
        let keys: Vec<String> = key_picks.iter().map(|i| KEYS[*i].to_owned()).collect();
        let mut raw = kinds
            .iter()
            .map(|(kind, cr)| format!("{}{}", line(*kind, root, &keys), if *cr { "\r" } else { "" }))
            .collect::<Vec<_>>()
            .join("\n");
        if trailing { raw.push('\n'); }
        let hooks = hook_entries(&keys, &statuses);
        let state = CodexTrustState { project_trusted, hooks: hooks.clone() };
        let rust = edit_text(&raw, &TrustTarget { project_root: root, state: &state });
        let ts = NODE
            .ask(&json!({ "op": "edit", "raw": raw, "state": state_json(root, project_trusted, &hooks) }))
            .map_err(TestCaseError::fail)?;
        prop_assert_eq!(ts, json!({ "text": rust.text, "changed": rust.changed }));
    }

    // Covers: R66
    #[test]
    fn the_gate_only_accepts_what_the_ts_edit_produced(
        kinds in prop::collection::vec((0usize..18, any::<bool>()), 0..9),
        root in prop::sample::select(ROOTS.to_vec()),
        key_picks in prop::collection::vec(0usize..KEYS.len(), 0..3),
        project_trusted in any::<bool>(),
        statuses in prop::collection::vec(status(), 3),
    ) {
        let keys: Vec<String> = key_picks.iter().map(|i| KEYS[*i].to_owned()).collect();
        let raw = kinds
            .iter()
            .map(|(kind, cr)| format!("{}{}", line(*kind, root, &keys), if *cr { "\r" } else { "" }))
            .collect::<Vec<_>>()
            .join("\n");
        let hooks = hook_entries(&keys, &statuses);
        let state = CodexTrustState { project_trusted, hooks: hooks.clone() };
        let rust = plan_trust_edit(raw.as_bytes(), &[TrustTarget { project_root: root, state: &state }]);
        if let Ok(plan) = rust {
            let ts = NODE
                .ask(&json!({ "op": "edit", "raw": raw, "state": state_json(root, project_trusted, &hooks) }))
                .map_err(TestCaseError::fail)?;
            prop_assert_eq!(&ts["text"], &json!(plan.text));
            let valid = NODE.ask(&json!({ "op": "valid", "text": plan.text })).map_err(TestCaseError::fail)?;
            prop_assert_eq!(valid, json!(true));
        }
    }

    // Covers: R66
    #[test]
    fn is_valid_toml_agrees_on_plain_documents(
        picks in prop::collection::vec(0usize..16, 0..8),
    ) {
        const LINES: [&str; 16] = [
            "", "# c", "a = 1", "b = \"s\"", "[t]", "[u.v]", "[[arr]]", "x.y = 1", "= bad",
            "k = [1, 2]", "m = { a = 1 }", "\"q\" = true", "s = \"\"\"", "e = ", "[t]", "a = 1",
        ];
        let text = picks.iter().map(|i| LINES[*i]).collect::<Vec<_>>().join("\n");
        let ts = NODE.ask(&json!({ "op": "valid", "text": text })).map_err(TestCaseError::fail)?;
        prop_assert_eq!(ts, json!(is_valid_toml(&text)), "{:?}", text);
    }
}

/// How a generated group deviates from what navori renders.
#[derive(Debug, Clone, Copy)]
enum Tweak {
    None,
    Command,
    Timeout,
    Matcher,
    Status,
    MatcherNumber,
    StatusNumber,
    TypeOther,
    TypeMissing,
    TimeoutString,
    TimeoutFloat,
    TimeoutMissing,
    CommandMissing,
    ExtraHandler,
    NoHandlers,
    Drop,
    Duplicate,
}

fn tweak() -> impl Strategy<Value = Tweak> {
    prop_oneof![
        8 => Just(Tweak::None),
        1 => Just(Tweak::Command),
        1 => Just(Tweak::Timeout),
        1 => Just(Tweak::Matcher),
        1 => Just(Tweak::Status),
        1 => Just(Tweak::MatcherNumber),
        1 => Just(Tweak::StatusNumber),
        1 => Just(Tweak::TypeOther),
        1 => Just(Tweak::TypeMissing),
        1 => Just(Tweak::TimeoutString),
        1 => Just(Tweak::TimeoutFloat),
        1 => Just(Tweak::TimeoutMissing),
        1 => Just(Tweak::CommandMissing),
        1 => Just(Tweak::ExtraHandler),
        1 => Just(Tweak::NoHandlers),
        1 => Just(Tweak::Drop),
        1 => Just(Tweak::Duplicate),
    ]
}

fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn hook_strategy() -> impl Strategy<Value = ResolvedCodexHook> {
    (
        prop::sample::select(vec!["SessionStart", "PreToolUse", "Stop", "PostToolUse"]),
        prop::sample::select(vec!["a", "b-c", "d_e"]),
        prop::option::of(prop::sample::select(vec![
            "Bash",
            "apply_patch|Edit",
            "^spawn_agent$",
        ])),
        1u32..120,
        prop::option::of(prop::sample::select(vec!["Working", "a \"q\"", "é"])),
        prop::option::of(prop::sample::select(vec!["--x", "run 1"])),
    )
        .prop_map(
            |(event, script, matcher, timeout, status, args)| ResolvedCodexHook {
                script: script.to_owned(),
                event: event.to_owned(),
                matcher: matcher.map(str::to_owned),
                timeout,
                status_message: status.map(str::to_owned),
                args: args.map(str::to_owned),
            },
        )
}

fn hook_json(hook: &ResolvedCodexHook) -> Value {
    let mut shape = serde_json::Map::new();
    shape.insert("script".into(), json!(hook.script));
    shape.insert("event".into(), json!(hook.event));
    if let Some(m) = &hook.matcher {
        shape.insert("matcher".into(), json!(m));
    }
    shape.insert("timeout".into(), json!(hook.timeout));
    if let Some(s) = &hook.status_message {
        shape.insert("statusMessage".into(), json!(s));
    }
    if let Some(a) = &hook.args {
        shape.insert("args".into(), json!(a));
    }
    Value::Object(shape)
}

/// One `[[hooks.<event>]]` group as a project `config.toml` would hold it, with `tweak` applied.
fn group(hook: &ResolvedCodexHook, ws: &str, tweak: Tweak) -> String {
    use navori_core::render::codex_hooks::codex_hook_command;
    let mut command = codex_hook_command(hook, ws);
    let mut timeout = hook.timeout.to_string();
    let mut matcher = hook.matcher.as_deref().map(quote);
    let mut status = hook.status_message.as_deref().map(quote);
    let mut kind = Some("\"command\"".to_owned());
    let mut command_line = true;
    let mut handlers = 1;
    match tweak {
        Tweak::Command => command.push_str(" --other"),
        Tweak::Timeout => timeout = (hook.timeout + 1).to_string(),
        Tweak::Matcher => matcher = Some(quote("changed")),
        Tweak::Status => status = Some(quote("changed")),
        Tweak::MatcherNumber => matcher = Some("1".to_owned()),
        Tweak::StatusNumber => status = Some("2".to_owned()),
        Tweak::TypeOther => kind = Some("\"http\"".to_owned()),
        Tweak::TypeMissing => kind = None,
        Tweak::TimeoutString => timeout = quote(&timeout),
        Tweak::TimeoutFloat => timeout = format!("{}.0", hook.timeout),
        Tweak::TimeoutMissing => timeout = String::new(),
        Tweak::CommandMissing => command_line = false,
        Tweak::ExtraHandler => handlers = 2,
        Tweak::NoHandlers => handlers = 0,
        Tweak::None | Tweak::Drop | Tweak::Duplicate => {}
    }
    let mut out = format!("[[hooks.{}]]\n", hook.event);
    if let Some(m) = matcher {
        out.push_str(&format!("matcher = {m}\n"));
    }
    for _ in 0..handlers {
        out.push_str(&format!("[[hooks.{}.hooks]]\n", hook.event));
        if let Some(kind) = &kind {
            out.push_str(&format!("type = {kind}\n"));
        }
        if command_line {
            out.push_str(&format!("command = {}\n", quote(&command)));
        }
        if !timeout.is_empty() {
            out.push_str(&format!("timeout = {timeout}\n"));
        }
        if let Some(s) = &status {
            out.push_str(&format!("statusMessage = {s}\n"));
        }
    }
    if handlers == 0 {
        out.push_str("hooks = []\n");
    }
    out.push('\n');
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    // Covers: R66
    #[test]
    fn project_check_matches_project_codex_hooks_match(
        mut hooks in prop::collection::vec(hook_strategy(), 0..5),
        tweaks in prop::collection::vec(tweak(), 5),
        ws in prop::sample::select(vec!["", "apps/web", "a b"]),
        shape in 0usize..4,
    ) {
        // Events appear in the order of their first row, as the TS compares them (D2 is tested
        // separately).
        let mut order: Vec<String> = Vec::new();
        for hook in &hooks {
            if !order.contains(&hook.event) { order.push(hook.event.clone()); }
        }
        hooks.sort_by_key(|h| order.iter().position(|e| *e == h.event));
        let mut text = String::new();
        for (hook, tweak) in hooks.iter().zip(tweaks.iter().cycle()) {
            match tweak {
                Tweak::Drop => {}
                Tweak::Duplicate => {
                    text.push_str(&group(hook, ws, Tweak::None));
                    text.push_str(&group(hook, ws, Tweak::None));
                }
                other => text.push_str(&group(hook, ws, *other)),
            }
        }
        match shape {
            1 => text.push_str("[hooks.state.x]\ntrusted_hash = \"y\"\n"),
            2 => text = "hooks = []\n".to_owned(),
            3 => text = "x = 1\n".to_owned(),
            _ => {}
        }
        let dir = ROOT.join(CASE.fetch_add(1, Ordering::Relaxed).to_string());
        std::fs::create_dir_all(&dir).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let path = dir.join("config.toml");
        std::fs::write(&path, &text).map_err(|e| TestCaseError::fail(e.to_string()))?;
        let rust = project_codex_hooks_match(&path, &hooks, ws);
        let ts = NODE
            .ask(&json!({
                "op": "match", "path": path,
                "hooks": hooks.iter().map(hook_json).collect::<Vec<_>>(), "ws": ws,
            }))
            .map_err(TestCaseError::fail)?;
        prop_assert_eq!(ts, json!(rust), "{}", text);
    }
}

// Covers: R66
#[test]
fn a_missing_project_file_matches_nothing_in_both() {
    let path = ROOT.join("missing/config.toml");
    let hook = ResolvedCodexHook {
        script: "a".to_owned(),
        event: "Stop".to_owned(),
        matcher: None,
        timeout: 5,
        status_message: None,
        args: None,
    };
    let ts = NODE
        .ask(&json!({ "op": "match", "path": path, "hooks": [hook_json(&hook)], "ws": "" }))
        .unwrap_or(Value::Null);
    assert_eq!(ts, json!(false));
    assert!(!project_codex_hooks_match(&path, &[hook], ""));
}

// Covers: R66
#[test]
fn the_order_between_events_is_the_declared_difference() {
    let make = |event: &str, script: &str| ResolvedCodexHook {
        script: script.to_owned(),
        event: event.to_owned(),
        matcher: None,
        timeout: 5,
        status_message: None,
        args: None,
    };
    let hooks = [make("SessionStart", "a"), make("Stop", "b")];
    // The file lists Stop before SessionStart.
    let text = format!(
        "{}{}",
        group(&hooks[1], "", Tweak::None),
        group(&hooks[0], "", Tweak::None)
    );
    let dir = ROOT.join("order");
    std::fs::create_dir_all(&dir).unwrap_or_default();
    let path = dir.join("config.toml");
    std::fs::write(&path, text).unwrap_or_default();
    let ts = NODE
        .ask(&json!({
            "op": "match", "path": path,
            "hooks": hooks.iter().map(hook_json).collect::<Vec<_>>(), "ws": "",
        }))
        .unwrap_or(Value::Null);
    assert_eq!(
        ts,
        json!(false),
        "the pinned TS compares the order between events"
    );
    assert!(
        project_codex_hooks_match(&path, &hooks, ""),
        "D2: per event only"
    );
}

/// The `codex` commands' differences from the pinned TS that no pure function shows: the prompt
/// defaults to no, a symlinked global is written through, an unreadable input aborts, the retired
/// subcommands exit 1 and the approval deadline runs in-process. Each one is pinned by a Rust test
/// (see the registry); this only guards that the entries exist while the parity tests above stay
/// clear of those inputs.
#[test]
fn the_cli_level_differences_are_declared() {
    assert!(support::declared("codex-trust-enter-is-no"));
    let through = support::declared("codex-trust-symlinked-global-written-through");
    assert!(through);
    assert!(support::declared("codex-trust-no-cwd-exits-1"));
    assert!(support::declared("codex-trust-aborts-instead-of-guessing"));
    assert!(support::declared("codex-retired-subcommands"));
    assert!(support::declared("codex-approval-deadline-in-process"));
}
