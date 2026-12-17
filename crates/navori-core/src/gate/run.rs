//! Port of `lib/gate/run.ts`: the shell-free chain runner shared by both entry points; the
//! `gate foreign` side (#1097: the private per-run log and its retention, and the order in which
//! the destination repo is trusted: registry, then config, then `nativeHooks`, then
//! `isSafeGateChain`); and `runGate` for `gate fast|full` (spec 0070: refusals, cached green,
//! the log under `.navori/state/gate`, and the record of the green).
//!
//! Signals: like the TS runner, SIGINT and SIGTERM sent to navori are caught for the length of the
//! chain, forwarded to the running step's own process group (each step leads one, as `detached`
//! does), and end the chain: `128 + n` with the note `killed by <NAME>`. A step that dies of a
//! signal on its own is reported the same way (129 for any signal other than SIGINT/SIGTERM).
//! The last signal received wins, as in the TS. Outside a chain the TS has no handler left and
//! the default disposition kills navori; the signal thread emulates that default
//! (`emulate_default_handler`). Only `signal-hook`'s safe API is used (no `unsafe`).

use crate::fs_write::OpenWrite as _;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, Once, PoisonError};
use std::time::SystemTime;

use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::atomic::random_bytes;
use crate::config;
use crate::content_identity;
use crate::gate::cache::{
    self, Commands, Context, GATE_DIR, Key, Lookup, ensure_state_dir, lookup_satisfying,
    pass_sentinel, record_green, toolchain,
};
use crate::gate::summary::{render_verdict, sentinel_line};
use crate::heavy_lock::{self, Acquired};
use crate::integrity::is_js_whitespace;
use crate::js_json::JsValue;
use crate::lockfile::LockOptions;
use crate::posix::{js_trim, resolve};
use crate::process::{Env, ProcessRunner};
use crate::state_files::{self, Refusal};
use crate::state_root::{checkout_root, contained_dir};
use crate::workspace::registry::{self, Stop};

/// Exit code of a `navori gate foreign` refusal; the caller pairs it with the first output line.
pub const FOREIGN_REFUSED_EXIT: i32 = 64;
/// Prefix of the private per-run log directories; pruned to [`FOREIGN_LOG_KEEP`].
pub const FOREIGN_LOG_PREFIX: &str = "navori-gate-foreign-";
/// How many log directories survive a prune.
pub const FOREIGN_LOG_KEEP: usize = 20;
const KIND: &str = "foreign";

/// The current instant, for [`prepare_foreign`]'s log name.
#[must_use]
pub fn now() -> jiff::Timestamp {
    jiff::Timestamp::now()
}

/// `timestamp(now)`: `toISOString()` without `-`, `:` and `.` (`20260102T030405678Z`).
#[must_use]
pub fn timestamp(now: jiff::Timestamp) -> String {
    now.strftime("%Y%m%dT%H%M%S%3fZ").to_string()
}

/// The operator that joins a chain step to the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainOp {
    /// `;` (also the first step).
    Seq,
    /// `&&`.
    And,
    /// `||`.
    Or,
}

/// One step of a parsed chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainStep {
    /// Operator before this step.
    pub op: ChainOp,
    /// The step's text, trimmed.
    pub text: String,
}

fn trim_js_start(text: &str) -> &str {
    text.trim_start_matches(is_js_whitespace)
}

/// `parseChain`: splits a validated gate on `&&`, `||` and `;`, keeping the operator before each
/// step. Whitespace around an operator belongs to the operator.
#[must_use]
pub fn parse_chain(gate: &str) -> Vec<ChainStep> {
    let gate = js_trim(gate);
    let mut steps = Vec::new();
    let mut op = ChainOp::Seq;
    let mut rest = gate;
    loop {
        let found = rest.char_indices().find_map(|(index, ch)| match ch {
            ';' => Some((index, 1, ChainOp::Seq)),
            '&' if rest[index..].starts_with("&&") => Some((index, 2, ChainOp::And)),
            '|' if rest[index..].starts_with("||") => Some((index, 2, ChainOp::Or)),
            _ => None,
        });
        match found {
            Some((index, len, next)) => {
                steps.push(ChainStep {
                    op,
                    text: js_trim(&rest[..index]).to_owned(),
                });
                op = next;
                rest = trim_js_start(&rest[index + len..]);
            }
            None => {
                steps.push(ChainStep {
                    op,
                    text: js_trim(rest).to_owned(),
                });
                return steps;
            }
        }
    }
}

/// Node's `signo_string` for the platform's signal numbers: the name, or `None` without one.
fn signal_name(number: i32) -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    const TABLE: &[(i32, &str)] = &[
        (1, "SIGHUP"),
        (2, "SIGINT"),
        (3, "SIGQUIT"),
        (4, "SIGILL"),
        (5, "SIGTRAP"),
        (6, "SIGABRT"),
        (7, "SIGBUS"),
        (8, "SIGFPE"),
        (9, "SIGKILL"),
        (10, "SIGUSR1"),
        (11, "SIGSEGV"),
        (12, "SIGUSR2"),
        (13, "SIGPIPE"),
        (14, "SIGALRM"),
        (15, "SIGTERM"),
        (16, "SIGSTKFLT"),
        (17, "SIGCHLD"),
        (18, "SIGCONT"),
        (19, "SIGSTOP"),
        (20, "SIGTSTP"),
        (21, "SIGTTIN"),
        (22, "SIGTTOU"),
        (23, "SIGURG"),
        (24, "SIGXCPU"),
        (25, "SIGXFSZ"),
        (26, "SIGVTALRM"),
        (27, "SIGPROF"),
        (28, "SIGWINCH"),
        (29, "SIGIO"),
        (30, "SIGPWR"),
        (31, "SIGSYS"),
    ];
    #[cfg(target_os = "macos")]
    const TABLE: &[(i32, &str)] = &[
        (1, "SIGHUP"),
        (2, "SIGINT"),
        (3, "SIGQUIT"),
        (4, "SIGILL"),
        (5, "SIGTRAP"),
        (6, "SIGABRT"),
        (8, "SIGFPE"),
        (9, "SIGKILL"),
        (10, "SIGBUS"),
        (11, "SIGSEGV"),
        (12, "SIGSYS"),
        (13, "SIGPIPE"),
        (14, "SIGALRM"),
        (15, "SIGTERM"),
        (16, "SIGURG"),
        (17, "SIGSTOP"),
        (18, "SIGTSTP"),
        (19, "SIGCONT"),
        (20, "SIGCHLD"),
        (21, "SIGTTIN"),
        (22, "SIGTTOU"),
        (23, "SIGIO"),
        (24, "SIGXCPU"),
        (25, "SIGXFSZ"),
        (26, "SIGVTALRM"),
        (27, "SIGPROF"),
        (28, "SIGWINCH"),
        (29, "SIGINFO"),
        (30, "SIGUSR1"),
        (31, "SIGUSR2"),
    ];
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    const TABLE: &[(i32, &str)] = &[];
    TABLE
        .iter()
        .find(|(value, _)| *value == number)
        .map(|(_, name)| *name)
}

/// What [`run_chain`] saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainResult {
    /// Status of the last step that ran (1 for a step ended by a signal).
    pub code: i32,
    /// The signal that ended a step: its Node name, `""` when Node has no name for the number.
    /// Known divergence (DV8): Node reports a step ended by an unnamed signal (Linux realtime
    /// 34-64) as `close(0, null)`, so the TS takes it as success; here it stays a signal and
    /// exits 129 (fail-closed).
    pub signal: Option<&'static str>,
}

impl ChainResult {
    /// Exit code navori reports: `128 + n` for SIGINT (2) and SIGTERM (15), 129 for any other
    /// named signal (the TS `SIGNAL_NUMBER[sig] ?? 1`) and for an unnamed one (DV8: the TS
    /// sees status 0 there), else the last status.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        match self.signal {
            Some("SIGINT") => 130,
            Some("SIGTERM") => 143,
            Some(_) => 129,
            None => self.code,
        }
    }
}

/// What the signal thread and the chain loop share: the running step's group leader, the last
/// signal navori received, and how many chains are running. One lock makes forwarding exact:
/// whichever side sees both the pid and the signal forwards it.
struct Relay {
    pid: Option<u32>,
    received: Option<i32>,
    chains: usize,
}

/// One per process. The TS adds and removes its handlers per chain; here the handler stays
/// registered and `chains == 0` stands for "no handler", the default disposition.
static RELAY: Mutex<Relay> = Mutex::new(Relay {
    pid: None,
    received: None,
    chains: 0,
});
static SIGNAL_THREAD: Once = Once::new();

fn relay_state() -> MutexGuard<'static, Relay> {
    RELAY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `number` to the process group led by `pid` (`process.kill(-pid, signal)`), best effort.
/// std has no safe `kill(2)`, so the shell builtin does it.
fn kill_group(pid: u32, number: i32) {
    let _ = Command::new("/bin/sh")
        .args(["-c", "kill -s \"$0\" -- \"-$1\" 2>/dev/null"])
        .arg(number.to_string())
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Catches SIGINT and SIGTERM while alive, that is, while a chain runs.
struct SignalRelay;

impl SignalRelay {
    fn install() -> Self {
        SIGNAL_THREAD.call_once(|| {
            let Ok(mut signals) = Signals::new([SIGINT, SIGTERM]) else {
                return;
            };
            std::thread::spawn(move || {
                for number in signals.forever() {
                    let mut relay = relay_state();
                    if relay.chains == 0 {
                        // No chain: the TS has removed its handlers, so the default kills navori.
                        drop(relay);
                        let _ = signal_hook::low_level::emulate_default_handler(number);
                        continue;
                    }
                    // `received = signal`: the last one wins.
                    relay.received = Some(number);
                    if let Some(pid) = relay.pid {
                        kill_group(pid, number);
                    }
                }
            });
        });
        let mut relay = relay_state();
        if relay.chains == 0 {
            relay.pid = None;
            relay.received = None;
        }
        relay.chains += 1;
        Self
    }

    fn received(&self) -> Option<i32> {
        relay_state().received
    }

    /// Registers the running step; forwards a signal that arrived before it was known.
    fn running(&self, pid: Option<u32>) {
        let mut relay = relay_state();
        relay.pid = pid;
        if let (Some(pid), Some(number)) = (pid, relay.received) {
            kill_group(pid, number);
        }
    }
}

impl Drop for SignalRelay {
    fn drop(&mut self) {
        let mut relay = relay_state();
        relay.chains = relay.chains.saturating_sub(1);
    }
}

/// Runs the validated chain without a shell; the steps' stdout and stderr go to `log` (one shared
/// offset) and they see exactly `env`. `cd` is emulated in process. A missing binary is 127.
pub fn run_chain(gate: &str, repo_cwd: &str, log: &File, env: &Env) -> ChainResult {
    let relay = SignalRelay::install();
    let mut cwd = repo_cwd.to_owned();
    let mut status = 0;
    let mut signal = None;
    for ChainStep { op, text } in parse_chain(gate) {
        if signal.is_some() || relay.received().is_some() {
            break;
        }
        if (op == ChainOp::And && status != 0) || (op == ChainOp::Or && status == 0) {
            continue;
        }
        let mut words = text.split(is_js_whitespace).filter(|word| !word.is_empty());
        let head = words.next().unwrap_or("");
        if head == "cd" {
            let dir = words.next().unwrap_or("");
            let target = resolve(&cwd, dir);
            if fs::metadata(&target).is_ok_and(|meta| meta.is_dir()) {
                cwd = target;
                status = 0;
            } else {
                // Same `File` as the steps: one offset, so the note lands in order.
                let _ = (&*log)
                    .write_all(format!("[navori gate] cd: {dir}: no such directory\n").as_bytes());
                status = 1;
            }
            continue;
        }
        let (code, received) = spawn_step(head, words, &cwd, log, env, &relay);
        status = code;
        signal = received;
    }
    // `received ??= signal`: the signal navori got wins over the one that ended a step.
    let signal = match relay.received() {
        Some(SIGINT) => Some("SIGINT"),
        Some(SIGTERM) => Some("SIGTERM"),
        _ => signal,
    };
    ChainResult {
        code: status,
        signal,
    }
}

fn spawn_step<'a>(
    program: &str,
    args: impl Iterator<Item = &'a str>,
    cwd: &str,
    log: &File,
    env: &Env,
    relay: &SignalRelay,
) -> (i32, Option<&'static str>) {
    let (Ok(out), Ok(err)) = (log.try_clone(), log.try_clone()) else {
        return (127, None);
    };
    // Its own process group, like `detached: true`: the relay reaches grandchildren too.
    let spawned = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(err))
        .process_group(0)
        .spawn();
    let Ok(mut child) = spawned else {
        return (127, None);
    };
    relay.running(Some(child.id()));
    let waited = child.wait();
    relay.running(None);
    let Ok(status) = waited else {
        return (127, None);
    };
    match status.signal() {
        Some(number) => (1, Some(signal_name(number).unwrap_or(""))),
        None => (status.code().unwrap_or(1), None),
    }
}

/// `os.tmpdir()` on POSIX: `TMPDIR`, else `TMP`, else `TEMP` (empty counts as unset), else
/// `/tmp`; one trailing `/` is dropped when the path is longer than one character.
#[must_use]
pub fn tmpdir(env: &Env) -> PathBuf {
    let var = |name: &str| {
        env.iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty())
    };
    let mut bytes = var("TMPDIR")
        .or_else(|| var("TMP"))
        .or_else(|| var("TEMP"))
        .unwrap_or_else(|| OsString::from("/tmp"))
        .into_vec();
    if bytes.len() > 1 && bytes.last() == Some(&b'/') {
        bytes.pop();
    }
    PathBuf::from(OsString::from_vec(bytes))
}

/// A freshly created private log: its directory, path and the open file.
#[derive(Debug)]
pub struct PrivateLog {
    /// `<base>/navori-gate-foreign-XXXXXX`, mode 0700.
    pub dir: PathBuf,
    /// `<dir>/fast-<timestamp>.log`, mode 0600.
    pub path: PathBuf,
    /// The log, open for writing.
    pub file: File,
}

const ALPHABET: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// `mkdtemp(base/navori-gate-foreign-)` (mode 0700, six `[A-Za-z0-9]`) plus `fast-<ts>.log`
/// created with `O_EXCL` and mode 0600.
///
/// # Errors
/// Any filesystem or randomness failure; the directory is removed best-effort.
pub fn private_log(base: &Path, now: jiff::Timestamp) -> io::Result<PrivateLog> {
    let mut attempts = 0;
    let dir = loop {
        let random = random_bytes::<6>()?;
        let suffix: String = random
            .iter()
            .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
            .collect();
        let dir = base.join(format!("{FOREIGN_LOG_PREFIX}{suffix}"));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => break dir,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempts < 100 => {
                attempts += 1;
            }
            Err(error) => return Err(error),
        }
    };
    let path = dir.join(format!("fast-{}.log", timestamp(now)));
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open_write(&path)
    {
        Ok(file) => Ok(PrivateLog { dir, path, file }),
        Err(error) => {
            let _ = crate::fs_write::remove_dir(&dir);
            Err(error)
        }
    }
}

/// `pruneForeignLogs`: keeps the newest `keep` own-prefix directories under `base` that belong to
/// `own_uid` (never `skip`, the run's own directory); symlinks are not followed. Best effort.
pub fn prune_foreign_logs(base: &Path, keep: usize, own_uid: u32, skip: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    let mut dirs: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .as_bytes()
                .starts_with(FOREIGN_LOG_PREFIX.as_bytes())
        })
        .filter(|entry| entry.path() != skip)
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            (meta.is_dir() && meta.uid() == own_uid)
                .then(|| meta.modified().ok().map(|mtime| (mtime, entry.path())))
                .flatten()
        })
        .collect();
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.0));
    for (_, path) in dirs.into_iter().skip(keep) {
        let _ = crate::fs_write::remove_dir_all(path);
    }
}

/// What [`prepare_foreign`] decided, before any byte was printed.
#[derive(Debug)]
pub enum Prepared {
    /// Hand the argv to the TS.
    Delegate(&'static str),
    /// Refuse: print `warnings` (stderr), then `message` (stderr), exit [`FOREIGN_REFUSED_EXIT`].
    Refuse {
        /// Lines `readConfig` wrote to stderr first.
        warnings: Vec<String>,
        /// `navori gate foreign: refused — <reason>`.
        message: String,
    },
    /// Run the chain.
    Ready {
        /// Lines `readConfig` writes to stderr first.
        warnings: Vec<String>,
        /// `qualityGate.fast`.
        gate: String,
        /// Canonical toplevel of the destination.
        top: String,
        /// The private log, with old ones already pruned.
        log: PrivateLog,
    },
}

fn refuse(warnings: Vec<String>, reason: &str) -> Prepared {
    Prepared::Refuse {
        warnings,
        message: format!("navori gate {KIND}: refused — {reason}"),
    }
}

fn delegate(stop: Stop) -> Prepared {
    match stop {
        Stop::Delegate(reason) => Prepared::Delegate(reason),
        Stop::Throw => Prepared::Delegate("the registry cannot be read"),
    }
}

/// The decision half of `runForeignGate`. In the TS order: toplevel, registry (BEFORE the
/// destination's config is parsed), config, `fast` set, `nativeHooks`, `isSafeGateChain`; only
/// then the private log. It prints nothing and `env` reaches git and the steps whole.
pub fn prepare_foreign(
    env: &Env,
    process_cwd: &str,
    cwd_arg: &str,
    now: jiff::Timestamp,
    runner: &dyn ProcessRunner,
) -> Prepared {
    let cwd = resolve(process_cwd, cwd_arg);
    let not_a_checkout = || {
        refuse(
            Vec::new(),
            &format!("--cwd is not a Git checkout: {cwd_arg}"),
        )
    };
    let out = match registry::git_out(
        runner,
        Path::new(&cwd),
        &["rev-parse", "--show-toplevel"],
        env,
    ) {
        Ok(Some(out)) => out,
        Ok(None) => return not_a_checkout(),
        Err(stop) => return delegate(stop),
    };
    let out = js_trim(&out);
    if out.is_empty() {
        return not_a_checkout();
    }
    let Ok(real) = fs::canonicalize(out) else {
        return not_a_checkout();
    };
    let Ok(top) = real.into_os_string().into_string() else {
        return Prepared::Delegate("real path is not UTF-8");
    };
    match registry::is_registered_checkout(env, process_cwd, &top, runner) {
        Ok(true) => {}
        Ok(false) => {
            return refuse(
                Vec::new(),
                &format!(
                    "{top} is not registered in any navori workspace; run 'navori workspace link <workspace> --cwd {top}' to opt in"
                ),
            );
        }
        Err(stop) => return delegate(stop),
    }
    let config_path = format!("{top}/navori.config.json");
    let bytes = match fs::read(&config_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let why = if error.kind() == io::ErrorKind::NotFound {
                Some(format!(
                    "ENOENT: no such file or directory, open '{config_path}'"
                ))
            } else {
                node_read_error(&error, &config_path)
            };
            return match why {
                Some(why) => refuse(
                    Vec::new(),
                    &format!("cannot read navori.config.json (Cannot read {config_path}: {why})"),
                ),
                None => Prepared::Delegate("navori.config.json cannot be read"),
            };
        }
    };
    // Node decodes invalid UTF-8 with U+FFFD, as `from_utf8_lossy` does.
    let decoded = String::from_utf8_lossy(&bytes);
    let Ok(config) = config::read(decoded.as_bytes()) else {
        return Prepared::Delegate("navori.config.json is outside what Rust reads");
    };
    let warnings = config.warnings;
    let quality = match &config.data {
        JsValue::Object(root) => match root.get("qualityGate") {
            Some(JsValue::Object(quality)) => Some(quality),
            _ => None,
        },
        _ => None,
    };
    let gate = match quality.and_then(|quality| quality.get("fast")) {
        Some(JsValue::String(text)) => match text.to_rust() {
            Some(text) => text,
            None => return Prepared::Delegate("qualityGate.fast is not UTF-8"),
        },
        _ => String::new(),
    };
    if js_trim(&gate).is_empty() {
        return refuse(
            warnings,
            "qualityGate.fast is not set in navori.config.json",
        );
    }
    if quality.and_then(|quality| quality.get("nativeHooks")) == Some(&JsValue::Bool(true)) {
        return refuse(
            warnings,
            "qualityGate.nativeHooks is true; the destination's native pre-commit runs its gate",
        );
    }
    if !config::is_safe_gate_chain(&gate) {
        return refuse(
            warnings,
            &format!(
                "qualityGate.fast is not a plain command chain; run it by hand in the destination: {}",
                js_trim(&gate)
            ),
        );
    }
    let base = tmpdir(env);
    let Ok(log) = private_log(&base, now) else {
        return Prepared::Delegate("the private log cannot be created");
    };
    if let Ok(meta) = fs::metadata(&log.dir) {
        prune_foreign_logs(&base, FOREIGN_LOG_KEEP, meta.uid(), &log.dir);
    }
    Prepared::Ready {
        warnings,
        gate,
        top,
        log,
    }
}

/// The verdict of a foreign run: `stdout` (without the final newline) and the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Exit code navori ends with.
    pub exit_code: i32,
    /// stdout, starting with the sentinel line.
    pub stdout: String,
}

/// The run half of `runForeignGate`: the chain in `top`, then the verdict. A step ended by a
/// signal appends `killed by <NAME>` to the log and to stdout. An unreadable log renders empty.
pub fn run_foreign(gate: &str, top: &str, log: PrivateLog, env: &Env) -> Verdict {
    let result = run_chain(gate, top, &log.file, env);
    let shown = log.path.to_string_lossy().into_owned();
    if let Some(name) = result.signal {
        let exit_code = result.exit_code();
        let note = format!("killed by {name}");
        let _ = (&log.file).write_all(format!("\n[navori gate] {note}\n").as_bytes());
        return Verdict {
            exit_code,
            stdout: format!("{}\n{note}", sentinel_line(KIND, exit_code, &shown)),
        };
    }
    let text = fs::read(&log.path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    Verdict {
        exit_code: result.code,
        stdout: render_verdict(KIND, result.code, &shown, &text),
    }
}

/// Which cached gate runs (`GateKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateKind {
    /// `qualityGate.fast`.
    Fast,
    /// `qualityGate.full`.
    Full,
}

impl GateKind {
    /// The kind as the config, the log name and the record spell it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Full => "full",
        }
    }
}

/// What [`run_gate`] needs.
#[derive(Debug, Clone, Copy)]
pub struct GateRun<'a> {
    /// `fast` or `full`.
    pub kind: GateKind,
    /// `--force`: skip the cache lookup (the green is still recorded).
    pub force: bool,
    /// `--cwd`.
    pub cwd: &'a Path,
    /// Directory of the process; `bun`/`node --version` run there.
    pub process_cwd: &'a Path,
    /// Environment of every child, git and the steps included.
    pub env: &'a Env,
    /// `options.now` of the TS in Unix milliseconds; `None` reads the clock where the TS does.
    pub now_millis: Option<i64>,
    /// Wait budget and stale threshold of the record's lock.
    pub lock: LockOptions,
}

impl GateRun<'_> {
    /// `options.now ?? new Date()`: read where the TS reads it (log name, then record).
    fn instant(&self) -> jiff::Timestamp {
        self.now_millis
            .and_then(|millis| jiff::Timestamp::from_millisecond(millis).ok())
            .unwrap_or_else(now)
    }
}

/// A finished `runGate`: what the command prints and its exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateDone {
    /// Lines `readConfig` writes to stderr first.
    pub warnings: Vec<String>,
    /// Exit code navori ends with.
    pub exit_code: i32,
    /// stdout without the final newline; empty prints nothing.
    pub stdout: String,
    /// stderr without the final newline; empty prints nothing.
    pub stderr: String,
    /// The recorded green that answered instead of a run (spec 0075), `None` for a real run.
    pub cached: Option<Box<cache::Hit>>,
}

/// Answer of [`run_gate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateOutcome {
    /// Hand the invocation to the TS: nothing was run and no state besides directories changed.
    Delegate(&'static str),
    /// The gate ran, hit the cache or refused.
    Done(GateDone),
}

fn done(warnings: Vec<String>, exit_code: i32, stdout: String) -> GateOutcome {
    GateOutcome::Done(GateDone {
        warnings,
        exit_code,
        stdout,
        stderr: String::new(),
        cached: None,
    })
}

/// A throw the TS leaves uncaught: its stack trace is the TS's, so only the exit code (1) and
/// the empty stdout are the contract; stderr carries the cause.
fn crash(warnings: Vec<String>, message: &str) -> GateOutcome {
    GateOutcome::Done(GateDone {
        warnings,
        exit_code: 1,
        stdout: String::new(),
        stderr: format!("navori-rust: {message}"),
        cached: None,
    })
}

/// What the TS says when `resolveStateRoot` throws for `req`, or a delegation when Rust does not
/// model that throw.
fn state_root_refusal(req: &GateRun<'_>, fallback: &'static str) -> GateOutcome {
    let (Some(cwd), Some(process_cwd)) = (req.cwd.to_str(), req.process_cwd.to_str()) else {
        return GateOutcome::Delegate(fallback);
    };
    match state_files::resolve_state_root(cwd, process_cwd, "gate", Some(GATE_DIR)) {
        Err(Refusal::Message(message)) => crash(Vec::new(), &message),
        _ => GateOutcome::Delegate(fallback),
    }
}

/// The text Node puts after `Cannot read <path>: ` for the read errors Rust models.
pub(crate) fn node_read_error(error: &io::Error, path: &str) -> Option<String> {
    match error.raw_os_error()? {
        13 => Some(format!("EACCES: permission denied, open '{path}'")),
        21 => Some("EISDIR: illegal operation on a directory, read".to_owned()),
        _ => None,
    }
}

fn refuse_gate(warnings: Vec<String>, kind: GateKind, reason: &str) -> GateOutcome {
    GateOutcome::Done(GateDone {
        warnings,
        exit_code: 2,
        stdout: String::new(),
        stderr: format!("navori gate {}: refused — {reason}", kind.name()),
        cached: None,
    })
}

/// `qualityGate.<kind>` of the parsed config; `Err` for a string Rust would re-encode.
fn quality_command(data: &JsValue, kind: &str) -> Result<Option<String>, ()> {
    let JsValue::Object(root) = data else {
        return Ok(None);
    };
    let Some(JsValue::Object(gate)) = root.get("qualityGate") else {
        return Ok(None);
    };
    match gate.get(kind) {
        Some(JsValue::String(text)) => text.to_rust().map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// Appends `text` to the log; false when it could not be written.
fn append_log(path: &Path, text: &str) -> bool {
    OpenOptions::new()
        .append(true)
        .open_write(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .is_ok()
}

/// The first stdout line of a cache hit (spec 0054 Contracts).
fn cached_verdict(kind: GateKind, hit: &cache::Hit) -> String {
    format!(
        "navori gate {}: PASS (cached {} · from {} · log {} · sha256 {})",
        kind.name(),
        hit.ts,
        hit.kind,
        hit.log,
        hit.log_sha256
    )
}

/// What the run needs once the config is read and the chain is known to be plain.
struct Plan {
    warnings: Vec<String>,
    gate: String,
    commands: Commands,
    /// `qualityGate.reuseGreen`: false skips every cached green.
    reuse: bool,
}

/// The decision half of `runGate` up to the chain: config, `qualityGate.<kind>` set, safe chain.
/// A config Rust does not read like the TS, or whose error text is the TS's, delegates.
fn plan_gate(repo: &Path, kind: GateKind) -> Result<Plan, GateOutcome> {
    let path = repo.join("navori.config.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let shown = path.to_string_lossy();
            return Err(refuse_gate(
                Vec::new(),
                kind,
                &format!(
                    "cannot read navori.config.json (Cannot read {shown}: ENOENT: no such file or directory, open '{shown}')"
                ),
            ));
        }
        Err(error) => {
            let shown = path.to_string_lossy();
            return match node_read_error(&error, &shown) {
                Some(text) => Err(refuse_gate(
                    Vec::new(),
                    kind,
                    &format!("cannot read navori.config.json (Cannot read {shown}: {text})"),
                )),
                None => Err(GateOutcome::Delegate("navori.config.json cannot be read")),
            };
        }
    };
    // Node decodes invalid UTF-8 with U+FFFD, as `from_utf8_lossy` does.
    let decoded = String::from_utf8_lossy(&bytes);
    let Ok(config) = config::read(decoded.as_bytes()) else {
        return Err(GateOutcome::Delegate(
            "navori.config.json is outside what Rust reads",
        ));
    };
    let (Ok(fast), Ok(full)) = (
        quality_command(&config.data, "fast"),
        quality_command(&config.data, "full"),
    ) else {
        return Err(GateOutcome::Delegate("qualityGate is not UTF-8"));
    };
    let commands = Commands { fast, full };
    let gate = match kind {
        GateKind::Fast => commands.fast.clone(),
        GateKind::Full => commands.full.clone(),
    }
    .unwrap_or_default();
    if js_trim(&gate).is_empty() {
        let reason = format!(
            "qualityGate.{} is not set in navori.config.json",
            kind.name()
        );
        return Err(refuse_gate(config.warnings, kind, &reason));
    }
    if !config::is_safe_gate_chain(&gate) {
        let reason = format!(
            "qualityGate.{} is not a plain command chain; run it by hand: {}",
            kind.name(),
            js_trim(&gate)
        );
        return Err(refuse_gate(config.warnings, kind, &reason));
    }
    Ok(Plan {
        reuse: config::reuse_green(&config.data),
        warnings: config.warnings,
        gate,
        commands,
    })
}

/// `runGate`: runs the configured gate. Refuses (exit 2, no sentinel) when the config is missing
/// or the chain is empty or not plain; answers from a recorded green unless `force`; otherwise
/// runs the chain into `.navori/state/gate/<kind>-<timestamp>.log`, and records a green whose
/// bytes did not change meanwhile. Anything the TS answers with a thrown error delegates before
/// the chain runs.
#[must_use]
pub fn run_gate(req: &GateRun<'_>) -> GateOutcome {
    let kind = req.kind;
    let Ok(repo) = checkout_root(req.cwd, req.process_cwd, req.env) else {
        return state_root_refusal(req, "the checkout root is refused");
    };
    let Some(repo_text) = repo.to_str() else {
        return GateOutcome::Delegate("the checkout path is not UTF-8");
    };
    let Ok(dir) = contained_dir(&repo, GATE_DIR) else {
        return state_root_refusal(req, "the state directory is refused");
    };
    let plan = match plan_gate(&repo, kind) {
        Ok(plan) => plan,
        Err(outcome) => return outcome,
    };
    let ctx = Context {
        repo: &repo,
        process_cwd: req.process_cwd,
        env: req.env,
    };
    // Spec 0054 D1: the identity before the chain keys the lookup and, with the one taken after,
    // guards the record. An identity that cannot be computed disables the cache.
    let before = content_identity::working(&repo, req.env).ok();
    let tools = match &before {
        Some(_) => match toolchain(&ctx) {
            Some(tools) => Some(tools),
            // `toolchainKey` reads the lockfiles outside any `try`: an uncaught throw.
            None => return crash(plan.warnings, "cannot read a lockfile"),
        },
        None => None,
    };
    if let Some(identity) = &before {
        let force = req.force || !plan.reuse;
        if force && cache::record_is_unreadable(&repo) {
            return GateOutcome::Delegate("results.json is outside what Rust reads");
        }
        if !force {
            let found = lookup_satisfying(
                kind.name(),
                &identity.fingerprint,
                &plan.commands,
                &ctx,
                tools.clone(),
            );
            match found {
                Lookup::Hit(hit) => {
                    let verdict = cached_verdict(kind, &hit);
                    let outcome = done(plan.warnings, 0, verdict);
                    return match outcome {
                        GateOutcome::Done(done) => GateOutcome::Done(GateDone {
                            cached: Some(Box::new(hit)),
                            ..done
                        }),
                        other => other,
                    };
                }
                Lookup::Delegate => {
                    return GateOutcome::Delegate("results.json is outside what Rust reads");
                }
                Lookup::Miss => {}
            }
        }
    }
    // #1944: only a full run that missed the cache is heavy; it waits its turn before it names its
    // log, and holds the lock through the record. `gate fast` and cache hits never get here.
    let heavy = (kind == GateKind::Full)
        .then(|| heavy_lock::acquire(&repo, "gate full", req.env, &mut heavy_lock::sleep_wait));
    let chain_env: Vec<(OsString, OsString)>;
    let chain_env: &Env = match &heavy {
        Some(Acquired::Held(guard)) => {
            chain_env = req
                .env
                .iter()
                .filter(|(key, _)| key != heavy_lock::HOLDER_VAR)
                .cloned()
                .chain([(
                    OsString::from(heavy_lock::HOLDER_VAR),
                    OsString::from(guard.pid().to_string()),
                )])
                .collect();
            &chain_env
        }
        _ => req.env,
    };
    let now = req.instant();
    let name = format!("{}-{}.log", kind.name(), timestamp(now));
    let log_path = dir.join(&name);
    let shown = format!("{GATE_DIR}/{name}");
    let opened = ensure_state_dir(&repo, &dir).and_then(|()| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open_write(&log_path)
    });
    let Ok(log) = opened else {
        // `ensureStateDirectory` and `openSync` throw uncaught.
        return crash(plan.warnings, "cannot create the gate log");
    };
    let result = run_chain(&plan.gate, repo_text, &log, chain_env);
    drop(log);
    let ran = Ran {
        repo: &repo,
        log_path: &log_path,
        shown: &shown,
    };
    finish(
        req,
        &plan,
        before.as_ref().zip(tools.as_ref()),
        &result,
        &ran,
    )
}

/// Where a run wrote its log.
struct Ran<'a> {
    repo: &'a Path,
    log_path: &'a Path,
    /// Repo-relative POSIX path of the log, as the verdict shows it.
    shown: &'a str,
}

/// The half of `runGate` after the chain: the signal note, the sentinel and the record of a
/// green, and the verdict. `evidence` is the identity before the run and the toolchain, when the
/// cache is usable.
fn finish(
    req: &GateRun<'_>,
    plan: &Plan,
    evidence: Option<(&content_identity::Identity, &cache::Tools)>,
    result: &ChainResult,
    ran: &Ran<'_>,
) -> GateOutcome {
    let kind = req.kind;
    let Ran {
        repo,
        log_path,
        shown,
    } = *ran;
    if let Some(name) = result.signal {
        let exit_code = result.exit_code();
        let note = format!("killed by {name}");
        append_log(log_path, &format!("\n[navori gate] {note}\n"));
        note_full_outcome(req, plan, evidence, ran, exit_code);
        let stdout = format!("{}\n{note}", sentinel_line(kind.name(), exit_code, shown));
        return done(plan.warnings.clone(), exit_code, stdout);
    }
    if let (0, Some((identity, tools))) = (result.code, evidence) {
        let unchanged = content_identity::working(repo, req.env)
            .is_ok_and(|after| after.fingerprint == identity.fingerprint);
        // An edit during the run means the green was earned on other bytes: do not record it.
        if unchanged
            && append_log(
                log_path,
                &format!("{}\n", pass_sentinel(kind.name(), &identity.fingerprint)),
            )
        {
            let key = Key::new(kind.name(), &plan.gate, &identity.fingerprint, tools);
            record_green(repo, &key, log_path, req.instant(), req.lock);
            note_full_outcome(req, plan, evidence, ran, 0);
        }
    } else {
        note_full_outcome(req, plan, evidence, ran, result.code);
    }
    let text = fs::read(log_path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    done(
        plan.warnings.clone(),
        result.code,
        render_verdict(kind.name(), result.code, shown, &text),
    )
}

/// A full run with an identity leaves its outcome for `receipt sign` (#2110): `last-full.json`,
/// and, when it was not green, the greens of its bytes dropped. Best effort, after the log is
/// final so the verdict is unchanged.
fn note_full_outcome(
    req: &GateRun<'_>,
    plan: &Plan,
    evidence: Option<(&content_identity::Identity, &cache::Tools)>,
    ran: &Ran<'_>,
    exit: i32,
) {
    let (GateKind::Full, Some((identity, _))) = (req.kind, evidence) else {
        return;
    };
    cache::record_full_outcome(
        ran.repo,
        &identity.fingerprint,
        &plan.gate,
        i64::from(exit),
        ran.shown,
        req.instant(),
        req.lock,
    );
}

#[cfg(test)]
mod tests;
