//! `doctor` and `status` print user-derived text that clack can measure (accented letters, `ñ`)
//! and keep stopping (exit 69, nothing written) for text it cannot (emoji, CJK).

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

/// `git <args>` in `dir`, which must succeed.
fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(())
}

/// A scratch git repo (one commit) named `dir_name` whose config carries `version` (`name` is kebab-case ASCII by schema).
fn repo(tag: &str, dir_name: &str, version: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("nonascii-{}-{tag}", std::process::id()))
        .join(dir_name);
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("navori.config.json"),
        format!(
            "{{\"name\":\"proyecto\",\"version\":\"{version}\",\"preset\":\"custom\",\"engines\":[\"claude\"],\"language\":\"en\",\"gitignoreHarness\":\"off\"}}\n"
        ),
    )?;
    git(&dir, &["init", "-q", "."])?;
    git(&dir, &["add", "-A"])?;
    git(&dir, &["commit", "-q", "-m", "x"])?;
    Ok(dir)
}

/// Every file under `root`, relative path to bytes.
fn snapshot(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, Box<dyn Error>> {
    fn walk(
        dir: &Path,
        root: &Path,
        out: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Box<dyn Error>> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, out)?;
            } else {
                out.insert(
                    path.strip_prefix(root)?.display().to_string(),
                    fs::read(&path)?,
                );
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

fn run(dir: &Path, command: &str) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(BIN)
        .arg(command)
        .current_dir(dir)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("TERM")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?)
}

/// Display columns of the characters the fixtures use: every one is a single column.
fn columns(line: &str) -> usize {
    line.chars().count()
}

/// Every note box line (`│…│`, titles and bottom borders included) ends in the same column.
fn assert_boxes_aligned(stdout: &str) {
    let mut width: Option<usize> = None;
    for line in stdout.lines() {
        if line.starts_with('│') && line.ends_with('│') {
            let w = columns(line);
            assert_eq!(*width.get_or_insert(w), w, "misaligned row {line:?}");
        } else {
            width = None;
        }
    }
}

fn assert_prints_non_ascii(command: &str) -> TestResult {
    let dir = repo(command, "Año-café", "1.0.0-ñandú")?;
    let out = run(&dir, command)?;
    let stdout = String::from_utf8(out.stdout)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(69), "{command}: {stderr}");
    assert!(stdout.contains("Año-café"), "{command}: {stdout}");
    assert!(stdout.contains("1.0.0-ñandú"), "{command}: {stdout}");
    assert_boxes_aligned(&stdout);
    Ok(())
}

#[test]
fn doctor_prints_accented_path_and_name() -> TestResult {
    assert_prints_non_ascii("doctor")
}

#[test]
fn status_prints_accented_path_and_name() -> TestResult {
    assert_prints_non_ascii("status")
}

fn assert_stops(command: &str, dir_name: &str, version: &str) -> TestResult {
    let dir = repo(command, dir_name, version)?;
    let before = snapshot(&dir)?;
    let out = run(&dir, command)?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(69), "{command}: {stderr}");
    assert!(out.stdout.is_empty(), "{command}: {:?}", out.stdout);
    assert_eq!(snapshot(&dir)?, before, "{command}: the tree changed");
    Ok(())
}

/// The same fixture with plain ASCII text does not stop, so the stops below are about the text.
#[test]
fn plain_text_does_not_stop() -> TestResult {
    let dir = repo("control", "plain-control", "1.0.0")?;
    for command in ["doctor", "status"] {
        let out = run(&dir, command)?;
        assert_ne!(out.status.code(), Some(69), "{command}: {out:?}");
    }
    Ok(())
}

#[test]
fn unmeasurable_text_still_stops() -> TestResult {
    for command in ["doctor", "status"] {
        assert_stops(command, "plain", "1.0.0-\u{1f680}")?;
        assert_stops(command, "plain-cjk", "1.0.0-\u{4e2d}\u{6587}")?;
        assert_stops(command, "emoji-\u{1f680}", "1.0.0")?;
    }
    Ok(())
}
