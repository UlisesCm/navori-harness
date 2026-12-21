//! A `~/.codex/config.toml` that cannot be read (invalid TOML, or a leap second `smol-toml`
//! rejects) reads as absent: the project is untrusted in `render`, `doctor` and `status` alike,
//! and none of them stops (#2081, case 3).

#![cfg(unix)] // a Windows host refuses a repo without `project.platforms` win32 (69), pinned by win32_gate (#2095)

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

/// A scratch `HOME` and a rendered Claude + Codex repo.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root =
            std::env::temp_dir().join(format!("navori-codex-home-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("home/.codex"))?;
        fs::create_dir_all(root.join("repo"))?;
        fs::write(
            root.join("repo/navori.config.json"),
            r#"{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en"}"#,
        )?;
        let world = Self { root };
        let out = world.run(&["render", "--apply"])?;
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        Ok(world)
    }

    fn run(&self, argv: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .args(argv)
            .current_dir(self.root.join("repo"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("home"))
            .env("CODEX_HOME", self.root.join("home/.codex"))
            .env("GIT_DIR", self.root.join("repo/.no-git"))
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()?)
    }

    fn home_config(&self, content: &str) -> TestResult {
        Ok(fs::write(
            self.root.join("home/.codex/config.toml"),
            content,
        )?)
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Neither `doctor` nor `status` stops on an unreadable machine config, and `render` says the
/// project needs trust (before, only the first two disagreed with the TS).
// Divergence: codex-home-config-unparsed-is-untrusted
#[test]
fn an_unreadable_codex_home_config_is_absent_everywhere() -> TestResult {
    for (name, body) in [
        ("broken", "= broken\n"),
        ("leap-second", "[d]\nt = 1979-05-27T23:59:60Z\n"),
    ] {
        let world = World::new(name)?;
        world.home_config(body)?;
        for argv in [&["status"][..], &["doctor"], &["status", "--json"]] {
            let out = world.run(argv)?;
            let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
            assert_ne!(out.status.code(), Some(69), "{name} {argv:?}: {stderr}");
            assert!(
                !stderr.contains("not supported"),
                "{name} {argv:?}: {stderr}"
            );
            if argv == ["doctor"] {
                assert!(
                    stdout.contains("isn't trusted for Codex"),
                    "{name} doctor reports no trust: {stdout}"
                );
            }
        }
        let out = world.run(&["render", "--apply"])?;
        assert_eq!(out.status.code(), Some(0), "{name}");
        assert!(
            text(&out.stdout).to_lowercase().contains("trust"),
            "{name} render: {}",
            text(&out.stdout)
        );
    }
    Ok(())
}
