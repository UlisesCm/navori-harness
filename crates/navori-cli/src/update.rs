//! `navori update [--cwd] [--yes] [--dry-run] [--config-only] [--cli-only]` (spec 0069 M3).
//!
//! Port of `commands/update.ts` plus `installPlan`, `globalPrefix`, `isGlobalEntry` and
//! `fetchLatestVersion` of `lib/primitives/update-notice.ts`: ask the registry for the latest
//! stable release, never downgrade, install it with npm (argv, never a shell string) after a
//! confirmation or `--yes`, and run `refresh` with the binary just installed.
//!
//! Native for any argv of the declared flags; anything else (a positional, `--flag=value`, `--`,
//! a non-UTF-8 directory) goes to the TS before any output. Nothing else delegates: the command
//! decides everything itself, offline included.
//!
//! Where it differs from the TS, deliberately:
//! - The registry URL is `NAVORI_NPM_REGISTRY` when set and non-empty. That variable is Rust-only
//!   and exists to test this command with a fake registry; the frozen TS does not read it and
//!   production never sets it.
//! - The "running entry" that decides how navori was installed is this binary's real path (the
//!   TS looks at `process.argv[1]`, which for the native binary's packaged TS is the same package).
//! - `refresh` without an install runs in this process through the same dispatch as
//!   `navori-rust refresh` (native; the TS only for what `refresh` delegates): its output and
//!   exit code are the command's own, as the TS's in-process run is.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode, Stdio};

use lexopt::Arg;
use navori_core::http::CurlClient;
use navori_core::i18n::CliUpdate;
use navori_core::manifest::Command;
use navori_core::process::RealRunner;
use navori_core::render::report::Clack;
use navori_core::semver;
use navori_core::tools::update_notice::{self, REGISTRY};

use crate::clack::{paint, stdout_colors};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::resolve;
use crate::{NativeCall, Outcome};

/// Set on the re-executed binary so a freshly installed CLI never checks or installs again.
pub const UPDATE_REEXEC_ENV: &str = "NAVORI_UPDATE_REEXEC";

/// Rust-only override of the registry URL, for tests with a fake registry. The TS never reads it.
pub const REGISTRY_ENV: &str = "NAVORI_NPM_REGISTRY";

/// The arguments of a native `update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateArgs {
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--yes`.
    pub yes: bool,
    /// `--dry-run`, forwarded to `refresh`.
    pub dry_run: bool,
    /// `--config-only`, forwarded to `refresh`.
    pub config_only: bool,
    /// `--cli-only`.
    pub cli_only: bool,
}

/// Parses `args` (`update …`): the declared flags only, each at most once. `None` delegates.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<UpdateArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "update" => {}
        _ => return None,
    }
    let mut cwd: Option<OsString> = None;
    let (mut yes, mut dry_run, mut config_only, mut cli_only) = (false, false, false, false);
    while let Some(arg) = parser.next().ok()? {
        match arg {
            Arg::Long("cwd") if declared("cwd") && cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.to_str()?;
                if text.is_empty() || text.starts_with('-') {
                    return None;
                }
                cwd = Some(value);
            }
            Arg::Long(name @ ("yes" | "dry-run" | "config-only" | "cli-only"))
                if declared(name) =>
            {
                let flag = match name {
                    "yes" => &mut yes,
                    "dry-run" => &mut dry_run,
                    "config-only" => &mut config_only,
                    _ => &mut cli_only,
                };
                if *flag || parser.optional_value().is_some() {
                    return None;
                }
                *flag = true;
            }
            _ => return None,
        }
    }
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    cwd.to_str()?;
    Some(UpdateArgs {
        cwd,
        yes,
        dry_run,
        config_only,
        cli_only,
    })
}

/// How the running navori was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `npm i -g`.
    Global,
    /// A `devDependencies` entry of the nearest npm project.
    DevDependency,
    /// A `dependencies` entry of the nearest npm project.
    Dependency,
    /// `npx navori@latest`: nothing to install.
    Npx,
}

/// `InstallPlan`: the install argv (absent for npx) and where to run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The install method.
    pub kind: Kind,
    /// `install`: absent for npx, which always fetches the newest.
    pub install: Option<Vec<String>>,
    /// `cwd`: the project directory of a local install.
    pub cwd: Option<PathBuf>,
}

impl Plan {
    /// `exec(args)`: the argv that runs navori with `args` through this install.
    #[must_use]
    pub fn exec(&self, args: &[String]) -> Vec<String> {
        let head: &[&str] = match self.kind {
            Kind::Global => &["navori"],
            Kind::DevDependency | Kind::Dependency => &["npm", "exec", "--no", "--", "navori"],
            Kind::Npx => &["npx", "navori@latest"],
        };
        head.iter()
            .map(|part| (*part).to_owned())
            .chain(args.iter().cloned())
            .collect()
    }
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// `realOrResolved`: the real path, else the lexically resolved one.
fn real_or_resolved(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let base = std::env::current_dir().unwrap_or_default();
        resolve(&base, path)
    })
}

/// `globalPrefix`: `npm_config_prefix` when npm exported it, else `npm prefix -g`; `None` when npm
/// cannot answer.
#[must_use]
pub fn global_prefix() -> Option<PathBuf> {
    let base = std::env::current_dir().unwrap_or_default();
    if let Some(from_env) = std::env::var_os("npm_config_prefix").filter(|v| !v.is_empty()) {
        return Some(resolve(&base, Path::new(&from_env)));
    }
    let out = Process::new("npm")
        .args(["prefix", "-g"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.trim();
    (!text.is_empty()).then(|| resolve(&base, Path::new(text)))
}

/// `isGlobalEntry`: whether `entry` lives in the global `navori` package, both sides compared
/// after resolving links.
#[must_use]
pub fn is_global_entry(entry: &Path, prefix: &Path) -> bool {
    let real = real_or_resolved(entry);
    [
        prefix.join("lib").join("node_modules").join("navori"),
        prefix.join("node_modules").join("navori"),
    ]
    .iter()
    .map(|dir| real_or_resolved(dir))
    .any(|dir| real != dir && real.starts_with(dir))
}

/// What `local` reads of a `package.json`: the plan of the nearest npm project that lists navori.
fn local_plan(dir: &Path, raw: &serde_json::Value) -> Option<Option<Plan>> {
    let object = raw.as_object();
    if !(raw.is_object() || raw.is_array()) {
        return None;
    }
    let npm = match object.and_then(|o| o.get("packageManager")) {
        Some(manager) => manager.as_str().is_some_and(|m| m.starts_with("npm@")),
        None => dir.join("package-lock.json").exists(),
    };
    if !npm {
        return Some(None);
    }
    let lists = |key: &str| {
        object
            .and_then(|o| o.get(key))
            .and_then(serde_json::Value::as_object)
            .is_some_and(|deps| deps.contains_key("navori"))
    };
    let local = |kind: Kind, install: &[&str]| {
        Some(Some(Plan {
            kind,
            install: Some(argv(install)),
            cwd: Some(dir.to_path_buf()),
        }))
    };
    if lists("devDependencies") {
        return local(
            Kind::DevDependency,
            &["npm", "install", "--save-dev", "navori@latest"],
        );
    }
    if lists("dependencies") {
        return local(Kind::Dependency, &["npm", "install", "navori@latest"]);
    }
    None
}

/// `installPlan`: detect the install method (npm only) of the running navori. `exe` is the
/// running binary, `cwd` the process directory, `npm_command` the `npm_command` variable.
#[must_use]
pub fn install_plan(
    exe: &Path,
    cwd: &Path,
    npm_command: Option<&str>,
    prefix: &dyn Fn() -> Option<PathBuf>,
) -> Plan {
    let npx = Plan {
        kind: Kind::Npx,
        install: None,
        cwd: None,
    };
    if matches!(npm_command, Some("exec" | "npx")) {
        return npx;
    }
    let entry = real_or_resolved(exe);
    // Only an entry inside some `node_modules/navori` can be global: skip spawning npm otherwise.
    let inside = entry.to_string_lossy().contains("/node_modules/navori/");
    if let Some(global) = inside.then(prefix).flatten()
        && is_global_entry(&entry, &global)
    {
        return Plan {
            kind: Kind::Global,
            install: Some(argv(&["npm", "i", "-g", "navori@latest"])),
            cwd: None,
        };
    }
    let mut dir = cwd.to_path_buf();
    loop {
        let raw = std::fs::read_to_string(dir.join("package.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        if let Some(raw) = raw {
            match local_plan(&dir, &raw) {
                Some(Some(plan)) => return plan,
                Some(None) => break,
                None => {}
            }
        }
        match dir.parent() {
            Some(parent) => dir = parent.to_path_buf(),
            None => break,
        }
    }
    npx
}

/// `refreshArgv`: the `refresh` flags this run forwards. Always the absolute target: a re-exec
/// may run from another directory.
fn refresh_argv(args: &UpdateArgs) -> Vec<String> {
    let mut out = vec!["--cwd".to_owned(), args.cwd.to_string_lossy().into_owned()];
    for (on, flag) in [
        (args.yes, "--yes"),
        (args.dry_run, "--dry-run"),
        (args.config_only, "--config-only"),
    ] {
        if on {
            out.push(flag.to_owned());
        }
    }
    out
}

/// What the host decides for a run, apart from `execute` so a test states each case.
struct Host {
    /// Stdout takes colour.
    colors: bool,
    /// Stdin and stdout are both terminals.
    tty: bool,
    /// What `readCliVersion()` prints.
    version: &'static str,
    /// Where the latest version is asked.
    registry: String,
}

impl Host {
    fn from_env() -> Self {
        use std::io::IsTerminal as _;
        Self {
            colors: stdout_colors(),
            tty: std::io::stdin().is_terminal() && std::io::stdout().is_terminal(),
            version: navori_core::STAMP_VERSION,
            registry: std::env::var(REGISTRY_ENV)
                .ok()
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| REGISTRY.to_owned()),
        }
    }
}

/// picocolors' `open text close` when `on`, the text itself otherwise.
fn sgr(on: bool, open: &str, close: &str, text: &str) -> String {
    if on {
        format!("\x1b[{open}m{text}\x1b[{close}m")
    } else {
        text.to_owned()
    }
}

/// Writes what clack printed, at once: a child or a question comes after it.
fn say(host: &Host, text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(paint(text, host.colors).as_bytes());
    let _ = stdout.flush();
}

/// `run(argv, cwd, env)`: an argv array (never a shell string) with inherited stdio; its exit
/// code, 1 when it did not start or was killed by a signal.
fn run_argv(argv: &[String], cwd: Option<&Path>, reexec: bool) -> i32 {
    let Some((bin, rest)) = argv.split_first() else {
        return 1;
    };
    let mut command = Process::new(bin);
    command.args(rest);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    if reexec {
        command.env(UPDATE_REEXEC_ENV, "1");
    }
    command
        .status()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(1)
}

/// `globalBin`: the absolute path of the global `navori` bin, `None` when it cannot be resolved
/// for sure (never a `PATH` lookup: `node_modules/.bin` may shadow it with a stale copy).
fn global_bin() -> Option<String> {
    let bin = global_prefix()?.join("bin").join("navori");
    bin.exists().then(|| bin.to_string_lossy().into_owned())
}

/// `refresh()` in this process: the dispatch of `navori-rust refresh <forwarded>`.
fn refresh(forwarded: &[String]) -> ExitCode {
    let mut args = vec![OsString::from("refresh")];
    args.extend(forwarded.iter().map(OsString::from));
    match crate::dispatch_native(&args) {
        crate::Dispatched::Done(code) => code,
        // The install already ran: a refresh that stops is an exit 72, never a clean 69.
        crate::Dispatched::Stopped {
            command,
            stop: crate::cause::Stop::Unmodeled(_),
        } => crate::unmodeled::exit_after_effects(&command, CauseId::UpdateRefresh),
        crate::Dispatched::Stopped { command, stop } => crate::stop_exit(&command, &stop),
        crate::Dispatched::Delegate => crate::dispatch_or_delegate(&args),
    }
}

fn code(value: i32) -> ExitCode {
    ExitCode::from(u8::try_from(value).unwrap_or(1))
}

/// The native `update`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Update);
    };
    let Some(args) = parse_args(call.args, call.entry, &base) else {
        return Outcome::Unmodeled(CauseId::Update);
    };
    Outcome::Exit(execute(&args, &Host::from_env(), &mut Terminal))
}

/// `latest` against the host's registry: `None` when offline, slow, oversized or malformed.
fn latest_version(host: &Host) -> Option<String> {
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let cwd = std::env::current_dir().ok()?;
    let http = CurlClient {
        runner: &RealRunner,
        env: &env,
        cwd: &cwd,
    };
    update_notice::fetch_latest_version_from(&http, &host.registry)
}

/// `updateCommand.run`, branch for branch.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `updateCommand.run`, branch for branch"
)]
fn execute(args: &UpdateArgs, host: &Host, ask: &mut dyn Ask) -> ExitCode {
    let cwd_text = args.cwd.to_string_lossy();
    let lang = update_notice::language(&["--cwd", &cwd_text], &args.cwd);
    let t = CliUpdate(lang);
    let clack = Clack::from_env();
    let forwarded = refresh_argv(args);

    // A re-executed (already updated) binary goes straight to refresh: no loops.
    if std::env::var(UPDATE_REEXEC_ENV).as_deref() == Ok("1") {
        return if args.cli_only {
            ExitCode::SUCCESS
        } else {
            refresh(&forwarded)
        };
    }

    let colors = host.colors;
    let brand = format!(
        "{} {}",
        sgr(colors, "1", "22", &sgr(colors, "36", "39", "navori")),
        sgr(colors, "2", "22", "update")
    );
    say(host, &clack.intro(&brand));
    let current = host.version;
    let latest = latest_version(host);
    let newer = latest.as_deref().filter(|latest| {
        semver::compare(Some(latest), Some(current)) == Some(std::cmp::Ordering::Greater)
    });

    let Some(latest) = newer else {
        match &latest {
            None => say(host, &clack.info(t.offline())),
            Some(_) => say(host, &clack.info(&t.up_to_date(current))),
        }
        if args.cli_only {
            say(host, &clack.outro(t.cli_only_done()));
            return ExitCode::SUCCESS;
        }
        return refresh(&forwarded);
    };

    let cwd = std::env::current_dir().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_default();
    let npm_command = std::env::var("npm_command").ok();
    let plan = install_plan(&exe, &cwd, npm_command.as_deref(), &global_prefix);
    say(host, &clack.info(&t.available(current, latest)));

    let mut refresh_cmd = vec!["refresh".to_owned()];
    refresh_cmd.extend(forwarded.iter().cloned());

    let Some(install) = &plan.install else {
        // npx always fetches the newest: nothing to install, just run refresh through it.
        if args.cli_only {
            say(host, &clack.outro(t.cli_only_done()));
            return ExitCode::SUCCESS;
        }
        return reexec(host, &clack, t, &plan.exec(&refresh_cmd), None);
    };

    let command = install.join(" ");
    say(
        host,
        &clack.message(&sgr(colors, "2", "22", &t.will_run(&command))),
    );

    if !args.yes {
        if !host.tty {
            say(host, &clack.error(&t.non_interactive(&command)));
            return ExitCode::FAILURE;
        }
        match ask.confirm(&t.confirm(latest), true) {
            Ok(Answer::Picked(true)) => {}
            Ok(Answer::Picked(false) | Answer::Cancelled) => {
                say(host, &clack.info(&t.declined(&command)));
                return ExitCode::SUCCESS;
            }
            Err(PromptError::NotInteractive) => {
                say(host, &clack.error(&t.non_interactive(&command)));
                return ExitCode::FAILURE;
            }
            Err(PromptError::Io(error)) => {
                eprint!("{}", prompt::failed_message(&error));
                return ExitCode::FAILURE;
            }
        }
    }

    if run_argv(install, plan.cwd.as_deref(), false) != 0 {
        say(host, &clack.error(&t.install_failed(&command)));
        return ExitCode::FAILURE;
    }
    if args.cli_only {
        say(host, &clack.outro(t.cli_only_done()));
        return ExitCode::SUCCESS;
    }

    // The running process still holds the old code: refresh with the binary just installed.
    let mut argv = plan.exec(&refresh_cmd);
    if plan.kind == Kind::Global {
        let Some(bin) = global_bin() else {
            let manual = format!("navori refresh {}", forwarded.join(" "));
            say(host, &clack.info(&t.manual_refresh(&manual)));
            return ExitCode::SUCCESS;
        };
        argv = std::iter::once(bin).chain(refresh_cmd).collect();
    }
    reexec(host, &clack, t, &argv, plan.cwd.as_deref())
}

/// Runs `argv` with `NAVORI_UPDATE_REEXEC=1`; a non-zero exit is `reexecFailed` and its code.
fn reexec(
    host: &Host,
    clack: &Clack,
    t: CliUpdate,
    argv: &[String],
    cwd: Option<&Path>,
) -> ExitCode {
    let status = run_argv(argv, cwd, true);
    if status != 0 {
        say(host, &clack.error(t.reexec_failed()));
        return code(status);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::{Kind, install_plan, is_global_entry, parse_args};
    use navori_core::manifest::Manifest;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("update-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn none() -> Option<PathBuf> {
        None
    }

    #[test]
    fn parse_takes_the_declared_flags_once_and_delegates_the_rest() {
        let manifest = Manifest::embedded().expect("manifest");
        let invocation = crate::parser::parse(&args(&["update"]));
        let (_, entry) = crate::dispatch(&manifest, &invocation).expect("update is native");
        let base = Path::new("/repo");
        let parsed = |a: &[&str]| parse_args(&args(a), entry, base);
        let all = parsed(&[
            "update",
            "--yes",
            "--dry-run",
            "--config-only",
            "--cli-only",
            "--cwd",
            "sub",
        ])
        .expect("all flags");
        assert_eq!(all.cwd, PathBuf::from("/repo/sub"));
        assert!(all.yes && all.dry_run && all.config_only && all.cli_only);
        assert_eq!(parsed(&["update"]).expect("none").cwd, base);
        for bad in [
            &["update", "x"][..],
            &["update", "--yes=1"],
            &["update", "--yes", "--yes"],
            &["update", "-y"],
            &["update", "--cwd"],
            &["update", "--cwd", "--yes"],
            &["update", "--", "--yes"],
            &["update", "--help"],
        ] {
            assert!(parsed(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn an_exec_from_npx_is_npx_whatever_the_manifest_says() {
        let dir = scratch("npx");
        std::fs::write(
            dir.join("package.json"),
            r#"{"devDependencies":{"navori":"1"}}"#,
        )
        .expect("manifest");
        std::fs::write(dir.join("package-lock.json"), "{}").expect("lock");
        for npm_command in ["exec", "npx"] {
            let plan = install_plan(Path::new("/x/navori"), &dir, Some(npm_command), &none);
            assert_eq!(plan.kind, Kind::Npx);
            assert!(plan.install.is_none());
        }
        let plan = install_plan(Path::new("/x/navori"), &dir, None, &none);
        assert_eq!(plan.kind, Kind::DevDependency);
        assert_eq!(
            plan.exec(&["refresh".to_owned()]),
            ["npm", "exec", "--no", "--", "navori", "refresh"]
        );
    }

    #[test]
    fn a_local_install_is_the_nearest_npm_project_that_lists_navori() {
        let root = scratch("local");
        let nested = root.join("a").join("b");
        std::fs::create_dir_all(&nested).expect("dirs");
        let plan = |cwd: &Path| install_plan(Path::new("/x/navori"), cwd, None, &none);
        // No manifest: npx.
        assert_eq!(plan(&nested).kind, Kind::Npx);
        // A dependency two levels up, npm by its lockfile.
        std::fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"navori":"1"}}"#,
        )
        .expect("manifest");
        std::fs::write(root.join("package-lock.json"), "{}").expect("lock");
        let found = plan(&nested);
        assert_eq!(found.kind, Kind::Dependency);
        assert_eq!(found.cwd.as_deref(), Some(root.as_path()));
        assert_eq!(
            found.install,
            Some(vec!["npm".into(), "install".into(), "navori@latest".into()])
        );
        // devDependencies wins over dependencies.
        std::fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"navori":"1"},"devDependencies":{"navori":"1"}}"#,
        )
        .expect("manifest");
        assert_eq!(plan(&nested).kind, Kind::DevDependency);
        // Another package manager: not ours, and the search stops there.
        std::fs::write(
            nested.join("package.json"),
            r#"{"packageManager":"pnpm@9.0.0","devDependencies":{"navori":"1"}}"#,
        )
        .expect("manifest");
        assert_eq!(plan(&nested).kind, Kind::Npx);
        // Unreadable manifest: keep searching upwards.
        std::fs::write(nested.join("package.json"), "{ nope").expect("manifest");
        assert_eq!(plan(&nested).kind, Kind::DevDependency);
        // No lockfile and no packageManager: not npm.
        std::fs::remove_file(root.join("package-lock.json")).expect("rm lock");
        assert_eq!(plan(&nested).kind, Kind::Npx);
    }

    #[test]
    fn an_entry_inside_the_global_package_is_global() {
        let prefix = scratch("global");
        let package = prefix.join("lib").join("node_modules").join("navori");
        std::fs::create_dir_all(package.join("bin")).expect("dirs");
        let exe = package.join("bin").join("navori-rust");
        std::fs::write(&exe, "").expect("exe");
        assert!(is_global_entry(&exe, &prefix));
        assert!(!is_global_entry(&prefix.join("elsewhere"), &prefix));
        let asked = std::cell::Cell::new(0);
        let there = || {
            asked.set(asked.get() + 1);
            Some(prefix.clone())
        };
        let plan = install_plan(&exe, &prefix, None, &there);
        assert_eq!(plan.kind, Kind::Global);
        assert_eq!(
            plan.install,
            Some(vec![
                "npm".into(),
                "i".into(),
                "-g".into(),
                "navori@latest".into()
            ])
        );
        assert_eq!(asked.get(), 1);
        // Outside any `node_modules/navori`, npm is never asked.
        let outside = install_plan(Path::new("/x/navori"), &prefix, None, &there);
        assert_eq!(outside.kind, Kind::Npx);
        assert_eq!(asked.get(), 1);
    }
}
