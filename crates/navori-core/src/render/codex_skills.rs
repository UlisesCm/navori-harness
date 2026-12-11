//! Codex skills (`placeSkill`, `codexSkillRequest`, the `agents/openai.yaml` requests of
//! `extraFiles` and the skill sub-block loops of `finalize` in `engines/codex/index.ts`, spec 0059
//! T19): each planned skill under `.agents/skills/<id>/SKILL.md` adapted to Codex, the policy
//! sidecar of a manual-only skill, and the plugin sub-blocks aimed at a skill.

use std::collections::BTreeMap;
use std::path::Path;

use crate::STAMP_VERSION;
use crate::config::effective_config;
use crate::js_json::JsValue;
use crate::markers::{
    CommentStyle, InjectOptions, InjectStatus, Kept, MarkerMeta, inject_managed_section,
    remove_managed_section, remove_managed_section_guarded,
};
use crate::render::codex_agents::CodexDelegate;
use crate::render::codex_compat::adapt_harness_text_for_codex;
use crate::render::collect::{
    BodyRequest, Collected, PendingWrite, RepoView, collect_body, collect_managed, read_if_exists,
};
use crate::render::context::Lang;
use crate::render::frontmatter::{
    get_frontmatter_field, remove_frontmatter_field, split_frontmatter, strip_frontmatter,
};
use crate::render::harness_files::asset_text;
use crate::render::harness_plan::{PlannedUnit, resolve_harness_plan};
use crate::render::interpolate::{InterpolateOptions, interpolate};
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::plan::CORE_SOURCE_ID;
use crate::render::plugins::{
    LoadedPlugin, PluginSkill, RETIRED_PLUGIN_SUB_BLOCKS, load_enabled_plugins,
};
use crate::render::presets::{LoadedPreset, load_preset};

/// `OPENAI_MANUAL_ONLY_POLICY`: Codex's native `allow_implicit_invocation: false` (#823).
pub const OPENAI_MANUAL_ONLY_POLICY: &str = "policy:\n  allow_implicit_invocation: false\n";

/// `.agents/skills/<id>/SKILL.md`.
#[must_use]
pub fn codex_skill_dest(id: &str) -> String {
    format!(".agents/skills/{id}/SKILL.md")
}

/// `SKILL_INJECT_RE`: `/^\.claude\/skills\/([a-z0-9-]+)(?:\/SKILL)?\.md$/`, the target skill id.
#[must_use]
pub fn skill_inject_target(inject_into: &str) -> Option<&str> {
    let rest = inject_into.strip_prefix(".claude/skills/")?;
    let id = rest
        .strip_suffix("/SKILL.md")
        .or_else(|| rest.strip_suffix(".md"))?;
    (!id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    .then_some(id)
}

/// `isManualOnlySkill`: the skill's own frontmatter says `disable-model-invocation: true`.
#[must_use]
pub fn is_manual_only(raw: &str) -> bool {
    get_frontmatter_field(
        split_frontmatter(raw).frontmatter,
        "disable-model-invocation",
    )
    .is_some_and(|value| value == "true")
}

/// What the skill placements contribute.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexSkills {
    /// One entry per planned skill, in plan order.
    pub files: Vec<Collected>,
    /// `manualOnlySkillIds`, in plan order.
    pub manual_only: Vec<String>,
}

/// `placeSkill` over the planned skills: the asset rendered with the Codex transform.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws.
pub fn collect_codex_skills(
    view: &dyn RepoView,
    skills: &[PlannedUnit],
    config: &JsValue,
    ambient_floor: Option<&str>,
    lang: Lang,
) -> Result<CodexSkills, CodexDelegate> {
    adapt_harness_text_for_codex("").ok_or(CodexDelegate)?;
    let mut out = CodexSkills::default();
    for skill in skills {
        let (manual_only, collected) =
            collect_skill(view, skill, config, None, ambient_floor, lang)?;
        if manual_only {
            out.manual_only.push(skill.id.clone());
        }
        out.files.push(collected);
    }
    Ok(out)
}

/// The `transform` of `codexSkillRequest`: the optional `slug-id` rewrite of a hoist, then
/// `adaptHarnessTextForCodex`, then `disable-model-invocation` dropped (#823). The caller checked
/// that the adaptation is modeled.
fn codex_skill_rewrite(text: &str, hoist: Option<&dyn Fn(&str) -> String>) -> String {
    let hoisted = hoist.map_or_else(|| text.to_owned(), |rewrite| rewrite(text));
    remove_frontmatter_field(
        &adapt_harness_text_for_codex(&hoisted).unwrap_or_default(),
        "disable-model-invocation",
    )
}

/// One skill placed with `codexSkillRequest`: whether its source is manual-only, and the
/// collected `SKILL.md`.
fn collect_skill(
    view: &dyn RepoView,
    skill: &PlannedUnit,
    config: &JsValue,
    hoist: Option<&dyn Fn(&str) -> String>,
    ambient_floor: Option<&str>,
    lang: Lang,
) -> Result<(bool, Collected), CodexDelegate> {
    let raw = asset_text(&skill.asset).map_err(|_| CodexDelegate)?;
    let transform = |text: &str| codex_skill_rewrite(text, hoist);
    let dest = codex_skill_dest(&skill.id);
    let existing = read_if_exists(view, &dest).map_err(|_| CodexDelegate)?;
    let input = RenderManagedFileInput {
        asset: &raw,
        style: CommentStyle::Html,
        existing: existing.as_deref(),
        managed_id: &skill.managed_id,
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config,
        extra_vars: BTreeMap::new(),
        transform: Some(&transform),
        engine: Some("codex"),
        force_overwrite: false,
        ambient_floor,
    };
    let collected = collect_managed(view, &dest, &input, false, lang).map_err(|_| CodexDelegate)?;
    Ok((is_manual_only(&raw), collected))
}

/// A placement of `createHoistAdapter`: destination, managed id and what was collected.
pub type HoistPlacement = (String, String, Collected);

/// What `createHoistAdapter` places for one hoisted skill (`codex/index.ts:1208-1230`): the skill
/// under its final name, rendered with ITS workspace's `config`, then its `agents/openai.yaml`
/// sidecar when the source skill is manual-only. `hoist` is the `slug-id` rewrite.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws.
pub fn collect_hoisted_codex_skill(
    view: &dyn RepoView,
    skill: &PlannedUnit,
    config: &JsValue,
    hoist: Option<&dyn Fn(&str) -> String>,
    ambient_floor: Option<&str>,
    lang: Lang,
) -> Result<Vec<HoistPlacement>, CodexDelegate> {
    adapt_harness_text_for_codex("").ok_or(CodexDelegate)?;
    let (manual_only, collected) = collect_skill(view, skill, config, hoist, ambient_floor, lang)?;
    let mut out = vec![(
        codex_skill_dest(&skill.id),
        skill.managed_id.clone(),
        collected,
    )];
    if manual_only {
        let policy =
            collect_openai_policies(view, std::slice::from_ref(&skill.id), ambient_floor, lang)?;
        out.push((
            format!(".agents/skills/{}/agents/openai.yaml", skill.id),
            format!("{}-openai-policy", skill.id),
            policy.into_iter().next().ok_or(CodexDelegate)?,
        ));
    }
    Ok(out)
}

/// The `agents/openai.yaml` requests of `extraFiles`, one per manual-only skill.
///
/// # Errors
/// [`CodexDelegate`] when a destination cannot be read.
pub fn collect_openai_policies(
    view: &dyn RepoView,
    ids: &[String],
    ambient_floor: Option<&str>,
    lang: Lang,
) -> Result<Vec<Collected>, CodexDelegate> {
    ids.iter()
        .map(|id| {
            let path = format!(".agents/skills/{id}/agents/openai.yaml");
            let managed_id = format!("{id}-openai-policy");
            let request = BodyRequest::new(
                &path,
                &managed_id,
                OPENAI_MANUAL_ONLY_POLICY,
                CommentStyle::Shell,
            );
            collect_body(view, &request, ambient_floor, lang).map_err(|_| CodexDelegate)
        })
        .collect()
}

/// `codexSubBlockBody`: the plugin skill without frontmatter, interpolated and adapted.
fn sub_block_body(
    plugin: &LoadedPlugin,
    skill: &PluginSkill,
    config: &JsValue,
) -> Result<String, CodexDelegate> {
    let raw = crate::render::assets::plugin(&plugin.dir, &skill.path)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or(CodexDelegate)?;
    adapt_harness_text_for_codex(&interpolate(
        strip_frontmatter(raw),
        config,
        &InterpolateOptions::default(),
    ))
    .ok_or(CodexDelegate)
}

/// What `planCodexSkills` returns.
#[derive(Debug, Clone)]
pub struct CodexSkillPlan {
    /// The skills a Codex render of the config plans.
    pub skills: Vec<PlannedUnit>,
    /// False when the declared preset did not load, so its skills are missing from `skills`.
    pub preset_loaded: bool,
    /// The enabled plugins, which a skill's fresh bytes include.
    pub plugins: Vec<LoadedPlugin>,
}

/// `config[key]` when it is a string.
fn string_at(value: &JsValue, key: &str) -> Option<String> {
    match value {
        JsValue::Object(object) => match object.get(key) {
            Some(JsValue::String(text)) => text.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// `planCodexSkills(cwd, config, { repoRoot })` (`codex/index.ts:263-275`): the skills a Codex
/// render would plan, without rendering anything and without warnings.
///
/// # Errors
/// [`CodexDelegate`] where a preset or a plugin cannot be loaded.
pub fn plan_codex_skills(
    input_config: &JsValue,
    repo_root: &Path,
) -> Result<CodexSkillPlan, CodexDelegate> {
    let config = effective_config(input_config);
    let preset_id = string_at(&config, "preset");
    let preset: Option<LoadedPreset> = match preset_id.as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => load_preset(id, repo_root).map_err(|_| CodexDelegate)?,
    };
    let preset_loaded = match preset_id.as_deref() {
        None | Some("" | "custom") => true,
        Some(id) => preset
            .as_ref()
            .is_some_and(|p| string_at(&p.def, "id").as_deref() == Some(id)),
    };
    let plugins = match &config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let plugins = load_enabled_plugins(plugins.as_ref())
        .map_err(|_| CodexDelegate)?
        .loaded;
    Ok(CodexSkillPlan {
        skills: resolve_harness_plan(&config, preset.as_ref(), false, Some("codex")).skills,
        preset_loaded,
        plugins,
    })
}

/// `composeCodexSkill`: the managed asset rendered over `existing` (an empty directory when
/// `None`) with the Codex transform, then every plugin sub-block aimed at the skill. `None` where
/// the TS throws.
fn compose_codex_skill(
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    existing: Option<&str>,
    ambient_floor: Option<&str>,
    hoist: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    adapt_harness_text_for_codex("")?;
    let effective = effective_config(config);
    let text = asset_text(&skill.asset).ok()?;
    let transform = |text: &str| codex_skill_rewrite(text, hoist);
    let mut content = render_managed_file(&RenderManagedFileInput {
        asset: &text,
        style: CommentStyle::Html,
        existing,
        managed_id: &skill.managed_id,
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config: &effective,
        extra_vars: BTreeMap::new(),
        transform: Some(&transform),
        engine: Some("codex"),
        force_overwrite: false,
        ambient_floor,
    })
    .ok()?
    .content;
    for plugin in plugins {
        for asset in &plugin.skill_assets {
            if asset.inject_into.as_deref().and_then(skill_inject_target) != Some(skill.id.as_str())
            {
                continue;
            }
            let meta = MarkerMeta {
                source: Some(format!("@navori/plugin-{}", plugin.manifest_id())),
                version: Some(STAMP_VERSION.to_owned()),
                ..MarkerMeta::default()
            };
            content = inject_managed_section(
                &content,
                &asset.id,
                &sub_block_body(plugin, asset, &effective).ok()?,
                &meta,
                InjectOptions {
                    ambient_floor,
                    ..InjectOptions::default()
                },
            )
            .output;
        }
    }
    Some(content)
}

/// `composeFreshCodexSkill`: the bytes `render` writes for `skill` into an empty directory (spec
/// 0043). `hoist` is the `slug-id` rewrite of a hoisted skill.
#[must_use]
pub fn compose_fresh_codex_skill(
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    ambient_floor: Option<&str>,
    hoist: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    compose_codex_skill(skill, config, plugins, None, ambient_floor, hoist)
}

/// `normalizeCodexSkill`: an on-disk copy refreshed the way a render would write it now.
#[must_use]
pub fn normalize_codex_skill(
    on_disk: &str,
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    ambient_floor: Option<&str>,
    hoist: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    compose_codex_skill(skill, config, plugins, Some(on_disk), ambient_floor, hoist)
}

/// The content a finalize loop edits: the pending write, else the file on disk.
fn current(
    view: &dyn RepoView,
    pending: &[PendingWrite],
    rel: &str,
) -> Result<(Option<usize>, Option<String>), CodexDelegate> {
    if let Some(index) = pending.iter().position(|write| write.rel_path == rel) {
        return Ok((Some(index), Some(pending[index].content.clone())));
    }
    Ok((None, read_if_exists(view, rel).map_err(|_| CodexDelegate)?))
}

fn store(
    pending: &mut Vec<PendingWrite>,
    at: Option<usize>,
    rel: &str,
    content: String,
    status: InjectStatus,
) {
    match at {
        Some(index) => pending[index].content = content,
        None => pending.push(PendingWrite {
            rel_path: rel.to_owned(),
            content,
            status,
            chmod_exec: false,
        }),
    }
}

/// The three skill sub-block loops of `finalize`: plugin skills injected into their target
/// skill, those of disabled plugins stripped, then retired ones stripped when pristine. Returns
/// the warnings, in order.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws.
pub fn apply_codex_skill_sub_blocks(
    view: &dyn RepoView,
    pending: &mut Vec<PendingWrite>,
    enabled: &[LoadedPlugin],
    disabled: &[LoadedPlugin],
    config: &JsValue,
    ambient_floor: Option<&str>,
    lang: Lang,
) -> Result<Vec<String>, CodexDelegate> {
    let mut warnings = Vec::new();
    for plugin in enabled {
        let plugin_id = plugin.manifest_id();
        for skill in &plugin.skill_assets {
            let Some(id) = skill.inject_into.as_deref().and_then(skill_inject_target) else {
                continue;
            };
            let target = codex_skill_dest(id);
            let (at, base) = current(view, pending, &target)?;
            let Some(base) = base else {
                warnings.push(crate::i18n::plugin_skill_not_injected(
                    lang, &skill.id, &plugin_id, &target,
                ));
                continue;
            };
            let meta = MarkerMeta {
                source: Some(format!("@navori/plugin-{plugin_id}")),
                version: Some(STAMP_VERSION.to_owned()),
                ..MarkerMeta::default()
            };
            let injected = inject_managed_section(
                &base,
                &skill.id,
                &sub_block_body(plugin, skill, config)?,
                &meta,
                InjectOptions {
                    ambient_floor,
                    ..InjectOptions::default()
                },
            );
            if at.is_some()
                || matches!(
                    injected.status,
                    InjectStatus::Created | InjectStatus::Updated
                )
            {
                store(pending, at, &target, injected.output, injected.status);
            }
        }
    }
    for plugin in disabled {
        for skill in &plugin.skill_assets {
            let Some(id) = skill.inject_into.as_deref().and_then(skill_inject_target) else {
                continue;
            };
            let target = codex_skill_dest(id);
            let (at, Some(content)) = current(view, pending, &target)? else {
                continue;
            };
            let stripped = remove_managed_section(&content, &skill.id, CommentStyle::Html);
            if stripped != content {
                store(pending, at, &target, stripped, InjectStatus::Updated);
            }
        }
    }
    for (_, _, entries) in RETIRED_PLUGIN_SUB_BLOCKS {
        for (block, path) in *entries {
            let Some(id) = skill_inject_target(path) else {
                continue;
            };
            let target = codex_skill_dest(id);
            let (at, Some(content)) = current(view, pending, &target)? else {
                continue;
            };
            match remove_managed_section_guarded(&content, block, CommentStyle::Html, STAMP_VERSION)
            {
                Ok(stripped) if stripped != content => {
                    store(pending, at, &target, stripped, InjectStatus::Updated);
                }
                Ok(_) => {}
                Err(kept) => warnings.push(format!(
                    "kept {target} \u{2014} retired block {block} is {}",
                    match kept {
                        Kept::Newer => "from a newer navori",
                        Kept::Modified => "edited by hand",
                    }
                )),
            }
        }
    }
    Ok(warnings)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::render::collect::RepoView;

    struct Empty;

    impl RepoView for Empty {
        fn read(&self, _rel: &str) -> Option<String> {
            None
        }

        fn read_regular(&self, _rel: &str) -> Option<String> {
            None
        }

        fn exists(&self, _rel: &str) -> bool {
            false
        }

        fn lexists(&self, _rel: &str) -> bool {
            false
        }

        fn list_dir(&self, _rel: &str) -> Option<Vec<String>> {
            None
        }

        fn symlink(&self, _rel: &str) -> Option<bool> {
            Some(false)
        }
    }

    fn config() -> JsValue {
        crate::js_json::parse(r#"{"name":"demo","preset":"custom","engines":["codex"]}"#)
            .unwrap_or(JsValue::Null)
    }

    fn planned() -> CodexSkillPlan {
        plan_codex_skills(&config(), Path::new("/repo")).expect("plans")
    }

    #[test]
    fn the_plan_is_the_one_the_engine_renders() {
        let plan = planned();
        assert!(plan.preset_loaded);
        assert!(!plan.skills.is_empty());
        let engine = collect_codex_skills(
            &Empty,
            &plan.skills,
            &effective_config(&config()),
            None,
            Lang::Es,
        )
        .expect("collects");
        assert_eq!(engine.files.len(), plan.skills.len());
    }

    #[test]
    fn a_fresh_copy_normalizes_to_itself_and_drops_the_claude_only_key() {
        let plan = planned();
        for skill in &plan.skills {
            let fresh = compose_fresh_codex_skill(skill, &config(), &plan.plugins, None, None)
                .expect("fresh");
            assert!(!fresh.contains("disable-model-invocation"));
            let again = normalize_codex_skill(&fresh, skill, &config(), &plan.plugins, None, None)
                .expect("normalizes");
            assert_eq!(again, fresh);
        }
    }

    #[test]
    fn a_hoisted_skill_carries_its_final_name_and_a_manual_only_one_its_sidecar() {
        let plan = planned();
        let manual = plan
            .skills
            .iter()
            .find(|skill| is_manual_only(&asset_text(&skill.asset).unwrap_or_default()))
            .expect("a manual-only core skill");
        let mut unit = manual.clone();
        unit.id = "api-manual".to_owned();
        unit.managed_id = "api-manual".to_owned();
        let rename = |text: &str| text.replacen("name: ", "name: api-", 1);
        let placed = collect_hoisted_codex_skill(
            &Empty,
            &unit,
            &effective_config(&config()),
            Some(&rename),
            None,
            Lang::Es,
        )
        .expect("collects");
        let rels: Vec<&str> = placed.iter().map(|(rel, _, _)| rel.as_str()).collect();
        assert_eq!(
            rels,
            [
                ".agents/skills/api-manual/SKILL.md",
                ".agents/skills/api-manual/agents/openai.yaml"
            ]
        );
        assert_eq!(placed[1].1, "api-manual-openai-policy");
    }

    /// `sub_block_body` leaves out what `codexSubBlockBody` applies besides the interpolation:
    /// `conditionOrchestration` and `pluginExtraVars`. The second returns `{}` in the TS
    /// (`plugin-extra-vars.ts:18`); the first changes bytes only for a `navori:if` marker, and
    /// plugins are embedded, so what could reach a skill's sub-block is the bundled set. If a
    /// plugin skill aimed at a skill ever carries a marker, port `conditionOrchestration` into
    /// `sub_block_body` before it ships, or a pristine copy would be judged modified.
    #[test]
    fn no_bundled_plugin_skill_aimed_at_a_skill_carries_condition_markers() {
        let mut checked = 0;
        for (path, bytes) in crate::render::assets::under("packages/plugins/") {
            let Some(id) = path
                .strip_prefix("packages/plugins/")
                .and_then(|rest| rest.strip_suffix("/plugin.json"))
            else {
                continue;
            };
            let manifest = std::str::from_utf8(bytes)
                .ok()
                .and_then(crate::js_json::parse)
                .expect("a plugin manifest parses");
            let JsValue::Object(manifest) = manifest else {
                continue;
            };
            let Some(JsValue::Array(skills)) = manifest.get("skills") else {
                continue;
            };
            for skill in skills {
                let JsValue::Object(skill) = skill else {
                    continue;
                };
                let (Some(JsValue::String(file)), Some(JsValue::String(into))) =
                    (skill.get("file"), skill.get("injectInto"))
                else {
                    continue;
                };
                let (Some(file), Some(into)) = (file.to_rust(), into.to_rust()) else {
                    continue;
                };
                if skill_inject_target(&into).is_none() {
                    continue;
                }
                let text = crate::render::assets::plugin(id, &file).expect("the asset is bundled");
                let text = std::str::from_utf8(text).expect("utf-8");
                assert!(
                    !text.contains("navori:if"),
                    "{id}/{file} is aimed at {into} and carries a condition marker"
                );
                checked += 1;
            }
        }
        assert!(checked > 0, "no plugin skill is aimed at a skill");
    }
}
