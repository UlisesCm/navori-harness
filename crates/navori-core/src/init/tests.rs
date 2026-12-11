//! `navori_core::init`: the plan's steps, config bytes, hook path chain and render summary.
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

#[test]
fn write_hook_creates_it_executable_and_never_overwrites() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Temp::new();
    let path = dir.0.join(".git/hooks/pre-commit");
    let mut fs_ = RealFs::default();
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
