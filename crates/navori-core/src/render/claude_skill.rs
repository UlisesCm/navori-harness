//! `composeFreshClaudeSkill` and `normalizeClaudeSkill` (`engines/claude/index.ts`, spec 0043):
//! the bytes a Claude render writes for one skill, used as the oracle of "is this copy pristine"
//! when a workspace stops writing it.

use crate::STAMP_VERSION;
use crate::config::effective_config;
use crate::js_json::JsValue;
use crate::markers::CommentStyle;
use crate::render::harness_files::{asset_text, claude_skill_dest};
use crate::render::harness_plan::PlannedUnit;
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::plan::CORE_SOURCE_ID;
use crate::render::plugins::LoadedPlugin;
use crate::render::sub_blocks::compose_sub_block;

/// `composeClaudeSkill`: the managed asset rendered over `existing` (an empty directory when
/// `None`), then every plugin sub-block aimed at the skill's file. `None` where the TS throws.
fn compose_claude_skill(
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    existing: Option<&str>,
    ambient_floor: Option<&str>,
    transform: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    let effective = effective_config(config);
    let dest = claude_skill_dest(&skill.id);
    let text = asset_text(&skill.asset).ok()?;
    let mut content = render_managed_file(&RenderManagedFileInput {
        asset: &text,
        style: CommentStyle::Html,
        existing,
        managed_id: &skill.managed_id,
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config: &effective,
        extra_vars: Default::default(),
        transform,
        engine: Some("claude"),
        force_overwrite: false,
        ambient_floor,
    })
    .ok()?
    .content;
    for plugin in plugins {
        for asset in &plugin.skill_assets {
            if asset.inject_into.as_deref() != Some(dest.as_str()) {
                continue;
            }
            content = compose_sub_block(&effective, ambient_floor, &content, plugin, asset, &dest)
                .ok()?
                .1;
        }
    }
    Some(content)
}

/// `composeFreshClaudeSkill`: what `render` writes for `skill` into an empty directory.
/// `transform` is the asset rewrite of a hoisted skill (`hoistTransform`), `None` otherwise.
#[must_use]
pub fn compose_fresh_claude_skill(
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    ambient_floor: Option<&str>,
    transform: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    compose_claude_skill(skill, config, plugins, None, ambient_floor, transform)
}

/// `normalizeClaudeSkill`: an on-disk copy rewritten the way a render would write it now (the
/// asset's own frontmatter keys refreshed, a missing plugin sub-block added), the user's keys,
/// text and hand-edited blocks left as they are.
#[must_use]
pub fn normalize_claude_skill(
    on_disk: &str,
    skill: &PlannedUnit,
    config: &JsValue,
    plugins: &[LoadedPlugin],
    ambient_floor: Option<&str>,
    transform: Option<&dyn Fn(&str) -> String>,
) -> Option<String> {
    compose_claude_skill(
        skill,
        config,
        plugins,
        Some(on_disk),
        ambient_floor,
        transform,
    )
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::render::collect::RepoView;
    use crate::render::harness_plan::resolve_harness_plan;
    use crate::render::removable::KeepReason;
    use crate::render::workspace_skills::{PlannedSkill, plan_omitted_skill_removal};

    /// In-memory repo: regular files by repo-relative path.
    struct Files(BTreeMap<String, String>);

    impl RepoView for Files {
        fn read(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }

        fn read_regular(&self, rel: &str) -> Option<String> {
            self.read(rel)
        }

        fn exists(&self, rel: &str) -> bool {
            self.0.contains_key(rel) || self.0.keys().any(|k| k.starts_with(&format!("{rel}/")))
        }

        fn lexists(&self, rel: &str) -> bool {
            self.exists(rel)
        }

        fn list_dir(&self, rel: &str) -> Option<Vec<String>> {
            let prefix = format!("{rel}/");
            Some(
                self.0
                    .keys()
                    .filter_map(|k| k.strip_prefix(&prefix))
                    .map(|k| k.split('/').next().unwrap_or(k).to_owned())
                    .collect(),
            )
        }

        fn symlink(&self, _rel: &str) -> Option<bool> {
            Some(false)
        }
    }

    fn config() -> JsValue {
        crate::js_json::parse(r#"{"name":"demo","preset":"custom","engines":["claude"]}"#)
            .unwrap_or(JsValue::Null)
    }

    fn first_skill(config: &JsValue) -> PlannedUnit {
        resolve_harness_plan(&effective_config(config), None, true, Some("claude"))
            .skills
            .into_iter()
            .next()
            .expect("a core skill")
    }

    fn removal(
        unit: &PlannedUnit,
        on_disk: &str,
        extra: &[(&str, &str)],
    ) -> (usize, usize, Vec<KeepReason>) {
        let config = config();
        let expected = compose_fresh_claude_skill(unit, &config, &[], None, None).expect("fresh");
        let mut files = BTreeMap::from([(
            format!(".claude/skills/{}/SKILL.md", unit.id),
            on_disk.to_owned(),
        )]);
        for (name, body) in extra {
            files.insert(
                format!(".claude/skills/{}/{name}", unit.id),
                (*body).to_owned(),
            );
        }
        let normalize = |d: &str| {
            normalize_claude_skill(d, unit, &config, &[], None, None)
                .unwrap_or_else(|| d.to_owned())
        };
        let planned = PlannedSkill {
            id: unit.id.clone(),
            asset_path: unit.asset.rel.clone(),
            managed_id: unit.managed_id.clone(),
        };
        let plan = plan_omitted_skill_removal(
            &Files(files),
            ".claude/skills",
            &planned,
            &expected,
            Some(&normalize),
        );
        (
            plan.removals.len(),
            plan.removals.iter().filter(|r| r.recursive).count(),
            plan.kept.iter().map(|(_, reason)| *reason).collect(),
        )
    }

    #[test]
    fn a_pristine_copy_is_removed_with_its_directory() {
        let unit = first_skill(&config());
        let fresh = compose_fresh_claude_skill(&unit, &config(), &[], None, None).expect("fresh");
        assert_eq!(removal(&unit, &fresh, &[]), (1, 1, vec![]));
    }

    #[test]
    fn only_skill_md_goes_when_the_directory_holds_more() {
        let unit = first_skill(&config());
        let fresh = compose_fresh_claude_skill(&unit, &config(), &[], None, None).expect("fresh");
        assert_eq!(
            removal(&unit, &fresh, &[("notes.txt", "mine")]),
            (1, 0, vec![])
        );
    }

    #[test]
    fn a_copy_with_the_users_text_is_kept() {
        let unit = first_skill(&config());
        let fresh = compose_fresh_claude_skill(&unit, &config(), &[], None, None).expect("fresh");
        let edited = format!("{fresh}\nmy own notes\n");
        let (removals, _, kept) = removal(&unit, &edited, &[]);
        assert_eq!(removals, 0);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn a_file_navori_never_wrote_is_foreign() {
        let unit = first_skill(&config());
        let (removals, _, kept) = removal(&unit, "# hand written\n", &[]);
        assert_eq!((removals, kept), (0, vec![KeepReason::Foreign]));
    }
}
