//! `navori refresh` without its effects (spec 0068 M4): the pure half of `commands/refresh.ts`.
//!
//! The command re-detects the repo, compares it with the config (`diff_config`), writes the
//! accepted diffs into the RAW config object (`apply_diffs`) and re-renders. This module holds
//! everything that needs neither the disk nor the terminal: the diff, the gate and migration
//! reconciliation, the dead-key cleanup, the aggregate of a render plan and the text of each
//! report block. `plan_refresh` composes them into the facts the CLI prints and writes.
//!
//! The diff reads the PARSED config (`readConfig`: defaults injected, unknown keys dropped) while
//! `apply_diffs` writes into the RAW one (`JSON.parse` of the file), exactly as the TS does: the
//! `before` of `branchBase` is the parsed `"main"` default even when the file has no such key.

use crate::config::Config;
use crate::diagnose::detect::DetectedProject;
use crate::i18n::RefreshText;
use crate::init::{Say, ScannedWorkspace};
use crate::js_json::{JsObject, JsValue};
use crate::posix::js_trim;
use crate::render::block_plan::UpdateAvailable;
use crate::render::claude::ClaudeEnginePlan;
use crate::render::command::{ExtraEngine, RenderPlan};
use crate::render::context::Lang;
use crate::render::report::written;

/// Progress keys removed from the schema (#75); `refresh` cleans them when it rewrites config.
const DEAD_PROGRESS_KEYS: [&str; 2] = ["checkpointsDir", "archiveAfterDays"];

/// A `legacy → preferred` library migration, as `project.libraryMigrations` stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    /// The legacy dependency.
    pub legacy: String,
    /// The preferred successor(s).
    pub preferred: String,
    /// Domain prefix of the rendered rule.
    pub domain: String,
}

impl Migration {
    fn to_js(&self) -> JsValue {
        let mut object = JsObject::new();
        object.insert("legacy", JsValue::string(&self.legacy));
        object.insert("preferred", JsValue::string(&self.preferred));
        object.insert("domain", JsValue::string(&self.domain));
        JsValue::Object(object)
    }
}

/// One config field that detection would change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDiff {
    /// The dotted field name.
    pub field: &'static str,
    /// The value in the config, as the report prints it.
    pub before: String,
    /// The detected value, as the report prints it.
    pub after: String,
}

/// What `gateVerdict` decides for one quality-gate command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateVerdict {
    /// The repo gained steps (or the config has none): take the detected command.
    Adopt,
    /// The config's command is the user's decision.
    Keep,
}

/// Steps of a `&&`-chained gate command, trimmed, empties dropped.
#[must_use]
pub fn gate_steps(cmd: &str) -> Vec<String> {
    cmd.split("&&")
        .map(js_trim)
        .filter(|step| !step.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `sameSet`: equal length plus ONE-WAY membership (every element of `b` is in `a`). `[x, y]` vs
/// `[x, x]` is "same"; `[x, x]` vs `[x, y]` is not. Not set equality, by design of the TS.
#[must_use]
pub fn same_set(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && b.iter().all(|item| a.contains(item))
}

fn migration_key(m: &Migration) -> String {
    format!("{}|{}|{}", m.legacy, m.preferred, m.domain)
}

/// `sameMigrations`: the length and one-way membership of [`same_set`], over `legacy|preferred|domain`.
#[must_use]
pub fn same_migrations(a: &[Migration], b: &[Migration]) -> bool {
    let seen: Vec<String> = a.iter().map(migration_key).collect();
    a.len() == b.len() && b.iter().all(|m| seen.contains(&migration_key(m)))
}

/// `gateVerdict(current, detected)` (#588): adopt only when the config has no gate or its steps
/// are a proper subset of the detected ones.
#[must_use]
pub fn gate_verdict(current: Option<&str>, detected: &str) -> GateVerdict {
    let Some(current) = current.filter(|c| !js_trim(c).is_empty()) else {
        return GateVerdict::Adopt;
    };
    let cur = gate_steps(current);
    let det = gate_steps(detected);
    if same_set(&cur, &det) {
        return GateVerdict::Keep;
    }
    if cur.iter().all(|step| det.contains(step)) {
        GateVerdict::Adopt
    } else {
        GateVerdict::Keep
    }
}

/// The reconciled migrations and the config pairs the user overrode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedMigrations {
    /// Config entries first, then newly detected ones.
    pub merged: Vec<Migration>,
    /// Config pairs whose successor differs from detection on the same `legacy`.
    pub changed_overrides: Vec<Migration>,
}

/// `mergeLibraryMigrations` (#90): new detected pairs are adopted, hand-edited successors and
/// legacies no longer detected are kept.
#[must_use]
pub fn merge_library_migrations(current: &[Migration], detected: &[Migration]) -> MergedMigrations {
    let mut merged = Vec::new();
    let mut changed_overrides = Vec::new();
    for cur in current {
        merged.push(cur.clone());
        // `new Map(...)` keeps the LAST detected entry of a repeated `legacy`.
        let det = detected.iter().rev().find(|m| m.legacy == cur.legacy);
        if det.is_some_and(|d| d.preferred != cur.preferred || d.domain != cur.domain) {
            changed_overrides.push(cur.clone());
        }
    }
    for det in detected {
        if !current.iter().any(|cur| cur.legacy == det.legacy) {
            merged.push(det.clone());
        }
    }
    MergedMigrations {
        merged,
        changed_overrides,
    }
}

/// `deadProgressKeys(raw)`: which dead keys the on-disk `progress` still carries.
#[must_use]
pub fn dead_progress_keys(raw: &JsObject) -> Vec<&'static str> {
    match raw.get("progress") {
        Some(JsValue::Object(progress)) => DEAD_PROGRESS_KEYS
            .into_iter()
            .filter(|key| progress.has(key))
            .collect(),
        _ => Vec::new(),
    }
}

/// `unconfiguredEngines(current, detected)` (#588): engines whose output is on disk but that
/// `config.engines` does not declare.
#[must_use]
pub fn unconfigured_engines(configured: &[String], existing: &[&str]) -> Vec<String> {
    existing
        .iter()
        .filter(|engine| !configured.iter().any(|c| c == **engine))
        .map(|engine| (*engine).to_owned())
        .collect()
}

fn object(value: Option<&JsValue>) -> Option<&JsObject> {
    match value {
        Some(JsValue::Object(object)) => Some(object),
        _ => None,
    }
}

fn text(object: Option<&JsObject>, key: &str) -> Option<String> {
    match object?.get(key) {
        Some(JsValue::String(value)) => value.to_rust(),
        _ => None,
    }
}

fn strings(value: Option<&JsValue>) -> Vec<String> {
    match value {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(s) => s.to_rust(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn migrations(value: Option<&JsValue>) -> Vec<Migration> {
    let Some(JsValue::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let object = object(Some(item))?;
            Some(Migration {
                legacy: text(Some(object), "legacy")?,
                preferred: text(Some(object), "preferred")?,
                domain: text(Some(object), "domain")?,
            })
        })
        .collect()
}

fn detected_migrations(detected: &DetectedProject) -> Vec<Migration> {
    detected
        .migrations
        .iter()
        .map(|m| Migration {
            legacy: m.legacy.clone(),
            preferred: m.preferred.clone(),
            domain: m.domain.to_owned(),
        })
        .collect()
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".to_owned()
    } else {
        items.join(", ")
    }
}

fn format_migrations(items: &[Migration]) -> String {
    if items.is_empty() {
        return "(none)".to_owned();
    }
    items
        .iter()
        .map(|m| format!("{}→{}", m.legacy, m.preferred))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `diffConfig(current, detected)`: `current` is the PARSED config (`readConfig`'s data).
#[must_use]
pub fn diff_config(current: &JsValue, detected: &DetectedProject) -> Vec<ConfigDiff> {
    let root = object(Some(current));
    let mut out = Vec::new();

    let preset = text(root, "preset").unwrap_or_default();
    if preset != detected.suggested_preset && detected.suggested_preset != "custom" {
        out.push(ConfigDiff {
            field: "preset",
            before: preset,
            after: detected.suggested_preset.clone(),
        });
    }

    if let Some(gate) = &detected.quality_gate {
        let current_gate = object(root.and_then(|r| r.get("qualityGate")));
        for (field, key, after) in [
            ("qualityGate.fast", "fast", &gate.fast),
            ("qualityGate.full", "full", &gate.full),
        ] {
            let current_value = text(current_gate, key);
            let before = current_value.clone().unwrap_or_else(|| "(none)".to_owned());
            if before != *after
                && gate_verdict(current_value.as_deref(), after) == GateVerdict::Adopt
            {
                out.push(ConfigDiff {
                    field,
                    before,
                    after: after.clone(),
                });
            }
        }
    }

    if let Some(base) = detected.branch_base.as_deref().filter(|b| !b.is_empty()) {
        let before = text(root, "branchBase");
        if before.as_deref() != Some(base) {
            out.push(ConfigDiff {
                field: "branchBase",
                before: before.unwrap_or_else(|| "undefined".to_owned()),
                after: base.to_owned(),
            });
        }
    }

    if let Some(manager) = detected.package_manager.filter(|m| !m.is_empty()) {
        let before = text(root, "packageManager");
        if before.as_deref() != Some(manager) {
            out.push(ConfigDiff {
                field: "packageManager",
                before: before.unwrap_or_else(|| "(none)".to_owned()),
                after: manager.to_owned(),
            });
        }
    }

    let project = object(root.and_then(|r| r.get("project")));
    let current_libs = strings(project.and_then(|p| p.get("libraries")));
    if !same_set(&current_libs, &detected.libraries) {
        out.push(ConfigDiff {
            field: "project.libraries",
            before: list_or_none(&current_libs),
            after: list_or_none(&detected.libraries),
        });
    }

    let current_migs = migrations(project.and_then(|p| p.get("libraryMigrations")));
    let merged = merge_library_migrations(&current_migs, &detected_migrations(detected)).merged;
    if !same_migrations(&current_migs, &merged) {
        out.push(ConfigDiff {
            field: "project.libraryMigrations",
            before: format_migrations(&current_migs),
            after: format_migrations(&merged),
        });
    }

    let language = detected.stack.language.as_str();
    if language != "unknown" {
        let current_language = text(project, "codeLanguage");
        if current_language.as_deref() != Some(language) {
            out.push(ConfigDiff {
                field: "project.codeLanguage",
                before: current_language.unwrap_or_else(|| "(none)".to_owned()),
                after: language.to_owned(),
            });
        }
    }
    out
}

/// `withProject(current, patch)` assigned back to `raw.project`: the raw project (or `{}`) with
/// `patch` laid over it, existing keys keeping their position.
fn set_project(raw: &mut JsObject, patch: Vec<(&str, JsValue)>) {
    let mut project = object(raw.get("project")).cloned().unwrap_or_default();
    for (key, value) in patch {
        project.insert(key, value);
    }
    raw.insert("project", JsValue::Object(project));
}

/// `applyDiffs(raw, detected, diffs)`: writes the diffs into the RAW config (mutates `raw`).
pub fn apply_diffs(raw: &mut JsObject, detected: &DetectedProject, diffs: &[ConfigDiff]) {
    for diff in diffs {
        match diff.field {
            "preset" => raw.insert("preset", JsValue::string(&detected.suggested_preset)),
            "qualityGate.fast" | "qualityGate.full" => {
                // Per FIELD (#588): `fast` and `full` are decided independently.
                let key = if diff.field == "qualityGate.fast" {
                    "fast"
                } else {
                    "full"
                };
                let mut gate = object(raw.get("qualityGate")).cloned().unwrap_or_default();
                gate.insert(key, JsValue::string(&diff.after));
                raw.insert("qualityGate", JsValue::Object(gate));
            }
            "branchBase" => {
                if let Some(base) = &detected.branch_base {
                    raw.insert("branchBase", JsValue::string(base));
                }
            }
            "packageManager" => {
                if let Some(manager) = detected.package_manager {
                    raw.insert("packageManager", JsValue::string(manager));
                }
            }
            "project.libraries" => {
                // Full replacement, not a merge (#345): the field is derived from detection.
                let libraries = detected
                    .libraries
                    .iter()
                    .map(|l| JsValue::string(l))
                    .collect();
                set_project(raw, vec![("libraries", JsValue::Array(libraries))]);
            }
            "project.libraryMigrations" => {
                // The reconciled merge, recomputed from `raw` for the same deterministic result.
                let current =
                    migrations(object(raw.get("project")).and_then(|p| p.get("libraryMigrations")));
                let merged =
                    merge_library_migrations(&current, &detected_migrations(detected)).merged;
                let items = merged.iter().map(Migration::to_js).collect();
                set_project(raw, vec![("libraryMigrations", JsValue::Array(items))]);
            }
            "project.codeLanguage" => set_project(
                raw,
                vec![(
                    "codeLanguage",
                    JsValue::string(detected.stack.language.as_str()),
                )],
            ),
            _ => {}
        }
    }
}

/// One file `aggregateRender` lists as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedWrite {
    /// Path relative to the root.
    pub path: String,
    /// The render status.
    pub status: &'static str,
    /// `root`, `root · <engine>`, `<workspace>` or `<workspace> · <engine>`.
    pub scope: String,
}

/// `aggregateRender(result)`: the root's Claude engine and extra engines, then each workspace's,
/// flattened into single lists. The ignore files are not part of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Aggregated {
    /// Files the render would write or delete.
    pub writes: Vec<AggregatedWrite>,
    /// How many files the render keeps because of the user's edits.
    pub conflicts: usize,
    /// Managed blocks with a newer version available.
    pub updates: Vec<UpdateAvailable>,
    /// Blocks written by a newer navori.
    pub downgrades: Vec<UpdateAvailable>,
}

fn add_engine(out: &mut Aggregated, scope: &str, claude: Option<&ClaudeEnginePlan>) {
    if let Some(claude) = claude {
        for (path, status) in written(claude) {
            out.writes.push(AggregatedWrite {
                path: path.to_owned(),
                status,
                scope: scope.to_owned(),
            });
        }
        out.conflicts += claude.skipped.len();
    }
}

fn add_extras(out: &mut Aggregated, scope: &str, extras: &[ExtraEngine]) {
    for extra in extras {
        for (path, status) in extra.written() {
            out.writes.push(AggregatedWrite {
                path: path.to_owned(),
                status,
                scope: format!("{scope} · {}", extra.engine),
            });
        }
        out.conflicts += extra.skipped().len();
    }
}

/// `aggregateRender(result)` over a native plan: root first (engine, extras), then each
/// workspace in config order.
#[must_use]
pub fn aggregate(plan: &RenderPlan) -> Aggregated {
    let mut out = Aggregated::default();
    add_engine(&mut out, "root", plan.claude.as_ref());
    add_extras(&mut out, "root", &plan.extra_engines);
    if let Some(claude) = &plan.claude {
        out.updates.extend(claude.updates_available.iter().cloned());
        out.downgrades.extend(claude.downgrades.iter().cloned());
    }
    for ws in &plan.workspaces {
        add_engine(&mut out, &ws.name, ws.claude.as_ref());
        add_extras(&mut out, &ws.name, &ws.extra_engines);
        if let Some(claude) = &ws.claude {
            out.updates.extend(claude.updates_available.iter().cloned());
            out.downgrades.extend(claude.downgrades.iter().cloned());
        }
    }
    out
}

/// `refreshWorkspaceScopes(raw, cwd)`: re-homes each declared workspace's `libraries` and
/// `libraryMigrations` onto what its own `package.json` ships (`scanned` is
/// `scanMonorepoWorkspaces(cwd)`). Mutates `raw`; returns whether any entry changed. A workspace
/// whose path is no longer scanned is left as it is. `None` when an entry is not an object, which
/// the TS would trip over.
#[must_use]
pub fn refresh_workspace_scopes(raw: &mut JsObject, scanned: &[ScannedWorkspace]) -> Option<bool> {
    let Some(JsValue::Object(monorepo)) = raw.get_mut("monorepo") else {
        return Some(false);
    };
    let Some(JsValue::Array(workspaces)) = monorepo.get_mut("workspaces") else {
        return Some(false);
    };
    let mut changed = false;
    for entry in workspaces.iter_mut() {
        let JsValue::Object(ws) = entry else {
            return None;
        };
        let path = text(Some(ws), "path");
        // `new Map(...)` keeps the LAST scanned entry of a repeated path.
        let Some(det) = path
            .as_deref()
            .and_then(|p| scanned.iter().rev().find(|s| s.path == p))
        else {
            continue;
        };
        let cur_libs = strings(ws.get("libraries"));
        if !same_set(&cur_libs, &det.libraries) {
            if det.libraries.is_empty() {
                ws.remove("libraries");
            } else {
                let items = det.libraries.iter().map(|l| JsValue::string(l)).collect();
                ws.insert("libraries", JsValue::Array(items));
            }
            changed = true;
        }
        let cur_migs = migrations(ws.get("libraryMigrations"));
        let det_migs: Vec<Migration> = det
            .migrations
            .iter()
            .map(|m| Migration {
                legacy: m.legacy.clone(),
                preferred: m.preferred.clone(),
                domain: m.domain.to_owned(),
            })
            .collect();
        if !same_migrations(&cur_migs, &det_migs) {
            if det_migs.is_empty() {
                ws.remove("libraryMigrations");
            } else {
                let items = det_migs.iter().map(Migration::to_js).collect();
                ws.insert("libraryMigrations", JsValue::Array(items));
            }
            changed = true;
        }
    }
    Some(changed)
}

/// The facts of a run that both the report and the writes read.
#[derive(Debug, Clone, PartialEq)]
pub struct RefreshPlan {
    /// The config language.
    pub lang: Lang,
    /// The drift between the config and detection.
    pub diffs: Vec<ConfigDiff>,
    /// Dead `progress` keys the file still carries.
    pub dead_keys: Vec<&'static str>,
    /// `refreshWorkspaceScopes` changed a workspace entry.
    pub ws_scopes_changed: bool,
    /// `diffs.length > 0 || deadKeys.length > 0 || wsScopesChanged`.
    pub will_write_config: bool,
    /// The three `log.info` notices before the preview, in order.
    pub infos: Vec<String>,
    /// The raw config after `$schema` removal, the diffs and the dead keys; `Some` when the
    /// config will be written.
    pub new_raw: Option<JsObject>,
}

/// Plans a run: `config` is the parsed config, `raw` the file's own object, `scanned` is
/// `scanMonorepoWorkspaces(cwd)` (read only when the raw config declares workspaces). `None`
/// when a workspace entry is not an object (the TS throws on it).
#[must_use]
pub fn plan_refresh(
    config: &Config,
    raw: &JsObject,
    detected: &DetectedProject,
    scanned: &[ScannedWorkspace],
) -> Option<RefreshPlan> {
    let mut scoped = raw.clone();
    let ws_scopes_changed = refresh_workspace_scopes(&mut scoped, scanned)?;
    let raw = &scoped;
    let lang = config.lang();
    let tu = RefreshText(lang);
    let root = object(Some(&config.data));
    let project = object(root.and_then(|r| r.get("project")));
    let diffs = diff_config(&config.data, detected);
    let dead_keys = dead_progress_keys(raw);
    let mut infos = Vec::new();

    let current_migs = migrations(project.and_then(|p| p.get("libraryMigrations")));
    let det_migs = detected_migrations(detected);
    let overrides = merge_library_migrations(&current_migs, &det_migs).changed_overrides;
    if !overrides.is_empty() {
        let detail = overrides
            .iter()
            .map(|m| {
                let suggestion = det_migs
                    .iter()
                    .rev()
                    .find(|d| d.legacy == m.legacy)
                    .map(|d| {
                        format!(
                            " {}",
                            tu.detected_migration_suggestion(&d.legacy, &d.preferred)
                        )
                    })
                    .unwrap_or_default();
                format!("{}→{}{suggestion}", m.legacy, m.preferred)
            })
            .collect::<Vec<_>>()
            .join(", ");
        infos.push(tu.manual_migration_override(&detail));
    }

    let configured = strings(root.and_then(|r| r.get("engines")));
    let unconfigured = unconfigured_engines(&configured, &detected.existing_engines);
    if !unconfigured.is_empty() {
        infos.push(tu.unconfigured_engines(&unconfigured.join(", ")));
    }

    if let Some(gate) = &detected.quality_gate {
        let current_gate = object(root.and_then(|r| r.get("qualityGate")));
        let kept: Vec<String> = [("fast", &gate.fast), ("full", &gate.full)]
            .into_iter()
            .filter(|(key, det)| {
                let cur = text(current_gate, key);
                cur.as_deref() != Some(det.as_str())
                    && gate_verdict(cur.as_deref(), det) == GateVerdict::Keep
            })
            .map(|(key, _)| format!("qualityGate.{key}"))
            .collect();
        if !kept.is_empty() {
            infos.push(tu.quality_gate_kept(&kept.join(", ")));
        }
    }

    let will_write_config = !diffs.is_empty() || !dead_keys.is_empty() || ws_scopes_changed;
    let new_raw = will_write_config.then(|| {
        let mut next = raw.clone();
        next.remove("$schema");
        apply_diffs(&mut next, detected, &diffs);
        if !dead_keys.is_empty()
            && let Some(JsValue::Object(progress)) = next.get_mut("progress")
        {
            for key in &dead_keys {
                progress.remove(key);
            }
        }
        next
    });
    Some(RefreshPlan {
        lang,
        diffs,
        dead_keys,
        ws_scopes_changed,
        will_write_config,
        infos,
        new_raw,
    })
}

impl RefreshPlan {
    /// The preview shows nothing to do: no config write and nothing the render would change.
    #[must_use]
    pub fn up_to_date(&self, agg: &Aggregated) -> bool {
        !self.will_write_config
            && agg.writes.is_empty()
            && agg.conflicts == 0
            && agg.downgrades.is_empty()
    }

    /// The report between the notices and the question (`refresh.ts:486-525`), plain text.
    #[must_use]
    pub fn preview_says(&self, agg: &Aggregated) -> Vec<Say> {
        let tu = RefreshText(self.lang);
        let mut says = Vec::new();
        if self.diffs.is_empty() {
            if !self.ws_scopes_changed {
                says.push(Say::Info(tu.config_in_sync().to_owned()));
            }
        } else {
            let lines: Vec<String> = self
                .diffs
                .iter()
                .map(|d| format!("  ~ {}: {} → {}", d.field, d.before, d.after))
                .collect();
            says.push(Say::Info(
                tu.config_drift(self.diffs.len(), &lines.join("\n")),
            ));
        }
        if self.ws_scopes_changed {
            says.push(Say::Info(tu.rehomed_libraries().to_owned()));
        }
        if !self.dead_keys.is_empty() {
            says.push(Say::Info(tu.dead_progress_keys(&self.dead_keys.join(", "))));
        }
        if !agg.writes.is_empty() {
            let shown: Vec<String> = agg
                .writes
                .iter()
                .take(12)
                .map(|w| format!("  ⇡ [{}] {} ({})", w.scope, w.path, w.status))
                .collect();
            let more = if agg.writes.len() > 12 {
                format!("\n  {}", tu.more_files(agg.writes.len() - 12))
            } else {
                String::new()
            };
            says.push(Say::Info(tu.files_to_update(
                agg.writes.len(),
                &shown.join("\n"),
                &more,
            )));
        }
        if !agg.updates.is_empty() {
            let lines: Vec<String> = agg
                .updates
                .iter()
                .map(|u| {
                    format!(
                        "  ⇡ {}  ({}  {} → {})",
                        u.id, u.source, u.from_version, u.to_version
                    )
                })
                .collect();
            says.push(Say::Info(
                tu.managed_updates(agg.updates.len(), &lines.join("\n")),
            ));
        }
        if agg.conflicts > 0 {
            says.push(Say::Warn(tu.conflicts(agg.conflicts)));
        }
        says
    }

    /// Whether `--dry-run` adds the library preview note: `project.libraries` is among the diffs.
    #[must_use]
    pub fn libraries_drift(&self) -> bool {
        self.diffs.iter().any(|d| d.field == "project.libraries")
    }
}

#[cfg(test)]
mod tests;
