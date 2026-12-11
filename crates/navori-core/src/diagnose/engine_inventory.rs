//! `buildEngineInventory(config, cwd)` (`commands/doctor.ts`): the per-engine harness inventory of
//! `doctor --json`, so a CI job can assert Claude/Codex parity after `render --all`.
//!
//! Only the disk engines (`claude`, `codex`) carry one. The result is the union across the repo
//! root and every monorepo workspace whose directory exists, plus what each plugin contributes.
//! Read-only.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::diagnose::health::{Unmodeled, configured_engines};
use crate::diagnose::jsv::{get, get_text, js_sort, object, strings};
use crate::js_json::JsValue;
use crate::posix;
use crate::render::harness_plan::resolve_harness_plan;
use crate::render::monorepo::{effective_config_for_workspace, enabled_workspaces};
use crate::render::plugins::{LoadedPlugin, load_enabled_plugins};
use crate::render::presets::{LoadedPreset, load_preset};
use crate::render::skill_scopes::SkillScopes;
use crate::render::workspace_skills::SkillEngine;

/// One place a harness is rendered: the repo root or a workspace.
pub(crate) struct Location {
    /// Its directory.
    pub(crate) cwd: PathBuf,
    /// Its effective config.
    pub(crate) config: Config,
    /// `.` or the workspace's path.
    pub(crate) path: String,
}

/// The root, then every enabled workspace (those whose directory is gone only with
/// `include_missing`).
pub(crate) fn locations(config: &Config, cwd: &Path, include_missing: bool) -> Vec<Location> {
    let mut out = vec![Location {
        cwd: cwd.to_path_buf(),
        config: config.clone(),
        path: ".".to_owned(),
    }];
    for ws in enabled_workspaces(&config.data) {
        let dir = PathBuf::from(posix::resolve(&cwd.to_string_lossy(), &ws.path));
        if !include_missing && !dir.exists() {
            continue; // an orphaned workspace: render skips it too
        }
        out.push(Location {
            cwd: dir,
            config: Config {
                data: effective_config_for_workspace(&config.data, &ws),
                warnings: Vec::new(),
            },
            path: ws.path.clone(),
        });
    }
    out
}

/// `loadPreset(loc.config.preset, loc.cwd)` unless it is `custom` or unset.
pub(crate) fn location_preset(loc: &Location) -> Result<Option<LoadedPreset>, Unmodeled> {
    match get_text(&loc.config.data, "preset") {
        Some(id) if !id.is_empty() && id != "custom" => {
            load_preset(&id, &loc.cwd).map_err(|_| Unmodeled)
        }
        _ => Ok(None),
    }
}

/// The skill engine of a disk engine name.
pub(crate) fn skill_engine(engine: &str) -> Option<SkillEngine> {
    match engine {
        "claude" => Some(SkillEngine::Claude),
        "codex" => Some(SkillEngine::Codex),
        _ => None,
    }
}

/// `plugin.manifest.hooks ?? []`.
pub(crate) fn plugin_hooks(plugin: &LoadedPlugin) -> Vec<&JsValue> {
    match get(&plugin.manifest, "hooks") {
        Some(JsValue::Array(items)) => items.iter().collect(),
        _ => Vec::new(),
    }
}

/// `hook.matcher ?? "*"`.
pub(crate) fn plugin_hook_matcher(hook: &JsValue) -> String {
    get_text(hook, "matcher").unwrap_or_else(|| "*".to_owned())
}

#[derive(Default)]
struct Bucket {
    agents: BTreeSet<String>,
    skills: BTreeSet<String>,
    scripts: BTreeSet<String>,
    hooks: BTreeSet<String>,
}

/// `buildEngineInventory(config, cwd)`.
///
/// # Errors
/// [`Unmodeled`] where a preset, a plugin or a skill plan cannot be loaded.
pub fn build_engine_inventory(config: &Config, cwd: &Path) -> Result<JsValue, Unmodeled> {
    let disk: Vec<String> = configured_engines(&config.data)
        .ok_or(Unmodeled)?
        .into_iter()
        .filter(|engine| engine == "claude" || engine == "codex")
        .collect();
    if disk.is_empty() {
        return Ok(object(Vec::new()));
    }
    let mut buckets: Vec<(String, Bucket)> = Vec::new();
    for engine in &disk {
        if !buckets.iter().any(|(name, _)| name == engine) {
            buckets.push((engine.clone(), Bucket::default()));
        }
    }
    let scopes = SkillScopes::new(config, cwd).map_err(|_| Unmodeled)?;
    for loc in locations(config, cwd, false) {
        let preset = location_preset(&loc)?;
        let plugins = load_enabled_plugins(get(&loc.config.data, "plugins"))
            .map_err(|_| Unmodeled)?
            .loaded;
        for engine in &disk {
            let skill = skill_engine(engine).ok_or(Unmodeled)?;
            let plan = resolve_harness_plan(
                &loc.config.data,
                preset.as_ref(),
                engine == "claude",
                Some(engine),
            );
            let scope = scopes
                .scope(skill, &loc.path, &loc.config.data)
                .map_err(|_| Unmodeled)?;
            let Some((_, bucket)) = buckets.iter_mut().find(|(name, _)| name == engine) else {
                return Err(Unmodeled);
            };
            bucket
                .agents
                .extend(plan.agents.iter().map(|agent| agent.id.clone()));
            bucket.skills.extend(scope.ids);
            bucket
                .hooks
                .extend(plan.hooks.iter().map(|hook| hook.id.clone()));
            for plugin in &plugins {
                bucket
                    .skills
                    .extend(plugin.skill_assets.iter().map(|s| s.id.clone()));
                bucket
                    .scripts
                    .extend(plugin.script_assets.iter().map(|s| s.dest.clone()));
                bucket
                    .hooks
                    .extend(plugin_hooks(plugin).into_iter().map(|hook| {
                        format!(
                            "{}:{}",
                            get_text(hook, "event").unwrap_or_default(),
                            plugin_hook_matcher(hook)
                        )
                    }));
            }
        }
    }
    let sorted = |set: BTreeSet<String>| {
        let mut items: Vec<String> = set.into_iter().collect();
        js_sort(&mut items);
        strings(&items)
    };
    Ok(object(
        buckets
            .into_iter()
            .map(|(engine, bucket)| {
                let value = object(vec![
                    ("agents", sorted(bucket.agents)),
                    ("skills", sorted(bucket.skills)),
                    ("scripts", sorted(bucket.scripts)),
                    ("hooks", sorted(bucket.hooks)),
                ]);
                (engine, value)
            })
            .collect::<Vec<_>>()
            .iter()
            .map(|(engine, value)| (engine.as_str(), value.clone()))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json;

    fn config(json: &str) -> Config {
        Config {
            data: js_json::parse(json).unwrap_or(JsValue::Null),
            warnings: Vec::new(),
        }
    }

    // Covers: R73
    #[test]
    fn only_the_disk_engines_have_an_inventory_and_claude_keeps_the_orchestrator() {
        let none = build_engine_inventory(
            &config(r#"{"engines":["cursor"],"preset":"custom"}"#),
            Path::new("/nonexistent"),
        );
        assert_eq!(none.map(|v| v.stringify(None)), Ok(Some("{}".to_owned())));
        let both = build_engine_inventory(
            &config(r#"{"engines":["claude","codex"],"preset":"custom"}"#),
            Path::new("/nonexistent"),
        )
        .map(|v| v.stringify(None).unwrap_or_default())
        .unwrap_or_default();
        assert!(
            both.starts_with(
                r#"{"claude":{"agents":["architect","auditor","implementer","orchestrator""#
            ),
            "{both}"
        );
        let codex = both.split(r#""codex":"#).nth(1).unwrap_or_default();
        assert!(
            !codex.starts_with(r#"{"agents":["architect","auditor","implementer","orchestrator""#)
        );
    }
}
