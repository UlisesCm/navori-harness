//! `scan` and `init` over a `./apps/*` workspace pattern and a broken `package.json` (the TS
//! behavior). Unix-only: a Windows host refuses a repo whose config lacks `project.platforms`
//! win32 (69), and that refusal has its own test in `win32_gate` (#2095).

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

/// A scratch world: a `HOME` and a repo directory.
struct World {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("navori-wsdot-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (home, repo) = (root.join("home"), root.join("repo"));
        fs::create_dir_all(&home)?;
        fs::create_dir_all(&repo)?;
        Ok(Self { root, home, repo })
    }

    /// Runs the binary in the repo with a clean environment and no terminal.
    fn run(&self, argv: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .args(argv)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()?)
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A repo whose `package.json` declares the workspace pattern `./apps/*` (a leading `.` segment
/// the TS keeps as a literal) with one app and the config `scan` reads.
fn dot_pattern_repo(world: &World) -> TestResult {
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":true,"tool":"npm","workspaces":[]},"plugins":{}}"#,
    )?;
    fs::write(
        world.repo.join("package.json"),
        r#"{"name":"demo","workspaces":["./apps/*"]}"#,
    )?;
    fs::create_dir_all(world.repo.join("apps/admin"))?;
    fs::write(
        world.repo.join("apps/admin/package.json"),
        r#"{"name":"admin"}"#,
    )?;
    Ok(())
}

/// Workspace detection over `./apps/*` and over a `package.json` that does not parse exits 0, as
/// the TS does: the `.` segment is a literal kept in the path and a broken manifest is no manifest.
#[test]
fn scan_and_init_read_a_dot_slash_pattern_and_a_broken_package_json() -> TestResult {
    let world = World::new("dot-pattern")?;
    dot_pattern_repo(&world)?;
    let out = world.run(&["scan", "--yes"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("./apps/admin"), "{stdout}");
    let config = fs::read_to_string(world.repo.join("navori.config.json"))?;
    assert!(config.contains("./apps/admin"), "{config}");
    fs::remove_file(world.repo.join("navori.config.json"))?;
    let out = world.run(&["init", "--yes", "--scan-monorepo"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    let config = fs::read_to_string(world.repo.join("navori.config.json"))?;
    assert!(config.contains("./apps/admin"), "{config}");
    for argv in [&["doctor"][..], &["refresh"], &["status"]] {
        let out = world.run(argv)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{argv:?}: {}",
            text(&out.stderr)
        );
    }

    let broken = World::new("broken-manifest")?;
    fs::write(broken.repo.join("package.json"), "{ not json")?;
    let out = broken.run(&["init", "--yes", "--scan-monorepo"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    let out = broken.run(&["scan", "--yes"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_ne!(out.status.code(), Some(69), "{stdout}{stderr}");
    let _ = fs::remove_dir_all(&world.root);
    let _ = fs::remove_dir_all(&broken.root);
    Ok(())
}
