//! `navori render --all [--prune] [--verbose] [--json] [--apply] [--force]` (spec 0071 R2-R5d):
//! `renderAllRepos` of `commands/render.ts`.
//!
//! The run has two phases, and only the second one may output or write:
//!
//! 1. **Silent pre-pass.** The registry is read and, with `--prune`, the post-prune list is
//!    *computed* (not written). Every listed repo that exists and has a config is admitted like a
//!    single-repo `render` and planned in preview. A monorepo renders natively under any
//!    `workspaceHarness` (`full`, `minimal`, `root`); a config the native cannot reproduce
//!    (including one the TS would report as zod-invalid), a delegating plan, an unusable `HOME` or an unmodeled registry hands the WHOLE run to the TS
//!    before any output or effect. Missing repos and repos without a config are rows, not
//!    delegations.
//! 2. **Run.** Prune the registry (the same list the pre-pass planned; any difference delegates),
//!    then print the rows. With `--apply` each repo goes through the native single-repo apply with
//!    ONE [`BackupStore`] for the batch (#82) and `repo_registry::refresh_name` for the cached
//!    name. A step that declines after the pre-pass accepted it becomes that repo's error row,
//!    never a partial write.
//!
//! The repo loop (pre-pass planning, rows, report) is shared with `navori workspace render`
//! through [`Unplannable`]: the one place the two differ is a repo the native render cannot plan,
//! which hands the whole `render --all` run to the TS but is an error row of `workspace render`
//! (nothing under `workspace` delegates).
//!
//! `--cwd` is accepted and ignored, as in the TS. Conflict markers (#1660) make a repo's row an
//! error and write nothing there: a declared divergence (R5d), the pinned TS rendered over them.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use navori_core::backup::{BackupStore, backup_root};
use navori_core::collate::{compare_ascii, default_locale_modeled};
use navori_core::config::{self, Config, Delegate};
use navori_core::conflict_markers::{self, ConflictFile};
use navori_core::i18n;
use navori_core::js_json::{JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::render::claude_md::has_monorepo_workspaces;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{RenderOptions, RenderPlan, plan_render};
use navori_core::render::monorepo::{WorkspaceMode, workspace_harness};
use navori_core::render::report::{Clack, status_symbol, written};
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::cause::CauseId;
use crate::render::{
    Admitted, RenderArgs, admit_with, apply_render, config_name, configured_engines, home,
    parse_flags,
};
use crate::{Outcome, clack};

/// What the batch does with a repo the native render cannot plan (see the module docs).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unplannable {
    /// `render --all`: the whole run is the TS's, before any output or effect.
    Delegate,
    /// `workspace render`: an error row naming the cause and `navori render` as the way out, and
    /// a `missing` row that names the way to fix the manifest.
    Row,
}

/// One repo of a batch: the name its row carries and its path.
pub(crate) struct RepoTarget {
    pub(crate) name: String,
    pub(crate) path: String,
}

/// The state of one repo after the pre-pass.
pub(crate) enum Prepared {
    /// The path is gone.
    Missing,
    /// The path exists without `navori.config.json`.
    NoConfig,
    /// The native render cannot plan it (only under [`Unplannable::Row`]).
    Unplannable,
    /// A repo the native render admits, with its preview plan.
    Ready(Box<Ready>),
}

pub(crate) struct Ready {
    config: Config,
    plan: RenderPlan,
}

/// One row of the batch (`RepoRenderRow`).
pub(crate) struct Row {
    name: String,
    status: &'static str,
    detail: String,
    conflicts: usize,
    changed: Vec<(String, String)>,
    warnings: Vec<String>,
}

impl Row {
    fn failed(name: &str, status: &'static str, detail: String) -> Self {
        Self {
            name: name.to_owned(),
            status,
            detail,
            conflicts: 0,
            changed: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// The roll-up of `rollupRenderRows`.
pub(crate) struct Rollup {
    pub(crate) failed: usize,
    pending: usize,
    conflicts: usize,
    warnings: usize,
    ok: usize,
}

pub(crate) fn rollup(rows: &[Row]) -> Rollup {
    let failed = rows
        .iter()
        .filter(|r| r.status == "error" || r.status == "missing")
        .count();
    Rollup {
        failed,
        pending: rows
            .iter()
            .filter(|r| r.status == "written" || r.status == "would-write")
            .count(),
        conflicts: rows.iter().map(|r| r.conflicts).sum(),
        warnings: rows.iter().map(|r| r.warnings.len()).sum(),
        ok: rows.len() - failed,
    }
}

/// `detail.replace(/\n\s*/g, "; ")`: one line per repo in the table.
fn flatten(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            while chars.next_if(|next| next.is_whitespace()).is_some() {}
            out.push_str("; ");
        } else {
            out.push(c);
        }
    }
    out
}

/// `summarizeRenderEntries(counts)`.
fn summarize(counts: &[(&'static str, usize)]) -> String {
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
    ] {
        if count(status) > 0 {
            parts.push(format!("{} {label}", count(status)));
        }
    }
    let removed = count("removed-condition-false") + count("removed-trimmed");
    if removed > 0 {
        parts.push(format!("{removed} removed"));
    }
    if count("unchanged") > 0 {
        parts.push(format!("{} unchanged", count("unchanged")));
    }
    parts.join(", ")
}

/// The row of a render that produced `plan` (preview or applied).
fn row_of(name: &str, plan: &RenderPlan, preview: bool) -> Row {
    let counts = plan.status_counts();
    let conflicts = counts
        .iter()
        .find(|(s, _)| *s == "user-modified-skipped")
        .map_or(0, |(_, n)| *n);
    let mut changed: Vec<(String, String)> = Vec::new();
    let mut engine_files: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut warn = |list: &[String]| {
        for w in list {
            if !warnings.contains(w) {
                warnings.push(w.clone());
            }
        }
    };
    // The root's Claude engine and other engines, then each workspace's, in the TS's walk order.
    let scopes: Vec<_> = std::iter::once((plan.claude.as_ref(), plan.extra_engines.as_slice()))
        .chain(
            plan.workspaces
                .iter()
                .map(|ws| (ws.claude.as_ref(), ws.extra_engines.as_slice())),
        )
        .collect();
    // `allEntries`: every scope's CLAUDE.md blocks come before any engine file.
    for (claude, _) in &scopes {
        for (id, status) in claude.iter().flat_map(|c| &c.claude_md_entries) {
            if status.as_str() != "unchanged" {
                changed.push((id.clone(), status.as_str().to_owned()));
            }
        }
    }
    for (claude, extra_engines) in scopes {
        if let Some(claude) = claude {
            for (path, status) in written(claude) {
                if path != "CLAUDE.md" {
                    engine_files.push((path.to_owned(), status.to_owned()));
                }
            }
            warn(&claude.warnings);
        }
        for engine in extra_engines {
            for (path, status) in engine.written() {
                if path != "CLAUDE.md" {
                    engine_files.push((path.to_owned(), status.to_owned()));
                }
            }
            warn(engine.warnings());
        }
    }
    changed.extend(engine_files.into_iter().filter(|(_, s)| s != "unchanged"));
    let status = if plan.has_pending_writes() {
        if preview { "would-write" } else { "written" }
    } else {
        "up-to-date"
    };
    Row {
        name: name.to_owned(),
        status,
        detail: summarize(&counts),
        conflicts,
        changed,
        warnings,
    }
}

/// The error row of a repo whose managed files carry unresolved conflict markers (R5d).
fn conflict_row(name: &str, config: &Config, conflicts: &[ConflictFile]) -> Row {
    let list: Vec<String> = conflicts
        .iter()
        .map(|c| format!("  {}:{}", c.path, c.line))
        .collect();
    let detail = format!(
        "{}\n{}",
        i18n::conflict_markers_refusal(config.lang(), "render"),
        list.join("\n")
    );
    Row::failed(name, "error", flatten(&detail))
}

fn number(n: usize) -> JsValue {
    JsValue::Number(n as f64)
}

fn json_report(mode: &str, rows: &[Row]) -> Option<String> {
    let sum = rollup(rows);
    let mut summary = JsObject::new();
    summary.insert("ok", number(sum.ok));
    summary.insert("pending", number(sum.pending));
    summary.insert("conflicts", number(sum.conflicts));
    summary.insert("warnings", number(sum.warnings));
    summary.insert("failed", number(sum.failed));
    let repos = rows
        .iter()
        .map(|row| {
            let mut object = JsObject::new();
            object.insert("name", JsValue::string(&row.name));
            object.insert("status", JsValue::string(row.status));
            object.insert("detail", JsValue::string(&row.detail));
            object.insert("conflicts", number(row.conflicts));
            let changed = row
                .changed
                .iter()
                .map(|(id, status)| {
                    let mut entry = JsObject::new();
                    entry.insert("id", JsValue::string(id));
                    entry.insert("status", JsValue::string(status));
                    JsValue::Object(entry)
                })
                .collect();
            object.insert("changed", JsValue::Array(changed));
            object.insert(
                "warnings",
                JsValue::Array(row.warnings.iter().map(|w| JsValue::string(w)).collect()),
            );
            JsValue::Object(object)
        })
        .collect();
    let mut root = JsObject::new();
    root.insert("command", JsValue::string("render"));
    root.insert("scope", JsValue::string("all"));
    root.insert("ok", JsValue::Bool(sum.failed == 0));
    root.insert("mode", JsValue::string(mode));
    root.insert("repos", JsValue::Array(repos));
    root.insert("summary", JsValue::Object(summary));
    let text = JsValue::Object(root).stringify(Some(2))?;
    Some(format!("{text}\n"))
}

/// How a line of the report is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    /// `p.log.message`.
    Message,
    /// `p.log.warn`.
    Warn,
}

/// `reportRepoRenderRows`: the lines before the outro, and the roll-up with its summary.
pub(crate) struct Report {
    pub(crate) lines: Vec<(Level, String)>,
    pub(crate) sum: Rollup,
    /// `ok/total ok · n would change · ...`, the tail of the outro.
    pub(crate) summary: String,
}

/// [`report`] and the `render --all` outro, drawn by `clack`: returns the text and the roll-up.
fn human_rows(clack: Clack, rows: &[Row], preview: bool, verbose: bool) -> (String, Rollup) {
    let Report {
        lines,
        sum,
        summary,
    } = report(rows, preview, verbose);
    let mut out = String::new();
    for (level, text) in &lines {
        out.push_str(&match level {
            Level::Message => clack.message(text),
            Level::Warn => clack.warn(text),
        });
    }
    out.push_str(&clack.outro(&if sum.failed > 0 {
        format!("Done with errors {summary}")
    } else if preview {
        format!("Preview {summary}")
    } else {
        format!("Done {summary}")
    }));
    (out, sum)
}

/// `reportRepoRenderRows`, plain.
pub(crate) fn report(rows: &[Row], preview: bool, verbose: bool) -> Report {
    let mut lines: Vec<(Level, String)> = Vec::new();
    let mut table: Vec<String> = Vec::new();
    for row in rows {
        let glyph = if row.conflicts > 0 {
            "!"
        } else {
            match row.status {
                "written" => "\u{2713}",
                "would-write" | "up-to-date" => "\u{b7}",
                _ => "\u{2717}",
            }
        };
        let detail = if row.detail.is_empty() {
            String::new()
        } else {
            format!("  {}", row.detail)
        };
        table.push(format!("  {glyph} {}  {}{detail}", row.name, row.status));
        if verbose {
            for (id, status) in &row.changed {
                table.push(format!("      {} {id} ({status})", status_symbol(status)));
            }
        }
    }
    if !table.is_empty() {
        lines.push((Level::Message, table.join("\n")));
    }
    let sum = rollup(rows);
    if sum.conflicts > 0 {
        let names: Vec<&str> = rows
            .iter()
            .filter(|r| r.conflicts > 0)
            .map(|r| r.name.as_str())
            .collect();
        lines.push((
            Level::Warn,
            format!(
                "{} hand-edited managed block(s) left untouched in: {}. Reconcile with 'navori sync' in that repo, or re-apply with '--force'.",
                sum.conflicts,
                names.join(", ")
            ),
        ));
    }
    if sum.warnings > 0 {
        let mut by_message: Vec<(&str, Vec<&str>)> = Vec::new();
        for row in rows {
            for warning in &row.warnings {
                match by_message.iter_mut().find(|(m, _)| m == warning) {
                    Some((_, names)) => names.push(&row.name),
                    None => by_message.push((warning, vec![&row.name])),
                }
            }
        }
        for (message, names) in by_message {
            lines.push((Level::Warn, format!("{message}\nin: {}", names.join(", "))));
        }
    }
    let summary = format!(
        "{}/{} ok \u{b7} {} {} \u{b7} {} conflict \u{b7} {} warning \u{b7} {} failed",
        sum.ok,
        rows.len(),
        sum.pending,
        if preview { "would change" } else { "changed" },
        sum.conflicts,
        sum.warnings,
        sum.failed
    );
    Report {
        lines,
        sum,
        summary,
    }
}

/// The pre-pass verdict for one repo. A repo the native render cannot plan is
/// [`Prepared::Unplannable`]; the policy decides what that means.
fn prepare(path: &str, manifest_entry: &Command, force: bool) -> Prepared {
    let root = Path::new(path);
    if !root.exists() {
        return Prepared::Missing;
    }
    if !root.join("navori.config.json").exists() {
        return Prepared::NoConfig;
    }
    let args = RenderArgs {
        cwd: PathBuf::from(path),
        dry_run: false,
        json: false,
        apply: false,
        force,
        prune: false,
        workspace: None,
    };
    let Some(Admitted { config, .. }) = admit_with(args, manifest_entry, true) else {
        return Prepared::Unplannable;
    };
    let options = RenderOptions {
        force,
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    match plan_render(&DiskView(root), &config, root, &options) {
        Ok(plan) => Prepared::Ready(Box::new(Ready { config, plan })),
        Err(_) => Prepared::Unplannable,
    }
}

/// Plans every target in preview, before anything is written. `None` is the whole run handed to
/// the TS: only under [`Unplannable::Delegate`], and before any output or effect.
pub(crate) fn plan_all(
    targets: &[RepoTarget],
    manifest_entry: &Command,
    force: bool,
    policy: Unplannable,
) -> Option<Vec<Prepared>> {
    let mut prepared = Vec::with_capacity(targets.len());
    for target in targets {
        let state = prepare(&target.path, manifest_entry, force);
        if matches!(state, Prepared::Unplannable) && policy == Unplannable::Delegate {
            return None;
        }
        prepared.push(state);
    }
    Some(prepared)
}

/// Why [`prepare`] could not plan `root`, in one line, for the error row of
/// [`Unplannable::Row`]. Mirrors the checks of `admit_with` and the plan.
fn why_unplannable(root: &Path, manifest_entry: &Command) -> String {
    if !root.is_dir() {
        return "the path is not a directory".to_owned();
    }
    let bytes = match std::fs::read(root.join("navori.config.json")) {
        Ok(bytes) => bytes,
        Err(e) => return format!("navori.config.json cannot be read ({e})"),
    };
    let config = match config::read(&bytes) {
        Ok(config) => config,
        Err(Delegate::NotUtf8) => return "navori.config.json is not UTF-8".to_owned(),
        Err(Delegate::Json) => return "navori.config.json is not valid JSON".to_owned(),
        Err(Delegate::RetiredKeys) => return "navori.config.json uses retired keys".to_owned(),
        Err(Delegate::Schema) => {
            return "navori.config.json does not match the config schema".to_owned();
        }
    };
    if let Some(allowed) = manifest_entry
        .when
        .as_ref()
        .and_then(|w| w.engines.as_ref())
    {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return "its engines are outside the ones the native render supports".to_owned();
        }
    }
    if has_monorepo_workspaces(&config.data)
        && !matches!(
            workspace_harness(&config.data).as_str(),
            "full" | "minimal" | "root"
        )
    {
        return "its monorepo workspaceHarness is not one the native render models".to_owned();
    }
    "its plan uses something the native render does not model".to_owned()
}

/// What [`render_rows`] needs besides the repos.
pub(crate) struct Batch<'a> {
    /// The manifest entry of `render` (its `when.engines`).
    pub(crate) manifest_entry: &'a Command,
    pub(crate) preview: bool,
    pub(crate) force: bool,
    /// The policy [`plan_all`] ran with.
    pub(crate) policy: Unplannable,
    /// Where `--apply` refreshes the cached repo name; `None` skips the refresh.
    pub(crate) registry: Option<RepoRegistry<'a>>,
}

/// One row per `(target, state)`, in order. With `--apply` each repo goes through the native
/// single-repo apply with `backups`, ONE store for the batch: its counter keeps two repos with
/// the same directory name apart (#82). A repo whose apply fails is its own error row; the rest
/// still run.
pub(crate) fn render_rows<'t>(
    items: impl Iterator<Item = (&'t RepoTarget, &'t Prepared)>,
    batch: &Batch<'_>,
    backups: &mut BackupStore,
) -> Vec<Row> {
    let options = RenderOptions {
        force: batch.force,
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    let mut rows = Vec::new();
    for (target, state) in items {
        let name = target.name.as_str();
        rows.push(match state {
            Prepared::Missing => Row::failed(
                name,
                "missing",
                match batch.policy {
                    Unplannable::Delegate => target.path.clone(),
                    Unplannable::Row => format!(
                        "{}; relink it with 'navori workspace link' in that repo, or remove it from workspace.json",
                        target.path
                    ),
                },
            ),
            Prepared::NoConfig => Row::failed(
                name,
                "error",
                flatten(&format!(
                    "No navori.config.json at {}/navori.config.json",
                    target.path
                )),
            ),
            Prepared::Unplannable => Row::failed(
                name,
                "error",
                flatten(&format!(
                    "The native render cannot plan {}: {}. Run 'navori render' in that repo.",
                    target.path,
                    why_unplannable(Path::new(&target.path), batch.manifest_entry)
                )),
            ),
            Prepared::Ready(ready) => {
                let root = Path::new(&target.path);
                // `readConfig` reports its warnings once per repo here.
                for warning in &ready.config.warnings {
                    print_stderr(&format!("{warning}\n"));
                }
                let conflicts =
                    conflict_markers::scan(root, &configured_engines(&ready.config.data));
                if !conflicts.is_empty() {
                    conflict_row(name, &ready.config, &conflicts)
                } else if batch.preview {
                    row_of(name, &ready.plan, true)
                } else {
                    apply_one(target, ready, &options, batch.registry, backups)
                }
            }
        });
    }
    rows
}

fn print_stderr(text: &str) {
    let _ = std::io::stderr().write_all(text.as_bytes());
}

/// The native `render --all`; `args` is the whole argv (`render --all …`).
#[must_use]
pub fn run(manifest_entry: &Command, args: &[OsString]) -> Outcome {
    let Some(flags) = parse_flags(args, manifest_entry) else {
        return Outcome::Unmodeled(CauseId::RenderAll);
    };
    let preview = !flags.apply || flags.dry_run;
    let Some(home) = home() else {
        return Outcome::Unmodeled(CauseId::RenderAll);
    };
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let registry = RepoRegistry::new(&home, &env);
    let Ok(listed) = registry.read() else {
        return Outcome::Unmodeled(CauseId::RenderAll);
    };
    // Whatever may write the registry (`--prune`, a name refresh under `--apply`) needs a sort the
    // port models: delegate before output when it does not, even if nothing ends up written.
    if (flags.prune || !preview)
        && (!default_locale_modeled(&env)
            || listed
                .iter()
                .any(|e| compare_ascii(&e.path, &e.path).is_none()))
    {
        return Outcome::Unmodeled(CauseId::RenderAll);
    }
    // The list the run walks: after the prune, as the TS prunes before it lists. Computed here
    // without writing, so a delegation below still happens before any effect.
    let (planned, removed) = if flags.prune {
        let pruned = RepoRegistry::partition(listed);
        (pruned.kept, pruned.removed.len())
    } else {
        (listed, 0)
    };
    let targets: Vec<RepoTarget> = planned
        .iter()
        .map(|entry| RepoTarget {
            name: entry.name.clone().unwrap_or_else(|| entry.path.clone()),
            path: entry.path.clone(),
        })
        .collect();
    let Some(prepared) = plan_all(&targets, manifest_entry, flags.force, Unplannable::Delegate)
    else {
        return Outcome::Unmodeled(CauseId::RenderAll);
    };
    // The order the TS lists in: the registry as the prune left it (sorted when it wrote).
    let mut order: Vec<usize> = (0..planned.len()).collect();
    if flags.prune {
        let Ok(_) = registry.prune() else {
            return Outcome::Unmodeled(CauseId::RenderAll);
        };
        let Ok(now) = registry.read() else {
            return Outcome::Unmodeled(CauseId::RenderAll);
        };
        let mut reordered = Vec::with_capacity(now.len());
        for entry in &now {
            match planned.iter().position(|p| p == entry) {
                Some(at) => reordered.push(at),
                // Another process changed the registry meanwhile: the TS reads the new state.
                None => return Outcome::Unmodeled(CauseId::RenderAll),
            }
        }
        order = reordered;
    }
    let mode = if preview { "preview" } else { "apply" };
    let clack = Clack::from_env();
    let mut out = String::new();
    if !flags.json {
        out.push_str(&clack.intro("navori render --all"));
        if removed > 0 {
            out.push_str(&clack.info(&format!(
                "Pruned {removed} missing repo(s) from the registry."
            )));
        }
    }
    if order.is_empty() {
        if flags.json {
            let Some(text) = json_report(mode, &[]) else {
                return Outcome::Unmodeled(CauseId::RenderAll);
            };
            return finish(&text, false);
        }
        out.push_str(&clack.info(
            "No repos registered. Run 'navori init', or 'navori refresh' in a repo that already uses navori.",
        ));
        out.push_str(&clack.outro("Done"));
        return finish(&clack::paint(&out, clack::stdout_colors()), false);
    }
    if !flags.json {
        out.push_str(&clack.info(&format!(
            "{} repo(s) from {} \u{b7} {}",
            order.len(),
            home.join(".navori/registry.json").display(),
            if preview {
                "preview (no files touched)"
            } else {
                "apply (writing)"
            }
        )));
    }
    let batch = Batch {
        manifest_entry,
        preview,
        force: flags.force,
        policy: Unplannable::Delegate,
        registry: Some(registry),
    };
    // ONE store for the batch: its counter keeps two repos with the same directory name apart.
    let mut backups = BackupStore::new(backup_root(), std::process::id());
    let rows = render_rows(
        order.iter().map(|&at| (&targets[at], &prepared[at])),
        &batch,
        &mut backups,
    );
    if flags.json {
        let Some(text) = json_report(mode, &rows) else {
            // Cannot happen after the pre-pass (every string was read from valid UTF-8).
            return Outcome::Exit(ExitCode::FAILURE);
        };
        return finish(&text, rollup(&rows).failed > 0);
    }
    let (report, sum) = human_rows(clack, &rows, preview, flags.verbose);
    out.push_str(&report);
    finish(&clack::paint(&out, clack::stdout_colors()), sum.failed > 0)
}

/// Applies one repo of the batch: name refresh, then the native single-repo apply.
fn apply_one(
    target: &RepoTarget,
    ready: &Ready,
    options: &RenderOptions,
    registry: Option<RepoRegistry<'_>>,
    backups: &mut BackupStore,
) -> Row {
    let root = Path::new(&target.path);
    // `refreshRepoName` never throws: a registry the port cannot refresh (a Delegate, nothing
    // written) or a failed write skips the refresh, never the render.
    if let (Some(registry), Some(config_name)) = (registry, config_name(&ready.config)) {
        let _ = registry.refresh_name(&target.path, &config_name);
    }
    match apply_render(root, &ready.config, options, backups) {
        Ok((plan, record)) => {
            print_stderr(&record);
            row_of(&target.name, &plan, false)
        }
        Err(error) => Row::failed(&target.name, "error", error.message()),
    }
}

/// Writes `stdout` and exits 1 when `failed`.
fn finish(stdout: &str, failed: bool) -> Outcome {
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    Outcome::Exit(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]

    use std::collections::BTreeSet;
    use std::fs;

    use navori_core::manifest::Manifest;

    use super::{Prepared, RepoTarget, Unplannable, plan_all};

    fn target(root: &std::path::Path, name: &str) -> RepoTarget {
        RepoTarget {
            name: name.to_owned(),
            path: root.join(name).to_string_lossy().into_owned(),
        }
    }

    /// One good repo, one with a corrupt config, one missing: both policies, one test.
    #[test]
    fn render_all_policy_delegates_the_run_and_workspace_policy_keeps_the_error_row() {
        let root = std::env::temp_dir().join(format!("navori-plan-all-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (name, config) in [
            (
                "good",
                r#"{"name":"good","preset":"custom","engines":["claude"],"language":"en"}"#,
            ),
            ("corrupt", "{not json"),
        ] {
            fs::create_dir_all(root.join(name)).expect("repo");
            fs::write(root.join(name).join("navori.config.json"), config).expect("config");
        }
        let shipped = Manifest::embedded().expect("manifest");
        let entry = shipped
            .select(&["render".to_owned()], &BTreeSet::new())
            .expect("render entry");

        let planned = [target(&root, "good"), target(&root, "missing")];
        let states = plan_all(&planned, entry, false, Unplannable::Delegate).expect("plannable");
        assert!(matches!(states[0], Prepared::Ready(_)));
        assert!(matches!(states[1], Prepared::Missing));

        let mixed = [
            target(&root, "good"),
            target(&root, "corrupt"),
            target(&root, "missing"),
        ];
        assert!(plan_all(&mixed, entry, false, Unplannable::Delegate).is_none());
        let states = plan_all(&mixed, entry, false, Unplannable::Row).expect("rows");
        assert!(matches!(states[0], Prepared::Ready(_)));
        assert!(matches!(states[1], Prepared::Unplannable));
        assert!(matches!(states[2], Prepared::Missing));
        let _ = fs::remove_dir_all(&root);
    }
}
