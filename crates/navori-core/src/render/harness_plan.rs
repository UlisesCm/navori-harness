//! `resolveHarnessPlan` (`engines/shared/harness-plan.ts`) and the roster it reads (spec 0058
//! T14): which agents, skills and hooks a render materializes, from config + preset + libraries.
//! Knows nothing about destinations or formats; those belong to the engine adapter.

use std::collections::BTreeSet;

use crate::js_json::JsValue;
use crate::render::block_plan::{resolve_condition, truthy};
use crate::render::library_skills::library_skill_label;
use crate::render::presets::{AssetRoot, LoadedPreset};

/// `RosterAgent`: id, `harnessKey` and the sandbox Codex honors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RosterAgent {
    /// Agent id.
    pub id: &'static str,
    /// Key into `config.harness`, `config.models` and `config.effort`.
    pub harness_key: &'static str,
    /// Role sandbox.
    pub sandbox: Option<&'static str>,
}

/// `ROSTER_AGENTS` (`CORE_AGENTS`), in order.
pub const ROSTER_AGENTS: [RosterAgent; 7] = [
    roster("orchestrator", None),
    roster("implementer", None),
    roster("reviewer", Some("workspace-write")),
    roster("scout", Some("workspace-write")),
    roster("auditor", Some("workspace-write")),
    roster("scribe", Some("workspace-write")),
    roster("architect", Some("workspace-write")),
];

const fn roster(id: &'static str, sandbox: Option<&'static str>) -> RosterAgent {
    RosterAgent {
        id,
        harness_key: id,
        sandbox,
    }
}

/// `ROSTER_CORE_SKILLS`.
pub const CORE_SKILLS: [&str; 8] = [
    "publish",
    "verify-before-done",
    "debug-failure",
    "review-diff",
    "security-invariants",
    "secure-by-design",
    "locate-code",
    "scoped-gate",
];

/// `ROSTER_WORKFLOW_SKILLS`.
pub const WORKFLOW_SKILLS: [&str; 11] = [
    "resolve-ticket",
    "solution-design",
    "spec-bootstrap",
    "dominio",
    "follow-up-prs",
    "quality-attributes",
    "author-skill",
    "plan-simple",
    "plan-advanced",
    "master-plan",
    "context-intake",
];

/// Skills the native renderer adds and the frozen roster lacks (spec 0073 E4, divergence
/// `autonomia-block-and-director-skill`): `director`, only with `autonomy.mode == "orchestrated"`,
/// on every engine (the doctrine; only Claude and Pi get the effect).
pub const NATIVE_SKILLS: [&str; 1] = ["director"];

/// Whether a [`NATIVE_SKILLS`] skill is rendered for `config`.
#[must_use]
pub fn is_native_skill_enabled(config: &JsValue, id: &str) -> bool {
    id != "director" || resolve_condition(config, crate::render::plan::AUTONOMIA_CONDITION)
}

/// `WORKFLOW_SKILL_ENGINES` and `HOOK_ENGINES`: units that ship only to the engines listed.
fn engine_scope(id: &str) -> Option<&'static [&'static str]> {
    match id {
        // `roster.ts:145-146`: the master-plan skills ship to Pi too; its context hook does not.
        "master-plan" | "context-intake" | "master-accept-confirm" => {
            Some(&["claude", "codex", "pi"])
        }
        "master-plan-context" => Some(&["claude", "codex"]),
        "role-guard" | "engram-write-guard" => Some(&["codex"]),
        "pii-egress-guard" => Some(&["claude"]),
        // Spec 0076 R7: Claude only, and only with a non-empty `project.criticalPaths`.
        "critical-paths-guard" => Some(&["claude"]),
        // Spec 0073 R6: only with the `autonomy` key, and never on Codex.
        "autonomy-guard" => Some(&["claude", "pi"]),
        _ => None,
    }
}

/// Whether `project.criticalPaths` lists at least one string (spec 0076 R7). It gates the
/// registration of `critical-paths-guard`, so a config without it renders as before.
#[must_use]
pub fn has_critical_paths(config: &JsValue) -> bool {
    !strings(get(config, "project").and_then(|p| get(p, "criticalPaths"))).is_empty()
}

/// `inEngineScope`.
pub fn in_engine_scope(id: &str, engine: Option<&str>) -> bool {
    engine_scope(id).is_none_or(|scope| engine.is_some_and(|engine| scope.contains(&engine)))
}

/// `MAIN_THREAD_ONLY_HOOKS`.
pub const MAIN_THREAD_ONLY_HOOKS: [&str; 1] = ["model-advisor"];

fn get<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

fn text(value: Option<&JsValue>) -> Option<String> {
    match value? {
        JsValue::String(text) => text.to_rust(),
        _ => None,
    }
}

/// `config.<section>?.<key> === true` (strict: truthy non-booleans do not count).
fn is_true(config: &JsValue, section: &str, key: &str) -> bool {
    get(config, section).and_then(|s| get(s, key)) == Some(&JsValue::Bool(true))
}

/// `GATED_WORKFLOW_SKILL_FLAGS` (`harness-plan.ts:111-116`): workflow skills behind an opt-in
/// `harness.<flag>`; `master-plan` and `context-intake` stay ungated.
pub const GATED_WORKFLOW_SKILL_FLAGS: [(&str, &str); 4] = [
    ("plan-simple", "planTiers"),
    ("plan-advanced", "planTiers"),
    ("dominio", "authoring"),
    ("author-skill", "authoring"),
];

/// `isWorkflowSkillEnabled` (`harness-plan.ts:144-147`).
fn is_workflow_skill_enabled(config: &JsValue, id: &str) -> bool {
    GATED_WORKFLOW_SKILL_FLAGS
        .iter()
        .find(|(skill, _)| *skill == id)
        .is_none_or(|(_, flag)| is_true(config, "harness", flag))
}

/// The keys of `GATED_HOOK_PREDICATES` (`harness-plan.ts:124-136`), in declaration order: the
/// hooks [`is_hook_enabled`] gates. The retirement of step 8.7f walks them.
pub const GATED_HOOK_IDS: [&str; 5] = [
    "implementer-no-markdown",
    "master-plan-context",
    "master-accept-confirm",
    "routing-watch",
    "model-advisor",
];

/// `isHookEnabled` (`harness-plan.ts:124-142`, `GATED_HOOK_PREDICATES`): whether hook `id` is
/// written for `config`; ungated hooks always are.
#[must_use]
pub fn is_hook_enabled(config: &JsValue, id: &str) -> bool {
    match id {
        "implementer-no-markdown" => is_true(config, "harness", "scribeOwnsMarkdown"),
        "master-plan-context" | "master-accept-confirm" => is_true(config, "harness", "masterPlan"),
        "routing-watch" => is_true(config, "harness", "planTiers"),
        "model-advisor" => is_true(config, "hooks", "modelAdvisor"),
        _ => true,
    }
}

/// `isAgentEnabled` (`harness-assets.ts:118-130`): `architect` always; `scribe` only with
/// `harness.scribeOwnsMarkdown` (truthy); then an explicit `harness.<key>` wins; agents default on.
#[must_use]
pub fn is_agent_enabled(config: &JsValue, key: &str) -> bool {
    if key == "architect" {
        return true;
    }
    if key == "scribe"
        && !get(config, "harness")
            .and_then(|h| get(h, "scribeOwnsMarkdown"))
            .is_some_and(truthy)
    {
        return false;
    }
    match get(config, "harness").and_then(|harness| get(harness, key)) {
        None | Some(JsValue::Undefined) => true,
        Some(explicit) => truthy(explicit),
    }
}

/// Where a planned unit's asset lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetRef {
    /// `core-assets/` of the bundle, or a local preset folder.
    pub root: AssetRoot,
    /// Normalized path under `root`.
    pub rel: String,
}

impl AssetRef {
    fn core(rel: String) -> Self {
        Self {
            root: AssetRoot::Bundled,
            rel,
        }
    }

    fn preset(preset: &LoadedPreset, rel: &str) -> Self {
        Self {
            root: preset.asset_root.clone(),
            rel: normalize_rel(rel),
        }
    }
}

/// `relative(root, join(root, rel))` for a `safeRelPath` (no `..`, not absolute): empty and `.`
/// segments dropped.
#[must_use]
pub fn normalize_rel(rel: &str) -> String {
    rel.split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// A preset `extras.hooks` entry whose condition holds (step 6.5-bis of `prepareClaudeEngine`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetHook {
    /// Source asset.
    pub asset: AssetRef,
    /// `destRelPath`, verbatim.
    pub dest: String,
    /// Managed-block id.
    pub managed_id: String,
}

/// The preset hooks a full render writes, in declaration order.
#[must_use]
pub fn preset_hooks(preset: Option<&LoadedPreset>, config: &JsValue) -> Vec<PresetHook> {
    let Some(loaded) = preset else {
        return Vec::new();
    };
    extras(preset, "hooks")
        .iter()
        .filter(|extra| extra_condition_met(extra, config))
        .filter_map(|extra| {
            Some(PresetHook {
                asset: AssetRef::preset(loaded, &text(get(extra, "relPath"))?),
                dest: text(get(extra, "destRelPath"))?,
                managed_id: text(get(extra, "id"))?,
            })
        })
        .collect()
}

/// `PlannedAgent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAgent {
    /// Agent id.
    pub id: String,
    /// Source asset.
    pub asset: AssetRef,
    /// Canonical managed-block id.
    pub managed_id: String,
    /// `modelKey`, core agents only.
    pub model_key: Option<&'static str>,
    /// `sandbox`, core agents only.
    pub sandbox: Option<&'static str>,
}

/// `PlannedSkill`, and `PlannedHook` with `main_thread_only`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedUnit {
    /// Unit id.
    pub id: String,
    /// Source asset.
    pub asset: AssetRef,
    /// Managed-block id.
    pub managed_id: String,
    /// `mainThreadOnly` (hooks).
    pub main_thread_only: bool,
}

/// `HarnessPlan`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HarnessPlan {
    /// Agents to render.
    pub agents: Vec<PlannedAgent>,
    /// Skills to render.
    pub skills: Vec<PlannedUnit>,
    /// Hooks to render.
    pub hooks: Vec<PlannedUnit>,
}

/// `extraConditionMet`.
pub(crate) fn extra_condition_met(extra: &JsValue, config: &JsValue) -> bool {
    match text(get(extra, "condition")) {
        Some(condition) if !condition.is_empty() => resolve_condition(config, &condition),
        _ => true,
    }
}

pub(crate) fn extras<'a>(preset: Option<&'a LoadedPreset>, kind: &str) -> &'a [JsValue] {
    match preset
        .and_then(|p| get(&p.def, "extras"))
        .and_then(|e| get(e, kind))
    {
        Some(JsValue::Array(items)) => items,
        _ => &[],
    }
}

fn strings(value: Option<&JsValue>) -> Vec<String> {
    match value {
        Some(JsValue::Array(items)) => items.iter().filter_map(|item| text(Some(item))).collect(),
        _ => Vec::new(),
    }
}

/// `effectiveLibraries`: project, extra and preset libraries, deduplicated in order.
#[must_use]
pub fn effective_libraries(config: &JsValue, preset: Option<&LoadedPreset>) -> Vec<String> {
    let project = get(config, "project");
    let mut seen = BTreeSet::new();
    strings(project.and_then(|p| get(p, "libraries")))
        .into_iter()
        .chain(strings(project.and_then(|p| get(p, "extraLibraries"))))
        .chain(strings(preset.and_then(|p| get(&p.def, "libraries"))))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn unit(id: &str, rel: String, managed_id: String) -> PlannedUnit {
    PlannedUnit {
        id: id.to_owned(),
        asset: AssetRef::core(rel),
        managed_id,
        main_thread_only: false,
    }
}

/// `resolveHarnessPlan`.
#[must_use]
pub fn resolve_harness_plan(
    config: &JsValue,
    preset: Option<&LoadedPreset>,
    include_orchestrator: bool,
    engine: Option<&str>,
) -> HarnessPlan {
    let mut plan = HarnessPlan::default();
    for agent in &ROSTER_AGENTS {
        if agent.id == "orchestrator" && !include_orchestrator {
            continue;
        }
        if !is_agent_enabled(config, agent.harness_key) {
            continue;
        }
        plan.agents.push(PlannedAgent {
            id: agent.id.to_owned(),
            asset: AssetRef::core(format!("agents/{}.md", agent.id)),
            managed_id: format!("{}-base", agent.id),
            model_key: Some(agent.harness_key),
            sandbox: agent.sandbox,
        });
    }
    for extra in extras(preset, "agents") {
        let (Some(preset), Some(id), Some(rel)) =
            (preset, text(get(extra, "id")), text(get(extra, "relPath")))
        else {
            continue;
        };
        if !extra_condition_met(extra, config) {
            continue;
        }
        plan.agents.push(PlannedAgent {
            asset: AssetRef::preset(preset, &rel),
            managed_id: id.clone(),
            id,
            model_key: None,
            sandbox: None,
        });
    }

    let sdd_off =
        get(config, "sdd").and_then(|sdd| get(sdd, "enabled")) == Some(&JsValue::Bool(false));
    plan.skills.extend(
        CORE_SKILLS
            .iter()
            .map(|id| unit(id, format!("skills/{id}.md"), format!("{id}-base"))),
    );
    plan.skills.extend(
        WORKFLOW_SKILLS
            .iter()
            .filter(|id| !(sdd_off && **id == "spec-bootstrap"))
            .filter(|id| in_engine_scope(id, engine) && is_workflow_skill_enabled(config, id))
            .map(|id| unit(id, format!("skills/{id}.md"), (*id).to_owned())),
    );
    plan.skills.extend(
        NATIVE_SKILLS
            .iter()
            .filter(|id| is_native_skill_enabled(config, id))
            .map(|id| unit(id, format!("skills/{id}.md"), (*id).to_owned())),
    );
    let mut seen: BTreeSet<String> = plan.skills.iter().map(|s| s.id.clone()).collect();
    for extra in extras(preset, "skills") {
        let (Some(preset), Some(id), Some(rel)) =
            (preset, text(get(extra, "id")), text(get(extra, "relPath")))
        else {
            continue;
        };
        if !extra_condition_met(extra, config) || !seen.insert(id.clone()) {
            continue;
        }
        plan.skills.push(PlannedUnit {
            asset: AssetRef::preset(preset, &rel),
            managed_id: id.clone(),
            id,
            main_thread_only: false,
        });
    }
    for id in effective_libraries(config, preset) {
        if seen.contains(&id) || library_skill_label(&id).is_none() {
            continue;
        }
        seen.insert(id.clone());
        plan.skills
            .push(unit(&id, format!("lib-skills/{id}.md"), id.clone()));
    }

    let mut hooks: Vec<&str> = vec![
        "guard-destructive",
        "implementer-no-markdown",
        "subagent-no-background",
        "session-start-context",
        "model-advisor",
        "subagent-stop-handoff",
        "managed-drift-watch",
        "routing-watch",
        "bash-outcome-watch",
        "worktree-reclaim",
    ];
    hooks.extend(
        [
            "master-plan-context",
            "master-accept-confirm",
            "role-guard",
            "pii-egress-guard",
            "engram-write-guard",
        ]
        .into_iter()
        .filter(|id| in_engine_scope(id, engine)),
    );
    hooks.push("comment-draft-confirm");
    if has_critical_paths(config) && in_engine_scope("critical-paths-guard", engine) {
        hooks.push("critical-paths-guard");
    }
    if crate::autonomy::overlay::has_key(config) && in_engine_scope("autonomy-guard", engine) {
        hooks.push("autonomy-guard");
    }
    // The PR hook no longer depends on an agent (spec 0075 R9): the main session publishes.
    hooks.push("pr-publisher-confirm");
    if is_agent_enabled(config, "scout") {
        hooks.push("general-purpose-confirm");
    }
    let flag = |section: &str, key: &str| {
        get(config, section)
            .and_then(|s| get(s, key))
            .is_some_and(truthy)
    };
    if flag("qualityGate", "fast") {
        hooks.push("quality-gate-pre-commit");
    }
    if flag("harness", "planTiers") {
        hooks.push("plan-gate");
    }
    if flag("hooks", "verifyOnStop") {
        hooks.push("stop-verify-reminder");
    }
    plan.hooks = hooks
        .into_iter()
        .filter(|id| is_hook_enabled(config, id))
        .map(|id| {
            let managed = if id == "quality-gate-pre-commit" {
                "qg-pre-commit-base".to_owned()
            } else {
                format!("{id}-base")
            };
            PlannedUnit {
                main_thread_only: MAIN_THREAD_ONLY_HOOKS.contains(&id),
                ..unit(id, format!("hooks/{id}.sh"), managed)
            }
        })
        .collect();
    plan
}

#[cfg(test)]
mod tests {
    use super::{GATED_HOOK_IDS, ROSTER_AGENTS, is_hook_enabled, resolve_harness_plan};
    use crate::js_json::{JsValue, parse};
    use crate::render::assets;

    /// The TS test helper `roster-skills.ts` lists the same skills as `CORE_SKILLS` and
    /// `WORKFLOW_SKILLS`, in the same order: the asset suites read it instead of the retired
    /// `roster.ts`.
    #[test]
    fn skill_lists_match_the_test_helper() -> Result<(), Box<dyn std::error::Error>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/cli/src/lib/__tests__/helpers/roster-skills.ts");
        let text = std::fs::read_to_string(&path)?;
        let list = |name: &str| -> Result<Vec<String>, String> {
            let after = text
                .split(name)
                .nth(1)
                .ok_or_else(|| format!("{name} is not declared in roster-skills.ts"))?;
            let body = after.split("= [").nth(1).and_then(|b| b.split("];").next());
            Ok(body
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().strip_prefix('"')?.strip_suffix("\","))
                .map(str::to_owned)
                .collect())
        };
        assert_eq!(list("export const CORE_SKILLS")?, super::CORE_SKILLS);
        assert_eq!(
            list("export const WORKFLOW_SKILLS")?,
            super::WORKFLOW_SKILLS
        );
        Ok(())
    }

    /// A malformed config parses to `null`, which fails the "on" assertions below.
    fn config(text: &str) -> JsValue {
        parse(text).unwrap_or(JsValue::Null)
    }

    /// `GATED_HOOK_IDS` lists exactly the hooks `is_hook_enabled` gates. The candidates are every
    /// bundled `core-assets/hooks/*.sh`, independent of any flag, so a hook that gains a gated arm
    /// without being listed (or a listed id that is not gated) fails here.
    #[test]
    fn gated_hook_ids_match_the_predicates() {
        const HOOKS: &str = "packages/core/core-assets/hooks/";
        let mut gated: Vec<&str> = assets::under(HOOKS)
            .filter_map(|(path, _)| path.strip_prefix(HOOKS)?.strip_suffix(".sh"))
            .filter(|id| !id.contains('/'))
            .filter(|id| !is_hook_enabled(&JsValue::Null, id))
            .collect();
        gated.sort_unstable();
        let mut listed = GATED_HOOK_IDS.to_vec();
        listed.sort_unstable();
        assert_eq!(gated, listed);
        let on = config(
            r#"{"harness":{"scribeOwnsMarkdown":true,"masterPlan":true,"planTiers":true},"hooks":{"modelAdvisor":true}}"#,
        );
        for id in GATED_HOOK_IDS {
            assert!(is_hook_enabled(&on, id), "{id} is off with every opt-in");
        }
    }

    #[test]
    fn the_roster_has_no_publisher_and_the_pr_hook_does_not_depend_on_it() {
        assert_eq!(ROSTER_AGENTS.len(), 7);
        assert!(ROSTER_AGENTS.iter().all(|a| a.id != "publisher"));
        for text in ["{}", r#"{"harness":{"publisher":false}}"#] {
            let plan = resolve_harness_plan(&config(text), None, true, Some("claude"));
            assert!(plan.agents.iter().all(|a| a.id != "publisher"), "{text}");
            assert!(plan.skills.iter().any(|s| s.id == "publish"), "{text}");
            assert!(
                plan.hooks.iter().any(|h| h.id == "pr-publisher-confirm"),
                "{text}"
            );
        }
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn director_skill_is_planned_on_every_engine_only_when_orchestrated() {
        let on = config(r#"{"autonomy":{"mode":"orchestrated"}}"#);
        for engine in [None, Some("claude"), Some("codex"), Some("pi")] {
            let skills = resolve_harness_plan(&on, None, true, engine).skills;
            assert!(skills.iter().any(|s| s.id == "director"), "{engine:?}");
        }
        for off in [
            "{}",
            r#"{"autonomy":{"mode":"off"}}"#,
            r#"{"autonomy":{"mode":"routine"}}"#,
        ] {
            let skills = resolve_harness_plan(&config(off), None, true, Some("claude")).skills;
            assert!(!skills.iter().any(|s| s.id == "director"), "{off}");
        }
    }
}
