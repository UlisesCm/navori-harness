//! The workspace-skill scope of the Codex engine (spec 0043, `engines/codex/index.ts`): what the
//! root hands a workspace and what a workspace under `root` keeps.
//!
//! * the units a scan may judge against their fresh bytes (`CodexUnit`): a workspace's own copies
//!   of what the root provides, and the root dirs a previous hoist may have left;
//! * the skills the root writes on behalf of the workspaces (`createHoistAdapter`);
//! * the three files a workspace under `root` no longer writes, with the bytes navori would have
//!   written (`config.toml`, `orchestrator.md`, `rules/navori.rules`).

use std::collections::BTreeSet;

use crate::STAMP_VERSION;
use crate::config::effective_config;
use crate::js_json::JsValue;
use crate::markers::{CommentStyle, InjectOptions, MarkerMeta, inject_managed_section};
use crate::render::assets;
use crate::render::codex_agents::CodexDelegate;
use crate::render::codex_agents_md::adapt_orchestrator_playbook;
use crate::render::codex_engine::{CODEX_CONFIG_HEADER, CODEX_RULES_HEADER};
use crate::render::codex_skills::{
    HoistPlacement, collect_hoisted_codex_skill, compose_fresh_codex_skill, normalize_codex_skill,
};
use crate::render::collect::RepoView;
use crate::render::context::Lang;
use crate::render::harness_plan::PlannedUnit;
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::plan::CORE_SOURCE_ID;
use crate::render::plugins::LoadedPlugin;
use crate::render::workspace_skills::{
    HoistTransform, HoistUnit, RootHoist, WorkspaceHarness, WorkspaceSkillsOption,
};

/// The options of `prepareCodexEngine` that decide the workspace-skill scope.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodexScope<'a> {
    /// `harnessScope`: only `root` trims a Codex workspace (`minimal` and `full` leave it be).
    pub harness_scope: Option<WorkspaceHarness>,
    /// `workspaceSkills`: the skills the root provides, and whether this render may delete the
    /// workspace's copies (`prune: false` is `sync`).
    pub workspace_skills: Option<&'a WorkspaceSkillsOption>,
    /// `rootHoist`, passed by the ROOT render only.
    pub root_hoist: Option<&'a RootHoist>,
}

impl CodexScope<'_> {
    /// `rootScope`: a workspace under `workspaceHarness: "root"` (spec 0043 R8).
    #[must_use]
    pub fn root_scope(&self, is_workspace: bool) -> bool {
        is_workspace && self.harness_scope == Some(WorkspaceHarness::Root)
    }

    /// `options.workspaceSkills?.prune ?? true`.
    #[must_use]
    pub fn prune(&self) -> bool {
        self.workspace_skills.is_none_or(|skills| skills.prune)
    }

    /// `options.workspaceSkills?.omitted`: the planned skills this workspace does not write.
    #[must_use]
    pub fn omitted(&self) -> BTreeSet<String> {
        self.workspace_skills
            .map(|skills| skills.omitted.clone())
            .unwrap_or_default()
    }

    /// `rootHoist.skills`: what the root writes for the workspaces.
    #[must_use]
    pub fn hoists(&self) -> &[HoistUnit] {
        self.root_hoist.map_or(&[], |hoist| hoist.skills.as_slice())
    }

    /// `rootHoist.pruneCandidates`: the root dirs a previous hoist may have left.
    #[must_use]
    pub fn candidates(&self) -> &[HoistUnit] {
        self.root_hoist
            .map_or(&[], |hoist| hoist.prune_candidates.as_slice())
    }
}

/// `CodexUnit`: a skill a scan may judge against its fresh bytes: the planned skill, the config it
/// renders with and, for a hoisted one, its `slug-id` rewrite.
#[derive(Debug)]
pub struct CodexUnit {
    /// The planned skill.
    pub skill: PlannedUnit,
    /// The effective config it renders with.
    pub config: JsValue,
    rewrite: Option<HoistTransform>,
}

impl CodexUnit {
    fn with_rewrite<T>(&self, run: impl FnOnce(Option<&dyn Fn(&str) -> String>) -> T) -> T {
        let apply = |text: &str| {
            self.rewrite
                .as_ref()
                .map_or_else(|| text.to_owned(), |rewrite| rewrite.apply(text))
        };
        run(self
            .rewrite
            .as_ref()
            .map(|_| &apply as &dyn Fn(&str) -> String))
    }

    /// `composeFreshCodexSkill(unit.skill, unit.config, plugins, unit.hoist)`.
    #[must_use]
    pub fn fresh(&self, plugins: &[LoadedPlugin], floor: Option<&str>) -> Option<String> {
        self.with_rewrite(|hoist| {
            compose_fresh_codex_skill(&self.skill, &self.config, plugins, floor, hoist)
        })
    }

    /// `normalizeCodexSkill(onDisk, unit.skill, unit.config, plugins, unit.hoist)`; the copy as it
    /// is where the TS throws.
    #[must_use]
    pub fn normalize(
        &self,
        on_disk: &str,
        plugins: &[LoadedPlugin],
        floor: Option<&str>,
    ) -> String {
        self.with_rewrite(|hoist| {
            normalize_codex_skill(on_disk, &self.skill, &self.config, plugins, floor, hoist)
        })
        .unwrap_or_else(|| on_disk.to_owned())
    }

    /// True once a rewrite cut a surrogate pair in two, which the port does not model.
    #[must_use]
    pub fn delegated(&self) -> bool {
        self.rewrite.as_ref().is_some_and(HoistTransform::delegated)
    }
}

/// The `units` of `prepareCodexEngine` (`codex/index.ts:425-438`): under `root` every skill of the
/// full plan (the workspace's own copies of what it omits), and the root's prune candidates under
/// their `slug-id` rewrite. A candidate replaces a unit of the same id.
#[must_use]
pub fn build_units(
    root_scope: bool,
    full_skills: &[PlannedUnit],
    config: &JsValue,
    scope: &CodexScope<'_>,
) -> Vec<CodexUnit> {
    let mut units: Vec<CodexUnit> = Vec::new();
    if root_scope {
        units.extend(full_skills.iter().map(|skill| CodexUnit {
            skill: skill.clone(),
            config: config.clone(),
            rewrite: None,
        }));
    }
    for candidate in scope.candidates() {
        let unit = CodexUnit {
            skill: candidate.unit.clone(),
            config: effective_config(&candidate.config),
            rewrite: HoistTransform::new(&candidate.id, candidate.workspace_name.as_deref()),
        };
        match units.iter_mut().find(|u| u.skill.id == candidate.id) {
            Some(slot) => *slot = unit,
            None => units.push(unit),
        }
    }
    units
}

/// What `createHoistAdapter` places for every hoisted skill, in decision order: each skill under
/// its final name with its workspace's config, and its sidecar when it is manual-only.
///
/// # Errors
/// [`CodexDelegate`] where the TS throws, or a hoist's rewrite cuts a surrogate pair.
pub fn hoist_placements(
    view: &dyn RepoView,
    scope: &CodexScope<'_>,
    floor: Option<&str>,
    lang: Lang,
) -> Result<Vec<HoistPlacement>, CodexDelegate> {
    let mut out = Vec::new();
    for hoist in scope.hoists() {
        let config = effective_config(&hoist.config);
        let placements =
            HoistTransform::scoped(&hoist.id, hoist.workspace_name.as_deref(), |rewrite| {
                collect_hoisted_codex_skill(view, &hoist.unit, &config, rewrite, floor, lang)
            })
            .ok_or(CodexDelegate)??;
        out.extend(placements);
    }
    Ok(out)
}

/// The bytes navori writes for the three files a workspace under `root` no longer holds, which
/// the root-only scans compare a copy against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootFresh {
    /// `freshBody(configTomlRequest(""))`.
    pub config_toml: String,
    /// `freshRender(orchestratorRequest(ctx), config)`.
    pub orchestrator: String,
    /// `freshBody(rulesRequest(""))`.
    pub rules: String,
}

/// `freshBody`: a body-type file as navori writes it the first time, around an empty block.
fn fresh_body(header: &str, managed_id: &str, floor: Option<&str>) -> String {
    let meta = MarkerMeta {
        source: Some(CORE_SOURCE_ID.to_owned()),
        version: Some(STAMP_VERSION.to_owned()),
        ..MarkerMeta::default()
    };
    inject_managed_section(
        header,
        managed_id,
        "",
        &meta,
        InjectOptions {
            shell: true,
            ambient_floor: floor,
            ..InjectOptions::default()
        },
    )
    .output
}

/// The expected bytes of the root-only scans (`codex/index.ts:1122-1141`).
///
/// # Errors
/// [`CodexDelegate`] where the TS throws.
pub fn root_fresh(config: &JsValue, floor: Option<&str>) -> Result<RootFresh, CodexDelegate> {
    let raw = assets::core("core-assets/agents/orchestrator.md")
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .ok_or(CodexDelegate)?;
    let transform = |text: &str| adapt_orchestrator_playbook(text);
    let orchestrator = render_managed_file(&RenderManagedFileInput {
        asset: raw,
        style: CommentStyle::Html,
        existing: None,
        managed_id: "orchestrator-codex-base",
        source: CORE_SOURCE_ID,
        version: STAMP_VERSION,
        config,
        extra_vars: std::collections::BTreeMap::new(),
        transform: Some(&transform),
        engine: Some("codex"),
        force_overwrite: false,
        ambient_floor: floor,
    })
    .map_err(|_| CodexDelegate)?
    .content;
    Ok(RootFresh {
        config_toml: fresh_body(CODEX_CONFIG_HEADER, "codex-config-base", floor),
        orchestrator,
        rules: fresh_body(CODEX_RULES_HEADER, "codex-rules-base", floor),
    })
}

/// What the orphan scans need of the workspace-skill scope (`CodexScope` of `createCodexAdapter`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CodexScanScope<'a> {
    /// A workspace under `root`: skills go as `removed-trimmed` and three more files are scanned.
    pub root: bool,
    /// Skills the root writes on a workspace's behalf, desired at the root under their final name.
    pub hoisted: &'a [HoistUnit],
    /// Units a scan may judge against their fresh bytes instead of by marker alone.
    pub units: &'a [CodexUnit],
    /// The run-wide floor the fresh bytes carry.
    pub floor: Option<&'a str>,
    /// The expected bytes of the root-only scans; set with `root`.
    pub root_fresh: Option<&'a RootFresh>,
    /// The `project.localSkills` ids whose pointer is desired (`emit` and `foreign`); empty under
    /// `root`.
    pub local: &'a [String],
    /// The `emit` ids whose source is manual-only: their `agents/openai.yaml` is desired.
    pub local_manual: &'a [String],
    /// This render left `.codex/config.toml` alone (a skip): the retired-asset policy reads it
    /// for a call to a retired script.
    pub config_toml_skipped: bool,
}

impl CodexScanScope<'_> {
    /// `skillUnitAt`: the unit of the skill dir `id`.
    #[must_use]
    pub fn unit_at(&self, id: &str) -> Option<&CodexUnit> {
        self.units.iter().find(|unit| unit.skill.id == id)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::render::codex_engine::{
        CodexEngineInput, CodexEnginePlan, codex_observed_scoped, plan_codex_engine_scoped,
    };
    use crate::render::codex_skills::plan_codex_skills;
    use crate::render::collect::DiskView;
    use crate::render::native_hooks::embedded_native_hooks;

    /// A scratch monorepo: `<root>/apps/api` is the workspace.
    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("navori-0078-f2-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("apps/api")).expect("repo dir");
            Self(root)
        }

        fn cwd(&self, workspace: bool) -> PathBuf {
            if workspace {
                self.0.join("apps/api")
            } else {
                self.0.clone()
            }
        }

        fn write(&self, base: &Path, rel: &str, content: &str) {
            let path = base.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(path, content).expect("write");
        }

        fn exists(&self, base: &Path, rel: &str) -> bool {
            base.join(rel).exists()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn config() -> JsValue {
        crate::js_json::parse(
            r#"{"name":"demo","preset":"custom","engines":["codex"],"harnessVersion":"0.0.0"}"#,
        )
        .unwrap_or(JsValue::Null)
    }

    fn plan(repo: &Repo, workspace: bool, scope: CodexScope<'_>) -> CodexEnginePlan {
        let config = config();
        let manifest = embedded_native_hooks();
        let cwd = repo.cwd(workspace);
        let view = DiskView(&cwd);
        let input = CodexEngineInput {
            config: &config,
            repo_root: &repo.0,
            cwd: &cwd,
            is_workspace: workspace,
            ambient_floor: None,
            native_manifest: &manifest,
            catalog: None,
        };
        plan_codex_engine_scoped(&view, &input, scope, "").expect("plans")
    }

    fn apply(repo: &Repo, base: &Path, plan: &CodexEnginePlan) {
        for write in &plan.pending {
            repo.write(base, &write.rel_path, &write.content);
        }
    }

    /// A hoist `<id>` of the first core skill, as the workspace `api` hands it up.
    fn hoist_unit(id: &str, workspace_name: Option<&str>) -> HoistUnit {
        let config = config();
        let mut unit = plan_codex_skills(&config, Path::new("/repo"))
            .expect("plans skills")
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

    /// What a render writes for `hoist` under the root: the bytes a pristine leftover has.
    fn fresh(hoist: &HoistUnit) -> String {
        HoistTransform::scoped(&hoist.id, hoist.workspace_name.as_deref(), |rewrite| {
            compose_fresh_codex_skill(
                &hoist.unit,
                &effective_config(&hoist.config),
                &[],
                None,
                rewrite,
            )
        })
        .expect("no surrogate cut")
        .expect("fresh bytes")
    }

    fn hoisting(skills: Vec<HoistUnit>, prune_candidates: Vec<HoistUnit>) -> RootHoist {
        RootHoist {
            skills,
            prune_candidates,
        }
    }

    fn root_scope(options: &WorkspaceSkillsOption) -> CodexScope<'_> {
        CodexScope {
            harness_scope: Some(WorkspaceHarness::Root),
            workspace_skills: Some(options),
            root_hoist: None,
        }
    }

    #[test]
    fn a_hoist_is_written_under_its_final_name_after_the_main_plan() {
        let repo = Repo::new("hoist");
        let hoist = hoist_unit("api-locate", Some("api"));
        let rooted = hoisting(vec![hoist], Vec::new());
        let scope = CodexScope {
            root_hoist: Some(&rooted),
            ..CodexScope::default()
        };
        let planned = plan(&repo, false, scope);
        let dest = ".agents/skills/api-locate/SKILL.md";
        let at = |path: &str| planned.pending.iter().position(|w| w.rel_path == path);
        let write = &planned.pending[at(dest).expect("the hoist is pending")];
        assert!(write.content.contains("name: api-locate"));
        assert!(write.content.contains("description: [api] "));
        assert!(at(dest) > at(".codex/config.toml"));
        // The destination joins the shared inventory the other engines' guards read.
        let config = config();
        let manifest = embedded_native_hooks();
        let view = DiskView(&repo.0);
        let input = CodexEngineInput {
            config: &config,
            repo_root: &repo.0,
            cwd: &repo.0,
            is_workspace: false,
            ambient_floor: None,
            native_manifest: &manifest,
            catalog: None,
        };
        let observed = codex_observed_scoped(&view, &input, scope).expect("observes");
        assert!(
            observed
                .iter()
                .any(|(rel, id)| rel == dest && id == "api-locate")
        );
        // Without the hoist neither the write nor the observation exists.
        let plain = plan(&repo, false, CodexScope::default());
        assert!(plain.pending.iter().all(|w| w.rel_path != dest));
    }

    #[test]
    fn a_pristine_leftover_is_removed_a_touched_one_and_a_foreign_one_are_kept() {
        let candidate = hoist_unit("api-locate", Some("api"));
        let dest = ".agents/skills/api-locate/SKILL.md";
        let rooted = hoisting(Vec::new(), vec![candidate.clone()]);
        let scope = CodexScope {
            root_hoist: Some(&rooted),
            ..CodexScope::default()
        };

        let pristine = Repo::new("leftover-pristine");
        pristine.write(&pristine.0, dest, &fresh(&candidate));
        let pruned = plan(&pristine, false, scope);
        assert_eq!(
            pruned
                .removals
                .iter()
                .map(|r| (r.rel_path.as_str(), r.recursive))
                .collect::<Vec<_>>(),
            [(".agents/skills/api-locate", true)]
        );
        // Not a trimmed workspace copy: the root's leftover is `removed-condition-false`.
        assert!(pruned.trimmed_removed.is_empty());

        let touched = Repo::new("leftover-touched");
        touched.write(
            &touched.0,
            dest,
            &format!("{}\nmy own notes\n", fresh(&candidate)),
        );
        let kept = plan(&touched, false, scope);
        assert!(kept.removals.is_empty());
        assert_eq!(kept.kept_warnings.len(), 1);
        assert!(kept.kept_warnings[0].contains(dest));

        // Without the unit the same file is judged by its marker alone (the TS keeps it too, as a
        // modified copy does not verify its hash).
        let foreign = Repo::new("leftover-foreign");
        foreign.write(&foreign.0, dest, "# my own skill\n");
        let silent = plan(&foreign, false, scope);
        assert!(silent.removals.is_empty());
        assert_eq!(silent.kept_warnings.len(), 1);
    }

    #[test]
    fn a_candidate_the_root_hoists_this_run_is_desired_not_pruned() {
        let hoist = hoist_unit("api-locate", Some("api"));
        let dest = ".agents/skills/api-locate/SKILL.md";
        let repo = Repo::new("leftover-wanted");
        repo.write(&repo.0, dest, &fresh(&hoist));
        let rooted = hoisting(vec![hoist.clone()], vec![hoist]);
        let scope = CodexScope {
            root_hoist: Some(&rooted),
            ..CodexScope::default()
        };
        let planned = plan(&repo, false, scope);
        assert!(planned.removals.is_empty());
        assert!(planned.kept_warnings.is_empty());
    }

    /// A workspace rendered whole (`full`), written to disk.
    fn rendered_workspace(name: &str) -> (Repo, String) {
        let repo = Repo::new(name);
        let cwd = repo.cwd(true);
        let whole = plan(&repo, true, CodexScope::default());
        apply(&repo, &cwd, &whole);
        let skill = plan_codex_skills(&config(), &repo.0)
            .expect("plans skills")
            .skills
            .into_iter()
            .next()
            .expect("a core skill")
            .id;
        assert!(repo.exists(&cwd, &format!(".agents/skills/{skill}/SKILL.md")));
        (repo, skill)
    }

    #[test]
    fn a_workspace_under_root_keeps_its_agents_file_and_trims_the_rest() {
        let (repo, skill) = rendered_workspace("trim");
        let cwd = repo.cwd(true);
        // The user's own key sits outside navori's block of `config.toml`.
        let config_path = cwd.join(".codex/config.toml");
        let text = std::fs::read_to_string(&config_path).expect("config.toml");
        std::fs::write(&config_path, format!("{text}model = \"mine\"\n")).expect("edit");
        let options = WorkspaceSkillsOption {
            omitted: BTreeSet::from([skill.clone()]),
            prune: true,
        };
        let planned = plan(&repo, true, root_scope(&options));

        // Only `AGENTS.md` is written; nothing else is planned.
        assert!(planned.pending.iter().all(|w| w.rel_path == "AGENTS.md"));
        let removed: Vec<&str> = planned
            .removals
            .iter()
            .map(|r| r.rel_path.as_str())
            .collect();
        let dir = format!(".agents/skills/{skill}");
        assert!(removed.iter().any(|p| *p == dir || p.starts_with(&dir)));
        // The skill copy the root provides is a trimmed copy, the rest is not.
        assert!(planned.trimmed_removed.iter().any(|p| p.starts_with(&dir)));
        assert!(
            !planned
                .trimmed_removed
                .iter()
                .any(|p| p.starts_with(".codex"))
        );
        assert!(removed.contains(&".codex/orchestrator.md"));
        assert!(removed.contains(&".codex/rules/navori.rules"));
        // A `config.toml` with the user's own keys stays, and is reported.
        assert!(!removed.contains(&".codex/config.toml"));
        assert!(
            planned
                .kept_warnings
                .iter()
                .any(|w| w.contains(".codex/config.toml"))
        );
    }

    #[test]
    fn prune_false_under_root_runs_no_scan_at_all() {
        let (repo, skill) = rendered_workspace("no-prune");
        let cwd = repo.cwd(true);
        let config_path = cwd.join(".codex/config.toml");
        let text = std::fs::read_to_string(&config_path).expect("config.toml");
        std::fs::write(&config_path, format!("{text}model = \"mine\"\n")).expect("edit");
        let options = WorkspaceSkillsOption {
            omitted: BTreeSet::from([skill]),
            prune: false,
        };
        let planned = plan(&repo, true, root_scope(&options));
        // `sync` stops writing but deletes, cuts and reports nothing (`codex/index.ts:451`).
        assert!(planned.removals.is_empty());
        assert!(planned.trimmed_removed.is_empty());
        assert!(planned.kept_warnings.is_empty());
        assert!(planned.pending.iter().all(|w| w.rel_path == "AGENTS.md"));
    }

    #[test]
    fn minimal_and_full_leave_a_codex_workspace_untouched() {
        let (repo, _) = rendered_workspace("minimal");
        for harness in [WorkspaceHarness::Minimal, WorkspaceHarness::Full] {
            let scope = CodexScope {
                harness_scope: Some(harness),
                ..CodexScope::default()
            };
            let planned = plan(&repo, true, scope);
            assert!(planned.removals.is_empty());
            assert!(planned.pending.is_empty());
        }
    }
}
