//! The scans `navori doctor` runs, split by who reads them.
//!
//! [`Facts`] is the scan set of the report itself: what `commands/doctor.ts` computes whatever the
//! output, and what a machine-readable report serializes. [`Extras`] holds what only the text
//! presentation needs (the native-only warnings, the notes whose rows the TS prints but its JSON
//! does not carry, the measurability checks that delegate). The split moves no scan and changes no
//! answer: both gather in the order the single pass used, facts first, so a probe's position
//! among the stub tools stays the same.

use std::ffi::OsString;
use std::path::Path;

use navori_core::config::Config;
use navori_core::diagnose::critical_coverage::{CriticalCoverage, scan_critical_coverage};
use navori_core::diagnose::distribution::{DistributionReport, scan_distribution};
use navori_core::diagnose::doctor_assets::{
    ControlGap, DEFAULT_PROGRESS_THRESHOLD_BYTES, DocBudgetReport, EmptyUserSection, FlatSkill,
    ForeignSkillIndex, GateReadinessIssue, GitHygieneReport, IgnoreHealth, InterpolationArtifact,
    MissingModelProfile, NestedWorktreeConflict, ProgressSizeIssue, StaleHarness, TriggerlessSkill,
    doctor_skill_dirs, scan_control_gaps, scan_doc_budget, scan_empty_user_sections,
    scan_flat_skills, scan_foreign_skill_indexes, scan_git_hygiene, scan_gitignore_harness,
    scan_heavy_fast_segments, scan_interpolation_artifacts, scan_missing_model_profile,
    scan_nested_worktrees, scan_obsolete_publisher_keys, scan_prettier_ignore, scan_progress_size,
    scan_quality_gate_readiness, scan_stale_harness, scan_triggerless_local_skills,
    scan_workspace_full_harness,
};
use navori_core::diagnose::doctor_local::{
    ClaudeHookScripts, ExcludedBlocks, LegacyAgent, LocalSkills, MalformedMarker,
    McpCoherenceIssue, MonorepoDrift, NameMismatch, OrderReport, PermissionModeConflict,
    RetiredAssetOnDisk, RetiredPluginLeftovers, classify_local_skills, is_placeholder_name,
    list_available_external_providers, list_context_markers, preset_override,
    scan_claude_hook_scripts, scan_excluded_blocks, scan_legacy_agents, scan_malformed_markers,
    scan_managed_order, scan_mcp_coherence, scan_monorepo_drift, scan_name_mismatch,
    scan_permission_mode, scan_retired_assets, scan_retired_plugin_leftovers,
};
use navori_core::diagnose::doctor_machine::{
    AuditRootOpen, DiskUsageIssue, ExternalToolCapabilityGap, GLOBAL_CLAUDE_MD_SOFT_CAP_CHARS,
    GlobalClaudeMdIssue, Host, MissingExternalTool, MissingOptionalTool, PinnedVersionDrift,
    StaleGlobalCli, ToolUpdates, VersionAdvisoryHit, WorkspaceDeadReposIssue, WorkspaceDriftReport,
    WorkspaceLinkIssue, claude_user_dir, scan_audit_root_permissions, scan_disk_usage,
    scan_external_tool_capabilities, scan_global_claude_md, scan_js_launcher_on_path,
    scan_missing_external_tools, scan_missing_optional_tools, scan_pinned_version_drift,
    scan_probe_extension, scan_stale_global_cli, scan_tool_updates, scan_version_advisories,
    scan_workspace_dead_repos, scan_workspace_drift, scan_workspace_link,
};
use navori_core::diagnose::doctor_user_scope::{
    ForeignHarnessReport, GlobalLeftover, PiHealth, doctor_config_modeled, scan_foreign_harness,
    scan_global_layer_leftovers, scan_pi_health,
};
use navori_core::diagnose::health::{
    DriftReport, MarkerInfo, OrphanedEngineOutput, Unmodeled, configured_engines,
    known_drift_sources, list_markers, read_text, scan_managed_drift, scan_orphaned_engine_outputs,
};
use navori_core::diagnose::native_hooks::{GateRepeated, scan_gate_repeated};
use navori_core::diagnose::operational_tools::{
    CodegraphWiringReport, OperationalTools, scan_codegraph_wiring, scan_operational_tools,
};
use navori_core::diagnose::provenance_probes::{ProvenanceProbes, run_provenance_probes};
use navori_core::diagnose::verdict::{HealthVerdict, compute_health_verdict};
use navori_core::js_json::JsValue;
use navori_core::process::{RealRunner, has_binary};
use navori_core::render::context::Lang;
use navori_core::render::library_skills::unknown_libraries;
use navori_core::render::plugins::load_enabled_plugins;
use navori_core::tools::notice::Plugins;

use super::{HooksInShell, current_uid, git_succeeds, hooks_in_shell, project_strings, text};
use crate::cause::{Cause, CauseId, Stop};
use crate::clack::width;
use crate::native_io::{member, specs_dir};
use crate::render::{home, pending_changes_or_unknown};

/// The scan set of the report: every finding `doctorCommand.run` computes, whatever it prints.
pub(super) struct Facts {
    pub(super) lang: Lang,
    pub(super) configured_engines: Vec<String>,
    pub(super) claude_md: bool,
    pub(super) agents_md: bool,
    pub(super) claude_dir: bool,
    /// `(dir name, exists)`; `None` under `harness.sessionState: false` (#1579).
    pub(super) progress: Option<(String, bool)>,
    pub(super) markers: Vec<MarkerInfo>,
    pub(super) orphans: Vec<OrphanedEngineOutput>,
    pub(super) retired_assets: Vec<RetiredAssetOnDisk>,
    pub(super) retired: RetiredPluginLeftovers,
    pub(super) excluded: Option<ExcludedBlocks>,
    pub(super) verdict: HealthVerdict,
    pub(super) preset: String,
    pub(super) preset_override: Option<String>,
    pub(super) placeholder_name: Option<String>,
    pub(super) name_mismatch: Option<NameMismatch>,
    pub(super) drifts: Vec<DriftReport>,
    pub(super) malformed: Vec<MalformedMarker>,
    pub(super) claude_hooks: Option<ClaudeHookScripts>,
    pub(super) legacy_agents: Vec<LegacyAgent>,
    pub(super) available_providers: Vec<String>,
    pub(super) model_profile: Vec<MissingModelProfile>,
    pub(super) control_gaps: Vec<ControlGap>,
    pub(super) order: Option<OrderReport>,
    pub(super) doc_budget: Option<DocBudgetReport>,
    pub(super) distribution: Option<DistributionReport>,
    pub(super) gitignore: Option<IgnoreHealth>,
    pub(super) prettier_ignore: Option<IgnoreHealth>,
    pub(super) git_hygiene: Option<GitHygieneReport>,
    pub(super) workspace_drift: Option<WorkspaceDriftReport>,
    pub(super) stale_harness: Vec<StaleHarness>,
    /// `scanWorkspaceFullHarness`: the workspaces that keep the full harness.
    pub(super) workspace_full_harness: Option<Vec<String>>,
    pub(super) flat_skills: Vec<FlatSkill>,
    pub(super) foreign_indexes: Vec<ForeignSkillIndex>,
    /// The leftovers of the retired global layer.
    pub(super) global_leftovers: Vec<GlobalLeftover>,
    // The machine and tools scans (`doctor.ts` 843-1172).
    pub(super) missing_tools: Vec<MissingExternalTool>,
    pub(super) pinned_drift: Vec<PinnedVersionDrift>,
    pub(super) advisories: Vec<VersionAdvisoryHit>,
    pub(super) updates: ToolUpdates,
    pub(super) capability_gaps: Vec<ExternalToolCapabilityGap>,
    pub(super) mcp: Vec<McpCoherenceIssue>,
    pub(super) optional_tools: Vec<MissingOptionalTool>,
    /// `scanOperationalTools`: tgrep, codegraph and engram, when their plugin is enabled.
    pub(super) operational: OperationalTools,
    pub(super) gate: Vec<GateReadinessIssue>,
    pub(super) empty_sections: Vec<EmptyUserSection>,
    pub(super) triggerless: Vec<TriggerlessSkill>,
    pub(super) interpolation: Vec<InterpolationArtifact>,
    pub(super) disk: Vec<DiskUsageIssue>,
    pub(super) progress_size: Option<ProgressSizeIssue>,
    pub(super) global_claude_md: Option<GlobalClaudeMdIssue>,
    pub(super) render_pending: Option<usize>,
    /// `scanCodegraphWiring`; its presence is also what shows the default-policy note.
    pub(super) codegraph_wiring: Option<CodegraphWiringReport>,
    pub(super) nested_worktrees: Option<NestedWorktreeConflict>,
    pub(super) monorepo: Option<MonorepoDrift>,
    pub(super) workspace_link: Option<WorkspaceLinkIssue>,
    pub(super) dead_repos: Vec<WorkspaceDeadReposIssue>,
    /// `buildDoctorProvenance`'s probes; only `--json` prints them.
    pub(super) probes: ProvenanceProbes,
}

/// What only the text presentation needs: native-only warnings, notes the TS prints but its
/// report does not carry, and the measurability checks that delegate.
pub(super) struct Extras {
    pub(super) local_skills: LocalSkills,
    pub(super) stale_libraries: Vec<(String, bool, &'static [&'static str])>,
    pub(super) audit_root: Option<AuditRootOpen>,
    /// Native-only (spec 0075 R4): repo hooks that repeat the quality gate.
    pub(super) gate_repeated: Vec<GateRepeated>,
    /// Native-only (spec 0075 R5): `qualityGate.fast` segments that are browser tests or builds.
    pub(super) heavy_fast: Vec<String>,
    /// Native-only (spec 0075 R9): `publisher` config keys that no longer do anything.
    pub(super) obsolete_publisher_keys: Vec<String>,
    /// Native-only (spec 0063): a v1 master-plan stage is open and `navori master migrate` has not
    /// turned it into a plan file, or its registry cannot be read. The text note only: the JSON
    /// `masterPlan` key is `scanMasterPlan` (`diagnose::master_plan`).
    pub(super) master_migrate: bool,
    /// Native-only (spec 0075 R13): critical paths covering over 25% of tracked files.
    pub(super) critical_coverage: Option<CriticalCoverage>,
    /// Native-only: the value of the test-only probe-deadline variable when set (#1901).
    pub(super) probe_extension: Option<String>,
    pub(super) stale_global_cli: Option<StaleGlobalCli>,
    /// Bins whose `PATH` match is the package's Node launcher (native-only note).
    pub(super) js_launchers: Vec<&'static str>,
    /// Why the hooks would not run natively; `None` when they do (native-only note).
    pub(super) hooks: Option<HooksInShell>,
    /// `scanPiHealth`; `None` unless the config enables the `pi` engine.
    pub(super) pi_health: Option<PiHealth>,
    pub(super) permission_modes: Vec<PermissionModeConflict>,
    pub(super) foreign_harness: Option<ForeignHarnessReport>,
    /// `<claudeUserDir>/settings.json`, resolved when the global layer left something behind.
    pub(super) claude_settings: Option<String>,
}

/// Whether a v1 master-plan stage is waiting for `navori master migrate`: the registry cannot be
/// read, or it has an active stage and the repo has no plan file yet (a migrated repo is quiet,
/// and so is one with every stage closed).
fn master_needs_migrate(root: &Path, specs: &str) -> bool {
    match navori_core::masterplan::v1::has_active_stage(root, specs) {
        Ok(active) => active && !navori_core::masterplan::state::has_plan(root).unwrap_or(true),
        Err(_) => true,
    }
}

impl Facts {
    /// The scans every `doctor` report carries; `None` delegates.
    #[allow(
        clippy::too_many_lines,
        reason = "one pass per scan of `doctorCommand.run`, in its order"
    )]
    pub(super) fn gather(
        cwd: &str,
        config: &Config,
        process_cwd: &Path,
        env: &[(OsString, OsString)],
    ) -> Result<Self, Stop> {
        let root = Path::new(cwd);
        let host = Host {
            env,
            process_cwd,
            runner: &RealRunner,
        };
        let engines = configured_engines(&config.data).cause(CauseId::DoctorConfigShape)?;
        let claude_md_exists = root.join("CLAUDE.md").exists();

        // A config the port does not model.
        if doctor_config_modeled(config).is_err() {
            return Err(Stop::Unmodeled(CauseId::DoctorConfigUnmodeled));
        }
        specs_dir(Some(config)).cause(CauseId::DoctorConfigShape)?;
        let claude_text = read_text(&root.join("CLAUDE.md"))
            .cause(CauseId::DoctorManagedScans)?
            .unwrap_or_default();
        let mut markers = list_markers(&claude_text);
        markers.extend(list_context_markers(root).cause(CauseId::DoctorManagedScans)?);
        let plugins = load_enabled_plugins(member(Some(&config.data), "plugins"))
            .cause(CauseId::DoctorPluginLoad)?;
        // Node reads the machine `config.toml` with `smol-toml`; a file this crate's parser rejects
        // or accepts differently is the one stop of the verdict that names a cause.
        let verdict =
            compute_health_verdict(root, config, &plugins, &RealRunner, env).map_err(|_| {
                let codex = engines.iter().any(|e| e == "codex");
                let file = navori_core::render::codex_trust::default_codex_home_config_path();
                Stop::Unmodeled(if codex && file.is_some_and(|path| path.exists()) {
                    CauseId::DoctorCodexHomeConfig
                } else {
                    CauseId::DoctorHealthVerdict
                })
            })?;
        let known = known_drift_sources(&plugins.loaded);
        let drifts = scan_managed_drift(root, config, &known, navori_core::STAMP_VERSION)
            .cause(CauseId::DoctorManagedScans)?;
        let order = scan_managed_order(root, config).cause(CauseId::DoctorManagedScans)?;
        let malformed = scan_malformed_markers(root, config).cause(CauseId::DoctorManagedScans)?;
        let mut github = || -> Result<bool, Unmodeled> {
            let (found, stdout) = git_succeeds(
                env,
                process_cwd,
                cwd,
                &["config", "--get", "remote.origin.url"],
            )
            .ok_or(Unmodeled)?;
            Ok(found && stdout.to_lowercase().contains("github.com"))
        };
        let available_providers = list_available_external_providers(config, &mut github)
            .cause(CauseId::DoctorLocalScans)?;
        let model_profile = scan_missing_model_profile(config).cause(CauseId::DoctorAssetScans)?;
        let control_gaps = scan_control_gaps(config).cause(CauseId::DoctorAssetScans)?;
        let claude_hooks =
            scan_claude_hook_scripts(root, config).cause(CauseId::DoctorLocalScans)?;
        let legacy_agents = scan_legacy_agents(root, config).cause(CauseId::DoctorLocalScans)?;
        let excluded = scan_excluded_blocks(config).cause(CauseId::DoctorLocalScans)?;
        let preset_override = preset_override(root, config).cause(CauseId::DoctorLocalScans)?;
        let name = text(&config.data, "name").cause(CauseId::DoctorConfigShape)?;
        let name_mismatch = scan_name_mismatch(root, config).cause(CauseId::DoctorLocalScans)?;
        let orphans =
            scan_orphaned_engine_outputs(root, config).cause(CauseId::DoctorManagedScans)?;
        let retired_assets = scan_retired_assets(root).cause(CauseId::DoctorLocalScans)?;
        let retired =
            scan_retired_plugin_leftovers(root, config).cause(CauseId::DoctorLocalScans)?;

        // Sections of 5e5b: every finding is kept and rendered.
        let mut tool_plugins = Plugins::default();
        let missing_tools = scan_missing_external_tools(&host, config, &mut tool_plugins)
            .cause(CauseId::DoctorMachineScans)?;
        let pinned_drift = scan_pinned_version_drift(&host, config, &mut tool_plugins)
            .cause(CauseId::DoctorMachineScans)?;
        let advisories = scan_version_advisories(&host, config, &mut tool_plugins)
            .cause(CauseId::DoctorMachineScans)?;
        let updates = scan_tool_updates(&host, config, &mut tool_plugins)
            .cause(CauseId::DoctorMachineScans)?;
        let capability_gaps = scan_external_tool_capabilities(&host, config, &mut tool_plugins)
            .cause(CauseId::DoctorMachineScans)?;
        let mcp = scan_mcp_coherence(root, config).cause(CauseId::DoctorLocalScans)?;
        let optional_tools = scan_missing_optional_tools(&host);
        // Probes run in the TS's order, one at a time: `tgrep status`, `codegraph status`.
        let operational =
            scan_operational_tools(&host, cwd, config).cause(CauseId::DoctorMachineScans)?;
        let monorepo = scan_monorepo_drift(root, config, env).cause(CauseId::DoctorLocalScans)?;
        let workspace_link =
            scan_workspace_link(&host, root, config).cause(CauseId::DoctorWorkspaceScans)?;
        let dead_repos =
            scan_workspace_dead_repos(&host, root, config).cause(CauseId::DoctorWorkspaceScans)?;
        let gate = scan_quality_gate_readiness(root, config, &|binary| {
            has_binary(env, process_cwd, binary)
        })
        .cause(CauseId::DoctorAssetScans)?;
        let skill_dirs = doctor_skill_dirs(config).cause(CauseId::DoctorAssetScans)?;
        let empty_sections =
            scan_empty_user_sections(root, &skill_dirs, env).cause(CauseId::DoctorAssetScans)?;
        let triggerless =
            scan_triggerless_local_skills(root, config, env).cause(CauseId::DoctorAssetScans)?;
        let interpolation =
            scan_interpolation_artifacts(root, config).cause(CauseId::DoctorAssetScans)?;
        let backups = navori_core::backup::backup_root().cause(CauseId::DoctorMachineScans)?;
        let disk = scan_disk_usage(&host, root, &backups).cause(CauseId::DoctorMachineScans)?;
        let progress_size = scan_progress_size(root, DEFAULT_PROGRESS_THRESHOLD_BYTES);
        let global_claude_md = if engines.iter().any(|e| e == "claude") {
            scan_global_claude_md(&host, GLOBAL_CLAUDE_MD_SOFT_CAP_CHARS)
                .cause(CauseId::DoctorMachineScans)?
        } else {
            None
        };
        let render_pending = if claude_md_exists {
            pending_changes_or_unknown(root, config).cause(CauseId::DoctorAssetScans)?
        } else {
            None
        };
        // The second `codegraph status`, after every scan that renders pending changes.
        let codegraph_wiring =
            scan_codegraph_wiring(&host, cwd, config).cause(CauseId::DoctorMachineScans)?;
        let nested_worktrees = scan_nested_worktrees(root).cause(CauseId::DoctorAssetScans)?;

        // Closing notes (5e5c, part 1).
        let gitignore = scan_gitignore_harness(root, config).cause(CauseId::DoctorAssetScans)?;
        let prettier_ignore =
            scan_prettier_ignore(root, config).cause(CauseId::DoctorAssetScans)?;
        let git_hygiene =
            scan_git_hygiene(root, config, &RealRunner, env).cause(CauseId::DoctorGitScans)?;
        let doc_budget = scan_doc_budget(root, config, navori_core::STAMP_VERSION)
            .cause(CauseId::DoctorAssetScans)?;
        let distribution = scan_distribution(root, &config.data, &RealRunner, env)
            .cause(CauseId::DoctorGitScans)?;
        let workspace_drift =
            scan_workspace_drift(&host, root, config).cause(CauseId::DoctorWorkspaceScans)?;
        let stale_harness =
            scan_stale_harness(root, config, env).cause(CauseId::DoctorAssetScans)?;
        let workspace_full_harness = scan_workspace_full_harness(config);
        // `buildDoctorProvenance` runs on the text report too: its child processes are repeated, its
        // results (only `--json` prints them) dropped.
        let probes = run_provenance_probes(&host, cwd);
        let flat_skills = scan_flat_skills(root, &home().cause(CauseId::DoctorMachineScans)?, env)
            .cause(CauseId::DoctorAssetScans)?;
        let foreign_indexes = scan_foreign_skill_indexes(root).cause(CauseId::DoctorAssetScans)?;
        let global_leftovers =
            scan_global_layer_leftovers(&host).cause(CauseId::DoctorUserScopeScans)?;

        let progress = if member(member(Some(&config.data), "harness"), "sessionState")
            == Some(&JsValue::Bool(false))
        {
            None
        } else {
            let dir = match member(member(Some(&config.data), "progress"), "dir") {
                None | Some(JsValue::Undefined) => "progress".to_owned(),
                Some(JsValue::String(dir)) => dir.to_rust().cause(CauseId::DoctorConfigShape)?,
                Some(_) => return Err(Stop::Unmodeled(CauseId::DoctorConfigShape)),
            };
            let exists = Path::new(&format!("{cwd}/{dir}")).exists();
            Some((dir, exists))
        };
        Ok(Self {
            lang: config.lang(),
            agents_md: root.join("AGENTS.md").exists(),
            claude_dir: root.join(".claude").exists(),
            configured_engines: engines,
            claude_md: claude_md_exists,
            progress,
            markers,
            orphans,
            retired_assets,
            retired,
            excluded,
            verdict,
            preset: text(&config.data, "preset").cause(CauseId::DoctorConfigShape)?,
            preset_override,
            placeholder_name: is_placeholder_name(&name).then_some(name),
            name_mismatch,
            drifts,
            malformed,
            claude_hooks,
            legacy_agents,
            available_providers,
            model_profile,
            control_gaps,
            order,
            doc_budget,
            distribution,
            gitignore,
            prettier_ignore,
            git_hygiene,
            workspace_drift,
            stale_harness,
            workspace_full_harness,
            flat_skills,
            foreign_indexes,
            global_leftovers,
            missing_tools,
            pinned_drift,
            advisories,
            updates,
            capability_gaps,
            mcp,
            optional_tools,
            operational,
            gate,
            empty_sections,
            triggerless,
            interpolation,
            disk,
            progress_size,
            global_claude_md,
            render_pending,
            codegraph_wiring,
            nested_worktrees,
            monorepo,
            workspace_link,
            dead_repos,
            probes,
        })
    }
}

impl Extras {
    /// The scans only the text report reads; `None` delegates.
    pub(super) fn gather(
        cwd: &str,
        config: &Config,
        process_cwd: &Path,
        env: &[(OsString, OsString)],
        facts: &Facts,
    ) -> Option<Self> {
        let root = Path::new(cwd);
        let host = Host {
            env,
            process_cwd,
            runner: &RealRunner,
        };
        let local_skills = classify_local_skills(root, config).ok()?;
        let mut library_ids = project_strings(&config.data, "libraries")?;
        library_ids.extend(project_strings(&config.data, "extraLibraries")?);
        let audit_root = scan_audit_root_permissions(&host, current_uid()?).ok()?;
        // Native-only warnings (spec 0075 R4, R5, R13); a text clack cannot reproduce delegates.
        let gate_repeated = match &facts.verdict.native_hooks {
            Some(hooks) => scan_gate_repeated(config, &hooks.detection).ok()?,
            None => Vec::new(),
        };
        let heavy_fast = scan_heavy_fast_segments(config).ok()?;
        let obsolete_publisher_keys = scan_obsolete_publisher_keys(config);
        let critical_coverage = scan_critical_coverage(root, config, &RealRunner, env).ok()?;
        let unmeasurable = |text: &str| width(text).is_none();
        if gate_repeated.iter().any(|g| unmeasurable(&g.path))
            || heavy_fast.iter().any(|s| unmeasurable(s))
            || critical_coverage
                .as_ref()
                .is_some_and(|c| c.top.iter().any(|(entry, _)| unmeasurable(entry)))
        {
            return None;
        }
        let master_migrate = master_needs_migrate(root, &specs_dir(Some(config))?);
        let probe_extension = scan_probe_extension(&host).ok()?;
        let stale_global_cli =
            scan_stale_global_cli(&host, root, config, navori_core::STAMP_VERSION).ok()?;
        let js_launchers = scan_js_launcher_on_path(&host);
        let hooks = hooks_in_shell(env, process_cwd);
        let pi_health = scan_pi_health(&host, cwd, config).ok()?;
        let permission_modes = scan_permission_mode(root).ok()?;
        let foreign_harness = scan_foreign_harness(&host, cwd, config, None).ok()?;
        let claude_settings = if facts.global_leftovers.is_empty() {
            None
        } else {
            Some(format!("{}/settings.json", claude_user_dir(&host).ok()??))
        };
        Some(Self {
            local_skills,
            stale_libraries: unknown_libraries(&library_ids),
            audit_root,
            gate_repeated,
            heavy_fast,
            obsolete_publisher_keys,
            master_migrate,
            critical_coverage,
            probe_extension,
            stale_global_cli,
            js_launchers,
            hooks,
            pi_health,
            permission_modes,
            foreign_harness,
            claude_settings,
        })
    }
}
