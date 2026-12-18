//! `doctor` warns when `codex` is an engine while `project.platforms` lists `win32` (Q4).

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

fn doctor(name: &str, platforms: &str) -> Result<String, Box<dyn Error>> {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("doctor-win32-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    let repo = dir.join("repo");
    let home = dir.join("home");
    fs::create_dir_all(&repo)?;
    fs::create_dir_all(home.join(".navori"))?;
    fs::write(
        repo.join("navori.config.json"),
        format!(
            r#"{{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en","project":{{"platforms":{platforms}}}}}"#
        ),
    )?;
    let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
        .arg("doctor")
        .current_dir(&repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?;
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

#[test]
fn doctor_win32_codex_with_win32_warns_and_without_it_stays_silent() -> TestResult {
    let with = doctor("with", r#"["win32"]"#)?;
    assert!(with.contains("Codex on Windows"), "{with}");
    let without = doctor("without", r#"["linux"]"#)?;
    assert!(!without.contains("Codex on Windows"), "{without}");
    Ok(())
}
