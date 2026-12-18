//! Native `sync` (spec 0058 T29, R48; spec 0067 M3): the flags that answer and the ones that ask.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

use navori_cli::sync::parse_args;
use navori_cli::{dispatch, parser};
use navori_core::manifest::Manifest;

type TestResult = Result<(), Box<dyn Error>>;

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

// Covers: R48
#[test]
fn sync_parses_the_flags_that_answer_and_the_ones_that_ask() -> TestResult {
    let manifest = Manifest::embedded()?;
    let selected = |args: &[&str]| dispatch(&manifest, &parser::parse(&argv(args))).map(|(_, e)| e);
    for flag in [
        "--apply",
        "--yes",
        "--dry-run",
        "--json",
        "--accept-new",
        "--keep-mine",
        "--interactive",
    ] {
        assert!(selected(&["sync", flag]).is_some(), "{flag}");
    }
    // A bare sync (or only --cwd) asks natively: the manifest no longer gates it with `requires`.
    assert!(selected(&["sync"]).is_some());
    assert!(selected(&["sync", "--cwd", "x"]).is_some());
    // `--workspace` is native since spec 0078 E2: the manifest entry carries it.
    assert!(selected(&["sync", "--apply", "--workspace", "web"]).is_some());
    let entry = selected(&["sync"]).ok_or("entry")?;
    assert!(entry.requires.is_none());
    let base = Path::new("/repo");
    let parsed = |args: &[&str]| parse_args(&argv(args), entry, base);
    let args = parsed(&["sync", "--yes", "--keep-mine", "--cwd", "sub"]).ok_or("parse")?;
    assert_eq!(args.cwd, PathBuf::from("/repo/sub"));
    assert!(args.flags.yes && args.flags.keep_mine && !args.flags.apply);
    assert!(parsed(&["sync"]).is_some());
    assert!(parsed(&["sync", "--cwd", "x"]).is_some());
    let args = parsed(&["sync", "--interactive"]).ok_or("interactive")?;
    assert!(args.flags.interactive);
    assert_eq!(args.workspace, None);
    let args = parsed(&["sync", "--workspace", "web", "--apply"]).ok_or("workspace")?;
    assert_eq!(args.workspace.as_deref(), Some("web"));
    let args = parsed(&["sync", "--workspace=api"]).ok_or("workspace=")?;
    assert_eq!(args.workspace.as_deref(), Some("api"));
    for args in [
        &["sync", "--accept-new", "--keep-mine"][..],
        &["sync", "--accept-new-files", "--keep-mine"],
        &["sync", "--interactive", "--accept-new"],
        &["sync", "--interactive", "--keep-mine"],
        &["sync", "--interactive", "--accept-new-files"],
        &["sync", "--apply=1"],
        &["sync", "--apply", "--apply"],
        &["sync", "--workspace"],
        // An empty name is falsy in the TS: it syncs the whole monorepo, a run left to the TS.
        &["sync", "--workspace", ""],
        &["sync", "--workspace", "-x"],
        &["sync", "--workspace", "a", "--workspace", "b"],
        &["sync", "-y"],
        &["sync", "extra"],
    ] {
        assert!(parsed(args).is_none(), "{args:?}");
    }
    Ok(())
}

const CMD: &str = "sync";

/// A rendered `claude` repo (with `tgrep`) next to a home whose registry is in step and a decoy
/// TS CLI that records any invocation in `marker`.
struct Fixture {
    repo: PathBuf,
    home: PathBuf,
    backups: PathBuf,
    decoy: PathBuf,
    marker: PathBuf,
}

/// Relative path -> (mode, mtime in ns, content) of everything under a root.
type Tree = BTreeMap<PathBuf, (u32, i64, Vec<u8>)>;

fn snapshot(root: &Path) -> Result<Tree, Box<dyn Error>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            let content = if meta.is_file() {
                fs::read(&path)?
            } else {
                Vec::new()
            };
            if meta.is_dir() {
                stack.push(path.clone());
            }
            out.insert(
                path.strip_prefix(root)?.to_path_buf(),
                (
                    meta.mode(),
                    meta.mtime_nsec() + meta.mtime() * 1_000_000_000,
                    content,
                ),
            );
        }
    }
    Ok(out)
}

impl Fixture {
    fn rendered(name: &str) -> Result<Self, Box<dyn Error>> {
        Self::with_config(
            name,
            r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#,
            &[],
        )
    }

    /// A repo with `config` and the directories `dirs`, rendered natively by `render --apply`.
    fn with_config(name: &str, config: &str, dirs: &[&str]) -> Result<Self, Box<dyn Error>> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{CMD}-{name}-{}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        let fixture = Self {
            repo: dir.join("repo"),
            home: dir.join("home"),
            backups: dir.join("backups"),
            decoy: dir.join("decoy.sh"),
            marker: dir.join("marker"),
        };
        for path in [
            &fixture.repo,
            &fixture.home.join(".navori"),
            &fixture.backups,
        ] {
            fs::create_dir_all(path)?;
        }
        fs::write(
            &fixture.decoy,
            "#!/bin/sh\necho hit > \"$MARKER\"\nexit 97\n",
        )?;
        fs::set_permissions(
            &fixture.decoy,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
        for dir in dirs {
            fs::create_dir_all(fixture.repo.join(dir))?;
        }
        fs::write(fixture.repo.join("navori.config.json"), config)?;
        let canonical = fs::canonicalize(&fixture.repo)?;
        fs::write(
            fixture.home.join(".navori/registry.json"),
            format!(r#"{{"repos":[{{"path":{canonical:?},"name":"demo"}}]}}"#),
        )?;
        let out = fixture.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
        assert_eq!(out.status.code(), Some(0), "setup render failed");
        assert!(!fixture.marker.exists(), "setup handed the run to the TS");
        Ok(fixture)
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> std::io::Result<std::process::Output> {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", &self.backups)
            .env("MARKER", &self.marker)
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
    }

    /// Wraps the first rendered Claude hook in a conflict triple; returns its relative path.
    fn conflict(&self) -> Result<String, Box<dyn Error>> {
        let hook = fs::read_dir(self.repo.join(".claude/hooks"))?
            .filter_map(Result::ok)
            .find(|entry| entry.path().is_file())
            .ok_or("no rendered hook")?
            .file_name();
        let rel = format!(".claude/hooks/{}", hook.to_string_lossy());
        let path = self.repo.join(&rel);
        let body = fs::read_to_string(&path)?;
        fs::write(
            path,
            format!("<<<<<<< HEAD\n{body}\n=======\ntheirs\n>>>>>>> branch\n"),
        )?;
        Ok(rel)
    }

    fn state(&self) -> Result<[Tree; 3], Box<dyn Error>> {
        Ok([
            snapshot(&self.repo)?,
            snapshot(&self.home)?,
            snapshot(&self.backups)?,
        ])
    }

    /// Asserts the refusal of #1660: exit 1, nothing written (config included), no TS.
    fn assert_refused(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Result<String, Box<dyn Error>> {
        let before = self.state()?;
        let out = self.run(args, env)?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        assert_eq!(before, self.state()?, "{args:?} wrote something");
        assert!(!self.marker.exists(), "{args:?} handed the run to the TS");
        Ok(stdout)
    }
}

/// A conflict in a rendered hook is refused by every sync mode, a colored (TTY-like) run
/// included, before any write and without the TS; the JSON names the file.
// Covers: #1660
#[test]
fn conflict_markers_refuse_sync_before_any_write() -> TestResult {
    let fixture = Fixture::rendered("conflict")?;
    let rel = fixture.conflict()?;
    let stdout = fixture.assert_refused(&["sync", "--json", "--dry-run"], &[])?;
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.contains(r#""command":"sync""#), "{stdout}");
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(
        stdout.contains(r#""reason":"conflict-markers""#),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(r#""files":[{{"path":"{rel}","line":1}}]"#)),
        "{stdout}"
    );
    for args in [
        &["sync", "--apply"][..],
        &["sync", "--yes"],
        &["sync", "--dry-run"],
    ] {
        let stdout = fixture.assert_refused(args, &[("NO_COLOR", "1")])?;
        assert!(stdout.contains(&format!("{rel}:1")), "{args:?}: {stdout}");
    }
    // A terminal or FORCE_COLOR used to delegate to the TS: now it is refused first.
    fixture.assert_refused(&["sync", "--apply"], &[("FORCE_COLOR", "1")])?;
    Ok(())
}

/// A clean rendered repo keeps its behavior: sync is native and exits 0.
#[test]
fn conflict_markers_absent_leaves_sync_unchanged() -> TestResult {
    let fixture = Fixture::rendered("clean")?;
    for args in [&["sync", "--dry-run"][..], &["sync", "--json", "--dry-run"]] {
        let out = fixture.run(args, &[("NO_COLOR", "1")])?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
    }
    assert!(!fixture.marker.exists());
    Ok(())
}

/// Presentation does not decide the route: `FORCE_COLOR` and a non-empty `CI` (stdout a pipe) used
/// to hand `sync` to the TS. Now the decoy never runs, the exit is 0 and the report and the tree
/// are those of the plain pipe (#1965).
#[test]
fn force_color_and_ci_do_not_delegate_sync() -> TestResult {
    let contents = |repo: &Path| -> Result<BTreeMap<PathBuf, Vec<u8>>, Box<dyn Error>> {
        Ok(snapshot(repo)?
            .into_iter()
            .map(|(path, (_, _, content))| (path, content))
            .collect())
    };
    let report = |out: &std::process::Output, repo: &Path| -> Result<String, Box<dyn Error>> {
        Ok(String::from_utf8_lossy(&out.stdout)
            .replace(&*fs::canonicalize(repo)?.to_string_lossy(), "<repo>"))
    };
    let plain = Fixture::rendered("presentation-plain")?;
    let plain_out = plain.run(&["sync", "--apply"], &[("NO_COLOR", "1")])?;
    assert_eq!(plain_out.status.code(), Some(0));
    let expected = report(&plain_out, &plain.repo)?;
    for (label, env) in [
        ("FORCE_COLOR", ("FORCE_COLOR", "1")),
        ("CI", ("CI", "true")),
    ] {
        let fixture = Fixture::rendered(&format!("presentation-{label}"))?;
        let out = fixture.run(&["sync", "--apply"], &[env])?;
        assert_eq!(out.status.code(), Some(0), "{label}");
        assert!(!fixture.marker.exists(), "{label} handed the run to the TS");
        assert_eq!(
            report(&out, &fixture.repo)?,
            expected,
            "{label}: report changed"
        );
        assert!(!out.stdout.contains(&0x1b), "{label}: a pipe stays plain");
        assert_eq!(
            contents(&fixture.repo)?,
            contents(&plain.repo)?,
            "{label}: tree changed"
        );
    }
    Ok(())
}

/// A `claude` monorepo of the workspaces `api` and `web` under `workspaceHarness: harness`.
fn monorepo_config(harness: &str) -> String {
    format!(
        r#"{{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{{"tgrep":{{"enabled":true}}}},"monorepo":{{"enabled":true,"tool":"npm","workspaces":[{{"name":"api","path":"apps/api"}},{{"name":"web","path":"apps/web"}}],"workspaceHarness":"{harness}"}}}}"#
    )
}

const WEB_HOOK: &str = "apps/web/.claude/hooks/subagent-stop-handoff.sh";
const ROOT_HOOK: &str = ".claude/hooks/subagent-stop-handoff.sh";

/// A monorepo syncs natively, workspaces included: the decoy TS never runs, a file deleted in a
/// workspace comes back, and `--workspace` reaches that one workspace alone.
// Covers: spec 0078 R2
#[test]
fn a_monorepo_and_its_workspace_flag_sync_without_the_ts() -> TestResult {
    let fixture = Fixture::with_config(
        "monorepo",
        &monorepo_config("full"),
        &["apps/api", "apps/web"],
    )?;
    fs::remove_file(fixture.repo.join(WEB_HOOK))?;
    let out = fixture.run(&["sync", "--apply"], &[("NO_COLOR", "1")])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("[workspace:web]"), "{stdout}");
    assert!(fixture.repo.join(WEB_HOOK).is_file());
    fs::remove_file(fixture.repo.join(WEB_HOOK))?;
    fs::remove_file(fixture.repo.join(ROOT_HOOK))?;
    let out = fixture.run(
        &["sync", "--workspace", "web", "--apply"],
        &[("NO_COLOR", "1")],
    )?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        fixture.repo.join(WEB_HOOK).is_file(),
        "the named workspace was not synced"
    );
    assert!(
        !fixture.repo.join(ROOT_HOOK).exists(),
        "--workspace rendered the root"
    );
    assert!(
        !fixture.marker.exists(),
        "a monorepo handed the run to the TS"
    );
    Ok(())
}

/// `--workspace` that names nothing declared is the TS's error, natively, writing nothing.
// Covers: spec 0078 R2
#[test]
fn an_unknown_workspace_is_the_error_of_the_ts_and_writes_nothing() -> TestResult {
    let fixture = Fixture::with_config(
        "unknown",
        &monorepo_config("minimal"),
        &["apps/api", "apps/web"],
    )?;
    let before = fixture.state()?;
    let out = fixture.run(&["sync", "--workspace", "nada", "--json"], &[])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "{\"command\":\"sync\",\"ok\":false,\"reason\":\"workspace-not-found\",\"detail\":\"Workspace 'nada' not found. Known: api, web\"}\n"
    );
    let out = fixture.run(&["sync", "--workspace", "nada"], &[("NO_COLOR", "1")])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout)?.contains("Workspace 'nada' not found"));
    let plain = Fixture::rendered("no-monorepo")?;
    let out = plain.run(&["sync", "--workspace", "api", "--json"], &[])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout)?.contains(r#""reason":"workspace-requires-monorepo""#));
    assert_eq!(before, fixture.state()?, "an error wrote something");
    assert!(!fixture.marker.exists() && !plain.marker.exists());
    Ok(())
}

/// A bare `sync` that would ask, over several targets or one, asks natively: without a terminal it
/// is the R4 refusal (exit 1, nothing written), never a delegation to the TS.
// Covers: spec 0078 R2
#[test]
fn a_bare_monorepo_sync_that_would_ask_is_the_r4_refusal_over_every_target() -> TestResult {
    let fixture = Fixture::with_config("ask", &monorepo_config("full"), &["apps/api", "apps/web"])?;
    fs::remove_file(fixture.repo.join(WEB_HOOK))?;
    let before = fixture.state()?;
    for args in [vec!["sync"], vec!["sync", "--workspace", "web"]] {
        let out = fixture.run(&args, &[("NO_COLOR", "1")])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        assert!(
            stdout.contains("There is no interactive terminal"),
            "{stdout}"
        );
        assert!(
            !fixture.marker.exists(),
            "{args:?} handed the run to the TS"
        );
        assert_eq!(before, fixture.state()?, "{args:?}: asking wrote something");
    }
    Ok(())
}

/// A managed directory that is a link to outside the repo is refused by `sync --apply`: nothing
/// outside is touched, the link stays, and the run does not report success.
#[test]
fn sync_apply_containment_refuses_a_managed_dir_linked_outside() -> TestResult {
    let fixture = Fixture::rendered("contain-linked")?;
    let outside = fixture
        .repo
        .parent()
        .ok_or("no parent")?
        .join("outside-hooks");
    fs::rename(fixture.repo.join(".claude/hooks"), &outside)?;
    std::os::unix::fs::symlink(&outside, fixture.repo.join(".claude/hooks"))?;
    let hook = fs::read_dir(&outside)?
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_file())
        .ok_or("no rendered hook")?
        .path();
    // Missing outside: a sync that wrote through the link would recreate it there.
    fs::remove_file(&hook)?;
    let before = snapshot(&outside)?;
    let out = fixture.run(&["sync", "--apply"], &[("NO_COLOR", "1")])?;
    assert_ne!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(before, snapshot(&outside)?, "nothing was written outside");
    assert!(
        fs::symlink_metadata(fixture.repo.join(".claude/hooks"))?.is_symlink(),
        "the link stays"
    );
    assert!(!fixture.marker.exists());
    Ok(())
}

/// A dangling link at a destination is refused by `sync --apply`, and nothing appears behind it.
#[test]
fn sync_apply_containment_refuses_a_dangling_leaf_link() -> TestResult {
    let fixture = Fixture::rendered("contain-dangling")?;
    let hook = fs::read_dir(fixture.repo.join(".claude/hooks"))?
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_file())
        .ok_or("no rendered hook")?
        .path();
    let missing = fixture
        .repo
        .parent()
        .ok_or("no parent")?
        .join("missing-target");
    fs::remove_file(&hook)?;
    std::os::unix::fs::symlink(&missing, &hook)?;
    let out = fixture.run(&["sync", "--apply"], &[("NO_COLOR", "1")])?;
    assert_ne!(out.status.code(), Some(0), "{out:?}");
    assert!(fs::symlink_metadata(&hook)?.is_symlink(), "the link stays");
    assert!(!missing.exists(), "nothing was created behind it");
    Ok(())
}
