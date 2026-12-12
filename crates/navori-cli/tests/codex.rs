//! `navori codex`, wired: every argv whose command is `codex` (citty's rule: the first token that
//! is not a flag) is answered by the binary itself, never by the TS CLI. The TS CLI is a stub that
//! records a call and exits 42, so a delegation shows as a record file and an exit code of 42.
//!
//! `trust` and `approval` are native; `evaluation`, `profile` and `integration` exit 1 with empty
//! stdout and one stderr line that says "retired"; anything else under the group is citty's usage
//! error. None of them touches stdin, the TS CLI or the disk.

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

mod support;
use support::install_executable;

/// A scratch `HOME`, an empty repo and a TS CLI stub that records any call.
struct World {
    root: PathBuf,
    called: PathBuf,
    ts: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("navori-codex-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("home"))?;
        fs::create_dir_all(root.join("repo"))?;
        let called = root.join("ts-called");
        let ts = root.join("ts.sh");
        install_executable(
            &ts,
            &format!("#!/bin/sh\n: > '{}'\nexit 42\n", called.display()),
            0o755,
        )?;
        Ok(Self { root, called, ts })
    }

    fn run(&self, argv: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .args(argv)
            .current_dir(self.root.join("repo"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("home"))
            .env("CODEX_HOME", self.root.join("home/.codex"))
            .env("NO_COLOR", "1")
            .env("NAVORI_TS_CLI", &self.ts)
            .stdin(Stdio::null())
            .output()?)
    }

    fn delegated(&self) -> bool {
        self.called.exists()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Every argv is answered natively: the TS stub is never called, and nothing is written.
#[test]
fn no_argv_of_the_codex_group_reaches_the_ts() -> TestResult {
    let world = World::new("matrix")?;
    let argvs: &[&[&str]] = &[
        &["codex"],
        &["codex", "--help"],
        &["codex", "-h"],
        &["codex", "nope"],
        &["codex", "nope", "--yes"],
        &["codex", "--yes", "nope"],
        &["--yes", "codex"],
        &["--foo=x", "codex", "trust", "--help"],
        &["-y", "codex", "-y", "trust", "--help"],
        &["codex", "trust", "--help"],
        &["codex", "approval", "--help"],
        &["codex", "approval"],
        &["codex", "approval", "bogus"],
        &["codex", "trust", "--unknown-flag"],
        &["codex", "trust"],
        &["codex", "trust", "--yes"],
        &[
            "codex",
            "trust",
            "--cwd",
            "/nonexistent-navori-dir",
            "--yes",
        ],
        &["codex", "evaluation"],
        &["codex", "evaluation", "capture", "--fixture", "x"],
        &["--yes", "codex", "profile", "hook"],
        &["codex", "--cwd=x", "integration", "--help"],
        &["codex", "integration"],
    ];
    for argv in argvs {
        let output = world.run(argv)?;
        assert!(!world.delegated(), "{argv:?} reached the TS CLI");
        assert_ne!(output.status.code(), Some(42), "{argv:?}");
    }
    Ok(())
}

// Divergence: codex-retired-subcommands
#[test]
fn the_retired_subcommands_exit_1_with_one_line_and_no_stdout() -> TestResult {
    let world = World::new("retired")?;
    for argv in [
        &["codex", "evaluation"][..],
        &["codex", "evaluation", "--help"],
        &["codex", "profile", "hook", "--cwd", "."],
        &["--yes", "codex", "--yes", "integration"],
    ] {
        let output = world.run(argv)?;
        assert_eq!(output.status.code(), Some(1), "{argv:?}");
        assert!(output.stdout.is_empty(), "{argv:?}");
        let stderr = text(&output.stderr);
        assert_eq!(stderr.lines().count(), 1, "{argv:?}: {stderr}");
        assert!(stderr.contains("retired"), "{argv:?}: {stderr}");
        assert!(!world.delegated());
    }
    assert_eq!(fs::read_dir(world.root.join("home"))?.count(), 0);
    Ok(())
}

// Divergence: codex-group-lists-two-commands
#[test]
fn bare_codex_and_an_unknown_subcommand_print_the_group_usage_and_exit_1() -> TestResult {
    let world = World::new("usage")?;
    for argv in [&["codex"][..], &["codex", "nope"]] {
        let output = world.run(argv)?;
        assert_eq!(output.status.code(), Some(1), "{argv:?}");
        let stdout = text(&output.stdout);
        assert!(
            stdout.contains("trust") && stdout.contains("approval"),
            "{stdout}"
        );
        for retired in ["evaluation", "profile", "integration"] {
            assert!(
                !stdout.contains(retired),
                "{retired} still listed: {stdout}"
            );
        }
    }
    let help = world.run(&["codex", "--help"])?;
    assert_eq!(help.status.code(), Some(0));
    assert!(text(&help.stdout).contains("Codex-specific commands"));
    Ok(())
}

#[test]
fn approval_answers_one_pending_json_line_with_exit_0() -> TestResult {
    let world = World::new("approval")?;
    let relay = world.run(&["codex", "approval", "relay", "not-a-uuid"])?;
    assert_eq!(relay.status.code(), Some(0));
    let line = text(&relay.stdout);
    assert_eq!(line.lines().count(), 1, "{line}");
    assert!(line.contains(r#""status":"pending""#), "{line}");
    let request = world.run(&["codex", "approval", "request"])?;
    assert_eq!(request.status.code(), Some(0));
    assert!(text(&request.stdout).contains(r#""permissionDecision":"deny""#));
    assert!(!world.delegated());
    Ok(())
}

#[test]
fn trust_without_a_config_aborts_and_writes_nothing() -> TestResult {
    let world = World::new("trust")?;
    let output = world.run(&["codex", "trust", "--yes"])?;
    assert_eq!(output.status.code(), Some(1));
    assert!(!world.delegated());
    assert!(!world.root.join("home/.codex").exists());
    Ok(())
}

// Divergence: codex-trust-no-cwd-exits-1 — the pin crashes with a stack trace on `--no-cwd`.
#[test]
fn trust_with_no_cwd_exits_1_with_one_line_and_writes_nothing() -> TestResult {
    let world = World::new("no-cwd")?;
    let output = world.run(&["codex", "trust", "--no-cwd", "--yes"])?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        text(&output.stderr).trim(),
        "navori: --cwd needs a directory"
    );
    assert!(output.stdout.is_empty());
    assert!(!world.delegated());
    assert!(!world.root.join("home/.codex").exists());
    Ok(())
}
