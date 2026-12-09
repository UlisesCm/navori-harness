//! `navori_core::render::pi_engine` against the real `preparePiEngine` (spec 0059 T20): every
//! planned write, removal, skip and warning of a Pi-only render must match, on an empty tree and
//! on one a previous render left and the user then edited. The extension is compared by path and
//! status only: the bridge runs the TS sources, whose `serializeAnonymousFunction` bytes differ
//! from the bundle the asset comes from (D29); the oracle compares it against `dist`.

mod support;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use navori_core::config;
use navori_core::markers::{InjectOptions, MarkerMeta, inject_managed_section};
use navori_core::render::collect::DiskView;
use navori_core::render::native_hooks::embedded_native_hooks;
use navori_core::render::pi_engine::{PiEngineInput, pi_observed, pi_seal, plan_pi_engine};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    format!(
        "const e = await import({:?}); const c = await import({:?}); const path = await import('node:path');",
        cli_module("engines/pi/index.ts"),
        cli_module("lib/config/config.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "try {\n\
       const config = c.readConfig(path.join(request.root, 'navori.config.json'));\n\
       if (request.write) { e.renderPiEngine(request.root, config, { dryRun: false }); return null; }\n\
       const prepared = e.preparePiEngine(request.root, config, { dryRun: true });\n\
       prepared.inventory.seal();\n\
       const fin = prepared.finalize();\n\
       const result = prepared.commit();\n\
       const ext = '.pi/extensions/navori.ts';\n\
       return {\n\
         pending: fin.pending.filter((p) => p.relPath !== ext).map((p) => [p.relPath, p.content, p.status, p.chmodExec === true]),\n\
         removals: fin.removals.map((r) => path.relative(request.root, r.path)),\n\
         written: result.written.filter((w) => w.path !== ext).map((w) => [w.path, w.status]),\n\
         skipped: result.skipped.map((x) => [x.path, x.reason, x.status ?? null]),\n\
         warnings: result.warnings,\n\
       };\n\
     } catch (err) { return { threw: String(err && err.message || err) }; }",
);

static ROOT: LazyLock<PathBuf> =
    LazyLock::new(|| std::env::temp_dir().join(format!("navori-pi-engine-{}", std::process::id())));
static CASE: AtomicUsize = AtomicUsize::new(0);

fn fail(error: impl ToString) -> TestCaseError {
    TestCaseError::fail(error.to_string())
}

fn write(path: &Path, text: &str) -> Result<(), TestCaseError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    std::fs::write(path, text).map_err(fail)
}

fn pick(options: &[&'static str]) -> BoxedStrategy<&'static str> {
    prop::sample::select(options.to_vec()).boxed()
}

fn config() -> BoxedStrategy<String> {
    (
        pick(&[r#""custom""#, r#""nextjs""#]),
        prop::collection::vec(0u8..3, 4),
        prop::option::of(pick(&[
            r#"{"planTiers":true,"masterPlan":true}"#,
            r#"{"scribeOwnsMarkdown":true}"#,
            r#"{"scribeOwnsMarkdown":true,"scribe":false,"publisher":false}"#,
            r#"{"authoring":true,"scribeOwnsMarkdown":true}"#,
            r#"{"planTiers":true,"codexIntegration":true}"#,
        ])),
        prop::option::of(pick(&[r#"{"full":"bun check","fast":"bun run check:fast"}"#])),
        prop::option::of(pick(&[
            r#"{"implementer":"sonnet","reviewer":"opus","piMap":{"sonnet":"anthropic/claude-sonnet"}}"#,
            r#"{"implementer":"opus","codexMap":{"opus":"gpt-6-sol"}}"#,
        ])),
        pick(&[r#"["pi"]"#, r#"["pi","agents-md"]"#, r#"["pi","codex"]"#]),
        prop::option::of(pick(&[r#","audit":{"mode":"always"}"#, r#","audit":{"mode":"opt-in"}"#, r#","hooks":{"modelAdvisor":true,"auditMode":true}"#, r#","hooks":{"verifyOnStop":true}"#])),
    )
        .prop_map(|(preset, states, harness, gate, models, engines, extra)| {
            let plugins: Vec<String> = ["engram", "codegraph", "gh", "tgrep"]
                .iter()
                .zip(states)
                .filter(|(_, s)| *s > 0)
                .map(|(id, s)| format!(r#""{id}":{{"enabled":{}}}"#, s == 1))
                .collect();
            let opt = |key: &str, value: Option<&str>| {
                value.map_or_else(String::new, |v| format!(r#","{key}":{v}"#))
            };
            format!(
                r#"{{"name":"demo","preset":{preset},"engines":{engines},"language":"en"{}{}{}{},"plugins":{{{}}}}}"#,
                opt("harness", harness),
                opt("qualityGate", gate),
                opt("models", models),
                extra.unwrap_or(""),
                plugins.join(",")
            )
        })
        .boxed()
}

/// An edit after the first render.
#[derive(Debug, Clone, Copy)]
enum Edit {
    None,
    Agent,
    Manifest,
    ForeignExtension,
    OrphanAgent,
    HookBlock,
    /// The orchestrator file edited by hand (a retirement beside Codex keeps it).
    Orchestrator,
    /// The orchestrator path replaced by a symlink.
    OrchestratorLink,
    /// An orphan hook: navori's block plus a line of the user's (cut around, #1610).
    OrphanHookLine,
    /// An orphan hook that holds only navori's block (deleted).
    OrphanHookPristine,
    /// An orphan script whose block is left open (kept whole).
    OrphanScriptOpen,
    /// An orphan skill with a line of the user's next to its block.
    OrphanSkillLine,
}

/// navori's block, as a shell hook or a Markdown skill carries it.
fn block(id: &str, shell: bool) -> String {
    let meta = MarkerMeta {
        source: Some("@navori/core".to_owned()),
        version: Some("0.1.0".to_owned()),
        fm_keys: None,
        floor_version: None,
    };
    let options = InjectOptions {
        shell,
        ..InjectOptions::default()
    };
    inject_managed_section("", id, "Body.", &meta, options).output
}

fn apply_edit(root: &Path, edit: Edit) -> Result<(), TestCaseError> {
    // Divergence retire-strip-user-text: the pinned TS deletes these orphans; no edit instead.
    let edit = match edit {
        Edit::OrphanHookLine | Edit::OrphanScriptOpen | Edit::OrphanSkillLine
            if support::declared("retire-strip-user-text") =>
        {
            Edit::None
        }
        other => other,
    };
    let append = |rel: &str, extra: &str| -> Result<(), TestCaseError> {
        let path = root.join(rel);
        match std::fs::read_to_string(&path) {
            Ok(text) => write(&path, &format!("{text}{extra}")),
            Err(_) => Ok(()),
        }
    };
    match edit {
        Edit::None => Ok(()),
        Edit::Agent => append(".pi/agents/scout.md", "mine\n"),
        Edit::Manifest => append(".pi/navori.json", " "),
        Edit::ForeignExtension => write(
            &root.join(".pi/extensions/navori.ts"),
            "export default function () {}\n",
        ),
        Edit::OrphanAgent => write(
            &root.join(".pi/agents/publisher.md"),
            "---\nname: publisher\n---\nmine\n",
        ),
        Edit::Orchestrator => append(".pi/navori/orchestrator.md", "mine\n"),
        Edit::OrchestratorLink => {
            let path = root.join(".pi/navori/orchestrator.md");
            if path.exists() {
                std::fs::remove_file(&path).map_err(fail)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink("../../navori.config.json", &path).map_err(fail)?;
            }
            Ok(())
        }
        Edit::OrphanHookLine => write(
            &root.join(".pi/navori/hooks/ghost.sh"),
            &format!("{}# mine\n", block("ghost-base", true)),
        ),
        Edit::OrphanHookPristine => write(
            &root.join(".pi/navori/hooks/ghost.sh"),
            &block("ghost-base", true),
        ),
        Edit::OrphanScriptOpen => write(
            &root.join(".pi/navori/scripts/ghost.sh"),
            &block("ghost-script", true)
                .split('\n')
                .take(2)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Edit::OrphanSkillLine => write(
            &root.join(".agents/skills/ghost/SKILL.md"),
            &format!("{}# mine\n", block("ghost-base", false)),
        ),
        Edit::HookBlock => {
            let path = root.join(".pi/navori/hooks/comment-draft-confirm.sh");
            match std::fs::read_to_string(&path) {
                Ok(text) => write(&path, &text.replacen("set -", "#x\nset -", 1)),
                Err(_) => Ok(()),
            }
        }
    }
}

fn rust_engine(root: &Path, text: &str) -> Option<Value> {
    let read = config::read(text.as_bytes()).ok()?;
    let manifest = embedded_native_hooks();
    let input = PiEngineInput {
        config: &read.data,
        repo_root: root,
        ambient_floor: None,
        native_manifest: &manifest,
    };
    let view = DiskView(root);
    let (observed, excluded) = pi_observed(&view, &input).ok()?;
    let seal = pi_seal(&observed, &excluded).ok()?;
    let plan = plan_pi_engine(&view, &input, &seal).ok()?;
    let ext = ".pi/extensions/navori.ts";
    let mut written: Vec<Value> = plan
        .pending
        .iter()
        .filter(|w| w.rel_path != ext)
        .map(|w| json!([w.rel_path, w.status.as_str()]))
        .chain(
            plan.removals
                .iter()
                .map(|r| json!([r.rel_path, "removed-condition-false"])),
        )
        .collect();
    let mut skipped: Vec<Value> = plan
        .skipped
        .iter()
        .map(|s| json!([s.rel_path, s.reason, s.status.map(|st| st.as_str())]))
        .collect();
    if let Some(context) = &plan.context {
        written.extend(
            context
                .write
                .iter()
                .map(|w| json!([w.rel_path, w.status.as_str()])),
        );
        skipped.extend(
            context
                .skipped
                .iter()
                .map(|s| json!([s.rel_path, s.reason, s.status.map(|st| st.as_str())])),
        );
    }
    Some(json!({
        "pending": plan.pending.iter().filter(|w| w.rel_path != ext).map(|w| json!([
            w.rel_path, w.content, w.status.as_str(), w.chmod_exec,
        ])).collect::<Vec<_>>(),
        "removals": plan.removals.iter().map(|r| json!(r.rel_path)).collect::<Vec<_>>(),
        "written": written,
        "skipped": skipped,
        "warnings": plan.warnings,
    }))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    // Covers: R62, R67, R68
    #[test]
    fn pi_engine_matches_prepare_pi_engine(
        text in config(), first in config(), rendered in any::<bool>(),
        edit in prop::sample::select(vec![Edit::None, Edit::Agent, Edit::Manifest, Edit::ForeignExtension, Edit::OrphanAgent, Edit::HookBlock, Edit::Orchestrator, Edit::OrchestratorLink, Edit::OrphanHookLine, Edit::OrphanHookPristine, Edit::OrphanScriptOpen, Edit::OrphanSkillLine]),
    ) {
        // Divergence `publisher-retired-render`: every input this test renders carries the
        // roster, and the pinned TS still renders the retired publisher (its agent file, its
        // roster rows, the interpolated role list and every hash derived from them), so no input
        // is left on which the two agree. The Rust golden render trees pin the 7-agent output.
        if support::declared("publisher-retired-render") {
            return Ok(());
        }
        let root = ROOT.join(CASE.fetch_add(1, Ordering::Relaxed).to_string());
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(fail)?;
        if rendered {
            write(&root.join("navori.config.json"), &first)?;
            let seeded = NODE.ask(&json!({ "root": root, "write": true })).map_err(TestCaseError::fail)?;
            prop_assume!(seeded.is_null());
            apply_edit(&root, edit)?;
        }
        write(&root.join("navori.config.json"), &text)?;
        let reply = NODE.ask(&json!({ "root": root })).map_err(TestCaseError::fail)?;
        prop_assume!(reply.get("threw").is_none());
        let rust = rust_engine(&root, &text).ok_or_else(|| fail("unexpected delegate"))?;
        prop_assert!(reply == rust, "{text}\n{}", support::first_difference(&reply, &rust));
    }
}

/// The real input variants of the extension: the plugin sets whose MCP ids and knowledge grants
/// reach the source, each with no file rules, empty rules and rules full of JSON-hostile text.
fn extension_variants() -> Result<Vec<(String, String)>, String> {
    use navori_core::render::pi_extension::PiFileRules;
    use navori_core::render::pi_projection::mcp_plugin_ids;
    use navori_core::render::pi_roles::pi_knowledge_grants;
    use navori_core::render::plugins::load_enabled_plugins;

    let hostile = PiFileRules {
        deny: vec![
            "Edit(**/*.env)".to_owned(),
            "Write(\"quoted\\path\")".to_owned(),
            "Edit(ñ/${x}/`tick`)".to_owned(),
        ],
        ask: vec!["Write(src/**)".to_owned(), "Edit(\u{2028}x)".to_owned()],
    };
    let rule_sets = [
        ("no-rules", None),
        ("empty-rules", Some(PiFileRules::default())),
        ("hostile-rules", Some(hostile)),
    ];
    let mut out = Vec::new();
    for plugins in [
        "{}",
        r#"{"engram":{"enabled":true}}"#,
        r#"{"engram":{"enabled":true},"codegraph":{"enabled":true},"gh":{"enabled":true},"tgrep":{"enabled":true}}"#,
        r#"{"codegraph":{"enabled":false},"tgrep":{"enabled":true}}"#,
    ] {
        let js = navori_core::js_json::parse(plugins).ok_or("plugins json")?;
        let loaded = load_enabled_plugins(Some(&js)).map_err(|_| "load plugins")?;
        let grants = pi_knowledge_grants(&loaded.loaded).ok_or("grants")?;
        let ids = mcp_plugin_ids(&loaded.loaded);
        for (name, rules) in &rule_sets {
            let source = navori_core::render::pi_extension::render_pi_extension(
                &ids,
                &grants,
                rules.as_ref(),
            );
            out.push((format!("{plugins}-{name}"), source));
        }
    }
    Ok(out)
}

// Spec 0071 R6: the binary no longer spawns Node to parse the extension it owns by hash, so this
// is where a render that does not parse as TypeScript is caught (CI has Node; `ownsPiSource` in
// the TS made the same check before every write).
#[test]
fn rendered_pi_extension_parses_as_typescript() -> Result<(), String> {
    let dir = ROOT.join("parse");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for (index, (label, source)) in extension_variants()?.iter().enumerate() {
        let owned = navori_core::render::pi_owned::serialize_pi_source(source);
        if !navori_core::render::pi_owned::owns_pi_source(&owned) {
            return Err(format!("not owned by hash: {label}"));
        }
        let file = dir.join(format!("variant-{index}.ts"));
        std::fs::write(&file, &owned).map_err(|e| e.to_string())?;
        files.push(file);
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/pi_extension_parse.mjs");
    let output = std::process::Command::new("node")
        .arg(script)
        .args(&files)
        .output()
        .map_err(|e| format!("node is required to parse the rendered extension: {e}"))?;
    let report = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && report.lines().count() == files.len() {
        Ok(())
    } else {
        Err(format!(
            "{report}{}",
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}
