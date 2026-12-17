//! `prepareClaudeEngine(...).finalize()` of a full root render (spec 0058 T14): every ported step
//! assembled in the TS order into one pure plan.
//!
//! Pending writes follow the TS array: step 1 (context files, then `CLAUDE.md`), step 2
//! (`settings.json`), step 2.5 (`.mcp.json`), the shared spine (agents, skills, hooks), then
//! `progress/`, preset hooks and plugin scripts, with sub-blocks edited in place or appended.
//! Skips follow the TS too: steps 1–2.5, steps 5–7, the spine, then the sub-blocks.
//!
//! `options.force` (`render --force`) reaches the steps that honor it in the TS: `settings.json`,
//! `.mcp.json` and the native settings wiring.
//!
//! The native hook wiring runs last, as in `finalize`: ported hooks are wrapped and signed, and
//! `settings.json` registers them natively.
//!
//! Warnings follow the TS order (T16): the steps', then the preset, library and quality-gate
//! notes, the sub-blocks, retirements, marker-less collisions and missing local skills.

use std::path::Path;

use crate::config::effective_config;
use crate::i18n;
use crate::js_json::JsValue;
use crate::markers::tidy_removal_active;
use crate::render::block_plan::{AssetStatus, PlanEntry, PlanOptions, UpdateAvailable};
use crate::render::claude_files::{collect_claude_files_scoped, session_state_on};
use crate::render::claude_md::plan_claude_md;
use crate::render::claude_settings::build_claude_settings;
use crate::render::claude_skill::{compose_fresh_claude_skill, normalize_claude_skill};
use crate::render::collect::{PendingWrite, RepoView, SkippedFile, read_if_exists};
use crate::render::context::Lang;
use crate::render::harness_files::{
    collect_harness_files, collect_harness_files_with, filter_inventory,
};
use crate::render::harness_plan::{HarnessPlan, preset_hooks, resolve_harness_plan};
use crate::render::library_skills::unknown_libraries;
use crate::render::mcp_file::{
    MCP_PATH, declares_mcp_server, plan_mcp_registration, vacates_mcp_file,
};
use crate::render::native_hook::NativeEngine;
use crate::render::native_hooks::{
    NativeHooksInput, apply_native_claude_settings, embedded_native_hooks, finalize_native_hooks,
};
use crate::render::owned_paths::{ClaudeOwnedInput, claude_owned_paths_scoped};
use crate::render::plugins::{load_disabled_plugins, load_enabled_plugins};
use crate::render::presets::load_preset;
use crate::render::removable::KeepReason;
use crate::render::retirements::{
    PendingRemoval, RetirementInput, RetirementScope, plan_retirements_scoped,
};
use crate::render::settings_file::{SETTINGS_PATH, SettingsPlan, plan_settings};
use crate::render::sub_blocks::{SubBlockCtx, SubBlockTrim, apply_sub_blocks_scoped};
use crate::render::workspace_skills::{
    HoistTransform, HoistUnit, PlannedSkill, WorkspaceHarness, plan_omitted_skill_removal,
};

/// Some step delegates: the invocation goes to the TS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeEngineDelegate;

/// The finalized plan of a Claude render (`CollectedPlan` plus the report fields).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClaudeEnginePlan {
    /// Files to write, in the TS order.
    pub pending: Vec<PendingWrite>,
    /// Paths to delete, in the TS order.
    pub removals: Vec<PendingRemoval>,
    /// Files kept, in the TS order.
    pub skipped: Vec<SkippedFile>,
    /// The warnings of the ported steps, in step order.
    pub warnings: Vec<String>,
    /// `(relPath, overwrittenKeys)` of markerless destinations adopted by name.
    pub collisions: Vec<(String, Vec<String>)>,
    /// Index in `warnings` of the first `collisionWarnings` line (one per collision), which the
    /// commit rewrites with the backup path.
    pub collision_warnings_at: usize,
    /// Blocks whose version on disk is older (`CLAUDE.md` plan, then sub-blocks).
    pub updates_available: Vec<UpdateAvailable>,
    /// Blocks written by a newer navori.
    pub downgrades: Vec<UpdateAvailable>,
    /// The sealed owned paths `guard-destructive` embeds.
    pub owned_paths: String,
    /// `inspected`: destinations the engine looked at, written or not.
    pub inspected: usize,
    /// `claudeMdEntries`: `(asset id, status)` of every `CLAUDE.md` block, in plan order.
    pub claude_md_entries: Vec<(String, AssetStatus)>,
    /// The same entries as the plan built them: asset (with its condition) and rendered body,
    /// which `sync` reports for a conflicting block.
    pub claude_md_plan: Vec<PlanEntry>,
    /// `languageFallbacks`.
    pub language_fallbacks: Vec<String>,
    /// `kept` of the omitted-skill removal (8.9): copies of skills this workspace no longer writes
    /// that stay, with the repo-relative path and the reason.
    pub trimmed_kept: Vec<(String, KeepReason)>,
    /// Paths of `removals` that are copies of skills the workspace no longer writes: their status
    /// is `removed-trimmed`, not `removed-condition-false`.
    pub trimmed_removed: Vec<String>,
}

fn text(config: &JsValue, key: &str) -> Option<String> {
    match config {
        JsValue::Object(object) => match object.get(key) {
            Some(JsValue::String(value)) => value.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// `config.project?.[key] ?? []`, its strings.
fn project_list(config: &JsValue, key: &str) -> Vec<String> {
    let JsValue::Object(root) = config else {
        return Vec::new();
    };
    let Some(JsValue::Object(project)) = root.get("project") else {
        return Vec::new();
    };
    match project.get(key) {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(s) => s.to_rust(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `config.qualityGate?.fast` is truthy.
fn quality_gate_fast(config: &JsValue) -> bool {
    let JsValue::Object(root) = config else {
        return false;
    };
    match root.get("qualityGate") {
        Some(JsValue::Object(gate)) => gate
            .get("fast")
            .is_some_and(crate::render::block_plan::truthy),
        _ => false,
    }
}

/// `resolveLocalSkillPath(cwd, id) !== null`: a plain id whose directory form exists.
fn local_skill_present(view: &dyn RepoView, id: &str) -> bool {
    let trimmed =
        crate::integrity::js_trim_end(id.trim_start_matches(crate::integrity::is_js_whitespace));
    if id.is_empty() || trimmed != id || id.contains(['/', '\\']) || id.contains("..") {
        return false;
    }
    view.exists(&format!(".claude/skills/{id}/SKILL.md"))
}

fn delegate<T, E>(result: Result<T, E>) -> Result<T, ClaudeEngineDelegate> {
    result.map_err(|_| ClaudeEngineDelegate)
}

/// `delegate`, except that a file which does not parse is a skip when the caller only counts
/// (`tolerate_corrupt_json`): the TS marks it `skipped` and renders the rest.
fn tolerate_corrupt<E>(
    view: &dyn RepoView,
    rel_path: &str,
    options: &PlanOptions,
    result: Result<SettingsPlan, E>,
) -> Result<SettingsPlan, ClaudeEngineDelegate> {
    match result {
        Ok(plan) => Ok(plan),
        Err(_) if options.tolerate_corrupt_json => match read_if_exists(view, rel_path) {
            // Only text `JSON.parse` rejects is a skip; valid JSON Rust cannot model delegates.
            Ok(Some(text))
                if matches!(
                    crate::js_json::parse_checked(&text),
                    Err(crate::js_json::ParseFailure::Invalid(_))
                ) =>
            {
                Ok(SettingsPlan::Skip {
                    reason: String::new(),
                    status: None,
                })
            }
            _ => Err(ClaudeEngineDelegate),
        },
        Err(_) => Err(ClaudeEngineDelegate),
    }
}

/// Runs `run` with the asset rewrite of a hoisted skill (`hoistTransform`), delegating when the
/// rewrite did something the port does not model (a cut surrogate pair).
fn with_hoist_rewrite<T>(
    hoist: &HoistUnit,
    run: impl FnOnce(Option<&dyn Fn(&str) -> String>) -> T,
) -> Result<T, ClaudeEngineDelegate> {
    HoistTransform::scoped(&hoist.id, hoist.workspace_name.as_deref(), run)
        .ok_or(ClaudeEngineDelegate)
}

/// Pushes a JSON file's plan onto the plan arrays; whether it was skipped.
fn place(
    plan: SettingsPlan,
    rel_path: &str,
    pending: &mut Vec<PendingWrite>,
    skipped: &mut Vec<SkippedFile>,
) -> bool {
    match plan {
        SettingsPlan::Noop => false,
        SettingsPlan::Skip { reason, status } => {
            skipped.push(SkippedFile {
                rel_path: rel_path.to_owned(),
                reason,
                status,
                resolution: None,
                markerless_resolution: None,
                chmod_exec: false,
            });
            true
        }
        SettingsPlan::Write { content, status } => {
            pending.push(PendingWrite {
                rel_path: rel_path.to_owned(),
                content,
                status,
                chmod_exec: false,
            });
            false
        }
    }
}

/// Plans a full Claude render of the repo at `repo_root` (read through `view`).
///
/// # Errors
/// [`ClaudeEngineDelegate`] when any step delegates (monorepo workspaces, a preset or plugin
/// the TS rejects, an unreadable destination, a retired plugin's asset on disk, …).
pub fn plan_claude_engine(
    view: &dyn RepoView,
    input_config: &JsValue,
    repo_root: &Path,
    options: &PlanOptions,
) -> Result<ClaudeEnginePlan, ClaudeEngineDelegate> {
    let config = effective_config(input_config);
    let lang = Lang::resolve(text(&config, "language").as_deref());
    let floor = options.ambient_floor.as_deref();
    // Spec 0018: `minimal` and `root` trim the workspace; the root render carries no scope.
    let trimmed = options
        .harness_scope
        .is_some_and(WorkspaceHarness::is_trimmed);
    // Spec 0043: under `root` the workspace keeps its context file and nothing else.
    let root_scope = options.harness_scope == Some(WorkspaceHarness::Root);
    let omitted = options.workspace_skills.as_ref().map(|w| &w.omitted);

    // 1–1e.
    let step1 = delegate(plan_claude_md(view, input_config, repo_root, options))?;

    // The inventory `resolveClaudeInventory` produces.
    let preset_id = text(&config, "preset");
    let preset = match preset_id.as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => delegate(load_preset(id, repo_root))?,
    };
    let preset_loaded = match preset_id.as_deref() {
        None | Some("" | "custom") => true,
        Some(id) => preset
            .as_ref()
            .is_some_and(|p| text(&p.def, "id").as_deref() == Some(id)),
    };
    let plugins = match &config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let enabled = delegate(load_enabled_plugins(plugins.as_ref()))?.loaded;
    let disabled = delegate(load_disabled_plugins(plugins.as_ref()))?.loaded;
    let plan = filter_inventory(resolve_harness_plan(
        &config,
        preset.as_ref(),
        true,
        Some("claude"),
    ));
    // What this render places: a trimmed workspace has no agents or hooks, and spec 0043 R2 drops
    // what the root already provides.
    let mut harness_plan = plan.clone();
    if trimmed {
        harness_plan.agents.clear();
        harness_plan.hooks.clear();
    }
    harness_plan
        .skills
        .retain(|s| !omitted.is_some_and(|ids| ids.contains(&s.id)));
    // Preset hooks resolve from the root under a trimmed harness (0018 R2).
    let hooks = if trimmed {
        Vec::new()
    } else {
        preset_hooks(preset.as_ref(), &config)
    };
    // Spec 0043 R5: what the root writes on the workspaces' behalf joins the shared owned-path
    // inventory (`inventory: ownedInventory`, `claude/index.ts:961`), so the guard protects it.
    let hoists: &[HoistUnit] = options
        .root_hoist
        .as_ref()
        .map_or(&[], |hoist| hoist.skills.as_slice());
    let candidates: &[HoistUnit] = options
        .root_hoist
        .as_ref()
        .map_or(&[], |hoist| hoist.prune_candidates.as_slice());
    let mut inventory_plan = harness_plan.clone();
    inventory_plan
        .skills
        .extend(hoists.iter().map(|h| h.unit.clone()));
    // A `.mcp.json` this render empties is deleted below, so the seal never names it (#2102).
    let mcp_vacated = !trimmed
        && tidy_removal_active()
        && vacates_mcp_file(view, &enabled, &disabled, floor, options.force, lang);
    let mut excluded = options.extra_excluded.clone();
    if mcp_vacated {
        excluded.push(MCP_PATH.to_owned());
    }
    let owned_paths = delegate(claude_owned_paths_scoped(
        view,
        &ClaudeOwnedInput {
            claude_md: &step1.observed,
            plan: &inventory_plan,
            preset_hooks: &hooks,
            enabled: &enabled,
            disabled: &disabled,
            extra: &options.extra_observed,
            classified: &options.extra_classified,
            excluded: &excluded,
        },
        trimmed,
    ))?;

    // 3–6.6 (the spine) and 5–7.
    let harness = delegate(collect_harness_files(
        view,
        &harness_plan,
        &config,
        lang,
        floor,
        Some(&owned_paths),
    ))?;
    // Each hoist renders with ITS workspace's config under the final name, through the shared
    // spine on its own (`claude/index.ts:951-966`).
    let mut hoist_files = Vec::with_capacity(hoists.len());
    for hoist in hoists {
        let hoist_plan = HarnessPlan {
            skills: vec![hoist.unit.clone()],
            ..HarnessPlan::default()
        };
        let hoist_config = effective_config(&hoist.config);
        hoist_files.push(delegate(with_hoist_rewrite(hoist, |rewrite| {
            collect_harness_files_with(
                view,
                &hoist_plan,
                &hoist_config,
                lang,
                floor,
                Some(&owned_paths),
                rewrite,
            )
        })?)?);
    }
    let own = delegate(collect_claude_files_scoped(
        view,
        &config,
        lang,
        preset.as_ref().filter(|_| !trimmed),
        if trimmed { &[] } else { &enabled },
        floor,
        !root_scope,
    ))?;

    // 2. `settings.json`, stamped against the config's `harnessVersion`. Claude Code's settings
    // precedence has no nested level, so a trimmed workspace has none (0018 R2).
    let harness_version = text(&config, "harnessVersion");
    let settings_plan = if trimmed {
        SettingsPlan::Noop
    } else {
        let settings = delegate(build_claude_settings(&config, &plan, &enabled))?;
        tolerate_corrupt(
            view,
            SETTINGS_PATH,
            options,
            plan_settings(
                view,
                &settings,
                harness_version.as_deref(),
                options.force,
                lang,
            ),
        )?
    };

    // 2.5. `.mcp.json`, read at the repo root, so dead weight in a trimmed workspace.
    let mcp_plan = if trimmed || mcp_vacated {
        SettingsPlan::Noop
    } else {
        tolerate_corrupt(
            view,
            MCP_PATH,
            options,
            plan_mcp_registration(
                view,
                &enabled,
                &disabled,
                harness_version.as_deref(),
                options.force,
                lang,
            ),
        )?
    };

    let mut pending = step1.pending;
    let mut skipped = step1.skipped;
    let settings_skipped = place(settings_plan, SETTINGS_PATH, &mut pending, &mut skipped);
    let skipped_settings = if settings_skipped {
        delegate(read_if_exists(view, SETTINGS_PATH))?
    } else {
        None
    };
    place(mcp_plan, MCP_PATH, &mut pending, &mut skipped);
    // The hoists follow the shared plan, in decision order (`preparedPlans`), before the
    // Claude-only steps 5-7 (`pending.splice(sharedInsert, …)`).
    pending.extend(harness.pending);
    let mut hoist_skipped = Vec::new();
    let mut collisions = harness.collisions;
    for files in hoist_files {
        pending.extend(files.pending);
        hoist_skipped.extend(files.skipped);
        collisions.extend(files.collisions);
    }
    pending.extend(own.pending);
    skipped.extend(own.skipped);
    skipped.extend(harness.skipped);
    skipped.extend(hoist_skipped);

    // 8–8.5-ter, then the retirements.
    let ctx = SubBlockCtx {
        view,
        config: &config,
        lang,
        ambient_floor: floor,
    };
    let sub_blocks = delegate(apply_sub_blocks_scoped(
        &ctx,
        &enabled,
        &disabled,
        &mut pending,
        SubBlockTrim { trimmed, omitted },
    ))?;
    skipped.extend(sub_blocks.skipped);
    // The weak library sweep never takes what this run hoists or may prune (`selectedLibs`).
    let hoist_ids: Vec<String> = hoists.iter().map(|h| h.id.clone()).collect();
    let selected_extra: Vec<String> = hoists
        .iter()
        .chain(candidates)
        .map(|h| h.id.clone())
        .collect();
    let retirements = delegate(plan_retirements_scoped(
        view,
        &RetirementInput {
            config: &config,
            lang,
            plan: &plan,
            preset_loaded,
            disabled: &disabled,
            skipped_settings: skipped_settings.as_deref(),
        },
        &RetirementScope {
            omitted,
            extra_selected: &selected_extra,
            hoisted: &hoist_ids,
            root: Some(repo_root),
        },
    ))?;
    // A retired file with the user's text in it is cut around the blocks, not deleted (#1610).
    pending.extend(retirements.strips.iter().cloned());

    // The native wiring, over the finished pending writes.
    let native_manifest = options
        .native_hooks
        .clone()
        .unwrap_or_else(embedded_native_hooks);
    let eligible = delegate(finalize_native_hooks(
        &NativeHooksInput {
            view,
            config: &config,
            hooks: &harness_plan.hooks,
            plugins: &enabled,
            manifest: &native_manifest,
            ambient_floor: floor,
            owned_paths: Some(&owned_paths),
            engine: NativeEngine::Claude,
            render_vars: None,
        },
        &mut pending,
    ))?;
    if !trimmed {
        delegate(apply_native_claude_settings(
            view,
            &mut pending,
            &eligible,
            settings_skipped,
            harness_version.as_deref(),
            options.force,
        ))?;
    }

    let mut removals: Vec<PendingRemoval> = step1
        .removals
        .into_iter()
        .map(|rel_path| PendingRemoval {
            rel_path,
            recursive: false,
        })
        .collect();
    removals.extend(retirements.removals);
    if mcp_vacated {
        removals.push(PendingRemoval {
            rel_path: MCP_PATH.to_owned(),
            recursive: false,
        });
    }
    // 8.9: copies of the skills this workspace no longer writes (spec 0043 R3). Only `render`
    // asks; `sync` never deletes. Judged by the single pristine criterion.
    let mut trimmed_kept = Vec::new();
    let mut trimmed_removed = Vec::new();
    let mut omitted_removals = 0;
    if options.workspace_skills.as_ref().is_some_and(|w| w.prune) {
        for skill in plan
            .skills
            .iter()
            .filter(|s| omitted.is_some_and(|ids| ids.contains(&s.id)))
        {
            let expected = compose_fresh_claude_skill(skill, &config, &enabled, floor, None)
                .ok_or(ClaudeEngineDelegate)?;
            let normalize = |on_disk: &str| {
                normalize_claude_skill(on_disk, skill, &config, &enabled, floor, None)
                    .unwrap_or_else(|| on_disk.to_owned())
            };
            let planned = PlannedSkill {
                id: skill.id.clone(),
                asset_path: skill.asset.rel.clone(),
                managed_id: skill.managed_id.clone(),
            };
            let result = plan_omitted_skill_removal(
                view,
                ".claude/skills",
                &planned,
                &expected,
                Some(&normalize),
            );
            omitted_removals += result.removals.len();
            trimmed_removed.extend(result.removals.iter().map(|r| r.rel_path.clone()));
            removals.extend(result.removals);
            trimmed_kept.extend(result.kept);
        }
    }
    // 8.10: root dirs a previous hoist may have left that this run no longer wants (spec 0043 R5).
    // The same pristine criterion; a dir that is not navori's at all (`foreign`) is not ours to
    // mention, so only a copy navori wrote and the user touched, or a newer navori wrote, is kept.
    let mut candidate_removals = 0;
    let wanted: Vec<&str> = harness_plan
        .skills
        .iter()
        .map(|s| s.id.as_str())
        .chain(hoists.iter().map(|h| h.id.as_str()))
        .collect();
    for candidate in candidates
        .iter()
        .filter(|c| !wanted.contains(&c.id.as_str()))
    {
        let candidate_config = effective_config(&candidate.config);
        let planned = PlannedSkill {
            id: candidate.id.clone(),
            asset_path: candidate.unit.asset.rel.clone(),
            managed_id: candidate.id.clone(),
        };
        let result = with_hoist_rewrite(candidate, |rewrite| {
            let expected = compose_fresh_claude_skill(
                &candidate.unit,
                &candidate_config,
                &enabled,
                floor,
                rewrite,
            )?;
            let normalize = |on_disk: &str| {
                normalize_claude_skill(
                    on_disk,
                    &candidate.unit,
                    &candidate_config,
                    &enabled,
                    floor,
                    rewrite,
                )
                .unwrap_or_else(|| on_disk.to_owned())
            };
            Some(plan_omitted_skill_removal(
                view,
                ".claude/skills",
                &planned,
                &expected,
                Some(&normalize),
            ))
        })?
        .ok_or(ClaudeEngineDelegate)?;
        for removal in result.removals {
            if removals.iter().any(|r| r.rel_path == removal.rel_path) {
                continue;
            }
            candidate_removals += 1;
            trimmed_removed.push(removal.rel_path.clone());
            removals.push(removal);
        }
        trimmed_kept.extend(
            result
                .kept
                .into_iter()
                .filter(|(_, reason)| *reason != KeepReason::Foreign),
        );
    }
    let mut warnings = step1.warnings;
    // `loadActivePreset`, `unknownLibraries` and the quality-gate note, before the spine.
    if let Some(id) = preset_id
        .as_deref()
        .filter(|id| !id.is_empty() && *id != "custom")
    {
        match &preset {
            None => warnings.push(format!(
                "preset '{id}' not found (no .navori/presets/{id}/ nor bundled). Workspace will render with the core baseline only."
            )),
            Some(loaded) => warnings.extend(loaded.dropped_libraries.iter().map(|lib| {
                format!(
                    "preset '{}' declares library '{lib}', unknown to this CLI's registry; skipped.",
                    text(&loaded.def, "id").unwrap_or_default()
                )
            })),
        }
    }
    let mut libraries = project_list(&config, "libraries");
    libraries.extend(project_list(&config, "extraLibraries"));
    for (id, removed, successors) in unknown_libraries(&libraries) {
        warnings.push(if removed {
            i18n::library_removed_from_registry(lang, &id, successors)
        } else {
            i18n::library_unknown_in_registry(lang, &id)
        });
    }
    if !quality_gate_fast(&config) {
        warnings.push(i18n::quality_gate_hook_skipped(lang).to_owned());
    }
    warnings.extend(
        crate::render::project_permissions::check(&config, &enabled)
            .warnings
            .iter()
            .map(|finding| crate::render::project_permissions::message(finding, lang)),
    );
    warnings.extend(sub_blocks.warnings);
    warnings.extend(retirements.script_warnings);
    warnings.extend(sub_blocks.retired_warnings);
    warnings.extend(retirements.warnings);
    // `collisionWarnings` at commit, without a backup in a preview.
    let collision_warnings_at = warnings.len();
    warnings.extend(
        collisions
            .iter()
            .map(|(path, keys)| i18n::markerless_collision(lang, path, keys, None)),
    );
    // `reportMissingLocalSkills`, which `runRenderCore` appends to the engine's warnings.
    // Once per run, at the root: a workspace target (`omit_root_only`) leaves it out.
    for id in project_list(&config, "localSkills") {
        if options.omit_root_only {
            break;
        }
        if plan.skills.iter().any(|s| s.id == id) {
            continue;
        }
        if !local_skill_present(view, &id) {
            warnings.push(i18n::local_skill_missing(lang, &id));
        }
    }
    let mut updates_available = step1.plan.updates_available;
    updates_available.extend(sub_blocks.updates_available);
    let mut downgrades = step1.plan.downgrades;
    downgrades.extend(sub_blocks.downgrades);

    // `inspected`, step by step: 1 to 1e, settings, `.mcp.json` when there is one to manage, the
    // spine, `progress/`, preset hooks, plugin scripts, the sub-blocks and the retirements.
    let has_mcp = !trimmed && (enabled.iter().any(declares_mcp_server) || view.exists(MCP_PATH));
    let scripts: usize = if trimmed {
        0
    } else {
        enabled.iter().map(|p| p.script_assets.len()).sum()
    };
    let inspected = step1.inspected
        + usize::from(!trimmed)
        + usize::from(has_mcp)
        + harness_plan.agents.len()
        + harness_plan.skills.len()
        + harness_plan.hooks.len()
        + if session_state_on(&config) && !root_scope {
            2
        } else {
            0
        }
        + hooks.len()
        + scripts
        + sub_blocks.inspected
        + retirements.inspected
        + omitted_removals
        + candidate_removals
        + hoists.len();

    Ok(ClaudeEnginePlan {
        pending,
        removals,
        skipped,
        warnings,
        collisions,
        collision_warnings_at,
        updates_available,
        downgrades,
        owned_paths,
        inspected,
        claude_md_entries: step1
            .plan
            .entries
            .iter()
            .map(|e| (e.asset.id().to_owned(), e.status))
            .collect(),
        claude_md_plan: step1.plan.entries.clone(),
        language_fallbacks: step1.plan.language_fallbacks,
        trimmed_kept,
        trimmed_removed,
    })
}

/// What `planClaudeSkills` returns: the skills a Claude render of one config plans.
#[derive(Debug, Clone)]
pub struct ClaudeSkillPlan {
    /// The planned skills, after the native-overlap filter.
    pub skills: Vec<crate::render::harness_plan::PlannedUnit>,
    /// False when the declared preset failed to load.
    pub preset_loaded: bool,
    /// The enabled plugins, which a skill's fresh bytes include.
    pub plugins: Vec<crate::render::plugins::LoadedPlugin>,
}

/// `planClaudeSkills(cwd, config, { repoRoot })`: the skills a Claude render would plan, without
/// rendering anything.
///
/// # Errors
/// [`ClaudeEngineDelegate`] where a preset or plugin cannot be loaded.
pub fn plan_claude_skills(
    input_config: &JsValue,
    repo_root: &Path,
) -> Result<ClaudeSkillPlan, ClaudeEngineDelegate> {
    let config = effective_config(input_config);
    let preset_id = text(&config, "preset");
    let preset = match preset_id.as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => delegate(load_preset(id, repo_root))?,
    };
    let preset_loaded = match preset_id.as_deref() {
        None | Some("" | "custom") => true,
        Some(id) => preset
            .as_ref()
            .is_some_and(|p| text(&p.def, "id").as_deref() == Some(id)),
    };
    let plugins = match &config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let plugins = delegate(load_enabled_plugins(plugins.as_ref()))?.loaded;
    let plan = filter_inventory(resolve_harness_plan(
        &config,
        preset.as_ref(),
        true,
        Some("claude"),
    ));
    Ok(ClaudeSkillPlan {
        skills: plan.skills,
        preset_loaded,
        plugins,
    })
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::render::workspace_skills::{RootHoist, WorkspaceSkillsOption};

    /// An empty repo.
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

    fn plan(scope: Option<WorkspaceHarness>, omitted: &[&str]) -> ClaudeEnginePlan {
        let config = crate::js_json::parse(
            r#"{"name":"demo","preset":"custom","engines":["claude"],"harnessVersion":"0.0.0"}"#,
        )
        .unwrap_or(JsValue::Null);
        let options = PlanOptions {
            harness_scope: scope,
            workspace_skills: Some(WorkspaceSkillsOption {
                omitted: omitted
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect::<BTreeSet<_>>(),
                prune: false,
            }),
            ..PlanOptions::default()
        };
        plan_claude_engine(&Empty, &config, Path::new("/repo"), &options).expect("plans")
    }

    fn paths(plan: &ClaudeEnginePlan) -> Vec<&str> {
        plan.pending.iter().map(|w| w.rel_path.as_str()).collect()
    }

    #[test]
    fn a_full_scope_writes_everything_the_root_does() {
        let full = paths(&plan(Some(WorkspaceHarness::Full), &[])).join(",");
        let root = paths(&plan(None, &[])).join(",");
        assert_eq!(full, root);
        assert!(full.contains(".claude/settings.json"));
        assert!(full.contains(".claude/agents/"));
    }

    #[test]
    fn minimal_keeps_only_context_skills_and_progress() {
        let minimal = plan(Some(WorkspaceHarness::Minimal), &[]);
        let all = paths(&minimal);
        assert!(all.contains(&"CLAUDE.md"));
        assert!(all.iter().any(|p| p.starts_with(".claude/skills/")));
        assert!(all.contains(&"progress/current.md"));
        assert!(!all.iter().any(|p| p.starts_with(".claude/agents/")
            || p.starts_with(".claude/hooks/")
            || p.starts_with(".claude/context/")
            || *p == ".claude/settings.json"));
    }

    #[test]
    fn root_scope_drops_progress_and_omitted_skills_are_not_written() {
        let all = plan(Some(WorkspaceHarness::Root), &["locate-code"]);
        let written = paths(&all);
        assert!(!written.contains(&"progress/current.md"));
        assert!(!written.contains(&".claude/skills/locate-code/SKILL.md"));
        assert!(written.iter().any(|p| p.starts_with(".claude/skills/")));
    }

    /// In-memory repo: regular files by repo-relative path.
    struct Files(std::collections::BTreeMap<String, String>);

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

    fn base_config() -> JsValue {
        crate::js_json::parse(
            r#"{"name":"demo","preset":"custom","engines":["claude"],"harnessVersion":"0.0.0"}"#,
        )
        .unwrap_or(JsValue::Null)
    }

    /// A hoist `<id>` of a core skill's asset, as the workspace `api` hands it up.
    fn hoist_unit(id: &str, workspace_name: Option<&str>) -> HoistUnit {
        let config = base_config();
        let mut unit = resolve_harness_plan(&effective_config(&config), None, true, Some("claude"))
            .skills
            .into_iter()
            .next()
            .expect("a core skill");
        unit.id = id.to_owned();
        unit.managed_id = id.to_owned();
        HoistUnit {
            id: id.to_owned(),
            unit,
            config,
            workspace_name: workspace_name.map(str::to_owned),
        }
    }

    fn plan_hoisting(
        files: &Files,
        skills: Vec<HoistUnit>,
        prune_candidates: Vec<HoistUnit>,
    ) -> ClaudeEnginePlan {
        let options = PlanOptions {
            root_hoist: Some(RootHoist {
                skills,
                prune_candidates,
            }),
            ..PlanOptions::default()
        };
        plan_claude_engine(files, &base_config(), Path::new("/repo"), &options).expect("plans")
    }

    /// What a render writes for `unit` under the root: the bytes a pristine leftover has.
    fn fresh(unit: &HoistUnit) -> String {
        with_hoist_rewrite(unit, |rewrite| {
            compose_fresh_claude_skill(
                &unit.unit,
                &effective_config(&unit.config),
                &[],
                None,
                rewrite,
            )
        })
        .expect("no surrogate cut")
        .expect("fresh bytes")
    }

    #[test]
    fn a_hoist_is_written_under_its_final_name_and_joins_the_owned_inventory() {
        let hoist = hoist_unit("api-locate", Some("api"));
        let empty = Files(Default::default());
        let plain = plan_hoisting(&empty, Vec::new(), Vec::new());
        let hoisted = plan_hoisting(&empty, vec![hoist], Vec::new());
        let dest = ".claude/skills/api-locate/SKILL.md";
        assert!(!paths(&plain).contains(&dest));
        let write = hoisted
            .pending
            .iter()
            .find(|w| w.rel_path == dest)
            .expect("the hoist is pending");
        assert!(write.content.contains("name: api-locate"));
        assert!(write.content.contains("description: [api] "));
        assert!(hoisted.owned_paths.lines().any(|l| l == dest));
        assert!(!plain.owned_paths.lines().any(|l| l == dest));
        assert_eq!(hoisted.inspected, plain.inspected + 1);
        // The hoists follow the shared plan and come before the Claude-only steps (`progress/`).
        let order = paths(&hoisted);
        let at = |p: &str| order.iter().position(|x| *x == p).expect("planned");
        assert!(at(dest) < at("progress/current.md"));
    }

    #[test]
    fn a_pristine_leftover_candidate_is_pruned_and_a_touched_one_is_kept() {
        let candidate = hoist_unit("api-locate", Some("api"));
        let dest = ".claude/skills/api-locate/SKILL.md";
        let pristine = Files([(dest.to_owned(), fresh(&candidate))].into());
        let pruned = plan_hoisting(&pristine, Vec::new(), vec![candidate.clone()]);
        assert_eq!(
            pruned
                .removals
                .iter()
                .map(|r| r.rel_path.as_str())
                .collect::<Vec<_>>(),
            [".claude/skills/api-locate"]
        );
        assert_eq!(pruned.trimmed_removed, [".claude/skills/api-locate"]);
        assert!(pruned.trimmed_kept.is_empty());

        let touched = Files([(dest.to_owned(), format!("{}\nmine\n", fresh(&candidate)))].into());
        let kept = plan_hoisting(&touched, Vec::new(), vec![candidate.clone()]);
        assert!(kept.removals.is_empty());
        assert_eq!(kept.trimmed_kept, [(dest.to_owned(), KeepReason::Modified)]);

        // Not navori's at all: neither removed nor mentioned.
        let foreign = Files([(dest.to_owned(), "# mine\n".to_owned())].into());
        let silent = plan_hoisting(&foreign, Vec::new(), vec![candidate]);
        assert!(silent.removals.is_empty() && silent.trimmed_kept.is_empty());
    }

    #[test]
    fn a_candidate_this_run_hoists_is_wanted_not_pruned() {
        let hoist = hoist_unit("api-locate", Some("api"));
        let dest = ".claude/skills/api-locate/SKILL.md";
        let files = Files([(dest.to_owned(), fresh(&hoist))].into());
        let plan = plan_hoisting(&files, vec![hoist.clone()], vec![hoist]);
        assert!(plan.removals.is_empty());
    }

    #[test]
    fn a_rewrite_that_cuts_a_surrogate_pair_delegates() {
        let hoist = hoist_unit("api-locate", Some("api"));
        let text = format!(
            "---\nname: x\ndescription: {}\u{1f600}{}\n---\nB\n",
            "x".repeat(1528),
            "y".repeat(10)
        );
        let out = with_hoist_rewrite(&hoist, |rewrite| {
            rewrite.map(|rewrite| rewrite(&text));
        });
        assert_eq!(out, Err(ClaudeEngineDelegate));
        let plain = hoist_unit("locate", None);
        assert_eq!(
            with_hoist_rewrite(&plain, |rewrite| rewrite.is_none()),
            Ok(true)
        );
    }
}
