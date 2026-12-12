//! `navori codex trust [--yes] [--cwd D]` (`commands/codex.ts`, `runCodexTrust`): approves the
//! project's Codex hooks (root plus every codex workspace) in Codex's machine-global
//! `config.toml`, after a confirmation, with a backup first. [`answer`] is the whole `codex` group: it answers every
//! argv of it natively, before the manifest, and [`run_codex_trust`] is its `trust` leaf.
//!
//! Order of the pinned TS, kept: config, targets, `CODEX_HOME`, hook check against the render,
//! snapshot and table, nothing to do (exit 0, no backup), question, re-read plus hook re-check,
//! edit and validation, backup, write, `codex app-server` probe (never changes the exit code).
//! Every abort is `cancel` plus exit 1 and writes nothing.
//!
//! Declared differences from the pinned TS (everything else is as it is):
//! - the prompt defaults to NO: Enter aborts with `aborted`, exit 1 (as `remove`, spec 0067 R8);
//! - a symlinked `config.toml` is written through to its target (D5); an unreadable, directory or
//!   dangling one aborts before the prompt;
//! - the temp file is `create_new`, synced before the rename and removed on any failure; the
//!   mode is set explicitly (the umask cannot widen or narrow it); the file is compared once
//!   more right before the rename;
//! - plugin hooks `resolve_codex_hooks` cannot plan abort with a notice, never delegate (D6);
//! - the edit is verified semantically, and a not-UTF-8 file or an edit that changes nothing
//!   while a hook is still untrusted is `invalidResult` (C2, D1);
//! - redirected stdout without `--yes` is `nonInteractive` (D3);
//! - a config this build cannot read, a plugin that does not load and a backup that fails
//!   abort with their own notice instead of the TS's thrown error.

use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use navori_core::backup::{backup_root, local_now, timestamp};
use navori_core::codex_trust_edit::{TrustTarget, plan_trust_edit, project_codex_hooks_match};
use navori_core::config;
use navori_core::fs_write::{self, OpenWrite};
use navori_core::i18n::CodexTrust;
use navori_core::js_json::JsValue;
use navori_core::render::codex_hooks::{ResolvedCodexHook, resolve_codex_hooks};
use navori_core::render::codex_trust::{CodexTrustState, TrustStatus, read_codex_trust_state};
use navori_core::render::context::Lang;
use navori_core::render::monorepo::{effective_config_for_workspace, enabled_workspaces};
use navori_core::render::plugins::{LoadedPlugin, load_enabled_plugins};

use crate::citty_args::{self, Arg, Command as CliCommand, Resolved, Target as UsageTarget, Value};
use crate::clack::{Clack, Symbol, brand, paint, sgr, stdout_colors, terminal_columns};
use crate::native_io::{Output, member};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::{configured_engines, resolve};

/// How long the `codex app-server` probe may take before it is skipped.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// The most the probe reads from the child's stdout.
const PROBE_READ_LIMIT: u64 = 64 * 1024 * 1024;

/// What the host decides for a run, apart from [`execute`] so a test states each case.
pub(crate) struct Env {
    /// `$CODEX_HOME`, as set.
    pub(crate) codex_home: Option<OsString>,
    /// `$HOME` when it is absolute.
    pub(crate) home: Option<PathBuf>,
    /// The backup root, or why it does not resolve.
    pub(crate) backup_root: Result<PathBuf, String>,
    /// `$PATH`, where the `codex` binary is looked up.
    pub(crate) path_var: Option<OsString>,
    /// Stdin is a terminal.
    pub(crate) stdin_tty: bool,
    /// Stdout is a terminal.
    pub(crate) stdout_tty: bool,
    /// Stdout takes colour.
    pub(crate) colors: bool,
    /// Width clack lays the table out for.
    pub(crate) columns: usize,
    /// The probe's deadline.
    pub(crate) probe_timeout: Duration,
    /// Print as the run goes (the question comes after its preamble) instead of only at the end.
    pub(crate) live: bool,
    /// Runs after the temp file is complete and before its last comparison; a test changes the
    /// file here.
    pub(crate) before_rename: Box<dyn Fn()>,
}

impl Env {
    fn from_process() -> Self {
        Self {
            codex_home: std::env::var_os("CODEX_HOME"),
            home: std::env::home_dir().filter(|h| h.is_absolute()),
            backup_root: backup_root(),
            path_var: std::env::var_os("PATH"),
            stdin_tty: std::io::stdin().is_terminal(),
            stdout_tty: std::io::stdout().is_terminal(),
            colors: stdout_colors(),
            columns: terminal_columns(),
            probe_timeout: PROBE_TIMEOUT,
            live: true,
            before_rename: Box::new(|| {}),
        }
    }

    /// `codexHome()`: `$CODEX_HOME` when set and non-empty (it must be absolute), else `~/.codex`.
    fn codex_home_dir(&self) -> Result<PathBuf, String> {
        match &self.codex_home {
            Some(value) if !value.is_empty() => {
                let path = PathBuf::from(value);
                if path.is_absolute() {
                    Ok(path)
                } else {
                    Err(CodexTrust::codex_home_relative(&value.to_string_lossy()))
                }
            }
            _ => self
                .home
                .as_ref()
                .map(|home| home.join(".codex"))
                .ok_or_else(|| CodexTrust::home_unknown().to_owned()),
        }
    }
}

/// `navori codex trust [--yes] [--cwd D]`. `cwd` is resolved against the process directory.
#[must_use]
pub fn run_codex_trust(yes: bool, cwd: &Path) -> ExitCode {
    let Ok(base) = std::env::current_dir() else {
        eprintln!("navori: cannot read the current directory");
        return ExitCode::from(1);
    };
    let env = Env::from_process();
    let mut out = execute(yes, &resolve(&base, cwd), &env, &mut Terminal);
    if env.live {
        out.stdout = paint(&out.stdout, env.colors);
    }
    out.emit()
}

const TRUST_ARGS: &[Arg] = &[
    Arg::string("cwd", "Directory (default: cwd)"),
    Arg::boolean("yes", "Skip the confirmation (non-interactive)"),
];
const APPROVAL_ARGS: &[Arg] = &[
    Arg::positional("operation", "request or relay"),
    Arg::positional("id", "Request UUID for relay").optional(),
    Arg::string("cwd", "Checkout for relay (default: cwd)"),
];

/// The `codex` group as the pinned TS declares it, minus the retired `evaluation`, `profile` and
/// `integration` (answered by [`crate::retired`]), under the root that supplies the usage header.
const ROOT: CliCommand = CliCommand {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some(navori_core::VERSION),
    args: &[],
    subs: &[CliCommand {
        name: "codex",
        description: "Codex-specific commands",
        version: None,
        args: &[],
        subs: &[
            CliCommand {
                name: "trust",
                description: "Approve this project's Codex hooks in ~/.codex/config.toml",
                version: None,
                args: TRUST_ARGS,
                subs: &[],
            },
            CliCommand {
                name: "approval",
                description: "Prepare or relay a non-authorizing pending PR request",
                version: None,
                args: APPROVAL_ARGS,
                subs: &[],
            },
        ],
    }],
};

/// The manifest row of a `codex` command. [`crate::run`] answers the group before the manifest, so
/// this is reached only through [`crate::dispatch_or_delegate`] (`update`'s in-process `refresh`),
/// which never selects `codex`; a row selected by mistake stops as unmodeled.
#[must_use]
pub fn run_listed(_call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::Outcome::Unmodeled(crate::cause::CauseId::CodexGroup)
}

fn usage(target: UsageTarget<'_>, color: bool, error: Option<String>) -> ExitCode {
    crate::workspace::usage_output(target, color, error).emit()
}

/// `navori codex …`: every argv of the group is answered here, as citty does: an unknown or
/// missing subcommand prints the group's usage and exits 1, `-h` and `--help` print the usage of
/// the command they follow, undeclared flags are ignored. Nothing under `codex` reaches the TS.
/// The retired subcommands are caught earlier ([`crate::retired`]).
#[must_use]
pub fn answer(args: &[OsString]) -> ExitCode {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let color = !crate::help::citty_no_color();
    match citty_args::run_main(&ROOT, &argv, color) {
        Resolved::Help(target) => usage(target, color, None),
        Resolved::Fail { target, message } => usage(target, color, Some(message)),
        Resolved::Run { cmd, args, .. } if cmd.name == "trust" => {
            // `--no-cwd` makes the flag a boolean; the pin crashes on it with a stack trace.
            let cwd = match args.get("cwd") {
                Some(Value::Str(text)) => PathBuf::from(text),
                Some(Value::Bool(_)) => {
                    eprintln!("navori: --cwd needs a directory");
                    return ExitCode::from(1);
                }
                None => PathBuf::from("."),
            };
            run_codex_trust(args.flag("yes"), &cwd)
        }
        Resolved::Run { args, .. } => {
            let text = |key: &str| match args.get(key) {
                Some(Value::Str(text)) => Some(text.clone()),
                _ => None,
            };
            crate::codex_approval::run(crate::codex_approval::Job {
                operation: text("operation").unwrap_or_default(),
                id: text("id"),
                cwd: text("cwd"),
            })
        }
    }
}

/// One render target (root, or a monorepo workspace) with `codex` enabled.
struct Target {
    label: String,
    cwd: PathBuf,
    config: JsValue,
    ws_subpath: String,
}

impl Target {
    fn config_toml(&self) -> PathBuf {
        self.cwd.join(".codex").join("config.toml")
    }
}

/// `collectTargets`: root plus every enabled workspace whose effective config still has `codex`.
fn collect_targets(cwd: &Path, root: &JsValue) -> Vec<Target> {
    let mut targets = Vec::new();
    if configured_engines(root).iter().any(|e| e == "codex") {
        targets.push(Target {
            label: ".".to_owned(),
            cwd: cwd.to_path_buf(),
            config: root.clone(),
            ws_subpath: String::new(),
        });
    }
    for workspace in enabled_workspaces(root) {
        let config = effective_config_for_workspace(root, &workspace);
        if !configured_engines(&config).iter().any(|e| e == "codex") {
            continue;
        }
        targets.push(Target {
            label: workspace.path.clone(),
            cwd: resolve(cwd, Path::new(&workspace.path)),
            config,
            ws_subpath: workspace.path,
        });
    }
    targets
}

/// Codex keys trust at the git root (worktrees inherit it).
fn git_root(cwd: &Path) -> PathBuf {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if text.is_empty() {
                cwd.to_path_buf()
            } else {
                PathBuf::from(text)
            }
        }
        _ => cwd.to_path_buf(),
    }
}

/// Why a target's hooks cannot be planned.
#[derive(Debug)]
enum HooksError {
    /// An enabled plugin did not load.
    Plugins,
    /// A plugin declares Codex hooks (D6).
    PluginHooks,
}

fn hooks_from(
    config: &JsValue,
    plugins: &[LoadedPlugin],
) -> Result<Vec<ResolvedCodexHook>, HooksError> {
    resolve_codex_hooks(config, plugins).ok_or(HooksError::PluginHooks)
}

fn hooks_for(target: &Target) -> Result<Vec<ResolvedCodexHook>, HooksError> {
    let loaded = load_enabled_plugins(member(Some(&target.config), "plugins"))
        .map_err(|_| HooksError::Plugins)?;
    hooks_from(&target.config, &loaded.loaded)
}

/// The global file as read: its bytes and where a write must land.
struct Snapshot {
    /// The file a write replaces: the symlink's target when `config.toml` is a symlink (D5).
    path: PathBuf,
    bytes: Vec<u8>,
    exists: bool,
    /// The permission bits of the file, when it exists.
    mode: u32,
}

/// Reads the global file. Absent is empty (a write creates it); anything that exists but cannot
/// be read as a regular file is an error, never an empty read.
fn read_snapshot(path: &Path) -> Result<Snapshot, String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Snapshot {
                path: path.to_path_buf(),
                bytes: Vec::new(),
                exists: false,
                mode: 0o600,
            });
        }
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    let real = fs::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "dangling symlink".to_owned()
        } else {
            error.to_string()
        }
    })?;
    let meta = fs::metadata(&real).map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    let bytes = fs::read(&real).map_err(|error| error.to_string())?;
    Ok(Snapshot {
        path: real,
        bytes,
        exists: true,
        mode: meta.permissions().mode() & 0o777,
    })
}

fn same_snapshot(a: &Snapshot, b: &Snapshot) -> bool {
    a.exists == b.exists && a.path == b.path && a.bytes == b.bytes
}

fn abort<T>(clack: &mut Clack, message: &str) -> Result<T, ()> {
    clack.cancel(message);
    Err(())
}

fn flush_live(env: &Env, clack: &mut Clack) {
    if env.live {
        clack.out.stdout = paint(&clack.out.stdout, env.colors);
        prompt::flush(&mut clack.out);
    }
}

/// `runCodexTrust`, step for step. The whole run's output; the code is 1 on every abort.
pub(crate) fn execute(yes: bool, cwd: &Path, env: &Env, ask: &mut dyn Ask) -> Output {
    let mut clack = Clack::default();
    // `Err` means the abort is already in `clack`.
    let _ = trust(yes, cwd, env, ask, &mut clack);
    clack.out
}

#[allow(
    clippy::too_many_lines,
    reason = "one function per `runCodexTrust`, step for step"
)]
fn trust(yes: bool, cwd: &Path, env: &Env, ask: &mut dyn Ask, clack: &mut Clack) -> Result<(), ()> {
    // 1. The config.
    let config_path = cwd.join("navori.config.json");
    if !config_path.exists() {
        return abort(
            clack,
            &CodexTrust::no_config(&config_path.to_string_lossy()),
        );
    }
    let read = fs::read(&config_path)
        .map_err(|_| ())
        .and_then(|bytes| config::read(&bytes).map_err(|_| ()));
    let config = match read {
        Ok(config) => config,
        Err(()) => {
            let tx = CodexTrust(Lang::resolve(None));
            return abort(clack, &tx.config_invalid(&config_path.to_string_lossy()));
        }
    };
    for warning in &config.warnings {
        clack.out.stderr.push_str(warning);
        clack.out.stderr.push('\n');
    }
    let tx = CodexTrust(config.lang());

    // 2. Targets.
    let targets = collect_targets(cwd, &config.data);
    if targets.is_empty() {
        return abort(clack, tx.no_codex_engine());
    }

    // 3. Codex home.
    let git_root = git_root(cwd);
    let git_root_text = git_root.to_string_lossy().into_owned();
    let home_config = match env.codex_home_dir() {
        Ok(dir) => dir.join("config.toml"),
        Err(message) => return abort(clack, &message),
    };

    // 4. Every project file must hold what navori renders; nothing is shown before.
    let mut hooks = Vec::with_capacity(targets.len());
    for target in &targets {
        let planned = match hooks_for(target) {
            Ok(planned) => planned,
            Err(HooksError::Plugins) => return abort(clack, tx.plugins_failed()),
            Err(HooksError::PluginHooks) => return abort(clack, tx.plugin_hooks()),
        };
        let path = target.config_toml();
        if !project_codex_hooks_match(&path, &planned, &target.ws_subpath) {
            return abort(clack, &CodexTrust::hooks_differ(&path.to_string_lossy()));
        }
        hooks.push(planned);
    }

    // 5. Snapshot, then the state read from the same bytes (read twice; they must agree).
    let unreadable = |clack: &mut Clack, reason: &str| {
        abort(
            clack,
            &tx.config_unreadable(&home_config.to_string_lossy(), reason),
        )
    };
    let shown = match read_snapshot(&home_config) {
        Ok(shown) => shown,
        Err(reason) => return unreadable(clack, &reason),
    };
    let mut states: Vec<CodexTrustState> = Vec::with_capacity(targets.len());
    for (target, planned) in targets.iter().zip(&hooks) {
        let state = read_codex_trust_state(
            &git_root_text,
            &target.config_toml().to_string_lossy(),
            planned,
            &shown.path,
            &target.ws_subpath,
        );
        match state {
            Some(state) => states.push(state),
            None => return abort(clack, tx.state_unreadable()),
        }
    }
    match read_snapshot(&home_config) {
        Ok(again) if same_snapshot(&shown, &again) => {}
        Ok(_) => return abort(clack, tx.changed_meanwhile()),
        Err(reason) => return unreadable(clack, &reason),
    }

    clack.intro(&brand(env.colors, "codex trust"));
    let dim = |text: &str| sgr(env.colors, "2", "22", text);
    let mut rows: Vec<String> = Vec::new();
    let (mut approved, mut total) = (0_usize, 0_usize);
    for (target, state) in targets.iter().zip(&states) {
        let untrusted_note = if state.project_trusted {
            String::new()
        } else {
            dim(" (project not trusted)")
        };
        rows.push(format!("  {}{untrusted_note}", dim(&target.label)));
        for hook in &state.hooks {
            total += 1;
            let marker = if hook.status == TrustStatus::Trusted {
                approved += 1;
                sgr(env.colors, "32", "39", "\u{2713}")
            } else {
                sgr(env.colors, "33", "39", "\u{21e1}")
            };
            let matcher = hook
                .matcher
                .as_deref()
                .filter(|m| !m.is_empty())
                .map_or_else(String::new, |m| format!(" ({m})"));
            rows.push(format!(
                "    {marker} {}{matcher} \u{2014} {} [{}]",
                hook.event,
                hook.script,
                hook.status.as_str()
            ));
        }
    }
    clack.note_wrapped(
        &rows.join("\n"),
        &tx.table_title(&git_root_text),
        env.columns,
    );
    clack.log(Symbol::Info, &tx.already_approved(approved, total));

    // 6. Nothing to do.
    if states.iter().all(|state| {
        state.project_trusted && state.hooks.iter().all(|h| h.status == TrustStatus::Trusted)
    }) {
        clack.outro(tx.nothing_to_do());
        return Ok(());
    }

    // 7. The question (default NO).
    if !yes {
        if !env.stdin_tty || !env.stdout_tty {
            return abort(clack, tx.non_interactive());
        }
        flush_live(env, clack);
        match ask.confirm(tx.confirm_prompt(), false) {
            Ok(Answer::Picked(true)) => {}
            Ok(Answer::Picked(false) | Answer::Cancelled) => {
                return abort(clack, tx.aborted());
            }
            Err(PromptError::NotInteractive) => return abort(clack, tx.non_interactive()),
            Err(PromptError::Io(error)) => {
                clack.out.stderr = prompt::failed_message(&error);
                clack.out.code = 1;
                return Err(());
            }
        }
    }

    // 8. Re-read; the snapshot and every project's hooks must be as they were.
    match read_snapshot(&home_config) {
        Ok(current) if same_snapshot(&shown, &current) => {}
        Ok(_) => return abort(clack, tx.changed_meanwhile()),
        Err(reason) => return unreadable(clack, &reason),
    }
    for target in &targets {
        let path = target.config_toml();
        let still = hooks_for(target)
            .is_ok_and(|planned| project_codex_hooks_match(&path, &planned, &target.ws_subpath));
        if !still {
            return abort(clack, &CodexTrust::hooks_changed(&path.to_string_lossy()));
        }
    }

    // 9. Edit, verified.
    let edit_targets: Vec<TrustTarget<'_>> = states
        .iter()
        .map(|state| TrustTarget {
            project_root: &git_root_text,
            state,
        })
        .collect();
    let text = match plan_trust_edit(&shown.bytes, &edit_targets) {
        Ok(plan) if plan.changed => plan.text,
        _ => return abort(clack, tx.invalid_result()),
    };

    // 10. Backup, before the write; if it fails nothing is written.
    let root = match &env.backup_root {
        Ok(root) => root.clone(),
        Err(reason) => return abort(clack, &tx.backup_failed(reason)),
    };
    let stamp = timestamp(&local_now(), 0);
    let stamp = stamp.strip_suffix("-p0").unwrap_or(&stamp);
    let backup_path = root.join(format!("codex-config-{stamp}.toml"));
    if let Err(error) = back_up(&root, &backup_path, &shown) {
        return abort(clack, &tx.backup_failed(&error.to_string()));
    }

    // 11. Write.
    match write_through(&shown, &text, &env.before_rename) {
        Ok(()) => {}
        Err(WriteError::Changed) => return abort(clack, tx.changed_meanwhile()),
        Err(WriteError::Failed(reason)) => return abort(clack, &tx.write_failed(&reason)),
    }
    clack.log(Symbol::Success, &tx.written(&backup_path.to_string_lossy()));

    // 12. Probe: never changes the exit code.
    flush_live(env, clack);
    let verified = probe(env.path_var.as_deref(), cwd, env.probe_timeout);
    match verified {
        None => clack.log(Symbol::Info, tx.verification_skipped()),
        Some(entries) => {
            let ours: Vec<&str> = states
                .iter()
                .flat_map(|state| state.hooks.iter().map(|h| h.key.as_str()))
                .collect();
            let still = entries
                .iter()
                .filter(|e| !e.trusted && ours.contains(&e.key.as_str()))
                .count();
            if still > 0 {
                clack.log(Symbol::Warn, &tx.verification_found_untrusted(still));
            } else {
                clack.log(Symbol::Success, tx.verification_ok());
            }
        }
    }
    clack.outro(tx.done());
    Ok(())
}

/// Copies the file about to be replaced to `backup_path` (kept mode, never over another file).
/// Nothing is copied when the file did not exist; the path is reported all the same.
fn back_up(root: &Path, backup_path: &Path, shown: &Snapshot) -> std::io::Result<()> {
    fs_write::create_dir_all(root)?;
    if !shown.exists {
        return Ok(());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(shown.mode)
        .open_write(backup_path)?;
    let result = file
        .write_all(&shown.bytes)
        .and_then(|()| {
            fs_write::set_permissions(backup_path, fs::Permissions::from_mode(shown.mode))
        })
        .and_then(|()| file.sync_all());
    if result.is_err() {
        let _ = fs_write::remove_file(backup_path);
    }
    result
}

/// Why the write did not happen.
enum WriteError {
    /// The file changed after the question.
    Changed,
    /// A filesystem step failed; nothing was replaced.
    Failed(String),
}

/// Temp sibling (`create_new`), synced, compared one last time, renamed over the file; the temp
/// is removed on any failure. The mode is the file's own, or `0600` for a new one.
fn write_through(shown: &Snapshot, text: &str, before_rename: &dyn Fn()) -> Result<(), WriteError> {
    let failed = |error: std::io::Error| WriteError::Failed(error.to_string());
    let parent = shown
        .path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| WriteError::Failed("no parent directory".to_owned()))?;
    fs_write::create_dir_all(parent).map_err(failed)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut name = shown.path.as_os_str().to_owned();
    name.push(format!(".tmp-{}-{millis}", std::process::id()));
    let tmp = PathBuf::from(name);
    let staged = (|| -> Result<(), WriteError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(shown.mode)
            .open_write(&tmp)
            .map_err(failed)?;
        file.write_all(text.as_bytes()).map_err(failed)?;
        fs_write::set_permissions(&tmp, fs::Permissions::from_mode(shown.mode)).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        drop(file);
        before_rename();
        match read_snapshot(&shown.path) {
            Ok(now) if same_snapshot(shown, &now) => {}
            Ok(_) => return Err(WriteError::Changed),
            Err(reason) => return Err(WriteError::Failed(reason)),
        }
        fs_write::rename(&tmp, &shown.path).map_err(failed)
    })();
    if staged.is_err() {
        let _ = fs_write::remove_file(&tmp);
        return staged;
    }
    // Best effort: make the rename durable.
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// One hook Codex's `hooks/list` reports back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifyEntry {
    pub(crate) key: String,
    pub(crate) trusted: bool,
}

/// `extractVerifyEntries`: any object with a string `key`, at any depth.
fn extract_entries(value: &serde_json::Value, out: &mut Vec<VerifyEntry>) {
    match value {
        serde_json::Value::Array(items) => items.iter().for_each(|item| extract_entries(item, out)),
        serde_json::Value::Object(object) => {
            if let Some(serde_json::Value::String(key)) = object.get("key") {
                out.push(VerifyEntry {
                    key: key.clone(),
                    trusted: object.get("status").and_then(serde_json::Value::as_str)
                        == Some("Trusted")
                        || object.get("trusted") == Some(&serde_json::Value::Bool(true)),
                });
            }
            object.values().for_each(|v| extract_entries(v, out));
        }
        _ => {}
    }
}

/// `hasBinary("codex")` over `path_var`: the first executable regular file named `codex`.
fn find_codex(path_var: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path_var?)
        .map(|dir| dir.join("codex"))
        .find(|candidate| {
            fs::metadata(candidate)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// The best-effort JSON-RPC probe: `codex app-server`, `initialize`, `initialized`, `hooks/list`.
/// `None` when the binary is missing, it fails, answers nothing usable or takes longer than
/// `timeout`; the child is always killed and reaped. Never panics, never blocks past `timeout`.
pub(crate) fn probe(
    path_var: Option<&OsStr>,
    cwd: &Path,
    timeout: Duration,
) -> Option<Vec<VerifyEntry>> {
    let binary = find_codex(path_var)?;
    let mut child = Command::new(binary)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let result = (|| {
        let stdout = child.stdout.take()?;
        let mut stdin = child.stdin.take()?;
        let (sender, receiver) = mpsc::channel::<Vec<u8>>();
        // Detached on purpose: a grandchild holding the pipe must not hold this run.
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout.take(PROBE_READ_LIMIT));
            loop {
                let mut line = Vec::new();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if sender.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let messages = [
            serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
            serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
            serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "hooks/list", "params": {"cwds": [cwd.to_string_lossy()]}}),
        ];
        for message in &messages {
            if writeln!(stdin, "{message}").is_err() {
                break;
            }
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = receiver.recv_timeout(left).ok()?;
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line) else {
                continue;
            };
            if message.get("id").and_then(serde_json::Value::as_f64) == Some(2.0) {
                let mut entries = Vec::new();
                if let Some(result) = message.get("result") {
                    extract_entries(result, &mut entries);
                }
                return Some(entries);
            }
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests;
