//! Spec 0059 T13 (R59, R85): when `tools notice` or `tools session-context` reserves the daily
//! refresh, the worker is this native binary (not the `navori` of `PATH`), launched with the private
//! flag and the token written to `attempts.json`. It opens no sockets: its only network path is the
//! `curl` of `PATH`, here a fake that records its argv and fails, so `latest.json` stays absent.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

/// The endpoint the worker asks for engram (`latestRelease` of `packages/plugins/engram`): curl's
/// last argument.
const ENGRAM_URL: &str =
    "https://api.github.com/repos/Gentleman-Programming/engram/releases/latest";

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"main","gitignoreHarness":"off","commits":"conventional-es","plugins":{"engram":{"enabled":true}},"qualityGate":{"fast":"bun run fast","full":"bun run check"}}"#;

fn executable(path: &Path, body: &str) -> TestResult {
    install_executable(path, body, 0o755)
}

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("tools-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    for sub in ["repo", "bin", "home"] {
        fs::create_dir_all(dir.join(sub))?;
    }
    let dir = fs::canonicalize(dir)?;
    fs::write(dir.join("repo/navori.config.json"), CONFIG)?;
    executable(&dir.join("bin/engram"), "#!/bin/sh\necho engram 1.2.3\n")?;
    // The fake records its parent first (the worker, which runs curl itself), then its argv, so
    // once the argv is visible the worker's pid is too.
    let record = dir.join("curl-argv");
    let parent = dir.join("worker-pid");
    executable(
        &dir.join("bin/curl"),
        &format!(
            "#!/bin/sh\necho \"$PPID\" > '{1}.tmp' && mv '{1}.tmp' '{1}'\n\
             printf '%s\\n' \"$@\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\nexit 7\n",
            record.display(),
            parent.display()
        ),
    )?;
    Ok(dir)
}

fn wait_for(path: &Path) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path) {
            return Some(text);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Whether the detached worker whose pid the fake curl recorded has exited, polled up to 10 s: a
/// late write to `latest.json` or into the scratch directory would otherwise race the checks.
fn worker_exited(pidfile: &Path) -> Result<bool, Box<dyn Error>> {
    let pid = fs::read_to_string(pidfile)?;
    let pid = pid.trim();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let alive = Command::new("kill")
            .args(["-0", pid])
            .stderr(std::process::Stdio::null())
            .status()?
            .success();
        if !alive {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(false)
}

struct Case {
    name: &'static str,
    args: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    fresh_attempt: bool,
    spawns: bool,
}

// Covers: R59
#[test]
fn el_worker_de_versiones_es_el_binario_nativo_y_solo_alcanza_la_red_por_el_curl_de_path()
-> TestResult {
    let cases = [
        Case {
            name: "notice-due",
            args: &["tools", "notice"],
            env: &[],
            fresh_attempt: false,
            spawns: true,
        },
        Case {
            name: "context-due",
            args: &["tools", "session-context"],
            env: &[],
            fresh_attempt: false,
            spawns: true,
        },
        Case {
            name: "context-reserve",
            args: &["tools", "session-context", "--notice-reserve", "512"],
            env: &[],
            fresh_attempt: false,
            spawns: true,
        },
        Case {
            name: "notice-fresh",
            args: &["tools", "notice"],
            env: &[],
            fresh_attempt: true,
            spawns: false,
        },
        Case {
            name: "notice-opted-out",
            args: &["tools", "notice"],
            env: &[("NAVORI_NO_UPDATE_NOTIFIER", "1")],
            fresh_attempt: false,
            spawns: false,
        },
        Case {
            name: "context-ci",
            args: &["tools", "session-context"],
            env: &[("CI", "1")],
            fresh_attempt: false,
            spawns: false,
        },
    ];
    let mut failures = Vec::new();
    for case in &cases {
        let dir = scratch(case.name)?;
        let state = dir.join("home/.navori/tool-versions");
        if case.fresh_attempt {
            fs::create_dir_all(&state)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis();
            fs::write(
                state.join("attempts.json"),
                format!(r#"{{"engram":{{"at":{now},"token":null}}}}"#),
            )?;
        }
        let out = Command::new(BIN)
            .args(case.args)
            .current_dir(dir.join("repo"))
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", dir.join("bin").display()),
            )
            .env("HOME", dir.join("home"))
            // Any delegation would fail loudly: these calls must stay native.
            .envs(case.env.iter().copied())
            .output()?;
        let record = dir.join("curl-argv");
        // The worker claims its token (rewrites it to null) before it runs curl, so the claim is
        // read once curl has been reached: a valid curl call proves the native worker was launched
        // with the reserved token.
        let argv = if case.spawns {
            let argv = wait_for(&record);
            if argv.is_some() && !worker_exited(&dir.join("worker-pid"))? {
                failures.push(format!("{}: the worker outlived 10 s", case.name));
            }
            argv
        } else {
            std::thread::sleep(Duration::from_millis(300));
            fs::read_to_string(&record).ok()
        };
        let attempts = fs::read_to_string(state.join("attempts.json")).unwrap_or_default();
        let shape_ok = !case.spawns
            || (attempts.starts_with(r#"{"engram":{"at":"#)
                && attempts.ends_with(r#","token":null}}"#));
        let argv_ok = match &argv {
            Some(argv) => case.spawns && argv.lines().last() == Some(ENGRAM_URL),
            None => !case.spawns,
        };
        if !out.status.success() && case.args[1] == "notice"
            || !shape_ok
            || !argv_ok
            || state.join("latest.json").exists()
        {
            failures.push(format!(
                "{}: exit {:?}, attempts {attempts:?}, worker argv {argv:?}, stderr {:?}",
                case.name,
                out.status.code(),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        fs::remove_dir_all(&dir)?;
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

// Divergence: tools-rust-shadow-retired
#[test]
fn the_tools_usage_no_longer_lists_the_retired_rust_shadow() -> TestResult {
    for args in [&["tools"][..], &["tools", "--help"], &["tools", "nope"]] {
        let output = Command::new(BIN)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(args)
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("notice|session-context"),
            "{args:?}: {stdout}"
        );
        assert!(!stdout.contains("rust-shadow"), "{args:?}: {stdout}");
    }
    let unknown = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["tools", "rust-shadow"])
        .output()?;
    assert_eq!(unknown.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("Unknown command"));
    Ok(())
}

/// citty ignores a long flag the command does not declare (and the value it takes), so
/// `tools notice --json x` is the plain `tools notice`, not an unmodeled stop.
#[test]
fn tools_commands_ignore_undeclared_long_flags_like_citty() -> TestResult {
    let dir = scratch("undeclared-flags")?;
    for args in [
        &["tools", "notice", "--json"][..],
        &["tools", "notice", "--json", "x"],
        &["tools", "notice", "--json=x"],
        &["tools", "session-context", "--nope"],
    ] {
        let output = Command::new(BIN)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
            .args(args)
            .output()?;
        assert_ne!(output.status.code(), Some(69), "{args:?}: {output:?}");
    }
    Ok(())
}
