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
//! `--cwd` is accepted and ignored, as in the TS. Conflict markers (#1660) make a repo's row an
//! error and write nothing there: a declared divergence (R5d), the pinned TS rendered over them.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use navori_core::backup::{BackupStore, backup_root};
use navori_core::collate::{compare_ascii, default_locale_modeled};
use navori_core::config::Config;
use navori_core::conflict_markers::{self, ConflictFile};
use navori_core::i18n;
use navori_core::js_json::{JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{RenderOptions, RenderPlan, plan_render};
use navori_core::render::monorepo::WorkspaceMode;
use navori_core::render::report::{Clack, status_symbol, written};
use navori_core::workspace::repo_registry::{Entry, RepoRegistry};

use crate::render::{
    Admitted, RenderArgs, admit_with, apply_render, config_name, configured_engines, home,
    parse_flags,
};
use crate::{Outcome, clack};

/// The state of one repo after the pre-pass.
enum Prepared {
    /// The path is gone.
    Missing,
    /// The path exists without `navori.config.json`.
    NoConfig,
    /// A repo the native render admits, with its preview plan.
    Ready(Box<Ready>),
}

struct Ready {
    config: Config,
    plan: RenderPlan,
}

/// One row of the batch (`RepoRenderRow`).
struct Row {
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
struct Rollup {
    failed: usize,
    pending: usize,
    conflicts: usize,
    warnings: usize,
    ok: usize,
}

fn rollup(rows: &[Row]) -> Rollup {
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

/// `reportRepoRenderRows` and the outro, plain: returns the text and the roll-up.
fn human_rows(clack: Clack, rows: &[Row], preview: bool, verbose: bool) -> (String, Rollup) {
    let mut lines: Vec<String> = Vec::new();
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
        lines.push(format!("  {glyph} {}  {}{detail}", row.name, row.status));
        if verbose {
            for (id, status) in &row.changed {
                lines.push(format!("      {} {id} ({status})", status_symbol(status)));
            }
        }
    }
    let mut out = String::new();
    if !lines.is_empty() {
        out.push_str(&clack.message(&lines.join("\n")));
    }
    let sum = rollup(rows);
    if sum.conflicts > 0 {
        let names: Vec<&str> = rows
            .iter()
            .filter(|r| r.conflicts > 0)
            .map(|r| r.name.as_str())
            .collect();
        out.push_str(&clack.warn(&format!(
            "{} hand-edited managed block(s) left untouched in: {}. Reconcile with 'navori sync' in that repo, or re-apply with '--force'.",
            sum.conflicts,
            names.join(", ")
        )));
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
            out.push_str(&clack.warn(&format!("{message}\nin: {}", names.join(", "))));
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
    out.push_str(&clack.outro(&if sum.failed > 0 {
        format!("Done with errors {summary}")
    } else if preview {
        format!("Preview {summary}")
    } else {
        format!("Done {summary}")
    }));
    (out, sum)
}

/// The pre-pass verdict for one registry entry; `None` delegates the whole run.
fn prepare(entry: &Entry, manifest_entry: &Command, force: bool) -> Option<Prepared> {
    let root = Path::new(&entry.path);
    if !root.exists() {
        return Some(Prepared::Missing);
    }
    if !root.join("navori.config.json").exists() {
        return Some(Prepared::NoConfig);
    }
    let args = RenderArgs {
        cwd: PathBuf::from(&entry.path),
        dry_run: false,
        json: false,
        apply: false,
        force,
        prune: false,
        workspace: None,
    };
    let Admitted { config, .. } = admit_with(args, manifest_entry, true)?;
    let options = RenderOptions {
        force,
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    let plan = plan_render(&DiskView(root), &config, root, &options).ok()?;
    Some(Prepared::Ready(Box::new(Ready { config, plan })))
}

fn print_stderr(text: &str) {
    let _ = std::io::stderr().write_all(text.as_bytes());
}

/// The native `render --all`; `args` is the whole argv (`render --all …`).
#[must_use]
pub fn run(manifest_entry: &Command, args: &[OsString]) -> Outcome {
    let Some(flags) = parse_flags(args, manifest_entry) else {
        return Outcome::Delegate;
    };
    let preview = !flags.apply || flags.dry_run;
    let Some(home) = home() else {
        return Outcome::Delegate;
    };
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let registry = RepoRegistry::new(&home, &env);
    let Ok(listed) = registry.read() else {
        return Outcome::Delegate;
    };
    // Whatever may write the registry (`--prune`, a name refresh under `--apply`) needs a sort the
    // port models: delegate before output when it does not, even if nothing ends up written.
    if (flags.prune || !preview)
        && (!default_locale_modeled(&env)
            || listed
                .iter()
                .any(|e| compare_ascii(&e.path, &e.path).is_none()))
    {
        return Outcome::Delegate;
    }
    // The list the run walks: after the prune, as the TS prunes before it lists. Computed here
    // without writing, so a delegation below still happens before any effect.
    let (planned, removed) = if flags.prune {
        let pruned = RepoRegistry::partition(listed);
        (pruned.kept, pruned.removed.len())
    } else {
        (listed, 0)
    };
    let mut prepared = Vec::with_capacity(planned.len());
    for entry in &planned {
        let Some(state) = prepare(entry, manifest_entry, flags.force) else {
            return Outcome::Delegate;
        };
        prepared.push(state);
    }
    // The order the TS lists in: the registry as the prune left it (sorted when it wrote).
    let mut order: Vec<usize> = (0..planned.len()).collect();
    if flags.prune {
        let Ok(_) = registry.prune() else {
            return Outcome::Delegate;
        };
        let Ok(now) = registry.read() else {
            return Outcome::Delegate;
        };
        let mut reordered = Vec::with_capacity(now.len());
        for entry in &now {
            match planned.iter().position(|p| p == entry) {
                Some(at) => reordered.push(at),
                // Another process changed the registry meanwhile: the TS reads the new state.
                None => return Outcome::Delegate,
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
                return Outcome::Delegate;
            };
            return finish(&text, false);
        }
        out.push_str(&clack.info(
            "No repos registered. Bootstrap with 'navori registry scan <dir>' or run 'navori init' in a repo.",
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
    let options = RenderOptions {
        force: flags.force,
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    };
    // ONE store for the batch: its counter keeps two repos with the same directory name apart.
    let mut backups = BackupStore::new(backup_root(), std::process::id());
    let mut rows = Vec::with_capacity(order.len());
    for at in order {
        let (entry, state) = (&planned[at], &prepared[at]);
        let name = entry.name.as_deref().unwrap_or(&entry.path);
        rows.push(match state {
            Prepared::Missing => Row::failed(name, "missing", entry.path.clone()),
            Prepared::NoConfig => Row::failed(
                name,
                "error",
                flatten(&format!(
                    "No navori.config.json at {}/navori.config.json",
                    entry.path
                )),
            ),
            Prepared::Ready(ready) => {
                let root = Path::new(&entry.path);
                // `readConfig` reports its warnings once per repo here.
                for warning in &ready.config.warnings {
                    print_stderr(&format!("{warning}\n"));
                }
                let conflicts =
                    conflict_markers::scan(root, &configured_engines(&ready.config.data));
                if !conflicts.is_empty() {
                    conflict_row(name, &ready.config, &conflicts)
                } else if preview {
                    row_of(name, &ready.plan, true)
                } else {
                    apply_one(entry, name, ready, &options, registry, &mut backups)
                }
            }
        });
    }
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
    entry: &Entry,
    name: &str,
    ready: &Ready,
    options: &RenderOptions,
    registry: RepoRegistry<'_>,
    backups: &mut BackupStore,
) -> Row {
    let root = Path::new(&entry.path);
    // `refreshRepoName` never throws: a registry the port cannot refresh (a Delegate, nothing
    // written) or a failed write skips the refresh, never the render.
    if let Some(config_name) = config_name(&ready.config) {
        let _ = registry.refresh_name(&entry.path, &config_name);
    }
    match apply_render(root, &ready.config, options, backups) {
        Ok((plan, record)) => {
            print_stderr(&record);
            row_of(name, &plan, false)
        }
        Err(message) => Row::failed(name, "error", message),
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
