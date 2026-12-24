//! `navori doctor`, native (spec 0060 T23, R73, R76; slice 5e5a), text and `--json`.
//!
//! The text report of `commands/doctor.ts`: the config and filesystem notes, the per-repo findings
//! (retired assets and plugins, managed blocks, excluded blocks, plugins, presets, names, local
//! skills, libraries, drift, invariants, markers, hook scripts, legacy agents, model profiles,
//! control gaps, block order), the machine and tools sections, the closing notes and the next
//! steps. The scans live in [`facts`]: `Facts` is the report's own scan set, `Extras` what only
//! this text needs. `--json` ([`json`]) serializes the same facts, plus the provenance of the
//! running binary, the engine inventory and evidence, and never delegates: where this version
//! cannot answer it prints a JSON refusal or unmodeled body with its own exit code
//! ([`crate::cause`]).
//!
//! In text mode everything is decided before a byte is printed: the output is buffered and the TS
//! stops (`Outcome::Unmodeled`) when ANY of these holds:
//! - an argv shape citty could read differently or a positional (presentation does not delegate:
//!   a terminal gets the clack glyph painted, as in `render` and `status`, and notes wrap at the
//!   fixed [`NOTE_COLUMNS`], not at the terminal width); `TERM=linux`, whose ASCII clack glyphs
//!   this module's `Clack` lacks;
//! - a config `readConfig` rejects or Rust does not model, and any scan that answers
//!   [`Unmodeled`] (including every branch [`compute_health_verdict`] delegates: a Codex scan
//!   that cannot be read, a plugin that declares hooks, a machine `config.toml` whose TOML the
//!   two parsers might read differently);
//! - a config the port does not model ([`doctor_config_modeled`]);
//! - user-derived text in a note that [`crate::clack::width`] cannot measure, or a note line Rust cannot wrap.
//!
//! Native-only notes (the TS has no such section, so a delegated run does not print them): the
//! hooks-in-shell warnings (printed only when `navori-rust` or `jq` is missing from `PATH` or
//! `NAVORI_HOOK_IMPL=shell`), the js-launcher note (also logged before a delegation), the
//! repeated-gate, heavy-fast-gate, obsolete-publisher-key and critical-coverage warnings.

use std::ffi::OsString;
use std::io::IsTerminal as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use navori_core::atomic::replace_file_checked;
use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::Config;
use navori_core::diagnose::codex_health::CodexHealth;
use navori_core::diagnose::critical_coverage::CriticalCoverage;
use navori_core::diagnose::distribution::DistributionReport;
use navori_core::diagnose::doctor_assets::{
    ArtifactReason, BlockKind, ContextDelivery, ControlGap, ControlState, DocBudgetLever,
    DocBudgetReport, EmptyUserSection, FlatSkill, ForeignSkillIndex, GateBlocker,
    GateReadinessIssue, GitHygieneReport, IgnoreHealth, InterpolationArtifact, MissingModelProfile,
    MissingTier, NestedWorktreeConflict, ProgressSizeIssue, StaleHarness, TriggerlessSkill,
};
use navori_core::diagnose::doctor_local::LocalSkills;
use navori_core::diagnose::doctor_local::{
    ClaudeHookScripts, ExcludedBlocks, LegacyAgent, MalformedMarker, MalformedReason,
    McpCoherenceIssue, MonorepoDrift, NameMismatch, OrderReport, PermissionModeConflict,
    RetiredAssetOnDisk, RetiredPluginLeftovers, needs_external_provider_setup_hint,
};
use navori_core::diagnose::doctor_machine::{
    AuditRootOpen, DiskUsageIssue, DiskUsageTarget, ExternalToolCapabilityGap, GlobalClaudeMdIssue,
    MissingExternalTool, MissingOptionalTool, PinnedVersionDrift, StaleGlobalCli, ToolUpdates,
    VersionAdvisoryHit, WorkspaceDeadReposIssue, WorkspaceDriftReport, WorkspaceLinkIssue,
    host_platform_package,
};
use navori_core::diagnose::doctor_user_scope::{
    ConflictWinner, ForeignAssetType, ForeignHarnessReport, GlobalLeftover, GlobalLeftoverKind,
    MIN_PI_VERSION, PiHealth,
};
use navori_core::diagnose::health::{
    DoctorHealth, DriftKind, DriftReport, HealthState, MarkerInfo, OrphanedEngineOutput,
    suggest_doctor_next_steps,
};
use navori_core::diagnose::native_hooks::{
    FindingCode, FindingLevel, GateFix, GateRepeated, NativeHookEvent, NativeHookFinding,
    hook_location, scan_gate_repeated,
};
use navori_core::diagnose::operational_tools::{
    CodegraphIndexDrift, CodegraphWiringFinding, CodegraphWiringReport, TgrepIndexFreshness,
    codegraph_wiring_findings,
};
use navori_core::diagnose::verdict::HealthVerdict;
use navori_core::i18n::Doctor;
use navori_core::js_json::JsValue;
use navori_core::process::{Env, ProcessRunner, RealRunner, Request};
use navori_core::render::codex_trust::TrustStatus;
use navori_core::render::context::Lang;

use crate::backup::parse_leaf;
use crate::cause::{CauseId, Stop};
use crate::clack::{Clack, Symbol, paint, stdout_colors};
use crate::hook::{Mode, NATIVE_HOOKS};
use crate::hook_facts::command_v;
use crate::native_io::{Output, member, read_config};
use crate::prompt::{self, Ask, Decision, Terminal, ensure_interactive};
use crate::status::{kv, wrap};
use crate::{NativeCall, Outcome};

mod facts;
mod json;
use facts::{Extras, Facts};

/// `CODEX_PROJECT_DOC_WARN_RATIO`.
const CODEX_PROJECT_DOC_WARN_RATIO: f64 = 0.8;

/// `MAX_DISTRIBUTION_SAMPLE`: harness paths the uncommitted row names before it stops.
const MAX_DISTRIBUTION_SAMPLE: usize = 3;

/// Columns clack wraps a note's message at (`getColumns()` of a non-TTY minus 6).
const NOTE_COLUMNS: usize = 74;

/// `EXTERNAL_PROVIDER_SETUP_RECIPE_URL`.
const SETUP_RECIPE_URL: &str = "https://github.com/UlisesCm/navori-harness/blob/main/docs/recipes/setup-proveedores-externos.md";

/// `navori doctor` (text).
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    match run_args(call.args) {
        Ok(code) => Outcome::Exit(code),
        Err(id) => Outcome::Unmodeled(id),
    }
}

/// `doctor --json`: the report, or the stop (a refusal or an unmodeled case) as a JSON body with
/// its exit code. Nothing is printed before the whole outcome is known.
fn emit_json(cwd: &str, strict: bool, process_cwd: &Path) -> ExitCode {
    match json::doctor(cwd, strict, process_cwd) {
        Ok(out) => out.emit(),
        Err(stop) => Output {
            stdout: stop.json().stringify(None).unwrap_or_default() + "\n",
            stderr: String::new(),
            code: stop.code(),
        }
        .emit(),
    }
}

/// The text report, or the cause of the case this version does not answer. `--json` has its own
/// stops ([`emit_json`]); nothing is printed before the whole outcome is known.
fn run_args(args: &[OsString]) -> Result<ExitCode, CauseId> {
    let shape = || CauseId::DoctorTextArgs;
    let argv: Vec<&str> = args
        .iter()
        .map(|a| a.to_str())
        .collect::<Option<_>>()
        .ok_or_else(shape)?;
    let (first, rest) = argv.split_first().ok_or_else(shape)?;
    if *first != "doctor" || rest.contains(&"--") {
        return Err(shape());
    }
    let options = parse_leaf(rest, &["cwd"], &["strict", "json", "fix"]).ok_or_else(shape)?;
    if !options.positionals.is_empty() {
        return Err(shape());
    }
    let json = options.flag("json");
    let fix = options.flag("fix");
    if fix && json {
        return Ok(Output {
            stdout: String::new(),
            stderr: format!("{}\n", Doctor(Lang::Es).gate_fix_json_refused()),
            code: 1,
        }
        .emit());
    }
    let process_cwd = std::env::current_dir().map_err(|_| shape())?;
    let cwd = navori_core::posix::resolve(
        process_cwd.to_str().ok_or_else(shape)?,
        options.get("cwd").unwrap_or(""),
    );
    if json {
        return Ok(emit_json(&cwd, options.flag("strict"), &process_cwd));
    }
    if let Some(out) = claude_plugins_refusal(&cwd) {
        return Ok(out.emit());
    }
    // Presentation never decides the route (#1966): a terminal, `FORCE_COLOR` and `CI` stay native.
    // `TERM=linux` stops: the TS drew clack's ASCII glyphs there and this module's `Clack` only has
    // the Unicode ones.
    let native = if std::env::var_os("TERM").is_some_and(|t| t == "linux") {
        None
    } else {
        doctor(&cwd, options.flag("strict"), &process_cwd)
    };
    let mut out = native.ok_or(CauseId::DoctorText)?;
    out.stdout = paint(&out.stdout, stdout_colors());
    if fix {
        run_gate_fixes(&cwd, &process_cwd, &mut out);
    }
    Ok(out.emit())
}

/// The TS's refusal for a config whose only schema failure is `claudePlugins`: the intro, the
/// cancel "Validation failed for <path>" on stdout, the issues on stderr, exit 1.
fn claude_plugins_refusal(cwd: &str) -> Option<Output> {
    let path = format!("{cwd}/navori.config.json");
    let issues = navori_core::config::claude_plugins_issues(&std::fs::read(&path).ok()?)?;
    let report = navori_core::render::report::Clack::from_env();
    let mut stderr = String::new();
    for issue in issues {
        stderr.push_str(&format!("  - {issue}\n"));
    }
    Some(Output {
        stdout: paint(
            &format!(
                "{}{}",
                report.intro("navori doctor"),
                report.cancel(&format!("Validation failed for {path}"))
            ),
            stdout_colors(),
        ),
        stderr,
        code: 1,
    })
}

/// `sym.fail`, `sym.update` and `sym.bullet` of a non-TTY run.
const FAIL: &str = "\u{2717}";
const UPDATE: &str = "\u{21e1}";

/// `config[key]` as a string, whatever its characters.
fn text(config: &JsValue, key: &str) -> Option<String> {
    match member(Some(config), key) {
        Some(JsValue::String(text)) => text.to_rust(),
        _ => None,
    }
}

/// User-derived text for a note: clack prints it unchanged (no escaping or normalization) and
/// pads by display columns, which [`crate::clack::width`] counts exactly for plain ASCII and the
/// narrow non-ASCII blocks (Latin-1 letters, Greek, Cyrillic, arrows). `None` (delegate) for
/// wide, combining, control or unassigned characters, whose width cannot be reproduced.
fn measurable(text: &str) -> Option<&str> {
    crate::clack::width(text).map(|_| text)
}

/// An optional user-derived text: `None` (delegate) when it is present and not measurable, so a
/// value is never silently dropped from a note.
fn measurable_opt(text: Option<&str>) -> Option<Option<&str>> {
    match text {
        Some(text) => measurable(text).map(Some),
        None => Some(None),
    }
}

/// The rows of the `Pi` note, one per finding (`doctor.ts`: `piHealth`); `None` delegates (a
/// value clack cannot measure).
fn pi_rows(pi: &PiHealth, td: Doctor, update: &str) -> Option<Vec<String>> {
    let mut rows = Vec::new();
    if let Some(found) = &pi.version_unverified {
        rows.push(format!(
            "  {update} {}",
            td.pi_version_unverified(measurable(found)?, MIN_PI_VERSION)
        ));
    }
    if pi.powershell_default {
        rows.push(format!("  {update} {}", td.pi_powershell_default()));
    }
    if !pi.foreign_extensions.is_empty() {
        let names = pi.foreign_extensions.join(", ");
        rows.push(format!(
            "  {update} {}",
            td.pi_foreign_extensions(measurable(&names)?)
        ));
    }
    if pi.pi_map_migration {
        rows.push(format!("  {update} {}", td.pi_map_migration()));
    }
    Some(rows)
}

/// The rows of the `Codex` note, in the TS's order (`doctor.ts`: `codexHealth`); `None` delegates
/// (a value clack cannot measure).
fn codex_rows(codex: &CodexHealth, td: Doctor, fail: &str, update: &str) -> Option<Vec<String>> {
    let mut rows = Vec::new();
    if codex.config_malformed {
        rows.push(format!("  {fail} {}", td.codex_config_malformed()));
    }
    for hook in &codex.hooks_not_executable {
        rows.push(format!(
            "  {update} {}",
            td.codex_hook_not_executable(measurable(hook)?)
        ));
    }
    if let Some(warning) = &codex.version_warning {
        rows.push(format!(
            "  {update} {}",
            td.codex_version_warning(measurable(&warning.found)?, &warning.against)
        ));
    }
    if let Some(unverified) = &codex.version_unverified {
        rows.push(format!(
            "  {update} {}",
            td.codex_version_unverified(measurable(&unverified.found)?, &unverified.against)
        ));
    }
    for worktree in &codex.worktree_hooks_unapproved {
        rows.push(format!(
            "  {update} {}",
            td.codex_worktree_hook_unapproved(
                measurable(&worktree.hook)?,
                measurable(&worktree.path)?
            )
        ));
    }
    // A relative CODEX_HOME: the TS doctor then throws while building the engine evidence (it
    // reads the trust state unguarded there), so the run is the TS's.
    if codex.trust_read_error.is_some() {
        return None;
    }
    // A failed worktree scan prints a row the text port does not carry (the `--json` report models
    // it as `worktreeScanError`).
    if codex.worktree_scan_error.is_some() {
        return None;
    }
    // An untrusted project preempts the hook count: Codex loads nothing at all from it.
    if !codex.trust.project_trusted {
        rows.push(format!("  {fail} {}", td.codex_project_untrusted()));
    } else {
        let unapproved = codex
            .trust
            .hooks
            .iter()
            .filter(|hook| hook.status != TrustStatus::Trusted)
            .count();
        if unapproved > 0 {
            rows.push(format!(
                "  {update} {}",
                td.codex_hooks_unapproved(unapproved)
            ));
        }
    }
    if !codex.guard_not_versioned.is_empty() {
        let guards = codex.guard_not_versioned.join(", ");
        rows.push(format!(
            "  {update} {}",
            td.codex_guard_not_versioned(measurable(&guards)?)
        ));
    }
    for model in &codex.stale_models {
        rows.push(format!(
            "  {update} {}",
            td.codex_model_stale(
                measurable(&model.agent)?,
                measurable(&model.rendered)?,
                measurable(&model.current)?
            )
        ));
    }
    Some(rows)
}

/// Why navori's hooks would not run natively on this machine. Native-only: the frozen TS has no
/// such section, so a delegated run does not print it (the js-launcher note is the exception, as
/// it explains a cost the delegation itself hides).
struct HooksInShell {
    /// `NAVORI_HOOK_IMPL=shell` forces the shell scripts.
    forced: bool,
    /// No `navori-rust` on `PATH`, the binary the hook scripts look up.
    no_binary: bool,
    /// No `jq` on `PATH`, which the shell scripts of some hooks need.
    no_jq: bool,
    /// The compiled hooks that would run as shell scripts (`NATIVE_HOOKS` ids).
    ids: Vec<&'static str>,
}

impl HooksInShell {
    /// The warnings to print: the shell fallback and its causes, then the missing `jq`.
    fn messages(&self, td: Doctor) -> Vec<String> {
        let mut out = Vec::new();
        if self.forced || self.no_binary {
            let mut causes = Vec::new();
            if self.forced {
                causes.push(td.hooks_cause_forced_shell());
            }
            if self.no_binary {
                causes.push(td.hooks_cause_no_binary());
            }
            out.push(td.hooks_run_in_shell(&causes.join(", "), &self.ids.join(", ")));
        }
        if self.no_jq {
            out.push(td.hooks_no_jq().to_owned());
        }
        out
    }
}

/// `None` when the hooks run natively; otherwise what degrades them. Reads `PATH` only
/// (`command -v`): it never spawns Node or bash.
fn hooks_in_shell(env: &[(OsString, OsString)], process_cwd: &Path) -> Option<HooksInShell> {
    let mode = Mode::from_env(
        env.iter()
            .rev()
            .find(|(key, _)| key == "NAVORI_HOOK_IMPL")
            .map(|(_, value)| value.as_os_str()),
    );
    let forced = mode == Mode::Shell;
    let no_binary = command_v("navori-rust", env, process_cwd).is_none();
    let no_jq = command_v("jq", env, process_cwd).is_none();
    if !(forced || no_binary || no_jq) {
        return None;
    }
    // Every compiled hook: the manifest may select fewer, but the list stays a fact of the binary.
    let ids = NATIVE_HOOKS.iter().map(|hook| hook.id).collect();
    Some(HooksInShell {
        forced,
        no_binary,
        no_jq,
        ids,
    })
}

/// `config.project?.<key> ?? []` as strings; `None` when it is not an array of strings.
fn project_strings(config: &JsValue, key: &str) -> Option<Vec<String>> {
    match member(member(Some(config), "project"), key) {
        None | Some(JsValue::Undefined) => Some(Vec::new()),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect(),
        Some(_) => None,
    }
}

/// `process.getuid()`: `/proc/self`'s owner, or `id -u` where there is no procfs.
fn current_uid() -> Option<u32> {
    if let Ok(meta) = std::fs::metadata("/proc/self") {
        return navori_core::platform::fsmeta::owner_uid(&meta);
    }
    let out = std::process::Command::new("id").arg("-u").output().ok()?;
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

/// Whether `git -C <cwd> <args>` exits 0 (`None`: it could not be answered, so the caller
/// delegates; a git that cannot start is a definite "no", as in the TS).
fn git_succeeds(env: &Env, process_cwd: &Path, cwd: &str, args: &[&str]) -> Option<(bool, String)> {
    let mut full = vec!["-C", cwd];
    full.extend_from_slice(args);
    match RealRunner.run(&Request {
        program: "git",
        args: &full,
        cwd: process_cwd,
        env,
        input: None,
        timeout: Duration::from_secs(30),
    }) {
        Ok(output) => Some((
            output.status.code() == Some(0),
            String::from_utf8(output.stdout).ok()?,
        )),
        Err(navori_core::process::Failure::Spawn(_)) => Some((false, String::new())),
        Err(navori_core::process::Failure::Timeout) => None,
    }
}

/// The machine and tools scans (`doctor.ts` 843-1172), gathered before any output exists.
struct Machine {
    missing_tools: Vec<MissingExternalTool>,
    pinned_drift: Vec<PinnedVersionDrift>,
    advisories: Vec<VersionAdvisoryHit>,
    updates: ToolUpdates,
    capability_gaps: Vec<ExternalToolCapabilityGap>,
    mcp: Vec<McpCoherenceIssue>,
    optional_tools: Vec<MissingOptionalTool>,
    tgrep_stale: Option<TgrepIndexFreshness>,
    codegraph_drift: Option<CodegraphIndexDrift>,
    audit_root: Option<AuditRootOpen>,
    gate: Vec<GateReadinessIssue>,
    /// Native-only (spec 0075 R4): repo hooks that repeat the quality gate.
    gate_repeated: Vec<GateRepeated>,
    /// Native-only (spec 0075 R5): `qualityGate.fast` segments that are browser tests or builds.
    heavy_fast: Vec<String>,
    /// Native-only (spec 0075 R9): `publisher` config keys that no longer do anything.
    obsolete_publisher_keys: Vec<String>,
    /// Native-only (spec 0063): a v1 master-plan stage waits for `navori master migrate`.
    master_migrate: bool,
    /// Native-only (spec 0075 R13): critical paths covering over 25% of tracked files.
    critical_coverage: Option<CriticalCoverage>,
    empty_sections: Vec<EmptyUserSection>,
    triggerless: Vec<TriggerlessSkill>,
    interpolation: Vec<InterpolationArtifact>,
    disk: Vec<DiskUsageIssue>,
    progress_size: Option<ProgressSizeIssue>,
    global_claude_md: Option<GlobalClaudeMdIssue>,
    render_pending: Option<usize>,
    codegraph_wiring: Option<CodegraphWiringReport>,
    nested_worktrees: Option<NestedWorktreeConflict>,
    monorepo: Option<MonorepoDrift>,
    workspace_link: Option<WorkspaceLinkIssue>,
    dead_repos: Vec<WorkspaceDeadReposIssue>,
    /// Native-only: the value of the test-only probe-deadline variable when set (#1901).
    probe_extension: Option<String>,
    /// Native-only (#2129): lines about the project's `permissions.allow` / `permissions.ask`
    /// (errors first), already in the project's language.
    permission_rules: Vec<String>,
}

/// Every finding the native sections print, gathered (and every deferred scan confirmed empty)
/// before any output exists.
struct Report {
    machine: Machine,
    lang: Lang,
    configured_engines: Vec<String>,
    claude_md: bool,
    agents_md: bool,
    claude_dir: bool,
    /// `(dir name, exists)`; `None` under `harness.sessionState: false` (#1579).
    progress: Option<(String, bool)>,
    markers: Vec<MarkerInfo>,
    orphans: Vec<OrphanedEngineOutput>,
    retired_assets: Vec<RetiredAssetOnDisk>,
    retired: RetiredPluginLeftovers,
    excluded: Option<ExcludedBlocks>,
    verdict: HealthVerdict,
    preset: String,
    preset_override: Option<String>,
    placeholder_name: Option<String>,
    name_mismatch: Option<NameMismatch>,
    local_skills: LocalSkills,
    stale_libraries: Vec<(String, bool, &'static [&'static str])>,
    drifts: Vec<DriftReport>,
    malformed: Vec<MalformedMarker>,
    claude_hooks: Option<ClaudeHookScripts>,
    legacy_agents: Vec<LegacyAgent>,
    available_providers: Vec<String>,
    model_profile: Vec<MissingModelProfile>,
    control_gaps: Vec<ControlGap>,
    order: Option<OrderReport>,
    doc_budget: Option<DocBudgetReport>,
    distribution: Option<DistributionReport>,
    stale_global_cli: Option<StaleGlobalCli>,
    /// Bins whose `PATH` match is the package's Node launcher (native-only note).
    js_launchers: Vec<&'static str>,
    /// Why the hooks would not run natively; `None` when they do (native-only note).
    hooks: Option<HooksInShell>,
    /// `scanPiHealth`; `None` unless the config enables the `pi` engine.
    pi_health: Option<PiHealth>,
    gitignore: Option<IgnoreHealth>,
    prettier_ignore: Option<IgnoreHealth>,
    git_hygiene: Option<GitHygieneReport>,
    workspace_drift: Option<WorkspaceDriftReport>,
    stale_harness: Vec<StaleHarness>,
    workspace_full_harness: Option<Vec<String>>,
    flat_skills: Vec<FlatSkill>,
    foreign_indexes: Vec<ForeignSkillIndex>,
    permission_modes: Vec<PermissionModeConflict>,
    foreign_harness: Option<ForeignHarnessReport>,
    /// The leftovers of the retired global layer and the resolved `<claudeUserDir>/settings.json`.
    global_leftovers: Vec<GlobalLeftover>,
    claude_settings: Option<String>,
}

/// The scans `doctor` runs for this repo: the report's [`Facts`] first, then the text-only
/// [`Extras`], merged into the renderer's view; `None` delegates.
fn gather(cwd: &str, config: &Config, process_cwd: &Path) -> Result<Report, Stop> {
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let facts = Facts::gather(cwd, config, process_cwd, &env)
        .map_err(|stop| json::refuse_relative_env(stop, config, &env))?;
    json::refuse_relative_codex_home(facts.verdict.codex_health.as_ref())?;
    let extras = Extras::gather(cwd, config, process_cwd, &env, &facts)
        .ok_or(Stop::Unmodeled(CauseId::DoctorText))?;
    let lang = facts.lang;
    let mut report = Report::new(facts, extras);
    report.machine.permission_rules = permission_rule_lines(&config.data, lang);
    Ok(report)
}

/// What render would say about the project permission rules: the refusal ("render refuses:") for
/// each clash, and the broad-rule warnings.
fn permission_rule_lines(data: &JsValue, lang: Lang) -> Vec<String> {
    use navori_core::render::command::checked_permission_rules;
    use navori_core::render::project_permissions::message;
    let checked = checked_permission_rules(data);
    let refuses = if lang == Lang::En {
        "render refuses: "
    } else {
        "render rechaza: "
    };
    let errors = checked
        .errors
        .iter()
        .map(|finding| format!("{refuses}{}", message(finding, lang)));
    let warnings = checked
        .warnings
        .iter()
        .map(|finding| message(finding, lang));
    errors.chain(warnings).collect()
}

impl Report {
    /// Merges the facts and the text-only extras into what the renderer reads.
    fn new(facts: Facts, extras: Extras) -> Self {
        let machine = Machine {
            missing_tools: facts.missing_tools,
            pinned_drift: facts.pinned_drift,
            advisories: facts.advisories,
            updates: facts.updates,
            capability_gaps: facts.capability_gaps,
            mcp: facts.mcp,
            optional_tools: facts.optional_tools,
            tgrep_stale: facts.operational.tgrep.and_then(|t| t.stale_index),
            codegraph_drift: facts.operational.codegraph.and_then(|c| c.index_drift),
            audit_root: extras.audit_root,
            gate: facts.gate,
            gate_repeated: extras.gate_repeated,
            heavy_fast: extras.heavy_fast,
            obsolete_publisher_keys: extras.obsolete_publisher_keys,
            master_migrate: extras.master_migrate,
            critical_coverage: extras.critical_coverage,
            empty_sections: facts.empty_sections,
            triggerless: facts.triggerless,
            interpolation: facts.interpolation,
            disk: facts.disk,
            progress_size: facts.progress_size,
            global_claude_md: facts.global_claude_md,
            render_pending: facts.render_pending,
            codegraph_wiring: facts.codegraph_wiring,
            nested_worktrees: facts.nested_worktrees,
            monorepo: facts.monorepo,
            workspace_link: facts.workspace_link,
            dead_repos: facts.dead_repos,
            probe_extension: extras.probe_extension,
            permission_rules: Vec::new(),
        };
        Self {
            machine,
            lang: facts.lang,
            configured_engines: facts.configured_engines,
            claude_md: facts.claude_md,
            agents_md: facts.agents_md,
            claude_dir: facts.claude_dir,
            progress: facts.progress,
            markers: facts.markers,
            orphans: facts.orphans,
            retired_assets: facts.retired_assets,
            retired: facts.retired,
            excluded: facts.excluded,
            verdict: facts.verdict,
            preset: facts.preset,
            preset_override: facts.preset_override,
            placeholder_name: facts.placeholder_name,
            name_mismatch: facts.name_mismatch,
            local_skills: extras.local_skills,
            stale_libraries: extras.stale_libraries,
            drifts: facts.drifts,
            malformed: facts.malformed,
            claude_hooks: facts.claude_hooks,
            legacy_agents: facts.legacy_agents,
            available_providers: facts.available_providers,
            model_profile: facts.model_profile,
            control_gaps: facts.control_gaps,
            order: facts.order,
            doc_budget: facts.doc_budget,
            distribution: facts.distribution,
            stale_global_cli: extras.stale_global_cli,
            js_launchers: extras.js_launchers,
            hooks: extras.hooks,
            pi_health: extras.pi_health,
            gitignore: facts.gitignore,
            prettier_ignore: facts.prettier_ignore,
            git_hygiene: facts.git_hygiene,
            workspace_drift: facts.workspace_drift,
            stale_harness: facts.stale_harness,
            workspace_full_harness: facts.workspace_full_harness,
            flat_skills: facts.flat_skills,
            foreign_indexes: facts.foreign_indexes,
            permission_modes: extras.permission_modes,
            foreign_harness: extras.foreign_harness,
            global_leftovers: facts.global_leftovers,
            claude_settings: extras.claude_settings,
        }
    }
}

/// A `p.log.warn`/`error`/`info` body: `<title>(n)…:\n<rows>`.
fn lines(rows: Vec<String>) -> String {
    rows.join("\n")
}

/// The launcher note for `os` (`std::env::consts::OS`): a warning with its fixes, or plain
/// information on Windows, where the Node launcher is the only layout.
fn js_launcher_note(td: Doctor, bins: &[&str], os: &str) -> (Symbol, String) {
    let bins = bins.join("', '");
    if os == "windows" {
        (Symbol::Info, td.js_launcher_on_windows(&bins))
    } else {
        (
            Symbol::Warn,
            td.js_launcher_on_path(&bins, host_platform_package()),
        )
    }
}

/// `doctorCommand.run` (text) for `cwd`; `None` delegates.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `doctorCommand.run`, section for section"
)]
fn doctor(cwd: &str, strict: bool, process_cwd: &Path) -> Option<Output> {
    let config_path = format!("{cwd}/navori.config.json");
    let mut clack = Clack::default();
    clack.intro("navori doctor");
    if !Path::new(cwd).exists() {
        clack.cancel(&format!("Directorio no encontrado: {cwd}"));
        return Some(clack.out);
    }
    if !Path::new(&config_path).exists() {
        clack.cancel(&Doctor(Lang::Es).no_config_run_init(&config_path));
        return Some(clack.out);
    }
    let config = read_config(cwd)??;
    let report = match gather(cwd, &config, process_cwd) {
        Ok(report) => report,
        // A relative `CODEX_HOME` makes the TS throw after the intro: its stack trace is not
        // reproducible, so the refusal names the variable on stderr, exit 1.
        Err(stop @ Stop::Refused(_)) => {
            clack.out.stderr.push_str(&stop.stderr());
            clack.out.code = stop.code();
            return Some(clack.out);
        }
        Err(Stop::Unmodeled(_)) => return None,
    };
    let td = Doctor(report.lang);
    let lang = report.lang;

    // `readConfig` warns on the doctor read and again inside the render dry run.
    for _ in 0..1 + usize::from(report.claude_md) {
        for warning in &config.warnings {
            clack.out.stderr.push_str(&format!("{warning}\n"));
        }
    }

    let note = |clack: &mut Clack, message: &str, title: &str| -> Option<()> {
        clack.note(&wrap(message, NOTE_COLUMNS)?, title)
    };
    let fail = "\u{2717}";
    let update = "\u{21e1}";
    let bullet = "\u{b7}";

    // Config and filesystem checks.
    let workspace = match member(Some(&config.data), "workspace") {
        None | Some(JsValue::Undefined) => "(none)".to_owned(),
        Some(JsValue::String(w)) => measurable(&w.to_rust()?)?.to_owned(),
        Some(_) => return None,
    };
    let field = |key: &str| text(&config.data, key).and_then(|v| measurable(&v).map(str::to_owned));
    let rows: Vec<(&str, String)> = vec![
        ("name", field("name")?),
        ("version", field("version")?),
        ("workspace", workspace),
        ("engines", {
            report
                .configured_engines
                .iter()
                .map(|e| measurable(e).map(str::to_owned))
                .collect::<Option<Vec<_>>>()?
                .join(", ")
        }),
        ("preset", field("preset")?),
        ("language", field("language")?),
        ("branchBase", field("branchBase")?),
        ("commits", field("commits")?),
    ];
    note(
        &mut clack,
        &kv(&rows),
        &td.config_note_title(measurable(&config_path)?),
    )?;
    let check = |ok: bool| if ok { "\u{2713}" } else { "\u{25cb}" };
    let agents_row = report
        .configured_engines
        .iter()
        .any(|e| e == "agents-md" || e == "codex");
    let mut checks = vec![format!("  {} CLAUDE.md", check(report.claude_md))];
    if agents_row {
        checks.push(format!("  {} AGENTS.md", check(report.agents_md)));
    }
    checks.push(format!("  {} .claude/", check(report.claude_dir)));
    if let Some((dir, exists)) = &report.progress {
        checks.push(format!("  {} {}/", check(*exists), measurable(dir)?));
    }
    note(&mut clack, &checks.join("\n"), td.fs_checks_title())?;

    if !report.orphans.is_empty() {
        let total: usize = report.orphans.iter().map(|o| o.paths.len()).sum();
        let mut rows = Vec::new();
        for orphan in &report.orphans {
            for path in &orphan.paths {
                rows.push(format!(
                    "  {bullet} {}  {}",
                    measurable(path)?,
                    td.orphaned_engine_output_row(&orphan.engine)
                ));
            }
        }
        note(
            &mut clack,
            &lines(rows),
            &td.orphaned_engine_outputs_title(&total.to_string()),
        )?;
    }

    if !report.retired_assets.is_empty() {
        let mut rows = Vec::new();
        for asset in &report.retired_assets {
            let successor = measurable(asset.successor.as_deref().unwrap_or(match lang {
                Lang::Es => "ninguno",
                Lang::En => "none",
            }))?;
            let row = match asset.reason {
                None => td.retired_asset_row_delete(successor),
                Some("newer") => td.retired_asset_row_newer(successor),
                Some("modified") => td.retired_asset_row_modified(successor),
                Some(_) => td.retired_asset_row_foreign(successor),
            };
            rows.push(format!("  {update} {}  {row}", measurable(&asset.path)?));
        }
        note(
            &mut clack,
            &lines(rows),
            &td.retired_assets_title(&report.retired_assets.len().to_string()),
        )?;
    }

    {
        let retired = &report.retired;
        let mut rows = Vec::new();
        for declared in &retired.declared {
            rows.push(format!(
                "  {update} {}  {}",
                measurable(&declared.id)?,
                td.retired_plugin_declared_row(&declared.id, declared.removed_in)
            ));
        }
        for asset in &retired.assets {
            let reason = asset
                .reason
                .map(|reason| navori_core::i18n::kept_engine_output_reason(lang, reason));
            rows.push(format!(
                "  {update} {}  {}",
                measurable(&asset.path)?,
                td.retired_plugin_asset_row(reason)
            ));
        }
        for block in &retired.blocks {
            rows.push(format!(
                "  {update} {}#{}  {}",
                measurable(&block.path)?,
                measurable(&block.id)?,
                td.retired_plugin_block_row(&block.id)
            ));
        }
        for reference in &retired.references {
            let mark = if reference.script_missing {
                fail
            } else {
                update
            };
            rows.push(format!(
                "  {mark} {}  {}",
                measurable(&reference.source)?,
                td.retired_plugin_reference_row(&reference.script, reference.script_missing)
            ));
        }
        if !rows.is_empty() {
            let title = td.retired_plugins_title(&rows.len().to_string());
            note(&mut clack, &lines(rows), &title)?;
        }
    }

    if !report.markers.is_empty() {
        let mut rows = Vec::new();
        for marker in &report.markers {
            let version = match marker.version.as_deref() {
                Some(v) => format!(" v{}", measurable(v)?),
                None => format!(" {}", td.no_version()),
            };
            let source = match marker.source.as_deref() {
                Some(s) => measurable(s)?.to_owned(),
                None => td.unknown_source().to_owned(),
            };
            rows.push(format!(
                "  {bullet} {}  \u{2190}  {source}{version}",
                measurable(&marker.id)?
            ));
        }
        note(
            &mut clack,
            &lines(rows),
            &td.managed_blocks_title(&report.markers.len().to_string()),
        )?;
    }

    if let Some(excluded) = &report.excluded {
        if !excluded.excluded.is_empty() {
            let mut rows = Vec::new();
            for id in &excluded.excluded {
                rows.push(format!(
                    "  {bullet} {}  {}",
                    measurable(id)?,
                    td.excluded_block_row()
                ));
            }
            note(
                &mut clack,
                &lines(rows),
                &td.excluded_blocks_title(&excluded.excluded.len().to_string()),
            )?;
        }
        if !excluded.non_excludable.is_empty() {
            let rows = excluded
                .non_excludable
                .iter()
                .map(|id| format!("  {update} {id}  {}", td.non_excludable_block_row(id)))
                .collect();
            clack.log(
                Symbol::Warn,
                &td.non_excludable_blocks(&excluded.non_excludable.len().to_string(), &lines(rows)),
            );
        }
        if !excluded.unknown.is_empty() {
            let rows = excluded
                .unknown
                .iter()
                .map(|id| format!("  {update} {id}  {}", td.unknown_excluded_block_row(id)))
                .collect();
            clack.log(
                Symbol::Warn,
                &td.unknown_excluded_blocks(&excluded.unknown.len().to_string(), &lines(rows)),
            );
        }
    }

    let verdict = &report.verdict;
    if !verdict.missing_plugins.is_empty() {
        let rows = verdict
            .missing_plugins
            .iter()
            .map(|m| format!("  {fail} {}  \u{2014} {}", m.id, m.reason))
            .collect();
        clack.log(
            Symbol::Warn,
            &td.missing_plugins(&verdict.missing_plugins.len().to_string(), &lines(rows)),
        );
    }
    if let Some(preset) = &verdict.missing_preset {
        clack.log(Symbol::Warn, &td.missing_preset(preset));
    }
    if let Some(preset) = &report.preset_override {
        clack.log(Symbol::Warn, &td.preset_override(preset));
    }
    if let Some(name) = &report.placeholder_name {
        clack.log(Symbol::Warn, &td.placeholder_name(name));
    }
    if let Some(mismatch) = &report.name_mismatch {
        clack.log(
            Symbol::Warn,
            &td.name_mismatch(
                &mismatch.config_name,
                &mismatch.dir_name,
                &mismatch.suggested_name,
            ),
        );
    }
    if !verdict.missing_preset_files.is_empty() {
        let rows = verdict
            .missing_preset_files
            .iter()
            .map(|f| format!("  {fail} {}  {}", f.id, td.missing_preset_file_row(&f.path)))
            .collect();
        clack.log(
            Symbol::Warn,
            &td.missing_preset_files(
                &report.preset,
                &verdict.missing_preset_files.len().to_string(),
                &lines(rows),
            ),
        );
    }

    if !report.local_skills.missing.is_empty() {
        let rows = report
            .local_skills
            .missing
            .iter()
            .map(|id| format!("  {fail} {id}  {}", td.missing_local_skill_row(id)))
            .collect();
        clack.log(
            Symbol::Warn,
            &td.missing_local_skills(&report.local_skills.missing.len().to_string(), &lines(rows)),
        );
    }
    for id in &report.local_skills.foreign {
        clack.log(
            Symbol::Warn,
            &td.local_skill_foreign_pointer(&format!(".agents/skills/{id}/SKILL.md")),
        );
    }

    if !report.stale_libraries.is_empty() {
        let rows = report
            .stale_libraries
            .iter()
            .map(|(id, removed, successors)| {
                let row = if *removed && !successors.is_empty() {
                    td.unknown_library_removed_row(&successors.join(", "))
                } else if *removed {
                    td.unknown_library_removed_row_bare().to_owned()
                } else {
                    td.unknown_library_unknown_row().to_owned()
                };
                format!("  {update} {id}  {row}")
            })
            .collect();
        clack.log(
            Symbol::Warn,
            &td.unknown_libraries(&report.stale_libraries.len().to_string(), &lines(rows)),
        );
    }

    if !report.drifts.is_empty() {
        let rows = report
            .drifts
            .iter()
            .map(|d| drift_row(d, td, update))
            .collect();
        let hint = if report.drifts.iter().any(|d| d.kind == DriftKind::Content) {
            td.drift_hint_content()
        } else {
            td.drift_hint_downgrade()
        };
        clack.log(
            Symbol::Warn,
            &td.drift(&report.drifts.len().to_string(), hint, &lines(rows)),
        );
    }

    if !verdict.corrupted_settings.is_empty() {
        let rows = verdict
            .corrupted_settings
            .iter()
            .map(|c| {
                format!(
                    "  {fail} {}  {}",
                    c.path,
                    td.corrupted_settings_row(&c.error)
                )
            })
            .collect();
        clack.log(
            Symbol::Error,
            &td.corrupted_settings(&verdict.corrupted_settings.len().to_string(), &lines(rows)),
        );
    }

    if !verdict.missing_invariants.is_empty() {
        let rows = verdict
            .missing_invariants
            .iter()
            .map(|m| {
                format!(
                    "  {fail} {}  {}",
                    m.invariant,
                    td.missing_invariant_row(&m.source)
                )
            })
            .collect();
        clack.log(
            Symbol::Error,
            &td.missing_invariants(&verdict.missing_invariants.len().to_string(), &lines(rows)),
        );
    }

    if !report.malformed.is_empty() {
        let rows = report
            .malformed
            .iter()
            .map(|m| {
                let why = match m.reason {
                    MalformedReason::MissingId => td.malformed_marker_row_missing_id(),
                    MalformedReason::Unterminated => td.malformed_marker_row_unterminated(),
                };
                format!(
                    "  {update} {}:{}  {why} {bullet} {}",
                    m.file_path, m.line, m.snippet
                )
            })
            .collect();
        clack.log(
            Symbol::Warn,
            &td.malformed_markers(&report.malformed.len().to_string(), &lines(rows)),
        );
    }

    if !verdict.duplicate_markers.is_empty() {
        let rows = verdict
            .duplicate_markers
            .iter()
            .map(|m| {
                format!(
                    "  {fail} {}:{}  {}",
                    m.file_path,
                    m.id,
                    td.duplicate_marker_row(&m.count.to_string())
                )
            })
            .collect();
        clack.log(
            Symbol::Error,
            &td.duplicate_markers(&verdict.duplicate_markers.len().to_string(), &lines(rows)),
        );
    }

    if let Some(scripts) = &report.claude_hooks {
        if !scripts.missing.is_empty() {
            let rows = scripts
                .missing
                .iter()
                .map(|p| format!("  {fail} {p}  {}", td.claude_hook_script_missing_row()))
                .collect();
            clack.log(
                Symbol::Warn,
                &td.claude_hook_scripts_missing(&scripts.missing.len().to_string(), &lines(rows)),
            );
        }
        if !scripts.not_executable.is_empty() {
            let rows = scripts
                .not_executable
                .iter()
                .map(|p| {
                    format!(
                        "  {update} {p}  {}",
                        td.claude_hook_script_not_executable_row()
                    )
                })
                .collect();
            clack.log(
                Symbol::Warn,
                &td.claude_hook_scripts_not_executable(
                    &scripts.not_executable.len().to_string(),
                    &lines(rows),
                ),
            );
        }
    }

    if !report.legacy_agents.is_empty() {
        let rows = report
            .legacy_agents
            .iter()
            .map(|l| {
                format!(
                    "  {update} .claude/agents/{}.md  {}",
                    l.legacy_name,
                    td.legacy_agent_row(&l.canonical)
                )
            })
            .collect();
        clack.log(
            Symbol::Warn,
            &td.legacy_agents(&report.legacy_agents.len().to_string(), &lines(rows)),
        );
    }

    for (symbol, message) in tool_logs(&report.machine, td, lang)? {
        clack.log(symbol, &message);
    }

    if !report.available_providers.is_empty() {
        let rows = report
            .available_providers
            .iter()
            .map(|id| format!("  {bullet} {id}  {}", td.available_provider_row(id)))
            .collect();
        clack.log(
            Symbol::Info,
            &td.available_external_providers(
                &report.available_providers.len().to_string(),
                &lines(rows),
            ),
        );
    }
    for (symbol, message) in coherence_logs(&report.machine, td)? {
        clack.log(symbol, &message);
    }
    let missing_ids: Vec<&str> = report
        .machine
        .missing_tools
        .iter()
        .map(|t| t.plugin_id.as_str())
        .collect();
    if needs_external_provider_setup_hint(
        &missing_ids,
        &report.available_providers,
        report.machine.tgrep_stale.is_some(),
        report.machine.codegraph_drift.is_some(),
    ) {
        clack.log(
            Symbol::Info,
            &td.external_provider_setup_hint(SETUP_RECIPE_URL),
        );
    }

    for (symbol, message) in readiness_logs(&report.machine, td) {
        clack.log(symbol, &message);
    }

    if !report.model_profile.is_empty() {
        let rows = report
            .model_profile
            .iter()
            .map(|m| {
                let missing: Vec<&str> = m
                    .missing
                    .iter()
                    .map(|tier| match tier {
                        MissingTier::Model => "model",
                        MissingTier::Effort => "effort",
                    })
                    .collect();
                format!(
                    "  {update} {}  {}",
                    m.agent,
                    td.missing_model_profile_row(&missing.join(", "))
                )
            })
            .collect();
        clack.log(
            Symbol::Warn,
            &td.missing_model_profile(&report.model_profile.len().to_string(), &lines(rows)),
        );
    }

    let gap_row = |g: &ControlGap| {
        let state = match g.state {
            ControlState::Advisory => "advisory",
            ControlState::Unsupported => "unsupported",
        };
        format!(
            "  {bullet} {} \u{b7} {}  {state} \u{2014} {}",
            g.engine, g.control, g.reason
        )
    };
    let info: Vec<String> = report
        .control_gaps
        .iter()
        .filter(|g| !g.warn)
        .map(gap_row)
        .collect();
    let warn: Vec<String> = report
        .control_gaps
        .iter()
        .filter(|g| g.warn)
        .map(gap_row)
        .collect();
    if !info.is_empty() {
        clack.log(
            Symbol::Info,
            &td.control_gaps(&info.len().to_string(), &lines(info)),
        );
    }
    if !warn.is_empty() {
        clack.log(
            Symbol::Warn,
            &td.control_gaps_warn(&warn.len().to_string(), &lines(warn)),
        );
    }

    for (symbol, message) in host_logs(&report.machine, td)? {
        clack.log(symbol, &message);
    }

    if let Some(order) = &report.order {
        let spotlight = order
            .misplaced_first
            .as_ref()
            .map_or_else(String::new, |m| {
                td.order_spotlight(&m.id, &m.current_pos.to_string(), &m.total.to_string())
            });
        let current = order.current.join(", ");
        let expected = order.expected.join(", ");
        // The workspace's own file is named first, so the warning points at the right one.
        let wher = order
            .workspace_path
            .as_ref()
            .map_or_else(String::new, |path| format!("{path}/CLAUDE.md\n"));
        clack.log(
            Symbol::Warn,
            &(wher
                + &if order.interleaved {
                    td.order_interleaved(&current, &expected, &spotlight)
                } else {
                    td.order_reorderable(&current, &expected, &spotlight)
                }),
        );
    }

    // `renderPending` is not part of the doctor's own next steps.
    let state = HealthState {
        claude_md_exists: report.claude_md,
        missing_plugins: verdict.missing_plugins.len(),
        drifts: &report.drifts,
        render_pending: None,
    };
    let steps: Vec<String> = suggest_doctor_next_steps(
        &state,
        DoctorHealth {
            order_report: report.order.as_ref(),
            legacy_agents: &report.legacy_agents,
        },
        lang,
    )
    .iter()
    .map(|s| format!("  {bullet} {s}"))
    .collect();
    note(&mut clack, &steps.join("\n"), td.next_steps_title())?;

    // Spec 0007 M5: Codex health. A malformed block and an untrusted project flip `ok`.
    if let Some(codex) = &verdict.codex_health {
        let rows = codex_rows(codex, td, fail, update)?;
        if !rows.is_empty() {
            note(&mut clack, &lines(rows), "Codex")?;
        }
    }

    // Spec 0048 D4/D10: advisory Pi runtime findings; never flips `ok` or `--strict`.
    if let Some(pi) = &report.pi_health {
        let rows = pi_rows(pi, td, update)?;
        if !rows.is_empty() {
            note(&mut clack, &lines(rows), "Pi")?;
        }
    }

    if let Some(stale) = &report.stale_global_cli {
        clack.log(
            Symbol::Warn,
            &td.global_cli_stale(measurable(&stale.global)?, measurable(&stale.current)?),
        );
    }
    if !report.js_launchers.is_empty() {
        let (symbol, message) = js_launcher_note(td, &report.js_launchers, std::env::consts::OS);
        clack.log(symbol, &message);
    }
    if let Some(hooks) = &report.hooks {
        for message in hooks.messages(td) {
            clack.log(Symbol::Warn, &message);
        }
    }
    for (health, missing, drift, title) in [
        (
            &report.gitignore,
            td.gitignore_missing(),
            td.gitignore_drift(),
            td.gitignore_title(),
        ),
        (
            &report.prettier_ignore,
            td.prettier_ignore_missing(),
            td.prettier_ignore_drift(),
            td.prettier_ignore_title(),
        ),
    ] {
        if let Some(health) = health
            && (health.missing || health.drift)
        {
            let body = if health.missing { missing } else { drift };
            note(&mut clack, &format!("  {update} {body}"), title)?;
        }
    }
    if let Some(hygiene) = &report.git_hygiene {
        let mut rows = Vec::new();
        if let Some(dir) = &hygiene.specs_ignored {
            rows.push(format!(
                "  {update} {}",
                td.git_hygiene_specs_ignored(measurable(dir)?)
            ));
        }
        for path in &hygiene.ephemeral_not_ignored {
            rows.push(format!(
                "  {update} {}",
                td.git_hygiene_ephemeral_not_ignored(path)
            ));
        }
        for path in &hygiene.ephemeral_tracked {
            rows.push(format!(
                "  {update} {}",
                td.git_hygiene_ephemeral_tracked(path)
            ));
        }
        if hygiene.presets_ignored {
            rows.push(format!("  {update} {}", td.git_hygiene_presets_ignored()));
        }
        if hygiene.nested_state_unprotected {
            rows.push(format!(
                "  {update} {}",
                td.git_hygiene_nested_state_unprotected()
            ));
        }
        if !rows.is_empty() {
            note(&mut clack, &lines(rows), td.git_hygiene_title())?;
        }
    }
    // Spec 0045 D3: errors flip the verdict (counted in `compute_health_verdict`).
    if let Some(hooks) = &verdict.native_hooks {
        // The repeated-gate warning replaces `Duplicate` for the same event.
        let commit_repeated = report
            .machine
            .gate_repeated
            .iter()
            .any(|g| g.event == NativeHookEvent::PreCommit);
        let rows = hooks
            .findings
            .iter()
            .filter(|f| !(commit_repeated && matches!(f.code, FindingCode::Duplicate(_))))
            .map(|f| {
                let mark = match f.level {
                    FindingLevel::Error => fail,
                    FindingLevel::Warning => update,
                    FindingLevel::Info => bullet,
                };
                Some(format!("  {mark} {}", native_hook_text(f, td)?))
            })
            .collect::<Option<Vec<_>>>()?;
        note(&mut clack, &lines(rows), td.native_hooks_title())?;
    }
    if let Some(budget) = &report.doc_budget {
        note(
            &mut clack,
            &lines(doc_budget_lines(budget, td)?),
            td.doc_budget_title(),
        )?;
    }
    if let Some(distribution) = &report.distribution {
        note(
            &mut clack,
            &lines(distribution_lines(distribution, td)?),
            td.distribution_title(),
        )?;
    }
    if let Some(drift) = &report.workspace_drift {
        let mut rows = Vec::new();
        for d in &drift.vs_defaults {
            rows.push(format!(
                "  {update} {}",
                td.workspace_drift_default_row(
                    measurable(&d.key)?,
                    measurable(&d.local)?,
                    measurable(&d.expected)?
                )
            ));
        }
        for d in &drift.vs_siblings {
            rows.push(format!(
                "  {update} {}",
                td.workspace_drift_sibling_row(
                    measurable(&d.key)?,
                    measurable(&d.local)?,
                    measurable(&d.expected)?,
                    d.agree,
                    d.total
                )
            ));
        }
        rows.push(format!("  {bullet} {}", td.workspace_drift_hint()));
        note(
            &mut clack,
            &lines(rows),
            &td.workspace_drift_title(measurable(&drift.workspace)?, drift.siblings_read),
        )?;
    }
    if !report.stale_harness.is_empty() {
        let mut rows = Vec::new();
        for h in &report.stale_harness {
            rows.push(format!(
                "  {update} {}\n      {}",
                td.stale_harness_row(
                    measurable(&h.path)?,
                    h.files,
                    measurable_opt(h.frozen_at.as_deref())?
                ),
                td.stale_harness_explanation(h.reason, &h.path)
            ));
        }
        note(&mut clack, &lines(rows), td.stale_harness_title())?;
    }

    // Spec 0043 R11: informative, it does not change the verdict.
    if report.workspace_full_harness.is_some() {
        note(
            &mut clack,
            &format!("  {bullet} {}", td.workspace_full_note()),
            td.workspace_full_title(),
        )?;
    }
    if !report.flat_skills.is_empty() {
        let mut rows = Vec::new();
        for f in &report.flat_skills {
            rows.push(format!(
                "  {update} {}",
                td.flat_skills_row(measurable(&f.path)?, measurable(&f.suggested)?)
            ));
        }
        rows.push(format!("  {bullet} {}", td.flat_skills_hint()));
        note(&mut clack, &lines(rows), td.flat_skills_title())?;
    }
    if !report.foreign_indexes.is_empty() {
        let mut rows = Vec::new();
        for idx in &report.foreign_indexes {
            let frozen = match measurable_opt(idx.frozen_at.as_deref())? {
                None => String::new(),
                Some(date) => format!(" ({})", td.foreign_skill_index_frozen(date)),
            };
            rows.push(format!(
                "  {update} {}{frozen}",
                td.foreign_skill_index_row(idx.path, idx.indexed, idx.producer)
            ));
        }
        rows.push(format!("  {bullet} {}", td.foreign_skill_index_hint()));
        note(&mut clack, &lines(rows), td.foreign_skill_index_title())?;
    }
    if config.win32()
        && report
            .configured_engines
            .iter()
            .any(|engine| engine == "codex")
    {
        note(
            &mut clack,
            &format!("  {update} {}", td.codex_win32_warning()),
            td.codex_win32_title(),
        )?;
    }
    for conflict in &report.permission_modes {
        note(
            &mut clack,
            &format!(
                "  {update} {}",
                td.permission_mode_unsupported(
                    measurable(&conflict.mode)?,
                    measurable(&conflict.path)?,
                    &conflict.missing.join(", ")
                )
            ),
            td.permission_mode_title(),
        )?;
    }
    if let Some(foreign) = &report.foreign_harness {
        let rows = foreign_harness_lines(foreign, td, update)?;
        if !rows.is_empty() {
            note(&mut clack, &lines(rows), td.foreign_harness_title())?;
        }
    }
    // Only a project that declares the `autonomy` key sees this note (spec 0073 R9).
    {
        let home_dir = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|h| h.is_absolute());
        let exe = std::env::current_exe().ok();
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let found = navori_core::diagnose::doctor_local::autonomy::scan(
            Path::new(cwd),
            &config,
            home_dir.as_deref(),
            exe.as_deref(),
            &RealRunner,
            &env,
        );
        if let Some(found) = found.filter(|f| !f.is_empty()) {
            let rows = found
                .iter()
                .map(|f| {
                    format!(
                        "  {} {}",
                        if f.is_info() { "\u{b7}" } else { update },
                        navori_core::diagnose::doctor_local::autonomy::row(f)
                    )
                })
                .collect();
            note(&mut clack, &lines(rows), "Autonomy")?;
        }
    }
    if let Some(settings) = &report.claude_settings {
        clack.log(
            Symbol::Warn,
            &global_layer_message(&report.global_leftovers, measurable(settings)?, td)?,
        );
    }

    let has_issues = !verdict.ok;
    // `isStrictModeFailure`: drift or an incoherent `.mcp.json` fail `--strict`.
    let strict_fail = strict && (!report.drifts.is_empty() || !report.machine.mcp.is_empty());
    clack.outro(if has_issues {
        td.outro_issues()
    } else if strict_fail {
        td.outro_drift_strict()
    } else {
        td.outro_ok()
    });
    clack.out.code = if has_issues { 2 } else { u8::from(strict_fail) };
    Some(clack.out)
}

/// `foreignHarnessLines` (#555): the rows of a foreign-harness report; `None` delegates (non-ASCII
/// user text).
fn foreign_harness_lines(
    report: &ForeignHarnessReport,
    td: Doctor,
    update: &str,
) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for c in &report.conflicts {
        let what = match c.asset_type {
            ForeignAssetType::Agent => td.foreign_harness_agent_word(),
            ForeignAssetType::Skill => td.foreign_harness_skill_word(),
        };
        let (name, foreign, navori) = (
            measurable(&c.name)?,
            measurable(&c.foreign_path)?,
            measurable(&c.navori_path)?,
        );
        let row = match c.winner {
            ConflictWinner::Undecided => td.foreign_harness_undecided(what, name, navori, foreign),
            ConflictWinner::Navori => td.foreign_harness_conflict(what, name, navori, foreign),
            ConflictWinner::Foreign => td.foreign_harness_conflict(what, name, foreign, navori),
        };
        let gitignored = if c.gitignored == Some(true) {
            format!(" {}", td.foreign_harness_gitignored())
        } else {
            String::new()
        };
        out.push(format!("  {update} {row}{gitignored}"));
        out.push(format!(
            "      {}",
            if c.adoptable {
                td.foreign_harness_adopt_hint(foreign)
            } else {
                td.foreign_harness_ack_hint(measurable(&c.id)?)
            }
        ));
    }
    for p in &report.permissions {
        out.push(format!(
            "  {update} {}",
            td.foreign_harness_permission(measurable(&p.rule)?, measurable(&p.path)?)
        ));
    }
    for id in &report.stale_acknowledged {
        out.push(format!(
            "  {update} {}",
            td.foreign_harness_stale_ack(measurable(id)?)
        ));
    }
    Some(out)
}

/// `globalLayerLeftoversMessage` (spec 0046 D5): the leftovers found and only the removal steps
/// that apply; `None` delegates (non-ASCII path).
fn global_layer_message(
    leftovers: &[GlobalLeftover],
    settings: &str,
    td: Doctor,
) -> Option<String> {
    let by = |kind: GlobalLeftoverKind| -> Option<Option<&str>> {
        leftovers
            .iter()
            .find(|l| l.kind == kind)
            .map(|l| measurable(&l.path))
            .map_or(Some(None), |p| p.map(Some))
    };
    let plist = by(GlobalLeftoverKind::LaunchAgent)?;
    let hook = by(GlobalLeftoverKind::LegacyHook)?;
    let plugin = by(GlobalLeftoverKind::Plugin)?;
    let manifest = by(GlobalLeftoverKind::Manifest)?;
    let mut steps = Vec::new();
    if let Some(plist) = plist {
        steps.push(td.global_layer_step_launch_agent(plist));
        steps.push(td.global_layer_step_audit_always().to_owned());
    }
    if hook.is_some() || manifest.is_some() {
        steps.push(td.global_layer_step_settings(settings, "navori-global-baseline.sh", manifest));
    }
    let files: Vec<&str> = [plugin, hook].into_iter().flatten().collect();
    if !files.is_empty() {
        steps.push(td.global_layer_step_files(&files));
    }
    if let Some(manifest) = manifest {
        steps.push(td.global_layer_step_manifest(manifest));
    }
    let mut rows = Vec::new();
    for l in leftovers {
        rows.push(td.global_layer_leftover_row(l.kind.as_str(), measurable(&l.path)?));
    }
    rows.extend(steps);
    Some(td.global_layer_leftovers(&rows))
}

/// The log messages of one block of sections, in print order.
type Logs = Vec<(Symbol, String)>;

/// A bullet row of a machine section: `  <mark> <subject>  <detail>`.
fn row(mark: &str, subject: &str, detail: &str) -> String {
    format!("  {mark} {subject}  {detail}")
}

/// `how` of a missing tool: the install command (plus its post-install), the docs page, or the
/// generic advice.
fn install_how(td: Doctor, tool: &MissingExternalTool) -> String {
    if let Some(install) = tool.install.as_deref().filter(|i| !i.is_empty()) {
        return match tool.post_install.as_deref().filter(|p| !p.is_empty()) {
            Some(post) => format!("{install} && {post}"),
            None => install.to_owned(),
        };
    }
    match tool.install_docs.as_deref().filter(|d| !d.is_empty()) {
        Some(docs) => td.external_tool_docs_how(docs),
        None => td.external_tool_fallback_how().to_owned(),
    }
}

/// External tools: missing binaries, pinned versions, advisories, updates and capability gaps
/// (`doctor.ts` 843-907). `None` for a path or text Rust cannot print.
fn tool_logs(m: &Machine, td: Doctor, lang: Lang) -> Option<Logs> {
    let mut out: Logs = Vec::new();
    let n = |len: usize| len.to_string();
    if !m.missing_tools.is_empty() {
        let rows: Vec<String> = m
            .missing_tools
            .iter()
            .map(|t| {
                row(
                    UPDATE,
                    &t.plugin_id,
                    &td.external_tool_row(&t.binary, &install_how(td, t)),
                )
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.external_tools(&n(rows.len()), &lines(rows)),
        ));
    }
    if !m.pinned_drift.is_empty() {
        let rows: Vec<String> = m
            .pinned_drift
            .iter()
            .map(|d| {
                let how = d
                    .install
                    .as_deref()
                    .unwrap_or_else(|| td.external_tool_fallback_how());
                row(
                    UPDATE,
                    &d.plugin_id,
                    &td.pinned_version_drift_row(&d.installed_version, &d.pinned_version, how),
                )
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.pinned_version_drift(&n(rows.len()), &lines(rows)),
        ));
    }
    if !m.advisories.is_empty() {
        let rows: Vec<String> = m
            .advisories
            .iter()
            .map(|a| {
                let reason = if lang == Lang::Es {
                    &a.reason_es
                } else {
                    &a.reason_en
                };
                let text = td.version_advisory_row(&a.installed_version, &a.below, reason);
                let mut line = row(UPDATE, &a.plugin_id, &text);
                if let Some(reference) = a.reference.as_deref().filter(|r| !r.is_empty()) {
                    line.push_str(&format!("\n      {reference}"));
                }
                line
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.version_advisories(&n(rows.len()), &lines(rows)),
        ));
    }
    if !m.updates.updates.is_empty() {
        let rows: Vec<String> = m
            .updates
            .updates
            .iter()
            .map(|u| {
                row(
                    UPDATE,
                    &u.plugin_id,
                    &td.tool_update_row(&u.installed_version, &u.latest_version),
                )
            })
            .collect();
        out.push((Symbol::Warn, td.tool_updates(&n(rows.len()), &lines(rows))));
    }
    if !m.updates.unparseable.is_empty() {
        let rows: Vec<String> = m
            .updates
            .unparseable
            .iter()
            .map(|u| {
                row(
                    UPDATE,
                    &u.plugin_id,
                    &td.tool_release_unparseable_row(&u.source, &u.id),
                )
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.tool_release_unparseable(&n(rows.len()), &lines(rows)),
        ));
    }
    if !m.capability_gaps.is_empty() {
        let rows: Vec<String> = m
            .capability_gaps
            .iter()
            .map(|g| {
                let how = g
                    .install
                    .as_deref()
                    .unwrap_or_else(|| td.external_tool_fallback_how());
                row(
                    UPDATE,
                    &g.plugin_id,
                    &td.external_tool_capability_gap_row(
                        &g.binary,
                        &g.missing.join(", "),
                        &g.min_version,
                        how,
                    ),
                )
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.external_tool_capability_gaps(&n(rows.len()), &lines(rows)),
        ));
    }
    Some(out)
}

/// `.mcp.json` coherence, optional tools and the audit root (`doctor.ts` 923-962).
fn coherence_logs(m: &Machine, td: Doctor) -> Option<Logs> {
    let mut out: Logs = Vec::new();
    if !m.mcp.is_empty() {
        let rows: Vec<String> = m
            .mcp
            .iter()
            .map(|issue| match issue {
                McpCoherenceIssue::Unparseable { plugin_id, detail } => {
                    row(FAIL, plugin_id, &td.mcp_coherence_unparseable(detail))
                }
                McpCoherenceIssue::MissingEntry { plugin_id } => {
                    row(FAIL, plugin_id, td.mcp_coherence_missing_entry())
                }
                McpCoherenceIssue::CommandMismatch {
                    plugin_id,
                    expected,
                    actual,
                } => row(
                    FAIL,
                    plugin_id,
                    &td.mcp_coherence_command_mismatch(expected, actual),
                ),
            })
            .collect();
        out.push((
            Symbol::Error,
            td.mcp_coherence(&rows.len().to_string(), &lines(rows)),
        ));
    }
    if !m.optional_tools.is_empty() {
        let rows: Vec<String> = m
            .optional_tools
            .iter()
            .map(|tool| {
                let binaries = tool
                    .binaries
                    .iter()
                    .map(|b| format!("'{b}'"))
                    .collect::<Vec<_>>()
                    .join(" / ");
                row(
                    UPDATE,
                    tool.id,
                    &td.optional_tool_row(&binaries, tool.install),
                )
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.optional_tools(&rows.len().to_string(), &lines(rows)),
        ));
    }
    if let Some(open) = &m.audit_root {
        let rows = open
            .paths
            .iter()
            .map(|p| p.to_str().map(|p| format!("  {UPDATE} {p}")))
            .collect::<Option<Vec<_>>>()?
            .join("\n");
        let command = audit_root_repair_command(open.root.to_str()?);
        out.push((Symbol::Warn, td.audit_root_open(&rows, &command)));
    }
    if let Some(stale) = &m.tgrep_stale {
        out.push((
            Symbol::Warn,
            td.tgrep_index_stale(&stale.age, &stale.root_path),
        ));
    }
    if let Some(drift) = &m.codegraph_drift {
        out.push((
            Symbol::Warn,
            td.codegraph_index_drift(&drift.built_with_version, &drift.current_version),
        ));
    }
    Some(out)
}

/// `auditRootRepairCommand(root)`: the root single-quoted, embedded quotes escaped.
fn audit_root_repair_command(root: &str) -> String {
    let quoted = format!("'{}'", root.replace('\'', "'\\''"));
    format!(
        "find {quoted} -type d -exec chmod 700 {{}} + && find {quoted} -type f -exec chmod 600 {{}} +"
    )
}

/// `MAX_ARTIFACT_ROWS`: interpolation rows printed before the "and n more" line.
const MAX_ARTIFACT_ROWS: usize = 10;

/// The quality gate, empty user sections, triggerless skills and interpolation leftovers
/// (`doctor.ts` 990-1049).
/// The note for a v1 master-plan stage that has no plan file (or whose registry cannot be read).
/// The v1 commands that used to manage it are retired; `migrate` is the way out.
const fn master_migrate_note(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Hay una etapa v1 del plan maestro sin PLAN.md (o su registro _master/index.json no se puede leer): corre `navori master migrate` para ver cómo pasa al plan v2."
        }
        Lang::En => {
            "A v1 master-plan stage has no PLAN.md (or its _master/index.json registry cannot be read): run `navori master migrate` to see how it moves to the v2 plan."
        }
    }
}

fn readiness_logs(m: &Machine, td: Doctor) -> Logs {
    let mut out: Logs = Vec::new();
    if !m.gate.is_empty() {
        let rows: Vec<String> = m
            .gate
            .iter()
            .map(|issue| {
                let why = match issue.reason {
                    GateBlocker::MissingBinary => td.gate_missing_binary_row(&issue.detail),
                    GateBlocker::MissingDeps => td.gate_missing_deps_row(&issue.detail),
                    GateBlocker::MissingScript => td.gate_missing_script_row(&issue.detail),
                };
                row(UPDATE, &format!("qualityGate.{}", issue.gate), &why)
            })
            .collect();
        out.push((
            Symbol::Warn,
            td.gate_not_runnable(&rows.len().to_string(), &lines(rows)),
        ));
    }
    for repeated in &m.gate_repeated {
        out.push((
            Symbol::Warn,
            td.native_hooks_gate_repeated(
                repeated.event.as_str(),
                Some(&repeated.path),
                repeated.event == NativeHookEvent::PreCommit,
                repeated.fix.as_ref().map(|_| ()).map_err(|e| e.as_str()),
            ),
        ));
    }
    for segment in &m.heavy_fast {
        out.push((Symbol::Warn, td.gate_fast_heavy(segment)));
    }
    for line in &m.permission_rules {
        out.push((Symbol::Warn, line.clone()));
    }
    if !m.obsolete_publisher_keys.is_empty() {
        out.push((
            Symbol::Warn,
            td.obsolete_publisher_keys(&m.obsolete_publisher_keys.join(", ")),
        ));
    }
    if m.master_migrate {
        out.push((Symbol::Warn, master_migrate_note(td.0).to_owned()));
    }
    if let Some(coverage) = &m.critical_coverage {
        let top = coverage
            .top
            .iter()
            .map(|(entry, count)| format!("{entry} ({count})"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push((
            Symbol::Warn,
            td.critical_coverage(&coverage.percent.to_string(), &top),
        ));
    }
    if !m.empty_sections.is_empty() {
        let rows: Vec<String> = m
            .empty_sections
            .iter()
            .map(|s| row(UPDATE, &s.id, &td.empty_user_section_row(&s.path)))
            .collect();
        out.push((
            Symbol::Warn,
            td.empty_user_sections(&rows.len().to_string(), &lines(rows)),
        ));
    }
    if !m.triggerless.is_empty() {
        let rows: Vec<String> = m
            .triggerless
            .iter()
            .map(|s| row(UPDATE, &s.id, &td.triggerless_skill_row(&s.path)))
            .collect();
        out.push((
            Symbol::Warn,
            td.triggerless_skills(&rows.len().to_string(), &lines(rows)),
        ));
    }
    if !m.interpolation.is_empty() {
        // Unresolved placeholders first (a stable sort), so the scarce signal survives the cap.
        let mut by_severity: Vec<&InterpolationArtifact> = m.interpolation.iter().collect();
        by_severity.sort_by_key(|a| a.reason == ArtifactReason::UnconfiguredGate);
        let mut rows: Vec<String> = by_severity
            .iter()
            .take(MAX_ARTIFACT_ROWS)
            .map(|a| {
                let why = match a.reason {
                    ArtifactReason::UnconfiguredGate => {
                        td.interpolation_artifact_gate_row().to_owned()
                    }
                    ArtifactReason::UnresolvedPlaceholder => {
                        td.interpolation_artifact_unresolved_row(&a.token)
                    }
                };
                row(UPDATE, &format!("{}:{}", a.path, a.line), &why)
            })
            .collect();
        let hidden = m.interpolation.len() - rows.len();
        if hidden > 0 {
            rows.push(td.interpolation_artifacts_more(&hidden.to_string()));
        }
        out.push((
            Symbol::Warn,
            td.interpolation_artifacts(&m.interpolation.len().to_string(), &lines(rows)),
        ));
    }
    out
}

/// `Math.round` (halves go up).
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `humanBytes`: "512 MB" under a GiB, "4.2 GB" above.
fn human_bytes(bytes: f64) -> String {
    let gib = bytes / 1024_f64.powi(3);
    if gib >= 1.0 {
        let shown = if gib >= 10.0 {
            js_round(gib)
        } else {
            js_round(gib * 10.0) / 10.0
        };
        return format!("{shown} GB");
    }
    format!("{} MB", js_round(bytes / 1024_f64.powi(2)).max(1.0))
}

/// Disk usage, the session state size, the global `CLAUDE.md`, the pending render, nested
/// worktrees, the monorepo and the workspace registry (`doctor.ts` 1051-1180).
fn host_logs(m: &Machine, td: Doctor) -> Option<Logs> {
    let mut out: Logs = Vec::new();
    if !m.disk.is_empty() {
        let rows = m
            .disk
            .iter()
            .map(|issue| {
                let size = human_bytes(issue.bytes);
                let why = match issue.target {
                    DiskUsageTarget::Backups => td.disk_backups_row(&size),
                    DiskUsageTarget::Worktrees => td.disk_worktrees_row(&size),
                };
                Some(row(UPDATE, issue.path.to_str()?, &why))
            })
            .collect::<Option<Vec<_>>>()?;
        out.push((
            Symbol::Warn,
            td.disk_usage(&rows.len().to_string(), &lines(rows)),
        ));
    }
    if let Some(size) = &m.progress_size {
        let why = td.progress_size_row(&size.bytes.to_string(), &size.threshold_bytes.to_string());
        out.push((
            Symbol::Warn,
            td.progress_size(&row(UPDATE, size.path, &why)),
        ));
    }
    if let Some(global) = &m.global_claude_md {
        let why = td.global_claude_md_row(
            &global.chars.to_string(),
            &global.threshold_chars.to_string(),
        );
        out.push((
            Symbol::Warn,
            td.global_claude_md(&row(UPDATE, &global.path, &why)),
        ));
    }
    if let Some(pending) = m.render_pending.filter(|p| *p > 0) {
        out.push((Symbol::Warn, td.render_pending(&pending.to_string())));
    }
    if let Some(wiring) = &m.codegraph_wiring {
        let findings = codegraph_wiring_findings(wiring);
        if !findings.is_empty() {
            let rows: Vec<String> = findings
                .iter()
                .map(|finding| {
                    let why = match finding {
                        CodegraphWiringFinding::Index(state) => {
                            td.codegraph_index_row(&state.label())
                        }
                        CodegraphWiringFinding::NoGrant => td.codegraph_no_grant_row().to_owned(),
                        CodegraphWiringFinding::UngrantedAgents(agents) => {
                            td.codegraph_ungranted_row(&agents.join(", "))
                        }
                        CodegraphWiringFinding::ProjectPathRuleMissing => {
                            td.codegraph_project_path_rule_row().to_owned()
                        }
                    };
                    row(UPDATE, "codegraph", &why)
                })
                .collect();
            out.push((
                Symbol::Warn,
                td.codegraph_wiring(&rows.len().to_string(), &lines(rows)),
            ));
        }
        out.push((
            Symbol::Info,
            td.codegraph_default_policy("docs/research/codegraph-costo-neto.md"),
        ));
    }
    if let Some(nested) = &m.nested_worktrees {
        let rows: Vec<String> = nested
            .worktrees
            .iter()
            .map(|path| row(UPDATE, path, td.nested_worktree_row()))
            .collect();
        out.push((
            Symbol::Warn,
            td.nested_worktrees(&rows.len().to_string(), &nested.eslint_config, &lines(rows)),
        ));
    }
    if let Some(monorepo) = &m.monorepo {
        let mut rows: Vec<String> = Vec::new();
        if monorepo.disabled {
            rows.push(format!("  {UPDATE} {}", td.monorepo_disabled()));
        }
        if monorepo.empty_declared {
            rows.push(format!("  {UPDATE} {}", td.monorepo_empty_declared()));
        }
        for path in &monorepo.added {
            rows.push(format!("  {UPDATE} {path}  {}", td.monorepo_added_row()));
        }
        for path in &monorepo.orphan {
            rows.push(format!("  {UPDATE} {path}  {}", td.monorepo_orphan_row()));
        }
        if !rows.is_empty() {
            out.push((
                Symbol::Warn,
                td.monorepo_drift(&rows.len().to_string(), &lines(rows)),
            ));
        }
    }
    if let Some(link) = &m.workspace_link {
        out.push((Symbol::Warn, workspace_link_warning(link, td)));
    }
    for dead in &m.dead_repos {
        let rows: Vec<String> = dead
            .repos
            .iter()
            .map(|(name, path)| format!("  - {name}: {path}"))
            .collect();
        out.push((
            Symbol::Warn,
            td.ws_dead_repos(&dead.workspace, &lines(rows)),
        ));
    }
    if let Some(value) = &m.probe_extension {
        out.push((Symbol::Warn, td.probe_extension_set(value)));
    }
    Some(out)
}

/// `formatWorkspaceLinkWarning`.
fn workspace_link_warning(issue: &WorkspaceLinkIssue, td: Doctor) -> String {
    match issue {
        WorkspaceLinkIssue::WorkspaceMissing { workspace } => td.ws_link_missing(workspace),
        WorkspaceLinkIssue::RepoNotRegistered { workspace } => td.ws_link_not_registered(workspace),
        WorkspaceLinkIssue::PathMismatch {
            workspace,
            repo_name,
            registered_path,
        } => td.ws_link_path_mismatch(repo_name, workspace, registered_path),
        WorkspaceLinkIssue::UndeclaredPathMismatch {
            workspace,
            repo_name,
            registered_path,
        } => td.ws_link_undeclared_mismatch(repo_name, workspace, registered_path),
    }
}

/// `nativeHookFindingText`; `None` for text clack cannot reproduce (non-ASCII paths).
fn native_hook_text(f: &NativeHookFinding, td: Doctor) -> Option<String> {
    let path = |p: &Option<String>| -> Option<Option<String>> {
        match p {
            Some(p) => measurable(p).map(|p| Some(p.to_owned())),
            None => Some(None),
        }
    };
    Some(match &f.code {
        FindingCode::Found(state) => {
            let manager = state.manager.filter(|_| state.active).map(|m| m.as_str());
            td.native_hooks_found(
                state.event.as_str(),
                manager,
                path(&state.path)?.as_deref(),
                state.absence.map(|a| a.as_str()),
            )
        }
        FindingCode::GateDeclaredMissing { state, git_version } => td.native_hooks_gate_missing(
            state.manager.map(|m| m.as_str()),
            state.absence.map(|a| a.as_str()),
            measurable_opt(git_version.as_deref())?,
        ),
        FindingCode::PluginDeclaredMissing {
            plugin,
            git_version,
        } => td.native_hooks_plugin_missing(
            measurable(plugin)?,
            measurable_opt(git_version.as_deref())?,
        ),
        FindingCode::PluginOnlyGuarantee(plugin) => {
            td.native_hooks_plugin_only_guarantee(measurable(plugin)?)
        }
        FindingCode::Duplicate(state) => td.native_hooks_duplicate(
            state.manager.map(|m| m.as_str()),
            path(&state.path)?.as_deref(),
        ),
        FindingCode::WorktreeMissing(path) => td.native_hooks_worktree_missing(measurable(path)?),
    })
}

/// `docBudgetLines`; `None` for text clack cannot reproduce.
fn doc_budget_lines(r: &DocBudgetReport, td: Doctor) -> Option<Vec<String>> {
    let bullet = "\u{b7}";
    let update = "\u{21e1}";
    let n = |v: usize| v.to_string();
    let mut out = Vec::new();
    if let Some(managed) = r.managed_words {
        let unbudgeted = r.unbudgeted_words.unwrap_or(0);
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_summary(
                &n(r.total_words.unwrap_or(0)),
                &n(managed - unbudgeted),
                &n(r.ceiling.unwrap_or(0)),
                &r.own_words.unwrap_or(0).to_string(),
            )
        ));
    }
    if let Some(words) = r.per_subagent_words {
        out.push(format!("  {bullet} {}", td.doc_budget_subagents(&n(words))));
    }
    if !r.mcp_servers.is_empty() {
        let ids = r
            .mcp_servers
            .iter()
            .map(|s| measurable(&s.id))
            .collect::<Option<Vec<_>>>()?
            .join(", ");
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_mcp_servers(&n(r.mcp_servers.len()), &ids)
        ));
        let always: Vec<&str> = r
            .mcp_servers
            .iter()
            .filter(|s| s.always_load)
            .map(|s| measurable(&s.id))
            .collect::<Option<_>>()?;
        if !always.is_empty() {
            out.push(format!(
                "  {bullet} {}",
                td.doc_budget_mcp_always_load(&always.join(", "))
            ));
        }
    }
    if r.unbudgeted_words.unwrap_or(0) > 0 {
        let ids = r
            .blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Unbudgeted)
            .map(|b| measurable(&b.id))
            .collect::<Option<Vec<_>>>()?
            .join(", ");
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_unbudgeted(&n(r.unbudgeted_words.unwrap_or(0)), &ids)
        ));
    }
    if !r.context_files.is_empty() {
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_context(
                &n(r.context_files.len()),
                &n(r.context_words),
                &n(r.context_chars),
                &n(r.context_delivery_budget),
            )
        ));
        for f in r
            .context_files
            .iter()
            .filter(|c| c.delivered == ContextDelivery::Pointer)
        {
            out.push(format!(
                "  {update} {}",
                td.doc_budget_context_pointer(
                    measurable(&f.file.path)?,
                    &n(f.ctx_chars_before),
                    &n(r.context_delivery_budget),
                )
            ));
        }
    }
    if let Some(agents) = &r.agents_md {
        #[expect(
            clippy::cast_precision_loss,
            reason = "byte counts are far below 2^53, as JS numbers"
        )]
        let ratio = agents.chars as f64 / r.agents_md_max_bytes as f64;
        // `Math.round`: halves go up.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative percentage of a byte ratio"
        )]
        let pct = (ratio * 100.0 + 0.5).floor() as usize;
        let args = (
            n(agents.words),
            n(agents.chars),
            n(pct),
            n(r.agents_md_max_bytes),
        );
        if ratio >= CODEX_PROJECT_DOC_WARN_RATIO {
            out.push(format!(
                "  {update} {}",
                td.doc_budget_agents_md_near(&args.0, &args.1, &args.2, &args.3)
            ));
        } else {
            out.push(format!(
                "  {bullet} {}",
                td.doc_budget_agents_md(&args.0, &args.1, &args.2, &args.3)
            ));
        }
    }
    if r.agents_md_over_by.unwrap_or(0) > 0 {
        out.push(format!(
            "  {update} {}",
            td.doc_budget_agents_md_over_ceiling(
                &n(r.agents_md.as_ref().map_or(0, |a| a.words)),
                &n(r.agents_md_ceiling.unwrap_or(0)),
                &n(r.agents_md_over_by.unwrap_or(0)),
            )
        ));
    }
    if let Some(cursor) = &r.cursor_rules {
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_cursor_rules(&n(cursor.words), &n(cursor.chars))
        ));
    }
    if let Some(copilot) = &r.copilot_instructions {
        out.push(format!(
            "  {bullet} {}",
            td.doc_budget_copilot_instructions(&n(copilot.words), &n(copilot.chars))
        ));
    }
    for block in r.blocks.iter().filter(|b| b.over) {
        let lever = match block.lever {
            DocBudgetLever::ProjectContext => td.doc_budget_lever_project_context(),
            DocBudgetLever::Preset => td.doc_budget_lever_preset(),
            DocBudgetLever::Plugins => td.doc_budget_lever_plugins(),
            DocBudgetLever::Core => td.doc_budget_lever_core(),
        };
        out.push(format!(
            "  {update} {}",
            td.doc_budget_over_block(
                measurable(&block.id)?,
                &n(block.words),
                &n(block.ceiling.unwrap_or(0)),
                lever,
            )
        ));
    }
    Some(out)
}

/// `distributionLines`; `None` for text clack cannot reproduce.
fn distribution_lines(r: &DistributionReport, td: Doctor) -> Option<Vec<String>> {
    let update = "\u{21e1}";
    let mut out = Vec::new();
    if !r.uncommitted.is_empty() {
        let shown: Vec<&str> = r
            .uncommitted
            .iter()
            .take(MAX_DISTRIBUTION_SAMPLE)
            .map(|p| measurable(p))
            .collect::<Option<_>>()?;
        let rest = r.uncommitted.len() - shown.len();
        let sample = if rest > 0 {
            format!("{}, +{rest}", shown.join(", "))
        } else {
            shown.join(", ")
        };
        out.push(format!(
            "  {update} {}",
            td.distribution_uncommitted(&r.uncommitted.len().to_string(), &sample)
        ));
    }
    if let Some(unpushed) = &r.unpushed {
        out.push(format!(
            "  {update} {}",
            td.distribution_unpushed(
                &unpushed.commits.to_string(),
                measurable(&unpushed.upstream)?
            )
        ));
    }
    if let Some(base) = &r.base {
        let base_ref = measurable(&base.base_ref)?;
        if base.files > 0 {
            out.push(format!(
                "  {update} {}",
                td.distribution_vs_base(
                    base_ref,
                    &base.files.to_string(),
                    measurable(base.local_version.as_deref().unwrap_or("?"))?,
                    measurable(base.base_version.as_deref().unwrap_or("?"))?,
                )
            ));
        }
        if base.behind > 0 {
            out.push(format!(
                "  {update} {}",
                td.distribution_behind_base(base_ref, &base.behind.to_string())
            ));
        }
    }
    out.push(format!("  \u{b7} {}", td.distribution_hint()));
    Some(out)
}

/// One drift row of the warning.
fn drift_row(d: &DriftReport, td: Doctor, update: &str) -> String {
    let at = format!("{}:{}", d.file_path, d.marker_id);
    if d.kind == DriftKind::Content {
        return format!(
            "  ! {at}  hash {} \u{2260} {}  {}",
            d.expected_hash.as_deref().unwrap_or("undefined"),
            d.actual_hash.as_deref().unwrap_or("undefined"),
            td.drift_content_row(&d.source)
        );
    }
    let suffix = if d.kind == DriftKind::Harness {
        td.drift_harness_row().to_owned()
    } else {
        td.drift_downgrade_row(&d.source)
    };
    format!(
        "  {update} {at}  {} \u{2192} {}  {suffix}",
        d.from_version.as_deref().unwrap_or("undefined"),
        d.to_version.as_deref().unwrap_or("undefined")
    )
}

/// Native-only (#1990): the line diff of a rewrite that replaces one span of lines: the common
/// head and tail are context (two lines each side), the rest is `-` and `+`.
fn gate_fix_diff(before: &str, after: &str) -> String {
    let old: Vec<&str> = before.split('\n').collect();
    let new: Vec<&str> = after.split('\n').collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut lines: Vec<String> = Vec::new();
    lines.extend(
        old[head.saturating_sub(2)..head]
            .iter()
            .map(|l| format!("   {l}")),
    );
    lines.extend(old[head..old.len() - tail].iter().map(|l| format!("- {l}")));
    lines.extend(new[head..new.len() - tail].iter().map(|l| format!("+ {l}")));
    lines.extend(
        old[old.len() - tail..]
            .iter()
            .take(2)
            .map(|l| format!("   {l}")),
    );
    lines.join("\n")
}

/// Native-only (#1990): backs up and rewrites `repeated.path` with its planned fix; the backup
/// directory on success, the message of the refusal otherwise.
fn apply_gate_fix(
    repeated: &GateRepeated,
    fix: &GateFix,
    top: &str,
    backup_root: Result<std::path::PathBuf, String>,
    td: Doctor,
) -> Result<String, String> {
    use navori_core::contain::{GitHooksDir, RepoRoot, Scope};
    hook_location(&repeated.path, Some(top))
        .map_err(|e| td.gate_unfixable_reason(e.as_str()).to_owned())?;
    let repo = RepoRoot::new(Path::new(top)).map_err(|e| e.to_string())?;
    let real = std::fs::canonicalize(&repeated.path).map_err(|e| e.to_string())?;
    let relative = navori_core::platform::paths::to_key(
        real.strip_prefix(repo.path())
            .map_err(|_| td.gate_unfixable_reason("outside-repo").to_owned())?,
    );
    let scope = if relative.starts_with(".git/") {
        Scope::GitHooks(GitHooksDir::new(&repo).map_err(|e| e.to_string())?)
    } else {
        Scope::Repo(repo)
    };
    let mut backups = BackupStore::new(backup_root, std::process::id());
    let (_, mut store_fs) = repo_and_store_fs(Path::new(top), &backups).map_err(|e| e.message)?;
    let handle = backups
        .create(
            &mut store_fs,
            Path::new(top),
            &[relative],
            &[],
            &local_now(),
        )
        .map_err(|e| e.message)?;
    replace_file_checked(&scope, &real, fix.after.as_bytes(), fix.before.as_bytes()).map_err(
        |e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                td.gate_fix_changed(&repeated.path)
            } else {
                e.to_string()
            }
        },
    )?;
    Ok(handle.path.to_string_lossy().into_owned())
}

/// Native-only (#1990, reverses 0075 decision 6): for each hook that repeats the gate and can be
/// rewritten, shows the line diff and rewrites it only on an explicit yes (default no), backing
/// it up first. Without a terminal it prints the diff to apply by hand, exits 1 and writes
/// nothing. A hook that cannot be rewritten stays as the report described it.
fn offer_gate_fixes(
    repeated: &[GateRepeated],
    top: Option<&str>,
    td: Doctor,
    interactive: bool,
    ask: &mut dyn Ask,
    backup_root: &dyn Fn() -> Result<std::path::PathBuf, String>,
    out: &mut Output,
) {
    let Some(top) = top else {
        return;
    };
    for hook in repeated {
        let Ok(fix) = &hook.fix else {
            continue;
        };
        let diff = gate_fix_diff(&fix.before, &fix.after);
        if !interactive {
            out.stdout.push_str(&format!(
                "{}\n{diff}\n\n{}\n",
                td.gate_fix_no_tty(&hook.path),
                td.gate_fix_note(hook.gate.as_str())
            ));
            out.code = 1;
            continue;
        }
        out.stdout.push_str(&format!(
            "{}\n{diff}\n\n{}\n",
            hook.path,
            td.gate_fix_note(hook.gate.as_str())
        ));
        prompt::flush(out);
        match prompt::decide(ask, &td.gate_fix_confirm(&hook.path)) {
            Decision::Go => {}
            Decision::Stop => continue,
            Decision::NoTerminal => {
                out.stderr
                    .push_str(&prompt::not_interactive_message("--fix"));
                out.stderr.push('\n');
                out.code = 1;
                return;
            }
            Decision::Failed(error) => {
                out.stderr.push_str(&prompt::failed_message(&error));
                out.code = 1;
                return;
            }
        }
        match apply_gate_fix(hook, fix, top, backup_root(), td) {
            Ok(backup) => out.stdout.push_str(&format!(
                "{}\n",
                td.gate_fix_done(&hook.path, &backup, hook.path.contains("/.husky/"))
            )),
            Err(message) => {
                out.stderr.push_str(&format!("{message}\n"));
                out.code = 1;
            }
        }
    }
}

/// `doctor --fix`: the hooks of this repo that repeat the gate, offered one by one.
fn run_gate_fixes(cwd: &str, process_cwd: &Path, out: &mut Output) {
    let Some(Some(config)) = read_config(cwd) else {
        return;
    };
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let Ok(facts) = Facts::gather(cwd, &config, process_cwd, &env) else {
        return;
    };
    let Some(hooks) = &facts.verdict.native_hooks else {
        return;
    };
    let Ok(repeated) = scan_gate_repeated(&config, &hooks.detection) else {
        return;
    };
    let interactive = ensure_interactive(
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    )
    .is_ok();
    offer_gate_fixes(
        &repeated,
        hooks.detection.top.as_deref(),
        Doctor(facts.lang),
        interactive,
        &mut Terminal,
        &backup_root,
        out,
    );
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;

    // Divergence: master-v1-registry-doctor-note
    #[test]
    fn the_v1_master_stage_note_points_to_migrate_in_both_languages() {
        assert!(master_migrate_note(Lang::Es).contains("navori master migrate"));
        assert!(master_migrate_note(Lang::En).contains("navori master migrate"));
    }

    fn drift(kind: DriftKind) -> DriftReport {
        DriftReport {
            file_path: "CLAUDE.md".to_owned(),
            marker_id: "idioma-rol".to_owned(),
            source: "@navori/core".to_owned(),
            kind,
            from_version: Some("2.0.0".to_owned()),
            to_version: Some("1.0.0".to_owned()),
            expected_hash: Some("aaaa".to_owned()),
            actual_hash: Some("bbbb".to_owned()),
        }
    }

    // Covers: R73
    #[test]
    fn drift_rows_follow_the_ts_shapes_in_both_languages() {
        let es = Doctor(Lang::Es);
        let en = Doctor(Lang::En);
        assert_eq!(
            drift_row(&drift(DriftKind::Content), es, "\u{21e1}"),
            "  ! CLAUDE.md:idioma-rol  hash aaaa \u{2260} bbbb  (@navori/core, content edited)"
        );
        assert_eq!(
            drift_row(&drift(DriftKind::Downgrade), en, "\u{21e1}"),
            "  \u{21e1} CLAUDE.md:idioma-rol  2.0.0 \u{2192} 1.0.0  (@navori/core, disk ahead)"
        );
        assert!(drift_row(&drift(DriftKind::Harness), es, "\u{21e1}").ends_with("adelantado)"));
    }

    // Covers: R73
    #[test]
    fn user_derived_note_text_must_be_measurable() {
        assert_eq!(measurable("plain"), Some("plain"));
        assert_eq!(measurable("A\u{f1}o-caf\u{e9}"), Some("A\u{f1}o-caf\u{e9}"));
        assert_eq!(measurable("\u{1f680}"), None);
        assert_eq!(measurable("\u{4e2d}"), None);
        assert_eq!(measurable("e\u{301}"), None);
        assert_eq!(measurable_opt(Some("\u{4e2d}")), None);
        assert_eq!(measurable_opt(None), Some(None));
    }

    // Covers: R73
    #[test]
    fn a_non_ascii_value_pads_by_columns_not_bytes() {
        let mut clack = crate::clack::Clack {
            out: crate::native_io::Output::default(),
        };
        let value = "Ni\u{f1}o-caf\u{e9}";
        assert!(value.len() > value.chars().count());
        assert!(
            clack
                .note(&format!("  {value}\n  plain-ascii"), "t")
                .is_some()
        );
        let rows: Vec<usize> = clack
            .out
            .stdout
            .lines()
            .filter(|l| {
                l.chars().count() > 1 && l.starts_with('\u{2502}') && l.ends_with('\u{2502}')
            })
            .map(|l| l.chars().count())
            .collect();
        assert!(
            rows.len() >= 2 && rows.windows(2).all(|w| w[0] == w[1]),
            "{rows:?}"
        );
    }

    // Covers: R73
    #[test]
    fn the_pi_note_rows_follow_the_ts_in_both_languages() {
        let pi = PiHealth {
            version_unverified: Some("0.9.0".to_owned()),
            powershell_default: true,
            foreign_extensions: vec![".pi/extensions/a.ts".to_owned(), "npm:b".to_owned()],
            pi_map_migration: true,
        };
        let en = pi_rows(&pi, Doctor(Lang::En), "\u{21e1}").unwrap_or_default();
        assert_eq!(en.len(), 4);
        assert_eq!(
            en[0],
            "  \u{21e1} pi 0.9.0 is not verified (needs a stable 1.4.0 or later): the extension blocks bash, edit, write and powershell \u{2014} run 'pi --version' and upgrade Pi"
        );
        assert!(en[1].starts_with("  \u{21e1} Pi defaultTools includes powershell:"));
        assert_eq!(
            en[2],
            "  \u{21e1} Pi project extensions that are not Navori's (.pi/extensions/a.ts, npm:b): they can mutate a tool call after Navori's guards \u{2014} review or remove them"
        );
        assert!(en[3].ends_with("or {} to keep inheriting and silence this warning"));
        let es = pi_rows(&pi, Doctor(Lang::Es), "\u{21e1}").unwrap_or_default();
        assert!(es[0].contains("pi 0.9.0 no est\u{e1} verificado (se requiere una versi\u{f3}n estable 1.4.0 o posterior)"));
        assert!(es[2].contains(
            "extensiones de proyecto de Pi ajenas a Navori (.pi/extensions/a.ts, npm:b)"
        ));
        // Nothing to report: no rows, so no note.
        let clean = PiHealth {
            version_unverified: None,
            powershell_default: false,
            foreign_extensions: Vec::new(),
            pi_map_migration: false,
        };
        assert_eq!(
            pi_rows(&clean, Doctor(Lang::En), "\u{21e1}"),
            Some(Vec::new())
        );
        // Narrow non-ASCII text is carried; text clack cannot measure delegates.
        let accented = PiHealth {
            foreign_extensions: vec!["npm:\u{f1}".to_owned()],
            ..clean.clone()
        };
        assert!(pi_rows(&accented, Doctor(Lang::En), "\u{21e1}").is_some());
        let wide = PiHealth {
            foreign_extensions: vec!["npm:\u{1f680}".to_owned()],
            ..clean
        };
        assert_eq!(pi_rows(&wide, Doctor(Lang::En), "\u{21e1}"), None);
    }

    // Covers: R73
    #[test]
    fn the_codex_note_rows_follow_the_ts_order_and_the_untrusted_project_preempts_the_count() {
        use navori_core::diagnose::codex_health::{StaleCodexModel, VersionFinding, WorktreeHook};
        use navori_core::render::codex_trust::{CodexTrustState, HookTrust};
        let hook = |status| HookTrust {
            script: "guard".to_owned(),
            event: "PreToolUse".to_owned(),
            matcher: None,
            key: "k".to_owned(),
            expected_hash: "h".to_owned(),
            status,
        };
        let mut health = CodexHealth {
            config_malformed: true,
            hooks_not_executable: vec![".codex/hooks/a.sh".to_owned()],
            version_warning: Some(VersionFinding {
                found: "0.100.0".to_owned(),
                against: "0.162.1".to_owned(),
            }),
            version_unverified: Some(VersionFinding {
                found: "1.0.0".to_owned(),
                against: "0.160.0".to_owned(),
            }),
            trust: CodexTrustState {
                project_trusted: false,
                hooks: vec![hook(TrustStatus::Untrusted), hook(TrustStatus::Trusted)],
            },
            trust_read_error: None,
            worktree_scan_error: None,
            worktree_hooks_unapproved: vec![WorktreeHook {
                hook: "guard".to_owned(),
                path: "/w/other".to_owned(),
            }],
            guard_not_versioned: vec![
                ".codex/hooks/a.sh".to_owned(),
                ".codex/hooks/b.sh".to_owned(),
            ],
            stale_models: vec![StaleCodexModel {
                agent: "implementer".to_owned(),
                rendered: "gpt-6-luna".to_owned(),
                current: "gpt-6.1-luna".to_owned(),
            }],
        };
        let (fail, update) = ("\u{2717}", "\u{21e1}");
        let en = codex_rows(&health, Doctor(Lang::En), fail, update).unwrap_or_default();
        assert_eq!(en.len(), 8);
        assert!(en[0].starts_with("  \u{2717} .codex/config.toml: unbalanced managed block"));
        assert!(en[1].starts_with("  \u{21e1} .codex/hooks/a.sh missing executable bit"));
        assert_eq!(en[2], "  \u{21e1} codex 0.100.0 < 0.162.1 required");
        assert!(en[3].contains("codex 1.0.0 > 0.160.0 (last verified version)"));
        assert!(en[4].contains("hook 'guard' unapproved in worktree /w/other"));
        // An untrusted project is the error; the unapproved count is not shown beside it.
        assert!(en[5].starts_with("  \u{2717} This project isn't trusted for Codex"));
        assert!(en[6].contains(".codex/hooks/a.sh, .codex/hooks/b.sh not versioned in git"));
        assert!(en[7].contains("agent 'implementer' renders model gpt-6-luna"));
        // Trusted project: the unapproved hooks are counted; an unreadable trust state wins.
        health.trust.project_trusted = true;
        let counted = codex_rows(&health, Doctor(Lang::Es), fail, update).unwrap_or_default();
        assert_eq!(
            counted[5],
            "  \u{21e1} 1 hook(s) de Codex sin aprobar \u{2014} corre 'navori codex trust'"
        );
        health.trust_read_error = Some("CODEX_HOME must be an absolute path (got 'x').".to_owned());
        assert_eq!(codex_rows(&health, Doctor(Lang::En), fail, update), None);
        // A failed worktree scan prints a row the text port lacks: the TS answers.
        health.trust_read_error = None;
        health.worktree_scan_error = Some("Command failed: git worktree list".to_owned());
        assert_eq!(codex_rows(&health, Doctor(Lang::En), fail, update), None);
        health.worktree_scan_error = None;
        // Narrow non-ASCII text is carried; text clack cannot measure delegates.
        health.worktree_hooks_unapproved[0].path = "/w/\u{f1}".to_owned();
        assert!(codex_rows(&health, Doctor(Lang::En), fail, update).is_some());
        health.worktree_hooks_unapproved[0].path = "/w/\u{1f680}".to_owned();
        assert_eq!(codex_rows(&health, Doctor(Lang::En), fail, update), None);
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn the_hooks_section_prints_only_when_they_would_not_run_natively() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("navori-doctor-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stub = |bin: &str, names: &[&str]| -> OsString {
            let bin = dir.join(bin);
            std::fs::create_dir_all(&bin).ok();
            for name in names {
                let path = bin.join(name);
                std::fs::write(&path, "#!/bin/sh\n").ok();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).ok();
            }
            bin.into_os_string()
        };
        let env = |path: &OsString, hook_impl: Option<&str>| {
            let mut env = vec![(OsString::from("PATH"), path.clone())];
            if let Some(value) = hook_impl {
                env.push((OsString::from("NAVORI_HOOK_IMPL"), OsString::from(value)));
            }
            env
        };
        let both = stub("both", &["navori-rust", "jq"]);
        let no_jq = stub("no-jq", &["navori-rust"]);
        let nothing = stub("nothing", &[]);
        let en = Doctor(Lang::En);

        // Healthy: nothing, including under the automatic and forced-native modes.
        assert!(hooks_in_shell(&env(&both, None), &dir).is_none());
        assert!(hooks_in_shell(&env(&both, Some("rust")), &dir).is_none());
        assert!(hooks_in_shell(&env(&both, Some("auto")), &dir).is_none());

        // Forced shell: names the cause and the compiled hooks.
        let forced = hooks_in_shell(&env(&both, Some("shell")), &dir);
        let messages = forced.as_ref().map(|h| h.messages(en)).unwrap_or_default();
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("(NAVORI_HOOK_IMPL=shell forces the shell)"));
        assert!(messages[0].contains("guard-destructive"), "{}", messages[0]);

        // Forced shell and no jq: both warnings.
        let messages = hooks_in_shell(&env(&no_jq, Some("shell")), &dir)
            .map(|h| h.messages(en))
            .unwrap_or_default();
        assert_eq!(messages.len(), 2);
        // Missing jq alone: only the jq warning, no list of hooks.
        let jq_only = hooks_in_shell(&env(&no_jq, None), &dir);
        assert!(jq_only.as_ref().is_some_and(|h| h.no_jq && !h.no_binary));
        let messages = jq_only.map(|h| h.messages(en)).unwrap_or_default();
        assert_eq!(messages, [en.hooks_no_jq().to_owned()]);

        // Neither on PATH: both warnings, the binary one lists the hooks.
        let messages = hooks_in_shell(&env(&nothing, None), &dir)
            .map(|h| h.messages(Doctor(Lang::Es)))
            .unwrap_or_default();
        assert_eq!(messages.len(), 2);
        assert!(messages[0].contains("('navori-rust' no est\u{e1} en el PATH)"));
        assert!(messages[1].starts_with("'jq' no est\u{e1} en el PATH"));
        std::fs::remove_dir_all(&dir).ok();
    }

    // Covers: R73
    #[test]
    fn argv_shapes_citty_could_read_differently_delegate() {
        let args = |list: &[&str]| -> Vec<OsString> { list.iter().map(OsString::from).collect() };
        assert!(run_args(&args(&["doctor", "--json", "extra"])).is_err());
        assert!(run_args(&args(&["doctor", "extra"])).is_err());
        assert!(run_args(&args(&["doctor", "--", "x"])).is_err());
        assert!(run_args(&args(&["doctor", "--cwd"])).is_err());
    }

    fn machine() -> Machine {
        Machine {
            missing_tools: Vec::new(),
            pinned_drift: Vec::new(),
            advisories: Vec::new(),
            updates: ToolUpdates::default(),
            capability_gaps: Vec::new(),
            mcp: Vec::new(),
            optional_tools: Vec::new(),
            tgrep_stale: None,
            codegraph_drift: None,
            audit_root: None,
            gate: Vec::new(),
            gate_repeated: Vec::new(),
            heavy_fast: Vec::new(),
            obsolete_publisher_keys: Vec::new(),
            master_migrate: false,
            critical_coverage: None,
            empty_sections: Vec::new(),
            triggerless: Vec::new(),
            interpolation: Vec::new(),
            disk: Vec::new(),
            progress_size: None,
            global_claude_md: None,
            render_pending: None,
            codegraph_wiring: None,
            nested_worktrees: None,
            monorepo: None,
            workspace_link: None,
            dead_repos: Vec::new(),
            probe_extension: None,
            permission_rules: Vec::new(),
        }
    }

    #[test]
    fn a_clash_and_a_broad_rule_are_readiness_warnings() {
        let data = navori_core::js_json::parse(
            r#"{"permissions":{"allow":["Bash(gh pr merge *)","Bash(cd *)"]}}"#,
        )
        .unwrap_or(JsValue::Null);
        let mut m = machine();
        m.permission_rules = permission_rule_lines(&data, Lang::En);
        let notes = readiness_logs(&m, Doctor(Lang::En));
        assert_eq!(notes.len(), 2);
        assert!(notes[0].1.starts_with("render refuses: permissions.allow"));
        assert!(notes[0].1.contains("navori merge"));
        assert!(notes[1].1.contains("Bash(cd *)") && notes[1].1.contains("broad"));
        assert!(permission_rule_lines(&JsValue::Null, Lang::En).is_empty());
    }

    // Covers: R73
    #[test]
    fn a_pending_v1_stage_adds_one_migrate_note_in_both_languages() {
        let mut m = machine();
        assert!(readiness_logs(&m, Doctor(Lang::En)).is_empty());
        m.master_migrate = true;
        for (lang, said) in [(Lang::En, "has no PLAN.md"), (Lang::Es, "sin PLAN.md")] {
            let notes = readiness_logs(&m, Doctor(lang));
            assert_eq!(notes.len(), 1);
            assert!(
                notes[0].1.contains("navori master migrate") && notes[0].1.contains(said),
                "{}",
                notes[0].1
            );
        }
    }

    // Covers: R73
    #[test]
    fn human_bytes_rounds_like_the_ts() {
        let gib = 1024_f64.powi(3);
        assert_eq!(human_bytes(1.5 * gib), "1.5 GB");
        assert_eq!(human_bytes(12.4 * gib), "12 GB");
        assert_eq!(human_bytes(3.04 * gib), "3 GB");
        assert_eq!(human_bytes(512.0 * 1024.0 * 1024.0), "512 MB");
        assert_eq!(human_bytes(100.0), "1 MB");
    }

    // Covers: R73
    #[test]
    fn the_audit_root_repair_command_quotes_the_root() {
        assert_eq!(
            audit_root_repair_command("/a b/it's"),
            "find '/a b/it'\\''s' -type d -exec chmod 700 {} + && find '/a b/it'\\''s' -type f -exec chmod 600 {} +"
        );
    }

    #[test]
    fn probe_extension_row_only_when_set_in_both_languages() {
        let mut m = machine();
        assert!(
            host_logs(&m, Doctor(Lang::En))
                .unwrap_or_default()
                .is_empty()
        );
        m.probe_extension = Some("4000".to_owned());
        let en = host_logs(&m, Doctor(Lang::En)).unwrap_or_default();
        assert_eq!(en.len(), 1);
        assert!(matches!(en[0].0, Symbol::Warn));
        assert!(en[0].1.starts_with(
            "NAVORI_TEST_HOOK_PROBE_EXTRA_MS=4000 is set: it is a test-only variable"
        ));
        assert!(en[0].1.contains("should not be set in a real session"));
        let es = host_logs(&m, Doctor(Lang::Es)).unwrap_or_default();
        assert!(es[0].1.contains("solo de pruebas"));
        assert!(es[0].1.contains("no debe definirse en una sesión real"));
    }

    // Covers: R73
    #[test]
    fn disk_and_global_claude_md_rows_in_both_languages() {
        let mut m = machine();
        m.disk = vec![
            DiskUsageIssue {
                target: DiskUsageTarget::Backups,
                path: "/h/.navori/backups".into(),
                bytes: 1.5 * 1024_f64.powi(3),
                threshold_bytes: 1024_f64.powi(3),
            },
            DiskUsageIssue {
                target: DiskUsageTarget::Worktrees,
                path: "/r/.claude/worktrees".into(),
                bytes: 12.0 * 1024_f64.powi(3),
                threshold_bytes: 2.0 * 1024_f64.powi(3),
            },
        ];
        m.global_claude_md = Some(GlobalClaudeMdIssue {
            path: "~/.claude/CLAUDE.md".to_owned(),
            chars: 3000,
            threshold_chars: 2000,
        });
        let en = host_logs(&m, Doctor(Lang::En)).unwrap_or_default();
        assert_eq!(en.len(), 2);
        assert_eq!(
            en[0].1,
            "Disk usage over threshold (2) \u{2014} nothing bounds these directories automatically; clean them yourself:\n  \u{21e1} /h/.navori/backups  \u{2014} 1.5 GB in backups; run 'navori backup prune' to trim them\n  \u{21e1} /r/.claude/worktrees  \u{2014} 12 GB in agent worktrees; review 'git worktree list' and drop stale ones with 'git worktree remove <path>' (they may hold uncommitted work; navori never deletes them itself)"
        );
        assert_eq!(
            en[1].1,
            "Your global CLAUDE.md is too large \u{2014} it loads in every session and crowds out the repo's context:\n  \u{21e1} ~/.claude/CLAUDE.md  \u{2014} 3000 characters (cap 2000); move workspace-specific content to its Dominio and drop what the repo already declares (navori never edits this file)"
        );
        let es = host_logs(&m, Doctor(Lang::Es)).unwrap_or_default();
        assert!(
            es[0]
                .1
                .starts_with("Uso de disco por encima del umbral (2)")
        );
        assert!(
            es[0]
                .1
                .contains("\u{2014} 1.5 GB en backups; corre 'navori backup prune'")
        );
        assert!(es[1].1.contains("3000 caracteres (tope 2000)"));
    }

    // Covers: R73
    #[test]
    fn workspace_link_dead_repos_and_monorepo_rows() {
        let mut m = machine();
        m.workspace_link = Some(WorkspaceLinkIssue::UndeclaredPathMismatch {
            workspace: "acme".to_owned(),
            repo_name: "x".to_owned(),
            registered_path: "/old/x".to_owned(),
        });
        m.dead_repos = vec![WorkspaceDeadReposIssue {
            workspace: "acme".to_owned(),
            repos: vec![("ghost".to_owned(), "/gone".to_owned())],
        }];
        m.monorepo = Some(MonorepoDrift {
            disabled: false,
            added: vec!["apps/a".to_owned()],
            orphan: vec!["apps/b".to_owned()],
            empty_declared: true,
        });
        m.render_pending = Some(3);
        let en = host_logs(&m, Doctor(Lang::En)).unwrap_or_default();
        assert_eq!(
            en[0].1,
            "Render pending: 3 file(s) or block(s) would change (hooks or doctrine from an older navori version) \u{2014} run 'navori render --apply'"
        );
        assert_eq!(
            en[1].1,
            "Monorepo out of sync with disk (3):\n  \u{21e1} monorepo declared but workspaces[] empty \u{2014} run 'navori scan' to populate it\n  \u{21e1} apps/a  \u{2014} on disk, missing in config (run 'navori scan')\n  \u{21e1} apps/b  \u{2014} in config, missing on disk (remove it from config)"
        );
        assert!(en[2].1.starts_with("Repo 'x' is registered in workspace 'acme' with a path that is no longer this one (/old/x)"));
        assert_eq!(
            en[3].1,
            "Workspace 'acme': repos registered with a path that does not exist on disk:\n  - ghost: /gone\nRun 'navori workspace link' from each repo's new location to update it."
        );
        m.render_pending = Some(0);
        m.monorepo = None;
        assert_eq!(host_logs(&m, Doctor(Lang::Es)).unwrap_or_default().len(), 2);
    }

    // Covers: R73
    #[test]
    fn tool_rows_cover_every_branch_of_the_how() {
        let mut m = machine();
        m.missing_tools = vec![
            MissingExternalTool {
                plugin_id: "a".to_owned(),
                binary: "a".to_owned(),
                install: Some("brew install a".to_owned()),
                post_install: Some("a login".to_owned()),
                install_docs: None,
            },
            MissingExternalTool {
                plugin_id: "b".to_owned(),
                binary: "b".to_owned(),
                install: None,
                post_install: None,
                install_docs: Some("https://b.example".to_owned()),
            },
            MissingExternalTool {
                plugin_id: "c".to_owned(),
                binary: "c".to_owned(),
                install: None,
                post_install: None,
                install_docs: None,
            },
        ];
        m.pinned_drift = vec![PinnedVersionDrift {
            plugin_id: "p".to_owned(),
            binary: "p".to_owned(),
            installed_version: "1.0.0".to_owned(),
            pinned_version: "1.6.0".to_owned(),
            install: None,
        }];
        m.advisories = vec![VersionAdvisoryHit {
            plugin_id: "e".to_owned(),
            binary: "e".to_owned(),
            installed_version: "0.1.0".to_owned(),
            below: "0.2.0".to_owned(),
            reason_es: "razon".to_owned(),
            reason_en: "reason".to_owned(),
            reference: Some("https://ref".to_owned()),
        }];
        m.updates = ToolUpdates {
            updates: vec![navori_core::diagnose::doctor_machine::ToolUpdate {
                plugin_id: "u".to_owned(),
                binary: "u".to_owned(),
                installed_version: "1.0.0".to_owned(),
                latest_version: "2.0.0".to_owned(),
            }],
            unparseable: vec![navori_core::diagnose::doctor_machine::UnparseableRelease {
                plugin_id: "v".to_owned(),
                source: "github".to_owned(),
                id: "o/v".to_owned(),
            }],
        };
        m.capability_gaps = vec![ExternalToolCapabilityGap {
            plugin_id: "g".to_owned(),
            binary: "g".to_owned(),
            missing: vec!["x".to_owned(), "y".to_owned()],
            min_version: "3.0".to_owned(),
            install: Some("upgrade g".to_owned()),
        }];
        let en = tool_logs(&m, Doctor(Lang::En), Lang::En).unwrap_or_default();
        assert_eq!(en.len(), 6);
        assert!(en[0].1.ends_with("\n  \u{21e1} a  \u{2014} missing 'a' in PATH; brew install a && a login\n  \u{21e1} b  \u{2014} missing 'b' in PATH; install it following https://b.example\n  \u{21e1} c  \u{2014} missing 'c' in PATH; install the tool and restart Claude Code"));
        assert!(en[1].1.ends_with("\n  \u{21e1} p  \u{2014} installed 1.0.0, manifest pins 1.6.0; install the tool and restart Claude Code"));
        assert!(en[2].1.ends_with(
            "\n  \u{21e1} e  \u{2014} installed 0.1.0 < 0.2.0: reason\n      https://ref"
        ));
        assert!(
            en[3]
                .1
                .ends_with("\n  \u{21e1} u  \u{2014} installed 1.0.0, available 2.0.0")
        );
        assert!(
            en[4]
                .1
                .ends_with("\n  \u{21e1} v  \u{2014} source github:o/v")
        );
        assert!(en[5].1.ends_with(
            "\n  \u{21e1} g  \u{2014} 'g' doesn't support x, y (needs >= 3.0); upgrade g"
        ));
        let es = tool_logs(&m, Doctor(Lang::Es), Lang::Es).unwrap_or_default();
        assert!(
            es[2]
                .1
                .ends_with("\u{2014} instalado 0.1.0 < 0.2.0: razon\n      https://ref")
        );
    }

    // Covers: R73
    #[test]
    fn interpolation_rows_cap_at_ten_with_unresolved_first() {
        let mut m = machine();
        let artifact = |line: usize, reason: ArtifactReason| InterpolationArtifact {
            path: "CLAUDE.md".to_owned(),
            line,
            token: "{{x}}".to_owned(),
            reason,
        };
        m.interpolation = (1..=11)
            .map(|n| artifact(n, ArtifactReason::UnconfiguredGate))
            .collect();
        m.interpolation
            .push(artifact(99, ArtifactReason::UnresolvedPlaceholder));
        let out = readiness_logs(&m, Doctor(Lang::En));
        assert_eq!(out.len(), 1);
        let rows: Vec<&str> = out[0].1.lines().collect();
        // Header, ten rows and the "more" line.
        assert_eq!(rows.len(), 12);
        assert!(
            rows[1].starts_with("  \u{21e1} CLAUDE.md:99  \u{2014} '{{x}}' published in the prose")
        );
        assert!(rows[2].starts_with("  \u{21e1} CLAUDE.md:1  "));
        assert_eq!(rows[11], "  \u{2026} and 2 more");
    }

    // Covers: R73
    #[test]
    fn the_js_launcher_note_names_the_allow_scripts_fix_and_the_platform_package() {
        let package = "navori-linux-x64";
        for (lang, prefix, hooks) in [
            (
                Lang::En,
                "'navori', 'navori-rust' on PATH is the package's Node launcher",
                "the hooks look up 'navori-rust'",
            ),
            (
                Lang::Es,
                "'navori', 'navori-rust' en el PATH es el lanzador de Node del paquete",
                "los hooks buscan 'navori-rust'",
            ),
        ] {
            let note = Doctor(lang).js_launcher_on_path("navori', 'navori-rust", package);
            assert!(note.starts_with(prefix), "{note}");
            assert!(note.contains(hooks), "{note}");
            for fix in [
                "npm config set allow-scripts=navori --location=user",
                "npm i -g navori --allow-scripts=navori",
                "navori self-link",
                package,
            ] {
                assert!(note.contains(fix), "{fix}: {note}");
            }
            // the old, wrong advice and the old package name are gone
            assert!(!note.contains("npm rebuild"), "{note}");
            assert!(!note.contains("@navori/"), "{note}");
        }
        // pnpm's fix names the bins the hooks look up, never a bare "put it on PATH".
        assert!(Doctor(Lang::En).js_launcher_on_path("navori-rust", package).contains(
            "create a symlink on PATH for each name ('navori-rust') to the 'navori-linux-x64' binary (its 'bin/navori')"
        ));
        assert!(Doctor(Lang::Es).js_launcher_on_path("navori-rust", package).contains(
            "crea en el PATH un enlace simbólico por cada nombre ('navori-rust') hacia el binario de 'navori-linux-x64'"
        ));
    }

    #[test]
    fn the_js_launcher_note_offers_no_fix_on_windows() {
        let bins = ["navori", "navori-rust"];
        for (lang, expected, no_fix) in [
            (
                Lang::En,
                "this is expected on Windows",
                "there is nothing to fix",
            ),
            (
                Lang::Es,
                "en Windows es lo esperado",
                "no hay nada que corregir",
            ),
        ] {
            let (symbol, note) = js_launcher_note(Doctor(lang), &bins, "windows");
            assert!(matches!(symbol, Symbol::Info));
            assert!(note.starts_with("'navori', 'navori-rust' "), "{note}");
            assert!(note.contains(expected), "{note}");
            assert!(note.contains(no_fix), "{note}");
            for ineffective in ["allow-scripts", "self-link", "trustedDependencies", "pnpm"] {
                assert!(!note.contains(ineffective), "{ineffective}: {note}");
            }
            // Every other platform keeps the warning with its fixes.
            let (symbol, note) = js_launcher_note(Doctor(lang), &bins, "linux");
            assert!(matches!(symbol, Symbol::Warn));
            assert!(note.contains("navori self-link"), "{note}");
        }
    }

    // Covers: R73
    #[test]
    fn closing_note_texts_interpolate_like_the_ts_catalog() {
        let en = Doctor(Lang::En);
        let es = Doctor(Lang::Es);
        assert_eq!(
            en.global_cli_stale("0.1.0", "0.2.0"),
            "the global 'navori' on PATH is 0.1.0, older than this CLI (0.2.0) and the rendered hooks run it: they would silently run old logic \u{2014} update with 'npm i -g navori@0.2.0'"
        );
        assert_eq!(
            es.workspace_drift_sibling_row("branchBase", "main", "dev", 2, 3),
            "branchBase: main (2/3 repos usan dev)"
        );
        assert_eq!(
            en.workspace_drift_title("acme", 0),
            "Drift from workspace 'acme':"
        );
        assert_eq!(
            es.workspace_drift_title("acme", 2),
            "Drift respecto al workspace 'acme' (2 repos hermanos):"
        );
        assert_eq!(
            en.stale_harness_row("pkg/.claude", 3, Some("0.9.0")),
            "pkg/.claude \u{2014} 3 file(s), frozen at 0.9.0"
        );
        assert_eq!(
            es.stale_harness_row("pkg/.claude", 1, None),
            "pkg/.claude \u{2014} 1 archivo(s)"
        );
        assert!(
            en.git_hygiene_specs_ignored("specs")
                .ends_with("(\"sdd\": { \"enabled\": false })")
        );
    }

    // Covers: R73
    #[test]
    fn part_two_closing_notes_follow_the_ts_catalog() {
        let en = Doctor(Lang::En);
        let es = Doctor(Lang::Es);
        assert_eq!(
            es.flat_skills_row(".claude/skills/a.md", ".claude/skills/a/SKILL.md"),
            ".claude/skills/a.md \u{2014} mu\u{e9}vela a .claude/skills/a/SKILL.md"
        );
        assert_eq!(
            en.foreign_skill_index_row(".atl/skill-registry.md", 4, "gentle-ai"),
            ".atl/skill-registry.md indexes 4 skills and not one of those paths exists here \u{2014} written by gentle-ai"
        );
        assert_eq!(
            es.foreign_skill_index_frozen("2026-01-01"),
            "congelado el 2026-01-01"
        );
        assert!(
            en.permission_mode_unsupported("dontAsk", "s.json", "Edit, Write")
                .starts_with("'s.json' sets defaultMode 'dontAsk', and that mode auto-denies")
        );
        assert_eq!(
            es.foreign_harness_conflict("el agente", "x", "a", "b"),
            "el agente 'x': gana 'a' y 'b' queda inerte"
        );
        assert_eq!(
            en.foreign_harness_stale_ack("k"),
            "'k' is in project.foreignHarness.acknowledged but matches no conflict any more \u{2014} remove it"
        );
        assert_eq!(
            en.global_layer_step_settings("/h/s.json", "hook.sh", Some("/h/g.json")),
            "  2. in /h/s.json, remove the SessionStart entries pointing to hook.sh and the rules listed in ownedPermissions of /h/g.json (before deleting the manifest)"
        );
        assert_eq!(
            es.global_layer_step_settings("/h/s.json", "hook.sh", None),
            "  2. en /h/s.json, quita las entradas SessionStart que apuntan a hook.sh (antes de borrar el manifiesto)"
        );
        assert_eq!(es.global_layer_step_files(&["a", "b"]), "  3. borra a y b");
        assert_eq!(en.global_layer_step_manifest("m"), "  4. delete m");
        assert_eq!(
            en.global_layer_leftovers(&["  - plugin: /p".to_owned()]),
            "leftovers of navori's retired global layer remain. Steps to clean them up, in this order:\n  - plugin: /p"
        );
    }
    /// A repo dir with an executable husky-like `pre-push` repeating the gate, and its finding.
    #[cfg(unix)]
    fn repeating_hook(name: &str) -> (std::path::PathBuf, GateRepeated) {
        use navori_core::diagnose::native_hooks::{RepeatedGate, plan_gate_reuse};
        use std::os::unix::fs::PermissionsExt as _;
        let dir =
            std::env::temp_dir().join(format!("navori-doctor-fix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".husky")).expect("dir");
        let path = dir.join(".husky/pre-push");
        let before = "#!/bin/sh\npnpm lint\npnpm test\npnpm cypress run\n";
        std::fs::write(&path, before).expect("hook");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let after = plan_gate_reuse(
            before.as_bytes(),
            "pnpm lint && pnpm test",
            RepeatedGate::Fast,
        )
        .expect("fixable");
        let found = GateRepeated {
            event: NativeHookEvent::PrePush,
            path: path.to_string_lossy().into_owned(),
            gate: RepeatedGate::Fast,
            fix: Ok(GateFix {
                before: before.to_owned(),
                after,
            }),
        };
        (dir, found)
    }

    #[cfg(unix)]
    fn offer(
        dir: &Path,
        found: &GateRepeated,
        interactive: bool,
        answers: Vec<Result<crate::prompt::Answer<bool>, ()>>,
    ) -> (Output, crate::prompt::Scripted) {
        let mut ask = crate::prompt::Scripted::new(answers);
        let mut out = Output::default();
        let backups = dir.with_extension("backups");
        let top = dir.to_string_lossy().into_owned();
        offer_gate_fixes(
            std::slice::from_ref(found),
            Some(&top),
            Doctor(Lang::En),
            interactive,
            &mut ask,
            &|| Ok(backups.clone()),
            &mut out,
        );
        (out, ask)
    }

    // Covers: R4
    // Divergence: doctor-fix-own-hook-cli
    #[cfg(unix)]
    #[test]
    fn a_no_leaves_the_hook_and_a_yes_rewrites_it_with_mode_and_backup() {
        use crate::prompt::Answer;
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, found) = repeating_hook("flow");
        let path = dir.join(".husky/pre-push");
        let original = std::fs::read(&path).expect("read");
        let (out, ask) = offer(&dir, &found, true, vec![Ok(Answer::Picked(false))]);
        assert_eq!(std::fs::read(&path).expect("read"), original, "no writes");
        assert_eq!(out.code, 0);
        assert_eq!(ask.confirm_defaults, [false], "default is no");
        let (out, _) = offer(&dir, &found, true, vec![Ok(Answer::Picked(true))]);
        assert_eq!(out.code, 0, "{}", out.stderr);
        let written = std::fs::read_to_string(&path).expect("read");
        assert!(written.contains("navori gate fast"));
        assert!(written.ends_with("pnpm cypress run\n"));
        assert_eq!(
            std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777,
            0o755
        );
        assert!(out.stdout.contains("commit it"), "{}", out.stdout);
        let backups = dir.with_extension("backups");
        let saved: Vec<_> = std::fs::read_dir(&backups)
            .expect("backups")
            .flatten()
            .collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            std::fs::read(saved[0].path().join(".husky/pre-push")).expect("backup"),
            original
        );
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn without_a_terminal_it_prints_the_diff_exits_1_and_writes_nothing() {
        let (dir, found) = repeating_hook("notty");
        let path = dir.join(".husky/pre-push");
        let original = std::fs::read(&path).expect("read");
        let (out, ask) = offer(&dir, &found, false, Vec::new());
        assert_eq!(out.code, 1);
        assert!(ask.asked.is_empty(), "nothing is asked");
        assert!(
            out.stdout.contains("apply this change by hand"),
            "{}",
            out.stdout
        );
        assert!(
            out.stdout.contains("+ # navori:gate-reuse end"),
            "{}",
            out.stdout
        );
        assert_eq!(std::fs::read(&path).expect("read"), original);
        assert!(!dir.with_extension("backups").exists());
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn a_hook_edited_after_the_diff_is_never_overwritten() {
        use crate::prompt::Answer;
        let (dir, found) = repeating_hook("race");
        let path = dir.join(".husky/pre-push");
        std::fs::write(&path, "#!/bin/sh\necho edited\n").expect("edit");
        let (out, _) = offer(&dir, &found, true, vec![Ok(Answer::Picked(true))]);
        assert_eq!(out.code, 1);
        assert!(
            out.stderr.contains("changed after the diff"),
            "{}",
            out.stderr
        );
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "#!/bin/sh\necho edited\n"
        );
    }

    // Covers: R4
    #[cfg(unix)]
    #[test]
    fn a_symlinked_hook_is_refused() {
        use crate::prompt::Answer;
        let (dir, mut found) = repeating_hook("link");
        let link = dir.join(".husky/link");
        std::os::unix::fs::symlink(dir.join(".husky/pre-push"), &link).expect("link");
        found.path = link.to_string_lossy().into_owned();
        let (out, _) = offer(&dir, &found, true, vec![Ok(Answer::Picked(true))]);
        assert_eq!(out.code, 1);
        assert!(out.stderr.contains("symbolic link"), "{}", out.stderr);
    }

    #[test]
    fn the_diff_shows_the_replaced_span_with_context() {
        assert_eq!(
            gate_fix_diff("a\nb\nc\nd", "a\nX\nY\nd"),
            "   a\n- b\n- c\n+ X\n+ Y\n   d"
        );
    }
}
