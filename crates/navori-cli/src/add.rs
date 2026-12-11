//! `navori add <plugin> [--yes] [--skip-install] [--cwd]` (spec 0069 M1), porting
//! `commands/add.ts`.
//!
//! Native inside the manifest entry: one positional plugin id, `--yes`, `--skip-install` and
//! `--cwd`, a config `readConfig` accepts before and after the plugin is enabled, within
//! `when.engines`, without monorepo workspaces, and a plugin `load_plugin` models. `--suggest`
//! is not a declared flag, so it goes to the TS (M2). Everything outside the envelope goes to
//! the TS **before any output, question or effect**; what the TS prints for a missing plugin
//! argument, directory, config, unknown or retired plugin is printed here, with its exit codes.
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

use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::os::unix::process::ExitStatusExt as _;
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
use navori_core::diagnose::doctor_local::PROVIDERS_WITH_SETUP_RECIPE;
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::{self, Add};
use navori_core::manifest::Command;
use navori_core::render::claude_md::has_monorepo_workspaces;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{RenderOptions, plan_render};
use navori_core::render::context::Lang;
use navori_core::render::plugins::{
    PluginLoadError, bundled_plugin_ids, load_plugin, retired_plugin,
};
use navori_core::render::report::Clack;

use crate::clack::{paint, stdout_colors};
use crate::native_io::Output;
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::refuse_conflicts;
use crate::render::{
    apply_render, config_name, configured_engines, home, registry_needs_refresh, resolve,
};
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
}

/// Parses `args` (`add …`): one optional positional, `--yes`, `--skip-install` and `--cwd`.
/// `None` delegates (`--suggest` among it: it is not a declared flag).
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
    !has_monorepo_workspaces(&config.data)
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
        }
    }
}

/// The native `add`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Delegate;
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

/// `p.cancel(message)` and `process.exit(1)`.
fn cancel(clack: Clack, mut o: Output, message: &str) -> Output {
    o.stdout.push_str(&clack.cancel(message));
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
    let mut child = Process::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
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
    if let Some(signal) = status.signal() {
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
    let delegate = || Err(Outcome::Delegate);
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
    let intro = match &args.plugin {
        Some(id) => format!("navori add {id}"),
        None => "navori add".to_owned(),
    };
    let mut o = Output {
        stdout: clack.intro(&intro),
        stderr: config.as_ref().map(warnings).unwrap_or_default(),
        code: 0,
    };
    let Some(id) = args.plugin.as_deref() else {
        return Ok(cancel(clack, o, ta.plugin_required()));
    };
    if !args.cwd.exists() {
        let message = i18n::common_dir_not_found(Lang::Es, cwd_text);
        return Ok(cancel(clack, o, &message));
    }
    let (Some(text), Some(config)) = (text, config) else {
        let message = i18n::common_no_config(Lang::Es, &config_path.to_string_lossy());
        return Ok(cancel(clack, o, &message));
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
            return Ok(cancel(clack, o, &message));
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
        let Some(home) = host.home.as_deref() else {
            return delegate();
        };
        if !within(&enabled, entry)
            || host.root.is_err()
            || registry_needs_refresh(home, &args.cwd, config_name(&enabled).as_deref())
            || plan_render(&view, &enabled, &args.cwd, &RenderOptions::default()).is_err()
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
        let mut fs = RealFs::default();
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
        let mut backups = BackupStore::new(host.root.clone(), std::process::id());
        match apply_render(&args.cwd, &enabled, &RenderOptions::default(), &mut backups) {
            Ok((plan, record)) => {
                o.stderr.push_str(&record);
                o.stdout.push_str(&render_summary(clack, cwd_text, &plan));
            }
            Err(message) => {
                o.stdout.push_str(&clack.error(&message));
                o.stdout.push_str(&clack.outro(ta.render_crashed()));
                o.code = 1;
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
        };
        World { base, repo, host }
    }

    impl World {
        fn config(&self) -> String {
            std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
        }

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

    // Covers: R3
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
