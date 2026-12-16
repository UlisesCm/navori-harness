//! `navori configure quality-gate | language | branch-base | pr-target | workspace` (spec 0079 M2).
//!
//! Native inside the manifest entry of each setter: the subcommand, at most one positional, the
//! declared flags, and a config `readConfig` accepts. A missing directory or config is reported
//! as `loadOrExit` does; an invalid config, a malformed argv and anything else is handed to the TS
//! before any output, question or effect (B1). A value the argv does not carry is asked natively
//! with the TS's question; without a terminal the run exits 1 naming what answers it (spec 0067
//! R4, an approved divergence: the TS would read the closed input). `plugins`, `engines` and
//! `blocks` (spec 0079 M3) are multiselects with no flag: without a terminal they exit 1 saying
//! the subcommand needs one, and none of them renders. `migrate` is not here yet and keeps
//! delegating.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use lexopt::Arg;
use navori_core::config::{self, Config};
use navori_core::configure::{Edit, persist};
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::{self, Configure};
use navori_core::init::wizard::ENGINE_OPTIONS;
use navori_core::js_json::{JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::render::context::Lang;
use navori_core::render::plan::EXCLUDABLE_BLOCK_IDS;
use navori_core::render::plugins::{PluginLoadError, bundled_plugin_ids, load_plugin};
use navori_core::render::report::Clack;

use crate::clack::{brand, paint, sgr, stdout_colors};
use crate::native_io::{Output, member};
use crate::prompt::{self, Answer, Ask, Opt, PromptError, Terminal, TextSpec};
use crate::render::resolve;
use crate::{NativeCall, Outcome};

mod migrate;

/// `tscCommandFor(null)`: the suggestion of the fast gate when the config has none.
const FAST_SUGGESTION: &str = "pnpm tsc --noEmit";

/// The always-on plugin: it ships with navori and cannot be disabled (#68).
const ENGRAM_ID: &str = "engram";

/// A subcommand this module runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sub {
    /// `configure quality-gate`.
    QualityGate,
    /// `configure language`.
    Language,
    /// `configure branch-base`.
    BranchBase,
    /// `configure pr-target`.
    PrTarget,
    /// `configure workspace`.
    Workspace,
    /// `configure plugins`.
    Plugins,
    /// `configure engines`.
    Engines,
    /// `configure blocks`.
    Blocks,
    /// `configure migrate` (own flow in [`migrate`]).
    Migrate,
}

impl Sub {
    const ALL: [Self; 9] = [
        Self::QualityGate,
        Self::Language,
        Self::BranchBase,
        Self::PrTarget,
        Self::Workspace,
        Self::Plugins,
        Self::Engines,
        Self::Blocks,
        Self::Migrate,
    ];

    /// The subcommand token.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::QualityGate => "quality-gate",
            Self::Language => "language",
            Self::BranchBase => "branch-base",
            Self::PrTarget => "pr-target",
            Self::Workspace => "workspace",
            Self::Plugins => "plugins",
            Self::Engines => "engines",
            Self::Blocks => "blocks",
            Self::Migrate => "migrate",
        }
    }

    /// Whether the subcommand takes the optional positional `value`.
    const fn positional(self) -> bool {
        !matches!(
            self,
            Self::QualityGate | Self::Plugins | Self::Engines | Self::Blocks | Self::Migrate
        )
    }
}

/// The arguments of a native `configure <sub>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigureArgs {
    /// The subcommand.
    pub sub: Sub,
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--fast` (`quality-gate`).
    pub fast: Option<String>,
    /// `--full` (`quality-gate`).
    pub full: Option<String>,
    /// The positional `value`, verbatim.
    pub value: Option<String>,
    /// `--yes` (`workspace`, `migrate`).
    pub yes: bool,
    /// `--all` (`migrate`).
    pub all: bool,
    /// `--apply` (`migrate --all`).
    pub apply: bool,
    /// `--dry-run` (`migrate`).
    pub dry_run: bool,
    /// `--scout` (`migrate`).
    pub scout: Option<String>,
    /// `--scout-effort` (`migrate`).
    pub scout_effort: Option<String>,
}

/// Parses `args` (`configure <sub> …`). `None` delegates.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<ConfigureArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "configure" => {}
        _ => return None,
    }
    let sub = match parser.next().ok()?? {
        Arg::Value(value) => {
            let name = value.into_string().ok()?;
            Sub::ALL.into_iter().find(|sub| sub.name() == name)?
        }
        _ => return None,
    };
    let mut parsed = ConfigureArgs {
        sub,
        cwd: base.to_path_buf(),
        fast: None,
        full: None,
        value: None,
        yes: false,
        all: false,
        apply: false,
        dry_run: false,
        scout: None,
        scout_effort: None,
    };
    let mut cwd: Option<OsString> = None;
    while let Some(arg) = parser.next().ok()? {
        match arg {
            Arg::Value(value) if sub.positional() && parsed.value.is_none() => {
                parsed.value = Some(value.into_string().ok()?);
            }
            Arg::Long("cwd") if declared("cwd") && cwd.is_none() => {
                cwd = Some(flag_value(&mut parser)?)
            }
            Arg::Long("fast") if declared("fast") && parsed.fast.is_none() => {
                parsed.fast = Some(flag_value(&mut parser)?.into_string().ok()?);
            }
            Arg::Long("full") if declared("full") && parsed.full.is_none() => {
                parsed.full = Some(flag_value(&mut parser)?.into_string().ok()?);
            }
            Arg::Long("yes") if declared("yes") && !parsed.yes => {
                parser.optional_value().is_none().then_some(())?;
                parsed.yes = true;
            }
            Arg::Long("all") if declared("all") && !parsed.all => {
                parser.optional_value().is_none().then_some(())?;
                parsed.all = true;
            }
            Arg::Long("apply") if declared("apply") && !parsed.apply => {
                parser.optional_value().is_none().then_some(())?;
                parsed.apply = true;
            }
            Arg::Long("dry-run") if declared("dry-run") && !parsed.dry_run => {
                parser.optional_value().is_none().then_some(())?;
                parsed.dry_run = true;
            }
            Arg::Long("scout") if declared("scout") && parsed.scout.is_none() => {
                parsed.scout = Some(flag_value(&mut parser)?.into_string().ok()?);
            }
            Arg::Long("scout-effort")
                if declared("scout-effort") && parsed.scout_effort.is_none() =>
            {
                parsed.scout_effort = Some(flag_value(&mut parser)?.into_string().ok()?);
            }
            _ => return None,
        }
    }
    if let Some(value) = cwd {
        parsed.cwd = resolve(base, Path::new(&value));
    }
    Some(parsed)
}

/// The value of a string flag: present, not empty and not another option.
fn flag_value(parser: &mut lexopt::Parser) -> Option<OsString> {
    let value = parser.value().ok()?;
    let text = value.to_str()?;
    (!text.is_empty() && !text.starts_with('-')).then_some(value)
}

fn warnings(config: &Config) -> String {
    config.warnings.iter().map(|w| format!("{w}\n")).collect()
}

/// A string member of the validated config.
fn text_at(config: &Config, path: &[&str]) -> Option<String> {
    let mut at = Some(&config.data);
    for key in path {
        at = member(at, key);
    }
    match at {
        Some(JsValue::String(text)) => text.to_rust(),
        _ => None,
    }
}

/// Where a prompt that needs an answer stopped the run.
enum Halt {
    /// Esc, Ctrl-C or end of input.
    Cancel,
    /// No terminal to ask on.
    NoTerminal,
    /// The terminal failed.
    Terminal(io::Error),
}

/// `None` when the question was cancelled.
fn answer<T>(result: Result<Answer<T>, PromptError>) -> Result<T, Halt> {
    match result {
        Ok(Answer::Picked(value)) => Ok(value),
        Ok(Answer::Cancelled) => Err(Halt::Cancel),
        Err(PromptError::NotInteractive) => Err(Halt::NoTerminal),
        Err(PromptError::Io(error)) => Err(Halt::Terminal(error)),
    }
}

/// `configure` alone: citty's usage and `--help` are answered before the manifest
/// ([`crate::fallback`]), so a call reaching this row is an argv shape this version does not read.
#[must_use]
pub fn run_group(_: &NativeCall<'_>) -> Outcome {
    Outcome::Unmodeled(crate::cause::CauseId::Configure)
}

/// The native `configure quality-gate`.
#[must_use]
pub fn run_quality_gate(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure language`.
#[must_use]
pub fn run_language(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure branch-base`.
#[must_use]
pub fn run_branch_base(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure pr-target`.
#[must_use]
pub fn run_pr_target(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure workspace`.
#[must_use]
pub fn run_workspace(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure plugins`.
#[must_use]
pub fn run_plugins(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure engines`.
#[must_use]
pub fn run_engines(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

/// The native `configure migrate`.
#[must_use]
pub fn run_migrate(call: &NativeCall<'_>) -> Outcome {
    migrate::run(call)
}

/// The native `configure blocks`.
#[must_use]
pub fn run_blocks(call: &NativeCall<'_>) -> Outcome {
    run(call)
}

fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Configure);
    };
    let colors = stdout_colors();
    match execute(call.args, call.entry, &base, colors, &mut Terminal) {
        Ok(mut out) => {
            out.stdout = paint(&out.stdout, colors);
            Outcome::Exit(out.emit())
        }
        Err(outcome) => outcome,
    }
}

/// What a run holds besides its output.
struct Run<'a> {
    args: ConfigureArgs,
    config: Config,
    /// The config file as read.
    text: String,
    config_path: PathBuf,
    tr: Configure,
    clack: Clack,
    colors: bool,
    ask: &'a mut dyn Ask,
    out: Output,
    /// `configure plugins`: the options the bundled plugins give, loaded before any output.
    plugin_options: Vec<PluginOption>,
}

/// One row of the `plugins` multiselect.
struct PluginOption {
    id: String,
    /// `${manifest.name} (${id})`.
    label: String,
    /// `manifest.description`.
    hint: String,
}

/// `configureCommand.run` for one setter. `Err` is a delegation, always before any output, effect
/// or question (B1).
fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    colors: bool,
    ask: &mut dyn Ask,
) -> Result<Output, Outcome> {
    let delegate = || Err(Outcome::Unmodeled(CauseId::Configure));
    let Some(args) = parse_args(argv, entry, base) else {
        return delegate();
    };
    if args.sub == Sub::Migrate {
        return delegate();
    }
    let Some(cwd) = args.cwd.to_str() else {
        return delegate();
    };
    let failure = |message: String| {
        Ok(Output {
            stderr: format!("navori: {message}\n"),
            code: 1,
            ..Output::default()
        })
    };
    if !args.cwd.exists() {
        return failure(format!("Directory not found: {cwd}"));
    }
    let config_path = args.cwd.join("navori.config.json");
    if !config_path.exists() {
        return failure(format!(
            "No navori.config.json at {}. Run 'navori init' first.",
            config_path.display()
        ));
    }
    let Ok(text) = std::fs::read_to_string(&config_path) else {
        return delegate();
    };
    let Ok(config) = config::read(text.as_bytes()) else {
        return delegate();
    };
    // `raw.workspace` is read off the file: only a string (or nothing) is the TS's `as string`.
    if args.sub == Sub::Workspace && !workspace_is_plain(&text) {
        return delegate();
    }
    let plugin_options = if args.sub == Sub::Plugins {
        let Some(options) = plugin_options() else {
            return delegate();
        };
        options
    } else {
        Vec::new()
    };
    // A string the file holds that a Rust `String` cannot (a lone surrogate) would be dropped.
    if !lossless(&config, args.sub) {
        return delegate();
    }
    let tr = Configure(config.lang());
    let clack = Clack::from_env();
    let out = Output {
        stdout: clack.intro(&brand(colors, &format!("configure {}", args.sub.name()))),
        stderr: warnings(&config),
        code: 0,
    };
    let mut run = Run {
        args,
        config,
        text,
        config_path,
        tr,
        clack,
        colors,
        ask,
        out,
        plugin_options,
    };
    match run.sub() {
        Ok(()) => {}
        Err((halt, flag)) => run.halt(halt, flag),
    }
    Ok(run.out)
}

/// `listKnownPluginIds` + `loadPlugin`, a plugin that fails to load skipped. `None` when the TS
/// might load one Rust does not reproduce, or a manifest field is not a string.
fn plugin_options() -> Option<Vec<PluginOption>> {
    let mut options = Vec::new();
    for id in bundled_plugin_ids() {
        let plugin = match load_plugin(&id) {
            Ok(plugin) => plugin,
            Err(PluginLoadError::NotFound) => continue,
            Err(PluginLoadError::Delegate) => return None,
        };
        let field = |key: &str| match member(Some(&plugin.manifest), key) {
            Some(JsValue::String(text)) => text.to_rust(),
            _ => None,
        };
        options.push(PluginOption {
            label: format!("{} ({id})", field("name")?),
            hint: field("description")?,
            id,
        });
    }
    Some(options)
}

/// Every string `sub` reads off the config is representable as a Rust `String`.
fn lossless(config: &Config, sub: Sub) -> bool {
    let strings = |value: Option<&JsValue>| match value {
        Some(JsValue::Array(items)) => items
            .iter()
            .all(|item| matches!(item, JsValue::String(text) if text.to_rust().is_some())),
        _ => true,
    };
    match sub {
        Sub::Plugins => match member(Some(&config.data), "plugins") {
            Some(JsValue::Object(plugins)) => plugins
                .entries()
                .iter()
                .all(|(key, _)| key.to_rust().is_some()),
            _ => true,
        },
        Sub::Engines => strings(member(Some(&config.data), "engines")),
        Sub::Blocks => strings(member(member(Some(&config.data), "blocks"), "exclude")),
        _ => true,
    }
}

/// `raw.workspace` is absent or a string, so the TS's `as string | undefined` holds.
fn workspace_is_plain(text: &str) -> bool {
    match navori_core::js_json::parse(text) {
        Some(JsValue::Object(raw)) => {
            matches!(raw.get("workspace"), None | Some(JsValue::String(_)))
        }
        _ => false,
    }
}

type Flow = Result<(), (Halt, &'static str)>;

impl Run<'_> {
    fn lang(&self) -> Lang {
        self.config.lang()
    }

    /// Prints what the run holds so far, so a question comes after its preamble and warnings.
    fn flush(&mut self) {
        self.out.stdout = paint(&self.out.stdout, self.colors);
        let _ = io::stderr().write_all(self.out.stderr.as_bytes());
        self.out.stderr.clear();
        prompt::flush(&mut self.out);
    }

    /// The end of a run that a question stopped.
    fn halt(&mut self, halt: Halt, answers: &str) {
        match halt {
            Halt::Cancel => self
                .out
                .stdout
                .push_str(&self.clack.cancel(self.tr.cancelled())),
            Halt::NoTerminal => {
                // No flag answers `plugins`, `engines` or `blocks`.
                let message = if answers.is_empty() {
                    i18n::configure_needs_terminal(self.lang(), self.args.sub.name())
                } else {
                    i18n::prompt_not_interactive(self.lang(), answers)
                };
                self.out.stdout.push_str(&self.clack.cancel(&message));
                self.out.code = 1;
            }
            Halt::Terminal(error) => {
                self.out.stderr = prompt::failed_message(&error);
                self.out.code = 1;
            }
        }
    }

    /// Writes the config with `edit` (`persist`); `false` when the run ended on an error.
    fn save(&mut self, edit: Edit<'_>) -> bool {
        let written = persist(&self.text, edit)
            .map_err(|_| {
                i18n::Init(self.lang())
                    .config_does_not_validate()
                    .to_owned()
            })
            .and_then(|text| {
                let root = self.config_path.parent().unwrap_or_else(|| Path::new("."));
                let mut fs = RealFs::repo_at(root).map_err(|error| error.to_string())?;
                write_file_atomic(&mut fs, &self.config_path, &text).map_err(|error| error.message)
            });
        match written {
            Ok(()) => true,
            Err(message) => {
                self.out.stderr.push_str(&message);
                self.out.stderr.push('\n');
                self.out.code = 1;
                false
            }
        }
    }

    fn sub(&mut self) -> Flow {
        match self.args.sub {
            Sub::QualityGate => self.quality_gate(),
            Sub::Language => self.language(),
            Sub::BranchBase => self.branch_base(),
            Sub::PrTarget => self.pr_target(),
            Sub::Workspace => self.workspace(),
            Sub::Plugins => self.plugins(),
            Sub::Engines => self.engines(),
            Sub::Blocks => self.blocks(),
            // Never reaches here: `migrate` has its own entry point.
            Sub::Migrate => Ok(()),
        }
    }

    fn outro(&mut self, message: &str) {
        self.out.stdout.push_str(&self.clack.outro(message));
    }

    /// `p.cancel(message)` followed by `return`: exit 0.
    fn stop(&mut self, message: &str) {
        self.out.stdout.push_str(&self.clack.cancel(message));
    }

    fn quality_gate(&mut self) -> Flow {
        const NAMES: &str = "--fast <cmd> --full <cmd>";
        let tr = self.tr;
        let (mut fast, mut full) = (self.args.fast.clone(), self.args.full.clone());
        if fast.is_none() || full.is_none() {
            let current_fast = text_at(&self.config, &["qualityGate", "fast"]);
            let current_full = text_at(&self.config, &["qualityGate", "full"]);
            let suggestion = current_fast
                .as_deref()
                .unwrap_or(FAST_SUGGESTION)
                .to_owned();
            self.flush();
            let typed_fast = answer(self.ask.text(&TextSpec {
                message: tr.fast_gate_prompt(),
                placeholder: &suggestion,
                default: &suggestion,
                validate: None,
            }))
            .map_err(|halt| (halt, NAMES))?
            .trim()
            .to_owned();
            let fallback = current_full.unwrap_or_else(|| typed_fast.clone());
            let typed_full = answer(self.ask.text(&TextSpec {
                message: tr.full_gate_prompt(),
                placeholder: &fallback,
                default: &fallback,
                validate: None,
            }))
            .map_err(|halt| (halt, NAMES))?
            .trim()
            .to_owned();
            fast = Some(typed_fast);
            full = Some(typed_full);
        }
        let (Some(fast), Some(full)) = (
            fast.filter(|v| !v.is_empty()),
            full.filter(|v| !v.is_empty()),
        ) else {
            self.stop(tr.both_gates_required());
            return Ok(());
        };
        let mut gate = JsObject::new();
        gate.insert("fast", JsValue::string(&fast));
        gate.insert("full", JsValue::string(&full));
        if self.save(Edit::Set("qualityGate", JsValue::Object(gate))) {
            self.out
                .stdout
                .push_str(&self.clack.success(tr.quality_gate_updated()));
            self.outro(tr.done());
        }
        Ok(())
    }

    fn language(&mut self) -> Flow {
        const NAMES: &str = "<es|en>";
        let tr = self.tr;
        let mut value = self.args.value.clone().filter(|v| !v.is_empty());
        if value.is_none() {
            let initial =
                usize::from(text_at(&self.config, &["language"]).as_deref() == Some("en"));
            self.flush();
            let index = answer(self.ask.select(
                tr.language_prompt(),
                &[tr.language_es(), tr.language_en()],
                initial,
            ))
            .map_err(|halt| (halt, NAMES))?;
            value = Some(["es", "en"][index.min(1)].to_owned());
        }
        let Some(value) = value else { return Ok(()) };
        if value != "es" && value != "en" {
            self.stop(&tr.invalid_language(&value));
            return Ok(());
        }
        if self.save(Edit::Set("language", JsValue::string(&value))) {
            self.out
                .stdout
                .push_str(&self.clack.success(&tr.language_updated(&value)));
            self.outro(tr.language_render_hint());
        }
        Ok(())
    }

    /// The shared shape of `branch-base` and `pr-target`: a trimmed value, asked with `fallback`
    /// as placeholder and default when the argv has none.
    fn branch(
        &mut self,
        prompt_message: &str,
        fallback: &str,
    ) -> Result<Option<String>, (Halt, &'static str)> {
        let mut value = self
            .args
            .value
            .as_deref()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        if value.is_none() {
            self.flush();
            let typed = answer(self.ask.text(&TextSpec {
                message: prompt_message,
                placeholder: fallback,
                default: fallback,
                validate: None,
            }))
            .map_err(|halt| (halt, "<branch>"))?;
            value = Some(typed.trim().to_owned());
        }
        match value.filter(|v| !v.is_empty()) {
            Some(value) => Ok(Some(value)),
            None => {
                self.stop(self.tr.branch_required());
                Ok(None)
            }
        }
    }

    fn branch_base(&mut self) -> Flow {
        let tr = self.tr;
        let fallback = text_at(&self.config, &["branchBase"]).unwrap_or_default();
        let Some(value) = self.branch(tr.branch_base_prompt(), &fallback)? else {
            return Ok(());
        };
        if self.save(Edit::Set("branchBase", JsValue::string(&value))) {
            self.out
                .stdout
                .push_str(&self.clack.success(&tr.branch_base_updated(&value)));
            self.outro(tr.branch_base_render_hint());
        }
        Ok(())
    }

    fn pr_target(&mut self) -> Flow {
        let tr = self.tr;
        let base = text_at(&self.config, &["branchBase"]);
        let fallback = text_at(&self.config, &["prTarget"])
            .or_else(|| base.clone())
            .unwrap_or_default();
        let Some(value) = self.branch(tr.pr_target_prompt(), &fallback)? else {
            return Ok(());
        };
        if self.save(Edit::Set("prTarget", JsValue::string(&value))) {
            self.out
                .stdout
                .push_str(&self.clack.success(&tr.pr_target_updated(&value)));
            if base.as_deref() == Some(value.as_str()) {
                self.out.stdout.push_str(&self.clack.message(&sgr(
                    self.colors,
                    "2",
                    "22",
                    &tr.pr_target_same(&value),
                )));
            }
            self.outro(tr.pr_target_render_hint());
        }
        Ok(())
    }

    fn workspace(&mut self) -> Flow {
        let tr = self.tr;
        let value = self
            .args
            .value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        if let Some(value) = value {
            if self.save(Edit::Set("workspace", JsValue::string(&value))) {
                self.out
                    .stdout
                    .push_str(&self.clack.success(&tr.workspace_updated(&value)));
                self.outro(tr.workspace_link_hint());
            }
            return Ok(());
        }
        let current = navori_core::js_json::parse(&self.text).and_then(|raw| match raw {
            JsValue::Object(raw) => match raw.get("workspace") {
                Some(JsValue::String(name)) => name.to_rust(),
                _ => None,
            },
            _ => None,
        });
        let Some(current) = current.filter(|name| !name.is_empty()) else {
            self.outro(tr.no_workspace());
            return Ok(());
        };
        if !self.args.yes {
            self.flush();
            let ok = answer(
                self.ask
                    .confirm(&tr.remove_workspace_prompt(&current), false),
            );
            match ok {
                Ok(true) => {}
                Ok(false) | Err(Halt::Cancel) => {
                    self.stop(tr.aborted());
                    return Ok(());
                }
                Err(halt) => return Err((halt, "--yes")),
            }
        }
        if self.save(Edit::Unset("workspace")) {
            self.out
                .stdout
                .push_str(&self.clack.success(tr.workspace_removed()));
            self.outro(tr.workspace_removed_done());
        }
        Ok(())
    }

    /// The strings of an array member of the validated config, in order.
    fn strings_at(&self, path: &[&str]) -> Vec<String> {
        let mut at = Some(&self.config.data);
        for key in path {
            at = member(at, key);
        }
        match at {
            Some(JsValue::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    JsValue::String(text) => text.to_rust(),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `Object.entries(config.plugins ?? {})` as `(id, enabled)`, in JS enumeration order.
    fn plugin_entries(&self) -> Vec<(String, bool)> {
        match member(Some(&self.config.data), "plugins") {
            Some(JsValue::Object(plugins)) => plugins
                .ordered()
                .into_iter()
                .filter_map(|(key, value)| {
                    let enabled =
                        matches!(member(Some(value), "enabled"), Some(JsValue::Bool(true)));
                    key.to_rust().map(|id| (id, enabled))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn plugins(&mut self) -> Flow {
        let tr = self.tr;
        let current = self.plugin_entries();
        let enabled_now: Vec<String> = current
            .iter()
            .filter(|(_, enabled)| *enabled)
            .map(|(id, _)| id.clone())
            .collect();
        let offered = std::mem::take(&mut self.plugin_options);
        let options: Vec<Opt<'_>> = offered
            .iter()
            .map(|option| Opt {
                value: &option.id,
                label: &option.label,
                hint: Some(option.hint.as_str()).filter(|hint| !hint.is_empty()),
            })
            .collect();
        let initial: Vec<&str> = enabled_now.iter().map(String::as_str).collect();
        self.flush();
        let mut selected =
            answer(
                self.ask
                    .multiselect(tr.plugins_prompt(), &options, &initial, false),
            )
            .map_err(|halt| (halt, ""))?;
        dedup(&mut selected);
        // Engram is always on (#68): forced back in even if it was deselected.
        let forced_engram = enabled_now.iter().any(|id| id == ENGRAM_ID)
            && !selected.iter().any(|id| id == ENGRAM_ID);
        if forced_engram {
            selected.push(ENGRAM_ID.to_owned());
        }
        // A deselected plugin becomes `enabled: false`, not dropped: the next render needs the
        // entry to strip its managed blocks (#80).
        let mut plugins = JsObject::new();
        for id in current.iter().map(|(id, _)| id).chain(selected.iter()) {
            let mut entry = JsObject::new();
            entry.insert("enabled", JsValue::Bool(selected.contains(id)));
            plugins.insert(id.as_str(), JsValue::Object(entry));
        }
        if !self.save(Edit::Set("plugins", JsValue::Object(plugins))) {
            return Ok(());
        }
        let added: Vec<&str> = selected
            .iter()
            .filter(|id| !enabled_now.contains(id))
            .map(String::as_str)
            .collect();
        let removed: Vec<&str> = enabled_now
            .iter()
            .filter(|id| !selected.contains(id))
            .map(String::as_str)
            .collect();
        if !added.is_empty() {
            self.out
                .stdout
                .push_str(&self.clack.success(&tr.enabled(&added.join(", "))));
        }
        if !removed.is_empty() {
            self.out
                .stdout
                .push_str(&self.clack.warn(&tr.disabled(&removed.join(", "))));
        }
        if forced_engram {
            self.out
                .stdout
                .push_str(&self.clack.warn(tr.engram_always_on()));
        }
        if added.is_empty() && removed.is_empty() && !forced_engram {
            self.out.stdout.push_str(&self.clack.info(tr.no_changes()));
        }
        self.outro(tr.render_or_sync_hint());
        Ok(())
    }

    fn engines(&mut self) -> Flow {
        let tr = self.tr;
        let current = self.strings_at(&["engines"]);
        let options: Vec<Opt<'_>> = ENGINE_OPTIONS
            .iter()
            .map(|(value, label)| Opt {
                value,
                label,
                hint: None,
            })
            .collect();
        let initial: Vec<&str> = current.iter().map(String::as_str).collect();
        self.flush();
        let selected = answer(
            self.ask
                .multiselect(tr.engines_prompt(), &options, &initial, true),
        )
        .map_err(|halt| (halt, ""))?;
        let values = selected.iter().map(|id| JsValue::string(id)).collect();
        if self.save(Edit::Set("engines", JsValue::Array(values))) {
            self.out.stdout.push_str(
                &self
                    .clack
                    .success(&tr.engines_updated(&selected.join(", "))),
            );
            self.outro(tr.done());
        }
        Ok(())
    }

    fn blocks(&mut self) -> Flow {
        let tr = self.tr;
        let mut current = self.strings_at(&["blocks", "exclude"]);
        dedup(&mut current);
        let options: Vec<Opt<'_>> = EXCLUDABLE_BLOCK_IDS
            .iter()
            .map(|id| Opt {
                value: id,
                label: id,
                hint: None,
            })
            .collect();
        let initial: Vec<&str> = current
            .iter()
            .map(String::as_str)
            .filter(|id| EXCLUDABLE_BLOCK_IDS.contains(id))
            .collect();
        self.flush();
        let mut exclude =
            answer(
                self.ask
                    .multiselect(tr.blocks_prompt(), &options, &initial, false),
            )
            .map_err(|halt| (halt, ""))?;
        // The ids the multiselect did not offer (a non-excludable block, one from a newer navori)
        // are the user's intent: kept.
        exclude.extend(
            current
                .iter()
                .filter(|id| !EXCLUDABLE_BLOCK_IDS.contains(&id.as_str()))
                .cloned(),
        );
        dedup(&mut exclude);
        let edit = if exclude.is_empty() {
            Edit::Unset("blocks")
        } else {
            let mut blocks = JsObject::new();
            let ids = exclude.iter().map(|id| JsValue::string(id)).collect();
            blocks.insert("exclude", JsValue::Array(ids));
            Edit::Set("blocks", JsValue::Object(blocks))
        };
        if self.save(edit) {
            let line = if exclude.is_empty() {
                self.clack.info(tr.blocks_cleared())
            } else {
                self.clack.success(&tr.blocks_updated(&exclude.join(", ")))
            };
            self.out.stdout.push_str(&line);
            self.outro(tr.blocks_render_hint());
        }
        Ok(())
    }
}

/// `[...new Set(values)]`: the first occurrence of each value, in order.
fn dedup(values: &mut Vec<String>) {
    let mut seen: Vec<String> = Vec::new();
    values.retain(|value| {
        let fresh = !seen.contains(value);
        if fresh {
            seen.push(value.clone());
        }
        fresh
    });
}

#[cfg(test)]
mod tests;
