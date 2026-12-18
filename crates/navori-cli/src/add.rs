//! `navori add <plugin> [--yes] [--skip-install] [--cwd]` (spec 0069 M1) and
//! `navori add --suggest` (M2), porting `commands/add.ts`.
//!
//! Native inside the manifest entry: one positional plugin id, `--yes`, `--skip-install` and
//! `--cwd`, a config `readConfig` accepts before and after the plugin is enabled, within
//! `when.engines` (a monorepo renders its workspaces too), and a plugin `load_plugin` models. `--suggest`
//! prints the stack, engram and external-provider suggestions and writes nothing; colour on a
//! terminal, a stack detection Rust does not model and a note clack could wrap go to the TS.
//! Everything outside the envelope goes to the TS
//! **before any output, question or effect**; what the TS prints for a missing plugin argument, directory, config, unknown or retired plugin is printed here, with its exit codes.
//!
//! Registration is never undone (R4): a render or an install that fails leaves the plugin in the
//! config and exits 1. The install runs the manifest's shell command (`sh -c`, like
//! `spawnSync(cmd, { shell: true })`) with stdin and stdout inherited and stderr captured, five
//! minutes at most, and then checks the binary is reachable.
//!
//! Intended divergences from the TS, all presentation or terminal handling: the spinner is a
//! static line (no animation, no timer) that a terminal erases when the step ends; the two
//! questions are asked through the base of spec 0067 (default no), so without a terminal on
//! stdin and stdout the install question stops with exit 1 naming `--yes` instead of reading the
//! closed pipe like clack does.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use lexopt::Arg;
use navori_core::add::{
    ExternalTool, INSTALL_TIMEOUT_SECS, current_platform, enable, external_tool, is_enabled,
    likely_path_cause, on_path, process_platform, render_summary, trim_stderr,
};
use navori_core::backup::{BackupStore, backup_root};
use navori_core::config::{self, Config};
use navori_core::conflict_markers;
use navori_core::diagnose::detect::detect_project;
use navori_core::diagnose::doctor_local::{
    PROVIDERS_WITH_SETUP_RECIPE, Unmodeled, list_available_external_providers,
};
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::{self, Add};
use navori_core::manifest::Command;
use navori_core::platform::proc;
use navori_core::process::RealRunner;
use navori_core::render::collect::DiskView;
use navori_core::render::command::plan_render;
use navori_core::render::context::Lang;
use navori_core::render::plugins::{
    PluginLoadError, bundled_plugin_ids, load_plugin, retired_plugin,
};
use navori_core::render::report::Clack;

use crate::clack::{paint, stdout_colors, width};
use crate::native_io::Output;
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::refuse_conflicts;
use crate::render::{apply_render, configured_engines, home, refresh_registry_name, resolve};
use crate::{NativeCall, Outcome};

/// `EXTERNAL_PROVIDER_SETUP_RECIPE_URL`.
const SETUP_RECIPE_URL: &str = "https://github.com/UlisesCm/navori-harness/blob/main/docs/recipes/setup-proveedores-externos.md";

/// The arguments of a native `add`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddArgs {
    /// The positional plugin id; `None` is the TS's "pass a plugin id" error.
    pub plugin: Option<String>,
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--yes`.
    pub yes: bool,
    /// `--skip-install`.
    pub skip_install: bool,
    /// `--suggest`.
    pub suggest: bool,
}

/// Parses `args` (`add …`): one optional positional, `--yes`, `--skip-install` and `--cwd`.
/// `None` delegates.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<AddArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared_flag = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "add" => {}
        _ => return None,
    }
    let mut plugin: Option<String> = None;
    let mut cwd: Option<OsString> = None;
    let mut yes = false;
    let mut skip_install = false;
    let mut suggest = false;
    while let Some(arg) = parser.next().ok()? {
        match arg {
            Arg::Value(value) if plugin.is_none() => {
                let text = value.into_string().ok()?;
                if text.is_empty() {
                    return None;
                }
                plugin = Some(text);
            }
            Arg::Long("cwd") if declared_flag("cwd") && cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.to_str()?;
                if text.is_empty() || text.starts_with('-') {
                    return None;
                }
                cwd = Some(value);
            }
            Arg::Long("yes") if declared_flag("yes") && !yes => {
                parser.optional_value().is_none().then_some(())?;
                yes = true;
            }
            Arg::Long("skip-install") if declared_flag("skip-install") && !skip_install => {
                parser.optional_value().is_none().then_some(())?;
                skip_install = true;
            }
            Arg::Long("suggest") if declared_flag("suggest") && !suggest => {
                parser.optional_value().is_none().then_some(())?;
                suggest = true;
            }
            _ => return None,
        }
    }
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(AddArgs {
        plugin,
        cwd,
        yes,
        skip_install,
        suggest,
    })
}

/// A config inside the entry's subset (the same rule as `remove`).
fn within(config: &Config, entry: &Command) -> bool {
    if let Some(allowed) = entry.when.as_ref().and_then(|w| w.engines.as_ref()) {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return false;
        }
    }
    true
}

fn warnings(config: &Config) -> String {
    config.warnings.iter().map(|w| format!("{w}\n")).collect()
}

/// What the host decides for a run, apart from `execute` so a test states each case.
struct Host {
    /// `$HOME`, when absolute.
    home: Option<PathBuf>,
    /// The backup root, or why it does not resolve.
    root: Result<PathBuf, String>,
    /// Stdout is a terminal that takes colour: the clack glyphs are painted.
    colors: bool,
    /// `currentPlatform()`.
    platform: Option<&'static str>,
    /// `process.stdin.isTTY === true`.
    stdin_tty: bool,
    /// Stdout is a terminal, where the spinner line can be erased.
    stdout_tty: bool,
    /// The `PATH` the binary check reads.
    path: OsString,
    /// `INSTALL_TIMEOUT_MS`.
    timeout: Duration,
    /// `getColumns(stdout)`: the terminal width, 80 without one.
    columns: usize,
}

impl Host {
    fn from_env() -> Self {
        Self {
            home: home(),
            root: backup_root(),
            colors: stdout_colors(),
            platform: current_platform(),
            stdin_tty: std::io::stdin().is_terminal(),
            stdout_tty: std::io::stdout().is_terminal(),
            path: std::env::var_os("PATH").unwrap_or_default(),
            timeout: Duration::from_secs(INSTALL_TIMEOUT_SECS),
            columns: if std::io::stdout().is_terminal() {
                console::Term::stdout()
                    .size_checked()
                    .map_or(80, |(_, columns)| usize::from(columns))
            } else {
                80
            },
        }
    }
}

/// The native `add`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Add);
    };
    let host = Host::from_env();
    match execute(call.args, call.entry, &base, &host, &mut Terminal) {
        Ok(mut out) => {
            out.stdout = paint(&out.stdout, host.colors);
            Outcome::Exit(out.emit())
        }
        Err(outcome) => outcome,
    }
}

/// Prints what the run holds so far, so a question or a child's output comes after its preamble.
fn flush_all(out: &mut Output, colors: bool) {
    out.stdout = paint(&out.stdout, colors);
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    out.stderr.clear();
    prompt::flush(out);
}

/// `p.cancel(message)` (red on a terminal) and `process.exit(1)`.
fn cancel(clack: Clack, mut o: Output, message: &str, colors: bool) -> Output {
    o.stdout
        .push_str(&clack.cancel(&sgr(colors, "31", "39", message)));
    o.code = 1;
    o
}

/// The `S_STEP_*` glyph clack's spinner ends with.
const fn step_glyph(clack: Clack, ok: bool) -> &'static str {
    match (ok, clack.unicode) {
        (true, true) => "\u{25c7}",
        (true, false) => "o",
        (false, true) => "\u{25b2}",
        (false, false) => "x",
    }
}

/// Runs `cmd` through `sh -c` like `spawnSync(cmd, { shell: true, timeout })`: stdin and stdout
/// inherited, stderr captured (and returned trimmed on failure) only with `capture`.
///
/// # Errors
/// The `InstallError` message of the TS's `runShellCommand`.
fn run_shell(cmd: &str, capture: bool, timeout: Duration, ta: Add) -> Result<(), String> {
    let mut child = proc::run_shell_line(cmd)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(if capture {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .spawn()
        .map_err(|error| error.to_string())?;
    let stderr = child.stderr.take().map(|mut pipe| {
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        rx
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ta.install_timeout(timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => return Err(error.to_string()),
        }
    };
    if let Some(signal) = proc::exit_signal(status) {
        return Err(ta.command_killed(&signal_name(signal)));
    }
    match status.code() {
        Some(0) => Ok(()),
        code => {
            // A grandchild holding the pipe open must not hold the failure hostage.
            let captured = stderr
                .and_then(|rx| rx.recv_timeout(Duration::from_secs(2)).ok())
                .and_then(|text| trim_stderr(&text));
            let code = code.unwrap_or(-1);
            Err(match captured {
                Some(text) => ta.command_exited_with_stderr(code, &text),
                None => ta.command_exited(code),
            })
        }
    }
}

/// Node's name for a signal number; the numbers the two platforms agree on.
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".to_owned(),
        2 => "SIGINT".to_owned(),
        3 => "SIGQUIT".to_owned(),
        4 => "SIGILL".to_owned(),
        5 => "SIGTRAP".to_owned(),
        6 => "SIGABRT".to_owned(),
        8 => "SIGFPE".to_owned(),
        9 => "SIGKILL".to_owned(),
        11 => "SIGSEGV".to_owned(),
        13 => "SIGPIPE".to_owned(),
        14 => "SIGALRM".to_owned(),
        15 => "SIGTERM".to_owned(),
        other => format!("SIG{other}"),
    }
}

/// How a shell step under the spinner is run.
#[derive(Clone, Copy)]
struct Step {
    /// Capture stderr (`install`) instead of inheriting it (`postInstall`, #960).
    capture: bool,
    /// Reconfirm `checkBinary` is on `PATH` after a clean exit (`install` only).
    verify_binary: bool,
    /// Skip, with a warning, when stdin is not a terminal (`postInstall` after an install).
    skip_if_no_tty: bool,
}

/// What a run holds besides its output: the pieces every step reads.
struct Ctx<'a> {
    clack: Clack,
    ta: Add,
    host: &'a Host,
    tool: &'a ExternalTool,
}

/// `runUnderSpinner`: the step's verdict, with its line appended to `o`.
fn run_under_spinner(
    ctx: &Ctx<'_>,
    o: &mut Output,
    cmd: &str,
    start_message: &str,
    step: Step,
) -> bool {
    let Ctx {
        clack,
        ta,
        host,
        tool,
    } = ctx;
    if step.skip_if_no_tty && !host.stdin_tty {
        o.stdout.push_str(&clack.warn(&ta.post_install_no_tty(cmd)));
        return true;
    }
    // The spinner's own guide line, then the live line a terminal erases when the step ends.
    let bar = if clack.unicode { "\u{2502}" } else { "|" };
    // `block()` hides the cursor until the spinner ends, on a pipe too.
    o.stdout.push_str(&format!("\x1b[?25l{bar}\n"));
    let frame = if clack.unicode {
        "\u{25d2}"
    } else {
        "\u{2022}"
    };
    if host.stdout_tty {
        o.stdout.push_str(&format!("{frame}  {start_message}"));
    }
    flush_all(o, host.colors);
    let result = run_shell(cmd, step.capture, host.timeout, *ta);
    if host.stdout_tty {
        o.stdout.push_str("\r\x1b[2K");
    }
    let failure = match result {
        Err(message) => Some(ta.install_failed(&message)),
        Ok(()) => match &tool.check_binary {
            Some(binary) if step.verify_binary && !on_path(&host.path, binary) => {
                Some(ta.installed_but_unreachable(&tool.name, likely_path_cause(cmd).text(*ta)))
            }
            _ => None,
        },
    };
    match failure {
        Some(message) => {
            let glyph = step_glyph(*clack, false);
            o.stdout
                .push_str(&format!("{glyph}  \u{2717} {message}\n\x1b[?25h"));
            false
        }
        None => {
            let glyph = step_glyph(*clack, true);
            o.stdout.push_str(&format!(
                "{glyph}  \u{2713} {}\n\x1b[?25h",
                ta.installed(&tool.name)
            ));
            true
        }
    }
}

/// How a question that gates a step ended.
enum Reply {
    Yes,
    No,
    NoTerminal,
    Failed(std::io::Error),
}

/// A yes/no question with default no; cancel counts as no.
fn confirm(ask: &mut dyn Ask, message: &str) -> Reply {
    match ask.confirm(message, false) {
        Ok(Answer::Picked(true)) => Reply::Yes,
        Ok(Answer::Picked(false) | Answer::Cancelled) => Reply::No,
        Err(PromptError::NotInteractive) => Reply::NoTerminal,
        Err(PromptError::Io(error)) => Reply::Failed(error),
    }
}

/// `printInstallDocs`.
fn install_docs(clack: Clack, ta: Add, tool: &ExternalTool) -> String {
    tool.install_docs
        .as_deref()
        .map(|url| clack.info(&ta.install_docs_hint(url)))
        .unwrap_or_default()
}

/// `offerPostInstall`: `true` when the step ran and failed.
fn offer_post_install(ctx: &Ctx<'_>, o: &mut Output, args: &AddArgs, ask: &mut dyn Ask) -> bool {
    let Some(post) = ctx.tool.post_install.as_deref() else {
        return false;
    };
    if args.skip_install {
        return false;
    }
    if !ctx.host.stdin_tty {
        o.stdout
            .push_str(&ctx.clack.warn(&ctx.ta.post_install_no_tty(post)));
        return false;
    }
    if !args.yes {
        flush_all(o, ctx.host.colors);
        let question = ctx.ta.post_install_prompt(&ctx.tool.name, post);
        if !matches!(confirm(ask, &question), Reply::Yes) {
            return false;
        }
    }
    let start = ctx.ta.post_install(post);
    let step = Step {
        capture: false,
        verify_binary: false,
        skip_if_no_tty: false,
    };
    !run_under_spinner(ctx, o, post, &start, step)
}

/// `isGitHubRepo(cwd)`: `git -C <cwd> config --get remote.origin.url` exits 0 and names github.com.
fn is_github_repo(cwd: &Path) -> Result<bool, Unmodeled> {
    let Ok(output) = Process::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["config", "--get", "remote.origin.url"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Ok(false);
    };
    if !output.status.success() {
        return Ok(false);
    }
    let url = String::from_utf8(output.stdout).map_err(|_| Unmodeled)?;
    Ok(url.to_lowercase().contains("github.com"))
}

/// `printSuggestions` after its intro: the note (or the empty-state outro) it prints, `None` when
/// the run must go to the TS (a detection Rust does not model, a preset that is not text, a note
/// clack could wrap).
fn suggestions(clack: Clack, ta: Add, cwd: &Path, config: &Config, host: &Host) -> Option<String> {
    let colors = host.colors;
    let cyan = |text: &str| sgr(colors, "36", "39", text);
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let detected = detect_project(cwd, &RealRunner, &env).ok()?;
    let current = match &config.data {
        navori_core::js_json::JsValue::Object(object) => match object.get("preset") {
            Some(navori_core::js_json::JsValue::String(text)) => text.to_rust()?,
            _ => return None,
        },
        _ => return None,
    };
    let bullet = cyan("\u{b7}");
    let mut lines: Vec<String> = Vec::new();
    let suggested = detected.suggested_preset.as_str();
    if !suggested.is_empty() && suggested != "custom" && suggested != current {
        let what = detected
            .stack
            .ui
            .or(detected.stack.framework)
            .unwrap_or_else(|| detected.stack.language.as_str());
        lines.push(format!(
            "{bullet} {}",
            ta.suggested_preset(&cyan(what), &cyan(suggested), &current)
        ));
    }
    if !is_enabled(config, "engram") {
        lines.push(format!("{bullet} {}", ta.suggested_engram()));
    }
    let mut github = || is_github_repo(cwd);
    for id in list_available_external_providers(config, &mut github).ok()? {
        lines.push(format!("{bullet} {}", ta.suggested_provider(&cyan(&id))));
    }
    if lines.is_empty() {
        let message = sgr(colors, "32", "39", ta.nothing_to_suggest());
        return Some(clack.outro(&message));
    }
    let note = wrapped_note(
        &lines.join("\n"),
        ta.suggestions_title(),
        colors,
        host.columns
            .checked_sub(6)
            .filter(|columns| *columns >= 20)?,
    )?;
    let outro = sgr(colors, "2", "22", ta.suggestions_outro());
    Some(note + &clack.outro(&outro))
}

/// picocolors' `open text close` when `on`, the text itself otherwise.
fn sgr(on: bool, open: &str, close: &str, text: &str) -> String {
    if on {
        format!("\x1b[{open}m{text}\x1b[{close}m")
    } else {
        text.to_owned()
    }
}

/// `width` of `text` without its SGR escapes (`\x1b[<n>m`), as clack measures coloured text.
fn visible_width(text: &str) -> Option<usize> {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    width(&plain)
}

/// `wrapAnsi(line, columns - 6, { hard: true, trim: false })`: words split on single spaces, and the space
/// before a word that does not fit stays at the end of its row. A colour span never contains a
/// space here, so it never straddles a break and wrapAnsi's re-opening of codes does not apply.
/// `None` for a character Rust cannot measure or a word wider than a row (the hard-wrap path).
fn wrap_line(line: &str, columns: usize) -> Option<Vec<String>> {
    let mut rows = vec![String::new()];
    let mut row_width = 0;
    for (index, word) in line.split(' ').enumerate() {
        if index != 0 {
            if row_width >= columns {
                rows.push(String::new());
                row_width = 0;
            }
            if let Some(row) = rows.last_mut() {
                row.push(' ');
            }
            row_width += 1;
        }
        let word_width = visible_width(word)?;
        if word_width > columns {
            return None;
        }
        if row_width + word_width > columns && row_width > 0 && word_width > 0 {
            rows.push(String::new());
            row_width = 0;
        }
        if let Some(row) = rows.last_mut() {
            row.push_str(word);
        }
        row_width += word_width;
    }
    Some(rows)
}

/// `p.note(message, title)` wrapped at `columns` (the terminal width minus 6); with `colors` the guide, the title glyph and the frame
/// are painted the way clack does (`gray`, `green`, a `reset` title).
fn wrapped_note(message: &str, title: &str, colors: bool, columns: usize) -> Option<String> {
    let mut lines = vec![String::new()];
    for line in message.split('\n') {
        lines.extend(wrap_line(line, columns)?);
    }
    lines.push(String::new());
    let widths: Vec<usize> = lines
        .iter()
        .map(|l| visible_width(l))
        .collect::<Option<_>>()?;
    let title_width = width(title)?;
    let inner = widths.iter().copied().max().unwrap_or(0).max(title_width) + 2;
    let gray = |text: &str| sgr(colors, "90", "39", text);
    let bar = gray("\u{2502}");
    let rule = "\u{2500}".repeat(inner.saturating_sub(title_width + 1).max(1));
    let mut text = format!(
        "{bar}\n{}  {} {}\n",
        sgr(colors, "32", "39", "\u{25c7}"),
        sgr(colors, "0", "0", title),
        gray(&format!("{rule}\u{256e}"))
    );
    for (line, w) in lines.iter().zip(widths) {
        let pad = " ".repeat(inner - w);
        text.push_str(&format!("{bar}  {line}{pad}{bar}\n"));
    }
    let base = format!("\u{251c}{}\u{256f}", "\u{2500}".repeat(inner + 2));
    text.push_str(&format!("{}\n", gray(&base)));
    Some(text)
}

/// `addCommand.run`, branch for branch. `Err` is a run that is not this function's output: a
/// delegation (always before any output, effect or question) or the conflict refusal.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `addCommand.run`, branch for branch"
)]
fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    host: &Host,
    ask: &mut dyn Ask,
) -> Result<Output, Outcome> {
    let delegate = || Err(Outcome::Unmodeled(CauseId::Add));
    let Some(args) = parse_args(argv, entry, base) else {
        return delegate();
    };
    let Some(cwd_text) = args.cwd.to_str() else {
        return delegate();
    };
    let config_path = args.cwd.join("navori.config.json");
    // `langFor`: the repo's language, the default one without a config.
    let text = match std::fs::read_to_string(&config_path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return delegate(),
    };
    let config = match &text {
        Some(text) => match config::read(text.as_bytes()) {
            Ok(config) => Some(config),
            Err(_) => return delegate(),
        },
        None => None,
    };
    let lang = config.as_ref().map_or(Lang::Es, Config::lang);
    let ta = Add(lang);
    let clack = Clack::from_env();
    // `brand(suffix)`: bold cyan "navori", then the suffix dimmed (its plugin id cyan).
    let colors = host.colors;
    let suffix = match &args.plugin {
        _ if args.suggest => "add --suggest".to_owned(),
        Some(id) => format!("add {}", sgr(colors, "36", "39", id)),
        None => "add".to_owned(),
    };
    let intro = format!(
        "{} {}",
        sgr(colors, "1", "22", &sgr(colors, "36", "39", "navori")),
        sgr(colors, "2", "22", &suffix)
    );
    let mut o = Output {
        stdout: clack.intro(&intro),
        stderr: config.as_ref().map(warnings).unwrap_or_default(),
        code: 0,
    };
    let id = args.plugin.as_deref();
    if id.is_none() && !args.suggest {
        return Ok(cancel(clack, o, ta.plugin_required(), host.colors));
    }
    if !args.cwd.exists() {
        let message = i18n::common_dir_not_found(Lang::Es, cwd_text);
        return Ok(cancel(clack, o, &message, host.colors));
    }
    let (Some(text), Some(config)) = (text, config) else {
        let message = i18n::common_no_config(Lang::Es, &config_path.to_string_lossy());
        return Ok(cancel(clack, o, &message, host.colors));
    };
    if args.suggest {
        if !within(&config, entry) || !clack.unicode {
            return delegate();
        }
        // `printSuggestions` reads the config a second time.
        o.stderr.push_str(&warnings(&config));
        let Some(body) = suggestions(clack, ta, &args.cwd, &config, host) else {
            return delegate();
        };
        o.stdout.push_str(&body);
        return Ok(o);
    }
    // Validated above: without `--suggest` a missing plugin already stopped.
    let Some(id) = id else {
        return delegate();
    };

    let plugin = match load_plugin(id) {
        Ok(plugin) => plugin,
        Err(PluginLoadError::NotFound) => {
            let message = match retired_plugin(id) {
                Some(retired) => ta.retired_plugin(id, retired.removed_in),
                None => {
                    let known = bundled_plugin_ids().join(", ");
                    let known = if known.is_empty() { ta.none() } else { &known };
                    ta.unknown_plugin(id, known)
                }
            };
            return Ok(cancel(clack, o, &message, host.colors));
        }
        Err(PluginLoadError::Delegate) => return delegate(),
    };
    if !within(&config, entry) {
        return delegate();
    }
    let field = |key: &str| match &plugin.manifest {
        navori_core::js_json::JsValue::Object(object) => match object.get(key) {
            Some(navori_core::js_json::JsValue::String(text)) => text.to_rust(),
            _ => None,
        },
        _ => None,
    };
    let already = is_enabled(&config, id);

    // Everything the run will need is decided before the first write.
    let mut enabled_config = None;
    if !already {
        let Ok(enabled_text) = enable(&text, &config, id) else {
            return delegate();
        };
        let Ok(enabled) = config::read(enabled_text.as_bytes()) else {
            return delegate();
        };
        let view = DiskView(&args.cwd);
        if host.home.is_none() {
            return delegate();
        }
        if !within(&enabled, entry)
            || host.root.is_err()
            || plan_render(&view, &enabled, &args.cwd, &crate::init::render_options()).is_err()
        {
            return delegate();
        }
        let conflicts = conflict_markers::scan(&args.cwd, &configured_engines(&enabled.data));
        if !conflicts.is_empty() {
            return Err(refuse_conflicts("add", &enabled, false, &conflicts));
        }
        enabled_config = Some((enabled_text, enabled));
    }

    o.stdout.push_str(&clack.info(&format!(
        "{} v{}",
        field("name").unwrap_or_default(),
        field("version").unwrap_or_default()
    )));
    o.stdout
        .push_str(&clack.message(&field("description").unwrap_or_default()));
    // The TS reads the config a second time here.
    o.stderr.push_str(&warnings(&config));

    if let Some((enabled_text, enabled)) = enabled_config {
        let mut fs = match RealFs::repo_at(&args.cwd) {
            Ok(fs) => fs,
            Err(error) => {
                o.stderr
                    .push_str(&format!("{}: {error}\n", args.cwd.display()));
                o.code = 1;
                return Ok(o);
            }
        };
        if let Err(error) = write_file_atomic(&mut fs, &config_path, &enabled_text) {
            o.stderr.push_str(&error.message);
            o.stderr.push('\n');
            o.code = 1;
            return Ok(o);
        }
        // `runRender` reads the config again.
        o.stderr.push_str(&warnings(&enabled));
        o.stdout
            .push_str(&clack.success(&ta.added(id, &config_path.to_string_lossy())));
        // `runRender` refreshes the registry name before it renders (#589), never failing the run.
        if let Some(home) = host.home.as_deref() {
            refresh_registry_name(home, &args.cwd, &enabled);
        }
        let mut backups = BackupStore::new(host.root.clone(), std::process::id());
        match apply_render(
            &args.cwd,
            &enabled,
            &crate::init::render_options(),
            &mut backups,
        ) {
            Ok((plan, record)) => {
                o.stderr.push_str(&record);
                o.stdout.push_str(&render_summary(clack, cwd_text, &plan));
            }
            Err(error) => {
                let refused = error.refused();
                o.stdout.push_str(&clack.error(&error.message()));
                o.stdout.push_str(&clack.outro(ta.render_crashed()));
                o.code = if refused {
                    crate::cause::EXIT_UNMODELED
                } else {
                    1
                };
                return Ok(o);
            }
        }
        if PROVIDERS_WITH_SETUP_RECIPE.contains(&id) {
            o.stdout
                .push_str(&clack.info(&ta.external_provider_setup_hint(SETUP_RECIPE_URL)));
        }
    } else {
        o.stdout.push_str(&clack.warn(&ta.already_enabled(id)));
    }

    // The external tool.
    let Some(tool) = external_tool(&plugin.manifest) else {
        o.stdout.push_str(&clack.outro(ta.done()));
        return Ok(o);
    };
    let ctx = Ctx {
        clack,
        ta,
        host,
        tool: &tool,
    };
    if tool
        .check_binary
        .as_deref()
        .is_none_or(|binary| on_path(&host.path, binary))
    {
        o.stdout
            .push_str(&clack.success(&ta.external_already_installed(&tool.name)));
        let failed = offer_post_install(&ctx, &mut o, &args, ask);
        o.stdout.push_str(&clack.outro(if failed {
            ta.registered_install_failed()
        } else {
            ta.done()
        }));
        return Ok(o);
    }

    // From here the plugin is registered and rendered while its binary is still absent: exit 0
    // only when the user opted out (`--skip-install`, a "no"), 1 when nobody asked for that.
    if args.skip_install {
        o.stdout
            .push_str(&clack.warn(&ta.external_skipped(&tool.name)));
        o.stdout.push_str(&install_docs(clack, ta, &tool));
        o.stdout.push_str(&clack.outro(ta.done_install_later()));
        return Ok(o);
    }
    let install_cmd = host
        .platform
        .and_then(|platform| tool.install_for(platform));
    let Some(install_cmd) = install_cmd else {
        let platform = host.platform.unwrap_or_else(process_platform);
        o.stdout
            .push_str(&clack.warn(&ta.no_install_command(platform, &tool.name)));
        o.stdout.push_str(&install_docs(clack, ta, &tool));
        o.stdout
            .push_str(&clack.outro(&ta.done_no_install(&tool.name)));
        o.code = 1;
        return Ok(o);
    };

    if !args.yes {
        flush_all(&mut o, host.colors);
        match confirm(ask, &ta.install_prompt(&tool.name, install_cmd)) {
            Reply::Yes => {}
            Reply::No => {
                o.stdout
                    .push_str(&clack.warn(&ta.external_not_installed(&tool.name)));
                o.stdout.push_str(&install_docs(clack, ta, &tool));
                o.stdout.push_str(&clack.outro(ta.done_install_later()));
                return Ok(o);
            }
            Reply::NoTerminal => {
                o.stdout
                    .push_str(&clack.cancel(&i18n::prompt_not_interactive(lang, "--yes")));
                o.code = 1;
                return Ok(o);
            }
            Reply::Failed(error) => {
                o.stderr = prompt::failed_message(&error);
                o.code = 1;
                return Ok(o);
            }
        }
    }

    let installing = ta.installing(&tool.name, install_cmd);
    let install = Step {
        capture: true,
        verify_binary: true,
        skip_if_no_tty: false,
    };
    if !run_under_spinner(&ctx, &mut o, install_cmd, &installing, install) {
        o.stdout.push_str(&install_docs(clack, ta, &tool));
        o.stdout
            .push_str(&clack.outro(ta.registered_install_failed()));
        o.code = 1;
        return Ok(o);
    }
    if let Some(post) = tool.post_install.as_deref() {
        let step = Step {
            capture: false,
            verify_binary: false,
            skip_if_no_tty: true,
        };
        if !run_under_spinner(&ctx, &mut o, post, &ta.post_install(post), step) {
            o.stdout
                .push_str(&clack.outro(ta.registered_install_failed()));
            return Ok(o);
        }
    }
    o.stdout.push_str(&clack.outro(ta.done()));
    Ok(o)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::prompt::Scripted;

    const CONFIG: &str = r#"{"name":"x","preset":"custom","engines":["claude"],"language":"en","plugins":{"engram":{"enabled":true}}}"#;

    /// A repo with `CONFIG`, a home with no registry, a backup root and an empty `bin`.
    struct World {
        base: PathBuf,
        repo: PathBuf,
        host: Host,
    }

    fn world(name: &str) -> World {
        let base = std::env::temp_dir().join(format!("navori-add-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).expect("mkdir repo");
        std::fs::create_dir_all(base.join("bin")).expect("mkdir bin");
        std::fs::write(repo.join("navori.config.json"), CONFIG).expect("write config");
        let host = Host {
            home: Some(base.join("home")),
            root: Ok(base.join("backups")),
            colors: false,
            platform: Some("darwin"),
            stdin_tty: false,
            stdout_tty: false,
            path: base.join("bin").into_os_string(),
            timeout: Duration::from_secs(5),
            columns: 80,
        };
        World { base, repo, host }
    }

    impl World {
        fn config(&self) -> String {
            std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
        }

        #[cfg(unix)]
        /// Puts an executable `name` on the host's `PATH`.
        fn install(&self, name: &str) {
            let path = self.base.join("bin").join(name);
            std::fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write binary");
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .expect("chmod");
        }

        fn run(&self, args: &[&str], ask: &mut dyn Ask) -> Option<Output> {
            let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
            let mut argv: Vec<OsString> = ["add"].map(OsString::from).to_vec();
            argv.extend(args.iter().map(OsString::from));
            argv.push("--cwd".into());
            argv.push(self.repo.clone().into_os_string());
            let (_, entry) =
                crate::dispatch(&manifest, &crate::parser::parse(&argv)).expect("add is ported");
            execute(&argv, entry, &self.base, &self.host, ask).ok()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    // Covers: R3
    #[test]
    fn a_platform_without_a_command_warns_names_the_docs_and_exits_one() {
        for (platform, shown) in [(Some("win32"), "win32"), (None, process_platform())] {
            let mut world = world("nocmd");
            world.host.platform = platform;
            let mut ask = Scripted::new(vec![]);
            let out = world.run(&["tgrep", "--yes"], &mut ask).expect("native");
            assert_eq!(out.code, 1, "{}", out.stdout);
            assert!(
                out.stdout.contains(&format!(
                    "No install command for platform '{shown}'. Install 'tgrep' manually."
                )),
                "{}",
                out.stdout
            );
            assert!(
                out.stdout
                    .contains("Official installation: https://github.com/microsoft/tgrep")
            );
            assert!(
                out.stdout
                    .contains("The plugin was registered, but 'tgrep' was NOT installed.")
            );
            assert!(world.config().contains("\"tgrep\""), "registration stays");
            assert!(ask.asked.is_empty());
        }
    }

    // Covers: R3
    #[cfg(unix)]
    #[test]
    fn the_post_install_of_an_installed_tool_needs_a_terminal() {
        let world = world("postinstall");
        world.install("gh");
        let mut ask = Scripted::new(vec![]);
        let out = world.run(&["gh", "--yes"], &mut ask).expect("native");
        assert_eq!(out.code, 0, "{}", out.stdout);
        assert!(
            out.stdout.contains("Post-install requires an interactive terminal and none is available. It was not run. Run it manually: gh auth status || gh auth login"),
            "{}",
            out.stdout
        );
        assert!(ask.asked.is_empty());

        // With a terminal and no `--yes` it asks, default no, and declining runs nothing.
        let mut world = self::world("postinstall-tty");
        world.install("gh");
        world.host.stdin_tty = true;
        let mut ask = Scripted::new(vec![Ok(Answer::Picked(false))]);
        let out = world.run(&["gh"], &mut ask).expect("native");
        assert_eq!(out.code, 0, "{}", out.stdout);
        assert_eq!(
            ask.asked,
            [
                "'gh' is already installed. Run its post-install step? This will run: gh auth status || gh auth login"
            ]
        );
        assert!(!out.stdout.contains("Post-install —"), "{}", out.stdout);
    }

    // Covers: R3
    #[cfg(unix)]
    #[test]
    fn skip_install_never_offers_the_post_install() {
        let mut world = world("skip-post");
        world.install("gh");
        world.host.stdin_tty = true;
        let mut ask = Scripted::new(vec![]);
        let out = world
            .run(&["gh", "--skip-install"], &mut ask)
            .expect("native");
        assert_eq!(out.code, 0);
        assert!(ask.asked.is_empty());
        assert!(!out.stdout.contains("Post-install"), "{}", out.stdout);
    }

    /// What the TS prints for `add --suggest` on a colour terminal, captured under a pty (the
    /// `\r` of the tty stripped), for a repo with `plugins` and no stack.
    fn coloured(plugins: &str, width: usize) -> String {
        let mut world = world("suggest-colour");
        world.host.colors = true;
        world.host.columns = width;
        let config = format!(
            r#"{{"name":"x","preset":"custom","engines":["claude"],"language":"en","plugins":{plugins}}}"#
        );
        std::fs::write(world.repo.join("navori.config.json"), config).expect("config");
        let mut ask = Scripted::new(vec![]);
        let out = world.run(&["--suggest"], &mut ask).expect("native");
        assert_eq!(out.code, 0, "{}", out.stdout);
        // `paint` runs in `run`, not in `execute`.
        paint(&out.stdout, true)
    }

    // Covers: R2
    #[test]
    fn suggest_paints_like_the_ts_on_a_colour_terminal() {
        let all = r#"{"engram":{"enabled":true},"acli":{"enabled":true},"codegraph":{"enabled":true},"gh":{"enabled":true},"tgrep":{"enabled":true}}"#;
        assert_eq!(
            coloured(all, 80),
            "\x1b[90m┌\x1b[39m  \x1b[1m\x1b[36mnavori\x1b[39m\x1b[22m \x1b[2madd --suggest\x1b[22m\n\x1b[90m│\x1b[39m\n\x1b[90m└\x1b[39m  \x1b[32mNothing to suggest — the preset matches the stack, engram is already enabled, and there's no available external provider left to enable.\x1b[39m\n\n"
        );
        let note = coloured(r#"{"tgrep":{"enabled":true},"gh":{"enabled":true}}"#, 80);
        let bar = "\x1b[90m│\x1b[39m";
        let blank = format!("{bar}{}{bar}\n", " ".repeat(77));
        let expected = format!(
            "\x1b[90m┌\x1b[39m  \x1b[1m\x1b[36mnavori\x1b[39m\x1b[22m \x1b[2madd --suggest\x1b[22m\n{bar}\n\x1b[32m◇\x1b[39m  \x1b[0mSuggestions\x1b[0m \x1b[90m{}╮\x1b[39m\n{blank}{bar}  \x1b[36m·\x1b[39m Plugin engram: persistent memory across sessions — 'navori add engram'.  {bar}\n{bar}  \x1b[36m·\x1b[39m Available external provider: '\x1b[36macli\x1b[39m' — 'navori add \x1b[36macli\x1b[39m'.                 {bar}\n{bar}  \x1b[36m·\x1b[39m Available external provider: '\x1b[36mcodegraph\x1b[39m' — 'navori add \x1b[36mcodegraph\x1b[39m'.       {bar}\n{blank}\x1b[90m├{}╯\x1b[39m\n{bar}\n\x1b[90m└\x1b[39m  \x1b[2mSuggestions only, not applied — run 'navori add <id>' or 'navori configure'.\x1b[22m\n\n",
            "─".repeat(63),
            "─".repeat(77)
        );
        assert_eq!(note, expected);
        // A narrower terminal wraps the same words earlier, and a coloured word never splits.
        let narrow = coloured(r#"{"tgrep":{"enabled":true},"gh":{"enabled":true}}"#, 50);
        assert!(narrow.contains("\x1b[36macli\x1b[39m"), "{narrow}");
        assert!(!narrow.contains(&"─".repeat(77)), "{narrow}");
    }

    // Covers: R3
    #[cfg(unix)]
    #[test]
    fn the_shell_step_reports_exit_signal_stderr_tail_and_timeout() {
        let ta = Add(Lang::En);
        let run = |cmd: &str, capture: bool, ms: u64| {
            run_shell(cmd, capture, Duration::from_millis(ms), ta)
        };
        assert_eq!(run("exit 0", true, 5000), Ok(()));
        assert_eq!(
            run("exit 3", true, 5000),
            Err("Command exited with status 3".to_owned())
        );
        assert_eq!(
            run("echo boom >&2; exit 2", true, 5000),
            Err("Command exited with status 2:\nboom".to_owned())
        );
        // Not captured: the stderr goes to the terminal, never into the message.
        assert_eq!(
            run("echo boom >&2; exit 2", false, 5000),
            Err("Command exited with status 2".to_owned())
        );
        let long = run(
            "head -c 5000 /dev/zero | tr '\\0' x >&2; exit 1",
            true,
            5000,
        )
        .expect_err("fails");
        assert!(
            long.starts_with("Command exited with status 1:\n(start omitted) …\nxxxx"),
            "{long}"
        );
        assert_eq!(
            long.len(),
            "Command exited with status 1:\n(start omitted) …\n".len() + 4000
        );
        assert_eq!(
            run("kill -9 $$", true, 5000),
            Err("Command killed by signal SIGKILL".to_owned())
        );
        let timed_out = run("sleep 5", true, 200).expect_err("times out");
        assert!(
            timed_out.starts_with("Install command timed out after "),
            "{timed_out}"
        );
    }
}
