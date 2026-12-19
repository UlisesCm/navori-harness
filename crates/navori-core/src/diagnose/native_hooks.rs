//! Port of `lib/diagnose/native-hooks.ts` (`detectNativeHooks`, `listWorktreePaths`) and of
//! `scanNativeHooks` (`commands/doctor.ts`, spec 0045 D3, spec 0060 T23, R73): the native git
//! hooks against the config's declarations. Read-only: it inspects files and asks git where the
//! hooks live (through a [`ProcessRunner`], D42), and never runs a hook.
//!
//! A git answer that is not UTF-8 is [`Unmodeled`]: the caller delegates.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::config::Config;
use crate::diagnose::doctor_assets::{gate_command, normalized_segments};
use crate::diagnose::health::Unmodeled;
use crate::js_json::JsValue;
use crate::platform::fsmeta;
use crate::posix::{self, js_trim};
use crate::process::{Env, ProcessRunner, Request};
use crate::render::plugins::PluginsLoadResult;

/// The git events whose native hook can stand in for navori's commit gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeHookEvent {
    /// `pre-commit`.
    PreCommit,
    /// `pre-push`.
    PrePush,
}

impl NativeHookEvent {
    /// The TS spelling (also the hook file's name).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PreCommit => "pre-commit",
            Self::PrePush => "pre-push",
        }
    }
}

/// `NativeHookManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeHookManager {
    /// `husky`.
    Husky,
    /// `lefthook`.
    Lefthook,
    /// `pre-commit`.
    PreCommit,
    /// `plain`.
    Plain,
}

impl NativeHookManager {
    /// The TS spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Husky => "husky",
            Self::Lefthook => "lefthook",
            Self::PreCommit => "pre-commit",
            Self::Plain => "plain",
        }
    }
}

/// `NativeHookAbsence`: why a hook counts as absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeHookAbsence {
    /// `unknown-git`.
    UnknownGit,
    /// `missing`.
    Missing,
    /// `not-executable`.
    NotExecutable,
    /// `empty`.
    Empty,
    /// `husky-stub`.
    HuskyStub,
    /// `no-lefthook-config`.
    NoLefthookConfig,
    /// `no-pre-commit-config`.
    NoPreCommitConfig,
    /// `pre-commit-stage-missing`.
    PreCommitStageMissing,
    /// `no-user-content`.
    NoUserContent,
}

impl NativeHookAbsence {
    /// The TS spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnknownGit => "unknown-git",
            Self::Missing => "missing",
            Self::NotExecutable => "not-executable",
            Self::Empty => "empty",
            Self::HuskyStub => "husky-stub",
            Self::NoLefthookConfig => "no-lefthook-config",
            Self::NoPreCommitConfig => "no-pre-commit-config",
            Self::PreCommitStageMissing => "pre-commit-stage-missing",
            Self::NoUserContent => "no-user-content",
        }
    }
}

/// `NativeHookState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHookState {
    /// The event.
    pub event: NativeHookEvent,
    /// Whether the hook counts as active here.
    pub active: bool,
    /// Manager that generated the hook, when the file exists and was recognised.
    pub manager: Option<NativeHookManager>,
    /// Absolute path of the hook file as git resolves it; `None` when git is unknown.
    pub path: Option<String>,
    /// Set exactly when `active` is false.
    pub absence: Option<NativeHookAbsence>,
}

/// `NativeHooksDetection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHooksDetection {
    /// `git rev-parse --show-toplevel` of `cwd`; `None` outside a work tree.
    pub top: Option<String>,
    /// The resolved hooks directory.
    pub hooks_dir: Option<String>,
    /// Output of `git --version`.
    pub git_version: Option<String>,
    /// `hooks["pre-commit"]`.
    pub pre_commit: NativeHookState,
    /// `hooks["pre-push"]`.
    pub pre_push: NativeHookState,
}

/// `git -C <dir> <args>` with the TS semantics: stdout trimmed, `None` when git failed or is
/// absent.
struct Git<'a> {
    base: &'a Path,
    runner: &'a dyn ProcessRunner,
    env: &'a Env,
}

impl Git<'_> {
    fn run(&self, dir: &str, args: &[&str]) -> Result<Option<String>, Unmodeled> {
        let mut argv = vec!["-C", dir];
        argv.extend_from_slice(args);
        let request = Request {
            program: "git",
            args: &argv,
            cwd: self.base,
            env: self.env,
            input: None,
            // `execFileSync` without a timeout; the bound only guards a hung child.
            timeout: Duration::from_secs(60 * 60),
        };
        let Ok(output) = self.runner.run(&request) else {
            return Ok(None);
        };
        if output.status.code() != Some(0) {
            return Ok(None);
        }
        let text = String::from_utf8(output.stdout).map_err(|_| Unmodeled)?;
        Ok(Some(js_trim(&text).to_owned()))
    }
}

/// `supportsHooksPath`: `core.hooksPath` exists since git 2.9. The first `<digits>.<digits>` of
/// the version line decides.
fn supports_hooks_path(version: Option<&str>) -> bool {
    static VERSION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(\d+)\.(\d+)").ok());
    let Some(caps) = version.and_then(|v| VERSION.as_ref()?.captures(v)) else {
        return false;
    };
    let number = |index: usize| {
        caps.get(index)
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    };
    let (major, minor) = (number(1), number(2));
    major > 2 || (major == 2 && minor >= 9)
}

fn absent(
    event: NativeHookEvent,
    path: Option<&str>,
    absence: NativeHookAbsence,
    manager: Option<NativeHookManager>,
) -> NativeHookState {
    NativeHookState {
        event,
        active: false,
        manager,
        path: path.map(str::to_owned),
        absence: Some(absence),
    }
}

/// A non-shebang, non-comment, non-blank line: something the user wrote.
fn has_user_content(text: &str) -> bool {
    text.split('\n').any(|raw| {
        let line = js_trim(raw);
        !line.is_empty() && !line.starts_with('#')
    })
}

fn is_non_empty_regular(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

/// `readSafe`: the file as UTF-8 (invalid bytes replaced), `""` on any error.
fn read_safe(path: &str) -> String {
    std::fs::read(path).map_or_else(
        |_| String::new(),
        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// `dirname` of an absolute, normalized path.
fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &path[..index],
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether a lefthook config in `top` declares `event`.
fn lefthook_declares(top: &str, event: NativeHookEvent) -> bool {
    static CONFIG: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^\.?lefthook(-local)?\.(ya?ml|json|toml)$").ok());
    let Some(config) = CONFIG.as_ref() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(top) else {
        return false;
    };
    let name = event.as_str();
    let (Ok(json), Ok(toml), Ok(yaml)) = (
        Regex::new(&format!(r#""{name}"\s*:"#)),
        Regex::new(&format!(r"(?m)^\[{name}[\].]")),
        Regex::new(&format!(r"(?m)^{name}\s*:")),
    ) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let file = entry.file_name();
        let Some(file) = file.to_str().filter(|n| config.is_match(n)) else {
            return false;
        };
        let text = read_safe(&posix::join(&[top, file]));
        if file.ends_with(".json") {
            json.is_match(&text)
        } else if file.ends_with(".toml") {
            toml.is_match(&text)
        } else {
            yaml.is_match(&text)
        }
    })
}

/// `classify`: one hook file against the managers' fingerprints.
fn classify(
    event: NativeHookEvent,
    top: &str,
    hooks_dir: &str,
    file: &str,
) -> Result<NativeHookState, Unmodeled> {
    static HUSKY_STUB: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"(?m)^\s*\.\s+"\$\(dirname "\$0"\)/h"\s*$"#).ok());
    let at = Some(file);
    if !Path::new(file).exists() {
        return Ok(absent(event, at, NativeHookAbsence::Missing, None));
    }
    let Ok(meta) = std::fs::metadata(file) else {
        return Ok(absent(event, at, NativeHookAbsence::Missing, None));
    };
    if !meta.is_file() {
        return Ok(absent(event, at, NativeHookAbsence::Missing, None));
    }
    if meta.len() == 0 {
        return Ok(absent(event, at, NativeHookAbsence::Empty, None));
    }
    let executable = fsmeta::is_executable(&meta).unwrap_or(true);
    if !executable {
        return Ok(absent(event, at, NativeHookAbsence::NotExecutable, None));
    }

    let text = read_safe(file);
    let active = |manager: NativeHookManager| NativeHookState {
        event,
        active: true,
        manager: Some(manager),
        path: Some(file.to_owned()),
        absence: None,
    };

    // husky v9: the file git runs is a stub; the user's script lives one level up.
    let husky_dir =
        basename(hooks_dir) == "_" && Path::new(&posix::join(&[hooks_dir, "h"])).exists();
    let stub = HUSKY_STUB.as_ref().is_some_and(|re| re.is_match(&text));
    if husky_dir || stub {
        let user_script = posix::join(&[dirname(hooks_dir), event.as_str()]);
        return Ok(if is_non_empty_regular(&user_script) {
            active(NativeHookManager::Husky)
        } else {
            absent(
                event,
                at,
                NativeHookAbsence::HuskyStub,
                Some(NativeHookManager::Husky),
            )
        });
    }
    if text.contains("lefthook") {
        return Ok(if lefthook_declares(top, event) {
            active(NativeHookManager::Lefthook)
        } else {
            absent(
                event,
                at,
                NativeHookAbsence::NoLefthookConfig,
                Some(NativeHookManager::Lefthook),
            )
        });
    }
    if text.contains("File generated by pre-commit") {
        let config = posix::join(&[top, ".pre-commit-config.yaml"]);
        let pre_commit = Some(NativeHookManager::PreCommit);
        if !Path::new(&config).exists() {
            return Ok(absent(
                event,
                at,
                NativeHookAbsence::NoPreCommitConfig,
                pre_commit,
            ));
        }
        if event == NativeHookEvent::PrePush && !read_safe(&config).contains("pre-push") {
            return Ok(absent(
                event,
                at,
                NativeHookAbsence::PreCommitStageMissing,
                pre_commit,
            ));
        }
        return Ok(active(NativeHookManager::PreCommit));
    }
    Ok(if has_user_content(&text) {
        active(NativeHookManager::Plain)
    } else {
        absent(
            event,
            at,
            NativeHookAbsence::NoUserContent,
            Some(NativeHookManager::Plain),
        )
    })
}

/// `detectNativeHooks(cwd)`: `pre-commit` and `pre-push` in the clone or worktree holding `cwd`.
/// The hooks directory comes from `git rev-parse --git-path hooks` run in the toplevel, so a
/// relative `core.hooksPath` resolves per worktree.
///
/// # Errors
/// A git answer that is not UTF-8.
pub fn detect_native_hooks(
    cwd: &str,
    base: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<NativeHooksDetection, Unmodeled> {
    let git = Git { base, runner, env };
    let git_version = git.run(cwd, &["--version"])?;
    let top = git.run(cwd, &["rev-parse", "--show-toplevel"])?;
    let rel = match &top {
        Some(top) => git.run(top, &["rev-parse", "--git-path", "hooks"])?,
        None => None,
    };
    let (Some(top_dir), Some(rel)) = (&top, rel) else {
        return Ok(unknown(top, git_version));
    };
    if rel.is_empty() || !supports_hooks_path(git_version.as_deref()) {
        return Ok(unknown(top, git_version));
    }
    let hooks_dir = posix::resolve(top_dir, &rel);
    let file = |event: NativeHookEvent| posix::join(&[&hooks_dir, event.as_str()]);
    let pre_commit = classify(
        NativeHookEvent::PreCommit,
        top_dir,
        &hooks_dir,
        &file(NativeHookEvent::PreCommit),
    )?;
    let pre_push = classify(
        NativeHookEvent::PrePush,
        top_dir,
        &hooks_dir,
        &file(NativeHookEvent::PrePush),
    )?;
    Ok(NativeHooksDetection {
        top,
        hooks_dir: Some(hooks_dir),
        git_version,
        pre_commit,
        pre_push,
    })
}

fn unknown(top: Option<String>, git_version: Option<String>) -> NativeHooksDetection {
    NativeHooksDetection {
        top,
        hooks_dir: None,
        git_version,
        pre_commit: absent(
            NativeHookEvent::PreCommit,
            None,
            NativeHookAbsence::UnknownGit,
            None,
        ),
        pre_push: absent(
            NativeHookEvent::PrePush,
            None,
            NativeHookAbsence::UnknownGit,
            None,
        ),
    }
}

/// `listWorktreePaths(cwd)`: paths from `git worktree list --porcelain`; empty outside git.
///
/// # Errors
/// A git answer that is not UTF-8.
pub fn list_worktree_paths(
    cwd: &str,
    base: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Vec<String>, Unmodeled> {
    let git = Git { base, runner, env };
    let Some(out) = git.run(cwd, &["worktree", "list", "--porcelain"])? else {
        return Ok(Vec::new());
    };
    Ok(out
        .split('\n')
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(str::to_owned)
        .collect())
}

/// `NativeHookFinding.level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingLevel {
    /// `info`.
    Info,
    /// `warning`.
    Warning,
    /// `error`.
    Error,
}

/// `NativeHookFinding.code`, with the payload each code carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingCode {
    /// `found`.
    Found(NativeHookState),
    /// `gate-declared-missing`.
    GateDeclaredMissing {
        /// The absent `pre-commit`.
        state: NativeHookState,
        /// `git --version`.
        git_version: Option<String>,
    },
    /// `plugin-declared-missing`.
    PluginDeclaredMissing {
        /// The plugin id.
        plugin: String,
        /// `git --version`.
        git_version: Option<String>,
    },
    /// `plugin-only-guarantee`.
    PluginOnlyGuarantee(String),
    /// `duplicate`.
    Duplicate(NativeHookState),
    /// `worktree-missing`.
    WorktreeMissing(String),
}

/// `NativeHookFinding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHookFinding {
    /// Severity.
    pub level: FindingLevel,
    /// What was found.
    pub code: FindingCode,
}

/// `NativeHooksReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHooksReport {
    /// The detection of `cwd`.
    pub detection: NativeHooksDetection,
    /// Findings, in the TS order.
    pub findings: Vec<NativeHookFinding>,
    /// Count of `error` findings; they flip the health verdict.
    pub errors: usize,
}

/// `scanNativeHooks(cwd, config)`: `None` outside git when nothing is declared.
///
/// - Always (inside git): one info finding per event with manager and path.
/// - `qualityGate.nativeHooks` declared and `pre-commit` not active in THIS clone/worktree:
///   error. Undeclared and active: duplicate warning.
/// - Plugins whose hooks `nativeHook` omitted: an info, and an error when both events are absent.
/// - With any declaration, a warning per `.claude/worktrees/` worktree whose `pre-commit` is
///   absent.
///
/// # Errors
/// A git answer that is not UTF-8.
pub fn scan_native_hooks(
    cwd: &str,
    config: &Config,
    plugins: &PluginsLoadResult,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Option<NativeHooksReport>, Unmodeled> {
    let base = Path::new(cwd);
    let gate_declared = match &config.data {
        JsValue::Object(root) => match root.get("qualityGate") {
            Some(JsValue::Object(gate)) => gate.get("nativeHooks") == Some(&JsValue::Bool(true)),
            _ => false,
        },
        _ => false,
    };
    let omitted: Vec<String> = plugins
        .loaded
        .iter()
        .filter(|p| p.native_hook_omitted)
        .map(|p| p.manifest_id())
        .collect();
    let declared = gate_declared || !omitted.is_empty();
    let detection = detect_native_hooks(cwd, base, runner, env)?;
    if detection.top.is_none() && !declared {
        return Ok(None);
    }

    let mut findings = Vec::new();
    for state in [&detection.pre_commit, &detection.pre_push] {
        findings.push(NativeHookFinding {
            level: FindingLevel::Info,
            code: FindingCode::Found(state.clone()),
        });
    }
    let commit = &detection.pre_commit;
    let push = &detection.pre_push;
    if gate_declared && !commit.active {
        findings.push(NativeHookFinding {
            level: FindingLevel::Error,
            code: FindingCode::GateDeclaredMissing {
                state: commit.clone(),
                git_version: detection.git_version.clone(),
            },
        });
    }
    if !gate_declared && commit.active {
        findings.push(NativeHookFinding {
            level: FindingLevel::Warning,
            code: FindingCode::Duplicate(commit.clone()),
        });
    }
    for plugin in omitted {
        findings.push(NativeHookFinding {
            level: FindingLevel::Info,
            code: FindingCode::PluginOnlyGuarantee(plugin.clone()),
        });
        if !commit.active && !push.active {
            findings.push(NativeHookFinding {
                level: FindingLevel::Error,
                code: FindingCode::PluginDeclaredMissing {
                    plugin,
                    git_version: detection.git_version.clone(),
                },
            });
        }
    }
    if declared && let Some(top) = &detection.top {
        for path in list_worktree_paths(top, base, runner, env)? {
            if !path.contains("/.claude/worktrees/") || path == *top {
                continue;
            }
            if !detect_native_hooks(&path, base, runner, env)?
                .pre_commit
                .active
            {
                findings.push(NativeHookFinding {
                    level: FindingLevel::Warning,
                    code: FindingCode::WorktreeMissing(path),
                });
            }
        }
    }
    let errors = findings
        .iter()
        .filter(|f| f.level == FindingLevel::Error)
        .count();
    Ok(Some(NativeHooksReport {
        detection,
        findings,
        errors,
    }))
}

/// Native-only (#1990): which gate chain a repeating hook repeats; `full` wins when both do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatedGate {
    /// `qualityGate.fast`.
    Fast,
    /// `qualityGate.full`.
    Full,
}

impl RepeatedGate {
    /// The `navori gate <kind>` argument.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Full => "full",
        }
    }
}

/// Native-only (#1990): why `navori doctor --fix` leaves a repeating hook alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfixable {
    /// Not UTF-8, or line endings that are not consistent.
    Encoding,
    /// The repeated commands are not on contiguous lines of their own.
    NotContiguous,
    /// The commands sit inside a shell construct, or a construct before them may end the hook
    /// early (`exec`, `exit`, `trap`, `return`).
    Construct,
    /// A repeated line chains with `||`, `;`, `|`, `&`, or continues on the next line.
    UnsafeOperator,
    /// A repeated line expands a variable or a substitution that only the hook knows.
    LocalVars,
    /// The hook already holds a `navori:gate-reuse` marker that is not an exact generated block.
    Marker,
    /// The hook is a symbolic link or not a regular file.
    Symlink,
    /// The hook resolves outside the repository's toplevel (a shared `core.hooksPath`).
    OutsideRepo,
}

impl Unfixable {
    /// A stable spelling for the message catalog.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Encoding => "encoding",
            Self::NotContiguous => "not-contiguous",
            Self::Construct => "construct",
            Self::UnsafeOperator => "unsafe-operator",
            Self::LocalVars => "local-vars",
            Self::Marker => "marker",
            Self::Symlink => "symlink",
            Self::OutsideRepo => "outside-repo",
        }
    }
}

/// Native-only (#1990): the text of a hook before and after the rewrite `doctor --fix` offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFix {
    /// The hook as it was read.
    pub before: String,
    /// The hook with the repeated lines inside the generated block.
    pub after: String,
}

/// Native-only (spec 0075 R4): a repo-owned git hook that runs the same chain as
/// `qualityGate.fast` or `full`, so the gate runs twice for one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateRepeated {
    /// The event whose hook repeats the gate.
    pub event: NativeHookEvent,
    /// The script that does it (husky: the user's script, not the stub).
    pub path: String,
    /// The chain it repeats.
    pub gate: RepeatedGate,
    /// The rewrite `navori doctor --fix` offers, or why it does not.
    pub fix: Result<GateFix, Unfixable>,
}

const MARKER_START: &str = "# navori:gate-reuse start (qualityGate.";
const MARKER_END: &str = "# navori:gate-reuse end";
const ARM_OPEN: &str = "  2|69|127)";
const ARM_CLOSE: &str = "    ;;";

/// The generated block that replaces `original` (the repeated lines, verbatim). `navori gate`
/// runs only when the binary is on `PATH` and knows the subcommand; a refusal (2), an unmodeled
/// stop (69) or a missing binary (127) fall through to the original lines, and any other
/// failure ends the hook with the gate's own exit code.
fn render_block(gate: RepeatedGate, original: &[&str]) -> Vec<String> {
    let kind = gate.as_str();
    let mut out = vec![
        format!(
            "{MARKER_START}{kind}) - navori doctor --fix; reuses a recorded green, else runs the original lines"
        ),
        "navori_gate_rc=127".to_owned(),
        "if command -v navori >/dev/null 2>&1; then".to_owned(),
        format!("  navori_gate_out=$(navori gate {kind}) && navori_gate_rc=0 || navori_gate_rc=$?"),
        "  printf '%s\\n' \"$navori_gate_out\"".to_owned(),
        "  case \"$navori_gate_out\" in".to_owned(),
        format!("    \"navori gate {kind}: exit \"*|\"navori gate {kind}: PASS (cached \"*) ;;"),
        "    *) navori_gate_rc=127 ;;".to_owned(),
        "  esac".to_owned(),
        "fi".to_owned(),
        "case \"$navori_gate_rc\" in".to_owned(),
        "  0) ;;".to_owned(),
        ARM_OPEN.to_owned(),
    ];
    out.extend(original.iter().map(|line| {
        if line.is_empty() {
            String::new()
        } else {
            format!("    {line}")
        }
    }));
    out.push(ARM_CLOSE.to_owned());
    out.push("  *) exit \"$navori_gate_rc\" ;;".to_owned());
    out.push("esac".to_owned());
    out.push(MARKER_END.to_owned());
    out
}

/// The lines of `text` and its line ending; `Err` when it mixes `\n` and `\r\n` or holds a stray
/// `\r`.
fn split_lines(text: &str) -> Result<(Vec<&str>, &'static str), Unfixable> {
    if !text.contains('\r') {
        return Ok((text.split('\n').collect(), "\n"));
    }
    let lf = text.matches('\n').count();
    if text.matches("\r\n").count() != lf || text.matches('\r').count() != lf {
        return Err(Unfixable::Encoding);
    }
    Ok((text.split("\r\n").collect(), "\r\n"))
}

/// The `[start, end]` line span of a block that is byte for byte what [`render_block`] makes
/// from its own else branch; markers alone never count (a spoofed pair hides nothing).
fn exact_block(lines: &[&str]) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| l.starts_with(MARKER_START))?;
    let end = start + lines[start..].iter().position(|l| *l == MARKER_END)?;
    let gate = match lines[start].get(MARKER_START.len()..)?.split(')').next()? {
        "fast" => RepeatedGate::Fast,
        "full" => RepeatedGate::Full,
        _ => return None,
    };
    let block = &lines[start..=end];
    let open = block.iter().position(|l| *l == ARM_OPEN)?;
    let close = open + block[open..].iter().position(|l| *l == ARM_CLOSE)?;
    let original: Vec<&str> = block[open + 1..close]
        .iter()
        .map(|l| {
            l.strip_prefix("    ")
                .or_else(|| l.is_empty().then_some(""))
        })
        .collect::<Option<_>>()?;
    (render_block(gate, &original) == block).then_some((start, end))
}

/// The hook text without its exact generated block.
fn without_block(text: &str) -> String {
    match split_lines(text) {
        Ok((lines, _)) => match exact_block(&lines) {
            Some((start, end)) => lines[..start]
                .iter()
                .chain(&lines[end + 1..])
                .copied()
                .collect::<Vec<_>>()
                .join("\n"),
            None => text.to_owned(),
        },
        Err(_) => text.to_owned(),
    }
}

/// Tokens that open (+1) or close (-1) a shell construct on one line.
fn construct_depth(line: &str) -> i32 {
    let mut depth = 0;
    for word in line.split(|c: char| c.is_whitespace() || c == ';') {
        match word {
            "if" | "case" | "for" | "while" | "until" | "{" | "(" => depth += 1,
            "fi" | "esac" | "done" | "}" | ")" => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Whether the line leaves the script or replaces the shell before the block can run.
fn ends_script(line: &str) -> bool {
    line.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '('))
        .any(|word| matches!(word, "exec" | "exit" | "trap" | "return"))
}

/// Native-only (#1990): `text` with the contiguous lines that run `gate` replaced by the
/// generated block, every other line (extra checks included) untouched, CRLF kept. Pure.
///
/// # Errors
/// [`Unfixable`] when the rewrite is not provably equivalent: see its variants.
pub fn plan_gate_reuse(bytes: &[u8], gate: &str, kind: RepeatedGate) -> Result<String, Unfixable> {
    let text = std::str::from_utf8(bytes).map_err(|_| Unfixable::Encoding)?;
    let (lines, eol) = split_lines(text)?;
    if lines.iter().any(|l| l.contains("navori:gate-reuse")) {
        return Err(Unfixable::Marker);
    }
    let wanted = normalized_segments(gate);
    let mut gate_lines: Vec<usize> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let segments = normalized_segments(line);
        if segments.is_empty() {
            continue;
        }
        let hits = segments.iter().filter(|s| wanted.contains(s)).count();
        if hits == 0 {
            continue;
        }
        let raw = js_trim(line);
        let flat = raw.replace("&&", "");
        let chained = flat.contains(['|', ';', '&', '`', '(', ')', '<', '>'])
            || raw.ends_with('\\')
            || raw.ends_with("&&")
            || raw.starts_with("&&");
        if hits < segments.len() {
            return Err(if chained {
                Unfixable::UnsafeOperator
            } else {
                Unfixable::NotContiguous
            });
        }
        if chained {
            return Err(Unfixable::UnsafeOperator);
        }
        if raw.contains(['$', '~']) {
            return Err(Unfixable::LocalVars);
        }
        if line.starts_with(char::is_whitespace) {
            return Err(Unfixable::Construct);
        }
        gate_lines.push(index);
    }
    let (Some(&first), Some(&last)) = (gate_lines.first(), gate_lines.last()) else {
        return Err(Unfixable::NotContiguous);
    };
    let covered: Vec<String> = gate_lines
        .iter()
        .flat_map(|&i| normalized_segments(lines[i]))
        .collect();
    if !wanted.iter().all(|s| covered.contains(s)) {
        return Err(Unfixable::NotContiguous);
    }
    if lines[first..=last]
        .iter()
        .enumerate()
        .any(|(offset, line)| {
            !gate_lines.contains(&(first + offset)) && !normalized_segments(line).is_empty()
        })
    {
        return Err(Unfixable::NotContiguous);
    }
    let mut depth = 0;
    for line in &lines[..first] {
        let trimmed = js_trim(line);
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if ends_script(trimmed) || trimmed.contains("<<") || trimmed.ends_with('\\') {
            return Err(Unfixable::Construct);
        }
        depth += construct_depth(trimmed);
    }
    if depth != 0 {
        return Err(Unfixable::Construct);
    }
    let mut out: Vec<String> = lines[..first].iter().map(|l| (*l).to_owned()).collect();
    out.extend(render_block(kind, &lines[first..=last]));
    out.extend(lines[last + 1..].iter().map(|l| (*l).to_owned()));
    Ok(out.join(eol))
}

/// The script the user wrote for `state`: a plain hook is the file itself, husky v9's lives one
/// level above its `_` stub directory. Other managers keep their commands in a config file.
fn user_script(detection: &NativeHooksDetection, state: &NativeHookState) -> Option<String> {
    if !state.active {
        return None;
    }
    match state.manager? {
        NativeHookManager::Plain => state.path.clone(),
        NativeHookManager::Husky => Some(posix::join(&[
            dirname(detection.hooks_dir.as_deref()?),
            state.event.as_str(),
        ])),
        NativeHookManager::Lefthook | NativeHookManager::PreCommit => None,
    }
}

/// Whether `hook` runs every segment of `gate` (compared normalized, so `pnpm lint` equals
/// `pnpm run lint`).
fn repeats(hook: &[String], gate: &str) -> bool {
    let gate = normalized_segments(gate);
    !gate.is_empty() && gate.iter().all(|segment| hook.contains(segment))
}

/// Whether `path` may be rewritten: a regular file, not a link, inside the toplevel.
///
/// # Errors
/// The [`Unfixable`] reason.
pub fn hook_location(path: &str, top: Option<&str>) -> Result<(), Unfixable> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| Unfixable::Symlink)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(Unfixable::Symlink);
    }
    let inside = match (std::fs::canonicalize(path), top.map(std::fs::canonicalize)) {
        (Ok(real), Some(Ok(top))) => real.starts_with(top),
        _ => false,
    };
    if inside {
        Ok(())
    } else {
        Err(Unfixable::OutsideRepo)
    }
}

/// Native-only (spec 0075 R4, #1990): the events whose own hook repeats `qualityGate.fast` or
/// `full`. With `qualityGate.nativeHooks: true` the commit hook IS the gate, so only `pre-push`
/// is checked. A hook that already holds the exact generated block is not reported again. Each
/// finding carries the rewrite `navori doctor --fix` offers; this scan only reads.
///
/// # Errors
/// A non-string gate command.
pub fn scan_gate_repeated(
    config: &Config,
    detection: &NativeHooksDetection,
) -> Result<Vec<GateRepeated>, Unmodeled> {
    let fast = gate_command(config, "fast")?;
    let full = gate_command(config, "full")?;
    let declared = gate_native_hooks_declared(config);
    let mut out = Vec::new();
    for state in [&detection.pre_commit, &detection.pre_push] {
        if declared && state.event == NativeHookEvent::PreCommit {
            continue;
        }
        let Some(path) = user_script(detection, state) else {
            continue;
        };
        let bytes = std::fs::read(&path).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let hook = normalized_segments(&without_block(&text));
        let (gate, kind) = match (&full, &fast) {
            (Some(g), _) if repeats(&hook, g) => (g, RepeatedGate::Full),
            (_, Some(g)) if repeats(&hook, g) => (g, RepeatedGate::Fast),
            _ => continue,
        };
        let fix = hook_location(&path, detection.top.as_deref())
            .and_then(|()| plan_gate_reuse(&bytes, gate, kind))
            .map(|after| GateFix {
                before: text.clone(),
                after,
            });
        out.push(GateRepeated {
            event: state.event,
            path,
            gate: kind,
            fix,
        });
    }
    Ok(out)
}

/// Whether `qualityGate.nativeHooks` is `true`.
fn gate_native_hooks_declared(config: &Config) -> bool {
    match &config.data {
        JsValue::Object(root) => match root.get("qualityGate") {
            Some(JsValue::Object(gate)) => gate.get("nativeHooks") == Some(&JsValue::Bool(true)),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::js_json;

    fn config(json: &str) -> Config {
        Config {
            data: js_json::parse(json).unwrap_or(JsValue::Null),
            warnings: Vec::new(),
        }
    }

    fn state(event: NativeHookEvent, manager: NativeHookManager, path: &str) -> NativeHookState {
        NativeHookState {
            event,
            active: true,
            manager: Some(manager),
            path: Some(path.to_owned()),
            absence: None,
        }
    }

    fn detection(hooks_dir: &str, commit: NativeHookState) -> NativeHooksDetection {
        NativeHooksDetection {
            top: Some("/".to_owned()),
            hooks_dir: Some(hooks_dir.to_owned()),
            git_version: None,
            pre_commit: commit,
            pre_push: absent(
                NativeHookEvent::PrePush,
                None,
                NativeHookAbsence::Missing,
                None,
            ),
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-native-hooks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok();
        dir
    }

    // Covers: R4
    #[test]
    fn husky_v9_user_script_repeating_the_gate_warns() -> Result<(), Unmodeled> {
        let root = temp("husky");
        std::fs::create_dir_all(root.join(".husky/_")).ok();
        std::fs::write(root.join(".husky/pre-commit"), "pnpm run lint\npnpm test\n").ok();
        let dir = root.join(".husky/_");
        let dir = dir.to_string_lossy();
        let stub = state(
            NativeHookEvent::PreCommit,
            NativeHookManager::Husky,
            &format!("{dir}/pre-commit"),
        );
        let det = detection(&dir, stub);
        let cfg = config(r#"{"qualityGate":{"fast":"pnpm lint && pnpm run test"}}"#);
        let found = scan_gate_repeated(&cfg, &det)?;
        assert_eq!(found.len(), 1);
        let first = found.first();
        assert_eq!(first.map(|f| f.event), Some(NativeHookEvent::PreCommit));
        assert!(first.is_some_and(|f| f.path.ends_with(".husky/pre-commit")));
        // A hook running only part of the gate does not repeat it.
        std::fs::write(root.join(".husky/pre-commit"), "pnpm lint\n").ok();
        assert!(scan_gate_repeated(&cfg, &det)?.is_empty());
        Ok(())
    }

    // Covers: R4
    #[test]
    fn core_hooks_path_plain_hook_repeating_full_warns_unless_native_hooks_declared()
    -> Result<(), Unmodeled> {
        let root = temp("plain");
        let hook = root.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\nbun run lint && bun run test\n").ok();
        let path = hook.to_string_lossy().into_owned();
        let det = detection(
            &root.to_string_lossy(),
            state(NativeHookEvent::PreCommit, NativeHookManager::Plain, &path),
        );
        let cfg = config(r#"{"qualityGate":{"fast":"echo x","full":"bun lint && bun test"}}"#);
        assert_eq!(scan_gate_repeated(&cfg, &det)?.len(), 1);
        // nativeHooks: true makes the commit hook the gate itself.
        let declared =
            config(r#"{"qualityGate":{"nativeHooks":true,"full":"bun lint && bun test"}}"#);
        assert!(scan_gate_repeated(&declared, &det)?.is_empty());
        // A hook that runs something else repeats nothing.
        let other = config(r#"{"qualityGate":{"fast":"cargo test"}}"#);
        assert!(scan_gate_repeated(&other, &det)?.is_empty());
        Ok(())
    }

    const GATE: &str = "pnpm lint && pnpm test";

    fn plan(text: &str) -> Result<String, Unfixable> {
        plan_gate_reuse(text.as_bytes(), GATE, RepeatedGate::Fast)
    }

    // Covers: R4
    #[test]
    fn plan_replaces_only_the_repeated_lines_and_keeps_the_extra_checks() {
        let hook = "#!/bin/sh\nset -e\npnpm run lint\npnpm test\npnpm cypress run\n";
        let fixed = plan(hook).expect("fixable");
        assert!(
            fixed.starts_with("#!/bin/sh\nset -e\n# navori:gate-reuse start (qualityGate.fast)")
        );
        assert!(fixed.contains(
            "  navori_gate_out=$(navori gate fast) && navori_gate_rc=0 || navori_gate_rc=$?\n"
        ));
        assert!(fixed.contains("  2|69|127)\n    pnpm run lint\n    pnpm test\n    ;;\n"));
        assert!(fixed.ends_with("# navori:gate-reuse end\npnpm cypress run\n"));
        // `&&` on one line is one gate line.
        assert!(plan("pnpm lint && pnpm run test\n").is_ok());
    }

    // Covers: R4
    #[test]
    fn plan_keeps_crlf_and_refuses_mixed_endings() {
        let fixed = plan("pnpm lint\r\npnpm test\r\n").expect("crlf");
        assert!(fixed.contains("\r\n") && !fixed.replace("\r\n", "").contains('\n'));
        assert_eq!(plan("pnpm lint\r\npnpm test\n"), Err(Unfixable::Encoding));
        assert_eq!(
            plan_gate_reuse(&[0xff, 0xfe], GATE, RepeatedGate::Fast),
            Err(Unfixable::Encoding)
        );
    }

    // Covers: R4
    #[test]
    fn plan_refuses_every_unsafe_shape() {
        let cases = [
            (
                "pnpm lint\necho hi\npnpm test\n",
                Some(Unfixable::NotContiguous),
            ),
            (
                "pnpm lint\npnpm cypress && pnpm test\n",
                Some(Unfixable::NotContiguous),
            ),
            (
                "pnpm lint || true\npnpm test\n",
                Some(Unfixable::UnsafeOperator),
            ),
            ("pnpm lint ;\npnpm test\n", Some(Unfixable::UnsafeOperator)),
            ("pnpm lint &&\npnpm test\n", Some(Unfixable::UnsafeOperator)),
            ("pnpm lint \\\npnpm test\n", Some(Unfixable::NotContiguous)),
            (
                "if true; then\npnpm lint\npnpm test\nfi\n",
                Some(Unfixable::Construct),
            ),
            ("if [ -f x ]; then echo a; fi\npnpm lint\npnpm test\n", None),
            ("  pnpm lint\n  pnpm test\n", Some(Unfixable::Construct)),
            (
                "exec true\npnpm lint\npnpm test\n",
                Some(Unfixable::Construct),
            ),
            (
                "trap 'x' EXIT\npnpm lint\npnpm test\n",
                Some(Unfixable::Construct),
            ),
            (
                "[ -n \"$CI\" ] && exit 0\npnpm lint\npnpm test\n",
                Some(Unfixable::Construct),
            ),
            (
                "pnpm lint $FLAGS\npnpm test\n",
                Some(Unfixable::NotContiguous),
            ),
            (
                "# navori:gate-reuse start\npnpm lint\npnpm test\n",
                Some(Unfixable::Marker),
            ),
            ("pnpm lint\n", Some(Unfixable::NotContiguous)),
        ];
        for (hook, want) in cases {
            assert_eq!(plan(hook).err(), want, "{hook:?}");
        }
    }

    // Covers: R4
    #[test]
    fn a_gate_that_expands_a_variable_is_not_rewritten() {
        let plan = plan_gate_reuse(
            b"pnpm lint $F\npnpm test\n",
            "pnpm lint $F && pnpm test",
            RepeatedGate::Fast,
        );
        assert_eq!(plan, Err(Unfixable::LocalVars));
    }

    #[cfg(unix)]
    fn fixed_hook() -> String {
        plan("#!/bin/sh\npnpm lint\npnpm test\npnpm cypress run\n").expect("fixable")
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn a_fixed_hook_is_not_reported_again_only_when_the_block_is_exact() -> Result<(), Unmodeled> {
        let root = temp("fixed");
        std::fs::create_dir_all(root.join(".husky/_")).ok();
        let hook = root.join(".husky/pre-push");
        let dir = root.join(".husky/_");
        let dir = dir.to_string_lossy();
        let det = NativeHooksDetection {
            pre_push: state(
                NativeHookEvent::PrePush,
                NativeHookManager::Husky,
                &format!("{dir}/pre-push"),
            ),
            ..detection(
                &dir,
                absent(
                    NativeHookEvent::PreCommit,
                    None,
                    NativeHookAbsence::Missing,
                    None,
                ),
            )
        };
        let cfg = config(r#"{"qualityGate":{"fast":"pnpm lint && pnpm test"}}"#);
        std::fs::write(&hook, "#!/bin/sh\npnpm lint\npnpm test\npnpm cypress run\n").ok();
        assert!(
            scan_gate_repeated(&cfg, &det)?
                .first()
                .is_some_and(|g| g.fix.is_ok())
        );
        std::fs::write(&hook, fixed_hook()).ok();
        assert!(scan_gate_repeated(&cfg, &det)?.is_empty(), "fixed hook");
        // A second plan on the fixed hook is refused (no double wrapping).
        assert_eq!(plan(&fixed_hook()), Err(Unfixable::Marker));
        // Spoofed markers around a hook that still runs the gate stay reported.
        let spoof = "# navori:gate-reuse start (qualityGate.fast)\npnpm lint\npnpm test\n# navori:gate-reuse end\n";
        std::fs::write(&hook, spoof).ok();
        let found = scan_gate_repeated(&cfg, &det)?;
        assert_eq!(
            found.first().map(|g| g.fix.clone().err()),
            Some(Some(Unfixable::Marker))
        );
        // A tampered generated block no longer counts as fixed.
        std::fs::write(
            &hook,
            fixed_hook().replace("exit \"$navori_gate_rc\"", "true"),
        )
        .ok();
        assert_eq!(scan_gate_repeated(&cfg, &det)?.len(), 1);
        Ok(())
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn full_wins_when_both_chains_repeat_and_a_symlink_is_refused() -> Result<(), Unmodeled> {
        let root = temp("full");
        let real = root.join("real");
        std::fs::write(&real, "pnpm lint\npnpm test\n").ok();
        let link = root.join("pre-commit");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).ok();
        let path = link.to_string_lossy().into_owned();
        let mut det = detection(
            &root.to_string_lossy(),
            state(NativeHookEvent::PreCommit, NativeHookManager::Plain, &path),
        );
        det.top = Some(root.to_string_lossy().into_owned());
        let cfg = config(r#"{"qualityGate":{"fast":"pnpm lint","full":"pnpm lint && pnpm test"}}"#);
        let found = scan_gate_repeated(&cfg, &det)?;
        assert_eq!(found.first().map(|g| g.gate), Some(RepeatedGate::Full));
        #[cfg(unix)]
        assert_eq!(
            found.first().and_then(|g| g.fix.clone().err()),
            Some(Unfixable::Symlink)
        );
        Ok(())
    }

    /// Runs the planned block under `sh` with a stub `navori` that exits with `code` (none: absent
    /// from PATH); returns the hook's exit code and whether the original lines ran.
    #[cfg(unix)]
    fn run_block(name: &str, code: Option<i32>, proof: bool) -> (i32, bool, bool) {
        use std::os::unix::fs::PermissionsExt as _;
        let root = temp(name);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).ok();
        if let Some(code) = code {
            let stub = bin.join("navori");
            // With proof the stub prints the sentinel of a real gate run; without it, it is an
            // old navori that prints its help and exits `code` for any subcommand.
            let body = if proof {
                format!("echo \"navori gate fast: exit {code} \u{2014} log x\"\n")
            } else {
                "echo 'Usage: navori <command>'\n".to_owned()
            };
            std::fs::write(&stub, format!("#!/bin/sh\n{body}exit {code}\n")).ok();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).ok();
        }
        let hook = plan_gate_reuse(
            b"#!/bin/sh\nset -e\ntouch ran-lint\ntouch ran-test\ntouch ran-extra\n",
            "touch ran-lint && touch ran-test",
            RepeatedGate::Fast,
        )
        .expect("fixable");
        let script = root.join("hook.sh");
        std::fs::write(&script, hook).ok();
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let status = std::process::Command::new("sh")
            .arg(&script)
            .current_dir(&root)
            .env("PATH", path)
            .status()
            .expect("sh");
        let original = root.join("ran-lint").exists() && root.join("ran-test").exists();
        (
            status.code().unwrap_or(-1),
            original,
            root.join("ran-extra").exists(),
        )
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn the_generated_block_falls_back_only_when_navori_cannot_run_the_gate() {
        // Absent, no `gate` subcommand, unmodeled (69) and refused (2): the original lines run.
        assert_eq!(run_block("absent", None, true), (0, true, true));
        assert_eq!(
            run_block("old-help-exit-0", Some(0), false),
            (0, true, true)
        );
        assert_eq!(
            run_block("old-help-exit-1", Some(1), false),
            (0, true, true)
        );
        assert_eq!(run_block("unmodeled", Some(69), true), (0, true, true));
        assert_eq!(run_block("refused", Some(2), true), (0, true, true));
        // A green reuse skips them but still runs the extra check.
        assert_eq!(run_block("green", Some(0), true), (0, false, true));
        // A red gate ends the hook with its own code, before the extras.
        assert_eq!(run_block("red", Some(1), true), (1, false, false));
    }

    // Covers: R73
    #[test]
    fn git_older_than_2_9_cannot_tell_where_the_hooks_live() {
        assert!(supports_hooks_path(Some("git version 2.43.0")));
        assert!(supports_hooks_path(Some("git version 2.9.0")));
        assert!(supports_hooks_path(Some("git version 10.0.1")));
        assert!(!supports_hooks_path(Some("git version 2.8.9")));
        assert!(!supports_hooks_path(Some("git version 1.9")));
        assert!(!supports_hooks_path(Some("git")));
        assert!(!supports_hooks_path(None));
    }

    // Covers: R73
    #[test]
    fn user_content_ignores_blank_lines_shebangs_and_comments() {
        assert!(!has_user_content("#!/bin/sh\n\n  # note\n"));
        assert!(has_user_content("#!/bin/sh\nbun run check\n"));
    }

    // Covers: R73
    #[test]
    fn path_helpers_follow_node() {
        assert_eq!(dirname("/a/b/_"), "/a/b");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(basename("/a/b/_"), "_");
    }
}
