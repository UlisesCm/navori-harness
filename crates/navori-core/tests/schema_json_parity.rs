//! The committed JSON schemas in `apps/website/public/schema/` are the published contract for
//! editors; the Rust parsers are the real validation. Each test compares, in both directions, the
//! key set of every object the JSON declares and every enum's values (plus the defaults both sides
//! declare), and fails naming what exists on one side only. Round 1: the workspace manifest and the
//! init prompts; the config and preset schemas extend this file.

use std::collections::BTreeSet;

use navori_core::init::prompts::{
    BILINGUAL_KEYS, FILE_KEYS, KINDS, OPTION_KEYS, OPTIONAL_DEFAULT, PHASES, PROMPT_KEYS,
};
use navori_core::workspace::manifest::{
    COMMITS, DEFAULT_TICKETS_DIR, DEFAULTS_KEYS, LANGUAGES, PLUGIN_KEYS, REPO_KEYS, ROOT_KEYS,
    TICKETS_DIR_PATTERN,
};
use serde_json::Value;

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
