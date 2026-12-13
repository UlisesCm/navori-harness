//! Native `add <plugin>` (spec 0069 M1): the manifest's install command, the two questions, the
//! registration that is never undone, and every delegation that comes before any output.
//!
//! `tgrep` is the real bundled plugin (`brew install tgrep`); the installer is a `brew` script on
//! a minimal `PATH` that records its call and, on request, leaves a `tgrep` next to itself.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use navori_cli::add::parse_args;
use navori_cli::{dispatch, parser};
use navori_core::manifest::Manifest;

mod support;

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
const CONFIG_EN: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"engram":{"enabled":true}}}"#;

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

// Covers: R1
#[test]
fn add_is_native_with_its_four_flags() -> TestResult {
    let manifest = Manifest::embedded()?;
    let selected = |args: &[&str]| dispatch(&manifest, &parser::parse(&argv(args))).map(|(_, e)| e);
    for args in [
        &["add", "tgrep"][..],
        &["add", "tgrep", "--yes"],
        &["add", "tgrep", "--skip-install", "--cwd", "x"],
        &["add"],
        &["add", "--suggest"],
        &["add", "--suggest", "--cwd", "x"],
    ] {
        assert!(selected(args).is_some(), "{args:?}");
    }
    let entry = selected(&["add", "tgrep"]).ok_or("entry")?;
    let base = Path::new("/repo");
    let parsed = |args: &[&str]| parse_args(&argv(args), entry, base);
    let args =
        parsed(&["add", "--yes", "tgrep", "--skip-install", "--cwd", "sub"]).ok_or("parse")?;
    assert_eq!(args.plugin.as_deref(), Some("tgrep"));
    assert_eq!(args.cwd, PathBuf::from("/repo/sub"));
    assert!(args.yes && args.skip_install);
    assert_eq!(parsed(&["add"]).ok_or("no plugin")?.plugin, None);
    for args in [
        &["add", "a", "b"][..],
        &["add", "tgrep", "--yes=1"],
        &["add", "tgrep", "--yes", "--yes"],
        &["add", "tgrep", "-y"],
        &["add", "--", "tgrep"],
        &["add", "--suggest=1"],
        &["add", "--suggest", "--suggest"],
    ] {
        assert!(parsed(args).is_none(), "{args:?}");
    }
    assert!(parsed(&["add", "--suggest"]).ok_or("suggest")?.suggest);
    Ok(())
}

/// A repo with a config, a home, a backup root, a decoy TS CLI and a `bin` with the fake `brew`.
struct World {
    root: PathBuf,
    repo: PathBuf,
    marker: PathBuf,
    brew_log: PathBuf,
}

impl World {
    fn new(name: &str, config: &str) -> Result<Self, Box<dyn Error>> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("add-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let world = Self {
            repo: root.join("repo"),
            marker: root.join("marker"),
            brew_log: root.join("brew.log"),
            root,
        };
        for dir in [
            world.repo.clone(),
            world.root.join("home/.navori"),
            world.root.join("backups"),
            world.root.join("bin"),
        ] {
            fs::create_dir_all(dir)?;
        }
        if !config.is_empty() {
            fs::write(world.repo.join("navori.config.json"), config)?;
        }
        support::install_executable(
            &world.root.join("decoy.sh"),
            "#!/bin/sh\necho hit > \"$MARKER\"\nexit 97\n",
            0o755,
        )?;
        let brew = "#!/bin/sh\necho \"brew $*\" >> \"$BREW_LOG\"\n\
            case \"$BREW_MODE\" in\n\
              ok) printf '#!/bin/sh\\n' > \"$(dirname \"$0\")/tgrep\"; chmod +x \"$(dirname \"$0\")/tgrep\"; exit 0;;\n\
              fail) echo 'Error: no such formula' >&2; exit 1;;\n\
              silent) exit 0;;\n\
            esac\n\
            exit 9\n";
        support::install_executable(&world.root.join("bin/brew"), brew, 0o755)?;
        Ok(world)
    }

    fn config_path(&self) -> PathBuf {
        self.repo.join("navori.config.json")
    }

    fn config(&self) -> String {
        fs::read_to_string(self.config_path()).unwrap_or_default()
    }

    /// The whole environment of a run: a minimal `PATH` with the fake `brew` and the system.
    fn env(&self, brew_mode: &str) -> Vec<(&'static str, OsString)> {
        let path = format!("{}:/usr/bin:/bin", self.root.join("bin").display());
        vec![
            ("PATH", path.into()),
            ("HOME", self.root.join("home").into()),
            ("NAVORI_BACKUP_ROOT", self.root.join("backups").into()),
            ("NAVORI_TS_CLI", self.root.join("decoy.sh").into()),
            ("MARKER", self.marker.clone().into()),
            ("BREW_LOG", self.brew_log.clone().into()),
            ("BREW_MODE", brew_mode.into()),
            ("NO_COLOR", "1".into()),
        ]
    }

    fn command(&self, args: &[&str], brew_mode: &str) -> Process {
        let mut cmd = Process::new(BIN);
        cmd.args(args)
            .current_dir(&self.repo)
            .env_clear()
            .envs(self.env(brew_mode));
        cmd
    }

    /// A run with stdin closed, as a script or CI runs it.
    fn run(&self, args: &[&str], brew_mode: &str) -> Result<(i32, String, String), Box<dyn Error>> {
        let out = self
            .command(args, brew_mode)
            .stdin(Stdio::null())
            .output()?;
        Ok((
            out.status.code().ok_or("signal")?,
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    /// A run under a pseudo-terminal; each step answers once its text is on screen.
    fn pty(
        &self,
        args: &[&str],
        brew_mode: &str,
        steps: &[(&str, &str)],
    ) -> Result<(bool, String), Box<dyn Error>> {
        let mut script = Process::new("script");
        if cfg!(target_os = "macos") {
            script.args(["-q", "/dev/null", BIN]).args(args);
        } else {
            script.args(["-qec", &format!("{BIN} {}", args.join(" ")), "/dev/null"]);
        }
        let mut child = script
            .current_dir(&self.repo)
            .env_clear()
            .envs(self.env(brew_mode))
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

    fn brew_calls(&self) -> String {
        fs::read_to_string(&self.brew_log).unwrap_or_default()
    }

    fn reached_ts(&self) -> bool {
        self.marker.exists()
    }

    fn rendered(&self) -> bool {
        self.repo.join("CLAUDE.md").exists()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Covers: R1, R3
#[test]
fn yes_registers_runs_the_manifest_command_renders_and_verifies() -> TestResult {
    let w = World::new("yes", CONFIG_EN)?;
    let (code, stdout, _) = w.run(&["add", "tgrep", "--yes"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(w.brew_calls(), "brew install tgrep\n");
    assert!(stdout.contains("Added 'tgrep' to"), "{stdout}");
    assert!(stdout.contains("Rendered"), "{stdout}");
    assert!(stdout.contains("Installed tgrep"), "{stdout}");
    assert!(stdout.trim_end().ends_with("Done"), "{stdout}");
    assert!(w.rendered());
    assert!(
        w.config()
            .contains("\"tgrep\": {\n      \"enabled\": true\n    }"),
        "{}",
        w.config()
    );
    assert!(w.root.join("bin/tgrep").exists());
    assert!(!w.reached_ts());
    Ok(())
}

// Covers: R1
#[test]
fn the_registration_keeps_the_rest_of_the_config_and_the_schema_stamp() -> TestResult {
    let w = World::new("bytes", CONFIG_EN)?;
    let (code, ..) = w.run(&["add", "tgrep", "--skip-install"], "ok")?;
    assert_eq!(code, 0);
    let config = w.config();
    let engram = config.find("\"engram\"").ok_or("engram kept")?;
    let tgrep = config.find("\"tgrep\"").ok_or("tgrep added")?;
    assert!(engram < tgrep, "existing plugins stay first: {config}");
    assert!(
        config.starts_with("{\n  \"$schema\": \"https://"),
        "{config}"
    );
    assert!(config.contains("\"language\": \"en\""));
    assert!(config.ends_with("}\n"));
    Ok(())
}

// Covers: R3
#[test]
fn skip_install_registers_renders_and_never_calls_the_installer() -> TestResult {
    let w = World::new("skip", CONFIG_EN)?;
    let (code, stdout, _) = w.run(&["add", "tgrep", "--skip-install"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("--skip-install was requested"), "{stdout}");
    assert!(
        stdout.contains("Official installation: https://github.com/microsoft/tgrep"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Done — install it manually later."),
        "{stdout}"
    );
    assert!(w.rendered());
    let before = w.config();
    let (code, stdout, _) = w.run(&["add", "tgrep", "--skip-install"], "ok")?;
    assert_eq!(code, 0);
    assert!(
        stdout.contains("'tgrep' is already enabled in this config"),
        "{stdout}"
    );
    assert!(stdout.contains("--skip-install was requested"), "{stdout}");
    assert!(!stdout.contains("Rendered"), "{stdout}");
    assert_eq!(w.config(), before, "an enabled plugin is not rewritten");
    assert_eq!(w.brew_calls(), "");
    Ok(())
}

// Covers: R3, R4
#[test]
fn a_failed_install_keeps_the_registration_and_exits_one_with_the_captured_stderr() -> TestResult {
    let w = World::new("fail", CONFIG_EN)?;
    let (code, stdout, _) = w.run(&["add", "tgrep", "--yes"], "fail")?;
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("Install failed: Command exited with status 1:\nError: no such formula"),
        "{stdout}"
    );
    assert!(stdout.contains("Official installation:"), "{stdout}");
    assert!(
        stdout.contains("The plugin was registered, but the external tool installation failed"),
        "{stdout}"
    );
    assert!(w.config().contains("\"tgrep\""), "registration stays");
    assert!(w.rendered(), "the render ran before the install");
    Ok(())
}

// Covers: R3, R4
#[test]
fn an_installer_that_leaves_no_binary_is_unreachable_and_exits_one() -> TestResult {
    let w = World::new("unreachable", CONFIG_EN)?;
    let (code, stdout, _) = w.run(&["add", "tgrep", "--yes"], "silent")?;
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("'tgrep' installed (exit 0) but the binary isn't on PATH — PATH doesn't include the Homebrew bin"), "{stdout}");
    assert!(w.config().contains("\"tgrep\""));
    // Spanish repos get the Spanish copy.
    let es = World::new("unreachable-es", &CONFIG_EN.replace("\"en\"", "\"es\""))?;
    let (code, stdout, _) = es.run(&["add", "tgrep", "--yes"], "silent")?;
    assert_eq!(code, 1);
    assert!(
        stdout.contains("se instaló (exit 0) pero el binario no quedó en el PATH"),
        "{stdout}"
    );
    Ok(())
}

// Covers: R2, R3
#[test]
fn the_install_question_asks_the_typescript_text_with_default_no() -> TestResult {
    let w = World::new("ask-no", CONFIG_EN)?;
    let (ok, screen) = w.pty(
        &["add", "tgrep"],
        "ok",
        &[("This will run: brew install tgrep", "n")],
    )?;
    assert!(ok, "{screen}");
    assert!(
        screen.contains("Install 'tgrep'? This will run: brew install tgrep"),
        "{screen}"
    );
    assert!(
        screen.contains("External tool 'tgrep' was not installed. Hooks will skip it silently."),
        "{screen}"
    );
    assert!(
        screen.contains("Done — install it manually later."),
        "{screen}"
    );
    assert_eq!(w.brew_calls(), "");
    assert!(
        w.config().contains("\"tgrep\""),
        "declining keeps the registration"
    );

    // Enter takes the default: no.
    let enter = World::new("ask-enter", CONFIG_EN)?;
    let (ok, screen) = enter.pty(
        &["add", "tgrep"],
        "ok",
        &[("This will run: brew install tgrep", "\r")],
    )?;
    assert!(ok, "{screen}");
    assert_eq!(enter.brew_calls(), "");

    let yes = World::new("ask-yes", CONFIG_EN)?;
    let (ok, screen) = yes.pty(
        &["add", "tgrep"],
        "ok",
        &[("This will run: brew install tgrep", "y")],
    )?;
    assert!(ok, "{screen}");
    assert_eq!(yes.brew_calls(), "brew install tgrep\n");
    assert!(screen.contains("Installed tgrep"), "{screen}");
    Ok(())
}

// Covers: R2
#[test]
fn the_question_is_asked_in_the_repo_language() -> TestResult {
    let w = World::new("ask-es", &CONFIG_EN.replace("\"en\"", "\"es\""))?;
    let (ok, screen) = w.pty(
        &["add", "tgrep"],
        "ok",
        &[("Se ejecutará: brew install tgrep", "n")],
    )?;
    assert!(ok, "{screen}");
    assert!(
        screen.contains("¿Instalar 'tgrep'? Se ejecutará: brew install tgrep"),
        "{screen}"
    );
    Ok(())
}

// Covers: R2
#[test]
fn without_a_terminal_the_install_question_names_yes_and_keeps_the_registration() -> TestResult {
    let w = World::new("noterm", CONFIG_EN)?;
    let (code, stdout, _) = w.run(&["add", "tgrep"], "ok")?;
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("--yes"), "{stdout}");
    assert_eq!(w.brew_calls(), "");
    assert!(w.config().contains("\"tgrep\""));
    Ok(())
}

// Covers: R3
#[test]
fn an_installed_binary_is_never_installed_again() -> TestResult {
    let w = World::new("present", CONFIG_EN)?;
    support::install_executable(&w.root.join("bin/tgrep"), "#!/bin/sh\nexit 0\n", 0o755)?;
    let (code, stdout, _) = w.run(&["add", "tgrep", "--yes"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("External tool 'tgrep' is already installed"),
        "{stdout}"
    );
    assert_eq!(w.brew_calls(), "");
    Ok(())
}

// Covers: R3
#[test]
fn the_errors_of_the_typescript_write_nothing() -> TestResult {
    let w = World::new("errors", CONFIG_EN)?;
    let before = w.config();
    let (code, stdout, _) = w.run(&["add"], "ok")?;
    assert_eq!(code, 1);
    assert!(
        stdout.contains("Pass a plugin id (e.g. 'navori add engram') or use --suggest"),
        "{stdout}"
    );
    let (code, stdout, _) = w.run(&["add", "no-existe"], "ok")?;
    assert_eq!(code, 1);
    assert!(
        stdout.contains("Unknown plugin 'no-existe'. Known: acli, codegraph, engram, gh, tgrep"),
        "{stdout}"
    );
    let (code, stdout, _) = w.run(&["add", "cognitive"], "ok")?;
    assert_eq!(code, 1);
    assert!(
        stdout.contains("'cognitive' was retired from navori (#130)"),
        "{stdout}"
    );
    let (code, stdout, _) = w.run(&["add", "tgrep", "--cwd", "nope"], "ok")?;
    assert_eq!(code, 1);
    assert!(stdout.contains("Directorio no encontrado:"), "{stdout}");
    assert_eq!(w.config(), before);
    assert!(!w.rendered());
    assert!(!w.reached_ts());

    let bare = World::new("no-config", "")?;
    let (code, stdout, _) = bare.run(&["add", "tgrep"], "ok")?;
    assert_eq!(code, 1);
    assert!(stdout.contains("No hay navori.config.json en"), "{stdout}");
    assert!(!bare.config_path().exists());
    Ok(())
}

// Covers: R1
#[test]
fn what_is_outside_the_native_envelope_stops_unmodeled_before_any_output() -> TestResult {
    let monorepo = r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":true,"tool":"pnpm","workspaces":[{"path":"apps/web","name":"web"}]},"plugins":{"engram":{"enabled":true}}}"#;
    for (name, config, args) in [
        ("suggest-workspaces", monorepo, &["add", "--suggest"][..]),
        ("workspaces", monorepo, &["add", "tgrep", "--skip-install"]),
        ("invalid", "{ not json", &["add", "tgrep", "--skip-install"]),
    ] {
        let w = World::new(&format!("delegate-{name}"), config)?;
        let before = w.config();
        let out = w.command(args, "ok").stdin(Stdio::null()).output()?;
        assert!(!w.reached_ts(), "{name} reached the TS");
        assert_eq!(out.status.code(), Some(69), "{name}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("(add). Nothing was written."),
            "{name}: {stderr}"
        );
        assert!(
            out.stdout.is_empty(),
            "{name}: Rust printed before stopping"
        );
        assert_eq!(w.config(), before, "{name}");
        assert_eq!(w.brew_calls(), "");
    }
    Ok(())
}

// Covers: R4
#[test]
fn conflict_markers_refuse_before_the_registration() -> TestResult {
    let w = World::new("conflict", CONFIG_EN)?;
    let (code, ..) = w.run(&["add", "engram", "--skip-install"], "ok")?;
    assert_eq!(code, 0);
    fs::create_dir_all(w.repo.join(".claude/hooks"))?;
    fs::write(
        w.repo.join(".claude/hooks/guard-destructive.sh"),
        "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n",
    )?;
    let before = w.config();
    let (code, stdout, _) = w.run(&["add", "tgrep", "--yes"], "ok")?;
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("guard-destructive.sh:1"), "{stdout}");
    assert_eq!(w.config(), before);
    assert_eq!(w.brew_calls(), "");
    Ok(())
}

/// Every file under `dir` with its bytes, to prove a run wrote nothing.
type Files = Vec<(PathBuf, Vec<u8>)>;

fn snapshot(dir: &Path) -> Result<Files, Box<dyn Error>> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = fs::read(&path)?;
                found.push((path, bytes));
            }
        }
    }
    found.sort();
    Ok(found)
}

const ALL_ENABLED: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"engram":{"enabled":true},"acli":{"enabled":true},"codegraph":{"enabled":true},"gh":{"enabled":true},"tgrep":{"enabled":true}}}"#;

// Covers: R2
#[test]
fn suggest_with_nothing_to_suggest_prints_the_green_outro_and_writes_nothing() -> TestResult {
    let w = World::new("suggest-empty", ALL_ENABLED)?;
    let before = snapshot(&w.repo)?;
    let (code, stdout, stderr) = w.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "\u{250c}  navori add --suggest\n\u{2502}\n\u{2514}  Nothing to suggest \u{2014} the preset matches the stack, engram is already enabled, and there's no available external provider left to enable.\n\n"
    );
    assert_eq!(snapshot(&w.repo)?, before);
    assert!(!w.reached_ts());
    assert_eq!(w.brew_calls(), "");
    Ok(())
}

// Covers: R2
#[test]
fn suggest_names_engram_and_every_provider_not_enabled() -> TestResult {
    let w = World::new(
        "suggest-engram",
        CONFIG_EN
            .replace(r#","plugins":{"engram":{"enabled":true}}"#, "")
            .as_str(),
    )?;
    let before = snapshot(&w.repo)?;
    let (code, stdout, _) = w.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.starts_with("\u{250c}  navori add --suggest\n\u{2502}\n\u{25c7}  Suggestions "),
        "{stdout}"
    );
    assert!(
        stdout.contains("\u{2502}  \u{b7} Plugin engram: persistent memory across sessions \u{2014} 'navori add engram'."),
        "{stdout}"
    );
    for id in ["acli", "codegraph", "tgrep"] {
        assert!(
            stdout.contains(&format!(
                "\u{b7} Available external provider: '{id}' \u{2014} 'navori add {id}'."
            )),
            "{id}: {stdout}"
        );
    }
    assert!(
        stdout.ends_with("\u{2502}\n\u{2514}  Suggestions only, not applied \u{2014} run 'navori add <id>' or 'navori configure'.\n\n"),
        "{stdout}"
    );
    assert_eq!(snapshot(&w.repo)?, before);
    assert!(!w.reached_ts());
    Ok(())
}

// Covers: R2
#[test]
fn suggest_names_the_detected_stack_when_the_preset_differs() -> TestResult {
    let w = World::new("suggest-preset", ALL_ENABLED)?;
    fs::write(
        w.repo.join("package.json"),
        r#"{"name":"demo","dependencies":{"astro":"4.0.0"}}"#,
    )?;
    let before = snapshot(&w.repo)?;
    let (code, stdout, _) = w.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    // The long line wraps at 74 columns, the space before the wrapped word stays on its row.
    assert!(
        stdout.contains(
            "\u{2502}  \u{b7} Preset: detected astro \u{2192} suggested astro (current: custom) \u{2014} change it   \u{2502}\n\u{2502}  with 'navori configure' or edit navori.config.json.                        \u{2502}\n"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("Plugin engram"), "{stdout}");
    assert_eq!(snapshot(&w.repo)?, before);
    assert!(!w.reached_ts());
    Ok(())
}

// Covers: R2
#[test]
fn suggest_speaks_the_repo_language_and_keeps_the_ts_errors() -> TestResult {
    let es = ALL_ENABLED
        .replace(r#""language":"en""#, r#""language":"es""#)
        .replace(r#""engram":{"enabled":true},"#, "");
    let w = World::new("suggest-es", &es)?;
    let (code, stdout, _) = w.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("Plugin engram: memoria persistente entre sesiones"),
        "{stdout}"
    );
    assert!(stdout.contains("Sugerencias, no aplicadas"), "{stdout}");

    let (code, stdout, _) = w.run(&["add", "--suggest", "--cwd", "nope"], "ok")?;
    assert_eq!(code, 1);
    assert!(
        stdout.starts_with("\u{250c}  navori add --suggest\n"),
        "{stdout}"
    );
    assert!(stdout.contains("Directorio no encontrado:"), "{stdout}");
    let bare = World::new("suggest-no-config", "")?;
    let (code, stdout, _) = bare.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 1);
    assert!(stdout.contains("No hay navori.config.json en"), "{stdout}");
    assert!(!bare.config_path().exists());
    assert!(!bare.reached_ts());
    Ok(())
}

// Covers: R1
#[test]
fn a_monorepo_renders_its_workspaces_when_a_plugin_is_added() -> TestResult {
    let config = r#"{"name":"mono","preset":"custom","engines":["claude"],"language":"en","plugins":{"engram":{"enabled":true}},"monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"api","path":"apps/api"}],"workspaceHarness":"minimal"}}"#;
    let w = World::new("monorepo", config)?;
    fs::create_dir_all(w.repo.join("apps/api"))?;
    let (code, stdout, stderr) = w.run(&["add", "tgrep", "--skip-install"], "ok")?;
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!w.marker.exists(), "handed to the TS");
    assert!(w.config().contains("tgrep"), "{}", w.config());
    assert!(w.repo.join("CLAUDE.md").is_file());
    assert!(w.repo.join("apps/api/CLAUDE.md").is_file());
    let (code, stdout, _) = w.run(&["add", "--suggest"], "ok")?;
    assert_eq!(code, 0, "{stdout}");
    assert!(!w.marker.exists(), "handed to the TS");
    Ok(())
}
