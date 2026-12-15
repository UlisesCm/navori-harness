//! The hooks' `navori_tree_fingerprint` (`hooks/_partials/bash-outcome.sh`) against
//! [`fingerprint_tree`] (#1794): `bash-outcome-watch` records evidence with the shell function,
//! and `plan update` validates it with this one, so both must name the same tree.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use navori_core::plan::evidence::{
    Fingerprint, FingerprintOptions, Git, fingerprint_tree, process_env,
};
use navori_core::process::RealRunner;

type TestResult = Result<(), Box<dyn Error>>;

/// The shipped partial that defines `navori_tree_fingerprint`.
fn partial() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/core/core-assets/hooks/_partials/bash-outcome.sh")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "navori-rust-fp-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(fs::canonicalize(path)?))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs git in `dir`, failing the test on a non-zero exit.
fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

fn init(dir: &Path) -> TestResult {
    git(dir, &["init", "-q", "-b", "master"])
}

fn commit(dir: &Path, message: &str) -> TestResult {
    git(
        dir,
        &[
            "-c",
            "user.email=a@b.c",
            "-c",
            "user.name=n",
            "commit",
            "-qm",
            message,
        ],
    )
}

/// `navori_tree_fingerprint <dir>` under `shell -u`, with `env` on top of this process's.
fn shell_fingerprint(shell: &str, dir: &Path, env: &[(&str, &Path)]) -> std::io::Result<Output> {
    let mut command = Command::new(shell);
    command
        .args([
            "-uc",
            r#"source "$1"; navori_tree_fingerprint "$2""#,
            "fixture",
        ])
        .arg(partial())
        .arg(dir);
    for (key, value) in env {
        command.env(key, value);
    }
    command.output()
}

/// The tree [`fingerprint_tree`] computes for `dir`, with the current exclude set.
fn rust_fingerprint(dir: &Path) -> Result<String, Box<dyn Error>> {
    let env = process_env();
    let git = Git {
        runner: &RealRunner,
        env: &env,
        deadline: None,
    };
    match fingerprint_tree(&git, dir, FingerprintOptions::default()) {
        Fingerprint::Ok(tree) => Ok(tree),
        other => Err(format!("fingerprint_tree failed: {other:?}").into()),
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Every bash on this machine the hooks could run under.
fn shells() -> Vec<&'static str> {
    let mut shells = vec!["bash"];
    if Path::new("/bin/bash").exists() {
        shells.push("/bin/bash");
    }
    shells
}

fn assert_parity(shell: &str, dir: &Path, label: &str) -> TestResult {
    let expected = rust_fingerprint(dir)?;
    let out = shell_fingerprint(shell, dir, &[])?;
    assert!(
        out.status.success(),
        "{label} ({shell}): {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout(&out), expected, "{label} ({shell})");
    Ok(())
}

fn write(path: &Path, body: &str) -> TestResult {
    fs::write(path, body)?;
    Ok(())
}

// Covers: #1794
#[test]
fn shell_fingerprint_agrees_with_rust_on_every_file_kind() -> TestResult {
    for shell in shells() {
        let tmp = TempDir::new("kinds")?;
        let dir = &tmp.0;
        init(dir)?;
        assert_parity(shell, dir, "clean empty repo")?;

        write(&dir.join("tracked.txt"), "one\n")?;
        write(&dir.join("gone.txt"), "bye\n")?;
        write(&dir.join("run.sh"), "#!/bin/sh\n")?;
        fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755))?;
        symlink("tracked.txt", dir.join("link"))?;
        symlink("target with\\backslash", dir.join("dangling"))?;
        git(dir, &["add", "."])?;
        commit(dir, "base")?;
        assert_parity(shell, dir, "clean")?;

        write(&dir.join("tracked.txt"), "two\n")?;
        assert_parity(shell, dir, "dirty")?;
        fs::remove_file(dir.join("gone.txt"))?;
        assert_parity(shell, dir, "deleted")?;
        write(&dir.join("untracked.txt"), "new\n")?;
        assert_parity(shell, dir, "untracked")?;

        for name in [
            "with space.txt",
            " lead and trail ",
            "tab\tname.txt",
            "ünï-çødé.txt",
            "-dash",
            "(paren)",
            "!bang",
        ] {
            write(&dir.join(name), &format!("content of {name}\n"))?;
        }
        assert_parity(shell, dir, "odd names")?;

        // gitlink: a nested repo registered as a submodule entry.
        let sub = dir.join("sub");
        fs::create_dir(&sub)?;
        init(&sub)?;
        write(&sub.join("f"), "f")?;
        git(&sub, &["add", "."])?;
        commit(&sub, "s")?;
        git(dir, &["add", "sub"])?;
        assert_parity(shell, dir, "gitlink")?;

        symlink("-leading", dir.join("-link"))?;
        assert_parity(shell, dir, "symlink with leading dash")?;

        // Known, documented divergence (bash-outcome.sh header): `[ -x ]` vs `mode & 0o111` differ
        // for a file executable by group/other but not by its owner. It fails safe: plan update
        // asks again.
        write(&dir.join("group-only.sh"), "x\n")?;
        fs::set_permissions(dir.join("group-only.sh"), fs::Permissions::from_mode(0o610))?;
        let rust = rust_fingerprint(dir)?;
        assert_ne!(
            stdout(&shell_fingerprint(shell, dir, &[])?),
            rust,
            "group-only ({shell})"
        );
    }
    Ok(())
}

// Covers: R7, R8, R9
#[test]
fn bound_shell_fingerprint_agrees_with_rust_and_skips_only_the_lifecycle_files() -> TestResult {
    for shell in shells() {
        let tmp = TempDir::new("bound")?;
        let dir = &tmp.0;
        init(dir)?;
        let stage_path = "specs/_master/01-proof";
        let stage = dir.join(stage_path);
        fs::create_dir_all(&stage)?;
        write(&stage.join("state.json"), "lifecycle")?;
        write(&stage.join("STATUS.md"), "view")?;

        let bound = |dir: &Path| -> Result<(String, String), Box<dyn Error>> {
            let mut command = Command::new(shell);
            let out = command
                .args([
                    "-uc",
                    r#"source "$1"; navori_tree_fingerprint "$2" "$3""#,
                    "fixture",
                ])
                .arg(partial())
                .arg(dir)
                .arg(stage_path)
                .output()?;
            assert!(
                out.status.success(),
                "{shell}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let env = process_env();
            let git = Git {
                runner: &RealRunner,
                env: &env,
                deadline: None,
            };
            let options = FingerprintOptions {
                stage_path: Some(stage_path),
                legacy: false,
            };
            let Fingerprint::Ok(rust) = fingerprint_tree(&git, dir, options) else {
                return Err("bound fingerprint_tree failed".into());
            };
            Ok((stdout(&out), rust))
        };

        let (shell_tree, rust_tree) = bound(dir)?;
        assert_eq!(shell_tree, rust_tree, "{shell}: bound");
        write(&stage.join("state.json"), "accepted")?;
        write(&stage.join("STATUS.md"), "derived acceptance")?;
        assert_eq!(
            bound(dir)?,
            (shell_tree.clone(), rust_tree.clone()),
            "{shell}: lifecycle"
        );
        write(&stage.join("parts.json"), "changed source")?;
        let (changed_shell, changed_rust) = bound(dir)?;
        assert_eq!(changed_shell, changed_rust, "{shell}: source changed");
        assert_ne!(
            changed_shell, shell_tree,
            "{shell}: a source change moves the tree"
        );
    }
    Ok(())
}

// Covers: #1794
#[test]
fn shell_fingerprint_tolerates_inherited_git_env_and_keeps_the_index() -> TestResult {
    for shell in shells() {
        let tmp = TempDir::new("env")?;
        let dir = &tmp.0;
        init(dir)?;
        write(&dir.join("a.txt"), "a\n")?;
        git(dir, &["add", "a.txt"])?;
        write(&dir.join("b.txt"), "b\n")?;
        let index = dir.join(".git/index");
        let before = (fs::read(&index)?, fs::metadata(&index)?.modified()?);

        let plain = shell_fingerprint(shell, dir, &[])?;
        assert!(
            plain.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&plain.stderr)
        );
        assert_eq!(stdout(&plain), rust_fingerprint(dir)?, "{shell}");

        // A foreign/bogus index, and an explicit GIT_DIR, must give the same tree or fail closed.
        let bogus = dir.join("does-not-exist");
        let git_dir = dir.join(".git");
        for env in [
            [("GIT_INDEX_FILE", bogus.as_path())],
            [("GIT_DIR", git_dir.as_path())],
        ] {
            let out = shell_fingerprint(shell, dir, &env)?;
            let code = out.status.code();
            assert!(
                matches!(code, Some(0 | 1)),
                "{shell} {env:?}: exit {code:?}"
            );
            if code == Some(0) {
                assert_eq!(stdout(&out), stdout(&plain), "{shell} {env:?}");
            }
        }
        assert!(
            (fs::read(&index)?, fs::metadata(&index)?.modified()?) == before,
            "{shell}: the real index changed"
        );
    }
    Ok(())
}

/// Names in the git dir that belong to a scratch index.
fn scratch_leftovers(dir: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    Ok(fs::read_dir(dir.join(".git"))?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("navori-fp-index"))
        .collect())
}

// Covers: #1963
#[test]
fn shell_fingerprint_leaves_no_scratch_index_on_success_or_failure() -> TestResult {
    for shell in shells() {
        let tmp = TempDir::new("leftover")?;
        let dir = &tmp.0;
        init(dir)?;
        write(&dir.join("a.txt"), "a\n")?;

        let ok = shell_fingerprint(shell, dir, &[])?;
        assert!(ok.status.success(), "{shell}");
        let left = scratch_leftovers(dir)?;
        assert!(left.is_empty(), "{shell}: left after success: {left:?}");

        // A path with a newline makes the function fail closed after the work dir exists.
        write(&dir.join("bad\nname"), "x\n")?;
        let bad = shell_fingerprint(shell, dir, &[])?;
        assert_eq!(bad.status.code(), Some(1), "{shell}");
        let left = scratch_leftovers(dir)?;
        assert!(left.is_empty(), "{shell}: left after failure: {left:?}");
    }
    Ok(())
}

// Covers: #1963
#[test]
fn shell_fingerprint_ignores_a_foreign_scratch_index_and_lock() -> TestResult {
    for shell in shells() {
        let tmp = TempDir::new("foreign")?;
        let dir = &tmp.0;
        init(dir)?;
        write(&dir.join("a.txt"), "a\n")?;
        let expected = rust_fingerprint(dir)?;

        // Another process's leftovers under the old shared name must neither fail nor leak in.
        let git_dir = dir.join(".git");
        write(
            &git_dir.join("navori-fp-index.lock"),
            "held by someone else",
        )?;
        write(&git_dir.join("navori-fp-index"), "foreign, not an index")?;
        let out = shell_fingerprint(shell, dir, &[])?;
        assert!(
            out.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(stdout(&out), expected, "{shell}");
        assert_eq!(
            fs::read_to_string(git_dir.join("navori-fp-index.lock"))?,
            "held by someone else",
            "{shell}: foreign lock touched"
        );
        assert_eq!(
            fs::read_to_string(git_dir.join("navori-fp-index"))?,
            "foreign, not an index",
            "{shell}: foreign index touched"
        );
    }
    Ok(())
}
