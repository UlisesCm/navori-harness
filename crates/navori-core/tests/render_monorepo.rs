//! `run_render` under `WorkspaceMode::Full` on a monorepo with `workspaceHarness: "full"` (spec
//! 0078). Expectations come from `buildContextoMonorepoBody` and `runRenderCore`'s workspace loop.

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
use navori_core::render::command::{RenderOptions, RenderPlan, run_render};
use navori_core::render::monorepo::WorkspaceMode;

const CONFIG: &str = r#"{
  "name": "demo",
  "preset": "custom",
  "language": "en",
  "engines": ["claude"],
  "monorepo": {
    "enabled": true,
    "tool": "pnpm",
    "workspaceHarness": "full",
    "workspaces": [
      { "name": "api", "path": "apps/api", "preset": "custom" },
      { "name": "web", "path": "apps/web" },
      { "name": "gone", "path": "apps/gone" }
    ]
  }
}"#;

fn fixture(tag: &str, config: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("navori-0078-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for dir in ["apps/api", "apps/web"] {
        std::fs::create_dir_all(root.join(dir)).expect("fixture dir");
    }
    std::fs::write(root.join("navori.config.json"), config).expect("config");
    root
}

fn render(root: &Path, mode: WorkspaceMode) -> Result<RenderPlan, ()> {
    let config = config::read(&std::fs::read(root.join("navori.config.json")).expect("config"))
        .expect("config parses");
    let options = RenderOptions {
        workspaces: mode,
        ..RenderOptions::default()
    };
    run_render(&DiskView(root), &config, root, &options, None).map_err(|_| ())
}

fn claude_md(claude: &navori_core::render::claude::ClaudeEnginePlan) -> &str {
    &claude
        .pending
        .iter()
        .find(|w| w.rel_path == "CLAUDE.md")
        .expect("CLAUDE.md is written")
        .content
}

#[test]
fn full_renders_the_root_map_and_each_workspace() {
    let root = fixture("full", CONFIG);
    let plan = render(&root, WorkspaceMode::Full).expect("renders");
    let root_md = claude_md(plan.claude.as_ref().expect("root claude"));
    assert!(root_md.contains("## Monorepo \u{2014} root"));
    assert!(root_md.contains("- `api` \u{2014} `apps/api` (custom)"));
    assert!(root_md.contains("- `web` \u{2014} `apps/web`\n"));
    assert_eq!(plan.orphaned_workspaces, vec!["apps/gone".to_owned()]);
    assert_eq!(plan.workspaces.len(), 2);
    let api = &plan.workspaces[0];
    assert_eq!((api.name.as_str(), api.path.as_str()), ("api", "apps/api"));
    assert!(api.file_path.ends_with("apps/api/CLAUDE.md"));
    let api_md = claude_md(api.claude.as_ref().expect("workspace claude"));
    assert!(api_md.contains("## Monorepo \u{2014} workspace `api`"));
    assert!(api_md.contains("- `web` \u{2014} `apps/web`"));
    assert!(api_md.contains("Run scoped tasks with `--filter=api`."));
    assert!(!api_md.contains("## Monorepo \u{2014} root"));
    // The workspace never gets the root-only blocks the root carries.
    assert!(api_md.len() < root_md.len());
    // Nothing was written: a plan only.
    assert!(!root.join("apps/api/CLAUDE.md").exists());
    assert!(!root.join("apps/gone").exists());
}

#[test]
fn refuse_still_delegates_a_monorepo_with_workspaces() {
    let root = fixture("refuse", CONFIG);
    assert!(render(&root, WorkspaceMode::Refuse).is_err());
}

#[test]
fn full_renders_the_root_workspace_harness() {
    let config = CONFIG.replace("\"full\"", "\"root\"");
    let root = fixture("root-harness", &config);
    let plan = render(&root, WorkspaceMode::Full).expect("renders natively");
    let paths: Vec<&str> = plan.workspaces.iter().map(|w| w.path.as_str()).collect();
    assert_eq!(paths, ["apps/api", "apps/web"]);
    // Nothing was written: a plan only.
    assert!(!root.join("CLAUDE.md").exists());
    assert!(!root.join("apps/api/CLAUDE.md").exists());
}

#[test]
fn full_renders_codex_and_pi_inside_each_workspace() {
    let config = CONFIG.replace("[\"claude\"]", "[\"claude\", \"codex\", \"pi\"]");
    let root = fixture("codex-pi", &config);
    let plan = render(&root, WorkspaceMode::Full).expect("renders natively");
    for ws in &plan.workspaces {
        let engines: Vec<&str> = ws.extra_engines.iter().map(|e| e.engine.as_str()).collect();
        assert_eq!(engines, ["codex", "pi"], "{}", ws.path);
        let codex = ws.extra_engines[0].codex.as_ref().expect("codex plan");
        assert!(
            codex
                .pending
                .iter()
                .any(|w| w.rel_path == ".codex/config.toml")
        );
    }
    // Nothing was written.
    assert!(!root.join("apps/api/.codex").exists());
}

#[test]
fn full_never_removes_a_user_skill_named_like_a_prune_candidate() {
    let config = CONFIG
        .replace("[\"claude\"]", "[\"claude\", \"codex\"]")
        .replace(
            "\"name\": \"api\", \"path\": \"apps/api\", \"preset\": \"custom\"",
            "\"name\": \"api\", \"path\": \"apps/api\", \"preset\": \"custom\", \"libraries\": [\"hono\"]",
        );
    let root = fixture("prune-guard", &config);
    assert!(render(&root, WorkspaceMode::Full).is_ok());
    for shape in [
        ".claude/skills/hono/SKILL.md",
        ".claude/skills/hono.md",
        ".agents/skills/api-hono/SKILL.md",
        ".agents/skills/hono.md",
    ] {
        let path = root.join(shape);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, "x").expect("skill");
        let plan = render(&root, WorkspaceMode::Full).expect("renders natively");
        let claude = plan.claude.as_ref().expect("root claude");
        let codex = plan.extra_engines[0].codex.as_ref().expect("root codex");
        assert!(
            claude
                .removals
                .iter()
                .chain(&codex.removals)
                .all(|r| !Path::new(shape).starts_with(&r.rel_path)),
            "{shape}"
        );
        std::fs::remove_file(&path).expect("cleanup");
    }
}

#[test]
fn minimal_trims_a_workspace_and_keeps_what_is_not_navoris() {
    let config = CONFIG.replace("\"full\"", "\"minimal\"");
    let root = fixture("minimal", &config);
    let agents = root.join("apps/web/.claude/agents");
    std::fs::create_dir_all(&agents).expect("agents dir");
    std::fs::write(agents.join("mine.txt"), "mine\n").expect("user file");
    let plan = render(&root, WorkspaceMode::Full).expect("renders natively");
    let web = plan
        .workspaces
        .iter()
        .find(|w| w.path == "apps/web")
        .expect("web");
    // Only the user's file sits in a trimmed path: nothing to remove, one kept with its reason.
    assert!(web.trimmed.is_empty());
    assert_eq!(web.trimmed_kept.len(), 1);
    assert_eq!(web.trimmed_kept[0].0, ".claude/agents/mine.txt");
    // A preview writes nothing.
    assert!(agents.join("mine.txt").exists());
    assert!(!root.join("apps/web/CLAUDE.md").exists());
}
