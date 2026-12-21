//! `navori render` in preview and with `--apply` (spec 0058 E3 M6 and M8, D23, D27).
//!
//! Native only inside the subset the manifest entry declares (R39): its `flags`, its
//! `when.engines`, a monorepo whose `workspaceHarness` is `full`, `minimal` or `root` (or no workspaces) and a
//! config `readConfig` accepts. `--workspace <name>` renders only that workspace.
//! Everything else is handed to the TS **before any output or effect**, so the decision reads the
//! argv and the config and nothing more.
//!
//! The argv is parsed strictly: an option form whose meaning in citty is not obvious (a short or
//! `--no-` flag, a boolean with a value, a repeated option, a value that looks like an option, a
//! positional) delegates instead of guessing.
//!
//! An apply is planned in preview first, so a step that delegates does so before any write. It
//! also delegates when `refreshRepoName` would rewrite `~/.navori/registry.json` (the TS sorts it
//! with `localeCompare`) or when `HOME` is not usable, both before any output or effect.
//!
//! Presentation never decides the route: a terminal, `FORCE_COLOR` or `CI` do not delegate
//! (the pinned TS would write a harness older than the native one for the same repo, e.g. #1610).
//! The human report is the plain text of the core with the clack glyph painted when stdout is a
//! terminal that takes colour ([`crate::clack::stdout_colors`]); the TS also coloured the status
//! symbols, and with `FORCE_COLOR` or `CI` but no terminal it coloured everything, while this
//! prints plain text. The tree, the exit code and the text do not change. Other paths still
//! delegate (see above); only presentation does not.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use lexopt::Arg;
use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::{self, Config, HarnessRecord};
use navori_core::conflict_markers;
use navori_core::i18n;
use navori_core::js_json::{self, JsValue};
use navori_core::manifest::Command;
use navori_core::render::claude_md::has_monorepo_workspaces;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{
    Apply, RenderError, RenderOptions, RenderPlan, human_report, plan_render, render_json,
    run_render,
};
use navori_core::render::monorepo::{
    FilterError, WorkspaceMode, find_workspace, workspace_harness,
};
use navori_core::render::report::Clack;
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::cause::CauseId;
use crate::{NativeCall, Outcome};

/// The arguments of a native `render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderArgs {
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--dry-run`: preview, which is also the default and wins over `--apply`.
    pub dry_run: bool,
    /// `--json`.
    pub json: bool,
    /// `--apply`.
    pub apply: bool,
    /// `--force`.
    pub force: bool,
    /// `--prune`: the disabled engines' outputs (`--all`'s registry prune is its own flag).
    pub prune: bool,
    /// `--workspace <name>`: render only that workspace of a monorepo.
    pub workspace: Option<String>,
}

impl RenderArgs {
    /// `!args.apply || Boolean(args["dry-run"])`.
    #[must_use]
    pub const fn preview(&self) -> bool {
        !self.apply || self.dry_run
    }
}

/// A `render` invocation the native subset admits.
#[derive(Debug, Clone, PartialEq)]
pub struct Admitted {
    /// The arguments.
    pub args: RenderArgs,
    /// The accepted config.
    pub config: Config,
}

/// `path.resolve(base, value)`: lexical, without touching the disk.
pub(crate) fn resolve(base: &Path, value: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in base.join(value).components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Every flag of `render` the native subset knows, as parsed strictly from the argv.
#[derive(Debug, Clone, Default)]
pub(crate) struct Flags {
    /// `--cwd`'s value, unresolved (`--all` ignores it, as the TS does).
    pub(crate) cwd: Option<OsString>,
    pub(crate) dry_run: bool,
    pub(crate) json: bool,
    pub(crate) apply: bool,
    pub(crate) force: bool,
    pub(crate) all: bool,
    pub(crate) prune: bool,
    pub(crate) verbose: bool,
    /// `--workspace`'s value (`--all` ignores it).
    pub(crate) workspace: Option<String>,
}

/// Parses `args` (`render …`) against the entry's flags. `None` delegates.
pub(crate) fn parse_flags(args: &[OsString], entry: &Command) -> Option<Flags> {
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "render" => {}
        _ => return None,
    }
    let mut flags = Flags::default();
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        match name {
            "cwd" if declared("cwd") && flags.cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.to_str()?;
                if text.is_empty() || text.starts_with('-') {
                    return None;
                }
                flags.cwd = Some(value);
            }
            "dry-run" if declared("dry-run") && !flags.dry_run => {
                parser.optional_value().is_none().then_some(())?;
                flags.dry_run = true;
            }
            "json" if declared("json") && !flags.json => {
                parser.optional_value().is_none().then_some(())?;
                flags.json = true;
            }
            "apply" if declared("apply") && !flags.apply => {
                parser.optional_value().is_none().then_some(())?;
                flags.apply = true;
            }
            "force" if declared("force") && !flags.force => {
                parser.optional_value().is_none().then_some(())?;
                flags.force = true;
            }
            "all" if declared("all") && !flags.all => {
                parser.optional_value().is_none().then_some(())?;
                flags.all = true;
            }
            "prune" if declared("prune") && !flags.prune => {
                parser.optional_value().is_none().then_some(())?;
                flags.prune = true;
            }
            "workspace" if declared("workspace") && flags.workspace.is_none() => {
                let value = parser.value().ok()?;
                let text = value.to_str()?;
                // An empty value is falsy in the TS (a normal render); delegate it.
                if text.is_empty() || text.starts_with('-') {
                    return None;
                }
                flags.workspace = Some(text.to_owned());
            }
            "verbose" if declared("verbose") && !flags.verbose => {
                parser.optional_value().is_none().then_some(())?;
                flags.verbose = true;
            }
            _ => return None,
        }
    }
    Some(flags)
}

/// Parses `args` (`render …`) of a single-repo render, resolving `--cwd` against `base`. `--all`
/// is not this path's: `None` delegates (it has its own, see [`crate::render_all`]). `--verbose`
/// without `--all` is accepted and ignored, as in the TS (its `run` only reads it under `--all`).
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<RenderArgs> {
    let flags = parse_flags(args, entry)?;
    if flags.all {
        return None;
    }
    let cwd = match flags.cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(RenderArgs {
        cwd,
        dry_run: flags.dry_run,
        json: flags.json,
        apply: flags.apply,
        force: flags.force,
        prune: flags.prune,
        workspace: flags.workspace,
    })
}

/// `config.engines ?? ["claude"]`, its strings.
pub(crate) fn configured_engines(config: &JsValue) -> Vec<String> {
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

/// Admits a parsed invocation: an existing directory, a config `readConfig` accepts, engines
/// within `when.engines` and no enabled monorepo workspaces. `None` delegates.
#[must_use]
pub fn admit(args: RenderArgs, entry: &Command) -> Option<Admitted> {
    admit_with(args, entry, false)
}

/// [`admit`], optionally also taking a monorepo whose `workspaceHarness` is `full`, `minimal` or
/// `root`: its root and workspaces render together.
pub(crate) fn admit_with(
    args: RenderArgs,
    entry: &Command,
    full_workspaces: bool,
) -> Option<Admitted> {
    if !args.cwd.is_dir() {
        return None;
    }
    let bytes = std::fs::read(args.cwd.join("navori.config.json")).ok()?;
    let config = config::read(&bytes).ok()?;
    if let Some(allowed) = entry.when.as_ref().and_then(|w| w.engines.as_ref()) {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return None;
        }
    }
    if has_monorepo_workspaces(&config.data)
        && !(full_workspaces
            && matches!(
                workspace_harness(&config.data).as_str(),
                "full" | "minimal" | "root"
            ))
    {
        return None;
    }
    Some(Admitted { args, config })
}

/// The admitted invocation of `call`, or `None` to delegate.
#[must_use]
pub fn gate(call: &NativeCall<'_>, base: &Path) -> Option<Admitted> {
    admit_with(parse_args(call.args, call.entry, base)?, call.entry, true)
}

/// Whether the TS human report would print without any escape: picocolors (`isColorSupported`)
/// and `util.styleText` (clack) both off. Only a non-TTY stdout without `FORCE_COLOR` and without
/// a non-empty `CI` (unless `NO_COLOR` is non-empty) qualifies. No native command routes on it any
/// more (`render`, `adopt` and the rest paint the glyph instead); it stays as the statement of
/// that TS rule, pinned by `tests/render.rs`.
#[must_use]
pub fn colorless(var: impl Fn(&str) -> Option<OsString>, stdout_tty: bool) -> bool {
    let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
    var("FORCE_COLOR").is_none() && !stdout_tty && (set("NO_COLOR") || !set("CI"))
}

/// `readRegistry()`'s entries as `(path, name)`: empty when the file is absent, unreadable, not
/// JSON or not of `RegistrySchema`'s shape (`{ repos?: { path: non-empty string, name?: string
/// }[] }`, extra keys allowed).
fn registry_entries(text: Option<&str>) -> Vec<(String, Option<String>)> {
    let Some(JsValue::Object(root)) = text.and_then(js_json::parse) else {
        return Vec::new();
    };
    let repos = match root.get("repos") {
        None | Some(JsValue::Undefined) => return Vec::new(),
        Some(JsValue::Array(repos)) => repos,
        Some(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for repo in repos {
        let JsValue::Object(entry) = repo else {
            return Vec::new();
        };
        let Some(JsValue::String(path)) = entry.get("path") else {
            return Vec::new();
        };
        let name = match entry.get("name") {
            None | Some(JsValue::Undefined) => None,
            Some(JsValue::String(name)) => match name.to_rust() {
                Some(name) => Some(name),
                None => return Vec::new(),
            },
            Some(_) => return Vec::new(),
        };
        match path.to_rust() {
            Some(path) if !path.is_empty() => out.push((path, name)),
            _ => return Vec::new(),
        }
    }
    out
}

/// Whether `refreshRepoName(cwd, name)` would rewrite the registry under `home`: the first entry
/// for the repo's canonical path carries another name.
#[must_use]
pub fn registry_needs_refresh(home: &Path, cwd: &Path, name: Option<&str>) -> bool {
    let text = std::fs::read_to_string(home.join(".navori/registry.json")).ok();
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let Some(canonical) = canonical.to_str() else {
        return true;
    };
    registry_entries(text.as_deref())
        .into_iter()
        .find(|(path, _)| path == canonical)
        .is_some_and(|(_, current)| current.as_deref() != name)
}

/// The cause of a render that stopped unmodeled: the product decision of the Codex engine when
/// that is what stopped it (`CodexUnsupported`), `fallback` otherwise.
pub(crate) fn delegate_cause(config: &Config, fallback: CauseId) -> CauseId {
    match navori_core::render::codex_engine::codex_unsupported(&config.data) {
        Some(navori_core::render::codex_engine::CodexUnsupported::PluginHooks) => {
            CauseId::RenderCodexPluginHooks
        }
        None => fallback,
    }
}

/// `refreshRepoName(cwd, config.name)` of an apply: rewrites the cached name of a repo already
/// registered, never adds. Like the TS it never fails the render: a registry the port cannot
/// refresh (unreadable shape, lock) or a failed write leaves the registry as it was.
pub(crate) fn refresh_registry_name(home: &Path, cwd: &Path, config: &Config) {
    let (Some(name), Some(cwd_text)) = (config_name(config), cwd.to_str()) else {
        return;
    };
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let _ = RepoRegistry::new(home, &env).refresh_name(cwd_text, &name);
}

/// `config.name`.
pub(crate) fn config_name(config: &Config) -> Option<String> {
    match &config.data {
        JsValue::Object(root) => match root.get("name") {
            Some(JsValue::String(name)) => name.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// `safeHomedir()`: `HOME` when set, else the passwd entry (what Node's `os.homedir()` asks);
/// either way it must be absolute.
pub(crate) fn home() -> Option<PathBuf> {
    resolve_home(std::env::var_os("HOME"), std::env::home_dir)
}

/// The process environment as the commands pass it down: `HOME` is filled from the passwd entry
/// when the process has none, as `os.homedir()` does. Tests that inject their own env never use it.
pub(crate) fn process_env() -> Vec<(OsString, OsString)> {
    with_home(std::env::vars_os().collect(), std::env::home_dir)
}

/// [`process_env`] with the passwd source injected.
fn with_home(
    mut env: Vec<(OsString, OsString)>,
    passwd: impl FnOnce() -> Option<PathBuf>,
) -> Vec<(OsString, OsString)> {
    let has_home = env
        .iter()
        .any(|(key, value)| key == "HOME" && !value.is_empty());
    if !has_home && let Some(home) = resolve_home(None, passwd) {
        env.push((OsString::from("HOME"), home.into_os_string()));
    }
    env
}

/// [`home`] with its two sources injected: a non-empty `var` wins, `passwd` answers otherwise.
fn resolve_home(
    var: Option<OsString>,
    passwd: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let home = match var.filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => passwd()?,
    };
    home.is_absolute().then_some(home)
}

/// `computeRenderPending(cwd, true)` through the native dry run: every status of
/// `countRenderStatuses` except `unchanged` and the `*-skipped` refusals. `None` when the native
/// render delegates (its subset excludes every `ok: false` result), so the caller delegates too.
pub(crate) fn pending_changes(cwd: &Path, config: &Config) -> Option<usize> {
    navori_core::diagnose::health::existing_workspaces(cwd, &config.data).ok()?;
    // A workspace path that is a regular file: the TS render refuses (`null`).
    if navori_core::diagnose::health::render_refuses_workspaces(cwd, &config.data) {
        return None;
    }
    // `runRender(cwd, { dryRun: true })` visits every declared workspace.
    let options = RenderOptions {
        workspaces: WorkspaceMode::Full,
        tolerate_corrupt_json: true,
        ..RenderOptions::default()
    };
    let plan = plan_render(&DiskView(cwd), config, cwd, &options).ok()?;
    Some(
        plan.status_counts()
            .iter()
            .filter(|(status, _)| *status != "unchanged" && !status.ends_with("-skipped"))
            .map(|(_, count)| count)
            .sum(),
    )
}

/// [`pending_changes`] as `computeRenderPending` answers it: `Some(None)` where the TS dry run
/// throws and the caller degrades (`null`), `None` where the native render declines.
///
/// With Codex among the engines the dry run ends in `appendCodexTrustHint`, which throws when
/// `CODEX_HOME` is relative (or the home directory unusable): the pending count is then unknown.
pub(crate) fn pending_changes_or_unknown(cwd: &Path, config: &Config) -> Option<Option<usize>> {
    if navori_core::diagnose::health::existing_workspaces(cwd, &config.data).is_err() {
        return None;
    }
    if navori_core::diagnose::health::render_refuses_workspaces(cwd, &config.data) {
        return Some(None);
    }
    if configured_engines(&config.data)
        .iter()
        .any(|e| e == "codex")
        && navori_core::render::codex_trust::default_codex_home_config_path().is_none()
    {
        return Some(None);
    }
    pending_changes(cwd, config).map(Some)
}

/// What an apply printed besides the report: the error that stopped it, or the stderr of
/// `recordHarnessVersionIfWritten`.
///
/// `backups` is the store of the whole process: `render --all` passes ONE for the batch so two
/// repos with the same directory name never share a snapshot folder (#82); a single repo makes
/// its own.
pub(crate) fn apply_render(
    cwd: &Path,
    config: &Config,
    options: &RenderOptions,
    backups: &mut BackupStore,
) -> Result<(RenderPlan, String), ApplyError> {
    if let Some(message) = win32_refusal(cwd, config) {
        return Err(ApplyError::Refused(message));
    }
    // The repository and the backup store are separate roles: a refused store (the repository,
    // its parent, the home or the root) stops here, before any write.
    let (mut repo_fs, mut store_fs) =
        repo_and_store_fs(cwd, backups).map_err(|e| ApplyError::Failed(e.message))?;
    let now = local_now();
    let mut apply = Apply::new(&mut repo_fs, &mut store_fs, backups, &now);
    match run_render(&DiskView(cwd), config, cwd, options, Some(&mut apply)) {
        Ok(plan) => {
            let stderr = match plan.applied.as_ref().and_then(|a| a.harness.as_ref()) {
                Some(outcome @ (HarnessRecord::NonCanonical | HarnessRecord::Unreadable)) => {
                    format!("{}\n", i18n::harness_version_not_recorded(outcome.as_str()))
                }
                _ => String::new(),
            };
            Ok((plan, stderr))
        }
        Err(RenderError::Delegate) => Err(ApplyError::Failed(
            "render: a step declined after the preview accepted it".to_owned(),
        )),
        Err(error) => Err(ApplyError::Failed(error.message())),
    }
}

/// Why an apply did not happen.
pub(crate) enum ApplyError {
    /// The win32 opt-in or Claude Code floor (Q6) refused before any write: exit 69.
    Refused(String),
    /// The render itself failed; the message is the error line.
    Failed(String),
}

impl ApplyError {
    /// The line to print.
    pub(crate) fn message(self) -> String {
        match self {
            Self::Refused(message) | Self::Failed(message) => message,
        }
    }

    /// Whether this is the refusal that exits 69.
    pub(crate) const fn refused(&self) -> bool {
        matches!(self, Self::Refused(_))
    }
}

/// The win32 opt-in and Claude Code floor (Q6): every apply (`render`, `init`, `sync`, `add`,
/// `render --all`) asks here before its first write (`navori_core::win32_gate`).
pub(crate) fn win32_refusal(cwd: &Path, config: &Config) -> Option<String> {
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    navori_core::win32_gate::check(config.win32(), &navori_core::process::RealRunner, &env, cwd)
        .map(|refusal| refusal.message())
}

/// The refusal of #1660 for `command` (`render`/`sync`/`remove`): exit 1 with the files, before
/// any write, backup or registry touch. Shared by `sync` and `remove`.
pub(crate) fn refuse_conflicts(
    command: &str,
    config: &Config,
    json: bool,
    conflicts: &[conflict_markers::ConflictFile],
) -> Outcome {
    let detail = i18n::conflict_markers_refusal(config.lang(), command);
    let stdout = if json {
        let files = conflicts
            .iter()
            .map(|c| {
                let mut file = js_json::JsObject::new();
                file.insert("path", JsValue::string(&c.path));
                file.insert("line", JsValue::Number(c.line as f64));
                JsValue::Object(file)
            })
            .collect();
        let mut root = js_json::JsObject::new();
        root.insert("command", JsValue::string(command));
        root.insert("ok", JsValue::Bool(false));
        root.insert("reason", JsValue::string("conflict-markers"));
        root.insert("detail", JsValue::string(&detail));
        root.insert("files", JsValue::Array(files));
        match JsValue::Object(root).stringify(None) {
            Some(text) => format!("{text}\n"),
            None => return Outcome::Unmodeled(CauseId::Render),
        }
    } else {
        let list: Vec<String> = conflicts
            .iter()
            .map(|c| format!("  {}:{}", c.path, c.line))
            .collect();
        Clack::from_env().cancel(&format!("{detail}\n{}", list.join("\n")))
    };
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    Outcome::Exit(ExitCode::FAILURE)
}

/// `render --workspace <name>` that cannot match: `ok: false` with the stable `reasonCode` (and
/// the localized text as `detail` under `--json`), exit 1, nothing written. The TS has already
/// read the config twice, printed its intro and, on an apply, refreshed the registry name, so an
/// apply that would rewrite the registry (or has no usable `HOME`) delegates instead.
fn refuse_workspace(admitted: &Admitted, name: &str, error: &FilterError) -> Outcome {
    if !admitted.args.preview() {
        let Some(home) = home() else {
            return Outcome::Unmodeled(CauseId::Render);
        };
        refresh_registry_name(&home, &admitted.args.cwd, &admitted.config);
    }
    let lang = admitted.config.lang();
    let reason = match error {
        FilterError::RequiresMonorepo => i18n::workspace_requires_monorepo(lang).to_owned(),
        FilterError::NotFound { known } => i18n::workspace_not_found(lang, name, known),
    };
    let stdout = if admitted.args.json {
        let mut root = js_json::JsObject::new();
        root.insert("command", JsValue::string("render"));
        root.insert("ok", JsValue::Bool(false));
        root.insert("reason", JsValue::string(error.code()));
        root.insert("detail", JsValue::string(&reason));
        match JsValue::Object(root).stringify(None) {
            Some(text) => format!("{text}\n"),
            None => return Outcome::Unmodeled(CauseId::Render),
        }
    } else {
        let clack = Clack::from_env();
        let report = format!("{}{}", clack.intro("navori render"), clack.cancel(&reason));
        crate::clack::paint(&report, crate::clack::stdout_colors())
    };
    let mut stderr = String::new();
    for _ in 0..2 {
        for warning in &admitted.config.warnings {
            stderr.push_str(warning);
            stderr.push('\n');
        }
    }
    let _ = std::io::stderr().write_all(stderr.as_bytes());
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    Outcome::Exit(ExitCode::FAILURE)
}

/// The refusals `render` answers before it has a usable config: a `--cwd` that does not exist
/// (`directory-missing`), a directory without `navori.config.json` (`config-missing`) and a
/// config `readConfig` throws on (`config-invalid`: unreadable, not JSON, a retired key or a
/// schema failure), the `reasonCode`s of `runRenderCore`. All exit 1 with the intro first in text
/// mode, nothing written, and the language is the default one (`es`) because no config was read.
/// The `config-invalid` detail is the port's own sentence, not the zod issue list (mask
/// `config-invalid-detail`). `None` when none applies.
fn refuse_missing_target(args: &RenderArgs) -> Option<Outcome> {
    let lang = navori_core::render::context::Lang::Es;
    let cwd = args.cwd.to_string_lossy();
    let config_path = format!("{cwd}/navori.config.json");
    let (code, detail) = if !args.cwd.exists() {
        ("directory-missing", i18n::common_dir_not_found(lang, &cwd))
    } else if !Path::new(&config_path).exists() {
        (
            "config-missing",
            format!("No navori.config.json at {config_path}"),
        )
    } else {
        // `readConfig` throws a `ConfigError` for an unreadable, non-JSON, retired-key or
        // schema-failing config; one that is not UTF-8 is the TS decoding with replacement
        // characters, which the port does not model.
        let cause = match std::fs::read(&config_path) {
            Err(_) => "no se puede leer".to_owned(),
            Ok(bytes) => config::invalid_cause(&bytes)?,
        };
        let base = i18n::common_config_invalid(lang, &config_path);
        ("config-invalid", format!("{base} ({cause})"))
    };
    let stdout = if args.json {
        let mut root = js_json::JsObject::new();
        root.insert("command", JsValue::string("render"));
        root.insert("ok", JsValue::Bool(false));
        root.insert("reason", JsValue::string(code));
        if code == "directory-missing" {
            root.insert("cwd", JsValue::string(&cwd));
        } else {
            root.insert("detail", JsValue::string(&detail));
        }
        match JsValue::Object(root).stringify(None) {
            Some(text) => format!("{text}\n"),
            None => return Some(Outcome::Unmodeled(CauseId::Render)),
        }
    } else {
        let clack = Clack::from_env();
        let report = format!("{}{}", clack.intro("navori render"), clack.cancel(&detail));
        crate::clack::paint(&report, crate::clack::stdout_colors())
    };
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    Some(Outcome::Exit(ExitCode::FAILURE))
}

/// The native `render`: the plan of `runRenderCore` (committed with `--apply`), the config
/// warnings `readConfig` writes on each of its two reads, then the report. Any step that
/// delegates does so before the first byte of output or the first write.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    if parse_flags(call.args, call.entry).is_some_and(|flags| flags.all) {
        return crate::render_all::run(call.entry, call.args);
    }
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Render);
    };
    let Some(args) = parse_args(call.args, call.entry, &base) else {
        return Outcome::Unmodeled(CauseId::Render);
    };
    if let Some(refusal) = refuse_missing_target(&args) {
        return refusal;
    }
    let Some(admitted) = admit_with(args, call.entry, true) else {
        return Outcome::Unmodeled(CauseId::Render);
    };
    let json = admitted.args.json;
    if let Some(name) = admitted.args.workspace.as_deref()
        && let Err(error) = find_workspace(&admitted.config.data, name)
    {
        return refuse_workspace(&admitted, name, &error);
    }
    // Only after admission: a root that delegates earlier (monorepo workspaces) is the TS's.
    let conflicts = conflict_markers::scan(
        &admitted.args.cwd,
        &configured_engines(&admitted.config.data),
    );
    if !conflicts.is_empty() {
        return refuse_conflicts("render", &admitted.config, admitted.args.json, &conflicts);
    }
    let preview_only = admitted.args.preview();
    let cwd = admitted.args.cwd;
    let Some(cwd_text) = cwd.to_str() else {
        return Outcome::Unmodeled(CauseId::Render);
    };
    let options = RenderOptions {
        force: admitted.args.force,
        // `--workspace` renders no root: the TS ignores `--prune` there.
        prune: admitted.args.prune && admitted.args.workspace.is_none(),
        workspaces: admitted
            .args
            .workspace
            .clone()
            .map_or(WorkspaceMode::Full, WorkspaceMode::Only),
        ..RenderOptions::default()
    };
    let preview = match run_render(&DiskView(&cwd), &admitted.config, &cwd, &options, None) {
        Ok(preview) => preview,
        // A refusal the TS throws while planning (nothing written yet): it prints the intro,
        // then escapes citty as an `Error`.
        Err(RenderError::Thrown(message)) => {
            if !json {
                let intro = Clack::from_env().intro("navori render");
                let _ = std::io::stdout().write_all(
                    crate::clack::paint(&intro, crate::clack::stdout_colors()).as_bytes(),
                );
            }
            let _ = writeln!(std::io::stderr(), "Error: {message}");
            return Outcome::Exit(ExitCode::FAILURE);
        }
        Err(_) => {
            return Outcome::Unmodeled(delegate_cause(&admitted.config, CauseId::Render));
        }
    };
    let mut stderr = String::new();
    for _ in 0..2 {
        for warning in &admitted.config.warnings {
            stderr.push_str(warning);
            stderr.push('\n');
        }
    }
    // #2129: a preview cannot refuse (nothing is written), so it tells what `--apply` would.
    if preview_only {
        for line in navori_core::render::command::rejected_permission_rules(
            &admitted.config.data,
            admitted.config.lang(),
        ) {
            stderr.push_str(&format!("render --apply would refuse: {line}\n"));
        }
    }
    let plan = if preview_only {
        preview
    } else {
        let Some(home) = home() else {
            return Outcome::Unmodeled(CauseId::Render);
        };
        if let Some(message) = win32_refusal(&cwd, &admitted.config) {
            let _ = writeln!(std::io::stderr(), "{message}");
            return Outcome::Exit(ExitCode::from(crate::cause::EXIT_UNMODELED));
        }
        refresh_registry_name(&home, &cwd, &admitted.config);
        let _ = std::io::stderr().write_all(stderr.as_bytes());
        stderr.clear();
        // Like the TS, the registry name refresh never fails the render: a registry the port
        // cannot refresh (unreadable shape, lock) is left as it was.
        let mut backups = BackupStore::new(backup_root(), std::process::id());
        match apply_render(&cwd, &admitted.config, &options, &mut backups) {
            Ok((plan, record)) => {
                stderr = record;
                plan
            }
            Err(error) => {
                let message = error.message();
                // The TS printed its intro before failing; the error itself escapes citty as an
                // uncaught exception with a stack trace, which Rust does not reproduce.
                if !json {
                    let intro = Clack::from_env().intro("navori render");
                    let _ = std::io::stdout().write_all(
                        crate::clack::paint(&intro, crate::clack::stdout_colors()).as_bytes(),
                    );
                }
                let _ = writeln!(std::io::stderr(), "{message}");
                return Outcome::Exit(ExitCode::FAILURE);
            }
        }
    };
    let stdout = if json {
        let Some(text) = render_json(cwd_text, &plan).stringify(Some(2)) else {
            return Outcome::Unmodeled(CauseId::Render);
        };
        format!("{text}\n")
    } else {
        let report = human_report(Clack::from_env(), cwd_text, &plan);
        crate::clack::paint(&report, crate::clack::stdout_colors())
    };
    let _ = std::io::stderr().write_all(stderr.as_bytes());
    let _ = std::io::stdout().write_all(stdout.as_bytes());
    Outcome::Exit(ExitCode::SUCCESS)
}

#[cfg(test)]
mod home_tests {
    use super::{resolve_home, with_home};
    use std::ffi::OsString;
    use std::path::PathBuf;

    /// An absolute path on every OS (`/h` is relative on Windows).
    fn abs(name: &str) -> String {
        std::env::temp_dir()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn passwd() -> Option<PathBuf> {
        Some(PathBuf::from(abs("passwd-home")))
    }

    #[test]
    fn process_env_gains_home_only_when_the_process_has_none() {
        let pair = |k: &str, v: &str| (OsString::from(k), OsString::from(v));
        let home = |env: &[(OsString, OsString)]| env.iter().rfind(|(k, _)| k == "HOME").cloned();
        let none = passwd;
        let (h, passwd_home) = (abs("h"), abs("passwd-home"));
        assert_eq!(
            home(&with_home(vec![pair("A", "b")], none)),
            Some(pair("HOME", &passwd_home))
        );
        assert_eq!(
            home(&with_home(vec![pair("HOME", "")], none)),
            Some(pair("HOME", &passwd_home))
        );
        assert_eq!(
            home(&with_home(vec![pair("HOME", &h)], none)),
            Some(pair("HOME", &h))
        );
        assert_eq!(home(&with_home(vec![], || None)), None);
    }

    #[test]
    fn home_falls_back_to_the_passwd_entry_like_os_homedir() {
        let var = |v: &str| Some(OsString::from(v));
        let (h, passwd_home) = (abs("h"), abs("passwd-home"));
        assert_eq!(resolve_home(var(&h), passwd), Some(h.clone().into()));
        assert_eq!(resolve_home(None, passwd), Some(passwd_home.clone().into()));
        assert_eq!(
            resolve_home(var(""), passwd),
            Some(passwd_home.clone().into())
        );
        // a relative HOME is refused, not replaced by the passwd entry
        assert_eq!(resolve_home(var("rel"), passwd), None);
        // no HOME and no passwd entry, or a relative passwd entry
        assert_eq!(resolve_home(None, || None), None);
        assert_eq!(resolve_home(None, || Some("rel".into())), None);
    }
}
