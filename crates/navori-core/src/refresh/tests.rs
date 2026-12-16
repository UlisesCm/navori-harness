//! `navori_core::refresh`: the diff, the gate and migration reconciliation, the raw/parsed split
//! and the aggregate of a render plan.
#![allow(clippy::expect_used, reason = "test assertions")]

use super::*;
use crate::config;
use crate::diagnose::detect::{
    ClaudeInfra, DetectedProject, Language, QualityGate, Sources, StackInfo,
};
use crate::js_json;
use crate::render::collect::DiskView;
use crate::render::command::{RenderOptions, plan_render};
use crate::render::library_skills::ActiveMigration;

fn detected() -> DetectedProject {
    DetectedProject {
        name: Some("demo".to_owned()),
        branch_base: None,
        existing_engines: Vec::new(),
        package_manager: None,
        monorepo: None,
        stack: StackInfo {
            language: Language::Unknown,
            framework: None,
            ui: None,
            forms: None,
            state: None,
            test: None,
            worker: None,
            deps: Vec::new(),
        },
        libraries: Vec::new(),
        migrations: Vec::new(),
        suggested_preset: "custom".to_owned(),
        suggested_preset_gap: None,
        quality_gate: None,
        claude_infra: ClaudeInfra {
            present: false,
            foreign_harness: false,
            agent_files: Vec::new(),
            skill_files: Vec::new(),
            has_settings: false,
            has_local_settings: false,
            has_claude_md: false,
            has_agents_md: false,
            has_checkpoints_md: false,
            has_feature_list: false,
            progress_files: 0,
            specs_dirs: 0,
            has_navori_config: false,
        },
        sources: Sources {
            name: None,
            branch_base: None,
            package_manager: None,
        },
    }
}

fn gate(fast: &str, full: &str) -> Option<QualityGate> {
    Some(QualityGate {
        fast: fast.to_owned(),
        full: full.to_owned(),
    })
}

fn parsed(text: &str) -> (Config, JsObject) {
    let config = config::read(text.as_bytes()).expect("config");
    let Some(JsValue::Object(raw)) = js_json::parse(text) else {
        panic!("raw config is not an object");
    };
    (config, raw)
}

const BASE: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;

/// `plan_refresh` without workspaces to re-scope.
fn plan_refresh(config: &Config, raw: &JsObject, detected: &DetectedProject) -> RefreshPlan {
    super::plan_refresh(config, raw, detected, &[]).expect("plan")
}

fn scanned(path: &str, libraries: &[&str], migs: &[(&str, &str)]) -> ScannedWorkspace {
    ScannedWorkspace {
        name: path.to_owned(),
        path: path.to_owned(),
        suggested_preset: "custom".to_owned(),
        framework: None,
        libraries: names(libraries),
        migrations: migs
            .iter()
            .map(|(legacy, preferred)| ActiveMigration {
                legacy: (*legacy).to_owned(),
                preferred: (*preferred).to_owned(),
                domain: "ui",
            })
            .collect(),
    }
}

fn mig(legacy: &str, preferred: &str) -> Migration {
    Migration {
        legacy: legacy.to_owned(),
        preferred: preferred.to_owned(),
        domain: "ui".to_owned(),
    }
}

fn names(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn gate_verdict_adopts_only_what_the_repo_gained() {
    // No gate, or one with no steps after trim (`" && "`): adopt.
    assert_eq!(gate_verdict(None, "a"), GateVerdict::Adopt);
    assert_eq!(gate_verdict(Some("  "), "a"), GateVerdict::Adopt);
    assert_eq!(gate_verdict(Some(" && "), "a"), GateVerdict::Adopt);
    // A proper subset of the detected steps: the repo gained one.
    assert_eq!(
        gate_verdict(Some("lint"), "lint && test"),
        GateVerdict::Adopt
    );
    // Same steps spelled differently, a stricter config and a divergence: the user's.
    assert_eq!(
        gate_verdict(Some("test && lint"), "lint&&test"),
        GateVerdict::Keep
    );
    assert_eq!(
        gate_verdict(Some("lint && test && e2e"), "lint && test"),
        GateVerdict::Keep
    );
    assert_eq!(
        gate_verdict(Some("bash x.sh"), "pnpm lint"),
        GateVerdict::Keep
    );
}

#[test]
fn same_set_is_length_plus_one_way_membership() {
    assert!(same_set(&names(&["x", "y"]), &names(&["x", "x"])));
    assert!(!same_set(&names(&["x", "x"]), &names(&["x", "y"])));
    assert!(!same_set(&names(&["x"]), &names(&["x", "y"])));
    assert!(same_set(&[], &[]));
    assert!(same_migrations(
        &[mig("a", "b"), mig("c", "d")],
        &[mig("a", "b"), mig("a", "b")]
    ));
    assert!(!same_migrations(
        &[mig("a", "b"), mig("a", "b")],
        &[mig("a", "b"), mig("c", "d")]
    ));
}

#[test]
fn merging_migrations_adopts_new_pairs_and_keeps_the_users() {
    let current = [mig("moment", "dayjs"), mig("gone", "newer")];
    let detected = [mig("moment", "date-fns"), mig("enzyme", "rtl")];
    let result = merge_library_migrations(&current, &detected);
    // Config entries first (the override and the legacy no longer detected survive), then the
    // brand-new pair.
    assert_eq!(
        result.merged,
        vec![
            mig("moment", "dayjs"),
            mig("gone", "newer"),
            mig("enzyme", "rtl")
        ]
    );
    assert_eq!(result.changed_overrides, vec![mig("moment", "dayjs")]);
}

#[test]
fn the_diff_reads_the_parsed_config_and_the_apply_writes_the_raw_one() {
    let (config, raw) = parsed(BASE);
    let mut det = detected();
    det.branch_base = Some("develop".to_owned());
    let diffs = diff_config(&config.data, &det);
    // `branchBase` is absent from the file: the diff reads the parsed default.
    assert_eq!(
        diffs,
        vec![ConfigDiff {
            field: "branchBase",
            before: "main".to_owned(),
            after: "develop".to_owned()
        }]
    );
    assert!(raw.get("branchBase").is_none());
    let mut next = raw.clone();
    apply_diffs(&mut next, &det, &diffs);
    assert_eq!(next.get("branchBase"), Some(&JsValue::string("develop")));
    // An empty detected base is falsy: no diff.
    det.branch_base = Some(String::new());
    assert!(diff_config(&config.data, &det).is_empty());
}

#[test]
fn each_gate_field_is_decided_and_applied_on_its_own() {
    let text = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","qualityGate":{"fast":"lint","full":"custom-full.sh"}}"#;
    let (config, raw) = parsed(text);
    let mut det = detected();
    det.quality_gate = gate("lint && types", "pnpm test");
    let diffs = diff_config(&config.data, &det);
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].field, "qualityGate.fast");
    let mut next = raw;
    apply_diffs(&mut next, &det, &diffs);
    let Some(JsValue::Object(gate)) = next.get("qualityGate") else {
        panic!("qualityGate");
    };
    assert_eq!(gate.get("fast"), Some(&JsValue::string("lint && types")));
    assert_eq!(gate.get("full"), Some(&JsValue::string("custom-full.sh")));
    let plan = plan_refresh(&config, &parsed(text).1, &det);
    assert_eq!(plan.infos.len(), 1, "{:?}", plan.infos);
    assert!(plan.infos[0].starts_with("qualityGate.full: keeping your value"));
}

#[test]
fn language_packages_and_libraries_diff_with_the_ts_texts() {
    let (config, _) = parsed(BASE);
    let mut det = detected();
    det.stack.language = Language::Ts;
    det.package_manager = Some("bun");
    det.libraries = names(&["react", "zod"]);
    det.migrations = vec![ActiveMigration {
        legacy: "moment".to_owned(),
        preferred: "dayjs".to_owned(),
        domain: "ui",
    }];
    det.suggested_preset = "web".to_owned();
    let fields: Vec<(&str, String, String)> = diff_config(&config.data, &det)
        .into_iter()
        .map(|d| (d.field, d.before, d.after))
        .collect();
    assert_eq!(
        fields,
        vec![
            ("preset", "custom".to_owned(), "web".to_owned()),
            ("packageManager", "(none)".to_owned(), "bun".to_owned()),
            (
                "project.libraries",
                "(none)".to_owned(),
                "react, zod".to_owned()
            ),
            (
                "project.libraryMigrations",
                "(none)".to_owned(),
                "moment→dayjs".to_owned()
            ),
            ("project.codeLanguage", "(none)".to_owned(), "ts".to_owned()),
        ]
    );
}

#[test]
fn dead_progress_keys_are_found_and_removed_from_the_new_raw() {
    let text = r#"{"name":"demo","preset":"custom","engines":["claude"],"progress":{"archiveAfterDays":3,"keep":1,"checkpointsDir":"x"}}"#;
    let (config, raw) = parsed(text);
    assert_eq!(
        dead_progress_keys(&raw),
        vec!["checkpointsDir", "archiveAfterDays"]
    );
    let plan = plan_refresh(&config, &raw, &detected());
    assert!(plan.will_write_config);
    let next = plan.new_raw.expect("new raw");
    let Some(JsValue::Object(progress)) = next.get("progress") else {
        panic!("progress");
    };
    assert!(!progress.has("checkpointsDir") && !progress.has("archiveAfterDays"));
    assert!(progress.has("keep"));
    // An array `progress` carries no key.
    let Some(JsValue::Object(arrays)) = js_json::parse(r#"{"progress":[]}"#) else {
        panic!("object");
    };
    assert!(dead_progress_keys(&arrays).is_empty());
}

#[test]
fn unconfigured_engines_are_reported_never_applied() {
    assert_eq!(
        unconfigured_engines(&names(&["claude"]), &["claude", "codex", "cursor"]),
        names(&["codex", "cursor"])
    );
    let (config, raw) = parsed(BASE);
    let mut det = detected();
    det.existing_engines = vec!["agents-md"];
    let plan = plan_refresh(&config, &raw, &det);
    assert!(!plan.will_write_config);
    assert!(plan.new_raw.is_none());
    assert_eq!(plan.infos.len(), 1);
    assert!(plan.infos[0].starts_with("engines: there is agents-md output on disk"));
}

#[test]
fn a_manual_migration_override_is_noted_with_the_detected_suggestion() {
    let text = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","project":{"libraryMigrations":[{"legacy":"moment","preferred":"dayjs","domain":"ui"}]}}"#;
    let (config, raw) = parsed(text);
    let mut det = detected();
    det.migrations = vec![ActiveMigration {
        legacy: "moment".to_owned(),
        preferred: "date-fns".to_owned(),
        domain: "ui",
    }];
    let plan = plan_refresh(&config, &raw, &det);
    assert_eq!(plan.infos.len(), 1, "{:?}", plan.infos);
    assert!(plan.infos[0].contains("moment→dayjs (detection suggests moment→date-fns)"));
    assert!(
        plan.diffs
            .iter()
            .all(|d| d.field != "project.libraryMigrations")
    );
}

#[test]
fn the_new_raw_drops_the_schema_and_keeps_the_key_order() {
    let text = r#"{"$schema":"x","name":"demo","zzz":1,"preset":"custom","engines":["claude"]}"#;
    let (config, raw) = parsed(text);
    let mut det = detected();
    det.package_manager = Some("npm");
    let plan = plan_refresh(&config, &raw, &det);
    let next = plan.new_raw.expect("new raw");
    let keys: Vec<String> = next
        .entries()
        .iter()
        .filter_map(|(k, _)| k.to_rust())
        .collect();
    assert_eq!(keys, ["name", "zzz", "preset", "engines", "packageManager"]);
}

struct Temp(std::path::PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("navori-refresh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_aggregate_scopes_each_engine_and_leaves_the_ignore_files_out() {
    let dir = Temp::new("aggregate");
    let (config, _) = parsed(
        r#"{"name":"demo","preset":"custom","engines":["claude","cursor"],"language":"en"}"#,
    );
    let plan = plan_render(
        &DiskView(&dir.0),
        &config,
        &dir.0,
        &RenderOptions::default(),
    )
    .expect("plan");
    let agg = aggregate(&plan);
    assert!(
        agg.writes
            .iter()
            .any(|w| w.scope == "root" && w.path == "CLAUDE.md")
    );
    assert!(agg.writes.iter().any(|w| w.scope == "root · cursor"));
    assert!(agg.writes.iter().all(|w| w.path != ".gitignore"));
    assert_eq!(agg.conflicts, 0);
}

#[test]
fn plan_refresh_up_to_date_needs_no_write_and_no_render_change() {
    let (config, raw) = parsed(BASE);
    let plan = plan_refresh(&config, &raw, &detected());
    assert!(plan.diffs.is_empty() && plan.infos.is_empty());
    assert!(plan.up_to_date(&Aggregated::default()));
    let stale = Aggregated {
        conflicts: 1,
        ..Aggregated::default()
    };
    assert!(!plan.up_to_date(&stale));
    let says = plan.preview_says(&stale);
    assert!(matches!(&says[0], Say::Info(t) if t == "Config is in sync with the repo"));
    assert!(matches!(&says[1], Say::Warn(_)));
}

#[test]
fn the_preview_lists_twelve_files_and_counts_the_rest() {
    let (config, raw) = parsed(BASE);
    let plan = plan_refresh(&config, &raw, &detected());
    let agg = Aggregated {
        writes: (0..14)
            .map(|i| AggregatedWrite {
                path: format!("f{i}"),
                status: "created",
                scope: "root".to_owned(),
            })
            .collect(),
        ..Aggregated::default()
    };
    let says = plan.preview_says(&agg);
    let Say::Info(text) = &says[1] else {
        panic!("files info");
    };
    assert!(text.starts_with("Files that would be updated (14):\n  ⇡ [root] f0 (created)"));
    assert!(text.ends_with("f11 (created)\n  … +2 more"));
}

const MONO: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","monorepo":{"enabled":false,"workspaces":[{"name":"web","path":"apps/web","libraries":["old"]},{"name":"gone","path":"apps/gone","libraries":["keep"]},{"name":"api","path":"apps/api"}]}}"#;

#[test]
fn workspace_scopes_follow_the_scan_and_leave_missing_paths_alone() {
    let (_, mut raw) = parsed(MONO);
    let found = [
        scanned("apps/web", &["react"], &[("moment", "dayjs")]),
        scanned("apps/api", &[], &[]),
    ];
    assert_eq!(refresh_workspace_scopes(&mut raw, &found), Some(true));
    let text = JsValue::Object(raw.clone()).stringify(None).expect("json");
    assert!(text.contains(r#""libraries":["react"]"#), "{text}");
    assert!(text.contains(r#""libraryMigrations":[{"legacy":"moment""#));
    assert!(
        text.contains(r#""libraries":["keep"]"#),
        "missing path stays"
    );
    // Already scoped: a second pass changes nothing.
    assert_eq!(refresh_workspace_scopes(&mut raw, &found), Some(false));
}

#[test]
fn an_empty_scan_drops_the_stale_keys_and_a_config_without_workspaces_is_untouched() {
    let (_, mut raw) = parsed(MONO);
    let found = [scanned("apps/web", &[], &[])];
    assert_eq!(refresh_workspace_scopes(&mut raw, &found), Some(true));
    let text = JsValue::Object(raw).stringify(None).expect("json");
    assert!(!text.contains("old"), "{text}");
    let (_, mut plain) = parsed(BASE);
    assert_eq!(refresh_workspace_scopes(&mut plain, &found), Some(false));
}

#[test]
fn rehoming_writes_the_config_and_replaces_the_in_sync_notice() {
    let (config, raw) = parsed(MONO);
    let found = [scanned("apps/web", &["react"], &[])];
    let plan = super::plan_refresh(&config, &raw, &detected(), &found).expect("plan");
    assert!(plan.ws_scopes_changed && plan.will_write_config);
    assert!(plan.new_raw.is_some());
    let says = plan.preview_says(&Aggregated::default());
    assert_eq!(says.len(), 1, "{says:?}");
    assert!(matches!(&says[0], Say::Info(t) if t.starts_with("Re-homed per-workspace")));
    assert!(!plan.up_to_date(&Aggregated::default()));
}

#[test]
fn the_aggregate_lists_each_workspace_after_the_root() {
    let dir = Temp::new("aggregate-ws");
    std::fs::create_dir_all(dir.0.join("apps/web")).expect("mkdir");
    let (config, _) = parsed(
        r#"{"name":"demo","preset":"custom","engines":["claude","cursor"],"language":"en","monorepo":{"enabled":true,"workspaceHarness":"full","workspaces":[{"name":"web","path":"apps/web"},{"name":"gone","path":"apps/gone"}]}}"#,
    );
    let options = RenderOptions {
        workspaces: crate::render::monorepo::WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    let plan = plan_render(&DiskView(&dir.0), &config, &dir.0, &options).expect("plan");
    let agg = aggregate(&plan);
    let scopes: Vec<&str> = agg.writes.iter().map(|w| w.scope.as_str()).collect();
    let first_ws = scopes
        .iter()
        .position(|s| s.starts_with("web"))
        .expect("web");
    assert!(scopes[..first_ws].iter().all(|s| s.starts_with("root")));
    assert!(
        scopes.contains(&"web · cursor") || scopes.contains(&"web"),
        "{scopes:?}"
    );
    assert!(scopes.iter().all(|s| !s.starts_with("gone")), "{scopes:?}");
}
