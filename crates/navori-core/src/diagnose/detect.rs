//! Port of `detectProject` (`lib/diagnose/detect.ts`) and `detectClaudeInfra`
//! (`lib/assets/claude-infra.ts`): everything the TS infers about one directory (spec 0068 M1).
//!
//! [`detect_project`] returns the whole `DetectedProject`; [`detect_scan`] returns the part
//! `navori scan` reads of it (spec 0060 T23) without the git branch probes and the harness
//! inventory. Both rest on the same core, so they cannot disagree.
//!
//! The port covers a directory whose `package.json` is a JSON object (or absent, or unreadable),
//! beside any of `pyproject.toml`, the Python fallbacks (`requirements*.txt`, `Pipfile`,
//! `setup.py`, loose `.py` files) and `Cargo.toml`. A `package.json` [`js_json::parse`] declines
//! (it cannot tell malformed JSON, which the TS reads as no manifest, from JSON it does not
//! model), dependency maps that are not plain objects of strings, a non-string `packageManager`,
//! and text that is not UTF-8 are [`Unmodeled`]: the caller delegates. `git` runs through a
//! [`ProcessRunner`] (D42).
//!
//! [`js_json::parse`]: crate::js_json::parse

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::integrity::is_js_whitespace;
use crate::js_json::{JsObject, JsValue};
use crate::platform::os_str;
use crate::posix::js_trim;
use crate::process::{Env, ProcessRunner, Request};
use crate::render::library_skills::{
    ActiveMigration, detect_library_skills, detect_migrations, migration_dep_names,
};
use crate::render::presets::preset_exists;
use crate::workspace::patterns::{Unmodeled, collect_workspace_patterns, read_json};

/// `StackInfo.language`; the TS also lists `go`, which no detection produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// `ts`.
    Ts,
    /// `js`.
    Js,
    /// `python`.
    Python,
    /// `rust`.
    Rust,
    /// `unknown`.
    Unknown,
}

impl Language {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ts => "ts",
            Self::Js => "js",
            Self::Python => "python",
            Self::Rust => "rust",
            Self::Unknown => "unknown",
        }
    }
}

/// `StackInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackInfo {
    /// `language`.
    pub language: Language,
    /// `framework`.
    pub framework: Option<&'static str>,
    /// `ui`.
    pub ui: Option<&'static str>,
    /// `forms`.
    pub forms: Option<&'static str>,
    /// `state`.
    pub state: Option<&'static str>,
    /// `test`.
    pub test: Option<&'static str>,
    /// `worker`.
    pub worker: Option<&'static str>,
    /// `deps`, deduplicated in first-seen order.
    pub deps: Vec<String>,
}

/// `MonorepoInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monorepo {
    /// `tool`.
    pub tool: &'static str,
    /// `source`.
    pub source: &'static str,
}

/// `QualityGateGuess`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityGate {
    /// `fast`.
    pub fast: String,
    /// `full`.
    pub full: String,
}

/// `ClaudeInfraInventory`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "mirrors the TS inventory field for field"
)]
pub struct ClaudeInfra {
    /// `present`.
    pub present: bool,
    /// `foreignHarness`.
    pub foreign_harness: bool,
    /// `agentFiles`.
    pub agent_files: Vec<String>,
    /// `skillFiles`.
    pub skill_files: Vec<String>,
    /// `hasSettings`.
    pub has_settings: bool,
    /// `hasLocalSettings`.
    pub has_local_settings: bool,
    /// `hasClaudeMd`.
    pub has_claude_md: bool,
    /// `hasAgentsMd`.
    pub has_agents_md: bool,
    /// `hasCheckpointsMd`.
    pub has_checkpoints_md: bool,
    /// `hasFeatureList`.
    pub has_feature_list: bool,
    /// `progressFiles`.
    pub progress_files: usize,
    /// `specsDirs`.
    pub specs_dirs: usize,
    /// `hasNavoriConfig`.
    pub has_navori_config: bool,
}

/// `DetectedProject.sources`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sources {
    /// `name`: `package.json`, `pyproject.toml`, `Cargo.toml`, `git remote` or `directory name`.
    pub name: Option<&'static str>,
    /// `branchBase`: `git`.
    pub branch_base: Option<&'static str>,
    /// `packageManager`: `package.json`, a lockfile name or `unknown`.
    pub package_manager: Option<&'static str>,
}

/// `DetectedProject`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedProject {
    /// `name`: the normalized manifest, git remote or directory name.
    pub name: Option<String>,
    /// `branchBase`.
    pub branch_base: Option<String>,
    /// `existingEngines`.
    pub existing_engines: Vec<&'static str>,
    /// `packageManager`.
    pub package_manager: Option<&'static str>,
    /// `monorepo`.
    pub monorepo: Option<Monorepo>,
    /// `stack`.
    pub stack: StackInfo,
    /// `libraries`.
    pub libraries: Vec<String>,
    /// `migrations`.
    pub migrations: Vec<ActiveMigration>,
    /// `suggestedPreset`.
    pub suggested_preset: String,
    /// `suggestedPresetGap`.
    pub suggested_preset_gap: Option<String>,
    /// `qualityGate`.
    pub quality_gate: Option<QualityGate>,
    /// `claudeInfra`.
    pub claude_infra: ClaudeInfra,
    /// `sources`.
    pub sources: Sources,
}

/// The part of `DetectedProject` `scan` consumes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProject {
    /// `name`: the normalized manifest, git remote or directory name.
    pub name: Option<String>,
    /// `stack.framework`.
    pub framework: Option<&'static str>,
    /// `libraries`.
    pub libraries: Vec<String>,
    /// `migrations`.
    pub migrations: Vec<ActiveMigration>,
    /// `suggestedPreset`.
    pub suggested_preset: String,
    /// `suggestedPresetGap`.
    pub suggested_preset_gap: Option<String>,
}

/// What `detectProject` derives before the git branch, the engines and the harness inventory.
struct Core {
    name: Option<String>,
    name_source: &'static str,
    package_manager: Option<&'static str>,
    package_manager_source: &'static str,
    monorepo: Option<Monorepo>,
    stack: StackInfo,
    libraries: Vec<String>,
    migrations: Vec<ActiveMigration>,
    suggested_preset: String,
    suggested_preset_gap: Option<String>,
    pkg: Option<JsObject>,
}

/// `detectProject(cwd)`.
///
/// # Errors
/// [`Unmodeled`] for any input outside what the module docs describe.
pub fn detect_project(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<DetectedProject, Unmodeled> {
    let core = detect_core(cwd, runner, env)?;
    let branch_base = detect_branch_base(cwd, runner, env)?;
    let quality_gate = guess_quality_gate(core.pkg.as_ref(), core.package_manager, &core.stack);
    let sources = Sources {
        name: core.name.as_ref().map(|_| core.name_source),
        // `branchBase ? "git" : null`: an empty base (`origin/HEAD` -> `origin/`) is falsy.
        branch_base: branch_base
            .as_ref()
            .filter(|base| !base.is_empty())
            .map(|_| "git"),
        package_manager: core.package_manager.map(|_| core.package_manager_source),
    };
    Ok(DetectedProject {
        name: core.name,
        branch_base,
        existing_engines: detect_existing_engines(cwd),
        package_manager: core.package_manager,
        monorepo: core.monorepo,
        stack: core.stack,
        libraries: core.libraries,
        migrations: core.migrations,
        suggested_preset: core.suggested_preset,
        suggested_preset_gap: core.suggested_preset_gap,
        quality_gate,
        claude_infra: detect_claude_infra(cwd),
        sources,
    })
}

/// `detectProject(cwd)`, restricted to the fields of [`ScanProject`].
///
/// # Errors
/// [`Unmodeled`] for any input outside what the module docs describe.
pub fn detect_scan(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<ScanProject, Unmodeled> {
    let core = detect_core(cwd, runner, env)?;
    Ok(ScanProject {
        name: core.name,
        framework: core.stack.framework,
        libraries: core.libraries,
        migrations: core.migrations,
        suggested_preset: core.suggested_preset,
        suggested_preset_gap: core.suggested_preset_gap,
    })
}

/// `readPackageJson(cwd)`: `None` when the file is missing, unreadable or parses to a falsy value;
/// a truthy value that is not an object reads every property as `undefined`, like an empty object.
fn read_package_json(cwd: &Path) -> Result<Option<JsObject>, Unmodeled> {
    let path = cwd.join("package.json");
    if !path.exists() {
        return Ok(None);
    }
    Ok(match read_json(&path)? {
        Some(JsValue::Object(object)) => Some(object),
        Some(other) if js_truthy(&other) => Some(JsObject::new()),
        _ => None,
    })
}

fn detect_core(cwd: &Path, runner: &dyn ProcessRunner, env: &Env) -> Result<Core, Unmodeled> {
    let pkg = read_package_json(cwd)?;
    // pyproject.toml first; absent AND no package.json, the requirements/Pipfile/setup.py/.py chain.
    let python = match read_pyproject(cwd)? {
        Some(found) => Some(found),
        None if pkg.is_none() => read_python_fallback(cwd)?,
        None => None,
    };
    let cargo = read_cargo_name(cwd)?;

    let from_package_json = match pkg.as_ref().and_then(|p| p.get("name")) {
        Some(JsValue::String(text)) => Some(text.to_rust().ok_or(Unmodeled)?),
        _ => None,
    };
    let from_pyproject = python.as_ref().and_then(|p| p.name.clone());
    let from_cargo = cargo.clone().flatten();
    let (raw_name, name_source) = match (from_package_json, from_pyproject, from_cargo) {
        (Some(name), _, _) => (name, "package.json"),
        (None, Some(name), _) => (name, "pyproject.toml"),
        (None, None, Some(name)) => (name, "Cargo.toml"),
        (None, None, None) => match git_repo_name(cwd, runner, env)? {
            Some(name) => (name, "git remote"),
            None => (
                cwd.file_name()
                    .map(|n| n.to_str().map(str::to_owned).ok_or(Unmodeled))
                    .transpose()?
                    .unwrap_or_default(),
                "directory name",
            ),
        },
    };
    let name = normalize_name(&raw_name);

    let package_manager = package_manager(cwd, pkg.as_ref())?;
    let monorepo = detect_monorepo(cwd, pkg.as_ref())?;
    let stack = detect_stack(cwd, pkg.as_ref(), python.as_ref(), cargo.is_some())?;

    let present: HashSet<String> = stack.deps.iter().cloned().collect();
    let migration_present: Vec<&str> = migration_dep_names()
        .into_iter()
        .filter(|d| present.contains(*d))
        .collect();
    let counts =
        (!migration_present.is_empty()).then(|| count_dep_imports(cwd, &migration_present));
    // Declared ranges come from `package.json` whatever the stack, so a Python or Rust stack
    // beside one still gates on them; a missing manifest leaves the map empty.
    let versions = match (&pkg, stack.language) {
        (Some(pkg), language) if language != Language::Rust => node_dep_versions(pkg)?,
        _ => HashMap::new(),
    };
    let libraries = detect_library_skills(&present, Some(cwd), &versions);
    let migrations = detect_migrations(&present, counts.as_ref());

    let uses_pnpm = package_manager == Some("pnpm") || cwd.join("pnpm-workspace.yaml").exists();
    let candidate = pick_preset_candidate(&stack, monorepo.map(|m| m.tool), uses_pnpm);
    let (suggested_preset, suggested_preset_gap) = if candidate == "custom" {
        ("custom".to_owned(), None)
    } else if preset_exists(candidate) {
        (candidate.to_owned(), None)
    } else {
        ("custom".to_owned(), Some(candidate.to_owned()))
    };
    Ok(Core {
        name,
        name_source,
        package_manager,
        package_manager_source: package_manager_source(cwd, pkg.as_ref()),
        monorepo,
        stack,
        libraries,
        migrations,
        suggested_preset,
        suggested_preset_gap,
        pkg,
    })
}

/// `normalizeName(raw)`: lowercase kebab without an npm scope; `None` when nothing is left.
#[must_use]
pub fn normalize_name(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let lower = js_trim(raw).to_lowercase();
    let unscoped = match lower
        .strip_prefix('@')
        .and_then(|rest| rest.split_once('/'))
    {
        Some((scope, rest)) if !scope.is_empty() => rest,
        _ => lower.as_str(),
    };
    let mut cleaned = String::new();
    let mut in_gap = false;
    for c in unscoped.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            cleaned.push(c);
            in_gap = false;
        } else if !in_gap {
            cleaned.push('-');
            in_gap = true;
        }
    }
    let cleaned = cleaned.trim_matches('-');
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// `readCargoToml(cwd)`: `None` without `Cargo.toml` (or when the read throws), else its
/// `name = "…"` (the first match of `/^\s*name\s*=\s*"([^"]+)"/m`).
fn read_cargo_name(cwd: &Path) -> Result<Option<Option<String>>, Unmodeled> {
    let path = cwd.join("Cargo.toml");
    if !path.exists() {
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|_| Unmodeled)?;
    Ok(Some(cargo_name(&text)))
}

fn cargo_name(text: &str) -> Option<String> {
    let starts = std::iter::once(0).chain(
        text.char_indices()
            .filter(|(_, c)| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
            .map(|(at, c)| at + c.len_utf8()),
    );
    starts.into_iter().find_map(|start| {
        let rest = text[start..].trim_start_matches(is_js_whitespace);
        let rest = rest.strip_prefix("name")?;
        let rest = rest
            .trim_start_matches(is_js_whitespace)
            .strip_prefix('=')?;
        let rest = rest
            .trim_start_matches(is_js_whitespace)
            .strip_prefix('"')?;
        let end = rest.find('"')?;
        (end > 0).then(|| rest[..end].to_owned())
    })
}

/// `gitConfigGet` / `gitRevParse`: `git -C <cwd> <args>`'s trimmed stdout, `None` when git fails,
/// is missing or prints nothing.
fn git_output(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
    args: &[&str],
) -> Result<Option<String>, Unmodeled> {
    let Some(cwd_text) = cwd.to_str() else {
        return Err(Unmodeled);
    };
    let mut argv = vec!["-C", cwd_text];
    argv.extend_from_slice(args);
    let request = Request {
        program: "git",
        args: &argv,
        cwd,
        env,
        input: None,
        // `spawnSync` without a timeout; the bound only guards a hung child.
        timeout: Duration::from_secs(60 * 60),
    };
    let Ok(output) = runner.run(&request) else {
        return Ok(None);
    };
    if output.status.code() != Some(0) {
        return Ok(None);
    }
    let stdout = String::from_utf8(output.stdout).map_err(|_| Unmodeled)?;
    let out = js_trim(&stdout);
    Ok((!out.is_empty()).then(|| out.to_owned()))
}

/// `detectGitRepoName(cwd)`: the last path segment of `remote.origin.url`, without `.git`.
fn git_repo_name(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Option<String>, Unmodeled> {
    let url = git_output(cwd, runner, env, &["config", "--get", "remote.origin.url"])?;
    Ok(url.and_then(|url| repo_name_from_url(js_trim(&url))))
}

/// `detectBranchBase(cwd)`: `origin/HEAD` without its `origin/`, else the first of `main`,
/// `master`, `develop`, `dev` that resolves.
fn detect_branch_base(
    cwd: &Path,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Option<String>, Unmodeled> {
    let head = git_output(
        cwd,
        runner,
        env,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    )?;
    if let Some(head) = head {
        return Ok(Some(
            head.strip_prefix("origin/").unwrap_or(&head).to_owned(),
        ));
    }
    for candidate in ["main", "master", "develop", "dev"] {
        let found = git_output(
            cwd,
            runner,
            env,
            &["rev-parse", "--verify", "--quiet", candidate],
        )?;
        if found.is_some() {
            return Ok(Some(candidate.to_owned()));
        }
    }
    Ok(None)
}

/// `detectExistingEngines(cwd)`.
fn detect_existing_engines(cwd: &Path) -> Vec<&'static str> {
    [
        (".claude", "claude"),
        ("AGENTS.md", "agents-md"),
        (".cursor", "cursor"),
        (".github/copilot-instructions.md", "copilot"),
        (".codex", "codex"),
    ]
    .into_iter()
    .filter(|(rel, _)| cwd.join(rel).exists())
    .map(|(_, engine)| engine)
    .collect()
}

/// `url.match(/[/:]([^/:]+?)(?:\.git)?$/)?.[1]` for a trimmed `url`.
fn repo_name_from_url(url: &str) -> Option<String> {
    let at = url.rfind(['/', ':'])?;
    let tail = &url[at + 1..];
    if tail.is_empty() {
        return None;
    }
    let name = match tail.strip_suffix(".git") {
        Some(stem) if !stem.is_empty() => stem,
        _ => tail,
    };
    Some(name.to_owned())
}

/// The keys of one dependency map: absent/`null` is empty, a plain object of strings is read,
/// anything else is [`Unmodeled`] (`Object.keys` over a string or array lists indices).
fn dep_map(pkg: &JsObject, key: &str) -> Result<Vec<(String, String)>, Unmodeled> {
    match pkg.get(key) {
        None | Some(JsValue::Null | JsValue::Undefined) => Ok(Vec::new()),
        Some(JsValue::Object(map)) => map
            .ordered()
            .into_iter()
            .map(|(name, value)| match value {
                JsValue::String(range) => Ok((
                    name.to_rust().ok_or(Unmodeled)?,
                    range.to_rust().ok_or(Unmodeled)?,
                )),
                _ => Err(Unmodeled),
            })
            .collect(),
        Some(_) => Err(Unmodeled),
    }
}

const DEP_KEYS: [&str; 3] = ["dependencies", "devDependencies", "peerDependencies"];

/// `collectNodeDeps(pkg)`.
fn node_deps(pkg: &JsObject) -> Result<Vec<String>, Unmodeled> {
    let mut out = Vec::new();
    for key in DEP_KEYS {
        out.extend(dep_map(pkg, key)?.into_iter().map(|(name, _)| name));
    }
    Ok(out)
}

/// `collectNodeDepVersions(pkg)`: `dependencies` wins over `devDependencies` over
/// `peerDependencies`.
fn node_dep_versions(pkg: &JsObject) -> Result<HashMap<String, String>, Unmodeled> {
    let mut out = HashMap::new();
    for key in DEP_KEYS {
        for (name, range) in dep_map(pkg, key)? {
            out.entry(name).or_insert(range);
        }
    }
    Ok(out)
}

/// The first candidate present, in order.
fn pick(present: &HashSet<String>, candidates: &[&'static str]) -> Option<&'static str> {
    candidates.iter().copied().find(|c| present.contains(*c))
}

const FRAMEWORKS: &[&str] = &[
    "next",
    "@nestjs/core",
    "@medusajs/medusa",
    "@keystone-6/core",
    "expo",
    "react-native",
    "remix",
    "astro",
    "@sveltejs/kit",
    "@builder.io/qwik",
    "solid-js",
    "@tauri-apps/api",
    "electron",
    "svelte",
    "vue",
    "vite",
    "react",
    "@angular/core",
    "fastify",
    "hono",
    "elysia",
    "express",
];

const UIS: &[&str] = &[
    "@mantine/core",
    "@mui/material",
    "tailwindcss",
    "tamagui",
    "@radix-ui/themes",
];

const FORMS: &[&str] = &["formik", "react-hook-form", "@mantine/form", "vee-validate"];

const STATES: &[&str] = &[
    "@reduxjs/toolkit",
    "redux",
    "zustand",
    "jotai",
    "valtio",
    "@tanstack/react-query",
    "@apollo/client",
];

const TESTS: &[&str] = &["vitest", "jest", "@playwright/test", "cypress"];

const WORKERS: &[&str] = &[
    "agenda",
    "bullmq",
    "bull",
    "bee-queue",
    "bree",
    "node-cron",
    "cron",
    "amqplib",
    "amqp-connection-manager",
    "kafkajs",
    "sqs-consumer",
    "rhea",
];

const PY_FRAMEWORKS: &[&str] = &["fastapi", "django", "flask", "starlette"];

const PY_WORKERS: &[&str] = &["celery", "rq", "dramatiq", "apscheduler"];

/// The deps in first-seen order, each once (`Array.from(new Set(deps))`).
fn unique(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(item.clone()))
        .collect()
}

fn empty_stack(language: Language) -> StackInfo {
    StackInfo {
        language,
        framework: None,
        ui: None,
        forms: None,
        state: None,
        test: None,
        worker: None,
        deps: Vec::new(),
    }
}

/// `detectStack(cwd, pkg, pyproject, cargo)`: Python, then Rust, then Node.
fn detect_stack(
    cwd: &Path,
    pkg: Option<&JsObject>,
    python: Option<&Python>,
    cargo: bool,
) -> Result<StackInfo, Unmodeled> {
    if let Some(python) = python {
        let present: HashSet<String> = python.deps.iter().cloned().collect();
        return Ok(StackInfo {
            language: Language::Python,
            framework: pick(&present, PY_FRAMEWORKS),
            ui: None,
            forms: pick(&present, &["pydantic"]),
            state: None,
            test: pick(&present, &["pytest"]),
            worker: pick(&present, PY_WORKERS),
            deps: python.deps.clone(),
        });
    }
    if cargo {
        return Ok(empty_stack(Language::Rust));
    }
    let Some(pkg) = pkg else {
        return Ok(empty_stack(Language::Unknown));
    };
    let deps = unique(node_deps(pkg)?);
    let present: HashSet<String> = deps.iter().cloned().collect();
    let has_ts = present.contains("typescript") || cwd.join("tsconfig.json").exists();
    Ok(StackInfo {
        language: if has_ts { Language::Ts } else { Language::Js },
        framework: pick(&present, FRAMEWORKS),
        ui: pick(&present, UIS),
        forms: pick(&present, FORMS),
        state: pick(&present, STATES),
        test: pick(&present, TESTS),
        worker: pick(&present, WORKERS),
        deps,
    })
}

const LOCKFILES: [(&str, &str); 5] = [
    ("pnpm-lock.yaml", "pnpm"),
    ("bun.lockb", "bun"),
    ("bun.lock", "bun"),
    ("yarn.lock", "yarn"),
    ("package-lock.json", "npm"),
];

/// `package.json#packageManager` when truthy.
fn declared_package_manager(pkg: Option<&JsObject>) -> Option<&JsValue> {
    pkg?.get("packageManager").filter(|v| js_truthy(v))
}

/// `detectPackageManager(cwd)`: `package.json#packageManager`, then the lockfiles.
fn package_manager(cwd: &Path, pkg: Option<&JsObject>) -> Result<Option<&'static str>, Unmodeled> {
    if let Some(value) = declared_package_manager(pkg) {
        let JsValue::String(text) = value else {
            // `.split` on a truthy non-string throws.
            return Err(Unmodeled);
        };
        let text = text.to_rust().ok_or(Unmodeled)?;
        let tool = text.split('@').next().unwrap_or("");
        if let Some(found) = ["pnpm", "npm", "yarn", "bun"]
            .into_iter()
            .find(|t| *t == tool)
        {
            return Ok(Some(found));
        }
    }
    Ok(LOCKFILES
        .iter()
        .find(|(file, _)| cwd.join(file).exists())
        .map(|(_, manager)| *manager))
}

/// `detectPackageManagerSource(cwd)`: the field wins as a source even when it names no known
/// tool and a lockfile picked the manager.
fn package_manager_source(cwd: &Path, pkg: Option<&JsObject>) -> &'static str {
    if declared_package_manager(pkg).is_some() {
        return "package.json";
    }
    LOCKFILES
        .iter()
        .find(|(file, _)| cwd.join(file).exists())
        .map_or("unknown", |(file, _)| *file)
}

/// JS truthiness of a JSON value.
fn js_truthy(value: &JsValue) -> bool {
    match value {
        JsValue::Undefined | JsValue::Null => false,
        JsValue::Bool(b) => *b,
        JsValue::Number(n) => *n != 0.0 && !n.is_nan(),
        JsValue::String(text) => !text.units().is_empty(),
        JsValue::Array(_) | JsValue::Object(_) => true,
    }
}

/// `detectMonorepo(cwd)`.
fn detect_monorepo(cwd: &Path, pkg: Option<&JsObject>) -> Result<Option<Monorepo>, Unmodeled> {
    let turbo = cwd.join("turbo.json").exists();
    if cwd.join("pnpm-workspace.yaml").exists() && !collect_workspace_patterns(cwd)?.is_empty() {
        return Ok(Some(if turbo {
            Monorepo {
                tool: "turbo",
                source: "turbo.json + pnpm-workspace.yaml",
            }
        } else {
            Monorepo {
                tool: "pnpm",
                source: "pnpm-workspace.yaml",
            }
        }));
    }
    for (file, tool) in [
        ("turbo.json", "turbo"),
        ("nx.json", "nx"),
        ("rush.json", "rush"),
        ("lerna.json", "lerna"),
    ] {
        if cwd.join(file).exists() {
            return Ok(Some(Monorepo { tool, source: file }));
        }
    }
    let has_workspaces = pkg.and_then(|p| p.get("workspaces")).is_some_and(js_truthy);
    if has_workspaces && !collect_workspace_patterns(cwd)?.is_empty() {
        return Ok(Some(Monorepo {
            tool: "npm",
            source: "package.json workspaces",
        }));
    }
    Ok(None)
}

/// `pickPresetCandidate(stack, monorepo, usesPnpm)`.
fn pick_preset_candidate(
    stack: &StackInfo,
    monorepo: Option<&str>,
    uses_pnpm: bool,
) -> &'static str {
    match monorepo {
        Some("turbo") => {
            return if uses_pnpm {
                "monorepo-turbopnpm"
            } else {
                "custom"
            };
        }
        Some("pnpm") => return "monorepo-pnpm",
        Some("npm" | "lerna") => return "monorepo-npm",
        _ => {}
    }
    match stack.language {
        Language::Python => {
            return match stack.framework {
                Some("fastapi") => "fastapi-python",
                Some("django") => "django-python",
                _ => "python",
            };
        }
        Language::Rust => return "rust",
        Language::Ts | Language::Js | Language::Unknown => {}
    }
    let mongoose = stack.deps.iter().any(|d| d == "mongoose");
    match stack.framework {
        Some("@medusajs/medusa") => "medusa",
        Some("@keystone-6/core") => "bun-keystone",
        Some("next") if stack.state == Some("@apollo/client") => "nextjs-apollo",
        Some("next") => "nextjs",
        Some("@nestjs/core") => "nestjs",
        Some("expo" | "react-native") => "react-native-expo",
        Some("astro") => "astro",
        Some("@sveltejs/kit" | "svelte") => "sveltekit",
        Some("@builder.io/qwik") => "qwik",
        Some("solid-js") => "solid",
        Some("@tauri-apps/api") => "tauri",
        Some("electron") => "electron",
        Some("vue") => "vue",
        Some("@angular/core") => "angular",
        Some("vite") if stack.ui == Some("@mantine/core") => "vite-react-ts-mantine",
        Some("vite") => "vite-react-ts",
        Some("react") => "react",
        Some("remix") => "remix",
        Some("fastify") => "fastify",
        Some("hono") => "hono",
        Some("elysia") => "elysia",
        Some("express") if stack.worker.is_some() && !mongoose => "background-worker",
        None if stack.worker.is_some() => "background-worker",
        Some("express") if mongoose => "express-mongoose",
        Some("express") => "express",
        _ => "custom",
    }
}

/// `guessQualityGate(pkg, pm, stack)`.
fn guess_quality_gate(
    pkg: Option<&JsObject>,
    pm: Option<&str>,
    stack: &StackInfo,
) -> Option<QualityGate> {
    let Some(pkg) = pkg else {
        // Python fallback.
        if stack.language == Language::Python {
            let full = if stack.test == Some("pytest") {
                "ruff check . && pytest"
            } else {
                "ruff check ."
            };
            return Some(QualityGate {
                fast: "ruff check .".to_owned(),
                full: full.to_owned(),
            });
        }
        return None;
    };
    let runner = pm.unwrap_or("npm");
    // `typeof scripts[name] === "string"`; a non-object `scripts` has none of these names.
    let has = |name: &str| match pkg.get("scripts") {
        Some(JsValue::Object(scripts)) => matches!(scripts.get(name), Some(JsValue::String(_))),
        _ => false,
    };
    let run = |name: &str| format!("{runner} run {name}");

    let typecheck = ["typecheck", "type-check", "check", "compile"]
        .into_iter()
        .find(|name| has(name))
        .map(run);
    for umbrella in ["validate", "check:all"] {
        if has(umbrella) {
            return Some(QualityGate {
                fast: typecheck.clone().unwrap_or_else(|| run(umbrella)),
                full: run(umbrella),
            });
        }
    }

    let fast_parts: Vec<String> = typecheck.into_iter().collect();
    let mut full_parts = fast_parts.clone();
    if has("lint") {
        full_parts.push(run("lint"));
    }
    if has("test:unit") {
        full_parts.push(run("test:unit"));
    } else if has("test") {
        full_parts.push(run("test"));
    }
    let first = full_parts.first()?;
    let fast = if fast_parts.is_empty() {
        first.clone()
    } else {
        fast_parts.join(" && ")
    };
    Some(QualityGate {
        fast,
        full: full_parts.join(" && "),
    })
}

/// What `readPyproject` / `readPythonFallback` return.
struct Python {
    name: Option<String>,
    deps: Vec<String>,
}

/// `readFileSync(path, "utf-8")` for a path that exists: `Ok(None)` when the read throws.
fn read_utf8(path: &Path) -> Result<Option<String>, Unmodeled> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| Unmodeled),
        Err(_) => Ok(None),
    }
}

/// `readdirSync(dir)` in raw byte order (what libuv returns); `None` when the read throws.
fn read_names(dir: &Path) -> Option<Vec<OsString>> {
    let mut names: Vec<OsString> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.file_name()))
        .collect();
    names.sort_by(|a, b| byte_order(a, b));
    Some(names)
}

/// A line terminator of ECMAScript: what `.` never matches and `^`/`$` (`m`) break on.
const fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `pythonReqName(spec)`: the lowercased distribution name of a requirement line.
fn python_req_name(spec: &str) -> Option<String> {
    let spec = js_trim(spec);
    let first = spec.chars().next()?;
    if !first.is_ascii_alphanumeric() {
        return None;
    }
    let end = spec
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
        .unwrap_or(spec.len());
    Some(spec[..end].to_lowercase())
}

/// The dependency names of a pip requirements text: comments, options (`-r`, `-e`) and blank
/// lines are skipped.
fn requirements_deps(text: &str) -> Vec<String> {
    text.split('\n')
        .map(js_trim)
        .filter(|t| !t.is_empty() && !t.starts_with(['#', '-']))
        .filter_map(python_req_name)
        .collect()
}

/// `/^requirements-.+\.txt$/`.
fn is_extra_requirements_name(name: &str) -> bool {
    name.strip_prefix("requirements-")
        .and_then(|rest| rest.strip_suffix(".txt"))
        .is_some_and(|middle| !middle.is_empty() && !middle.contains(is_line_terminator))
}

/// `readExtraRequirements(cwd)`: whether `requirements-*.txt` / `requirements/*.txt` exist and
/// the names they list. A file whose name is not UTF-8 counts as found but reads as unreadable,
/// as the lossy path Node rebuilds names nothing.
fn read_extra_requirements(cwd: &Path) -> Result<(bool, Vec<String>), Unmodeled> {
    let mut files: Vec<Option<PathBuf>> = Vec::new();
    for raw in read_names(cwd).unwrap_or_default() {
        if is_extra_requirements_name(&raw.to_string_lossy()) {
            files.push(raw.to_str().map(|_| cwd.join(&raw)));
        }
    }
    let dir = cwd.join("requirements");
    for raw in read_names(&dir).unwrap_or_default() {
        if raw.to_string_lossy().ends_with(".txt") {
            files.push(raw.to_str().map(|_| dir.join(&raw)));
        }
    }
    let mut deps = Vec::new();
    for path in files.iter().flatten() {
        if let Some(text) = read_utf8(path)? {
            deps.extend(requirements_deps(&text));
        }
    }
    Ok((!files.is_empty(), deps))
}

/// Text of `text[..at]`'s last char is a line terminator, or `at` is 0: where `/^/m` matches.
fn is_line_start(text: &str, at: usize) -> bool {
    at == 0
        || text[..at]
            .chars()
            .next_back()
            .is_some_and(is_line_terminator)
}

/// The next `/^/m` position strictly after the terminator at or following `from`.
fn next_line_start(text: &str, from: usize) -> Option<usize> {
    let rest = text.get(from..)?;
    let (offset, terminator) = rest.char_indices().find(|(_, c)| is_line_terminator(*c))?;
    Some(from + offset + terminator.len_utf8())
}

/// Strips the key of an assignment line: any run of `[\w."'-]`.
fn strip_any_key(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '"' | '\'' | '-')))
        .unwrap_or(text.len());
    (end > 0).then(|| &text[end..])
}

/// Strips the literal key `dependencies`.
fn strip_dependencies_key(text: &str) -> Option<&str> {
    text.strip_prefix("dependencies")
}

/// The index just after the `[` of the first `/^\s*<key>\s*=\s*\[/m` match starting at or after
/// `from`. `\s*` spans lines, so the match may begin on any line start of a whitespace run; its
/// end is the same for all of them.
fn find_array_open(text: &str, from: usize, strip_key: fn(&str) -> Option<&str>) -> Option<usize> {
    let mut at = if is_line_start(text, from) {
        from
    } else {
        next_line_start(text, from)?
    };
    loop {
        let matched = strip_key(text[at..].trim_start_matches(is_js_whitespace))
            .map(|rest| rest.trim_start_matches(is_js_whitespace))
            .and_then(|rest| rest.strip_prefix('='))
            .map(|rest| rest.trim_start_matches(is_js_whitespace))
            .and_then(|rest| rest.strip_prefix('['));
        if let Some(rest) = matched {
            return Some(text.len() - rest.len());
        }
        at = next_line_start(text, at)?;
    }
}

/// `text.indexOf(byte, from)` over ASCII bytes.
fn index_of(text: &[u8], byte: u8, from: usize) -> Option<usize> {
    text.get(from..)?
        .iter()
        .position(|b| *b == byte)
        .map(|at| from + at)
}

/// `tomlArrayStrings(text, start)`: quoted strings directly inside the TOML array that opens
/// just before `start`; comments and inline tables are skipped and `[`/`]` nest.
fn toml_array_strings(text: &str, start: usize) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut depth = 1_usize;
    let mut i = start;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            quote @ (b'"' | b'\'') => {
                let Some(end) = index_of(bytes, quote, i + 1) else {
                    break;
                };
                if depth == 1 {
                    out.push(text[i + 1..end].to_owned());
                }
                i = end;
            }
            b'{' => {
                let mut braces = 1_usize;
                i += 1;
                while i < bytes.len() && braces > 0 {
                    match bytes[i] {
                        b'{' => braces += 1,
                        b'}' => braces -= 1,
                        quote @ (b'"' | b'\'') => {
                            i = index_of(bytes, quote, i + 1).map_or(i, |end| end.max(i));
                        }
                        _ => {}
                    }
                    i += 1;
                }
                i -= 1;
            }
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    out
}

/// `tomlArrayGroupDeps(body)`: the names in every `key = [ "dep", ... ]` array of a section body.
fn toml_array_group_deps(body: &str) -> Vec<String> {
    let mut deps = Vec::new();
    let mut from = 0;
    while let Some(open) = find_array_open(body, from, strip_any_key) {
        deps.extend(
            toml_array_strings(body, open)
                .iter()
                .filter_map(|item| python_req_name(item)),
        );
        from = open;
    }
    deps
}

/// `/^\s*\[([^[\]]+)\]\s*(?:#.*)?$/` over one line: the header text between the brackets.
/// `.` stops at a line terminator, so a `\r` inside a trailing comment defeats the match.
fn section_header(line: &str) -> Option<&str> {
    let rest = line
        .trim_start_matches(is_js_whitespace)
        .strip_prefix('[')?;
    let close = rest.find(['[', ']'])?;
    if close == 0 || !rest[close..].starts_with(']') {
        return None;
    }
    let tail = rest[close + 1..].trim_start_matches(is_js_whitespace);
    let comment_ok = tail
        .strip_prefix('#')
        .is_some_and(|comment| !comment.contains(is_line_terminator));
    (tail.is_empty() || comment_ok).then(|| &rest[..close])
}

/// `tomlSections(content)`: `header -> body` in first-seen order, bodies of a repeated header
/// concatenated; lines before the first header and array-of-tables headers (`[[x]]`) go to the
/// section above.
fn toml_sections(content: &str) -> Vec<(String, String)> {
    fn flush(sections: &mut Vec<(String, String)>, header: Option<&String>, buf: &[&str]) {
        let Some(header) = header else {
            return;
        };
        let body = buf.join("\n");
        match sections.iter_mut().find(|(known, _)| known == header) {
            Some((_, existing)) => existing.push_str(&body),
            None => sections.push((header.clone(), body)),
        }
    }
    let mut sections = Vec::new();
    let mut header: Option<String> = None;
    let mut buf: Vec<&str> = Vec::new();
    for line in content.split('\n') {
        if let Some(found) = section_header(line) {
            flush(&mut sections, header.as_ref(), &buf);
            header = Some(js_trim(found).to_owned());
            buf.clear();
        } else {
            buf.push(line);
        }
    }
    flush(&mut sections, header.as_ref(), &buf);
    sections
}

/// `tomlKeyDeps(body)`: `name = ...` lines of a poetry-style table, `python` excluded.
fn toml_key_deps(body: &str) -> Vec<String> {
    body.split('\n')
        .filter_map(|line| {
            let line = line.trim_start_matches(is_js_whitespace);
            let end = line
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
                .unwrap_or(line.len());
            let key = &line[..end];
            let assigned = line[end..]
                .trim_start_matches(is_js_whitespace)
                .starts_with('=');
            // Compared before lowercasing, so `Python` is kept (as `python`).
            (end > 0 && assigned && key != "python").then(|| key.to_lowercase())
        })
        .collect()
}

/// `readPyproject(cwd)`: `None` without the file or when it cannot be read.
fn read_pyproject(cwd: &Path) -> Result<Option<Python>, Unmodeled> {
    let path = cwd.join("pyproject.toml");
    if !path.exists() {
        return Ok(None);
    }
    let Some(content) = read_utf8(&path)? else {
        return Ok(None);
    };
    let mut deps: Vec<String> = Vec::new();
    for (header, body) in toml_sections(&content) {
        if header == "dependencies"
            || header == "tool.poetry.dependencies"
            || header == "tool.poetry.dev-dependencies"
            || is_poetry_group_dependencies(&header)
        {
            deps.extend(toml_key_deps(&body));
        } else if header == "project.optional-dependencies" || header == "dependency-groups" {
            deps.extend(toml_array_group_deps(&body));
        } else if header == "project" {
            // PEP 621 `dependencies = [...]`, scoped to [project] so optional groups never leak in.
            if let Some(open) = find_array_open(&body, 0, strip_dependencies_key) {
                deps.extend(
                    toml_array_strings(&body, open)
                        .iter()
                        .filter_map(|item| python_req_name(item)),
                );
            }
        }
    }
    deps.extend(read_extra_requirements(cwd)?.1);
    Ok(Some(Python {
        name: cargo_name(&content),
        deps: unique(deps),
    }))
}

/// `/^tool\.poetry\.group\.[^.]+\.dependencies$/`.
fn is_poetry_group_dependencies(header: &str) -> bool {
    header
        .strip_prefix("tool.poetry.group.")
        .and_then(|rest| rest.strip_suffix(".dependencies"))
        .is_some_and(|group| !group.is_empty() && !group.contains('.'))
}

/// The names of the `[table]` of a Pipfile: the block runs to the next `\n[` or the end, and
/// `[[table]]` matches too (the regex does not anchor).
fn pipfile_table_deps(text: &str, table: &str) -> Vec<String> {
    let marker = format!("[{table}]");
    let Some(at) = text.find(&marker) else {
        return Vec::new();
    };
    let rest = &text[at + marker.len()..];
    let block = rest.find("\n[").map_or(rest, |end| &rest[..end]);
    block
        .split('\n')
        .filter_map(|line| {
            // `/^\s*"?([a-zA-Z0-9_.-]+)"?\s*=/`
            let line = line.trim_start_matches(is_js_whitespace);
            let line = line.strip_prefix('"').unwrap_or(line);
            let end = line
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
                .unwrap_or(line.len());
            let after = line[end..].strip_prefix('"').unwrap_or(&line[end..]);
            (end > 0 && after.trim_start_matches(is_js_whitespace).starts_with('='))
                .then(|| line[..end].to_lowercase())
        })
        .collect()
}

/// The `["']([^"']+)["']` matches of `text`, without their quotes.
fn quoted_items(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let is_quote = |b: u8| b == b'"' || b == b'\'';
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if is_quote(bytes[i]) {
            let mut end = i + 1;
            while end < bytes.len() && !is_quote(bytes[end]) {
                end += 1;
            }
            if end > i + 1 && end < bytes.len() {
                out.push(&text[i + 1..end]);
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The names of `install_requires = [ ... ]` in a `setup.py`.
fn setup_py_deps(text: &str) -> Vec<String> {
    let mut from = 0;
    while let Some(found) = text[from..].find("install_requires") {
        let at = from + found;
        let opened = text[at + "install_requires".len()..]
            .trim_start_matches(is_js_whitespace)
            .strip_prefix('=')
            .map(|rest| rest.trim_start_matches(is_js_whitespace))
            .and_then(|rest| rest.strip_prefix('['));
        if let Some(rest) = opened
            && let Some(close) = rest.find(']')
        {
            return quoted_items(&rest[..close])
                .into_iter()
                .filter_map(|item| {
                    let name = item
                        .split(['<', '>', '=', '~', '!'])
                        .next()
                        .map(|n| js_trim(n).to_lowercase())?;
                    (!name.is_empty()).then_some(name)
                })
                .collect();
        }
        from = at + 1;
    }
    Vec::new()
}

/// `readPythonFallback(cwd)`: a Python project without `pyproject.toml` (`requirements.txt`,
/// `Pipfile`, `setup.py`, `requirements-*.txt`, or a loose `.py` file in the root).
fn read_python_fallback(cwd: &Path) -> Result<Option<Python>, Unmodeled> {
    let mut deps: Vec<String> = Vec::new();
    let mut has_signal = false;

    let requirements = cwd.join("requirements.txt");
    if requirements.exists() {
        has_signal = true;
        if let Some(text) = read_utf8(&requirements)? {
            deps.extend(requirements_deps(&text));
        }
    }
    let pipfile = cwd.join("Pipfile");
    if pipfile.exists() {
        has_signal = true;
        if let Some(text) = read_utf8(&pipfile)? {
            for table in ["packages", "dev-packages"] {
                deps.extend(pipfile_table_deps(&text, table));
            }
        }
    }
    let setup = cwd.join("setup.py");
    if setup.exists() {
        has_signal = true;
        if let Some(text) = read_utf8(&setup)? {
            deps.extend(setup_py_deps(&text));
        }
    }
    let (found, extra) = read_extra_requirements(cwd)?;
    has_signal |= found;
    deps.extend(extra);
    if !has_signal {
        has_signal = read_names(cwd)
            .unwrap_or_default()
            .iter()
            .any(|f| f.to_string_lossy().ends_with(".py"));
    }
    Ok(has_signal.then(|| Python {
        name: None,
        deps: unique(deps),
    }))
}

/// `detectClaudeInfra(cwd)`.
fn detect_claude_infra(cwd: &Path) -> ClaudeInfra {
    let claude = cwd.join(".claude");
    let agent_files = list_markdown_files(&claude.join("agents"));
    let skill_files = list_skill_dirs(&claude.join("skills"));
    let has_settings = claude.join("settings.json").exists();
    let has_local_settings = claude.join("settings.local.json").exists();
    let has_claude_md = cwd.join("CLAUDE.md").exists();
    let has_agents_md = cwd.join("AGENTS.md").exists();
    let has_checkpoints_md = cwd.join("CHECKPOINTS.md").exists();
    let has_feature_list = cwd.join("feature_list.json").exists();
    let has_navori_config = cwd.join("navori.config.json").exists();
    let progress = cwd.join("progress");
    let progress_files = if progress.exists() {
        count_entries(&progress, |m| m.is_file())
    } else {
        0
    };
    let specs = cwd.join("specs");
    let specs_dirs = if specs.exists() {
        count_entries(&specs, |m| m.is_dir())
    } else {
        0
    };
    // progress/ is deliberately outside `present`: render never overwrites its files.
    let present = !agent_files.is_empty()
        || !skill_files.is_empty()
        || has_settings
        || has_local_settings
        || has_claude_md
        || has_agents_md
        || has_checkpoints_md
        || has_feature_list
        || specs_dirs > 0;
    let foreign_harness = !agent_files.is_empty()
        || !skill_files.is_empty()
        || has_checkpoints_md
        || has_feature_list
        || specs_dirs > 0;
    ClaudeInfra {
        present,
        foreign_harness,
        agent_files,
        skill_files,
        has_settings,
        has_local_settings,
        has_claude_md,
        has_agents_md,
        has_checkpoints_md,
        has_feature_list,
        progress_files,
        specs_dirs,
        has_navori_config,
    }
}

/// `listMarkdownFiles(dir)`: names as Node decodes them (lossily).
fn list_markdown_files(dir: &Path) -> Vec<String> {
    read_names(dir)
        .unwrap_or_default()
        .iter()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".md"))
        .collect()
}

/// `listSkillDirs(dir)`: directories holding `SKILL.md` and flat `.md` files. A name that is not
/// UTF-8 is rebuilt lossily by Node and its `statSync` throws, so it is skipped.
fn list_skill_dirs(dir: &Path) -> Vec<String> {
    let mut result = Vec::new();
    for raw in read_names(dir).unwrap_or_default() {
        let Some(name) = raw.to_str() else {
            continue;
        };
        let full = dir.join(&raw);
        match std::fs::metadata(&full) {
            Ok(meta) if meta.is_dir() => {
                if full.join("SKILL.md").exists() {
                    result.push(name.to_owned());
                }
            }
            Ok(_) if name.ends_with(".md") => result.push(name.to_owned()),
            _ => {}
        }
    }
    result
}

/// `countFilesIn` / `countSubdirs`: entries whose `statSync` satisfies `keep`.
fn count_entries(dir: &Path, keep: fn(&std::fs::Metadata) -> bool) -> usize {
    read_names(dir)
        .unwrap_or_default()
        .iter()
        .filter(|raw| {
            raw.to_str()
                .is_some_and(|_| std::fs::metadata(dir.join(raw)).is_ok_and(|m| keep(&m)))
        })
        .count()
}

/// `SCAN_EXTENSIONS` of `dep-usage.ts`.
const SCAN_EXTENSIONS: &[&str] = &[
    ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts", ".vue", ".svelte",
];

/// `SKIP_DIRS` of `dep-usage.ts`.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".cache",
    "vendor",
    "__pycache__",
];

/// `MAX_FILES` of `dep-usage.ts`.
const MAX_FILES: usize = 12_000;

/// `countDepImports(projectRoot, depNames)`: per dep, how many source files hold a quoted
/// specifier equal to it or one of its subpaths. Entries are visited in byte order of their raw
/// names, as Node's `readdirSync` (libuv `scandir`) returns them in any locale, so the
/// `MAX_FILES` cut lands on the same files.
#[must_use]
pub fn count_dep_imports(root: &Path, dep_names: &[&str]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> =
        dep_names.iter().map(|d| ((*d).to_owned(), 0)).collect();
    let mut budget = MAX_FILES;
    count_walk(root, dep_names, &mut budget, &mut counts);
    counts
}

/// Orders directory entry names by their raw bytes (`readdirSync` order, never the lossy name).
fn byte_order(a: &OsStr, b: &OsStr) -> std::cmp::Ordering {
    os_str::to_bytes(a).cmp(os_str::to_bytes(b))
}

fn count_walk(dir: &Path, deps: &[&str], budget: &mut usize, counts: &mut HashMap<String, usize>) {
    if *budget == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut found: Vec<(OsString, Option<std::fs::FileType>)> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            Some((e.file_name(), e.file_type().ok()))
        })
        .collect();
    found.sort_by(|a, b| byte_order(&a.0, &b.0));
    for (raw, kind) in found {
        if *budget == 0 {
            return;
        }
        let Some(kind) = kind else {
            continue;
        };
        // Node decodes a non-UTF-8 name lossily, so the path it rebuilds names nothing.
        let exact = raw.to_str().is_some();
        let name = raw.to_string_lossy();
        if kind.is_dir() {
            if SKIP_DIRS.contains(&name.as_ref()) || name.starts_with('.') || !exact {
                continue;
            }
            count_walk(&dir.join(&raw), deps, budget, counts);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let Some(dot) = name.rfind('.') else {
            continue;
        };
        if !SCAN_EXTENSIONS.contains(&&name[dot..]) {
            continue;
        }
        *budget -= 1;
        if !exact {
            continue;
        }
        let Ok(bytes) = std::fs::read(dir.join(&raw)) else {
            continue;
        };
        for dep in deps {
            if imports(&bytes, dep.as_bytes()) {
                *counts.entry((*dep).to_owned()).or_insert(0) += 1;
            }
        }
    }
}

/// `/['"]<dep>(?:\/[^'"]*)?['"]/.test(text)` over the file bytes (the pattern is ASCII, and a
/// quote byte never sits inside a UTF-8 sequence or a replacement).
fn imports(text: &[u8], dep: &[u8]) -> bool {
    let is_quote = |b: u8| b == b'\'' || b == b'"';
    let last_quote = text.iter().rposition(|b| is_quote(*b));
    text.iter().enumerate().any(|(at, b)| {
        if !is_quote(*b) || !text[at + 1..].starts_with(dep) {
            return false;
        }
        let next = at + 1 + dep.len();
        match text.get(next) {
            Some(b) if is_quote(*b) => true,
            Some(b'/') => last_quote.is_some_and(|q| q > next),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{RecordedRunner, Recording};

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-detect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }

    fn no_git() -> RecordedRunner {
        RecordedRunner::new(Vec::new())
    }

    // Covers: R73
    #[test]
    fn entry_names_sort_by_raw_bytes() {
        let mut names: Vec<OsString> = ["é", "alpha", "_b", "Zeta", "B", "delta", "oscar"]
            .iter()
            .map(OsString::from)
            .collect();
        names.sort_by(|a, b| byte_order(a, b));
        let sorted: Vec<&str> = names.iter().filter_map(|n| n.to_str()).collect();
        assert_eq!(sorted, ["B", "Zeta", "_b", "alpha", "delta", "oscar", "é"]);
    }

    // Covers: R73
    #[test]
    fn non_utf8_names_sort_by_raw_bytes_not_lossy() {
        // Both names decode lossily to U+FFFD; only the raw bytes (0xFF > 0xEF) order them.
        let raw = os_str::from_bytes(b"\xff".to_vec());
        let replacement = OsString::from("\u{fffd}");
        let mut names = vec![raw.clone(), replacement.clone()];
        names.sort_by(|a, b| byte_order(a, b));
        assert_eq!(names, [replacement, raw]);
    }

    // Covers: R73
    #[test]
    fn count_walk_cut_follows_byte_order() {
        let root = temp("walk-order");
        for (name, text) in [
            ("z", "import 'dep';"),
            ("a", "import 'dep';"),
            ("m", "x"),
            ("B", "import 'dep';"),
        ] {
            write(&root, &format!("{name}.ts"), text);
        }
        write(&root, "sub/c.ts", "x");
        let count = |budget: usize| {
            let mut left = budget;
            let mut counts = HashMap::new();
            count_walk(&root, &["dep"], &mut left, &mut counts);
            counts.get("dep").copied().unwrap_or(0)
        };
        // Byte order: B.ts, a.ts, m.ts, sub/c.ts, z.ts; only z.ts is last.
        assert_eq!(count(2), 2);
        assert_eq!(count(4), 2);
        assert_eq!(count(5), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    // Covers: R73
    #[test]
    fn names_normalize_like_the_ts() {
        assert_eq!(normalize_name("@Acme/My App!"), Some("my-app".to_owned()));
        assert_eq!(normalize_name("@/x"), Some("x".to_owned()));
        assert_eq!(normalize_name("___"), None);
        assert_eq!(normalize_name(""), None);
        assert_eq!(
            repo_name_from_url("git@github.com:org/repo.git"),
            Some("repo".to_owned())
        );
        assert_eq!(
            repo_name_from_url("https://h/x/.git"),
            Some(".git".to_owned())
        );
        assert_eq!(repo_name_from_url("https://h/x/"), None);
        assert_eq!(
            cargo_name("[package]\n  name = \"crate-a\"\n"),
            Some("crate-a".to_owned())
        );
        assert_eq!(cargo_name("xname = \"no\""), None);
    }

    // Covers: R73
    #[test]
    fn presets_follow_the_stack() -> Result<(), Unmodeled> {
        let runner = no_git();
        let root = temp("presets");
        write(
            &root,
            "next/package.json",
            "{\"name\":\"@a/web\",\"dependencies\":{\"next\":\"15\",\"react\":\"19\"}}",
        );
        let next = detect_scan(&root.join("next"), &runner, &[])?;
        assert_eq!(next.name.as_deref(), Some("web"));
        assert_eq!(next.framework, Some("next"));
        assert_eq!(next.suggested_preset, "nextjs");
        write(
            &root,
            "jobs/package.json",
            "{\"dependencies\":{\"express\":\"4\",\"bullmq\":\"5\"}}",
        );
        let jobs = detect_scan(&root.join("jobs"), &runner, &[])?;
        assert_eq!(jobs.suggested_preset, "background-worker");
        assert_eq!(jobs.name.as_deref(), Some("jobs"));
        assert_eq!(jobs.libraries, vec!["bullmq".to_owned()]);
        write(
            &root,
            "ng/package.json",
            "{\"dependencies\":{\"@angular/core\":\"17\"}}",
        );
        let ng = detect_scan(&root.join("ng"), &runner, &[])?;
        assert_eq!(ng.suggested_preset, "custom");
        assert_eq!(ng.suggested_preset_gap.as_deref(), Some("angular"));
        write(&root, "turbo/package.json", "{\"name\":\"t\"}");
        write(&root, "turbo/turbo.json", "{}");
        write(&root, "turbo/pnpm-lock.yaml", "");
        let turbo = detect_scan(&root.join("turbo"), &runner, &[])?;
        assert_eq!(turbo.suggested_preset, "monorepo-turbopnpm");
        write(&root, "py/package.json", "{}");
        write(&root, "py/pyproject.toml", "");
        // A pyproject.toml beside package.json wins: the stack is Python, no longer declined.
        let py = detect_scan(&root.join("py"), &runner, &[])?;
        assert_eq!(py.framework, None);
        assert!(py.suggested_preset == "python" || py.suggested_preset_gap.is_some());
        write(&root, "bad/package.json", "{\"dependencies\":\"x\"}");
        assert_eq!(detect_scan(&root.join("bad"), &runner, &[]), Err(Unmodeled));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R73
    #[test]
    fn invalid_package_json_reads_as_no_manifest() -> Result<(), Unmodeled> {
        let root = temp("broken-manifest");
        write(&root, "package.json", "{ not json");
        assert_eq!(read_package_json(&root)?, None);
        let project = detect_scan(&root, &no_git(), &[])?;
        assert_eq!(project.framework, None);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R73, R76
    #[test]
    fn git_remote_names_an_unnamed_package() -> Result<(), Unmodeled> {
        let root = temp("git");
        write(&root, "package.json", "{}");
        let dir = root.to_str().unwrap_or_default().to_owned();
        let runner = RecordedRunner::new(vec![Recording {
            tool: "git".to_owned(),
            version: "git version 2".to_owned(),
            args: ["-C", &dir, "config", "--get", "remote.origin.url"]
                .map(str::to_owned)
                .to_vec(),
            status: 0,
            stdout: "git@github.com:Org/My_Repo.git\n".to_owned(),
            stderr: String::new(),
        }]);
        let detected = detect_scan(&root, &runner, &[])?;
        assert_eq!(detected.name.as_deref(), Some("my-repo"));
        assert_eq!(runner.calls().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R73
    #[test]
    fn migrations_weigh_real_imports() -> Result<(), Unmodeled> {
        let root = temp("imports");
        write(
            &root,
            "package.json",
            "{\"name\":\"x\",\"dependencies\":{\"moment\":\"2\",\"dayjs\":\"1\"}}",
        );
        write(&root, "src/a.ts", "import m from 'moment';");
        write(&root, "src/b.ts", "import d from \"dayjs/plugin/utc\";");
        write(&root, "src/c.md", "'moment'");
        write(&root, "node_modules/x.js", "'moment'");
        let counts = count_dep_imports(&root, &["moment", "dayjs"]);
        assert_eq!(counts.get("moment"), Some(&1));
        assert_eq!(counts.get("dayjs"), Some(&1));
        // Legacy seen once, preferred below the adoption floor: no rule.
        assert!(detect_scan(&root, &no_git(), &[])?.migrations.is_empty());
        assert!(imports(b"x 'axios' y", b"axios"));
        assert!(!imports(b"'axios-retry'", b"axios"));
        assert!(!imports(b"'axios/x", b"axios"));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    fn full(root: &Path, rel: &str) -> Result<DetectedProject, Unmodeled> {
        detect_project(&root.join(rel), &no_git(), &[])
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    // Covers: R5
    #[test]
    fn pyproject_reads_every_dependency_form() -> Result<(), Unmodeled> {
        let root = temp("pyproject");
        write(
            &root,
            "api/pyproject.toml",
            "[project]\nname = \"My-API\"\ndependencies = [\n  \"FastAPI[standard]>=0.1\",  # web\n  'pydantic',\n]\n\n\
             [project.optional-dependencies]\ndev = [\"pytest>=8\", \"celery\"]\n\n\
             [dependency-groups]\nlint = [\"ruff\", {include-group = \"dev\"}]\n\n\
             [tool.poetry.dependencies]\npython = \"^3.11\"\nRequests = \"*\"\n\n\
             [tool.poetry.group.test.dependencies]\nhttpx = \"*\"\n",
        );
        write(
            &root,
            "api/requirements-dev.txt",
            "-r base.txt\n# c\nblack==1\n",
        );
        write(&root, "api/requirements/extra.txt", "Mypy>=1\n");
        let api = full(&root, "api")?;
        assert_eq!(
            api.stack.deps,
            strings(&[
                "fastapi", "pydantic", "pytest", "celery", "ruff", "requests", "httpx", "black",
                "mypy"
            ])
        );
        assert_eq!(api.stack.language, Language::Python);
        assert_eq!(api.stack.framework, Some("fastapi"));
        assert_eq!(api.stack.forms, Some("pydantic"));
        assert_eq!(api.stack.test, Some("pytest"));
        assert_eq!(api.stack.worker, Some("celery"));
        assert_eq!(api.name.as_deref(), Some("my-api"));
        assert_eq!(api.sources.name, Some("pyproject.toml"));
        assert!(api.suggested_preset == "fastapi-python" || api.suggested_preset_gap.is_some());
        let gate = api.quality_gate;
        assert_eq!(
            gate,
            Some(QualityGate {
                fast: "ruff check .".to_owned(),
                full: "ruff check . && pytest".to_owned()
            })
        );
        write(
            &root,
            "dj/pyproject.toml",
            "[tool.poetry.dependencies]\npython = \"3\"\nDjango = \"5\"\n",
        );
        let dj = full(&root, "dj")?;
        assert_eq!(dj.stack.framework, Some("django"));
        assert_eq!(dj.stack.deps, strings(&["django"]));
        assert_eq!(dj.name.as_deref(), Some("dj"));
        assert_eq!(dj.sources.name, Some("directory name"));
        assert_eq!(
            dj.quality_gate.map(|g| g.full),
            Some("ruff check .".to_owned())
        );
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn toml_quirks_follow_the_ts_regexes() {
        // A comment ending in CR defeats the header regex (`.` stops at `\r`), so the line is a
        // body line of the section above; `[[x]]` is never a header either.
        let sections = toml_sections("[a]  # c\r\nx\n[b] # c\nk\n[[t]]\nz\n[b]\nm\n");
        assert_eq!(
            sections,
            vec![("b".to_owned(), "k\n[[t]]\nzm\n".to_owned()),]
        );
        assert_eq!(section_header("  [ a.b ]  "), Some(" a.b "));
        assert_eq!(section_header("[]"), None);
        assert_eq!(section_header("[a] x"), None);
        assert!(is_poetry_group_dependencies(
            "tool.poetry.group.dev.dependencies"
        ));
        assert!(!is_poetry_group_dependencies(
            "tool.poetry.group..dependencies"
        ));
        assert!(!is_poetry_group_dependencies(
            "tool.poetry.group.a.b.dependencies"
        ));
        // Keys compare before lowercasing: `Python` is kept as a dependency.
        assert_eq!(
            toml_key_deps("Python = \"3\"\npython = \"3\"\nFoo = 1"),
            strings(&["python", "foo"])
        );
        // Brackets inside a string do not close the array; an inline table and the strings of a
        // nested array (depth 2) are skipped.
        assert_eq!(
            toml_array_strings("\"a[x]\", {k = \"no\"}, ['b'] # \"c\"\n, \"d\"]", 0),
            strings(&["a[x]", "d"])
        );
        // A `key = [` inside a string of an earlier array is found again (`matchAll` resumes
        // right after the previous `[`).
        assert_eq!(
            toml_array_group_deps("a = [\"x\nb = [\"]\nc = [\"y\"]"),
            strings(&["x", "y"])
        );
    }

    // Covers: R5
    #[test]
    fn python_fallbacks_apply_only_without_package_json() -> Result<(), Unmodeled> {
        let root = temp("fallbacks");
        write(
            &root,
            "req/requirements.txt",
            "Flask>=2\n-e .\n\n# c\n  celery[x]\n",
        );
        let req = full(&root, "req")?;
        assert_eq!(req.stack.language, Language::Python);
        assert_eq!(req.stack.deps, strings(&["flask", "celery"]));
        assert_eq!(req.name.as_deref(), Some("req"));

        write(
            &root,
            "pip/Pipfile",
            "[[source]]\nurl = \"x\"\n[packages]\nDjango = \"*\"\n\"pytest-cov\" = {version = \"1\"}\n[dev-packages]\npytest = \"*\"\n",
        );
        assert_eq!(
            full(&root, "pip")?.stack.deps,
            strings(&["django", "pytest-cov", "pytest"])
        );

        write(
            &root,
            "setup/setup.py",
            "setup(install_requires=['Starlette>=0.1', \"pydantic ~= 2\", ''], x=1)",
        );
        let setup = full(&root, "setup")?;
        assert_eq!(setup.stack.deps, strings(&["starlette", "pydantic"]));
        assert_eq!(setup.stack.framework, Some("starlette"));

        write(&root, "loose/report.py", "print(1)");
        let loose = full(&root, "loose")?;
        assert_eq!(loose.stack.language, Language::Python);
        assert!(loose.stack.deps.is_empty());

        write(&root, "extra/requirements-test.txt", "pytest\n");
        assert_eq!(full(&root, "extra")?.stack.test, Some("pytest"));

        // Nothing to go on: unknown stack, no gate, the custom preset.
        let _ = std::fs::create_dir_all(root.join("none"));
        let none = full(&root, "none")?;
        assert_eq!(none.stack.language, Language::Unknown);
        assert_eq!(none.quality_gate, None);
        assert_eq!(none.suggested_preset, "custom");

        // A package.json blocks the fallback: the root helper script is not a Python project.
        write(&root, "js/package.json", "{\"name\":\"j\"}");
        write(&root, "js/requirements.txt", "flask\n");
        write(&root, "js/tool.py", "");
        assert_eq!(full(&root, "js")?.stack.language, Language::Js);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn rust_and_python_precedence() -> Result<(), Unmodeled> {
        let root = temp("rust");
        write(&root, "c/Cargo.toml", "[package]\nname = \"Crate_X\"\n");
        let rust = full(&root, "c")?;
        assert_eq!(rust.stack.language, Language::Rust);
        assert_eq!(rust.name.as_deref(), Some("crate-x"));
        assert_eq!(rust.sources.name, Some("Cargo.toml"));
        assert_eq!(rust.quality_gate, None);
        assert!(rust.suggested_preset == "rust" || rust.suggested_preset_gap.is_some());
        // pyproject.toml outranks Cargo.toml, and its name loses to Cargo's only when absent.
        write(&root, "both/Cargo.toml", "[package]\nname = \"c\"\n");
        write(&root, "both/pyproject.toml", "[project]\nname = \"p\"\n");
        let both = full(&root, "both")?;
        assert_eq!(both.stack.language, Language::Python);
        assert_eq!(both.name.as_deref(), Some("p"));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn package_manager_and_its_source() -> Result<(), Unmodeled> {
        let root = temp("pm");
        write(
            &root,
            "field/package.json",
            "{\"packageManager\":\"yarn@4.1\"}",
        );
        write(&root, "field/pnpm-lock.yaml", "");
        let field = full(&root, "field")?;
        assert_eq!(field.package_manager, Some("yarn"));
        assert_eq!(field.sources.package_manager, Some("package.json"));
        // An unknown tool in the field: the lockfile picks the manager, the field stays the source.
        write(&root, "odd/package.json", "{\"packageManager\":\"deno@1\"}");
        write(&root, "odd/bun.lock", "");
        let odd = full(&root, "odd")?;
        assert_eq!(odd.package_manager, Some("bun"));
        assert_eq!(odd.sources.package_manager, Some("package.json"));
        write(&root, "lock/package.json", "{}");
        write(&root, "lock/yarn.lock", "");
        write(&root, "lock/package-lock.json", "");
        let lock = full(&root, "lock")?;
        assert_eq!(lock.package_manager, Some("yarn"));
        assert_eq!(lock.sources.package_manager, Some("yarn.lock"));
        write(&root, "bare/package.json", "{}");
        let bare = full(&root, "bare")?;
        assert_eq!(bare.package_manager, None);
        assert_eq!(bare.sources.package_manager, None);
        write(&root, "bad/package.json", "{\"packageManager\":3}");
        assert_eq!(full(&root, "bad"), Err(Unmodeled));
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn monorepo_tool_and_source() -> Result<(), Unmodeled> {
        let root = temp("mono");
        let tool = |rel: &str| full(&root, rel).map(|p| p.monorepo);
        write(&root, "pn/package.json", "{}");
        write(&root, "pn/pnpm-workspace.yaml", "packages:\n  - 'p/*'\n");
        assert_eq!(
            tool("pn")?,
            Some(Monorepo {
                tool: "pnpm",
                source: "pnpm-workspace.yaml"
            })
        );
        write(&root, "pn/turbo.json", "{}");
        assert_eq!(
            tool("pn")?,
            Some(Monorepo {
                tool: "turbo",
                source: "turbo.json + pnpm-workspace.yaml"
            })
        );
        write(&root, "nx/package.json", "{}");
        write(&root, "nx/nx.json", "{}");
        assert_eq!(
            tool("nx")?,
            Some(Monorepo {
                tool: "nx",
                source: "nx.json"
            })
        );
        write(&root, "ws/package.json", "{\"workspaces\":[\"a/*\"]}");
        assert_eq!(
            tool("ws")?,
            Some(Monorepo {
                tool: "npm",
                source: "package.json workspaces"
            })
        );
        write(&root, "empty/package.json", "{}");
        write(
            &root,
            "empty/pnpm-workspace.yaml",
            "onlyBuiltDependencies: []\n",
        );
        assert_eq!(tool("empty")?, None);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn quality_gate_uses_only_scripts_that_exist() -> Result<(), Unmodeled> {
        let root = temp("gate");
        let gate = |rel: &str,
                    scripts: &str,
                    lock: Option<&str>|
         -> Result<Option<(String, String)>, Unmodeled> {
            write(
                &root,
                &format!("{rel}/package.json"),
                &format!("{{\"scripts\":{scripts}}}"),
            );
            if let Some(lock) = lock {
                write(&root, &format!("{rel}/{lock}"), "");
            }
            Ok(full(&root, rel)?.quality_gate.map(|g| (g.fast, g.full)))
        };
        let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(
            gate(
                "a",
                r#"{"check":"x","lint":"x","test":"x","test:unit":"x"}"#,
                None
            )?,
            pair(
                "npm run check",
                "npm run check && npm run lint && npm run test:unit"
            )
        );
        assert_eq!(
            gate(
                "b",
                r#"{"validate":"x","typecheck":"x"}"#,
                Some("pnpm-lock.yaml")
            )?,
            pair("pnpm run typecheck", "pnpm run validate")
        );
        assert_eq!(
            gate("c", r#"{"check:all":"x"}"#, None)?,
            pair("npm run check:all", "npm run check:all")
        );
        assert_eq!(
            gate("d", r#"{"test":"x"}"#, Some("bun.lock"))?,
            pair("bun run test", "bun run test")
        );
        assert_eq!(gate("e", r#"{"lint":1,"test":null}"#, None)?, None);
        assert_eq!(gate("f", r#""lint""#, None)?, None);
        assert_eq!(
            gate("g", r#"{"compile":"x","type-check":"x"}"#, None)?,
            pair("npm run type-check", "npm run type-check")
        );
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn node_stack_picks_every_list() -> Result<(), Unmodeled> {
        let root = temp("node");
        write(
            &root,
            "n/package.json",
            "{\"devDependencies\":{\"typescript\":\"5\",\"vitest\":\"1\",\"formik\":\"2\"},\
             \"dependencies\":{\"react\":\"18\",\"zustand\":\"4\",\"@mui/material\":\"5\",\"cron\":\"1\"}}",
        );
        let n = full(&root, "n")?;
        assert_eq!(n.stack.language, Language::Ts);
        assert_eq!(n.stack.framework, Some("react"));
        assert_eq!(n.stack.ui, Some("@mui/material"));
        assert_eq!(n.stack.forms, Some("formik"));
        assert_eq!(n.stack.state, Some("zustand"));
        assert_eq!(n.stack.test, Some("vitest"));
        assert_eq!(n.stack.worker, Some("cron"));
        assert_eq!(
            n.stack.deps,
            strings(&[
                "react",
                "zustand",
                "@mui/material",
                "cron",
                "typescript",
                "vitest",
                "formik"
            ])
        );
        write(&root, "ts/package.json", "{}");
        write(&root, "ts/tsconfig.json", "{}");
        assert_eq!(full(&root, "ts")?.stack.language, Language::Ts);
        write(&root, "js/package.json", "{}");
        assert_eq!(full(&root, "js")?.stack.language, Language::Js);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn branch_base_and_engines() -> Result<(), Unmodeled> {
        let root = temp("git-base");
        write(&root, "package.json", "{\"name\":\"x\"}");
        write(&root, ".claude/settings.json", "{}");
        write(&root, "AGENTS.md", "");
        write(&root, ".github/copilot-instructions.md", "");
        let dir = root.to_str().unwrap_or_default().to_owned();
        let recording = |args: &[&str], stdout: &str| Recording {
            tool: "git".to_owned(),
            version: "git version 2".to_owned(),
            args: ["-C", dir.as_str()]
                .iter()
                .chain(args)
                .map(|a| (*a).to_owned())
                .collect(),
            status: 0,
            stdout: stdout.to_owned(),
            stderr: String::new(),
        };
        let head = ["symbolic-ref", "--short", "refs/remotes/origin/HEAD"];
        let runner = RecordedRunner::new(vec![recording(&head, "origin/trunk\n")]);
        let found = detect_project(&root, &runner, &[])?;
        assert_eq!(found.branch_base.as_deref(), Some("trunk"));
        assert_eq!(found.sources.branch_base, Some("git"));
        assert_eq!(found.existing_engines, ["claude", "agents-md", "copilot"]);
        // No origin/HEAD: the first of main/master/develop/dev that resolves.
        let runner = RecordedRunner::new(vec![
            recording(&["rev-parse", "--verify", "--quiet", "develop"], "abc123\n"),
            recording(&["rev-parse", "--verify", "--quiet", "dev"], "abc123\n"),
        ]);
        let fallback = detect_project(&root, &runner, &[])?;
        assert_eq!(fallback.branch_base.as_deref(), Some("develop"));
        let none = detect_project(&root, &no_git(), &[])?;
        assert_eq!(none.branch_base, None);
        assert_eq!(none.sources.branch_base, None);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    // Covers: R5
    #[test]
    fn claude_infra_inventories_the_harness() -> Result<(), Unmodeled> {
        let root = temp("infra");
        write(&root, "plain/package.json", "{}");
        write(&root, "plain/CLAUDE.md", "");
        let plain = full(&root, "plain")?.claude_infra;
        assert!(plain.present && plain.has_claude_md && !plain.foreign_harness);
        write(&root, "h/package.json", "{}");
        write(&root, "h/.claude/agents/a.md", "");
        write(&root, "h/.claude/agents/b.txt", "");
        write(&root, "h/.claude/skills/one/SKILL.md", "");
        write(&root, "h/.claude/skills/empty/x.txt", "");
        write(&root, "h/.claude/skills/flat.md", "");
        write(&root, "h/.claude/settings.local.json", "{}");
        write(&root, "h/progress/p.md", "");
        write(&root, "h/specs/s1/spec.md", "");
        write(&root, "h/specs/note.md", "");
        write(&root, "h/navori.config.json", "{}");
        let h = full(&root, "h")?.claude_infra;
        assert_eq!(h.agent_files, strings(&["a.md"]));
        assert_eq!(h.skill_files, strings(&["flat.md", "one"]));
        assert!(h.present && h.foreign_harness && h.has_local_settings && !h.has_settings);
        assert!(h.has_navori_config && !h.has_agents_md && !h.has_checkpoints_md);
        assert_eq!((h.progress_files, h.specs_dirs), (1, 1));
        // progress/ alone is not "present".
        write(&root, "p/package.json", "{}");
        write(&root, "p/progress/x.md", "");
        let only_progress = full(&root, "p")?.claude_infra;
        assert!(!only_progress.present);
        assert_eq!(only_progress.progress_files, 1);
        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
