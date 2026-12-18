//! The quality-gate result cache, port of `lib/gate/cache.ts` (spec 0054 D1, 0059 D33, 0070 R2):
//! `probeGreen` and everything it reaches (`lookupSatisfying`, `lookupGreen`, `fastCoveredByFull`,
//! `toolchainKey`), and `recordGreen`, which writes the record under the lock file the TS shares
//! ([`crate::lockfile`]), so a record written by one is read by the other.
//!
//! A hit needs every key field equal and the recorded log to still hash to `logSha256` and end
//! with the success sentinel. Any error is a miss. A document [`js_json::parse`] does not read is
//! [`Probe::Delegate`]: the caller hands the invocation to the TS before writing anything.

use crate::fs_write::OpenWrite as _;
use crate::platform::fsmeta::OpenOptionsModeExt as _;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::STAMP_VERSION;
use crate::content_identity::{self, hex};
use crate::integrity::{is_js_whitespace, js_trim_end};
use crate::js_json::{self, JsObject, JsString, JsValue};
use crate::lockfile::{LockOptions, with_file_lock};
use crate::posix::{self, js_trim};
use crate::process::{self, Env};
use crate::state_root::{checkout_root, has_symlink_ancestor};

/// State directory of the gate, relative to the checkout.
pub const GATE_DIR: &str = ".navori/state/gate";
const RESULTS_FILE: &str = "results.json";
const LOCK_FILE: &str = "results.lock";
const MAX_ENTRIES: usize = 16;
const LOCKFILES: &[&str] = &[
    "bun.lock",
    "bun.lockb",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];
const TOOL_TIMEOUT: Duration = Duration::from_secs(5);

/// Which bytes `gate probe` keys on (`ProbeMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeMode {
    /// The working tree.
    Working,
    /// The index (git's pre-commit hook).
    Index,
    /// Index, working tree and record must agree.
    Clean,
}

/// `qualityGate.{fast,full}` as the config holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commands {
    /// `qualityGate.fast`.
    pub fast: Option<String>,
    /// `qualityGate.full`.
    pub full: Option<String>,
}

/// Answer of [`probe_green`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// A recorded green `fast` (or a covering `full`) matches these bytes.
    Hit,
    /// No usable record.
    Miss,
    /// A document Rust does not read like the TS; the TS must answer.
    Delegate,
}

/// Where the probe runs.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Physical checkout root (`root.cwd`).
    pub repo: &'a Path,
    /// Directory of the process; `bun`/`node --version` run there, as the TS children do.
    pub process_cwd: &'a Path,
    /// Environment every child gets (the caller already scrubbed it).
    pub env: &'a Env,
}

/// A document [`js_json::parse`] refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Delegate;

/// The toolchain half of a key (`toolchainKey`); the navori version is [`STAMP_VERSION`].
#[derive(Debug, Clone)]
pub struct Tools {
    lock_hash: String,
    bun_version: String,
    node_version: String,
}

/// A recorded green run that satisfies a lookup: the fields of the cached verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// ISO timestamp of the green run.
    pub ts: String,
    /// The kind that was recorded (`full` can satisfy a `fast` lookup).
    pub kind: String,
    /// Repo-relative POSIX path of the log.
    pub log: String,
    /// sha256 of the log.
    pub log_sha256: String,
}

/// Everything a green result depends on (`GateCacheKey`); a hit needs every field equal.
#[derive(Debug, Clone)]
pub struct Key {
    fingerprint: String,
    kind: String,
    command_hash: String,
    tools: Tools,
}

impl Key {
    /// `gateCacheKey({ kind, command, fingerprint, tools })`.
    #[must_use]
    pub fn new(kind: &str, command: &str, fingerprint: &str, tools: &Tools) -> Self {
        Self {
            fingerprint: fingerprint.to_owned(),
            kind: kind.to_owned(),
            command_hash: sha256_hex(command.as_bytes()),
            tools: tools.clone(),
        }
    }

    /// The key's seven fields in `KEY_FIELDS` order.
    fn fields(&self) -> [(&'static str, &str); 7] {
        [
            ("fingerprint", &self.fingerprint),
            ("kind", &self.kind),
            ("commandHash", &self.command_hash),
            ("lockHash", &self.tools.lock_hash),
            ("navoriVersion", STAMP_VERSION),
            ("bunVersion", &self.tools.bun_version),
            ("nodeVersion", &self.tools.node_version),
        ]
    }
}

/// A record whose fields are all strings (`isEntry`).
struct Entry<'a>(&'a JsObject);

impl Entry<'_> {
    /// Whether field `name` equals `value`.
    fn is(&self, name: &str, value: &str) -> bool {
        matches!(self.0.get(name), Some(JsValue::String(text)) if text.is(value))
    }

    /// Field `name` as Rust text, lone surrogates replaced as Node's UTF-8 encoder does.
    fn text(&self, name: &str) -> String {
        match self.0.get(name) {
            Some(JsValue::String(text)) => String::from_utf16_lossy(text.units()),
            _ => String::new(),
        }
    }
}

const ENTRY_FIELDS: &[&str] = &[
    "fingerprint",
    "kind",
    "commandHash",
    "lockHash",
    "navoriVersion",
    "bunVersion",
    "nodeVersion",
    "ts",
    "log",
    "logSha256",
];

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `passSentinel(kind, fingerprint)`: the last line of a green log.
#[must_use]
pub fn pass_sentinel(kind: &str, fingerprint: &str) -> String {
    format!("[navori gate] PASS {kind} {fingerprint}")
}

/// `readFileSync(path, "utf8")` then `JSON.parse`: `Ok(None)` when the read fails or the text is
/// not JSON (the TS catches both). Text [`js_json::parse`] refuses for a limit of its own is
/// [`Delegate`].
fn read_json(path: &Path) -> Result<Option<JsValue>, Delegate> {
    let Ok(bytes) = fs::read(path) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    match js_json::parse(&text) {
        Some(value) => Ok(Some(value)),
        // `JSON.parse` throws and `readEntries` catches it: an empty record (spec 0070 M5a).
        None if crate::plan::gate_decision::json_rejected(&text) => Ok(None),
        // A limit of the Rust parser (lone surrogate, nesting, number range): the TS reads it.
        None => Err(Delegate),
    }
}

/// `readEntries`' file: unreadable, or behind a symlink, is an empty record.
fn read_record(repo: &Path) -> Result<Option<JsValue>, Delegate> {
    let path = repo.join(GATE_DIR).join(RESULTS_FILE);
    match has_symlink_ancestor(repo, &path) {
        Ok(false) => read_json(&path),
        _ => Ok(None),
    }
}

/// Whether the record is a document Rust does not read like the TS ([`Lookup::Delegate`]'s case);
/// a run asks before it writes anything, because [`record_green`] leaves such a record alone.
#[must_use]
pub fn record_is_unreadable(repo: &Path) -> bool {
    read_record(repo).is_err()
}

/// `readEntries`: a record of an unknown version holds nothing.
fn entries(record: Option<&JsValue>) -> Vec<Entry<'_>> {
    let Some(JsValue::Object(record)) = record else {
        return Vec::new();
    };
    if !matches!(record.get("v"), Some(JsValue::Number(v)) if *v == 1.0) {
        return Vec::new();
    }
    let Some(JsValue::Array(items)) = record.get("entries") else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            JsValue::Object(object)
                if ENTRY_FIELDS
                    .iter()
                    .all(|f| matches!(object.get(f), Some(JsValue::String(_)))) =>
            {
                Some(Entry(object))
            }
            _ => None,
        })
        .collect()
}

/// `logProvesGreen`: the log lies inside the checkout, hashes to `logSha256` and its last
/// non-blank line is the success sentinel.
fn log_proves_green(repo: &Path, entry: &Entry<'_>) -> bool {
    let Some(base) = repo.to_str() else {
        return false;
    };
    let path = posix::resolve(base, &entry.text("log"));
    if posix::relative(base, &path).starts_with("..") {
        return false;
    }
    let Ok(bytes) = fs::read(&path) else {
        return false;
    };
    if !entry.is("logSha256", &sha256_hex(&bytes)) {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes);
    let last = js_trim_end(&text).rsplit('\n').next().unwrap_or("");
    last == pass_sentinel(&entry.text("kind"), &entry.text("fingerprint"))
}

/// `toolVersion`: `<tool> --version`, or `unavailable`.
fn tool_version(tool: &str, ctx: &Context<'_>) -> String {
    match process::run(
        tool,
        &["--version"],
        ctx.process_cwd,
        ctx.env,
        None,
        TOOL_TIMEOUT,
    ) {
        Ok(output) if output.status.code() == Some(0) => {
            js_trim(&String::from_utf8_lossy(&output.stdout)).to_owned()
        }
        _ => "unavailable".to_owned(),
    }
}

/// `toolchainKey(repo)`; `None` where the TS throws (a lockfile that exists but cannot be read).
#[must_use]
pub fn toolchain(ctx: &Context<'_>) -> Option<Tools> {
    let mut hash = Sha256::new();
    for name in LOCKFILES {
        let path = ctx.repo.join(name);
        if path.exists() {
            hash.update(name.as_bytes());
            hash.update([0]);
            hash.update(fs::read(&path).ok()?);
            hash.update([0]);
        }
    }
    Some(Tools {
        lock_hash: hex(&hash.finalize()),
        bun_version: tool_version("bun", ctx),
        node_version: tool_version("node", ctx),
    })
}

/// Toolchain computed on first use, so a probe without a candidate record spawns nothing.
struct Lazy<'a> {
    ctx: Context<'a>,
    tools: Option<Option<Tools>>,
}

impl Lazy<'_> {
    fn get(&mut self) -> Option<&Tools> {
        let ctx = self.ctx;
        self.tools.get_or_insert_with(|| toolchain(&ctx)).as_ref()
    }
}

/// `lookupGreen(root, key)` for the key of `kind`/`command`: the newest matching record whose log
/// still proves green. `None` is the TS throwing (a miss). Fields that need no spawn are compared
/// first, so the toolchain is probed only when a candidate record exists.
fn lookup_green(
    repo: &Path,
    entries: &[Entry<'_>],
    fingerprint: &str,
    kind: &str,
    command: &str,
    tools: &mut Lazy<'_>,
) -> Option<Option<Hit>> {
    let command_hash = sha256_hex(command.as_bytes());
    let candidates: Vec<&Entry<'_>> = entries
        .iter()
        .filter(|e| {
            e.is("fingerprint", fingerprint)
                && e.is("kind", kind)
                && e.is("commandHash", &command_hash)
                && e.is("navoriVersion", STAMP_VERSION)
        })
        .collect();
    if candidates.is_empty() {
        return Some(None);
    }
    let tools = tools.get()?;
    Some(
        candidates
            .into_iter()
            .rev()
            .find(|e| {
                e.is("lockHash", &tools.lock_hash)
                    && e.is("bunVersion", &tools.bun_version)
                    && e.is("nodeVersion", &tools.node_version)
                    && log_proves_green(repo, e)
            })
            .map(|e| Hit {
                ts: e.text("ts"),
                kind: e.text("kind"),
                log: e.text("log"),
                log_sha256: e.text("logSha256"),
            }),
    )
}

/// `stepsWithCwd`: the `&&` steps of a chain with the effective cwd of each (`cd X` updates it,
/// is not a step); `None` for `||` / `;` chains or an empty step.
fn steps_with_cwd(chain: &str) -> Option<Vec<(String, String)>> {
    if chain.contains("||") || chain.contains(';') {
        return None;
    }
    let mut out = Vec::new();
    let mut cwd = ".".to_owned();
    for raw in chain.split("&&") {
        let step = collapse_whitespace(js_trim(raw));
        if step.is_empty() {
            return None;
        }
        match step.strip_prefix("cd ") {
            Some(dir) if !dir.is_empty() && !dir.contains(' ') => {
                cwd = posix::normalize(&posix::join(&[&cwd, dir]));
            }
            _ => out.push((cwd.clone(), step)),
        }
    }
    Some(out)
}

/// `replace(/\s+/g, " ")` with JS whitespace.
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if is_js_whitespace(ch) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// `scripts[name]` when it is a string; any other value makes the TS throw (a miss) or skip.
fn script<'a>(scripts: Option<&'a JsValue>, name: &str) -> Option<&'a JsString> {
    let value = match scripts? {
        JsValue::Object(object) => object.get(name),
        JsValue::Array(items) => JsString::from(name)
            .array_index()
            .and_then(|index| items.get(usize::try_from(index).ok()?)),
        _ => None,
    };
    match value {
        Some(JsValue::String(text)) => Some(text),
        _ => None,
    }
}

/// `fastCoveredByFull(fast, full, scripts)`: every `&&` step of `fast`, with its cwd, appears
/// literally in `full`, or is a root `bun|npm run <script>` whose body (one level) does.
fn fast_covered_by_full(fast: &str, full: &str, scripts: Option<&JsValue>) -> bool {
    let (Some(fast_steps), Some(full_steps)) = (steps_with_cwd(fast), steps_with_cwd(full)) else {
        return false;
    };
    if fast_steps.is_empty() {
        return false;
    }
    let literal = |cwd: &str, step: &str| full_steps.iter().any(|(c, s)| c == cwd && s == step);
    fast_steps.iter().all(|(cwd, step)| {
        if literal(cwd, step) {
            return true;
        }
        let name = (cwd == ".")
            .then(|| {
                step.strip_prefix("bun run ")
                    .or_else(|| step.strip_prefix("npm run "))
            })
            .flatten()
            .filter(|name| !name.is_empty() && !name.contains(' '));
        let Some(body) = name
            .and_then(|name| script(scripts, name))
            .and_then(JsString::to_rust)
        else {
            return false;
        };
        steps_with_cwd(&body)
            .is_some_and(|inner| !inner.is_empty() && inner.iter().all(|(c, s)| literal(c, s)))
    })
}

/// `readRootScripts(repo)`: the root `package.json` `scripts`, when it is an object.
fn root_scripts(repo: &Path) -> Result<Option<JsValue>, Delegate> {
    let Some(JsValue::Object(package)) = read_json(&repo.join("package.json"))? else {
        return Ok(None);
    };
    Ok(match package.get("scripts") {
        Some(scripts @ (JsValue::Object(_) | JsValue::Array(_))) => Some(scripts.clone()),
        _ => None,
    })
}

/// The fingerprint the probe keys on, or `None` (a miss).
fn probe_fingerprint(mode: ProbeMode, ctx: &Context<'_>) -> Option<String> {
    let working = match mode {
        ProbeMode::Index => None,
        ProbeMode::Working | ProbeMode::Clean => Some(
            content_identity::working(ctx.repo, ctx.env)
                .ok()?
                .fingerprint,
        ),
    };
    let index = match mode {
        ProbeMode::Working => None,
        ProbeMode::Index | ProbeMode::Clean => {
            Some(content_identity::index(ctx.repo, ctx.env).ok()?)
        }
    };
    if mode == ProbeMode::Clean && working != index {
        return None;
    }
    index.or(working)
}

/// Answer of [`lookup_satisfying`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    /// A recorded green run satisfies the kind.
    Hit(Hit),
    /// No usable record (also where the TS throws and the caller treats it as a miss).
    Miss,
    /// A document Rust does not read like the TS; the TS must answer.
    Delegate,
}

/// `lookupSatisfying(root, { kind, fingerprint, commands, tools })`: the kind's own record first,
/// then (for `fast`) a `full` record when `fastCoveredByFull`. `tools` is the toolchain the caller
/// already probed; `None` probes it on first use.
#[must_use]
pub fn lookup_satisfying(
    kind: &str,
    fingerprint: &str,
    commands: &Commands,
    ctx: &Context<'_>,
    tools: Option<Tools>,
) -> Lookup {
    let Ok(record) = read_record(ctx.repo) else {
        return Lookup::Delegate;
    };
    let entries = entries(record.as_ref());
    let mut tools = Lazy {
        ctx: *ctx,
        tools: tools.map(Some),
    };
    let own = if kind == "full" {
        &commands.full
    } else {
        &commands.fast
    };
    if let Some(command) = own {
        match lookup_green(ctx.repo, &entries, fingerprint, kind, command, &mut tools) {
            Some(Some(hit)) => return Lookup::Hit(hit),
            Some(None) => {}
            None => return Lookup::Miss,
        }
    }
    if kind != "fast" {
        return Lookup::Miss;
    }
    let (Some(fast), Some(full)) = (&commands.fast, &commands.full) else {
        return Lookup::Miss;
    };
    let Ok(scripts) = root_scripts(ctx.repo) else {
        return Lookup::Delegate;
    };
    if !fast_covered_by_full(fast, full, scripts.as_ref()) {
        return Lookup::Miss;
    }
    match lookup_green(ctx.repo, &entries, fingerprint, "full", full, &mut tools) {
        Some(Some(hit)) => Lookup::Hit(hit),
        _ => Lookup::Miss,
    }
}

/// `probeGreen(root, mode, commands)`: is there a green `fast` (or a covering `full`) for the
/// bytes about to be committed?
#[must_use]
pub fn probe_green(mode: ProbeMode, commands: &Commands, ctx: &Context<'_>) -> Probe {
    let Some(fingerprint) = probe_fingerprint(mode, ctx) else {
        return Probe::Miss;
    };
    match lookup_satisfying("fast", &fingerprint, commands, ctx, None) {
        Lookup::Hit(_) => Probe::Hit,
        Lookup::Miss => Probe::Miss,
        Lookup::Delegate => Probe::Delegate,
    }
}

/// `qualityGate.<kind>` of a parsed config, `None` unless it is a string Rust reads exactly.
fn config_command(data: &JsValue, kind: &str) -> Option<String> {
    let JsValue::Object(root) = data else {
        return None;
    };
    let Some(JsValue::Object(gate)) = root.get("qualityGate") else {
        return None;
    };
    match gate.get(kind) {
        Some(JsValue::String(text)) => text.to_rust(),
        _ => None,
    }
}

/// `gate probe --full` (spec 0075 R1): the green `full` record for the clean tree of the checkout
/// holding `cwd` (index, working tree and record agree; never a `fast` record). Reads
/// `navori.config.json` itself. `None` on any miss: no record, dirty tree, unreadable config or
/// record, or `qualityGate.reuseGreen: false`. Writes nothing.
///
/// `env` should be [`probe_env`] of the process environment.
#[must_use]
pub fn probe_full_clean(cwd: &Path, process_cwd: &Path, env: &Env) -> Option<Hit> {
    let repo = checkout_root(cwd, process_cwd, env).ok()?;
    crate::state_root::contained_dir(&repo, GATE_DIR).ok()?;
    let bytes = fs::read(repo.join("navori.config.json")).ok()?;
    let config = crate::config::read(&bytes).ok()?;
    if !crate::config::reuse_green(&config.data) {
        return None;
    }
    let commands = Commands {
        fast: config_command(&config.data, "fast"),
        full: config_command(&config.data, "full"),
    };
    let ctx = Context {
        repo: &repo,
        process_cwd,
        env,
    };
    let fingerprint = probe_fingerprint(ProbeMode::Clean, &ctx)?;
    // A PR publishes HEAD: the gated bytes must be the committed ones, not just the staged ones.
    if !content_identity::index_equals_head(&repo, env) {
        return None;
    }
    match lookup_satisfying("full", &fingerprint, &commands, &ctx, None) {
        Lookup::Hit(hit) => Some(hit),
        Lookup::Miss | Lookup::Delegate => None,
    }
}

/// `ensureStateDirectory`: creates `dir` (under `repo`) one component at a time and refuses a
/// symlink or a non-directory in the way.
///
/// # Errors
/// Wherever the TS throws.
pub fn ensure_state_dir(repo: &Path, dir: &Path) -> io::Result<()> {
    let unsafe_component = |path: &Path| {
        io::Error::other(format!(
            "state directory contains an unsafe component: {}",
            path.display()
        ))
    };
    let rest = dir
        .strip_prefix(repo)
        .map_err(|_| io::Error::other("state directory escapes checkout"))?;
    let mut current = repo.to_path_buf();
    for part in rest.components() {
        current.push(part);
        if fs::metadata(&current).is_err() {
            crate::fs_write::create_dir(&current)?;
        }
        let meta = fs::symlink_metadata(&current)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(unsafe_component(&current));
        }
    }
    Ok(())
}

/// `writeStateFileAtomic(root, name, content)`: an exclusive `.<name>.tmp-<pid>` sibling, fsynced
/// and renamed over the destination; the temporary is removed on failure.
fn write_state_file(repo: &Path, dir: &Path, name: &str, content: &str) -> io::Result<()> {
    ensure_state_dir(repo, dir)?;
    let destination = dir.join(name);
    let temporary = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open_write(&temporary)?;
    let written = (|| {
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        if has_symlink_ancestor(repo, &destination).unwrap_or(true) {
            return Err(io::Error::other("state artifact escapes checkout"));
        }
        crate::fs_write::rename(&temporary, &destination)
    })();
    if written.is_err() {
        let _ = crate::fs_write::remove_file(&temporary);
    }
    written
}

/// The record's new text: the entries that do not share `key`, then the new one, last
/// [`MAX_ENTRIES`] kept, as `JSON.stringify({ v: 1, entries })` plus a newline.
fn record_text(record: Option<&JsValue>, key: &Key, entry: JsObject) -> Option<String> {
    let mut kept: Vec<JsValue> = entries(record)
        .into_iter()
        .filter(|e| !key.fields().iter().all(|(name, value)| e.is(name, value)))
        .map(|e| JsValue::Object(e.0.clone()))
        .collect();
    kept.push(JsValue::Object(entry));
    entries_text(kept)
}

/// `JSON.stringify({ v: 1, entries })` plus a newline, the last [`MAX_ENTRIES`] kept.
fn entries_text(mut kept: Vec<JsValue>) -> Option<String> {
    let start = kept.len().saturating_sub(MAX_ENTRIES);
    let mut root = JsObject::new();
    root.insert("v", JsValue::Number(1.0));
    root.insert("entries", JsValue::Array(kept.split_off(start)));
    JsValue::Object(root)
        .stringify(None)
        .map(|text| format!("{text}\n"))
}

/// `entry.ts` as `Date.prototype.toISOString` prints it.
fn iso(now: jiff::Timestamp) -> String {
    now.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string()
}

/// `recordGreen(root, key, logPath, now)`: lock + atomic write, last 16 entries, an entry with the
/// same key replaced. Best effort like the TS: a cache that cannot be written (lock timeout
/// included) never fails the gate. A record this port cannot read is left alone.
pub fn record_green(
    repo: &Path,
    key: &Key,
    log_path: &Path,
    now: jiff::Timestamp,
    options: LockOptions,
) {
    let _ = try_record(repo, key, log_path, now, options);
}

fn try_record(
    repo: &Path,
    key: &Key,
    log_path: &Path,
    now: jiff::Timestamp,
    options: LockOptions,
) -> Option<()> {
    let bytes = fs::read(log_path).ok()?;
    let log = log_path
        .strip_prefix(repo)
        .ok()?
        .to_str()?
        .replace('\\', "/");
    let mut entry = JsObject::new();
    for (name, value) in key.fields() {
        entry.insert(name, JsValue::string(value));
    }
    entry.insert("ts", JsValue::string(&iso(now)));
    entry.insert("log", JsValue::string(&log));
    entry.insert("logSha256", JsValue::string(&sha256_hex(&bytes)));
    let dir = repo.join(GATE_DIR);
    ensure_state_dir(repo, &dir).ok()?;
    with_file_lock(&dir.join(LOCK_FILE), options, || {
        let record = read_record(repo).ok()?;
        let text = record_text(record.as_ref(), key, entry)?;
        write_state_file(repo, &dir, RESULTS_FILE, &text).ok()
    })
    .ok()?
}

const LAST_FULL_FILE: &str = "last-full.json";

/// Trust boundary of everything below: `results.json`, `last-full.json` and the logs live under
/// `.navori/state`, which the content fingerprint excludes and any shell can write. The evidence
/// stops mistakes (signing after a red run, signing other bytes), not a session that forges the
/// record; CI and the director's second review are the defense against that.
///
/// What `receipt sign` finds when it asks whether a green full gate ran on these bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FullEvidence {
    /// A recorded green `full` run of this command, bytes and toolchain.
    Green,
    /// The last full run on these bytes exited non-zero (a red drops the greens of its bytes).
    Red {
        /// Its exit code.
        exit: i64,
        /// Repo-relative path of its log.
        log: String,
    },
    /// A full green exists for these bytes but does not answer for this command, toolchain or log.
    Stale {
        /// Why, ready for a refusal message.
        why: String,
    },
    /// Full runs exist, none on these bytes.
    OtherBytes {
        /// When the most recent one finished.
        ts: String,
    },
    /// No full run was recorded in this checkout.
    Missing,
    /// `results.json` is a document Rust does not read like the TS.
    Unreadable,
}

/// The slot `finish` writes after every full run that had an identity.
struct LastFull {
    fingerprint: String,
    command_hash: String,
    exit: i64,
    log: String,
    ts: String,
}

fn read_last_full(repo: &Path) -> Option<LastFull> {
    let path = repo.join(GATE_DIR).join(LAST_FULL_FILE);
    if has_symlink_ancestor(repo, &path).unwrap_or(true) {
        return None;
    }
    let Ok(Some(JsValue::Object(object))) = read_json(&path) else {
        return None;
    };
    let text = |name: &str| match object.get(name) {
        Some(JsValue::String(text)) => Some(String::from_utf16_lossy(text.units())),
        _ => None,
    };
    let exit = match object.get("exitCode") {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "an exit code is a small integer"
        )]
        Some(JsValue::Number(n)) if n.fract() == 0.0 => *n as i64,
        _ => return None,
    };
    Some(LastFull {
        fingerprint: text("fingerprint")?,
        command_hash: text("commandHash")?,
        exit,
        log: text("log")?,
        ts: text("ts")?,
    })
}

/// Pure half of [`full_evidence`]: classifies the records for `fingerprint` and `command`. `tools`
/// probes the toolchain, and is called only when a candidate green exists.
fn classify_full(
    repo: &Path,
    records: &[Entry<'_>],
    last: Option<&LastFull>,
    fingerprint: &str,
    command: &str,
    tools: &mut dyn FnMut() -> Option<Tools>,
) -> FullEvidence {
    let command_hash = sha256_hex(command.as_bytes());
    let same_bytes: Vec<&Entry<'_>> = records
        .iter()
        .filter(|e| e.is("kind", "full") && e.is("fingerprint", fingerprint))
        .collect();
    let mut lazy = None;
    let mut probe = || lazy.get_or_insert_with(&mut *tools).clone();
    let mut stale = None;
    for entry in same_bytes.iter().rev() {
        if !entry.is("commandHash", &command_hash) {
            stale.get_or_insert(
                "the recorded full gate ran another command than qualityGate.full".to_owned(),
            );
            continue;
        }
        if !entry.is("navoriVersion", STAMP_VERSION) {
            stale.get_or_insert(format!(
                "the full gate ran under another navori (navoriVersion: {} -> {STAMP_VERSION})",
                entry.text("navoriVersion")
            ));
            continue;
        }
        let Some(now) = probe() else {
            stale.get_or_insert("the toolchain cannot be probed".to_owned());
            continue;
        };
        let differs = [
            ("lockHash", &now.lock_hash),
            ("bunVersion", &now.bun_version),
            ("nodeVersion", &now.node_version),
        ]
        .into_iter()
        .find(|(field, value)| !entry.is(field, value));
        if let Some((field, value)) = differs {
            stale.get_or_insert(format!(
                "the full gate ran under another toolchain ({field}: {} -> {value})",
                entry.text(field)
            ));
            continue;
        }
        if log_proves_green(repo, entry) {
            return FullEvidence::Green;
        }
        stale.get_or_insert(format!(
            "the log of the recorded green no longer proves it ({})",
            entry.text("log")
        ));
    }
    if let Some(last) = last
        && last.fingerprint == fingerprint
        && last.command_hash == command_hash
        && last.exit != 0
    {
        return FullEvidence::Red {
            exit: last.exit,
            log: last.log.clone(),
        };
    }
    if let Some(why) = stale {
        return FullEvidence::Stale { why };
    }
    let newest = records
        .iter()
        .filter(|e| e.is("kind", "full"))
        .map(|e| e.text("ts"))
        .chain(last.map(|l| l.ts.clone()))
        .max();
    match newest {
        Some(ts) => FullEvidence::OtherBytes { ts },
        None => FullEvidence::Missing,
    }
}

/// Did a green `full` gate of `command` run on `fingerprint` in the checkout `ctx.repo`? Reads
/// `results.json` and `last-full.json`; writes nothing. See [`FullEvidence`] for the trust boundary.
#[must_use]
pub fn full_evidence(ctx: &Context<'_>, fingerprint: &str, command: &str) -> FullEvidence {
    let Ok(record) = read_record(ctx.repo) else {
        return FullEvidence::Unreadable;
    };
    let records = entries(record.as_ref());
    let last = read_last_full(ctx.repo);
    let ctx = *ctx;
    classify_full(
        ctx.repo,
        &records,
        last.as_ref(),
        fingerprint,
        command,
        &mut || toolchain(&ctx),
    )
}

/// After a full run: writes `last-full.json` (the outcome of the last full run in this checkout)
/// and, when the run was not green, drops the full greens recorded for the same bytes, so a green
/// hit always means no red ran on them since. Best effort like [`record_green`]: a failed write
/// never fails the gate (the sign then reads `missing` or `other bytes`, still a refusal).
pub fn record_full_outcome(
    repo: &Path,
    fingerprint: &str,
    command: &str,
    exit: i64,
    log: &str,
    now: jiff::Timestamp,
    options: LockOptions,
) {
    let _ = try_record_full_outcome(repo, fingerprint, command, exit, log, now, options);
}

fn try_record_full_outcome(
    repo: &Path,
    fingerprint: &str,
    command: &str,
    exit: i64,
    log: &str,
    now: jiff::Timestamp,
    options: LockOptions,
) -> Option<()> {
    let dir = repo.join(GATE_DIR);
    ensure_state_dir(repo, &dir).ok()?;
    if exit != 0 {
        with_file_lock(&dir.join(LOCK_FILE), options, || {
            let record = read_record(repo).ok()?;
            let all = entries(record.as_ref());
            let kept: Vec<JsValue> = all
                .iter()
                .filter(|e| !(e.is("kind", "full") && e.is("fingerprint", fingerprint)))
                .map(|e| JsValue::Object(e.0.clone()))
                .collect();
            if kept.len() == all.len() {
                return Some(());
            }
            write_state_file(repo, &dir, RESULTS_FILE, &entries_text(kept)?).ok()
        })
        .ok()??;
    }
    let mut slot = JsObject::new();
    slot.insert("v", JsValue::Number(1.0));
    slot.insert("fingerprint", JsValue::string(fingerprint));
    slot.insert(
        "commandHash",
        JsValue::string(&sha256_hex(command.as_bytes())),
    );
    #[allow(
        clippy::cast_precision_loss,
        reason = "an exit code is a small integer"
    )]
    slot.insert("exitCode", JsValue::Number(exit as f64));
    slot.insert("log", JsValue::string(log));
    slot.insert("ts", JsValue::string(&iso(now)));
    let text = JsValue::Object(slot).stringify(None)?;
    write_state_file(repo, &dir, LAST_FULL_FILE, &format!("{text}\n")).ok()
}

/// The environment `gate probe` gives its children: every `GIT_*` but `GIT_INDEX_FILE` removed,
/// so a probe never reads another repository's state (`PROBE_SCRUBBED`).
#[must_use]
pub fn probe_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    vars.into_iter()
        .filter(|(key, _)| {
            let bytes = key.as_encoded_bytes();
            !bytes.starts_with(b"GIT_") || bytes == b"GIT_INDEX_FILE"
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic, reason = "test fixture")]

    use super::{
        FullEvidence, LastFull, Tools, classify_full, entries, fast_covered_by_full, pass_sentinel,
        sha256_hex, steps_with_cwd,
    };
    use crate::{STAMP_VERSION, js_json};

    // Covers: R56
    #[test]
    fn steps_follow_cd_and_reject_unsafe_chains() {
        assert_eq!(
            steps_with_cwd(" a  b && cd x && c && cd .. && d"),
            Some(vec![
                (".".into(), "a b".into()),
                ("x".into(), "c".into()),
                (".".into(), "d".into()),
            ])
        );
        assert_eq!(steps_with_cwd("a || b"), None);
        assert_eq!(steps_with_cwd("a;b"), None);
        assert_eq!(steps_with_cwd("a && "), None);
    }

    // Covers: R56
    #[test]
    fn coverage_expands_one_root_script() {
        let scripts = js_json::parse(r#"{"lint":"x && y","nested":"bun run lint"}"#);
        let scripts = scripts.as_ref();
        assert!(fast_covered_by_full("x", "x && z", scripts));
        assert!(fast_covered_by_full("bun run lint", "x && y && z", scripts));
        assert!(!fast_covered_by_full("bun run nested", "x && y", scripts));
        assert!(!fast_covered_by_full(
            "cd sub && bun run lint",
            "x && y",
            scripts
        ));
        assert!(!fast_covered_by_full("npm run absent", "x", scripts));
        assert!(!fast_covered_by_full("cd sub", "x", scripts));
    }

    const FP: &str = "fp1";
    const CMD: &str = "bun check";

    fn tools() -> Tools {
        Tools {
            lock_hash: "L".into(),
            bun_version: "1.0".into(),
            node_version: "20".into(),
        }
    }

    /// One `results.json` entry for `fp`, the log hash of `log_bytes`.
    fn entry(fp: &str, command: &str, navori: &str, bun: &str, log_bytes: &[u8]) -> String {
        format!(
            r#"{{"fingerprint":"{fp}","kind":"full","commandHash":"{}","lockHash":"L","navoriVersion":"{navori}","bunVersion":"{bun}","nodeVersion":"20","ts":"2026-12-16T10:00:00.000Z","log":"g.log","logSha256":"{}"}}"#,
            sha256_hex(command.as_bytes()),
            sha256_hex(log_bytes)
        )
    }

    fn classify(repo: &std::path::Path, items: &[String], last: Option<&LastFull>) -> FullEvidence {
        let doc = js_json::parse(&format!(r#"{{"v":1,"entries":[{}]}}"#, items.join(",")))
            .expect("record");
        classify_full(repo, &entries(Some(&doc)), last, FP, CMD, &mut || {
            Some(tools())
        })
    }

    fn last(fp: &str, exit: i64) -> LastFull {
        LastFull {
            fingerprint: fp.into(),
            command_hash: sha256_hex(CMD.as_bytes()),
            exit,
            log: ".navori/state/gate/full-1.log".into(),
            ts: "2026-12-16T11:00:00.000Z".into(),
        }
    }

    // Divergence: receipt-sign-requires-green-full
    #[test]
    fn full_evidence_classifies_each_cause() {
        let dir = std::env::temp_dir().join(format!("navori-evidence-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let good = format!("out\n{}\n", pass_sentinel("full", FP));
        std::fs::write(dir.join("g.log"), &good).expect("log");
        let green = entry(FP, CMD, STAMP_VERSION, "1.0", good.as_bytes());

        assert_eq!(
            classify(&dir, std::slice::from_ref(&green), None),
            FullEvidence::Green
        );
        // A green of the same bytes answers even when the slot holds another run's outcome.
        assert_eq!(
            classify(&dir, std::slice::from_ref(&green), Some(&last("other", 1))),
            FullEvidence::Green
        );
        // A red slot for these bytes, with no green left (a red drops it): red.
        assert_eq!(
            classify(&dir, &[], Some(&last(FP, 3))),
            FullEvidence::Red {
                exit: 3,
                log: ".navori/state/gate/full-1.log".into()
            }
        );
        // A slot that is green or for other bytes is not a red.
        assert!(matches!(
            classify(&dir, &[], Some(&last(FP, 0))),
            FullEvidence::OtherBytes { .. }
        ));
        assert!(matches!(
            classify(&dir, &[], Some(&last("other", 3))),
            FullEvidence::OtherBytes { .. }
        ));
        // Greens of other bytes only.
        let elsewhere = entry("zz", CMD, STAMP_VERSION, "1.0", good.as_bytes());
        assert!(matches!(
            classify(&dir, &[elsewhere], None),
            FullEvidence::OtherBytes { .. }
        ));
        assert_eq!(classify(&dir, &[], None), FullEvidence::Missing);
        // Same bytes, but not an answer for this command, navori, toolchain or log.
        let why = |items: &[String]| match classify(&dir, items, None) {
            FullEvidence::Stale { why } => why,
            other => panic!("{other:?}"),
        };
        assert!(
            why(&[entry(FP, "other", STAMP_VERSION, "1.0", good.as_bytes())])
                .contains("another command")
        );
        assert!(why(&[entry(FP, CMD, "0.0.0", "1.0", good.as_bytes())]).contains("navoriVersion"));
        assert!(
            why(&[entry(FP, CMD, STAMP_VERSION, "2.0", good.as_bytes())])
                .contains("bunVersion: 2.0 -> 1.0")
        );
        assert!(
            why(&[entry(FP, CMD, STAMP_VERSION, "1.0", b"tampered")]).contains("no longer proves")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
