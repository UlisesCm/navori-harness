//! Port of `scanCodexHealth` (`commands/doctor.ts`, spec 0007 M5, 0035 D10/D14, 0041 R4/R32),
//! its helpers and the checks they call: the marker balance of `.codex/config.toml`, the
//! executable bit of the rendered hooks, `codex --version` against the minimum and the last
//! verified version, the trust of the project and its hooks, the hooks other git worktrees have
//! not approved, hooks git does not track, and rendered agent models older than their family.
//!
//! Everything is read-only. The probes run in the TS's order and number: `codex --version`, then
//! `git rev-parse` (only when `.codex/hooks` exists) and one `git ls-files` per hook, then the
//! trust read and, in a work tree, a second `git rev-parse` and `git worktree list`.
//!
//! Every spot where the TS throws, or where Rust cannot tell what the TS would read, answers
//! [`Unmodeled`] so the caller delegates before any output: a `config.toml` or `hooks` directory
//! that cannot be read, a non-UTF-8 name, a plugin that declares hooks, a `HOME` Node resolves
//! differently, and a machine-global `config.toml` the TOML parser
//! of this crate and the TS's might read differently ([`read_codex_home_config`]).

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::config::Config;
use crate::diagnose::health::{Unmodeled, configured_engines};
use crate::js_json::JsValue;
use crate::platform::fsmeta;
use crate::posix::{self, js_trim};
use crate::process::{Env, ProcessRunner, Request};
use crate::render::codex_engine::MIN_CODEX_VERSION;
use crate::render::codex_hooks::{ResolvedCodexHook, resolve_codex_hooks};
use crate::render::codex_profile::{ProfileRow, ProfileRowOrigin, project_codex_profiles};
use crate::render::codex_trust::{CodexTrustState, TrustStatus, trust_state_from};
use crate::render::harness_plan::resolve_harness_plan;
use crate::render::plugins::PluginsLoadResult;
use crate::render::presets::load_preset;
use crate::semver::{compare, is_downgrade};
use crate::workspace::registry::{self, Stop};

/// `lastVerifiedCodexVersion()`: the newest version the parity table was verified against (the
/// maximum of every `limite-codex` source and every passing probe). Copied from
/// `engines/shared/codex-parity.ts`; `codex_trust_toml_parity.rs` pins it against the TS.
pub const LAST_VERIFIED_CODEX_VERSION: &str = "0.160.0";

/// `execFileSync(.., { timeout: 5000 })` of `codex --version` and `git worktree list` (#268).
const PROBE_TIMEOUT: Duration = Duration::from_millis(5000);
/// `execFileSync` without a timeout: the bound only guards a hung child.
const UNBOUNDED: Duration = Duration::from_secs(60 * 60);
/// `execFileSync`'s default `maxBuffer`.
const MAX_BUFFER: usize = 1024 * 1024;

/// A version the installed Codex reports against the one it is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFinding {
    /// What `codex --version` printed.
    pub found: String,
    /// The minimum (`versionWarning`) or the last verified version (`versionUnverified`).
    pub against: String,
}

/// A hook another git worktree has not approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeHook {
    /// The hook's script id.
    pub hook: String,
    /// The worktree's path, as `git worktree list` prints it.
    pub path: String,
}

/// `StaleCodexModel`: a rendered agent model older than what its family resolves to now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCodexModel {
    /// The agent's native name.
    pub agent: String,
    /// The model on disk.
    pub rendered: String,
    /// What render would write now.
    pub current: String,
}

/// `CodexHealth`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHealth {
    /// `.codex/config.toml` has an unbalanced navori managed block. Flips `ok`.
    pub config_malformed: bool,
    /// Rendered hook scripts without the executable bit, `.codex/hooks/<name>`.
    pub hooks_not_executable: Vec<String>,
    /// The installed Codex is below the minimum (`found`, `against` = minimum).
    pub version_warning: Option<VersionFinding>,
    /// The installed Codex is newer than the last verified (`against` = verified).
    pub version_unverified: Option<VersionFinding>,
    /// Project and hook trust; a placeholder (trusted, no hooks) when `trust_read_error` is set.
    /// An untrusted project flips `ok`.
    pub trust: CodexTrustState,
    /// Set when reading the trust state failed (a relative `CODEX_HOME`): `trust` is no verdict.
    pub trust_read_error: Option<String>,
    /// Hooks not approved in the other worktrees, one per hook.
    pub worktree_hooks_unapproved: Vec<WorktreeHook>,
    /// Why scanning the other worktrees failed (`worktreeScanError`). Text, not contract: Node's
    /// own message differs.
    pub worktree_scan_error: Option<String>,
    /// Rendered hooks git does not track, `.codex/hooks/<name>`.
    pub guard_not_versioned: Vec<String>,
    /// Rendered models older than their family's current resolution.
    pub stale_models: Vec<StaleCodexModel>,
}

fn member<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

/// `codexHome()` from `env`: the directory, or the message the TS throws with (`Ok(Err)`).
/// [`Unmodeled`] where Node would resolve the home differently or the value is not UTF-8.
pub(crate) fn codex_home(env: &Env) -> Result<Result<String, String>, Unmodeled> {
    let value = env
        .iter()
        .rev()
        .find(|(key, _)| key == "CODEX_HOME")
        .map(|(_, value)| value.to_str().ok_or(Unmodeled))
        .transpose()?;
    if let Some(dir) = value.filter(|dir| !dir.is_empty()) {
        return Ok(if crate::posix::is_absolute(dir) {
            Ok(dir.to_owned())
        } else {
            Err(format!(
                "CODEX_HOME must be an absolute path (got '{dir}')."
            ))
        });
    }
    match registry::home(env) {
        Ok(home) => {
            let home = home.into_os_string().into_string().map_err(|_| Unmodeled)?;
            Ok(Ok(posix::join(&[&home, ".codex"])))
        }
        Err(Stop::Throw) => Ok(Err(
            "Could not determine home directory: HOME env var is empty or not absolute. Set HOME explicitly (e.g. 'HOME=/home/runner') before running navori.".to_owned(),
        )),
        Err(Stop::Delegate(_)) => Err(Unmodeled),
    }
}

/// `readCodexHomeConfig(path)`: `Ok(None)` for a file that is absent, unreadable or that no
/// parser reads (every hook is then `Untrusted`).
///
/// # Errors
/// [`Unmodeled`] for a file whose TOML this crate's parser and the TS's (`smol-toml`) may read
/// differently: it parses here but holds a construct only one of them takes, or it does not parse
/// here. `codex_trust_toml_parity.rs` pins the classes against the TS.
pub fn read_codex_home_config(path: &Path) -> Result<Option<toml::Table>, Unmodeled> {
    let Ok(bytes) = std::fs::read(path) else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    match text.parse::<toml::Table>() {
        Ok(table) if home_config_is_unambiguous(&text) => Ok(Some(table)),
        _ => Err(Unmodeled),
    }
}

/// Whether the TS's TOML reader and this crate's agree on a text this crate parses. They read the
/// same on every class `codex_trust_toml_parity.rs` pins (dates, dotted, quoted and literal keys,
/// duplicate tables, inline tables, a BOM, non-UTF-8 bytes) but one: a leap second (`23:59:60`)
/// parses here and `smol-toml` rejects it, which would turn an untrusted project into a trusted
/// one. Any `:60` time delegates, wherever it sits in the file.
fn home_config_is_unambiguous(text: &str) -> bool {
    static LEAP_SECOND: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"[0-9]{2}:[0-9]{2}:60").ok());
    LEAP_SECOND.as_ref().is_some_and(|re| !re.is_match(text))
}

/// `scanCodexHealth(cwd, config)`: `Ok(None)` unless the config enables `codex` and `.codex/`
/// exists. `plugins` is the `loadEnabledPlugins` result; every child process goes through
/// `runner` with `env`.
///
/// # Errors
/// [`Unmodeled`] as the module docs list.
pub fn scan_codex_health(
    cwd: &Path,
    config: &Config,
    plugins: &PluginsLoadResult,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<Option<CodexHealth>, Unmodeled> {
    let engines = configured_engines(&config.data).ok_or(Unmodeled)?;
    let codex_dir = cwd.join(".codex");
    if !engines.iter().any(|engine| engine == "codex") || !codex_dir.exists() {
        return Ok(None);
    }
    let cwd_text = cwd.to_str().ok_or(Unmodeled)?;
    let probe = Probe {
        cwd,
        cwd_text,
        runner,
        env,
    };

    // (a) config.toml managed-block balance. `existsSync` then `readFileSync`: a read that
    // fails after the file exists throws in the TS.
    let toml_path = codex_dir.join("config.toml");
    let config_malformed = if toml_path.exists() {
        let bytes = std::fs::read(&toml_path).map_err(|_| Unmodeled)?;
        let body = String::from_utf8_lossy(&bytes);
        body.matches("navori:managed start").count() != body.matches("navori:managed end").count()
    } else {
        false
    };

    // (b) hooks executable bit.
    let hooks_dir = codex_dir.join("hooks");
    let hooks_dir_exists = hooks_dir.exists();
    let hook_scripts = if hooks_dir_exists {
        hook_script_names(&hooks_dir)?
    } else {
        Vec::new()
    };
    let mut hooks_not_executable = Vec::new();
    for name in &hook_scripts {
        // `statSync` failing skips the file rather than guess.
        if let Ok(meta) = std::fs::metadata(hooks_dir.join(name))
            && fsmeta::is_executable(&meta) == Some(false)
        {
            hooks_not_executable.push(format!(".codex/hooks/{name}"));
        }
    }

    // (c) `codex --version`: best effort, an absent or failing binary is no finding.
    let (version_warning, version_unverified) = probe.codex_version();

    // (e) hook scripts tracked by git; only meaningful inside a work tree.
    let mut guard_not_versioned = Vec::new();
    if hooks_dir_exists && probe.is_work_tree() {
        // The TS lists the directory a second time here.
        for name in hook_script_names(&hooks_dir)? {
            let rel = format!(".codex/hooks/{name}");
            if !probe.is_tracked(&rel) {
                guard_not_versioned.push(rel);
            }
        }
    }

    // Spec 0035 D10/T10: read-only trust check.
    let hooks = resolve_codex_hooks(&config.data, &plugins.loaded).ok_or(Unmodeled)?;
    let root = posix::resolve(cwd_text, "");
    let toml_text = posix::join(&[cwd_text, ".codex", "config.toml"]);
    let (trust, trust_read_error) = match codex_home(env)? {
        Ok(home) => {
            let home_config =
                read_codex_home_config(Path::new(&posix::join(&[&home, "config.toml"])))?;
            let state = trust_state_from(home_config.as_ref(), &root, &toml_text, &hooks, "")
                .ok_or(Unmodeled)?;
            (state, None)
        }
        // A bad `CODEX_HOME` degrades to a warning; the placeholder must not flip the verdict.
        Err(message) => (
            CodexTrustState {
                project_trusted: true,
                hooks: Vec::new(),
            },
            Some(message),
        ),
    };
    let (worktree_hooks_unapproved, worktree_scan_error) = if trust_read_error.is_none() {
        probe.worktree_trust(&hooks, env)?
    } else {
        (Vec::new(), None)
    };

    Ok(Some(CodexHealth {
        config_malformed,
        hooks_not_executable,
        version_warning,
        version_unverified,
        trust,
        trust_read_error,
        worktree_hooks_unapproved,
        worktree_scan_error,
        guard_not_versioned,
        stale_models: scan_stale_codex_models(cwd, config, env)?,
    }))
}

/// The `*.sh` regular files of `hooks_dir` in `readdirSync` order (byte order). Symlinks and
/// directories are not `isFile()`.
fn hook_script_names(hooks_dir: &Path) -> Result<Vec<String>, Unmodeled> {
    let entries = std::fs::read_dir(hooks_dir).map_err(|_| Unmodeled)?;
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| Unmodeled)?;
        let name = entry.file_name().into_string().map_err(|_| Unmodeled)?;
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && name.ends_with(".sh") {
            names.push(name);
        }
    }
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    Ok(names)
}

/// The child processes of the scan, run from the repo with the process environment.
struct Probe<'a> {
    cwd: &'a Path,
    cwd_text: &'a str,
    runner: &'a dyn ProcessRunner,
    env: &'a Env,
}

impl Probe<'_> {
    /// `execFileSync(program, args, { stdio: ["ignore", "pipe", "ignore"], timeout })`: stdout
    /// when it exits 0 within its budget and `maxBuffer`, `None` where the TS call throws.
    fn exec(&self, program: &str, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
        let output = self
            .runner
            .run(&Request {
                program,
                args,
                cwd: self.cwd,
                env: self.env,
                input: None,
                timeout,
            })
            .ok()?;
        (output.status.code() == Some(0) && output.stdout.len() <= MAX_BUFFER)
            .then_some(output.stdout)
    }

    /// `isGitWorkTree(cwd)`.
    fn is_work_tree(&self) -> bool {
        self.exec(
            "git",
            &["-C", self.cwd_text, "rev-parse", "--is-inside-work-tree"],
            UNBOUNDED,
        )
        .is_some_and(|out| js_trim(&String::from_utf8_lossy(&out)) == "true")
    }

    /// `isTrackedByGit(cwd, rel)`.
    fn is_tracked(&self, rel: &str) -> bool {
        self.exec(
            "git",
            &["-C", self.cwd_text, "ls-files", "--error-unmatch", rel],
            UNBOUNDED,
        )
        .is_some()
    }

    /// The `codex --version` findings (`versionWarning`, `versionUnverified`).
    fn codex_version(&self) -> (Option<VersionFinding>, Option<VersionFinding>) {
        static VERSION: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"[0-9]+\.[0-9]+\.[0-9]+").ok());
        let Some(out) = self.exec("codex", &["--version"], PROBE_TIMEOUT) else {
            return (None, None);
        };
        let text = String::from_utf8_lossy(&out);
        let Some(found) = VERSION
            .as_ref()
            .and_then(|re| re.find(&text))
            .map(|m| m.as_str().to_owned())
        else {
            return (None, None);
        };
        let warning = is_downgrade(Some(MIN_CODEX_VERSION), Some(&found)).then(|| VersionFinding {
            found: found.clone(),
            against: MIN_CODEX_VERSION.to_owned(),
        });
        let unverified = (compare(Some(&found), Some(LAST_VERIFIED_CODEX_VERSION))
            == Some(std::cmp::Ordering::Greater))
        .then(|| VersionFinding {
            found,
            against: LAST_VERIFIED_CODEX_VERSION.to_owned(),
        });
        (warning, unverified)
    }

    /// `scanWorktreeTrust(cwd, hooks)`: hooks not approved in the OTHER worktrees, and the
    /// `worktreeScanError` the TS keeps when `git worktree list` or the path resolution fails.
    /// What Rust cannot tell from the TS stays [`Unmodeled`].
    fn worktree_trust(
        &self,
        hooks: &[ResolvedCodexHook],
        env: &Env,
    ) -> Result<(Vec<WorktreeHook>, Option<String>), Unmodeled> {
        if !self.is_work_tree() {
            return Ok((Vec::new(), None));
        }
        let Some(listing) = self.exec(
            "git",
            &["-C", self.cwd_text, "worktree", "list", "--porcelain"],
            PROBE_TIMEOUT,
        ) else {
            let message = format!(
                "Command failed: git -C {} worktree list --porcelain",
                self.cwd_text
            );
            return Ok((Vec::new(), Some(message)));
        };
        let listing = String::from_utf8_lossy(&listing);
        let resolved = posix::resolve(self.cwd_text, "");
        let Ok(real) = std::fs::canonicalize(&resolved) else {
            let message = format!("ENOENT: no such file or directory, realpath '{resolved}'");
            return Ok((Vec::new(), Some(message)));
        };
        let real = real.to_str().ok_or(Unmodeled)?.to_owned();
        let Ok(home) = codex_home(env)? else {
            return Err(Unmodeled);
        };
        let home_config_path = posix::join(&[&home, "config.toml"]);
        let mut unapproved = Vec::new();
        for line in listing.split('\n') {
            let Some(path) = line.strip_prefix("worktree ") else {
                continue;
            };
            if path == real || path == resolved {
                continue;
            }
            let toml_path = posix::join(&[path, ".codex", "config.toml"]);
            if !Path::new(&toml_path).exists() {
                continue;
            }
            let home_config = read_codex_home_config(Path::new(&home_config_path))?;
            let state = trust_state_from(home_config.as_ref(), path, &toml_path, hooks, "")
                .ok_or(Unmodeled)?;
            for hook in state.hooks {
                if hook.status != TrustStatus::Trusted {
                    unapproved.push(WorktreeHook {
                        hook: hook.script,
                        path: path.to_owned(),
                    });
                }
            }
        }
        Ok((unapproved, None))
    }
}

/// `projectCodexProfiles` over the plan of a codex repo, with the catalog path it read (`None`
/// where `codexHome()` throws): what the stale-model scan and the doctor report both need.
pub(crate) fn codex_profile_rows(
    cwd: &Path,
    config: &Config,
    env: &Env,
) -> Result<(Vec<ProfileRow>, Option<String>), Unmodeled> {
    // `defaultCodexCatalogPath()`: null where `codexHome()` throws.
    let catalog = match codex_home(env)? {
        Ok(home) => Some(posix::join(&[&home, "models_cache.json"])),
        Err(_) => None,
    };
    let preset_id = match member(&config.data, "preset") {
        Some(JsValue::String(text)) => text.to_rust().ok_or(Unmodeled)?,
        _ => return Err(Unmodeled),
    };
    let preset = if preset_id == "custom" {
        None
    } else {
        load_preset(&preset_id, cwd).map_err(|_| Unmodeled)?
    };
    let plan = resolve_harness_plan(&config.data, preset.as_ref(), false, Some("codex"));
    let rows = project_codex_profiles(
        cwd,
        &config.data,
        catalog.as_deref().map(Path::new),
        &plan.agents,
    )
    .map_err(|_| Unmodeled)?;
    Ok((rows, catalog))
}

/// `scanStaleCodexModels(cwd, config)`: rendered agent models older than their family's current
/// resolution. A pinned model, a project-native agent and an agent without a rendered model are
/// silent.
fn scan_stale_codex_models(
    cwd: &Path,
    config: &Config,
    env: &Env,
) -> Result<Vec<StaleCodexModel>, Unmodeled> {
    let (rows, _) = codex_profile_rows(cwd, config, env)?;
    let mut stale = Vec::new();
    for row in rows {
        if row.origin == ProfileRowOrigin::Local {
            continue;
        }
        let rendered = row
            .rendered
            .and_then(|(model, _)| model)
            .filter(|model| !model.is_empty());
        let current = row.model.would_render.filter(|model| !model.is_empty());
        let pinned = row.model.source == Some(crate::render::codex_catalog::CodexModelSource::Pin);
        if let (Some(rendered), Some(current)) = (rendered, current)
            && !pinned
            && rendered != current
        {
            stale.push(StaleCodexModel {
                agent: row.native_name,
                rendered,
                current,
            });
        }
    }
    Ok(stale)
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
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::PathBuf;
    use std::process::ExitStatus;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{CodexHealth, LAST_VERIFIED_CODEX_VERSION, scan_codex_health};
    use crate::config::Config;
    use crate::diagnose::health::Unmodeled;
    use crate::js_json;
    use crate::process::{Failure, Output, ProcessRunner, Request};
    use crate::render::codex_engine::MIN_CODEX_VERSION;
    use crate::render::plugins::PluginsLoadResult;

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// A fresh directory, removed on drop.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("navori-codex-health-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).ok();
            Self(std::fs::canonicalize(&dir).unwrap_or(dir))
        }

        fn write(&self, rel: &str, text: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            std::fs::write(path, text).ok();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Answers `codex --version` and git from a script, and keeps every call.
    struct Scripted {
        codex: Option<(i32, &'static str)>,
        work_tree: bool,
        /// `git worktree list` exits non-zero.
        worktree_fails: bool,
        calls: Mutex<Vec<String>>,
    }

    #[cfg(unix)]
    impl ProcessRunner for Scripted {
        #[cfg(unix)]
        fn run(&self, request: &Request<'_>) -> Result<Output, Failure> {
            if let Ok(mut calls) = self.calls.lock() {
                calls.push(format!("{} {}", request.program, request.args.join(" ")));
            }
            let reply = |code: i32, stdout: &str| Output {
                status: ExitStatus::from_raw(code << 8),
                stdout: stdout.as_bytes().to_vec(),
            };
            match request.program {
                "codex" => self
                    .codex
                    .map(|(code, stdout)| reply(code, stdout))
                    .ok_or_else(|| Failure::Spawn(std::io::Error::other("no codex"))),
                _ if request.args.contains(&"rev-parse") => {
                    Ok(reply(0, if self.work_tree { "true\n" } else { "false\n" }))
                }
                _ if request.args.contains(&"ls-files") => Ok(reply(1, "")),
                _ if self.worktree_fails && request.args.contains(&"worktree") => {
                    Ok(reply(128, ""))
                }
                _ => Ok(reply(0, "")),
            }
        }
    }

    #[cfg(unix)]
    fn scan(
        project: &Temp,
        home: &Temp,
        runner: &Scripted,
        json: &str,
    ) -> Result<Option<CodexHealth>, Unmodeled> {
        let config = Config {
            data: js_json::parse(json).ok_or(Unmodeled)?,
            warnings: Vec::new(),
        };
        let env = vec![
            (
                OsString::from("HOME"),
                OsString::from(home.0.to_str().unwrap_or_default()),
            ),
            (OsString::from("CODEX_HOME"), OsString::new()),
        ];
        scan_codex_health(
            &project.0,
            &config,
            &PluginsLoadResult::default(),
            runner,
            &env,
        )
    }

    const CODEX: &str = r#"{"engines":["codex"],"preset":"custom"}"#;

    fn runner(codex: Option<(i32, &'static str)>, work_tree: bool) -> Scripted {
        Scripted {
            codex,
            work_tree,
            worktree_fails: false,
            calls: Mutex::new(Vec::new()),
        }
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn a_failed_worktree_listing_is_modeled_as_a_scan_error() -> Result<(), Unmodeled> {
        let (project, home) = (Temp::new(), Temp::new());
        project.write(".codex/config.toml", "");
        let mut git = runner(None, true);
        let healthy = scan(&project, &home, &git, CODEX)?.ok_or(Unmodeled)?;
        assert_eq!(healthy.worktree_scan_error, None);
        git.worktree_fails = true;
        let failed = scan(&project, &home, &git, CODEX)?.ok_or(Unmodeled)?;
        let message = failed.worktree_scan_error.ok_or(Unmodeled)?;
        assert!(message.starts_with("Command failed: git -C "), "{message}");
        assert!(message.ends_with("worktree list --porcelain"), "{message}");
        assert!(failed.worktree_hooks_unapproved.is_empty());
        Ok(())
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn only_a_codex_repo_with_a_codex_directory_is_scanned() {
        let (project, home) = (Temp::new(), Temp::new());
        let none = runner(None, false);
        assert_eq!(scan(&project, &home, &none, CODEX), Ok(None));
        project.write(".codex/config.toml", "");
        assert_eq!(
            scan(
                &project,
                &home,
                &none,
                r#"{"engines":["claude"],"preset":"custom"}"#
            ),
            Ok(None)
        );
        assert!(matches!(scan(&project, &home, &none, CODEX), Ok(Some(_))));
        // Only the scanned run probes: `codex --version`, then the worktree scan's `rev-parse`.
        assert_eq!(
            none.calls
                .lock()
                .map(|calls| calls.len())
                .unwrap_or_default(),
            2
        );
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn marker_balance_exec_bit_and_trust_flip_their_findings() -> Result<(), Unmodeled> {
        let (project, home) = (Temp::new(), Temp::new());
        project.write(
            ".codex/config.toml",
            "# navori:managed start id=\"a\"\nx = 1\n",
        );
        project.write(".codex/hooks/run.sh", "#!/bin/sh\n");
        project.write(".codex/hooks/note.txt", "x");
        std::fs::set_permissions(
            project.0.join(".codex/hooks/run.sh"),
            std::fs::Permissions::from_mode(0o644),
        )
        .map_err(|_| Unmodeled)?;
        let health = scan(&project, &home, &runner(None, false), CODEX)?.ok_or(Unmodeled)?;
        assert!(health.config_malformed);
        assert_eq!(health.hooks_not_executable, vec![".codex/hooks/run.sh"]);
        // No machine-global config: the project is untrusted and every hook unapproved.
        assert!(!health.trust.project_trusted);
        assert!(
            health
                .trust
                .hooks
                .iter()
                .all(|hook| hook.status.as_str() == "Untrusted")
        );
        assert!(health.trust_read_error.is_none());
        Ok(())
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn the_codex_version_is_checked_against_the_minimum_and_the_last_verified()
    -> Result<(), Unmodeled> {
        let (project, home) = (Temp::new(), Temp::new());
        project.write(".codex/config.toml", "");
        let scan_with = |output: Option<(i32, &'static str)>| {
            scan(&project, &home, &runner(output, false), CODEX)
                .map(|health| health.map(|h| (h.version_warning, h.version_unverified)))
        };
        let (warning, unverified) =
            scan_with(Some((0, "codex-cli 0.100.0\n")))?.ok_or(Unmodeled)?;
        assert_eq!(
            warning.map(|w| (w.found, w.against)),
            Some(("0.100.0".to_owned(), MIN_CODEX_VERSION.to_owned()))
        );
        assert_eq!(unverified, None);
        let (warning, unverified) = scan_with(Some((0, "9.9.9")))?.ok_or(Unmodeled)?;
        assert_eq!(warning, None);
        assert_eq!(
            unverified.map(|u| u.against),
            Some(LAST_VERIFIED_CODEX_VERSION.to_owned())
        );
        for silent in [None, Some((1, "0.1.0")), Some((0, "no version"))] {
            assert_eq!(scan_with(silent)?.ok_or(Unmodeled)?, (None, None));
        }
        Ok(())
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn a_relative_codex_home_degrades_without_flipping_the_trust() -> Result<(), Unmodeled> {
        let (project, home) = (Temp::new(), Temp::new());
        project.write(".codex/config.toml", "");
        let config = Config {
            data: js_json::parse(CODEX).ok_or(Unmodeled)?,
            warnings: Vec::new(),
        };
        let env = vec![(OsString::from("CODEX_HOME"), OsString::from("relative/dir"))];
        let health = scan_codex_health(
            &project.0,
            &config,
            &PluginsLoadResult::default(),
            &runner(None, true),
            &env,
        )?
        .ok_or(Unmodeled)?;
        drop(home);
        assert!(health.trust.project_trusted);
        assert!(health.trust.hooks.is_empty());
        assert!(health.trust_read_error.is_some());
        assert!(health.worktree_hooks_unapproved.is_empty());
        Ok(())
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn untracked_hooks_are_reported_only_inside_a_work_tree() -> Result<(), Unmodeled> {
        let (project, home) = (Temp::new(), Temp::new());
        project.write(".codex/hooks/a.sh", "#!/bin/sh\n");
        let outside = scan(&project, &home, &runner(None, false), CODEX)?.ok_or(Unmodeled)?;
        assert!(outside.guard_not_versioned.is_empty());
        let git = runner(None, true);
        let inside = scan(&project, &home, &git, CODEX)?.ok_or(Unmodeled)?;
        assert_eq!(inside.guard_not_versioned, vec![".codex/hooks/a.sh"]);
        // `codex --version`, `rev-parse` and one `ls-files` for the guard, then the worktree
        // scan's own `rev-parse` and `worktree list`.
        let calls = git.calls.lock().map_err(|_| Unmodeled)?.clone();
        let programs: Vec<&str> = calls
            .iter()
            .map(|c| c.split(' ').next().unwrap_or(""))
            .collect();
        assert_eq!(programs, ["codex", "git", "git", "git", "git"]);
        Ok(())
    }
}
