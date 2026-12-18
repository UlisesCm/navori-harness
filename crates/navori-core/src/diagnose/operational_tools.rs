//! Port of `scanOperationalTools` (`commands/doctor.ts`) and `scanCodegraphWiring`
//! (`lib/diagnose/codegraph-wiring.ts`), the read-only evidence of the search and memory tools.
//!
//! Probes are sequential, in the TS order, with the TS's 5 s budget and the same number of calls:
//! `tgrep status <cwd>`, `codegraph status --json <cwd>` (operational tools) and the same
//! `codegraph status --json <cwd>` again for the wiring. Nothing is started, indexed or installed.
//!
//! Where the TS reads a runtime's own error text (`probeFailureReason`), the detail the regexes
//! see is rebuilt from the same parts Node's `execFileSync` error carries (`code`, `message`,
//! `stderr`). Known gap: for an unparseable `codegraph status` answer the TS message holds a
//! snippet of the output (V8's); here it holds none, so a keyword inside that snippet does not
//! steer the reason.

#![allow(
    clippy::expect_used,
    reason = "every regex is a literal compiled on first use; the unit tests exercise each one"
)]

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::config::Config;
use crate::diagnose::doctor_machine::Host;
use crate::diagnose::health::{JsonFile, Unmodeled, read_json_file};
use crate::js_json::{self, JsValue, ParseFailure};
use crate::posix::js_trim;
use crate::process::{Captured, Failure, Request, has_binary};

/// The probe budget of every external status call (`timeout: 5000`).
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// `CODEGRAPH_TOOL`.
const CODEGRAPH_TOOL: &str = "mcp__codegraph__codegraph_explore";
/// `CODEGRAPH_WILDCARD`.
const CODEGRAPH_WILDCARD: &str = "mcp__codegraph__*";

/// `config.plugins?.<id>?.enabled === true`.
fn plugin_enabled(config: &Config, id: &str) -> bool {
    match &config.data {
        JsValue::Object(root) => match root.get("plugins") {
            Some(JsValue::Object(plugins)) => match plugins.get(id) {
                Some(JsValue::Object(plugin)) => {
                    matches!(plugin.get("enabled"), Some(JsValue::Bool(true)))
                }
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

/// `value[key]` of a plain object.
fn field<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Probe reasons
// ---------------------------------------------------------------------------------------------

static CERT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)CERT|SSL|TLS|SELF_SIGNED|UNABLE_TO_VERIFY").expect("regex"));
static PERMISSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)EACCES|EPERM|SQLITE_CANTOPEN|permission denied").expect("regex")
});
static TIMEOUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)ETIMEDOUT|timed out|timeout").expect("regex"));
static NETWORK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)ENETUNREACH|ECONNREFUSED|ENOTFOUND|EAI_AGAIN|network unreachable")
        .expect("regex")
});
static SESSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)invalid session|unknown session|session expired").expect("regex")
});

/// `probeFailureReason(error)` for an error with these three parts (`code`, `message`, `stderr`).
#[must_use]
pub fn probe_failure_reason(code: &str, message: &str, stderr: &str) -> &'static str {
    let detail = format!("{code} {message} {stderr}");
    if CERT.is_match(&detail) {
        "ca-or-tls-error"
    } else if PERMISSION.is_match(&detail) {
        "permission-denied"
    } else if TIMEOUT.is_match(&detail) {
        "timeout"
    } else if NETWORK.is_match(&detail) {
        "network-unreachable"
    } else if SESSION.is_match(&detail) {
        "invalid-session"
    } else {
        "status-command-failed"
    }
}

/// What `execFileSync(program, args, { timeout: 5000 })` throws, as `probeFailureReason` reads it.
fn exec_failure_reason(program: &str, failure: &Failure) -> &'static str {
    match failure {
        Failure::Timeout => {
            probe_failure_reason("ETIMEDOUT", &format!("spawnSync {program} ETIMEDOUT"), "")
        }
        Failure::Spawn(error) => {
            let code = match error.kind() {
                std::io::ErrorKind::NotFound => "ENOENT",
                std::io::ErrorKind::PermissionDenied => "EACCES",
                _ => "",
            };
            probe_failure_reason(code, &format!("spawnSync {program} {code}"), "")
        }
    }
}

/// The reason a finished-but-failed run gives (non-zero exit or a signal).
fn exit_failure_reason(program: &str, args: &[&str], stderr: &str) -> &'static str {
    let mut message = format!("Command failed: {program} {}", args.join(" "));
    if !stderr.is_empty() {
        message.push('\n');
        message.push_str(stderr);
    }
    probe_failure_reason("", &message, stderr)
}

/// One status probe: stdout on success, the reason otherwise.
fn probe(host: &Host<'_>, program: &str, args: &[&str]) -> Result<String, &'static str> {
    let request = Request {
        program,
        args,
        cwd: host.process_cwd,
        env: host.env,
        input: None,
        timeout: PROBE_TIMEOUT,
    };
    match host.runner.run_captured(&request) {
        Ok(Captured {
            status,
            stdout,
            stderr,
        }) => {
            if status.code() == Some(0) {
                Ok(String::from_utf8_lossy(&stdout).into_owned())
            } else {
                Err(exit_failure_reason(
                    program,
                    args,
                    &String::from_utf8_lossy(&stderr),
                ))
            }
        }
        Err(failure) => Err(exec_failure_reason(program, &failure)),
    }
}

// ---------------------------------------------------------------------------------------------
// Operational tools
// ---------------------------------------------------------------------------------------------

/// `OperationalObservation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    /// `status === "verified"`.
    pub verified: bool,
    /// `reason`, when unverified.
    pub reason: Option<String>,
    /// `state`, on an index observation.
    pub state: Option<String>,
}

impl Observation {
    fn unverified(reason: &str) -> Self {
        Self {
            verified: false,
            reason: Some(reason.to_owned()),
            state: None,
        }
    }

    fn verified(state: Option<&str>) -> Self {
        Self {
            verified: true,
            reason: None,
            state: state.map(str::to_owned),
        }
    }
}

/// `TgrepIndexFreshness`: an index with no server keeping it warm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TgrepIndexFreshness {
    /// `tgrep status`'s own compact duration token.
    pub age: String,
    /// Absolute path `tgrep serve` should be pointed at.
    pub root_path: String,
}

/// `CodegraphIndexDrift`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegraphIndexDrift {
    /// Engine version that built the on-disk index.
    pub built_with_version: String,
    /// Installed `codegraph` version.
    pub current_version: String,
}

/// `SearchOperationalDiagnostic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchDiagnostic {
    /// `cli`.
    pub cli: Observation,
    /// `mcp`.
    pub mcp: Observation,
    /// `index`.
    pub index: Observation,
    /// `result`.
    pub result: Observation,
    /// `staleIndex` (tgrep).
    pub stale_index: Option<TgrepIndexFreshness>,
    /// `indexDrift` (codegraph).
    pub index_drift: Option<CodegraphIndexDrift>,
}

/// `EngramOperationalDiagnostic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngramDiagnostic {
    /// `cli`.
    pub cli: Observation,
    /// `mcp`.
    pub mcp: Observation,
    /// `read`.
    pub read: Observation,
    /// `write`.
    pub write: Observation,
}

/// `OperationalToolDiagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperationalTools {
    /// `tgrep`, when `plugins.tgrep.enabled === true`.
    pub tgrep: Option<SearchDiagnostic>,
    /// `codegraph`, when enabled.
    pub codegraph: Option<SearchDiagnostic>,
    /// `engram`, when enabled.
    pub engram: Option<EngramDiagnostic>,
}

/// What `parseTgrepStatusOutput` makes of `tgrep status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TgrepStatus {
    /// "No index found at ...".
    NoIndex,
    /// A live server answers.
    Serving,
    /// An index and no server.
    Stale(TgrepIndexFreshness),
    /// Anything else.
    Unrecognized,
}

impl TgrepStatus {
    fn state(&self) -> &'static str {
        match self {
            Self::NoIndex => "no-index",
            Self::Serving => "serving",
            Self::Stale(_) => "stale",
            Self::Unrecognized => "unrecognized",
        }
    }
}

static NO_INDEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^No index found at").expect("regex"));
static SERVING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^Server status for").expect("regex"));
static INDEX_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^Index status for ([^\n\r\u{2028}\u{2029}]+)(?:[\n\r\u{2028}\u{2029}]|\z)")
        .expect("regex")
});
static NOT_RUNNING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*Server:\s+not running\s*$").expect("regex"));
static UPDATED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*Updated:\s+(\S+)\s+ago\s*$").expect("regex"));

/// `parseTgrepStatusOutput(output)`.
#[must_use]
pub fn parse_tgrep_status(output: &str) -> TgrepStatus {
    if NO_INDEX.is_match(output) {
        return TgrepStatus::NoIndex;
    }
    if SERVING.is_match(output) {
        return TgrepStatus::Serving;
    }
    let header = INDEX_HEADER.captures(output).and_then(|c| c.get(1));
    let updated = UPDATED.captures(output).and_then(|c| c.get(1));
    if let (Some(header), Some(updated)) = (header, updated)
        && NOT_RUNNING.is_match(output)
    {
        return TgrepStatus::Stale(TgrepIndexFreshness {
            age: updated.as_str().to_owned(),
            root_path: js_trim(header.as_str()).to_owned(),
        });
    }
    TgrepStatus::Unrecognized
}

fn scan_tgrep(host: &Host<'_>, cwd: &str) -> SearchDiagnostic {
    let mcp = Observation::unverified("no-mcp-query");
    let result = Observation::unverified("no-result-query");
    if !has_binary(host.env, host.process_cwd, "tgrep") {
        let absent = Observation::unverified("binary-missing");
        return SearchDiagnostic {
            cli: absent.clone(),
            mcp,
            index: absent,
            result,
            stale_index: None,
            index_drift: None,
        };
    }
    match probe(host, "tgrep", &["status", cwd]) {
        Ok(raw) => {
            let parsed = parse_tgrep_status(&raw);
            let index = if parsed == TgrepStatus::Unrecognized {
                Observation::unverified("unrecognized-status-output")
            } else {
                Observation::verified(Some(parsed.state()))
            };
            SearchDiagnostic {
                cli: Observation::verified(None),
                mcp,
                index,
                result,
                stale_index: match parsed {
                    TgrepStatus::Stale(stale) => Some(stale),
                    _ => None,
                },
                index_drift: None,
            }
        }
        Err(reason) => {
            let failed = Observation::unverified(reason);
            SearchDiagnostic {
                cli: failed.clone(),
                mcp,
                index: failed,
                result,
                stale_index: None,
                index_drift: None,
            }
        }
    }
}

/// How the `.codegraph` directory reads.
enum IndexState {
    Present,
    Missing,
    Unverified(&'static str),
}

/// `statSync(join(cwd, ".codegraph"))` as the scan reads it.
fn codegraph_index_state(cwd: &str) -> IndexState {
    let path = format!("{cwd}/.codegraph");
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_dir() => IndexState::Present,
        Ok(_) => IndexState::Unverified("index-inspection-failed"),
        Err(error) => {
            let (code, text) = match error.raw_os_error() {
                Some(2) => return IndexState::Missing,
                Some(1) => ("EPERM", "operation not permitted"),
                Some(13) => ("EACCES", "permission denied"),
                Some(20) => ("ENOTDIR", "not a directory"),
                Some(40) => ("ELOOP", "too many symbolic links encountered"),
                _ => ("", "stat failed"),
            };
            IndexState::Unverified(probe_failure_reason(
                code,
                &format!("{code}: {text}, stat '{path}'"),
                "",
            ))
        }
    }
}

/// `isPlainObject(value)`.
fn plain(value: Option<&JsValue>) -> Option<&JsValue> {
    value.filter(|v| matches!(v, JsValue::Object(_)))
}

fn string_of(value: Option<&JsValue>) -> Result<Option<String>, Unmodeled> {
    match value {
        Some(JsValue::String(text)) => text.to_rust().map(Some).ok_or(Unmodeled),
        _ => Ok(None),
    }
}

fn scan_codegraph(host: &Host<'_>, cwd: &str) -> Result<SearchDiagnostic, Unmodeled> {
    let mcp = Observation::unverified("no-mcp-query");
    let result = Observation::unverified("no-result-query");
    let state = codegraph_index_state(cwd);
    let no_status = || Observation::unverified("no-status-query");
    let (cli, index, drift) = if !has_binary(host.env, host.process_cwd, "codegraph") {
        let absent = Observation::unverified("binary-missing");
        (absent.clone(), absent, None)
    } else {
        match state {
            IndexState::Missing => (no_status(), Observation::verified(Some("no-index")), None),
            IndexState::Unverified(reason) => (no_status(), Observation::unverified(reason), None),
            IndexState::Present => codegraph_status(host, cwd)?,
        }
    };
    Ok(SearchDiagnostic {
        cli,
        mcp,
        index,
        result,
        stale_index: None,
        index_drift: drift,
    })
}

type StatusProbe = (Observation, Observation, Option<CodegraphIndexDrift>);

/// The `codegraph status --json <cwd>` branch.
fn codegraph_status(host: &Host<'_>, cwd: &str) -> Result<StatusProbe, Unmodeled> {
    let raw = match probe(host, "codegraph", &["status", "--json", cwd]) {
        Ok(raw) => raw,
        Err(reason) => {
            let failed = Observation::unverified(reason);
            return Ok((failed.clone(), failed, None));
        }
    };
    let parsed = match js_json::parse_checked(&raw) {
        Ok(parsed) => parsed,
        Err(ParseFailure::Invalid(_)) => {
            // `JSON.parse` threw inside the same `try`: reason from a message with no output in it.
            let failed =
                Observation::unverified(probe_failure_reason("", "Unexpected token in JSON", ""));
            return Ok((failed.clone(), failed, None));
        }
        Err(ParseFailure::Unmodeled) => return Err(Unmodeled),
    };
    let status = plain(Some(&parsed));
    let index = status.and_then(|s| plain(field(s, "index")));
    let version = match status {
        Some(s) => string_of(field(s, "version"))?,
        None => None,
    };
    let built = match index {
        Some(i) => string_of(field(i, "builtWithVersion"))?,
        None => None,
    };
    let recommended = index.and_then(|i| match field(i, "reindexRecommended") {
        Some(JsValue::Bool(flag)) => Some(*flag),
        _ => None,
    });
    let cli = Observation::verified(None);
    Ok(match (version, built, recommended) {
        (Some(version), Some(built), Some(recommend)) => (
            cli,
            Observation::verified(Some(if recommend {
                "version-drift"
            } else {
                "present"
            })),
            recommend.then_some(CodegraphIndexDrift {
                built_with_version: built,
                current_version: version,
            }),
        ),
        _ => (
            cli,
            Observation::unverified("unrecognized-status-output"),
            None,
        ),
    })
}

/// `scanOperationalTools(cwd, config)`.
///
/// # Errors
/// A `codegraph status` answer that is valid JSON this port cannot carry.
pub fn scan_operational_tools(
    host: &Host<'_>,
    cwd: &str,
    config: &Config,
) -> Result<OperationalTools, Unmodeled> {
    let tgrep = plugin_enabled(config, "tgrep").then(|| scan_tgrep(host, cwd));
    let codegraph = if plugin_enabled(config, "codegraph") {
        Some(scan_codegraph(host, cwd)?)
    } else {
        None
    };
    let engram = plugin_enabled(config, "engram").then(|| EngramDiagnostic {
        cli: if has_binary(host.env, host.process_cwd, "engram") {
            Observation::unverified("no-read-query")
        } else {
            Observation::unverified("binary-missing")
        },
        mcp: Observation::unverified("no-mcp-handshake"),
        read: Observation::unverified("no-read-query"),
        write: Observation::unverified("runtime-identity-unavailable"),
    });
    Ok(OperationalTools {
        tgrep,
        codegraph,
        engram,
    })
}

// ---------------------------------------------------------------------------------------------
// Codegraph wiring
// ---------------------------------------------------------------------------------------------

/// `CodegraphIndexState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodegraphIndexState {
    /// No `codegraph` on `PATH`.
    BinaryMissing,
    /// `initialized: false`.
    Missing,
    /// An index that needs work; the reason as the TS names it.
    Stale(&'static str),
    /// Fresh.
    Fresh,
    /// Anything else.
    Unknown,
}

impl CodegraphIndexState {
    /// `f.state.kind === "stale" ? "stale (reason)" : kind`, the text of the index row.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::BinaryMissing => "binary-missing".to_owned(),
            Self::Missing => "missing".to_owned(),
            Self::Stale(reason) => format!("stale ({reason})"),
            Self::Fresh => "fresh".to_owned(),
            Self::Unknown => "unknown".to_owned(),
        }
    }
}

/// `CodegraphWiringReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegraphWiringReport {
    /// `index`.
    pub index: CodegraphIndexState,
    /// `grantedAgents`.
    pub granted_agents: Vec<String>,
    /// `ungrantedAgents`.
    pub ungranted_agents: Vec<String>,
    /// `projectPathRule`; `None` when no instructions file exists.
    pub project_path_rule: Option<bool>,
}

/// `classifyCodegraphStatus(raw)`.
///
/// # Errors
/// Valid JSON this port cannot carry.
pub fn classify_codegraph_status(raw: &str) -> Result<CodegraphIndexState, Unmodeled> {
    let parsed = match js_json::parse_checked(raw) {
        Ok(parsed) => parsed,
        Err(ParseFailure::Invalid(_)) => return Ok(CodegraphIndexState::Unknown),
        Err(ParseFailure::Unmodeled) => return Err(Unmodeled),
    };
    let Some(root) = plain(Some(&parsed)) else {
        return Ok(CodegraphIndexState::Unknown);
    };
    match field(root, "initialized") {
        Some(JsValue::Bool(false)) => return Ok(CodegraphIndexState::Missing),
        Some(JsValue::Bool(true)) => {}
        _ => return Ok(CodegraphIndexState::Unknown),
    }
    if let Some(index) = plain(field(root, "index"))
        && matches!(
            field(index, "reindexRecommended"),
            Some(JsValue::Bool(true))
        )
    {
        return Ok(CodegraphIndexState::Stale("reindex-recommended"));
    }
    if let Some(JsValue::Object(pending)) = field(root, "pendingChanges")
        && pending
            .entries()
            .iter()
            .any(|(_, n)| matches!(n, JsValue::Number(n) if *n > 0.0))
    {
        return Ok(CodegraphIndexState::Stale("pending-changes"));
    }
    if plain(field(root, "worktreeMismatch")).is_some() {
        return Ok(CodegraphIndexState::Stale("worktree-mismatch"));
    }
    Ok(CodegraphIndexState::Fresh)
}

/// `toolsOf(markdown)`: the `tools:` of the front matter, `None` without one.
fn tools_of(markdown: &str) -> Option<Vec<String>> {
    let body = markdown.strip_prefix("---\n")?;
    let end = body.find("\n---")?;
    let line = body[..end].split('\n').find(|l| l.starts_with("tools:"))?;
    Some(
        line["tools:".len()..]
            .split(',')
            .map(|t| js_trim(t).to_owned())
            .filter(|t| !t.is_empty())
            .collect(),
    )
}

fn grants(tools: &[String]) -> bool {
    tools
        .iter()
        .any(|t| t == CODEGRAPH_TOOL || t == CODEGRAPH_WILDCARD)
}

/// `allowList(cwd)`: `permissions.allow` strings of `.claude/settings.json`, `[]` when it cannot
/// be read or parsed.
fn allow_list(cwd: &Path) -> Result<Vec<String>, Unmodeled> {
    let path = cwd.join(".claude/settings.json");
    let JsonFile::Parsed(parsed) = (match read_json_file(&path) {
        Ok(parsed) => parsed,
        // An absent file is `[]` too: the read throws and the TS catches it.
        Err(_) if !path.exists() => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }) else {
        return Ok(Vec::new());
    };
    let Some(JsValue::Array(allow)) = plain(Some(&parsed))
        .and_then(|root| plain(field(root, "permissions")))
        .and_then(|permissions| field(permissions, "allow"))
    else {
        return Ok(Vec::new());
    };
    allow
        .iter()
        .filter_map(|a| match a {
            JsValue::String(text) => Some(text.to_rust().ok_or(Unmodeled)),
            _ => None,
        })
        .collect()
}

/// `readFileSync(path, "utf-8")` for a file that must read: a failure is the TS crashing, so the
/// caller delegates.
fn read_lossy(path: &Path) -> Result<String, Unmodeled> {
    std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .map_err(|_| Unmodeled)
}

/// `scanCodegraphWiring(cwd, config)`: `None` when the codegraph plugin is not enabled.
///
/// # Errors
/// Anything the TS would crash on (an unreadable agent file, a directory that does not list), and
/// JSON this port cannot carry.
pub fn scan_codegraph_wiring(
    host: &Host<'_>,
    cwd: &str,
    config: &Config,
) -> Result<Option<CodegraphWiringReport>, Unmodeled> {
    if !plugin_enabled(config, "codegraph") {
        return Ok(None);
    }
    let index = if has_binary(host.env, host.process_cwd, "codegraph") {
        let request = Request {
            program: "codegraph",
            args: &["status", "--json", cwd],
            cwd: host.process_cwd,
            env: host.env,
            input: None,
            timeout: PROBE_TIMEOUT,
        };
        match host.runner.run(&request) {
            Ok(output) if output.status.code() == Some(0) => {
                classify_codegraph_status(&String::from_utf8_lossy(&output.stdout))?
            }
            _ => CodegraphIndexState::Unknown,
        }
    } else {
        CodegraphIndexState::BinaryMissing
    };

    let root = Path::new(cwd);
    let allowed = grants(&allow_list(root)?);
    let mut granted = Vec::new();
    let mut ungranted = Vec::new();
    let agents_dir = root.join(".claude/agents");
    if agents_dir.exists() {
        let mut files: Vec<String> = std::fs::read_dir(&agents_dir)
            .map_err(|_| Unmodeled)?
            .map(|entry| {
                entry
                    .map_err(|_| Unmodeled)
                    .and_then(|e| e.file_name().into_string().map_err(|_| Unmodeled))
            })
            .collect::<Result<_, _>>()?;
        files.retain(|f| f.ends_with(".md"));
        files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        for file in files {
            let tools = tools_of(&read_lossy(&agents_dir.join(&file))?);
            let has = tools.map_or(allowed, |tools| grants(&tools) || allowed);
            let name = file[..file.len() - ".md".len()].to_owned();
            if has {
                granted.push(name);
            } else {
                ungranted.push(name);
            }
        }
    }

    let mut project_path_rule = None;
    for name in ["CLAUDE.md", "AGENTS.md"] {
        let path = root.join(name);
        if !path.exists() {
            continue;
        }
        let found = read_lossy(&path)?.contains("projectPath");
        project_path_rule = Some(found);
        if found {
            break;
        }
    }
    Ok(Some(CodegraphWiringReport {
        index,
        granted_agents: granted,
        ungranted_agents: ungranted,
        project_path_rule,
    }))
}

/// `CodegraphWiringFinding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodegraphWiringFinding {
    /// The index is not fresh.
    Index(CodegraphIndexState),
    /// No agent carries the grant.
    NoGrant,
    /// Some agents lack it.
    UngrantedAgents(Vec<String>),
    /// The routing block lacks the `projectPath` rule.
    ProjectPathRuleMissing,
}

/// `codegraphWiringFindings(report)`: what is worth showing.
#[must_use]
pub fn codegraph_wiring_findings(report: &CodegraphWiringReport) -> Vec<CodegraphWiringFinding> {
    let mut out = Vec::new();
    if report.index != CodegraphIndexState::Fresh {
        out.push(CodegraphWiringFinding::Index(report.index.clone()));
    }
    if report.granted_agents.is_empty() && !report.ungranted_agents.is_empty() {
        out.push(CodegraphWiringFinding::NoGrant);
    } else if !report.ungranted_agents.is_empty() {
        out.push(CodegraphWiringFinding::UngrantedAgents(
            report.ungranted_agents.clone(),
        ));
    }
    if report.project_path_rule == Some(false) {
        out.push(CodegraphWiringFinding::ProjectPathRuleMissing);
    }
    out
}

#[cfg(test)]
mod tests {
    #![cfg_attr(
        not(unix),
        allow(
            unused_imports,
            dead_code,
            reason = "Unix-only tests are gated, so their helpers are unused on Windows"
        )
    )]
    use super::*;
    use crate::process::{RecordedRunner, Recording};

    fn config(json: &str) -> Config {
        Config {
            data: js_json::parse(json).unwrap_or(JsValue::Null),
            warnings: Vec::new(),
        }
    }

    fn recording(tool: &str, args: &[&str], status: u8, stdout: &str, stderr: &str) -> Recording {
        Recording {
            tool: tool.to_owned(),
            version: "1".to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            status,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
        }
    }

    /// A temp repo and a `PATH` with fake executables for `tools`.
    struct Repo(
        std::path::PathBuf,
        Vec<(std::ffi::OsString, std::ffi::OsString)>,
    );

    impl Repo {
        #[cfg(unix)]
        fn new(name: &str, tools: &[&str]) -> Self {
            use std::os::unix::fs::PermissionsExt as _;
            let dir =
                std::env::temp_dir().join(format!("navori-optools-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let bin = dir.join("bin");
            let _ = std::fs::create_dir_all(&bin);
            for tool in tools {
                let path = bin.join(tool);
                let _ = std::fs::write(&path, "#!/bin/sh\n");
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
            let env = vec![("PATH".into(), bin.into_os_string())];
            Self(dir, env)
        }

        fn cwd(&self) -> String {
            self.0.join("repo").to_string_lossy().into_owned()
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const STALE: &str =
        "Index status for /r\n  Files:    3\n  Updated:  1d ago\n  Server:   not running\n";

    #[test]
    fn parses_the_three_tgrep_states_and_anything_else() {
        assert_eq!(
            parse_tgrep_status("No index found at /r\n"),
            TgrepStatus::NoIndex
        );
        assert_eq!(
            parse_tgrep_status("Server status for /r\n"),
            TgrepStatus::Serving
        );
        assert_eq!(
            parse_tgrep_status(STALE),
            TgrepStatus::Stale(TgrepIndexFreshness {
                age: "1d".to_owned(),
                root_path: "/r".to_owned()
            })
        );
        // an index with a server, or a format that changed: silence
        assert_eq!(
            parse_tgrep_status("Index status for /r\n  Updated: 1d ago\n  Server: running\n"),
            TgrepStatus::Unrecognized
        );
        assert_eq!(parse_tgrep_status(""), TgrepStatus::Unrecognized);
    }

    #[test]
    fn probe_reasons_follow_the_ts_order() {
        let r = probe_failure_reason;
        assert_eq!(
            r("", "x", "UNABLE_TO_VERIFY_LEAF_SIGNATURE"),
            "ca-or-tls-error"
        );
        assert_eq!(
            r("", "self signed CERT", "permission denied"),
            "ca-or-tls-error"
        );
        assert_eq!(r("EACCES", "", ""), "permission-denied");
        assert_eq!(r("", "sqlite_cantopen", ""), "permission-denied");
        assert_eq!(r("ETIMEDOUT", "spawnSync tgrep ETIMEDOUT", ""), "timeout");
        assert_eq!(r("", "", "ECONNREFUSED"), "network-unreachable");
        assert_eq!(r("", "", "Session expired"), "invalid-session");
        assert_eq!(
            r("", "Command failed: tgrep status /x", ""),
            "status-command-failed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn tgrep_is_absent_stale_failed_or_serving() -> Result<(), Unmodeled> {
        let cfg = config(r#"{"plugins":{"tgrep":{"enabled":true}}}"#);
        // absent
        let repo = Repo::new("tgrep-absent", &[]);
        let runner = RecordedRunner::new(Vec::new());
        let host = Host {
            env: &repo.1,
            process_cwd: &repo.0,
            runner: &runner,
        };
        let diagnostic = scan_operational_tools(&host, &repo.cwd(), &cfg)?
            .tgrep
            .ok_or(Unmodeled)?;
        assert_eq!(diagnostic.cli.reason.as_deref(), Some("binary-missing"));
        assert!(runner.calls().is_empty());
        // present: each answer
        let repo = Repo::new("tgrep", &["tgrep"]);
        let cwd = repo.cwd();
        for (answer, reason, stale) in [
            (
                recording("tgrep", &["status", &cwd], 0, STALE, ""),
                None,
                true,
            ),
            (
                recording("tgrep", &["status", &cwd], 0, "Server status for /r\n", ""),
                None,
                false,
            ),
            (
                recording(
                    "tgrep",
                    &["status", &cwd],
                    1,
                    "",
                    "tls handshake: CERT_HAS_EXPIRED",
                ),
                Some("ca-or-tls-error"),
                false,
            ),
            (
                recording(
                    "tgrep",
                    &["status", &cwd],
                    1,
                    "",
                    "dial: connection refused ECONNREFUSED",
                ),
                Some("network-unreachable"),
                false,
            ),
            (
                recording("tgrep", &["status", &cwd], 1, "", "open: permission denied"),
                Some("permission-denied"),
                false,
            ),
            (
                recording("tgrep", &["status", &cwd], 1, "", "boom"),
                Some("status-command-failed"),
                false,
            ),
        ] {
            let runner = RecordedRunner::new(vec![answer]);
            let host = Host {
                env: &repo.1,
                process_cwd: &repo.0,
                runner: &runner,
            };
            let found = scan_operational_tools(&host, &cwd, &cfg)?
                .tgrep
                .ok_or(Unmodeled)?;
            assert_eq!(found.cli.reason.as_deref(), reason);
            assert_eq!(found.stale_index.is_some(), stale);
            assert_eq!(runner.calls().len(), 1);
        }
        // an answer nobody recorded is a spawn failure
        let runner = RecordedRunner::new(Vec::new());
        let host = Host {
            env: &repo.1,
            process_cwd: &repo.0,
            runner: &runner,
        };
        let found = scan_operational_tools(&host, &cwd, &cfg)?
            .tgrep
            .ok_or(Unmodeled)?;
        assert_eq!(found.cli.reason.as_deref(), Some("status-command-failed"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn codegraph_reads_the_index_directory_then_asks_once() -> Result<(), Unmodeled> {
        let cfg = config(r#"{"plugins":{"codegraph":{"enabled":true}}}"#);
        let repo = Repo::new("cg", &["codegraph"]);
        let cwd = repo.cwd();
        let _ = std::fs::create_dir_all(&cwd);
        let runner = RecordedRunner::new(Vec::new());
        let host = Host {
            env: &repo.1,
            process_cwd: &repo.0,
            runner: &runner,
        };
        // no index: no probe at all
        let found = scan_operational_tools(&host, &cwd, &cfg)?
            .codegraph
            .ok_or(Unmodeled)?;
        assert_eq!(found.index.state.as_deref(), Some("no-index"));
        assert_eq!(found.cli.reason.as_deref(), Some("no-status-query"));
        assert!(runner.calls().is_empty());
        // index present: drift, present, a shape nobody knows, a failure
        let _ = std::fs::create_dir_all(format!("{cwd}/.codegraph"));
        let args = ["status", "--json", cwd.as_str()];
        let drift =
            r#"{"version":"2.0.0","index":{"builtWithVersion":"1.0.0","reindexRecommended":true}}"#;
        let fresh = r#"{"version":"2.0.0","index":{"builtWithVersion":"2.0.0","reindexRecommended":false}}"#;
        for (out, status, state, drifted, reason) in [
            (drift, 0, Some("version-drift"), true, None),
            (fresh, 0, Some("present"), false, None),
            (
                r#"{"version":2}"#,
                0,
                None,
                false,
                Some("unrecognized-status-output"),
            ),
            ("not json", 0, None, false, Some("status-command-failed")),
            ("", 1, None, false, Some("status-command-failed")),
        ] {
            let runner = RecordedRunner::new(vec![recording("codegraph", &args, status, out, "")]);
            let host = Host {
                env: &repo.1,
                process_cwd: &repo.0,
                runner: &runner,
            };
            let found = scan_operational_tools(&host, &cwd, &cfg)?
                .codegraph
                .ok_or(Unmodeled)?;
            assert_eq!(found.index.state.as_deref(), state, "{out}");
            assert_eq!(found.index_drift.is_some(), drifted, "{out}");
            assert_eq!(found.index.reason.as_deref(), reason, "{out}");
            assert_eq!(runner.calls().len(), 1);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn engram_only_looks_for_its_binary() -> Result<(), Unmodeled> {
        let cfg = config(r#"{"plugins":{"engram":{"enabled":true}}}"#);
        for (tools, reason) in [
            (&[][..], "binary-missing"),
            (&["engram"][..], "no-read-query"),
        ] {
            let repo = Repo::new("engram", tools);
            let runner = RecordedRunner::new(Vec::new());
            let host = Host {
                env: &repo.1,
                process_cwd: &repo.0,
                runner: &runner,
            };
            let found = scan_operational_tools(&host, &repo.cwd(), &cfg)?
                .engram
                .ok_or(Unmodeled)?;
            assert_eq!(found.cli.reason.as_deref(), Some(reason));
            assert!(runner.calls().is_empty());
        }
        Ok(())
    }

    #[test]
    fn classifies_what_codegraph_status_says() -> Result<(), Unmodeled> {
        let c = classify_codegraph_status;
        assert_eq!(c("nope")?, CodegraphIndexState::Unknown);
        assert_eq!(c("[]")?, CodegraphIndexState::Unknown);
        assert_eq!(c(r#"{"initialized":false}"#)?, CodegraphIndexState::Missing);
        assert_eq!(c(r#"{"initialized":1}"#)?, CodegraphIndexState::Unknown);
        assert_eq!(c(r#"{"initialized":true}"#)?, CodegraphIndexState::Fresh);
        assert_eq!(
            c(r#"{"initialized":true,"index":{"reindexRecommended":true}}"#)?,
            CodegraphIndexState::Stale("reindex-recommended")
        );
        assert_eq!(
            c(r#"{"initialized":true,"pendingChanges":{"added":0,"modified":2}}"#)?,
            CodegraphIndexState::Stale("pending-changes")
        );
        assert_eq!(
            c(r#"{"initialized":true,"pendingChanges":{"added":0},"worktreeMismatch":{}}"#)?,
            CodegraphIndexState::Stale("worktree-mismatch")
        );
        assert_eq!(
            c(r#"{"initialized":true,"worktreeMismatch":null}"#)?,
            CodegraphIndexState::Fresh
        );
        assert_eq!(c(r#"{"initialized":true,"a":"\ud800"}"#), Err(Unmodeled));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn the_wiring_counts_grants_agents_and_the_project_path_rule() -> Result<(), Unmodeled> {
        let cfg = config(r#"{"plugins":{"codegraph":{"enabled":true}}}"#);
        let repo = Repo::new("wiring", &[]);
        let cwd = repo.cwd();
        let agents = format!("{cwd}/.claude/agents");
        let _ = std::fs::create_dir_all(&agents);
        let write = |rel: &str, text: &str| {
            let _ = std::fs::write(format!("{cwd}/{rel}"), text);
        };
        write(
            ".claude/agents/b-granted.md",
            "---\nname: b\ntools: Read, mcp__codegraph__codegraph_explore\n---\nx",
        );
        write(
            ".claude/agents/a-plain.md",
            "---\nname: a\ntools: Read, Grep\n---\nx",
        );
        write(".claude/agents/c-inherits.md", "no front matter");
        write(".claude/agents/ignored.txt", "x");
        write("CLAUDE.md", "routing without the rule");
        let runner = RecordedRunner::new(Vec::new());
        let host = Host {
            env: &repo.1,
            process_cwd: &repo.0,
            runner: &runner,
        };
        let report = scan_codegraph_wiring(&host, &cwd, &cfg)?.ok_or(Unmodeled)?;
        assert_eq!(report.index, CodegraphIndexState::BinaryMissing);
        assert_eq!(report.granted_agents, ["b-granted"]);
        assert_eq!(report.ungranted_agents, ["a-plain", "c-inherits"]);
        assert_eq!(report.project_path_rule, Some(false));
        assert_eq!(
            codegraph_wiring_findings(&report),
            [
                CodegraphWiringFinding::Index(CodegraphIndexState::BinaryMissing),
                CodegraphWiringFinding::UngrantedAgents(vec![
                    "a-plain".into(),
                    "c-inherits".into()
                ]),
                CodegraphWiringFinding::ProjectPathRuleMissing,
            ]
        );
        // a wildcard in the allow list grants every agent, and the rule is found
        write(
            ".claude/settings.json",
            r#"{"permissions":{"allow":["mcp__codegraph__*"]}}"#,
        );
        write("CLAUDE.md", "pass projectPath always");
        let report = scan_codegraph_wiring(&host, &cwd, &cfg)?.ok_or(Unmodeled)?;
        assert!(report.ungranted_agents.is_empty());
        assert_eq!(report.project_path_rule, Some(true));
        // not enabled: nothing to say
        assert_eq!(scan_codegraph_wiring(&host, &cwd, &config("{}"))?, None);
        Ok(())
    }

    #[test]
    fn no_agent_with_the_grant_is_its_own_finding() {
        let report = CodegraphWiringReport {
            index: CodegraphIndexState::Fresh,
            granted_agents: Vec::new(),
            ungranted_agents: vec!["a".into()],
            project_path_rule: None,
        };
        assert_eq!(
            codegraph_wiring_findings(&report),
            [CodegraphWiringFinding::NoGrant]
        );
    }
}
