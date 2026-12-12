//! Native `update` (spec 0069 M3): the registry query, the semver gate, the npm plan, the
//! confirmation, the re-exec of the installed navori and every path that never installs.
//!
//! The registry is a local HTTP server reached through `NAVORI_NPM_REGISTRY` (Rust-only and
//! test-only: the TS does not read it). `npm` and `npx` are scripts on a minimal `PATH` that
//! record their argv, directory and `NAVORI_UPDATE_REEXEC`. `refresh`
//! without an install runs natively in this process (spec 0068), so those tests assert its output
//! and what it left on disk. The decoy TS CLI (`NAVORI_TS_CLI`) records its argv as well: a call
//! to it there would be a delegation.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use navori_cli::{dispatch, parser};
use navori_core::manifest::Manifest;

mod support;

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
/// What `readCliVersion()` prints for the TS this binary was built beside.
const CURRENT: &str = navori_core::STAMP_VERSION;
const CONFIG_EN: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;
const CONFIG_ES: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"es"}"#;
/// An npm project that lists navori: the plan is a local `devDependency` install.
const NPM_PROJECT: &str = r#"{"devDependencies":{"navori":"^1.0.0"}}"#;
/// A project of another package manager: not npm's, so the plan is `npx`.
const OTHER_PROJECT: &str = r#"{"packageManager":"pnpm@9.0.0","devDependencies":{"navori":"1"}}"#;

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// A major version above any real one.
fn newer() -> String {
    "999.0.0".to_owned()
}

/// A local registry answering every request with `body`; counts the requests.
struct Registry {
    url: String,
    hits: Arc<AtomicUsize>,
}

impl Registry {
    fn serving(body: &str) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/navori/latest", listener.local_addr()?);
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let body = body.to_owned();
        // Ends with the test process: every test binary exits when its tests do.
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut seen = Vec::new();
                let mut chunk = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.extend_from_slice(&chunk[..n]),
                    }
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Ok(Self { url, hits })
    }

    fn version(version: &str) -> Result<Self, Box<dyn Error>> {
        Self::serving(&format!(r#"{{"name":"navori","version":"{version}"}}"#))
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

/// A repo, a `bin` with the fake `npm` and `npx`, a decoy TS CLI that records delegations.
struct World {
    root: PathBuf,
    repo: PathBuf,
    log: PathBuf,
}

/// What a run printed and how it ended.
struct Run {
    code: i32,
    stdout: String,
}

impl World {
    fn new(name: &str, config: &str, package_json: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("update-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("repo"))?;
        fs::create_dir_all(root.join("home/.navori"))?;
        fs::create_dir_all(root.join("bin"))?;
        let root = root.canonicalize()?;
        let world = Self {
            repo: root.join("repo"),
            log: root.join("calls.log"),
            root,
        };
        fs::write(world.repo.join("navori.config.json"), config)?;
        if let Some(package) = package_json {
            fs::write(world.repo.join("package.json"), package)?;
            fs::write(world.repo.join("package-lock.json"), "{}")?;
        }
        let record = "echo \"$(basename \"$0\") $* | cwd=$(pwd -P) reexec=${NAVORI_UPDATE_REEXEC:-}\" >> \"$CALL_LOG\"\n";
        let npm = format!(
            "#!/bin/sh\n{record}case \"$1\" in\n  install) exit \"${{NPM_INSTALL_EXIT:-0}}\";;\n  exec) exit \"${{NPM_EXEC_EXIT:-0}}\";;\nesac\nexit 0\n"
        );
        support::install_executable(&world.root.join("bin/npm"), &npm, 0o755)?;
        let npx = format!("#!/bin/sh\n{record}exit \"${{NPX_EXIT:-0}}\"\n");
        support::install_executable(&world.root.join("bin/npx"), &npx, 0o755)?;
        let ts = format!("#!/bin/sh\n{record}exit \"${{TS_EXIT:-0}}\"\n");
        support::install_executable(&world.root.join("decoy.sh"), &ts, 0o755)?;
        Ok(world)
    }

    fn command(&self, args: &[&str], registry: &str, extra: &[(&str, &str)]) -> Process {
        let path = format!("{}:/usr/bin:/bin", self.root.join("bin").display());
        let mut cmd = Process::new(BIN);
        cmd.args(args)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("NAVORI_TS_CLI", self.root.join("decoy.sh"))
            .env("CALL_LOG", &self.log)
            .env("NAVORI_NPM_REGISTRY", registry)
            .env("NO_COLOR", "1");
        for (key, value) in extra {
            cmd.env(key, value);
        }
        cmd
    }

    /// A run with stdin closed, as a script or CI runs it.
    fn run(
        &self,
        args: &[&str],
        registry: &str,
        extra: &[(&str, &str)],
    ) -> Result<Run, Box<dyn Error>> {
        let out = self
            .command(args, registry, extra)
            .stdin(Stdio::null())
            .output()?;
        Ok(Run {
            code: out.status.code().ok_or("signal")?,
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }

    /// A run under a pseudo-terminal; each step answers once its text is on screen.
    fn pty(
        &self,
        args: &[&str],
        registry: &str,
        steps: &[(&str, &str)],
    ) -> Result<(bool, String), Box<dyn Error>> {
        let mut script = Process::new("script");
        let command = self.command(args, registry, &[]);
        if cfg!(target_os = "macos") {
            script.args(["-q", "/dev/null", BIN]).args(args);
        } else {
            script.args(["-qec", &format!("{BIN} {}", args.join(" ")), "/dev/null"]);
        }
        script.env_clear();
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                script.env(key, value);
            }
        }
        let mut child = script
            .current_dir(&self.repo)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or("stdin")?;
        let mut stdout = child.stdout.take().ok_or("stdout")?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let reader = std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 || tx.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut screen = String::new();
        let mut next = 0;
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => screen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if let Some((wait_for, answer)) = steps.get(next)
                && screen.contains(wait_for)
            {
                std::thread::sleep(Duration::from_millis(300));
                let _ = stdin.write_all(answer.as_bytes());
                let _ = stdin.flush();
                next += 1;
            }
        }
        drop(stdin);
        let status = child.wait()?;
        let _ = reader.join();
        while let Ok(bytes) = rx.try_recv() {
            screen.push_str(&String::from_utf8_lossy(&bytes));
        }
        Ok((status.success(), screen))
    }

    /// Every call the fakes recorded, one line each.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn config(&self) -> String {
        fs::read_to_string(self.repo.join("navori.config.json")).unwrap_or_default()
    }

    /// Whether `refresh` rendered the harness here.
    fn rendered(&self) -> bool {
        self.repo.join("CLAUDE.md").exists()
    }

    fn cwd_arg(&self) -> String {
        self.repo.display().to_string()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Covers: R5
#[test]
fn update_is_native_with_its_five_flags() -> TestResult {
    let manifest = Manifest::embedded()?;
    for args in [
        &["update"][..],
        &["update", "--yes"],
        &["update", "--dry-run", "--config-only", "--cli-only"],
        &["update", "--cwd", "x"],
    ] {
        assert!(
            dispatch(&manifest, &parser::parse(&argv(args))).is_some(),
            "{args:?}"
        );
    }
    assert!(dispatch(&manifest, &parser::parse(&argv(&["update", "--help"]))).is_none());
    Ok(())
}

// Covers: R5
#[test]
fn a_current_cli_says_so_and_refreshes_in_this_process() -> TestResult {
    let w = World::new("current", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(CURRENT)?;
    let run = w.run(&["update", "--yes"], &registry.url, &[])?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stdout
            .contains(&format!("navori {CURRENT} is up to date")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.starts_with("┌  navori update\n"),
        "{}",
        run.stdout
    );
    assert_eq!(registry.hits(), 1);
    // No npm and no TS: `refresh` is native, and `--yes` reached it.
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    assert!(run.stdout.contains("┌  navori refresh\n"), "{}", run.stdout);
    assert!(w.rendered());
    Ok(())
}

// Covers: R5
#[test]
fn the_exit_code_of_refresh_is_the_commands_own() -> TestResult {
    // The npm project is a config drift, and there is no terminal to ask about it.
    let w = World::new("refresh-code", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(CURRENT)?;
    let run = w.run(&["update"], &registry.url, &[])?;
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("There is no interactive terminal to ask on"),
        "{}",
        run.stdout
    );
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    Ok(())
}

// Covers: R5
#[test]
fn a_refresh_that_stops_unmodeled_after_the_install_step_exits_72() -> TestResult {
    let w = World::new("refresh-delegates", CONFIG_EN, None)?;
    // Conflict markers: `refresh` stops in every mode; update is past its install step, so 72.
    fs::write(
        w.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n",
    )?;
    let registry = Registry::version(CURRENT)?;
    let run = w.run(
        &["update", "--yes", "--dry-run", "--config-only"],
        &registry.url,
        &[("TS_EXIT", "7")],
    )?;
    assert_eq!(run.code, 72, "{}", run.stdout);
    assert!(!run.stdout.contains("navori refresh"), "{}", run.stdout);
    assert!(w.calls().is_empty(), "the TS was reached: {:?}", w.calls());
    Ok(())
}

// Covers: R5
#[test]
fn offline_says_so_in_the_repos_language_and_refreshes() -> TestResult {
    for (config, line) in [
        (
            CONFIG_EN,
            "Could not check the latest navori version; continuing with refresh.",
        ),
        (
            CONFIG_ES,
            "No pude consultar la última versión de navori; sigo con refresh.",
        ),
    ] {
        let w = World::new("offline", config, Some(NPM_PROJECT))?;
        // Nothing listens on port 1.
        let run = w.run(
            &["update", "--yes"],
            "http://127.0.0.1:1/navori/latest",
            &[],
        )?;
        assert_eq!(run.code, 0, "{}", run.stdout);
        assert!(run.stdout.contains(line), "{}", run.stdout);
        assert!(w.calls().is_empty(), "{:?}", w.calls());
        assert!(w.rendered());
    }
    Ok(())
}

// Covers: R5
#[test]
fn a_version_that_is_older_or_unreadable_never_installs() -> TestResult {
    for body in [
        // A downgrade.
        r#"{"version":"0.0.1"}"#,
        // Not a stable release.
        r#"{"version":"999.0.0-beta.1"}"#,
        r#"{"version":"banana"}"#,
        r#"{"version":999}"#,
        r#"{"latest":"999.0.0"}"#,
        "not json",
    ] {
        let w = World::new("unreadable", CONFIG_EN, Some(NPM_PROJECT))?;
        let registry = Registry::serving(body)?;
        let run = w.run(&["update", "--yes"], &registry.url, &[])?;
        assert_eq!(run.code, 0, "{body}: {}", run.stdout);
        assert!(w.calls().is_empty(), "{body}: {:?}", w.calls());
        assert!(w.rendered(), "{body}");
    }
    Ok(())
}

// Covers: R5, R6
#[test]
fn a_newer_version_installs_with_npm_and_refreshes_with_the_installed_navori() -> TestResult {
    let w = World::new("install", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(&["update", "--yes"], &registry.url, &[])?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stdout
            .contains(&format!("navori 999.0.0 available (current: {CURRENT})")),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("Will run: npm install --save-dev navori@latest"),
        "{}",
        run.stdout
    );
    let cwd = w.cwd_arg();
    assert_eq!(
        w.calls(),
        [
            format!("npm install --save-dev navori@latest | cwd={cwd} reexec="),
            format!("npm exec --no -- navori refresh --cwd {cwd} --yes | cwd={cwd} reexec=1"),
        ]
    );
    Ok(())
}

// Covers: R5
#[test]
fn dry_run_and_config_only_are_forwarded_and_do_not_prevent_the_install() -> TestResult {
    let w = World::new("forward", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(
        &["update", "--yes", "--dry-run", "--config-only"],
        &registry.url,
        &[],
    )?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    let cwd = w.cwd_arg();
    assert_eq!(
        w.calls(),
        [
            format!("npm install --save-dev navori@latest | cwd={cwd} reexec="),
            format!(
                "npm exec --no -- navori refresh --cwd {cwd} --yes --dry-run --config-only | cwd={cwd} reexec=1"
            ),
        ]
    );
    // And up to date, they reach the in-process refresh.
    let w = World::new("forward-current", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(CURRENT)?;
    let run = w.run(
        &["update", "--dry-run", "--config-only"],
        &registry.url,
        &[],
    )?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    // Without `--dry-run`, the drift would stop for lack of a terminal. The next test covers
    // `--config-only`.
    assert!(
        run.stdout.contains("Config drift detected"),
        "{}",
        run.stdout
    );
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    assert_eq!(w.config(), CONFIG_EN);
    assert!(!w.rendered());
    Ok(())
}

// Covers: R5
#[test]
fn a_newer_version_without_a_terminal_or_yes_stops_with_exit_1_and_installs_nothing() -> TestResult
{
    let w = World::new("no-tty", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(&["update"], &registry.url, &[])?;
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(
        run.stdout.contains(
            "No interactive terminal, so nothing is installed. Run it yourself: npm install --save-dev navori@latest (or pass --yes)"
        ),
        "{}",
        run.stdout
    );
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    // The same in the repo's language.
    let w = World::new("no-tty-es", CONFIG_ES, Some(NPM_PROJECT))?;
    let run = w.run(&["update"], &registry.url, &[])?;
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains("Sin terminal interactiva no instalo nada."),
        "{}",
        run.stdout
    );
    Ok(())
}

// Covers: R5
#[test]
fn declining_the_question_exits_0_without_installing() -> TestResult {
    let w = World::new("declined", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let (ok, screen) = w.pty(
        &["update"],
        &registry.url,
        &[("Update navori to 999.0.0?", "n")],
    )?;
    assert!(ok, "{screen}");
    assert!(screen.contains("Update navori to 999.0.0?"), "{screen}");
    assert!(
        screen.contains("CLI not updated. When ready: npm install --save-dev navori@latest"),
        "{screen}"
    );
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    Ok(())
}

// Covers: R5, R6
#[test]
fn accepting_the_question_installs_and_refreshes() -> TestResult {
    let w = World::new("accepted", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    // Enter takes the default: yes.
    let (ok, screen) = w.pty(
        &["update"],
        &registry.url,
        &[("Update navori to 999.0.0?", "\r")],
    )?;
    assert!(ok, "{screen}");
    let cwd = w.cwd_arg();
    assert_eq!(
        w.calls(),
        [
            format!("npm install --save-dev navori@latest | cwd={cwd} reexec="),
            format!("npm exec --no -- navori refresh --cwd {cwd} | cwd={cwd} reexec=1"),
        ]
    );
    Ok(())
}

// Covers: R5
#[test]
fn a_failed_install_exits_1_and_does_not_refresh() -> TestResult {
    let w = World::new("install-fails", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(
        &["update", "--yes"],
        &registry.url,
        &[("NPM_INSTALL_EXIT", "1")],
    )?;
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("Install failed. Run it manually: npm install --save-dev navori@latest"),
        "{}",
        run.stdout
    );
    let calls = w.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("npm install"));
    Ok(())
}

// Covers: R6
#[test]
fn a_failed_refresh_with_the_installed_navori_keeps_its_exit_code() -> TestResult {
    let w = World::new("reexec-fails", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(
        &["update", "--yes"],
        &registry.url,
        &[("NPM_EXEC_EXIT", "3")],
    )?;
    assert_eq!(run.code, 3, "{}", run.stdout);
    assert!(
        run.stdout
            .contains("'navori refresh' failed with the new version."),
        "{}",
        run.stdout
    );
    Ok(())
}

// Covers: R5
#[test]
fn cli_only_installs_without_refresh_and_skips_refresh_when_current() -> TestResult {
    let w = World::new("cli-only", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(&["update", "--yes", "--cli-only"], &registry.url, &[])?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stdout
            .trim_end()
            .ends_with("CLI updated (--cli-only: skipping refresh)"),
        "{}",
        run.stdout
    );
    let calls = w.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0].starts_with("npm install"));

    for (name, registry) in [
        ("cli-only-current", Registry::version(CURRENT)?.url),
        ("cli-only-offline", "http://127.0.0.1:1/x".to_owned()),
    ] {
        let w = World::new(name, CONFIG_EN, Some(NPM_PROJECT))?;
        let run = w.run(&["update", "--cli-only"], &registry, &[])?;
        assert_eq!(run.code, 0, "{}", run.stdout);
        assert!(run.stdout.contains("skipping refresh"), "{}", run.stdout);
        assert!(w.calls().is_empty(), "{name}: {:?}", w.calls());
    }
    Ok(())
}

// Covers: R6
#[test]
fn npx_installs_nothing_and_refreshes_through_npx_latest() -> TestResult {
    let w = World::new("npx", CONFIG_EN, None)?;
    fs::write(w.repo.join("package.json"), OTHER_PROJECT)?;
    let registry = Registry::version(&newer())?;
    // `--yes` or not: there is nothing to confirm.
    let run = w.run(&["update"], &registry.url, &[])?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(!run.stdout.contains("Will run"), "{}", run.stdout);
    let cwd = w.cwd_arg();
    assert_eq!(
        w.calls(),
        [format!(
            "npx navori@latest refresh --cwd {cwd} | cwd={cwd} reexec=1"
        )]
    );
    // `--cli-only` has nothing to do either.
    let w = World::new("npx-cli-only", CONFIG_EN, None)?;
    fs::write(w.repo.join("package.json"), OTHER_PROJECT)?;
    let run = w.run(&["update", "--cli-only"], &registry.url, &[])?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains("skipping refresh"), "{}", run.stdout);
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    // A failing npx is `reexecFailed` with its code.
    let w = World::new("npx-fails", CONFIG_EN, None)?;
    fs::write(w.repo.join("package.json"), OTHER_PROJECT)?;
    let run = w.run(&["update"], &registry.url, &[("NPX_EXIT", "5")])?;
    assert_eq!(run.code, 5, "{}", run.stdout);
    assert!(
        run.stdout.contains("failed with the new version"),
        "{}",
        run.stdout
    );
    Ok(())
}

// Covers: R5, R6
#[test]
fn the_reexec_variable_goes_straight_to_refresh_without_asking_the_registry() -> TestResult {
    let w = World::new("reexec-env", CONFIG_EN, Some(NPM_PROJECT))?;
    let registry = Registry::version(&newer())?;
    let run = w.run(
        &["update", "--yes", "--config-only"],
        &registry.url,
        &[("NAVORI_UPDATE_REEXEC", "1")],
    )?;
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(
        run.stdout.starts_with("┌  navori refresh\n"),
        "no intro, no log: {}",
        run.stdout
    );
    assert_eq!(registry.hits(), 0);
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    // `--yes` wrote the config and `--config-only` rendered nothing.
    assert_ne!(w.config(), CONFIG_EN);
    assert!(!w.rendered());
    // With `--cli-only` there is nothing left to do.
    let w = World::new("reexec-env-cli-only", CONFIG_EN, Some(NPM_PROJECT))?;
    let run = w.run(
        &["update", "--cli-only"],
        &registry.url,
        &[("NAVORI_UPDATE_REEXEC", "1")],
    )?;
    assert_eq!(run.code, 0);
    assert!(run.stdout.is_empty(), "{}", run.stdout);
    assert!(w.calls().is_empty());
    assert_eq!(registry.hits(), 0);
    Ok(())
}

// Covers: R5
#[test]
fn a_directory_that_does_not_exist_reports_in_the_default_language_and_refresh_fails() -> TestResult
{
    let w = World::new("no-dir", CONFIG_EN, None)?;
    let registry = Registry::version(CURRENT)?;
    let run = w.run(&["update", "--cwd", "nope"], &registry.url, &[])?;
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(run.stdout.contains("está al día"), "{}", run.stdout);
    assert!(
        run.stdout.contains("Directorio no encontrado"),
        "{}",
        run.stdout
    );
    Ok(())
}

// Covers: R5
#[test]
fn a_positional_or_an_unknown_flag_stops_unmodeled_before_any_output() -> TestResult {
    let w = World::new("delegates", CONFIG_EN, None)?;
    let registry = Registry::version(CURRENT)?;
    for args in [
        &["update", "extra"][..],
        &["update", "--help"],
        &["update", "--yes=1"],
    ] {
        let run = w.run(args, &registry.url, &[])?;
        // Stopped unmodeled (exit 69): no output, no registry query, no TS.
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        // `update extra` reaches the command and stops (69); a flag the manifest entry does not
        // admit (`--help`, `--yes=1`) is still handed over by the dispatch itself (P9).
        assert!(
            run.code == 69 || w.calls().iter().any(|c| c.starts_with("decoy.sh update")),
            "{args:?}: {}",
            run.code
        );
    }
    assert_eq!(registry.hits(), 0);
    assert!(
        w.calls().iter().all(|c| c.starts_with("decoy.sh update")),
        "{:?}",
        w.calls()
    );
    Ok(())
}
