//! The `navori doctor --json` report: [`Facts`] as the `JSON.stringify(report, null, 2)` of
//! `commands/doctor.ts`, keys in the TS order (the 70 top-level keys of `report`), `undefined`
//! members left out, `null` where the TS holds `null`.
//!
//! The report is decided before the first byte: any key this version cannot produce yet makes the
//! whole run a [`Stop`] (never a partial document). `run` is not reachable from the CLI entry
//! until the manifest declares `--json` (the cutover is the last commit of the feature).

use std::ffi::OsString;
use std::path::Path;

use navori_core::config::{self, Config, Delegate};
use navori_core::diagnose::codex_health::{CodexHealth, VersionFinding};
use navori_core::diagnose::doctor_assets::{
    ArtifactReason, BlockKind, ContextDelivery, ControlState, DocBudgetFile, DocBudgetLever,
    DocBudgetReport, GateBlocker, IgnoreHealth, MissingTier,
};
use navori_core::diagnose::doctor_local::McpCoherenceIssue;
use navori_core::diagnose::doctor_machine::{DiskUsageTarget, WorkspaceLinkIssue};
use navori_core::diagnose::doctor_user_scope::GlobalLeftoverKind;
use navori_core::diagnose::engine_evidence::{EvidenceError, build_engine_evidence};
use navori_core::diagnose::engine_inventory::build_engine_inventory;
use navori_core::diagnose::health::{DriftKind, MarkerInfo};
use navori_core::diagnose::master_plan::{
    DesyncRepair, Diagnostic as MasterDiagnostic, GitignoreRepair, Scan as MasterScan,
    scan as scan_master_plan,
};
use navori_core::diagnose::model_profile_provenance::scan_model_profile_provenance;
use navori_core::diagnose::native_hooks::{
    FindingCode, FindingLevel, NativeHookState, NativeHooksDetection, NativeHooksReport,
};
use navori_core::diagnose::operational_tools::{
    CodegraphIndexState, EngramDiagnostic, Observation, OperationalTools, SearchDiagnostic,
};
use navori_core::diagnose::provenance_probes::{CliObservation, describe_entrypoint};
use navori_core::js_json::{self, JsObject, JsValue};

use super::facts::Facts;
use crate::cause::{Cause, CauseId, Refusal, Stop};
use crate::native_io::{Output, member, object, specs_dir};

/// An object under construction: members in insertion order, `undefined` ones skipped.
struct Obj(JsObject);

impl Obj {
    fn new() -> Self {
        Self(JsObject::new())
    }

    fn put(mut self, key: &str, value: JsValue) -> Self {
        self.0.insert(key, value);
        self
    }

    /// A member the TS leaves `undefined` (so `JSON.stringify` drops it) when `None`.
    fn put_some(self, key: &str, value: Option<JsValue>) -> Self {
        match value {
            Some(value) => self.put(key, value),
            None => self,
        }
    }

    fn done(self) -> JsValue {
        JsValue::Object(self.0)
    }
}

fn s(text: &str) -> JsValue {
    JsValue::string(text)
}

fn nullable(text: Option<&str>) -> JsValue {
    text.map_or(JsValue::Null, s)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts, lines and byte sizes are far below 2^53, as JS numbers"
)]
fn n(value: usize) -> JsValue {
    JsValue::Number(value as f64)
}

fn b(value: bool) -> JsValue {
    JsValue::Bool(value)
}

fn strs<T: AsRef<str>>(items: &[T]) -> JsValue {
    JsValue::Array(items.iter().map(|item| s(item.as_ref())).collect())
}

fn list<T>(items: &[T], each: impl Fn(&T) -> JsValue) -> JsValue {
    JsValue::Array(items.iter().map(each).collect())
}

fn opt<T>(value: Option<&T>, each: impl Fn(&T) -> JsValue) -> JsValue {
    value.map_or(JsValue::Null, each)
}

/// What `doctor --json` adds to the facts: keys whose scan is not part of [`Facts`].
pub(super) struct Pending {
    /// `modelProfileProvenance`.
    pub(super) model_profile_provenance: JsValue,
    /// `engineInventory`.
    pub(super) engine_inventory: JsValue,
    /// `provenance`.
    pub(super) provenance: JsValue,
    /// `engineEvidence`.
    pub(super) engine_evidence: JsValue,
    /// `masterPlan`.
    pub(super) master_plan: JsValue,
}

/// How the run ends once the report is built: the JSON text and the exit code
/// (`!verdict.ok` -> 2, `--strict` with drift or an incoherent `.mcp.json` -> 1).
pub(super) struct Finished {
    pub(super) stdout: String,
    pub(super) code: u8,
}

/// The keys of the report that are not a field of [`Facts`]. Any of them a version cannot produce
/// is a [`Stop`], never a partial document.
fn pending(
    facts: &Facts,
    config: &Config,
    cwd: &str,
    env: &[(OsString, OsString)],
) -> Result<Pending, Stop> {
    let invoked = std::env::current_exe().ok();
    let provenance = provenance(facts, cwd, invoked.as_deref());
    Ok(Pending {
        model_profile_provenance: model_profile_provenance(config, cwd, env)?,
        engine_inventory: engine_inventory(config, cwd)?,
        provenance,
        engine_evidence: engine_evidence(config, cwd, env)?,
        master_plan: master_plan(config, cwd)?,
    })
}

fn model_profile_provenance(
    config: &Config,
    cwd: &str,
    env: &[(OsString, OsString)],
) -> Result<JsValue, Stop> {
    scan_model_profile_provenance(Path::new(cwd), config, env)
        .cause(CauseId::DoctorModelProfileProvenance)
}

/// `masterPlan`: `scanMasterPlan` of a v1 registry. A deliveries stage that has a `parts.json` is
/// a [`Stop`]: its delivery checks are not ported.
fn master_plan(config: &Config, cwd: &str) -> Result<JsValue, Stop> {
    let specs = specs_dir(Some(config)).cause(CauseId::DoctorConfigShape)?;
    let enabled =
        member(member(Some(&config.data), "harness"), "masterPlan") == Some(&JsValue::Bool(true));
    match scan_master_plan(Path::new(cwd), &specs, enabled) {
        MasterScan::DeliveriesPartsUnmodeled => {
            Err(Stop::Unmodeled(CauseId::DoctorMasterDeliveries))
        }
        MasterScan::Report(issues) => Ok(JsValue::Array(
            issues.iter().map(master_plan_diagnostic).collect(),
        )),
    }
}

fn master_plan_diagnostic(issue: &MasterDiagnostic) -> JsValue {
    match issue {
        MasterDiagnostic::InvalidIndex { detail } => Obj::new()
            .put("kind", s("invalid-index"))
            .put("detail", s(detail))
            .done(),
        MasterDiagnostic::MissingRawGitignore { path, repair } => Obj::new()
            .put("kind", s("missing-raw-gitignore"))
            .put("path", s(path))
            .put(
                "repair",
                s(match repair {
                    GitignoreRepair::Init => "init",
                    GitignoreRepair::Checkout => "checkout",
                }),
            )
            .done(),
        MasterDiagnostic::FlagRegistryDesync { repair } => Obj::new()
            .put("kind", s("flag-registry-desync"))
            .put(
                "repair",
                s(match repair {
                    DesyncRepair::Close => "close",
                    DesyncRepair::Init => "init",
                }),
            )
            .done(),
        MasterDiagnostic::InvalidState { detail } => Obj::new()
            .put("kind", s("invalid-state"))
            .put("detail", s(detail))
            .done(),
        MasterDiagnostic::DeliveriesPending { detail } => Obj::new()
            .put("kind", s("deliveries-pending"))
            .put("detail", s(detail))
            .done(),
    }
}

fn engine_inventory(config: &Config, cwd: &str) -> Result<JsValue, Stop> {
    build_engine_inventory(config, Path::new(cwd)).cause(CauseId::DoctorEngineInventory)
}

fn engine_evidence(
    config: &Config,
    cwd: &str,
    env: &[(OsString, OsString)],
) -> Result<JsValue, Stop> {
    build_engine_evidence(config, Path::new(cwd), env).map_err(|error| match error {
        EvidenceError::Unmodeled => Stop::Unmodeled(CauseId::DoctorEngineEvidence),
        EvidenceError::CodexHomeRelative(message) => relative_codex_home(message),
    })
}

/// `doctorCommand.run` with `--json`, after the facts: the document and its exit code.
pub(super) fn run(
    facts: &Facts,
    config: &Config,
    cwd: &str,
    strict: bool,
    pending: Pending,
) -> Result<Finished, Stop> {
    refuse_relative_codex_home(facts.verdict.codex_health.as_ref())?;
    let report = report(facts, config, cwd, pending);
    let stdout = report.stringify(Some(2)).map(|text| text + "\n");
    let stdout = stdout.ok_or(Stop::Unmodeled(CauseId::DoctorConfigShape))?;
    let code = if !facts.verdict.ok {
        2
    } else {
        u8::from(strict && (!facts.drifts.is_empty() || !facts.mcp.is_empty()))
    };
    Ok(Finished { stdout, code })
}

/// A relative `CODEX_HOME` makes the TS doctor throw while it builds the engine evidence (it reads
/// the trust state unguarded there): a refusal that names the variable, exit 1.
pub(super) fn refuse_relative_codex_home(codex: Option<&CodexHealth>) -> Result<(), Stop> {
    match codex.and_then(|codex| codex.trust_read_error.as_ref()) {
        Some(message) => Err(relative_codex_home(message.clone())),
        None => Ok(()),
    }
}

/// A render dry run that stops on a codex repo whose `CODEX_HOME` is relative is the TS throwing
/// there: name the variable instead of the scan.
pub(super) fn refuse_relative_env(
    stop: Stop,
    config: &Config,
    env: &[(OsString, OsString)],
) -> Stop {
    let relative = env
        .iter()
        .rev()
        .find(|(key, _)| key == "CODEX_HOME")
        .and_then(|(_, value)| value.to_str())
        .filter(|value| !value.is_empty() && !value.starts_with('/'));
    let codex = matches!(member(Some(&config.data), "engines"), Some(JsValue::Array(items))
        if items.iter().any(|e| matches!(e, JsValue::String(s) if s.is("codex"))));
    match (&stop, relative) {
        (Stop::Unmodeled(CauseId::DoctorAssetScans), Some(value)) if codex => relative_codex_home(
            format!("CODEX_HOME must be an absolute path (got '{value}')."),
        ),
        _ => stop,
    }
}

/// The refusal of a `CODEX_HOME` the TS throws on.
fn relative_codex_home(message: String) -> Stop {
    Stop::Refused(Refusal {
        id: CauseId::CodexHomeRelative,
        message,
        advice: "Set CODEX_HOME to an absolute path, or unset it.".to_owned(),
        code: 1,
    })
}

/// The report object, the 70 keys of `doctorCommand.run`'s `report` in order.
#[allow(
    clippy::too_many_lines,
    reason = "one entry per key of the TS report, in its order"
)]
pub(super) fn report(facts: &Facts, config: &Config, cwd: &str, pending: Pending) -> JsValue {
    let verdict = &facts.verdict;
    let codegraph_enabled = member(
        member(member(Some(&config.data), "plugins"), "codegraph"),
        "enabled",
    ) == Some(&JsValue::Bool(true));
    Obj::new()
        .put("ok", b(verdict.ok))
        .put("configPath", s(&format!("{cwd}/navori.config.json")))
        .put("config", config.data.clone())
        .put("checks", checks(facts))
        .put("managedBlocks", list(&facts.markers, marker))
        .put(
            "missingPlugins",
            list(&verdict.missing_plugins, |p| {
                Obj::new()
                    .put("id", s(&p.id))
                    .put("reason", s(&p.reason))
                    .done()
            }),
        )
        .put("drifts", list(&facts.drifts, drift))
        .put("orderReport", opt(facts.order.as_ref(), order_report))
        .put(
            "corruptedSettings",
            list(&verdict.corrupted_settings, |c| {
                Obj::new()
                    .put("path", s(&c.path))
                    .put("error", s(&c.error))
                    .done()
            }),
        )
        .put(
            "missingInvariants",
            list(&verdict.missing_invariants, |m| {
                Obj::new()
                    .put("invariant", s(&m.invariant))
                    .put("source", s(&m.source))
                    .done()
            }),
        )
        .put(
            "malformedMarkers",
            list(&facts.malformed, |m| {
                Obj::new()
                    .put("filePath", s(&m.file_path))
                    .put("line", n(m.line))
                    .put("snippet", s(&m.snippet))
                    .put("reason", s(m.reason.as_str()))
                    .done()
            }),
        )
        .put(
            "duplicateMarkers",
            list(&verdict.duplicate_markers, |d| {
                Obj::new()
                    .put("filePath", s(&d.file_path))
                    .put("id", s(&d.id))
                    .put("count", n(d.count))
                    .done()
            }),
        )
        .put(
            "missingExternalTools",
            list(&facts.missing_tools, |t| {
                Obj::new()
                    .put("pluginId", s(&t.plugin_id))
                    .put("binary", s(&t.binary))
                    .put("install", nullable(t.install.as_deref()))
                    .put("postInstall", nullable(t.post_install.as_deref()))
                    .put("installDocs", nullable(t.install_docs.as_deref()))
                    .done()
            }),
        )
        .put(
            "pinnedVersionDrift",
            list(&facts.pinned_drift, |d| {
                Obj::new()
                    .put("pluginId", s(&d.plugin_id))
                    .put("binary", s(&d.binary))
                    .put("installedVersion", s(&d.installed_version))
                    .put("pinnedVersion", s(&d.pinned_version))
                    .put("install", nullable(d.install.as_deref()))
                    .done()
            }),
        )
        .put(
            "versionAdvisories",
            list(&facts.advisories, |a| {
                Obj::new()
                    .put("pluginId", s(&a.plugin_id))
                    .put("binary", s(&a.binary))
                    .put("installedVersion", s(&a.installed_version))
                    .put("below", s(&a.below))
                    .put(
                        "reason",
                        Obj::new()
                            .put("es", s(&a.reason_es))
                            .put("en", s(&a.reason_en))
                            .done(),
                    )
                    .put("ref", nullable(a.reference.as_deref()))
                    .done()
            }),
        )
        .put(
            "toolUpdates",
            list(&facts.updates.updates, |u| {
                Obj::new()
                    .put("pluginId", s(&u.plugin_id))
                    .put("binary", s(&u.binary))
                    .put("installedVersion", s(&u.installed_version))
                    .put("latestVersion", s(&u.latest_version))
                    .done()
            }),
        )
        .put(
            "toolReleaseUnparseable",
            list(&facts.updates.unparseable, |u| {
                Obj::new()
                    .put("pluginId", s(&u.plugin_id))
                    .put("source", s(&u.source))
                    .put("id", s(&u.id))
                    .done()
            }),
        )
        .put(
            "externalToolCapabilityGaps",
            list(&facts.capability_gaps, |g| {
                Obj::new()
                    .put("pluginId", s(&g.plugin_id))
                    .put("binary", s(&g.binary))
                    .put("missing", strs(&g.missing))
                    .put("minVersion", s(&g.min_version))
                    .put("install", nullable(g.install.as_deref()))
                    .done()
            }),
        )
        .put("availableExternalProviders", strs(&facts.available_providers))
        .put("mcpCoherenceIssues", list(&facts.mcp, mcp_issue))
        .put(
            "missingOptionalTools",
            list(&facts.optional_tools, |t| {
                Obj::new()
                    .put("id", s(t.id))
                    .put("binaries", strs(t.binaries))
                    .put("install", s(t.install))
                    .done()
            }),
        )
        // The OTel receiver is asked only of a repo that audits every session, which delegates.
        .put("otelReceiver", JsValue::Null)
        .put(
            "tgrepIndexFreshness",
            opt(
                facts
                    .operational
                    .tgrep
                    .as_ref()
                    .and_then(|t| t.stale_index.as_ref()),
                |f| {
                    Obj::new()
                        .put("age", s(&f.age))
                        .put("rootPath", s(&f.root_path))
                        .done()
                },
            ),
        )
        .put(
            "codegraphIndexDrift",
            opt(
                facts
                    .operational
                    .codegraph
                    .as_ref()
                    .and_then(|c| c.index_drift.as_ref()),
                |d| {
                    Obj::new()
                        .put("builtWithVersion", s(&d.built_with_version))
                        .put("currentVersion", s(&d.current_version))
                        .done()
                },
            ),
        )
        .put("operationalTools", operational_tools(&facts.operational))
        .put(
            "gateReadiness",
            list(&facts.gate, |g| {
                Obj::new()
                    .put("gate", s(g.gate))
                    .put("detail", s(&g.detail))
                    .put("reason", s(gate_blocker(g.reason)))
                    .done()
            }),
        )
        .put(
            "emptyUserSections",
            list(&facts.empty_sections, |e| id_path(&e.id, &e.path)),
        )
        .put(
            "triggerlessSkills",
            list(&facts.triggerless, |t| id_path(&t.id, &t.path)),
        )
        .put(
            "interpolationArtifacts",
            list(&facts.interpolation, |a| {
                Obj::new()
                    .put("path", s(&a.path))
                    .put("line", n(a.line))
                    .put("token", s(&a.token))
                    .put(
                        "reason",
                        s(match a.reason {
                            ArtifactReason::UnresolvedPlaceholder => "unresolved-placeholder",
                            ArtifactReason::UnconfiguredGate => "unconfigured-gate",
                        }),
                    )
                    .done()
            }),
        )
        .put(
            "missingModelProfile",
            list(&facts.model_profile, |m| {
                Obj::new()
                    .put("agent", s(m.agent))
                    .put("harnessKey", s(m.harness_key))
                    .put(
                        "missing",
                        JsValue::Array(
                            m.missing
                                .iter()
                                .map(|tier| {
                                    s(match tier {
                                        MissingTier::Model => "model",
                                        MissingTier::Effort => "effort",
                                    })
                                })
                                .collect(),
                        ),
                    )
                    .done()
            }),
        )
        .put("modelProfileProvenance", pending.model_profile_provenance)
        .put(
            "controlGaps",
            list(&facts.control_gaps, |g| {
                Obj::new()
                    .put("engine", s(&g.engine))
                    .put("control", s(g.control))
                    .put(
                        "state",
                        s(match g.state {
                            ControlState::Advisory => "advisory",
                            ControlState::Unsupported => "unsupported",
                        }),
                    )
                    .put("reason", s(g.reason))
                    .put("severity", s(if g.warn { "warn" } else { "info" }))
                    .done()
            }),
        )
        .put(
            "diskUsage",
            list(&facts.disk, |d| {
                Obj::new()
                    .put(
                        "target",
                        s(match d.target {
                            DiskUsageTarget::Backups => "backups",
                            DiskUsageTarget::Worktrees => "worktrees",
                        }),
                    )
                    .put("path", s(&d.path.to_string_lossy()))
                    .put("bytes", JsValue::Number(d.bytes))
                    .put("thresholdBytes", JsValue::Number(d.threshold_bytes))
                    .done()
            }),
        )
        .put(
            "progressSize",
            opt(facts.progress_size.as_ref(), |p| {
                Obj::new()
                    .put("path", s(p.path))
                    .put("bytes", n(p.bytes))
                    .put("thresholdBytes", n(p.threshold_bytes))
                    .done()
            }),
        )
        .put(
            "globalClaudeMd",
            opt(facts.global_claude_md.as_ref(), |g| {
                Obj::new()
                    .put("path", s(&g.path))
                    .put("chars", n(g.chars))
                    .put("thresholdChars", n(g.threshold_chars))
                    .done()
            }),
        )
        .put(
            "renderPending",
            facts.render_pending.map_or(JsValue::Null, n),
        )
        .put("masterPlan", pending.master_plan)
        .put(
            "codegraphWiring",
            opt(facts.codegraph_wiring.as_ref(), |w| {
                Obj::new()
                    .put("index", codegraph_index(&w.index))
                    .put("grantedAgents", strs(&w.granted_agents))
                    .put("ungrantedAgents", strs(&w.ungranted_agents))
                    .put(
                        "projectPathRule",
                        w.project_path_rule.map_or(JsValue::Null, b),
                    )
                    .done()
            }),
        )
        .put(
            "codegraphDefaultPolicy",
            if codegraph_enabled {
                Obj::new()
                    .put("verdict", s("quitar-del-default"))
                    .put("evidence", s("docs/research/codegraph-costo-neto.md"))
                    .done()
            } else {
                JsValue::Null
            },
        )
        .put(
            "nestedWorktrees",
            opt(facts.nested_worktrees.as_ref(), |w| {
                Obj::new()
                    .put("eslintConfig", s(&w.eslint_config))
                    .put("worktrees", strs(&w.worktrees))
                    .done()
            }),
        )
        .put(
            "monorepoDrift",
            opt(facts.monorepo.as_ref(), |m| {
                Obj::new()
                    .put("disabled", b(m.disabled))
                    .put("added", strs(&m.added))
                    .put("orphan", strs(&m.orphan))
                    .put("emptyDeclared", b(m.empty_declared))
                    .done()
            }),
        )
        .put(
            "workspaceLink",
            opt(facts.workspace_link.as_ref(), workspace_link),
        )
        .put(
            "workspaceDeadRepos",
            list(&facts.dead_repos, |d| {
                Obj::new()
                    .put("workspace", s(&d.workspace))
                    .put(
                        "repos",
                        list(&d.repos, |(name, path)| {
                            Obj::new().put("name", s(name)).put("path", s(path)).done()
                        }),
                    )
                    .done()
            }),
        )
        .put("missingPreset", nullable(verdict.missing_preset.as_deref()))
        .put("presetOverride", nullable(facts.preset_override.as_deref()))
        .put(
            "missingPresetFiles",
            list(&verdict.missing_preset_files, |f| id_path(&f.id, &f.path)),
        )
        .put(
            "placeholderName",
            nullable(facts.placeholder_name.as_deref()),
        )
        .put(
            "nameMismatch",
            opt(facts.name_mismatch.as_ref(), |m| {
                Obj::new()
                    .put("configName", s(&m.config_name))
                    .put("dirName", s(&m.dir_name))
                    .put("suggestedName", s(&m.suggested_name))
                    .done()
            }),
        )
        .put(
            "orphanedEngineOutputs",
            list(&facts.orphans, |o| {
                Obj::new()
                    .put("engine", s(&o.engine))
                    .put("paths", strs(&o.paths))
                    .done()
            }),
        )
        .put(
            "retiredAssets",
            list(&facts.retired_assets, |a| {
                Obj::new()
                    .put("path", s(&a.path))
                    .put("id", s(&a.id))
                    .put("successor", nullable(a.successor.as_deref()))
                    .put_some("reason", a.reason.map(s))
                    .done()
            }),
        )
        .put("retiredPlugins", retired_plugins(facts))
        .put(
            "legacyAgents",
            list(&facts.legacy_agents, |a| {
                Obj::new()
                    .put("legacyName", s(&a.legacy_name))
                    .put("canonical", s(&a.canonical))
                    .done()
            }),
        )
        .put(
            "excludedBlocks",
            opt(facts.excluded.as_ref(), |e| {
                Obj::new()
                    .put("excluded", strs(&e.excluded))
                    .put("nonExcludable", strs(&e.non_excludable))
                    .put("unknown", strs(&e.unknown))
                    .done()
            }),
        )
        .put(
            "claudeHookScripts",
            opt(facts.claude_hooks.as_ref(), |h| {
                Obj::new()
                    .put("missing", strs(&h.missing))
                    .put("notExecutable", strs(&h.not_executable))
                    .done()
            }),
        )
        .put(
            "codexHealth",
            opt(verdict.codex_health.as_ref(), |h| codex_health(h, cwd)),
        )
        .put(
            "gitignoreHealth",
            opt(facts.gitignore.as_ref(), ignore_health),
        )
        .put(
            "prettierIgnoreHealth",
            opt(facts.prettier_ignore.as_ref(), ignore_health),
        )
        .put(
            "gitHygiene",
            opt(facts.git_hygiene.as_ref(), |g| {
                Obj::new()
                    .put("specsIgnored", nullable(g.specs_ignored.as_deref()))
                    .put("ephemeralNotIgnored", strs(&g.ephemeral_not_ignored))
                    .put("ephemeralTracked", strs(&g.ephemeral_tracked))
                    .put("presetsIgnored", b(g.presets_ignored))
                    .put("nestedStateUnprotected", b(g.nested_state_unprotected))
                    .done()
            }),
        )
        .put(
            "nativeHooks",
            opt(verdict.native_hooks.as_ref(), native_hooks),
        )
        .put("docBudget", opt(facts.doc_budget.as_ref(), doc_budget))
        .put(
            "distribution",
            opt(facts.distribution.as_ref(), |d| d.to_json()),
        )
        .put(
            "workspaceDrift",
            opt(facts.workspace_drift.as_ref(), |w| {
                let items = |items: &[navori_core::diagnose::doctor_machine::WorkspaceDriftItem]| {
                    list(items, |i| {
                        Obj::new()
                            .put("key", s(&i.key))
                            .put("local", s(&i.local))
                            .put("expected", s(&i.expected))
                            .put("agree", n(i.agree))
                            .put("total", n(i.total))
                            .done()
                    })
                };
                Obj::new()
                    .put("workspace", s(&w.workspace))
                    .put("vsDefaults", items(&w.vs_defaults))
                    .put("vsSiblings", items(&w.vs_siblings))
                    .put("siblingsRead", n(w.siblings_read))
                    .done()
            }),
        )
        .put(
            "staleHarness",
            list(&facts.stale_harness, |h| {
                Obj::new()
                    .put("path", s(&h.path))
                    .put(
                        "reason",
                        s(match h.reason {
                            navori_core::diagnose::doctor_assets::StaleReason::UndeclaredWorkspace => {
                                "undeclared-workspace"
                            }
                            navori_core::diagnose::doctor_assets::StaleReason::TrimmedWorkspace => {
                                "trimmed-workspace"
                            }
                        }),
                    )
                    .put("files", n(h.files))
                    .put("frozenAt", nullable(h.frozen_at.as_deref()))
                    .done()
            }),
        )
        .put(
            "workspaceFullHarness",
            facts
                .workspace_full_harness
                .as_ref()
                .map_or(JsValue::Null, |paths| {
                    Obj::new().put("workspaces", strs(paths)).done()
                }),
        )
        .put(
            "flatSkills",
            list(&facts.flat_skills, |f| {
                Obj::new()
                    .put("path", s(&f.path))
                    .put("id", s(&f.id))
                    .put("suggested", s(&f.suggested))
                    .done()
            }),
        )
        .put(
            "foreignSkillIndexes",
            list(&facts.foreign_indexes, |f| {
                Obj::new()
                    .put("path", s(f.path))
                    .put("producer", s(f.producer))
                    .put("indexed", n(f.indexed))
                    .put("frozenAt", nullable(f.frozen_at.as_deref()))
                    .done()
            }),
        )
        .put("engineInventory", pending.engine_inventory)
        .put("provenance", pending.provenance)
        .put("engineEvidence", pending.engine_evidence)
        .put(
            "globalLayerLeftovers",
            list(&facts.global_leftovers, |l| {
                Obj::new()
                    .put(
                        "kind",
                        s(match l.kind {
                            GlobalLeftoverKind::Manifest => "manifest",
                            GlobalLeftoverKind::Plugin => "plugin",
                            GlobalLeftoverKind::LegacyHook => "legacy-hook",
                            GlobalLeftoverKind::LaunchAgent => "launch-agent",
                        }),
                    )
                    .put("path", s(&l.path))
                    .done()
            }),
        )
        .done()
}

fn checks(facts: &Facts) -> JsValue {
    Obj::new()
        .put("claudeMdExists", b(facts.claude_md))
        .put("agentsMdExists", b(facts.agents_md))
        .put("claudeDirExists", b(facts.claude_dir))
        .put_some("progressDirExists", facts.progress.as_ref().map(|p| b(p.1)))
        .done()
}

fn marker(m: &MarkerInfo) -> JsValue {
    Obj::new()
        .put("id", s(&m.id))
        .put("hash", nullable(m.hash.as_deref()))
        .put("version", nullable(m.version.as_deref()))
        .put("source", nullable(m.source.as_deref()))
        .done()
}

fn drift(d: &navori_core::diagnose::health::DriftReport) -> JsValue {
    Obj::new()
        .put("filePath", s(&d.file_path))
        .put("markerId", s(&d.marker_id))
        .put("source", s(&d.source))
        .put(
            "kind",
            s(match d.kind {
                DriftKind::Downgrade => "downgrade",
                DriftKind::Harness => "harness",
                DriftKind::Content => "content",
            }),
        )
        .put_some("fromVersion", d.from_version.as_deref().map(s))
        .put_some("toVersion", d.to_version.as_deref().map(s))
        .put_some("expectedHash", d.expected_hash.as_deref().map(s))
        .put_some("actualHash", d.actual_hash.as_deref().map(s))
        .done()
}

fn order_report(o: &navori_core::diagnose::doctor_local::OrderReport) -> JsValue {
    Obj::new()
        .put("current", strs(&o.current))
        .put("expected", strs(&o.expected))
        .put("interleaved", b(o.interleaved))
        .put(
            "misplacedFirst",
            opt(o.misplaced_first.as_ref(), |m| {
                Obj::new()
                    .put("id", s(&m.id))
                    .put("currentPos", n(m.current_pos))
                    .put("total", n(m.total))
                    .done()
            }),
        )
        .put_some("workspacePath", o.workspace_path.as_deref().map(s))
        .done()
}

fn mcp_issue(issue: &McpCoherenceIssue) -> JsValue {
    match issue {
        McpCoherenceIssue::Unparseable { plugin_id, detail } => Obj::new()
            .put("pluginId", s(plugin_id))
            .put("kind", s("unparseable"))
            .put("detail", s(detail))
            .done(),
        McpCoherenceIssue::MissingEntry { plugin_id } => Obj::new()
            .put("pluginId", s(plugin_id))
            .put("kind", s("missing-entry"))
            .done(),
        McpCoherenceIssue::CommandMismatch {
            plugin_id,
            expected,
            actual,
        } => Obj::new()
            .put("pluginId", s(plugin_id))
            .put("kind", s("command-mismatch"))
            .put("expected", s(expected))
            .put("actual", s(actual))
            .done(),
    }
}

fn gate_blocker(reason: GateBlocker) -> &'static str {
    match reason {
        GateBlocker::MissingBinary => "missing-binary",
        GateBlocker::MissingScript => "missing-script",
        GateBlocker::MissingDeps => "missing-deps",
    }
}

fn id_path(id: &str, path: &str) -> JsValue {
    Obj::new().put("id", s(id)).put("path", s(path)).done()
}

fn observation(o: &Observation) -> JsValue {
    Obj::new()
        .put(
            "status",
            s(if o.verified { "verified" } else { "unverified" }),
        )
        .put_some("reason", o.reason.as_deref().map(s))
        .put_some("state", o.state.as_deref().map(s))
        .done()
}

/// `SearchOperationalDiagnostic`. The TS builds codegraph's parsed-status answer as
/// `cli, mcp, result, index` and every other branch as `cli, mcp, index, result`.
fn search_diagnostic(d: &SearchDiagnostic, result_before_index: bool) -> JsValue {
    let base = Obj::new()
        .put("cli", observation(&d.cli))
        .put("mcp", observation(&d.mcp));
    let base = if result_before_index {
        base.put("result", observation(&d.result))
            .put("index", observation(&d.index))
    } else {
        base.put("index", observation(&d.index))
            .put("result", observation(&d.result))
    };
    base.put_some(
        "staleIndex",
        d.stale_index.as_ref().map(|f| {
            Obj::new()
                .put("age", s(&f.age))
                .put("rootPath", s(&f.root_path))
                .done()
        }),
    )
    .put_some(
        "indexDrift",
        d.index_drift.as_ref().map(|i| {
            Obj::new()
                .put("builtWithVersion", s(&i.built_with_version))
                .put("currentVersion", s(&i.current_version))
                .done()
        }),
    )
    .done()
}

fn engram_diagnostic(d: &EngramDiagnostic) -> JsValue {
    Obj::new()
        .put("cli", observation(&d.cli))
        .put("mcp", observation(&d.mcp))
        .put("read", observation(&d.read))
        .put("write", observation(&d.write))
        .done()
}

fn operational_tools(tools: &OperationalTools) -> JsValue {
    Obj::new()
        .put(
            "tgrep",
            opt(tools.tgrep.as_ref(), |d| search_diagnostic(d, false)),
        )
        .put(
            "codegraph",
            opt(tools.codegraph.as_ref(), |d| {
                search_diagnostic(d, d.cli.verified)
            }),
        )
        .put("engram", opt(tools.engram.as_ref(), engram_diagnostic))
        .done()
}

fn codegraph_index(state: &CodegraphIndexState) -> JsValue {
    match state {
        CodegraphIndexState::BinaryMissing => Obj::new().put("kind", s("binary-missing")).done(),
        CodegraphIndexState::Missing => Obj::new().put("kind", s("missing")).done(),
        CodegraphIndexState::Stale(reason) => Obj::new()
            .put("kind", s("stale"))
            .put("reason", s(reason))
            .done(),
        CodegraphIndexState::Fresh => Obj::new().put("kind", s("fresh")).done(),
        CodegraphIndexState::Unknown => Obj::new().put("kind", s("unknown")).done(),
    }
}

fn workspace_link(issue: &WorkspaceLinkIssue) -> JsValue {
    match issue {
        WorkspaceLinkIssue::WorkspaceMissing { workspace } => Obj::new()
            .put("kind", s("workspace-missing"))
            .put("workspace", s(workspace))
            .done(),
        WorkspaceLinkIssue::RepoNotRegistered { workspace } => Obj::new()
            .put("kind", s("repo-not-registered"))
            .put("workspace", s(workspace))
            .done(),
        WorkspaceLinkIssue::PathMismatch {
            workspace,
            repo_name,
            registered_path,
        } => Obj::new()
            .put("kind", s("path-mismatch"))
            .put("workspace", s(workspace))
            .put("repoName", s(repo_name))
            .put("registeredPath", s(registered_path))
            .done(),
        WorkspaceLinkIssue::UndeclaredPathMismatch {
            workspace,
            repo_name,
            registered_path,
        } => Obj::new()
            .put("kind", s("undeclared-path-mismatch"))
            .put("workspace", s(workspace))
            .put("repoName", s(repo_name))
            .put("registeredPath", s(registered_path))
            .done(),
    }
}

fn retired_plugins(facts: &Facts) -> JsValue {
    let r = &facts.retired;
    Obj::new()
        .put(
            "declared",
            list(&r.declared, |d| {
                Obj::new()
                    .put("id", s(&d.id))
                    .put("removedIn", s(d.removed_in))
                    .done()
            }),
        )
        .put(
            "assets",
            list(&r.assets, |a| {
                Obj::new()
                    .put("path", s(&a.path))
                    .put("reason", nullable(a.reason.map(|reason| reason.as_str())))
                    .done()
            }),
        )
        .put(
            "blocks",
            list(&r.blocks, |blk| {
                Obj::new()
                    .put("path", s(&blk.path))
                    .put("id", s(&blk.id))
                    .done()
            }),
        )
        .put(
            "references",
            list(&r.references, |x| {
                Obj::new()
                    .put("script", s(&x.script))
                    .put("source", s(&x.source))
                    .put("scriptMissing", b(x.script_missing))
                    .done()
            }),
        )
        .done()
}

fn ignore_health(h: &IgnoreHealth) -> JsValue {
    Obj::new()
        .put("missing", b(h.missing))
        .put("drift", b(h.drift))
        .done()
}

fn hook_state(state: &NativeHookState) -> JsValue {
    Obj::new()
        .put("event", s(state.event.as_str()))
        .put("active", b(state.active))
        .put("manager", nullable(state.manager.map(|m| m.as_str())))
        .put("path", nullable(state.path.as_deref()))
        .put("absence", nullable(state.absence.map(|a| a.as_str())))
        .done()
}

fn detection(d: &NativeHooksDetection) -> JsValue {
    Obj::new()
        .put("top", nullable(d.top.as_deref()))
        .put("hooksDir", nullable(d.hooks_dir.as_deref()))
        .put("gitVersion", nullable(d.git_version.as_deref()))
        .put(
            "hooks",
            Obj::new()
                .put("pre-commit", hook_state(&d.pre_commit))
                .put("pre-push", hook_state(&d.pre_push))
                .done(),
        )
        .done()
}

fn native_hooks(report: &NativeHooksReport) -> JsValue {
    let findings = list(&report.findings, |f| {
        let level = s(match f.level {
            FindingLevel::Info => "info",
            FindingLevel::Warning => "warning",
            FindingLevel::Error => "error",
        });
        let base = Obj::new().put("level", level);
        match &f.code {
            FindingCode::Found(state) => base
                .put("code", s("found"))
                .put("event", s(state.event.as_str()))
                .put("state", hook_state(state))
                .done(),
            FindingCode::GateDeclaredMissing { state, git_version } => base
                .put("code", s("gate-declared-missing"))
                .put("event", s("pre-commit"))
                .put("state", hook_state(state))
                .put("gitVersion", nullable(git_version.as_deref()))
                .done(),
            FindingCode::PluginDeclaredMissing {
                plugin,
                git_version,
            } => base
                .put("code", s("plugin-declared-missing"))
                .put("plugin", s(plugin))
                .put("gitVersion", nullable(git_version.as_deref()))
                .done(),
            FindingCode::PluginOnlyGuarantee(plugin) => base
                .put("code", s("plugin-only-guarantee"))
                .put("plugin", s(plugin))
                .done(),
            FindingCode::Duplicate(state) => base
                .put("code", s("duplicate"))
                .put("event", s("pre-commit"))
                .put("state", hook_state(state))
                .done(),
            FindingCode::WorktreeMissing(path) => base
                .put("code", s("worktree-missing"))
                .put("event", s("pre-commit"))
                .put("path", s(path))
                .done(),
        }
    });
    Obj::new()
        .put("detection", detection(&report.detection))
        .put("findings", findings)
        .put("errors", n(report.errors))
        .done()
}

fn doc_file(f: &DocBudgetFile) -> Obj {
    Obj::new()
        .put("path", s(&f.path))
        .put("words", n(f.words))
        .put("chars", n(f.chars))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a word count is far below 2^53, as a JS number"
)]
fn doc_budget(d: &DocBudgetReport) -> JsValue {
    let words = |value: Option<usize>| value.map_or(JsValue::Null, n);
    let blocks = list(&d.blocks, |blk| {
        Obj::new()
            .put("id", s(&blk.id))
            .put("words", n(blk.words))
            .put("rows", n(blk.rows))
            .put("ceiling", words(blk.ceiling))
            .put(
                "kind",
                s(match blk.kind {
                    BlockKind::Static => "static",
                    BlockKind::Computed => "computed",
                    BlockKind::Unbudgeted => "unbudgeted",
                }),
            )
            .put("over", b(blk.over))
            .put(
                "lever",
                s(match blk.lever {
                    DocBudgetLever::ProjectContext => "project-context",
                    DocBudgetLever::Preset => "preset",
                    DocBudgetLever::Plugins => "plugins",
                    DocBudgetLever::Core => "core",
                }),
            )
            .done()
    });
    Obj::new()
        .put("totalWords", words(d.total_words))
        .put("managedWords", words(d.managed_words))
        .put(
            "ownWords",
            d.own_words
                .map_or(JsValue::Null, |w| JsValue::Number(w as f64)),
        )
        .put("unbudgetedWords", words(d.unbudgeted_words))
        .put("ceiling", words(d.ceiling))
        .put("overBy", words(d.over_by))
        .put("blocks", blocks)
        .put("cliVersion", s(&d.cli_version))
        .put(
            "contextFiles",
            list(&d.context_files, |c| {
                doc_file(&c.file)
                    .put(
                        "delivered",
                        s(match c.delivered {
                            ContextDelivery::Inline => "inline",
                            ContextDelivery::Pointer => "pointer",
                        }),
                    )
                    .put("ctxCharsBefore", n(c.ctx_chars_before))
                    .done()
            }),
        )
        .put("contextWords", n(d.context_words))
        .put("contextChars", n(d.context_chars))
        .put("contextDeliveryBudget", n(d.context_delivery_budget))
        .put(
            "agentsMd",
            opt(d.agents_md.as_ref(), |f| doc_file(f).done()),
        )
        .put("agentsMdMaxBytes", n(d.agents_md_max_bytes))
        .put("agentsMdCeiling", words(d.agents_md_ceiling))
        .put("agentsMdOverBy", words(d.agents_md_over_by))
        .put(
            "cursorRules",
            opt(d.cursor_rules.as_ref(), |f| doc_file(f).done()),
        )
        .put(
            "copilotInstructions",
            opt(d.copilot_instructions.as_ref(), |f| doc_file(f).done()),
        )
        .put("perSubagentWords", words(d.per_subagent_words))
        .put(
            "mcpServers",
            list(&d.mcp_servers, |m| {
                Obj::new()
                    .put("id", s(&m.id))
                    .put("alwaysLoad", b(m.always_load))
                    .done()
            }),
        )
        .done()
}

/// `CodexHealth`, keys in the order `scanCodexHealth` returns them. The trust state also names the
/// `.codex/config.toml` it read and the project root (`cwd`, already resolved).
fn codex_health(h: &CodexHealth, cwd: &str) -> JsValue {
    let trust = Obj::new()
        .put("configTomlPath", s(&format!("{cwd}/.codex/config.toml")))
        .put("projectRoot", s(cwd))
        .put("projectTrusted", b(h.trust.project_trusted))
        .put(
            "hooks",
            list(&h.trust.hooks, |hook| {
                Obj::new()
                    .put("script", s(&hook.script))
                    .put("event", s(&hook.event))
                    .put_some("matcher", hook.matcher.as_deref().map(s))
                    .put("key", s(&hook.key))
                    .put("expectedHash", s(&hook.expected_hash))
                    .put("status", s(hook.status.as_str()))
                    .done()
            }),
        )
        .done();
    let version = |found: &VersionFinding, key: &str| {
        Obj::new()
            .put("found", s(&found.found))
            .put(key, s(&found.against))
            .done()
    };
    Obj::new()
        .put("configMalformed", b(h.config_malformed))
        .put("hooksNotExecutable", strs(&h.hooks_not_executable))
        .put(
            "versionWarning",
            opt(h.version_warning.as_ref(), |w| version(w, "min")),
        )
        .put(
            "versionUnverified",
            opt(h.version_unverified.as_ref(), |u| version(u, "verified")),
        )
        .put("trust", trust)
        .put("trustReadError", nullable(h.trust_read_error.as_deref()))
        .put(
            "worktreeHooksUnapproved",
            list(&h.worktree_hooks_unapproved, |w| {
                Obj::new()
                    .put("hook", s(&w.hook))
                    .put("path", s(&w.path))
                    .done()
            }),
        )
        .put(
            "worktreeScanError",
            nullable(h.worktree_scan_error.as_deref()),
        )
        .put("guardNotVersioned", strs(&h.guard_not_versioned))
        .put(
            "staleModels",
            list(&h.stale_models, |m| {
                Obj::new()
                    .put("agent", s(&m.agent))
                    .put("rendered", s(&m.rendered))
                    .put("current", s(&m.current))
                    .done()
            }),
        )
        .done()
}

fn cli_observation(cli: &CliObservation) -> JsValue {
    Obj::new()
        .put("status", s(cli.status))
        .put("invoked", nullable(cli.invoked.as_deref()))
        .put("resolved", nullable(cli.resolved.as_deref()))
        .put("version", nullable(cli.version.as_deref()))
        .put_some("reason", cli.reason.as_deref().map(s))
        .done()
}

/// Node's `process.platform` name for this OS.
fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}

/// Node's `process.arch` name for this CPU.
fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// `buildDoctorProvenance`: where the report came from. The entrypoint is the running binary, not
/// a Node script, and `host` carries no `node` / `bun` (declared change): `invokedCli`,
/// `resolvedCli` and `entrypointSha256` describe the file that answered.
pub(super) fn provenance(facts: &Facts, cwd: &str, invoked: Option<&Path>) -> JsValue {
    let probes = &facts.probes;
    let entry = describe_entrypoint(invoked);
    Obj::new()
        .put("cwd", s(cwd))
        .put("checkoutSha", nullable(probes.checkout_sha.as_deref()))
        .put_some(
            "checkoutReason",
            probes
                .checkout_sha
                .is_none()
                .then(|| s("git HEAD unavailable")),
        )
        .put("invokedCli", nullable(entry.invoked.as_deref()))
        .put("resolvedCli", nullable(entry.resolved.as_deref()))
        .put_some("cliReason", entry.reason.as_deref().map(s))
        .put("cliVersion", s(navori_core::STAMP_VERSION))
        .put("entrypointSha256", nullable(entry.sha256.as_deref()))
        .put_some("entrypointReason", entry.reason.as_deref().map(s))
        .put("pathCli", cli_observation(&probes.path_cli))
        .put(
            "engineClis",
            Obj::new()
                .put("claude", cli_observation(&probes.claude))
                .put("codex", cli_observation(&probes.codex))
                .done(),
        )
        .put(
            "host",
            Obj::new()
                .put("platform", s(node_platform()))
                .put("arch", s(node_arch()))
                .done(),
        )
        .done()
}

/// `doctorCommand.run` with `--json` for `cwd`: everything is decided before the first byte, so
/// a [`Stop`] leaves nothing printed and the caller renders its own body.
pub(super) fn doctor(cwd: &str, strict: bool, process_cwd: &Path) -> Result<Output, Stop> {
    let config_path = format!("{cwd}/navori.config.json");
    if !Path::new(cwd).exists() {
        return Ok(early(vec![
            ("ok", b(false)),
            ("error", s("directory-missing")),
            ("cwd", s(cwd)),
        ]));
    }
    if !Path::new(&config_path).exists() {
        return Ok(early(vec![
            ("ok", b(false)),
            ("error", s("config-missing")),
            ("configPath", s(&config_path)),
        ]));
    }
    let config = read_config_or_stop(&config_path)?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let facts = Facts::gather(cwd, &config, process_cwd, &env)
        .map_err(|stop| refuse_relative_env(stop, &config, &env))?;
    let pending = pending(&facts, &config, cwd, &env)?;
    let finished = run(&facts, &config, cwd, strict, pending)?;
    // `readConfig` warns on the doctor read and again inside the render dry run.
    let mut stderr = String::new();
    for _ in 0..1 + usize::from(facts.claude_md) {
        for warning in &config.warnings {
            stderr.push_str(&format!("{warning}\n"));
        }
    }
    Ok(Output {
        stdout: finished.stdout,
        stderr,
        code: finished.code,
    })
}

/// A compact `console.log(JSON.stringify({...}))` body and its exit code 1.
fn early(entries: Vec<(&str, JsValue)>) -> Output {
    Output {
        stdout: object(entries).stringify(None).unwrap_or_default() + "\n",
        stderr: String::new(),
        code: 1,
    }
}

/// `readConfig`, with what the TS answers as a `config-invalid` JSON (exit 1) a refusal. The TS
/// also lists the schema `issues`; this version does not carry them (a registered divergence).
fn read_config_or_stop(config_path: &str) -> Result<Config, Stop> {
    let bytes = std::fs::read(config_path).map_err(|error| {
        Stop::Refused(Refusal {
            id: CauseId::ConfigUnreadable,
            message: format!("Cannot read {config_path}: {}", error.kind()),
            advice: String::new(),
            code: 1,
        })
    })?;
    config::read(&bytes).map_err(|why| match why {
        // Node would decode the bytes lossily; what it then accepts is not modeled.
        Delegate::NotUtf8 => Stop::Unmodeled(CauseId::ConfigEncoding),
        Delegate::Json | Delegate::RetiredKeys | Delegate::Schema => Stop::Refused(Refusal {
            id: CauseId::ConfigInvalid,
            message: match why {
                Delegate::Json => json_error(config_path, &bytes),
                Delegate::RetiredKeys => format!("Retired config key in {config_path}"),
                _ => format!("Validation failed for {config_path}"),
            },
            advice: String::new(),
            code: 1,
        }),
    })
}

/// `Invalid JSON in <path>: <message>`: the parser's own text follows the colon (V8's in the TS,
/// serde's here; not contract).
fn json_error(config_path: &str, bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    match js_json::parse_checked(text) {
        Err(js_json::ParseFailure::Invalid(message)) => {
            format!("Invalid JSON in {config_path}: {message}")
        }
        _ => format!("Invalid JSON in {config_path}"),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]

    use std::path::PathBuf;

    use navori_core::diagnose::codex_health::CodexHealth;
    use navori_core::diagnose::health::DriftReport;
    use navori_core::render::codex_trust::CodexTrustState;

    use super::*;

    /// `report`'s 70 keys, in the order of `doctorCommand.run`.
    const KEYS: [&str; 70] = [
        "ok",
        "configPath",
        "config",
        "checks",
        "managedBlocks",
        "missingPlugins",
        "drifts",
        "orderReport",
        "corruptedSettings",
        "missingInvariants",
        "malformedMarkers",
        "duplicateMarkers",
        "missingExternalTools",
        "pinnedVersionDrift",
        "versionAdvisories",
        "toolUpdates",
        "toolReleaseUnparseable",
        "externalToolCapabilityGaps",
        "availableExternalProviders",
        "mcpCoherenceIssues",
        "missingOptionalTools",
        "otelReceiver",
        "tgrepIndexFreshness",
        "codegraphIndexDrift",
        "operationalTools",
        "gateReadiness",
        "emptyUserSections",
        "triggerlessSkills",
        "interpolationArtifacts",
        "missingModelProfile",
        "modelProfileProvenance",
        "controlGaps",
        "diskUsage",
        "progressSize",
        "globalClaudeMd",
        "renderPending",
        "masterPlan",
        "codegraphWiring",
        "codegraphDefaultPolicy",
        "nestedWorktrees",
        "monorepoDrift",
        "workspaceLink",
        "workspaceDeadRepos",
        "missingPreset",
        "presetOverride",
        "missingPresetFiles",
        "placeholderName",
        "nameMismatch",
        "orphanedEngineOutputs",
        "retiredAssets",
        "retiredPlugins",
        "legacyAgents",
        "excludedBlocks",
        "claudeHookScripts",
        "codexHealth",
        "gitignoreHealth",
        "prettierIgnoreHealth",
        "gitHygiene",
        "nativeHooks",
        "docBudget",
        "distribution",
        "workspaceDrift",
        "staleHarness",
        "workspaceFullHarness",
        "flatSkills",
        "foreignSkillIndexes",
        "engineInventory",
        "provenance",
        "engineEvidence",
        "globalLayerLeftovers",
    ];

    const CONFIG: &str = r#"{"name":"x","version":"1.0.0","engines":["claude"],"preset":"custom","language":"en","gitignoreHarness":"off"}"#;

    fn repo(name: &str, config: Option<&str>) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-doctor-json-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        if let Some(config) = config {
            std::fs::write(dir.join("navori.config.json"), config).ok();
        }
        dir
    }

    fn cwd_of(dir: &Path) -> String {
        dir.to_string_lossy().into_owned()
    }

    fn placeholders() -> Pending {
        Pending {
            model_profile_provenance: JsValue::Null,
            engine_inventory: JsValue::Null,
            provenance: JsValue::Null,
            engine_evidence: JsValue::Null,
            master_plan: JsValue::Array(Vec::new()),
        }
    }

    // Covers: R73
    #[test]
    fn the_report_has_the_70_keys_in_the_ts_order() {
        let dir = repo("keys", Some(CONFIG));
        let cwd = cwd_of(&dir);
        let config = read_config_or_stop(&format!("{cwd}/navori.config.json"));
        let config = config.expect("the fixture config reads");
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let process_cwd = std::env::current_dir().expect("cwd");
        let facts = Facts::gather(&cwd, &config, &process_cwd, &env).expect("facts");
        let report = report(&facts, &config, &cwd, placeholders());
        let JsValue::Object(object) = &report else {
            panic!("the report is an object");
        };
        let keys: Vec<String> = object
            .entries()
            .iter()
            .map(|(key, _)| key.to_rust().unwrap_or_default())
            .collect();
        assert_eq!(keys, KEYS);
        // `JSON.stringify(report, null, 2)` plus the newline `console.log` adds.
        let text = report.stringify(Some(2)).expect("serializes") + "\n";
        assert!(text.starts_with("{\n  \"ok\": "));
        assert!(text.ends_with("}\n"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn provenance_describes_the_binary_and_carries_no_node_or_bun() {
        let dir = repo("provenance", Some(CONFIG));
        let cwd = cwd_of(&dir);
        let config = read_config_or_stop(&format!("{cwd}/navori.config.json")).expect("config");
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let process_cwd = std::env::current_dir().expect("cwd");
        let facts = Facts::gather(&cwd, &config, &process_cwd, &env).expect("facts");
        let exe = std::env::current_exe().expect("exe");
        let JsValue::Object(object) = provenance(&facts, &cwd, Some(&exe)) else {
            panic!("an object");
        };
        let keys: Vec<String> = object
            .entries()
            .iter()
            .map(|(key, _)| key.to_rust().unwrap_or_default())
            .collect();
        // Not a git repo: `checkoutReason` follows `checkoutSha`; no reason for a resolved binary.
        assert_eq!(
            keys,
            [
                "cwd",
                "checkoutSha",
                "checkoutReason",
                "invokedCli",
                "resolvedCli",
                "cliVersion",
                "entrypointSha256",
                "pathCli",
                "engineClis",
                "host"
            ]
        );
        let host = object.get("host").and_then(|h| h.stringify(None));
        assert!(host.is_some_and(|h| !h.contains("node") && !h.contains("bun")));
        let sha = object.get("entrypointSha256");
        assert!(matches!(sha, Some(JsValue::String(text)) if text.units().len() == 64));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_directory_or_config_is_a_compact_body_with_exit_1() {
        let process_cwd = std::env::current_dir().expect("cwd");
        let missing = format!("{}/navori-doctor-json-nope", std::env::temp_dir().display());
        let out = doctor(&missing, false, &process_cwd).expect("answers");
        assert_eq!(out.code, 1);
        assert_eq!(
            out.stdout,
            format!("{{\"ok\":false,\"error\":\"directory-missing\",\"cwd\":\"{missing}\"}}\n")
        );
        let dir = repo("no-config", None);
        let cwd = cwd_of(&dir);
        let out = doctor(&cwd, false, &process_cwd).expect("answers");
        assert_eq!(out.code, 1);
        assert_eq!(
            out.stdout,
            format!(
                "{{\"ok\":false,\"error\":\"config-missing\",\"configPath\":\"{cwd}/navori.config.json\"}}\n"
            )
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // Divergence: doctor-json-config-invalid-issues
    #[test]
    fn an_invalid_config_is_a_refusal_and_never_a_delegation() {
        let process_cwd = std::env::current_dir().expect("cwd");
        let dir = repo("invalid", Some("{ not json"));
        let Err(Stop::Refused(refusal)) = doctor(&cwd_of(&dir), false, &process_cwd) else {
            panic!("an invalid config is refused");
        };
        assert_eq!(refusal.id, CauseId::ConfigInvalid);
        assert_eq!(refusal.code, 1);
        assert!(refusal.message.starts_with("Invalid JSON in "));
        std::fs::remove_dir_all(&dir).ok();
    }

    // Divergence: doctor-json-master-plan-detail
    #[test]
    fn a_master_plan_registry_is_reported_and_only_a_deliveries_parts_file_stops_the_run() {
        let process_cwd = std::env::current_dir().expect("cwd");
        let dir = repo("master", Some(CONFIG));
        let stage = dir.join("specs/_master/01-uno");
        std::fs::create_dir_all(stage.join("context/raw")).ok();
        std::fs::write(
            dir.join("specs/_master/index.json"),
            r#"{"version":1,"stages":[{"number":1,"slug":"uno","dir":"01-uno","state":"activa","workflow":"deliveries"}]}"#,
        )
        .ok();
        let config =
            read_config_or_stop(&format!("{}/navori.config.json", cwd_of(&dir))).expect("config");
        let JsValue::Array(issues) = master_plan(&config, &cwd_of(&dir)).expect("a report") else {
            panic!("an array");
        };
        assert_eq!(issues.len(), 4);
        std::fs::write(stage.join("parts.json"), "{}").ok();
        assert_eq!(
            doctor(&cwd_of(&dir), false, &process_cwd).err(),
            Some(Stop::Unmodeled(CauseId::DoctorMasterDeliveries))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // Divergence: doctor-json-codex-home-relative
    #[test]
    fn a_relative_codex_home_is_refused_with_exit_1() {
        let health = CodexHealth {
            config_malformed: false,
            hooks_not_executable: Vec::new(),
            version_warning: None,
            version_unverified: None,
            trust: CodexTrustState {
                project_trusted: true,
                hooks: Vec::new(),
            },
            trust_read_error: Some("CODEX_HOME must be absolute".to_owned()),
            worktree_hooks_unapproved: Vec::new(),
            worktree_scan_error: None,
            guard_not_versioned: Vec::new(),
            stale_models: Vec::new(),
        };
        let stop = refuse_relative_codex_home(Some(&health)).expect_err("refused");
        assert_eq!(stop.id(), CauseId::CodexHomeRelative);
        assert_eq!(stop.code(), 1);
        assert!(refuse_relative_codex_home(None).is_ok());
    }

    #[test]
    fn the_exit_code_is_2_when_unhealthy_1_when_strict_and_drifted_else_0() {
        // `run` is the only place the rule lives: a healthy repo exits 0 with or without --strict.
        let process_cwd = std::env::current_dir().expect("cwd");
        let dir = repo("exit", Some(CONFIG));
        let cwd = cwd_of(&dir);
        let config = read_config_or_stop(&format!("{cwd}/navori.config.json")).expect("config");
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let mut facts = Facts::gather(&cwd, &config, &process_cwd, &env).expect("facts");
        assert!(facts.verdict.ok);
        assert!(facts.drifts.is_empty() && facts.mcp.is_empty());
        let code = |facts: &Facts, strict| {
            run(facts, &config, &cwd, strict, placeholders())
                .map(|finished| finished.code)
                .ok()
        };
        assert_eq!(code(&facts, false), Some(0));
        assert_eq!(code(&facts, true), Some(0));
        facts.drifts.push(DriftReport {
            file_path: "CLAUDE.md".to_owned(),
            marker_id: "idioma-rol".to_owned(),
            source: "@navori/core".to_owned(),
            kind: DriftKind::Content,
            from_version: None,
            to_version: None,
            expected_hash: Some("a".to_owned()),
            actual_hash: Some("b".to_owned()),
        });
        assert_eq!(code(&facts, false), Some(0), "drift alone never fails");
        assert_eq!(code(&facts, true), Some(1), "--strict fails on drift");
        facts.verdict.ok = false;
        assert_eq!(
            code(&facts, true),
            Some(2),
            "a hard issue outranks --strict"
        );
        assert_eq!(code(&facts, false), Some(2));
        std::fs::remove_dir_all(&dir).ok();
    }
}
