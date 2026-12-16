//! A `settings.json` / `.mcp.json` that does not parse. `navori render` and `sync` delegate it
//! (the native render never overwrites or repairs it); a dry count (`doctor`, `status`) plans it
//! as skipped, as the TS does, and still counts the rest.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
#![allow(
    clippy::expect_used,
    reason = "a failed fixture step is the test failing"
)]

use std::path::{Path, PathBuf};

use navori_core::config;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{RenderOptions, RenderPlan, plan_render};

const CONFIG: &str = r#"{
  "name": "demo",
  "preset": "custom",
  "language": "en",
  "engines": ["claude"]
}"#;

fn fixture(tag: &str, corrupt: &str, junk: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("navori-corrupt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".claude")).expect("fixture dir");
    std::fs::write(root.join("navori.config.json"), CONFIG).expect("config");
    std::fs::write(root.join(corrupt), junk).expect("corrupt file");
    root
}

fn plan(root: &Path, tolerate: bool) -> Result<RenderPlan, ()> {
    let config = config::read(&std::fs::read(root.join("navori.config.json")).expect("config"))
        .expect("config parses");
    let options = RenderOptions {
        tolerate_corrupt_json: tolerate,
        ..RenderOptions::default()
    };
    plan_render(&DiskView(root), &config, root, &options).map_err(|_| ())
}

fn written(plan: &RenderPlan) -> Vec<String> {
    plan.claude
        .as_ref()
        .expect("claude plan")
        .pending
        .iter()
        .map(|w| w.rel_path.clone())
        .collect()
}

#[test]
fn a_corrupt_file_delegates_the_render_and_is_left_as_it_was() {
    for (tag, corrupt) in [("settings", ".claude/settings.json"), ("mcp", ".mcp.json")] {
        let root = fixture(tag, corrupt, "{ not json");
        assert!(plan(&root, false).is_err(), "{corrupt} must delegate");
        assert_eq!(
            std::fs::read_to_string(root.join(corrupt)).expect("read"),
            "{ not json",
            "{corrupt} must not change"
        );
    }
}

#[test]
fn a_dry_count_skips_the_corrupt_file_and_still_counts_the_rest() {
    for (tag, corrupt) in [
        ("settings-dry", ".claude/settings.json"),
        ("mcp-dry", ".mcp.json"),
    ] {
        let root = fixture(tag, corrupt, "{ not json");
        let plan = plan(&root, true).expect("counts");
        let paths = written(&plan);
        assert!(
            !paths.iter().any(|p| p == corrupt),
            "{corrupt} is skipped, not written: {paths:?}"
        );
        assert!(
            paths.iter().any(|p| p == "CLAUDE.md"),
            "the rest of the render still counts: {paths:?}"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(corrupt)).expect("read"),
            "{ not json"
        );
    }
}

#[test]
fn empty_and_bom_files_are_skipped_but_unmodeled_json_delegates() {
    // `JSON.parse` throws on an empty file and on a BOM: skipped, as the TS does.
    for (tag, junk) in [("empty", ""), ("bom", "\u{feff}{}")] {
        for corrupt in [".claude/settings.json", ".mcp.json"] {
            let root = fixture(&format!("{tag}-{}", corrupt.len()), corrupt, junk);
            let plan = plan(&root, true).expect("counts");
            assert!(
                !written(&plan).iter().any(|p| p == corrupt),
                "{tag} {corrupt}"
            );
        }
    }
    // Valid JSON the port cannot model (a lone surrogate, `__proto__`): the TS parses and counts
    // it, so the dry count must delegate rather than skip.
    for (tag, junk) in [
        ("surrogate", r#"{"a":"\ud800"}"#),
        ("proto", r#"{"__proto__":{}}"#),
    ] {
        for corrupt in [".claude/settings.json", ".mcp.json"] {
            let root = fixture(&format!("{tag}-{}", corrupt.len()), corrupt, junk);
            assert!(plan(&root, true).is_err(), "{tag} {corrupt} must delegate");
        }
    }
}
