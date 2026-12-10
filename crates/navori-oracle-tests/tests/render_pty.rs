//! `render --apply` and `status` under a pseudo terminal (#1960): a terminal no longer sends them
//! to the frozen TS. `NAVORI_TS_CLI` points nowhere, so a delegation would end in 69 (or 70);
//! native, `render --apply` leaves the same tree a pipe (`--apply --json`) leaves on a fresh copy.
//!
//! `navori-rust` is `$NAVORI_RUST_BIN` or `target/debug/navori-rust` (`cargo build -p navori-cli`).
#![allow(clippy::expect_used, reason = "test assertions")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

/// An admitted config (the `merge.rs` one) with `autonomy` and the engines `claude` and `pi`:
/// both put into the tree what the pinned TS does not know how to write.
const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude","pi"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

fn rust_bin() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// A repo with the config, its own `HOME` and its own backup root.
struct Copy {
    root: PathBuf,
}

impl Copy {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("navori-render-pty-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["repo", "home/.navori", "backups"] {
            fs::create_dir_all(root.join(dir)).expect("mkdir");
        }
        fs::write(root.join("repo/navori.config.json"), CONFIG).expect("config");
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.join("repo"))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git init");
        assert!(git.success());
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// Clean environment: no `CI`, no `FORCE_COLOR`, this copy's `HOME`, and no TS to delegate to.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(rust_bin());
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("NAVORI_TS_CLI", "/nonexistent")
            .env("TERM", "xterm")
            .env("COLUMNS", "80");
        command
    }

    /// Runs `args` under a PTY; its output and exit code.
    fn pty(&self, args: &[&str]) -> (String, i32) {
        let mut shell = Command::new("sh");
        shell.args(["-c", "stty cols 80 rows 24; exec \"$0\" \"$@\""]);
        shell.arg(rust_bin()).args(args);
        let env = self.command(args);
        shell.current_dir(self.repo()).env_clear();
        for (key, value) in env.get_envs() {
            if let Some(value) = value {
                shell.env(key, value);
            }
        }
        let mut session = Session::spawn(shell).expect("spawn under a pty");
        session.set_expect_timeout(Some(Duration::from_secs(30)));
        let seen = session.expect(Eof).expect("the process ends");
        let seen = String::from_utf8_lossy(seen.as_bytes()).into_owned();
        let status = session.get_process().wait().expect("wait");
        let shown = format!("{status:?}");
        let exited = Regex::new(r"^Exited\(Pid\(\d+\), (\d+)\)$").expect("regex");
        let code = exited
            .captures(&shown)
            .unwrap_or_else(|| panic!("no normal exit: {shown}; saw:\n{seen}"))[1]
            .parse()
            .expect("exit code");
        (seen, code)
    }

    /// Every file under the repo (`.git` aside) with its content.
    fn tree(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![self.repo()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).expect("read_dir") {
                let path = entry.expect("entry").path();
                if path.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let rel = path.strip_prefix(self.repo()).expect("prefix").to_owned();
                    out.insert(rel, fs::read(&path).expect("read"));
                }
            }
        }
        out
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A terminal run does not delegate (the TS is `/nonexistent`) and writes what a pipe writes.
#[test]
fn tty_render_apply_matches_the_json_apply() {
    let tty = Copy::new("tty");
    let pipe = Copy::new("pipe");

    let out = pipe
        .command(&["render", "--apply", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "the pipe run: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let (seen, code) = tty.pty(&["render", "--apply"]);
    assert_eq!(code, 0, "a terminal must not delegate; saw:\n{seen}");
    assert!(seen.contains("navori render"), "{seen}");
    assert!(tty.repo().join(".pi/extensions/navori.ts").exists());
    assert!(tty.tree() == pipe.tree(), "the trees differ");
}

/// `status` under a terminal answers natively: exit 0 or 2 (the verdict), never a delegation.
#[test]
fn tty_status_does_not_delegate() {
    let copy = Copy::new("status");
    let (seen, code) = copy.pty(&["status"]);
    assert!(matches!(code, 0 | 2), "exit {code}; saw:\n{seen}");
    assert!(seen.contains("navori status"), "{seen}");
}

/// Drops SGR escapes and the terminal's carriage returns, so a coloured PTY report compares with
/// a pipe one.
fn plain_text(text: &str) -> String {
    let sgr = Regex::new("\x1b\\[[0-9;]*m").expect("regex");
    sgr.replace_all(text, "").replace("\r\n", "\n")
}

/// `doctor` under a terminal answers natively (the TS is `/nonexistent`: a delegation would end
/// in 69 or 70) and prints what a pipe prints, modulo colour (#1966).
#[test]
fn tty_doctor_does_not_delegate_and_matches_the_pipe() {
    let tty = Copy::new("doctor-t");
    let pipe = Copy::new("doctor-p");
    for copy in [&tty, &pipe] {
        let out = copy
            .command(&["render", "--apply", "--json"])
            .stdin(Stdio::null())
            .output()
            .expect("run");
        assert_eq!(out.status.code(), Some(0), "setup render");
    }
    let piped = pipe
        .command(&["doctor"])
        .stdin(Stdio::null())
        .output()
        .expect("run");
    let piped_text = String::from_utf8_lossy(&piped.stdout).into_owned();
    assert!(piped_text.contains("navori doctor"), "{piped_text}");
    let (seen, code) = tty.pty(&["doctor"]);
    assert_eq!(
        Some(code),
        piped.status.code(),
        "a terminal must not delegate; saw:\n{seen}"
    );
    assert!(
        seen.contains("\x1b["),
        "a terminal gets coloured glyphs: {seen:?}"
    );
    // The copies differ only in one letter of their root (same length, so the same wrapping).
    assert_eq!(
        plain_text(&seen).replace("doctor-t", "doctor-x"),
        piped_text.replace("doctor-p", "doctor-x")
    );
}
