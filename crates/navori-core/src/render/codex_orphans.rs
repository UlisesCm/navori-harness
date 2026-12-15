//! The Codex orphan scans (`orphanScans` of `engines/codex/index.ts` run by `collectOrphans` of
//! `engines/shared/execute-plan.ts`, spec 0059 T19): agents, skill directories, skill policy
//! sidecars, hooks and scripts the render no longer plans, removed when navori wrote them
//! untouched and kept, with the reason, otherwise.
//!
//! A [`CodexScanScope`] adds what the workspace-skill scope judges (spec 0043): the units a skill
//! directory is compared against, the skills the root hoists, and under `root` the three files a
//! workspace no longer holds.
//!
//! A script under `.codex/scripts/` goes first through the shared retired-asset policy
//! (`retiredAssetKeepReason`): a retired plugin's script something still calls is kept with that
//! reason, anything else falls through to the generic authorship test.

use std::collections::BTreeMap;
use std::path::Path;

use crate::STAMP_VERSION;
use crate::js_json::JsValue;
use crate::markers::CommentStyle;
use crate::render::assets;
use crate::render::codex_agents::CodexDelegate;
use crate::render::codex_policies::{build_engram_policy_shell, build_role_policy_shell};
use crate::render::codex_root_scope::{CodexScanScope, CodexUnit};
use crate::render::codex_skills::is_manual_only;
use crate::render::collect::{PendingWrite, RepoView};
use crate::render::harness_files::asset_text;
use crate::render::harness_plan::{AssetRef, HarnessPlan};
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::native_hooks::strip_signature;
use crate::render::plan::CORE_SOURCE_ID;
use crate::render::plugin_scripts::{ScriptEngine, plugin_script_placements};
use crate::render::plugins::LoadedPlugin;
use crate::render::presets::AssetRoot;
use crate::render::removable::{
    Authorship, KeepReason, Pristine, RetireDecision, is_removable_navori_file,
    navori_authorship_pristine, retire_decision_of, strip_write,
};
use crate::render::retirements::{PendingRemoval, RetiredAssetContext, retired_asset_keep_reason};

/// `KeptOrphan`: a path a scan matched but did not remove, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptOrphan {
    /// Path relative to the repo root.
    pub rel_path: String,
    /// `newer`, `foreign` or `modified`, or what the retired-asset policy found.
    pub reason: KeepReason,
}

impl KeptOrphan {
    /// A path kept for an authorship verdict that is not `ours`.
    fn of_authorship(rel_path: &str, verdict: Authorship) -> Self {
        Self {
            rel_path: rel_path.to_owned(),
            // `Ours` is never kept: every caller tests it first.
            reason: KeepReason::of_authorship(verdict).unwrap_or(KeepReason::Modified),
        }
    }
}

/// What the scans found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexOrphans {
    /// Paths to delete, in scan order.
    pub removals: Vec<PendingRemoval>,
    /// Paths kept, in scan order.
    pub kept: Vec<KeptOrphan>,
    /// Files navori wrote blocks into that also hold the user's text: the content with the
    /// blocks cut, written over the file (#1610).
    pub strips: Vec<PendingWrite>,
    /// Paths of `removals` the scan reports as `removed-trimmed` (the skill copies a workspace
    /// under `root` no longer writes).
    pub trimmed_removed: Vec<String>,
}

/// What a directory entry is, as a `Dirent` reports it (symlinks are neither).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Other,
}

/// `readDirSafe`: entry names in `readdir` order (libuv sorts them bytewise), `[]` on error.
fn read_dir_safe(cwd: &Path, rel: &str) -> Vec<(String, Kind)> {
    let Ok(entries) = std::fs::read_dir(cwd.join(rel)) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Kind)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let kind = match entry.file_type() {
                Ok(t) if t.is_file() => Kind::File,
                Ok(t) if t.is_dir() => Kind::Dir,
                _ => Kind::Other,
            };
            Some((name, kind))
        })
        .collect();
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    out
}

/// `freshRender`: a placement rendered into an empty destination.
fn fresh_render(
    asset: &str,
    managed_id: &str,
    source: &str,
    config: &JsValue,
    extra_vars: BTreeMap<String, String>,
) -> Result<String, CodexDelegate> {
    let input = RenderManagedFileInput {
        asset,
        style: CommentStyle::Shell,
        existing: None,
        managed_id,
        source,
        version: STAMP_VERSION,
        config,
        extra_vars,
        transform: None,
        engine: Some("codex"),
        force_overwrite: false,
        ambient_floor: None,
    };
    render_managed_file(&input)
        .map(|rendered| rendered.content)
        .map_err(|_| CodexDelegate)
}

/// `hookRequest(hook).extraVars`: the policies `role-guard` and `engram-write-guard` compile.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws.
pub fn codex_hook_extra_vars(
    id: &str,
    config: &JsValue,
) -> Result<BTreeMap<String, String>, CodexDelegate> {
    Ok(match id {
        "role-guard" => {
            BTreeMap::from([("rolePolicy".to_owned(), build_role_policy_shell(config))])
        }
        "engram-write-guard" => BTreeMap::from([(
            "engramPolicy".to_owned(),
            build_engram_policy_shell().ok_or(CodexDelegate)?,
        )]),
        _ => BTreeMap::new(),
    })
}

/// Whether an asset exists (`existsSync(assetPath)`).
fn asset_exists(asset: &AssetRef) -> bool {
    match &asset.root {
        AssetRoot::Bundled => assets::core(&format!("core-assets/{}", asset.rel)).is_some(),
        AssetRoot::Local(dir) => dir.join(&asset.rel).exists(),
    }
}

/// The `expected` of the hooks scan: the hook's fresh render, from its plan entry or its core
/// asset, or `None` when no asset backs it.
fn hook_expected(
    rel: &str,
    plan: &HarnessPlan,
    config: &JsValue,
) -> Result<Option<String>, CodexDelegate> {
    // `rel.slice(".codex/hooks/".length, -".sh".length)`, in UTF-16 units.
    let name: Vec<u16> = rel[".codex/hooks/".len()..].encode_utf16().collect();
    let Some(id) = name
        .len()
        .checked_sub(3)
        .and_then(|end| String::from_utf16(&name[..end]).ok())
    else {
        return Ok(None);
    };
    let (asset, managed_id) = match plan.hooks.iter().find(|hook| hook.id == id) {
        Some(hook) => (hook.asset.clone(), hook.managed_id.clone()),
        None => (
            AssetRef {
                root: AssetRoot::Bundled,
                rel: format!("hooks/{id}.sh"),
            },
            format!("{id}-base"),
        ),
    };
    if !asset_exists(&asset) {
        return Ok(None);
    }
    let text = asset_text(&asset).map_err(|_| CodexDelegate)?;
    fresh_render(
        &text,
        &managed_id,
        CORE_SOURCE_ID,
        config,
        codex_hook_extra_vars(&id, config)?,
    )
    .map(Some)
}

/// The `expected` of the scripts scan: an enabled plugin's script, rendered fresh.
fn script_expected(
    rel: &str,
    plugins: &[LoadedPlugin],
    config: &JsValue,
) -> Result<Option<String>, CodexDelegate> {
    for plugin in plugins {
        for placement in plugin_script_placements(plugin, ScriptEngine::Codex) {
            if placement.dest_rel_path != rel {
                continue;
            }
            let text = assets::plugin(&placement.plugin_dir, &placement.script.src)
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .ok_or(CodexDelegate)?;
            return fresh_render(
                text,
                &placement.managed_id,
                &placement.source,
                config,
                BTreeMap::new(),
            )
            .map(Some);
        }
    }
    Ok(None)
}

/// `routeRetired`: the retire criterion for a file nothing compares to a fresh render (#1610).
/// A malformed file is kept as `modified`, one with the user's text is queued as a strip; true
/// when the caller must NOT queue the removal.
fn route_retired(view: &dyn RepoView, rel: &str, config: &JsValue, out: &mut CodexOrphans) -> bool {
    match retire_decision_of(view, rel, config) {
        RetireDecision::Remove => false,
        RetireDecision::Keep => {
            out.kept.push(KeptOrphan {
                rel_path: rel.to_owned(),
                reason: KeepReason::Modified,
            });
            true
        }
        RetireDecision::Strip(content) => {
            out.strips.push(strip_write(rel, content));
            true
        }
    }
}

/// The `file` shape: a hand-edited block is kept, a copy carrying the user's text is compared to
/// its fresh render (`expected`) or, without one, cut around its blocks.
fn scan_file(
    view: &dyn RepoView,
    rel: &str,
    expected: Option<&str>,
    normalize: Option<&dyn Fn(&str) -> String>,
    config: &JsValue,
    out: &mut CodexOrphans,
) {
    let pristine = expected.map(|expected| Pristine {
        expected,
        normalize,
    });
    match navori_authorship_pristine(view, rel, None, true, pristine.as_ref()) {
        Authorship::Ours => {
            if expected.is_none() && route_retired(view, rel, config, out) {
                return;
            }
            out.removals.push(PendingRemoval {
                rel_path: rel.to_owned(),
                recursive: false,
            });
        }
        verdict => out.kept.push(KeptOrphan::of_authorship(rel, verdict)),
    }
}

/// A removable file inside a skill directory: the directory goes when it is the only child.
/// Returns the path queued for removal.
fn remove_nested(
    cwd: &Path,
    dir: &str,
    file_rel: &str,
    file_name: &str,
    out: &mut CodexOrphans,
) -> String {
    let children = read_dir_safe(cwd, dir);
    let only = children.len() == 1 && children[0].0 == file_name;
    let rel_path = if only { dir } else { file_rel }.to_owned();
    out.removals.push(PendingRemoval {
        rel_path: rel_path.clone(),
        recursive: only,
    });
    rel_path
}

/// Every Codex orphan scan of a render without a workspace-skill scope.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws or the scan is not modeled.
pub fn collect_codex_orphans(
    view: &dyn RepoView,
    cwd: &Path,
    plan: &HarnessPlan,
    installed: &[String],
    config: &JsValue,
    plugins: &[LoadedPlugin],
) -> Result<CodexOrphans, CodexDelegate> {
    collect_codex_orphans_scoped(
        view,
        cwd,
        plan,
        installed,
        config,
        plugins,
        &CodexScanScope::default(),
    )
}

/// The skill directory scan (`shape: "skill-dir"`): a directory the plan does not desire goes when
/// navori wrote it. With a unit, a copy carrying anything the user wrote is kept (spec 0043 R3);
/// without one, the marker test and the retire criterion decide.
fn scan_skill_dirs(
    view: &dyn RepoView,
    cwd: &Path,
    desired: &[String],
    config: &JsValue,
    plugins: &[LoadedPlugin],
    scope: &CodexScanScope<'_>,
    out: &mut CodexOrphans,
) -> Result<(), CodexDelegate> {
    for (name, kind) in read_dir_safe(cwd, ".agents/skills") {
        let dir = format!(".agents/skills/{name}");
        let rel = format!("{dir}/SKILL.md");
        if kind != Kind::Dir || desired.contains(&rel) || !view.exists(&rel) {
            continue;
        }
        let unit = scope.unit_at(&name);
        // A unit whose fresh bytes cannot be composed is a throw in the TS.
        let expected = match unit {
            Some(unit) => Some(unit.fresh(plugins, scope.floor).ok_or(CodexDelegate)?),
            None => None,
        };
        let normalize = |on_disk: &str| {
            unit.map_or_else(
                || on_disk.to_owned(),
                |unit| unit.normalize(on_disk, plugins, scope.floor),
            )
        };
        let pristine = expected.as_deref().map(|expected| Pristine {
            expected,
            normalize: Some(&normalize),
        });
        let verdict =
            navori_authorship_pristine(view, &rel, None, pristine.is_some(), pristine.as_ref());
        if verdict != Authorship::Ours {
            out.kept.push(KeptOrphan::of_authorship(&rel, verdict));
            continue;
        }
        if pristine.is_none() && route_retired(view, &rel, config, out) {
            continue;
        }
        let removal = remove_nested(cwd, &dir, &rel, "SKILL.md", out);
        if scope.root {
            out.trimmed_removed.push(removal);
        }
    }
    Ok(())
}

/// Every Codex orphan scan, in the adapter's order, under the workspace-skill `scope`.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws or the scan is not modeled.
pub fn collect_codex_orphans_scoped(
    view: &dyn RepoView,
    cwd: &Path,
    plan: &HarnessPlan,
    installed: &[String],
    config: &JsValue,
    plugins: &[LoadedPlugin],
    scope: &CodexScanScope<'_>,
) -> Result<CodexOrphans, CodexDelegate> {
    let mut out = CodexOrphans::default();

    // Agents.
    let agents: Vec<String> = plan
        .agents
        .iter()
        .map(|a| format!(".codex/agents/{}.toml", a.id))
        .collect();
    for (name, kind) in read_dir_safe(cwd, ".codex/agents") {
        let rel = format!(".codex/agents/{name}");
        if kind != Kind::File || !name.ends_with(".toml") || agents.contains(&rel) {
            continue;
        }
        scan_file(view, &rel, None, None, config, &mut out);
    }

    // Skill directories: the plan's skills and the root's hoists are desired.
    let skills: Vec<String> = plan
        .skills
        .iter()
        .map(|s| s.id.as_str())
        .chain(scope.hoisted.iter().map(|h| h.id.as_str()))
        .chain(scope.local.iter().map(String::as_str))
        .map(|id| format!(".agents/skills/{id}/SKILL.md"))
        .collect();
    scan_skill_dirs(view, cwd, &skills, config, plugins, scope, &mut out)?;

    // Skill policy sidecars.
    let mut manual: Vec<String> = Vec::new();
    for skill in plan
        .skills
        .iter()
        .chain(scope.hoisted.iter().map(|hoist| &hoist.unit))
    {
        if is_manual_only(&asset_text(&skill.asset).map_err(|_| CodexDelegate)?) {
            manual.push(format!(".agents/skills/{}/agents/openai.yaml", skill.id));
        }
    }
    manual.extend(
        scope
            .local_manual
            .iter()
            .map(|id| format!(".agents/skills/{id}/agents/openai.yaml")),
    );
    for (name, kind) in read_dir_safe(cwd, ".agents/skills") {
        let rel = format!(".agents/skills/{name}/agents/openai.yaml");
        if kind != Kind::Dir || manual.contains(&rel) || !view.exists(&rel) {
            continue;
        }
        if is_removable_navori_file(view, &rel, None) {
            if !route_retired(view, &rel, config, &mut out) {
                remove_nested(
                    cwd,
                    &format!(".agents/skills/{name}/agents"),
                    &rel,
                    "openai.yaml",
                    &mut out,
                );
            }
        } else {
            let reason = navori_authorship_pristine(view, &rel, None, false, None);
            out.kept.push(KeptOrphan::of_authorship(&rel, reason));
        }
    }

    // Hooks: judged against their fresh render, past navori's signature line.
    let normalize = |on_disk: &str| strip_signature(on_disk).to_owned();
    for (name, kind) in read_dir_safe(cwd, ".codex/hooks") {
        let rel = format!(".codex/hooks/{name}");
        if kind != Kind::File || installed.contains(&rel) {
            continue;
        }
        let expected = hook_expected(&rel, plan, config)?;
        scan_file(
            view,
            &rel,
            expected.as_deref(),
            Some(&normalize),
            config,
            &mut out,
        );
    }

    // Scripts: the retired-asset policy runs BEFORE the generic authorship test (one context per
    // scan, so the hook sources are read at most once). It reads `.codex/config.toml` only when
    // this render left that file alone.
    let config_paths = if scope.config_toml_skipped {
        vec![cwd.join(".codex/config.toml")]
    } else {
        Vec::new()
    };
    let mut retired_ctx = RetiredAssetContext::new(cwd, config, config_paths);
    for (name, kind) in read_dir_safe(cwd, ".codex/scripts") {
        let rel = format!(".codex/scripts/{name}");
        if kind != Kind::File || !name.ends_with(".sh") || installed.contains(&rel) {
            continue;
        }
        if let Some(reason) = retired_asset_keep_reason(&cwd.join(&rel), &mut retired_ctx) {
            out.kept.push(KeptOrphan {
                rel_path: rel,
                reason,
            });
            continue;
        }
        let expected = script_expected(&rel, plugins, config)?;
        scan_file(view, &rel, expected.as_deref(), None, config, &mut out);
    }

    // Spec 0043 R8: the files a workspace under `root` no longer writes, removed only when
    // nothing the user wrote sits outside navori's block.
    if let Some(fresh) = scope.root_fresh.filter(|_| scope.root) {
        for (name, kind) in read_dir_safe(cwd, ".codex") {
            let expected = match name.as_str() {
                "config.toml" => &fresh.config_toml,
                "orchestrator.md" => &fresh.orchestrator,
                _ => continue,
            };
            if kind == Kind::File {
                let rel = format!(".codex/{name}");
                scan_file(view, &rel, Some(expected), None, config, &mut out);
            }
        }
        for (name, kind) in read_dir_safe(cwd, ".codex/rules") {
            if kind == Kind::File && name == "navori.rules" {
                let rel = ".codex/rules/navori.rules";
                scan_file(view, rel, Some(&fresh.rules), None, config, &mut out);
            }
        }
    }
    // A rewrite that cut a surrogate pair is not modeled.
    if scope.units.iter().any(CodexUnit::delegated) {
        return Err(CodexDelegate);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json;
    use crate::markers::{InjectOptions, MarkerMeta, inject_managed_section};
    use crate::render::collect::DiskView;
    use crate::render::harness_plan::resolve_harness_plan;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    /// A scratch repo with `files` written, scanned, then removed.
    fn scan(files: &[(&str, String)]) -> (CodexOrphans, std::path::PathBuf) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "navori-codex-orphans-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in files {
            let path = root.join(rel);
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(&root));
            let _ = std::fs::write(path, text);
        }
        let config =
            js_json::parse(r#"{"name":"demo","engines":["codex"]}"#).unwrap_or(JsValue::Null);
        let plan = resolve_harness_plan(&config, None, false, Some("codex"));
        let found = collect_codex_orphans(&DiskView(&root), &root, &plan, &[], &config, &[]);
        let _ = std::fs::remove_dir_all(&root);
        (found.unwrap_or_default(), root)
    }

    // Divergence: retire-strip-user-text
    #[test]
    fn codex_orphans_agent_toml_with_a_user_line_is_stripped() {
        let (found, _) = scan(&[(
            ".codex/agents/gone.toml",
            format!("{}# mine\n", block("gone", true)),
        )]);
        assert!(found.removals.is_empty());
        assert_eq!(found.strips.len(), 1);
        assert_eq!(found.strips[0].rel_path, ".codex/agents/gone.toml");
        assert_eq!(found.strips[0].content, "# mine\n");
    }

    #[test]
    fn codex_orphans_pristine_agent_toml_is_removed() {
        let (found, _) = scan(&[(".codex/agents/gone.toml", block("gone", true))]);
        assert_eq!(found.removals.len(), 1);
        assert!(found.strips.is_empty());
    }

    #[test]
    fn codex_orphans_sidecar_with_a_user_line_is_stripped_and_its_directory_stays() {
        let (found, _) = scan(&[
            (".agents/skills/x/SKILL.md", String::new()),
            (
                ".agents/skills/x/agents/openai.yaml",
                format!("{}mine: 1\n", block("policy", true)),
            ),
        ]);
        assert!(
            found
                .removals
                .iter()
                .all(|r| !r.rel_path.ends_with("agents"))
        );
        assert!(
            found
                .strips
                .iter()
                .any(|s| s.rel_path == ".agents/skills/x/agents/openai.yaml")
        );
    }

    #[test]
    fn codex_orphans_pristine_sidecar_only_child_removes_its_directory() {
        let (found, _) = scan(&[(".agents/skills/x/agents/openai.yaml", block("policy", true))]);
        assert!(
            found
                .removals
                .iter()
                .any(|r| r.rel_path == ".agents/skills/x/agents" && r.recursive)
        );
    }

    #[test]
    fn codex_orphans_skill_without_a_unit_and_a_user_line_is_stripped() {
        let (found, _) = scan(&[(
            ".agents/skills/gone/SKILL.md",
            format!("{}# mine\n", block("gone-base", false)),
        )]);
        assert!(found.removals.is_empty());
        assert_eq!(found.strips[0].content, "# mine\n");
    }

    /// The Codex copies of the retired `audit-mode-*` hooks have no asset left: an untouched one
    /// is an orphan that goes, one edited inside its block (hash mismatch) is kept.
    #[test]
    fn codex_orphans_retired_audit_hooks_are_hash_verified() {
        let untouched = |id: &str| block(&format!("{id}-base"), true);
        let (found, _) = scan(&[
            (
                ".codex/hooks/audit-mode-trigger.sh",
                untouched("audit-mode-trigger"),
            ),
            (
                ".codex/hooks/audit-mode-close.sh",
                untouched("audit-mode-close").replace("Body.", "Body, edited."),
            ),
        ]);
        let removed: Vec<&str> = found.removals.iter().map(|r| r.rel_path.as_str()).collect();
        assert_eq!(removed, [".codex/hooks/audit-mode-trigger.sh"]);
        assert_eq!(found.kept.len(), 1);
        assert_eq!(found.kept[0].rel_path, ".codex/hooks/audit-mode-close.sh");
        assert_eq!(found.kept[0].reason, KeepReason::Modified);
    }

    const RETIRED_SCRIPT: &str = ".codex/scripts/check-cognitive.sh";

    #[test]
    fn codex_orphans_retired_script_the_policy_lets_go_is_removed() {
        let (found, _) = scan(&[(RETIRED_SCRIPT, block("check-cognitive", true))]);
        let removed: Vec<&str> = found.removals.iter().map(|r| r.rel_path.as_str()).collect();
        assert_eq!(removed, [RETIRED_SCRIPT]);
        assert!(found.kept.is_empty());
    }

    #[test]
    fn codex_orphans_retired_script_still_called_is_kept_with_the_policy_reason() {
        let (found, _) = scan(&[
            (RETIRED_SCRIPT, block("check-cognitive", true)),
            (".husky/pre-commit", format!("sh {RETIRED_SCRIPT}\n")),
        ]);
        assert!(found.removals.is_empty());
        assert_eq!(found.kept.len(), 1);
        assert_eq!(found.kept[0].rel_path, RETIRED_SCRIPT);
        assert_eq!(found.kept[0].reason, KeepReason::HookReferenced);
    }

    #[test]
    fn codex_orphans_edited_retired_script_is_kept_as_modified() {
        let edited = block("check-cognitive", true).replace("Body.", "Body, edited.");
        let (found, _) = scan(&[(RETIRED_SCRIPT, edited)]);
        assert!(found.removals.is_empty());
        assert_eq!(found.kept[0].reason, KeepReason::Modified);
    }

    #[test]
    fn codex_orphans_script_that_is_no_retired_asset_follows_the_generic_test() {
        let (found, _) = scan(&[(".codex/scripts/other.sh", block("other", true))]);
        assert_eq!(found.removals.len(), 1);
        assert!(found.kept.is_empty());
    }

    #[test]
    fn codex_orphans_open_block_is_kept_as_modified() {
        let open = block("gone", true).replace("# navori:managed end id=\"gone\"\n", "");
        let (found, _) = scan(&[(".codex/agents/gone.toml", open)]);
        assert!(found.removals.is_empty() && found.strips.is_empty());
        assert_eq!(found.kept.len(), 1);
        assert_eq!(found.kept[0].reason, KeepReason::Modified);
    }
}
