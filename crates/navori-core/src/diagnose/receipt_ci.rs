//! `verifyReceiptCi` and `formatCi` (`lib/diagnose/receipt-ci.ts`, spec 0070 T5, #1492): verifies
//! that the full-suite CI run on the exact HEAD SHA is green, so the main session may mark the PR
//! ready. Every check must hold or there is no evidence. Nothing here writes a file (the receipt
//! check it calls stores git blobs, like the TS).
//!
//! `gh`, `git` and the hooks command go through [`Exec`], which carries stderr (the reason text
//! quotes it) and maps a failed spawn to Node's message; the clock is [`Clock`], so tests poll
//! without waiting. A `gh` answer that makes the TS throw a `TypeError` (`workflow_runs` or `jobs`
//! that is not an array, a `null` entry) is answered with V8's message as the `error` result
//! `executeReceiptCi` prints. A shape the port does not model (a run id that is not a number, an
//! array where a string is quoted, a spawn errno it cannot name) returns `None`: the caller hands
//! the invocation to the TS.

use std::process::{Command, Stdio};

use regex::Regex;

use super::receipt::{CheckOptions, LOCKFILES, check_receipt_writing};
use super::receipt_sign::{Rendered, read_facts};
use crate::js_json::{self, JsObject, JsValue, number_to_js};
use crate::js_re::DOT;
use crate::plan::gate_decision::json_rejected;
use crate::posix::{basename, js_trim};
use crate::process::{Env, ProcessRunner};
use crate::state_files::{Refusal, resolve_state_root};

/// `DEFAULT_CI_WAIT_MS`: the full suite takes about 10 minutes.
pub const DEFAULT_CI_WAIT_MS: f64 = 20.0 * 60.0 * 1000.0;
/// `DEFAULT_POLL_MS`.
pub const DEFAULT_POLL_MS: f64 = 30_000.0;

/// `PROGRESS_DIRS` prefixes (`primitives/progress-dirs.ts`).
const PROGRESS_DIRS: [&str; 4] = [
    ".claude/progress/",
    ".codex/progress/",
    ".navori/state/",
    "progress/",
];

/// What `qualityGate.ci` declares (`QualityGateCiSchema`; `label` is the publish skill's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiGateConfig {
    pub workflow: String,
    pub jobs: Vec<String>,
    pub untrusted_paths: Vec<String>,
    pub hook_paths: Vec<String>,
    pub hooks_command: String,
}

fn text(value: Option<&JsValue>) -> Option<String> {
    match value? {
        JsValue::String(s) => s.to_rust(),
        _ => None,
    }
}

fn texts(value: Option<&JsValue>) -> Option<Vec<String>> {
    match value? {
        JsValue::Array(items) => items.iter().map(|i| text(Some(i))).collect(),
        _ => None,
    }
}

impl CiGateConfig {
    /// The validated `qualityGate.ci` object; `None` for a shape the schema would have rejected.
    #[must_use]
    pub fn from_config(value: &JsValue) -> Option<Self> {
        let JsValue::Object(o) = value else {
            return None;
        };
        Some(Self {
            workflow: text(o.get("workflow"))?,
            jobs: texts(o.get("jobs"))?,
            untrusted_paths: texts(o.get("untrustedPaths"))?,
            hook_paths: texts(o.get("hookPaths"))?,
            hooks_command: text(o.get("hooksCommand"))?,
        })
    }
}

/// `ExecResult`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecResult {
    /// Exit code; `None` when a signal ended the program or it could not start.
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// Set when the program could not be spawned at all (`gh` not installed).
    pub error: Option<String>,
}

/// The only door to `gh`, `git` and the hooks command (`Exec`).
pub trait Exec {
    /// Runs `command args` in `cwd`; `None` for a failure the port cannot word like Node.
    fn run(&self, command: &str, args: &[&str], cwd: &str) -> Option<ExecResult>;
}

/// Node's `error.code` of a failed spawn, for the errnos a missing program or directory gives.
const fn errno_name(code: i32) -> Option<&'static str> {
    // Only numbers that agree on Linux and macOS (`EAGAIN` is 11 and 35, so it stays out).
    // Each name is checked against Node in `receipt_ci_parity` (`the_exec_layer_reads_like_realexec`);
    // an errno that test cannot provoke stays out and goes to the TS.
    match code {
        2 => Some("ENOENT"),
        7 => Some("E2BIG"),
        13 => Some("EACCES"),
        20 => Some("ENOTDIR"),
        _ => None,
    }
}

/// `realExec`: `spawnSync` with the process environment, stdout and stderr captured.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealExec;

impl Exec for RealExec {
    fn run(&self, command: &str, args: &[&str], cwd: &str) -> Option<ExecResult> {
        // libuv changes directory first and reports its errno; std's spawn reports `ENOENT`
        // for a `cwd` that is a file, so that case is worded here.
        if std::fs::metadata(cwd).is_ok_and(|meta| !meta.is_dir()) {
            return Some(ExecResult {
                error: Some(format!("spawnSync {command} ENOTDIR")),
                ..ExecResult::default()
            });
        }
        match Command::new(command)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) => Some(ExecResult {
                status: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                error: None,
            }),
            Err(error) => {
                let name = errno_name(error.raw_os_error()?)?;
                Some(ExecResult {
                    error: Some(format!("spawnSync {command} {name}")),
                    ..ExecResult::default()
                })
            }
        }
    }
}

/// `now` and `sleep` of the dependencies, in milliseconds.
pub trait Clock {
    fn now_ms(&self) -> f64;
    fn sleep_ms(&self, ms: f64);
}

/// `Date.now()` and a real sleep.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    }

    fn sleep_ms(&self, ms: f64) {
        if ms.is_finite() && ms > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(ms / 1000.0));
        }
    }
}

/// One configured job with the conclusion found; `None` = missing from the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiJob {
    pub name: String,
    pub conclusion: Option<String>,
}

/// `CiResult.hooks`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CiHooks {
    pub paths: Vec<String>,
    pub ran: bool,
    pub exit_code: Option<i32>,
}

/// `CiResult`: `status` is `ok`, `no-evidence`, `refused` or `error`.
#[derive(Debug, Clone, PartialEq)]
pub struct CiResult {
    pub status: &'static str,
    pub reason: String,
    pub run_id: Option<f64>,
    pub run_attempt: Option<f64>,
    pub head_sha: Option<String>,
    pub jobs: Vec<CiJob>,
    pub untrusted: Vec<String>,
    pub hooks: CiHooks,
}

impl CiResult {
    /// The result of a failure before any check ran (`executeReceiptCi`'s catch).
    #[must_use]
    pub fn error(reason: String) -> Self {
        Self::blank("error", reason)
    }

    fn blank(status: &'static str, reason: String) -> Self {
        Self {
            status,
            reason,
            run_id: None,
            run_attempt: None,
            head_sha: None,
            jobs: Vec::new(),
            untrusted: Vec::new(),
            hooks: CiHooks::default(),
        }
    }

    /// The exit code `verifyReceiptCi` pairs with this result.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self.status {
            "ok" => 0,
            "error" => 1,
            _ => 2,
        }
    }

    /// The object `--json` prints, in the TS key order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let number = |n: Option<f64>| n.map_or(JsValue::Null, JsValue::Number);
        let strings =
            |items: &[String]| JsValue::Array(items.iter().map(|s| JsValue::string(s)).collect());
        let mut o = JsObject::new();
        o.insert("status", JsValue::string(self.status));
        o.insert("reason", JsValue::string(&self.reason));
        o.insert("runId", number(self.run_id));
        o.insert("runAttempt", number(self.run_attempt));
        o.insert(
            "headSha",
            self.head_sha
                .as_ref()
                .map_or(JsValue::Null, |s| JsValue::string(s)),
        );
        let jobs = self
            .jobs
            .iter()
            .map(|job| {
                let mut j = JsObject::new();
                j.insert("name", JsValue::string(&job.name));
                j.insert(
                    "conclusion",
                    job.conclusion
                        .as_ref()
                        .map_or(JsValue::Null, |c| JsValue::string(c)),
                );
                JsValue::Object(j)
            })
            .collect();
        o.insert("jobs", JsValue::Array(jobs));
        o.insert("untrusted", strings(&self.untrusted));
        let mut hooks = JsObject::new();
        hooks.insert("paths", strings(&self.hooks.paths));
        hooks.insert("ran", JsValue::Bool(self.hooks.ran));
        hooks.insert("exitCode", number(self.hooks.exit_code.map(f64::from)));
        o.insert("hooks", JsValue::Object(hooks));
        JsValue::Object(o)
    }
}

/// `formatCi`: one human line per outcome, plus one `UNTRUSTED:` line per path.
#[must_use]
pub fn format_ci(result: &CiResult) -> String {
    let list: String = result
        .untrusted
        .iter()
        .map(|p| format!("\nUNTRUSTED: {p}"))
        .collect();
    format!("{}: {}{list}", result.status, result.reason)
}

/// The inputs of `verifyReceiptCi`.
#[derive(Clone, Copy)]
pub struct CiRequest<'a> {
    /// The receipt options (`includeConsumed` is forced on).
    pub receipt: CheckOptions<'a>,
    pub ci: &'a CiGateConfig,
    /// The PR number, a positive integer.
    pub pr: f64,
    /// Maximum time to wait for a pending run, in milliseconds; 0 = one-shot.
    pub wait_ms: f64,
    pub poll_ms: f64,
}

/// Why a step has no verdict of its own.
enum Unmodeled {
    /// A shape the port cannot judge exactly: the invocation goes to the TS.
    Delegate,
    /// The TS throws here: `executeReceiptCi` turns the message (V8's wording) into its `error`
    /// result.
    Throw(&'static str),
}

/// `TypeError` of `(answer ?? []).filter(...)` when `workflow_runs` is a non-nullish non-array.
const RUNS_NOT_ARRAY: &str = "((intermediate value) ?? []).filter is not a function";
/// `TypeError` of `runs.filter((run) => run.head_sha …)` over a `null` entry.
const RUN_IS_NULL: &str = "Cannot read properties of null (reading 'head_sha')";
/// `TypeError` of `found.find(...)` when `jobs` is a non-nullish non-array.
const JOBS_NOT_ARRAY: &str = "found.find is not a function";
/// `TypeError` of `found.find((record) => record.name …)` reaching a `null` entry.
const JOB_IS_NULL: &str = "Cannot read properties of null (reading 'name')";

type Verdict = Result<(&'static str, String), Unmodeled>;

fn done(status: &'static str, reason: impl Into<String>) -> Verdict {
    Ok((status, reason.into()))
}

/// `globToRegExp`: `*` stays inside a path segment, `**` crosses them.
fn glob_regex(glob: &str) -> Option<Regex> {
    let mut out = String::from("^");
    let mut chars = glob.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '*' {
            if chars.peek() == Some(&'*') {
                chars.next();
                out.push_str(DOT);
                out.push('*');
            } else {
                out.push_str("[^/]*");
            }
        } else {
            out.push_str(&regex::escape(&c.to_string()));
        }
    }
    out.push('$');
    Regex::new(&out).ok()
}

/// `matching(paths, globs)`.
fn matching(paths: &[String], globs: &[String]) -> Result<Vec<String>, Unmodeled> {
    let patterns: Vec<Regex> = globs
        .iter()
        .map(|g| glob_regex(g).ok_or(Unmodeled::Delegate))
        .collect::<Result<_, _>>()?;
    Ok(paths
        .iter()
        .filter(|path| patterns.iter().any(|p| p.is_match(path)))
        .cloned()
        .collect())
}

/// `canonical(value)`: sorted-key JSON text; `None` is JS `undefined`.
fn canonical(value: Option<&JsValue>) -> Option<String> {
    fn walk(value: &JsValue) -> Option<String> {
        Some(match value {
            JsValue::Array(items) => {
                let parts: Vec<String> = items
                    .iter()
                    .map(|i| walk(i).unwrap_or_else(|| "null".to_owned()))
                    .collect();
                format!("[{}]", parts.join(","))
            }
            JsValue::Object(object) => {
                let mut entries: Vec<_> = object.ordered();
                entries.sort_by(|a, b| a.0.units().cmp(b.0.units()));
                let mut parts = Vec::new();
                for (key, item) in entries {
                    let key = JsValue::String(key.clone()).stringify(None)?;
                    parts.push(format!("{key}:{}", walk(item)?));
                }
                format!("{{{}}}", parts.join(","))
            }
            other => other.stringify(None)?,
        })
    }
    walk(value?)
}

/// `parseJson`: `Ok(None)` where `JSON.parse` throws, `Err` where the parser is not exact.
fn parse_json(text: &str) -> Result<Option<JsValue>, Unmodeled> {
    match js_json::parse(text) {
        Some(value) => Ok(Some(value)),
        None if json_rejected(text) => Ok(None),
        None => Err(Unmodeled::Delegate),
    }
}

/// A property of an object; anything else has none (`undefined`).
fn prop<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key).filter(|v| !matches!(v, JsValue::Undefined)),
        _ => None,
    }
}

/// JS truthiness of a parsed JSON value.
fn truthy(value: &JsValue) -> bool {
    match value {
        JsValue::Null | JsValue::Bool(false) => false,
        JsValue::Number(n) => *n != 0.0 && !n.is_nan(),
        JsValue::String(s) => !s.units().is_empty(),
        _ => true,
    }
}

/// `qualityGateAt(exec, cwd, ref)`: the `qualityGate` of `navori.config.json` at `reference`;
/// `Ok(None)` is `undefined` (unreadable).
fn quality_gate_at(
    exec: &dyn Exec,
    cwd: &str,
    reference: &str,
) -> Result<Option<JsValue>, Unmodeled> {
    let spec = format!("{reference}:navori.config.json");
    let shown = exec
        .run("git", &["show", &spec], cwd)
        .ok_or(Unmodeled::Delegate)?;
    if shown.status != Some(0) {
        return Ok(None);
    }
    let Some(parsed) = parse_json(&shown.stdout)? else {
        return Ok(None);
    };
    Ok(Some(match prop(&parsed, "qualityGate") {
        Some(JsValue::Null) | None => JsValue::Null,
        Some(gate) => gate.clone(),
    }))
}

/// The fork point of `HEAD` and `base` when `base` advanced past it neutrally (#2025, #2060): the
/// commits `base` gained touched none of the paths `HEAD` changed since the fork, and no lockfile.
/// `Ok(None)` is "not neutral" (or git could not tell), which keeps the ancestor refusal.
fn neutral_fork_point(
    git: &dyn Fn(&[&str]) -> Result<ExecResult, Unmodeled>,
    base: &str,
) -> Result<Option<String>, Unmodeled> {
    let fork = git(&["merge-base", "HEAD", base])?;
    if fork.status != Some(0) {
        return Ok(None);
    }
    let fork = js_trim(&fork.stdout).to_owned();
    let names = |from: &str, to: &str| -> Result<Option<Vec<String>>, Unmodeled> {
        let out = git(&["diff", "--name-only", "--no-renames", "-z", from, to])?;
        Ok((out.status == Some(0)).then(|| {
            out.stdout
                .split('\0')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        }))
    };
    let (Some(own), Some(advanced)) = (names(&fork, "HEAD")?, names(&fork, base)?) else {
        return Ok(None);
    };
    let neutral = !advanced
        .iter()
        .any(|path| own.contains(path) || LOCKFILES.contains(&path.as_str()));
    Ok(neutral.then_some(fork))
}

/// A workflow run, with the fields the verdict reads.
struct Run {
    id: f64,
    attempt: f64,
    status: String,
    conclusion: Option<String>,
}

/// The conclusion of a record the port can word: a string or `null`.
fn conclusion(value: Option<&JsValue>) -> Result<Option<String>, Unmodeled> {
    match value {
        Some(JsValue::Null) => Ok(None),
        Some(JsValue::String(s)) => s.to_rust().map(Some).ok_or(Unmodeled::Delegate),
        _ => Err(Unmodeled::Delegate),
    }
}

/// `workflow_runs` of one answer for `head_sha`, newest first and one attempt per run.
fn parse_runs(answer: &JsValue, head_sha: &str) -> Result<Vec<Run>, Unmodeled> {
    let items = match prop(answer, "workflow_runs") {
        None | Some(JsValue::Null) => return Ok(Vec::new()),
        Some(JsValue::Array(items)) => items,
        Some(_) => return Err(Unmodeled::Throw(RUNS_NOT_ARRAY)),
    };
    // The TS filters first: a `null` entry throws before any other entry is read.
    if items.iter().any(|item| matches!(item, JsValue::Null)) {
        return Err(Unmodeled::Throw(RUN_IS_NULL));
    }
    let mut runs = Vec::new();
    for item in items {
        let Some(JsValue::String(sha)) = prop(item, "head_sha") else {
            continue;
        };
        if sha.to_rust().as_deref() != Some(head_sha) {
            continue;
        }
        let number = |key: &str| match prop(item, key) {
            Some(JsValue::Number(n)) if n.is_finite() => Ok(*n),
            _ => Err(Unmodeled::Delegate),
        };
        let Some(JsValue::String(status)) = prop(item, "status") else {
            return Err(Unmodeled::Delegate);
        };
        runs.push(Run {
            id: number("id")?,
            attempt: number("run_attempt")?,
            status: status.to_rust().ok_or(Unmodeled::Delegate)?,
            conclusion: conclusion(prop(item, "conclusion"))?,
        });
    }
    // Stable, newest first: `b.id - a.id || b.run_attempt - a.run_attempt`.
    runs.sort_by(|a, b| {
        b.id.partial_cmp(&a.id)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                b.attempt
                    .partial_cmp(&a.attempt)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    // Only the highest attempt of each run counts: a superseded green attempt is no evidence.
    let mut kept: Vec<Run> = Vec::new();
    for run in runs {
        if kept.last().is_none_or(|last| last.id != run.id) {
            kept.push(run);
        }
    }
    Ok(kept)
}

/// The `<base>` of a required job named `<base> (…)`, `/^(.+) \(.*\)$/`.
fn matrix_base(name: &str) -> Option<&str> {
    if !name.ends_with(')') || name.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let at = name.rfind(" (")?;
    (at >= 1 && at + 3 <= name.len()).then(|| &name[..at])
}

/// A job record of a run attempt: its name (when a string) and its conclusion.
struct JobRecord {
    /// A `null` entry: reading its `name` throws.
    is_null: bool,
    name: Option<String>,
    conclusion: Option<JsValue>,
}

/// `found.find((record) => record.name === wanted)`, which throws on a `null` entry it reaches.
fn find_job<'a>(found: &'a [JobRecord], wanted: &str) -> Result<Option<&'a JobRecord>, Unmodeled> {
    for record in found {
        if record.is_null {
            return Err(Unmodeled::Throw(JOB_IS_NULL));
        }
        if record.name.as_deref() == Some(wanted) {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

/// `conclusionOf(found, name)`: the conclusion of a required job; `None` = missing.
fn conclusion_of(found: &[JobRecord], name: &str) -> Result<Option<String>, Unmodeled> {
    if let Some(job) = find_job(found, name)? {
        return conclusion(job.conclusion.as_ref());
    }
    let matrix = match matrix_base(name) {
        Some(base) => find_job(found, base)?,
        None => None,
    };
    let skipped = match matrix {
        Some(matrix) => conclusion(matrix.conclusion.as_ref())?.as_deref() == Some("skipped"),
        None => false,
    };
    Ok(skipped.then(|| "skipped".to_owned()))
}

/// A run that skipped some required job and failed none ran no tests.
fn ran_no_tests(jobs: &[CiJob]) -> bool {
    let is = |job: &CiJob, wanted: &str| job.conclusion.as_deref() == Some(wanted);
    jobs.iter().any(|j| is(j, "skipped"))
        && jobs.iter().all(|j| is(j, "success") || is(j, "skipped"))
}

/// `ghUnavailable(run)`.
fn gh_unavailable(run: &ExecResult) -> String {
    let detail = run
        .error
        .clone()
        .unwrap_or_else(|| js_trim(&run.stderr).to_owned());
    let detail = if detail.is_empty() {
        format!(
            "exit {}",
            run.status
                .map_or_else(|| "null".to_owned(), |s| s.to_string())
        )
    } else {
        detail
    };
    format!("gh unavailable or failed: {detail}")
}

/// `entry.slice(3)` of a porcelain record, in UTF-16 units like JS.
fn after_status(entry: &str) -> String {
    let units: Vec<u16> = entry.encode_utf16().collect();
    String::from_utf16_lossy(units.get(3..).unwrap_or_default())
}

/// What `jobsOf` found for one run attempt.
enum JobsOf {
    Jobs(Vec<CiJob>),
    /// The `gh` failure text.
    Failed(String),
}

struct Poll<'a> {
    exec: &'a dyn Exec,
    cwd: &'a str,
    ci: &'a CiGateConfig,
    /// Required jobs of one run attempt, cached across polls.
    judged: Vec<(String, Vec<CiJob>)>,
}

impl Poll<'_> {
    fn jobs_of(&mut self, run: &Run) -> Result<JobsOf, Unmodeled> {
        let key = format!("{}/{}", number_to_js(run.id), number_to_js(run.attempt));
        if let Some((_, jobs)) = self.judged.iter().find(|(k, _)| *k == key) {
            return Ok(JobsOf::Jobs(jobs.clone()));
        }
        let endpoint = format!(
            "repos/{{owner}}/{{repo}}/actions/runs/{}/attempts/{}/jobs?per_page=100",
            number_to_js(run.id),
            number_to_js(run.attempt)
        );
        let listed = self
            .exec
            .run("gh", &["api", &endpoint], self.cwd)
            .ok_or(Unmodeled::Delegate)?;
        if listed.status != Some(0) {
            return Ok(JobsOf::Failed(gh_unavailable(&listed)));
        }
        let mut found = Vec::new();
        if let Some(answer) = parse_json(&listed.stdout)? {
            match prop(&answer, "jobs") {
                None | Some(JsValue::Null) => {}
                Some(JsValue::Array(items)) => {
                    for item in items {
                        found.push(JobRecord {
                            is_null: matches!(item, JsValue::Null),
                            name: match prop(item, "name") {
                                Some(JsValue::String(s)) => s.to_rust(),
                                _ => None,
                            },
                            conclusion: prop(item, "conclusion").cloned(),
                        });
                    }
                }
                // `found.find` is only called once per required job.
                Some(_) if self.ci.jobs.is_empty() => {}
                Some(_) => return Err(Unmodeled::Throw(JOBS_NOT_ARRAY)),
            }
        }
        let jobs = self
            .ci
            .jobs
            .iter()
            .map(|name| {
                Ok(CiJob {
                    name: name.clone(),
                    conclusion: conclusion_of(&found, name)?,
                })
            })
            .collect::<Result<Vec<_>, Unmodeled>>()?;
        self.judged.push((key, jobs.clone()));
        Ok(JobsOf::Jobs(jobs))
    }
}

/// The checks of `verifyReceiptCi`, up to the verdict; `result` carries what the TS fills in as
/// it goes.
#[expect(
    clippy::too_many_lines,
    reason = "one linear port of verifyReceiptCi, in its order"
)]
fn verify(
    request: &CiRequest<'_>,
    exec: &dyn Exec,
    clock: &dyn Clock,
    result: &mut CiResult,
) -> Verdict {
    let ci = request.ci;
    let cwd = request.receipt.cwd;
    let git = |args: &[&str]| exec.run("git", args, cwd).ok_or(Unmodeled::Delegate);

    let head = git(&["rev-parse", "HEAD"])?;
    if head.status != Some(0) {
        return done("error", "git rev-parse HEAD failed");
    }
    let head_sha = js_trim(&head.stdout).to_owned();
    result.head_sha = Some(head_sha.clone());

    let dirty = git(&["status", "--porcelain", "-z"])?
        .stdout
        .split('\0')
        .any(|entry| {
            !entry.is_empty()
                && !PROGRESS_DIRS
                    .iter()
                    .any(|prefix| after_status(entry).starts_with(prefix))
        });
    if dirty {
        return done("no-evidence", "working tree is not clean");
    }

    let pr = number_to_js(request.pr);
    let view = exec
        .run(
            "gh",
            &[
                "pr",
                "view",
                &pr,
                "--json",
                "headRefOid,isCrossRepository,baseRefName",
            ],
            cwd,
        )
        .ok_or(Unmodeled::Delegate)?;
    if view.status != Some(0) {
        return done("no-evidence", gh_unavailable(&view));
    }
    let Some(pull) = parse_json(&view.stdout)?.filter(truthy) else {
        return done("no-evidence", "gh pr view returned unreadable JSON");
    };
    if !matches!(prop(&pull, "isCrossRepository"), Some(JsValue::Bool(false))) {
        return done(
            "refused",
            "PR comes from a fork: CI evidence of a fork is not trusted",
        );
    }
    // `${value ?? "?"}` and whether `value` is a string (only a string can equal what it is
    // compared with). Arrays join their items: left to the TS.
    let shown = |key: &str| match prop(&pull, key) {
        None | Some(JsValue::Null) => Ok(("?".to_owned(), None)),
        Some(JsValue::String(s)) => {
            let value = s.to_rust().ok_or(Unmodeled::Delegate)?;
            Ok((value.clone(), Some(value)))
        }
        Some(JsValue::Bool(b)) => Ok((b.to_string(), None)),
        Some(JsValue::Number(n)) => Ok((number_to_js(*n), None)),
        Some(JsValue::Object(_)) => Ok(("[object Object]".to_owned(), None)),
        Some(_) => Err(Unmodeled::Delegate),
    };
    let (oid_text, oid) = shown("headRefOid")?;
    if oid.as_deref() != Some(head_sha.as_str()) {
        return done(
            "no-evidence",
            format!("PR head {oid_text} is not local HEAD {head_sha}: push first"),
        );
    }
    let target = request.receipt.target;
    let (base_text, base_name) = shown("baseRefName")?;
    if base_name.as_deref() != Some(target) {
        return done(
            "no-evidence",
            format!("PR targets {base_text}, not {target}"),
        );
    }

    let mut options = request.receipt;
    options.include_consumed = true;
    let Some(receipt) = check_receipt_writing(&options) else {
        return Err(Unmodeled::Delegate);
    };
    if receipt.exit_code() == 1 {
        return done(
            "no-evidence",
            format!("receipt: {}", receipt.error.as_deref().unwrap_or("null")),
        );
    }
    if !receipt.uncovered.is_empty() || !receipt.drift.is_empty() {
        return done(
            "no-evidence",
            "receipt does not match HEAD (uncovered or drifted files)",
        );
    }
    if receipt.gate_kind != Some("ci") {
        return done("no-evidence", "receipt was not signed with --gate-ran ci");
    }
    if receipt.stale.iter().any(|reason| *reason != "gate") {
        return done(
            "no-evidence",
            format!("receipt is stale: {}", receipt.stale.join(", ")),
        );
    }

    // A stale local ref would let an old base pass the ancestor and diff checks.
    if git(&["fetch", "--quiet", "origin", target])?.status != Some(0) {
        return done("no-evidence", format!("cannot fetch origin/{target}"));
    }
    let base = format!("origin/{target}");
    let ancestor = git(&["merge-base", "--is-ancestor", &base, "HEAD"])?;
    // Divergence: base-advance-neutral (#2060). Behind the target, the branch is still judged when
    // the advance is neutral (#2025): the target's new commits touched no path of the branch's own
    // change and no lockfile. Then that change is measured from the fork point, so the target's
    // new files are neither untrusted nor hook paths of this PR.
    let compare = match ancestor.status {
        Some(0) => base.clone(),
        Some(1) => match neutral_fork_point(&git, &base)? {
            Some(fork) => fork,
            None => {
                return done(
                    "no-evidence",
                    format!("{base} is not an ancestor of HEAD: update the branch"),
                );
            }
        },
        _ => return done("no-evidence", format!("cannot compare with {base}")),
    };

    let changed = git(&[
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
        &compare,
        "HEAD",
    ])?;
    if changed.status != Some(0) {
        return done("error", "git diff failed");
    }
    let paths: Vec<String> = changed
        .stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    result.untrusted = matching(&paths, &ci.untrusted_paths)?;
    // Against the target tip, not the fork point: a gate the target changed since the fork is a
    // gate this CI evidence may not have run, so it stays untrusted.
    let before = canonical(quality_gate_at(exec, cwd, &base)?.as_ref());
    let after = canonical(quality_gate_at(exec, cwd, "HEAD")?.as_ref());
    if before.is_none() || before != after {
        result
            .untrusted
            .push("navori.config.json (qualityGate changed or unreadable)".to_owned());
    }
    if !result.untrusted.is_empty() {
        return done(
            "refused",
            "the diff touches paths CI evidence cannot vouch for: run the local full gate",
        );
    }

    result.hooks.paths = matching(&paths, &ci.hook_paths)?;
    if !result.hooks.paths.is_empty() {
        let hooks = exec
            .run("sh", &["-c", &ci.hooks_command], cwd)
            .ok_or(Unmodeled::Delegate)?;
        result.hooks.ran = true;
        result.hooks.exit_code = hooks.status;
        if hooks.status != Some(0) {
            return done(
                "refused",
                format!(
                    "shell hooks changed and the local hooks command failed (exit {})",
                    hooks
                        .status
                        .map_or_else(|| "none".to_owned(), |s| s.to_string())
                ),
            );
        }
    }

    let mut poll = Poll {
        exec,
        cwd,
        ci,
        judged: Vec::new(),
    };
    let deadline = clock.now_ms() + request.wait_ms;
    let endpoint = format!(
        "repos/{{owner}}/{{repo}}/actions/workflows/{}/runs?head_sha={head_sha}&event=pull_request&per_page=100",
        basename(&ci.workflow)
    );
    loop {
        let listed = exec
            .run("gh", &["api", &endpoint], cwd)
            .ok_or(Unmodeled::Delegate)?;
        if listed.status != Some(0) {
            return done("no-evidence", gh_unavailable(&listed));
        }
        let runs = match parse_json(&listed.stdout)? {
            Some(answer) => parse_runs(&answer, &head_sha)?,
            None => Vec::new(),
        };

        // A later run on the same SHA may skip the tests (a non-`full` label, #1564): a run whose
        // required jobs all succeeded or were skipped, with at least one skipped, is passed
        // over. A cancelled run is passed over too while another run of the SHA is not
        // cancelled (#1968: two runs of one push, one cancelled). The newest of the rest decides,
        // and a pending one is awaited.
        let cancelled =
            |run: &Run| run.status == "completed" && run.conclusion.as_deref() == Some("cancelled");
        let live = runs.iter().find(|run| !cancelled(run));
        let mut decisive: Option<&Run> = None;
        for run in &runs {
            if live.is_some() && cancelled(run) {
                continue;
            }
            if run.status == "completed" && !cancelled(run) {
                match poll.jobs_of(run)? {
                    JobsOf::Failed(message) => return done("no-evidence", message),
                    JobsOf::Jobs(jobs) if ran_no_tests(&jobs) => continue,
                    JobsOf::Jobs(_) => {}
                }
            }
            decisive = Some(run);
            break;
        }

        // Every run skipped the tests: the newest one that was not cancelled gives the reason.
        let run = decisive.or(live).or_else(|| runs.first());
        if let Some(run) = run.filter(|r| r.status == "completed") {
            result.run_id = Some(run.id);
            result.run_attempt = Some(run.attempt);
            if run.conclusion.as_deref() == Some("cancelled") {
                return done("no-evidence", "the CI run was cancelled or superseded");
            }
            let jobs = match poll.jobs_of(run)? {
                JobsOf::Failed(message) => return done("no-evidence", message),
                JobsOf::Jobs(jobs) => jobs,
            };
            result.jobs = jobs;
            let bad: Vec<String> = result
                .jobs
                .iter()
                .filter(|j| j.conclusion.as_deref() != Some("success"))
                .map(|j| {
                    format!(
                        "{}={}",
                        j.name,
                        j.conclusion.as_deref().unwrap_or("missing")
                    )
                })
                .collect();
            if !bad.is_empty() {
                return done(
                    "no-evidence",
                    format!("required jobs not green: {}", bad.join(", ")),
                );
            }
            return done(
                "ok",
                format!(
                    "CI run {} attempt {} is green on {head_sha}",
                    number_to_js(run.id),
                    number_to_js(run.attempt)
                ),
            );
        }
        if clock.now_ms() >= deadline {
            return done(
                "no-evidence",
                if run.is_some() {
                    "the CI run is still pending past the deadline"
                } else {
                    "no CI run found for this SHA"
                },
            );
        }
        clock.sleep_ms(request.poll_ms);
    }
}

/// `verifyReceiptCi(options)`: the exit code and the result. `None` hands the call to the TS:
/// a `gh` answer or a spawn failure the port does not word exactly.
#[must_use]
pub fn verify_receipt_ci(
    request: &CiRequest<'_>,
    exec: &dyn Exec,
    clock: &dyn Clock,
) -> Option<(u8, CiResult)> {
    let mut result = CiResult::blank("no-evidence", String::new());
    let (status, reason) = match verify(request, exec, clock, &mut result) {
        Ok(verdict) => verdict,
        Err(Unmodeled::Delegate) => return None,
        // `executeReceiptCi`'s catch: a blank `error` result, whatever was filled in so far.
        Err(Unmodeled::Throw(message)) => {
            let result = CiResult::error(message.to_owned());
            return Some((result.exit_code(), result));
        }
    };
    result.status = status;
    result.reason = reason;
    Some((result.exit_code(), result))
}

/// Whether a `--gate-ran ci` receipt is backed by CI evidence for one PR head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiBacking {
    /// Every `receipt ci` check holds: no untrusted path, `qualityGate` unchanged, hooks green,
    /// the declared workflow run green on the PR head.
    Backed,
    /// A check failed or could not run; the text is its cause, as `receipt ci` words it.
    Refused(String),
}

/// The evaluation `navori receipt ci` prints, for a caller that needs only the verdict (`navori
/// merge`, #2145). It runs [`verify_receipt_ci`] one-shot (`wait_ms` 0: a pending run is a
/// refusal, not a wait) with `qualityGate.ci` read from `receipt.cwd`.
#[must_use]
pub fn evaluate_ci_receipt(
    receipt: CheckOptions<'_>,
    pr: u64,
    exec: &dyn Exec,
    clock: &dyn Clock,
) -> CiBacking {
    let Some(facts) = read_facts(receipt.cwd, Some(receipt.target)) else {
        return CiBacking::Refused("navori.config.json cannot be read natively".to_owned());
    };
    let Some(ci) = facts.ci.as_ref().and_then(CiGateConfig::from_config) else {
        return CiBacking::Refused(
            "qualityGate.ci is not declared in navori.config.json".to_owned(),
        );
    };
    let Ok(pr) = u32::try_from(pr) else {
        return CiBacking::Refused(format!("PR number {pr} is out of range"));
    };
    let request = CiRequest {
        receipt,
        ci: &ci,
        pr: f64::from(pr),
        wait_ms: 0.0,
        poll_ms: DEFAULT_POLL_MS,
    };
    match verify_receipt_ci(&request, exec, clock) {
        Some((_, result)) if result.status == "ok" => CiBacking::Backed,
        Some((_, result)) if result.untrusted.is_empty() => CiBacking::Refused(result.reason),
        Some((_, result)) => CiBacking::Refused(format!(
            "{}: {}",
            result.reason,
            result.untrusted.join(", ")
        )),
        None => CiBacking::Refused("the CI evidence cannot be evaluated natively".to_owned()),
    }
}

/// `Number(text)` for the strings a flag carries: the decimal grammar, `Infinity`, the `0x`, `0o`
/// and `0b` integers, and `""` as 0; anything else is `NaN`.
#[must_use]
pub fn js_number(text: &str) -> f64 {
    let t = js_trim(text);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = t.strip_prefix(prefix) {
            return radix_number(digits, radix);
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    let (mantissa, exponent) = body
        .split_once(['e', 'E'])
        .map_or((body, None), |(m, e)| (m, Some(e)));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    if (whole.is_empty() && fraction.is_empty())
        || !digits(whole)
        || !digits(fraction)
        || !exponent_ok
    {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "JS Number() rounds a big integer literal to the nearest double"
)]
const fn nearest_double(value: u128) -> f64 {
    value as f64
}

/// An unsigned integer literal of `radix`; `NaN` when empty or not all digits.
fn radix_number(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return f64::NAN;
    }
    // Exact (round-to-nearest) while it fits in 128 bits; beyond that the sum may round twice.
    if let Ok(value) = u128::from_str_radix(digits, radix) {
        return nearest_double(value);
    }
    digits
        .chars()
        .filter_map(|c| c.to_digit(radix))
        .fold(0.0, |sum, d| sum * f64::from(radix) + f64::from(d))
}

/// One `receipt ci` invocation, after argv parsing. Option values are non-empty (the caller
/// delegates the shapes citty reads differently).
#[derive(Clone, Copy)]
pub struct CiInvocation<'a> {
    /// `--feature`.
    pub feature: &'a str,
    /// `--target`.
    pub target: Option<&'a str>,
    /// `--dir`.
    pub dir: Option<&'a str>,
    /// `--cwd`.
    pub cwd: Option<&'a str>,
    /// `--json`.
    pub json: bool,
    /// `--pr`, as typed.
    pub pr: &'a str,
    /// `--wait`, as typed; the default is 1200 seconds.
    pub wait: Option<&'a str>,
    /// The process directory `--cwd` resolves against.
    pub process_cwd: &'a str,
    /// The process environment.
    pub env: &'a Env,
    /// Where the receipt check runs git.
    pub runner: &'a dyn ProcessRunner,
}

/// `executeReceiptCi(args)`: resolve, validate the flags, verify and print. Everything thrown
/// before the verdict is its `error` result. `None` hands the invocation to the TS before any
/// output.
#[must_use]
pub fn execute_ci(inv: &CiInvocation<'_>, exec: &dyn Exec, clock: &dyn Clock) -> Option<Rendered> {
    let failed = |reason: String| Some((1, CiResult::error(reason)));
    let mut warnings: Vec<String> = Vec::new();
    let verdict = match resolve_state_root(
        inv.cwd.unwrap_or(inv.process_cwd),
        inv.process_cwd,
        inv.feature,
        inv.dir,
    ) {
        Err(Refusal::Unmodeled) => return None,
        Err(Refusal::Message(message)) => failed(message),
        Ok(root) => {
            let facts = read_facts(&root.cwd, inv.target)?;
            // `resolveReceiptOptions` and the `qualityGate.ci` read each call `readConfig`.
            warnings.extend(facts.warnings.iter().cloned());
            warnings.extend(facts.warnings.iter().cloned());
            let pr = js_number(inv.pr);
            let wait = inv.wait.map_or(DEFAULT_CI_WAIT_MS / 1000.0, js_number);
            if let Some(ci) = &facts.ci {
                if !(pr.is_finite() && pr.fract() == 0.0 && pr > 0.0) {
                    failed(format!("--pr must be a PR number, got \"{}\"", inv.pr))
                } else if !(wait.is_finite() && wait >= 0.0) {
                    failed("--wait must be seconds >= 0".to_owned())
                } else {
                    let config = CiGateConfig::from_config(ci)?;
                    let request = CiRequest {
                        receipt: CheckOptions {
                            cwd: &root.cwd,
                            process_cwd: inv.process_cwd,
                            feature: inv.feature,
                            target: &facts.target,
                            dir: &root.dir,
                            gate: &facts.gate,
                            include_consumed: true,
                            deadline: None,
                            current_content: None,
                            runner: inv.runner,
                            env: inv.env,
                        },
                        ci: &config,
                        pr,
                        wait_ms: wait * 1000.0,
                        poll_ms: DEFAULT_POLL_MS,
                    };
                    verify_receipt_ci(&request, exec, clock)
                }
            } else {
                failed("qualityGate.ci is not declared in navori.config.json".to_owned())
            }
        }
    };
    let (code, result) = verdict?;
    let body = if inv.json {
        result.to_js().stringify(None)?
    } else {
        format_ci(&result)
    };
    Some(Rendered {
        stdout: format!("{body}\n"),
        stderr: warnings.iter().map(|w| format!("{w}\n")).collect(),
        code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_follows_js() {
        for (text, expected) in [
            ("7", 7.0),
            (" 12 ", 12.0),
            ("", 0.0),
            ("1e1", 10.0),
            ("0x10", 16.0),
            ("0b11", 3.0),
            ("+5", 5.0),
            (".5", 0.5),
            ("5.", 5.0),
        ] {
            assert!((js_number(text) - expected).abs() < f64::EPSILON, "{text}");
        }
        for text in [
            "abc", "1_0", "--1", ".", "1e", "0x", "-0x10", "inf", "NaN", "1 2",
        ] {
            assert!(js_number(text).is_nan(), "{text}");
        }
        assert!(js_number("Infinity").is_infinite());
    }

    #[test]
    fn globs_cross_segments_only_with_two_stars() {
        let paths = vec!["a/b.sh".to_owned(), "a/b/c.sh".to_owned(), "x.y".to_owned()];
        let one = matching(&paths, &["a/*.sh".to_owned()]).ok();
        assert_eq!(one, Some(vec!["a/b.sh".to_owned()]));
        let two = matching(&paths, &["a/**.sh".to_owned(), "x.y".to_owned()]).ok();
        assert_eq!(
            two,
            Some(vec![
                "a/b.sh".to_owned(),
                "a/b/c.sh".to_owned(),
                "x.y".to_owned()
            ])
        );
    }

    #[test]
    fn matrix_jobs_take_their_base() {
        assert_eq!(matrix_base("test (1)"), Some("test"));
        assert_eq!(matrix_base("a (b) (c)"), Some("a (b)"));
        assert_eq!(matrix_base("test"), None);
        assert_eq!(matrix_base(" (x)"), None);
    }

    #[test]
    fn canonical_sorts_keys() {
        let value = js_json::parse(r#"{"b":[1,{"z":1,"a":2}],"a":null}"#);
        assert_eq!(
            canonical(value.as_ref()).as_deref(),
            Some(r#"{"a":null,"b":[1,{"a":2,"z":1}]}"#)
        );
        assert_eq!(canonical(None), None);
    }

    #[test]
    fn porcelain_entries_slice_like_js() {
        assert_eq!(after_status(" M a.ts"), "a.ts");
        assert_eq!(after_status("??"), "");
    }
}
