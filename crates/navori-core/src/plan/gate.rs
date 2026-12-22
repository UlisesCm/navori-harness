//! Port of `lib/plan/gate.ts` (`evaluatePlanGate`) for `navori plan gate` (spec 0059 D33, R56,
//! R57): the decision on an `Agent`/`spawn_agent` payload, the Codex dispatch marker selection
//! and its atomic claim.
//!
//! Every branch whose output Rust would not reproduce byte for byte — a Node error message, a zod
//! issue outside the modelled classes, an escalation burn interleaved with a Codex claim — stops
//! with [`Outcome::Delegate`] **before any write**, and the command denies (a hook fails closed).
//! The delegating sites are classified in `navori-cli/tests/plan_gate.rs` (`KEPT_SITES`).
//! The only write is the claim of the dispatch marker, after the decision is final.

use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;

use crate::config::{self, Config};
use crate::js_json::{self, JsValue};
use crate::js_re::{DOT, non_ws, ws};
use crate::plan::check::{CheckReport, ProjectContext, check_workplan_report};
use crate::plan::classify::{
    ClassifyInput, classify, declared_flags_from_signals, matches_critical_paths,
    normalize_repo_path,
};
use crate::plan::draft::workplan_draft_signals;
use crate::plan::expected::{Expected, parse_expected};
use crate::plan::roster::NON_IMPLEMENTER_ROLES;
use crate::posix::js_trim;
use crate::process::Env;
use crate::spec::locate::locate_spec_dir;
use crate::spec::tasks::parse_tasks;
use crate::state_root::{Refused, checkout_root, contained_dir, has_symlink_ancestor};

/// How long a dispatch marker stays valid after `createdAt`.
pub const DISPATCH_TTL_MS: f64 = 10.0 * 60.0 * 1000.0;
const DISPATCH_FUTURE_SKEW_MS: f64 = 60.0 * 1000.0;
const DISPATCH_DIR: &str = ".navori/state/handoffs";
const NEUTRAL_DIR: &str = ".navori/state/handoffs";
const LEGACY_DIRS: [&str; 2] = [".claude/progress", ".codex/progress"];
const MAX_BYTES: u64 = 4 * 1024 * 1024;

const NO_OPENING_LINE_REASON: &str = "the encargo does not open with `workplan: <feature>`, `nivel-0: <path> <feature>` or `spec: <spec> E<n> M<n>` — load skill `plan-simple` (level 1) or `plan-advanced` (level 2) and produce a workplan, or confirm a level-0 exemption with `navori plan classify <feature>`.";
const NIVEL0_FORM: &str = "`nivel-0: <path>[,<path>] <feature> | verify: `<cmd>` → <expected>`";

/// The gate's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Allow,
    Deny(String),
    /// Rust cannot reproduce this branch exactly; nothing was written.
    Delegate(&'static str),
}

/// What [`evaluate`] returns: the outcome and the stderr lines `readConfig` printed before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub outcome: Outcome,
    pub warnings: Vec<String>,
}

impl Decision {
    /// What `navori plan gate` prints for this decision: its exit code (0 allow, 2 deny) and
    /// stderr (the warnings, then the denial line). `None` for [`Outcome::Delegate`], which the
    /// TS answers.
    #[must_use]
    pub fn report(&self) -> Option<(u8, String)> {
        let code = match self.outcome {
            Outcome::Allow => 0,
            Outcome::Deny(_) => 2,
            Outcome::Delegate(_) => return None,
        };
        let mut stderr = String::new();
        for line in &self.warnings {
            stderr.push_str(line);
            stderr.push('\n');
        }
        if let Outcome::Deny(reason) = &self.outcome {
            stderr.push_str("[navori] BLOCKED by plan-gate: ");
            stderr.push_str(reason);
            stderr.push('\n');
        }
        Some((code, stderr))
    }
}

/// The process facts the TS reads from `process`.
pub struct Context<'a> {
    pub process_cwd: &'a Path,
    pub env: &'a Env,
    /// `Date.now()`.
    pub now_ms: f64,
    /// `process.pid`, for the claim name.
    pub pid: u32,
}

/// A non-allow stop inside the evaluation.
enum Stop {
    Deny(String),
    Delegate(&'static str),
}

type R<T> = Result<T, Stop>;

fn deny<T>(reason: impl Into<String>) -> R<T> {
    Err(Stop::Deny(reason.into()))
}

const fn delegate<T>(why: &'static str) -> R<T> {
    Err(Stop::Delegate(why))
}

struct Patterns {
    whitespace_run: Regex,
    workplan: Regex,
    nivel0: Regex,
    spec: Regex,
    encrypted: Regex,
    spawn_id: Regex,
    feature_slug: Regex,
    dispatch_file: Regex,
    verify_tail: Regex,
    verify_head: Regex,
    receipt: Regex,
    created_at: Regex,
}

static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| {
    let s = ws();
    let ns = non_ws();
    Some(Patterns {
        whitespace_run: Regex::new(&format!("{s}+")).ok()?,
        workplan: Regex::new(&format!("^workplan:{s}*({ns}+)")).ok()?,
        nivel0: Regex::new(&format!("^nivel-0:{s}*({ns}+)(?:{s}+({DOT}*))?$")).ok()?,
        spec: Regex::new(&format!(
            "^spec:{s}*([a-z0-9][a-z0-9._-]*){s}+E([1-9][0-9]*){s}+M([1-9][0-9]*)$"
        ))
        .ok()?,
        encrypted: Regex::new("^gAAAAA[A-Za-z0-9_=-]*$").ok()?,
        spawn_id: Regex::new("^[A-Za-z0-9_-]{1,256}$").ok()?,
        feature_slug: Regex::new("^[a-z0-9][a-z0-9._-]*$").ok()?,
        dispatch_file: Regex::new(r"^dispatch_([a-z0-9][a-z0-9._-]*)\.json$").ok()?,
        verify_head: Regex::new(&format!("^verify:{s}+")).ok()?,
        verify_tail: Regex::new(&format!("^{s}+(?:→|->){s}+({ns}{DOT}*)$")).ok()?,
        receipt: Regex::new(&format!(r"^# navori-receipt v[0-9]+ feature=({ns}+)")).ok()?,
        created_at: Regex::new(
            r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]+))?(?:(Z)|([+-])([0-9]{2}):([0-9]{2}))$",
        )
        .ok()?,
    })
});

// ---------------------------------------------------------------------------------------------
// Payload

struct Payload {
    session_id: Option<String>,
    role: Option<String>,
    prompt: Option<String>,
    codex: bool,
}

fn member<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(o) => o.get(key),
        _ => None,
    }
}

/// A string member; a lone surrogate makes the branch unportable.
fn string_member(value: &JsValue, key: &str) -> R<Option<String>> {
    match member(value, key) {
        Some(JsValue::String(s)) => match s.to_rust() {
            Some(text) => Ok(Some(text)),
            None => delegate("payload string with a lone surrogate"),
        },
        _ => Ok(None),
    }
}

fn is_record(value: &JsValue) -> bool {
    matches!(value, JsValue::Object(_) | JsValue::Array(_))
}

/// `parsePayload`: the payload, or the problem that makes it unreadable.
fn parse_payload(raw: &JsValue, force_codex: bool) -> R<Result<Payload, &'static str>> {
    if !is_record(raw) {
        return Ok(Err("payload is not a JSON object"));
    }
    let Some(tool_input) = member(raw, "tool_input").filter(|t| is_record(t)) else {
        return Ok(Err("payload has no tool_input object"));
    };
    let agent_type = string_member(tool_input, "agent_type")?;
    let codex = force_codex || agent_type.is_some();
    let role = match agent_type {
        Some(role) => Some(role),
        None => string_member(tool_input, "subagent_type")?,
    };
    let prompt = match string_member(tool_input, "message")? {
        Some(message) => Some(message),
        None => string_member(tool_input, "prompt")?,
    };
    Ok(Ok(Payload {
        session_id: string_member(raw, "session_id")?,
        role,
        prompt,
        codex,
    }))
}

/// `normalizeRole`: no JS whitespace, lowercase, no `<plugin>:` prefix.
fn normalize_role(role: &str, p: &Patterns) -> String {
    let lower = p.whitespace_run.replace_all(role, "").to_lowercase();
    match lower.split_once(':') {
        Some((_, rest)) => rest.to_owned(),
        None => lower,
    }
}

fn is_implementer_spawn(role: Option<&str>, codex: bool, p: &Patterns) -> bool {
    let normalized = normalize_role(role.unwrap_or(""), p);
    if codex {
        !NON_IMPLEMENTER_ROLES.contains(&normalized.as_str())
    } else {
        normalized == "implementer"
    }
}

// ---------------------------------------------------------------------------------------------
// Filesystem helpers with the TS's failure split: a JS throw becomes a delegation.

/// Why `readPlanSnapshot` throws.
enum Unreadable {
    /// Not a regular file, or over the size limit: the TS's `unsafe or oversized plan state`.
    Unsafe,
    /// A Node error message or a race this port does not reproduce.
    Other(&'static str),
}

/// `readPlanSnapshot`: `None` on `ENOENT`, the failure kind on anything the TS would throw.
fn snapshot(path: &Path) -> Result<Option<String>, Unreadable> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        // Windows refuses to open a directory (access denied) where Unix opens it: it is the same
        // "not a regular file" state.
        Err(_) if fs::metadata(path).is_ok_and(|meta| !meta.is_file()) => {
            return Err(Unreadable::Unsafe);
        }
        Err(_) => return Err(Unreadable::Other("unreadable plan state")),
    };
    let Ok(meta) = file.metadata() else {
        return Err(Unreadable::Other("unreadable plan state"));
    };
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(Unreadable::Unsafe);
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() || bytes.len() as u64 > meta.len() {
        return Err(Unreadable::Other("plan state changed during read"));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| Unreadable::Other("plan state is not UTF-8"))
}

/// The message `readPlanSnapshot` throws for an unsafe file.
fn unsafe_state_message(path: &Path) -> String {
    format!("unsafe or oversized plan state: {}", path.display())
}

/// [`snapshot`] where a TS throw ends the gate with its message (a deny).
fn read_snapshot(path: &Path) -> R<Option<String>> {
    match snapshot(path) {
        Ok(text) => Ok(text),
        Err(Unreadable::Unsafe) => deny(unsafe_state_message(path)),
        Err(Unreadable::Other(why)) => delegate(why),
    }
}

/// `existsSync`: follows symlinks and swallows every error.
fn exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// `readDraftSignals(path)` of the `nivel-0:` check (#1571): `Some(signals)` when there is no file
/// (none declared) or it is a `plan classify` draft, `None` for anything else (a full workplan, or
/// a file the TS cannot parse), which keeps blocking `nivel-0:`. Text Rust cannot parse exactly
/// delegates, since the TS might read it as a draft.
fn read_draft_signals(path: &Path) -> R<Option<Vec<String>>> {
    if !exists(path) {
        return Ok(Some(Vec::new()));
    }
    // The TS catches every failure of the read and the parse: the file keeps blocking `nivel-0:`.
    let Ok(Some(text)) = snapshot(path) else {
        return Ok(None);
    };
    let raw = match js_json::parse_checked(&text) {
        Ok(raw) => raw,
        // A file the TS cannot parse keeps blocking `nivel-0:`, like a full workplan.
        Err(js_json::ParseFailure::Invalid(_)) => return Ok(None),
        Err(js_json::ParseFailure::Unmodeled) => {
            return delegate("workplan JSON the port cannot model");
        }
    };
    match workplan_draft_signals(&raw) {
        Some(signals) => Ok(signals),
        None => delegate("draft string Rust cannot represent"),
    }
}

/// A resolved state root (`resolveStateRoot`).
struct StateRoot {
    cwd: PathBuf,
    path: PathBuf,
}

impl StateRoot {
    /// `stateArtifactPath` for a name the gate builds from a valid slug.
    fn artifact(&self, name: &str) -> R<PathBuf> {
        let path = self.path.join(name);
        match has_symlink_ancestor(&self.cwd, &path) {
            Ok(false) => Ok(path),
            Ok(true) => deny(format!("state artifact escapes checkout: {name}")),
            Err(_) => delegate("state artifact lstat failed"),
        }
    }
}

fn checkout(cwd: &str, ctx: &Context<'_>) -> R<PathBuf> {
    checkout_root(Path::new(cwd), ctx.process_cwd, ctx.env).or_else(|refused| {
        match refused.checkout_message(cwd) {
            Some(message) => deny(message),
            None => delegate("checkout refused"),
        }
    })
}

fn contained(cwd: &Path, dir: &str) -> R<PathBuf> {
    contained_dir(cwd, dir).or_else(|refused| match refused {
        Refused::SymlinkedDir => deny(format!("state directory contains a symlink: {dir}")),
        _ => delegate("state directory refused"),
    })
}

/// `resolveStateRoot` for a slug already validated by the caller's regex.
fn resolve_state_root(
    cwd: &str,
    feature: &str,
    dir: Option<&str>,
    ctx: &Context<'_>,
    p: &Patterns,
) -> R<StateRoot> {
    if !p.feature_slug.is_match(feature) {
        let quoted = JsValue::string(feature).stringify(None).unwrap_or_default();
        return deny(format!("invalid feature slug: {quoted}"));
    }
    let cwd = checkout(cwd, ctx)?;
    if let Some(dir) = dir {
        let path = contained(&cwd, dir)?;
        return Ok(StateRoot { cwd, path });
    }
    let neutral = StateRoot {
        path: contained(&cwd, NEUTRAL_DIR)?,
        cwd: cwd.clone(),
    };
    if root_matches(&neutral, feature, p)? {
        return Ok(neutral);
    }
    let mut legacy = Vec::new();
    for dir in LEGACY_DIRS {
        let root = StateRoot {
            path: contained(&cwd, dir)?,
            cwd: cwd.clone(),
        };
        if root_matches(&root, feature, p)? {
            legacy.push(root);
        }
    }
    match legacy.len() {
        0 => Ok(neutral),
        1 => Ok(legacy.remove(0)),
        _ => deny(format!(
            "multiple legacy state roots match feature \"{feature}\"; pass --dir explicitly"
        )),
    }
}

fn root_matches(root: &StateRoot, feature: &str, p: &Patterns) -> R<bool> {
    let link = fs::symlink_metadata(&root.path).is_ok_and(|m| m.file_type().is_symlink());
    if !exists(&root.path) || link {
        return Ok(false);
    }
    for name in [
        format!("workplan_{feature}.json"),
        format!("workplan_{feature}.md"),
        format!("impl_{feature}.json"),
        format!("impl_{feature}.md"),
        format!("review_{feature}.md"),
        format!("workplan_{feature}.gate.jsonl"),
    ] {
        if exists(&root.artifact(&name)?) {
            return Ok(true);
        }
    }
    for name in ["receipt.txt", "receipt.consumed.txt"] {
        let path = root.artifact(name)?;
        if !exists(&path) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            return delegate("unreadable receipt");
        };
        let text = String::from_utf8_lossy(&bytes);
        let owner = p.receipt.captures(&text).and_then(|c| c.get(1));
        if owner.is_some_and(|o| o.as_str() == feature) {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------------------------------
// Dispatch markers (Codex V2)

/// A marker `DispatchSchema` accepts: feature, opening, `createdAt` in ms, optional session.
type Dispatch = (String, String, f64, Option<String>);

struct DispatchHit {
    opening: String,
    file: PathBuf,
    feature: String,
    raw: String,
}

/// `DispatchSchema.safeParse`: `Some(Ok)` valid, `Some(Err)` invalid, `None` not judged.
fn dispatch_schema(json: &JsValue, p: &Patterns) -> Option<Result<Dispatch, ()>> {
    let JsValue::Object(o) = json else {
        return Some(Err(()));
    };
    let field = |key: &str| -> Option<Result<Option<String>, ()>> {
        match o.get(key) {
            None | Some(JsValue::Undefined) => Some(Ok(None)),
            Some(JsValue::String(s)) => s.to_rust().map(|t| Ok(Some(t))),
            Some(_) => Some(Err(())),
        }
    };
    let feature = match field("feature")? {
        Ok(Some(f)) if p.feature_slug.is_match(&f) => f,
        _ => return Some(Err(())),
    };
    let opening = match field("opening")? {
        Ok(Some(o)) if !o.is_empty() => o,
        _ => return Some(Err(())),
    };
    let created = match field("createdAt")? {
        Ok(Some(c)) => c,
        _ => return Some(Err(())),
    };
    let session = match field("sessionId")? {
        Ok(None) => None,
        Ok(Some(s)) if p.spawn_id.is_match(&s) => Some(s),
        _ => return Some(Err(())),
    };
    // `createdAt` is `z.string().datetime({ offset: true })`: what that rejects is malformed.
    if !crate::plan::escalation::datetime_offset(&created) {
        return Some(Err(()));
    }
    // A date-time zod accepts must also be one `Date.parse` agrees on; anything else goes to TS.
    let ms = iso_ms(&created, p)?;
    Some(Ok((feature, opening, ms, session)))
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// Days from 1970-01-01 to a civil date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Date.parse` of a complete ISO date-time with seconds and an offset; `None` outside it.
fn iso_ms(text: &str, p: &Patterns) -> Option<f64> {
    let c = p.created_at.captures(text)?;
    let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<i64>().ok());
    let (year, month, day) = (n(1)?, n(2)?, n(3)?);
    let (hour, minute, second) = (n(4)?, n(5)?, n(6)?);
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let millis = c.get(7).map_or(Some(0), |f| {
        let digits: String = f.as_str().chars().chain("000".chars()).take(3).collect();
        digits.parse::<i64>().ok()
    })?;
    let offset = if c.get(8).is_some() {
        0
    } else {
        let (oh, om) = (n(10)?, n(11)?);
        if oh > 23 || om > 59 {
            return None;
        }
        let sign = if c.get(9).is_some_and(|s| s.as_str() == "-") {
            -1
        } else {
            1
        };
        sign * (oh * 60 + om)
    };
    let minutes = days_from_civil(year, month, day) * 1440 + hour * 60 + minute - offset;
    Some(((minutes * 60 + second) * 1000 + millis) as f64)
}

fn dispatch_fix(session: Option<&str>) -> String {
    let mut fix = "the orchestrator must write `.navori/state/handoffs/dispatch_<feature>.json` ({\"feature\",\"opening\":\"workplan: <feature>\",\"createdAt\":<ISO now>,\"sessionId\":<this session's id>}) right before spawning the implementer, and keep exactly one fresh dispatch per session (TTL 10 min)".to_owned();
    if let Some(id) = session {
        fix.push_str(&format!(
            "; this session's id is `{id}`: write it as `sessionId` in dispatch_<feature>.json"
        ));
    }
    fix
}

fn fresh(age: f64) -> bool {
    age <= DISPATCH_TTL_MS && -age <= DISPATCH_FUTURE_SKEW_MS
}

/// `readDispatch`: the single fresh marker for this spawn, or the deny reason.
fn read_dispatch(
    cwd: &str,
    session: Option<&str>,
    ctx: &Context<'_>,
    p: &Patterns,
) -> R<DispatchHit> {
    let fix = dispatch_fix(session);
    let root = resolve_state_root(cwd, "dispatch", Some(DISPATCH_DIR), ctx, p)?;
    let mut names: Vec<String> = Vec::new();
    if exists(&root.path) {
        let Ok(entries) = fs::read_dir(&root.path) else {
            return delegate("unreadable dispatch directory");
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return delegate("unreadable dispatch directory");
            };
            let Ok(name) = entry.file_name().into_string() else {
                return delegate("non-UTF-8 dispatch name");
            };
            if p.dispatch_file.is_match(&name) {
                names.push(name);
            }
        }
    }
    // libuv's scandir sorts by byte order, so `readdirSync` does too.
    names.sort();
    let mut fresh_hits = Vec::new();
    let mut own = Vec::new();
    let mut unscoped = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut other_fresh = 0usize;
    let mut stale = 0usize;
    for name in names {
        let file = root.artifact(&name)?;
        let content = read_snapshot(&file)?;
        let json = match &content {
            None => JsValue::Undefined,
            Some(text) => match js_json::parse_checked(text) {
                Ok(value) => value,
                // `JSON.parse` threw: the TS goes on with `undefined`, which no schema accepts.
                Err(js_json::ParseFailure::Invalid(_)) => JsValue::Undefined,
                Err(js_json::ParseFailure::Unmodeled) => {
                    return delegate("dispatch JSON outside the ported model");
                }
            },
        };
        if let (Some(session), JsValue::Object(o)) = (session, &json) {
            let stamp = match o.get("sessionId") {
                Some(JsValue::String(s)) => s.to_rust(),
                _ => None,
            };
            if stamp.is_some_and(|s| p.spawn_id.is_match(&s) && s != session) {
                skipped.push(name);
                match dispatch_schema(&json, p) {
                    None => return delegate("dispatch outside the ported schema"),
                    Some(Ok((_, _, created, _))) => {
                        if fresh(ctx.now_ms - created) {
                            other_fresh += 1;
                        }
                    }
                    Some(Err(())) => {}
                }
                continue;
            }
        }
        let parsed = match dispatch_schema(&json, p) {
            None => return delegate("dispatch outside the ported schema"),
            Some(Err(())) => {
                return deny(format!("{} is malformed — {fix}.", file.display()));
            }
            Some(Ok(parsed)) => parsed,
        };
        let (feature, opening, created, stamp) = parsed;
        let named = p
            .dispatch_file
            .captures(&name)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned());
        if named.as_deref() != Some(feature.as_str()) {
            return deny(format!(
                "{}: \"feature\" does not match the file name — {fix}.",
                file.display()
            ));
        }
        if !fresh(ctx.now_ms - created) {
            stale += 1;
            continue;
        }
        let Some(raw) = content else {
            return delegate("dispatch vanished");
        };
        let hit = DispatchHit {
            opening,
            file,
            feature,
            raw,
        };
        if session.is_some() {
            if stamp.is_none() {
                unscoped.push(fresh_hits.len());
            } else {
                own.push(fresh_hits.len());
            }
        }
        fresh_hits.push(hit);
    }
    let ambiguous = |n: usize, scope: &str| {
        format!("{n} fresh dispatch files exist{scope}, the gate will not guess which one — {fix}.")
    };
    let skipped_note = if skipped.is_empty() {
        String::new()
    } else {
        format!(" (skipped other-session markers: {})", skipped.join(", "))
    };
    match session {
        None => {
            if fresh_hits.len() == 1 {
                return Ok(fresh_hits.remove(0));
            }
            if fresh_hits.len() > 1 {
                return deny(ambiguous(fresh_hits.len(), ""));
            }
        }
        Some(id) => {
            if own.len() == 1 {
                return Ok(fresh_hits.remove(own[0]));
            }
            if own.len() > 1 {
                return deny(ambiguous(own.len(), " for this session"));
            }
            if unscoped.len() == 1 && other_fresh == 0 {
                return Ok(fresh_hits.remove(unscoped[0]));
            }
            if !unscoped.is_empty() {
                return deny(format!(
                    "no dispatch file for this session ({id}) can be selected: {} unstamped and {other_fresh} other-session fresh dispatch files exist, the gate will not guess{skipped_note} — {fix}.",
                    unscoped.len()
                ));
            }
        }
    }
    let lead = if stale > 0 {
        "the dispatch file is stale (older than 10 min) — ".to_owned()
    } else {
        format!(
            "the spawn message is encrypted and no dispatch file exists{}{skipped_note} — ",
            if session.is_some() {
                " for this session"
            } else {
                ""
            }
        )
    };
    deny(format!("{lead}{fix}."))
}

/// `claimDispatch(file, raw, now, burn)`: `Ok(None)` when the claim spent this exact marker. The
/// acknowledged escalation `binding`, if any, is burned between the claim and its removal, the
/// way the TS interleaves them; a burn failure is the denial the TS throws, after the claim is
/// cleaned up. A failed rename other than `ENOENT` quotes a Node error message: delegated, since
/// nothing moved.
fn claim_dispatch(
    file: &Path,
    raw: &str,
    binding: Option<&crate::plan::escalation::Binding>,
    ctx: &Context<'_>,
) -> R<Option<String>> {
    let base = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let uuid = crate::atomic::random_uuid().unwrap_or_else(|_| format!("{:x}", ctx.now_ms as u64));
    let claim = file.with_file_name(format!(
        ".{base}.claim-{}-{}-{uuid}",
        ctx.pid,
        js_json::number_to_js(ctx.now_ms)
    ));
    if let Err(error) = crate::fs_write::rename(file, &claim) {
        return if error.kind() == ErrorKind::NotFound {
            Ok(Some(
                "dispatch already claimed by a concurrent spawn.".to_owned(),
            ))
        } else {
            delegate("dispatch rename failed")
        };
    }
    let unchanged = || matches!(read_snapshot(&claim), Ok(Some(text)) if text == raw);
    let verdict: R<Option<String>> = if !unchanged() {
        Ok(Some(
            "dispatch changed during evaluation; rewrite it and retry.".to_owned(),
        ))
    } else {
        let burned = match binding {
            Some(binding) => burn_escalation(binding, &unchanged),
            None => Ok(()),
        };
        match burned {
            Err(stop) => Err(stop),
            Ok(()) if !unchanged() => Ok(Some(
                "dispatch changed during consumption; attempt stays spent.".to_owned(),
            )),
            Ok(()) => Ok(None),
        }
    };
    // Only the selected bytes are deleted; anything else returns to its public name when free.
    if unchanged() || crate::fs_write::hard_link(&claim, file).is_ok() {
        let _ = crate::fs_write::remove_file(&claim);
    }
    verdict
}

/// The filesystem the escalation state is written through: the checkout, nothing outside it.
fn checkout_fs(cwd: &Path) -> Result<crate::fs::RealFs, String> {
    crate::contain::RepoRoot::new(cwd)
        .map(|repo| crate::fs::RealFs::repo(&repo))
        .map_err(|error| format!("cannot resolve the checkout {}: {error}", cwd.display()))
}

/// `consumeEscalation(binding, dispatchUnchanged)` with its failures as gate stops.
fn burn_escalation(
    binding: &crate::plan::escalation::Binding,
    dispatch_unchanged: &dyn Fn() -> bool,
) -> R<()> {
    let mut fs = match checkout_fs(Path::new(&binding.cwd)) {
        Ok(fs) => fs,
        Err(message) => return deny(message),
    };
    match crate::plan::escalation::consume_for_gate(&mut fs, binding, dispatch_unchanged) {
        Ok(()) => Ok(()),
        Err(crate::plan::escalation::Stop::Message(message)) => deny(message),
        Err(crate::plan::escalation::Stop::Unmodeled) => {
            delegate("escalation consumption the port does not model")
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Escalation: only the "no rejection on record" fast path is native.

/// What a gate run reads and decides, shared with the evaluators (`RecoveryContext`): `files` are
/// `context.files` in the order read, `opening` the dispatch line, and `binding` the acknowledged
/// escalation the allow must burn.
#[derive(Debug, Default)]
struct Cap {
    files: Vec<(String, Option<String>)>,
    opening: String,
    /// `navori plan acknowledge`: the rejection history is read, not recorded or enforced.
    acknowledging: bool,
    binding: Option<crate::plan::escalation::Binding>,
}

/// `evaluateEscalation(root, feature, level, ...) ?? ALLOW`: records the current review's
/// rejection in the gate log (through [`crate::fs_write`]), then allows below two rejections. At
/// two or more, a level under 2 needs a solution and its challenge written after the latest
/// rejection pair; level 2 and above need the bound acknowledgement of `navori plan acknowledge`
/// (recorded in `cap.binding` for the allow to burn).
fn no_rejections(
    root: &StateRoot,
    feature: &str,
    level: u8,
    cap: Option<&mut Cap>,
    _ctx: &Context<'_>,
    _p: &Patterns,
) -> R<()> {
    use crate::plan::escalation::{self, Stop as Escalation};
    let now = crate::handoff::review::iso_now();
    let mut fs = match checkout_fs(&root.cwd) {
        Ok(fs) => fs,
        Err(message) => return deny(message),
    };
    let (files, opening) = cap.as_deref().map_or((Vec::new(), String::new()), |c| {
        (c.files.clone(), c.opening.clone())
    });
    let scope = AckScope {
        cwd: root.cwd.to_string_lossy().into_owned(),
        state: root.path.to_string_lossy().into_owned(),
        level,
        files,
    };
    let state = match escalation::gate_state(&mut fs, &scope, feature, &opening, &now) {
        Ok(state) => state,
        Err(Escalation::Message(message)) => return deny(message),
        Err(Escalation::Unmodeled) => {
            // The TS prints zod's raw issue dump for a malformed line: the gate words its own.
            if escalation::history_is_malformed(&scope.state, feature) {
                return deny(format!(
                    "the rejection history of \"{feature}\" (workplan_{feature}.gate.jsonl) has an entry that is neither a rejection ({{ts, reviewHash, verdict}}) nor a reset record — fix or remove that line."
                ));
            }
            return delegate("rejection history the port does not model");
        }
    };
    let active = state.active;
    let rejections = active.len();
    if rejections < 2 {
        return Ok(());
    }
    if level >= 2 {
        // An acknowledged escalation allows, and the allow burns it (`consumeEscalation`).
        match (state.binding, cap) {
            (Some(binding), Some(cap)) => cap.binding = Some(binding),
            _ => return delegate("escalation acknowledgement"),
        }
        return Ok(());
    }
    let pair = active
        .get(2 * (rejections / 2) - 1)
        .and_then(|ts| iso_date_ms(ts));
    let is_fresh = |path: &Path| -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Some(pair) = pair else {
            return true;
        };
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| d.as_secs_f64() * 1000.0 >= pair)
    };
    let solution = root.artifact(&format!("solution_{feature}.md"))?;
    let challenge = root.artifact(&format!("solution_review_{feature}.md"))?;
    if !is_fresh(&solution) || !is_fresh(&challenge) {
        return deny(format!(
            "feature \"{feature}\" has {rejections} recorded CHANGES_REQUESTED — produce a NEW solution_{feature}.md and its challenge (solution_review_{feature}.md), written after the latest rejection pair, before the next dispatch, skill `plan-advanced`."
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Openings

/// `VERIFY_CLAUSE`: `verify:\s+(`+)(.+?)\1\s+(?:→|->)\s+(\S.*)$`, matched like a backtracking
/// engine (the backreference rules out the `regex` crate). Returns `(command, expected)`.
fn verify_clause(text: &str, p: &Patterns) -> Option<(String, String)> {
    let head = p.verify_head.find(text)?;
    let rest = &text[head.end()..];
    let run = rest.bytes().take_while(|b| *b == b'`').count();
    for n in (1..=run).rev() {
        let body = &rest[n..];
        let fence = "`".repeat(n);
        for (index, ch) in body.char_indices() {
            if matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                break;
            }
            let end = index + ch.len_utf8();
            if !body[end..].starts_with(&fence) {
                continue;
            }
            if let Some(c) = p.verify_tail.captures(&body[end + n..]) {
                let expected = c.get(1)?.as_str().to_owned();
                return Some((body[..end].to_owned(), expected));
            }
        }
    }
    None
}

fn doctrine_is_stale(cwd: &str) -> bool {
    ["CLAUDE.md", "AGENTS.md"].iter().any(|name| {
        fs::read(Path::new(cwd).join(name))
            .is_ok_and(|b| String::from_utf8_lossy(&b).contains("`nivel-0: <path>`"))
    })
}

fn config_strings(config: &Config, section: &str, key: &str) -> Option<Vec<String>> {
    let JsValue::Array(items) = member(member(&config.data, section)?, key)? else {
        return None;
    };
    items
        .iter()
        .map(|v| match v {
            JsValue::String(s) => s.to_rust(),
            _ => None,
        })
        .collect()
}

#[allow(
    clippy::too_many_arguments,
    reason = "a literal port of evaluateNivel0's parameters"
)]
fn evaluate_nivel0(
    cwd: &str,
    config: &Config,
    raw_path: &str,
    raw_feature: Option<&str>,
    dispatch_feature: Option<&str>,
    ctx: &Context<'_>,
    p: &Patterns,
) -> R<()> {
    let tail = raw_feature.unwrap_or("");
    let (feature, verify) = match tail.find('|') {
        None => (js_trim(tail), None),
        Some(bar) => (js_trim(&tail[..bar]), Some(js_trim(&tail[bar + 1..]))),
    };
    if !p.feature_slug.is_match(feature) {
        let stale = if doctrine_is_stale(cwd) {
            " The rendered doctrine is outdated: run `navori render --apply`."
        } else {
            ""
        };
        return deny(format!(
            "`nivel-0:` needs a feature — open with {NIVEL0_FORM}.{stale}"
        ));
    }
    if let Some(dispatch) = dispatch_feature.filter(|d| *d != feature) {
        return deny(format!(
            "dispatch feature \"{dispatch}\" does not match nivel-0 feature \"{feature}\"."
        ));
    }
    let clause = verify.and_then(|v| verify_clause(v, p));
    let Some((_, expected)) = clause.filter(|(c, _)| !js_trim(c).is_empty()) else {
        return deny(format!(
            "`nivel-0:` needs a verification criterion (R28) — open with {NIVEL0_FORM}; `<expected>` may be structured or free text and must not be empty."
        ));
    };
    match parse_expected(&expected) {
        None => return delegate("expected clause the port cannot parse"),
        Some(Expected::Invalid(reason)) => {
            return deny(format!(
                "`nivel-0:` invalid structured expected — {reason}."
            ));
        }
        Some(_) => {}
    }
    let root = resolve_state_root(cwd, feature, None, ctx, p)?;
    let Some(draft_signals) =
        read_draft_signals(&root.artifact(&format!("workplan_{feature}.json"))?)?
    else {
        return deny(format!(
            "feature \"{feature}\" already has a workplan — open with `workplan: {feature}`, not nivel-0."
        ));
    };
    let files: Vec<String> = raw_path
        .split(',')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    if files.is_empty() {
        return deny(format!("`nivel-0:` has no path — open with {NIVEL0_FORM}."));
    }
    if let Some(unsafe_path) = files.iter().find(|f| {
        let n = normalize_repo_path(f);
        n.absolute || n.escapes
    }) {
        return deny(format!(
            "`nivel-0:` path \"{unsafe_path}\" is absolute or climbs out with `..` — use repo-relative paths."
        ));
    }
    let critical = config_strings(config, "project", "criticalPaths");
    if matches_critical_paths(&files, critical.as_deref().unwrap_or_default()) {
        return deny(format!(
            "`nivel-0: {raw_path}` touches a critical path (project.criticalPaths) — level 0 is not allowed; run `navori plan classify <feature>` and produce a workplan."
        ));
    }
    let input = ClassifyInput {
        files,
        critical_paths: critical.unwrap_or_default(),
        local_skill_ids: config_strings(config, "project", "localSkills")
            .map(|ids| ids.into_iter().collect()),
        ..declared_flags_from_signals(&draft_signals)
    };
    let Some(result) = classify(&input) else {
        return delegate("classify rules failed to compile");
    };
    if result.level != 0 {
        return deny(format!(
            "`nivel-0: {raw_path}` is not confirmed by classify (computed level {}, score {}) — run `navori plan classify <feature>`, then produce a workplan with skill `plan-simple` (level 1) or `plan-advanced` (level 2).",
            result.level, result.score
        ));
    }
    no_rejections(&root, feature, 0, None, ctx, p)
}

/// `evaluateWorkplan`.
#[allow(
    clippy::too_many_arguments,
    reason = "the TS signature plus the acknowledgement capture"
)]
fn evaluate_workplan(
    root: &StateRoot,
    feature: &str,
    config: &Config,
    spec: bool,
    warnings: &mut Vec<String>,
    ctx: &Context<'_>,
    p: &Patterns,
    mut ack: Option<&mut Cap>,
) -> R<u8> {
    let path = root.artifact(&format!("workplan_{feature}.json"))?;
    if !exists(&path) {
        return deny(format!(
            "no workplan at {} — write the draft and run `navori plan render {feature}` then `navori plan check {feature}`, skill `plan-simple` (level 1) or `plan-advanced` (level 2).",
            path.display()
        ));
    }
    let text = match snapshot(&path) {
        Ok(Some(text)) => text,
        Ok(None) => return delegate("workplan vanished"),
        // The TS reads and parses in one `try`: a throw becomes the "not valid JSON" denial.
        Err(Unreadable::Unsafe) => {
            return deny(format!(
                "{} is not valid JSON ({}) — fix it and run `navori plan check {feature}`.",
                path.display(),
                unsafe_state_message(&path)
            ));
        }
        Err(Unreadable::Other(why)) => return delegate(why),
    };
    let acknowledging = ack.as_deref().is_some_and(|cap| cap.acknowledging);
    if let Some(cap) = ack.as_deref_mut() {
        cap.files
            .push((path.to_string_lossy().into_owned(), Some(text.clone())));
    }
    let raw = match js_json::parse_checked(&text) {
        Ok(raw) => raw,
        Err(js_json::ParseFailure::Invalid(_)) => {
            let Some(message) = crate::v8_json::error_message(&text) else {
                return delegate("workplan JSON error message");
            };
            return deny(format!(
                "{} is not valid JSON ({message}) — fix it and run `navori plan check {feature}`.",
                path.display()
            ));
        }
        Err(js_json::ParseFailure::Unmodeled) => {
            return delegate("workplan JSON the port cannot model");
        }
    };
    let project = ProjectContext {
        critical_paths: config_strings(config, "project", "criticalPaths"),
        local_skill_ids: config_strings(config, "project", "localSkills"),
    };
    let (level, declared) = match check_workplan_report(&raw, feature, &project) {
        CheckReport::Ok { level, feature } => (level, feature),
        CheckReport::Failed(findings) => {
            let lines: Vec<String> = findings
                .iter()
                .map(|(rule, message)| format!("{rule}: {message}"))
                .collect();
            return deny(format!(
                "`navori plan check {feature}` fails:\n{}\nFix it, then re-run `navori plan check {feature}` — skill `plan-simple`/`plan-advanced`.",
                lines.join("\n")
            ));
        }
        CheckReport::NeedsTs => return delegate("workplan check output the port cannot model"),
    };
    // `checkLevel` re-reads the config through `projectClassifyContext`, warnings included.
    warnings.extend(config.warnings.iter().cloned());
    if spec && (level != 3 || declared != feature) {
        return deny(format!(
            "spec dispatch requires workplan feature \"{feature}\" and level 3."
        ));
    }
    if declared != feature {
        return deny("workplan feature does not match opening");
    }
    if !acknowledging {
        no_rejections(root, feature, level, ack, ctx, p)?;
    }
    Ok(level)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the TS signature plus the acknowledgement capture"
)]
fn evaluate_spec(
    root: &StateRoot,
    config: &Config,
    (spec, delivery, milestone): (&str, &str, &str),
    feature: &str,
    warnings: &mut Vec<String>,
    ctx: &Context<'_>,
    p: &Patterns,
    mut ack: Option<&mut Cap>,
) -> R<u8> {
    let specs_dir = match member(&config.data, "sdd").and_then(|s| member(s, "specsDir")) {
        Some(JsValue::String(s)) => match s.to_rust() {
            Some(dir) => dir,
            None => return delegate("specsDir with a lone surrogate"),
        },
        None | Some(JsValue::Undefined | JsValue::Null) => "specs".to_owned(),
        Some(_) => return delegate("specsDir of another type"),
    };
    let cwd = root.cwd.to_string_lossy();
    let dir = match locate_spec_dir(&cwd, &specs_dir, spec) {
        None => return delegate("spec name pattern failed to compile"),
        Some(Err(why)) => return deny(why),
        Some(Ok(dir)) => dir,
    };
    let tasks_path = format!("{dir}/tasks.md");
    let snapshot = read_snapshot(Path::new(&tasks_path))?;
    if let Some(cap) = ack.as_deref_mut() {
        cap.files.push((tasks_path.clone(), snapshot.clone()));
    }
    let text = snapshot.unwrap_or_default();
    let Some(tasks) = parse_tasks(&text) else {
        return delegate("tasks patterns failed to compile");
    };
    if !tasks.deliveries_format
        || tasks.malformed > 0
        || tasks.orphan_tasks > 0
        || tasks.orphan_criteria > 0
    {
        return deny(format!(
            "{tasks_path} must use deliveries without malformed or orphan items."
        ));
    }
    let deliveries: Vec<_> = tasks
        .deliveries
        .iter()
        .filter(|d| d.id == delivery)
        .collect();
    let [only] = deliveries.as_slice() else {
        return deny(format!(
            "{tasks_path} must contain exactly one {delivery} delivery."
        ));
    };
    if only.milestones.iter().filter(|m| *m == milestone).count() != 1 {
        return deny(format!(
            "{tasks_path} must contain exactly one {milestone} milestone in {delivery}."
        ));
    }
    evaluate_workplan(root, feature, config, true, warnings, ctx, p, ack)
}

// ---------------------------------------------------------------------------------------------
// Acknowledgement front

/// What `acknowledgePlanEscalation` validates before the escalation itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckScope {
    /// `root.cwd`.
    pub cwd: String,
    /// `root.path`, the feature's state directory.
    pub state: String,
    /// The workplan's level.
    pub level: u8,
    /// `context.files`: the config, the spec's `tasks.md` and the workplan, as read.
    pub files: Vec<(String, Option<String>)>,
}

/// The front of `acknowledgePlanEscalation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckFront {
    Scope(AckScope),
    /// The message it throws.
    Deny(String),
    Delegate,
}

/// `acknowledgePlanEscalation(cwd, feature, opening, ...)` up to the escalation: the state root,
/// the config snapshot, `planTiers`, the exact opening and the normal workplan/spec gate.
#[must_use]
pub fn acknowledge_front(cwd: &str, feature: &str, opening: &str, ctx: &Context<'_>) -> AckFront {
    let Some(p) = PATTERNS.as_ref() else {
        return AckFront::Delegate;
    };
    let run = || -> R<AckScope> {
        let root = resolve_state_root(cwd, feature, None, ctx, p)?;
        let config_path = root.cwd.join("navori.config.json");
        let snapshot = read_snapshot(&config_path)?;
        let Some(bytes) = snapshot.as_ref() else {
            let path = config_path.display();
            return deny(format!(
                "Cannot read {path}: ENOENT: no such file or directory, open '{path}'"
            ));
        };
        let config = config::read(bytes.as_bytes())
            .or_else(|_| delegate("config outside the ported model"))?;
        if !config.warnings.is_empty() {
            return delegate("config warnings print once per read");
        }
        let plan_tiers = member(&config.data, "harness").and_then(|h| member(h, "planTiers"));
        if !matches!(plan_tiers, Some(JsValue::Bool(true))) {
            return deny("plan tiers must be enabled for escalation acknowledgement");
        }
        let spec = p.spec.captures(opening);
        let group = |c: &regex::Captures<'_>, i: usize| {
            c.get(i).map(|m| m.as_str().to_owned()).unwrap_or_default()
        };
        let spec_feature = spec
            .as_ref()
            .map(|s| format!("{}-e{}", group(s, 1), group(s, 2)));
        if opening != format!("workplan: {feature}") && spec_feature.as_deref() != Some(feature) {
            return deny("exact normal dispatch opening required");
        }
        let mut cap = Cap {
            files: vec![(config_path.to_string_lossy().into_owned(), snapshot)],
            opening: opening.to_owned(),
            acknowledging: true,
            binding: None,
        };
        let mut warnings = Vec::new();
        let level = match &spec {
            Some(s) => {
                let delivery = format!("E{}", group(s, 2));
                let milestone = format!("M{}", group(s, 3));
                let name = group(s, 1);
                let target = (name.as_str(), delivery.as_str(), milestone.as_str());
                evaluate_spec(
                    &root,
                    &config,
                    target,
                    feature,
                    &mut warnings,
                    ctx,
                    p,
                    Some(&mut cap),
                )?
            }
            None => evaluate_workplan(
                &root,
                feature,
                &config,
                false,
                &mut warnings,
                ctx,
                p,
                Some(&mut cap),
            )?,
        };
        Ok(AckScope {
            cwd: root.cwd.to_string_lossy().into_owned(),
            state: root.path.to_string_lossy().into_owned(),
            level,
            files: cap.files,
        })
    };
    match run() {
        Ok(scope) => AckFront::Scope(scope),
        Err(Stop::Deny(reason)) => AckFront::Deny(reason),
        Err(Stop::Delegate(_)) => AckFront::Delegate,
    }
}

/// `Date.parse(text)` for the ISO date-times the gate log records (`Z` or `+HH:MM`).
#[must_use]
pub fn iso_date_ms(text: &str) -> Option<f64> {
    iso_ms(text, PATTERNS.as_ref()?)
}

// ---------------------------------------------------------------------------------------------
// Entry

/// What `readConfig` throws for text `JSON.parse` rejects, with the gate's fix hint.
fn invalid_config_json(path: &Path, bytes: &[u8]) -> R<String> {
    let text = std::str::from_utf8(bytes).unwrap_or_default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(message) = crate::v8_json::error_message(text) else {
        return delegate("config JSON error message");
    };
    Ok(format!(
        "Invalid JSON in {}: {message} — fix navori.config.json, or update navori if the config is newer than the binary.",
        path.display()
    ))
}

/// `configRoot`: the Git toplevel of `cwd`, or `cwd` outside a checkout.
fn config_root(cwd: &str, ctx: &Context<'_>) -> String {
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .env_clear()
        .envs(ctx.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let top = js_trim(&String::from_utf8_lossy(&out.stdout)).to_owned();
            if top.is_empty() { cwd.to_owned() } else { top }
        }
        _ => cwd.to_owned(),
    }
}

/// `evaluatePlanGate` over the raw stdin bytes, with the Codex claim on an allow.
#[must_use]
pub fn evaluate(stdin: &[u8], force_codex: bool, ctx: &Context<'_>) -> Decision {
    let mut warnings = Vec::new();
    let outcome = match run(stdin, force_codex, ctx, &mut warnings) {
        Ok(()) => Outcome::Allow,
        Err(Stop::Deny(reason)) => Outcome::Deny(reason),
        Err(Stop::Delegate(why)) => Outcome::Delegate(why),
    };
    Decision { outcome, warnings }
}

fn run(stdin: &[u8], force_codex: bool, ctx: &Context<'_>, warnings: &mut Vec<String>) -> R<()> {
    let Some(p) = PATTERNS.as_ref() else {
        return delegate("gate patterns failed to compile");
    };
    // `readFileSync(0, "utf8")` replaces invalid bytes; `JSON.parse` errors are not modelled.
    let Ok(text) = std::str::from_utf8(stdin) else {
        return delegate("stdin is not UTF-8");
    };
    // `UNREADABLE_PAYLOAD`: text `JSON.parse` rejects. A text only this parser rejects is not
    // that, and stops unmodeled.
    let (raw, parsed) = match js_json::parse_checked(text) {
        Ok(raw) => {
            let parsed = parse_payload(&raw, force_codex)?;
            (raw, parsed)
        }
        Err(js_json::ParseFailure::Invalid(_)) => (JsValue::Null, Err("payload is not valid JSON")),
        Err(js_json::ParseFailure::Unmodeled) => {
            return delegate("payload is not JSON the port models");
        }
    };
    if let Ok(payload) = &parsed
        && !is_implementer_spawn(payload.role.as_deref(), payload.codex, p)
    {
        return Ok(());
    }
    let cwd = match string_member(&raw, "cwd")? {
        Some(cwd) if !cwd.is_empty() => cwd,
        _ => ctx.process_cwd.to_string_lossy().into_owned(),
    };
    let config_path = Path::new(&config_root(&cwd, ctx)).join("navori.config.json");
    if !exists(&config_path) {
        return Ok(());
    }
    let snapshot_path = Path::new(&cwd).join("navori.config.json");
    let snapshot = read_snapshot(&snapshot_path)?;
    let Ok(bytes) = fs::read(&config_path) else {
        return delegate("unreadable config");
    };
    let config = match config::read(&bytes) {
        Ok(config) => config,
        Err(config::Delegate::Json) => return deny(invalid_config_json(&config_path, &bytes)?),
        Err(_) => return delegate("config outside the ported model"),
    };
    warnings.extend(config.warnings.iter().cloned());
    if read_snapshot(&snapshot_path)? != snapshot {
        return deny("configuration changed during validation");
    }
    let plan_tiers = member(&config.data, "harness").and_then(|h| member(h, "planTiers"));
    if !matches!(plan_tiers, Some(JsValue::Bool(true))) {
        return Ok(());
    }
    checkout(&cwd, ctx)?;
    let payload = match parsed {
        Ok(payload) => payload,
        Err(problem) => return deny(format!("the hook payload is unreadable ({problem}).")),
    };
    let session = payload
        .session_id
        .as_deref()
        .filter(|s| p.spawn_id.is_match(s));

    let prompt = payload.prompt.as_deref().unwrap_or("");
    let mut first_line = js_trim(prompt.split('\n').next().unwrap_or("")).to_owned();
    let mut consume: Option<(PathBuf, String)> = None;
    let mut dispatch_feature: Option<String> = None;
    if payload.codex && (first_line.is_empty() || p.encrypted.is_match(&first_line)) {
        let hit = read_dispatch(&cwd, session, ctx, p)?;
        first_line = js_trim(hit.opening.split('\n').next().unwrap_or("")).to_owned();
        consume = Some((hit.file, hit.raw));
        dispatch_feature = Some(hit.feature);
    }
    let mut cap = Cap {
        files: vec![(
            snapshot_path.to_string_lossy().into_owned(),
            snapshot.clone(),
        )],
        opening: first_line.clone(),
        acknowledging: false,
        binding: None,
    };
    let workplan = p.workplan.captures(&first_line);
    let nivel0 = p.nivel0.captures(&first_line);
    let spec = p.spec.captures(&first_line);
    let group = |c: &regex::Captures<'_>, i: usize| c.get(i).map(|m| m.as_str().to_owned());
    let feature = match (&spec, &workplan) {
        (Some(s), _) => Some(format!(
            "{}-e{}",
            group(s, 1).unwrap_or_default(),
            group(s, 2).unwrap_or_default()
        )),
        (None, Some(w)) => group(w, 1),
        (None, None) => None,
    };
    if workplan.is_none() && nivel0.is_none() && spec.is_none() {
        return deny(NO_OPENING_LINE_REASON);
    }
    if let Some(n) = &nivel0 {
        let path = group(n, 1).unwrap_or_default();
        let rest = group(n, 2);
        evaluate_nivel0(
            &cwd,
            &config,
            &path,
            rest.as_deref(),
            dispatch_feature.as_deref(),
            ctx,
            p,
        )?;
    } else {
        let feature = feature.clone().unwrap_or_default();
        let root = resolve_state_root(&cwd, &feature, None, ctx, p)?;
        if let Some(s) = &spec {
            if let Some(d) = dispatch_feature.as_deref().filter(|d| *d != feature) {
                return deny(format!(
                    "dispatch feature \"{d}\" does not match spec delivery \"{feature}\"."
                ));
            }
            let delivery = format!("E{}", group(s, 2).unwrap_or_default());
            let milestone = format!("M{}", group(s, 3).unwrap_or_default());
            let name = group(s, 1).unwrap_or_default();
            let target = (name.as_str(), delivery.as_str(), milestone.as_str());
            evaluate_spec(
                &root,
                &config,
                target,
                &feature,
                warnings,
                ctx,
                p,
                Some(&mut cap),
            )?;
        } else {
            evaluate_workplan(
                &root,
                &feature,
                &config,
                false,
                warnings,
                ctx,
                p,
                Some(&mut cap),
            )?;
        }
    }
    let binding = cap.binding.take();
    match consume {
        // `claimDispatch(.., burn)`: a Codex dispatch burns the escalation between the claim and
        // the removal of the marker.
        Some((file, raw)) => {
            if let Some(reason) = claim_dispatch(&file, &raw, binding.as_ref(), ctx)? {
                return deny(reason);
            }
        }
        None => {
            if let Some(binding) = &binding {
                burn_escalation(binding, &|| true)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{PATTERNS, iso_ms, verify_clause};

    #[test]
    fn iso_and_verify_follow_the_ts_regexes() {
        let Some(p) = PATTERNS.as_ref() else {
            panic!("gate patterns must compile");
        };
        assert_eq!(iso_ms("1970-01-01T00:00:00Z", p), Some(0.0));
        assert_eq!(
            iso_ms("2026-10-03T20:27:54.004865+00:00", p),
            Some(1_791_059_274_004.0)
        );
        assert_eq!(
            iso_ms("2026-10-03T22:27:54.5+02:00", p),
            Some(1_791_059_274_500.0)
        );
        assert!(iso_ms("2024-02-29T00:00:00Z", p).is_some());
        for bad in [
            "2023-02-29T00:00:00Z",
            "2026-10-03T24:00:00Z",
            "2026-10-03T20:27Z",
            "2026-10-03 20:27:54Z",
        ] {
            assert_eq!(iso_ms(bad, p), None, "{bad}");
        }
        let v = |t: &str| verify_clause(t, p);
        assert_eq!(
            v("verify: `bun x` → exit 0"),
            Some(("bun x".into(), "exit 0".into()))
        );
        assert_eq!(
            v("verify: ``a ` b`` -> ok"),
            Some(("a ` b".into(), "ok".into()))
        );
        assert_eq!(
            v("verify: `a|b` → x → y"),
            Some(("a|b".into(), "x → y".into()))
        );
        assert_eq!(v("verify: ``x` → y"), Some(("`x".into(), "y".into())));
        assert_eq!(v("verify:`a` → x"), None);
        assert_eq!(v("verify: `a` →"), None);
        assert_eq!(v("verify: `` → x"), None);
    }

    use super::{Context, Outcome, evaluate};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const CONFIG: &str =
        r#"{"name":"x","engines":["claude"],"preset":"custom","harness":{"planTiers":true}}"#;

    /// A `git init` checkout with `planTiers` on, under the system temp dir.
    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-gate-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap_or_default();
        let dir = crate::platform::paths::canonical_path(&dir).unwrap_or(dir);
        let git = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&dir)
            .status();
        assert!(git.is_ok_and(|s| s.success()), "git init");
        fs::write(dir.join("navori.config.json"), CONFIG).unwrap_or_default();
        dir
    }

    fn denial(root: &Path, role: &str, prompt: &str, codex: bool) -> Option<String> {
        let payload = serde_json::json!({
            "cwd": root.to_string_lossy(),
            "tool_input": { "subagent_type": role, "prompt": prompt },
        });
        let env: Vec<_> = std::env::vars_os().collect();
        let ctx = Context {
            process_cwd: root,
            env: &env,
            now_ms: 1.0e12,
            pid: std::process::id(),
        };
        match evaluate(payload.to_string().as_bytes(), codex, &ctx).outcome {
            Outcome::Deny(reason) => Some(reason),
            Outcome::Allow => None,
            Outcome::Delegate(why) => Some(format!("DELEGATE {why}")),
        }
    }

    const WORKPLAN: &str = r#"{"feature":"demo","level":1,"classification":{"score":0,"level":0,"signals":[]},"objective":"o","acceptance":[{"id":"A1","description":"d","command":"c","expected":"exit 0"}],"progress":{"A1":"pendiente"}}"#;

    #[test]
    fn two_legacy_roots_for_one_feature_are_the_ts_denial() {
        let root = repo("legacy2");
        for dir in [".claude/progress", ".codex/progress"] {
            fs::create_dir_all(root.join(dir)).unwrap_or_default();
            fs::write(root.join(dir).join("workplan_demo.json"), WORKPLAN).unwrap_or_default();
        }
        assert_eq!(
            denial(&root, "implementer", "workplan: demo", false).as_deref(),
            Some("multiple legacy state roots match feature \"demo\"; pass --dir explicitly")
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_state_directory_is_the_ts_denial() {
        let root = repo("symlinked-dir");
        let elsewhere = repo("symlinked-dir-target");
        std::os::unix::fs::symlink(&elsewhere, root.join(".claude")).unwrap_or_default();
        assert_eq!(
            denial(&root, "implementer", "workplan: demo", false).as_deref(),
            Some("state directory contains a symlink: .claude/progress")
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_symlinked_artifact_is_the_ts_denial() {
        let root = repo("symlinked-artifact");
        let handoffs = root.join(".navori/state/handoffs");
        fs::create_dir_all(&handoffs).unwrap_or_default();
        let target = root.join("elsewhere.json");
        fs::write(&target, WORKPLAN).unwrap_or_default();
        std::os::unix::fs::symlink(&target, handoffs.join("workplan_demo.json"))
            .unwrap_or_default();
        assert_eq!(
            denial(&root, "implementer", "workplan: demo", false).as_deref(),
            Some("state artifact escapes checkout: workplan_demo.json")
        );
    }

    #[test]
    fn an_unsafe_workplan_is_denied_as_invalid_json_with_the_state_message() {
        let root = repo("unsafe-workplan");
        let handoffs = root.join(".navori/state/handoffs");
        fs::create_dir_all(handoffs.join("workplan_demo.json")).unwrap_or_default();
        // The message spells the path the way the gate builds it (`contained_dir`).
        let path = crate::state_root::contained_dir(&root, ".navori/state/handoffs")
            .unwrap_or(handoffs)
            .join("workplan_demo.json");
        assert_eq!(
            denial(&root, "implementer", "workplan: demo", false),
            Some(format!(
                "{p} is not valid JSON (unsafe or oversized plan state: {p}) — fix it and run `navori plan check demo`.",
                p = path.display()
            ))
        );
    }

    #[test]
    fn the_role_is_lowercased_like_js_for_any_script() {
        let root = repo("role");
        // A non-ASCII role is never `implementer` on Claude: not gated, no stop.
        assert_eq!(denial(&root, "Épico", "no opening", false), None);
        assert_eq!(denial(&root, "İMPLEMENTER", "no opening", false), None);
        // Codex gates every role outside the read-only list, so a Spanish role reaches the gate.
        assert!(
            denial(&root, "Revisión", "no opening", true)
                .is_some_and(|reason| reason.starts_with("the encargo does not open with"))
        );
        // ASCII casing still maps to the implementer role.
        assert!(denial(&root, "IMPLEMENTER", "no opening", false).is_some());
    }

    #[test]
    fn an_invalid_config_is_the_ts_denial_with_the_v8_message() {
        let root = repo("config-json");
        fs::write(root.join("navori.config.json"), "{ not json").unwrap_or_default();
        assert_eq!(
            denial(&root, "implementer", "x", false),
            Some(format!(
                "Invalid JSON in {}: Expected property name or '}}' in JSON at position 2 (line 1 column 3) — fix navori.config.json, or update navori if the config is newer than the binary.",
                root.join("navori.config.json").display()
            ))
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_checkout_refusal_carries_the_ts_text() {
        let root = repo("checkout");
        let alias = std::env::temp_dir().join(format!("navori-gate-alias-{}", std::process::id()));
        let _ = fs::remove_file(&alias);
        std::os::unix::fs::symlink(&root, &alias).unwrap_or_default();
        let payload = serde_json::json!({
            "cwd": alias.to_string_lossy(),
            "tool_input": { "subagent_type": "implementer", "prompt": "workplan: demo" },
        });
        let env: Vec<_> = std::env::vars_os().collect();
        let ctx = Context {
            process_cwd: &root,
            env: &env,
            now_ms: 1.0e12,
            pid: std::process::id(),
        };
        assert_eq!(
            evaluate(payload.to_string().as_bytes(), false, &ctx).outcome,
            Outcome::Deny(format!(
                "symlinked --cwd is not allowed: {}",
                alias.display()
            ))
        );
        let _ = fs::remove_file(&alias);
    }
}
