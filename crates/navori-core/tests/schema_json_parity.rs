//! The committed JSON schemas in `apps/website/public/schema/` are the published contract for
//! editors; the Rust parsers are the real validation. Each test compares, in both directions, the
//! key set of every object the JSON declares and every enum's values (plus the defaults both sides
//! declare), and fails naming what exists on one side only. Round 1: the workspace manifest and the
//! init prompts. Round 2 (the TS generator is gone, so these files are versioned by hand): the
//! config and preset schemas and `scripts/py/activation-aliases.json`; the classify rules JSON and
//! shell partial are covered in `source_classify_artifacts.rs`.
// The config probe document is one large `json!` literal.
#![recursion_limit = "256"]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::collections::BTreeSet;

use navori_core::init::prompts::{
    BILINGUAL_KEYS, FILE_KEYS, KINDS, OPTION_KEYS, OPTIONAL_DEFAULT, PHASES, PROMPT_KEYS,
};
use navori_core::js_json::JsValue;
use navori_core::render::presets::load_preset;
use navori_core::render::retirements::{RETIRED_AGENTS, RETIRED_SKILLS, Retired};
use navori_core::workspace::manifest::{
    COMMITS, DEFAULT_TICKETS_DIR, DEFAULTS_KEYS, LANGUAGES, PLUGIN_KEYS, REPO_KEYS, ROOT_KEYS,
    TICKETS_DIR_PATTERN,
};
use serde_json::{Value, json};

fn schema(file: &str) -> Value {
    let path = format!(
        "{}/../../apps/website/public/schema/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {path}: {e}"))
}

fn node<'a>(value: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(value, |at, key| &at[*key])
}

fn json_keys(object_schema: &Value, at: &str) -> BTreeSet<String> {
    object_schema["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("{at}: no `properties` object"))
        .keys()
        .cloned()
        .collect()
}

fn json_enum(property: &Value, at: &str) -> BTreeSet<String> {
    property["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("{at}: no `enum`"))
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_owned())
        .collect()
}

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|v| (*v).to_owned()).collect()
}

/// Reports every difference of one two-sided set at once, naming the side that lacks each item.
fn diff(at: &str, json: &BTreeSet<String>, rust: &BTreeSet<String>, problems: &mut Vec<String>) {
    for item in json.difference(rust) {
        problems.push(format!(
            "{at}: `{item}` is in the JSON schema but not in Rust"
        ));
    }
    for item in rust.difference(json) {
        problems.push(format!(
            "{at}: `{item}` is in Rust but not in the JSON schema"
        ));
    }
}

fn keys(at: &str, object_schema: &Value, rust: &[&str], problems: &mut Vec<String>) {
    diff(at, &json_keys(object_schema, at), &set(rust), problems);
}

fn enum_of(at: &str, property: &Value, rust: &[&str], problems: &mut Vec<String>) {
    diff(at, &json_enum(property, at), &set(rust), problems);
}

fn finish(problems: Vec<String>) {
    assert!(
        problems.is_empty(),
        "schema drift:\n{}",
        problems.join("\n")
    );
}

#[test]
fn workspace_schema_matches_manifest_rs() {
    let json = schema("navori.workspace.v1.json");
    let mut problems = Vec::new();
    keys("workspace", &json, &ROOT_KEYS, &mut problems);
    let defaults = node(&json, &["properties", "defaults"]);
    keys(
        "workspace.defaults",
        defaults,
        &DEFAULTS_KEYS,
        &mut problems,
    );
    let default_props = node(defaults, &["properties"]);
    enum_of(
        "workspace.defaults.commits",
        &default_props["commits"],
        &COMMITS,
        &mut problems,
    );
    enum_of(
        "workspace.defaults.language",
        &default_props["language"],
        &LANGUAGES,
        &mut problems,
    );
    keys(
        "workspace.defaults.plugins.*",
        node(&default_props["plugins"], &["additionalProperties"]),
        &PLUGIN_KEYS,
        &mut problems,
    );
    keys(
        "workspace.repos[]",
        node(&json, &["properties", "repos", "items"]),
        &REPO_KEYS,
        &mut problems,
    );
    let tickets = node(&json, &["properties", "ticketsDir"]);
    if tickets["default"] != DEFAULT_TICKETS_DIR {
        problems.push(format!(
            "workspace.ticketsDir: JSON default {} differs from Rust `{DEFAULT_TICKETS_DIR}`",
            tickets["default"]
        ));
    }
    if tickets["pattern"] != TICKETS_DIR_PATTERN {
        problems.push(format!(
            "workspace.ticketsDir: JSON pattern {} differs from Rust `{TICKETS_DIR_PATTERN}`",
            tickets["pattern"]
        ));
    }
    finish(problems);
}

#[test]
fn prompts_schema_matches_prompts_rs() {
    let json = schema("prompts.v1.json");
    let mut problems = Vec::new();
    keys("prompts", &json, &FILE_KEYS, &mut problems);
    let prompt = node(&json, &["properties", "prompts", "items"]);
    keys("prompts[]", prompt, &PROMPT_KEYS, &mut problems);
    let props = node(prompt, &["properties"]);
    let phases: Vec<&str> = PHASES.iter().map(|(n, _)| *n).collect();
    let kinds: Vec<&str> = KINDS.iter().map(|(n, _)| *n).collect();
    enum_of("prompts[].phase", &props["phase"], &phases, &mut problems);
    enum_of("prompts[].type", &props["type"], &kinds, &mut problems);
    keys(
        "prompts[].question",
        &props["question"],
        &BILINGUAL_KEYS,
        &mut problems,
    );
    let option = node(&props["options"], &["items"]);
    keys("prompts[].options[]", option, &OPTION_KEYS, &mut problems);
    keys(
        "prompts[].options[].label",
        node(option, &["properties", "label"]),
        &BILINGUAL_KEYS,
        &mut problems,
    );
    if props["optional"]["default"] != OPTIONAL_DEFAULT {
        problems.push(format!(
            "prompts[].optional: JSON default {} differs from Rust `{OPTIONAL_DEFAULT}`",
            props["optional"]["default"]
        ));
    }
    finish(problems);
}

#[test]
fn diff_names_a_key_present_on_one_side_only() {
    let json = set(&["a", "b"]);
    let rust = set(&["b", "c"]);
    let mut problems = Vec::new();
    diff("x", &json, &rust, &mut problems);
    assert_eq!(
        problems,
        [
            "x: `a` is in the JSON schema but not in Rust",
            "x: `c` is in Rust but not in the JSON schema",
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Config, preset and activation-aliases (round 2). Their Rust parsers are imperative (`Shape`
// builders with no key list to import), so these tests probe the parser instead of a constant:
// a maximal document that carries every key the JSON declares goes through the real parser, and
// the parsed output is compared with the schema level by level. A key the parser drops (strip
// objects) or defaults on its own shows up as drift on that side. The one blind spot is a
// Rust-only *optional* key: it never appears in the output of a document that does not carry it.
// ---------------------------------------------------------------------------------------------

fn repo_json(rel: &str) -> Value {
    let path = format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {path}: {e}"))
}

/// A parser output (`JsValue`) as a `serde_json` value, to compare it with the schema.
fn to_value(value: &JsValue) -> Value {
    let text = value.stringify(None).expect("parser output stringifies");
    serde_json::from_str(&text).expect("parser output is JSON")
}

/// `NavoriConfigSchema.safeParse(raw).data`, as the native `readConfig` returns it.
fn parse_config(raw: &Value) -> Value {
    let config = navori_core::config::read(raw.to_string().as_bytes())
        .unwrap_or_else(|why| panic!("Rust rejects the probe config {raw}: {why:?}"));
    to_value(&config.data)
}

/// `loadPreset` over a throwaway repo root that holds `raw` as a local preset.
fn parse_preset(raw: &Value) -> Value {
    let root = std::env::temp_dir().join(format!("navori-schema-parity-{}", std::process::id()));
    let dir = root.join(".navori/presets/probe");
    navori_core::fs_write::create_dir_all(&dir).expect("create probe preset dir");
    navori_core::fs_write::write(dir.join("probe.json"), raw.to_string())
        .expect("write probe preset");
    let loaded = load_preset("probe", &root);
    navori_core::fs_write::remove_dir_all(&root).expect("remove own probe dir");
    let loaded = loaded
        .unwrap_or_else(|_| panic!("Rust rejects the probe preset {raw}"))
        .expect("probe preset resolves");
    to_value(&loaded.def)
}

/// Walks the schema next to the maximal document that was fed in and what the parser returned.
fn compare(at: &str, json: &Value, fixture: &Value, output: &Value, problems: &mut Vec<String>) {
    if let Some(properties) = json["properties"].as_object() {
        let (Some(input), Some(parsed)) = (fixture.as_object(), output.as_object()) else {
            problems.push(format!("{at}: the probe document has no object here"));
            return;
        };
        for key in properties.keys() {
            if !input.contains_key(key) {
                problems.push(format!(
                    "{at}.{key}: the JSON schema declares it but the probe document lacks it \
                     (extend the fixture, then see whether Rust models it)"
                ));
            } else if !parsed.contains_key(key) {
                problems.push(format!(
                    "{at}.{key}: is in the JSON schema but not in Rust (the parser drops it)"
                ));
            }
        }
        for key in parsed.keys().filter(|k| !properties.contains_key(*k)) {
            problems.push(format!("{at}.{key}: is in Rust but not in the JSON schema"));
        }
        for (key, sub) in properties {
            if let (Some(f), Some(o)) = (input.get(key), parsed.get(key)) {
                compare(&format!("{at}.{key}"), sub, f, o, problems);
            }
        }
    }
    if let (Some(items), Some(f), Some(o)) = (json.get("items"), fixture.get(0), output.get(0)) {
        compare(&format!("{at}[]"), items, f, o, problems);
    }
    if let (Some(values), Some(f), Some(o)) = (
        json["additionalProperties"]
            .as_object()
            .filter(|v| !v.is_empty()),
        fixture.as_object().and_then(|m| m.values().next()),
        output.as_object().and_then(|m| m.values().next()),
    ) {
        compare(
            &format!("{at}.*"),
            &Value::Object(values.clone()),
            f,
            o,
            problems,
        );
    }
}

/// Every `default` the JSON declares must be what the parser fills in when the key is absent.
/// `exempt` names the paths where Rust deliberately differs, each with its reason at the call.
fn check_defaults(
    at: &str,
    json: &Value,
    output: &Value,
    exempt: &[&str],
    problems: &mut Vec<String>,
) {
    let Some(properties) = json["properties"].as_object() else {
        return;
    };
    for (key, sub) in properties {
        let path = if at.is_empty() {
            key.clone()
        } else {
            format!("{at}.{key}")
        };
        match (sub.get("default"), output.get(key)) {
            (Some(_), _) if exempt.contains(&path.as_str()) => {}
            (Some(default), Some(got)) if default != got => problems.push(format!(
                "{path}: JSON default {default} differs from Rust `{got}`"
            )),
            (Some(default), None) => problems.push(format!(
                "{path}: JSON declares default {default} but Rust does not produce the key"
            )),
            _ => {}
        }
        if let Some(parsed) = output.get(key).filter(|v| v.is_object()) {
            check_defaults(&path, sub, parsed, exempt, problems);
        }
    }
}

/// Every value of every scalar (or array-of-scalar) `enum` reachable through `properties` must
/// survive the parser untouched when the probe document carries it.
fn check_enums(
    json: &Value,
    path: &mut Vec<String>,
    fixture: &Value,
    parse: &dyn Fn(&Value) -> Value,
    problems: &mut Vec<String>,
) {
    let Some(properties) = json["properties"].as_object() else {
        return;
    };
    for (key, sub) in properties {
        path.push(key.clone());
        let (values, wrap) = match (sub["enum"].as_array(), sub["items"]["enum"].as_array()) {
            (Some(values), _) => (values.as_slice(), false),
            (None, Some(values)) => (values.as_slice(), true),
            _ => (&[][..], false),
        };
        for value in values {
            let probe = if wrap {
                Value::Array(vec![value.clone()])
            } else {
                value.clone()
            };
            let mut doc = fixture.clone();
            let mut at = &mut doc;
            for step in path.iter() {
                at = &mut at[step.as_str()];
            }
            *at = probe.clone();
            let out = parse(&doc);
            let mut got = &out;
            for step in path.iter() {
                got = &got[step.as_str()];
            }
            if *got != probe {
                problems.push(format!(
                    "{}: JSON enum value {value} does not survive the Rust parser (got {got})",
                    path.join(".")
                ));
            }
        }
        check_enums(sub, path, fixture, parse, problems);
        path.pop();
    }
}

/// A document with every path the config schema declares and a valid sample value for each. A
/// property the schema gains must be added here, which is what makes the test fail loudly.
fn config_fixture() -> Value {
    let gate = json!({
        "fast": "bun run check:fast", "full": "bun run check", "scoped": "bun run check:scoped",
        "affected": "bun run check:affected", "docs": "bun run check:docs",
        "nativeHooks": true,
        "ci": {
            "workflow": ".github/workflows/ci.yml", "jobs": ["check"], "label": "ci",
            "untrustedPaths": ["src/"], "hookPaths": [".claude/hooks/"],
            "hooksCommand": "bun run check:hooks"
        }
    });
    let roles = [
        "orchestrator",
        "implementer",
        "reviewer",
        "scout",
        "auditor",
        "publisher",
        "scribe",
        "architect",
    ];
    let mut models: serde_json::Map<String, Value> = roles
        .iter()
        .map(|r| ((*r).to_owned(), json!("opus")))
        .collect();
    let effort: serde_json::Map<String, Value> = roles
        .iter()
        .map(|r| ((*r).to_owned(), json!("high")))
        .collect();
    models.insert(
        "codexProfiles".into(),
        json!({"fast": {"model": "gpt-5", "effort": "low"}}),
    );
    models.insert(
        "codexMap".into(),
        json!({"opus": "a", "sonnet": "b", "haiku": "c"}),
    );
    models.insert(
        "piMap".into(),
        json!({"opus": "p/a", "sonnet": "p/b", "haiku": "p/c"}),
    );
    json!({
        "$schema": "https://example.test/navori.config.v1.json",
        "name": "probe", "version": "1.0.0", "harnessVersion": "1.0.0", "workspace": "ws",
        "engines": ["claude"], "preset": "custom", "language": "en", "branchBase": "main",
        "gitignoreHarness": "off", "prTarget": "dev", "commits": "free",
        "qualityGate": gate,
        "hooks": {"verifyOnStop": true, "modelAdvisor": true, "auditMode": true},
        "audit": {"mode": "always"},
        "packageManager": "bun",
        "sdd": {
            "deliveries": {"splitMinTasks": 3, "splitMinLoc": 300, "maxPrsPerSpec": 4},
            "enabled": true, "specsDir": "specs", "applyWhen": ["a"], "doesNotApplyTo": ["b"]
        },
        "harness": {
            "orchestrator": true, "implementer": true, "reviewer": true, "scout": true,
            "auditor": true, "publisher": true, "scribe": true, "scribeOwnsMarkdown": true,
            "planTiers": true, "codexIntegration": true, "masterPlan": true, "authoring": true,
            "sessionState": true, "compactAdviceTokens": 1000
        },
        "models": models,
        "effort": effort,
        "plugins": {"engram": {"enabled": true, "nativeHook": true}},
        "claudePlugins": {"plugin@market": true},
        "blocks": {"exclude": ["x"]},
        "progress": {"dir": "progress", "currentFile": "current.md", "historyFile": "history.md"},
        "project": {
            "legacyPaths": ["a"], "criticalAreas": ["b"], "criticalPaths": ["c"],
            "testRunner": "vitest", "posture": "p", "reviewRigor": "r",
            "architectureRule": "ar", "testsForNewCode": "t", "testsExclude": ["e"],
            "localSkills": ["l"], "foreignHarness": {"acknowledged": ["f"]},
            "libraries": ["lib"], "extraLibraries": ["xl"],
            "libraryMigrations": [{"legacy": "a", "preferred": "b", "domain": "d"}],
            "codeLanguage": "ts"
        },
        "monorepo": {
            "enabled": true, "tool": "pnpm", "workspaceHarness": "full",
            "workspaces": [{
                "name": "api", "path": "apps/api", "preset": "custom", "qualityGate": gate,
                "libraries": ["lib"], "extraLibraries": ["xl"],
                "libraryMigrations": [{"legacy": "a", "preferred": "b", "domain": "d"}]
            }]
        }
    })
}

/// `audit` and `hooks.auditMode` were retired: the Rust parser keeps them verbatim when a config
/// still carries them and never injects a default, while the published schema (generated from the
/// TS zod definition, which still declares them) defaults both. The schema is the side that lags.
const RETIRED_DEFAULTS: [&str; 2] = ["audit", "hooks.auditMode"];

#[test]
fn config_schema_matches_config_rs() {
    let json = schema("navori.config.v1.json");
    let fixture = config_fixture();
    let mut problems = Vec::new();
    compare(
        "config",
        &json,
        &fixture,
        &parse_config(&fixture),
        &mut problems,
    );
    // Sections present but empty, so every nested default is filled in.
    let sparse = parse_config(&json!({
        "name": "probe", "engines": ["claude"], "preset": "custom",
        "hooks": {}, "sdd": {}, "harness": {}, "blocks": {}, "progress": {}, "project": {},
        "monorepo": {"enabled": true}
    }));
    check_defaults("", &json, &sparse, &RETIRED_DEFAULTS, &mut problems);
    check_enums(
        &json,
        &mut Vec::new(),
        &fixture,
        &parse_config,
        &mut problems,
    );
    finish(problems);
}

/// A preset with every path the preset schema declares.
fn preset_fixture() -> Value {
    let file = json!({
        "id": "a", "relPath": "agents/a.md", "destRelPath": ".claude/agents/a.md", "condition": "c"
    });
    json!({
        "id": "probe", "displayName": "Probe", "extends": "core",
        "extras": {
            "managed": [{"id": "m", "relPath": "managed/m.md"}],
            "agents": [file], "skills": [file], "hooks": [file]
        },
        "invariants": ["never"], "libraries": ["react"]
    })
}

#[test]
fn preset_schema_matches_presets_rs() {
    let json = schema("navori.preset.v1.json");
    let fixture = preset_fixture();
    let mut problems = Vec::new();
    compare(
        "preset",
        &json,
        &fixture,
        &parse_preset(&fixture),
        &mut problems,
    );
    let minimal = parse_preset(&json!({"id": "probe", "displayName": "Probe"}));
    check_defaults("", &json, &minimal, &[], &mut problems);
    check_enums(
        &json,
        &mut Vec::new(),
        &fixture,
        &parse_preset,
        &mut problems,
    );
    finish(problems);
}

/// The ids a retired list renamed (retired with a successor), keyed to that successor.
fn renamed(retired: &[Retired]) -> Vec<(String, String)> {
    retired
        .iter()
        .filter_map(|r| Some((r.id.to_owned(), r.successor?.to_owned())))
        .collect()
}

/// `scripts/py/activation-aliases.json` is derived from the retired-id registries: every renamed
/// id lands either in the alias map or in the reasoned `excluded*` list. Only that id/successor
/// half has a Rust model (`retirements.rs`). Which side an id lands on, its reason, and the role
/// alias target (the TS `harnessKey`, not the successor) are TS-side decisions Rust does not
/// carry, so they are not checked here.
#[test]
fn activation_aliases_cover_the_renamed_retirees() {
    let json = repo_json("scripts/py/activation-aliases.json");
    let mut problems = Vec::new();
    for (kind, aliases, excluded, rust) in [
        (
            "skill",
            "skillAliases",
            "excludedSkillAliases",
            renamed(RETIRED_SKILLS),
        ),
        (
            "role",
            "roleAliases",
            "excludedRoleAliases",
            renamed(RETIRED_AGENTS),
        ),
    ] {
        let mut listed: BTreeSet<String> = json[aliases]
            .as_object()
            .unwrap_or_else(|| panic!("{aliases} is not an object"))
            .keys()
            .cloned()
            .collect();
        for entry in json[excluded].as_array().expect("excluded list") {
            let id = entry["id"].as_str().unwrap_or_default().to_owned();
            let successor = entry["successor"].as_str().unwrap_or_default();
            if let Some((_, expected)) = rust.iter().find(|(r, _)| *r == id)
                && expected != successor
            {
                problems.push(format!(
                    "{kind} `{id}`: JSON successor `{successor}` differs from Rust `{expected}`"
                ));
            }
            listed.insert(id);
        }
        if kind == "skill" {
            for (id, expected) in &rust {
                if let Some(target) = json[aliases].get(id).and_then(Value::as_str)
                    && target != expected
                {
                    problems.push(format!(
                        "skill `{id}`: JSON alias `{target}` differs from Rust successor `{expected}`"
                    ));
                }
            }
        }
        let rust_ids: BTreeSet<String> = rust.into_iter().map(|(id, _)| id).collect();
        diff(
            &format!("{kind} aliases"),
            &listed,
            &rust_ids,
            &mut problems,
        );
    }
    finish(problems);
}
