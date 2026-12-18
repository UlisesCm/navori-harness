//! The file retirements of `prepareClaudeEngine` (spec 0058 T14): the scripts of disabled
//! plugins (8.5), registry-removed, orphaned and retired skills, retired hooks and agents
//! (8.6–8.7d), the units gated behind an opt-in flag (8.7f, #1484) and flat skill twins (8.8),
//! each gated by the shared authorship test (8.7f also requires the file to be pristine).
//!
//! A retired plugin's asset still on disk (8.5-bis) is judged by [`retired_asset_keep_reason`],
//! which reads the disk: a caller without a repo root ([`RetirementScope::root`]) delegates it.
//! Native-overlap retirement (8.7e) is inert on Claude ([`crate::render::harness_files::CLAUDE_NATIVE_UNITS`] is empty). The workspace prunes
//! (8.9, 8.10) live in [`crate::render::claude`]; the root hoists only reach this module as ids
//! ([`RetirementScope`]): selected for the weak library sweep (8.6) and walked by 8.8.

use std::collections::BTreeMap;

use crate::STAMP_VERSION;
use crate::config::effective_config;
use crate::i18n;
use crate::js_json::{JsObject, JsValue};
use crate::markers::{CommentStyle, locate_managed_blocks};
use crate::render::assets;
use crate::render::collect::{DiskView, PendingWrite, RepoView};
use crate::render::context::Lang;
use crate::render::harness_plan::{
    GATED_HOOK_IDS, GATED_WORKFLOW_SKILL_FLAGS, HarnessPlan, NATIVE_SKILLS,
};
use crate::render::hook_sources::{HookSource, read_hook_sources};
use crate::render::library_skills::{LIBRARY_SKILLS, REMOVED_LIB_SKILLS};
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::plan::CORE_SOURCE_ID;
use crate::render::plugin_scripts::matches_legacy_fingerprint;
use crate::render::plugins::{
    LoadedPlugin, RETIRED_PLUGINS, retired_plugin_for_script, retired_script_basenames,
};
use crate::render::removable::{
    Authorship, KeepReason, Pristine, RetireDecision, navori_authorship,
    navori_authorship_pristine, retire_decision_of, strip_write, stripped_warning,
};
use std::path::Path;

/// A path the render would delete (`PendingRemoval`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRemoval {
    /// Path relative to the repo root.
    pub rel_path: String,
    /// Delete a directory with its contents.
    pub recursive: bool,
}

/// A retired unit (`Retired`): its id, successor and the marker id Claude stamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retired {
    /// Retired id.
    pub id: &'static str,
    /// The id that replaced it.
    pub successor: Option<&'static str>,
    /// `markerIdByAdapter.claude`.
    pub claude_marker: &'static str,
}

const fn retired(
    id: &'static str,
    successor: Option<&'static str>,
    claude_marker: &'static str,
) -> Retired {
    Retired {
        id,
        successor,
        claude_marker,
    }
}

/// `RETIRED_SKILLS` (`engines/shared/roster.ts`).
pub const RETIRED_SKILLS: &[Retired] = &[
    retired("pr-create", None, "pr-create"),
    retired("debug-error", Some("debug-failure"), "debug-error-base"),
    retired(
        "loop-back-debug",
        Some("debug-failure"),
        "loop-back-debug-base",
    ),
    retired(
        "structural-search",
        Some("locate-code"),
        "structural-search-base",
    ),
    retired(
        "security-guidance",
        Some("security-invariants"),
        "security-guidance-base",
    ),
    retired("ticket-intake", Some("resolve-ticket"), "ticket-intake"),
    retired("babysit-prs", Some("follow-up-prs"), "babysit-prs"),
];

/// `RETIRED_HOOKS`.
pub const RETIRED_HOOKS: &[Retired] = &[
    retired(
        "precompact-session-summary",
        None,
        "precompact-session-summary-base",
    ),
    retired(
        "pr-pilot-confirm",
        Some("pr-publisher-confirm"),
        "pr-pilot-confirm-base",
    ),
];

/// Hooks retired with the audit mode (no TS twin). Unlike [`RETIRED_HOOKS`] they leave only
/// when the managed block still hashes to what navori stamped: a user could have enabled them
/// through `hooks.auditMode` and edited them. A file edited anywhere stays whole, with a note.
pub const RETIRED_HOOKS_VERIFIED: &[Retired] = &[
    retired("audit-mode-trigger", None, "audit-mode-trigger-base"),
    retired("audit-mode-close", None, "audit-mode-close-base"),
];

/// `RETIRED_AGENTS`.
pub const RETIRED_AGENTS: &[Retired] = &[
    retired("leader", Some("orchestrator"), "leader-base"),
    retired("explorer", Some("scout"), "explorer-base"),
    retired("researcher", Some("scout"), "researcher-base"),
    retired("ticket-audit", Some("auditor"), "ticket-audit-base"),
    retired("commit-pr-pilot", Some("publish"), "commit-pr-pilot-base"),
    retired("publisher", None, "publisher-base"),
];

/// A retired plugin's asset is on disk, or a unit id would leave its directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetirementsDelegate;

/// What the retirements add to the plan.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Retirements {
    /// Paths to delete, in step order.
    pub removals: Vec<PendingRemoval>,
    /// Notes on the disabled scripts kept (step 8.5), before the sub-block step 8.5-ter.
    pub script_warnings: Vec<String>,
    /// `kept …` notes of steps 8.6–8.7d, and the `stripped …` ones (#1610).
    pub warnings: Vec<String>,
    /// Files navori wrote blocks into that also hold the user's text (steps 8.6–8.8): the content
    /// with the blocks cut, written over the file.
    pub strips: Vec<PendingWrite>,
    /// Destinations inspected: every removal, plus each disabled script kept (8.5 counts every
    /// script on disk).
    pub inspected: usize,
}

/// What the retirements read besides the repo.
pub struct RetirementInput<'a> {
    /// Effective config.
    pub config: &'a JsValue,
    /// Message language.
    pub lang: Lang,
    /// The harness plan this render places (after `filterInventory`).
    pub plan: &'a HarnessPlan,
    /// `isPresetLoaded(config, preset)`.
    pub preset_loaded: bool,
    /// Disabled plugins, in config order.
    pub disabled: &'a [LoadedPlugin],
    /// The content of `.claude/settings.json` when this render skips it (not navori's).
    pub skipped_settings: Option<&'a str>,
}

fn strings_at(config: &JsValue, section: &str, key: &str) -> Vec<String> {
    let JsValue::Object(root) = config else {
        return Vec::new();
    };
    let Some(JsValue::Object(section)) = root.get(section) else {
        return Vec::new();
    };
    match section.get(key) {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// An id `join` would keep inside `.claude/<dir>/` as one segment.
fn plain(id: &str) -> Result<&str, RetirementsDelegate> {
    if id.is_empty() || id == "." || id == ".." || id.contains(['/', '\\', '\0']) {
        Err(RetirementsDelegate)
    } else {
        Ok(id)
    }
}

/// `isRemovableNavoriFile(path, markerId, { requirePristine })`: with a pristine the hash must
/// verify too; without one it is the marker and version test alone.
fn authorship(
    view: &dyn RepoView,
    rel: &str,
    marker: &str,
    pristine: Option<&Pristine<'_>>,
) -> Authorship {
    match pristine {
        Some(_) => navori_authorship_pristine(view, rel, Some(marker), true, pristine),
        None => navori_authorship(view, rel, Some(marker), false),
    }
}

/// `{ ...base, ...overrides }` over an object (anything else spreads to nothing).
fn spread(base: Option<&JsValue>) -> JsObject {
    let mut out = JsObject::new();
    if let Some(JsValue::Object(object)) = base {
        for (key, value) in object.entries() {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

/// The `flagsOn` config of step 8.7f (`claude/index.ts:1535-1545`): every opt-in the gated
/// units hang on is true, so the pristine render is what a flags-on render wrote. `hooks`
/// is `{ verifyOnStop: false, ...config.hooks, modelAdvisor: true }`.
fn flags_on(config: &JsValue) -> JsValue {
    let JsValue::Object(root) = config else {
        return config.clone();
    };
    let mut out = root.clone();
    let mut harness = spread(root.get("harness"));
    for flag in ["planTiers", "authoring", "scribeOwnsMarkdown", "masterPlan"] {
        harness.insert(flag, JsValue::Bool(true));
    }
    out.insert("harness", JsValue::Object(harness));
    let mut hooks = JsObject::new();
    hooks.insert("verifyOnStop", JsValue::Bool(false));
    for (key, value) in spread(root.get("hooks")).entries() {
        hooks.insert(key.clone(), value.clone());
    }
    hooks.insert("modelAdvisor", JsValue::Bool(true));
    out.insert("hooks", JsValue::Object(hooks));
    effective_config(&JsValue::Object(out))
}

/// `pristineFor` (`claude/index.ts:1546-1558`): the core asset rendered into an empty destination
/// under the flags-on config.
fn pristine_for(
    config: &JsValue,
    asset: &str,
    managed_id: &str,
    style: CommentStyle,
) -> Result<String, RetirementsDelegate> {
    let bytes = assets::core(&format!("core-assets/{asset}")).ok_or(RetirementsDelegate)?;
    let text = std::str::from_utf8(bytes).map_err(|_| RetirementsDelegate)?;
    render_managed_file(&RenderManagedFileInput {
        asset: text,
        style,
        existing: None,
        managed_id,
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config,
        extra_vars: BTreeMap::new(),
        transform: None,
        engine: Some("claude"),
        force_overwrite: false,
        ambient_floor: None,
    })
    .map(|rendered| rendered.content)
    .map_err(|_| RetirementsDelegate)
}

struct Planner<'a> {
    view: &'a dyn RepoView,
    config: &'a JsValue,
    /// Skills a workspace render leaves to the root: their flat twin is not this render's to cut.
    omitted: Option<&'a std::collections::BTreeSet<String>>,
    /// Ids the root hoists or may prune (`rootHoist`), selected for the weak library sweep.
    extra_selected: &'a [String],
    /// Ids the root hoists: 8.8 walks them like planned skills (marker = id).
    hoisted: &'a [String],
    out: Retirements,
}

impl Planner<'_> {
    fn remove(&mut self, rel_path: String, recursive: bool) {
        self.out.inspected += 1;
        self.out.removals.push(PendingRemoval {
            rel_path,
            recursive,
        });
    }

    /// `routeRetired`'s verdict for an `Ours` file nothing compares to a fresh render (#1610):
    /// true when it was NOT queued for removal. A file with the user's text outside the blocks
    /// is cut around them (a write the commit backs up) with a `stripped` note; one whose blocks
    /// do not pair stays whole with a `kept … modified` note. Every file that answers, in any of
    /// the three ways, counts as inspected, like a removal does.
    fn kept_or_stripped(&mut self, rel: &str, pristine: Option<&Pristine<'_>>) -> bool {
        if pristine.is_some() {
            return false;
        }
        match retire_decision_of(self.view, rel, self.config) {
            RetireDecision::Remove => false,
            RetireDecision::Keep => {
                self.out.inspected += 1;
                self.out
                    .warnings
                    .push(format!("kept {rel} \u{2014} modified file"));
                true
            }
            RetireDecision::Strip(content) => {
                self.out.inspected += 1;
                self.out.warnings.push(stripped_warning(rel));
                self.out.strips.push(strip_write(rel, content));
                true
            }
        }
    }

    /// `planFlatSkillRemoval`.
    fn flat_skill(
        &mut self,
        id: &str,
        marker: &str,
        pristine: Option<&Pristine<'_>>,
    ) -> Result<(), RetirementsDelegate> {
        let flat = format!(".claude/skills/{}.md", plain(id)?);
        if authorship(self.view, &flat, marker, pristine) == Authorship::Ours
            && !self.kept_or_stripped(&flat, pristine)
        {
            self.remove(flat, false);
        }
        Ok(())
    }

    /// `planDirSkillRemoval`: the whole directory when `SKILL.md` is its only entry.
    fn dir_skill(
        &mut self,
        id: &str,
        marker: &str,
        pristine: Option<&Pristine<'_>>,
    ) -> Result<(), RetirementsDelegate> {
        let dir = format!(".claude/skills/{}", plain(id)?);
        let skill = format!("{dir}/SKILL.md");
        if authorship(self.view, &skill, marker, pristine) != Authorship::Ours
            || self.kept_or_stripped(&skill, pristine)
        {
            return Ok(());
        }
        let children = self.view.list_dir(&dir).unwrap_or_default();
        if children.len() == 1 && children[0] == "SKILL.md" {
            self.remove(dir, true);
        } else {
            self.remove(skill, false);
        }
        Ok(())
    }

    /// `planRetiredHookRemoval` / `planRetiredAgentRemoval`.
    fn whole_file(&mut self, rel: String, marker: &str, pristine: Option<&Pristine<'_>>) {
        if authorship(self.view, &rel, marker, pristine) == Authorship::Ours
            && !self.kept_or_stripped(&rel, pristine)
        {
            self.remove(rel, false);
        }
    }

    /// `reportKeptRetired`: a surviving retired file is reported, not silently left.
    fn report_kept(
        &mut self,
        paths: &[String],
        marker: &str,
        retired: &Retired,
        pristine: Option<&Pristine<'_>>,
    ) {
        for path in paths {
            if !self.view.exists(path) {
                continue;
            }
            let authorship = authorship(self.view, path, marker, pristine);
            if authorship == Authorship::Ours {
                continue;
            }
            self.kept_note(path, retired, authorship);
        }
    }

    fn kept_note(&mut self, path: &str, retired: &Retired, authorship: Authorship) {
        self.out.warnings.push(format!(
            "kept {path} \u{2014} retired id \"{}\" (successor: {}), {} file, not navori's to remove",
            retired.id,
            retired.successor.unwrap_or("none"),
            authorship.as_str(),
        ));
    }

    /// A retired file that goes only when it is whole: marker, version and block hash must
    /// verify and nothing may sit outside the block. Anything else stays untouched (never cut
    /// around, unlike [`Planner::whole_file`]), with a note.
    fn verified_file(&mut self, rel: String, marker: &str) {
        if navori_authorship(self.view, &rel, Some(marker), true) != Authorship::Ours {
            return;
        }
        if matches!(
            retire_decision_of(self.view, &rel, self.config),
            RetireDecision::Remove
        ) {
            self.remove(rel, false);
        } else {
            self.out.inspected += 1;
            self.out
                .warnings
                .push(format!("kept {rel} \u{2014} modified file"));
        }
    }

    /// [`Planner::report_kept`] for a [`Planner::verified_file`]: the hash is part of the test.
    fn report_kept_verified(&mut self, path: &str, retired: &Retired) {
        if !self.view.exists(path) {
            return;
        }
        let authorship = navori_authorship(self.view, path, Some(retired.claude_marker), true);
        if authorship != Authorship::Ours {
            self.kept_note(path, retired, authorship);
        }
    }

    /// 8.5: a disabled plugin's scripts, unless edited or newer.
    fn disabled_scripts(&mut self, input: &RetirementInput<'_>) {
        for plugin in input.disabled {
            for script in &plugin.script_assets {
                let rel = format!(".claude/scripts/{}", script.dest);
                if !self.view.exists(&rel) {
                    continue;
                }
                match navori_authorship(self.view, &rel, None, true) {
                    Authorship::Foreign => self.remove(rel, false),
                    Authorship::Ours => {
                        // #1929: user text outside the blocks is cut around, not deleted. The
                        // note goes among the script notes, which render before `warnings`.
                        let seen = self.out.warnings.len();
                        if !self.kept_or_stripped(&rel, None) {
                            self.remove(rel, false);
                        }
                        let notes = self.out.warnings.split_off(seen);
                        self.out.script_warnings.extend(notes);
                    }
                    kept => {
                        self.out.inspected += 1;
                        self.out
                            .script_warnings
                            .push(format!("kept {rel} \u{2014} {} file", kept.as_str()));
                        if input
                            .skipped_settings
                            .is_some_and(|settings| settings.contains(&script.dest))
                        {
                            self.out
                                .script_warnings
                                .push(i18n::claude_residual_plugin_hook(input.lang, &rel));
                        }
                    }
                }
            }
        }
    }

    /// 8.5-bis (#314): every asset of a retired plugin still on disk goes when the policy finds
    /// no reason to keep it; otherwise it stays with a note. The notes join the script notes,
    /// which render before the sub-block ones (8.5-ter).
    fn retired_plugin_assets(&mut self, input: &RetirementInput<'_>, root: &Path) {
        let mut paths = vec![root.join(".claude/settings.local.json")];
        if input.skipped_settings.is_some() {
            paths.push(root.join(".claude/settings.json"));
        }
        let mut ctx = RetiredAssetContext::new(root, self.config, paths);
        for (_, retired) in RETIRED_PLUGINS {
            for asset in retired.assets {
                if !self.view.exists(asset) {
                    continue;
                }
                self.out.inspected += 1;
                let abs = root.join(asset);
                let Some(reason) = retired_asset_keep_reason(&abs, &mut ctx) else {
                    let recursive = std::fs::symlink_metadata(&abs).is_ok_and(|m| m.is_dir());
                    self.out.removals.push(PendingRemoval {
                        rel_path: (*asset).to_owned(),
                        recursive,
                    });
                    continue;
                };
                self.out.script_warnings.push(format!(
                    "kept {asset} \u{2014} retired plugin asset ({})",
                    reason.as_str()
                ));
                if reason == KeepReason::SettingsReferenced {
                    self.out
                        .script_warnings
                        .push(i18n::claude_residual_plugin_hook(input.lang, asset));
                }
            }
        }
    }

    /// 8.6 to 8.8 in order.
    fn skills_hooks_agents(
        &mut self,
        input: &RetirementInput<'_>,
    ) -> Result<(), RetirementsDelegate> {
        for id in REMOVED_LIB_SKILLS {
            self.flat_skill(id, id, None)?;
            self.dir_skill(id, id, None)?;
        }

        let mut selected = strings_at(input.config, "project", "libraries");
        selected.extend(strings_at(input.config, "project", "extraLibraries"));
        selected.extend(input.plan.skills.iter().map(|s| s.id.clone()));
        selected.extend(self.extra_selected.iter().cloned());
        let local = strings_at(input.config, "project", "localSkills");
        if input.preset_loaded {
            for (id, _) in LIBRARY_SKILLS {
                if selected.iter().any(|s| s == id) || local.iter().any(|s| s == id) {
                    continue;
                }
                self.flat_skill(id, id, None)?;
                self.dir_skill(id, id, None)?;
            }
        }

        for unit in RETIRED_SKILLS {
            if local.iter().any(|s| s == unit.id) {
                continue;
            }
            self.flat_skill(unit.id, unit.claude_marker, None)?;
            self.dir_skill(unit.id, unit.claude_marker, None)?;
            let paths = [
                format!(".claude/skills/{}.md", unit.id),
                format!(".claude/skills/{}/SKILL.md", unit.id),
            ];
            self.report_kept(&paths, unit.claude_marker, unit, None);
        }
        for unit in RETIRED_HOOKS {
            let path = format!(".claude/hooks/{}.sh", unit.id);
            self.whole_file(path.clone(), unit.claude_marker, None);
            self.report_kept(&[path], unit.claude_marker, unit, None);
        }
        for unit in RETIRED_HOOKS_VERIFIED {
            let path = format!(".claude/hooks/{}.sh", unit.id);
            self.verified_file(path.clone(), unit.claude_marker);
            self.report_kept_verified(&path, unit);
        }
        for unit in RETIRED_AGENTS {
            let path = format!(".claude/agents/{}.md", unit.id);
            self.whole_file(path.clone(), unit.claude_marker, None);
            self.report_kept(&[path], unit.claude_marker, unit, None);
        }

        self.gated_units(input, &local)?;

        // 8.8: the flat twin of every skill this render writes in directory form.
        for skill in &input.plan.skills {
            if self.omitted.is_some_and(|ids| ids.contains(&skill.id)) {
                continue;
            }
            self.flat_skill(&skill.id, &skill.managed_id, None)?;
        }
        for id in self.hoisted {
            self.flat_skill(id, id, None)?;
        }
        Ok(())
    }

    /// 8.7f (`claude/index.ts:1527-1608`, #1484): a gated workflow skill, a gated hook or the
    /// `scribe` agent the plan no longer places goes only when navori wrote it and it still
    /// equals its flags-on render; otherwise it stays with a `kept …` note. Paths a step
    /// before already queued are not queued twice, and the TS counts none of these as inspected.
    fn gated_units(
        &mut self,
        input: &RetirementInput<'_>,
        local: &[String],
    ) -> Result<(), RetirementsDelegate> {
        let config = flags_on(input.config);
        let before = (self.out.removals.len(), self.out.inspected);
        let none = |id: &'static str| Retired {
            id,
            successor: None,
            claude_marker: id,
        };

        for (id, _) in GATED_WORKFLOW_SKILL_FLAGS {
            if input.plan.skills.iter().any(|s| s.id == id) || local.iter().any(|s| s == id) {
                continue;
            }
            let expected =
                pristine_for(&config, &format!("skills/{id}.md"), id, CommentStyle::Html)?;
            let pristine = Pristine {
                expected: &expected,
                normalize: None,
            };
            self.flat_skill(id, id, Some(&pristine))?;
            self.dir_skill(id, id, Some(&pristine))?;
            let paths = [
                format!(".claude/skills/{id}.md"),
                format!(".claude/skills/{id}/SKILL.md"),
            ];
            self.report_kept(&paths, id, &none(id), Some(&pristine));
        }
        for id in GATED_HOOK_IDS {
            if input.plan.hooks.iter().any(|h| h.id == id) {
                continue;
            }
            let marker = format!("{id}-base");
            let expected = pristine_for(
                &config,
                &format!("hooks/{id}.sh"),
                &marker,
                CommentStyle::Shell,
            )?;
            let pristine = Pristine {
                expected: &expected,
                normalize: None,
            };
            let path = format!(".claude/hooks/{id}.sh");
            self.whole_file(path.clone(), &marker, Some(&pristine));
            self.report_kept(&[path], &marker, &none(id), Some(&pristine));
        }
        if !input.plan.agents.iter().any(|a| a.id == "scribe") {
            let expected = pristine_for(
                &config,
                "agents/scribe.md",
                "scribe-base",
                CommentStyle::Html,
            )?;
            let pristine = Pristine {
                expected: &expected,
                normalize: None,
            };
            let path = ".claude/agents/scribe.md".to_owned();
            self.whole_file(path.clone(), "scribe-base", Some(&pristine));
            self.report_kept(&[path], "scribe-base", &none("scribe"), Some(&pristine));
        }

        // Native only (spec 0073 E4, divergence `autonomia-block-and-director-skill`): the
        // `director` skill the plan no longer places (the mode dropped below `orchestrated`) goes
        // under the same rule, and a hand-edited copy stays with a note. It has no TS twin, so
        // without it on disk nothing is added; `queue` below keeps the inspected count.
        for id in NATIVE_SKILLS {
            if input.plan.skills.iter().any(|s| s.id == id) || local.iter().any(|s| s == id) {
                continue;
            }
            let expected =
                pristine_for(&config, &format!("skills/{id}.md"), id, CommentStyle::Html)?;
            let pristine = Pristine {
                expected: &expected,
                normalize: None,
            };
            self.flat_skill(id, id, Some(&pristine))?;
            self.dir_skill(id, id, Some(&pristine))?;
            let paths = [
                format!(".claude/skills/{id}.md"),
                format!(".claude/skills/{id}/SKILL.md"),
            ];
            self.report_kept(&paths, id, &none(id), Some(&pristine));
        }

        // `queue`: dedup by path against everything planned before, and no `inspected` bump.
        let added = self.out.removals.split_off(before.0);
        self.out.inspected = before.1;
        for removal in added {
            if !self
                .out
                .removals
                .iter()
                .any(|r| r.rel_path == removal.rel_path)
            {
                self.out.removals.push(removal);
            }
        }
        Ok(())
    }
}

/// Steps 8.5 (scripts), 8.6–8.7d and 8.8 of a full Claude render.
///
/// # Errors
/// [`RetirementsDelegate`] when a retired plugin's asset is on disk and the scope has no repo
/// root (8.5-bis), or a planned skill id is not a single path segment.
pub fn plan_retirements(
    view: &dyn RepoView,
    input: &RetirementInput<'_>,
) -> Result<Retirements, RetirementsDelegate> {
    plan_retirements_scoped(view, input, &RetirementScope::default())
}

/// What a render adds to the retirements besides the plan: the workspace's omissions and the
/// root's hoists (`rootHoist`).
#[derive(Debug, Clone, Copy, Default)]
pub struct RetirementScope<'a> {
    /// Skills a workspace render leaves to the root (8.8 walks `harnessPlan.skills`, which those
    /// ids are out of).
    pub omitted: Option<&'a std::collections::BTreeSet<String>>,
    /// Ids of the hoists and of the prune candidates: selected, so the weak library sweep (8.6)
    /// never takes one (the pristine path of 8.10 judges them).
    pub extra_selected: &'a [String],
    /// Ids of the hoists: their flat twin is cut like a planned skill's (8.8).
    pub hoisted: &'a [String],
    /// The repo on disk, which the retired-asset policy (8.5-bis) reads. Without it a retired
    /// plugin's asset is delegated.
    pub root: Option<&'a Path>,
}

/// [`plan_retirements`] for a render with a [`RetirementScope`].
///
/// # Errors
/// As [`plan_retirements`].
pub fn plan_retirements_scoped(
    view: &dyn RepoView,
    input: &RetirementInput<'_>,
    scope: &RetirementScope<'_>,
) -> Result<Retirements, RetirementsDelegate> {
    let mut planner = Planner {
        view,
        config: input.config,
        omitted: scope.omitted,
        extra_selected: scope.extra_selected,
        hoisted: scope.hoisted,
        out: Retirements::default(),
    };
    planner.disabled_scripts(input);
    match scope.root {
        Some(root) => planner.retired_plugin_assets(input, root),
        None => {
            if RETIRED_PLUGINS
                .iter()
                .any(|(_, plugin)| plugin.assets.iter().any(|asset| view.exists(asset)))
            {
                return Err(RetirementsDelegate);
            }
        }
    }
    planner.skills_hooks_agents(input)?;
    Ok(planner.out)
}

// --- retiredAssetKeepReason (`engines/shared/retired-plugin-assets.ts`) -----------------------

/// What the retired-asset policy needs from the render in progress (`RetiredAssetContext`).
#[derive(Debug)]
pub struct RetiredAssetContext {
    cwd: std::path::PathBuf,
    native_hook: Vec<String>,
    config_paths: Vec<std::path::PathBuf>,
    sources: Option<Vec<HookSource>>,
}

impl RetiredAssetContext {
    /// `createRetiredAssetContext(cwd, config.plugins, configPaths)`; `config` is the whole config.
    #[must_use]
    pub fn new(cwd: &Path, config: &JsValue, config_paths: Vec<std::path::PathBuf>) -> Self {
        let mut native_hook = Vec::new();
        if let JsValue::Object(root) = config
            && let Some(JsValue::Object(plugins)) = root.get("plugins")
        {
            for (id, value) in plugins.entries() {
                if let JsValue::Object(plugin) = value
                    && matches!(plugin.get("nativeHook"), Some(JsValue::Bool(true)))
                {
                    native_hook.extend(id.to_rust());
                }
            }
        }
        Self {
            cwd: cwd.to_path_buf(),
            native_hook,
            config_paths,
            sources: None,
        }
    }

    /// Hook sources, read at most once; retired scripts are the assets judged, not callers.
    pub fn hook_sources(&mut self) -> &[HookSource] {
        let cwd = &self.cwd;
        self.sources.get_or_insert_with(|| {
            read_hook_sources(cwd)
                .into_iter()
                .filter(|s| retired_asset_name_of(cwd, &s.path).is_none())
                .collect()
        })
    }
}

/// The asset name (`check-x.sh`, `cognitive-tool`) a script path belongs to, or `None`.
#[must_use]
pub fn retired_asset_name_of(cwd: &Path, abs: &Path) -> Option<String> {
    let rel = crate::platform::paths::to_key_strict(abs.strip_prefix(cwd).ok()?)?;
    let rest = rel
        .strip_prefix(".claude/scripts/")
        .or_else(|| rel.strip_prefix(".codex/scripts/"))?;
    let name = rest.split('/').next().filter(|n| !n.is_empty())?;
    retired_script_basenames()
        .contains(&name)
        .then(|| name.to_owned())
}

/// `onlyManagedBlocks`: nothing but navori managed blocks and whitespace.
fn only_managed_blocks(content: &str) -> bool {
    let style = if content.contains("# navori:managed start") {
        CommentStyle::Shell
    } else {
        CommentStyle::Html
    };
    let mut blocks = locate_managed_blocks(content, style);
    blocks.sort_by_key(|b| std::cmp::Reverse(b.open_start));
    let mut rest = content.to_owned();
    for block in blocks {
        if block.open_start <= block.close_end && block.close_end <= rest.len() {
            rest.replace_range(block.open_start..block.close_end, "");
        }
    }
    crate::posix::js_trim(&rest).is_empty()
}

/// `filesOf`: files under `dir` (depth-capped, byte-sorted); `None` when anything is a symlink
/// or neither file nor directory.
fn files_of(dir: &Path, depth: usize) -> Option<Vec<std::path::PathBuf>> {
    if depth > 8 {
        return None;
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    let mut out = Vec::new();
    for entry in entries {
        let kind = entry.file_type().ok()?;
        let abs = entry.path();
        if kind.is_symlink() {
            return None;
        }
        if kind.is_dir() {
            out.extend(files_of(&abs, depth + 1)?);
        } else if kind.is_file() {
            out.push(abs);
        } else {
            return None;
        }
    }
    Some(out)
}

/// `ownershipKeepReason` of one regular file: `None` = provably navori's.
fn ownership_keep_reason(cwd: &Path, file: &Path, delete_foreign: bool) -> Option<KeepReason> {
    let Ok(bytes) = std::fs::read(file) else {
        return Some(KeepReason::Foreign);
    };
    let content = String::from_utf8_lossy(&bytes);
    if content.contains("navori:managed") {
        let rel = crate::platform::paths::to_key_strict(file.strip_prefix(cwd).ok()?)?;
        let authorship = navori_authorship(&DiskView(cwd), &rel, None, true);
        if let Some(reason) = KeepReason::of_authorship(authorship) {
            return Some(reason);
        }
        return only_managed_blocks(&content)
            .then_some(())
            .map_or(Some(KeepReason::Modified), |()| None);
    }
    let base = file.file_name()?.to_string_lossy();
    if matches_legacy_fingerprint(&base, &content) {
        return None;
    }
    if delete_foreign {
        None
    } else {
        Some(KeepReason::Foreign)
    }
}

/// `retiredAssetKeepReason(abs, ctx)`: why a retired plugin's script or directory must NOT be
/// deleted, or `None` when it may be. A path that is no retired asset, or is gone, is `None`.
pub fn retired_asset_keep_reason(abs: &Path, ctx: &mut RetiredAssetContext) -> Option<KeepReason> {
    let name = retired_asset_name_of(&ctx.cwd, abs)?;
    let (owner_id, owner) = retired_plugin_for_script(&name)?;
    let meta = match std::fs::symlink_metadata(abs) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(KeepReason::Foreign),
    };
    if !meta.is_file() && !meta.is_dir() {
        return Some(KeepReason::Symlink);
    }
    let files = if meta.is_file() {
        vec![abs.to_path_buf()]
    } else {
        match files_of(abs, 0) {
            Some(files) => files,
            None => return Some(KeepReason::Symlink),
        }
    };
    for file in &files {
        if let Some(reason) = ownership_keep_reason(&ctx.cwd, file, owner.delete_foreign) {
            return Some(reason);
        }
    }
    if ctx.native_hook.iter().any(|id| id == owner_id) {
        return Some(KeepReason::NativeHookDeclared);
    }
    for config in &ctx.config_paths {
        if let Ok(bytes) = std::fs::read(config)
            && String::from_utf8_lossy(&bytes).contains(name.as_str())
        {
            return Some(KeepReason::SettingsReferenced);
        }
    }
    if ctx
        .hook_sources()
        .iter()
        .any(|s| s.text.contains(name.as_str()))
    {
        return Some(KeepReason::HookReferenced);
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::render::harness_plan::resolve_harness_plan;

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
            self.0.contains_key(rel)
        }

        fn lexists(&self, rel: &str) -> bool {
            self.exists(rel)
        }

        fn list_dir(&self, rel: &str) -> Option<Vec<String>> {
            let prefix = format!("{rel}/");
            let children: Vec<String> = self
                .0
                .keys()
                .filter_map(|path| path.strip_prefix(&prefix))
                .map(|rest| rest.split('/').next().unwrap_or(rest).to_owned())
                .collect();
            (!children.is_empty()).then_some(children)
        }

        fn symlink(&self, _rel: &str) -> Option<bool> {
            Some(false)
        }
    }

    fn config(json: &str) -> JsValue {
        let read = crate::config::read(json.as_bytes());
        assert!(read.is_ok(), "config parses");
        read.map_or(JsValue::Undefined, |parsed| effective_config(&parsed.data))
    }

    /// The pristine render of a gated unit, as the 8.7f guard computes it.
    fn pristine(config: &JsValue, asset: &str, marker: &str, style: CommentStyle) -> String {
        let rendered = pristine_for(&flags_on(config), asset, marker, style);
        assert!(rendered.is_ok(), "core asset {asset} renders");
        rendered.unwrap_or_default()
    }

    /// Runs the retirements over `files` with the plan `config` resolves.
    fn run(files: BTreeMap<String, String>, config: &JsValue) -> Retirements {
        let plan = resolve_harness_plan(config, None, true, Some("claude"));
        let input = RetirementInput {
            config,
            lang: Lang::Es,
            plan: &plan,
            preset_loaded: true,
            disabled: &[],
            skipped_settings: None,
        };
        let out = plan_retirements(&Files(files), &input);
        assert!(out.is_ok(), "the retirements do not delegate");
        out.unwrap_or_default()
    }

    const OFF: &str =
        r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{}}"#;

    /// With every flag on the plan places the gated units, so nothing is retired.
    #[test]
    fn flags_on_retire_nothing_gated() {
        let config = config(
            r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{},"harness":{"planTiers":true,"authoring":true,"scribeOwnsMarkdown":true,"masterPlan":true},"hooks":{"modelAdvisor":true}}"#,
        );
        let skill = pristine(&config, "skills/dominio.md", "dominio", CommentStyle::Html);
        let files = BTreeMap::from([(".claude/skills/dominio/SKILL.md".to_owned(), skill)]);
        let out = run(files, &config);
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    #[test]
    fn pristine_gated_units_are_removed() {
        let config = config(OFF);
        let files = BTreeMap::from([
            (
                ".claude/skills/dominio/SKILL.md".to_owned(),
                pristine(&config, "skills/dominio.md", "dominio", CommentStyle::Html),
            ),
            (
                ".claude/skills/plan-simple.md".to_owned(),
                pristine(
                    &config,
                    "skills/plan-simple.md",
                    "plan-simple",
                    CommentStyle::Html,
                ),
            ),
            (
                ".claude/hooks/routing-watch.sh".to_owned(),
                pristine(
                    &config,
                    "hooks/routing-watch.sh",
                    "routing-watch-base",
                    CommentStyle::Shell,
                ),
            ),
            (
                ".claude/agents/scribe.md".to_owned(),
                pristine(
                    &config,
                    "agents/scribe.md",
                    "scribe-base",
                    CommentStyle::Html,
                ),
            ),
        ]);
        let out = run(files, &config);
        let paths: Vec<&str> = out.removals.iter().map(|r| r.rel_path.as_str()).collect();
        assert_eq!(
            paths,
            [
                ".claude/skills/plan-simple.md",
                ".claude/skills/dominio",
                ".claude/hooks/routing-watch.sh",
                ".claude/agents/scribe.md",
            ]
        );
        assert!(out.removals[1].recursive);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert_eq!(out.inspected, 0, "8.7f does not bump `inspected`");
    }

    #[test]
    fn edited_gated_units_are_kept_with_a_note() {
        let config = config(OFF);
        let skill = pristine(&config, "skills/dominio.md", "dominio", CommentStyle::Html);
        let hook = pristine(
            &config,
            "hooks/routing-watch.sh",
            "routing-watch-base",
            CommentStyle::Shell,
        );
        let agent = pristine(
            &config,
            "agents/scribe.md",
            "scribe-base",
            CommentStyle::Html,
        );
        let files = BTreeMap::from([
            (
                ".claude/skills/dominio.md".to_owned(),
                format!("{skill}\nmine\n"),
            ),
            (
                ".claude/hooks/routing-watch.sh".to_owned(),
                format!("{hook}\n# mine\n"),
            ),
            (
                ".claude/agents/scribe.md".to_owned(),
                format!("{agent}\nmine\n"),
            ),
        ]);
        let out = run(files, &config);
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert_eq!(
            out.warnings,
            [
                "kept .claude/skills/dominio.md \u{2014} retired id \"dominio\" (successor: none), modified file, not navori's to remove",
                "kept .claude/hooks/routing-watch.sh \u{2014} retired id \"routing-watch\" (successor: none), modified file, not navori's to remove",
                "kept .claude/agents/scribe.md \u{2014} retired id \"scribe\" (successor: none), modified file, not navori's to remove",
            ]
        );
    }

    #[test]
    fn newer_gated_unit_is_kept() {
        let config = config(OFF);
        let agent = pristine(
            &config,
            "agents/scribe.md",
            "scribe-base",
            CommentStyle::Html,
        )
        .replace(
            &format!("version=\"{STAMP_VERSION}\""),
            "version=\"999.0.0\"",
        );
        let files = BTreeMap::from([(".claude/agents/scribe.md".to_owned(), agent)]);
        let out = run(files, &config);
        assert!(out.removals.is_empty());
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(out.warnings[0].contains("newer file"), "{:?}", out.warnings);
    }

    /// A rendered `audit-mode-*` hook as 0.13.1 wrote it: one managed block holding the script.
    fn audit_hook(id: &str) -> String {
        use crate::markers::{InjectOptions, MarkerMeta, inject_managed_section};
        let meta = MarkerMeta {
            source: Some("@navori/core".to_owned()),
            version: Some(STAMP_VERSION.to_owned()),
            ..MarkerMeta::default()
        };
        let body = format!("#!/usr/bin/env bash\n# navori \u{2014} {id}\nexit 0");
        inject_managed_section(
            "",
            &format!("{id}-base"),
            &body,
            &meta,
            InjectOptions {
                shell: true,
                ..InjectOptions::default()
            },
        )
        .output
    }

    const AUDIT_HOOKS: [&str; 2] = ["audit-mode-trigger", "audit-mode-close"];

    /// The configs of a repo that had the retired audit mode on.
    const AUDIT_ON: [&str; 3] = [
        r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{},"audit":{"mode":"always"}}"#,
        r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{},"hooks":{"auditMode":true}}"#,
        OFF,
    ];

    fn audit_files(edit: impl Fn(&str, String) -> String) -> BTreeMap<String, String> {
        AUDIT_HOOKS
            .iter()
            .map(|id| (format!(".claude/hooks/{id}.sh"), edit(id, audit_hook(id))))
            .collect()
    }

    #[test]
    fn untouched_audit_hooks_are_removed_quietly_whatever_the_retired_keys_say() {
        for text in AUDIT_ON {
            let out = run(audit_files(|_, content| content), &config(text));
            let paths: Vec<&str> = out.removals.iter().map(|r| r.rel_path.as_str()).collect();
            assert_eq!(
                paths,
                [
                    ".claude/hooks/audit-mode-trigger.sh",
                    ".claude/hooks/audit-mode-close.sh"
                ],
                "{text}"
            );
            assert!(out.warnings.is_empty(), "{text}: {:?}", out.warnings);
            assert!(out.strips.is_empty(), "{text}");
        }
    }

    #[test]
    fn an_audit_hook_edited_inside_its_block_is_kept_with_a_note() {
        let files = audit_files(|_, content| content.replace("exit 0", "exit 1"));
        let out = run(files, &config(AUDIT_ON[0]));
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(out.strips.is_empty());
        assert_eq!(
            out.warnings,
            [
                "kept .claude/hooks/audit-mode-trigger.sh \u{2014} retired id \"audit-mode-trigger\" (successor: none), modified file, not navori's to remove",
                "kept .claude/hooks/audit-mode-close.sh \u{2014} retired id \"audit-mode-close\" (successor: none), modified file, not navori's to remove",
            ]
        );
    }

    #[test]
    fn an_audit_hook_edited_outside_its_block_is_kept_whole_with_a_note() {
        let files = audit_files(|_, content| format!("{content}\n# mine\n"));
        let out = run(files, &config(AUDIT_ON[0]));
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(out.strips.is_empty(), "the file is not cut around");
        assert_eq!(
            out.warnings,
            [
                "kept .claude/hooks/audit-mode-trigger.sh \u{2014} modified file",
                "kept .claude/hooks/audit-mode-close.sh \u{2014} modified file",
            ]
        );
    }

    #[test]
    fn a_newer_or_foreign_audit_hook_is_never_removed() {
        let newer = audit_files(|_, content| {
            content.replace(
                &format!("version=\"{STAMP_VERSION}\""),
                "version=\"999.0.0\"",
            )
        });
        let out = run(newer, &config(OFF));
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(out.warnings.iter().all(|w| w.contains("newer file")));
        assert_eq!(out.warnings.len(), 2);

        let foreign = audit_files(|_, _| "#!/bin/sh\necho mine\n".to_owned());
        let out = run(foreign, &config(OFF));
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(out.warnings.iter().all(|w| w.contains("foreign file")));
    }

    /// The hooks retired before the audit ones keep the unverified path.
    #[test]
    fn the_already_retired_hooks_still_go_without_a_hash_check() {
        use crate::markers::{InjectOptions, MarkerMeta, inject_managed_section};
        let meta = MarkerMeta {
            source: Some("@navori/core".to_owned()),
            version: Some(STAMP_VERSION.to_owned()),
            ..MarkerMeta::default()
        };
        let block = inject_managed_section(
            "",
            "pr-pilot-confirm-base",
            "#!/usr/bin/env bash\nexit 0",
            &meta,
            InjectOptions {
                shell: true,
                ..InjectOptions::default()
            },
        )
        .output
        .replace("exit 0", "exit 1");
        let files = BTreeMap::from([(".claude/hooks/pr-pilot-confirm.sh".to_owned(), block)]);
        let out = run(files, &config(OFF));
        let paths: Vec<&str> = out.removals.iter().map(|r| r.rel_path.as_str()).collect();
        assert_eq!(paths, [".claude/hooks/pr-pilot-confirm.sh"]);
    }

    #[test]
    fn local_skill_is_skipped_silently() {
        let config = config(
            r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{"localSkills":["dominio"]}}"#,
        );
        let skill = pristine(&config, "skills/dominio.md", "dominio", CommentStyle::Html);
        let edited = format!("{skill}\nmine\n");
        let files = BTreeMap::from([(".claude/skills/dominio.md".to_owned(), edited)]);
        let out = run(files, &config);
        assert!(out.removals.is_empty());
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    const ROUTINE: &str = r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{},"autonomy":{"mode":"routine"}}"#;
    const ORCHESTRATED: &str = r#"{"name":"d","engines":["claude"],"preset":"custom","language":"es","project":{},"autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn director_skill_is_removed_when_the_mode_drops_below_orchestrated() {
        let config = config(ROUTINE);
        let skill = pristine(
            &config,
            "skills/director.md",
            "director",
            CommentStyle::Html,
        );
        let files = BTreeMap::from([(".claude/skills/director/SKILL.md".to_owned(), skill)]);
        let out = run(files, &config);
        assert_eq!(
            out.removals,
            [PendingRemoval {
                rel_path: ".claude/skills/director".to_owned(),
                recursive: true,
            }]
        );
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn an_edited_director_skill_stays_with_a_note() {
        let config = config(ROUTINE);
        let mut skill = pristine(
            &config,
            "skills/director.md",
            "director",
            CommentStyle::Html,
        );
        skill.push_str("\nmy own rule\n");
        let files = BTreeMap::from([(".claude/skills/director/SKILL.md".to_owned(), skill)]);
        let out = run(files, &config);
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains(".claude/skills/director/SKILL.md")),
            "{:?}",
            out.warnings
        );
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn director_skill_is_kept_while_orchestrated() {
        let config = config(ORCHESTRATED);
        let skill = pristine(
            &config,
            "skills/director.md",
            "director",
            CommentStyle::Html,
        );
        let files = BTreeMap::from([(".claude/skills/director/SKILL.md".to_owned(), skill)]);
        let out = run(files, &config);
        assert!(out.removals.is_empty(), "{:?}", out.removals);
    }

    #[test]
    fn dir_skill_with_another_child_loses_only_skill_md() {
        let config = config(OFF);
        let skill = pristine(
            &config,
            "skills/plan-advanced.md",
            "plan-advanced",
            CommentStyle::Html,
        );
        let files = BTreeMap::from([
            (".claude/skills/plan-advanced/SKILL.md".to_owned(), skill),
            (
                ".claude/skills/plan-advanced/notes.md".to_owned(),
                "mine\n".to_owned(),
            ),
        ]);
        let out = run(files, &config);
        assert_eq!(
            out.removals,
            [PendingRemoval {
                rel_path: ".claude/skills/plan-advanced/SKILL.md".to_owned(),
                recursive: false,
            }]
        );
    }

    #[test]
    fn foreign_gated_files_are_kept_with_a_note() {
        let config = config(OFF);
        let files = BTreeMap::from([(
            ".claude/hooks/model-advisor.sh".to_owned(),
            "#!/bin/sh\n".to_owned(),
        )]);
        let out = run(files, &config);
        assert!(out.removals.is_empty());
        assert_eq!(out.warnings.len(), 1);
        assert!(
            out.warnings[0].contains("foreign file"),
            "{:?}",
            out.warnings
        );
    }

    /// navori's block, as a retired file carries it.
    fn block(id: &str, shell: bool) -> String {
        let meta = crate::markers::MarkerMeta {
            source: Some("@navori/core".to_owned()),
            version: Some("0.1.0".to_owned()),
            ..crate::markers::MarkerMeta::default()
        };
        let options = crate::markers::InjectOptions {
            shell,
            ..crate::markers::InjectOptions::default()
        };
        crate::markers::inject_managed_section("", id, "Body.", &meta, options).output
    }

    // Divergence: retire-strip-user-text
    /// #1610: a retired file with a line of the user's is cut around its block; a pristine one
    /// goes; an open block stays whole. Steps 8.6 to 8.8 all decide this way.
    #[test]
    fn retired_files_with_the_users_text_are_stripped() {
        let config = config(OFF);
        let files = BTreeMap::from([
            (
                ".claude/skills/pr-create.md".to_owned(),
                format!("{}# mine\n", block("pr-create", false)),
            ),
            (
                ".claude/skills/debug-error/SKILL.md".to_owned(),
                format!("{}# mine\n", block("debug-error-base", false)),
            ),
            (
                ".claude/skills/debug-error/notes.md".to_owned(),
                "notes\n".to_owned(),
            ),
            (
                ".claude/hooks/precompact-session-summary.sh".to_owned(),
                format!("{}# mine\n", block("precompact-session-summary-base", true)),
            ),
            (
                ".claude/agents/leader.md".to_owned(),
                format!("{}# mine\n", block("leader-base", false)),
            ),
        ]);
        let out = run(files, &config);
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        let stripped: Vec<(&str, &str)> = out
            .strips
            .iter()
            .map(|s| (s.rel_path.as_str(), s.content.as_str()))
            .collect();
        assert_eq!(
            stripped,
            [
                (".claude/skills/pr-create.md", "# mine\n"),
                (".claude/skills/debug-error/SKILL.md", "# mine\n"),
                (".claude/hooks/precompact-session-summary.sh", "# mine\n"),
                (".claude/agents/leader.md", "# mine\n"),
            ]
        );
        assert_eq!(
            out.warnings
                .iter()
                .filter(|w| w.starts_with("stripped "))
                .count(),
            4,
            "{:?}",
            out.warnings
        );
    }

    /// Spec 0075 R9: the retired `publisher` agent goes when navori wrote it intact, loses only
    /// its managed block when the user added text, and stays when hand-edited.
    #[test]
    fn the_retired_publisher_agent_follows_the_authorship_test() {
        let config = config(OFF);
        let intact = run(
            BTreeMap::from([(
                ".claude/agents/publisher.md".to_owned(),
                block("publisher-base", false),
            )]),
            &config,
        );
        assert_eq!(
            intact
                .removals
                .iter()
                .map(|r| r.rel_path.as_str())
                .collect::<Vec<_>>(),
            [".claude/agents/publisher.md"]
        );
        let user = run(
            BTreeMap::from([(
                ".claude/agents/publisher.md".to_owned(),
                format!("{}# mine\n", block("publisher-base", false)),
            )]),
            &config,
        );
        assert!(user.removals.is_empty());
        assert_eq!(user.strips[0].content, "# mine\n");
        let open = block("publisher-base", false)
            .replace("<!-- /navori:managed id=\"publisher-base\" -->", "");
        let edited = run(
            BTreeMap::from([(".claude/agents/publisher.md".to_owned(), open)]),
            &config,
        );
        assert!(edited.removals.is_empty() && edited.strips.is_empty());
        assert!(
            edited
                .warnings
                .iter()
                .any(|w| w == "kept .claude/agents/publisher.md \u{2014} modified file"),
            "{:?}",
            edited.warnings
        );
    }

    #[test]
    fn pristine_retired_files_are_removed_and_open_blocks_kept() {
        let config = config(OFF);
        let open =
            block("leader-base", false).replace("<!-- /navori:managed id=\"leader-base\" -->", "");
        let files = BTreeMap::from([
            (
                ".claude/skills/pr-create.md".to_owned(),
                block("pr-create", false),
            ),
            (".claude/agents/leader.md".to_owned(), open),
        ]);
        let out = run(files, &config);
        assert_eq!(
            out.removals
                .iter()
                .map(|r| r.rel_path.as_str())
                .collect::<Vec<_>>(),
            [".claude/skills/pr-create.md"]
        );
        assert!(out.strips.is_empty());
        assert!(
            out.warnings
                .iter()
                .any(|w| w == "kept .claude/agents/leader.md \u{2014} modified file"),
            "{:?}",
            out.warnings
        );
    }

    /// A managed shell script with a verifying hash, followed by `tail`.
    fn script_with(tail: &str) -> String {
        let build = |hash: &str| {
            format!(
                "#!/usr/bin/env bash\n# navori:managed start id=\"g\" source=\"s\" version=\"{STAMP_VERSION}\" hash=\"{hash}\"\necho hi\n# navori:managed end id=\"g\"\n{tail}"
            )
        };
        let draft = build("x");
        let body = crate::markers::extract_managed_content(&draft, "g", CommentStyle::Shell);
        build(&crate::markers::compute_managed_hash(
            &body.unwrap_or_default(),
        ))
    }

    /// Retirements of the disabled plugin whose only script is `.claude/scripts/g.sh`.
    fn run_disabled_script(content: Option<String>) -> Retirements {
        let config = config(OFF);
        let plan = resolve_harness_plan(&config, None, true, Some("claude"));
        let plugin = LoadedPlugin {
            dir: "p".to_owned(),
            manifest: JsValue::Undefined,
            native_hook_omitted: false,
            managed_assets: Vec::new(),
            script_assets: vec![crate::render::plugins::PluginScript {
                src: "g.sh".to_owned(),
                dest: "g.sh".to_owned(),
                exec: true,
            }],
            hook_extension_assets: Vec::new(),
            skill_assets: Vec::new(),
        };
        let input = RetirementInput {
            config: &config,
            lang: Lang::Es,
            plan: &plan,
            preset_loaded: true,
            disabled: std::slice::from_ref(&plugin),
            skipped_settings: None,
        };
        let files: BTreeMap<String, String> = content
            .into_iter()
            .map(|c| (".claude/scripts/g.sh".to_owned(), c))
            .collect();
        plan_retirements(&Files(files), &input).unwrap_or_default()
    }

    #[test]
    fn disabled_script_pristine_is_removed() {
        let out = run_disabled_script(Some(script_with("")));
        assert_eq!(out.removals.len(), 1, "{:?}", out.removals);
        assert!(out.strips.is_empty() && out.script_warnings.is_empty());
    }

    // Divergence: retire-strip-user-text
    #[test]
    fn disabled_script_with_user_text_is_stripped_not_removed() {
        let out = run_disabled_script(Some(script_with("# my own line\n")));
        assert!(out.removals.is_empty(), "{:?}", out.removals);
        assert_eq!(out.strips.len(), 1);
        assert_eq!(
            out.strips[0].content,
            "#!/usr/bin/env bash\n# my own line\n"
        );
        assert_eq!(
            out.script_warnings,
            [stripped_warning(".claude/scripts/g.sh")]
        );
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    }

    #[test]
    fn disabled_script_foreign_is_still_purged() {
        let out = run_disabled_script(Some("#!/usr/bin/env bash\necho mine\n".to_owned()));
        assert_eq!(out.removals.len(), 1, "{:?}", out.removals);
        assert!(out.strips.is_empty() && out.script_warnings.is_empty());
    }

    #[test]
    fn disabled_script_modified_or_newer_is_kept() {
        let modified = script_with("").replace("echo hi", "echo edited");
        let out = run_disabled_script(Some(modified));
        assert!(out.removals.is_empty() && out.strips.is_empty());
        assert_eq!(
            out.script_warnings,
            ["kept .claude/scripts/g.sh \u{2014} modified file"]
        );
        let newer = script_with("").replace(
            &format!("version=\"{STAMP_VERSION}\""),
            "version=\"999.0.0\"",
        );
        let out = run_disabled_script(Some(newer));
        assert!(out.removals.is_empty() && out.strips.is_empty());
        assert_eq!(
            out.script_warnings,
            ["kept .claude/scripts/g.sh \u{2014} newer file"]
        );
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    fn keep_fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-keep-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".claude/scripts")).expect("mkdir");
        dir
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    fn reason(dir: &Path, rel: &str, config: &str, configs: &[&str]) -> Option<KeepReason> {
        let config = crate::js_json::parse(config).expect("config");
        let paths = configs.iter().map(|c| dir.join(c)).collect();
        let mut ctx = RetiredAssetContext::new(dir, &config, paths);
        retired_asset_keep_reason(&dir.join(rel), &mut ctx)
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn retired_asset_keep_reason_follows_the_ts_policy() {
        let dir = keep_fixture("policy");
        let jscpd = ".claude/scripts/check-jscpd.sh";
        let cognitive = ".claude/scripts/cognitive-tool";
        // Not a retired asset, or gone: not this policy's business.
        std::fs::write(dir.join(".claude/scripts/mine.sh"), "x").expect("w");
        assert_eq!(reason(&dir, ".claude/scripts/mine.sh", "{}", &[]), None);
        assert_eq!(reason(&dir, jscpd, "{}", &[]), None);
        // No marker and no `deleteForeign`: foreign. With `deleteForeign` (cognitive): ours.
        std::fs::write(dir.join(jscpd), "echo hi").expect("w");
        std::fs::write(dir.join(cognitive), "echo hi").expect("w");
        assert_eq!(reason(&dir, jscpd, "{}", &[]), Some(KeepReason::Foreign));
        assert_eq!(reason(&dir, cognitive, "{}", &[]), None);
        // Then "does anything still call it?" (declared hook, config, hook source).
        assert_eq!(
            reason(
                &dir,
                cognitive,
                r#"{"plugins":{"cognitive":{"nativeHook":true}}}"#,
                &[]
            ),
            Some(KeepReason::NativeHookDeclared)
        );
        std::fs::write(dir.join("settings.local.json"), "cognitive-tool").expect("w");
        assert_eq!(
            reason(
                &dir,
                cognitive,
                "{}",
                &["settings.local.json", "missing.json"]
            ),
            Some(KeepReason::SettingsReferenced)
        );
        std::fs::write(dir.join("package.json"), "{\"a\":\"cognitive-tool\"}").expect("w");
        assert_eq!(
            reason(&dir, cognitive, "{}", &[]),
            Some(KeepReason::HookReferenced)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn retired_script_naming_another_retired_asset_is_not_a_caller() {
        let dir = keep_fixture("not-a-caller");
        let jscpd = ".claude/scripts/check-jscpd.sh";
        let cognitive = ".claude/scripts/cognitive-tool";
        std::fs::write(dir.join(cognitive), "echo hi").expect("w");
        // The hook calls only jscpd; jscpd's text (one hop) names cognitive-tool.
        std::fs::create_dir_all(dir.join(".husky")).expect("mkdir");
        std::fs::write(dir.join(".husky/pre-commit"), format!("sh {jscpd}\n")).expect("w");
        std::fs::write(dir.join(jscpd), "echo cognitive-tool").expect("w");
        assert_eq!(
            reason(&dir, cognitive, "{}", &[]),
            None,
            "a retired script is judged, not a caller"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn retired_asset_directory_with_a_symlink_is_kept_as_symlink() {
        let dir = keep_fixture("symlink");
        let tool = dir.join(".claude/scripts/cognitive-tool");
        std::fs::create_dir_all(&tool).expect("mkdir");
        std::fs::write(tool.join("a.sh"), "x").expect("w");
        std::os::unix::fs::symlink("/nonexistent", tool.join("b")).expect("link");
        assert_eq!(
            reason(&dir, ".claude/scripts/cognitive-tool", "{}", &[]),
            Some(KeepReason::Symlink)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A navori script with nothing outside its block (no shebang): what the policy calls pristine.
    fn only_block() -> String {
        let full = script_with("");
        full.split_once('\n')
            .map_or(full.clone(), |(_, rest)| rest.to_owned())
    }

    /// Step 8.5-bis over the repo at `dir`; `skipped_settings` is the content of a
    /// `.claude/settings.json` this render left alone.
    #[allow(clippy::expect_used, reason = "test assertions")]
    fn retired_assets(dir: &Path, skipped_settings: Option<&str>) -> Retirements {
        let config = config(OFF);
        let plan = resolve_harness_plan(&config, None, true, Some("claude"));
        let input = RetirementInput {
            config: &config,
            lang: Lang::En,
            plan: &plan,
            preset_loaded: true,
            disabled: &[],
            skipped_settings,
        };
        let scope = RetirementScope {
            root: Some(dir),
            ..RetirementScope::default()
        };
        plan_retirements_scoped(&DiskView(dir), &input, &scope).expect("modeled")
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn a_pristine_retired_asset_is_queued_for_removal() {
        let dir = keep_fixture("bis-remove");
        std::fs::write(dir.join(".claude/scripts/check-cognitive.sh"), only_block()).expect("w");
        let out = retired_assets(&dir, None);
        assert_eq!(
            out.removals,
            vec![PendingRemoval {
                rel_path: ".claude/scripts/check-cognitive.sh".to_owned(),
                recursive: false,
            }]
        );
        assert!(out.script_warnings.is_empty() && out.warnings.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn a_retired_asset_directory_is_removed_recursively() {
        let dir = keep_fixture("bis-dir");
        let tool = dir.join(".claude/scripts/cognitive-tool");
        std::fs::create_dir_all(&tool).expect("mkdir");
        std::fs::write(tool.join("a.sh"), "echo hi").expect("w");
        let out = retired_assets(&dir, None);
        assert_eq!(
            out.removals,
            vec![PendingRemoval {
                rel_path: ".claude/scripts/cognitive-tool".to_owned(),
                recursive: true,
            }]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn a_kept_retired_asset_is_reported_and_not_removed() {
        let dir = keep_fixture("bis-kept");
        std::fs::write(
            dir.join(".claude/scripts/check-cognitive.sh"),
            script_with("my own line\n"),
        )
        .expect("w");
        let out = retired_assets(&dir, None);
        assert!(out.removals.is_empty());
        assert_eq!(
            out.script_warnings,
            vec![
                "kept .claude/scripts/check-cognitive.sh \u{2014} retired plugin asset (modified)"
                    .to_owned()
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn a_settings_referenced_retired_asset_adds_the_residual_hook_warning() {
        let dir = keep_fixture("bis-settings");
        std::fs::write(dir.join(".claude/scripts/check-cognitive.sh"), only_block()).expect("w");
        std::fs::write(
            dir.join(".claude/settings.json"),
            r#"{"hooks":"check-cognitive.sh"}"#,
        )
        .expect("w");
        let out = retired_assets(&dir, Some("check-cognitive.sh"));
        assert!(out.removals.is_empty());
        assert_eq!(
            out.script_warnings,
            vec![
                "kept .claude/scripts/check-cognitive.sh \u{2014} retired plugin asset (settings-referenced)"
                    .to_owned(),
                i18n::claude_residual_plugin_hook(Lang::En, ".claude/scripts/check-cognitive.sh"),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tree_without_retired_assets_is_unchanged() {
        let dir = keep_fixture("bis-none");
        let out = retired_assets(&dir, None);
        assert!(out.removals.is_empty());
        assert!(out.script_warnings.is_empty());
        assert_eq!(out.inspected, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn without_a_repo_root_a_retired_asset_is_delegated() {
        let files = Files(BTreeMap::from([(
            ".claude/scripts/check-cognitive.sh".to_owned(),
            "x".to_owned(),
        )]));
        let config = config(OFF);
        let plan = resolve_harness_plan(&config, None, true, Some("claude"));
        let input = RetirementInput {
            config: &config,
            lang: Lang::En,
            plan: &plan,
            preset_loaded: true,
            disabled: &[],
            skipped_settings: None,
        };
        assert_eq!(
            plan_retirements(&files, &input).expect_err("delegates"),
            RetirementsDelegate
        );
    }

    /// Folds the fullwidth ASCII block (U+FF01..=U+FF5E) back to plain ASCII, the part of the TS
    /// sweep's NFKC pass that can hide a look-alike of an ASCII id. A full NFKC needs a
    /// normalization dependency; shipped assets are ASCII-first, so this is the shortcut.
    /// TODO(coverage): swap in real NFKC if the crate ever gains a normalization dependency.
    fn fold_compat(text: &str) -> String {
        text.chars()
            .map(|c| match c {
                '\u{ff01}'..='\u{ff5e}' => char::from_u32(u32::from(c) - 0xfee0).unwrap_or(c),
                other => other,
            })
            .collect()
    }

    /// `containsRetiredId`: `id` as a whole token, case-insensitive (`leader` is not `leadership`).
    fn contains_retired_id(haystack: &str, id: &str) -> bool {
        let hay = fold_compat(haystack).to_lowercase();
        let needle = id.to_lowercase();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        hay.match_indices(&needle).any(|(at, _)| {
            !word(hay[..at].chars().next_back()) && !word(hay[at + needle.len()..].chars().next())
        })
    }

    /// Rust twin of `retired-names.test.ts` (spec 0026 T17, R43/R44): no distributed asset, by
    /// content or by its own path, names an id of the retired registries. The swept areas are the
    /// TS `sweepRoots()`; `core-assets/prompts.json` stays outside on purpose (never copied into
    /// a repo, only read in-process to build the init wizard).
    #[test]
    fn retired_names_appear_in_no_shipped_asset() {
        // Retired ids the sweep cannot ban (TS `SWEEP_EXEMPT_IDS`): `publisher` (spec 0075 R9)
        // survives inside the live hook id `pr-publisher-confirm`, in prose naming the role's
        // history, and in the kept `core-assets/agents/publisher` asset. It stays in the
        // registry, so a stale `publisher` file is still retired; only this scan skips it.
        const EXEMPT_IDS: [&str; 1] = ["publisher"];
        let ids: Vec<&str> = RETIRED_AGENTS
            .iter()
            .chain(RETIRED_SKILLS)
            .chain(RETIRED_HOOKS)
            .map(|r| r.id)
            .filter(|id| !EXEMPT_IDS.contains(id))
            .collect();
        assert!(ids.contains(&"leader") && ids.contains(&"ticket-audit"));

        // The matcher, pinned: whole tokens only, fullwidth look-alikes folded, case ignored.
        assert!(contains_retired_id(
            "Delegates to the `ticket-audit` agent.",
            "ticket-audit"
        ));
        assert!(contains_retired_id(
            "The \u{ff2c}\u{ff45}\u{ff41}\u{ff44}\u{ff45}\u{ff52} decides.",
            "leader"
        ));
        assert!(!contains_retired_id(
            "Team leadership rotates every sprint.",
            "leader"
        ));

        let roots = [
            "packages/core/core-assets/agents/",
            "packages/core/core-assets/skills/",
            "packages/core/core-assets/managed/",
            "packages/core/core-assets/hooks/",
            "packages/core/core-assets/lib-skills/",
            "packages/core/core-assets/settings/",
            "packages/core/core-assets/progress/",
            "packages/core/core-assets/presets/",
            "packages/plugins/",
        ];
        let mut violations = Vec::new();
        for root in roots {
            let files: Vec<_> = assets::under(root).collect();
            // A root that resolves to nothing would pass every id trivially.
            assert!(!files.is_empty(), "the sweep did not traverse `{root}`");
            for (path, bytes) in files {
                let relative = &path[root.len()..];
                let content = String::from_utf8_lossy(bytes);
                for id in &ids {
                    if contains_retired_id(relative, id) {
                        violations.push(format!("{path}: `{id}` in its path"));
                    }
                    if contains_retired_id(&content, id) {
                        violations.push(format!("{path}: `{id}` in its content"));
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "shipped assets name retired ids:\n{}",
            violations.join("\n")
        );
    }
}
