//! `navori doctor --fix` (#1990) through the binary, without a terminal: the warning names the
//! flag, nothing is ever written, `--fix --json` is refused, and the diff to apply by hand is
//! printed. The rewrite on a yes is covered by the unit tests with a scripted answer.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

const CONFIG: &str = r#"{"$schema":"https://ulisescm.github.io/navori-harness/schema/navori.config.v1.json","name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"main","gitignoreHarness":"off","commits":"conventional-es","qualityGate":{"fast":"pnpm lint && pnpm test","full":"pnpm lint && pnpm test && pnpm build"}}"#;
const HOOK: &str = "#!/bin/sh\npnpm run lint\npnpm test\npnpm cypress run\n";

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .stdout(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

/// A repo whose `core.hooksPath` is `.githooks` holding an executable pre-push that repeats the
/// gate and runs Cypress too.
fn repo(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("doctor-fix-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(dir.join(".githooks"))?;
    git(&dir, &["init", "-q"])?;
    git(&dir, &["config", "core.hooksPath", ".githooks"])?;
    fs::write(dir.join("navori.config.json"), CONFIG)?;
    let hook = dir.join(".githooks/pre-push");
    fs::write(&hook, HOOK)?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    Ok(dir)
}

/// Runs `navori doctor <args>` with a temporary HOME, never the real one, and piped stdio.
fn doctor(dir: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    let home = dir.join("home");
    fs::create_dir_all(&home)?;
    Ok(Command::new(BIN)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .stdin(Stdio::null())
        .arg("doctor")
        .args(args)
        .output()?)
}

#[test]
fn plain_doctor_names_the_flag_and_writes_nothing() -> TestResult {
    let dir = repo("plain")?;
    let out = doctor(&dir, &[])?;
    let text = String::from_utf8(out.stdout)?;
    assert!(text.contains("navori doctor --fix"), "{text}");
    assert_eq!(fs::read_to_string(dir.join(".githooks/pre-push"))?, HOOK);
    assert!(!dir.join("home/.navori").exists(), "no backup either");
    Ok(())
}

#[test]
fn fix_without_a_terminal_prints_the_diff_exits_1_and_writes_nothing() -> TestResult {
    let dir = repo("notty")?;
    let out = doctor(&dir, &["--fix"])?;
    let text = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("+ # navori:gate-reuse start"), "{text}");
    assert!(text.contains("pnpm cypress run"), "{text}");
    assert_eq!(fs::read_to_string(dir.join(".githooks/pre-push"))?, HOOK);
    assert!(!dir.join("home/.navori").exists());
    Ok(())
}

// Divergence: doctor-fix-own-hook-cli
#[test]
fn fix_with_json_is_refused() -> TestResult {
    let dir = repo("json")?;
    let out = doctor(&dir, &["--fix", "--json"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr)?.contains("--json"));
    assert_eq!(fs::read_to_string(dir.join(".githooks/pre-push"))?, HOOK);
    Ok(())
}

#[test]
fn a_fixed_hook_is_not_warned_about_again() -> TestResult {
    let dir = repo("fixed")?;
    // The diff of a piped run is the manual path: apply the block it prints, then doctor again.
    let hook = dir.join(".githooks/pre-push");
    let block = "# navori:gate-reuse start (qualityGate.fast) - navori doctor --fix; reuses a recorded green, else runs the original lines\nnavori_gate_rc=127\nif command -v navori >/dev/null 2>&1; then\n  navori_gate_out=$(navori gate fast) && navori_gate_rc=0 || navori_gate_rc=$?\n  printf '%s\\n' \"$navori_gate_out\"\n  case \"$navori_gate_out\" in\n    \"navori gate fast: exit \"*|\"navori gate fast: PASS (cached \"*) ;;\n    *) navori_gate_rc=127 ;;\n  esac\nfi\ncase \"$navori_gate_rc\" in\n  0) ;;\n  2|69|127)\n    pnpm run lint\n    pnpm test\n    ;;\n  *) exit \"$navori_gate_rc\" ;;\nesac\n# navori:gate-reuse end\n";
    fs::write(&hook, format!("#!/bin/sh\n{block}pnpm cypress run\n"))?;
    let out = doctor(&dir, &[])?;
    let text = String::from_utf8(out.stdout)?;
    assert!(!text.contains("repeats the qualityGate chain"), "{text}");
    Ok(())
}
