//! Q6: `render --apply` refuses with exit 69 and writes nothing when `win32` is on and Claude Code
//! is missing or older than 2.1.295.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("win32-floor-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A repo opted in to win32 and a `bin` directory holding a fake `claude` that prints `version`.
fn fixture(
    name: &str,
    version: Option<&str>,
) -> Result<(PathBuf, PathBuf, PathBuf), Box<dyn Error>> {
    let dir = scratch(name)?;
    let repo = dir.join("repo");
    let home = dir.join("home");
    let bin = dir.join("bin");
    for path in [&repo, &home.join(".navori"), &bin] {
        fs::create_dir_all(path)?;
    }
    fs::write(
        repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","gitignoreHarness":"full","project":{"platforms":["win32"]}}"#,
    )?;
    if let Some(version) = version {
        let claude = bin.join("claude");
        fs::write(
            &claude,
            format!("#!/bin/sh\necho '{version} (Claude Code)'\n"),
        )?;
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755))?;
    }
    Ok((repo, home, bin))
}

fn apply(repo: &Path, home: &Path, bin: &Path) -> Result<std::process::Output, Box<dyn Error>> {
    Ok(Process::new(env!("CARGO_BIN_EXE_navori-rust"))
        .args(["render", "--apply"])
        .current_dir(repo)
        .env_clear()
        .env("PATH", bin)
        .env("HOME", home)
        .env("NAVORI_BACKUP_ROOT", home.join("backups"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?)
}

#[test]
fn floor_old_claude_refuses_with_69_and_writes_nothing() -> TestResult {
    let (repo, home, bin) = fixture("old", Some("2.1.294"))?;
    let out = apply(&repo, &home, &bin)?;
    assert_eq!(out.status.code(), Some(69), "{out:?}");
    assert!(String::from_utf8(out.stderr)?.contains("2.1.294"));
    assert!(!repo.join("CLAUDE.md").exists());
    assert!(!repo.join(".claude").exists());
    Ok(())
}

#[test]
fn floor_missing_claude_refuses_with_69_and_writes_nothing() -> TestResult {
    let (repo, home, bin) = fixture("missing", None)?;
    let out = apply(&repo, &home, &bin)?;
    assert_eq!(out.status.code(), Some(69), "{out:?}");
    assert!(!repo.join("CLAUDE.md").exists());
    Ok(())
}
