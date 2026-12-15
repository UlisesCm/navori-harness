//! `navori sync` (`commands/sync.ts`, spec 0058 T29, spec 0059 T21, spec 0078 E2 F4), over a root
//! and, in a monorepo, every workspace that exists on disk, or only the one `--workspace` names.
//!
//! The run resolves its targets once (`resolveSyncTargets`): the root labelled `root` and each
//! workspace labelled `workspace:<name>`, a declared workspace missing on disk going to
//! `orphanedWorkspaces` (#230). It plans every configured engine of every target in preview through
//! the render's shared target ([`plan_target`]), reports it, and with `--apply`/`--yes` plans again
//! with the bulk resolution (`--accept-new` overwrites every conflicting `CLAUDE.md` block through
//! `forceIds`; `--keep-mine` keeps them, which is what the engine does anyway) and commits it as
//! `render` does: Claude, then each other engine in config order, target after target. The apply is
//! split in two (B2): [`prepare_all`] plans every target and decides every delegation, and only then
//! does [`commit_all`] write, so a target that delegates leaves the disk as it was.
//! `--accept-new-files` first writes the rendered version of every whole file that kept its marker
//! (`applyFileResolutions`, with its own backup per target), each recomposed with the plugin hook
//! extensions that target it. Sync writes no ignore file and touches no registry, never prunes
//! the copies of a workspace's omitted skills and never hands the root's Claude a prune candidate.
//!
//! Accepting a file the TS cannot bind to its prepared apply (a prose engine's file, or one that is
//! not an observed destination) makes the TS throw; that run is the TS's, decided before any
//! output.
//!
//! A run that reaches a prompt (`p.select`, `p.confirm`) returns [`SyncRun::Ask`] with the questions
//! as data, over one target or several: the conflicts of every target in one flat list, each labelled
//! with its target (`root`, `workspace:<name>`) in its header (`sync.ts:1050`, `:1094`), and
//! [`resume`] plans every target again and forces the answered blocks per label
//! (`buildBulkResolutions`). Every target is planned and every delegation decided before the first
//! question, so a delegation never follows a question.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::commit::{CommitError, CommitInput, commit_writes};
use crate::config::{Config, HarnessRecord, effective_config, record_harness_version};
use crate::contain::{self, Kind};
use crate::diff::format_line_diff;
use crate::fs::write_file_atomic;
use crate::i18n;
use crate::js_json::{JsObject, JsValue};
use crate::markers::{CommentStyle, InjectStatus, extract_managed_content};
use crate::render::block_plan::{AssetStatus, PlanAsset};
use crate::render::claude::ClaudeEnginePlan;
use crate::render::claude_md::has_monorepo_workspaces;
use crate::render::codex_hooks::codex_hook_extension_target;
use crate::render::collect::DiskView;
use crate::render::collect::{PendingWrite, RepoView, SkippedFile};
use crate::render::command::{
    Apply, RenderError, RenderOptions, TargetPlan, TargetScope, WorkspaceTarget,
    append_codex_trust_hints_at, commit_target, decide_engine_skills, plan_target,
    push_target_mutations, workspace_target,
};
use crate::render::context::Lang;
use crate::render::monorepo::{
    FilterError, MonorepoContext, Workspace, WorkspaceMode, enabled_workspaces, find_workspace,
    workspace_harness,
};
use crate::render::plugins::load_enabled_plugins;
use crate::render::report::{Clack, status_symbol, written};
use crate::render::sub_blocks::{SubBlockCtx, SubBlocks, apply_hook_extension};
use crate::render::trimmed::is_trimmed_harness;
use crate::render::workspace_skills::{
    RootHoist, SkillEngine, WorkspaceHarness, WorkspaceSkillsOption,
};

/// `CONFLICT_DIFF_MAX_LINES`.
pub const CONFLICT_DIFF_MAX_LINES: usize = 6;

/// The flags a native `sync` honors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncFlags {
    /// `--dry-run`.
    pub dry_run: bool,
    /// `--apply`.
    pub apply: bool,
    /// `--yes`.
    pub yes: bool,
    /// `--json`.
    pub json: bool,
    /// `--accept-new`.
    pub accept_new: bool,
    /// `--keep-mine`.
    pub keep_mine: bool,
    /// `--accept-new-files`.
    pub accept_new_files: bool,
    /// `--interactive`: with conflicts, straight to the resolver, with no gate.
    pub interactive: bool,
}

impl SyncFlags {
    /// The bulk mode, `None` when neither flag is set.
    #[must_use]
    pub const fn bulk(&self) -> Option<&'static str> {
        if self.accept_new {
            Some("accept-new")
        } else if self.keep_mine {
            Some("keep-mine")
        } else {
            None
        }
    }
}

/// One conflict (`Conflict`) with the bodies the interactive resolver shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    /// The target the conflict belongs to: `root` or `workspace:<name>`.
    pub label: String,
    /// `CLAUDE.md (<id>)` or the file's path, behind `[label] ` outside the root.
    pub path: String,
    /// Why.
    pub reason: String,
    /// A `CLAUDE.md` block (`true`) or a whole file.
    pub block: bool,
    /// `resolvableOf(c) === "bulk"`.
    pub bulk: bool,
    /// A whole file only `--interactive` can replace (`markerlessResolution`).
    pub markerless: bool,
    /// The file, relative to the root (whole files only).
    pub rel_path: String,
    /// The bytes on disk the diff was shown against (`resolution.basis`).
    pub basis: Option<String>,
    /// `resolution.chmodExec`.
    pub chmod_exec: bool,
    /// The non-Claude engine that skipped the file; `None` for Claude's.
    pub engine: Option<String>,
    /// The block id (`CLAUDE.md` blocks only; empty for whole files).
    pub id: String,
    /// The managed content on disk of a block (`extractManagedContent`, empty when absent).
    pub actual: Option<String>,
    /// What an accepted answer writes: a block's rendered body, or a whole file's `resolution`
    /// or `markerlessResolution` content.
    pub proposed: Option<String>,
}

/// What a gate answer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateAnswer {
    /// "Apply changes?" answered yes (the gate with no conflicts).
    Proceed,
    /// `skip-conflicts`: apply what does not conflict, keep every edit.
    Skip,
    /// `interactive`: resolve block by block, then file by file.
    Interactive,
    /// `abort`, or "Apply changes?" answered no: nothing is written.
    Abort,
}

/// The first question of an interactive run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncGate {
    /// `--interactive` with conflicts: no gate, the resolver runs.
    None,
    /// `p.select(conflictPrompt)`: the choices offered, in order, with their labels. `interactive`
    /// is offered only when something is resolvable.
    Select {
        /// The prompt.
        message: String,
        /// The choice each label stands for; the first one is what Enter takes.
        choices: Vec<(GateAnswer, String)>,
    },
    /// `p.confirm(applyChanges)`: no conflicts, only pending writes. Default no (spec 0067, a
    /// declared divergence from the TS's yes).
    Confirm {
        /// The prompt.
        message: String,
    },
}

/// One resolver question: the preamble printed before it and a keep/accept select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverQuestion {
    /// Already formatted clack output (header, legend, diff, markerless warning).
    pub preamble: String,
    /// The prompt.
    pub message: String,
    /// The label of "keep mine", the option Enter takes.
    pub keep: String,
    /// The label of "accept new".
    pub accept: String,
}

/// Everything the CLI asks, as data. The core never touches the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncQuestions {
    /// The first question.
    pub gate: SyncGate,
    /// One per conflicting `CLAUDE.md` block, in order; asked only when the run goes interactive.
    pub blocks: Vec<ResolverQuestion>,
    /// One per whole file an answer can resolve, in order; asked after the blocks.
    pub files: Vec<ResolverQuestion>,
}

/// The answers to [`SyncQuestions`]. Only [`resume`] turns them into writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncAnswers {
    /// The gate; [`GateAnswer::Interactive`] when the gate is [`SyncGate::None`].
    pub gate: GateAnswer,
    /// Per block question, `true` to accept the new version. Read only when interactive.
    pub accept_blocks: Vec<bool>,
    /// Per file question, `true` to accept the new version. Read only when interactive.
    pub accept_files: Vec<bool>,
}

/// What [`resume`] needs from the run that asked; opaque to the CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncResume {
    flags: SyncFlags,
    conflicts: Vec<SyncConflict>,
    /// `--workspace`, so the way back resolves the same targets.
    workspace: Option<String>,
}

/// What a native `sync` printed and how it ended, or the TS's turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncRun {
    /// The run reached a branch only the TS answers; nothing was printed or written.
    Delegate,
    /// The run stops to ask: nothing was written. Print `stdout`, ask `questions`, and with every
    /// answer call [`resume`]. Esc, Ctrl-C, end of input or abort: never call it.
    Ask {
        /// Everything for stdout so far, to print before the first question.
        stdout: String,
        /// The gate and the resolver.
        questions: SyncQuestions,
        /// The way back in.
        resume: Box<SyncResume>,
    },
    /// The run finished.
    Done {
        /// Everything for stdout.
        stdout: String,
        /// Lines for stderr after the config warnings.
        stderr: String,
        /// Exit code.
        code: u8,
    },
}

/// `SyncTarget`: one directory the run renders, with the options its engines are planned under.
struct SyncTarget {
    /// `root` or `workspace:<name>`.
    label: String,
    /// The directory the target writes under.
    cwd: PathBuf,
    /// The workspace and its place in the tree; `None` for the root.
    workspace: Option<(Workspace, MonorepoContext)>,
    /// The root's config, or the workspace's effective one.
    config: Config,
    /// What the engines are planned with, without the blocks to force.
    options: RenderOptions,
}

impl SyncTarget {
    /// `target.label === "root"`.
    fn is_root(&self) -> bool {
        self.workspace.is_none()
    }

    /// The target's place for [`plan_target`] and [`commit_target`].
    fn scope<'a>(&'a self, repo_root: &'a Path) -> TargetScope<'a> {
        TargetScope {
            cwd: &self.cwd,
            repo_root,
            workspace: self.workspace.as_ref().map(|(w, _)| w),
            context: self.workspace.as_ref().map(|(_, c)| c),
        }
    }

    /// Runs `f` over what the target sees on disk: the run's view for the root, the workspace's
    /// own directory for a workspace.
    fn read<R>(&self, root: &dyn RepoView, f: impl FnOnce(&dyn RepoView) -> R) -> R {
        if self.is_root() {
            f(root)
        } else {
            f(&DiskView(&self.cwd))
        }
    }

    /// `[label] ` outside the root (`collectTargetConflicts`).
    fn prefix(&self) -> String {
        if self.is_root() {
            String::new()
        } else {
            format!("[{}] ", self.label)
        }
    }
}

/// `resolveSyncTargets`' answer.
enum Resolved {
    /// The targets, root first, and the declared workspaces missing on disk (#230).
    Targets {
        targets: Vec<SyncTarget>,
        orphaned: Vec<String>,
    },
    /// `--workspace` that cannot match.
    Refused(FilterError),
}

/// What a run holds once its targets are resolved.
struct Run<'a> {
    view: &'a dyn RepoView,
    config: &'a Config,
    repo_root: &'a Path,
    targets: Vec<SyncTarget>,
    orphaned: Vec<String>,
}

/// `resolveSyncTargets(cwd, config, workspaceFilter)` (`sync.ts:534-643`): the root plus every
/// declared workspace that exists, or the one workspace `--workspace` names. Taken once, before any
/// target is planned, so the preview and the apply start from the same decisions.
///
/// The root's Claude receives what the workspaces hand up but no prune candidate (`sync.ts:607`):
/// deleting is `render`'s, with a preview. Codex does receive them, which only makes its own orphan
/// scan pristine-gated. A workspace never deletes the copies of the skills it omits (`prune:
/// false`).
///
/// # Errors
/// [`RenderError::Delegate`] where a decision cannot be given (the config's `workspaceHarness` is
/// unknown, a hoist's source is not in the pool of plans, a skill's bytes cannot be rebuilt).
fn resolve_targets(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    workspace: Option<&str>,
) -> Result<Resolved, RenderError> {
    let declared = enabled_workspaces(&config.data);
    let only = match workspace {
        Some(name) => match find_workspace(&config.data, name) {
            Ok(found) => Some(found),
            Err(error) => return Ok(Resolved::Refused(error)),
        },
        None => None,
    };
    let root = SyncTarget {
        label: "root".to_owned(),
        cwd: repo_root.to_path_buf(),
        workspace: None,
        config: config.clone(),
        options: RenderOptions::default(),
    };
    // Without workspaces the run is the root alone, as it always was.
    if !has_monorepo_workspaces(&config.data) && only.is_none() {
        return Ok(Resolved::Targets {
            targets: vec![root],
            orphaned: Vec::new(),
        });
    }
    let mode = workspace_harness(&config.data);
    if !declared.is_empty() && !matches!(mode.as_str(), "full" | "minimal" | "root") {
        return Err(RenderError::Delegate);
    }
    let trimmed_mode = is_trimmed_harness(&config.data);
    let harness_scope = WorkspaceHarness::parse(&mode);
    let workspaces = match &only {
        Some(found) => WorkspaceMode::Only(found.name.clone()),
        None => WorkspaceMode::Full,
    };
    let mut existing: Vec<WorkspaceTarget> = Vec::new();
    let mut orphaned = Vec::new();
    for ws in declared.iter().cloned() {
        // #230: a declared workspace missing on disk is reported, never recreated.
        if !repo_root.join(&ws.path).exists() {
            if only.is_none() {
                orphaned.push(ws.path);
            }
            continue;
        }
        existing.push(workspace_target(config, repo_root, ws));
    }
    // Spec 0043: decided once. Under `--workspace` no root is rendered, so only what the root has
    // on disk counts (`rootRendered: false`). Claude acts on `minimal` and `root`, and under `full`
    // nothing is omitted or hoisted; Codex leaves `minimal` as it was, but names the root dirs a
    // previous hoist may have left in every mode a root is rendered.
    let engines = engines_of(&config.data);
    let has_claude = engines.iter().any(|e| e == "claude");
    let has_codex = engines.iter().any(|e| e == "codex");
    let root_rendered = only.is_none();
    let claude = if has_claude && !existing.is_empty() && trimmed_mode {
        Some(decide_engine_skills(
            SkillEngine::Claude,
            view,
            config,
            repo_root,
            &existing,
            &declared,
            root_rendered,
        )?)
    } else {
        None
    };
    let codex = if has_codex && !existing.is_empty() && (root_rendered || mode == "root") {
        Some(decide_engine_skills(
            SkillEngine::Codex,
            view,
            config,
            repo_root,
            &existing,
            &declared,
            root_rendered,
        )?)
    } else {
        None
    };
    let workspace_target_of = |(ws, cwd, ws_config, context): WorkspaceTarget| {
        let omitted = |decision: &Option<crate::render::command::EngineDecision>| {
            decision
                .as_ref()
                .map(|d| d.omitted_of(&ws.path))
                .unwrap_or_default()
        };
        let options = if trimmed_mode {
            RenderOptions {
                workspaces: workspaces.clone(),
                harness_scope,
                workspace_skills: Some(WorkspaceSkillsOption {
                    omitted: omitted(&claude),
                    prune: false,
                }),
                codex_workspace_skills: Some(WorkspaceSkillsOption {
                    omitted: omitted(&codex),
                    prune: false,
                }),
                ..RenderOptions::default()
            }
        } else {
            RenderOptions {
                workspaces: workspaces.clone(),
                ..RenderOptions::default()
            }
        };
        SyncTarget {
            label: format!("workspace:{}", ws.name),
            cwd,
            workspace: Some((ws, context)),
            config: ws_config,
            options,
        }
    };
    let targets = match only {
        // `--workspace` is rendered even when its directory is gone: asking by name is on purpose.
        Some(found) => vec![workspace_target_of(workspace_target(
            config, repo_root, found,
        ))],
        None => {
            let root = SyncTarget {
                options: RenderOptions {
                    workspaces: workspaces.clone(),
                    root_hoist: Some(RootHoist {
                        skills: claude
                            .as_ref()
                            .map(|d| d.root_hoist.skills.clone())
                            .unwrap_or_default(),
                        // C5: `pruneCandidates: []`, whatever the decision found.
                        prune_candidates: Vec::new(),
                    }),
                    codex_root_hoist: Some(
                        codex
                            .as_ref()
                            .map(|d| d.root_hoist.clone())
                            .unwrap_or_default(),
                    ),
                    ..RenderOptions::default()
                },
                ..root
            };
            std::iter::once(root)
                .chain(existing.into_iter().map(workspace_target_of))
                .collect()
        }
    };
    Ok(Resolved::Targets { targets, orphaned })
}

/// The engines a config enables, `claude` alone by default.
fn engines_of(config: &JsValue) -> Vec<String> {
    match config {
        JsValue::Object(root) => match root.get("engines") {
            Some(JsValue::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    JsValue::String(s) => s.to_rust(),
                    _ => None,
                })
                .collect(),
            _ => vec!["claude".to_owned()],
        },
        _ => vec!["claude".to_owned()],
    }
}

/// The blocks each target overwrites (`forceIds` of `buildBulkResolutions`), by label.
type Forced = BTreeMap<String, BTreeSet<String>>;

impl<'a> Run<'a> {
    /// Resolves the targets of `workspace` (`--workspace`), or the whole monorepo.
    fn resolve(
        view: &'a dyn RepoView,
        config: &'a Config,
        repo_root: &'a Path,
        workspace: Option<&str>,
    ) -> Result<Result<Self, FilterError>, RenderError> {
        Ok(match resolve_targets(view, config, repo_root, workspace)? {
            Resolved::Refused(error) => Err(error),
            Resolved::Targets { targets, orphaned } => Ok(Self {
                view,
                config,
                repo_root,
                targets,
                orphaned,
            }),
        })
    }

    /// `renderSyncTarget`'s plan of one target: nothing is written.
    fn plan_one(
        &self,
        target: &SyncTarget,
        force_ids: BTreeSet<String>,
    ) -> Result<TargetPlan, RenderError> {
        let options = RenderOptions {
            force_ids,
            ..target.options.clone()
        };
        let scope = target.scope(self.repo_root);
        target.read(self.view, |view| {
            plan_target(view, &target.config, &scope, &options)
        })
    }

    /// Every target planned, in order, with the blocks it forces.
    fn plan_all(&self, forced: &Forced) -> Result<Vec<TargetPlan>, RenderError> {
        self.targets
            .iter()
            .map(|t| self.plan_one(t, forced.get(&t.label).cloned().unwrap_or_default()))
            .collect()
    }

    /// `renderSyncTarget(target, true)` for every target: the dry-run commit appends the Codex
    /// trust hint too.
    fn preview(&self) -> Result<Vec<TargetPlan>, RenderError> {
        let mut plans = self.plan_all(&Forced::new())?;
        for (target, plan) in self.targets.iter().zip(&mut plans) {
            append_codex_trust_hints_at(
                &target.config,
                self.repo_root,
                &target.cwd,
                &mut plan.extra_engines,
            )?;
        }
        Ok(plans)
    }

    /// Runs `f` over what the target `label` sees on disk.
    fn read_at<R>(&self, label: &str, f: impl FnOnce(&dyn RepoView) -> R) -> Option<R> {
        let target = self.targets.iter().find(|t| t.label == label)?;
        Some(target.read(self.view, f))
    }

    /// `buildBulkResolutions(plans, "accept-new")`.
    fn accept_new(&self, plans: &[TargetPlan]) -> Forced {
        self.targets
            .iter()
            .zip(plans)
            .filter_map(|(target, plan)| {
                let ids = accept_new_ids(plan);
                (!ids.is_empty()).then(|| (target.label.clone(), ids))
            })
            .collect()
    }

    /// `collectAllConflicts`.
    fn conflicts(&self, plans: &[TargetPlan]) -> Vec<SyncConflict> {
        self.targets
            .iter()
            .zip(plans)
            .flat_map(|(target, plan)| {
                target.read(self.view, |view| {
                    conflicts(&target.label, &target.prefix(), plan, view)
                })
            })
            .collect()
    }

    /// `stillMatchesBasis` of the conflict's target.
    fn still_matches(&self, conflict: &SyncConflict) -> bool {
        self.read_at(&conflict.label, |view| still_matches(view, conflict))
            .unwrap_or(false)
    }
}

/// `countTargetWrites(plan)`.
fn target_writes(plan: &TargetPlan) -> usize {
    plan.claude.as_ref().map_or(0, |c| written(c).len())
        + plan
            .extra_engines
            .iter()
            .map(|e| e.written().len())
            .sum::<usize>()
}

fn file_conflict(
    label: &str,
    prefix: &str,
    skip: &SkippedFile,
    view: &dyn RepoView,
    engine: Option<&str>,
) -> SyncConflict {
    SyncConflict {
        label: label.to_owned(),
        path: engine.map_or_else(
            || format!("{prefix}{}", skip.rel_path),
            |engine| format!("{prefix}[{engine}] {}", skip.rel_path),
        ),
        reason: skip.reason.clone(),
        block: false,
        bulk: skip.resolution.is_some(),
        markerless: skip.markerless_resolution.is_some(),
        rel_path: skip.rel_path.clone(),
        basis: view.read_regular(&skip.rel_path),
        chmod_exec: skip.chmod_exec,
        engine: engine.map(str::to_owned),
        id: String::new(),
        actual: None,
        proposed: skip
            .resolution
            .clone()
            .or_else(|| skip.markerless_resolution.clone()),
    }
}

/// `collectTargetConflicts` of one target, `prefix` being `[label] ` outside the root.
fn conflicts(
    label: &str,
    prefix: &str,
    target: &TargetPlan,
    view: &dyn RepoView,
) -> Vec<SyncConflict> {
    let mut out = Vec::new();
    let Some(plan) = &target.claude else {
        return extra_conflicts(label, prefix, target, view, out);
    };
    let on_disk = view.read("CLAUDE.md").unwrap_or_default();
    for (id, status) in &plan.claude_md_entries {
        if *status == AssetStatus::Inject(InjectStatus::UserModifiedSkipped) {
            let proposed = plan
                .claude_md_plan
                .iter()
                .find(|e| e.asset.id() == id)
                .and_then(|e| e.new_content.clone())
                .unwrap_or_default();
            out.push(SyncConflict {
                label: label.to_owned(),
                path: format!("{prefix}CLAUDE.md ({id})"),
                reason: "managed block edited".to_owned(),
                block: true,
                bulk: true,
                markerless: false,
                rel_path: String::new(),
                basis: None,
                chmod_exec: false,
                engine: None,
                id: id.clone(),
                actual: Some(
                    extract_managed_content(&on_disk, id, CommentStyle::Html).unwrap_or_default(),
                ),
                proposed: Some(proposed),
            });
        }
    }
    for skip in &plan.skipped {
        if skip.status == Some(InjectStatus::UserModifiedSkipped) {
            out.push(file_conflict(label, prefix, skip, view, None));
        }
    }
    extra_conflicts(label, prefix, target, view, out)
}

fn extra_conflicts(
    label: &str,
    prefix: &str,
    target: &TargetPlan,
    view: &dyn RepoView,
    mut out: Vec<SyncConflict>,
) -> Vec<SyncConflict> {
    for engine in &target.extra_engines {
        for skip in engine.skipped() {
            if skip.status == Some(InjectStatus::UserModifiedSkipped) {
                out.push(file_conflict(
                    label,
                    prefix,
                    skip,
                    view,
                    Some(&engine.engine),
                ));
            }
        }
    }
    out
}

/// The skipped files of the prepared owners `finalize()` returns (Claude, Codex, Pi), where
/// `prepareSyncApply` looks for an accepted file's proposal. Prose engines (and the `AGENTS.md` Pi
/// writes through one) render in `commit`, so their skips are not among them.
fn finalized_skips(target: &TargetPlan) -> impl Iterator<Item = &SkippedFile> {
    let claude = target.claude.iter().flat_map(|c| c.skipped.iter());
    let extra = target.extra_engines.iter().flat_map(|e| {
        let codex = e.codex.iter().flat_map(|c| c.skipped.iter());
        let pi = e.pi.iter().flat_map(|p| p.skipped.iter());
        codex.chain(pi)
    });
    claude.chain(extra)
}

/// Whether `prepareSyncApply` can bind an accepted file to the prepared apply without throwing:
/// an observed destination with its proposal among the finalized skips. Claude's own files always
/// are.
fn bindable(target: &TargetPlan, conflict: &SyncConflict) -> bool {
    conflict.engine.is_none()
        || (target.extra_destinations.contains(&conflict.rel_path)
            && finalized_skips(target)
                .any(|s| s.rel_path == conflict.rel_path && s.resolution.is_some()))
}

/// `stillMatchesBasis`: still a regular file holding exactly what the diff was shown against.
fn still_matches(view: &dyn RepoView, conflict: &SyncConflict) -> bool {
    conflict.basis.is_some() && view.read_regular(&conflict.rel_path) == conflict.basis
}

/// `summarizeConflictDiff(actual, proposed)`: positional, line against line.
fn diff_lines(lang: Lang, actual: &str, proposed: &str) -> Vec<String> {
    let a: Vec<&str> = actual.split('\n').collect();
    let b: Vec<&str> = proposed.split('\n').collect();
    let mut changed = Vec::new();
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i), b.get(i));
        if x == y {
            continue;
        }
        if let Some(x) = x {
            changed.push(format!("- {x}"));
        }
        if let Some(y) = y {
            changed.push(format!("+ {y}"));
        }
    }
    if changed.is_empty() {
        return Vec::new();
    }
    let shown = changed.len().min(CONFLICT_DIFF_MAX_LINES);
    let mut out = vec![format!(
        "      {}",
        i18n::sync_conflict_diff_summary(lang, changed.len(), shown)
    )];
    out.extend(changed[..shown].iter().map(|line| format!("      {line}")));
    if changed.len() > shown {
        out.push(format!(
            "      {}",
            i18n::sync_conflict_diff_truncated(lang, changed.len() - shown)
        ));
    }
    out
}

/// A skipped file's line and, when it carries a proposal, its bounded diff.
fn skip_lines(lang: Lang, engine: &str, skip: &SkippedFile, view: &dyn RepoView) -> Vec<String> {
    let mut lines = vec![format!(
        "  ! [{engine}] {}  (skipped: {})",
        skip.rel_path, skip.reason
    )];
    if let Some(proposal) = skip
        .resolution
        .as_deref()
        .or(skip.markerless_resolution.as_deref())
    {
        let basis = view.read(&skip.rel_path).unwrap_or_default();
        lines.extend(diff_lines(lang, &basis, proposal));
    }
    lines
}

/// A whole-file conflict the plan carries no rendered body for.
fn unresolvable(skip: &SkippedFile) -> bool {
    skip.status == Some(InjectStatus::UserModifiedSkipped)
        && skip.resolution.is_none()
        && skip.markerless_resolution.is_none()
}

/// `reportTargetPlan` of one target, uncolored.
fn report(
    clack: Clack,
    lang: Lang,
    label: &str,
    target: &TargetPlan,
    view: &dyn RepoView,
) -> String {
    let mut lines = vec![i18n::sync_plan_title(label)];
    if let Some(plan) = &target.claude {
        claude_report_lines(lang, plan, view, &mut lines);
    }
    for engine in &target.extra_engines {
        for (path, status) in engine.written() {
            lines.push(format!(
                "  {} [{}] {path}  ({status})",
                status_symbol(status),
                engine.engine
            ));
        }
        for skip in engine.skipped() {
            lines.extend(skip_lines(lang, &engine.engine, skip, view));
        }
        for warning in engine.warnings() {
            lines.push(format!("  ! [{}] {warning}", engine.engine));
        }
    }
    let has_file_conflict = target
        .claude
        .iter()
        .flat_map(|c| c.skipped.iter())
        .chain(target.extra_engines.iter().flat_map(|e| e.skipped()))
        .any(unresolvable);
    if has_file_conflict {
        lines.push(format!(
            "      {}",
            i18n::sync_conflict_diff_file_level(lang)
        ));
    }
    clack.message(&lines.join("\n"))
}

/// The Claude part of `reportTargetPlan`: `CLAUDE.md` blocks, written files, skips and updates.
fn claude_report_lines(
    lang: Lang,
    plan: &ClaudeEnginePlan,
    view: &dyn RepoView,
    lines: &mut Vec<String>,
) {
    let has_block_conflict = plan
        .claude_md_plan
        .iter()
        .any(|e| e.status == AssetStatus::Inject(InjectStatus::UserModifiedSkipped));
    let on_disk = if has_block_conflict {
        view.read("CLAUDE.md").unwrap_or_default()
    } else {
        String::new()
    };
    for entry in &plan.claude_md_plan {
        let status = entry.status.as_str();
        let condition = match &entry.asset {
            PlanAsset::Core(asset) => asset
                .condition
                .map_or_else(String::new, |c| format!(" [cond: {c}]")),
            _ => String::new(),
        };
        lines.push(format!(
            "  {} [claude] CLAUDE.md:{}  ({status}){condition}",
            status_symbol(status),
            entry.asset.id()
        ));
        if entry.status == AssetStatus::Inject(InjectStatus::UserModifiedSkipped) {
            let actual = extract_managed_content(&on_disk, entry.asset.id(), CommentStyle::Html)
                .unwrap_or_default();
            lines.extend(diff_lines(
                lang,
                &actual,
                entry.new_content.as_deref().unwrap_or_default(),
            ));
        }
    }
    for (path, status) in written(plan) {
        if path != "CLAUDE.md" {
            lines.push(format!(
                "  {} [claude] {path}  ({status})",
                status_symbol(status)
            ));
        }
    }
    for skip in &plan.skipped {
        lines.extend(skip_lines(lang, "claude", skip, view));
    }
    if !plan.updates_available.is_empty() {
        lines.push(String::new());
        lines.push(format!("  {}", i18n::SYNC_UPDATES_AVAILABLE_TITLE));
        for u in &plan.updates_available {
            lines.push(format!(
                "    \u{21e1} {}  {} \u{2192} {}",
                u.id, u.from_version, u.to_version
            ));
        }
    }
}

/// What the apply pass did: writes, backups, the accepted files, `recordHarnessVersionIfWritten`'s
/// stderr.
struct Applied {
    /// The engines' writes (`countTargetWrites` of every committed target).
    written: usize,
    /// `collectTargetBackups`: `(<label>:<engine>, path)` of each engine that took one.
    backups: Vec<(String, String)>,
    /// `applyFileResolutions`: the files written as `(label, relative path)`, the files dropped
    /// because they changed (display paths) and the backup of each target that wrote
    /// (`<label>:sync`).
    files_applied: Vec<(String, String)>,
    files_dropped: Vec<String>,
    files_backups: Vec<(String, String)>,
    /// `applyFileResolutions`' `error`: the accepted files failed to write, so the run stops
    /// before the engine commit, as the TS does. The targets already written stay in
    /// `files_applied` and `files_backups`.
    files_error: Option<String>,
    stderr: String,
}

/// The forced render of each accepted file, recomposed with the hook extensions that target it,
/// taken out of the engine's own pending writes (`prepareSyncApply`).
fn refresh_accepted(
    view: &dyn RepoView,
    config: &Config,
    target: &mut TargetPlan,
    accepted: &[&SyncConflict],
) -> Result<Vec<PendingWrite>, RenderError> {
    let effective = effective_config(&config.data);
    let floor = config.harness_version();
    let plugins = match &config.data {
        JsValue::Object(root) => root.get("plugins").cloned(),
        _ => None,
    };
    let enabled = load_enabled_plugins(plugins.as_ref())
        .map_err(|_| RenderError::Delegate)?
        .loaded;
    let ctx = SubBlockCtx {
        view,
        config: &effective,
        lang: config.lang(),
        ambient_floor: floor.as_deref(),
    };
    let mut refreshed = Vec::new();
    for conflict in accepted {
        if !still_matches(view, conflict) {
            return Err(RenderError::Thrown(format!(
                "Sync destination changed since preview: {}",
                conflict.path
            )));
        }
        // `[skip.resolution, skip.markerlessResolution]`: a markerless file is accepted by an
        // interactive answer only, through the same checked writer.
        let Some(proposal) = finalized_skips(target)
            .find(|s| {
                s.rel_path == conflict.rel_path
                    && (s.resolution.is_some() || s.markerless_resolution.is_some())
            })
            .and_then(|s| {
                s.resolution
                    .clone()
                    .or_else(|| s.markerless_resolution.clone())
            })
        else {
            return Err(RenderError::Thrown(format!(
                "Sync proposal no longer resolvable: {}",
                conflict.path
            )));
        };
        let mut virtual_write = vec![PendingWrite {
            rel_path: conflict.rel_path.clone(),
            content: proposal,
            status: InjectStatus::Updated,
            chmod_exec: conflict.chmod_exec,
        }];
        // `hookExtensionTarget(extension.target, engine)`, with the engine read off the path.
        let codex = conflict.rel_path.starts_with(".codex/");
        for plugin in &enabled {
            for extension in &plugin.hook_extension_assets {
                let hook_target = if codex {
                    codex_hook_extension_target(&extension.target)
                } else {
                    Some(extension.target.clone())
                };
                if hook_target.as_deref() == Some(conflict.rel_path.as_str()) {
                    apply_hook_extension(
                        &ctx,
                        plugin,
                        extension,
                        &conflict.rel_path,
                        &mut virtual_write,
                        &mut SubBlocks::default(),
                    )
                    .map_err(|_| RenderError::Delegate)?;
                }
            }
        }
        // Committed only by the checked forced-resolution writer.
        let rel = conflict.rel_path.as_str();
        if let Some(claude) = target.claude.as_mut() {
            claude.pending.retain(|w| w.rel_path != rel);
        }
        for engine in &mut target.extra_engines {
            if let Some(codex) = engine.codex.as_mut() {
                codex.pending.retain(|w| w.rel_path != rel);
            }
            if let Some(pi) = engine.pi.as_mut() {
                pi.pending.retain(|w| w.rel_path != rel);
            }
        }
        refreshed.extend(virtual_write.into_iter().take(1));
    }
    Ok(refreshed)
}

/// What [`prepare_all`] leaves ready for [`commit_all`]: every target planned and finalized, and
/// every accepted file with its forced render.
struct Prepared<'c> {
    /// One plan per target, in order, with the accepted files taken out of their pending writes.
    plans: Vec<TargetPlan>,
    /// The accepted whole files, in the order they were answered, with the write each stands for.
    files: Vec<(&'c SyncConflict, PendingWrite)>,
}

/// The first half of `prepareSyncApply(targets, accepted, resolutions)` (B2): every target planned
/// with the blocks it forces and every accepted file bound to its prepared apply. Everything that
/// can delegate or throw before the first write happens here, for ALL targets, so the disk is
/// untouched when it does.
///
/// # Errors
/// [`RenderError::Delegate`] where a target's plan or a hook extension delegates;
/// [`RenderError::Thrown`] where an accepted file changed since the preview.
fn prepare_all<'c>(
    run: &Run<'_>,
    forced: &Forced,
    accepted: &[&'c SyncConflict],
) -> Result<Prepared<'c>, RenderError> {
    let mut plans = Vec::with_capacity(run.targets.len());
    let mut files = Vec::new();
    for target in &run.targets {
        let mine: Vec<&'c SyncConflict> = accepted
            .iter()
            .filter(|c| c.label == target.label)
            .copied()
            .collect();
        let mut plan = run.plan_one(
            target,
            forced.get(&target.label).cloned().unwrap_or_default(),
        )?;
        let refreshed = target.read(run.view, |view| {
            refresh_accepted(view, &target.config, &mut plan, &mine)
        })?;
        files.extend(mine.into_iter().zip(refreshed));
        plans.push(plan);
    }
    Ok(Prepared { plans, files })
}

/// `applyFileResolutions`, `commit()` of every target and `recordHarnessVersionIfWritten`: the
/// second half of the apply, where the writes start. Nothing here delegates (B2).
fn commit_all(
    apply: &mut Apply<'_>,
    run: &Run<'_>,
    prepared: Prepared<'_>,
) -> Result<Applied, RenderError> {
    let lang = run.config.lang();
    let Prepared { mut plans, files } = prepared;
    let mut applied = Applied {
        written: 0,
        backups: Vec::new(),
        files_applied: Vec::new(),
        files_dropped: Vec::new(),
        files_backups: Vec::new(),
        files_error: None,
        stderr: String::new(),
    };
    // Containment preflight over every target (answered files, engines, the config record): one
    // refused path stops the sync before its first backup or write.
    let mut mutations: Vec<(PathBuf, Kind)> = Vec::new();
    for (conflict, write) in &files {
        if let Some(target) = run.targets.iter().find(|t| t.label == conflict.label) {
            mutations.push((target.cwd.join(&write.rel_path), Kind::Write));
        }
    }
    for (target, plan) in run.targets.iter().zip(&plans) {
        push_target_mutations(
            &mut mutations,
            &target.cwd,
            plan.claude.as_ref(),
            &plan.extra_engines,
        );
    }
    if !mutations.is_empty() {
        mutations.push((run.repo_root.join("navori.config.json"), Kind::Write));
    }
    contain::preflight(&*apply.repo, mutations, lang).map_err(|message| {
        RenderError::Commit(CommitError::Write {
            message,
            backup_path: None,
        })
    })?;
    // One group per target, in the order the files were answered.
    let mut groups: Vec<(&str, Vec<(&SyncConflict, PendingWrite)>)> = Vec::new();
    for (conflict, write) in files {
        match groups
            .iter_mut()
            .find(|(label, _)| *label == conflict.label)
        {
            Some((_, group)) => group.push((conflict, write)),
            None => groups.push((conflict.label.as_str(), vec![(conflict, write)])),
        }
    }
    let mut real_writes = 0;
    for (label, group) in groups {
        let Some(target) = run.targets.iter().find(|t| t.label == label) else {
            continue;
        };
        // Re-checked right before the write; a changed file is dropped.
        let mut pending: Vec<PendingWrite> = Vec::new();
        let mut writable: Vec<&SyncConflict> = Vec::new();
        for (conflict, write) in group {
            if !run.still_matches(conflict) {
                applied.files_dropped.push(conflict.path.clone());
                continue;
            }
            writable.push(conflict);
            if !pending.iter().any(|w| w.rel_path == write.rel_path) {
                pending.push(write);
            }
        }
        if writable.is_empty() {
            continue;
        }
        let input = CommitInput {
            cwd: &target.cwd,
            backup_exclude: &[],
            dry_run: false,
            write_last: None,
            engine_label: None,
            removals_best_effort: false,
            lang,
            now: apply.now,
        };
        match commit_writes(
            apply.repo,
            apply.store,
            apply.backups,
            &mut pending,
            &[],
            &input,
        ) {
            Ok(committed) => {
                applied.files_applied.extend(
                    writable
                        .iter()
                        .map(|c| (c.label.clone(), c.rel_path.clone())),
                );
                applied.files_backups.extend(
                    committed
                        .backup_path
                        .map(|p| (format!("{label}:sync"), p.display().to_string())),
                );
                real_writes += committed.real_writes;
            }
            // Targets already written stay written; later ones are not attempted.
            Err(error) => {
                applied.files_error = Some(RenderError::Commit(error).message());
                return Ok(applied);
            }
        }
    }
    for (target, plan) in run.targets.iter().zip(&mut plans) {
        let (claude_backup, engine_writes) = commit_target(
            apply,
            &target.scope(run.repo_root),
            plan,
            target.config.lang(),
        )?;
        real_writes += engine_writes;
        applied
            .backups
            .extend(claude_backup.map(|path| (format!("{}:claude", target.label), path)));
        applied
            .backups
            .extend(plan.extra_engines.iter().filter_map(|e| {
                e.backup_path
                    .clone()
                    .map(|path| (format!("{}:{}", target.label, e.engine), path))
            }));
    }
    // `recordHarnessVersionIfWritten(cwd)`: the root's config, whichever target wrote.
    if real_writes > 0 {
        let record = run
            .view
            .read("navori.config.json")
            .map_or(HarnessRecord::Unreadable, |text| {
                record_harness_version(&text, crate::STAMP_VERSION)
            });
        match &record {
            HarnessRecord::Recorded(text) => {
                write_file_atomic(apply.repo, &run.repo_root.join("navori.config.json"), text)
                    .map_err(RenderError::Record)?;
            }
            HarnessRecord::NonCanonical | HarnessRecord::Unreadable => {
                applied.stderr =
                    format!("{}\n", i18n::harness_version_not_recorded(record.as_str()));
            }
            HarnessRecord::Unchanged => {}
        }
    }
    applied.written = plans.iter().map(target_writes).sum();
    Ok(applied)
}

/// `prepareSyncApply` and its `commit()`: [`prepare_all`], then [`commit_all`].
fn apply_pass(
    apply: &mut Apply<'_>,
    run: &Run<'_>,
    forced: &Forced,
    accepted: &[&SyncConflict],
) -> Result<Applied, RenderError> {
    let prepared = prepare_all(run, forced, accepted)?;
    commit_all(apply, run, prepared)
}

/// `buildBulkResolutions(plans, "accept-new")` of one target: every conflicting block id.
fn accept_new_ids(target: &TargetPlan) -> BTreeSet<String> {
    target
        .claude
        .iter()
        .flat_map(|plan| plan.claude_md_entries.iter())
        .filter(|(_, status)| *status == AssetStatus::Inject(InjectStatus::UserModifiedSkipped))
        .map(|(id, _)| id.clone())
        .collect()
}

fn object(entries: Vec<(&str, JsValue)>) -> JsValue {
    let mut object = JsObject::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    JsValue::Object(object)
}

#[allow(clippy::cast_precision_loss, reason = "counts are far below 2^53")]
fn number(n: usize) -> JsValue {
    JsValue::Number(n as f64)
}

/// `{ label, path }` of each backup, in order.
fn backups_json(backups: &[(String, String)]) -> JsValue {
    JsValue::Array(
        backups
            .iter()
            .map(|(label, path)| {
                object(vec![
                    ("label", JsValue::string(label)),
                    ("path", JsValue::string(path)),
                ])
            })
            .collect(),
    )
}

/// `{ command: "sync", ok: false, reason, detail }`, compact, as one line.
fn json_failure(
    reason: &str,
    detail: &str,
    backups: Option<&[(String, String)]>,
) -> Result<String, RenderError> {
    let mut entries = vec![
        ("command", JsValue::string("sync")),
        ("ok", JsValue::Bool(false)),
        ("reason", JsValue::string(reason)),
        ("detail", JsValue::string(detail)),
    ];
    if let Some(backups) = backups {
        entries.push(("backups", backups_json(backups)));
    }
    let text = object(entries).stringify(None).ok_or_else(|| {
        RenderError::Thrown("sync: cannot serialize the --json result".to_owned())
    })?;
    Ok(format!("{text}\n"))
}

/// `--workspace` that cannot match (`sync.ts:196-211`): the localized text in the human mode (after
/// the intro) or `{ command, ok: false, reason, detail }` in JSON, exit 1, nothing written.
fn refuse_workspace(
    json: bool,
    clack: Clack,
    lang: Lang,
    name: &str,
    error: &FilterError,
) -> Result<SyncRun, RenderError> {
    let reason = match error {
        FilterError::RequiresMonorepo => i18n::workspace_requires_monorepo(lang).to_owned(),
        FilterError::NotFound { known } => i18n::workspace_not_found(lang, name, known),
    };
    let stdout = if json {
        json_failure(error.code(), &reason, None)?
    } else {
        format!("{}{}", clack.intro("navori sync"), clack.cancel(&reason))
    };
    Ok(SyncRun::Done {
        stdout,
        stderr: String::new(),
        code: 1,
    })
}

/// `buildSyncJson`: one entry per target, the conflicts of all of them, the declared workspaces
/// missing on disk (#230) and the backups labelled `<label>:<engine>`.
#[allow(
    clippy::too_many_arguments,
    reason = "the meta object of `buildSyncJson`, field for field"
)]
fn sync_json(
    run: &Run<'_>,
    plans: &[TargetPlan],
    conflicts: &[SyncConflict],
    resolved: &[(String, String)],
    flags: SyncFlags,
    ok: bool,
    mode: &str,
    written_total: usize,
    backups: &[(String, String)],
) -> JsValue {
    let pending: usize = plans.iter().map(target_writes).sum();
    // A skip (or conflict) whose file `--accept-new-files` just wrote is no longer one.
    let still_skipped = |label: &str, rel: &str, resolvable: bool| {
        !resolvable || !resolved.iter().any(|(l, r)| l == label && r == rel)
    };
    let pair = |path: &str, status: &str| {
        object(vec![
            ("path", JsValue::string(path)),
            ("status", JsValue::string(status)),
        ])
    };
    let skips = |label: &str, skipped: &mut dyn Iterator<Item = &SkippedFile>| {
        JsValue::Array(
            skipped
                .filter(|s| still_skipped(label, &s.rel_path, s.resolution.is_some()))
                .map(|s| {
                    object(vec![
                        ("path", JsValue::string(&s.rel_path)),
                        ("reason", JsValue::string(&s.reason)),
                        (
                            "status",
                            s.status
                                .map_or(JsValue::Undefined, |st| JsValue::string(st.as_str())),
                        ),
                    ])
                })
                .collect(),
        )
    };
    let targets = run
        .targets
        .iter()
        .zip(plans)
        .map(|(target, plan)| {
            let label = target.label.as_str();
            let engines = plan
                .extra_engines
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
                                    .map(|(path, status)| pair(path, status))
                                    .collect(),
                            ),
                        ),
                        ("skipped", skips(label, &mut engine.skipped().into_iter())),
                        (
                            "warnings",
                            JsValue::Array(
                                engine
                                    .warnings()
                                    .iter()
                                    .map(|w| JsValue::string(w))
                                    .collect(),
                            ),
                        ),
                    ])
                })
                .collect();
            let claude = plan.claude.as_ref();
            object(vec![
                ("label", JsValue::string(label)),
                (
                    "claudeMd",
                    JsValue::Array(
                        claude
                            .iter()
                            .flat_map(|plan| plan.claude_md_entries.iter())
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
                            .map(written)
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|(path, _)| *path != "CLAUDE.md")
                            .map(|(path, status)| pair(path, status))
                            .collect(),
                    ),
                ),
                (
                    "skipped",
                    skips(
                        label,
                        &mut claude.iter().flat_map(|plan| plan.skipped.iter()),
                    ),
                ),
                (
                    "updatesAvailable",
                    JsValue::Array(
                        claude
                            .iter()
                            .flat_map(|plan| plan.updates_available.iter())
                            .map(|u| {
                                object(vec![
                                    ("id", JsValue::string(&u.id)),
                                    ("fromVersion", JsValue::string(&u.from_version)),
                                    ("toVersion", JsValue::string(&u.to_version)),
                                ])
                            })
                            .collect(),
                    ),
                ),
                ("engines", JsValue::Array(engines)),
            ])
        })
        .collect();
    let mut entries = vec![
        ("command", JsValue::string("sync")),
        ("ok", JsValue::Bool(ok)),
    ];
    if !ok {
        entries.push(("reason", JsValue::string("conflicts-detected")));
    }
    entries.extend([
        ("mode", JsValue::string(mode)),
        (
            "resolution",
            flags.bulk().map_or(JsValue::Null, JsValue::string),
        ),
        ("acceptNewFiles", JsValue::Bool(flags.accept_new_files)),
        ("targets", JsValue::Array(targets)),
        (
            "conflicts",
            JsValue::Array(
                conflicts
                    .iter()
                    .filter(|c| c.block || still_skipped(&c.label, &c.rel_path, c.bulk))
                    .map(|c| {
                        object(vec![
                            ("path", JsValue::string(&c.path)),
                            ("reason", JsValue::string(&c.reason)),
                            (
                                "kind",
                                JsValue::string(if c.block { "block" } else { "file" }),
                            ),
                            (
                                "resolvable",
                                JsValue::string(if c.bulk { "bulk" } else { "none" }),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "orphanedWorkspaces",
            JsValue::Array(run.orphaned.iter().map(|w| JsValue::string(w)).collect()),
        ),
        ("pending", number(pending)),
        ("written", number(written_total)),
        ("backups", backups_json(backups)),
    ]);
    object(entries)
}

/// `p.log.warn(orphanedWorkspaces(...))` of the human mode (#230); empty when none is missing.
fn orphaned_warning(clack: Clack, lang: Lang, orphaned: &[String]) -> String {
    if orphaned.is_empty() {
        return String::new();
    }
    let list = orphaned
        .iter()
        .map(|w| format!("  \u{21e1} {w}"))
        .collect::<Vec<_>>()
        .join("\n");
    clack.warn(&i18n::render_orphaned_workspaces(
        lang,
        orphaned.len(),
        &list,
    ))
}

/// Whether `prepareSyncApply` can bind the accepted whole file to its target's prepared apply.
fn bindable_in(run: &Run<'_>, plans: &[TargetPlan], conflict: &SyncConflict) -> bool {
    run.targets
        .iter()
        .position(|t| t.label == conflict.label)
        .and_then(|i| plans.get(i))
        .is_some_and(|plan| bindable(plan, conflict))
}

/// `syncCommand.run` over a root, and over its workspaces in a monorepo, after the config was
/// read. `workspace` is `--workspace`. `apply` is used only when the run writes.
///
/// # Errors
/// [`RenderError`] where a step delegates before any write, or the TS throws.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `syncCommand.run`, branch for branch"
)]
pub fn run_sync(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    flags: SyncFlags,
    workspace: Option<&str>,
    clack: Clack,
    apply: &mut Apply<'_>,
) -> Result<SyncRun, RenderError> {
    let lang = config.lang();
    let run = match Run::resolve(view, config, repo_root, workspace)? {
        Ok(run) => run,
        Err(error) => {
            return refuse_workspace(
                flags.json,
                clack,
                lang,
                workspace.unwrap_or_default(),
                &error,
            );
        }
    };
    // `renderSyncTarget(target, true)` of every target, before anything is decided.
    let preview = run.preview()?;
    let conflicts = run.conflicts(&preview);
    let pending: usize = preview.iter().map(target_writes).sum();
    let accept_files = flags.accept_new_files;
    // Accepting a file `prepareSyncApply` cannot bind throws in the TS: its run, before any output.
    if accept_files
        && (flags.apply || flags.yes)
        && conflicts
            .iter()
            .any(|c| !c.block && c.bulk && !bindable_in(&run, &preview, c))
    {
        return Ok(SyncRun::Delegate);
    }
    // `conflictsBlockYes`: a bulk mode answers everything; `--accept-new-files` only the files.
    let blocked_yes =
        flags.yes && flags.bulk().is_none() && conflicts.iter().any(|c| c.block || !accept_files);
    let forced = if flags.accept_new {
        run.accept_new(&preview)
    } else {
        Forced::new()
    };
    let resolvable_files: Vec<&SyncConflict> =
        conflicts.iter().filter(|c| !c.block && c.bulk).collect();

    if flags.json {
        let auto_apply = (flags.apply || flags.yes) && !flags.dry_run;
        let mut written_total = 0;
        let mut backups: Vec<(String, String)> = Vec::new();
        let mut resolved = Vec::new();
        let mut stderr = String::new();
        if auto_apply && !blocked_yes {
            let accepted: &[&SyncConflict] = if accept_files { &resolvable_files } else { &[] };
            let applied = apply_pass(apply, &run, &forced, accepted)?;
            backups.extend(applied.files_backups);
            if let Some(detail) = applied.files_error {
                // `{ command, ok: false, reason: "write-failed", detail, backups }`, compact.
                return Ok(SyncRun::Done {
                    stdout: json_failure("write-failed", &detail, Some(&backups))?,
                    stderr: String::new(),
                    code: 1,
                });
            }
            backups.extend(applied.backups);
            written_total = applied.files_applied.len() + applied.written;
            resolved = applied.files_applied;
            stderr = applied.stderr;
        }
        let mode = if flags.dry_run {
            "dry-run"
        } else if auto_apply {
            "apply"
        } else {
            "plan"
        };
        let value = sync_json(
            &run,
            &preview,
            &conflicts,
            &resolved,
            flags,
            !blocked_yes,
            mode,
            written_total,
            &backups,
        );
        // Never a delegation here: the apply above may already have written, and a delegated
        // run would sync the repo a second time.
        let text = value.stringify(Some(2)).ok_or_else(|| {
            RenderError::Thrown("sync: cannot serialize the --json result".to_owned())
        })?;
        return Ok(SyncRun::Done {
            stdout: format!("{text}\n"),
            stderr,
            code: u8::from(blocked_yes),
        });
    }

    let mut out = clack.intro("navori sync");
    for (target, plan) in run.targets.iter().zip(&preview) {
        out.push_str(&target.read(view, |v| report(clack, lang, &target.label, plan, v)));
    }
    // #230: declared-but-deleted workspaces are reported before the up-to-date short-circuit.
    out.push_str(&orphaned_warning(clack, lang, &run.orphaned));
    let done = |stdout: String, stderr: String, code: u8| {
        Ok(SyncRun::Done {
            stdout,
            stderr,
            code,
        })
    };
    if pending == 0 && conflicts.is_empty() {
        out.push_str(&clack.outro(i18n::sync_up_to_date(lang)));
        return done(out, String::new(), 0);
    }
    if flags.dry_run {
        let mut parts = Vec::new();
        if !conflicts.is_empty() {
            parts.push(format!("{} conflict(s)", conflicts.len()));
        }
        if pending > 0 {
            parts.push(format!("{pending} pending"));
        }
        out.push_str(&clack.outro(&i18n::sync_dry_run_complete(lang, &parts.join(", "))));
        return done(out, String::new(), 0);
    }
    let auto_apply = flags.yes || flags.apply;
    if blocked_yes {
        let lines: Vec<String> = conflicts
            .iter()
            .map(|c| format!("  - {}: {}", c.path, c.reason))
            .collect();
        out.push_str(&clack.cancel(&i18n::sync_conflicts_with_yes(
            lang,
            conflicts.len(),
            &lines.join("\n"),
        )));
        return done(out, String::new(), 1);
    }
    let block_conflicts = conflicts.iter().filter(|c| c.block).count();
    let mut accepted: Vec<&SyncConflict> = Vec::new();
    if accept_files {
        if auto_apply {
            accepted.clone_from(&resolvable_files);
            out.push_str(&clack.info(&i18n::sync_accept_new_files_applied(
                lang,
                resolvable_files.len(),
            )));
        } else {
            let preview_note = i18n::sync_accept_new_files_preview(lang, resolvable_files.len());
            if flags.bulk().is_none() {
                out.push_str(&clack.outro(&preview_note));
                return done(out, String::new(), 0);
            }
            out.push_str(&clack.info(&preview_note));
        }
    }
    match flags.bulk() {
        Some(mode) if !auto_apply => {
            out.push_str(&clack.outro(&i18n::sync_bulk_preview(
                lang,
                &format!("--{mode}"),
                block_conflicts,
            )));
            return done(out, String::new(), 0);
        }
        Some(mode) => {
            out.push_str(&clack.info(&i18n::sync_bulk_applied(
                lang,
                &format!("--{mode}"),
                block_conflicts,
            )));
        }
        None if !auto_apply => {
            return ask(&run, flags, workspace, clack, out, &conflicts, &preview);
        }
        None => {}
    }
    let resolvable = conflicts.iter().filter(|c| !c.block && c.bulk).count();
    finish(
        &run,
        apply,
        clack,
        out,
        Finish {
            flags,
            conflicts: &conflicts,
            forced,
            accepted,
            answerable: resolvable,
            went_interactive: false,
            asked: false,
        },
    )
}

/// The first question and the resolver, as data, where the TS prompts (`sync.ts:370-420`). Every
/// step that could still delegate has run before this returns (B1): the preview, the render with
/// every block forced (the widest plan the answers can ask for) and the invariants of the
/// questions. A late failure is an error that wrote nothing, never a delegation.
fn ask(
    run: &Run<'_>,
    flags: SyncFlags,
    workspace: Option<&str>,
    clack: Clack,
    out: String,
    conflicts: &[SyncConflict],
    preview: &[TargetPlan],
) -> Result<SyncRun, RenderError> {
    let lang = run.config.lang();
    run.plan_all(&run.accept_new(preview))?;
    let blocks: Vec<&SyncConflict> = conflicts.iter().filter(|c| c.block).collect();
    // `isInteractiveResolvableFile`: bulk-resolvable (`resolution`) or markerless replace.
    let files: Vec<&SyncConflict> = conflicts
        .iter()
        .filter(|c| !c.block && c.proposed.is_some())
        .collect();
    if let Some(both) = files.iter().find(|c| c.bulk && c.markerless) {
        return Err(RenderError::Thrown(format!(
            "invariant: {} carries both resolution and markerlessResolution",
            both.path
        )));
    }
    let gate = if conflicts.is_empty() {
        SyncGate::Confirm {
            message: i18n::sync_apply_changes(lang).to_owned(),
        }
    } else if flags.interactive {
        SyncGate::None
    } else {
        let mut choices = vec![(
            GateAnswer::Skip,
            i18n::sync_opt_skip_conflicts(lang).to_owned(),
        )];
        // Offered only when something is resolvable: with neither it is a dead end.
        if !blocks.is_empty() || !files.is_empty() {
            choices.push((
                GateAnswer::Interactive,
                i18n::sync_opt_interactive(lang).to_owned(),
            ));
        }
        choices.push((GateAnswer::Abort, i18n::sync_opt_abort(lang).to_owned()));
        SyncGate::Select {
            message: i18n::sync_conflict_prompt(lang, conflicts.len()),
            choices,
        }
    };
    let preamble = |header: String, diff: String| {
        clack.message(&format!(
            "{header}\n{}\n{diff}",
            i18n::sync_conflict_diff_legend(lang)
        ))
    };
    let block_questions = blocks
        .iter()
        .map(|c| ResolverQuestion {
            preamble: preamble(
                i18n::sync_conflict_header(&c.label, &c.id),
                format_line_diff(c.actual.as_deref(), c.proposed.as_deref()),
            ),
            message: i18n::sync_conflict_choice(lang, &c.id),
            keep: i18n::sync_opt_keep_mine(lang).to_owned(),
            accept: i18n::sync_opt_accept_new(lang).to_owned(),
        })
        .collect();
    let file_questions = files
        .iter()
        .map(|c| {
            let mut text = String::new();
            if c.markerless {
                text.push_str(&clack.warn(&i18n::sync_markerless_file_warning(lang, &c.path)));
            }
            text.push_str(&preamble(
                i18n::sync_file_conflict_header(lang, &c.label, &c.path),
                format_line_diff(c.basis.as_deref(), c.proposed.as_deref()),
            ));
            ResolverQuestion {
                preamble: text,
                message: i18n::sync_conflict_choice(lang, &c.path),
                keep: i18n::sync_opt_keep_mine(lang).to_owned(),
                accept: if c.markerless {
                    i18n::sync_opt_replace_whole_file(lang).to_owned()
                } else {
                    i18n::sync_opt_accept_new(lang).to_owned()
                },
            }
        })
        .collect();
    Ok(SyncRun::Ask {
        stdout: out,
        questions: SyncQuestions {
            gate,
            blocks: block_questions,
            files: file_questions,
        },
        resume: Box::new(SyncResume {
            flags,
            conflicts: conflicts.to_vec(),
            workspace: workspace.map(str::to_owned),
        }),
    })
}

/// The way back into a run that asked: with every answer, writes what they chose. Cancelling a
/// question (Esc, Ctrl-C, end of input) never gets here, so it writes nothing by construction;
/// [`GateAnswer::Abort`] ends the run here, also without writing.
///
/// # Errors
/// [`RenderError`] for answers that do not match the questions (nothing is written), and for
/// whatever fails before the first write; the questions were asked, so none of it delegates.
pub fn resume(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    apply: &mut Apply<'_>,
    clack: Clack,
    resume: SyncResume,
    answers: &SyncAnswers,
) -> Result<SyncRun, RenderError> {
    let lang = config.lang();
    let SyncResume {
        flags,
        conflicts,
        workspace,
    } = resume;
    if answers.gate == GateAnswer::Abort {
        return Ok(done(
            clack.cancel(i18n::common_aborted(lang)),
            String::new(),
            0,
        ));
    }
    let blocks: Vec<&SyncConflict> = conflicts.iter().filter(|c| c.block).collect();
    let files: Vec<&SyncConflict> = conflicts
        .iter()
        .filter(|c| !c.block && c.proposed.is_some())
        .collect();
    let went_interactive = answers.gate == GateAnswer::Interactive;
    let mut forced = Forced::new();
    let mut accepted: Vec<&SyncConflict> = Vec::new();
    let answerable = if went_interactive {
        if answers.accept_blocks.len() != blocks.len() || answers.accept_files.len() != files.len()
        {
            return Err(RenderError::Thrown(
                "sync: the answers do not match the questions".to_owned(),
            ));
        }
        // Keep needs no instruction: the engine already refuses a hand-edited block.
        for (conflict, _) in blocks
            .iter()
            .zip(&answers.accept_blocks)
            .filter(|(_, accept)| **accept)
        {
            forced
                .entry(conflict.label.clone())
                .or_default()
                .insert(conflict.id.clone());
        }
        accepted.extend(
            files
                .iter()
                .zip(&answers.accept_files)
                .filter(|(_, accept)| **accept)
                .map(|(c, _)| *c),
        );
        files.len()
    } else {
        conflicts.iter().filter(|c| !c.block && c.bulk).count()
    };
    // The targets the questions were asked over: the same inputs resolve the same ones.
    let Ok(run) = Run::resolve(view, config, repo_root, workspace.as_deref())? else {
        return Err(RenderError::Thrown(
            "sync: the targets changed since the questions".to_owned(),
        ));
    };
    finish(
        &run,
        apply,
        clack,
        String::new(),
        Finish {
            flags,
            conflicts: &conflicts,
            forced,
            accepted,
            answerable,
            went_interactive,
            asked: true,
        },
    )
}

fn done(stdout: String, stderr: String, code: u8) -> SyncRun {
    SyncRun::Done {
        stdout,
        stderr,
        code,
    }
}

/// What the tail of a run that writes needs: the answers, however they were given.
struct Finish<'a> {
    flags: SyncFlags,
    conflicts: &'a [SyncConflict],
    /// The `CLAUDE.md` blocks to overwrite per target (`forceIds`).
    forced: Forced,
    /// The whole files to replace, written with a backup before the engines commit.
    accepted: Vec<&'a SyncConflict>,
    /// How many whole files an answer was offered for (`answerableFiles`).
    answerable: usize,
    /// The user went through the resolver (`wentInteractive`).
    went_interactive: bool,
    /// The questions were asked: nothing that fails from here on may delegate (B1, Q5).
    asked: bool,
}

/// The only door to [`apply_pass`]: what stays untouched, the writes, their backups and the
/// summary, for `--apply`/`--yes` and for [`resume`] alike (`sync.ts:426-468`, with the counts
/// of whole files taken from what was answered).
#[allow(
    clippy::too_many_lines,
    reason = "one function per tail of `syncCommand.run`, line for line"
)]
fn finish(
    run: &Run<'_>,
    apply: &mut Apply<'_>,
    clack: Clack,
    mut out: String,
    tail: Finish<'_>,
) -> Result<SyncRun, RenderError> {
    let lang = run.config.lang();
    let Finish {
        flags,
        conflicts,
        forced,
        accepted,
        answerable,
        went_interactive,
        asked,
    } = tail;
    let file_conflicts: Vec<&SyncConflict> = conflicts.iter().filter(|c| !c.block).collect();
    let remain = file_conflicts.len() - answerable;
    if remain > 0 {
        out.push_str(&clack.warn(&i18n::sync_file_conflicts_remain(lang, remain)));
    }
    // Markerless files nobody answered interactively (bulk flags, skip).
    let markerless = file_conflicts
        .iter()
        .filter(|c| c.markerless && !went_interactive)
        .count();
    if markerless > 0 {
        out.push_str(&clack.warn(&i18n::sync_markerless_files_interactive_only(
            lang, markerless,
        )));
    }
    let kept_resolvable = answerable - accepted.len();
    if kept_resolvable > 0 {
        out.push_str(&clack.warn(&i18n::sync_file_conflicts_kept(lang, kept_resolvable)));
    }
    let applied = match apply_pass(apply, run, &forced, &accepted) {
        Ok(applied) => applied,
        // Before any write and before any question: still the TS's run.
        Err(RenderError::Delegate) if !asked => return Ok(SyncRun::Delegate),
        // After the questions the TS would ask again: an error that wrote nothing.
        Err(RenderError::Delegate) => {
            return Ok(done(
                out,
                "sync: a step only the TS runs came up after the questions; nothing was written\n"
                    .to_owned(),
                1,
            ));
        }
        // The engine commit threw: the TS has printed everything up to here and the error
        // escapes as an uncaught exception.
        Err(error) => return Ok(done(out, format!("{}\n", error.message()), 1)),
    };
    for path in &applied.files_dropped {
        out.push_str(&clack.warn(&i18n::sync_file_changed_since_diff(lang, path)));
    }
    for (label, backup) in &applied.files_backups {
        out.push_str(&clack.message(&format!("{} [{label}] {backup}", i18n::BACKUP_LABEL)));
    }
    // A replaced markerless file survives only in the backup: say where.
    if file_conflicts.iter().filter(|c| c.markerless).any(|c| {
        applied
            .files_applied
            .iter()
            .any(|(label, rel)| *label == c.label && *rel == c.rel_path)
    }) {
        out.push_str(&clack.message(i18n::sync_markerless_backup_hint(lang)));
    }
    if let Some(error) = &applied.files_error {
        out.push_str(&clack.cancel(error));
        return Ok(done(out, String::new(), 1));
    }
    for (label, backup) in &applied.backups {
        out.push_str(&clack.message(&format!("{} [{label}] {backup}", i18n::BACKUP_LABEL)));
    }
    let written_total = applied.files_applied.len() + applied.written;
    let kept = if flags.accept_new {
        file_conflicts.len()
    } else {
        conflicts.len()
    } - applied.files_applied.len();
    out.push_str(&clack.success(&i18n::sync_wrote_files(lang, written_total)));
    let (written_token, kept_token) = i18n::sync_tokens(written_total, kept);
    let mut parts = Vec::new();
    if written_total > 0 {
        parts.push(written_token);
    }
    if kept > 0 {
        parts.push(kept_token);
    }
    let summary = if parts.is_empty() {
        String::new()
    } else {
        format!("\u{2014} {}", parts.join(", "))
    };
    out.push_str(&clack.outro(&format!("{} {summary}", i18n::RENDER_DONE_WORD)));
    Ok(done(out, applied.stderr, 0))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::backup::{BackupStore, local_now};
    use crate::config;
    use crate::fs::RealFs;
    use crate::render::collect::DiskView;
    use crate::render::command::{RenderOptions, run_render};

    type Tree = BTreeMap<PathBuf, Vec<u8>>;
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const CLACK: Clack = Clack { unicode: true };
    /// Two managed blocks of the rendered `CLAUDE.md`, and three rendered hooks.
    const BLOCK_A: &str = "idioma-rol";
    const BLOCK_B: &str = "tipado-fuerte";
    const FILE_EDITED: &str = ".claude/hooks/bash-outcome-watch.sh";
    const FILE_MARKERLESS: &str = ".claude/scripts/guard-search-routing.sh";
    const FILE_MISSING: &str = ".claude/hooks/subagent-stop-handoff.sh";

    /// A rendered `claude` repo in a scratch directory next to its backup root.
    struct Repo {
        dir: PathBuf,
        root: PathBuf,
        config: Config,
    }

    impl Repo {
        fn rendered(name: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let dir = std::env::temp_dir()
                .join(format!("navori-core-sync-{name}-{}", std::process::id()));
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
            }
            let root = dir.join("repo");
            std::fs::create_dir_all(&root)?;
            let bytes = br#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;
            std::fs::write(root.join("navori.config.json"), bytes)?;
            let config = config::read(bytes).map_err(|_| "config")?;
            let repo = Self { dir, root, config };
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(repo.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            run_render(
                &DiskView(&repo.root),
                &repo.config,
                &repo.root,
                &RenderOptions::default(),
                Some(&mut apply),
            )
            .map_err(|e| e.message())?;
            Ok(repo)
        }

        fn read(&self, rel: &str) -> Result<String, Box<dyn std::error::Error>> {
            Ok(std::fs::read_to_string(self.root.join(rel))?)
        }

        fn edit(&self, rel: &str, f: impl FnOnce(&str) -> String) -> TestResult {
            let text = self.read(rel)?;
            std::fs::write(self.root.join(rel), f(&text))?;
            Ok(())
        }

        /// An edit inside a managed block of `CLAUDE.md`.
        fn edit_block(&self, id: &str) -> TestResult {
            let close = format!("<!-- /navori:managed id=\"{id}\" -->");
            self.edit("CLAUDE.md", |t| {
                t.replacen(&close, &format!("my edit of {id}\n{close}"), 1)
            })
        }

        /// An edit inside a rendered file that keeps its markers.
        fn edit_file(&self, rel: &str) -> TestResult {
            self.edit(rel, |t| {
                let end = t.rfind("# navori:managed end").unwrap_or(t.len());
                format!("{}# my edit\n{}", &t[..end], &t[end..])
            })
        }

        /// A rendered script replaced by the user's own, with no marker at all.
        fn replace_with_own(&self, rel: &str) -> TestResult {
            std::fs::write(self.root.join(rel), "#!/bin/sh\necho mine\n")?;
            Ok(())
        }

        /// Everything under the repo and its backups.
        fn tree(&self) -> Result<Tree, Box<dyn std::error::Error>> {
            let mut out = Tree::new();
            let mut stack = vec![self.dir.clone()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir)? {
                    let path = entry?.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        out.insert(path.clone(), std::fs::read(&path)?);
                    }
                }
            }
            Ok(out)
        }

        fn run(&self, flags: SyncFlags) -> Result<SyncRun, RenderError> {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            run_sync(
                &DiskView(&self.root),
                &self.config,
                &self.root,
                flags,
                None,
                CLACK,
                &mut apply,
            )
        }

        fn resume(
            &self,
            resume_with: SyncResume,
            answers: &SyncAnswers,
        ) -> Result<SyncRun, RenderError> {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            resume(
                &DiskView(&self.root),
                &self.config,
                &self.root,
                &mut apply,
                CLACK,
                resume_with,
                answers,
            )
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The conflicts every interactive test starts from: two blocks, an edited file that kept its
    /// markers and one that lost them, plus a pending write (a deleted hook).
    fn conflicted(name: &str) -> Result<Repo, Box<dyn std::error::Error>> {
        let repo = Repo::rendered(name)?;
        repo.edit_block(BLOCK_A)?;
        repo.edit_block(BLOCK_B)?;
        repo.edit_file(FILE_EDITED)?;
        repo.replace_with_own(FILE_MARKERLESS)?;
        std::fs::remove_file(repo.root.join(FILE_MISSING))?;
        Ok(repo)
    }

    fn asked(
        run: Result<SyncRun, RenderError>,
    ) -> Result<(String, SyncQuestions, SyncResume), String> {
        match run.map_err(|e| e.message())? {
            SyncRun::Ask {
                stdout,
                questions,
                resume,
            } => Ok((stdout, questions, *resume)),
            other => Err(format!("expected Ask, got {other:?}")),
        }
    }

    fn finished(run: Result<SyncRun, RenderError>) -> Result<(String, String, u8), String> {
        match run.map_err(|e| e.message())? {
            SyncRun::Done {
                stdout,
                stderr,
                code,
            } => Ok((stdout, stderr, code)),
            other => Err(format!("expected Done, got {other:?}")),
        }
    }

    fn answers(gate: GateAnswer, blocks: &[bool], files: &[bool]) -> SyncAnswers {
        SyncAnswers {
            gate,
            accept_blocks: blocks.to_vec(),
            accept_files: files.to_vec(),
        }
    }

    // Covers: spec 0067 M3 (A1)
    #[test]
    fn a_bare_run_asks_with_the_gate_and_the_resolver_and_writes_nothing() -> TestResult {
        let repo = conflicted("ask")?;
        let before = repo.tree()?;
        let (stdout, questions, _) = asked(repo.run(SyncFlags::default()))?;
        assert_eq!(before, repo.tree()?, "asking wrote something");
        assert!(stdout.contains("navori sync"), "{stdout}");
        let SyncGate::Select { message, choices } = &questions.gate else {
            return Err("expected a select gate".into());
        };
        assert_eq!(message, "Found 4 conflict(s). What do you want to do?");
        let kinds: Vec<GateAnswer> = choices.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            [GateAnswer::Skip, GateAnswer::Interactive, GateAnswer::Abort]
        );
        assert_eq!(
            choices[0].1,
            "Apply the non-conflicting changes, keep my edits intact"
        );
        assert_eq!(choices[2].1, "Abort \u{2014} write nothing");
        assert_eq!(questions.blocks.len(), 2);
        assert_eq!(questions.files.len(), 2);
        let block = &questions.blocks[0];
        assert!(block.preamble.contains(BLOCK_A), "{}", block.preamble);
        assert!(block.preamble.contains("my edit of"), "{}", block.preamble);
        assert_eq!(block.message, i18n::sync_conflict_choice(Lang::En, BLOCK_A));
        assert_eq!(block.accept, i18n::sync_opt_accept_new(Lang::En));
        let file = |rel: &str| {
            questions
                .files
                .iter()
                .find(|q| q.preamble.contains(rel))
                .ok_or(format!("no question for {rel}"))
        };
        let (plain, markerless) = (file(FILE_EDITED)?, file(FILE_MARKERLESS)?);
        assert!(plain.preamble.contains(FILE_EDITED), "{}", plain.preamble);
        assert!(!plain.preamble.contains("markerless"), "{}", plain.preamble);
        assert_eq!(plain.accept, i18n::sync_opt_accept_new(Lang::En));
        assert!(markerless.preamble.contains(FILE_MARKERLESS));
        assert_eq!(
            markerless.accept,
            i18n::sync_opt_replace_whole_file(Lang::En)
        );
        Ok(())
    }

    #[test]
    fn interactive_with_conflicts_skips_the_gate_and_without_them_confirms() -> TestResult {
        let repo = conflicted("gate-none")?;
        let flags = SyncFlags {
            interactive: true,
            ..SyncFlags::default()
        };
        let (_, questions, _) = asked(repo.run(flags))?;
        assert_eq!(questions.gate, SyncGate::None);
        assert_eq!(questions.blocks.len(), 2);

        let clean = Repo::rendered("gate-confirm")?;
        std::fs::remove_file(clean.root.join(FILE_MISSING))?;
        let (_, questions, _) = asked(clean.run(flags))?;
        let SyncGate::Confirm { message } = questions.gate else {
            return Err("expected the apply-changes confirm".into());
        };
        assert_eq!(message, i18n::sync_apply_changes(Lang::En));
        assert!(questions.blocks.is_empty() && questions.files.is_empty());
        Ok(())
    }

    #[test]
    fn abort_ends_the_run_without_writing() -> TestResult {
        let repo = conflicted("abort")?;
        let before = repo.tree()?;
        let (_, _, resume_with) = asked(repo.run(SyncFlags::default()))?;
        let (stdout, stderr, code) =
            finished(repo.resume(resume_with, &answers(GateAnswer::Abort, &[], &[])))?;
        assert_eq!(code, 0);
        assert!(stderr.is_empty());
        assert!(stdout.contains(i18n::common_aborted(Lang::En)), "{stdout}");
        assert_eq!(before, repo.tree()?, "abort wrote something");
        Ok(())
    }

    #[test]
    fn skip_conflicts_applies_what_does_not_conflict_and_keeps_every_edit() -> TestResult {
        let repo = conflicted("skip")?;
        let (_, _, resume_with) = asked(repo.run(SyncFlags::default()))?;
        let claude_before = repo.read("CLAUDE.md")?;
        let edited = repo.read(FILE_EDITED)?;
        let markerless = repo.read(FILE_MARKERLESS)?;
        let (stdout, _, code) =
            finished(repo.resume(resume_with, &answers(GateAnswer::Skip, &[], &[])))?;
        assert_eq!(code, 0, "{stdout}");
        assert!(repo.root.join(FILE_MISSING).is_file(), "pending write lost");
        assert_eq!(repo.read("CLAUDE.md")?, claude_before);
        assert_eq!(repo.read(FILE_EDITED)?, edited);
        assert_eq!(repo.read(FILE_MARKERLESS)?, markerless);
        // The kept file is counted; the markerless one is interactive-only.
        assert!(
            stdout.contains(&i18n::sync_file_conflicts_kept(Lang::En, 1)),
            "{stdout}"
        );
        assert!(
            stdout.contains(&i18n::sync_markerless_files_interactive_only(Lang::En, 1)),
            "{stdout}"
        );
        Ok(())
    }

    #[test]
    fn interactive_answers_decide_each_block_and_each_file() -> TestResult {
        let repo = conflicted("interactive")?;
        let rendered = Repo::rendered("interactive-ref")?;
        let (_, questions, resume_with) = asked(repo.run(SyncFlags::default()))?;
        let edited = repo.read(FILE_EDITED)?;
        // Block A accepted, block B kept; the edited file kept, the markerless one replaced.
        let files: Vec<bool> = questions
            .files
            .iter()
            .map(|q| q.preamble.contains(FILE_MARKERLESS))
            .collect();
        let (stdout, _, code) = finished(repo.resume(
            resume_with,
            &answers(GateAnswer::Interactive, &[true, false], &files),
        ))?;
        assert_eq!(code, 0, "{stdout}");
        let claude = repo.read("CLAUDE.md")?;
        assert!(
            !claude.contains(&format!("my edit of {BLOCK_A}")),
            "accepted block kept the edit"
        );
        assert!(
            claude.contains(&format!("my edit of {BLOCK_B}")),
            "kept block lost the edit"
        );
        assert_eq!(repo.read(FILE_EDITED)?, edited, "kept file changed");
        assert_eq!(repo.read(FILE_MARKERLESS)?, rendered.read(FILE_MARKERLESS)?);
        assert!(repo.root.join(FILE_MISSING).is_file());
        assert!(
            stdout.contains(&i18n::sync_file_conflicts_kept(Lang::En, 1)),
            "{stdout}"
        );
        // Answered interactively: no "interactive only" notice, but where the original went.
        assert!(!stdout.contains(&i18n::sync_markerless_files_interactive_only(Lang::En, 1)));
        assert!(
            stdout.contains(i18n::sync_markerless_backup_hint(Lang::En)),
            "{stdout}"
        );
        // Everything written was backed up first.
        assert!(repo.dir.join("backups").is_dir());
        Ok(())
    }

    #[test]
    fn accepting_every_answer_converges_on_the_rendered_tree() -> TestResult {
        let repo = conflicted("accept-all")?;
        let rendered = Repo::rendered("accept-all-ref")?;
        let flags = SyncFlags {
            interactive: true,
            ..SyncFlags::default()
        };
        let (_, _, resume_with) = asked(repo.run(flags))?;
        finished(repo.resume(
            resume_with,
            &answers(GateAnswer::Interactive, &[true, true], &[true, true]),
        ))?;
        for rel in ["CLAUDE.md", FILE_EDITED, FILE_MARKERLESS, FILE_MISSING] {
            assert_eq!(repo.read(rel)?, rendered.read(rel)?, "{rel}");
        }
        Ok(())
    }

    #[test]
    fn mismatched_answers_fail_without_writing() -> TestResult {
        let repo = conflicted("mismatch")?;
        let (_, _, resume_with) = asked(repo.run(SyncFlags::default()))?;
        let before = repo.tree()?;
        for wrong in [
            answers(GateAnswer::Interactive, &[true], &[false, false]),
            answers(GateAnswer::Interactive, &[true, true], &[]),
        ] {
            let Err(error) = repo.resume(resume_with.clone(), &wrong) else {
                return Err("mismatched answers were accepted".into());
            };
            let message = error.message();
            assert!(message.contains("do not match"), "{message}");
        }
        assert_eq!(before, repo.tree()?, "a mismatch wrote something");
        Ok(())
    }

    #[test]
    fn the_confirm_gate_writes_on_yes_and_nothing_on_no() -> TestResult {
        let repo = Repo::rendered("confirm")?;
        std::fs::remove_file(repo.root.join(FILE_MISSING))?;
        let (_, _, resume_with) = asked(repo.run(SyncFlags::default()))?;
        let before = repo.tree()?;
        // "no" arrives as Abort.
        let (stdout, _, code) =
            finished(repo.resume(resume_with.clone(), &answers(GateAnswer::Abort, &[], &[])))?;
        assert_eq!(code, 0);
        assert!(stdout.contains(i18n::common_aborted(Lang::En)), "{stdout}");
        assert_eq!(before, repo.tree()?);
        let (stdout, _, code) =
            finished(repo.resume(resume_with, &answers(GateAnswer::Proceed, &[], &[])))?;
        assert_eq!(code, 0, "{stdout}");
        assert!(repo.root.join(FILE_MISSING).is_file());
        Ok(())
    }

    #[test]
    fn the_apply_path_shares_the_finish_and_never_asks() -> TestResult {
        let repo = conflicted("apply")?;
        let edited = repo.read(FILE_EDITED)?;
        let flags = SyncFlags {
            apply: true,
            ..SyncFlags::default()
        };
        let (stdout, _, code) = finished(repo.run(flags))?;
        assert_eq!(code, 0, "{stdout}");
        // Conflicts are kept, the pending write lands, and the tail text matches `resume`'s.
        assert_eq!(repo.read(FILE_EDITED)?, edited);
        assert!(
            repo.read("CLAUDE.md")?
                .contains(&format!("my edit of {BLOCK_A}"))
        );
        assert!(repo.root.join(FILE_MISSING).is_file());
        assert!(
            stdout.contains(&i18n::sync_file_conflicts_kept(Lang::En, 1)),
            "{stdout}"
        );
        assert!(
            stdout.contains(&i18n::sync_markerless_files_interactive_only(Lang::En, 1)),
            "{stdout}"
        );
        Ok(())
    }

    #[test]
    fn what_is_decided_before_the_question_never_asks() -> TestResult {
        let clean = Repo::rendered("decided-clean")?;
        let (stdout, _, code) = finished(clean.run(SyncFlags::default()))?;
        assert_eq!(code, 0);
        assert!(stdout.contains(i18n::sync_up_to_date(Lang::En)), "{stdout}");

        let repo = conflicted("decided")?;
        let before = repo.tree()?;
        for flags in [
            SyncFlags {
                dry_run: true,
                ..SyncFlags::default()
            },
            SyncFlags {
                accept_new: true,
                ..SyncFlags::default()
            },
            SyncFlags {
                keep_mine: true,
                ..SyncFlags::default()
            },
            SyncFlags {
                yes: true,
                ..SyncFlags::default()
            },
        ] {
            let (stdout, _, code) = finished(repo.run(flags))?;
            // Only `--yes` with unanswered conflicts fails (#523).
            assert_eq!(code, u8::from(flags.yes), "{stdout}");
        }
        assert_eq!(
            before,
            repo.tree()?,
            "a run decided before the question wrote"
        );
        Ok(())
    }

    /// A rendered monorepo with the workspaces `api` (Express and Hono) and `web`.
    struct Mono {
        dir: PathBuf,
        root: PathBuf,
        config: Config,
    }

    impl Mono {
        fn config_text(harness: &str, engines: &str) -> String {
            format!(
                r#"{{"name":"demo","preset":"custom","engines":[{engines}],"language":"en","harnessVersion":"0.11.0","plugins":{{"tgrep":{{"enabled":true}}}},"monorepo":{{"enabled":true,"tool":"npm","workspaces":[{{"name":"api","path":"apps/api","libraries":["hono"],"preset":"express"}},{{"name":"web","path":"apps/web"}}],"workspaceHarness":"{harness}"}}}}"#
            )
        }

        /// The text in the shape `navori` writes it (2 spaces, a final newline), the one
        /// `recordHarnessVersion` edits in place.
        fn canonical(text: &str) -> Result<String, Box<dyn std::error::Error>> {
            let value = crate::js_json::parse(text).ok_or("config json")?;
            Ok(format!(
                "{}\n",
                value.stringify(Some(2)).ok_or("stringify")?
            ))
        }

        fn rendered(
            name: &str,
            harness: &str,
            engines: &str,
        ) -> Result<Self, Box<dyn std::error::Error>> {
            let dir = std::env::temp_dir().join(format!(
                "navori-core-sync-mono-{name}-{}",
                std::process::id()
            ));
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
            }
            let root = dir.join("repo");
            for ws in ["apps/api", "apps/web"] {
                std::fs::create_dir_all(root.join(ws))?;
            }
            let bytes = Self::canonical(&Self::config_text(harness, engines))?;
            std::fs::write(root.join("navori.config.json"), &bytes)?;
            let config = config::read(bytes.as_bytes()).map_err(|_| "config")?;
            let mono = Self { dir, root, config };
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(mono.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            let options = RenderOptions {
                workspaces: WorkspaceMode::Full,
                ..RenderOptions::default()
            };
            run_render(
                &DiskView(&mono.root),
                &mono.config,
                &mono.root,
                &options,
                Some(&mut apply),
            )
            .map_err(|e| e.message())?;
            Ok(mono)
        }

        fn read(&self, rel: &str) -> Result<String, Box<dyn std::error::Error>> {
            Ok(std::fs::read_to_string(self.root.join(rel))?)
        }

        fn tree(&self) -> Result<Tree, Box<dyn std::error::Error>> {
            let mut out = Tree::new();
            let mut stack = vec![self.dir.clone()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir)? {
                    let path = entry?.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        out.insert(path.clone(), std::fs::read(&path)?);
                    }
                }
            }
            Ok(out)
        }

        fn run(&self, flags: SyncFlags, workspace: Option<&str>) -> Result<SyncRun, String> {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            run_sync(
                &DiskView(&self.root),
                &self.config,
                &self.root,
                flags,
                workspace,
                CLACK,
                &mut apply,
            )
            .map_err(err)
        }

        fn resume(
            &self,
            resume_with: SyncResume,
            answers: &SyncAnswers,
        ) -> Result<SyncRun, String> {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            resume(
                &DiskView(&self.root),
                &self.config,
                &self.root,
                &mut apply,
                CLACK,
                resume_with,
                answers,
            )
            .map_err(err)
        }
    }

    impl Drop for Mono {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn settled(run: SyncRun) -> Result<(String, String, u8), String> {
        match run {
            SyncRun::Done {
                stdout,
                stderr,
                code,
            } => Ok((stdout, stderr, code)),
            other => Err(format!("expected Done, got {other:?}")),
        }
    }

    fn err(error: RenderError) -> String {
        format!("{error:?}")
    }

    const PLAN: SyncFlags = SyncFlags {
        dry_run: false,
        apply: false,
        yes: false,
        json: false,
        accept_new: false,
        keep_mine: false,
        accept_new_files: false,
        interactive: false,
    };
    const APPLY: SyncFlags = SyncFlags {
        apply: true,
        ..PLAN
    };
    const JSON: SyncFlags = SyncFlags { json: true, ..PLAN };

    // Covers: R2 (B2)
    #[test]
    fn a_target_that_delegates_in_the_apply_leaves_the_disk_intact() -> TestResult {
        let mono = Mono::rendered("b2", "full", r#""claude""#)?;
        // The root has a write pending; the last workspace is handed the root's config with its
        // monorepo still in it and no workspaces mode, a step only the TS answers that the root
        // and the first workspace do not share.
        std::fs::remove_file(mono.root.join(FILE_MISSING))?;
        let view = DiskView(&mono.root);
        let mut run = match Run::resolve(&view, &mono.config, &mono.root, None).map_err(err)? {
            Ok(run) => run,
            Err(_) => return Err("the targets did not resolve".into()),
        };
        assert_eq!(run.targets.len(), 3, "root and two workspaces");
        let healthy = (
            run.targets[2].config.clone(),
            run.targets[2].options.clone(),
        );
        run.targets[2].config = mono.config.clone();
        run.targets[2].options.workspaces = WorkspaceMode::Refuse;
        let before = mono.tree()?;
        let mut fs = RealFs::unscoped("test");
        let mut backups = BackupStore::new(Ok(mono.dir.join("backups")), 1);
        let now = local_now();
        let mut store_fs = RealFs::unscoped("test");
        let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
        let result = apply_pass(&mut apply, &run, &Forced::new(), &[]);
        assert!(
            matches!(result, Err(RenderError::Delegate)),
            "the second workspace must delegate"
        );
        assert_eq!(
            before,
            mono.tree()?,
            "the root was written before the workspace delegated"
        );
        // The same run with that workspace as it is writes what is pending.
        (run.targets[2].config, run.targets[2].options) = healthy;
        let applied =
            apply_pass(&mut apply, &run, &Forced::new(), &[]).map_err(|e| format!("{e:?}"))?;
        assert!(applied.written >= 1, "{}", applied.written);
        assert!(mono.root.join(FILE_MISSING).is_file());
        Ok(())
    }

    // Covers: R2
    #[test]
    fn the_root_claude_gets_the_hoists_but_no_prune_candidate_and_workspaces_never_prune()
    -> TestResult {
        let mono = Mono::rendered("targets", "root", r#""claude","codex""#)?;
        let view = DiskView(&mono.root);
        let Ok(run) = Run::resolve(&view, &mono.config, &mono.root, None).map_err(err)? else {
            return Err("the targets did not resolve".into());
        };
        let labels: Vec<&str> = run.targets.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(labels, ["root", "workspace:api", "workspace:web"]);
        let root = &run.targets[0].options;
        let claude = root.root_hoist.as_ref().ok_or("no Claude hoist")?;
        let codex = root.codex_root_hoist.as_ref().ok_or("no Codex hoist")?;
        assert!(
            !claude.skills.is_empty(),
            "the root hoists for the workspaces"
        );
        assert!(
            claude.prune_candidates.is_empty(),
            "sync never prunes the root's Claude"
        );
        assert!(
            !codex.prune_candidates.is_empty(),
            "Codex receives the candidates of its own scan"
        );
        for target in &run.targets[1..] {
            let options = &target.options;
            assert!(!options.workspace_skills.as_ref().ok_or("claude")?.prune);
            assert!(
                !options
                    .codex_workspace_skills
                    .as_ref()
                    .ok_or("codex")?
                    .prune
            );
            assert!(options.root_hoist.is_none());
        }
        // `--workspace` renders no root, and a name that is not declared is not a target.
        let Ok(one) = Run::resolve(&view, &mono.config, &mono.root, Some("web")).map_err(err)?
        else {
            return Err("web did not resolve".into());
        };
        assert_eq!(one.targets.len(), 1);
        assert_eq!(one.targets[0].label, "workspace:web");
        assert!(matches!(
            Run::resolve(&view, &mono.config, &mono.root, Some("nada")).map_err(err)?,
            Err(FilterError::NotFound { .. })
        ));
        Ok(())
    }

    // Covers: R2
    #[test]
    fn a_declared_workspace_missing_on_disk_is_reported_and_never_resurrected() -> TestResult {
        let mono = Mono::rendered("orphan", "full", r#""claude""#)?;
        std::fs::remove_dir_all(mono.root.join("apps/web"))?;
        let before = mono.tree()?;
        let (stdout, _, code) = match mono.run(
            SyncFlags {
                dry_run: true,
                ..APPLY
            },
            None,
        )? {
            SyncRun::Done {
                stdout,
                stderr,
                code,
            } => (stdout, stderr, code),
            other => return Err(format!("expected Done, got {other:?}").into()),
        };
        assert_eq!(code, 0);
        assert!(stdout.contains("apps/web"), "{stdout}");
        assert!(stdout.contains("missing on disk"), "{stdout}");
        assert!(!stdout.contains("workspace:web"), "{stdout}");
        let SyncRun::Done { stdout: json, .. } = mono.run(JSON, None)? else {
            return Err("expected Done".into());
        };
        assert!(
            json.contains("\"orphanedWorkspaces\": [\n    \"apps/web\"\n  ]"),
            "{json}"
        );
        assert!(json.contains("\"label\": \"workspace:api\""), "{json}");
        assert!(!json.contains("workspace:web"), "{json}");
        assert_eq!(before, mono.tree()?, "a sync recreated what was deleted");
        Ok(())
    }

    // Covers: R2
    #[test]
    fn workspace_errors_match_the_ts_in_human_and_json() -> TestResult {
        let mono = Mono::rendered("errors", "full", r#""claude""#)?;
        let before = mono.tree()?;
        let SyncRun::Done {
            stdout,
            stderr,
            code,
        } = mono.run(APPLY, Some("nada"))?
        else {
            return Err("expected Done".into());
        };
        assert_eq!((code, stderr.as_str()), (1, ""));
        assert!(stdout.contains("navori sync"), "{stdout}");
        assert!(
            stdout.contains("Workspace 'nada' not found. Known: api, web"),
            "{stdout}"
        );
        let SyncRun::Done { stdout, code, .. } = mono.run(JSON, Some("nada"))? else {
            return Err("expected Done".into());
        };
        assert_eq!(code, 1);
        assert_eq!(
            stdout,
            "{\"command\":\"sync\",\"ok\":false,\"reason\":\"workspace-not-found\",\"detail\":\"Workspace 'nada' not found. Known: api, web\"}\n"
        );
        // A repo with no monorepo has no workspace to name.
        let repo = Repo::rendered("no-monorepo")?;
        let outcome = {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(repo.dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            run_sync(
                &DiskView(&repo.root),
                &repo.config,
                &repo.root,
                JSON,
                Some("api"),
                CLACK,
                &mut apply,
            )
            .map_err(err)?
        };
        let (stdout, _, code) = settled(outcome)?;
        assert_eq!(code, 1);
        assert!(
            stdout.contains("\"reason\":\"workspace-requires-monorepo\""),
            "{stdout}"
        );
        assert_eq!(before, mono.tree()?, "an error wrote something");
        Ok(())
    }

    // Covers: R2 (C1)
    #[test]
    fn harness_version_is_recorded_on_the_root_when_only_a_workspace_writes() -> TestResult {
        let mono = Mono::rendered("record", "full", r#""claude""#)?;
        let web_hook = "apps/web/.claude/hooks/subagent-stop-handoff.sh";
        std::fs::remove_file(mono.root.join(web_hook))?;
        // The render recorded the current version; an older one is what a sync must bring up.
        let recorded = mono.read("navori.config.json")?;
        std::fs::write(
            mono.root.join("navori.config.json"),
            recorded.replace(crate::STAMP_VERSION, "0.11.0"),
        )?;
        let before = mono.read("navori.config.json")?;
        assert!(before.contains("0.11.0"), "{before}");
        let (stdout, _, code) = settled(mono.run(APPLY, Some("web"))?)?;
        assert_eq!(code, 0, "{stdout}");
        assert!(
            mono.root.join(web_hook).is_file(),
            "the workspace was not synced"
        );
        let after = mono.read("navori.config.json")?;
        assert_ne!(before, after, "the version was not recorded");
        assert!(after.contains(crate::STAMP_VERSION), "{after}");
        // Nothing written: nothing recorded.
        let again = mono.read("navori.config.json")?;
        let (_, _, code) = settled(mono.run(APPLY, Some("web"))?)?;
        assert_eq!(code, 0);
        assert_eq!(again, mono.read("navori.config.json")?);
        Ok(())
    }

    // Covers: R2
    #[test]
    fn conflicts_carry_their_target_and_the_prefix_outside_the_root() -> TestResult {
        let mono = Mono::rendered("labels", "full", r#""claude""#)?;
        // `idioma-rol` is the root's; the workspace's own context block is `contexto-monorepo`.
        for (rel, id) in [
            ("CLAUDE.md", "idioma-rol"),
            ("apps/web/CLAUDE.md", "contexto-monorepo"),
        ] {
            let close = format!("<!-- /navori:managed id=\"{id}\" -->");
            let text = mono.read(rel)?;
            std::fs::write(
                mono.root.join(rel),
                text.replacen(&close, &format!("mine in {rel}\n{close}"), 1),
            )?;
        }
        let SyncRun::Done { stdout, .. } = mono.run(JSON, None)? else {
            return Err("expected Done".into());
        };
        assert!(
            stdout.contains("\"path\": \"CLAUDE.md (idioma-rol)\""),
            "{stdout}"
        );
        assert!(
            stdout.contains("\"path\": \"[workspace:web] CLAUDE.md (contexto-monorepo)\""),
            "{stdout}"
        );
        let human = SyncFlags {
            dry_run: true,
            ..APPLY
        };
        let SyncRun::Done { stdout, .. } = mono.run(human, None)? else {
            return Err("expected Done".into());
        };
        for title in [
            "Plan [root]:",
            "Plan [workspace:api]:",
            "Plan [workspace:web]:",
        ] {
            assert!(stdout.contains(title), "{title}: {stdout}");
        }
        assert!(stdout.contains("2 conflict(s)"), "{stdout}");
        // `--yes` stops on the unanswered conflicts of both targets.
        let yes = SyncFlags {
            yes: true,
            apply: false,
            ..APPLY
        };
        let (stdout, _, code) = settled(mono.run(yes, None)?)?;
        assert_eq!(code, 1);
        assert!(
            stdout
                .contains("- [workspace:web] CLAUDE.md (contexto-monorepo): managed block edited"),
            "{stdout}"
        );
        Ok(())
    }

    // Covers: R2 (F5)
    #[test]
    fn a_run_that_asks_over_several_targets_labels_each_question_and_resolves_its_own_target()
    -> TestResult {
        let mono = Mono::rendered("ask", "full", r#""claude""#)?;
        let edits = [
            ("CLAUDE.md", "idioma-rol"),
            ("apps/web/CLAUDE.md", "contexto-monorepo"),
        ];
        for (rel, id) in edits {
            let close = format!("<!-- /navori:managed id=\"{id}\" -->");
            let text = mono.read(rel)?;
            std::fs::write(
                mono.root.join(rel),
                text.replacen(&close, &format!("mine in {rel}\n{close}"), 1),
            )?;
        }
        let before = mono.tree()?;
        let SyncRun::Ask {
            stdout,
            questions,
            resume: resume_with,
        } = mono.run(SyncFlags::default(), None)?
        else {
            return Err("expected the run over several targets to ask".into());
        };
        assert_eq!(before, mono.tree()?, "asking wrote something");
        assert!(stdout.contains("Plan [workspace:web]:"), "{stdout}");
        // The conflicts of every target, in target order, each under its own label.
        let preambles: Vec<&str> = questions
            .blocks
            .iter()
            .map(|q| q.preamble.as_str())
            .collect();
        assert_eq!(preambles.len(), 2);
        assert!(preambles[0].contains("Conflict [root] CLAUDE.md:idioma-rol"));
        assert!(preambles[1].contains("Conflict [workspace:web] CLAUDE.md:contexto-monorepo"));
        // The root keeps its edit, the workspace accepts the new block.
        let answered = SyncAnswers {
            gate: GateAnswer::Interactive,
            accept_blocks: vec![false, true],
            accept_files: vec![],
        };
        let (_, _, code) = settled(mono.resume(*resume_with, &answered)?)?;
        assert_eq!(code, 0);
        assert!(mono.read("CLAUDE.md")?.contains("mine in CLAUDE.md"));
        assert!(
            !mono
                .read("apps/web/CLAUDE.md")?
                .contains("mine in apps/web/CLAUDE.md")
        );
        Ok(())
    }
}
