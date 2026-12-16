//! The pure half of `init`'s interactive wizard (`commands/init.ts`, spec 0068 M3): what the
//! questions offer, the config preview and the config object built from the answers. The prompts
//! themselves, and every effect, live in the CLI.

use crate::diagnose::detect::{ClaudeInfra, DetectedProject, QualityGate};
use crate::i18n::Init;
use crate::js_json::{JsObject, JsValue};
use crate::render::context::Lang;

use super::{
    ALWAYS_ON, RECOMMENDED_EFFORT, RECOMMENDED_MODELS, ScannedWorkspace, enabled, kv, pairs,
    strings,
};

/// `ENGINE_OPTIONS`: `(value, label)` of the engines the wizard offers.
pub const ENGINE_OPTIONS: [(&str, &str); 6] = [
    ("claude", "Claude Code (.claude/)"),
    (
        "agents-md",
        "AGENTS.md (universal — Cursor / Codex / Gemini read it)",
    ),
    ("codex", "Codex (full — agents, skills, hooks, MCP)"),
    ("cursor", "Cursor (.cursor/rules/)"),
    ("copilot", "Copilot (.github/copilot-instructions.md)"),
    (
        "pi",
        "Pi (.pi/ — extension, agents, hooks; requires Pi >= 1.4.0)",
    ),
];

/// How `chooseAdoptionMode` starts, from what detection found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptionNeed {
    /// No harness of the user's: fresh mode, no output.
    Fresh,
    /// Only `CLAUDE.md`, `AGENTS.md` or settings: render merges into them (one info line).
    Merge,
    /// A foreign harness: warn, show the files and ask coexist or replace.
    Choose,
}

/// The branch of `chooseAdoptionMode` a repo takes.
#[must_use]
pub fn adoption_need(infra: &ClaudeInfra) -> AdoptionNeed {
    if !infra.present {
        AdoptionNeed::Fresh
    } else if !infra.foreign_harness {
        AdoptionNeed::Merge
    } else {
        AdoptionNeed::Choose
    }
}

/// `/^[a-z0-9][a-z0-9-]*$/`.
#[must_use]
pub fn is_kebab(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The validator of the project-name prompt: the raw input is judged as the default it becomes
/// when empty (clack 1.x validates before applying `defaultValue`). `None` is valid.
#[must_use]
pub fn name_error(lang: Lang, raw: &str, default: &str) -> Option<String> {
    let value = if raw.is_empty() { default } else { raw };
    (!is_kebab(value)).then(|| Init(lang).must_be_kebab().to_owned())
}

/// `tscCommandFor(pm)`.
fn tsc_command(package_manager: Option<&str>) -> String {
    match package_manager {
        Some("npm") => "npx tsc --noEmit".to_owned(),
        manager => format!("{} tsc --noEmit", manager.unwrap_or("pnpm")),
    }
}

/// `fastGatePromptOptions`: the suggestion is both the placeholder and the default of the fast
/// gate prompt.
#[must_use]
pub fn fast_gate_suggestion(current: Option<&str>, package_manager: Option<&str>) -> String {
    current.map_or_else(|| tsc_command(package_manager), str::to_owned)
}

/// What the quality-gate prompts return, applied to the previous gate: a pair with a blank half
/// keeps the previous one.
#[must_use]
pub fn apply_gate_answers(
    previous: Option<QualityGate>,
    fast: &str,
    full: &str,
) -> Option<QualityGate> {
    let (fast, full) = (crate::posix::js_trim(fast), crate::posix::js_trim(full));
    if fast.is_empty() || full.is_empty() {
        previous
    } else {
        Some(QualityGate {
            fast: fast.to_owned(),
            full: full.to_owned(),
        })
    }
}

/// The values the first "what do you want to change" multiselect shows next to each field.
#[derive(Debug, Clone)]
pub struct AdjustContext<'a> {
    /// `detected.name`.
    pub detected_name: Option<&'a str>,
    /// `defaultLanguage`.
    pub default_language: &'a str,
    /// `inferredWorkspaceName`.
    pub inferred_workspace: Option<&'a str>,
    /// `defaultEngines`.
    pub default_engines: &'a [String],
    /// `detected.suggestedPreset`.
    pub preset: &'a str,
    /// `defaultBranchBase`.
    pub default_branch_base: &'a str,
    /// `detected.qualityGate`.
    pub quality_gate: Option<&'a QualityGate>,
}

/// The `(value, label)` options of the first adjustments multiselect.
#[must_use]
pub fn adjust_options(ctx: &AdjustContext<'_>, lang: Lang) -> Vec<(&'static str, String)> {
    let tr = Init(lang);
    let name = match ctx.detected_name {
        Some(name) => format!("{} ({name})", tr.label_project_name()),
        None => format!("{} {}", tr.label_project_name(), tr.not_detected_paren()),
    };
    let workspace = match ctx.inferred_workspace {
        Some(name) => format!("{} ({name})", tr.label_workspace()),
        None => tr.label_workspace().to_owned(),
    };
    let gate = match ctx.quality_gate {
        Some(gate) => format!("{} ({})", tr.label_quality_gate(), gate.full),
        None => format!("{} {}", tr.label_quality_gate(), tr.not_detected_paren()),
    };
    vec![
        ("name", name),
        (
            "language",
            format!(
                "{} ({} — {})",
                tr.label_language(),
                ctx.default_language,
                tr.default_paren()
            ),
        ),
        ("workspace", workspace),
        (
            "engines",
            format!(
                "{} ({})",
                tr.label_engines(),
                ctx.default_engines.join(", ")
            ),
        ),
        ("preset", format!("{} ({})", tr.label_preset(), ctx.preset)),
        (
            "branchBase",
            format!("{} ({})", tr.label_branch_base(), ctx.default_branch_base),
        ),
        ("qualityGate", gate),
    ]
}

/// The `(value, label)` options of the preview loop's "what to adjust" select.
#[must_use]
pub fn edit_options(lang: Lang) -> Vec<(&'static str, String)> {
    let tr = Init(lang);
    vec![
        ("name", tr.edit_field(tr.label_project_name())),
        ("language", tr.edit_field(tr.label_language())),
        ("engines", tr.edit_field(tr.label_engines())),
        ("preset", tr.edit_field(tr.label_preset())),
        ("branchBase", tr.edit_field(tr.label_branch_base())),
        ("qualityGate", tr.edit_field(tr.label_quality_gate())),
        ("plugins", tr.edit_field("plugins")),
        ("__back", tr.back_to_preview().to_owned()),
    ]
}

/// `PreviewState`.
#[derive(Debug, Clone)]
pub struct PreviewState<'a> {
    /// `name`.
    pub name: &'a str,
    /// `workspace`.
    pub workspace: Option<&'a str>,
    /// `engines`.
    pub engines: &'a [String],
    /// `preset`.
    pub preset: &'a str,
    /// `language`.
    pub language: &'a str,
    /// `branchBase`.
    pub branch_base: &'a str,
    /// `qualityGate`.
    pub quality_gate: Option<&'a QualityGate>,
    /// `plugins`: the ids picked.
    pub plugins: &'a [String],
}

/// `buildConfigPreview(state, lang)` without color: the rows of the summary note.
#[must_use]
pub fn config_preview(state: &PreviewState<'_>, lang: Lang) -> String {
    let tr = Init(lang);
    let mut rows: Vec<(&str, String)> = Vec::new();
    rows.push((
        "name",
        if state.name.is_empty() {
            tr.not_detected_paren().to_owned()
        } else {
            state.name.to_owned()
        },
    ));
    if let Some(workspace) = state.workspace {
        rows.push(("workspace", workspace.to_owned()));
    }
    rows.push(("language", state.language.to_owned()));
    rows.push(("engines", state.engines.join(", ")));
    rows.push(("preset", state.preset.to_owned()));
    rows.push(("branchBase", state.branch_base.to_owned()));
    if let Some(gate) = state.quality_gate {
        rows.push(("qualityGate.fast", gate.fast.clone()));
        rows.push(("qualityGate.full", gate.full.clone()));
    }
    rows.push((
        "plugins",
        if state.plugins.is_empty() {
            tr.plugins_none().to_owned()
        } else {
            state.plugins.join(", ")
        },
    ));
    kv(&rows)
}

/// `buildPluginsConfig(ids)`: `{ id: { enabled: true } }` in pick order.
#[must_use]
pub fn plugins_config(ids: &[String]) -> Vec<(String, bool)> {
    ids.iter().map(|id| (id.clone(), true)).collect()
}

/// `{ ...ALWAYS_ON_PLUGINS, ...wsPlugins, ...pluginsConfig }`: later entries overwrite the value
/// of an earlier one in place.
#[must_use]
pub fn merged_plugins(workspace: &[(String, bool)], picked: &[(String, bool)]) -> JsObject {
    let mut plugins = JsObject::new();
    for id in ALWAYS_ON {
        plugins.insert(id, enabled(true));
    }
    for (id, on) in workspace.iter().chain(picked) {
        plugins.insert(id.as_str(), enabled(*on));
    }
    plugins
}

/// The facts of the repo the config carries besides the answers.
#[derive(Debug, Clone)]
pub struct WizardAnswers<'a> {
    /// The project name (answered or detected).
    pub name: &'a str,
    /// The workspace, if any.
    pub workspace: Option<&'a str>,
    /// The engines.
    pub engines: &'a [String],
    /// The preset.
    pub preset: &'a str,
    /// The asset language.
    pub language: &'a str,
    /// The base branch.
    pub branch_base: &'a str,
    /// `defaultPrTarget`, from the workspace defaults.
    pub pr_target: Option<&'a str>,
    /// `defaultCommits`, from the workspace defaults.
    pub commits: Option<&'a str>,
    /// The quality gate.
    pub quality_gate: Option<&'a QualityGate>,
    /// `mergedPlugins`.
    pub plugins: &'a JsObject,
    /// The collected project answers, in the order they were asked.
    pub project: &'a JsObject,
    /// The `monorepo` block, if the repo is one.
    pub monorepo: Option<JsValue>,
}

/// The object `writeConfig` receives (`init.ts:849-876`), in the TS key order.
#[must_use]
pub fn wizard_config(detected: &DetectedProject, answers: &WizardAnswers<'_>) -> JsObject {
    let mut input = JsObject::new();
    input.insert("name", JsValue::string(answers.name));
    if let Some(workspace) = answers.workspace {
        input.insert("workspace", JsValue::string(workspace));
    }
    input.insert(
        "engines",
        strings(answers.engines.iter().map(String::as_str)),
    );
    input.insert("preset", JsValue::string(answers.preset));
    input.insert("language", JsValue::string(answers.language));
    input.insert("branchBase", JsValue::string(answers.branch_base));
    if let Some(target) = answers.pr_target {
        input.insert("prTarget", JsValue::string(target));
    }
    if let Some(commits) = answers.commits {
        input.insert("commits", JsValue::string(commits));
    }
    if let Some(gate) = answers.quality_gate {
        input.insert(
            "qualityGate",
            pairs(&[("fast", &gate.fast), ("full", &gate.full)]),
        );
    }
    if let Some(manager) = detected.package_manager {
        input.insert("packageManager", JsValue::string(manager));
    }
    input.insert("models", pairs(&RECOMMENDED_MODELS));
    input.insert("effort", pairs(&RECOMMENDED_EFFORT));
    if !answers.plugins.is_empty() {
        input.insert("plugins", JsValue::Object(answers.plugins.clone()));
    }
    let mut project = answers.project.clone();
    project.insert(
        "libraries",
        strings(detected.libraries.iter().map(String::as_str)),
    );
    let migrations = detected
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
    project.insert(
        "codeLanguage",
        JsValue::string(detected.stack.language.as_str()),
    );
    input.insert("project", JsValue::Object(project));
    if let Some(monorepo) = &answers.monorepo {
        input.insert("monorepo", monorepo.clone());
    }
    input
}

/// The `monorepo` block: `enabled`, `tool`, then the workspace entries.
#[must_use]
pub fn monorepo_block(tool: &str, workspaces: Vec<JsValue>) -> JsValue {
    let mut block = JsObject::new();
    block.insert("enabled", JsValue::Bool(true));
    block.insert("tool", JsValue::string(tool));
    block.insert("workspaces", JsValue::Array(workspaces));
    JsValue::Object(block)
}

/// The `monorepo` block of a monorepo the scan found no workspaces in, or the user declined.
#[must_use]
pub fn empty_monorepo_block(tool: &str) -> JsValue {
    monorepo_block(tool, Vec::new())
}

/// The message the interactive `buildMonorepoBlock` prints before it asks: the title, then one
/// line per scanned workspace (`  · path [framework] → suggestedPreset`), plain text.
#[must_use]
pub fn monorepo_overview(found: &[ScannedWorkspace], lang: Lang) -> String {
    let lines: Vec<String> = found
        .iter()
        .map(|w| {
            let framework = w.framework.map_or(String::new(), |f| format!(" [{f}]"));
            format!(
                "  \u{b7} {}{framework} \u{2192} {}",
                w.path, w.suggested_preset
            )
        })
        .collect();
    format!(
        "{}\n{}",
        Init(lang).monorepo_detected_title(),
        lines.join("\n")
    )
}
