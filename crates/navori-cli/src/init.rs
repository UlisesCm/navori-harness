//! `navori init --yes|--recommended|--full` (spec 0068 M2): the CLI half of `navori_core::init`.
//!
//! `init` writes the config it refuses to run over, so the command works in two phases. [`prepare`]
//! gathers every fact read-only and plans (`navori_core::init::plan_auto_init`); each branch the
//! port does not reproduce stops it as [`Outcome::Unmodeled`] before the first byte of output or the
//! first effect, with one exception: the legacy workspace migration runs first (idempotent, and
//! the TS runs the same one at the same point on every path that gets this far), so a later
//! delegation finds an already migrated layout. [`commit`] then runs the plan's steps in the TS
//! order, printing in segments between the effects.
//!
//! Native only inside the manifest entry's flags (`yes`, `recommended`, `full`, `lang`,
//! `workspace`, `scan-monorepo`, `cwd`) with one of the first three present: the interactive
//! wizard, `--no-render`, `--pre-commit-hook` and `--help` never reach this module.
//!
//! Presentation never decides the route (as `render`): on a terminal that takes colour the clack
//! glyphs are painted and nothing else; the TS also coloured the text, and with `FORCE_COLOR` or
//! `CI` but no terminal it coloured everything, while this prints plain text. The tree, the exit
//! code and the text do not change. Only a terminal that cannot draw clack's Unicode (`TERM=linux`)
//! delegates, because the note box has no ASCII form here.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use lexopt::Arg;
use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::{self, Config};
use navori_core::conflict_markers;
use navori_core::contain::{GitHooksDir, RepoRoot};
use navori_core::diagnose::detect::detect_project;
use navori_core::diagnose::doctor_local::known_plugin_ids;
use navori_core::diagnose::doctor_machine::{
    Host, scan_external_tool_capabilities, scan_missing_external_tools,
};
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::Init;
use navori_core::init::{
    AutoFlags, Facts, HookTarget, HookWrite, Plan, Probes, Run, Say, ScannedWorkspace, Step,
    WorkspaceFact, early_stop, plan_auto_init, plan_hook, prettier_ignore_say, render_summary,
    suggest_tests_for_new_code, write_hook,
};
use navori_core::js_json::{JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::markers::InjectStatus;
use navori_core::posix::js_trim;
use navori_core::process::{Env, Failure, ProcessRunner, RealRunner, Request};
use navori_core::render::collect::DiskView;
use navori_core::render::command::{Apply, RenderOptions, commit_prettierignore, plan_render};
use navori_core::render::context::Lang;
use navori_core::render::ignore_files::plan_prettierignore;
use navori_core::render::monorepo::WorkspaceMode;
use navori_core::render::report::Clack as Report;
use navori_core::tools::notice::Plugins;
use navori_core::workspace::patterns::Unmodeled;
use navori_core::workspace::registry;
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::clack::{Clack as NoteClack, paint, stdout_colors};
use crate::render::{apply_render, configured_engines, resolve};
use crate::scan::scan_workspaces;
use crate::{NativeCall, Outcome};

/// The engines the `render` manifest entry declares (`when.engines`): outside them the render
/// delegates, so a fresh-mode `init` does too.
pub(crate) const RENDER_ENGINES: [&str; 6] =
    ["claude", "agents-md", "cursor", "copilot", "codex", "pi"];

/// The arguments of a native `init`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitArgs {
    /// `--yes`.
    pub yes: bool,
    /// `--recommended`.
    pub recommended: bool,
    /// `--full`.
    pub full: bool,
    /// `--scan-monorepo`.
    pub scan_monorepo: bool,
    /// `normalizeLang(--lang) ?? "es"`.
    pub lang: Lang,
    /// Whether `--lang` was given and valid: the wizard skips its language question then.
    pub lang_explicit: bool,
    /// `!--no-render` (citty's `render` boolean, default true).
    pub render: bool,
    /// `--pre-commit-hook`.
    pub pre_commit_hook: bool,
    /// `--workspace`.
    pub workspace: Option<String>,
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
}

/// `normalizeLang(raw)`: `es` or `en` after `toLowerCase().trim()`, else `None`.
fn normalize_lang(raw: &str) -> Option<Lang> {
    match js_trim(&raw.to_lowercase()) {
        "es" => Some(Lang::Es),
        "en" => Some(Lang::En),
        _ => None,
    }
}

/// A flag value the strict parse accepts: non-empty, UTF-8 and not shaped like another option.
fn flag_value(parser: &mut lexopt::Parser) -> Option<OsString> {
    let value = parser.value().ok()?;
    let text = value.to_str()?;
    (!text.is_empty() && !text.starts_with('-')).then_some(value)
}

/// Parses `args` (`init …`) against the entry's flags, resolving `--cwd` against `base`. Any form
/// whose meaning in citty is not obvious (a short or `--no-` flag, a boolean with a value, a
/// repeated option, a positional, `--`) delegates, as does a run with none of `--yes`,
/// `--recommended` and `--full`.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<InitArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "init" => {}
        _ => return None,
    }
    let (mut yes, mut recommended, mut full, mut scan_monorepo) = (false, false, false, false);
    let (mut render, mut pre_commit_hook): (Option<bool>, bool) = (None, false);
    let (mut cwd, mut lang, mut workspace): (Option<OsString>, Option<OsString>, Option<OsString>) =
        (None, None, None);
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        match name {
            "yes" if declared("yes") && !yes => {
                parser.optional_value().is_none().then_some(())?;
                yes = true;
            }
            "recommended" if declared("recommended") && !recommended => {
                parser.optional_value().is_none().then_some(())?;
                recommended = true;
            }
            "full" if declared("full") && !full => {
                parser.optional_value().is_none().then_some(())?;
                full = true;
            }
            "scan-monorepo" if declared("scan-monorepo") && !scan_monorepo => {
                parser.optional_value().is_none().then_some(())?;
                scan_monorepo = true;
            }
            "no-render" if declared("render") && render.is_none() => {
                parser.optional_value().is_none().then_some(())?;
                render = Some(false);
            }
            "render" if declared("render") && render.is_none() => {
                parser.optional_value().is_none().then_some(())?;
                render = Some(true);
            }
            "pre-commit-hook" if declared("pre-commit-hook") && !pre_commit_hook => {
                parser.optional_value().is_none().then_some(())?;
                pre_commit_hook = true;
            }
            "cwd" if declared("cwd") && cwd.is_none() => cwd = Some(flag_value(&mut parser)?),
            "lang" if declared("lang") && lang.is_none() => lang = Some(flag_value(&mut parser)?),
            "workspace" if declared("workspace") && workspace.is_none() => {
                workspace = Some(flag_value(&mut parser)?);
            }
            _ => return None,
        }
    }
    let parsed_lang = match lang {
        Some(raw) => normalize_lang(raw.to_str()?),
        None => None,
    };
    let lang = parsed_lang.unwrap_or(Lang::Es);
    let workspace = match workspace {
        Some(name) => Some(name.into_string().ok()?),
        None => None,
    };
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(InitArgs {
        yes,
        recommended,
        full,
        scan_monorepo,
        lang,
        lang_explicit: parsed_lang.is_some(),
        render: render.unwrap_or(true),
        pre_commit_hook,
        workspace,
        cwd,
    })
}

impl InitArgs {
    /// Whether the run asks no questions: one of `--yes`, `--recommended`, `--full`.
    fn is_auto(&self) -> bool {
        self.yes || self.recommended || self.full
    }
}

/// A run the plan accepted, with what the commit needs besides its steps.
struct Ready {
    run: Run,
    cwd: PathBuf,
    cwd_text: String,
    home: PathBuf,
    env: Vec<(OsString, OsString)>,
    config: Option<Config>,
    hook: Option<(PathBuf, String)>,
}

/// What [`prepare`] decided.
enum Prepared {
    /// The TS runs it; nothing was printed or written (but for the idempotent migration).
    Delegate,
    /// The pre-commit hook path cannot be written: a refusal (exit 1) before anything is written.
    Refused(&'static str),
    /// Exit 1 after printing these.
    Stop(Vec<Say>),
    /// Managed files hold unresolved git conflict markers (#1660): refused (exit 1) before any
    /// write, with the config the render would have used.
    Conflicts(Box<Config>, Vec<conflict_markers::ConflictFile>),
    /// Run the plan.
    Ready(Box<Ready>),
}

/// `isGitHubRepo(cwd)`: `git -C cwd config --get remote.origin.url` printing a github.com URL.
/// `None` when the answer needs the TS (a timeout, output that is not UTF-8).
fn is_github_repo(env: &Env, process_cwd: &Path, cwd: &str) -> Option<bool> {
    let output = match RealRunner.run(&Request {
        program: "git",
        args: &["-C", cwd, "config", "--get", "remote.origin.url"],
        cwd: process_cwd,
        env,
        input: None,
        timeout: Duration::from_secs(30),
    }) {
        Ok(output) => output,
        Err(Failure::Spawn(_)) => return Some(false),
        Err(Failure::Timeout) => return None,
    };
    if output.status.code() != Some(0) {
        return Some(false);
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    Some(stdout.to_lowercase().contains("github.com"))
}

/// `WorkspaceFact` for this run: `--workspace` loaded or missing, else the workspaces that list
/// the repo. `None` for any read only the TS reproduces.
pub(crate) fn workspace_fact(
    args: &InitArgs,
    env: &Env,
    process_cwd: &str,
    cwd: &str,
) -> Option<WorkspaceFact> {
    if let Some(name) = &args.workspace {
        return match registry::load(env, name) {
            Ok(Some(workspace)) => Some(WorkspaceFact::Explicit {
                arg: name.clone(),
                workspace,
            }),
            Ok(None) => Some(WorkspaceFact::ExplicitMissing(name.clone())),
            Err(_) => None,
        };
    }
    let mut matches = registry::find_for_path(env, process_cwd, cwd).ok()?;
    match matches.len() {
        0 => Some(WorkspaceFact::None),
        1 => {
            let dir = matches.remove(0);
            match registry::load(env, &dir) {
                Ok(Some(workspace)) => Some(WorkspaceFact::Inferred { dir, workspace }),
                Ok(None) => Some(WorkspaceFact::None),
                Err(_) => None,
            }
        }
        _ => Some(WorkspaceFact::Ambiguous(matches)),
    }
}

/// `scanMonorepoWorkspaces(cwd)` in the shape the plan reads.
pub(crate) fn scanned(cwd: &str) -> Option<Vec<ScannedWorkspace>> {
    Some(
        scan_workspaces(cwd)?
            .into_iter()
            .map(|d| ScannedWorkspace {
                name: d.name,
                path: d.path,
                suggested_preset: d.suggested_preset,
                framework: d.framework,
                libraries: d.libraries,
                migrations: d.migrations,
            })
            .collect(),
    )
}

/// Whether a note `say` prints would wrap in clack (or hold a character Rust cannot measure):
/// then the TS prints it and Rust delegates.
fn fits(say: &Say) -> bool {
    match say {
        Say::Note { title, body } => NoteClack::default().note(body, title).is_some(),
        _ => true,
    }
}

/// `scanMissingExternalTools` and `scanExternalToolCapabilities` for the plugins a config enables.
///
/// # Errors
/// [`Unmodeled`] for a plugin manifest only the TS loads.
pub(crate) fn probe_machine(
    env: &[(OsString, OsString)],
    process_cwd: &Path,
    plugins: &JsValue,
) -> Result<Probes, Unmodeled> {
    let mut data = JsObject::new();
    data.insert("plugins", plugins.clone());
    let config = Config {
        data: JsValue::Object(data),
        warnings: Vec::new(),
    };
    let host = Host {
        env,
        process_cwd,
        runner: &RealRunner,
    };
    let mut loaded = Plugins::default();
    Ok(Probes {
        missing: scan_missing_external_tools(&host, &config, &mut loaded)?,
        gaps: scan_external_tool_capabilities(&host, &config, &mut loaded)?,
    })
}

/// `writePrettierIgnoreInline` for `engines`: the say it prints (`None` when prettier is not
/// detected), after writing the file when it must. Shared by the auto commit and the wizard.
pub(crate) fn prettier_ignore_step(
    backups: &mut BackupStore,
    cwd: &Path,
    engines: &[String],
    lang: Lang,
) -> Option<Say> {
    let mut object = JsObject::new();
    object.insert(
        "engines",
        JsValue::Array(engines.iter().map(|e| JsValue::string(e)).collect()),
    );
    // The re-plan on disk after the render (which writes the file itself) takes init's language,
    // not the config's.
    match plan_prettierignore(&DiskView(cwd), &JsValue::Object(object), false, lang, None) {
        Ok(None) => None,
        Ok(Some(file)) => {
            let say = prettier_ignore_say(
                lang,
                file.skipped_reason.as_deref(),
                file.status == InjectStatus::Unchanged,
                &file.entries,
            );
            if matches!(say, Say::Success(_)) {
                let now = local_now();
                let (mut repo_fs, mut store_fs) = match repo_and_store_fs(cwd, backups) {
                    Ok(pair) => pair,
                    Err(error) => return Some(Say::Warn(error.message)),
                };
                let mut apply = Apply::new(&mut repo_fs, &mut store_fs, backups, &now);
                match commit_prettierignore(&mut apply, cwd, &file, lang) {
                    Ok(_) => Some(say),
                    Err(error) => Some(Say::Warn(error.message())),
                }
            } else {
                Some(say)
            }
        }
        // The file the render just read cannot be read now: the TS prints the system's message
        // there, which Rust cannot reproduce.
        Err(_) => Some(Say::Warn("Cannot read .prettierignore".to_owned())),
    }
}

/// `writePreCommitHook` at `path` (shown as `rel`): the say it prints, or the write's error.
pub(crate) fn hook_step(cwd: &Path, path: &Path, rel: &str, lang: Lang) -> Result<Say, String> {
    let tr = Init(lang);
    // `.husky` is part of the repository; `.git/hooks` is admitted through its own scope.
    let fs = RepoRoot::new(cwd).and_then(|repo| {
        if path.starts_with(cwd.join(".git")) {
            GitHooksDir::new(&repo).map(|hooks| RealFs::git_hooks(&hooks))
        } else {
            Ok(RealFs::repo(&repo))
        }
    });
    let mut fs = fs.map_err(|error| format!("{}: {error}", cwd.display()))?;
    match write_hook(&mut fs, path) {
        Ok(HookWrite::Written) => Ok(Say::Success(tr.pre_commit_hook_written(rel))),
        Ok(HookWrite::Exists) => Ok(Say::Warn(tr.pre_commit_hook_exists(rel))),
        Err(error) => Err(error.message),
    }
}

/// Everything read-only, then the plan, then the admission of what follows the config write.
#[allow(
    clippy::too_many_lines,
    reason = "one function per phase of `init`, fact by fact in the TS order"
)]
fn prepare(args: &InitArgs) -> Prepared {
    let Some(cwd_text) = args.cwd.to_str() else {
        return Prepared::Delegate;
    };
    if !Report::from_env().unicode {
        return Prepared::Delegate;
    }
    if let Some(says) = early_stop(
        args.lang,
        cwd_text,
        args.cwd.exists(),
        args.cwd.join("navori.config.json").exists(),
    ) {
        return Prepared::Stop(says);
    }
    let env = crate::render::process_env();
    let Ok(home) = registry::home(&env) else {
        return Prepared::Delegate;
    };
    let Ok(process_cwd) = std::env::current_dir() else {
        return Prepared::Delegate;
    };
    let Some(process_cwd_text) = process_cwd.to_str() else {
        return Prepared::Delegate;
    };
    let Ok(detected) = detect_project(&args.cwd, &RealRunner, &env) else {
        return Prepared::Delegate;
    };

    // The migration `loadWorkspace` (one name) or `listWorkspaces` (all) runs before the
    // workspace is read; idempotent, and the TS does the same at this point.
    let migrated = registry::store_fs(&env).and_then(|mut fs| match &args.workspace {
        Some(name) => registry::migrate_legacy(&mut fs, &env, name),
        None => registry::migrate_legacy_all(&mut fs, &env),
    });
    if migrated.is_err() {
        return Prepared::Delegate;
    }
    let Some(workspace) = workspace_fact(args, &env, process_cwd_text, cwd_text) else {
        return Prepared::Delegate;
    };

    let full = args.full;
    let recommended = args.recommended || args.full;
    // The facts the plan reads only past its early stops: skip them when it will stop.
    let proceeds = detected.name.as_deref().is_some_and(|n| !n.is_empty())
        && !matches!(workspace, WorkspaceFact::ExplicitMissing(_));
    let scanned = if proceeds && detected.monorepo.is_some() && (args.scan_monorepo || full) {
        match scanned(cwd_text) {
            Some(found) => Some(found),
            None => return Prepared::Delegate,
        }
    } else {
        None
    };
    let known = if proceeds && full {
        known_plugin_ids()
    } else {
        Vec::new()
    };
    let is_github = if proceeds && recommended && !full {
        match is_github_repo(&env, &process_cwd, cwd_text) {
            Some(github) => github,
            None => return Prepared::Delegate,
        }
    } else {
        false
    };
    let tests_for_new_code = if proceeds && recommended {
        suggest_tests_for_new_code(&args.cwd, detected.stack.test)
    } else {
        None
    };

    let facts = Facts {
        cwd: cwd_text,
        detected: &detected,
        workspace,
        known_plugin_ids: &known,
        is_github,
        tests_for_new_code,
        scanned: scanned.as_deref(),
    };
    let flags = AutoFlags {
        full,
        recommended,
        scan_monorepo: args.scan_monorepo,
        lang: args.lang,
        render: args.render,
        pre_commit_hook: args.pre_commit_hook,
    };
    let mut probe = |plugins: &JsValue| probe_machine(&env, &process_cwd, plugins);
    let run = match plan_auto_init(&facts, &flags, &mut probe) {
        Plan::Delegate(_) => return Prepared::Delegate,
        Plan::Stop(says) if says.iter().all(fits) => return Prepared::Stop(says),
        Plan::Stop(_) => return Prepared::Delegate,
        Plan::Run(run) => *run,
    };
    let laid_out = run.steps.iter().all(|step| match step {
        Step::Say(say) => fits(say),
        _ => true,
    });
    if !laid_out {
        return Prepared::Delegate;
    }
    // `registerRepoSafe`: a registry the TS would overwrite (corrupt, misshaped), or one the port
    // cannot sort like `localeCompare`, is the TS's.
    if RepoRegistry::new(&home, &env)
        .plan_register(cwd_text, &run.name)
        .is_err()
    {
        return Prepared::Delegate;
    }
    if run.steps.contains(&Step::Hook)
        && let HookTarget::Delegate(reason) = plan_hook(&args.cwd)
    {
        return Prepared::Refused(reason);
    }
    let (config, hook) = match admit_render(&run, &args.cwd) {
        Ok(admitted) => admitted,
        Err(Some((config, conflicts))) => return Prepared::Conflicts(Box::new(config), conflicts),
        Err(None) => return Prepared::Delegate,
    };
    Prepared::Ready(Box::new(Ready {
        run,
        cwd: args.cwd.clone(),
        cwd_text: cwd_text.to_owned(),
        home,
        env,
        config,
        hook,
    }))
}

/// The render config and the hook target a fresh-mode run is admitted with.
type Admitted = (Option<Config>, Option<(PathBuf, String)>);

/// The render `init` runs after the config (`runRender`): the root and every declared workspace.
pub(crate) fn render_options() -> RenderOptions {
    RenderOptions {
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    }
}

/// What follows the config write in a fresh-mode run, decided before anything is written: the
/// render must be one the native subset plans (root and workspaces, engines within the entry's,
/// no conflict markers), and, under `--full`, the hook path must be a plain directory chain.
/// `Err(None)` stops unmodeled; `Err(Some)` is a refusal over conflict markers. A coexist run
/// renders nothing and needs neither.
#[allow(
    clippy::type_complexity,
    reason = "the refusal carries the config and the files, the stop carries nothing"
)]
fn admit_render(
    run: &Run,
    cwd: &Path,
) -> Result<Admitted, Option<(Config, Vec<conflict_markers::ConflictFile>)>> {
    let hook = admit_hook(run, cwd).ok_or(None)?;
    if !run.steps.contains(&Step::Render) {
        return Ok((None, hook));
    }
    let config = config::read(run.config_text.as_bytes()).map_err(|_| None)?;
    let engines = configured_engines(&config.data);
    if engines.is_empty() || !engines.iter().all(|e| RENDER_ENGINES.contains(&e.as_str())) {
        return Err(None);
    }
    let conflicts = conflict_markers::scan(cwd, &engines);
    if !conflicts.is_empty() {
        return Err(Some((config, conflicts)));
    }
    // The preview over the repo before the config exists: the render reads `navori.config.json`
    // only when it records `harnessVersion`, so the plan is the one the apply will make.
    plan_render(&DiskView(cwd), &config, cwd, &render_options()).map_err(|_| None)?;
    Ok((Some(config), hook))
}

/// The hook target when the plan has a `Hook` step: `Some(None)` without `.git`, `None`
/// (delegate) for a path that is not a plain directory chain.
fn admit_hook(run: &Run, cwd: &Path) -> Option<Option<(PathBuf, String)>> {
    if !run.steps.contains(&Step::Hook) {
        return Some(None);
    }
    match plan_hook(cwd) {
        HookTarget::NoGit => Some(None),
        HookTarget::Delegate(_) => None,
        HookTarget::Path { path, rel } => Some(Some((path, rel))),
    }
}

/// The text clack prints for `say`; `None` for a note it cannot lay out.
pub(crate) fn say_text(clack: Report, say: &Say) -> Option<String> {
    Some(match say {
        Say::Intro => clack.intro("navori init"),
        Say::Info(text) => clack.info(text),
        Say::Warn(text) => clack.warn(text),
        Say::Success(text) => clack.success(text),
        Say::Error(text) => clack.error(text),
        Say::Message(text) => clack.message(text),
        Say::Cancel(text) => clack.cancel(text),
        Say::Outro(text) => clack.outro(text),
        Say::Note { title, body } => {
            let mut note = NoteClack::default();
            note.note(body, title)?;
            note.out.stdout
        }
    })
}

/// Prints one segment. `false` when a note does not lay out, which the plan already ruled out
/// (see [`fits`]).
pub(crate) fn emit(says: &[Say]) -> bool {
    let clack = Report::from_env();
    let colors = stdout_colors();
    for say in says {
        let Some(text) = say_text(clack, say) else {
            return false;
        };
        let _ = std::io::stdout().write_all(paint(&text, colors).as_bytes());
    }
    true
}

/// An error the TS lets escape as an uncaught exception: its message on stderr, exit 1.
fn fail(message: &str) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "{message}");
    ExitCode::FAILURE
}

/// Runs the steps in the TS order, printing between the effects.
fn commit(ready: Ready) -> ExitCode {
    let Ready {
        run,
        cwd,
        cwd_text,
        home,
        env,
        config,
        hook,
    } = ready;
    let mut fs = match RepoRoot::new(&cwd) {
        Ok(repo) => RealFs::repo(&repo),
        Err(error) => return fail(&format!("{}: {error}", cwd.display())),
    };
    let mut backups = BackupStore::new(backup_root(), std::process::id());
    let config_path = cwd.join("navori.config.json");
    for step in &run.steps {
        match step {
            Step::Say(say) => {
                if !emit(std::slice::from_ref(say)) {
                    return ExitCode::FAILURE;
                }
            }
            Step::WriteConfig => {
                if let Err(error) = write_file_atomic(&mut fs, &config_path, &run.config_text) {
                    return fail(&error.message);
                }
            }
            Step::Register => {
                // `registerRepoSafe`: best effort, silent.
                let _ = RepoRegistry::new(&home, &env).register(&cwd_text, &run.name);
            }
            Step::Render => {
                let Some(config) = &config else {
                    return ExitCode::FAILURE;
                };
                // `renderInline` reads the config once: its warnings go out first, once.
                for warning in &config.warnings {
                    let _ = writeln!(std::io::stderr(), "{warning}");
                }
                match apply_render(&cwd, config, &render_options(), &mut backups) {
                    Ok((plan, stderr)) => {
                        let _ = std::io::stderr().write_all(stderr.as_bytes());
                        if !emit(&render_summary(&plan, &cwd_text)) {
                            return ExitCode::FAILURE;
                        }
                    }
                    // `renderInline` logs a failed render and init goes on (spec R7).
                    Err(error) => {
                        let refused = error.refused();
                        if !emit(&[Say::Error(error.message())]) {
                            return ExitCode::FAILURE;
                        }
                        if refused {
                            return ExitCode::from(crate::cause::EXIT_UNMODELED);
                        }
                    }
                }
            }
            Step::PrettierIgnore => {
                let Some(say) = prettier_ignore_step(&mut backups, &cwd, &run.engines, run.lang)
                else {
                    continue;
                };
                if !emit(&[say]) {
                    return ExitCode::FAILURE;
                }
            }
            Step::Hook => {
                let Some((path, rel)) = &hook else {
                    continue;
                };
                let say = match hook_step(&cwd, path, rel, run.lang) {
                    Ok(say) => say,
                    Err(message) => return fail(&message),
                };
                if !emit(&[say]) {
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    ExitCode::SUCCESS
}

/// The refusal for a pre-commit hook path that is not a plain directory chain.
pub(crate) fn hook_refusal(reason: &str) -> crate::cause::Refusal {
    crate::cause::Refusal {
        id: CauseId::InitHookTarget,
        message: format!("navori init: cannot install the pre-commit hook: {reason}"),
        advice: "Fix or remove that path, or run init without --full and --pre-commit-hook."
            .to_owned(),
        code: 1,
    }
}

/// The native `init`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Init);
    };
    let Some(args) = parse_args(call.args, call.entry, &base) else {
        return Outcome::Unmodeled(CauseId::Init);
    };
    if !args.is_auto() {
        return crate::init_wizard::run(&args);
    }
    match prepare(&args) {
        Prepared::Delegate => Outcome::Unmodeled(CauseId::Init),
        Prepared::Refused(reason) => Outcome::Refused(hook_refusal(reason)),
        Prepared::Conflicts(config, conflicts) => {
            crate::render::refuse_conflicts("init", &config, false, &conflicts)
        }
        Prepared::Stop(says) if emit(&says) => Outcome::Exit(ExitCode::FAILURE),
        Prepared::Stop(_) => Outcome::Unmodeled(CauseId::Init),
        Prepared::Ready(ready) => Outcome::Exit(commit(*ready)),
    }
}
