//! `navori refresh` (spec 0068 M4): the CLI half of `navori_core::refresh`.
//!
//! The command asks ONE question whose answer never changes what is written, only whether, so
//! the whole delegation boundary fits before the first byte of output: [`gather`] reads every
//! input, plans the config write and both renders (the preview over the current config and the
//! apply over the new one) and stops the run as unmodeled (`Err(Outcome::Unmodeled)`) for anything
//! the port does not reproduce. After the intro only three outcomes exist that the TS does not
//! have: no terminal at the question (`--yes` answers it), the config write failing, and the
//! tree changing during the question (the render is planned again before the write, and a
//! plan that no longer holds cancels with nothing written).
//!
//! Native only inside the manifest entry's flags (`cwd`, `yes`, `dry-run`, `config-only`), its
//! `when.engines`, a config `readConfig` accepts that has no BOM (the TS reads the raw file with
//! a plain `JSON.parse`), no conflict markers in managed files, and a workspace scan and render
//! the port models (`refreshWorkspaceScopes` runs on the raw config, enabled or not; both
//! renders cover the root and every declared workspace, `WorkspaceMode::Full`).

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lexopt::Arg;
use navori_core::backup::{BackupStore, backup_root};
use navori_core::config::{self, Config};
use navori_core::conflict_markers;
use navori_core::diagnose::detect::detect_project;
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::{self, Init, RefreshText};
use navori_core::init::Say;
use navori_core::js_json::{self, JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::process::RealRunner;
use navori_core::refresh::{Aggregated, RefreshPlan, aggregate, plan_refresh};
use navori_core::render::collect::DiskView;
use navori_core::render::command::plan_render;
use navori_core::render::context::Lang;

use navori_core::render::report::{Clack as Report, downgrade_warning};
use navori_core::workspace::registry;
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::clack::{paint, stdout_colors};
use crate::init::{render_options, say_text, scanned};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::{apply_render, configured_engines, resolve};
use crate::{NativeCall, Outcome};

/// What the question names as the way to continue without asking.
const NO_TERMINAL_FLAG: &str = "--yes";

/// The arguments of a native `refresh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshArgs {
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--yes`.
    pub yes: bool,
    /// `--dry-run`.
    pub dry_run: bool,
    /// `--config-only`.
    pub config_only: bool,
}

/// Parses `args` (`refresh …`) against the entry's flags, resolving `--cwd` against `base`. Any
/// form whose meaning in citty is not obvious delegates (`None`).
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<RefreshArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "refresh" => {}
        _ => return None,
    }
    let mut cwd: Option<OsString> = None;
    let (mut yes, mut dry_run, mut config_only) = (false, false, false);
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        if name == "cwd" && declared("cwd") && cwd.is_none() {
            let value = parser.value().ok()?;
            let text = value.to_str()?;
            if text.is_empty() || text.starts_with('-') {
                return None;
            }
            cwd = Some(value);
            continue;
        }
        let slot = match name {
            "yes" => &mut yes,
            "dry-run" => &mut dry_run,
            "config-only" => &mut config_only,
            _ => return None,
        };
        if !declared(name) || *slot {
            return None;
        }
        parser.optional_value().is_none().then_some(())?;
        *slot = true;
    }
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(RefreshArgs {
        cwd,
        yes,
        dry_run,
        config_only,
    })
}

/// Where a run prints: the process in the binary, a buffer in the tests.
trait Sink {
    fn out(&mut self, text: &str);
    fn err(&mut self, text: &str);
}

/// The process's own stdout and stderr; stdout is flushed on every call so a question always
/// comes after its preamble.
struct Process;

impl Sink for Process {
    fn out(&mut self, text: &str) {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
    }

    fn err(&mut self, text: &str) {
        let _ = io::stderr().write_all(text.as_bytes());
    }
}

/// What the host decides for a run, apart from `execute` so a test states each case.
struct Host {
    /// Stdout is a terminal that takes colour: the clack glyphs are painted.
    colors: bool,
    /// The backup root, or why it does not resolve.
    root: Result<PathBuf, String>,
    /// The environment the run reads (`HOME`, `PATH`).
    env: Vec<(OsString, OsString)>,
}

impl Host {
    fn from_env() -> Self {
        Self {
            colors: stdout_colors(),
            root: backup_root(),
            env: crate::render::process_env(),
        }
    }
}

/// What [`gather`] decided.
enum Prepared {
    /// The run's whole output ended before it started: exit 1 after printing this.
    Stop(String),
    /// Run the plan.
    Ready(Box<Ready>),
}

/// A run the gather accepted: every input the report and the writes read.
struct Ready {
    args: RefreshArgs,
    cwd_text: String,
    config: Config,
    plan: RefreshPlan,
    /// The new config file's text, when the config will be written.
    new_text: Option<String>,
    preview: Aggregated,
    /// `readConfig` warnings of the current config (read twice).
    warnings: String,
    home: Option<PathBuf>,
}

impl Ready {
    /// Whether the run can reach the apply render.
    fn applies(&self) -> bool {
        !self.args.dry_run && !self.args.config_only && !self.plan.up_to_date(&self.preview)
    }
}

/// The config an apply render would run over, or `None` when it is not one the port plans (a
/// config that does not read back, a plan that delegates, conflict markers): the new config's
/// text when the config will be written, else the current one.
fn admit_apply(cwd: &Path, current: &Config, new_text: Option<&str>) -> Option<Config> {
    let next = match new_text {
        Some(text) => config::read(text.as_bytes()).ok()?,
        None => current.clone(),
    };
    if !conflict_markers::scan(cwd, &configured_engines(&next.data)).is_empty() {
        return None;
    }
    // The render reads `navori.config.json` only to record `harnessVersion`, so the plan before
    // the write is the one the apply will make (as `init`'s `admit_render`).
    plan_render(&DiskView(cwd), &next, cwd, &render_options()).ok()?;
    Some(next)
}

/// A non-empty `monorepo.workspaces` of the RAW config: `refreshWorkspaceScopes` acts on it
/// enabled or not, and it is the only case that scans the workspaces.
fn has_workspaces(raw: &JsObject) -> bool {
    match raw.get("monorepo") {
        Some(JsValue::Object(monorepo)) => {
            matches!(monorepo.get("workspaces"), Some(JsValue::Array(w)) if !w.is_empty())
        }
        _ => false,
    }
}

/// Everything read-only, then the plan, then the admission of both renders. `Err` delegates, and
/// does so before any output or effect.
#[allow(
    clippy::too_many_lines,
    reason = "one function per phase of `refresh`, input by input in the TS order"
)]
fn gather(args: RefreshArgs, entry: &Command, host: &Host) -> Result<Prepared, Outcome> {
    let delegate = || Outcome::Unmodeled(CauseId::Refresh);
    if !Report::from_env().unicode {
        return Err(delegate());
    }
    let cwd_text = args.cwd.to_str().ok_or_else(delegate)?.to_owned();
    let clack = Report::from_env();
    let config_path = args.cwd.join("navori.config.json");
    // The two stops that precede everything: the intro, then a cancel, exit 1.
    if !args.cwd.exists() {
        let text = Init(Lang::Es).dir_not_found(&cwd_text);
        return Ok(Prepared::Stop(format!(
            "{}{}",
            clack.intro("navori refresh"),
            clack.cancel(&text)
        )));
    }
    if !config_path.exists() {
        let text = i18n::common_no_config(Lang::Es, &format!("{cwd_text}/navori.config.json"));
        return Ok(Prepared::Stop(format!(
            "{}{}",
            clack.intro("navori refresh"),
            clack.cancel(&text)
        )));
    }
    let bytes = std::fs::read(&config_path).map_err(|_| delegate())?;
    // The raw `JSON.parse` of the TS does not strip a BOM: it throws after the output.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(delegate());
    }
    let config = config::read(&bytes).map_err(|_| delegate())?;
    let text = std::str::from_utf8(&bytes).map_err(|_| delegate())?;
    let Some(JsValue::Object(raw)) = js_json::parse(text) else {
        return Err(delegate());
    };
    if let Some(allowed) = entry.when.as_ref().and_then(|w| w.engines.as_ref()) {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return Err(delegate());
        }
    }
    // As `init`: markers are refused (#1660) in every mode, before anything is written.
    let conflicts = conflict_markers::scan(&args.cwd, &configured_engines(&config.data));
    if !conflicts.is_empty() {
        return Err(crate::render::refuse_conflicts(
            "refresh", &config, false, &conflicts,
        ));
    }
    let detected = detect_project(&args.cwd, &RealRunner, &host.env).map_err(|_| delegate())?;
    let workspaces = if has_workspaces(&raw) {
        scanned(&cwd_text).ok_or_else(delegate)?
    } else {
        Vec::new()
    };
    let plan = plan_refresh(&config, &raw, &detected, &workspaces).ok_or_else(delegate)?;
    let new_text = match &plan.new_raw {
        Some(next) => Some(config::write_config(next).map_err(|_| delegate())?),
        None => None,
    };
    let preview = plan_render(&DiskView(&args.cwd), &config, &args.cwd, &render_options())
        .map_err(|_| delegate())?;
    let preview = aggregate(&preview);
    let warnings: String = config.warnings.iter().map(|w| format!("{w}\n")).collect();
    let mut ready = Ready {
        args,
        cwd_text,
        config,
        plan,
        new_text,
        preview,
        warnings,
        home: None,
    };
    if ready.applies() {
        admit_apply(&ready.args.cwd, &ready.config, ready.new_text.as_deref())
            .ok_or_else(delegate)?;
        if host.root.is_err() {
            return Err(delegate());
        }
        // `registerRepoSafe` swallows its errors, but the TS overwrites a corrupt registry as
        // empty and sorts with `localeCompare`: a registry the port would not leave identical
        // is the TS's.
        let home = registry::home(&host.env).map_err(|_| delegate())?;
        let name = config_name(&ready.config);
        RepoRegistry::new(&home, &host.env)
            .plan_register(&ready.cwd_text, &name)
            .map_err(|_| delegate())?;
        ready.home = Some(home);
    }
    Ok(Prepared::Ready(Box::new(ready)))
}

/// `config.name` (the schema requires a string).
fn config_name(config: &Config) -> String {
    match &config.data {
        JsValue::Object(root) => match root.get("name") {
            Some(JsValue::String(name)) => name.to_rust().unwrap_or_default(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Prints through a [`Sink`] with clack's glyphs, painted when stdout takes colour.
struct Printer<'a> {
    sink: &'a mut dyn Sink,
    clack: Report,
    colors: bool,
}

impl Printer<'_> {
    fn out(&mut self, text: &str) {
        let painted = paint(text, self.colors);
        self.sink.out(&painted);
    }

    fn says(&mut self, says: &[Say]) {
        for say in says {
            if let Some(text) = say_text(self.clack, say) {
                self.out(&text);
            }
        }
    }

    fn say(&mut self, say: Say) {
        self.says(&[say]);
    }
}

/// How the question ended when it did not produce an answer.
enum Stopped {
    /// "No", Esc, Ctrl-C or end of input: nothing is written, exit 0.
    Aborted,
    /// No terminal to ask on: exit 1 naming `--yes`.
    NoTerminal,
    /// The terminal failed.
    Failed(io::Error),
}

fn answer(result: Result<Answer<bool>, PromptError>) -> Result<(), Stopped> {
    match result {
        Ok(Answer::Picked(true)) => Ok(()),
        Ok(Answer::Picked(false) | Answer::Cancelled) => Err(Stopped::Aborted),
        Err(PromptError::NotInteractive) => Err(Stopped::NoTerminal),
        Err(PromptError::Io(error)) => Err(Stopped::Failed(error)),
    }
}

/// `refreshCommand.run` after the gather: the TS order, `refresh.ts:405-613`. Returns the exit
/// code; nothing delegates from here on.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `refreshCommand.run`: report, ask, write, render"
)]
fn commit(ready: Ready, host: &Host, ask: &mut dyn Ask, sink: &mut dyn Sink) -> u8 {
    let Ready {
        args,
        cwd_text,
        config,
        plan,
        new_text,
        preview,
        warnings,
        home,
    } = ready;
    let lang = plan.lang;
    let tu = RefreshText(lang);
    let mut p = Printer {
        sink,
        clack: Report::from_env(),
        colors: host.colors,
    };
    p.out(&p.clack.intro("navori refresh"));
    // Batch 1: `readConfigOrExit`.
    p.sink.err(&warnings);
    for info in &plan.infos {
        p.say(Say::Info(info.clone()));
    }
    // Batch 2: the preview's `runRender`.
    p.sink.err(&warnings);
    if plan.up_to_date(&preview) {
        p.say(Say::Outro(tu.up_to_date().to_owned()));
        return 0;
    }
    p.says(&plan.preview_says(&preview));
    if args.dry_run {
        if let Some(text) = downgrade_warning(&preview.downgrades, lang) {
            p.say(Say::Warn(text));
        }
        if plan.libraries_drift() {
            p.say(Say::Message(tu.library_preview_note().to_owned()));
        }
        p.say(Say::Outro(tu.dry_run_complete().to_owned()));
        return 0;
    }
    if !args.yes && plan.will_write_config {
        let asked = answer(ask.confirm(tu.apply_changes(), true));
        match asked {
            Ok(()) => {}
            Err(Stopped::Aborted) => {
                p.say(Say::Cancel(i18n::common_aborted(lang).to_owned()));
                return 0;
            }
            Err(Stopped::NoTerminal) => {
                let message = i18n::prompt_not_interactive(lang, NO_TERMINAL_FLAG);
                p.say(Say::Cancel(message));
                return 1;
            }
            Err(Stopped::Failed(error)) => {
                p.sink.err(&prompt::failed_message(&error));
                return 1;
            }
        }
    }
    // The tree may have changed during the question: plan the render again before the write, so
    // a plan that no longer holds is decided with nothing written.
    let next_config = if args.config_only {
        None
    } else {
        match admit_apply(&args.cwd, &config, new_text.as_deref()) {
            Some(next) => Some(next),
            None => {
                p.say(Say::Cancel(tu.tree_changed().to_owned()));
                return 1;
            }
        }
    };
    if let Some(text) = &new_text {
        let mut fs = match RealFs::repo_at(&args.cwd) {
            Ok(fs) => fs,
            Err(error) => {
                p.sink.err(&format!("{}: {error}\n", args.cwd.display()));
                return 1;
            }
        };
        if let Err(error) = write_file_atomic(&mut fs, &args.cwd.join("navori.config.json"), text) {
            p.sink.err(&format!("{}\n", error.message));
            return 1;
        }
        p.say(Say::Success(
            tu.config_updated(&format!("{cwd_text}/navori.config.json")),
        ));
    }
    let Some(next_config) = next_config else {
        p.say(Say::Outro(tu.config_only_done().to_owned()));
        return 0;
    };
    // Batch 3: the apply render reads the NEW config.
    let new_warnings: String = next_config
        .warnings
        .iter()
        .map(|w| format!("{w}\n"))
        .collect();
    p.sink.err(&new_warnings);
    let mut backups = BackupStore::new(host.root.clone(), std::process::id());
    let applied = match apply_render(&args.cwd, &next_config, &render_options(), &mut backups) {
        Ok((rendered, stderr)) => {
            p.sink.err(&stderr);
            rendered
        }
        Err(error) => {
            let refused = error.refused();
            let message = error.message();
            if let Some(home) = &home {
                // `runRenderCore` refreshes an ALREADY registered repo's cached name from the
                // new config before it renders, so a render that then fails keeps it (#589).
                let _ = RepoRegistry::new(home, &host.env)
                    .refresh_name(&cwd_text, &config_name(&next_config));
            }
            p.say(Say::Error(message));
            p.say(Say::Outro(tu.render_after_config_failed().to_owned()));
            return if refused {
                crate::cause::EXIT_UNMODELED
            } else {
                1
            };
        }
    };
    if let Some(home) = &home {
        // `registerRepoSafe`: best effort, silent; the name is the CURRENT config's (#589).
        let _ = RepoRegistry::new(home, &host.env).register(&cwd_text, &config_name(&config));
    }
    let agg = aggregate(&applied);
    if agg.conflicts > 0 {
        p.say(Say::Warn(tu.conflicts_kept(agg.conflicts)));
    }
    if let Some(text) = downgrade_warning(&agg.downgrades, lang) {
        p.say(Say::Warn(text));
    }
    if agg.writes.is_empty() {
        p.say(Say::Info(tu.no_render_needed().to_owned()));
    } else {
        p.say(Say::Success(tu.rerendered(agg.writes.len())));
    }
    p.say(Say::Outro(tu.done().to_owned()));
    0
}

/// `refreshCommand.run` over the native pieces: `Err` is a delegation (always before any output
/// or effect), `Ok` the exit code.
fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    host: &Host,
    ask: &mut dyn Ask,
    sink: &mut dyn Sink,
) -> Result<u8, Outcome> {
    let args = parse_args(argv, entry, base).ok_or(Outcome::Unmodeled(CauseId::Refresh))?;
    match gather(args, entry, host)? {
        Prepared::Stop(text) => {
            Printer {
                sink,
                clack: Report::from_env(),
                colors: host.colors,
            }
            .out(&text);
            Ok(1)
        }
        Prepared::Ready(ready) => Ok(commit(*ready, host, ask, sink)),
    }
}

/// The native `refresh`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Refresh);
    };
    match execute(
        call.args,
        call.entry,
        &base,
        &Host::from_env(),
        &mut Terminal,
        &mut Process,
    ) {
        Ok(code) => Outcome::Exit(ExitCode::from(code)),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests;
