//! The registry of declared divergences (`scripts/js/rust-oracle/divergences.json`) and the parity
//! tests agree: a test that calls `support::declared("<id>")` names an entry, and every `module`
//! entry lists exactly the test files that call it. The static rules (post-pin commit, Rust test
//! per entry) are `scripts/js/rust-oracle/divergences.mjs`.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn registry() -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/js/rust-oracle/divergences.json");
    let text = fs::read_to_string(&path).expect("read divergences.json");
    serde_json::from_str::<Value>(&text)
        .expect("parse divergences.json")
        .as_array()
        .expect("divergences.json is an array")
        .clone()
}

/// `(file stem, id)` of every `declared("<id>")` call in the parity tests.
fn calls() -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let entries = fs::read_dir(tests_dir()).expect("read tests dir");
    for entry in entries {
        let path = entry.expect("dir entry").path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        if stem == "divergences_registry" {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read test file");
        for part in text.split("support::declared(\"").skip(1) {
            if let Some(id) = part.split('"').next() {
                found.insert((stem.clone(), id.to_owned()));
            }
        }
    }
    found
}

#[test]
fn every_declared_call_names_an_entry_that_lists_its_file() {
    let entries = registry();
    for (file, id) in calls() {
        let entry = entries
            .iter()
            .find(|e| e["id"] == id.as_str())
            .unwrap_or_else(|| {
                panic!("{file}.rs calls declared(\"{id}\"): no such registry entry")
            });
        assert_eq!(
            entry["kind"], "module",
            "{id}: declared() is for module entries"
        );
        assert!(
            entry["tests"]
                .as_array()
                .is_some_and(|t| t.iter().any(|name| name == file.as_str())),
            "{file}.rs calls declared(\"{id}\") but the entry does not list it in `tests`"
        );
    }
}

#[test]
fn every_module_entry_is_called_by_each_test_it_lists() {
    let calls = calls();
    for entry in registry().iter().filter(|e| e["kind"] == "module") {
        let id = entry["id"].as_str().expect("entry id");
        for name in entry["tests"].as_array().expect("tests array") {
            let name = name.as_str().expect("test name");
            assert!(
                calls.contains(&(name.to_owned(), id.to_owned())),
                "entry {id} lists {name}.rs, which never calls declared(\"{id}\")"
            );
        }
    }
}
