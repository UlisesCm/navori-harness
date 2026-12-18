//! Port of the read side of `lib/workspace/workspace.ts` (spec 0059 D34): the workspace registry
//! under `~/.navori/workspaces/`, `WorkspaceConfigSchema`, and `canonicalPath`.
//!
//! Errors keep the TS split: [`Stop::Throw`] is a `WorkspaceError` (or a filesystem throw) the
//! caller catches the way the TS does, and [`Stop::Delegate`] is a branch the port does not
//! reproduce, so the command hands its argv to the TS before any output.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use regex::Regex;

thread_local! {
    /// While set, [`list`] and [`load`] read a legacy `<name>.json` in place instead of stopping,
    /// so a caller can decide everything BEFORE it moves the first file.
    static PLANNING_LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` reading the legacy workspace layout as if [`migrate_legacy_all`] had already moved it,
/// without touching the disk.
pub fn planning_legacy<T>(f: impl FnOnce() -> T) -> T {
    /// Restores the flag on drop, also when the closure panics.
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PLANNING_LEGACY.set(self.0);
        }
    }
    let _restore = Restore(PLANNING_LEGACY.replace(true));
    f()
}

use crate::fs::Fs;
use crate::js_json::{self, JsObject, JsValue};
use crate::platform::paths;
use crate::posix::{basename, dirname, js_trim, normalize};
use crate::process::{Env, ProcessRunner, Request};

/// Why a read did not produce a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The TS throws here; its caller catches it.
    Throw,
    /// Only the TS reproduces this branch.
    Delegate(&'static str),
}

const MANIFEST_NAME: &str = "workspace.json";

/// The fields of a validated workspace the ported commands read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// `name`: the manifest's own name, which the title of init's defaults note prints.
    pub name: String,
    /// `defaults.language`.
    pub language: Option<String>,
    /// `repos[].path`, in order.
    pub repo_paths: Vec<String>,
    /// `repos[].name`, aligned with [`Self::repo_paths`].
    pub repo_names: Vec<String>,
    /// The rest of `defaults` (`language` is [`Self::language`]).
    pub defaults: Defaults,
}

/// `defaults` of a workspace manifest, the fields `scanWorkspaceDrift` compares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Defaults {
    /// `defaults.branchBase`.
    pub branch_base: Option<String>,
    /// `defaults.prTarget`.
    pub pr_target: Option<String>,
    /// `defaults.commits`.
    pub commits: Option<String>,
    /// `defaults.engines`.
    pub engines: Option<Vec<String>>,
    /// `defaults.plugins` as `(id, enabled)`, in `Object.entries` order.
    pub plugins: Vec<(String, bool)>,
}

/// `/^[a-z0-9][a-z0-9-]*$/`, the shape of every workspace and repo name.
#[must_use]
pub fn kebab(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `safeHomedir()`: `HOME`, which must be absolute. Without `HOME` Node asks the password
/// database, which the port does not.
///
/// # Errors
/// [`Stop::Throw`] for a relative `HOME`, [`Stop::Delegate`] when it is unset, empty or not UTF-8.
pub fn home(env: &Env) -> Result<PathBuf, Stop> {
    // Unix: `HOME`. Windows: `HOME` (Git Bash) or `USERPROFILE`; see `platform::env::home`.
    let home = crate::platform::env::home(env).ok_or(Stop::Delegate("HOME is unset"))?;
    if home.to_str().is_none() {
        return Err(Stop::Delegate("HOME is not UTF-8"));
    }
    if !home.is_absolute() {
        return Err(Stop::Throw);
    }
    Ok(home)
}

/// `workspacesRoot()`.
///
/// # Errors
/// As [`home`].
pub fn root(env: &Env) -> Result<PathBuf, Stop> {
    Ok(home(env)?.join(".navori").join("workspaces"))
}

/// The filesystem every write under the workspace registry goes through: a store at
/// [`root`], nothing outside it.
///
/// # Errors
/// [`Stop::Throw`] when the registry root is refused as a store (it is the home directory, `/`)
/// or cannot be resolved; otherwise as [`home`].
pub fn store_fs(env: &Env) -> Result<crate::fs::RealFs, Stop> {
    let store = crate::contain::StoreRoot::new(&root(env)?, None).map_err(|_| Stop::Throw)?;
    Ok(crate::fs::RealFs::store(&store))
}

/// `workspaceDirectory(name)`.
///
/// # Errors
/// [`Stop::Throw`] for a name that is not kebab-case; otherwise as [`home`].
pub fn directory(env: &Env, name: &str) -> Result<PathBuf, Stop> {
    if !kebab(name) {
        return Err(Stop::Throw);
    }
    Ok(root(env)?.join(name))
}

fn names(dir: &Path) -> Result<Vec<String>, Stop> {
    let entries = fs::read_dir(dir).map_err(|_| Stop::Throw)?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| Stop::Throw)?;
        names.push(
            entry
                .file_name()
                .into_string()
                .map_err(|_| Stop::Delegate("non-UTF-8 workspace entry"))?,
        );
    }
    Ok(names)
}

/// `listWorkspaces()`. A legacy `<name>.json` that would be migrated is a write: delegated.
///
/// # Errors
/// As [`root`]; [`Stop::Throw`] when the root cannot be read.
pub fn list(env: &Env) -> Result<Vec<String>, Stop> {
    let root = root(env)?;
    if !root.exists() {
        return Ok(Vec::new());
    }
    let entries = names(&root)?;
    let mut legacy = Vec::new();
    for entry in &entries {
        if let Some(name) = entry.strip_suffix(".json")
            && kebab(name)
            && !root.join(name).join(MANIFEST_NAME).exists()
        {
            if PLANNING_LEGACY.get() {
                legacy.push(name.to_owned());
                continue;
            }
            return Err(Stop::Delegate("legacy workspace layout"));
        }
    }
    let mut out: Vec<String> = entries
        .into_iter()
        .filter(|entry| {
            let full = root.join(entry);
            fs::metadata(&full).is_ok_and(|meta| meta.is_dir()) && full.join(MANIFEST_NAME).exists()
        })
        .collect();
    out.extend(legacy);
    // `Array.prototype.sort`: UTF-16 code units, which is byte order for the kebab names that load.
    out.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(out)
}

/// `migrateLegacyLayoutIfNeeded(name)`: moves the legacy `<name>.json` into
/// `<name>/workspace.json`. Idempotent: a no-op when there is no legacy file or the new manifest
/// already exists. The copy keeps bytes and mode; removing the legacy file is best effort.
///
/// # Errors
/// [`Stop::Throw`] for an invalid name or a failing `mkdir`/copy (the TS throws), otherwise as
/// [`home`].
pub fn migrate_legacy(fs: &mut dyn Fs, env: &Env, name: &str) -> Result<(), Stop> {
    let dir = directory(env, name)?;
    let legacy = root(env)?.join(format!("{name}.json"));
    let current = dir.join(MANIFEST_NAME);
    if !legacy.exists() || current.exists() {
        return Ok(());
    }
    fs.mkdir_all(&dir).map_err(|_| Stop::Throw)?;
    fs.copy(&legacy, &current).map_err(|_| Stop::Throw)?;
    // `rmSync(legacy, { force: true })` inside a `try`: the new manifest is already in place.
    let _ = fs.remove(&legacy, false);
    Ok(())
}

/// The migration `listWorkspaces()` runs before it lists: every kebab-case `<name>.json` at the
/// workspaces root. A missing root is a no-op; a stray non-kebab file is skipped.
///
/// # Errors
/// [`Stop::Throw`] when the root cannot be read or a migration fails, [`Stop::Delegate`] for a
/// non-UTF-8 entry, otherwise as [`home`].
pub fn migrate_legacy_all(fs: &mut dyn Fs, env: &Env) -> Result<(), Stop> {
    let root = root(env)?;
    if !root.exists() {
        return Ok(());
    }
    for entry in names(&root)? {
        if let Some(name) = entry.strip_suffix(".json")
            && kebab(name)
        {
            migrate_legacy(fs, env, name)?;
        }
    }
    Ok(())
}

/// A string member zod reads, `Err` when the value is not a string or holds a lone surrogate.
fn string(value: &JsValue) -> Result<Option<String>, Stop> {
    match value {
        JsValue::String(s) => s
            .to_rust()
            .map(Some)
            .ok_or(Stop::Delegate("lone surrogate in workspace")),
        _ => Ok(None),
    }
}

/// `z.string().optional()` (and its regex form): absent passes, anything else must be a matching
/// string.
fn optional_string(
    object: &JsObject,
    key: &str,
    valid: impl Fn(&str) -> bool,
) -> Result<Result<Option<String>, ()>, Stop> {
    match object.get(key) {
        None | Some(JsValue::Undefined) => Ok(Ok(None)),
        Some(value) => Ok(match string(value)? {
            Some(text) if valid(&text) => Ok(Some(text)),
            _ => Err(()),
        }),
    }
}

static TICKETS_DIR: std::sync::LazyLock<Option<Regex>> =
    std::sync::LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_\-./]*$").ok());

/// `defaults` validated: `Err(())` when zod rejects it, else its language and the rest.
type ValidDefaults = Result<(Option<String>, Defaults), ()>;

fn defaults_valid(value: Option<&JsValue>) -> Result<ValidDefaults, Stop> {
    let object = match value {
        None | Some(JsValue::Undefined) => return Ok(Ok((None, Defaults::default()))),
        Some(JsValue::Object(object)) => object,
        Some(_) => return Ok(Err(())),
    };
    let any = |_: &str| true;
    let Ok(branch_base) = optional_string(object, "branchBase", any)? else {
        return Ok(Err(()));
    };
    let Ok(pr_target) = optional_string(object, "prTarget", any)? else {
        return Ok(Err(()));
    };
    let commits = |v: &str| matches!(v, "conventional" | "conventional-es" | "free");
    let Ok(commits) = optional_string(object, "commits", commits)? else {
        return Ok(Err(()));
    };
    let Ok(language) = optional_string(object, "language", |v| matches!(v, "es" | "en"))? else {
        return Ok(Err(()));
    };
    let engines = match object.get("engines") {
        None | Some(JsValue::Undefined) => None,
        Some(JsValue::Array(items)) => {
            let mut engines = Vec::new();
            for item in items {
                let Some(engine) = string(item)? else {
                    return Ok(Err(()));
                };
                engines.push(engine);
            }
            Some(engines)
        }
        Some(_) => return Ok(Err(())),
    };
    let mut plugins = Vec::new();
    match object.get("plugins") {
        None | Some(JsValue::Undefined) => {}
        Some(JsValue::Object(entries)) => {
            for (key, plugin) in entries.ordered() {
                let Some(key) = key.to_rust() else {
                    return Err(Stop::Delegate("lone surrogate in workspace"));
                };
                let JsValue::Object(plugin) = plugin else {
                    return Ok(Err(()));
                };
                let Some(JsValue::Bool(enabled)) = plugin.get("enabled") else {
                    return Ok(Err(()));
                };
                plugins.push((key, *enabled));
            }
        }
        Some(_) => return Ok(Err(())),
    }
    let defaults = Defaults {
        branch_base,
        pr_target,
        commits,
        engines,
        plugins,
    };
    Ok(Ok((language, defaults)))
}

/// `WorkspaceConfigSchema.safeParse(parsed)`: `Ok(None)` when zod rejects it.
///
/// # Errors
/// [`Stop::Delegate`] for a value only JS reads (a lone surrogate).
pub fn validate(value: &JsValue) -> Result<Option<Workspace>, Stop> {
    let JsValue::Object(object) = value else {
        return Ok(None);
    };
    let any = |_: &str| true;
    if optional_string(object, "$schema", any)?.is_err()
        || optional_string(object, "description", any)?.is_err()
    {
        return Ok(None);
    }
    let name = match object.get("name").map(string).transpose()?.flatten() {
        Some(name) if kebab(&name) => name,
        _ => return Ok(None),
    };
    let tickets = |dir: &str| {
        TICKETS_DIR.as_ref().is_some_and(|re| re.is_match(dir))
            && !dir.split('/').any(|s| s == "..")
    };
    if optional_string(object, "ticketsDir", tickets)?.is_err() {
        return Ok(None);
    }
    let Ok((language, defaults)) = defaults_valid(object.get("defaults"))? else {
        return Ok(None);
    };
    let mut repo_paths = Vec::new();
    let mut repo_names = Vec::new();
    match object.get("repos") {
        None | Some(JsValue::Undefined) => {}
        Some(JsValue::Array(repos)) => {
            for repo in repos {
                let JsValue::Object(repo) = repo else {
                    return Ok(None);
                };
                let name = match repo.get("name").map(string).transpose()?.flatten() {
                    Some(name) if kebab(&name) => name,
                    _ => return Ok(None),
                };
                let path = match repo.get("path").map(string).transpose()?.flatten() {
                    Some(path) if !path.is_empty() => path,
                    _ => return Ok(None),
                };
                for key in ["stack", "description", "branchBase"] {
                    if optional_string(repo, key, any)?.is_err() {
                        return Ok(None);
                    }
                }
                repo_paths.push(path);
                repo_names.push(name);
            }
        }
        Some(_) => return Ok(None),
    }
    Ok(Some(Workspace {
        name,
        language,
        repo_paths,
        repo_names,
        defaults,
    }))
}

/// `loadWorkspace(name)`: `None` without a manifest.
///
/// # Errors
/// [`Stop::Throw`] for an invalid name, an unreadable manifest, invalid JSON or a schema failure;
/// [`Stop::Delegate`] for a legacy layout to migrate or JSON only JS reads.
pub fn load(env: &Env, name: &str) -> Result<Option<Workspace>, Stop> {
    let legacy = root(env)?.join(format!("{name}.json"));
    let dir = directory(env, name)?;
    let mut path = dir.join(MANIFEST_NAME);
    if legacy.exists() && !path.exists() {
        if !PLANNING_LEGACY.get() {
            return Err(Stop::Delegate("legacy workspace layout"));
        }
        // Planning: read the manifest where the migration would move it from.
        path = legacy;
    }
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path).map_err(|_| Stop::Throw)?;
    let text = String::from_utf8(bytes).map_err(|_| Stop::Delegate("workspace is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    // `JSON.parse` throws on invalid text: the TS's `loadWorkspace` throws, a caller skips it.
    let parsed = match js_json::parse_checked(text) {
        Ok(parsed) => parsed,
        Err(js_json::ParseFailure::Invalid(_)) => return Err(Stop::Throw),
        Err(js_json::ParseFailure::Unmodeled) => {
            return Err(Stop::Delegate("workspace JSON outside the model"));
        }
    };
    validate(&parsed)?.map(Some).ok_or(Stop::Throw)
}

/// Whether `text` is an absolute path: rooted at `/`, or (Windows) at a drive (`C:/`).
fn is_absolute(text: &str) -> bool {
    text.starts_with('/')
        || (text.as_bytes().get(1) == Some(&b':') && text.as_bytes().get(2) == Some(&b'/'))
}

/// `path.resolve(input)` from `cwd`, lexical. Windows spellings (`C:\x`, `\\?\C:\x`) are read in
/// their `/` form first, so a drive path is absolute and every key compares by text.
#[must_use]
pub fn resolve(cwd: &str, input: &str) -> String {
    let key = |text: &str| paths::to_key(Path::new(text));
    let (cwd, input) = (key(cwd), key(input));
    let joined = if is_absolute(&input) {
        input
    } else {
        format!("{cwd}/{input}")
    };
    let normal = normalize(&joined);
    match normal.strip_suffix('/') {
        Some(stripped) if !stripped.is_empty() => stripped.to_owned(),
        _ => normal,
    }
}

/// `canonicalPath(input)`: `realpath` of the resolved path, or the resolved path itself. On Windows
/// the result is the `/` key without the `\\?\` prefix, like every other stored path.
///
/// # Errors
/// [`Stop::Delegate`] when the real path is not UTF-8.
pub fn canonical(cwd: &str, input: &str) -> Result<String, Stop> {
    let absolute = resolve(cwd, input);
    match fs::canonicalize(&absolute) {
        Ok(real) => {
            real.to_str()
                .ok_or(Stop::Delegate("real path is not UTF-8"))?;
            paths::canonical_key(&real).map_err(|_| Stop::Delegate("real path is not UTF-8"))
        }
        Err(_) => Ok(absolute),
    }
}

/// `resolveWorkspacesForCwd(cwd)`: every workspace with a repo equal to or containing `cwd`. A
/// workspace that fails to load is skipped, as the TS does.
///
/// # Errors
/// As [`list`], and any [`Stop::Delegate`] of a workspace.
pub fn for_cwd(env: &Env, cwd: &str) -> Result<Vec<String>, Stop> {
    let target = canonical(cwd, cwd)?;
    let mut out = Vec::new();
    for name in list(env)? {
        let workspace = match load(env, &name) {
            Ok(Some(workspace)) => workspace,
            Ok(None) | Err(Stop::Throw) => continue,
            Err(stop) => return Err(stop),
        };
        for repo in &workspace.repo_paths {
            let path = canonical(cwd, repo)?;
            if target == path || target.starts_with(&format!("{path}/")) {
                out.push(name);
                break;
            }
        }
    }
    Ok(out)
}

/// Variables that pin git to a repository; `gitOut` strips them so the command reads `cwd`.
const GIT_PINNING: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
];

/// `gitOut(cwd, args)`: stdout of `git` when it exits 0, `None` when it fails or outlives its
/// 10 s budget. Stderr is discarded. `env` goes through whole except the four variables that pin
/// a repository, so settings such as `GIT_CONFIG_GLOBAL` still apply.
///
/// # Errors
/// [`Stop::Delegate`] when git's stdout is not UTF-8 (Node would decode it with replacements).
pub fn git_out(
    runner: &dyn ProcessRunner,
    cwd: &Path,
    args: &[&str],
    env: &Env,
) -> Result<Option<String>, Stop> {
    let env: Vec<(OsString, OsString)> = env
        .iter()
        .filter(|(key, _)| !GIT_PINNING.iter().any(|name| key == name))
        .cloned()
        .collect();
    let request = Request {
        program: "git",
        args,
        cwd,
        env: &env,
        input: None,
        timeout: Duration::from_secs(10),
    };
    match runner.run(&request) {
        Ok(output) if output.status.success() => String::from_utf8(output.stdout)
            .map(Some)
            .map_err(|_| Stop::Delegate("git output is not UTF-8")),
        Ok(_) | Err(_) => Ok(None),
    }
}

/// `findWorkspacesForPath(path)`: every workspace with a repo whose canonical path equals the
/// canonical `path`. A workspace that fails to load is skipped. Relative paths, in `path` and in
/// the registry, resolve against `process_cwd` (the TS uses `process.cwd()`).
///
/// # Errors
/// As [`list`] and [`canonical`], and any [`Stop::Delegate`] of a workspace.
pub fn find_for_path(env: &Env, process_cwd: &str, path: &str) -> Result<Vec<String>, Stop> {
    let target = canonical(process_cwd, path)?;
    let mut matches = Vec::new();
    for name in list(env)? {
        let workspace = match load(env, &name) {
            Ok(Some(workspace)) => workspace,
            Ok(None) | Err(Stop::Throw) => continue,
            Err(stop) => return Err(stop),
        };
        for repo in &workspace.repo_paths {
            if canonical(process_cwd, repo)? == target {
                matches.push(name);
                break;
            }
        }
    }
    Ok(matches)
}

/// `isRegisteredCheckout(toplevel)` (#1097): is the checkout the user registered? Either it is a
/// registered repo of some workspace, or it is a linked worktree whose main repo is registered
/// and lists it in `git worktree list --porcelain` (a verified back-link: `.git/commondir` is
/// plain repo content, so it is never trusted alone).
///
/// # Errors
/// As [`find_for_path`] and [`git_out`].
pub fn is_registered_checkout(
    env: &Env,
    process_cwd: &str,
    toplevel: &str,
    runner: &dyn ProcessRunner,
) -> Result<bool, Stop> {
    let top = canonical(process_cwd, toplevel)?;
    if !find_for_path(env, process_cwd, &top)?.is_empty() {
        return Ok(true);
    }
    let common_args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let Some(common) = git_out(runner, Path::new(&top), &common_args, env)?
        .map(|out| js_trim(&out).to_owned())
        .filter(|out| !out.is_empty())
    else {
        return Ok(false);
    };
    let common_dir = canonical(process_cwd, &common)?;
    if basename(&common_dir) != ".git" {
        return Ok(false);
    }
    let main = dirname(&common_dir);
    if main == top || find_for_path(env, process_cwd, main)?.is_empty() {
        return Ok(false);
    }
    let Some(listing) = git_out(
        runner,
        Path::new(main),
        &["worktree", "list", "--porcelain"],
        env,
    )?
    else {
        return Ok(false);
    };
    for line in listing.split('\n') {
        if let Some(path) = line.strip_prefix("worktree ")
            && canonical(process_cwd, path)? == top
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
