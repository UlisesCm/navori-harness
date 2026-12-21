//! The Codex twin of `remove_retired_plugin` (#2069): a retired script under `.codex/scripts` no
//! longer stops the render. Unix-only: a Windows host refuses a repo whose config lacks
//! `project.platforms` win32 (69), and that refusal has its own test in `win32_gate` (#2095).

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

/// The Codex twin: a retired script under `.codex/scripts` no longer stops the render. The
/// marker-free copy passes the retired-asset policy and stays through the generic authorship test.
#[test]
fn a_codex_render_over_a_retired_script_is_modeled() -> TestResult {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("remove-retired-codex-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("navori.config.json"),
        r#"{"name":"demo","engines":["codex"],"preset":"custom","qualityGate":{"fast":"true","full":"true"}}"#,
    )?;
    fs::create_dir_all(dir.join(".codex/scripts"))?;
    let script = ".codex/scripts/check-cognitive.sh";
    fs::write(dir.join(script), "#!/usr/bin/env bash\necho cognitive\n")?;
    let out = Command::new(BIN)
        .args(["render", "--apply", "--cwd"])
        .arg(&dir)
        .current_dir(&dir)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home_of(&dir))
        .stdin(Stdio::null())
        .output()?;
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{output}");
    assert!(dir.join(script).exists(), "{output}");
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// A `HOME` beside the repo: the backup store must lie outside the repository.
fn home_of(dir: &Path) -> PathBuf {
    let mut name = dir
        .file_name()
        .map(std::ffi::OsString::from)
        .unwrap_or_default();
    name.push("-home");
    dir.with_file_name(name)
}
