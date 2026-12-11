//! `navori sync` without prompts over a root without workspaces (`commands/sync.ts`, spec 0058
//! T29, spec 0059 T21).
//!
//! The run plans every configured engine in preview through the render's shared target
//! ([`plan_target`]), reports it, and with `--apply`/`--yes` plans again with the bulk resolution
//! (`--accept-new` overwrites every conflicting `CLAUDE.md` block through `forceIds`; `--keep-mine`
//! keeps them, which is what the engine does anyway) and commits it as `render` does: Claude, then
//! each other engine in config order. `--accept-new-files` first writes the rendered version of
//! every whole file that kept its marker (`applyFileResolutions`, with its own backup), each
//! recomposed with the plugin hook extensions that target it. Sync writes no ignore file and
//! touches no registry.
//!
//! Accepting a file the TS cannot bind to its prepared apply (a prose engine's file, or one that is
//! not an observed destination) makes the TS throw; that run is the TS's, decided before any
//! output.
//!
//! Every branch that would prompt (`p.select`, `p.confirm`) is unreachable natively: the manifest
//! entry `requires` one of `apply`, `yes`, `dry-run`, `json`, `accept-new`, `keep-mine` or
//! `accept-new-files`, and a run that still reaches a prompt returns [`SyncRun::Delegate`] before
//! any output.

use std::collections::BTreeSet;
use std::path::Path;

use crate::commit::{CommitInput, commit_writes};
use crate::config::{Config, HarnessRecord, effective_config, record_harness_version};
use crate::diff::format_line_diff;
use crate::fs::write_file_atomic;
use crate::i18n;
use crate::js_json::{JsObject, JsValue};
use crate::markers::{CommentStyle, InjectStatus, extract_managed_content};
use crate::render::block_plan::{AssetStatus, PlanAsset};
use crate::render::claude::ClaudeEnginePlan;
use crate::render::codex_hooks::codex_hook_extension_target;
use crate::render::collect::{PendingWrite, RepoView, SkippedFile};
use crate::render::command::{
    Apply, RenderError, RenderOptions, TargetPlan, TargetScope, append_codex_trust_hints,
    commit_target, plan_target,
};
use crate::render::context::Lang;
use crate::render::plugins::load_enabled_plugins;
use crate::render::report::{Clack, status_symbol, written};
use crate::render::sub_blocks::{SubBlockCtx, SubBlocks, apply_hook_extension};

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
    /// `CLAUDE.md (<id>)` or the file's path.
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

fn plan(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    force_ids: BTreeSet<String>,
) -> Result<TargetPlan, RenderError> {
    let options = RenderOptions {
        force_ids,
        ..RenderOptions::default()
    };
    plan_target(view, config, &TargetScope::root(repo_root), &options)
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

fn file_conflict(skip: &SkippedFile, view: &dyn RepoView, engine: Option<&str>) -> SyncConflict {
    SyncConflict {
        path: engine.map_or_else(
            || skip.rel_path.clone(),
            |engine| format!("[{engine}] {}", skip.rel_path),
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

/// `collectTargetConflicts` of the root target.
#[must_use]
pub fn conflicts(target: &TargetPlan, view: &dyn RepoView) -> Vec<SyncConflict> {
    let mut out = Vec::new();
    let Some(plan) = &target.claude else {
        return extra_conflicts(target, view, out);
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
                path: format!("CLAUDE.md ({id})"),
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
            out.push(file_conflict(skip, view, None));
        }
    }
    extra_conflicts(target, view, out)
}

fn extra_conflicts(
    target: &TargetPlan,
    view: &dyn RepoView,
    mut out: Vec<SyncConflict>,
) -> Vec<SyncConflict> {
    for engine in &target.extra_engines {
        for skip in engine.skipped() {
            if skip.status == Some(InjectStatus::UserModifiedSkipped) {
                out.push(file_conflict(skip, view, Some(&engine.engine)));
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

/// `reportTargetPlan` of the root target, uncolored.
fn report(clack: Clack, lang: Lang, target: &TargetPlan, view: &dyn RepoView) -> String {
    let mut lines = vec![i18n::sync_plan_title("root")];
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
    /// The engines' writes (`countTargetWrites` of the committed target).
    written: usize,
    /// `collectTargetBackups`: `(<engine>, path)` of each engine that took one.
    backups: Vec<(String, String)>,
    /// `applyFileResolutions`: files written (relative paths), files dropped because they
    /// changed (display paths), the backup.
    files_applied: Vec<String>,
    files_dropped: Vec<String>,
    files_backup: Option<String>,
    /// `applyFileResolutions`' `error`: the accepted files failed to write, so the run stops
    /// before the engine commit, as the TS does.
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

/// `prepareSyncApply(targets, accepted, resolutions)`, `applyFileResolutions` and `commit()`,
/// plus `recordHarnessVersionIfWritten`.
fn apply_pass(
    apply: &mut Apply<'_>,
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    force_ids: BTreeSet<String>,
    accepted: &[&SyncConflict],
) -> Result<Applied, RenderError> {
    let lang = config.lang();
    let mut target = plan(view, config, repo_root, force_ids)?;
    let refreshed = refresh_accepted(view, config, &mut target, accepted)?;
    // `applyFileResolutions`: re-checked right before the write; a changed file is dropped.
    let mut files_applied = Vec::new();
    let mut files_dropped = Vec::new();
    let mut pending: Vec<PendingWrite> = Vec::new();
    for (conflict, write) in accepted.iter().zip(refreshed) {
        if !still_matches(view, conflict) {
            files_dropped.push(conflict.path.clone());
            continue;
        }
        files_applied.push(conflict.rel_path.clone());
        if !pending.iter().any(|w| w.rel_path == write.rel_path) {
            pending.push(write);
        }
    }
    let mut files_backup = None;
    let mut real_writes = 0;
    if !pending.is_empty() {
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
        let committed = match commit_writes(apply.fs, apply.backups, &mut pending, &[], &input) {
            Ok(committed) => committed,
            Err(error) => {
                return Ok(Applied {
                    written: 0,
                    backups: Vec::new(),
                    files_applied: Vec::new(),
                    files_dropped,
                    files_backup: None,
                    files_error: Some(RenderError::Commit(error).message()),
                    stderr: String::new(),
                });
            }
        };
        files_backup = committed.backup_path.map(|p| p.display().to_string());
        real_writes += committed.real_writes;
    }
    let (claude_backup, engine_writes) =
        commit_target(apply, &TargetScope::root(repo_root), &mut target, lang)?;
    real_writes += engine_writes;
    let backups = claude_backup
        .map(|path| ("claude".to_owned(), path))
        .into_iter()
        .chain(
            target
                .extra_engines
                .iter()
                .filter_map(|e| e.backup_path.clone().map(|path| (e.engine.clone(), path))),
        )
        .collect();
    let mut stderr = String::new();
    if real_writes > 0 {
        let record = view
            .read("navori.config.json")
            .map_or(HarnessRecord::Unreadable, |text| {
                record_harness_version(&text, crate::STAMP_VERSION)
            });
        match &record {
            HarnessRecord::Recorded(text) => {
                write_file_atomic(apply.fs, &repo_root.join("navori.config.json"), text)
                    .map_err(RenderError::Record)?;
            }
            HarnessRecord::NonCanonical | HarnessRecord::Unreadable => {
                stderr = format!("{}\n", i18n::harness_version_not_recorded(record.as_str()));
            }
            HarnessRecord::Unchanged => {}
        }
    }
    Ok(Applied {
        written: target_writes(&target),
        backups,
        files_applied,
        files_dropped,
        files_backup,
        files_error: None,
        stderr,
    })
}

/// `buildBulkResolutions(plans, "accept-new")`: every conflicting block id.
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

/// `buildSyncJson` for the root target.
#[allow(
    clippy::too_many_arguments,
    reason = "the meta object of `buildSyncJson`, field for field"
)]
fn sync_json(
    target: &TargetPlan,
    conflicts: &[SyncConflict],
    resolved: &[String],
    flags: SyncFlags,
    ok: bool,
    mode: &str,
    written_total: usize,
    backups: &[(String, String)],
) -> JsValue {
    let pending = target_writes(target);
    // A skip (or conflict) whose file `--accept-new-files` just wrote is no longer one.
    let still_skipped =
        |rel: &str, resolvable: bool| !resolvable || !resolved.iter().any(|r| r == rel);
    let pair = |path: &str, status: &str| {
        object(vec![
            ("path", JsValue::string(path)),
            ("status", JsValue::string(status)),
        ])
    };
    let skips = |skipped: &mut dyn Iterator<Item = &SkippedFile>| {
        JsValue::Array(
            skipped
                .filter(|s| still_skipped(&s.rel_path, s.resolution.is_some()))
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
    let engines = target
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
                ("skipped", skips(&mut engine.skipped().into_iter())),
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
    let claude = target.claude.as_ref();
    let target = object(vec![
        ("label", JsValue::string("root")),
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
            skips(&mut claude.iter().flat_map(|plan| plan.skipped.iter())),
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
    ]);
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
        ("targets", JsValue::Array(vec![target])),
        (
            "conflicts",
            JsValue::Array(
                conflicts
                    .iter()
                    .filter(|c| c.block || still_skipped(&c.rel_path, c.bulk))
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
        ("orphanedWorkspaces", JsValue::Array(Vec::new())),
        ("pending", number(pending)),
        ("written", number(written_total)),
        (
            "backups",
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
            ),
        ),
    ]);
    object(entries)
}

/// `syncCommand.run` on a solo-Claude root without workspaces, after the config was read.
/// `apply` is used only when the run writes.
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
    clack: Clack,
    apply: &mut Apply<'_>,
) -> Result<SyncRun, RenderError> {
    let lang = config.lang();
    // `renderSyncTarget(target, true)`: the dry-run commit appends the Codex trust hint too.
    let mut preview = plan(view, config, repo_root, BTreeSet::new())?;
    append_codex_trust_hints(config, repo_root, &mut preview.extra_engines)?;
    let conflicts = conflicts(&preview, view);
    let pending = target_writes(&preview);
    let accept_files = flags.accept_new_files;
    // Accepting a file `prepareSyncApply` cannot bind throws in the TS: its run, before any output.
    if accept_files
        && (flags.apply || flags.yes)
        && conflicts
            .iter()
            .any(|c| !c.block && c.bulk && !bindable(&preview, c))
    {
        return Ok(SyncRun::Delegate);
    }
    // `conflictsBlockYes`: a bulk mode answers everything; `--accept-new-files` only the files.
    let blocked_yes =
        flags.yes && flags.bulk().is_none() && conflicts.iter().any(|c| c.block || !accept_files);
    let force_ids = if flags.accept_new {
        accept_new_ids(&preview)
    } else {
        BTreeSet::new()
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
            let applied = apply_pass(apply, view, config, repo_root, force_ids, accepted)?;
            if let Some(detail) = applied.files_error {
                // `{ command, ok: false, reason: "write-failed", detail, backups }`, compact.
                let value = object(vec![
                    ("command", JsValue::string("sync")),
                    ("ok", JsValue::Bool(false)),
                    ("reason", JsValue::string("write-failed")),
                    ("detail", JsValue::string(&detail)),
                    ("backups", JsValue::Array(Vec::new())),
                ]);
                let text = value.stringify(None).ok_or_else(|| {
                    RenderError::Thrown("sync: cannot serialize the --json result".to_owned())
                })?;
                return Ok(SyncRun::Done {
                    stdout: format!("{text}\n"),
                    stderr: String::new(),
                    code: 1,
                });
            }
            backups.extend(applied.files_backup.map(|p| ("root:sync".to_owned(), p)));
            backups.extend(
                applied
                    .backups
                    .into_iter()
                    .map(|(engine, p)| (format!("root:{engine}"), p)),
            );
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
    out.push_str(&report(clack, lang, &preview, view));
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
            return ask(
                view, config, repo_root, flags, clack, out, &conflicts, &preview,
            );
        }
        None => {}
    }
    let resolvable = conflicts.iter().filter(|c| !c.block && c.bulk).count();
    finish(
        view,
        config,
        repo_root,
        apply,
        clack,
        out,
        Finish {
            flags,
            conflicts: &conflicts,
            force_ids,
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
#[allow(
    clippy::too_many_arguments,
    reason = "the run's context, field for field, handed to the question builder"
)]
fn ask(
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    flags: SyncFlags,
    clack: Clack,
    out: String,
    conflicts: &[SyncConflict],
    preview: &TargetPlan,
) -> Result<SyncRun, RenderError> {
    let lang = config.lang();
    plan(view, config, repo_root, accept_new_ids(preview))?;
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
                i18n::sync_conflict_header("root", &c.id),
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
                i18n::sync_file_conflict_header(lang, "root", &c.path),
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
    let SyncResume { flags, conflicts } = resume;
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
    let mut force_ids = BTreeSet::new();
    let mut accepted: Vec<&SyncConflict> = Vec::new();
    let answerable = if went_interactive {
        if answers.accept_blocks.len() != blocks.len() || answers.accept_files.len() != files.len()
        {
            return Err(RenderError::Thrown(
                "sync: the answers do not match the questions".to_owned(),
            ));
        }
        // Keep needs no instruction: the engine already refuses a hand-edited block.
        force_ids.extend(
            blocks
                .iter()
                .zip(&answers.accept_blocks)
                .filter(|(_, accept)| **accept)
                .map(|(c, _)| c.id.clone()),
        );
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
    finish(
        view,
        config,
        repo_root,
        apply,
        clack,
        String::new(),
        Finish {
            flags,
            conflicts: &conflicts,
            force_ids,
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
    /// The `CLAUDE.md` blocks to overwrite (`forceIds`).
    force_ids: BTreeSet<String>,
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
    view: &dyn RepoView,
    config: &Config,
    repo_root: &Path,
    apply: &mut Apply<'_>,
    clack: Clack,
    mut out: String,
    run: Finish<'_>,
) -> Result<SyncRun, RenderError> {
    let lang = config.lang();
    let Finish {
        flags,
        conflicts,
        force_ids,
        accepted,
        answerable,
        went_interactive,
        asked,
    } = run;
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
    let applied = match apply_pass(apply, view, config, repo_root, force_ids, &accepted) {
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
    if let Some(error) = &applied.files_error {
        out.push_str(&clack.cancel(error));
        return Ok(done(out, String::new(), 1));
    }
    if let Some(backup) = &applied.files_backup {
        out.push_str(&clack.message(&format!("{} [root:sync] {backup}", i18n::BACKUP_LABEL)));
    }
    // A replaced markerless file survives only in the backup: say where.
    if file_conflicts
        .iter()
        .filter(|c| c.markerless)
        .any(|c| applied.files_applied.contains(&c.rel_path))
    {
        out.push_str(&clack.message(i18n::sync_markerless_backup_hint(lang)));
    }
    for (engine, backup) in &applied.backups {
        out.push_str(&clack.message(&format!("{} [root:{engine}] {backup}", i18n::BACKUP_LABEL)));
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
            let mut fs = RealFs::default();
            let mut backups = BackupStore::new(Ok(repo.dir.join("backups")), 1);
            let now = local_now();
            let mut apply = Apply {
                fs: &mut fs,
                backups: &mut backups,
                now: &now,
            };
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
            let mut fs = RealFs::default();
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut apply = Apply {
                fs: &mut fs,
                backups: &mut backups,
                now: &now,
            };
            run_sync(
                &DiskView(&self.root),
                &self.config,
                &self.root,
                flags,
                CLACK,
                &mut apply,
            )
        }

        fn resume(
            &self,
            resume_with: SyncResume,
            answers: &SyncAnswers,
        ) -> Result<SyncRun, RenderError> {
            let mut fs = RealFs::default();
            let mut backups = BackupStore::new(Ok(self.dir.join("backups")), 1);
            let now = local_now();
            let mut apply = Apply {
                fs: &mut fs,
                backups: &mut backups,
                now: &now,
            };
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
}
