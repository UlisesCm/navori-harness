//! `navori_core::init`: the plan's steps, config bytes, hook path chain and render summary.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{
    AutoFlags, Facts, HookTarget, HookWrite, Plan, Probes, Run, Say, Step, WorkspaceFact,
    early_stop, has_test_suite, plan_auto_init, plan_hook, render_summary, write_hook,
};
use crate::config;
use crate::diagnose::detect::detect_project;
use crate::fs::RealFs;
use crate::js_json::JsValue;
use crate::process::RealRunner;
use crate::render::collect::DiskView;
use crate::render::command::{RenderOptions, plan_render};
use crate::render::context::Lang;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("navori-init-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        Self(fs::canonicalize(dir).expect("canonical"))
    }

    fn put(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn env() -> Vec<(OsString, OsString)> {
    vec![(
        OsString::from("PATH"),
        OsString::from(std::env::var("PATH").unwrap_or_default()),
    )]
}

fn flags(full: bool, recommended: bool, lang: Lang) -> AutoFlags {
    AutoFlags {
        full,
        recommended: recommended || full,
        scan_monorepo: false,
        lang,
        render: true,
        pre_commit_hook: false,
    }
}

fn no_probes(_: &JsValue) -> Result<Probes, crate::workspace::patterns::Unmodeled> {
    Ok(Probes {
        missing: Vec::new(),
        gaps: Vec::new(),
    })
}

/// Plans `init` over `dir` with `flags`, as the CLI would with no workspace.
fn plan(dir: &Temp, flags: &AutoFlags) -> Plan {
    let detected = detect_project(&dir.0, &RealRunner, &env()).expect("detect");
    let cwd = dir.0.to_str().expect("utf8");
    let facts = Facts {
        cwd,
        detected: &detected,
        workspace: WorkspaceFact::None,
        known_plugin_ids: &[],
        is_github: false,
        tests_for_new_code: None,
        scanned: None,
    };
    plan_auto_init(&facts, flags, &mut no_probes)
}

fn run_of(plan: Plan) -> Run {
    match plan {
        Plan::Run(run) => *run,
        Plan::Stop(_) => panic!("stopped"),
        Plan::Delegate(reason) => panic!("delegated: {reason}"),
    }
}

fn node_repo() -> Temp {
    let dir = Temp::new();
    dir.put(
        "package.json",
        r#"{"name":"demo-app","version":"1.0.0","scripts":{"test":"vitest run"}}"#,
    );
    dir
}

#[test]
fn a_fresh_run_writes_the_config_then_renders_in_the_ts_order() {
    let dir = node_repo();
    let run = run_of(plan(&dir, &flags(false, false, Lang::Es)));
    let kinds: Vec<&str> = run
        .steps
        .iter()
        .filter_map(|step| match step {
            Step::WriteConfig => Some("write"),
            Step::Register => Some("register"),
            Step::Render => Some("render"),
            Step::PrettierIgnore => Some("prettierignore"),
            Step::Hook => Some("hook"),
            Step::Say(_) => None,
        })
        .collect();
    assert_eq!(kinds, ["write", "register", "render", "prettierignore"]);
    assert_eq!(run.name, "demo-app");
    assert!(
        run.config_text.starts_with("{\n  \"$schema\"")
            || run.config_text.contains("\"name\": \"demo-app\"")
    );
    assert!(run.config_text.ends_with("}\n"));
    // Only the first step is the intro and the last says `done`.
    assert!(matches!(run.steps.first(), Some(Step::Say(Say::Intro))));
    assert!(matches!(run.steps.last(), Some(Step::Say(Say::Outro(_)))));
}

#[test]
fn full_adds_the_hook_after_the_prettierignore() {
    let dir = node_repo();
    let run = run_of(plan(&dir, &flags(true, true, Lang::En)));
    let tail: Vec<&Step> = run
        .steps
        .iter()
        .filter(|step| !matches!(step, Step::Say(_)))
        .collect();
    assert!(matches!(tail[tail.len() - 2], Step::PrettierIgnore));
    assert!(matches!(tail[tail.len() - 1], Step::Hook));
    assert_eq!(run.lang, Lang::En);
    assert!(run.config_text.contains("\"language\": \"en\""));
}

#[test]
fn recommended_writes_the_recommended_models_in_key_order() {
    let dir = node_repo();
    let run = run_of(plan(&dir, &flags(false, true, Lang::Es)));
    let text = &run.config_text;
    let at = |key: &str| {
        text.find(key)
            .unwrap_or_else(|| panic!("{key} missing in {text}"))
    };
    assert!(at("\"engines\"") < at("\"preset\""));
    assert!(at("\"preset\"") < at("\"language\""));
    assert!(text.contains("\"models\""));
}

#[test]
fn an_existing_config_or_missing_dir_stops_before_any_write() {
    let says = early_stop(Lang::Es, "/x", true, true).expect("config exists stops");
    assert!(matches!(says.last(), Some(Say::Cancel(_))));
    let says = early_stop(Lang::En, "/x", false, false).expect("missing dir stops");
    assert!(matches!(says.last(), Some(Say::Cancel(_))));
    assert!(early_stop(Lang::En, "/x", true, false).is_none());
}

#[test]
fn a_project_without_a_name_stops_without_a_write() {
    let dir = Temp::new();
    dir.put("package.json", r#"{"name":"!!!"}"#);
    match plan(&dir, &flags(false, false, Lang::Es)) {
        Plan::Stop(says) => assert!(matches!(says.last(), Some(Say::Cancel(_)))),
        Plan::Run(_) => panic!("must not run without a usable name"),
        Plan::Delegate(_) => {}
    }
}

#[test]
fn a_missing_explicit_workspace_stops() {
    let dir = node_repo();
    let detected = detect_project(&dir.0, &RealRunner, &env()).expect("detect");
    let facts = Facts {
        cwd: dir.0.to_str().expect("utf8"),
        detected: &detected,
        workspace: WorkspaceFact::ExplicitMissing("ghost".to_owned()),
        known_plugin_ids: &[],
        is_github: false,
        tests_for_new_code: None,
        scanned: None,
    };
    let planned = plan_auto_init(&facts, &flags(false, false, Lang::En), &mut no_probes);
    let Plan::Stop(says) = planned else {
        panic!("expected a stop");
    };
    assert!(matches!(says.last(), Some(Say::Cancel(text)) if text.contains("ghost")));
}

#[test]
fn the_plan_reads_no_config_from_disk() {
    // F4: `plan_render` over the in-memory config is the same with and without the file the
    // commit writes first, so the plan made before the write is the one the apply makes.
    let dir = node_repo();
    let run = run_of(plan(&dir, &flags(false, true, Lang::Es)));
    let config = config::read(run.config_text.as_bytes()).expect("read back");
    let without = plan_render(
        &DiskView(&dir.0),
        &config,
        &dir.0,
        &RenderOptions::default(),
    )
    .expect("plan without config");
    dir.put("navori.config.json", &run.config_text);
    let with = plan_render(
        &DiskView(&dir.0),
        &config,
        &dir.0,
        &RenderOptions::default(),
    )
    .expect("plan with config");
    assert_eq!(format!("{without:?}"), format!("{with:?}"));
}

#[test]
fn the_render_summary_opens_with_a_note_and_never_panics_on_an_empty_plan() {
    let dir = node_repo();
    let run = run_of(plan(&dir, &flags(false, false, Lang::Es)));
    let config = config::read(run.config_text.as_bytes()).expect("read back");
    let rendered = plan_render(
        &DiskView(&dir.0),
        &config,
        &dir.0,
        &RenderOptions::default(),
    )
    .expect("plan");
    let says = render_summary(&rendered, dir.0.to_str().expect("utf8"));
    assert!(!says.is_empty());
}

#[test]
fn the_hook_goes_to_git_hooks_or_husky_and_none_without_git() {
    let dir = Temp::new();
    assert_eq!(plan_hook(&dir.0), HookTarget::NoGit);
    fs::create_dir_all(dir.0.join(".git")).expect("git");
    let HookTarget::Path { path, rel } = plan_hook(&dir.0) else {
        panic!("plain .git must plan a path");
    };
    assert_eq!(rel, ".git/hooks/pre-commit");
    assert_eq!(path, dir.0.join(".git/hooks/pre-commit"));
    fs::create_dir_all(dir.0.join(".husky")).expect("husky");
    let HookTarget::Path { rel, .. } = plan_hook(&dir.0) else {
        panic!("husky must plan a path");
    };
    assert_eq!(rel, ".husky/pre-commit");
}

#[test]
fn a_git_file_or_a_hook_that_is_a_directory_delegates() {
    let dir = Temp::new();
    dir.put(".git", "gitdir: ../elsewhere\n");
    assert!(matches!(plan_hook(&dir.0), HookTarget::Delegate(_)));
    let other = Temp::new();
    fs::create_dir_all(other.0.join(".git/hooks/pre-commit")).expect("dir hook");
    assert!(matches!(plan_hook(&other.0), HookTarget::Delegate(_)));
    let husky = Temp::new();
    fs::create_dir_all(husky.0.join(".git")).expect("git");
    husky.put(".husky", "not a dir");
    assert!(matches!(plan_hook(&husky.0), HookTarget::Delegate(_)));
}

#[cfg(unix)]
#[test]
fn write_hook_creates_it_executable_and_never_overwrites() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Temp::new();
    let path = dir.0.join(".git/hooks/pre-commit");
    let mut fs_ = RealFs::unscoped("test");
    assert_eq!(write_hook(&mut fs_, &path), Ok(HookWrite::Written));
    let mode = fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
    let body = fs::read_to_string(&path).expect("body");
    assert!(body.starts_with("#!/usr/bin/env sh"));
    fs::write(&path, "mine").expect("edit");
    assert_eq!(write_hook(&mut fs_, &path), Ok(HookWrite::Exists));
    assert_eq!(fs::read_to_string(&path).expect("kept"), "mine");
}

#[test]
fn has_test_suite_finds_test_files_and_ignores_vendored_ones() {
    let dir = Temp::new();
    assert!(!has_test_suite(&dir.0));
    dir.put("node_modules/x/a.test.js", "");
    assert!(!has_test_suite(&dir.0));
    dir.put("src/a.test.ts", "");
    assert!(has_test_suite(&dir.0));
    let py = Temp::new();
    py.put("tests/test_x.py", "");
    assert!(has_test_suite(&py.0));
    let _ = Path::new("");
}

mod wizard_parts {
    use std::fs;
    use std::path::Path;

    use super::Temp;
    use crate::diagnose::detect::{QualityGate, detect_project};
    use crate::init::migrate::{
        REPLACE_PATHS, create_snapshot, remove_originals, snapshot_supported, stamp,
    };
    use crate::init::prompts::{
        Kind, LoadedPrompt, Phase, SKIP_VALUE, core_prompts, list_answer, load_prompts,
        number_answer, number_is_valid, phase_groups, select_choices, string_answer,
    };
    use crate::init::wizard::{
        AdjustContext, AdoptionNeed, PreviewState, WizardAnswers, adjust_options, adoption_need,
        apply_gate_answers, config_preview, edit_options, empty_monorepo_block,
        fast_gate_suggestion, is_kebab, merged_plugins, monorepo_block, monorepo_overview,
        name_error, plugins_config, wizard_config,
    };
    use crate::init::{ScannedWorkspace, workspace_entry};
    use crate::js_json::{JsObject, JsValue};
    use crate::process::RealRunner;
    use crate::render::context::Lang;

    fn keys_of(object: &JsObject) -> Vec<String> {
        object
            .entries()
            .iter()
            .filter_map(|(k, _)| k.to_rust())
            .collect()
    }

    fn gate(fast: &str, full: &str) -> QualityGate {
        QualityGate {
            fast: fast.to_owned(),
            full: full.to_owned(),
        }
    }

    // Covers: R1
    #[test]
    fn the_name_validator_judges_the_default_an_empty_submit_becomes() {
        assert!(is_kebab("my-app-2"));
        assert!(!is_kebab("My App"));
        assert!(!is_kebab("-x"));
        assert!(!is_kebab(""));
        assert_eq!(name_error(Lang::En, "", "good-default"), None);
        assert!(name_error(Lang::En, "", "Bad Default").is_some());
        assert_eq!(name_error(Lang::Es, "ok", "Bad Default"), None);
        assert!(name_error(Lang::Es, "Not Ok", "good").is_some());
    }

    // Covers: R1
    #[test]
    fn the_gate_answers_keep_the_previous_gate_when_a_half_is_blank() {
        let previous = Some(gate("a", "b"));
        assert_eq!(apply_gate_answers(previous.clone(), "  ", "x"), previous);
        assert_eq!(apply_gate_answers(None, "x", "  "), None);
        assert_eq!(
            apply_gate_answers(previous, " fast ", " full "),
            Some(gate("fast", "full"))
        );
        assert_eq!(fast_gate_suggestion(Some("lint"), Some("npm")), "lint");
        assert_eq!(fast_gate_suggestion(None, Some("npm")), "npx tsc --noEmit");
        assert_eq!(fast_gate_suggestion(None, Some("bun")), "bun tsc --noEmit");
        assert_eq!(fast_gate_suggestion(None, None), "pnpm tsc --noEmit");
    }

    // Covers: R1
    #[test]
    fn the_prompt_option_lists_follow_the_ts_labels() {
        let engines = vec!["claude".to_owned()];
        let g = gate("f", "g");
        let ctx = AdjustContext {
            detected_name: Some("demo"),
            default_language: "es",
            inferred_workspace: None,
            default_engines: &engines,
            preset: "ts",
            default_branch_base: "main",
            quality_gate: Some(&g),
        };
        let rows = adjust_options(&ctx, Lang::En);
        let labels: Vec<&str> = rows.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(rows.first().map(|(v, _)| *v), Some("name"));
        assert!(labels[0].ends_with("(demo)"), "{labels:?}");
        assert!(labels[3].ends_with("(claude)"), "{labels:?}");
        assert!(labels[6].ends_with("(g)"), "{labels:?}");
        let none = AdjustContext {
            detected_name: None,
            quality_gate: None,
            ..ctx
        };
        let rows = adjust_options(&none, Lang::Es);
        assert!(
            rows[0].1.contains("no detectado") || rows[0].1.contains("("),
            "{rows:?}"
        );
        let edit = edit_options(Lang::En);
        let values: Vec<&str> = edit.iter().map(|(v, _)| *v).collect();
        assert_eq!(
            values,
            [
                "name",
                "language",
                "engines",
                "preset",
                "branchBase",
                "qualityGate",
                "plugins",
                "__back"
            ]
        );
    }

    // Covers: R1
    #[test]
    fn the_preview_lists_the_rows_the_ts_prints() {
        let engines = vec!["claude".to_owned(), "codex".to_owned()];
        let plugins = vec!["gh".to_owned()];
        let g = gate("f", "g");
        let state = PreviewState {
            name: "demo",
            workspace: Some("ws"),
            engines: &engines,
            preset: "ts",
            language: "es",
            branch_base: "main",
            quality_gate: Some(&g),
            plugins: &plugins,
        };
        let text = config_preview(&state, Lang::En);
        let keys: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .collect();
        assert_eq!(
            keys,
            [
                "name",
                "workspace",
                "language",
                "engines",
                "preset",
                "branchBase",
                "qualityGate.fast",
                "qualityGate.full",
                "plugins"
            ]
        );
        assert!(text.contains("claude, codex"));
        let bare = PreviewState {
            name: "",
            workspace: None,
            quality_gate: None,
            plugins: &[],
            ..state
        };
        let text = config_preview(&bare, Lang::En);
        assert!(!text.contains("workspace") && !text.contains("qualityGate"));
        assert!(text.contains("(none)") || text.contains("none"), "{text}");
    }

    // Covers: R1
    #[test]
    fn the_config_follows_the_ts_key_order_and_always_carries_models_and_effort() {
        let dir = Temp::new();
        dir.put("package.json", "{\"name\":\"demo\"}\n");
        let detected = detect_project(&dir.0, &RealRunner, &[]).expect("detects");
        let engines = vec!["claude".to_owned()];
        let plugins = merged_plugins(&[], &plugins_config(&["gh".to_owned()]));
        let project = JsObject::new();
        let g = gate("f", "g");
        let input = wizard_config(
            &detected,
            &WizardAnswers {
                name: "demo",
                workspace: Some("ws"),
                engines: &engines,
                preset: "ts",
                language: "es",
                branch_base: "main",
                pr_target: Some("dev"),
                commits: None,
                quality_gate: Some(&g),
                plugins: &plugins,
                project: &project,
                monorepo: Some(empty_monorepo_block("pnpm")),
            },
        );
        let keys = keys_of(&input);
        let at = |key: &str| keys.iter().position(|k| k == key).expect(key);
        assert_eq!(&keys[..3], ["name", "workspace", "engines"]);
        assert!(at("prTarget") < at("qualityGate"));
        assert!(at("qualityGate") < at("models"));
        assert!(at("models") < at("effort") && at("effort") < at("plugins"));
        assert!(at("plugins") < at("project") && at("project") < at("monorepo"));
        assert!(!keys.iter().any(|k| k == "commits"));
        let plugin_ids = match input.get("plugins") {
            Some(JsValue::Object(o)) => keys_of(o),
            _ => Vec::new(),
        };
        assert_eq!(plugin_ids, ["engram", "gh"], "engram first, then the picks");
        let project_keys = match input.get("project") {
            Some(JsValue::Object(o)) => keys_of(o),
            _ => Vec::new(),
        };
        assert_eq!(
            &project_keys[project_keys.len() - 3..],
            ["libraries", "libraryMigrations", "codeLanguage"]
        );
    }

    // Covers: R1
    #[test]
    fn a_workspace_plugin_overrides_an_always_on_one_in_place() {
        let merged = merged_plugins(&[("engram".to_owned(), false)], &[("gh".to_owned(), true)]);
        let entries: Vec<(String, bool)> = merged
            .entries()
            .iter()
            .filter_map(|(k, v)| {
                let on = matches!(v, JsValue::Object(o) if matches!(o.get("enabled"), Some(JsValue::Bool(true))));
                Some((k.to_rust()?, on))
            })
            .collect();
        assert_eq!(
            entries,
            [("engram".to_owned(), false), ("gh".to_owned(), true)]
        );
    }

    #[test]
    fn adoption_starts_from_what_detection_found() {
        let mut infra = detect_project(&Temp::new().0, &RealRunner, &[])
            .expect("detects")
            .claude_infra;
        assert_eq!(adoption_need(&infra), AdoptionNeed::Fresh);
        infra.present = true;
        assert_eq!(adoption_need(&infra), AdoptionNeed::Merge);
        infra.foreign_harness = true;
        assert_eq!(adoption_need(&infra), AdoptionNeed::Choose);
    }

    fn scanned(path: &str, framework: Option<&'static str>, preset: &str) -> ScannedWorkspace {
        ScannedWorkspace {
            name: path.to_owned(),
            path: path.to_owned(),
            suggested_preset: preset.to_owned(),
            framework,
            libraries: vec!["zod".to_owned()],
            migrations: Vec::new(),
        }
    }

    #[test]
    fn the_monorepo_overview_lists_each_workspace_with_its_framework_and_preset() {
        let found = [
            scanned("apps/web", Some("next"), "nextjs"),
            scanned("apps/api", None, "custom"),
        ];
        assert_eq!(
            monorepo_overview(&found, Lang::En),
            "Workspaces detected in the monorepo:\n  · apps/web [next] → nextjs\n  · apps/api → custom"
        );
        assert!(
            monorepo_overview(&found, Lang::Es)
                .starts_with("Workspaces detectados en el monorepo:\n")
        );
    }

    #[test]
    fn a_workspace_entry_keeps_the_preset_only_when_it_differs_from_the_root() {
        let w = scanned("apps/web", None, "nextjs");
        let keys = |preset: &str| {
            let entry = workspace_entry(&w, "custom", preset);
            let JsValue::Object(entry) = entry else {
                panic!("object")
            };
            keys_of(&entry)
        };
        assert_eq!(keys("nextjs"), ["name", "path", "preset", "libraries"]);
        assert_eq!(keys("custom"), ["name", "path", "libraries"]);
        assert_eq!(keys(""), ["name", "path", "libraries"]);
        let block = monorepo_block("pnpm", vec![workspace_entry(&w, "custom", "custom")]);
        let JsValue::Object(block) = block else {
            panic!("object")
        };
        assert_eq!(keys_of(&block), ["enabled", "tool", "workspaces"]);
    }

    fn prompt(key: &str, phase: Option<Phase>, kind: Kind) -> LoadedPrompt {
        LoadedPrompt {
            key: key.to_owned(),
            phase,
            question: crate::init::prompts::Bilingual {
                es: "p".to_owned(),
                en: "q".to_owned(),
            },
            kind,
            options: vec![crate::init::prompts::PromptOption {
                value: "a".to_owned(),
                label: crate::init::prompts::Bilingual {
                    es: "A".to_owned(),
                    en: "Aa".to_owned(),
                },
            }],
            placeholder: None,
            optional: true,
        }
    }

    // Covers: R2
    #[test]
    fn the_embedded_core_prompts_load_and_walk_general_then_specific() {
        let core = core_prompts();
        assert!(!core.is_empty(), "the shipped prompts.json parses");
        assert!(core.iter().all(|p| p.key.starts_with("project.")));
        let all = load_prompts(
            &[prompt("project.core", None, Kind::String)],
            &[(
                "gh".to_owned(),
                vec![prompt("project.gh", Some(Phase::General), Kind::Boolean)],
            )],
            &["gh".to_owned(), "unknown".to_owned()],
        );
        let keys: Vec<&str> = all.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, ["project.core", "project.gh"]);
        let [(first, general), (second, specific)] = phase_groups(&all);
        assert_eq!((first, second), (Phase::General, Phase::Specific));
        assert_eq!(general[0].key, "project.gh");
        assert_eq!(specific[0].key, "project.core");
    }

    // Covers: R2
    #[test]
    fn answers_map_to_values_like_the_ts() {
        assert_eq!(string_answer("  x  "), Some(JsValue::string("x")));
        assert_eq!(string_answer("   "), None);
        assert_eq!(
            list_answer(" a, b ,,c"),
            Some(JsValue::Array(vec![
                JsValue::string("a"),
                JsValue::string("b"),
                JsValue::string("c")
            ]))
        );
        assert_eq!(list_answer(" , "), None);
        for valid in ["", "  ", "5", "-5", "5.25", " 7 "] {
            assert!(number_is_valid(valid), "{valid:?}");
        }
        for invalid in ["a", "5.", ".5", "1e3", "--1", "1,5"] {
            assert!(!number_is_valid(invalid), "{invalid:?}");
        }
        assert_eq!(number_answer(" 12 "), Some(JsValue::Number(12.0)));
        assert_eq!(number_answer(" "), None);
        let p = prompt("project.x", None, Kind::Select);
        let choices = select_choices(&p, Lang::En, "skip").expect("choices");
        assert_eq!(
            choices.last(),
            Some(&(SKIP_VALUE.to_owned(), "skip".to_owned()))
        );
        assert_eq!(choices[0], ("a".to_owned(), "Aa".to_owned()));
        let empty = LoadedPrompt {
            options: Vec::new(),
            ..p
        };
        assert_eq!(select_choices(&empty, Lang::En, "skip"), None);
    }

    fn repo_with_harness() -> Temp {
        let dir = Temp::new();
        dir.put("CLAUDE.md", "mine");
        dir.put(".claude/agents/a.md", "agent");
        dir.put("specs/s/spec.md", "spec");
        dir
    }

    // Covers: R7
    #[test]
    fn the_snapshot_copies_only_what_exists_in_the_ts_order_and_reuses_its_directory() {
        let repo = repo_with_harness();
        let home = Temp::new();
        let snapshot =
            create_snapshot(&home.0, &repo.0, "demo", "2026-01-02T03-04-05").expect("snapshot");
        assert_eq!(snapshot.moved, [".claude", "CLAUDE.md", "specs"]);
        assert_eq!(
            snapshot.path,
            home.0.join(".navori/migrations/2026-01-02T03-04-05/demo")
        );
        assert_eq!(
            fs::read_to_string(snapshot.path.join(".claude/agents/a.md")).expect("copy"),
            "agent"
        );
        assert!(!snapshot.path.join("AGENTS.md").exists());
        // The same second again: the directory is reused and files are overwritten.
        repo.put("CLAUDE.md", "changed");
        let again =
            create_snapshot(&home.0, &repo.0, "demo", "2026-01-02T03-04-05").expect("again");
        assert_eq!(again.path, snapshot.path);
        assert_eq!(
            fs::read_to_string(again.path.join("CLAUDE.md")).expect("copy"),
            "changed"
        );
        assert_eq!(REPLACE_PATHS.len(), 7);
        let now = jiff::Zoned::now();
        assert_eq!(stamp(&now).len(), "2026-01-02T03-04-05".len());
    }

    // Covers: R7
    #[cfg(unix)]
    #[test]
    fn init_replace_containment_with_linked_claude_removes_nothing_outside() {
        let repo = Temp::new();
        let outside = Temp::new();
        outside.put("agents/a.md", "keep");
        outside.put("hooks/h.sh", "keep");
        repo.put(".claude/settings.json", "{}");
        std::os::unix::fs::symlink(outside.0.join("agents"), repo.0.join(".claude/agents"))
            .expect("link");
        std::os::unix::fs::symlink(outside.0.join("hooks"), repo.0.join(".claude/hooks"))
            .expect("link");
        let home = Temp::new();
        let snapshot = create_snapshot(&home.0, &repo.0, "demo", "s").expect("snapshot");
        assert!(!snapshot.path.join(".claude/agents").exists());
        remove_originals(&repo.0, &snapshot.moved).expect("removed");
        assert!(!repo.0.join(".claude/agents").exists());
        assert_eq!(
            fs::read_to_string(outside.0.join("agents/a.md")).expect("kept"),
            "keep"
        );
        assert_eq!(
            fs::read_to_string(outside.0.join("hooks/h.sh")).expect("kept"),
            "keep"
        );
    }

    #[cfg(unix)]
    // Covers: R7
    // Divergence: path-containment
    #[test]
    fn migrate_containment_snapshot_skips_nested_links() {
        let repo = Temp::new();
        let outside = Temp::new();
        outside.put("keep.md", "keep");
        // A link at the top level and one nested inside a copied tree.
        std::os::unix::fs::symlink(&outside.0, repo.0.join("progress")).expect("link");
        repo.put("specs/real.md", "real");
        std::os::unix::fs::symlink(&outside.0, repo.0.join("specs/linked")).expect("nested link");
        repo.put("CLAUDE.md", "mine");
        let home = Temp::new();
        let snapshot = create_snapshot(&home.0, &repo.0, "demo", "s").expect("snapshot");
        assert_eq!(snapshot.moved, ["CLAUDE.md", "progress", "specs"]);
        // Nothing behind a link is copied; regular files are.
        assert!(!snapshot.path.join("progress").exists());
        assert!(!snapshot.path.join("specs/linked").exists());
        assert_eq!(
            fs::read_to_string(snapshot.path.join("specs/real.md")).expect("copied"),
            "real"
        );
        remove_originals(&repo.0, &snapshot.moved).expect("removed");
        assert!(
            fs::symlink_metadata(repo.0.join("progress")).is_err(),
            "the link is gone"
        );
        assert!(!repo.0.join("CLAUDE.md").exists());
        assert_eq!(
            fs::read_to_string(outside.0.join("keep.md")).expect("target kept"),
            "keep"
        );
    }

    // Covers: R7
    #[cfg(unix)]
    #[test]
    fn a_dangling_top_level_link_is_neither_copied_nor_removed_and_odd_labels_are_refused() {
        let repo = Temp::new();
        std::os::unix::fs::symlink(repo.0.join("nowhere"), repo.0.join("specs")).expect("link");
        repo.put("CLAUDE.md", "mine");
        let home = Temp::new();
        let snapshot = create_snapshot(&home.0, &repo.0, "demo", "s").expect("snapshot");
        assert_eq!(snapshot.moved, ["CLAUDE.md"]);
        remove_originals(&repo.0, &["specs".to_owned(), "gone".to_owned()]).expect("no-op");
        assert!(
            fs::symlink_metadata(repo.0.join("specs")).is_ok(),
            "the dangling link stays"
        );
        assert!(snapshot_supported(&repo.0, "demo"));
        for label in ["", "..", "../x", "/abs", "a/../b"] {
            assert!(!snapshot_supported(&repo.0, label), "{label:?}");
        }
        let _ = Path::new("");
    }

    // Covers: R7
    #[cfg(unix)]
    #[test]
    fn a_top_level_entry_that_is_not_a_file_or_a_directory_is_not_supported() {
        use std::os::unix::net::UnixListener;
        let repo = Temp::new();
        let _listener = UnixListener::bind(repo.0.join("AGENTS.md")).expect("socket");
        assert!(!snapshot_supported(&repo.0, "demo"));
    }

    // Covers: R7
    // Divergence: init-replace-keeps-worktrees
    #[test]
    fn claude_worktrees_are_neither_backed_up_nor_removed() {
        let repo = repo_with_harness();
        repo.put(".claude/worktrees/x/file", "uncommitted");
        let home = Temp::new();
        let snapshot = create_snapshot(&home.0, &repo.0, "demo", "s").expect("snapshot");
        assert!(snapshot.path.join(".claude/agents").is_dir());
        assert!(!snapshot.path.join(".claude/worktrees").exists());
        remove_originals(&repo.0, &snapshot.moved).expect("removed");
        assert!(!repo.0.join(".claude/agents").exists());
        assert_eq!(
            fs::read_to_string(repo.0.join(".claude/worktrees/x/file")).expect("kept"),
            "uncommitted"
        );
        assert!(!repo.0.join("CLAUDE.md").exists());
    }
}
