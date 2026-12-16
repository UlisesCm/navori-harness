//! Step 1 of `prepareClaudeEngine` (`engines/claude/index.ts`, spec 0058 T14): `CLAUDE.md` and
//! the orchestrator context files under `.claude/context/`.
//!
//! The managed region goes through [`compute_render_plan`]; orchestrator blocks and the agents
//! index leave it for their own files; the computed blocks (`contexto-proyecto`, …) are injected;
//! blocks are put back in canonical order and the user zone is re-attached. Pure over a
//! [`RepoView`]: nothing is written here. Only the root render of a repo without monorepo
//! workspaces is modelled; anything else is a [`ClaudeMdDelegate`].

use std::path::Path;

use crate::STAMP_VERSION;
use crate::config::effective_config;
use crate::i18n::{self, ProjectContext};
use crate::js_json::JsValue;
use crate::markers::{
    CommentStyle, InjectOptions, InjectStatus, MarkerMeta, emit_user_section,
    inject_managed_section, remove_managed_section, remove_managed_section_guarded,
    reorder_managed_blocks, split_user_section,
};
use crate::render::assets;
use crate::render::block_plan::{
    AssetStatus, PlanAsset, PlanOptions, RenderPlan, canonical_managed_order, compute_render_plan,
};
use crate::render::collect::{collect_managed, read_if_exists};
use crate::render::context::Lang;
use crate::render::harness_plan::{ROSTER_AGENTS, is_agent_enabled};
use crate::render::interpolate::sanitize_project_value;
use crate::render::managed_file::RenderManagedFileInput;
use crate::render::monorepo::{MonorepoContext, WorkspaceMode, enabled_workspaces};
use crate::render::plan::{Audience, CORE_MANAGED_ASSETS, CORE_SOURCE_ID, resolve_asset_path};
use crate::render::removable::{
    RetireDecision, is_removable_navori_file, retire_decision_of, strip_write, stripped_warning,
};
use crate::render::workspace_skills::WorkspaceHarness;

pub use crate::render::collect::{PendingWrite, RepoView, SkippedFile};

/// The TS path is not modelled here (monorepo workspaces, a throwing asset, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeMdDelegate;

/// What step 1 adds to the engine's plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeMdPlan {
    /// The `CLAUDE.md` block plan, with the computed entries the engine appends.
    pub plan: RenderPlan,
    /// Context files first, `CLAUDE.md` last.
    pub pending: Vec<PendingWrite>,
    /// Files kept because of a hand edit or a newer navori.
    pub skipped: Vec<SkippedFile>,
    /// Repo-relative paths to delete.
    pub removals: Vec<String>,
    /// Warnings for the CLI.
    pub warnings: Vec<String>,
    /// Destinations inspected.
    pub inspected: usize,
    /// `(relPath, managedId)` this step records in the owned-path inventory.
    pub observed: Vec<(String, String)>,
}

/// `{ skipIds, forceIds }` of a root render, plus the run-wide marker floor.
pub type ClaudeMdOptions = PlanOptions;

const CONTEXT_DIR: &str = ".claude/context";
const SKILLS_INDEX_ID: &str = "skills-index";
const AGENTS_INDEX_ID: &str = "agentes-disponibles";
const CONTEXTO_PROYECTO_ID: &str = "contexto-proyecto";
const CONTEXTO_MONOREPO_ID: &str = "contexto-monorepo";

/// `CLAUDE_COMPUTED_BLOCK_IDS`.
pub const CLAUDE_COMPUTED_BLOCK_IDS: [&str; 3] =
    [AGENTS_INDEX_ID, CONTEXTO_MONOREPO_ID, CONTEXTO_PROYECTO_ID];

/// `orchestratorContextFileName`: `10-orquestacion.md`; unknown ids sort last at 90.
fn context_file_name(id: &str) -> String {
    let prefix = match id {
        "planificacion" => 5,
        "plan-maestro" => 7,
        "orquestacion" => 10,
        "agentes-disponibles" => 20,
        "arranque-sesion" => 30,
        _ => 90,
    };
    format!("{prefix:02}-{id}.md")
}

/// `RETIRED_CONTEXT_FILES`: context files of blocks that no longer ship, by marker id, as bare
/// names under `.claude/context/`. The render only visits ids still in the plan, so a dropped
/// block's file is removed here with the `blocks.exclude` criterion (marker id match, not
/// newer-stamped). `cierre-sesion` (#1455): its doctrine now lives in `verify-before-done`.
const RETIRED_CONTEXT_FILES: [(&str, &[&str]); 1] = [(
    "cierre-sesion",
    &["40-cierre-sesion.md", "cierre-sesion.md"],
)];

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

/// `value ?? []` for a list of strings; anything else the TS would choke on delegates.
fn strings(value: Option<&JsValue>) -> Result<Vec<String>, ClaudeMdDelegate> {
    match value {
        None | Some(JsValue::Undefined | JsValue::Null) => Ok(Vec::new()),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| text(Some(item)).ok_or(ClaudeMdDelegate))
            .collect(),
        Some(_) => Err(ClaudeMdDelegate),
    }
}

/// JS truthiness of a config value.
fn truthy(value: Option<&JsValue>) -> bool {
    match value {
        None | Some(JsValue::Undefined | JsValue::Null) => false,
        Some(JsValue::Bool(flag)) => *flag,
        Some(JsValue::Number(number)) => *number != 0.0 && !number.is_nan(),
        Some(JsValue::String(text)) => !text.units().is_empty(),
        Some(JsValue::Array(_) | JsValue::Object(_)) => true,
    }
}

/// `buildAgentsIndexBody` (through `buildAgentsIndexBlock` with the intro).
fn agents_index_body(config: &JsValue, lang: Lang) -> Option<String> {
    let rows: Vec<String> = ROSTER_AGENTS
        .iter()
        .filter(|agent| agent.id != "orchestrator" && is_agent_enabled(config, agent.harness_key))
        .filter_map(|agent| {
            i18n::agent_when(lang, agent.id).map(|when| format!("- `{}` — {when}", agent.id))
        })
        .collect();
    if rows.is_empty() {
        return None;
    }
    let (heading, intro) = i18n::agents_index(lang);
    let mut lines = vec![
        heading.to_owned(),
        String::new(),
        intro.to_owned(),
        String::new(),
    ];
    lines.extend(rows);
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// `buildContextoProyectoBody` (`engines/shared/project-context.ts`): `CLAUDE.md` and the layered
/// `AGENTS.md` carry the same project rules.
pub(crate) fn contexto_proyecto_body(
    config: &JsValue,
    lang: Lang,
) -> Result<Option<String>, ClaudeMdDelegate> {
    let project = get(config, "project");
    let field = |key: &str| project.and_then(|p| get(p, key));
    let t = ProjectContext(lang);
    let mut rows: Vec<String> = Vec::new();
    if let Some(row) = text(field("posture")).and_then(|posture| t.stage(&posture)) {
        rows.push(row.to_owned());
    }
    match field("libraryMigrations") {
        None | Some(JsValue::Undefined | JsValue::Null) => {}
        Some(JsValue::Array(items)) => {
            for item in items {
                let part = |key: &str| {
                    text(get(item, key))
                        .map(|value| sanitize_project_value(&value))
                        .ok_or(ClaudeMdDelegate)
                };
                rows.push(t.migration_row(&part("domain")?, &part("preferred")?, &part("legacy")?));
            }
        }
        Some(_) => return Err(ClaudeMdDelegate),
    }
    if let Some(row) = text(field("reviewRigor")).and_then(|rigor| t.rigor(&rigor)) {
        rows.push(row.to_owned());
    }
    let arch = match field("architectureRule") {
        None | Some(JsValue::Undefined | JsValue::Null) => String::new(),
        value => sanitize_project_value(&text(value).ok_or(ClaudeMdDelegate)?),
    };
    if !arch.is_empty() {
        rows.push(t.architecture(&arch));
    }
    let critical: Vec<String> = strings(field("criticalAreas"))?
        .iter()
        .map(|area| sanitize_project_value(area))
        .filter(|area| !area.is_empty())
        .collect();
    if !critical.is_empty() {
        rows.push(t.critical_areas(&critical.join(", ")));
    }
    let tests = text(field("testsForNewCode"));
    if let Some(row) = tests.as_deref().and_then(|policy| t.tests(policy)) {
        rows.push(row.to_owned());
    }
    if matches!(tests.as_deref(), Some("always" | "when-applicable")) {
        let excluded: Vec<String> = strings(field("testsExclude"))?
            .iter()
            .map(|entry| sanitize_project_value(entry))
            .filter(|entry| !entry.is_empty())
            .collect();
        if !excluded.is_empty() {
            rows.push(t.tests_exclude(&excluded.join(", ")));
        }
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let mut lines = vec![
        t.heading().to_owned(),
        String::new(),
        t.intro().to_owned(),
        String::new(),
    ];
    lines.extend(rows);
    lines.push(String::new());
    Ok(Some(lines.join("\n")))
}

/// `ownGateParts`: the workspace's own `qualityGate` commands, when they differ from the root's.
fn own_gate_parts(
    config: &JsValue,
    root: Option<&JsValue>,
) -> Option<(Option<String>, Option<String>)> {
    let own = get(config, "qualityGate").filter(|g| matches!(g, JsValue::Object(_)))?;
    let pick = |gate: &JsValue, key: &str| text(get(gate, key));
    let same = |key: &str| pick(own, key) == root.and_then(|r| pick(r, key));
    if same("fast") && same("full") {
        return None;
    }
    let clean = |value: Option<String>| {
        value
            .filter(|v| !v.is_empty())
            .map(|v| sanitize_project_value(&v))
            .filter(|v| !v.is_empty())
    };
    let fast = clean(pick(own, "fast"));
    let full = clean(pick(own, "full"));
    (fast.is_some() || full.is_some()).then_some((fast, full))
}

/// `buildContextoMonorepoBody` under `workspaceHarness: "full"`: at the root the workspace list,
/// inside a workspace (`is_workspace`) the current app and its siblings; `None` strips the block.
fn contexto_monorepo_body(
    config: &JsValue,
    mono: Option<&MonorepoContext>,
    is_workspace: bool,
    lang: Lang,
    scope: Option<WorkspaceHarness>,
) -> Option<String> {
    let entry = |name: &str, path: &str, preset: Option<&str>| {
        let preset = preset
            .filter(|p| !p.is_empty())
            .map(sanitize_project_value)
            .map_or_else(String::new, |p| format!(" ({p})"));
        format!(
            "- `{}` \u{2014} `{}`{preset}",
            sanitize_project_value(name),
            sanitize_project_value(path)
        )
    };
    if is_workspace {
        let mono = mono?;
        let tool = sanitize_project_value(mono.tool.as_deref().unwrap_or("pnpm"));
        let name = sanitize_project_value(&mono.current_name);
        let path = sanitize_project_value(&mono.current_path);
        let (heading, intro, siblings_lead, only, hint) =
            i18n::monorepo_workspace_block(lang, &name, &path, &tool);
        let mut lines = vec![heading, String::new(), intro, String::new()];
        if mono.siblings.is_empty() {
            lines.push(only.to_owned());
        } else {
            lines.push(siblings_lead.to_owned());
            for (name, path, preset) in &mono.siblings {
                lines.push(entry(name, path, preset.as_deref()));
            }
        }
        lines.push(String::new());
        lines.push(hint);
        match scope {
            // Spec 0018 R7: say the workspace inherits, or its harness reads as broken.
            Some(WorkspaceHarness::Minimal) => {
                lines.push(String::new());
                lines.push(i18n::monorepo_inherits_from_root(lang).to_owned());
            }
            // Spec 0043 R12: the workspace holds only its context file; its own gate is named.
            Some(WorkspaceHarness::Root) => {
                lines.push(String::new());
                lines.push(i18n::monorepo_lives_at_root(lang).to_owned());
                if let Some((fast, full)) = own_gate_parts(config, mono.root_quality_gate.as_ref())
                {
                    lines.push(i18n::monorepo_own_gate(
                        lang,
                        fast.as_deref(),
                        full.as_deref(),
                    ));
                }
            }
            Some(WorkspaceHarness::Full) | None => {}
        }
        lines.push(String::new());
        return Some(lines.join("\n"));
    }
    let workspaces = enabled_workspaces(config);
    if workspaces.is_empty() {
        return None;
    }
    let tool = sanitize_project_value(
        text(get(config, "monorepo").and_then(|m| get(m, "tool")))
            .as_deref()
            .unwrap_or("pnpm"),
    );
    let (heading, intro, lead) = i18n::monorepo_root_block(lang, &tool);
    let mut lines = vec![
        heading.to_owned(),
        String::new(),
        intro,
        String::new(),
        lead.to_owned(),
    ];
    for w in &workspaces {
        let preset = text(w.value.get("preset"));
        lines.push(entry(&w.name, &w.path, preset.as_deref()));
    }
    lines.push(String::new());
    Some(lines.join("\n"))
}

/// `enabledMonorepoWorkspaces(config).length > 0`.
#[must_use]
pub fn has_monorepo_workspaces(config: &JsValue) -> bool {
    let monorepo = get(config, "monorepo");
    truthy(monorepo.and_then(|m| get(m, "enabled")))
        && matches!(monorepo.and_then(|m| get(m, "workspaces")), Some(JsValue::Array(items)) if !items.is_empty())
}

/// `isRemovableNavoriFile(rel, id)` then `retireDecision`: a context file navori wrote and no
/// longer ships is deleted when only its blocks and scaffold are left, cut around the user's text
/// (an update the commit backs up) or, when the blocks do not pair, kept whole (#1610).
fn retire_context(
    view: &dyn RepoView,
    config: &JsValue,
    rel: String,
    id: &str,
    removals: &mut Vec<String>,
    pending: &mut Vec<PendingWrite>,
    warnings: &mut Vec<String>,
) {
    if !is_removable_navori_file(view, &rel, Some(id)) {
        return;
    }
    match retire_decision_of(view, &rel, config) {
        RetireDecision::Remove => removals.push(rel),
        RetireDecision::Keep => warnings.push(format!("kept {rel} \u{2014} modified file")),
        RetireDecision::Strip(content) => {
            warnings.push(stripped_warning(&rel));
            pending.push(strip_write(&rel, content));
        }
    }
}

fn core_meta() -> MarkerMeta {
    MarkerMeta {
        source: Some(CORE_SOURCE_ID.to_owned()),
        version: Some(STAMP_VERSION.to_owned()),
        ..MarkerMeta::default()
    }
}

/// Step 1 of `prepareClaudeEngine` for a root render.
///
/// # Errors
/// [`ClaudeMdDelegate`] for monorepo workspaces and wherever the TS throws.
pub fn plan_claude_md(
    view: &dyn RepoView,
    input_config: &JsValue,
    repo_root: &Path,
    options: &ClaudeMdOptions,
) -> Result<ClaudeMdPlan, ClaudeMdDelegate> {
    let config = effective_config(input_config);
    if options.workspaces == WorkspaceMode::Refuse && has_monorepo_workspaces(&config) {
        return Err(ClaudeMdDelegate);
    }
    let lang = Lang::resolve(text(get(&config, "language")).as_deref());
    let language = text(get(&config, "language")).unwrap_or_else(|| "es".to_owned());
    let ambient_floor = options.ambient_floor.as_deref();
    let trimmed = options
        .harness_scope
        .is_some_and(WorkspaceHarness::is_trimmed);

    let existing = read_if_exists(view, "CLAUDE.md")
        .map_err(|_| ClaudeMdDelegate)?
        .unwrap_or_default();
    let split = split_user_section(&existing, CommentStyle::Html);
    let plan_options = PlanOptions {
        engine: None,
        ..options.clone()
    };
    let mut plan = compute_render_plan(&split.managed, &config, repo_root, &plan_options)
        .map_err(|_| ClaudeMdDelegate)?;
    let mut pending = Vec::new();
    let mut skipped = Vec::new();
    let mut removals = Vec::new();
    let mut warnings = Vec::new();
    let mut inspected = 1;
    let mut observed: Vec<(String, String)> = plan
        .entries
        .iter()
        .filter(|entry| {
            !matches!(&entry.asset, PlanAsset::Core(asset) if asset.audience == Audience::Orchestrator)
                && entry.new_content.is_some()
        })
        .map(|entry| ("CLAUDE.md".to_owned(), entry.asset.id().to_owned()))
        .collect();

    // 1a-bis: blocks addressed to the orchestrator get their own context file.
    for entry in &plan.entries {
        let PlanAsset::Core(asset) = &entry.asset else {
            continue;
        };
        // `.claude/context/` is read by a hook that only runs from the repo root (0018 R2).
        if asset.audience != Audience::Orchestrator || trimmed {
            continue;
        }
        let dest = format!("{CONTEXT_DIR}/{}", context_file_name(asset.id));
        inspected += 1;
        let legacy = format!("{CONTEXT_DIR}/{}.md", asset.id);
        retire_context(
            view,
            &config,
            legacy,
            asset.id,
            &mut removals,
            &mut pending,
            &mut warnings,
        );
        if entry.new_content.is_none() {
            retire_context(
                view,
                &config,
                dest,
                asset.id,
                &mut removals,
                &mut pending,
                &mut warnings,
            );
            continue;
        }
        observed.push((dest.clone(), asset.id.to_owned()));
        let (path, _) = resolve_asset_path(asset, &language);
        let source = String::from_utf8(assets::core(&path).ok_or(ClaudeMdDelegate)?.to_vec())
            .map_err(|_| ClaudeMdDelegate)?;
        let current = read_if_exists(view, &dest).map_err(|_| ClaudeMdDelegate)?;
        let input = RenderManagedFileInput {
            asset: &source,
            style: CommentStyle::Html,
            existing: current.as_deref(),
            managed_id: asset.id,
            source: CORE_SOURCE_ID,
            version: STAMP_VERSION,
            config: &config,
            extra_vars: Default::default(),
            // `conditionOrchestration` as a transform for `orquestacion`: the render applies the
            // same (idempotent) resolution right after, so it is not repeated here.
            transform: None,
            engine: None,
            force_overwrite: false,
            ambient_floor,
        };
        let collected =
            collect_managed(view, &dest, &input, false, lang).map_err(|_| ClaudeMdDelegate)?;
        pending.extend(collected.write);
        skipped.extend(collected.skip);
    }
    // A native-only block (equality condition) that is gated off leaves no plan entry, so its
    // context file is retired here when consent or the mode went away.
    for asset in CORE_MANAGED_ASSETS.iter() {
        let native_only = asset.condition.is_some_and(|c| c.contains('='));
        if trimmed
            || !native_only
            || asset.audience != Audience::Orchestrator
            || plan.entries.iter().any(|e| e.asset.id() == asset.id)
        {
            continue;
        }
        for dest in [
            format!("{CONTEXT_DIR}/{}", context_file_name(asset.id)),
            format!("{CONTEXT_DIR}/{}.md", asset.id),
        ] {
            retire_context(
                view,
                &config,
                dest,
                asset.id,
                &mut removals,
                &mut pending,
                &mut warnings,
            );
        }
    }
    for (id, names) in RETIRED_CONTEXT_FILES {
        for name in names.iter().filter(|_| !trimmed) {
            let path = format!("{CONTEXT_DIR}/{name}");
            retire_context(
                view,
                &config,
                path,
                id,
                &mut removals,
                &mut pending,
                &mut warnings,
            );
        }
    }

    // 1b: the retired skills index leaves CLAUDE.md only when pristine.
    let mut content = plan.next.clone();
    match remove_managed_section_guarded(
        &content,
        SKILLS_INDEX_ID,
        CommentStyle::Html,
        STAMP_VERSION,
    ) {
        Err(_) => plan.entries.push(computed_entry(
            SKILLS_INDEX_ID,
            AssetStatus::Inject(InjectStatus::DowngradeSkipped),
        )),
        Ok(next) => content = next,
    }

    // 1b-bis: the agents index lives in its own context file.
    if let Some(body) = agents_index_body(&config, lang).filter(|_| !trimmed) {
        inspected += 1;
        let file = inject_managed_section(
            "",
            AGENTS_INDEX_ID,
            &body,
            &core_meta(),
            InjectOptions::default(),
        );
        let dest = format!("{CONTEXT_DIR}/{}", context_file_name(AGENTS_INDEX_ID));
        observed.push((dest.clone(), AGENTS_INDEX_ID.to_owned()));
        let legacy = format!("{CONTEXT_DIR}/{AGENTS_INDEX_ID}.md");
        retire_context(
            view,
            &config,
            legacy,
            AGENTS_INDEX_ID,
            &mut removals,
            &mut pending,
            &mut warnings,
        );
        let current = read_if_exists(view, &dest).map_err(|_| ClaudeMdDelegate)?;
        let status = match current.as_deref() {
            None => InjectStatus::Created,
            Some(current) if current == file.output => InjectStatus::Unchanged,
            Some(_) => InjectStatus::Updated,
        };
        if status != InjectStatus::Unchanged {
            pending.push(PendingWrite {
                rel_path: dest,
                content: file.output,
                status,
                chmod_exec: false,
            });
        }
        content = remove_managed_section(&content, AGENTS_INDEX_ID, CommentStyle::Html);
        plan.entries
            .push(computed_entry(AGENTS_INDEX_ID, AssetStatus::Inject(status)));
    } else {
        content = remove_managed_section(&content, AGENTS_INDEX_ID, CommentStyle::Html);
    }

    // 1c: project context rules.
    if let Some(body) = contexto_proyecto_body(&config, lang)? {
        observed.push(("CLAUDE.md".to_owned(), CONTEXTO_PROYECTO_ID.to_owned()));
        let result = inject_managed_section(
            &content,
            CONTEXTO_PROYECTO_ID,
            &body,
            &core_meta(),
            InjectOptions {
                force_overwrite: options.force_ids.contains(CONTEXTO_PROYECTO_ID),
                ambient_floor,
                ..InjectOptions::default()
            },
        );
        content = result.output;
        plan.entries.push(computed_entry(
            CONTEXTO_PROYECTO_ID,
            AssetStatus::Inject(result.status),
        ));
    } else {
        content = remove_managed_section(&content, CONTEXTO_PROYECTO_ID, CommentStyle::Html);
    }

    // 1c-bis: the monorepo map; stripped for a repo that is not one.
    if let Some(body) = contexto_monorepo_body(
        &config,
        options.monorepo_context.as_ref(),
        options.omit_root_only,
        lang,
        options.harness_scope,
    ) {
        observed.push(("CLAUDE.md".to_owned(), CONTEXTO_MONOREPO_ID.to_owned()));
        let result = inject_managed_section(
            &content,
            CONTEXTO_MONOREPO_ID,
            &body,
            &core_meta(),
            InjectOptions {
                force_overwrite: options.force_ids.contains(CONTEXTO_MONOREPO_ID),
                ambient_floor,
                ..InjectOptions::default()
            },
        );
        content = result.output;
        plan.entries.push(computed_entry(
            CONTEXTO_MONOREPO_ID,
            AssetStatus::Inject(result.status),
        ));
    } else {
        content = remove_managed_section(&content, CONTEXTO_MONOREPO_ID, CommentStyle::Html);
    }

    // 1d: canonical order.
    let order = canonical_managed_order(
        &config,
        repo_root,
        options.omit_root_only,
        &CLAUDE_COMPUTED_BLOCK_IDS,
    )
    .map_err(|_| ClaudeMdDelegate)?;
    let order: Vec<&str> = order.iter().map(String::as_str).collect();
    let reorder = reorder_managed_blocks(&content, &order, CommentStyle::Html);
    content = reorder.output;
    if reorder.blocked_by_interleaving {
        warnings.push(i18n::managed_blocks_out_of_order(lang).to_owned());
    }

    // 1e: the user zone goes back after the managed region.
    if split.user_body.is_some() || split.had_markers || existing.is_empty() {
        content = emit_user_section(&content, split.user_body.as_deref(), lang);
    } else if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    if content != existing {
        pending.push(PendingWrite {
            rel_path: "CLAUDE.md".to_owned(),
            status: if existing.is_empty() {
                InjectStatus::Created
            } else {
                InjectStatus::Updated
            },
            content,
            chmod_exec: false,
        });
    }
    Ok(ClaudeMdPlan {
        plan,
        pending,
        skipped,
        removals,
        warnings,
        inspected,
        observed,
    })
}

fn computed_entry(id: &str, status: AssetStatus) -> crate::render::block_plan::PlanEntry {
    crate::render::block_plan::PlanEntry {
        asset: PlanAsset::Computed { id: id.to_owned() },
        source: "core".to_owned(),
        status,
        details: None,
        new_content: None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::render::collect::RepoView;
    use crate::render::plan::CORE_MANAGED_ASSETS;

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

        fn list_dir(&self, _rel: &str) -> Option<Vec<String>> {
            None
        }

        fn symlink(&self, _rel: &str) -> Option<bool> {
            Some(false)
        }
    }

    /// A context file whose `id` block carries `version` (or none).
    fn managed(id: &str, version: Option<&str>) -> String {
        let version = version.map_or_else(String::new, |v| format!(" version=\"{v}\""));
        format!(
            "<!-- navori:managed id=\"{id}\" source=\"@navori/core\"{version} -->\nbody\n<!-- /navori:managed id=\"{id}\" -->\n"
        )
    }

    fn plan_for(files: &[(&str, String)]) -> ClaudeMdPlan {
        plan_with(
            r#"{"name":"demo","preset":"custom","engines":["claude"]}"#,
            files,
        )
    }

    fn plan_with(config: &str, files: &[(&str, String)]) -> ClaudeMdPlan {
        let view = Files(
            files
                .iter()
                .map(|(rel, content)| ((*rel).to_owned(), content.clone()))
                .collect(),
        );
        let config = crate::js_json::parse(config).unwrap_or(JsValue::Null);
        plan_claude_md(
            &view,
            &config,
            &PathBuf::from("/nonexistent-repo"),
            &PlanOptions::default(),
        )
        .unwrap_or_else(|_| panic!("plan_claude_md delegated"))
    }

    const PATHS: [&str; 2] = [
        ".claude/context/40-cierre-sesion.md",
        ".claude/context/cierre-sesion.md",
    ];

    const AUTONOMIA_FILE: &str = ".claude/context/90-autonomia.md";
    const ROUTINE: &str =
        r#"{"name":"demo","preset":"custom","engines":["claude"],"autonomy":{"mode":"routine"}}"#;
    const ORCHESTRATED: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn autonomia_context_file_is_retired_when_the_mode_drops() {
        let file = (AUTONOMIA_FILE, managed("autonomia", Some(STAMP_VERSION)));
        let down = plan_with(ROUTINE, std::slice::from_ref(&file));
        assert!(down.removals.iter().any(|r| r == AUTONOMIA_FILE));
        let keyless = plan_with(
            r#"{"name":"demo","preset":"custom","engines":["claude"]}"#,
            &[file],
        );
        assert!(keyless.removals.iter().any(|r| r == AUTONOMIA_FILE));
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn autonomia_context_file_with_the_users_text_is_cut_around_and_reported() {
        let edited = format!("{}# mine\n", managed("autonomia", Some(STAMP_VERSION)));
        let plan = plan_with(ROUTINE, &[(AUTONOMIA_FILE, edited)]);
        assert!(!plan.removals.iter().any(|r| r == AUTONOMIA_FILE));
        let strip = plan.pending.iter().find(|w| w.rel_path == AUTONOMIA_FILE);
        assert_eq!(strip.map(|w| w.content.as_str()), Some("# mine\n"));
        assert!(
            plan.warnings
                .iter()
                .any(|w| w == &stripped_warning(AUTONOMIA_FILE))
        );
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn autonomia_context_file_is_kept_while_orchestrated() {
        let file = (AUTONOMIA_FILE, managed("autonomia", Some(STAMP_VERSION)));
        let plan = plan_with(ORCHESTRATED, &[file]);
        assert!(!plan.removals.iter().any(|r| r == AUTONOMIA_FILE));
    }

    #[test]
    fn plan_has_no_cierre_sesion_asset() {
        assert!(!CORE_MANAGED_ASSETS.iter().any(|a| a.id == "cierre-sesion"));
        let plan = plan_for(&[]);
        assert!(
            plan.plan
                .entries
                .iter()
                .all(|e| e.asset.id() != "cierre-sesion")
        );
        assert!(
            plan.pending
                .iter()
                .all(|w| !w.rel_path.contains("cierre-sesion"))
        );
    }

    #[test]
    fn pristine_cierre_sesion_context_files_are_retired() {
        for old in ["0.0.1", STAMP_VERSION] {
            let files: Vec<(&str, String)> = PATHS
                .iter()
                .map(|p| (*p, managed("cierre-sesion", Some(old))))
                .collect();
            let plan = plan_for(&files);
            for path in PATHS {
                assert!(plan.removals.iter().any(|r| r == path), "{path} @ {old}");
            }
        }
    }

    // Divergence: retire-strip-user-text
    /// #1610: the user's line next to the retired block is cut around, not deleted.
    #[test]
    fn cierre_sesion_context_file_with_a_user_line_is_stripped() {
        let files: Vec<(&str, String)> = PATHS
            .iter()
            .map(|p| {
                (
                    *p,
                    format!("{}# mine\n", managed("cierre-sesion", Some("0.0.1"))),
                )
            })
            .collect();
        let plan = plan_for(&files);
        for path in PATHS {
            assert!(!plan.removals.iter().any(|r| r == path), "{path}");
            let strip = plan.pending.iter().find(|w| w.rel_path == path);
            assert_eq!(
                strip.map(|w| w.content.as_str()),
                Some("# mine\n"),
                "{path}"
            );
            assert!(
                plan.warnings.iter().any(|w| w == &stripped_warning(path)),
                "{path}: {:?}",
                plan.warnings
            );
        }
    }

    /// An open block cannot be cut safely: the file stays whole with a `kept` note.
    #[test]
    fn cierre_sesion_context_file_with_an_open_block_is_kept_and_reported() {
        let open = "<!-- navori:managed id=\"cierre-sesion\" source=\"@navori/core\" version=\"0.0.1\" -->\nbody\n";
        let plan = plan_for(&[(PATHS[0], open.to_owned())]);
        assert!(plan.removals.is_empty());
        assert!(plan.pending.iter().all(|w| w.rel_path != PATHS[0]));
        assert!(
            plan.warnings
                .iter()
                .any(|w| w == &format!("kept {} \u{2014} modified file", PATHS[0])),
            "{:?}",
            plan.warnings
        );
    }

    #[test]
    fn newer_or_markerless_cierre_sesion_files_are_kept() {
        let cases = [
            managed("cierre-sesion", Some("999.0.0")),
            "# notas propias\n".to_owned(),
            managed("cierre-sesion", None),
            managed("otro-id", Some("0.0.1")),
        ];
        for content in cases {
            let files: Vec<(&str, String)> = PATHS.iter().map(|p| (*p, content.clone())).collect();
            let plan = plan_for(&files);
            for path in PATHS {
                assert!(
                    !plan.removals.iter().any(|r| r == path),
                    "{path} must be kept: {content}"
                );
            }
        }
    }
}
