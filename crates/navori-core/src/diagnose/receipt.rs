//! The publication receipt check (`lib/diagnose/receipt.ts`, spec 0060 T10/T11): the evidence
//! identity (`evidenceIdentity`) and `checkReceipt` in its read-only mode, the one `plan resume`
//! uses. The writing `check` (it fetches and writes git objects, spec 0070 T4) shares the same
//! body; `sign` lives in [`super::receipt_sign`].
//!
//! Git runs through a [`ProcessRunner`] (D42) with the TS's flags. A failure whose message is
//! git's stderr (which the runner does not carry) or Node's is [`Unmodeled`], and the caller
//! hands the command to the TS.

use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

use regex::Regex;
use sha2::{Digest, Sha256};

use crate::content_identity::{self, hex};
use crate::handoff::Unmodeled;
use crate::handoff::review_evidence::{EvidenceOptions, codex_thread, review_evidence_warning};
use crate::js_json::{JsObject, JsValue};
use crate::posix::{js_trim, relative, resolve};
use crate::process::{Env, ProcessRunner, Request};
use crate::state_files::{Refusal, StateRoot, artifact_path, plan_state_dirs, resolve_state_root};

/// `LOCKFILES` (`lib/diagnose/detect.ts`), in its order.
pub const LOCKFILES: [&str; 5] = [
    "pnpm-lock.yaml",
    "bun.lockb",
    "bun.lock",
    "yarn.lock",
    "package-lock.json",
];

/// The `gate=` of a receipt signed after a scoped cycle.
pub(super) const SCOPED_GATE: &str = "scoped";

/// `PROGRESS_DIRS` (`primitives/progress-dirs.ts`).
pub(super) const PROGRESS_DIRS: [&str; 4] = [
    ".claude/progress/",
    ".codex/progress/",
    ".navori/state/",
    "progress/",
];

/// The `gate=` of a receipt whose full gate is the CI run (`receipt ci`).
pub(super) const CI_GATE: &str = "ci";

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `EvidenceIdentity`: sha256 of the gate command and of the lockfile payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceIdentity {
    /// `sha256(gate)`.
    pub gate: String,
    /// `sha256(inputsPayload(cwd))`.
    pub inputs: String,
}

/// `evidenceIdentity(cwd, gate)`.
///
/// # Errors
/// [`Unmodeled`] where the TS throws (a lockfile it cannot read): Node's message.
pub fn evidence_identity(cwd: &Path, gate: &str) -> Result<EvidenceIdentity, Unmodeled> {
    let mut payload = String::new();
    for name in LOCKFILES {
        let path = cwd.join(name);
        if std::fs::metadata(&path).is_err() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|_| Unmodeled)?;
        payload.push_str(&format!("{name}\0{}\n", sha256(&bytes)));
    }
    Ok(EvidenceIdentity {
        gate: sha256(gate.as_bytes()),
        inputs: sha256(payload.as_bytes()),
    })
}

/// Why a branch's `qualityGate.full` is not the base's (#2110).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateMismatch {
    /// The branch did not touch the gate; the base moved after the fork. Updating the branch fixes it.
    BaseMoved,
    /// The branch itself changed or removed the gate: only the owner merges that.
    BranchChanged,
}

/// The gate a full receipt proves (#2110): the base's. `base` and `fork` are `qualityGate.full` at
/// the base tip and at the fork point (`None` when absent), `working` the branch's. A base without
/// a gate leaves the branch's to govern (a PR may add one); equal gates are the same gate; any
/// other difference is a [`GateMismatch`], told apart by whether the branch still has the fork
/// point's gate. `fork` is only called on a difference; its error (an unreadable fork) is the
/// caller's. Blank text counts as no gate.
///
/// # Errors
/// `E` from `fork`.
pub fn governing_full_gate<E>(
    base: Option<&str>,
    working: &str,
    fork: impl FnOnce() -> Result<Option<String>, E>,
) -> Result<Result<String, GateMismatch>, E> {
    let text = |gate: Option<&str>| match gate {
        Some(gate) if !js_trim(gate).is_empty() => gate.to_owned(),
        _ => String::new(),
    };
    let base = text(base);
    let working = text(Some(working));
    if base.is_empty() || base == working {
        return Ok(Ok(working));
    }
    Ok(Err(if text(fork()?.as_deref()) == working {
        GateMismatch::BaseMoved
    } else {
        GateMismatch::BranchChanged
    }))
}

/// One `drift` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    pub path: String,
    /// `null` for a `reappeared` path.
    pub blob: Option<String>,
    /// `changed`, `missing` or `reappeared`.
    pub kind: &'static str,
}

/// `ReceiptResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptResult {
    pub target: String,
    pub target_sha: Option<String>,
    pub head_sha: Option<String>,
    /// `ok`, `findings` or `error`.
    pub status: &'static str,
    pub uncovered: Vec<String>,
    pub drift: Vec<Drift>,
    pub fresh: bool,
    pub stale: Vec<&'static str>,
    pub consumed: bool,
    /// `full`, `scoped`, `ci` or `null`.
    pub gate_kind: Option<&'static str>,
    pub error: Option<String>,
}

fn opt_string(value: Option<&String>) -> JsValue {
    value.map_or(JsValue::Null, |v| JsValue::string(v))
}

impl ReceiptResult {
    pub(super) fn error(target: &str, message: String) -> Self {
        Self {
            target: target.to_owned(),
            target_sha: None,
            head_sha: None,
            status: "error",
            uncovered: Vec::new(),
            drift: Vec::new(),
            fresh: false,
            stale: Vec::new(),
            consumed: false,
            gate_kind: None,
            error: Some(message),
        }
    }

    /// The exit code `checkReceipt` pairs with this result.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self.status {
            "ok" => 0,
            "findings" => 2,
            _ => 1,
        }
    }

    /// The object `checkReceipt` returns as `result`, in its key order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let mut o = JsObject::new();
        o.insert("formatVersion", JsValue::Number(1.0));
        o.insert("target", JsValue::string(&self.target));
        o.insert("targetSha", opt_string(self.target_sha.as_ref()));
        o.insert("headSha", opt_string(self.head_sha.as_ref()));
        o.insert("status", JsValue::string(self.status));
        o.insert(
            "uncovered",
            JsValue::Array(self.uncovered.iter().map(|p| JsValue::string(p)).collect()),
        );
        let drift = self
            .drift
            .iter()
            .map(|d| {
                let mut e = JsObject::new();
                e.insert("path", JsValue::string(&d.path));
                e.insert("blob", opt_string(d.blob.as_ref()));
                e.insert("kind", JsValue::string(d.kind));
                JsValue::Object(e)
            })
            .collect();
        o.insert("drift", JsValue::Array(drift));
        o.insert("fresh", JsValue::Bool(self.fresh));
        o.insert(
            "stale",
            JsValue::Array(self.stale.iter().map(|s| JsValue::string(s)).collect()),
        );
        o.insert("consumed", JsValue::Bool(self.consumed));
        o.insert(
            "gateKind",
            self.gate_kind.map_or(JsValue::Null, JsValue::string),
        );
        o.insert("error", opt_string(self.error.as_ref()));
        JsValue::Object(o)
    }
}

/// The inputs of a read-only `checkReceipt`.
#[derive(Clone, Copy)]
pub struct CheckOptions<'a> {
    /// `cwd` as the TS received it.
    pub cwd: &'a str,
    /// The process directory `cwd` resolves against.
    pub process_cwd: &'a str,
    pub feature: &'a str,
    pub target: &'a str,
    pub dir: &'a str,
    /// `qualityGate.full`; `""` when none is configured.
    pub gate: &'a str,
    pub include_consumed: bool,
    /// The shared absolute deadline, if any.
    pub deadline: Option<Instant>,
    /// `currentContent` for the review correlation.
    pub current_content: Option<&'a Result<content_identity::Identity, content_identity::Failure>>,
    pub runner: &'a dyn ProcessRunner,
    pub env: &'a Env,
}

/// Why a step stopped: a message the TS puts in `result.error`, or [`Unmodeled`].
pub(super) enum Stop {
    Message(String),
    Unmodeled,
}

impl From<Unmodeled> for Stop {
    fn from(_: Unmodeled) -> Self {
        Self::Unmodeled
    }
}

pub(super) fn refusal(r: Refusal) -> Stop {
    match r {
        Refusal::Message(m) => Stop::Message(m),
        Refusal::Unmodeled => Stop::Unmodeled,
    }
}

pub(super) type Step<T> = Result<T, Stop>;

/// `git(cwd, args, nul, deadline)`: an `Err` is any throw, so callers that catch it can.
pub(super) struct Git<'a> {
    cwd: &'a Path,
    runner: &'a dyn ProcessRunner,
    env: Vec<(OsString, OsString)>,
    has_path: bool,
    deadline: Option<Instant>,
}

impl<'a> Git<'a> {
    pub(super) fn new(cwd: &'a Path, options: &CheckOptions<'a>) -> Self {
        let has_path = options
            .env
            .iter()
            .any(|(k, v)| k == "PATH" && !v.is_empty());
        let mut env: Vec<_> = options
            .env
            .iter()
            .filter(|(k, _)| k != "GIT_OPTIONAL_LOCKS")
            .cloned()
            .collect();
        env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
        Self {
            cwd,
            runner: options.runner,
            env,
            has_path,
            deadline: options.deadline,
        }
    }

    pub(super) fn run(&self, args: &[&str], nul: bool) -> Step<String> {
        let timeout = match self.deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(Stop::Message("receipt timeout".into()));
                }
                (deadline - now).max(Duration::from_millis(1))
            }
            None => Duration::from_secs(60 * 60),
        };
        if !self.has_path {
            return Err(Stop::Message("git failed: PATH is empty".into()));
        }
        let mut full = vec!["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"];
        full.extend_from_slice(args);
        let output = self
            .runner
            .run(&Request {
                program: "git",
                args: &full,
                cwd: self.cwd,
                env: &self.env,
                input: None,
                timeout,
            })
            .map_err(|_| Stop::Unmodeled)?;
        // The message would carry git's stderr.
        if !output.status.success() {
            return Err(Stop::Unmodeled);
        }
        let text = String::from_utf8(output.stdout).map_err(|_| Stop::Unmodeled)?;
        Ok(if nul { text } else { js_trim(&text).to_owned() })
    }
}

fn paths_from_nul(value: &str) -> Vec<String> {
    value
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `validatePath(cwd, path)`.
pub(super) fn validate_path(cwd: &str, path: &str) -> Step<()> {
    if path.contains(['\n', '\r']) {
        let quoted = JsValue::string(path)
            .stringify(None)
            .ok_or(Stop::Unmodeled)?;
        return Err(Stop::Message(format!(
            "path cannot be represented in receipt: {quoted}"
        )));
    }
    let rel = relative(cwd, &resolve(cwd, path));
    if rel == ".." || rel.starts_with("../") {
        return Err(Stop::Message(format!("path escapes repository: {path}")));
    }
    Ok(())
}

/// `liveBlob(cwd, path, options)`: `--no-filters` when read-only, `-w` (the approved bytes are
/// stored so a later drift can be inspected) otherwise.
pub(super) fn live_blob(git: &Git<'_>, cwd: &str, path: &str, write: bool) -> Step<String> {
    let meta = std::fs::symlink_metadata(resolve(cwd, path)).map_err(|_| Stop::Unmodeled)?;
    if !meta.is_file() {
        return Err(Stop::Message(format!(
            "unsupported non-regular file: {path}"
        )));
    }
    let flag = if write { "-w" } else { "--no-filters" };
    git.run(&["hash-object", flag, "--", path], false)
}

pub(super) struct Inspected {
    pub(super) target_sha: String,
    pub(super) head_sha: String,
    pub(super) paths: Vec<String>,
}

/// `/^:([0-7]{6}) ([0-7]{6}) ([0-9a-f]+) ([0-9a-f]+) ([A-Z])/`.
fn raw_record(record: &str) -> Option<(&str, &str, &str, &str, char)> {
    let rest = record.strip_prefix(':')?;
    let mut parts = rest.splitn(5, ' ');
    let old_mode = parts.next()?;
    let new_mode = parts.next()?;
    let old_blob = parts.next()?;
    let new_blob = parts.next()?;
    let status = parts.next()?.chars().next()?;
    let mode = |m: &str| m.len() == 6 && m.bytes().all(|b| (b'0'..=b'7').contains(&b));
    let blob = |b: &str| !b.is_empty() && b.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    (mode(old_mode)
        && mode(new_mode)
        && blob(old_blob)
        && blob(new_blob)
        && status.is_ascii_uppercase())
    .then_some((old_mode, new_mode, old_blob, new_blob, status))
}

/// `inspect(options)`: with `fetch` (not read-only) an `origin` remote is fetched first. A failed
/// fetch is [`Stop::Unmodeled`]: its message is git's stderr, which the runner drops.
pub(super) fn inspect(git: &Git<'_>, cwd: &str, target: &str, fetch: bool) -> Step<Inspected> {
    let remotes = git.run(&["remote"], false)?;
    let (reference, label) = if remotes.split('\n').any(|r| r == "origin") {
        if fetch {
            git.run(&["fetch", "origin", target], false)?;
        }
        (format!("origin/{target}"), format!("origin/{target}"))
    } else {
        let local = format!("refs/heads/{target}");
        if git
            .run(&["rev-parse", "--verify", "--quiet", &local], false)
            .is_err()
        {
            return Err(Stop::Message(format!(
                "no 'origin' remote and no local branch '{target}': set branchBase (navori configure branch-base <branch>) or pass --target <branch>"
            )));
        }
        let current = git
            .run(&["symbolic-ref", "-q", "--short", "HEAD"], false)
            .unwrap_or_default();
        if current == target {
            return Err(Stop::Message(format!(
                "no 'origin' remote and the current branch is the target '{target}': switch to a feature branch or pass --target <branch>"
            )));
        }
        (local, target.to_owned())
    };
    let target_sha = git.run(&["rev-parse", &reference], false)?;
    let head_sha = git.run(&["rev-parse", "HEAD"], false)?;
    let behind = || Stop::Message(format!("branch is behind {label}"));
    // #2025: behind the target, the publish set is the change against the fork point, so the
    // target's own new files are not phantom deletions; the target tip's advance is accepted only
    // if it touched none of those paths (checked below).
    let mut fork_point = None;
    let base_ref = if git.run(
        &["rev-list", "--count", &format!("HEAD..{reference}")],
        false,
    )? == "0"
    {
        reference.clone()
    } else {
        let point = git
            .run(&["merge-base", "HEAD", &reference], false)
            .map_err(|_| behind())?;
        fork_point = Some(point.clone());
        point
    };
    let mut raw = paths_from_nul(&git.run(
        &[
            "diff",
            "--raw",
            "--no-renames",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            &base_ref,
        ],
        true,
    )?);
    raw.extend(paths_from_nul(&git.run(
        &["diff", "--cached", "--raw", "--no-renames", "-z", &base_ref],
        true,
    )?));
    let regular = |mode: &str| mode == "100644" || mode == "100755";
    for record in raw.iter().filter(|r| r.starts_with(':')) {
        let Some((old_mode, new_mode, old_blob, new_blob, status)) = raw_record(record) else {
            return Err(Stop::Message("unreadable git diff record".into()));
        };
        if (!regular(old_mode) && !(status == 'A' && old_mode == "000000"))
            || (!regular(new_mode) && !(status == 'D' && new_mode == "000000"))
        {
            return Err(Stop::Message("unsupported non-regular git entry".into()));
        }
        let unhashed = new_blob.bytes().all(|b| b == b'0');
        if old_mode != new_mode && old_blob == new_blob && !unhashed {
            return Err(Stop::Message("diff changes file mode only".into()));
        }
    }
    let tracked = paths_from_nul(&git.run(
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            &base_ref,
        ],
        true,
    )?);
    let untracked =
        paths_from_nul(&git.run(&["ls-files", "--others", "--exclude-standard", "-z"], true)?);
    let mut paths: Vec<String> = Vec::new();
    for path in tracked.into_iter().chain(untracked) {
        if !paths.contains(&path) && !PROGRESS_DIRS.iter().any(|d| path.starts_with(d)) {
            paths.push(path);
        }
    }
    // `Array.prototype.sort`: UTF-16 code unit order.
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    for path in &paths {
        validate_path(cwd, path)?;
    }
    if let Some(point) = &fork_point {
        // Declared limit: a semantic clash without a shared file passes; the target's CI after the
        // merge covers it, with an immediate revert if red.
        let advanced = paths_from_nul(
            &git.run(
                &[
                    "diff",
                    "--name-only",
                    "--no-renames",
                    "-z",
                    "--no-ext-diff",
                    "--no-textconv",
                    point,
                    &reference,
                ],
                true,
            )
            .map_err(|_| behind())?,
        );
        if advanced
            .iter()
            .any(|p| paths.contains(p) || LOCKFILES.contains(&p.as_str()))
        {
            return Err(behind());
        }
    }
    Ok(Inspected {
        target_sha,
        head_sha,
        paths,
    })
}

pub(super) struct Header {
    pub(super) version: f64,
    pub(super) feature: String,
    pub(super) base: Option<String>,
    pub(super) gate: Option<String>,
    pub(super) inputs: Option<String>,
}

fn header_re() -> Option<Regex> {
    let s = crate::js_re::non_ws();
    Regex::new(&format!(
        r"^# navori-receipt v([0-9]+) feature=({s}+)(?: base=({s}+) gate=({s}+) inputs=({s}+))?$"
    ))
    .ok()
}

fn record_re() -> Option<Regex> {
    Regex::new(&format!(
        r"^(deleted|[0-9a-f]{{40}})  ({}+)$",
        crate::js_re::DOT
    ))
    .ok()
}

/// What `readReceiptFile` returns: the header and the records in `Map` insertion order.
pub(super) type Receipt = (Header, Vec<(String, String)>);

/// `readReceiptFile(path)`.
pub(super) fn read_receipt(path: &str) -> Step<Receipt> {
    if std::fs::metadata(path).is_err() {
        return Err(Stop::Message("receipt is absent".into()));
    }
    let bytes = std::fs::read(path).map_err(|_| Stop::Unmodeled)?;
    parse_receipt(&bytes)
}

/// `readReceiptFile`'s parsing half, over bytes the caller already read (so it can hash the very
/// bytes it parses).
pub(super) fn parse_receipt(bytes: &[u8]) -> Step<Receipt> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| Stop::Unmodeled)?;
    let mut lines = text.split('\n');
    let malformed = || Stop::Message("receipt is malformed".into());
    let first = lines.next().unwrap_or_default();
    let captures = header_re()
        .ok_or(Stop::Unmodeled)?
        .captures(first)
        .ok_or_else(malformed)?;
    let group = |i: usize| captures.get(i).map(|m| m.as_str().to_owned());
    let header = Header {
        version: group(1)
            .and_then(|v| v.parse().ok())
            .ok_or(Stop::Unmodeled)?,
        feature: group(2).ok_or_else(malformed)?,
        base: group(3),
        gate: group(4),
        inputs: group(5),
    };
    let record = record_re().ok_or(Stop::Unmodeled)?;
    let mut records: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let captures = record.captures(line).ok_or_else(malformed)?;
        let (blob, path) = (captures[1].to_owned(), captures[2].to_owned());
        match records.iter_mut().find(|(p, _)| *p == path) {
            Some(entry) => entry.1 = blob,
            None => records.push((path, blob)),
        }
    }
    Ok((header, records))
}

pub(super) fn exists(path: &str) -> bool {
    std::fs::metadata(path).is_ok()
}

/// `checkReceipt({ ...options, readOnly: true })`; `None` hands the call to the TS.
#[must_use]
pub fn check_receipt(options: &CheckOptions<'_>) -> Option<ReceiptResult> {
    check_receipt_with(options, false)
}

/// `checkReceipt(options)` without `readOnly` (spec 0070 T4): it creates the state directory,
/// fetches `origin` and stores the hashed blobs (`-w`); `None` hands the call to the TS, which
/// the writes make safe to repeat.
#[must_use]
pub fn check_receipt_writing(options: &CheckOptions<'_>) -> Option<ReceiptResult> {
    check_receipt_with(options, true)
}

fn check_receipt_with(options: &CheckOptions<'_>, write: bool) -> Option<ReceiptResult> {
    match check(options, write) {
        Ok(result) => Some(result),
        Err(Stop::Message(message)) => Some(ReceiptResult::error(options.target, message)),
        Err(Stop::Unmodeled) => None,
    }
}

/// `ensureStateDirectory(root)`: the missing directories, one by one. A failing `mkdir` is
/// [`Stop::Unmodeled`]: the TS repeats the idempotent creation and words the error itself.
pub(super) fn ensure_state_directory(root: &StateRoot) -> Step<()> {
    for dir in plan_state_dirs(root).map_err(refusal)? {
        crate::fs_write::create_dir(&dir).map_err(|_| Stop::Unmodeled)?;
    }
    Ok(())
}

/// `receiptDelta(options, paths, records)`: the paths of the publish set the receipt does not
/// list, and the recorded paths whose bytes or presence changed.
pub(super) fn receipt_delta(
    git: &Git<'_>,
    cwd: &str,
    write: bool,
    paths: &[String],
    records: &[(String, String)],
) -> Step<(Vec<String>, Vec<Drift>)> {
    let uncovered: Vec<String> = paths
        .iter()
        .filter(|p| !records.iter().any(|(r, _)| r == *p))
        .cloned()
        .collect();
    let mut drift = Vec::new();
    for (path, blob) in records {
        validate_path(cwd, path)?;
        let present = exists(&resolve(cwd, path));
        if blob == "deleted" {
            if present {
                drift.push(Drift {
                    path: path.clone(),
                    blob: None,
                    kind: "reappeared",
                });
            }
        } else if !present {
            drift.push(Drift {
                path: path.clone(),
                blob: Some(blob.clone()),
                kind: "missing",
            });
        } else if live_blob(git, cwd, path, write)? != *blob {
            drift.push(Drift {
                path: path.clone(),
                blob: Some(blob.clone()),
                kind: "changed",
            });
        }
    }
    Ok((uncovered, drift))
}

fn check(options: &CheckOptions<'_>, write: bool) -> Step<ReceiptResult> {
    let root = resolve_state_root(
        options.cwd,
        options.process_cwd,
        options.feature,
        Some(options.dir),
    )
    .map_err(refusal)?;
    if write {
        ensure_state_directory(&root)?;
    }
    require_current_review(&root, options)?;
    let cwd = root.cwd.as_str();
    let git = Git::new(Path::new(cwd), options);
    let state = inspect(&git, cwd, options.target, write)?;
    let main = artifact_path(&root, "receipt.txt").map_err(refusal)?;
    let (path, consumed) = if exists(&main) {
        (main, false)
    } else {
        let archived = artifact_path(&root, "receipt.consumed.txt").map_err(refusal)?;
        if options.include_consumed && exists(&archived) {
            (archived, true)
        } else {
            return Err(Stop::Message("receipt is absent".into()));
        }
    };
    let (header, records) = read_receipt(&path)?;
    if header.feature != options.feature {
        return Err(Stop::Message(format!(
            "receipt belongs to feature \"{}\", not \"{}\"",
            header.feature, options.feature
        )));
    }
    let (uncovered, drift) = receipt_delta(&git, cwd, write, &state.paths, &records)?;
    let mut stale = Vec::new();
    if header.version == 2.0 {
        let identity = evidence_identity(Path::new(cwd), options.gate)?;
        // A `ci` receipt ran no local gate: CI decides its gate on the head (#2145).
        let ci = header.gate.as_deref() == Some(CI_GATE);
        if !ci && header.gate.as_deref() != Some(identity.gate.as_str()) {
            stale.push("gate");
        }
        if header.inputs.as_deref() != Some(identity.inputs.as_str()) {
            stale.push("inputs");
        }
    } else {
        stale.push("format");
    }
    let gate_kind = if header.version != 2.0 {
        None
    } else {
        Some(match header.gate.as_deref() {
            Some(SCOPED_GATE) => "scoped",
            Some(CI_GATE) => "ci",
            _ => "full",
        })
    };
    let status = if uncovered.is_empty() && drift.is_empty() {
        "ok"
    } else {
        "findings"
    };
    Ok(ReceiptResult {
        target: options.target.to_owned(),
        target_sha: Some(state.target_sha),
        head_sha: Some(state.head_sha),
        status,
        uncovered,
        drift,
        fresh: stale.is_empty(),
        stale,
        consumed,
        gate_kind,
        error: None,
    })
}

/// `requireCurrentReview(root, options)`.
pub(super) fn require_current_review(root: &StateRoot, options: &CheckOptions<'_>) -> Step<()> {
    let mut recorded = false;
    for kind in ["ownership", "review"] {
        let path =
            artifact_path(root, &format!("{kind}_{}.json", options.feature)).map_err(refusal)?;
        recorded |= exists(&path);
    }
    if !codex_thread(options.env) && !recorded {
        return Ok(());
    }
    let evidence = EvidenceOptions {
        target: options.target,
        gate: options.gate,
        current_content: options.current_content,
        timeout: None,
    };
    match review_evidence_warning(root, options.feature, Some(&evidence), options.env)? {
        Some(problem) => Err(Stop::Message(problem)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic, reason = "test fixture")]

    use super::*;

    // Divergence: receipt-sign-requires-green-full
    #[test]
    fn governing_full_gate_follows_the_base() {
        let gov = |base: Option<&str>, working: &str, fork: Option<&str>| {
            governing_full_gate::<()>(base, working, || Ok(fork.map(str::to_owned)))
                .expect("fork reads")
        };
        // No base gate (absent or blank): the branch's governs, a PR may add one.
        assert_eq!(gov(None, "bun check", None), Ok("bun check".into()));
        assert_eq!(gov(Some(" \n"), "bun check", None), Ok("bun check".into()));
        assert_eq!(gov(None, "", None), Ok(String::new()));
        // Equal gates.
        assert_eq!(
            gov(Some("bun check"), "bun check", None),
            Ok("bun check".into())
        );
        // The base moved, the branch kept the fork's gate.
        assert_eq!(
            gov(Some("bun check && x"), "bun check", Some("bun check")),
            Err(GateMismatch::BaseMoved)
        );
        // The branch changed or removed it.
        assert_eq!(
            gov(Some("bun check"), "true", Some("bun check")),
            Err(GateMismatch::BranchChanged)
        );
        assert_eq!(
            gov(Some("bun check"), "", Some("bun check")),
            Err(GateMismatch::BranchChanged)
        );
        // The fork had none and the base added one: the branch is behind it.
        assert_eq!(
            gov(Some("bun check"), "", None),
            Err(GateMismatch::BaseMoved)
        );
        // An unreadable fork is the caller's error; equal gates never ask for it.
        let fails = governing_full_gate(Some("a"), "b", || Err::<Option<String>, _>("boom"));
        assert_eq!(fails, Err("boom"));
        assert!(governing_full_gate(Some("a"), "a", || Err::<Option<String>, _>("boom")).is_ok());
    }

    #[test]
    fn raw_records_follow_the_ts_pattern() {
        assert!(raw_record(":100644 100644 abc def M").is_some());
        assert!(raw_record(":100644 100644 abc def M100").is_some());
        assert!(raw_record(":100644 10064 abc def M").is_none());
        assert!(raw_record(":100644 100644 abc DEF M").is_none());
        assert!(raw_record(":100644 100644 abc def m").is_none());
    }

    use crate::handoff::review_produce::test_repo::{DIR, Repo};
    use crate::process::RealRunner;

    /// `check_receipt` on the fixture with a receipt that covers its one PR file, `a.txt`.
    fn receipt_check(repo: &Repo) -> ReceiptResult {
        let blob = repo.git(&["hash-object", "a.txt"]);
        let state = format!("{}/{DIR}", repo.cwd);
        std::fs::write(
            format!("{state}/receipt.txt"),
            format!("# navori-receipt v1 feature=f\n{blob}  a.txt\n"),
        )
        .expect("receipt");
        check_receipt(&CheckOptions {
            cwd: &repo.cwd,
            process_cwd: &repo.cwd,
            feature: "f",
            target: "main",
            dir: DIR,
            gate: "true",
            include_consumed: false,
            deadline: None,
            current_content: None,
            runner: &RealRunner,
            env: &repo.env,
        })
        .expect("modeled")
    }

    /// `check_receipt` with a v2 receipt whose header carries `gate` and the fixture's inputs.
    fn receipt_check_v2(repo: &Repo, gate: &str) -> ReceiptResult {
        let blob = repo.git(&["hash-object", "a.txt"]);
        let inputs = evidence_identity(Path::new(&repo.cwd), "true")
            .expect("identity")
            .inputs;
        let state = format!("{}/{DIR}", repo.cwd);
        std::fs::write(
            format!("{state}/receipt.txt"),
            format!(
                "# navori-receipt v2 feature=f base=main gate={gate} inputs={inputs}\n{blob}  a.txt\n"
            ),
        )
        .expect("receipt");
        check_receipt(&CheckOptions {
            cwd: &repo.cwd,
            process_cwd: &repo.cwd,
            feature: "f",
            target: "main",
            dir: DIR,
            gate: "true",
            include_consumed: false,
            deadline: None,
            current_content: None,
            runner: &RealRunner,
            env: &repo.env,
        })
        .expect("modeled")
    }

    // Divergence: receipt-ci-gate-fresh
    /// #2145: a `gate=ci` receipt proves no local gate, so it is not compared with the hash of
    /// `qualityGate.full`; CI decides its gate on the head. A `scoped` one still is.
    #[test]
    fn receipt_check_a_ci_receipt_is_fresh_and_a_scoped_one_is_stale() {
        let repo = Repo::new("receipt-ci");
        let ci = receipt_check_v2(&repo, CI_GATE);
        assert_eq!(
            (ci.status, ci.fresh, ci.gate_kind),
            ("ok", true, Some("ci"))
        );
        let scoped = receipt_check_v2(&repo, SCOPED_GATE);
        assert!(!scoped.fresh);
        assert_eq!(scoped.stale, vec!["gate"]);
        let full = receipt_check_v2(&repo, &sha256(b"true"));
        assert_eq!((full.fresh, full.gate_kind), (true, Some("full")));
    }

    #[test]
    fn receipt_check_is_ok_on_a_branch_not_behind() {
        let repo = Repo::new("receipt-level");
        let result = receipt_check(&repo);
        assert_eq!((result.status, result.error), ("ok", None));
    }

    // Divergence: base-advance-neutral
    #[test]
    fn receipt_check_accepts_a_branch_behind_when_dev_touched_nothing_of_the_pr() {
        let repo = Repo::new("receipt-behind");
        repo.advance_dev("c.txt", "dev\n");
        let result = receipt_check(&repo);
        // Dev's new file is neither uncovered nor a phantom deletion.
        assert_eq!(result.error, None);
        assert_eq!((result.status, result.uncovered.len()), ("ok", 0));
        assert!(result.drift.is_empty());
    }

    #[test]
    fn receipt_check_refuses_a_branch_behind_when_dev_touched_a_file_of_the_pr() {
        let repo = Repo::new("receipt-overlap");
        repo.advance_dev("a.txt", "dev edit\n");
        let result = receipt_check(&repo);
        assert_eq!(
            result.error.as_deref(),
            Some("branch is behind origin/main")
        );
    }

    #[test]
    fn receipt_check_refuses_a_branch_behind_when_dev_changed_a_lockfile() {
        let repo = Repo::new("receipt-lock");
        repo.advance_dev("bun.lock", "lock2\n");
        let result = receipt_check(&repo);
        assert_eq!(
            result.error.as_deref(),
            Some("branch is behind origin/main")
        );
    }

    #[test]
    fn the_header_regex_reads_v1_and_v2() {
        let Some(re) = header_re() else {
            unreachable!("static pattern");
        };
        assert!(re.is_match("# navori-receipt v1 feature=x"));
        assert!(re.is_match("# navori-receipt v2 feature=x base=a gate=b inputs=c"));
        assert!(!re.is_match("# navori-receipt v2 feature=x base=a gate=b"));
    }
}
