//! `navori init --yes|--recommended|--full` (`commands/init.ts` auto path, spec 0068 M2): the pure
//! plan of what the TS prints and writes, and the builders it needs.
//!
//! `init` writes the config it refuses to run over (`configExists`), so every branch the port does
//! not reproduce must be decided BEFORE the first output or effect. The command therefore works in
//! two phases: the CLI gathers facts read-only, [`plan_auto_init`] turns them into a [`Plan`] (a
//! delegation, an early stop, or the ordered [`Step`]s), and only then does the CLI run the steps,
//! printing in segments between the effects so a mid-run failure never leaves a transcript that
//! claims more than was done. Output that depends on an effect (the render summary, the
//! `.prettierignore` result) is built from that effect's result, not planned up front.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::config;
use crate::diagnose::detect::{ClaudeInfra, DetectedProject, Language, QualityGate};
use crate::diagnose::doctor_local::{
    EXTERNAL_PROVIDER_SETUP_RECIPE_URL, PROVIDERS_WITH_SETUP_RECIPE, is_placeholder_name,
};
use crate::diagnose::doctor_machine::{ExternalToolCapabilityGap, MissingExternalTool};
use crate::fs::{Fs, FsError, Syscall, node_message};
use crate::i18n::{Doctor, Init};
use crate::js_json::{JsObject, JsValue};
use crate::render::command::RenderPlan;
use crate::render::context::Lang;
use crate::render::library_skills::ActiveMigration;
use crate::render::report::written;
use crate::workspace::patterns::Unmodeled;
use crate::workspace::registry::Workspace;

pub mod migrate;
pub mod prompts;
pub mod wizard;

/// `ALWAYS_ON_PLUGINS`: enabled on every init, in every mode.
pub const ALWAYS_ON: [&str; 1] = ["engram"];

/// `FULL_PLUGIN_EXCLUSIONS`: measured opt-ins `--full` leaves out.
const FULL_PLUGIN_EXCLUSIONS: [&str; 1] = ["codegraph"];

/// `RECOMMENDED_MODELS`, in the TS key order.
const RECOMMENDED_MODELS: [(&str, &str); 7] = [
    ("orchestrator", "opus"),
    ("implementer", "sonnet"),
    ("reviewer", "sonnet"),
    ("scout", "sonnet"),
    ("auditor", "sonnet"),
    ("scribe", "haiku"),
    ("architect", "opus"),
];

/// `RECOMMENDED_EFFORT`, in the TS key order.
const RECOMMENDED_EFFORT: [(&str, &str); 7] = [
    ("orchestrator", "xhigh"),
    ("implementer", "medium"),
    ("reviewer", "medium"),
    ("scout", "medium"),
    ("auditor", "medium"),
    ("scribe", "low"),
    ("architect", "xhigh"),
];

/// The body of the pre-commit hook (`writePreCommitHook`).
pub const HOOK_BODY: &str = "#!/usr/bin/env sh\n# navori pre-commit drift gate — scaffolded by 'navori init' (opt-in).\n# Bypass with: git commit --no-verify\nif command -v navori >/dev/null 2>&1; then\n  navori doctor --strict || exit 1\nelif command -v npx >/dev/null 2>&1; then\n  npx --no-install navori doctor --strict || exit 1\nfi\n";

/// The flags of a native `init`, after `--lang` is normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoFlags {
    /// `--full` (implies `recommended`).
    pub full: bool,
    /// `--recommended` or `--full`.
    pub recommended: bool,
    /// `--scan-monorepo`.
    pub scan_monorepo: bool,
    /// `normalizeLang(--lang) ?? "es"`.
    pub lang: Lang,
    /// `args.render !== false`: `--no-render` skips the render and the `.prettierignore` write.
    pub render: bool,
    /// `--pre-commit-hook`: the hook is written without asking (`--full` implies it).
    pub pre_commit_hook: bool,
}

/// How `init` found the workspace whose defaults it inherits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceFact {
    /// No `--workspace` and no workspace lists this repo.
    None,
    /// `--workspace <arg>` loaded.
    Explicit {
        /// The name as passed.
        arg: String,
        /// The manifest.
        workspace: Workspace,
    },
    /// `--workspace <arg>` names a workspace that does not exist on this machine.
    ExplicitMissing(String),
    /// Exactly one workspace lists this repo.
    Inferred {
        /// The workspace directory name (`findWorkspacesForPath`).
        dir: String,
        /// The manifest.
        workspace: Workspace,
    },
    /// More than one workspace lists this repo.
    Ambiguous(Vec<String>),
}

/// `DetectedWorkspace`: one scanned monorepo workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedWorkspace {
    /// `name`.
    pub name: String,
    /// `path`, relative to the root.
    pub path: String,
    /// `suggestedPreset`.
    pub suggested_preset: String,
    /// `framework`, shown by the interactive overview.
    pub framework: Option<&'static str>,
    /// `libraries`.
    pub libraries: Vec<String>,
    /// `migrations`.
    pub migrations: Vec<ActiveMigration>,
}

/// Everything the plan reads, gathered read-only.
#[derive(Debug, Clone)]
pub struct Facts<'a> {
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: &'a str,
    /// `detectProject(cwd)`.
    pub detected: &'a DetectedProject,
    /// The workspace defaults, if any.
    pub workspace: WorkspaceFact,
    /// `listKnownPluginIds()`; read only under `--full`.
    pub known_plugin_ids: &'a [String],
    /// `isGitHubRepo(cwd)`; read only under `--recommended` without `--full`.
    pub is_github: bool,
    /// `suggestTestsForNewCode(cwd, detected.stack.test)`; read only under `--recommended`/`--full`.
    pub tests_for_new_code: Option<&'static str>,
    /// `scanMonorepoWorkspaces(cwd)`, present when the scan runs (`--scan-monorepo` or `--full`
    /// on a monorepo).
    pub scanned: Option<&'a [ScannedWorkspace]>,
}

/// What the machine scans found for the plugins the config enables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probes {
    /// `scanMissingExternalTools`.
    pub missing: Vec<MissingExternalTool>,
    /// `scanExternalToolCapabilities`.
    pub gaps: Vec<ExternalToolCapabilityGap>,
}

/// One thing the TS prints through clack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Say {
    /// `p.intro(brand("init"))`.
    Intro,
    /// `p.log.info`.
    Info(String),
    /// `p.log.warn`.
    Warn(String),
    /// `p.log.success`.
    Success(String),
    /// `p.log.error`.
    Error(String),
    /// `p.log.message`.
    Message(String),
    /// `p.note(body, title)`.
    Note {
        /// The title.
        title: String,
        /// The text, already laid out by `kv`.
        body: String,
    },
    /// `p.cancel` followed by `process.exit(1)`.
    Cancel(String),
    /// `p.outro`.
    Outro(String),
}

/// One step of a run, in the TS order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Print.
    Say(Say),
    /// `writeConfig`.
    WriteConfig,
    /// `registerRepoSafe`.
    Register,
    /// `renderInline`: the render applied to the repo, then its summary.
    Render,
    /// `writePrettierIgnoreInline`.
    PrettierIgnore,
    /// `offerPreCommitHook` with `force` (`--full`).
    Hook,
}

/// A run the native subset accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// The `navori.config.json` text `writeConfig` writes.
    pub config_text: String,
    /// `detected.name`.
    pub name: String,
    /// The engines the config carries.
    pub engines: Vec<String>,
    /// The wizard language (`--lang`).
    pub lang: Lang,
}

/// What [`plan_auto_init`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Only the TS reproduces this branch; the reason is for tests and logs. Nothing was printed
    /// or written.
    Delegate(&'static str),
    /// The command ends with exit code 1 after printing these (the last one is a cancel).
    Stop(Vec<Say>),
    /// Run the steps.
    Run(Box<Run>),
}

/// `kv(rows)` without color.
fn kv(rows: &[(&str, String)]) -> String {
    let width = rows.iter().map(|(key, _)| key.len()).max().unwrap_or(0);
    rows.iter()
        .map(|(key, value)| format!("  {key:<width$} : {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `formatInfraSummary(infra, lang)`.
#[must_use]
pub fn format_infra_summary(infra: &ClaudeInfra, lang: Lang) -> String {
    let tr = Init(lang);
    let mut rows: Vec<(&str, String)> = Vec::new();
    if !infra.agent_files.is_empty() {
        rows.push((
            ".claude/agents/",
            format!(
                "{} ({})",
                infra.agent_files.join(", "),
                infra.agent_files.len()
            ),
        ));
    }
    if !infra.skill_files.is_empty() {
        let preview = infra
            .skill_files
            .iter()
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let more = if infra.skill_files.len() > 3 {
            format!(" (+{} more)", infra.skill_files.len() - 3)
        } else {
            String::new()
        };
        rows.push((
            ".claude/skills/",
            format!("{preview}{more} ({})", infra.skill_files.len()),
        ));
    }
    if infra.has_settings {
        rows.push((".claude/settings.json", tr.present().to_owned()));
    }
    if infra.has_local_settings {
        rows.push((
            ".claude/settings.local.json",
            tr.present_gitignored().to_owned(),
        ));
    }
    if infra.has_claude_md {
        rows.push(("CLAUDE.md", tr.present().to_owned()));
    }
    if infra.has_agents_md {
        rows.push(("AGENTS.md", tr.present().to_owned()));
    }
    if infra.has_checkpoints_md {
        rows.push(("CHECKPOINTS.md", tr.present().to_owned()));
    }
    if infra.has_feature_list {
        rows.push(("feature_list.json", tr.present().to_owned()));
    }
    if infra.progress_files > 0 {
        rows.push(("progress/", tr.files_count(infra.progress_files)));
    }
    if infra.specs_dirs > 0 {
        rows.push(("specs/", tr.features_count(infra.specs_dirs)));
    }
    kv(&rows)
}

/// `formatDetectionSummary(d, lang, inferredWorkspace)`.
#[must_use]
pub fn format_detection_summary(
    d: &DetectedProject,
    lang: Lang,
    inferred_workspace: Option<&str>,
) -> String {
    let tr = Init(lang);
    let from =
        |source: Option<&str>| source.map_or_else(String::new, |s| format!("  {}", tr.from(s)));
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(workspace) = inferred_workspace {
        rows.push((
            "workspace",
            format!("{workspace}{}", from(Some("workspace"))),
        ));
    }
    rows.push((
        "name",
        match d.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("{name}{}", from(d.sources.name)),
            None => tr.not_detected_ask().to_owned(),
        },
    ));
    rows.push((
        "branchBase",
        match d.branch_base.as_deref().filter(|base| !base.is_empty()) {
            Some(base) => format!("{base}{}", from(d.sources.branch_base)),
            None => format!("main  {}", tr.default_no_git()),
        },
    ));
    rows.push((
        "engines",
        if d.existing_engines.is_empty() {
            format!("claude  {}", tr.default_nothing())
        } else {
            format!("{}  {}", d.existing_engines.join(", "), tr.found_in_repo())
        },
    ));
    if d.stack.language != Language::Unknown {
        rows.push(("stack lang", d.stack.language.as_str().to_owned()));
    }
    for (key, value) in [
        ("framework", d.stack.framework),
        ("ui", d.stack.ui),
        ("forms", d.stack.forms),
        ("state", d.stack.state),
        ("test", d.stack.test),
    ] {
        if let Some(value) = value {
            rows.push((key, value.to_owned()));
        }
    }
    if let Some(manager) = d.package_manager {
        rows.push((
            "packageManager",
            format!("{manager}{}", from(d.sources.package_manager)),
        ));
    }
    if let Some(monorepo) = &d.monorepo {
        rows.push((
            "monorepo",
            format!("{}  {}", monorepo.tool, tr.from(monorepo.source)),
        ));
    }
    rows.push((
        "preset",
        format!("{}  {}", d.suggested_preset, tr.suggested()),
    ));
    rows.push(("asset lang", format!("es  {}", tr.asset_default_es())));
    if let Some(gate) = &d.quality_gate {
        rows.push((
            "qualityGate",
            format!("{}  {}", gate.full, tr.from_scripts()),
        ));
    }
    kv(&rows)
}

/// `formatWorkspaceSummary(ws, lang)`.
#[must_use]
pub fn format_workspace_summary(ws: &Workspace, lang: Lang) -> String {
    let tr = Init(lang);
    let d = &ws.defaults;
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(base) = d.branch_base.as_deref().filter(|v| !v.is_empty()) {
        rows.push(("branchBase", base.to_owned()));
    }
    if let Some(commits) = d.commits.as_deref().filter(|v| !v.is_empty()) {
        rows.push(("commits", commits.to_owned()));
    }
    if let Some(language) = ws.language.as_deref().filter(|v| !v.is_empty()) {
        rows.push(("language", language.to_owned()));
    }
    if let Some(engines) = d.engines.as_ref().filter(|e| !e.is_empty()) {
        rows.push(("engines", engines.join(", ")));
    }
    if !d.plugins.is_empty() {
        let enabled: Vec<&str> = d
            .plugins
            .iter()
            .filter(|(_, on)| *on)
            .map(|(id, _)| id.as_str())
            .collect();
        let value = if enabled.is_empty() {
            tr.none_enabled().to_owned()
        } else {
            enabled.join(", ")
        };
        rows.push(("plugins", value));
    }
    if rows.is_empty() {
        return format!("  {}", tr.ws_no_defaults());
    }
    kv(&rows)
}

/// `buildRecommendedQualityGate(detected)`: `tsc --noEmit` through the package manager's runner
/// for a TypeScript project, nothing otherwise.
#[must_use]
pub fn recommended_quality_gate(d: &DetectedProject) -> Option<QualityGate> {
    if d.stack.language != Language::Ts {
        return None;
    }
    let command = match d.package_manager {
        Some("npm") => "npx tsc --noEmit".to_owned(),
        manager => format!("{} tsc --noEmit", manager.unwrap_or("pnpm")),
    };
    Some(QualityGate {
        fast: command.clone(),
        full: command,
    })
}

/// `resolveDefaultEngines(wsEngines, existingEngines)`.
#[must_use]
pub fn resolve_default_engines(
    workspace_engines: Option<&[String]>,
    existing: &[&str],
) -> Vec<String> {
    if let Some(engines) = workspace_engines.filter(|e| !e.is_empty()) {
        return engines.to_vec();
    }
    if existing.is_empty() {
        return vec!["claude".to_owned()];
    }
    let mut engines: Vec<String> = existing.iter().map(|e| (*e).to_owned()).collect();
    if !engines.iter().any(|e| e == "claude") {
        engines.insert(0, "claude".to_owned());
    }
    engines
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> JsValue {
    JsValue::Array(items.into_iter().map(JsValue::string).collect())
}

fn pairs(entries: &[(&str, &str)]) -> JsValue {
    let mut object = JsObject::new();
    for (key, value) in entries {
        object.insert(*key, JsValue::string(value));
    }
    JsValue::Object(object)
}

fn enabled(on: bool) -> JsValue {
    let mut object = JsObject::new();
    object.insert("enabled", JsValue::Bool(on));
    JsValue::Object(object)
}

/// `buildFullPlugins(pluginIds)`: every known plugin but the exclusions, in the given order.
#[must_use]
pub fn full_plugins(plugin_ids: &[String]) -> Vec<String> {
    plugin_ids
        .iter()
        .filter(|id| !FULL_PLUGIN_EXCLUSIONS.contains(&id.as_str()))
        .cloned()
        .collect()
}

/// `buildRecommendedProject(detected, cwd)`; `tests_for_new_code` is
/// `suggestTestsForNewCode(cwd, detected.stack.test)`.
#[must_use]
pub fn recommended_project(d: &DetectedProject, tests_for_new_code: Option<&str>) -> JsObject {
    let mut project = JsObject::new();
    project.insert("legacyPaths", JsValue::Array(Vec::new()));
    project.insert("criticalAreas", JsValue::Array(Vec::new()));
    if let Some(runner) = d.stack.test {
        project.insert("testRunner", JsValue::string(runner));
    }
    if let Some(policy) = tests_for_new_code {
        project.insert("testsForNewCode", JsValue::string(policy));
    }
    project
}

/// `buildFullProject(detected, cwd)`: the recommended baseline plus the strict posture. An
/// existing `testsForNewCode` keeps its place and takes `always`, as the object spread does.
#[must_use]
pub fn full_project(d: &DetectedProject, tests_for_new_code: Option<&str>) -> JsObject {
    let mut project = recommended_project(d, tests_for_new_code);
    project.insert("posture", JsValue::string("production"));
    project.insert("reviewRigor", JsValue::string("strict"));
    project.insert("testsForNewCode", JsValue::string("always"));
    project
}

/// `buildWorkspaceEntry(detected, rootPreset, preset)`: the preset is stored only when it differs
/// from the root's.
#[must_use]
pub fn workspace_entry(scanned: &ScannedWorkspace, root_preset: &str, preset: &str) -> JsValue {
    let mut entry = JsObject::new();
    entry.insert("name", JsValue::string(&scanned.name));
    entry.insert("path", JsValue::string(&scanned.path));
    if !preset.is_empty() && preset != root_preset {
        entry.insert("preset", JsValue::string(preset));
    }
    if !scanned.libraries.is_empty() {
        entry.insert(
            "libraries",
            strings(scanned.libraries.iter().map(String::as_str)),
        );
    }
    if !scanned.migrations.is_empty() {
        let migrations = scanned
            .migrations
            .iter()
            .map(|m| {
                let mut object = JsObject::new();
                object.insert("legacy", JsValue::string(&m.legacy));
                object.insert("preferred", JsValue::string(&m.preferred));
                object.insert("domain", JsValue::string(m.domain));
                JsValue::Object(object)
            })
            .collect();
        entry.insert("libraryMigrations", JsValue::Array(migrations));
    }
    JsValue::Object(entry)
}

/// The text the `monorepoDetectedYes` line lists: `found.map(w => w.path).join(", ")`.
fn scanned_paths(found: &[ScannedWorkspace]) -> String {
    found
        .iter()
        .map(|w| w.path.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `formatMissingBinaryHow(tool, tr, td)`.
#[must_use]
pub fn missing_binary_how(tool: &MissingExternalTool, lang: Lang) -> String {
    let (tr, td) = (Init(lang), Doctor(lang));
    let non_empty =
        |text: &Option<String>| text.as_deref().filter(|t| !t.is_empty()).map(str::to_owned);
    let install = non_empty(&tool.install);
    if let Some(install) = install.as_ref().filter(|i| !i.contains('\n')) {
        return match non_empty(&tool.post_install) {
            Some(post) => format!("{install} && {post}"),
            None => install.clone(),
        };
    }
    if let Some(docs) = non_empty(&tool.install_docs) {
        return td.external_tool_docs_how(&docs);
    }
    if install.is_some() {
        return tr.binaries_multiline_install_hint().to_owned();
    }
    td.external_tool_fallback_how().to_owned()
}

/// `reportMissingBinaries` + `reportExternalToolCapabilityGaps`: the warnings for what `probes`
/// found, in the TS order.
pub fn probe_says(probes: &Probes, full: bool, lang: Lang) -> Vec<Say> {
    let (tr, td) = (Init(lang), Doctor(lang));
    let mut says = Vec::new();
    if !probes.missing.is_empty() {
        if full {
            let list = probes
                .missing
                .iter()
                .map(|m| m.binary.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            says.push(Say::Warn(tr.full_binaries_to_install(&list)));
            if probes
                .missing
                .iter()
                .any(|m| PROVIDERS_WITH_SETUP_RECIPE.contains(&m.plugin_id.as_str()))
            {
                says.push(Say::Info(
                    tr.external_provider_setup_hint(EXTERNAL_PROVIDER_SETUP_RECIPE_URL),
                ));
            }
        } else {
            let list = probes
                .missing
                .iter()
                .map(|m| format!("{} ({})", m.binary, missing_binary_how(m, lang)))
                .collect::<Vec<_>>()
                .join(", ");
            says.push(Say::Warn(tr.binaries_to_install(&list)));
        }
    }
    for gap in &probes.gaps {
        let how = gap
            .install
            .as_deref()
            .unwrap_or_else(|| td.external_tool_fallback_how());
        says.push(Say::Warn(td.external_tool_capability_gap_row(
            &gap.binary,
            &gap.missing.join(", "),
            &gap.min_version,
            how,
        )));
    }
    says
}

/// The stops that precede everything else: a missing directory, then a config that exists. The
/// TS ends there (exit 1) before it reads anything else, so the CLI asks this first.
#[must_use]
pub fn early_stop(
    lang: Lang,
    cwd: &str,
    dir_exists: bool,
    config_exists: bool,
) -> Option<Vec<Say>> {
    let tr = Init(lang);
    if !dir_exists {
        return Some(vec![Say::Intro, Say::Cancel(tr.dir_not_found(cwd))]);
    }
    config_exists.then(|| {
        vec![
            Say::Intro,
            Say::Cancel(tr.config_exists(&format!("{cwd}/navori.config.json"))),
        ]
    })
}

/// `plan_auto_init` without the config: how the repo's own `CLAUDE.md`, `AGENTS.md` and settings
/// change what `init` does.
fn adoption(infra: &ClaudeInfra, lang: Lang, says: &mut Vec<Say>) -> bool {
    let tr = Init(lang);
    if !infra.present {
        return false;
    }
    if !infra.foreign_harness {
        says.push(Say::Info(tr.existing_infra_merge().to_owned()));
        return false;
    }
    says.push(Say::Warn(tr.existing_infra_yes_mode().to_owned()));
    says.push(Say::Note {
        title: tr.files_found_title().to_owned(),
        body: format_infra_summary(infra, lang),
    });
    true
}

/// The `monorepo` block of `buildMonorepoBlock` (auto branch), with the info line it prints when
/// the scan found workspaces.
fn monorepo_block(
    d: &DetectedProject,
    scanned: Option<&[ScannedWorkspace]>,
    lang: Lang,
    says: &mut Vec<Say>,
) -> Option<JsValue> {
    let monorepo = d.monorepo.as_ref()?;
    let mut block = JsObject::new();
    block.insert("enabled", JsValue::Bool(true));
    block.insert("tool", JsValue::string(monorepo.tool));
    let mut workspaces = Vec::new();
    if let Some(found) = scanned.filter(|found| !found.is_empty()) {
        workspaces = found
            .iter()
            .map(|w| workspace_entry(w, &d.suggested_preset, &w.suggested_preset))
            .collect();
        says.push(Say::Info(
            Init(lang).monorepo_detected_yes(found.len(), &scanned_paths(found)),
        ));
    }
    block.insert("workspaces", JsValue::Array(workspaces));
    Some(JsValue::Object(block))
}

/// Plans the auto path of `init` (`--yes`, `--recommended`, `--full`).
///
/// `probe` answers `scanMissingExternalTools` and `scanExternalToolCapabilities` for the plugins
/// the config will enable; `Err` means a manifest only the TS loads, so the plan delegates.
#[must_use]
pub fn plan_auto_init(
    facts: &Facts<'_>,
    flags: &AutoFlags,
    probe: &mut dyn FnMut(&JsValue) -> Result<Probes, Unmodeled>,
) -> Plan {
    let lang = flags.lang;
    let tr = Init(lang);
    let d = facts.detected;
    let mut steps: Vec<Step> = Vec::new();
    let mut says = vec![Say::Intro];

    let coexist = adoption(&d.claude_infra, lang, &mut says);

    let (workspace, config_workspace, inferred): (Option<&Workspace>, Option<&str>, Option<&str>) =
        match &facts.workspace {
            WorkspaceFact::None => (None, None, None),
            WorkspaceFact::ExplicitMissing(name) => {
                says.push(Say::Cancel(tr.workspace_not_found_init(name)));
                return Plan::Stop(says);
            }
            WorkspaceFact::Explicit { arg, workspace } => {
                (Some(workspace), Some(arg.as_str()), None)
            }
            WorkspaceFact::Inferred { dir, workspace } => {
                (Some(workspace), Some(dir.as_str()), Some(dir.as_str()))
            }
            WorkspaceFact::Ambiguous(names) => {
                says.push(Say::Warn(tr.workspace_ambiguous(names)));
                (None, None, None)
            }
        };
    if let Some(workspace) = workspace {
        says.push(Say::Note {
            title: tr.workspace_defaults_title(&workspace.name),
            body: format_workspace_summary(workspace, lang),
        });
    }

    says.push(Say::Note {
        title: tr.detected_title().to_owned(),
        body: format_detection_summary(d, lang, inferred),
    });
    if let Some(gap) = &d.suggested_preset_gap {
        says.push(Say::Warn(tr.preset_gap_notice(gap)));
    }
    if let Some(name) = d.name.as_deref().filter(|n| !n.is_empty())
        && is_placeholder_name(name)
    {
        says.push(Say::Warn(tr.placeholder_name_notice(name)));
    }
    let Some(name) = d.name.as_deref().filter(|n| !n.is_empty()) else {
        says.push(Say::Cancel(tr.detection_failed_yes().to_owned()));
        return Plan::Stop(says);
    };

    let defaults = workspace.map(|w| &w.defaults);
    let engines = resolve_default_engines(
        defaults.and_then(|d| d.engines.as_deref()),
        &d.existing_engines,
    );
    let branch_base = defaults
        .and_then(|d| d.branch_base.as_deref())
        .or(d.branch_base.as_deref())
        .unwrap_or("main");
    let pr_target = defaults
        .and_then(|d| d.pr_target.as_deref())
        .filter(|v| !v.is_empty());
    let commits = defaults
        .and_then(|d| d.commits.as_deref())
        .filter(|v| !v.is_empty());
    let language = workspace
        .and_then(|w| w.language.as_deref())
        .unwrap_or(match lang {
            Lang::Es => "es",
            Lang::En => "en",
        });

    // Merge order: workspace defaults are org policy and win over the mode-driven extras.
    let extra: Vec<String> = if flags.full {
        full_plugins(facts.known_plugin_ids)
    } else if flags.recommended && facts.is_github {
        vec!["gh".to_owned()]
    } else {
        Vec::new()
    };
    let mut plugins = JsObject::new();
    for id in ALWAYS_ON {
        plugins.insert(id, enabled(true));
    }
    for id in &extra {
        plugins.insert(id.as_str(), enabled(true));
    }
    if let Some(defaults) = defaults {
        for (id, on) in &defaults.plugins {
            plugins.insert(id.as_str(), enabled(*on));
        }
    }

    says.push(Say::Info(tr.plugins_always_on(&ALWAYS_ON.join(", "))));
    if flags.full {
        says.push(Say::Info(tr.full_mode_enabled().to_owned()));
    } else if flags.recommended && !extra.is_empty() {
        says.push(Say::Info(tr.rec_plugins_enabled(&extra.join(", "))));
    }
    let monorepo = monorepo_block(d, facts.scanned, lang, &mut says);

    let fallback_gate = if flags.recommended {
        d.quality_gate
            .clone()
            .or_else(|| recommended_quality_gate(d))
    } else {
        d.quality_gate.clone()
    };
    let mut project = if flags.full {
        full_project(d, facts.tests_for_new_code)
    } else if flags.recommended {
        recommended_project(d, facts.tests_for_new_code)
    } else {
        JsObject::new()
    };
    project.insert("libraries", strings(d.libraries.iter().map(String::as_str)));
    let migrations = d
        .migrations
        .iter()
        .map(|m| {
            pairs(&[
                ("legacy", &m.legacy),
                ("preferred", &m.preferred),
                ("domain", m.domain),
            ])
        })
        .collect();
    project.insert("libraryMigrations", JsValue::Array(migrations));
    project.insert("codeLanguage", JsValue::string(d.stack.language.as_str()));

    if !engines.iter().any(|e| e == "claude") {
        says.push(Say::Warn(tr.claude_engine_missing_warning().to_owned()));
    }

    let mut input = JsObject::new();
    input.insert("name", JsValue::string(name));
    if let Some(workspace) = config_workspace {
        input.insert("workspace", JsValue::string(workspace));
    }
    input.insert("engines", strings(engines.iter().map(String::as_str)));
    input.insert("preset", JsValue::string(&d.suggested_preset));
    input.insert("language", JsValue::string(language));
    input.insert("branchBase", JsValue::string(branch_base));
    if let Some(target) = pr_target {
        input.insert("prTarget", JsValue::string(target));
    }
    if let Some(commits) = commits {
        input.insert("commits", JsValue::string(commits));
    }
    if let Some(gate) = &fallback_gate {
        input.insert(
            "qualityGate",
            pairs(&[("fast", &gate.fast), ("full", &gate.full)]),
        );
    }
    if let Some(manager) = d.package_manager {
        input.insert("packageManager", JsValue::string(manager));
    }
    if flags.recommended {
        input.insert("models", pairs(&RECOMMENDED_MODELS));
        input.insert("effort", pairs(&RECOMMENDED_EFFORT));
    }
    let plugins = JsValue::Object(plugins);
    input.insert("plugins", plugins.clone());
    input.insert("project", JsValue::Object(project));
    if let Some(monorepo) = monorepo {
        input.insert("monorepo", monorepo);
    }
    let config_text = match config::write_config(&input) {
        Ok(text) => text,
        Err(_) => return Plan::Delegate("config does not validate"),
    };

    let probes = match probe(&plugins) {
        Ok(probes) => probes,
        Err(Unmodeled) => return Plan::Delegate("plugin manifest only the TS loads"),
    };

    let config_path = format!("{}/navori.config.json", facts.cwd);
    steps.extend(says.into_iter().map(Step::Say));
    steps.push(Step::WriteConfig);
    steps.push(Step::Say(Say::Success(tr.wrote_config(&config_path))));
    steps.push(Step::Register);
    if flags.recommended
        && d.quality_gate.is_none()
        && let Some(gate) = &fallback_gate
    {
        steps.push(Step::Say(Say::Info(
            tr.quality_gate_fallback_applied(&gate.fast),
        )));
    }
    steps.extend(
        probe_says(&probes, flags.full, lang)
            .into_iter()
            .map(Step::Say),
    );
    if fallback_gate.is_none() {
        steps.push(Step::Say(Say::Warn(
            tr.quality_gate_not_detected().to_owned(),
        )));
    }
    if coexist {
        steps.push(Step::Say(Say::Outro(
            tr.done_existing_untouched().to_owned(),
        )));
    } else {
        if flags.render {
            steps.push(Step::Render);
            steps.push(Step::PrettierIgnore);
        }
        if flags.full || flags.pre_commit_hook {
            steps.push(Step::Hook);
        }
        steps.push(Step::Say(Say::Outro(tr.done().to_owned())));
    }
    Plan::Run(Box::new(Run {
        steps,
        config_text,
        name: name.to_owned(),
        engines,
        lang,
    }))
}

/// `printRenderSummary(result)` over the applied render: the line counting the `CLAUDE.md` blocks,
/// then the engine files, skips and warnings. Not localized, as in the TS.
#[must_use]
pub fn render_summary(plan: &RenderPlan, cwd: &str) -> Vec<Say> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    if let Some(claude) = &plan.claude {
        for (_, status) in &claude.claude_md_entries {
            let status = status.as_str();
            match counts.iter_mut().find(|(s, _)| *s == status) {
                Some((_, n)) => *n += 1,
                None => counts.push((status, 1)),
            }
        }
    }
    let count = |status: &str| {
        counts
            .iter()
            .find(|(s, _)| *s == status)
            .map_or(0, |(_, n)| *n)
    };
    let mut parts = Vec::new();
    for (status, label) in [
        ("created", "created"),
        ("updated", "updated"),
        ("user-modified-skipped", "conflict"),
        ("removed-condition-false", "removed"),
        ("unchanged", "unchanged"),
    ] {
        if count(status) > 0 {
            parts.push(format!("{} {label}", count(status)));
        }
    }
    let summary = if parts.is_empty() {
        String::new()
    } else {
        format!(" \u{2014} {}", parts.join(", "))
    };
    let file_path = format!("{cwd}/CLAUDE.md");
    let mut says = vec![if plan.claude_changed() {
        Say::Success(format!("Rendered {file_path}{summary}"))
    } else {
        Say::Info(format!("No render needed{summary}"))
    }];
    if let Some(claude) = &plan.claude {
        let files: Vec<&str> = written(claude)
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| *path != "CLAUDE.md")
            .collect();
        if !files.is_empty() {
            let lines = files
                .iter()
                .take(12)
                .map(|path| format!("  + {path}"))
                .collect::<Vec<_>>()
                .join("\n");
            let more = if files.len() > 12 {
                format!("\n  \u{2026} +{} more", files.len() - 12)
            } else {
                String::new()
            };
            says.push(Say::Message(format!("Files written:\n{lines}{more}")));
        }
        for skipped in &claude.skipped {
            says.push(Say::Warn(format!(
                "Skipped {}: {}",
                skipped.rel_path, skipped.reason
            )));
        }
        for warning in &claude.warnings {
            says.push(Say::Warn(warning.clone()));
        }
    }
    says
}

/// Where `writePreCommitHook` would write, decided read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookTarget {
    /// No `.git`: `offerPreCommitHook` returns without a word.
    NoGit,
    /// The path chain is not a plain directory chain, so the TS may throw after everything else
    /// was written: only the TS reproduces it.
    Delegate(&'static str),
    /// The hook goes here.
    Path {
        /// Absolute path.
        path: PathBuf,
        /// `relative(cwd, hookPath)`, as the messages print it.
        rel: String,
    },
}

/// Decides the hook target of `--full` (`offerPreCommitHook` with `force`): `.git` present, then
/// `.husky/pre-commit` when `.husky` exists, else `.git/hooks/pre-commit`. The whole chain must
/// be plain: `.husky` (or `.git`) a directory, `.git/hooks` absent or a directory, the target
/// absent or a regular file. Anything else (a linked worktree's `.git` file, say) makes the TS
/// throw from `mkdirSync` after it has written the config and rendered.
#[must_use]
pub fn plan_hook(cwd: &Path) -> HookTarget {
    let is_dir = |path: &Path| fs::metadata(path).is_ok_and(|m| m.is_dir());
    if !cwd.join(".git").exists() {
        return HookTarget::NoGit;
    }
    let husky = cwd.join(".husky");
    let (dir, rel_dir) = if husky.exists() {
        if !is_dir(&husky) {
            return HookTarget::Delegate(".husky is not a directory");
        }
        (husky, ".husky")
    } else {
        let git = cwd.join(".git");
        if !is_dir(&git) {
            return HookTarget::Delegate(".git is not a directory");
        }
        let hooks = git.join("hooks");
        match fs::symlink_metadata(&hooks) {
            Ok(_) if !is_dir(&hooks) => {
                return HookTarget::Delegate(".git/hooks is not a directory");
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return HookTarget::Delegate(".git/hooks cannot be inspected");
            }
            _ => {}
        }
        (hooks, ".git/hooks")
    };
    let path = dir.join("pre-commit");
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        _ => return HookTarget::Delegate("the pre-commit hook path is not a regular file"),
    }
    HookTarget::Path {
        path,
        rel: format!("{rel_dir}/pre-commit"),
    }
}

/// What [`write_hook`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookWrite {
    /// The hook was written.
    Written,
    /// A hook already existed and was left alone.
    Exists,
}

/// `writePreCommitHook`'s write: never overwrites (checked now, not at plan time), `mkdir -p`,
/// atomic write, `0755` best effort.
///
/// # Errors
/// [`FsError`] where the TS throws (`mkdirSync` or `writeFileAtomic`).
pub fn write_hook(fs_: &mut dyn Fs, path: &Path) -> Result<HookWrite, FsError> {
    if path.exists() {
        return Ok(HookWrite::Exists);
    }
    if let Some(dir) = path.parent() {
        fs_.mkdir_all(dir).map_err(|error| FsError {
            message: node_message(&error, Syscall::Mkdir, dir, None),
        })?;
    }
    crate::fs::write_file_atomic(fs_, path, HOOK_BODY)?;
    let _ = fs_.chmod(path, 0o755);
    Ok(HookWrite::Written)
}

/// The `PrettierIgnoreResult` of `writePrettierIgnoreInline` as the line it prints.
#[must_use]
pub fn prettier_ignore_say(
    lang: Lang,
    skipped_reason: Option<&str>,
    unchanged: bool,
    entries: &[String],
) -> Say {
    let tr = Init(lang);
    if skipped_reason.is_some_and(|reason| !reason.is_empty()) {
        Say::Warn(tr.prettier_ignore_skipped().to_owned())
    } else if unchanged {
        Say::Info(crate::i18n::prettier_ignore_already_covered(lang).to_owned())
    } else {
        Say::Success(tr.prettier_ignore_written(&entries.join(", ")))
    }
}

/// `hasTestSuite(cwd)`: a bounded walk for at least one test file, or a non-empty test directory.
#[must_use]
pub fn has_test_suite(cwd: &Path) -> bool {
    const SKIP: [&str; 9] = [
        "node_modules",
        ".git",
        "dist",
        "build",
        "coverage",
        ".next",
        ".venv",
        "vendor",
        "target",
    ];
    const TEST_DIRS: [&str; 4] = ["__tests__", "test", "tests", "spec"];
    static TEST_FILE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"\.(?:test|spec)\.[cm]?[jt]sx?$|^test_.*\.py$|.*_test\.(?:py|go|rs)$").ok()
    });

    fn has_any_file(dir: &Path, depth: u32) -> bool {
        if depth > 3 {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_file() || (kind.is_dir() && has_any_file(&entry.path(), depth + 1)) {
                return true;
            }
        }
        false
    }

    fn walk(dir: &Path, depth: u32, test_file: &Regex) -> bool {
        if depth > 4 {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir).and_then(|e| e.collect::<Result<Vec<_>, _>>()) else {
            return false;
        };
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if SKIP.contains(&name.as_str()) {
                    continue;
                }
                let path = entry.path();
                if (TEST_DIRS.contains(&name.as_str()) && has_any_file(&path, 0))
                    || walk(&path, depth + 1, test_file)
                {
                    return true;
                }
            } else if test_file.is_match(&name) {
                return true;
            }
        }
        false
    }

    TEST_FILE
        .as_ref()
        .is_some_and(|test_file| walk(cwd, 0, test_file))
}

/// `suggestTestsForNewCode(cwd, runner)`: `always` with a suite behind the runner,
/// `when-applicable` without one, nothing without a runner.
#[must_use]
pub fn suggest_tests_for_new_code(cwd: &Path, runner: Option<&str>) -> Option<&'static str> {
    runner?;
    Some(if has_test_suite(cwd) {
        "always"
    } else {
        "when-applicable"
    })
}

#[cfg(test)]
mod tests;
