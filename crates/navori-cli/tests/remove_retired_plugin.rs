//! `navori remove <retired plugin>` over a repo that still holds the plugin's script (#2069):
//! step 8.5-bis of the Claude render purges it through the shared retired-asset policy, and a
//! plugin declared `nativeHook` keeps the script the native hook calls during that render.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

const SCRIPT: &str = ".claude/scripts/check-cognitive.sh";

/// A scratch repo whose config declares `cognitive` as `plugin` and whose script is seeded.
fn repo(name: &str, plugin: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("remove-retired-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(dir.join(".claude/scripts"))?;
    fs::write(
        dir.join("navori.config.json"),
        format!(
            r#"{{"name":"demo","engines":["claude"],"preset":"custom","qualityGate":{{"fast":"true","full":"true"}},"plugins":{{"cognitive":{plugin}}}}}"#
        ),
    )?;
    fs::write(dir.join(SCRIPT), "#!/usr/bin/env bash\necho cognitive\n")?;
    Ok(dir)
}

fn remove_cognitive(dir: &Path) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(BIN)
        .args(["remove", "cognitive", "--yes", "--cwd"])
        .arg(dir)
        .current_dir(dir)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("HOME", home_of(dir))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?)
}

/// The `plugins` object of the config after the command.
fn plugins_after(dir: &Path) -> Result<String, Box<dyn Error>> {
    let config = fs::read_to_string(dir.join("navori.config.json"))?;
    let at = config.find("\"plugins\"").ok_or("no plugins key")?;
    Ok(config[at..].split_whitespace().collect())
}

#[test]
fn cleans_up_a_retired_plugins_leftovers_and_drops_the_config_key() -> TestResult {
    let dir = repo("plain", r#"{"enabled":true}"#)?;
    let out = remove_cognitive(&dir)?;
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{output}");
    assert!(!dir.join(SCRIPT).exists(), "{output}");
    assert!(plugins_after(&dir)?.starts_with("\"plugins\":{}"));
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn phase_one_preserves_native_hook_so_the_script_survives_that_render() -> TestResult {
    let dir = repo("native-hook", r#"{"enabled":true,"nativeHook":true}"#)?;
    let out = remove_cognitive(&dir)?;
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{output}");
    assert!(dir.join(SCRIPT).exists(), "{output}");
    assert!(plugins_after(&dir)?.starts_with("\"plugins\":{}"));
    fs::remove_dir_all(&dir)?;
    Ok(())
}

/// The Codex twin: a retired script under `.codex/scripts` no longer stops the render. The
/// marker-free copy passes the retired-asset policy and stays through the generic authorship test.
#[test]
fn a_codex_render_over_a_retired_script_is_modeled() -> TestResult {
    let dir = repo("codex", r#"{"enabled":true}"#)?;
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
