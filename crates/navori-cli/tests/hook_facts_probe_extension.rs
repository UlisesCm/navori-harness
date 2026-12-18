//! `NAVORI_TEST_HOOK_PROBE_EXTRA_MS` widens the host-fact probe deadline, and only widens it (#1901).
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]
use navori_cli::hook_facts::{PROBE_EXTRA_MS_VAR, collect};
use navori_hooks::hooks::subagent_no_background::prepare::{Limits, Request};
use navori_hooks::runner::Engine;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

type TestResult = Result<(), Box<dyn Error>>;

const SOURCE: &[u8] = b"payload=${payload-\"$(cat)\"}\n    printf -v \"${_pf_spec%%=*}\" '%s' \"$(payload_field \"${_pf_spec#*=}\")\"\n";

struct Temp(PathBuf);
impl Temp {
    fn new() -> Result<Self, Box<dyn Error>> {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hook-facts-extension-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root)?;
        Ok(Self(root))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Error text of a collection against a `bash` that sleeps 0.5 s, under an 80 ms budget plus
/// whatever `extra` the hook environment carries.
fn failure_with(temp: &Temp, extra: Option<&str>) -> Result<String, Box<dyn Error>> {
    let bin = temp.0.join("bin");
    fs::create_dir_all(&bin)?;
    let bash = bin.join("bash");
    // Staged by `cp` so this threaded test never holds a write descriptor open across a fork.
    let staged = temp.0.join("bash.staged");
    fs::write(&staged, "#!/bin/sh\nexec /bin/sleep 0.5\n")?;
    if !std::process::Command::new("/bin/cp")
        .arg(&staged)
        .arg(&bash)
        .status()?
        .success()
    {
        return Err("cp failed".into());
    }
    fs::set_permissions(&bash, fs::Permissions::from_mode(0o700))?;
    let mut env: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), bin.into_os_string()),
        ("LC_ALL".into(), "C".into()),
    ];
    if let Some(extra) = extra {
        env.push((PROBE_EXTRA_MS_VAR.into(), extra.into()));
    }
    let request = Request {
        engine: Engine::Claude,
        engines: &[Engine::Claude, Engine::Pi],
        event: Some("PreToolUse"),
        args: &[],
        script: Path::new("unread.sh"),
        source: SOURCE,
        env: &env,
    };
    let error = collect(
        request,
        &temp.0,
        Limits {
            total: Duration::from_millis(80),
        },
    )
    .err()
    .ok_or("unexpected eligibility")?;
    Ok(error.0)
}

// Covers: #1901
#[test]
fn the_variable_widens_the_probe_deadline_and_never_shortens_it() -> TestResult {
    let temp = Temp::new()?;
    // Without the variable, or with values that must change nothing, the 80 ms budget expires.
    for extra in [None, Some("abc"), Some("0"), Some("-4000")] {
        let error = failure_with(&temp, extra)?;
        assert!(error.contains("deadline"), "{extra:?}: {error}");
    }
    // Widened past the stub's 0.5 s the probe is no longer cut by the deadline (the stub's
    // output is not a valid discovery, which is a different ineligibility).
    for extra in ["2000", "99999"] {
        let error = failure_with(&temp, Some(extra))?;
        assert!(!error.contains("deadline"), "{extra}: {error}");
    }
    Ok(())
}
