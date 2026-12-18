//! `navori render` over a root (spec 0058 E3 M6 and M8, D23; spec 0059 T19, D36): `runRenderCore`
//! and the two outputs of `renderCommand.run`, the human report and `--json`.
//!
//! The pipeline follows `runRenderCore` and `prepareRenderTarget`: every engine is planned
//! before anything is written, then the Claude plan commits, then each other engine (`codex` and
//! the prose engines `agents-md`, `cursor`, `copilot`, in config order) commits, then the root
//! `.gitignore`, the nested `.claude`, `.codex` and `.navori` ones, `.prettierignore` and the
//! orphaned engine outputs scan. Every engine shares one owned-path inventory, which
//! `guard-destructive` embeds. With [`Apply`] each step commits through the `Fs` layer (one
//! backup each) before the next one reads the disk, as the TS does; then `harnessVersion` is
//! recorded when something was really written. Pi, workspaces and `--prune` are outside the
//! native subset (Q8): they delegate, so their report sections are always empty here.
//!
//! The core provenance is `(embedded)`: Rust reads no `core-assets` directory, so it never names
//! one (Q11). The oracle masks the TS side of that line and of the three `--json` keys.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::contain::{self, Kind};

use jiff::Zoned;

use crate::backup::{BackupStore, MAX_TOTAL_BYTES, RETENTION_DAYS, purge_old_backups};
use crate::commit::{CommitError, CommitInput, commit_writes};
use crate::config::{Config, HarnessRecord, effective_config, record_harness_version};
use crate::fs::{Fs, FsError, Syscall, node_message, write_file_atomic};
use crate::i18n;
use crate::js_json::{JsObject, JsValue};
use crate::markers::{InjectStatus, tidy_removal_active};
use crate::render::block_plan::PlanOptions;
use crate::render::claude::{ClaudeEnginePlan, plan_claude_engine, plan_claude_skills};
use crate::render::claude_skill::compose_fresh_claude_skill;
use crate::render::codex_catalog::default_codex_catalog_path;
use crate::render::codex_engine::{
    CodexEngineInput, CodexEnginePlan, MIN_CODEX_VERSION, codex_observed_scoped,
    plan_codex_engine_scoped,
};
use crate::render::codex_hooks::resolve_codex_hooks;
use crate::render::codex_root_scope::CodexScope;
use crate::render::codex_skills::{compose_fresh_codex_skill, plan_codex_skills};
use crate::render::codex_trust::{default_codex_home_config_path, read_codex_trust_state};
use crate::render::collect::{DiskView, PendingWrite, RepoView, SkippedFile};
use crate::render::context::Lang;
use crate::render::doc_budget::{DocBudget, measure_doc_budget};
use crate::render::harness_plan::{
    CORE_SKILLS, PlannedUnit, WORKFLOW_SKILLS, resolve_harness_plan,
};
use crate::render::ignore_files::{
    IgnoreFile, plan_gitattributes, plan_gitignore, plan_prettierignore,
    scan_orphaned_engine_outputs,
};
use crate::render::local_skill_pointer::{config_local_skill_ids, local_skill_source_rel};
use crate::render::monorepo::{
    MonorepoContext, Workspace, WorkspaceMode, build_monorepo_context,
    effective_config_for_workspace, enabled_workspaces, workspace_harness,
};
use crate::render::native_hooks::embedded_native_hooks;
use crate::render::nested_gitignore::{
    EPHEMERAL_HARNESS_PATHS, NESTED_GITIGNORE_DIRS, plan_nested_gitignore,
};
use crate::render::pi_engine::{
    PiEngineInput, PiEnginePlan, pi_observed, pi_seal, pi_symlinked_parent, plan_pi_engine,
};
use crate::render::plugins::{LoadedPlugin, load_enabled_plugins};
use crate::render::presets::{AssetRoot, load_preset};
use crate::render::prose::{
    AGENTS_MD, ProseOptions, ProsePlan, plan_agents_md_engine, plan_prose_file, prose_spec,
};
use crate::render::prune::{PrunePlan, plan_prune, remove_empty_dirs};
use crate::render::removable::KeepReason;
use crate::render::report::{
    Clack, claude_md_section, downgrades_section, engine_files_section, lang_fallback_section,
    status_symbol, unchanged_engine_files, written,
};
use crate::render::retirements::{PendingRemoval, RetiredAssetContext, retired_asset_keep_reason};
use crate::render::trimmed::{
    empty_dirs_to_sweep, is_trimmed_harness, plan_trimmed_workspace, present_trimmed_paths,
};
use crate::render::workspace_skills::{
    DecideInput, DecisionRoot, DecisionWorkspace, HoistUnit, HoistedSkill, PlannedSkill, RootHoist,
    SkillEngine, SkillKind, WorkspaceHarness, WorkspaceSkillDecision, WorkspaceSkillsOption, WsRef,
    decide_workspace_skills, disk_root_authorship, disk_root_has,
};

/// What Rust prints where the TS names the `core-assets` root it read.
pub const EMBEDDED_CORE: &str = "(embedded)";

/// Some step delegates: the invocation goes to the TS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderDelegate;

/// Why a render stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// A step delegates. With [`Apply`], only possible before the first commit.
    Delegate,
    /// A commit failed: the TS throws this out of the command.
    Commit(CommitError),
    /// Recording `harnessVersion` failed to write.
    Record(FsError),
    /// The TS throws an `Error` with this message (a prepared apply went stale).
    Thrown(String),
}

impl RenderError {
    /// The message the TS prints for it; empty for [`RenderError::Delegate`].
    #[must_use]
    pub fn message(self) -> String {
        match self {
            Self::Delegate => String::new(),
            Self::Commit(CommitError::Backup(e)) | Self::Record(e) => e.message,
            Self::Commit(CommitError::Write { message, .. }) | Self::Thrown(message) => message,
        }
    }
}

/// What a real (`--apply`) render writes through.
pub struct Apply<'a> {
    /// The repository's filesystem: writes and removals, scoped to the repository.
    pub(crate) repo: &'a mut dyn Fs,
    /// The backup store's filesystem: snapshots and the purge, scoped to the store.
    pub(crate) store: &'a mut dyn Fs,
    /// The backup store of this process.
    pub(crate) backups: &'a mut BackupStore,
    /// The current time, for backup names and the purge.
    pub(crate) now: &'a Zoned,
}

impl<'a> Apply<'a> {
    /// What a real render writes through: `repo` for the repository, `store` for its backups.
    /// Keeping the two apart means a repo write can never land in the store and the reverse.
    pub fn new(
        repo: &'a mut dyn Fs,
        store: &'a mut dyn Fs,
        backups: &'a mut BackupStore,
        now: &'a Zoned,
    ) -> Self {
        Self {
            repo,
            store,
            backups,
            now,
        }
    }
}

/// What an applied render did beyond its plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The Claude commit's backup.
    pub backup_path: Option<String>,
    /// `noteRealWrite()` calls across every commit.
    pub real_writes: usize,
    /// `recordHarnessVersion`'s outcome, when something was really written.
    pub harness: Option<HarnessRecord>,
    /// The `CLAUDE.md` files (root and workspaces, relative to the root, in render order) whose
    /// budget crossed from within to over, with the budget after the render.
    pub budget_crossed: Vec<(String, DocBudget)>,
}

/// One reconciled ignore file (`GitignoreRenderResult`/`PrettierIgnoreResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreResult {
    /// `path`, relative to the root.
    pub path: String,
    /// What the inject did.
    pub status: InjectStatus,
    /// Why a kept block was not touched.
    pub skipped_reason: Option<String>,
    /// `.prettierignore` only: the entries its block protects.
    pub entries: Vec<String>,
    /// The file after the inject.
    pub content: String,
    /// The snapshot its commit took, when it overwrote an existing file.
    pub backup_path: Option<String>,
}

impl IgnoreResult {
    fn from_ignore_file(file: IgnoreFile) -> Self {
        Self {
            path: file.rel_path.to_owned(),
            status: file.status,
            skipped_reason: file.skipped_reason,
            entries: file.entries,
            content: file.content,
            backup_path: None,
        }
    }

    fn pending(&self) -> bool {
        matches!(self.status, InjectStatus::Created | InjectStatus::Updated)
    }

    fn skipped(&self) -> bool {
        matches!(
            self.status,
            InjectStatus::UserModifiedSkipped | InjectStatus::DowngradeSkipped
        )
    }
}

/// A non-Claude engine's summary (`EngineRenderSummary`): today, a prose engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraEngine {
    /// Engine id.
    pub engine: String,
    /// What a prose engine's file becomes (empty for Codex and a redundant `agents-md`).
    pub plan: ProsePlan,
    /// The Codex engine's plan, with its final warnings.
    pub codex: Option<CodexEnginePlan>,
    /// The Pi engine's plan, with the `AGENTS.md` it writes when it is the only owner.
    pub pi: Option<PiEnginePlan>,
    /// The snapshot its write took, when it overwrote an existing file.
    pub backup_path: Option<String>,
}

fn writes_and_removals<'a>(
    pending: &'a [PendingWrite],
    removals: &'a [PendingRemoval],
    trimmed: &'a [String],
) -> impl Iterator<Item = (&'a str, &'static str)> {
    pending
        .iter()
        .map(|w| (w.rel_path.as_str(), w.status.as_str()))
        .chain(removals.iter().map(|r| {
            (
                r.rel_path.as_str(),
                if trimmed.contains(&r.rel_path) {
                    "removed-trimmed"
                } else {
                    "removed-condition-false"
                },
            )
        }))
}

impl ExtraEngine {
    /// `written`: `(path, status)`; Codex and Pi list their writes, then their removals (and Pi
    /// then its `AGENTS.md`).
    #[must_use]
    pub fn written(&self) -> Vec<(&str, &'static str)> {
        if let Some(codex) = &self.codex {
            return writes_and_removals(&codex.pending, &codex.removals, &codex.trimmed_removed)
                .collect();
        }
        if let Some(pi) = &self.pi {
            return writes_and_removals(&pi.pending, &pi.removals, &[])
                .chain(
                    pi.context
                        .iter()
                        .flat_map(|c| c.write.iter())
                        .map(|w| (w.rel_path.as_str(), w.status.as_str())),
                )
                .collect();
        }
        self.plan
            .write
            .iter()
            .map(|w| (w.rel_path.as_str(), w.status.as_str()))
            .collect()
    }

    /// `skipped`.
    #[must_use]
    pub fn skipped(&self) -> Vec<&SkippedFile> {
        if let Some(codex) = &self.codex {
            return codex.skipped.iter().collect();
        }
        if let Some(pi) = &self.pi {
            return pi
                .skipped
                .iter()
                .chain(pi.context.iter().flat_map(|c| c.skipped.iter()))
                .collect();
        }
        self.plan.skipped.iter().collect()
    }

    /// `warnings`, to push onto.
    fn warnings_mut(&mut self) -> &mut Vec<String> {
        if let Some(codex) = &mut self.codex {
            return &mut codex.warnings;
        }
        match &mut self.pi {
            Some(pi) => &mut pi.warnings,
            None => &mut self.plan.warnings,
        }
    }

    /// `warnings`.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        if let Some(codex) = &self.codex {
            return &codex.warnings;
        }
        self.pi
            .as_ref()
            .map_or(&self.plan.warnings, |pi| &pi.warnings)
    }
}

/// The result of `runRenderCore` on a root without workspaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderPlan {
    /// `resolveLang(config.language)`.
    pub lang: Lang,
    /// The Claude engine's plan, when `claude` is configured.
    pub claude: Option<ClaudeEnginePlan>,
    /// The other engines, in config order.
    pub extra_engines: Vec<ExtraEngine>,
    /// The root `.gitignore`; `None` in mode `off`.
    pub gitignore: Option<IgnoreResult>,
    /// `.claude/.gitignore`.
    pub claude_gitignore: Option<IgnoreResult>,
    /// `.codex/.gitignore`.
    pub codex_gitignore: Option<IgnoreResult>,
    /// `.navori/.gitignore`.
    pub navori_gitignore: Option<IgnoreResult>,
    /// `.prettierignore`; `None` without prettier.
    pub prettierignore: Option<IgnoreResult>,
    /// The managed `.gitattributes` block of `win32`; `None` without it (and nothing to remove).
    pub gitattributes: Option<IgnoreResult>,
    /// `scanOrphanedEngineOutputs`: `(engine, paths)`.
    pub orphaned_engine_outputs: Vec<(String, Vec<String>)>,
    /// `--prune` ran and the orphan scan found something: the file-by-file verdict.
    pub pruned: Option<PrunePlan>,
    /// `Some` for a real render.
    pub applied: Option<Applied>,
    /// `workspaces`: each declared workspace rendered under the root, in config order.
    pub workspaces: Vec<WorkspacePlan>,
    /// `orphanedWorkspaces`: declared workspaces whose directory is gone (#70), left alone.
    pub orphaned_workspaces: Vec<String>,
}

/// One entry of `WorkspaceRenderResult`: a workspace's target under `workspaceHarness: "full"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePlan {
    /// `workspacePath`.
    pub path: String,
    /// `workspaceName`.
    pub name: String,
    /// `filePath`: the workspace's `CLAUDE.md`.
    pub file_path: String,
    /// The workspace's Claude engine plan.
    pub claude: Option<ClaudeEnginePlan>,
    /// The workspace's other engines.
    pub extra_engines: Vec<ExtraEngine>,
    /// The Claude commit's backup.
    pub backup_path: Option<String>,
    /// `trimmed`: files `workspaceHarness: "minimal"` or `"root"` no longer writes here, removed (or to be).
    pub trimmed: Vec<String>,
    /// `trimmedKept`: files in the trimmed paths that navori did not write, then the engine's
    /// kept skill copies.
    pub trimmed_kept: Vec<(String, KeepReason)>,
}

/// A declared workspace planned before the first write.
struct PlannedWorkspace {
    workspace: Workspace,
    cwd: PathBuf,
    context: MonorepoContext,
    config: Config,
    target: TargetPlan,
}

/// Every write and every hard removal one target's engines commit, in `base` (the repository root
/// or a workspace directory). The Claude engine's removals are best-effort and stay out.
pub(crate) fn push_target_mutations(
    out: &mut Vec<(PathBuf, Kind)>,
    base: &Path,
    claude: Option<&ClaudeEnginePlan>,
    extra_engines: &[ExtraEngine],
) {
    let write = |out: &mut Vec<(PathBuf, Kind)>, rel: &str| {
        out.push((base.join(rel), Kind::Write));
    };
    if let Some(claude) = claude {
        for item in &claude.pending {
            write(out, &item.rel_path);
        }
    }
    for engine in extra_engines {
        let prose = |out: &mut Vec<(PathBuf, Kind)>, plan: &ProsePlan| {
            if let Some(item) = &plan.write {
                write(out, &item.rel_path);
            }
        };
        if let Some(codex) = &engine.codex {
            for item in &codex.pending {
                write(out, &item.rel_path);
            }
            for removal in &codex.removals {
                out.push((base.join(&removal.rel_path), Kind::Remove));
            }
        } else if let Some(pi) = &engine.pi {
            for item in &pi.pending {
                write(out, &item.rel_path);
            }
            for removal in &pi.removals {
                out.push((base.join(&removal.rel_path), Kind::Remove));
            }
            if let Some(context) = &pi.context {
                prose(out, context);
            }
        } else {
            prose(out, &engine.plan);
        }
    }
}

impl RenderPlan {
    /// Every path an apply of this plan writes or hard-removes, root and workspaces, for the
    /// containment preflight that runs before the first backup. Best-effort removals (the Claude
    /// engine's retirements) are left out: they are checked per syscall and skipped when refused.
    /// `navori.config.json` is included whenever anything is written, since the run records its
    /// version there.
    #[must_use]
    pub fn mutation_targets(&self, repo_root: &Path) -> Vec<(PathBuf, Kind)> {
        let mut out = Vec::new();
        push_target_mutations(
            &mut out,
            repo_root,
            self.claude.as_ref(),
            &self.extra_engines,
        );
        for ws in &self.workspaces {
            let base = repo_root.join(&ws.path);
            push_target_mutations(&mut out, &base, ws.claude.as_ref(), &ws.extra_engines);
            for rel in &ws.trimmed {
                out.push((base.join(rel), Kind::Remove));
            }
        }
        for file in self.ignore_files().into_iter().flatten() {
            if file.pending() {
                out.push((repo_root.join(&file.path), Kind::Write));
            }
        }
        if let Some(pruned) = &self.pruned {
            for rel in &pruned.remove {
                out.push((repo_root.join(rel), Kind::Remove));
            }
            for (rel, _) in &pruned.strip {
                out.push((repo_root.join(rel), Kind::Write));
            }
        }
        if !out.is_empty() {
            out.push((repo_root.join("navori.config.json"), Kind::Write));
        }
        out
    }

    /// The ignore files in the order the TS reports and counts them.
    fn ignore_files(&self) -> [Option<&IgnoreResult>; 6] {
        [
            self.gitignore.as_ref(),
            self.claude_gitignore.as_ref(),
            self.codex_gitignore.as_ref(),
            self.navori_gitignore.as_ref(),
            self.prettierignore.as_ref(),
            self.gitattributes.as_ref(),
        ]
    }

    /// `result.written`: the Claude engine has something to write or delete.
    #[must_use]
    pub fn claude_changed(&self) -> bool {
        self.claude.as_ref().is_some_and(|c| !written(c).is_empty())
    }

    /// `resultHasPendingWrites(result)`.
    #[must_use]
    pub fn has_pending_writes(&self) -> bool {
        self.claude_changed()
            || self
                .workspaces
                .iter()
                .any(|w| w.claude.as_ref().is_some_and(|c| !written(c).is_empty()))
            || self.extra_engines.iter().any(|e| !e.written().is_empty())
            || self
                .workspaces
                .iter()
                .any(|w| w.extra_engines.iter().any(|e| !e.written().is_empty()))
            || self
                .ignore_files()
                .into_iter()
                .flatten()
                .any(IgnoreResult::pending)
    }

    /// `countSkippedFiles(result)`.
    #[must_use]
    pub fn skipped_files(&self) -> usize {
        self.claude.as_ref().map_or(0, |c| c.skipped.len())
            + self
                .extra_engines
                .iter()
                .map(|e| e.skipped().len())
                .sum::<usize>()
            + self
                .workspaces
                .iter()
                .map(|w| {
                    w.claude.as_ref().map_or(0, |c| c.skipped.len())
                        + w.extra_engines
                            .iter()
                            .map(|e| e.skipped().len())
                            .sum::<usize>()
                })
                .sum::<usize>()
            + self
                .ignore_files()
                .into_iter()
                .flatten()
                .filter(|f| f.skipped())
                .count()
    }

    /// `countRenderStatuses(result)`, in the key order of its object.
    #[must_use]
    pub fn status_counts(&self) -> Vec<(&'static str, usize)> {
        let mut counts: Vec<(&'static str, usize)> = Vec::new();
        let mut bump = |status: &'static str, n: usize| {
            if n == 0 {
                return;
            }
            match counts.iter_mut().find(|(s, _)| *s == status) {
                Some((_, count)) => *count += n,
                None => counts.push((status, n)),
            }
        };
        let scopes = std::iter::once((&self.claude, &self.extra_engines, 0)).chain(
            self.workspaces
                .iter()
                .map(|w| (&w.claude, &w.extra_engines, w.trimmed.len())),
        );
        for (claude, extra_engines, trimmed) in scopes {
            if let Some(claude) = claude {
                for (_, status) in &claude.claude_md_entries {
                    bump(status.as_str(), 1);
                }
                for (path, status) in written(claude) {
                    if path != "CLAUDE.md" {
                        bump(status, 1);
                    }
                }
                bump("unchanged", unchanged_engine_files(claude));
            }
            for engine in extra_engines {
                for (_, status) in engine.written() {
                    bump(status, 1);
                }
            }
            // What the trim reconciliation would remove (or just removed) is pending work too.
            bump("removed-trimmed", trimmed);
        }
        for file in self.ignore_files().into_iter().flatten() {
            if !file.skipped() {
                bump(file.status.as_str(), 1);
            }
        }
        counts
    }
}

/// `config.engines ?? ["claude"]`, its strings.
fn engines(config: &JsValue) -> Vec<String> {
    let JsValue::Object(root) = config else {
        return vec!["claude".to_owned()];
    };
    match root.get("engines") {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(s) => s.to_rust(),
                _ => None,
            })
            .collect(),
        _ => vec!["claude".to_owned()],
    }
}

/// The render's options besides apply.
#[derive(Debug, Clone, Default)]
pub struct RenderOptions {
    /// Overrides the embedded manifest's hooks, as in [`PlanOptions`].
    pub native_hooks: Option<std::collections::BTreeMap<String, crate::manifest::Hook>>,
    /// `--force`.
    pub force: bool,
    /// Dry counting only: a corrupt `settings.json` / `.mcp.json` is skipped, not delegated.
    pub tolerate_corrupt_json: bool,
    /// `CLAUDE.md` block ids to overwrite despite a hand edit (`sync --accept-new`).
    pub force_ids: BTreeSet<String>,
    /// `--prune`: plan (and, with apply, carry out) the removal of disabled engines' outputs.
    pub prune: bool,
    /// How a monorepo with workspaces is treated; every caller but `render` keeps `Refuse`.
    pub workspaces: WorkspaceMode,
    /// `harnessScope` of a workspace target; `None` for the root.
    pub harness_scope: Option<WorkspaceHarness>,
    /// `workspaceSkills` of a workspace target; `None` for the root.
    pub workspace_skills: Option<WorkspaceSkillsOption>,
    /// `rootHoist` of the root target: what the root writes and may prune for the workspaces.
    pub root_hoist: Option<RootHoist>,
    /// `workspaceSkills` of a workspace target's Codex engine (Claude's is `workspace_skills`).
    pub codex_workspace_skills: Option<WorkspaceSkillsOption>,
    /// `rootHoist` of the root target's Codex engine (Claude's is `root_hoist`).
    pub codex_root_hoist: Option<RootHoist>,
}

/// Where a target renders: the root, or one workspace of the monorepo at `repo_root`.
#[derive(Debug, Clone, Copy)]
pub struct TargetScope<'a> {
    /// The directory the target writes under: `repo_root`, or the workspace's directory.
    pub cwd: &'a Path,
    /// The monorepo root.
    pub repo_root: &'a Path,
    /// The workspace being rendered; `None` for the root.
    pub workspace: Option<&'a Workspace>,
    /// `buildMonorepoContext` of that workspace; `None` for the root.
    pub context: Option<&'a MonorepoContext>,
}

impl<'a> TargetScope<'a> {
    /// The root target at `repo_root`.
    #[must_use]
    pub fn root(repo_root: &'a Path) -> Self {
        Self {
            cwd: repo_root,
            repo_root,
            workspace: None,
            context: None,
        }
    }

    /// `isWorkspace`.
    #[must_use]
    pub fn is_workspace(&self) -> bool {
        self.workspace.is_some()
    }
}

/// `runRenderCore(cwd, { dryRun: true, force })` on the root at `repo_root`, read through
/// `view`.
///
/// # Errors
/// [`RenderDelegate`] when any step delegates.
pub fn plan_render(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    options: &RenderOptions,
) -> Result<RenderPlan, RenderDelegate> {
    run_render(view, config, repo_root, options, None).map_err(|_| RenderDelegate)
}

/// One ignore file's `commitWrites` (no `writeLast`, no removals): its backup path.
fn commit_ignore_file(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    file: &IgnoreResult,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let mut pending = [PendingWrite {
        rel_path: file.path.clone(),
        content: file.content.clone(),
        status: file.status,
        chmod_exec: false,
    }];
    let input = CommitInput {
        cwd: repo_root,
        backup_exclude: &[],
        dry_run: false,
        write_last: None,
        engine_label: None,
        removals_best_effort: false,
        lang,
        now: apply.now,
    };
    let committed = commit_writes(
        apply.repo,
        apply.store,
        apply.backups,
        &mut pending,
        &[],
        &input,
    )
    .map_err(RenderError::Commit)?;
    Ok((
        committed.backup_path.map(|p| p.display().to_string()),
        committed.real_writes,
    ))
}

/// The `commitWrites` of `ensurePrettierIgnore` (`init` runs it after the render): the planned
/// `.prettierignore` written through the render's backup choke point. Returns the backup path and
/// the real writes.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws a `RenderWriteError`.
pub fn commit_prettierignore(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    file: &IgnoreFile,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    commit_ignore_file(
        apply,
        repo_root,
        &IgnoreResult::from_ignore_file(file.clone()),
        lang,
    )
}

/// `prepareClaudeEngine(...).commit()`: one `commitWrites` with `CLAUDE.md` last and removals
/// best-effort, then the collision warnings rewritten with the backup path. Returns the backup
/// and the real writes; `claude.pending` is left in commit order.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws.
pub fn commit_claude(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    claude: &mut ClaudeEnginePlan,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let claude_md = |w: &PendingWrite| w.rel_path == "CLAUDE.md";
    let input = CommitInput {
        cwd: repo_root,
        backup_exclude: &[],
        dry_run: false,
        write_last: Some(&claude_md),
        engine_label: None,
        removals_best_effort: true,
        lang,
        now: apply.now,
    };
    let committed = commit_writes(
        apply.repo,
        apply.store,
        apply.backups,
        &mut claude.pending,
        &claude.removals,
        &input,
    )
    .map_err(RenderError::Commit)?;
    let backup_path = committed.backup_path.map(|p| p.display().to_string());
    if let Some(backup) = &backup_path {
        // `collisionWarnings(collisions, backupPath, lang)`, now with the backup.
        for (offset, (path, keys)) in claude.collisions.iter().enumerate() {
            if let Some(slot) = claude
                .warnings
                .get_mut(claude.collision_warnings_at + offset)
            {
                let original = Path::new(backup).join(path).display().to_string();
                *slot = i18n::markerless_collision(lang, path, keys, Some(&original));
            }
        }
    }
    Ok((backup_path, committed.real_writes))
}

/// `prepareCodexEngine(...).commit()`: one `commitWrites` with `AGENTS.md` last and removals in
/// the same failure scope, then the collision warnings rewritten with the backup path.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws.
fn commit_codex(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    codex: &mut CodexEnginePlan,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let agents_md = |w: &PendingWrite| w.rel_path == "AGENTS.md";
    let input = CommitInput {
        cwd: repo_root,
        backup_exclude: &[],
        dry_run: false,
        write_last: Some(&agents_md),
        engine_label: Some("Codex"),
        removals_best_effort: false,
        lang,
        now: apply.now,
    };
    let committed = commit_writes(
        apply.repo,
        apply.store,
        apply.backups,
        &mut codex.pending,
        &codex.removals,
        &input,
    )
    .map_err(RenderError::Commit)?;
    let backup_path = committed.backup_path.map(|p| p.display().to_string());
    if let Some(backup) = &backup_path {
        for (offset, (path, keys)) in codex.collisions.iter().enumerate() {
            if let Some(slot) = codex.warnings.get_mut(codex.collision_warnings_at + offset) {
                let original = Path::new(backup).join(path).display().to_string();
                *slot = i18n::markerless_collision(lang, path, keys, Some(&original));
            }
        }
    }
    Ok((backup_path, committed.real_writes))
}

/// `preparePiEngine(...).commit()`: one `commitWrites` (removals in the same failure scope),
/// then `AGENTS.md` through the prose renderer when Pi is its only writer.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws.
fn commit_pi(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    pi: &mut PiEnginePlan,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let input = CommitInput {
        cwd: repo_root,
        backup_exclude: &[],
        dry_run: false,
        write_last: None,
        engine_label: Some("Pi Coding Agent"),
        removals_best_effort: false,
        lang,
        now: apply.now,
    };
    let committed = commit_writes(
        apply.repo,
        apply.store,
        apply.backups,
        &mut pi.pending,
        &pi.removals,
        &input,
    )
    .map_err(RenderError::Commit)?;
    let mut backup_path = committed.backup_path.map(|p| p.display().to_string());
    let mut real_writes = committed.real_writes;
    if let Some(context) = &pi.context {
        let (backup, writes) = commit_prose(apply, repo_root, context, lang)?;
        real_writes += writes;
        if backup_path.is_none() {
            backup_path = backup.map(|p| p.to_string());
        }
    }
    Ok((backup_path, real_writes))
}

/// `appendCodexTrustHint`'s test: the project or a registered hook still lacks Codex's trust.
///
/// # Errors
/// [`RenderError::Delegate`] where the TS throws (an unusable `CODEX_HOME`, a plugin `hooks`).
fn codex_trust_missing(
    config: &JsValue,
    repo_root: &Path,
    cwd: &Path,
) -> Result<bool, RenderError> {
    let plugins = match config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let enabled = load_enabled_plugins(plugins.as_ref()).map_err(|_| RenderError::Delegate)?;
    let hooks = resolve_codex_hooks(config, &enabled.loaded).ok_or(RenderError::Delegate)?;
    let home = default_codex_home_config_path().ok_or(RenderError::Delegate)?;
    let root = repo_root.display().to_string();
    let ws_subpath = cwd
        .strip_prefix(repo_root)
        .map(|rel| {
            rel.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default();
    let toml = cwd.join(".codex").join("config.toml").display().to_string();
    let state = read_codex_trust_state(&root, &toml, &hooks, &home, &ws_subpath)
        .ok_or(RenderError::Delegate)?;
    Ok(state.something_missing())
}

/// The write of `renderProseFile`: a snapshot of the file it overwrites (none on a first
/// render), then `mkdir -p` and the atomic write. Returns the backup and the real writes.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws.
fn commit_prose(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    plan: &ProsePlan,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let Some(write) = &plan.write else {
        return Ok((None, 0));
    };
    let mut backup_path = None;
    if !plan.first_render {
        let handle = apply
            .backups
            .create(
                apply.store,
                repo_root,
                std::slice::from_ref(&write.rel_path),
                &[],
                apply.now,
            )
            .map_err(|e| RenderError::Commit(CommitError::Backup(e)))?;
        if !handle.files.is_empty() {
            if let Ok(root) = apply.backups.root.clone() {
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "`Date.now()` is a JS number of milliseconds"
                )]
                let now_ms = apply.now.timestamp().as_millisecond() as f64;
                purge_old_backups(
                    apply.store,
                    &root,
                    now_ms,
                    RETENTION_DAYS,
                    MAX_TOTAL_BYTES,
                    Some(&handle.path),
                )
                .map_err(|e| RenderError::Commit(CommitError::Backup(e)))?;
            }
            backup_path = Some(handle.path);
        }
    }
    let path = repo_root.join(&write.rel_path);
    let written = (|| -> Result<(), FsError> {
        if let Some(parent) = path.parent() {
            apply.repo.mkdir_all(parent).map_err(|e| FsError {
                message: node_message(&e, Syscall::Mkdir, parent, None),
            })?;
        }
        write_file_atomic(apply.repo, &path, &write.content)
    })();
    if let Err(error) = written {
        // `RenderWriteError`: the recovery breadcrumb rides the message.
        let hint = backup_path.as_ref().map_or_else(String::new, |p| {
            i18n::backup_available_at(lang, &p.display().to_string())
        });
        return Err(RenderError::Commit(CommitError::Write {
            message: format!(
                "{}.{hint}",
                i18n::render_failed_writing(
                    lang,
                    None,
                    &path.display().to_string(),
                    &error.message
                )
            ),
            backup_path,
        }));
    }
    Ok((backup_path.map(|p| p.display().to_string()), 1))
}

/// The root's `CLAUDE.md`, as `relative(cwd, filePath) || "CLAUDE.md"` names it.
const ROOT_CLAUDE_MD: &str = "CLAUDE.md";

/// The workspace's `CLAUDE.md` as `relative(cwd, filePath)` names it: the path normalized.
fn workspace_claude_md(path: &str) -> String {
    let mut parts: Vec<&str> = Path::new(path)
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    parts.push(ROOT_CLAUDE_MD);
    parts.join("/")
}

/// `readFileOrEmpty` + `measureDocBudget` on the `CLAUDE.md` of the repo `view` shows.
fn claude_md_budget(view: &dyn RepoView) -> DocBudget {
    measure_doc_budget(&view.read("CLAUDE.md").unwrap_or_default())
}

/// The engines of one target, planned and finalized before any write (`prepareRenderTarget`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetPlan {
    /// The Claude engine's plan, when `claude` is configured.
    pub claude: Option<ClaudeEnginePlan>,
    /// The other engines, in config order.
    pub extra_engines: Vec<ExtraEngine>,
    /// The destinations Codex, `agents-md` and Pi observed in the shared inventory
    /// (`destinations` without Claude's).
    pub extra_destinations: Vec<String>,
}

/// `prepareRenderTarget(cwd, config, engines, …)` and its `finalize()` on the root at
/// `repo_root`: every engine planned through the shared owned-path inventory, nothing written.
/// The Codex trust hint is not appended here ([`append_codex_trust_hints`]).
///
/// # Errors
/// [`RenderError::Delegate`] where a step delegates.
pub fn plan_target(
    view: &dyn RepoView,
    config: &Config,
    scope: &TargetScope<'_>,
    options: &RenderOptions,
) -> Result<TargetPlan, RenderError> {
    let is_workspace = scope.is_workspace();
    let lang = config.lang();
    let floor = config.harness_version();
    // `prepareRenderTarget`: every engine is planned before the first write, so a delegate can
    // only happen while the disk is untouched.
    let engines = engines(&config.data);
    let has_claude = engines.iter().any(|e| e == "claude");
    let has_codex = engines.iter().any(|e| e == "codex");
    let has_pi = engines.iter().any(|e| e == "pi");
    for engine in engines
        .iter()
        .filter(|e| !matches!(e.as_str(), "claude" | "codex" | "pi"))
    {
        // An engine without an adapter stays the TS's.
        prose_spec(engine).ok_or(RenderError::Delegate)?;
    }
    let native_manifest = options
        .native_hooks
        .clone()
        .unwrap_or_else(embedded_native_hooks);
    let codex_scope = CodexScope {
        harness_scope: options.harness_scope,
        workspace_skills: options.codex_workspace_skills.as_ref(),
        root_hoist: options.codex_root_hoist.as_ref(),
    };
    let codex_input = CodexEngineInput {
        config: &config.data,
        repo_root: scope.repo_root,
        cwd: scope.cwd,
        is_workspace,
        ambient_floor: floor.as_deref(),
        native_manifest: &native_manifest,
        catalog: default_codex_catalog_path(),
    };
    // The shared owned-path inventory (`prepareRenderTarget`): Codex observes its destinations;
    // `agents-md` observes `AGENTS.md` only when no engine that owns it (Codex) is configured.
    let mut extra_observed = if has_codex {
        codex_observed_scoped(view, &codex_input, codex_scope).map_err(|_| RenderError::Delegate)?
    } else {
        Vec::new()
    };
    if !has_codex && engines.iter().any(|e| e == "agents-md") {
        extra_observed.push(("AGENTS.md".to_owned(), "navori-agents".to_owned()));
    }
    let pi_input = PiEngineInput {
        config: &config.data,
        repo_root: scope.repo_root,
        cwd: scope.cwd,
        is_workspace,
        ambient_floor: floor.as_deref(),
        native_manifest: &native_manifest,
    };
    // Pi classifies its resources with its own validators, and a vetoed generation excludes its
    // new files from the shared seal.
    let (pi_classified, pi_excluded) = if has_pi {
        if let Some(rel) = pi_symlinked_parent(view) {
            return Err(RenderError::Thrown(format!(
                "Pi resource parent is a symlink: {rel}"
            )));
        }
        pi_observed(view, &pi_input).map_err(|_| RenderError::Delegate)?
    } else {
        (Vec::new(), Vec::new())
    };
    let plan_options = PlanOptions {
        ambient_floor: floor.clone(),
        native_hooks: options.native_hooks.clone(),
        force: options.force,
        tolerate_corrupt_json: options.tolerate_corrupt_json,
        force_ids: options.force_ids.clone(),
        extra_observed: extra_observed.clone(),
        extra_classified: pi_classified.clone(),
        extra_excluded: pi_excluded.clone(),
        omit_root_only: is_workspace,
        workspaces: options.workspaces.clone(),
        monorepo_context: scope.context.cloned(),
        harness_scope: options.harness_scope,
        workspace_skills: options.workspace_skills.clone(),
        root_hoist: options.root_hoist.clone(),
        ..PlanOptions::default()
    };
    // The target's seal without Claude: every other engine's observations.
    let shared_seal = || -> Result<String, RenderError> {
        let mut classified = pi_classified.clone();
        for (rel, id) in &extra_observed {
            let foreign = view.lexists(rel)
                && crate::render::removable::navori_authorship(
                    view,
                    rel,
                    (!id.is_empty()).then_some(id.as_str()),
                    true,
                ) == crate::render::removable::Authorship::Foreign;
            classified.push((rel.clone(), foreign));
        }
        pi_seal(&classified, &pi_excluded).map_err(|_| RenderError::Delegate)
    };
    let claude = if has_claude {
        Some(
            plan_claude_engine(view, &config.data, scope.repo_root, &plan_options)
                .map_err(|_| RenderError::Delegate)?,
        )
    } else {
        None
    };
    let prose_options = ProseOptions {
        ambient_floor: floor.as_deref(),
        is_workspace,
        ..ProseOptions::default()
    };
    let mut extra_engines = Vec::with_capacity(engines.len());
    for engine in engines.iter().filter(|e| *e != "claude") {
        let mut entry = ExtraEngine {
            engine: engine.clone(),
            plan: ProsePlan::default(),
            codex: None,
            pi: None,
            backup_path: None,
        };
        let owned_paths = || -> Result<String, RenderError> {
            match &claude {
                Some(claude) => Ok(claude.owned_paths.clone()),
                None => shared_seal(),
            }
        };
        if engine == "pi" {
            entry.pi = Some(
                plan_pi_engine(view, &pi_input, &owned_paths()?)
                    .map_err(|_| RenderError::Delegate)?,
            );
        } else if engine == "codex" {
            let owned_paths = owned_paths()?;
            let mut codex = plan_codex_engine_scoped(view, &codex_input, codex_scope, &owned_paths)
                .map_err(|_| RenderError::Delegate)?;
            codex.collision_warnings_at = codex.warnings.len();
            let collisions: Vec<String> = codex
                .collisions
                .iter()
                .map(|(path, keys)| i18n::markerless_collision(lang, path, keys, None))
                .collect();
            codex.warnings.extend(collisions);
            // A workspace render drops the repo-level advisories: the root run said them. Under
            // `root` what the workspace keeps is only ITS to report (`codex/index.ts:736-740`).
            if is_workspace {
                codex.warnings = if codex_scope.root_scope(true) {
                    codex.kept_warnings.clone()
                } else {
                    Vec::new()
                };
                codex.collision_warnings_at = 0;
            }
            entry.codex = Some(codex);
        } else if engine == "agents-md" && has_codex {
            entry.plan.warnings = vec![i18n::agents_md_redundant_with_codex(lang).to_owned()];
        } else if engine == AGENTS_MD.engine {
            entry.plan = plan_agents_md_engine(view, &config.data, scope.repo_root, prose_options)
                .map_err(|_| RenderError::Delegate)?;
        } else if let Some(spec) = prose_spec(engine) {
            entry.plan = plan_prose_file(
                view,
                &config.data,
                scope.repo_root,
                spec,
                prose_options,
                None,
            )
            .map_err(|_| RenderError::Delegate)?;
        }
        extra_engines.push(entry);
    }
    let extra_destinations = extra_observed
        .into_iter()
        .map(|(rel, _)| rel)
        .chain(pi_classified.into_iter().map(|(rel, _)| rel))
        .collect();
    Ok(TargetPlan {
        claude,
        extra_engines,
        extra_destinations,
    })
}

/// `strategy.plan` of the workspace-skill decision: the skills an engine would plan for a config.
struct EngineSkillPlan {
    skills: Vec<PlannedUnit>,
    preset_loaded: bool,
    plugins: Vec<LoadedPlugin>,
}

/// The ids of the skills `strategy.plan(cwd, config, { repoRoot })` of `engine` plans, in plan
/// order (for `doctor`'s inventory and evidence).
///
/// # Errors
/// [`RenderError::Delegate`] where a preset or a plugin cannot be loaded.
pub(crate) fn planned_skill_ids(
    engine: SkillEngine,
    config: &JsValue,
    repo_root: &Path,
) -> Result<Vec<String>, RenderError> {
    Ok(plan_engine_skills(engine, config, repo_root)?
        .skills
        .into_iter()
        .map(|unit| unit.id)
        .collect())
}

/// `strategy.plan(cwd, config, { repoRoot })` of `engine`.
fn plan_engine_skills(
    engine: SkillEngine,
    config: &JsValue,
    repo_root: &Path,
) -> Result<EngineSkillPlan, RenderError> {
    Ok(match engine {
        SkillEngine::Claude => {
            let plan = plan_claude_skills(config, repo_root).map_err(|_| RenderError::Delegate)?;
            EngineSkillPlan {
                skills: plan.skills,
                preset_loaded: plan.preset_loaded,
                plugins: plan.plugins,
            }
        }
        SkillEngine::Codex => {
            let plan = plan_codex_skills(config, repo_root).map_err(|_| RenderError::Delegate)?;
            EngineSkillPlan {
                skills: plan.skills,
                preset_loaded: plan.preset_loaded,
                plugins: plan.plugins,
            }
        }
    })
}

/// A declared workspace ready to plan: the entry, its directory, its effective config and its
/// place in the tree (`effectiveConfigForWorkspace`, `buildMonorepoContext`).
pub(crate) type WorkspaceTarget = (Workspace, PathBuf, Config, MonorepoContext);

/// The [`WorkspaceTarget`] of `workspace` in the monorepo at `repo_root`.
pub(crate) fn workspace_target(
    config: &Config,
    repo_root: &Path,
    workspace: Workspace,
) -> WorkspaceTarget {
    let cwd = repo_root.join(&workspace.path);
    let ws_config = Config {
        data: effective_config_for_workspace(&config.data, &workspace),
        warnings: Vec::new(),
    };
    let context = build_monorepo_context(&config.data, &workspace);
    (workspace, cwd, ws_config, context)
}

/// What an engine's workspace-skill decision hands the run: the pure decision, and the root's
/// hoists and prune candidates resolved to the units the root renders.
pub(crate) struct EngineDecision {
    /// `decideEngineWorkspaceSkills`: omissions per workspace path, the blocked hoists, …
    decision: WorkspaceSkillDecision<JsValue>,
    /// `rootHoist` of the root target.
    pub(crate) root_hoist: RootHoist,
}

impl EngineDecision {
    /// The ids a workspace must not write.
    pub(crate) fn omitted_of(&self, path: &str) -> BTreeSet<String> {
        self.decision.omitted_of(path).cloned().unwrap_or_default()
    }
}

/// `decideEngineWorkspaceSkills(cwd, config, { rootRendered }, strategy)` (`workspace-engine-decision.ts`)
/// in any mode: per workspace path, the planned skills it must not write because the root writes
/// the same bytes, what the root hoists for the workspaces and the root dirs a previous hoist may
/// have left. The root plan answers "will the root hold it"; the rest of the root is read from the
/// disk. With `root_rendered` false (`--workspace`) only what the root already has on disk counts.
/// `engine` picks the plan, the fresh bytes and the mode it acts on (Codex leaves `minimal` as it
/// was).
///
/// # Errors
/// [`RenderError::Delegate`] where a plan or a skill's bytes cannot be produced, or a hoist's
/// source skill is not in the pool of plans.
pub(crate) fn decide_engine_skills(
    engine: SkillEngine,
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    existing: &[WorkspaceTarget],
    all_declared: &[Workspace],
    root_rendered: bool,
) -> Result<EngineDecision, RenderError> {
    let mode = engine.effective_mode(
        WorkspaceHarness::parse(&workspace_harness(&config.data)).ok_or(RenderError::Delegate)?,
    );
    let floor = config.harness_version();
    let root_plan = plan_engine_skills(engine, &config.data, repo_root)?;
    let mut ws_plans = Vec::with_capacity(existing.len());
    for (_, _, ws_config, _) in existing {
        ws_plans.push(plan_engine_skills(engine, &ws_config.data, repo_root)?);
    }
    // `assetPath`: a bundled asset by its path under `core-assets/`, a local preset's by its folder.
    let key = |unit: &PlannedUnit| match &unit.asset.root {
        AssetRoot::Bundled => unit.asset.rel.clone(),
        AssetRoot::Local(dir) => format!("{}/{}", dir.display(), unit.asset.rel),
    };
    let planned = |unit: &PlannedUnit| PlannedSkill {
        id: unit.id.clone(),
        asset_path: key(unit),
        managed_id: unit.managed_id.clone(),
    };
    let pool: Vec<&PlannedUnit> = root_plan
        .skills
        .iter()
        .chain(ws_plans.iter().flat_map(|p| &p.skills))
        .collect();
    let failed = std::cell::Cell::new(false);
    let render = |skill: &PlannedSkill, skill_config: &JsValue| -> String {
        pool.iter()
            .find(|u| u.id == skill.id && key(u) == skill.asset_path)
            .and_then(|u| match engine {
                SkillEngine::Claude => compose_fresh_claude_skill(
                    u,
                    skill_config,
                    &root_plan.plugins,
                    floor.as_deref(),
                    None,
                ),
                SkillEngine::Codex => compose_fresh_codex_skill(
                    u,
                    skill_config,
                    &root_plan.plugins,
                    floor.as_deref(),
                    None,
                ),
            })
            .unwrap_or_else(|| {
                failed.set(true);
                String::new()
            })
    };
    let kind_of = |skill: &PlannedSkill| {
        if CORE_SKILLS.contains(&skill.id.as_str()) {
            SkillKind::Core
        } else if WORKFLOW_SKILLS.contains(&skill.id.as_str()) {
            SkillKind::Workflow
        } else if skill.asset_path == format!("lib-skills/{}.md", skill.id) {
            SkillKind::Library
        } else {
            SkillKind::Preset
        }
    };
    let root_ids: Vec<String> = root_plan.skills.iter().map(|s| s.id.clone()).collect();
    let root_has = |name: &str| disk_root_has(view, engine, root_rendered, &root_ids, name);
    let root_authorship = |name: &str| disk_root_authorship(view, engine, name);
    let root = DecisionRoot {
        config: config.data.clone(),
        skills: root_plan.skills.iter().map(planned).collect(),
        preset_loaded: root_plan.preset_loaded,
    };
    let workspaces: Vec<DecisionWorkspace<JsValue>> = existing
        .iter()
        .zip(&ws_plans)
        .map(|((ws, _, ws_config, _), plan)| DecisionWorkspace {
            ws: WsRef {
                name: ws.name.clone(),
                path: ws.path.clone(),
            },
            config: ws_config.data.clone(),
            skills: plan.skills.iter().map(planned).collect(),
            preset_loaded: plan.preset_loaded,
        })
        .collect();
    let all: Vec<WsRef> = all_declared
        .iter()
        .map(|ws| WsRef {
            name: ws.name.clone(),
            path: ws.path.clone(),
        })
        .collect();
    let decision = decide_workspace_skills(&DecideInput {
        mode,
        root: &root,
        workspaces: &workspaces,
        all_workspaces: &all,
        root_rendered,
        kind_of: &kind_of,
        render: &render,
        root_has: &root_has,
        root_authorship: &root_authorship,
    });
    if failed.get() {
        return Err(RenderError::Delegate);
    }
    // `hoistedPlannedSkill`: the source skill, found in the pool by id and asset, under the final
    // name. A source the pool lacks is a verdict the port cannot render: delegate.
    let unit_of = |h: &HoistedSkill<JsValue>| -> Result<HoistUnit, RenderError> {
        let source = pool
            .iter()
            .find(|u| u.id == h.source.id && key(u) == h.source.asset_path)
            .ok_or(RenderError::Delegate)?;
        Ok(HoistUnit {
            id: h.id.clone(),
            unit: PlannedUnit {
                id: h.id.clone(),
                managed_id: h.id.clone(),
                ..(*source).clone()
            },
            config: h.config.clone(),
            workspace_name: h.workspace_name.clone(),
        })
    };
    let root_hoist = RootHoist {
        skills: decision
            .hoisted
            .iter()
            .map(unit_of)
            .collect::<Result<_, _>>()?,
        prune_candidates: decision
            .root_prune_candidates
            .iter()
            .map(unit_of)
            .collect::<Result<_, _>>()?,
    };
    Ok(EngineDecision {
        decision,
        root_hoist,
    })
}

/// `reportBlockedHoists` and `reportBlockedCodexHoists` (`render.ts:560-590`): which of the
/// workspace's hoists the root refused, because the root path is not untouched navori output. The
/// warning rides the workspace's Claude result and its Codex summary, the latter naming
/// `.agents/skills`.
fn report_blocked_hoists(
    claude: Option<&EngineDecision>,
    codex: Option<&EngineDecision>,
    workspace: &str,
    target: &mut TargetPlan,
    lang: Lang,
) {
    if let (Some(decision), Some(plan)) = (claude, target.claude.as_mut()) {
        for blocked in decision
            .decision
            .blocked
            .iter()
            .filter(|b| b.workspace == workspace)
        {
            plan.warnings.push(i18n::hoist_blocked(
                lang,
                &blocked.id,
                blocked.reason.as_str(),
            ));
        }
    }
    let summary = target
        .extra_engines
        .iter_mut()
        .find(|e| e.engine == "codex")
        .and_then(|e| e.codex.as_mut());
    if let (Some(decision), Some(codex)) = (codex, summary) {
        for blocked in decision
            .decision
            .blocked
            .iter()
            .filter(|b| b.workspace == workspace)
        {
            codex.warnings.push(
                i18n::hoist_blocked(lang, &blocked.id, blocked.reason.as_str())
                    .replace(".claude/skills", ".agents/skills"),
            );
        }
    }
}

/// Drops the `scripts/` directory of an engine once the plugin script navori just removed from it
/// leaves it empty (#2102). Only a direct parent of a removed file is tried, and a directory with
/// anything left in it stays.
fn sweep_emptied_script_dirs(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    removals: &[PendingRemoval],
) -> Result<(), RenderError> {
    if !tidy_removal_active() {
        return Ok(());
    }
    let mut dirs: Vec<&str> = Vec::new();
    for removal in removals.iter().filter(|r| !r.recursive) {
        let Some((dir, file)) = removal.rel_path.rsplit_once('/') else {
            continue;
        };
        if !file.is_empty()
            && matches!(
                dir,
                ".claude/scripts" | ".codex/scripts" | ".pi/navori/scripts"
            )
            && !dirs.contains(&dir)
        {
            dirs.push(dir);
        }
    }
    for dir in dirs {
        apply
            .repo
            .remove_empty_dir(&repo_root.join(dir))
            .map_err(|e| RenderError::Thrown(e.to_string()))?;
    }
    Ok(())
}

/// The target's `commit()`: Claude, then each other engine in config order, each with its own
/// backup (left in its [`ExtraEngine::backup_path`]). Returns Claude's backup and the real
/// writes across every engine.
///
/// # Errors
/// [`RenderError::Commit`] where the TS throws.
pub fn commit_target(
    apply: &mut Apply<'_>,
    scope: &TargetScope<'_>,
    target: &mut TargetPlan,
    lang: Lang,
) -> Result<(Option<String>, usize), RenderError> {
    let repo_root = scope.cwd;
    let (backup_path, mut real_writes) = match target.claude.as_mut() {
        Some(claude) => {
            let committed = commit_claude(apply, repo_root, claude, lang)?;
            sweep_emptied_script_dirs(apply, repo_root, &claude.removals)?;
            committed
        }
        None => (None, 0),
    };
    for engine in &mut target.extra_engines {
        let (backup, writes) = match (engine.codex.as_mut(), engine.pi.as_mut()) {
            (Some(codex), _) => {
                let committed = commit_codex(apply, repo_root, codex, lang)?;
                sweep_emptied_script_dirs(apply, repo_root, &codex.removals)?;
                committed
            }
            (_, Some(pi)) => {
                let committed = commit_pi(apply, repo_root, pi, lang)?;
                sweep_emptied_script_dirs(apply, repo_root, &pi.removals)?;
                committed
            }
            _ => commit_prose(apply, repo_root, &engine.plan, lang)?,
        };
        engine.backup_path = backup;
        real_writes += writes;
    }
    Ok((backup_path, real_writes))
}

/// `appendCodexTrustHint` on the Codex engine's warnings: read after its commit (or in a
/// preview), since it reads the repo's `.codex/config.toml`.
///
/// # Errors
/// [`RenderError::Delegate`] where the TS throws.
pub fn append_codex_trust_hints(
    config: &Config,
    repo_root: &Path,
    extra_engines: &mut [ExtraEngine],
) -> Result<(), RenderError> {
    append_codex_trust_hints_at(config, repo_root, repo_root, extra_engines)
}

/// [`append_codex_trust_hints`] for the target rendered at `cwd` (a workspace under `repo_root`).
///
/// # Errors
/// [`RenderError::Delegate`] where the TS throws.
pub fn append_codex_trust_hints_at(
    config: &Config,
    repo_root: &Path,
    cwd: &Path,
    extra_engines: &mut [ExtraEngine],
) -> Result<(), RenderError> {
    for engine in extra_engines {
        if let Some(codex) = engine.codex.as_mut()
            && codex_trust_missing(&config.data, repo_root, cwd)?
        {
            codex.warnings.push(i18n::codex_trust_command_hint(
                config.lang(),
                MIN_CODEX_VERSION,
            ));
        }
    }
    Ok(())
}

/// `reportMissingLocalSkills` for a render without Claude: one warning per `project.localSkills` id
/// with no source and no plan skill of that name, on the first extra engine's warnings.
fn report_missing_local_skills(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    extra_engines: &mut [ExtraEngine],
) {
    let ids = config_local_skill_ids(&config.data);
    let Some(first) = extra_engines.first_mut() else {
        return;
    };
    if ids.is_empty() {
        return;
    }
    // A broken preset degrades to an empty preset here (the engine that loads it says why).
    let preset_id = match &config.data {
        JsValue::Object(root) => match root.get("preset") {
            Some(JsValue::String(id)) => id.to_rust(),
            _ => None,
        },
        _ => None,
    };
    let preset = match preset_id.as_deref() {
        None | Some("" | "custom") => None,
        Some(id) => load_preset(id, repo_root).ok().flatten(),
    };
    let plan = resolve_harness_plan(&config.data, preset.as_ref(), false, None);
    let lang = config.lang();
    for id in ids {
        if plan.skills.iter().any(|skill| skill.id == id) {
            continue;
        }
        if local_skill_source_rel(view, &id).is_none() {
            first
                .warnings_mut()
                .push(i18n::local_skill_missing(lang, &id));
        }
    }
}

/// The paths `scanOrphanedEngineOutputs` reports, flattened.
fn orphan_paths(orphans: &[(String, Vec<String>)]) -> Vec<String> {
    orphans
        .iter()
        .flat_map(|(_, paths)| paths.iter().cloned())
        .collect()
}

/// The `--prune` plan of `runRenderCore`: pure, so a preview computes what an apply acts on.
fn prune_plan(
    repo_root: &Path,
    config: &Config,
    paths: &[String],
    engines: &[String],
) -> Result<PrunePlan, RenderError> {
    let mut ctx = RetiredAssetContext::new(
        repo_root,
        &config.data,
        vec![repo_root.join(".claude/settings.local.json")],
    );
    plan_prune(
        repo_root,
        paths,
        &effective_config(&config.data),
        engines,
        &EPHEMERAL_HARNESS_PATHS,
        &mut |abs| retired_asset_keep_reason(abs, &mut ctx),
    )
    .map_err(|_| RenderError::Delegate)
}

/// Back up, then delete the navori files and cut the managed blocks out of the mixed ones, both
/// through `commitWrites` (it backs up without the ephemerals and purges old backups), then sweep
/// the directories that were emptied. Returns the real writes.
fn commit_prune(
    apply: &mut Apply<'_>,
    repo_root: &Path,
    plan: &PrunePlan,
    roots: &[String],
    lang: Lang,
) -> Result<usize, RenderError> {
    let mut pending = plan.strip_writes();
    let removals: Vec<PendingRemoval> = plan
        .remove
        .iter()
        .map(|rel| PendingRemoval {
            rel_path: rel.clone(),
            recursive: false,
        })
        .collect();
    let input = CommitInput {
        cwd: repo_root,
        backup_exclude: &[],
        dry_run: false,
        write_last: None,
        engine_label: None,
        removals_best_effort: false,
        lang,
        now: apply.now,
    };
    let committed = commit_writes(
        apply.repo,
        apply.store,
        apply.backups,
        &mut pending,
        &removals,
        &input,
    )
    .map_err(RenderError::Commit)?;
    remove_empty_dirs(apply.repo, repo_root, roots)
        .map_err(|e| RenderError::Thrown(e.to_string()))?;
    Ok(committed.real_writes)
}

/// The verdict on the project's `permissions.allow` / `permissions.ask` (#2129), over the enabled
/// plugins; shared by render, the preview and doctor so none can disagree.
#[must_use]
pub fn checked_permission_rules(config: &JsValue) -> crate::render::project_permissions::Checked {
    let plugins = match config {
        JsValue::Object(object) => object.get("plugins").cloned(),
        _ => None,
    };
    let enabled = load_enabled_plugins(plugins.as_ref())
        .map(|loaded| loaded.loaded)
        .unwrap_or_default();
    crate::render::project_permissions::check(config, &enabled)
}

/// The refusal lines for the project's `permissions.allow` / `permissions.ask`; empty when all
/// are valid.
#[must_use]
pub fn rejected_permission_rules(config: &JsValue, lang: Lang) -> Vec<String> {
    checked_permission_rules(config)
        .errors
        .iter()
        .map(|finding| crate::render::project_permissions::message(finding, lang))
        .collect()
}

/// `runRender(cwd, { dryRun: apply.is_none() })` on the root at `repo_root`, read through
/// `view`, which must show the disk `apply` writes to.
///
/// # Errors
/// [`RenderError`] where a step delegates or the TS throws.
pub fn run_render(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    options: &RenderOptions,
    mut apply: Option<&mut Apply<'_>>,
) -> Result<RenderPlan, RenderError> {
    let lang = config.lang();
    let floor = config.harness_version();
    let force = options.force;
    // #2129: a project permission rule that clashes with the autonomy doctrine or a core deny
    // stops an apply before anything is written; a preview reports it through the CLI.
    if apply.is_some() {
        let errors = rejected_permission_rules(&config.data, lang);
        if !errors.is_empty() {
            return Err(RenderError::Thrown(errors.join("\n")));
        }
    }
    // Containment preflight over the whole plan (root, workspaces, prune, the config record):
    // one refused path stops the run before its first backup or write, so nothing is half done.
    // It runs the same read-only planning pass a preview runs.
    if let Some(apply) = apply.as_deref() {
        let planned = run_render(view, config, repo_root, options, None)?;
        contain::preflight(&*apply.repo, planned.mutation_targets(repo_root), lang).map_err(
            |message| {
                RenderError::Commit(CommitError::Write {
                    message,
                    backup_path: None,
                })
            },
        )?;
    }
    // A prune the port cannot judge must delegate before the first commit.
    if options.prune && apply.is_some() && !matches!(options.workspaces, WorkspaceMode::Only(_)) {
        let orphans = scan_orphaned_engine_outputs(view, &config.data);
        if !orphans.is_empty() {
            let paths = orphan_paths(&orphans);
            prune_plan(repo_root, config, &paths, &engines(&config.data))?;
        }
    }
    // `render --workspace <name>`: no root target, no ignore files, no prune.
    let only = match &options.workspaces {
        WorkspaceMode::Only(name) => Some(name.as_str()),
        _ => None,
    };
    // `full`, `minimal` and `root` are the harnesses a workspace is rendered under here.
    let declared = if options.workspaces == WorkspaceMode::Refuse {
        Vec::new()
    } else {
        enabled_workspaces(&config.data)
    };
    let mode = workspace_harness(&config.data);
    if !declared.is_empty() && !matches!(mode.as_str(), "full" | "minimal" | "root") {
        return Err(RenderError::Delegate);
    }
    // `isTrimmedHarness`: `minimal` and `root` both drop what a workspace inherits.
    let trimmed_mode = is_trimmed_harness(&config.data);
    let harness_scope = WorkspaceHarness::parse(&mode);
    let all_declared = declared.clone();
    // `snapshotBudget` of the root and EVERY declared workspace, present or not, before anything
    // is written (`render.ts:1296-1307`); an apply compares it with the files it rendered.
    let budget_before: Vec<(String, usize)> = if apply.is_some() {
        std::iter::once((ROOT_CLAUDE_MD.to_owned(), claude_md_budget(view).over_by))
            .chain(all_declared.iter().map(|ws| {
                let budget = claude_md_budget(&DiskView(&repo_root.join(&ws.path)));
                (workspace_claude_md(&ws.path), budget.over_by)
            }))
            .collect()
    } else {
        Vec::new()
    };
    let make_target = |workspace: Workspace| workspace_target(config, repo_root, workspace);
    // The match of `--workspace`, which the TS renders even when its directory is gone.
    let only_target = match only {
        Some(name) => Some(
            declared
                .iter()
                .find(|w| w.name == name)
                .cloned()
                .map(make_target)
                .ok_or(RenderError::Delegate)?,
        ),
        None => None,
    };
    // Every workspace is planned before the root's first write, so a delegate leaves the disk
    // untouched. A workspace reads only its own directory, which the root never writes.
    let mut existing = Vec::new();
    let mut orphaned_workspaces = Vec::new();
    for workspace in declared {
        // #70: a declared workspace missing from disk is reported, never recreated (`--workspace`
        // reports nothing and the decision just skips it).
        if !repo_root.join(&workspace.path).exists() {
            if only.is_none() {
                orphaned_workspaces.push(workspace.path);
            }
            continue;
        }
        existing.push(make_target(workspace));
    }
    // Spec 0043: taken ONCE, before anything is written and before the root is planned, which
    // receives the hoists; the root's plan answers "will the root hold this skill". Codex leaves
    // `minimal` as it was, so only Claude decides here. A `--workspace` run under `full` has
    // nothing to ask: no root is rendered and nothing is omitted.
    let has_claude = engines(&config.data).iter().any(|e| e == "claude");
    let claude_decision = if has_claude && !existing.is_empty() && (trimmed_mode || only.is_none())
    {
        Some(decide_engine_skills(
            SkillEngine::Claude,
            view,
            config,
            repo_root,
            &existing,
            &all_declared,
            only.is_none(),
        )?)
    } else {
        None
    };
    // Codex asks in every mode, but `minimal` is `full` for it: under both only the dirs a previous
    // hoist may have left are named, for the root to judge (`rootPruneCandidates`). Under `root` a
    // `--workspace` run also asks (`rootRendered: false`): the workspace drops what the root holds.
    let has_codex = engines(&config.data).iter().any(|e| e == "codex");
    let codex_decision = if has_codex && !existing.is_empty() && (only.is_none() || mode == "root")
    {
        Some(decide_engine_skills(
            SkillEngine::Codex,
            view,
            config,
            repo_root,
            &existing,
            &all_declared,
            only.is_none(),
        )?)
    } else {
        None
    };
    let mut target = match only {
        Some(_) => None,
        None => {
            let root_options = RenderOptions {
                root_hoist: Some(
                    claude_decision
                        .as_ref()
                        .map(|d| d.root_hoist.clone())
                        .unwrap_or_default(),
                ),
                codex_root_hoist: Some(
                    codex_decision
                        .as_ref()
                        .map(|d| d.root_hoist.clone())
                        .unwrap_or_default(),
                ),
                ..options.clone()
            };
            Some(plan_target(
                view,
                config,
                &TargetScope::root(repo_root),
                &root_options,
            )?)
        }
    };
    let mut planned = Vec::new();
    let targets = match only_target {
        Some(target) => vec![target],
        None => existing,
    };
    for (workspace, cwd, ws_config, context) in targets {
        let ws_options = if trimmed_mode {
            RenderOptions {
                harness_scope,
                workspace_skills: Some(WorkspaceSkillsOption {
                    omitted: claude_decision
                        .as_ref()
                        .map(|d| d.omitted_of(&workspace.path))
                        .unwrap_or_default(),
                    prune: true,
                }),
                codex_workspace_skills: Some(WorkspaceSkillsOption {
                    omitted: codex_decision
                        .as_ref()
                        .map(|d| d.omitted_of(&workspace.path))
                        .unwrap_or_default(),
                    prune: true,
                }),
                ..options.clone()
            }
        } else {
            options.clone()
        };
        let scope = TargetScope {
            cwd: &cwd,
            repo_root,
            workspace: Some(&workspace),
            context: Some(&context),
        };
        let target = plan_target(&DiskView(&cwd), &ws_config, &scope, &ws_options)?;
        if trimmed_mode {
            // A verdict the port cannot give delegates while the disk is untouched.
            let present = present_trimmed_paths(&cwd);
            plan_trimmed_workspace(&cwd, &present, &ws_config.data)
                .map_err(|_| RenderError::Delegate)?;
        }
        planned.push(PlannedWorkspace {
            workspace,
            cwd,
            context,
            config: ws_config,
            target,
        });
    }
    let engines = engines(&config.data);
    let mut applied = None;
    if let Some(apply) = apply.as_deref_mut() {
        let (backup_path, real_writes) = match target.as_mut() {
            Some(target) => commit_target(apply, &TargetScope::root(repo_root), target, lang)?,
            None => (None, 0),
        };
        applied = Some(Applied {
            backup_path,
            real_writes,
            harness: None,
            budget_crossed: Vec::new(),
        });
    }
    let mut workspaces = Vec::with_capacity(planned.len());
    let mut only_extra_engines = Vec::new();
    for mut ws in planned {
        let mut backup_path = None;
        if let (Some(apply), Some(applied)) = (apply.as_deref_mut(), applied.as_mut()) {
            let scope = TargetScope {
                cwd: &ws.cwd,
                repo_root,
                workspace: Some(&ws.workspace),
                context: Some(&ws.context),
            };
            let (backup, writes) = commit_target(apply, &scope, &mut ws.target, ws.config.lang())?;
            backup_path = backup;
            applied.real_writes += writes;
        }
        append_codex_trust_hints_at(&ws.config, repo_root, &ws.cwd, &mut ws.target.extra_engines)?;
        // `commit()` ends with the trust hint; the blocked hoists are said after it.
        report_blocked_hoists(
            claude_decision.as_ref(),
            codex_decision.as_ref(),
            &ws.workspace.name,
            &mut ws.target,
            lang,
        );
        // AFTER every engine rendered, so a run that fails to write never deletes (0018 R4).
        let mut trimmed = Vec::new();
        let mut trimmed_kept = Vec::new();
        if trimmed_mode {
            let present = present_trimmed_paths(&ws.cwd);
            let plan = plan_trimmed_workspace(&ws.cwd, &present, &ws.config.data)
                .map_err(|_| RenderError::Delegate)?;
            if let (Some(apply), Some(applied)) = (apply.as_deref_mut(), applied.as_mut()) {
                if !plan.remove.is_empty() {
                    applied.real_writes += commit_prune(apply, &ws.cwd, &plan, &present, lang)?;
                }
                remove_empty_dirs(apply.repo, &ws.cwd, &empty_dirs_to_sweep(&config.data))
                    .map_err(|e| RenderError::Thrown(e.to_string()))?;
            }
            trimmed = plan.remove;
            trimmed_kept = plan.keep;
        }
        if let Some(claude) = &ws.target.claude {
            trimmed_kept.extend(claude.trimmed_kept.iter().cloned());
        }
        // `--workspace` has no root render to conflict with (#77): the workspace's other
        // engines are reported at the top level.
        let extra_engines = if only.is_some() {
            only_extra_engines = ws.target.extra_engines;
            Vec::new()
        } else {
            ws.target.extra_engines
        };
        workspaces.push(WorkspacePlan {
            file_path: format!("{}/CLAUDE.md", ws.cwd.display()),
            path: ws.workspace.path,
            name: ws.workspace.name,
            claude: ws.target.claude,
            extra_engines,
            backup_path,
            trimmed,
            trimmed_kept,
        });
    }
    let (claude, extra_engines) = match target {
        Some(mut target) => {
            append_codex_trust_hints(config, repo_root, &mut target.extra_engines)?;
            // `reportMissingLocalSkills`: with Claude it is said by the Claude engine; without
            // it, it lands on the first extra engine, after its trust hint.
            if target.claude.is_none() {
                report_missing_local_skills(view, config, repo_root, &mut target.extra_engines);
            }
            (target.claude, target.extra_engines)
        }
        None => (None, only_extra_engines),
    };
    let floor = floor.as_deref();
    let mut ignore = |file: Option<IgnoreResult>,
                      applied: &mut Option<Applied>|
     -> Result<Option<IgnoreResult>, RenderError> {
        let (Some(apply), Some(applied)) = (apply.as_deref_mut(), applied.as_mut()) else {
            return Ok(file);
        };
        let Some(mut file) = file else {
            return Ok(None);
        };
        if file.pending() {
            let (backup, writes) = commit_ignore_file(apply, repo_root, &file, lang)?;
            file.backup_path = backup;
            applied.real_writes += writes;
        }
        Ok(Some(file))
    };
    // `--workspace` renders no root, so it reconciles no ignore file and prunes nothing.
    let gitignore = if only.is_some() {
        None
    } else {
        plan_gitignore(view, &config.data, force, lang, floor)
            .map_err(|_| RenderError::Delegate)?
            .map(IgnoreResult::from_ignore_file)
    };
    let gitignore = ignore(gitignore, &mut applied)?;
    let nested_dirs: &[&str] = if only.is_some() {
        &[]
    } else {
        &NESTED_GITIGNORE_DIRS
    };
    let mut nested = Vec::with_capacity(nested_dirs.len());
    for &dir in nested_dirs {
        let enabled = (dir != ".navori").then_some(engines.as_slice());
        let file = plan_nested_gitignore(view, dir, enabled, force, lang, floor)
            .map_err(|_| RenderError::Delegate)?
            .map(|f| IgnoreResult {
                path: f.rel_path,
                status: f.status,
                skipped_reason: f.skipped_reason,
                entries: Vec::new(),
                content: f.content,
                backup_path: None,
            });
        nested.push(ignore(file, &mut applied)?);
    }
    let mut nested = nested.into_iter();
    let (claude_gitignore, codex_gitignore, navori_gitignore) = (
        nested.next().flatten(),
        nested.next().flatten(),
        nested.next().flatten(),
    );
    let prettierignore = if only.is_some() {
        None
    } else {
        plan_prettierignore(view, &config.data, force, lang, floor)
            .map_err(|_| RenderError::Delegate)?
            .map(IgnoreResult::from_ignore_file)
    };
    let prettierignore = ignore(prettierignore, &mut applied)?;
    let gitattributes = if only.is_some() {
        None
    } else {
        plan_gitattributes(view, &config.data, force, lang, floor)
            .map_err(|_| RenderError::Delegate)?
            .map(IgnoreResult::from_ignore_file)
    };
    let gitattributes = ignore(gitattributes, &mut applied)?;
    let orphaned_engine_outputs = if only.is_some() {
        Vec::new()
    } else {
        scan_orphaned_engine_outputs(view, &config.data)
    };
    let mut pruned = None;
    if options.prune && only.is_none() && !orphaned_engine_outputs.is_empty() {
        let paths = orphan_paths(&orphaned_engine_outputs);
        let plan = prune_plan(repo_root, config, &paths, &engines)?;
        if let (Some(apply), Some(applied)) = (apply.as_deref_mut(), applied.as_mut())
            && (!plan.remove.is_empty() || !plan.strip.is_empty())
        {
            applied.real_writes += commit_prune(apply, repo_root, &plan, &paths, lang)?;
        }
        pruned = Some(plan);
    }
    if let (Some(apply), Some(applied)) = (apply, applied.as_mut()) {
        if applied.real_writes > 0 {
            let record = view
                .read("navori.config.json")
                .map_or(HarnessRecord::Unreadable, |text| {
                    record_harness_version(&text, crate::STAMP_VERSION)
                });
            if let HarnessRecord::Recorded(text) = &record {
                write_file_atomic(apply.repo, &repo_root.join("navori.config.json"), text)
                    .map_err(RenderError::Record)?;
            }
            applied.harness = Some(record);
        }
        // #917: the crossing, and ONLY the crossing, of the root and each rendered workspace
        // (`render.ts:1491-1503`). A file with no "before" is skipped: nothing crossed.
        let rendered = std::iter::once(None).chain(workspaces.iter().map(|ws| Some(&ws.path)));
        for workspace in rendered {
            let rel =
                workspace.map_or_else(|| ROOT_CLAUDE_MD.to_owned(), |p| workspace_claude_md(p));
            if budget_before
                .iter()
                .find(|(file, _)| *file == rel)
                .is_none_or(|(_, over_by)| *over_by != 0)
            {
                continue;
            }
            let after = match workspace {
                None => claude_md_budget(view),
                Some(path) => claude_md_budget(&DiskView(&repo_root.join(path))),
            };
            if after.over_by > 0 {
                applied.budget_crossed.push((rel, after));
            }
        }
    }
    Ok(RenderPlan {
        lang,
        claude,
        extra_engines,
        gitignore,
        claude_gitignore,
        codex_gitignore,
        navori_gitignore,
        prettierignore,
        gitattributes,
        orphaned_engine_outputs,
        pruned,
        applied,
        workspaces,
        orphaned_workspaces,
    })
}

// --- human report -------------------------------------------------------------------------------

/// `reportGitignore` (`title` is `gitignoreTitle`) and `reportPrettierIgnore`.
fn ignore_section(
    clack: Clack,
    title: &str,
    file: &IgnoreResult,
    prettier: bool,
    lang: Lang,
) -> String {
    let mut lines = vec![title.to_owned()];
    if file.skipped() {
        lines.push(format!("  ! {}  (skipped)", file.path));
        if let Some(reason) = &file.skipped_reason {
            lines.push(format!("      {reason}"));
        }
    } else if prettier && file.status == InjectStatus::Unchanged && file.entries.is_empty() {
        lines.push(format!(
            "  {} {}",
            status_symbol("unchanged"),
            i18n::prettier_ignore_already_covered(lang)
        ));
    } else {
        let status = file.status.as_str();
        lines.push(format!(
            "  {} {}  ({status})",
            status_symbol(status),
            file.path
        ));
    }
    if let Some(backup) = &file.backup_path {
        lines.push(format!("  {} {backup}", i18n::BACKUP_LABEL));
    }
    clack.message(&lines.join("\n"))
}

/// `summarize(counts)`, uncolored.
fn summarize(counts: &[(&str, usize)]) -> String {
    let count = |status: &str| {
        counts
            .iter()
            .find(|(s, _)| *s == status)
            .map_or(0, |(_, n)| *n)
    };
    let mut parts = Vec::new();
    for (status, label) in [
        ("created", "created"),
        ("updated", "updated"),
        ("user-modified-skipped", "conflict"),
        ("downgrade-skipped", "downgrade-skip"),
        ("retired-kept", "retired-kept"),
    ] {
        let n = count(status);
        if n > 0 {
            parts.push(format!("{n} {label}"));
        }
    }
    let removed = count("removed-condition-false") + count("removed-trimmed");
    if removed > 0 {
        parts.push(format!("{removed} removed"));
    }
    let unchanged = count("unchanged");
    if unchanged > 0 {
        parts.push(format!("{unchanged} unchanged"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("\u{2014} {}", parts.join(", "))
    }
}

/// The outro of `renderCommand.run`.
fn outro(clack: Clack, plan: &RenderPlan) -> String {
    let preview = plan.applied.is_none();
    let lang = plan.lang;
    let skipped = plan.skipped_files();
    let tail = if skipped > 0 {
        format!(" \u{b7} {}", i18n::render_skipped_outro(lang, skipped))
    } else {
        String::new()
    };
    let summary = summarize(&plan.status_counts());
    let message = if plan.has_pending_writes() {
        if preview {
            format!(
                "{} {summary} \u{b7} {}{tail}",
                i18n::RENDER_PREVIEW_WORD,
                i18n::render_preview_hint(lang)
            )
        } else {
            format!("{} {summary}{tail}", i18n::RENDER_DONE_WORD)
        }
    } else if skipped > 0 {
        format!("{} {summary}{tail}", i18n::render_skipped_word(lang))
    } else if preview {
        format!(
            "{} {summary} \u{b7} {}",
            i18n::render_up_to_date(lang),
            i18n::render_up_to_date_hint(lang)
        )
    } else {
        format!("{} {summary}", i18n::render_up_to_date(lang))
    };
    clack.outro(&message)
}

/// The deleted and stripped lists of a prune (`result.prunedEngineOutputs` present).
fn prune_section(clack: Clack, pruned: &PrunePlan, preview: bool, lang: Lang) -> String {
    let mark = if preview { "-" } else { "\u{2713}" };
    let lines = |paths: &[String]| -> String {
        paths
            .iter()
            .map(|path| format!("  {mark} {path}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut out = String::new();
    let stripped = pruned.stripped();
    if !stripped.is_empty() {
        if preview {
            out.push_str(&clack.warn(&i18n::render_prune_preview_stripped_outputs(
                lang,
                stripped.len(),
                &lines(&stripped),
            )));
        } else {
            out.push_str(&clack.info(&i18n::render_pruned_stripped_outputs(
                lang,
                stripped.len(),
                &lines(&stripped),
            )));
        }
    }
    if !pruned.remove.is_empty() {
        let list = lines(&pruned.remove);
        if preview {
            out.push_str(&clack.warn(&i18n::render_prune_preview_engine_outputs(
                lang,
                pruned.remove.len(),
                &list,
            )));
        } else {
            out.push_str(&clack.info(&i18n::render_pruned_engine_outputs(
                lang,
                pruned.remove.len(),
                &list,
            )));
        }
    }
    out
}

/// What the prune deliberately did NOT delete (#496), even when nothing was deleted.
fn kept_section(clack: Clack, pruned: &PrunePlan, preview: bool, lang: Lang) -> String {
    if pruned.keep.is_empty() {
        return String::new();
    }
    let list = pruned
        .keep
        .iter()
        .map(|(path, reason)| {
            format!(
                "  \u{21e1} {path} ({})",
                i18n::kept_engine_output_reason(lang, *reason)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let count = pruned.keep.len();
    clack.info(&if preview {
        i18n::render_kept_engine_outputs_preview(lang, count, &list)
    } else {
        i18n::render_kept_engine_outputs(lang, count, &list)
    })
}

/// `reportExtraEngines`.
fn extra_engines_section(clack: Clack, engines: &[ExtraEngine]) -> String {
    let mut out = String::new();
    for engine in engines {
        out.push_str(&clack.message(&format!("engine {}", engine.engine)));
        for (path, status) in engine.written() {
            out.push_str(
                &clack.message(&format!("  {} {path}  ({status})", status_symbol(status))),
            );
        }
        for skip in engine.skipped() {
            out.push_str(&clack.warn(&format!("  {}: {}", skip.rel_path, skip.reason)));
        }
        for warning in engine.warnings() {
            out.push_str(&clack.warn(&format!("  {warning}")));
        }
        if let Some(backup) = &engine.backup_path {
            out.push_str(&clack.message(&format!("  {} {backup}", i18n::BACKUP_LABEL)));
        }
    }
    out
}

/// The stdout of `navori render` (without `--json`) on `cwd`, colorless.
#[must_use]
pub fn human_report(clack: Clack, cwd: &str, plan: &RenderPlan) -> String {
    let lang = plan.lang;
    let mut out = clack.intro("navori render");
    out.push_str(&clack.message(&format!("core: {EMBEDDED_CORE}")));
    if !plan.workspaces.is_empty() && plan.claude.is_some() {
        out.push_str(&clack.message(i18n::RENDER_ROOT_LABEL));
    }
    if let Some(claude) = &plan.claude {
        out.push_str(&claude_md_section(
            clack,
            &format!("{cwd}/CLAUDE.md"),
            claude,
            plan.applied.is_none(),
            lang,
        ));
        out.extend(engine_files_section(clack, claude));
        // Spec 0043: a root skill a previous hoist left that carries something of the user's (or
        // a newer navori's) is kept, and said, not swallowed (`render.ts:1364-1368`).
        if !claude.trimmed_kept.is_empty() {
            out.push_str(&clack.warn(&i18n::workspace_trimmed_kept(
                lang,
                i18n::RENDER_ROOT_LABEL,
                claude.trimmed_kept.len(),
            )));
            for (path, reason) in &claude.trimmed_kept {
                out.push_str(&clack.message(&format!("  {path} \u{2014} {}", reason.as_str())));
            }
        }
        out.extend(lang_fallback_section(clack, claude, lang));
    }
    if let Some(backup) = plan.applied.as_ref().and_then(|a| a.backup_path.as_ref()) {
        out.push_str(&clack.message(&format!("{} {backup}", i18n::BACKUP_LABEL)));
    }
    for ws in &plan.workspaces {
        out.push_str(&clack.message(&format!(
            "{} {} ({})",
            i18n::RENDER_WORKSPACE_LABEL,
            ws.name,
            ws.path
        )));
        if let Some(claude) = &ws.claude {
            out.push_str(&claude_md_section(
                clack,
                &ws.file_path,
                claude,
                plan.applied.is_none(),
                lang,
            ));
            out.extend(engine_files_section(clack, claude));
        }
        out.push_str(&extra_engines_section(clack, &ws.extra_engines));
        if let Some(claude) = ws
            .claude
            .as_ref()
            .filter(|c| !c.language_fallbacks.is_empty())
        {
            out.push_str(&clack.warn(&i18n::render_lang_fallback_ws(
                lang,
                &ws.name,
                &claude.language_fallbacks.join(", "),
            )));
        }
        if let Some(backup) = &ws.backup_path {
            out.push_str(&clack.message(&format!("{} {backup}", i18n::BACKUP_LABEL)));
        }
        // Spec 0043 F8: one count line; only what was kept names paths.
        let skills_removed = ws.claude.as_ref().map_or(0, |c| {
            written(c)
                .iter()
                .filter(|(_, status)| *status == "removed-trimmed")
                .count()
        });
        let skills_kept = ws.claude.as_ref().map_or(0, |c| c.trimmed_kept.len());
        if skills_removed > 0 || skills_kept > 0 {
            out.push_str(&clack.message(&i18n::workspace_skills_trimmed(
                lang,
                &ws.name,
                skills_removed,
                skills_kept,
            )));
        }
        if !ws.trimmed.is_empty() {
            out.push_str(&clack.message(&i18n::workspace_trimmed(
                lang,
                &ws.name,
                ws.trimmed.len(),
            )));
        }
        if !ws.trimmed_kept.is_empty() {
            out.push_str(&clack.warn(&i18n::workspace_trimmed_kept(
                lang,
                &ws.name,
                ws.trimmed_kept.len(),
            )));
            for (path, reason) in &ws.trimmed_kept {
                out.push_str(&clack.message(&format!("  {path} \u{2014} {}", reason.as_str())));
            }
        }
    }
    if !plan.orphaned_workspaces.is_empty() {
        let list = plan
            .orphaned_workspaces
            .iter()
            .map(|w| format!("  \u{21e1} {w}"))
            .collect::<Vec<_>>()
            .join("\n");
        out.push_str(&clack.warn(&i18n::render_orphaned_workspaces(
            lang,
            plan.orphaned_workspaces.len(),
            &list,
        )));
    }
    out.push_str(&extra_engines_section(clack, &plan.extra_engines));
    let gitignore_title = i18n::render_gitignore_title(lang);
    for file in [
        &plan.gitignore,
        &plan.claude_gitignore,
        &plan.codex_gitignore,
        &plan.navori_gitignore,
    ]
    .into_iter()
    .flatten()
    {
        out.push_str(&ignore_section(clack, gitignore_title, file, false, lang));
    }
    if let Some(file) = &plan.prettierignore {
        out.push_str(&ignore_section(
            clack,
            i18n::render_prettier_ignore_title(lang),
            file,
            true,
            lang,
        ));
    }
    if let Some(file) = &plan.gitattributes {
        out.push_str(&ignore_section(clack, ".gitattributes", file, false, lang));
    }
    if let Some(pruned) = &plan.pruned {
        out.push_str(&prune_section(clack, pruned, plan.applied.is_none(), lang));
    } else if !plan.orphaned_engine_outputs.is_empty() {
        let lines: Vec<String> = plan
            .orphaned_engine_outputs
            .iter()
            .flat_map(|(engine, paths)| {
                paths
                    .iter()
                    .map(move |path| format!("  \u{21e1} {path} ({engine})"))
            })
            .collect();
        out.push_str(&clack.warn(&i18n::render_orphaned_engine_outputs(
            lang,
            lines.len(),
            &lines.join("\n"),
        )));
    }
    if let Some(pruned) = &plan.pruned {
        out.push_str(&kept_section(clack, pruned, plan.applied.is_none(), lang));
    }
    let downgrades: Vec<_> = plan
        .claude
        .iter()
        .chain(plan.workspaces.iter().filter_map(|w| w.claude.as_ref()))
        .flat_map(|c| &c.downgrades)
        .collect();
    out.extend(downgrades_section(clack, &downgrades, lang));
    for (file, after) in plan.applied.iter().flat_map(|a| &a.budget_crossed) {
        out.push_str(&clack.warn(&i18n::render_doc_budget_crossed(
            lang,
            file,
            after.managed_words - after.unbudgeted_words,
            after.ceiling,
        )));
    }
    out.push_str(&outro(clack, plan));
    out
}

// --- --json -------------------------------------------------------------------------------------

fn object(entries: Vec<(&str, JsValue)>) -> JsValue {
    let mut object = JsObject::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    JsValue::Object(object)
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> JsValue {
    JsValue::Array(items.into_iter().map(JsValue::string).collect())
}

fn number(n: usize) -> JsValue {
    JsValue::Number(n as f64)
}

fn ignore_json(file: Option<&IgnoreResult>, prettier: bool) -> JsValue {
    let Some(file) = file else {
        return JsValue::Null;
    };
    let mut entries = vec![
        ("path", JsValue::string(&file.path)),
        ("status", JsValue::string(file.status.as_str())),
    ];
    if prettier {
        entries.push(("entries", strings(file.entries.iter().map(String::as_str))));
    }
    entries.push(("backupPath", nullable(file.backup_path.as_deref())));
    object(entries)
}

/// `skipped.map((s) => ({ path, reason }))`.
fn skipped_json<'a>(skipped: impl IntoIterator<Item = &'a SkippedFile>) -> JsValue {
    JsValue::Array(
        skipped
            .into_iter()
            .map(|s| {
                object(vec![
                    ("path", JsValue::string(&s.rel_path)),
                    ("reason", JsValue::string(&s.reason)),
                ])
            })
            .collect(),
    )
}

fn nullable(text: Option<&str>) -> JsValue {
    text.map_or(JsValue::Null, JsValue::string)
}

/// The keys a root and a workspace share: `filePath` to `backupPath`.
fn scope_json(
    file_path: &str,
    claude: Option<&ClaudeEnginePlan>,
    changed: bool,
    backup: Option<&str>,
) -> Vec<(&'static str, JsValue)> {
    vec![
        ("filePath", JsValue::string(file_path)),
        ("changed", JsValue::Bool(changed)),
        (
            "entries",
            JsValue::Array(
                claude
                    .into_iter()
                    .flat_map(|c| &c.claude_md_entries)
                    .map(|(id, status)| {
                        object(vec![
                            ("id", JsValue::string(id)),
                            ("status", JsValue::string(status.as_str())),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "written",
            JsValue::Array(
                claude
                    .into_iter()
                    .flat_map(written)
                    .map(|(path, status)| {
                        object(vec![
                            ("path", JsValue::string(path)),
                            ("status", JsValue::string(status)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "skipped",
            skipped_json(claude.map_or(&[][..], |c| c.skipped.as_slice())),
        ),
        (
            "unchangedFiles",
            number(claude.map_or(0, unchanged_engine_files)),
        ),
        (
            "languageFallbacks",
            strings(
                claude
                    .into_iter()
                    .flat_map(|c| &c.language_fallbacks)
                    .map(String::as_str),
            ),
        ),
        ("backupPath", nullable(backup)),
    ]
}

/// `extraEngines.map(engineJson)`.
fn extra_engines_json(engines: &[ExtraEngine]) -> JsValue {
    JsValue::Array(
        engines
            .iter()
            .map(|engine| {
                object(vec![
                    ("engine", JsValue::string(&engine.engine)),
                    (
                        "written",
                        JsValue::Array(
                            engine
                                .written()
                                .into_iter()
                                .map(|(path, status)| {
                                    object(vec![
                                        ("path", JsValue::string(path)),
                                        ("status", JsValue::string(status)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    ("skipped", skipped_json(engine.skipped())),
                    (
                        "warnings",
                        strings(engine.warnings().iter().map(String::as_str)),
                    ),
                    ("backupPath", nullable(engine.backup_path.as_deref())),
                ])
            })
            .collect(),
    )
}

/// `buildRenderJson(result, preview, provenance)` on `cwd`, the value `--json` prints.
#[must_use]
pub fn render_json(cwd: &str, plan: &RenderPlan) -> JsValue {
    let claude = plan.claude.as_ref();
    let root = object(scope_json(
        &format!("{cwd}/CLAUDE.md"),
        claude,
        plan.claude_changed(),
        plan.applied.as_ref().and_then(|a| a.backup_path.as_deref()),
    ));
    let workspaces = JsValue::Array(
        plan.workspaces
            .iter()
            .map(|w| {
                let mut entries = vec![
                    ("name", JsValue::string(&w.name)),
                    ("path", JsValue::string(&w.path)),
                ];
                let changed = w.claude.as_ref().is_some_and(|c| !written(c).is_empty());
                entries.extend(scope_json(
                    &w.file_path,
                    w.claude.as_ref(),
                    changed,
                    w.backup_path.as_deref(),
                ));
                entries.push(("extraEngines", extra_engines_json(&w.extra_engines)));
                entries.push(("trimmed", strings(w.trimmed.iter().map(String::as_str))));
                entries.push((
                    "trimmedKept",
                    JsValue::Array(
                        w.trimmed_kept
                            .iter()
                            .map(|(path, reason)| {
                                object(vec![
                                    ("path", JsValue::string(path)),
                                    ("reason", JsValue::string(reason.as_str())),
                                ])
                            })
                            .collect(),
                    ),
                ));
                object(entries)
            })
            .collect(),
    );
    let orphaned = JsValue::Array(
        plan.orphaned_engine_outputs
            .iter()
            .map(|(engine, paths)| {
                object(vec![
                    ("engine", JsValue::string(engine)),
                    ("paths", strings(paths.iter().map(String::as_str))),
                ])
            })
            .collect(),
    );
    let extra_engines = extra_engines_json(&plan.extra_engines);
    let downgrades = JsValue::Array(
        claude
            .into_iter()
            .chain(plan.workspaces.iter().filter_map(|w| w.claude.as_ref()))
            .flat_map(|c| &c.downgrades)
            .map(|d| {
                object(vec![
                    ("id", JsValue::string(&d.id)),
                    ("fromVersion", JsValue::string(&d.from_version)),
                    ("toVersion", JsValue::string(&d.to_version)),
                ])
            })
            .collect(),
    );
    let summary = object(
        plan.status_counts()
            .into_iter()
            .map(|(status, n)| (status, number(n)))
            .collect(),
    );
    let mut json = object(vec![
        ("command", JsValue::string("render")),
        ("ok", JsValue::Bool(true)),
        (
            "mode",
            JsValue::string(if plan.applied.is_some() {
                "apply"
            } else {
                "preview"
            }),
        ),
        ("coreRoot", JsValue::string(EMBEDDED_CORE)),
        ("bundled", JsValue::Bool(true)),
        ("staleCore", JsValue::Null),
        ("root", root),
        ("workspaces", workspaces),
        ("extraEngines", extra_engines),
        (
            "orphanedWorkspaces",
            strings(plan.orphaned_workspaces.iter().map(String::as_str)),
        ),
        ("orphanedEngineOutputs", orphaned),
        (
            "prunedEngineOutputs",
            strings(
                plan.pruned
                    .iter()
                    .flat_map(|p| p.remove.iter().map(String::as_str)),
            ),
        ),
        // #1604 (`commands/render.ts:1847`): files a prune kept without their managed blocks.
        (
            "strippedEngineOutputs",
            strings(
                plan.pruned
                    .iter()
                    .flat_map(|p| p.strip.iter().map(|(rel, _)| rel.as_str())),
            ),
        ),
        (
            "keptEngineOutputs",
            JsValue::Array(
                plan.pruned
                    .iter()
                    .flat_map(|p| &p.keep)
                    .map(|(path, reason)| {
                        object(vec![
                            ("path", JsValue::string(path)),
                            ("reason", JsValue::string(reason.as_str())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("gitignore", ignore_json(plan.gitignore.as_ref(), false)),
        (
            "claudeGitignore",
            ignore_json(plan.claude_gitignore.as_ref(), false),
        ),
        (
            "codexGitignore",
            ignore_json(plan.codex_gitignore.as_ref(), false),
        ),
        (
            "navoriGitignore",
            ignore_json(plan.navori_gitignore.as_ref(), false),
        ),
        (
            "prettierignore",
            ignore_json(plan.prettierignore.as_ref(), true),
        ),
        ("downgrades", downgrades),
        ("summary", summary),
        ("pending", JsValue::Bool(plan.has_pending_writes())),
    ]);
    // Only under `win32`: without it the report is exactly what it was.
    if let (JsValue::Object(object), Some(file)) = (&mut json, plan.gitattributes.as_ref()) {
        object.insert("gitattributes", ignore_json(Some(file), false));
    }
    json
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn config(harness: &str) -> Config {
        let text = format!(
            r#"{{"name":"demo","preset":"custom","engines":["claude","codex"],"harnessVersion":"0.0.0",
            "monorepo":{{"enabled":true,"tool":"pnpm","workspaceHarness":"{harness}","workspaces":[
              {{"name":"api","path":"apps/api","libraries":["hono"]}},
              {{"name":"web","path":"apps/web"}}]}}}}"#
        );
        crate::config::read(text.as_bytes()).expect("config parses")
    }

    fn decision(harness: &str) -> EngineDecision {
        engine_decision(SkillEngine::Claude, harness)
    }

    fn engine_decision(engine: SkillEngine, harness: &str) -> EngineDecision {
        let dir = std::env::temp_dir().join(format!(
            "navori-0078-{engine:?}-{harness}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("fixture dir");
        let config = config(harness);
        let declared = enabled_workspaces(&config.data);
        let existing: Vec<_> = declared
            .iter()
            .cloned()
            .map(|workspace| {
                let cwd = dir.join(&workspace.path);
                let ws_config = Config {
                    data: effective_config_for_workspace(&config.data, &workspace),
                    warnings: Vec::new(),
                };
                let context = build_monorepo_context(&config.data, &workspace);
                (workspace, cwd, ws_config, context)
            })
            .collect();
        let out = decide_engine_skills(
            engine,
            &DiskView(&dir),
            &config,
            &dir,
            &existing,
            &declared,
            true,
        )
        .expect("decides");
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    #[test]
    fn root_hoists_a_workspace_library_under_its_own_id() {
        let out = decision("root");
        let hoisted: Vec<_> = out
            .root_hoist
            .skills
            .iter()
            .map(|h| h.id.as_str())
            .collect();
        assert_eq!(hoisted, ["hono"]);
        let hono = &out.root_hoist.skills[0];
        assert_eq!(
            (hono.unit.id.as_str(), hono.unit.managed_id.as_str()),
            ("hono", "hono")
        );
        assert_eq!(hono.workspace_name, None);
        // The workspace stops writing it once the root holds it.
        assert!(out.omitted_of("apps/api").contains("hono"));
    }

    #[test]
    fn full_hoists_nothing_but_names_the_dirs_a_hoist_may_have_left() {
        let out = decision("full");
        assert!(out.root_hoist.skills.is_empty());
        assert!(out.omitted_of("apps/api").is_empty());
        let candidates: Vec<_> = out
            .root_hoist
            .prune_candidates
            .iter()
            .map(|h| (h.id.as_str(), h.workspace_name.as_deref()))
            .collect();
        assert_eq!(candidates, [("hono", None), ("api-hono", Some("api"))]);
    }

    #[test]
    fn codex_under_root_hoists_the_library_and_omits_it_from_the_workspace() {
        let out = engine_decision(SkillEngine::Codex, "root");
        assert_eq!(
            out.root_hoist
                .skills
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            ["hono"]
        );
        assert!(out.omitted_of("apps/api").contains("hono"));
    }

    #[test]
    fn codex_treats_minimal_like_full() {
        let minimal = engine_decision(SkillEngine::Codex, "minimal");
        let full = engine_decision(SkillEngine::Codex, "full");
        for out in [&minimal, &full] {
            assert!(out.root_hoist.skills.is_empty());
            assert!(out.omitted_of("apps/api").is_empty());
        }
        let ids = |out: &EngineDecision| -> Vec<String> {
            out.root_hoist
                .prune_candidates
                .iter()
                .map(|h| h.id.clone())
                .collect()
        };
        assert_eq!(ids(&minimal), ["hono", "api-hono"]);
        assert_eq!(ids(&minimal), ids(&full));
    }

    #[test]
    fn a_workspace_claude_md_is_named_by_its_normalized_path() {
        assert_eq!(workspace_claude_md("apps/api"), "apps/api/CLAUDE.md");
        assert_eq!(workspace_claude_md("./apps/api/"), "apps/api/CLAUDE.md");
    }
}
