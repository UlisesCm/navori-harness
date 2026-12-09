//! `navori_core::render::removable` and `retirements` against the real TS (spec 0058 T14): the
//! authorship verdict file by file, and the removals and `kept …` notes `prepareClaudeEngine`
//! plans for disabled plugins' scripts, removed, orphaned and retired skills, retired hooks and
//! agents and flat skill twins, over files navori wrote (old, current or newer), edited, foreign,
//! symlinked, sharing a directory, or JSON it generated.

mod support;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use navori_core::STAMP_VERSION;
use navori_core::config;
use navori_core::js_json::JsValue;
use navori_core::markers::{CommentStyle, InjectOptions, MarkerMeta, inject_managed_section};
use navori_core::render::assets;
use navori_core::render::claude_files::collect_claude_files;
use navori_core::render::collect::DiskView;
use navori_core::render::context::Lang;
use navori_core::render::harness_files::{collect_harness_files, filter_inventory};
use navori_core::render::harness_plan::resolve_harness_plan;
use navori_core::render::managed_file::{RenderManagedFileInput, render_managed_file};
use navori_core::render::plan::CORE_SOURCE_ID;
use navori_core::render::plugins::{RETIRED_PLUGINS, load_disabled_plugins, load_enabled_plugins};
use navori_core::render::presets::load_preset;
use navori_core::render::removable::navori_authorship;
use navori_core::render::retirements::{
    RETIRED_AGENTS, RETIRED_HOOKS, RETIRED_SKILLS, RetirementInput, plan_retirements,
};
use navori_core::render::sub_blocks::{SubBlockCtx, apply_sub_blocks};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module, first_difference};

fn prelude() -> String {
    format!(
        "const e = await import({:?});\nconst m = await import({:?});\nconst c = await import({:?});\n\
         const r = await import({:?});\nconst h = await import({:?});\nconst path = await import('node:path');",
        cli_module("engines/claude/index.ts"),
        cli_module("lib/render/marker.ts"),
        cli_module("lib/config/config.ts"),
        cli_module("lib/render/removable.ts"),
        cli_module("engines/shared/harness-assets.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "if (request.op === 'registry') {\n\
       const row = (x) => [x.id, x.successor, x.markerIdByAdapter.claude ?? null];\n\
       return [h.RETIRED_SKILLS.map(row), h.RETIRED_HOOKS.map(row), h.RETIRED_AGENTS.map(row)];\n\
     }\n\
     if (request.op === 'authorship') {\n\
       return r.navoriAuthorship(path.join(request.root, request.rel), request.marker ?? undefined,\n\
         request.verify ? { verifyHash: true } : undefined);\n\
     }\n\
     try {\n\
       const root = request.root;\n\
       const config = c.readConfig(path.join(root, 'navori.config.json'));\n\
       const prepared = e.prepareClaudeEngine(root, config, { dryRun: true });\n\
       prepared.inventory.seal();\n\
       const fin = prepared.finalize();\n\
       const result = prepared.commit();\n\
       const inScope = (rel) => /^\\.claude\\/(skills|hooks|agents|scripts)(\\/|$)/.test(rel);\n\
       const ours = (w) => w.startsWith('stripped ') || (w.startsWith('kept ') && !w.includes(' \\u2014 retired block '))\n\
         || w.includes('registrado en .claude/settings.json') || w.includes('registered in .claude/settings.json');\n\
       return {\n\
         settingsSkipped: fin.skipped.some((s) => s.path === '.claude/settings.json'),\n\
         report: {\n\
           removals: fin.removals.map((x) => [path.relative(root, x.path), x.recursive === true]).filter((x) => inScope(x[0])),\n\
           strips: fin.pending.filter((p) => inScope(p.relPath) && !p.content.includes('navori:managed')).map((p) => [p.relPath, p.content]),\n\
           warnings: result.warnings.filter(ours),\n\
         },\n\
       };\n\
     } catch (err) { return { threw: String(err && err.message || err) }; }",
);

static BASE: LazyLock<PathBuf> = LazyLock::new(|| {
    std::env::temp_dir().join(format!("navori-retirements-{}", std::process::id()))
});

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, text);
}

fn pick(options: &[&'static str]) -> BoxedStrategy<String> {
    prop::sample::select(options.to_vec())
        .prop_map(String::from)
        .boxed()
}

/// How a candidate file is written.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// A block with this id at this version (`None`: no `version=`).
    Block {
        id: Which,
        version: Option<&'static str>,
        edited: bool,
    },
    /// Text without a marker.
    Foreign,
    /// Generated JSON (`$navori.managed`).
    Json(bool, &'static str),
    /// Literal text, for marker lines the renderer never emits.
    Raw(&'static str, bool),
    /// A symlink to a navori-looking file.
    Symlink,
    /// A directory at the path.
    Directory,
    /// `SKILL.md` with a sibling file.
    WithSibling,
    /// navori's block plus a line of the user's after it (#1610): cut around, never deleted.
    UserLine,
}

/// Marker lines the renderer never emits (`ID` is the checked id): an empty `version=` before
/// a real one, an empty `hash=`, and a stale hash on another id's block, plus a start line with no
/// pairable block. The flag marks shapes Rust cannot pair (it keeps them whole, the pinned TS deletes
/// them): the empty `hash=`, the stale hash on another id's block and the start line, swapped for their pristine twin while the divergence
/// is declared.
const RAW: [(&str, bool); 4] = [
    (
        "<!-- navori:managed id=\"ID\" hash=\"x\" version=\"\" source=\"s\" version=\"999.0.0\" -->\nBody\n<!-- /navori:managed id=\"ID\" -->\n",
        false,
    ),
    (
        "<!-- navori:managed id=\"ID\" hash=\"\" version=\"0.1.0\" -->\nBody\n<!-- /navori:managed id=\"ID\" -->\n",
        true,
    ),
    (
        "<!-- navori:managed id=\"other\" hash=\"deadbeef\" version=\"0.1.0\" -->\nBody\n<!-- /navori:managed id=\"other\" -->\n<!-- navori:managed id=\"ID\" version=\"0.1.0\" -->\nBody\n<!-- /navori:managed id=\"ID\" -->\n",
        true,
    ),
    (
        "# navori:managed start id=\"ID\" hash=\"deadbeef\" version=\"0.1.0\"\necho\n# navori:managed end id=\"ID\"\n",
        true,
    ),
];

/// Which marker id the block carries.
#[derive(Debug, Clone, Copy)]
enum Which {
    /// The id the planner checks.
    Expected,
    /// Another id.
    Other,
}

fn shape() -> BoxedStrategy<Shape> {
    let version = prop::sample::select(vec![
        None,
        Some("0.1.0"),
        Some(STAMP_VERSION),
        Some("999.0.0"),
        Some(""),
    ]);
    prop_oneof![
        5 => (prop::sample::select(vec![Which::Expected, Which::Other]), version, prop::bool::weighted(0.3))
            .prop_map(|(id, version, edited)| Shape::Block { id, version, edited }),
        1 => Just(Shape::Foreign),
        1 => (prop::bool::ANY, prop::sample::select(vec![r#","version":"0.1.0""#, r#","version":"""#, r#","version":"999.0.0""#, ""]))
            .prop_map(|(managed, version)| Shape::Json(managed, version)),
        1 => prop::sample::select(RAW.to_vec()).prop_map(|(text, unpairable)| Shape::Raw(text, unpairable)),
        1 => Just(Shape::Symlink),
        1 => Just(Shape::Directory),
        1 => Just(Shape::WithSibling),
        2 => Just(Shape::UserLine),
    ]
    .boxed()
}

fn block(marker: &str, shell: bool, version: Option<&str>, edited: bool) -> String {
    let meta = MarkerMeta {
        source: Some("@navori/core".to_owned()),
        version: version.map(str::to_owned),
        fm_keys: None,
        floor_version: None,
    };
    let base = if shell {
        "#!/usr/bin/env bash\n"
    } else {
        "---\nname: x\n---\n\n"
    };
    let options = InjectOptions {
        shell,
        ..InjectOptions::default()
    };
    let text = inject_managed_section(base, marker, "Navori body.", &meta, options).output;
    if edited {
        text.replacen("Navori body.", "Edited body.", 1)
    } else {
        text
    }
}

fn place(root: &Path, rel: &str, marker: &str, shape: Shape) {
    let shell = rel.ends_with(".sh");
    match shape {
        Shape::Block {
            id,
            version,
            edited,
        } => {
            let id = match id {
                Which::Expected => marker.to_owned(),
                Which::Other => format!("{marker}-other"),
            };
            write(root, rel, &block(&id, shell, version, edited));
        }
        Shape::Foreign => write(root, rel, "# mine\n"),
        Shape::Json(managed, version) => write(
            root,
            rel,
            &format!(r#"{{"$navori":{{"managed":{managed}{version}}},"x":1}}"#),
        ),
        // Divergence retire-strip-user-text: Rust keeps whole a file whose markers it cannot pair
        // (the shapes the renderer never emits), the pinned TS deletes it; the pristine twin is
        // compared instead.
        Shape::Raw(_, true) if support::declared("retire-strip-user-text") => {
            write(root, rel, &block(marker, shell, Some("0.1.0"), false));
        }
        Shape::Raw(text, _) => write(root, rel, &text.replace("ID", marker)),
        Shape::Symlink => {
            let real = format!("{rel}.real");
            write(root, &real, &block(marker, shell, Some("0.1.0"), false));
            if let Some(name) = Path::new(&real).file_name() {
                let _ = std::os::unix::fs::symlink(name, root.join(rel));
            }
        }
        Shape::Directory => {
            let _ = std::fs::create_dir_all(root.join(rel));
        }
        // Divergence retire-strip-user-text: the pinned TS deletes this file; Rust cuts around the
        // user's line. Its pristine twin is compared instead.
        Shape::UserLine if support::declared("retire-strip-user-text") => {
            write(root, rel, &block(marker, shell, Some("0.1.0"), false));
        }
        Shape::UserLine => write(
            root,
            rel,
            &format!("{}# mine\n", block(marker, shell, Some("0.1.0"), false)),
        ),
        Shape::WithSibling => {
            write(root, rel, &block(marker, shell, Some("0.1.0"), false));
            if let Some(parent) = Path::new(rel).parent() {
                write(root, &parent.join("notes.md").to_string_lossy(), "mine\n");
            }
        }
    }
}

/// Candidate paths and the marker id each planner checks.
fn candidates() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let skill = |out: &mut Vec<(String, String)>, id: &str, marker: &str| {
        out.push((format!(".claude/skills/{id}.md"), marker.to_owned()));
        out.push((format!(".claude/skills/{id}/SKILL.md"), marker.to_owned()));
    };
    for id in ["formik", "socketio"] {
        skill(&mut out, id, id);
    }
    for id in [
        "axios",
        "zod-validation",
        "react-router",
        "mantine-ui-patterns",
    ] {
        skill(&mut out, id, id);
    }
    for unit in RETIRED_SKILLS.iter().take(3) {
        skill(&mut out, unit.id, unit.claude_marker);
    }
    for unit in RETIRED_HOOKS {
        out.push((
            format!(".claude/hooks/{}.sh", unit.id),
            unit.claude_marker.to_owned(),
        ));
    }
    for unit in RETIRED_AGENTS.iter().take(2) {
        out.push((
            format!(".claude/agents/{}.md", unit.id),
            unit.claude_marker.to_owned(),
        ));
    }
    // Flat twins of planned skills.
    out.push((
        ".claude/skills/review-diff.md".to_owned(),
        "review-diff-base".to_owned(),
    ));
    out.push((
        ".claude/skills/resolve-ticket.md".to_owned(),
        "resolve-ticket".to_owned(),
    ));
    // A disabled plugin's script.
    out.push((
        ".claude/scripts/guard-search-routing.sh".to_owned(),
        "tgrep-script-guard-search-routing".to_owned(),
    ));
    out
}

fn config() -> BoxedStrategy<String> {
    (
        pick(&[r#""custom""#, r#""astro""#, r#""missing-preset""#, r#""vite-react-ts-mantine""#]),
        prop::collection::vec(pick(&["axios", "zod-validation", "socketio"]), 0..3),
        prop::collection::vec(pick(&["react-router", "formik"]), 0..2),
        prop::collection::vec(pick(&["pr-create", "axios", "debug-error"]), 0..2),
        pick(&["", r#","plugins":{"tgrep":{"enabled":false}}"#, r#","plugins":{"tgrep":{"enabled":true}}"#]),
        pick(&[r#""es""#, r#""en""#]),
    )
        .prop_map(|(preset, libs, extra, local, plugins, lang)| {
            format!(
                r#"{{"name":"demo","engines":["claude"],"preset":{preset},"language":{lang},"project":{{"libraries":{},"extraLibraries":{},"localSkills":{}}}{plugins}}}"#,
                json!(libs),
                json!(extra),
                json!(local),
            )
        })
        .boxed()
}

fn string_at(config: &JsValue, key: &str) -> Option<String> {
    match config {
        JsValue::Object(object) => match object.get(key) {
            Some(JsValue::String(text)) => text.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// A destination another step cannot read (a directory where a file goes) makes the TS throw
/// there, and the Rust port of that step delegates.
fn sub_blocks_delegate(root: &Path, text: &str) -> bool {
    let Some(config) = config::read(text.as_bytes())
        .ok()
        .map(|c| config::effective_config(&c.data))
    else {
        return false;
    };
    let plugins = match &config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let (Ok(enabled), Ok(disabled)) = (
        load_enabled_plugins(plugins.as_ref()),
        load_disabled_plugins(plugins.as_ref()),
    ) else {
        return true;
    };
    let view = DiskView(root);
    let ctx = SubBlockCtx {
        view: &view,
        config: &config,
        lang: Lang::Es,
        ambient_floor: None,
    };
    let preset = match string_at(&config, "preset").as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => load_preset(id, root).ok().flatten(),
    };
    let plan = filter_inventory(resolve_harness_plan(
        &config,
        preset.as_ref(),
        true,
        Some("claude"),
    ));
    collect_harness_files(&view, &plan, &config, Lang::Es, None, Some("-")).is_err()
        || collect_claude_files(&view, &config, Lang::Es, None, &enabled.loaded, None).is_err()
        || apply_sub_blocks(&ctx, &enabled.loaded, &disabled.loaded, &mut Vec::new()).is_err()
}

fn rust_plan(root: &Path, text: &str, settings_skipped: bool) -> Option<Value> {
    let config = config::effective_config(&config::read(text.as_bytes()).ok()?.data);
    let preset_id = string_at(&config, "preset");
    let preset = match preset_id.as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => load_preset(id, root).ok()?,
    };
    let preset_loaded = match preset_id.as_deref() {
        None | Some("" | "custom") => true,
        Some(id) => preset
            .as_ref()
            .is_some_and(|p| string_at(&p.def, "id").as_deref() == Some(id)),
    };
    let disabled = match &config {
        JsValue::Object(object) => load_disabled_plugins(object.get("plugins")).ok()?,
        _ => return None,
    };
    let plan = filter_inventory(resolve_harness_plan(
        &config,
        preset.as_ref(),
        true,
        Some("claude"),
    ));
    let settings = settings_skipped
        .then(|| std::fs::read_to_string(root.join(".claude/settings.json")).ok())
        .flatten();
    let input = RetirementInput {
        config: &config,
        lang: Lang::resolve(string_at(&config, "language").as_deref()),
        plan: &plan,
        preset_loaded,
        disabled: &disabled.loaded,
        skipped_settings: settings.as_deref(),
    };
    let out = plan_retirements(&DiskView(root), &input).ok()?;
    Some(json!({
        "removals": out.removals.iter().map(|r| json!([r.rel_path, r.recursive])).collect::<Vec<_>>(),
        "strips": out.strips.iter().map(|s| json!([s.rel_path, s.content])).collect::<Vec<_>>(),
        "warnings": out.script_warnings.iter().chain(&out.warnings).collect::<Vec<_>>(),
    }))
}

// Covers: R41
#[test]
fn retired_registries_match() -> Result<(), String> {
    let ts = NODE.ask(&json!({ "op": "registry" }))?;
    let row =
        |r: &navori_core::render::retirements::Retired| json!([r.id, r.successor, r.claude_marker]);
    let mut ts = ts;
    let mut rust = json!([
        RETIRED_SKILLS.iter().map(row).collect::<Vec<_>>(),
        RETIRED_HOOKS.iter().map(row).collect::<Vec<_>>(),
        RETIRED_AGENTS.iter().map(row).collect::<Vec<_>>(),
    ]);
    // Divergence `publisher-retired-render`: Rust retires the `publisher` agent (it has no
    // successor) and sends `commit-pr-pilot` to the `publish` skill. The pinned TS knows neither,
    // so its `commit-pr-pilot` successor is rewritten and Rust's `publisher` row is left out.
    if support::declared("publisher-retired-render") {
        if let Some(rows) = ts[2].as_array_mut() {
            for row in rows.iter_mut().filter(|r| r[0] == "commit-pr-pilot") {
                row[1] = json!("publish");
            }
        }
        if let Some(rows) = rust[2].as_array_mut() {
            rows.retain(|r| r[0] != "publisher");
        }
    }
    if ts != rust {
        return Err(first_difference(&ts, &rust));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    // Covers: R41
    #[test]
    fn authorship_matches(
        shape in shape(),
        shell in prop::bool::ANY,
        with_marker in prop::bool::weighted(0.7),
        verify in prop::bool::ANY,
        missing in prop::bool::weighted(0.05),
    ) {
        let root = BASE.join("authorship");
        let _ = std::fs::remove_dir_all(&root);
        let rel = if shell { "dir/file.sh" } else { "dir/SKILL.md" };
        if !missing {
            place(&root, rel, "unit-base", shape);
        }
        let marker = with_marker.then_some("unit-base");
        let ts = NODE
            .ask(&json!({ "op": "authorship", "root": root.to_string_lossy(), "rel": rel, "marker": marker, "verify": verify }))
            .map_err(TestCaseError::fail)?;
        let rust = navori_authorship(&DiskView(&root), rel, marker, verify).as_str();
        prop_assert_eq!(ts, json!(rust), "{:?}", shape);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    // Covers: R41
    #[test]
    fn retirements_match(
        config in config(),
        shapes in prop::collection::vec(prop::option::weighted(0.6, shape()), candidates().len()),
        // A hand-written settings file the render merges into, or one it must skip (broken JSON,
        // not an object), each naming the plugin script.
        settings in prop::option::weighted(0.6, pick(&[
            r#"{"hooks":{"x":"bash .claude/scripts/guard-search-routing.sh"}}"#,
            r#"{"hooks": "bash .claude/scripts/guard-search-routing.sh""#,
            r#"["guard-search-routing.sh"]"#,
        ])),
        retired_asset in prop::bool::weighted(0.05),
    ) {
        let root = BASE.join("repo");
        let _ = std::fs::remove_dir_all(&root);
        for ((rel, marker), shape) in candidates().iter().zip(&shapes) {
            if let Some(shape) = shape {
                place(&root, rel, marker, *shape);
            }
        }
        if let Some(settings) = &settings {
            write(&root, ".claude/settings.json", settings);
        }
        if retired_asset {
            write(&root, ".claude/scripts/check-jscpd.sh", "echo old\n");
        }
        write(&root, "navori.config.json", &config);
        let ts = NODE
            .ask(&json!({ "op": "render", "root": root.to_string_lossy() }))
            .map_err(TestCaseError::fail)?;
        let skipped = ts["settingsSkipped"].as_bool().unwrap_or(false);
        let leftover = RETIRED_PLUGINS.iter().any(|(_, p)| p.assets.iter().any(|a| root.join(a).exists()));
        match rust_plan(&root, &config, skipped) {
            Some(_) if ts.get("threw").is_some() => prop_assert!(sub_blocks_delegate(&root, &config), "ts threw: {}", ts),
            Some(rust) => prop_assert!(ts["report"] == rust, "{}\n{}\n{:?}", first_difference(&ts["report"], &rust), config, shapes),
            None => prop_assert!(ts.get("threw").is_some() || leftover, "rust declined, ts: {} for {}", ts, config),
        }
    }
}

// ---- Step 8.7f (#1484): gated units retired only when pristine. ----

/// The gated workflow skills (`GATED_WORKFLOW_SKILL_FLAGS`).
const GATED_SKILLS: [&str; 4] = ["plan-simple", "plan-advanced", "dominio", "author-skill"];

/// The gated hooks (`GATED_HOOK_PREDICATES`).
const GATED_HOOKS: [&str; 7] = [
    "implementer-no-markdown",
    "master-plan-context",
    "master-accept-confirm",
    "routing-watch",
    "model-advisor",
    "audit-mode-trigger",
    "audit-mode-close",
];

/// What sits at a gated unit's path.
#[derive(Debug, Clone, Copy)]
enum Gated {
    Absent,
    /// The flags-on render, byte for byte.
    Pristine,
    /// The render plus text the user wrote after it.
    Edited,
    /// The render stamped by a newer navori.
    Newer,
    /// A file navori never wrote.
    Foreign,
    /// The render, with a sibling file in its skill directory.
    Sibling,
}

fn gated_state() -> BoxedStrategy<Gated> {
    prop_oneof![
        2 => Just(Gated::Absent),
        4 => Just(Gated::Pristine),
        2 => Just(Gated::Edited),
        1 => Just(Gated::Newer),
        1 => Just(Gated::Foreign),
        1 => Just(Gated::Sibling),
    ]
    .boxed()
}

/// The core asset rendered into an empty destination with every opt-in on: what a flags-on
/// render wrote.
fn flags_on_render(asset: &str, marker: &str, style: CommentStyle) -> Result<String, String> {
    let bytes = assets::core(&format!("core-assets/{asset}"))
        .ok_or_else(|| format!("no core asset {asset}"))?;
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let parsed = config::read(
        br#"{"name":"demo","engines":["claude"],"preset":"custom","language":"es","project":{},"harness":{"planTiers":true,"authoring":true,"scribeOwnsMarkdown":true,"masterPlan":true},"hooks":{"modelAdvisor":true,"auditMode":true}}"#,
    )
    .map_err(|e| format!("{e:?}"))?;
    let config = config::effective_config(&parsed.data);
    let rendered = render_managed_file(&RenderManagedFileInput {
        asset: text,
        style,
        existing: None,
        managed_id: marker,
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config: &config,
        extra_vars: std::collections::BTreeMap::new(),
        transform: None,
        engine: Some("claude"),
        force_overwrite: false,
        ambient_floor: None,
    })
    .map_err(|_| format!("{asset} does not render"))?;
    Ok(rendered.content)
}

/// Writes `rel` in `state`; `dir_skill` units list the sibling file's directory.
fn place_gated(root: &Path, rel: &str, content: &str, state: Gated) {
    match state {
        Gated::Absent => {}
        Gated::Pristine => write(root, rel, content),
        // Divergence retire-strip-user-text: see `Shape::UserLine`.
        Gated::Edited if support::declared("retire-strip-user-text") => write(root, rel, content),
        Gated::Edited => write(root, rel, &format!("{content}\nmine\n")),
        Gated::Newer => write(
            root,
            rel,
            &content.replace(
                &format!("version=\"{STAMP_VERSION}\""),
                "version=\"999.0.0\"",
            ),
        ),
        Gated::Foreign => write(root, rel, "# mine\n"),
        Gated::Sibling => {
            write(root, rel, content);
            if let Some(parent) = Path::new(rel).parent() {
                write(root, &parent.join("notes.md").to_string_lossy(), "mine\n");
            }
        }
    }
}

fn gated_config() -> BoxedStrategy<String> {
    (
        prop::collection::vec(prop::bool::ANY, 6),
        prop::bool::weighted(0.2),
        prop::collection::vec(pick(&GATED_SKILLS), 0..3),
    )
        .prop_map(|(flags, audit_always, local)| {
            format!(
                r#"{{"name":"demo","engines":["claude"],"preset":"custom","language":"es","project":{{"localSkills":{}}},"harness":{{"planTiers":{},"authoring":{},"scribeOwnsMarkdown":{},"masterPlan":{}}},"hooks":{{"modelAdvisor":{},"auditMode":{}}}{}}}"#,
                json!(local),
                flags[0],
                flags[1],
                flags[2],
                flags[3],
                flags[4],
                flags[5],
                if audit_always { r#","audit":{"mode":"always"}"# } else { "" },
            )
        })
        .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    // Covers: R41
    #[test]
    fn gated_retirements_match(
        config in gated_config(),
        skill_states in prop::collection::vec(gated_state(), GATED_SKILLS.len() * 2),
        hook_states in prop::collection::vec(gated_state(), GATED_HOOKS.len()),
        scribe_state in gated_state(),
    ) {
        let root = BASE.join("gated");
        let _ = std::fs::remove_dir_all(&root);
        for (index, id) in GATED_SKILLS.iter().enumerate() {
            let content = flags_on_render(&format!("skills/{id}.md"), id, CommentStyle::Html).map_err(TestCaseError::fail)?;
            // A flat file has no directory to share: a sibling there is just the render.
            let flat = match skill_states[index * 2] {
                Gated::Sibling => Gated::Pristine,
                other => other,
            };
            place_gated(&root, &format!(".claude/skills/{id}.md"), &content, flat);
            let dir = skill_states[index * 2 + 1];
            place_gated(&root, &format!(".claude/skills/{id}/SKILL.md"), &content, dir);
        }
        for (id, state) in GATED_HOOKS.iter().zip(&hook_states) {
            let marker = format!("{id}-base");
            let content = flags_on_render(&format!("hooks/{id}.sh"), &marker, CommentStyle::Shell).map_err(TestCaseError::fail)?;
            place_gated(&root, &format!(".claude/hooks/{id}.sh"), &content, *state);
        }
        let scribe = flags_on_render("agents/scribe.md", "scribe-base", CommentStyle::Html).map_err(TestCaseError::fail)?;
        place_gated(&root, ".claude/agents/scribe.md", &scribe, scribe_state);
        write(&root, "navori.config.json", &config);
        let ts = NODE
            .ask(&json!({ "op": "render", "root": root.to_string_lossy() }))
            .map_err(TestCaseError::fail)?;
        match rust_plan(&root, &config, false) {
            Some(_) if ts.get("threw").is_some() => prop_assert!(false, "ts threw: {}", ts),
            Some(rust) => prop_assert!(ts["report"] == rust, "{}\n{}", first_difference(&ts["report"], &rust), config),
            None => prop_assert!(false, "rust declined for {}", config),
        }
    }
}
