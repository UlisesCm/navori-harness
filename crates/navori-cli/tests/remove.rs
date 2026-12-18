//! Native `remove` (spec 0058 T30, R48; spec 0067 M2): native with or without `--yes`; without
//! it the run asks natively.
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

use navori_cli::remove::parse_args;
use navori_cli::{dispatch, parser};
use navori_core::manifest::Manifest;

type TestResult = Result<(), Box<dyn Error>>;

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

// Covers: R48
#[test]
fn remove_is_native_with_or_without_yes() -> TestResult {
    let manifest = Manifest::embedded()?;
    let selected = |args: &[&str]| dispatch(&manifest, &parser::parse(&argv(args))).map(|(_, e)| e);
    assert!(selected(&["remove", "tgrep"]).is_some());
    assert!(selected(&["remove", "tgrep", "--cwd", "x"]).is_some());
    let entry = selected(&["remove", "tgrep", "--yes"]).ok_or("entry")?;
    let base = Path::new("/repo");
    let parsed = |args: &[&str]| parse_args(&argv(args), entry, base);
    let args = parsed(&["remove", "--yes", "tgrep", "--cwd", "sub"]).ok_or("parse")?;
    assert_eq!(args.plugin, "tgrep");
    assert_eq!(args.cwd, PathBuf::from("/repo/sub"));
    assert!(args.yes);
    let asking = parsed(&["remove", "tgrep"]).ok_or("parse without --yes")?;
    assert!(!asking.yes);
    for args in [
        &["remove"][..],
        &["remove", "a", "b"],
        &["remove", "--yes"],
        &["remove", "a", "b", "--yes"],
        &["remove", "tgrep", "--yes=1"],
        &["remove", "tgrep", "--yes", "--yes"],
        &["remove", "tgrep", "-y"],
        &["remove", "--", "tgrep", "--yes"],
    ] {
        assert!(parsed(args).is_none(), "{args:?}");
    }
    Ok(())
}

const CMD: &str = "remove";

const PLAIN_CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;

/// A two-workspace monorepo with `tgrep` enabled; `{HARNESS}` is the `workspaceHarness`.
const MONOREPO_CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}},"monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"web","path":"apps/web"},{"name":"api","path":"apps/api"}],"workspaceHarness":"{HARNESS}"}}"#;

const WORKSPACES: [&str; 2] = ["apps/web", "apps/api"];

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
        Self::rendered_with(name, PLAIN_CONFIG, &[])
    }

    /// [`Self::rendered`] over `config` and the workspace `dirs` it declares.
    fn rendered_with(name: &str, config: &str, dirs: &[&str]) -> Result<Self, Box<dyn Error>> {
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
        for rel in dirs {
            fs::create_dir_all(fixture.repo.join(rel))?;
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

/// A conflict in a rendered hook is refused before the config or anything else is written,
/// with or without a terminal, and without the TS.
// Covers: #1660
#[test]
fn conflict_markers_refuse_remove_before_any_write() -> TestResult {
    let fixture = Fixture::rendered("conflict")?;
    let rel = fixture.conflict()?;
    for env in [&[("NO_COLOR", "1")][..], &[("FORCE_COLOR", "1")]] {
        let stdout = fixture.assert_refused(&["remove", "tgrep", "--yes"], env)?;
        assert!(stdout.contains(&format!("{rel}:1")), "{stdout}");
    }
    let config = fs::read_to_string(fixture.repo.join("navori.config.json"))?;
    assert!(config.contains(r#""tgrep":{"enabled":true}"#), "{config}");
    Ok(())
}

/// A clean rendered repo keeps its behavior: remove is native and exits 0.
#[test]
fn conflict_markers_absent_leaves_remove_unchanged() -> TestResult {
    let fixture = Fixture::rendered("clean")?;
    let out = fixture.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(!fixture.marker.exists());
    Ok(())
}

/// Presentation does not decide the route: `FORCE_COLOR` and a non-empty `CI` (stdout a pipe) used
/// to hand `remove` to the TS. Now the decoy never runs, the exit is 0 and the report and the tree
/// are those of the plain pipe (#1965).
#[test]
fn force_color_and_ci_do_not_delegate_remove() -> TestResult {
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
    let plain_out = plain.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
    assert_eq!(plain_out.status.code(), Some(0));
    let expected = report(&plain_out, &plain.repo)?;
    for (label, env) in [
        ("FORCE_COLOR", ("FORCE_COLOR", "1")),
        ("CI", ("CI", "true")),
    ] {
        let fixture = Fixture::rendered(&format!("presentation-{label}"))?;
        let out = fixture.run(&["remove", "tgrep", "--yes"], &[env])?;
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

/// Every path under `root` except `navori.config.json`, as path -> bytes (a directory has none),
/// compared byte for byte: a removal leaves what a fresh render without the plugin writes (#2094,
/// #2102).
fn rendered_files(root: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, Box<dyn Error>> {
    Ok(snapshot(root)?
        .into_iter()
        .filter(|(path, _)| !path.starts_with("navori.config.json"))
        .map(|(path, (_, _, content))| (path, content))
        .collect())
}

/// A monorepo admitted as `render --apply` admits it (#2078): `remove` exits 0 natively, drops the
/// plugin key and leaves every rendered file as a fresh render without the plugin writes it, in the
/// root and in both workspaces.
#[test]
fn remove_admits_a_monorepo_like_render() -> TestResult {
    for harness in ["full", "minimal", "root"] {
        let config = MONOREPO_CONFIG.replace("{HARNESS}", harness);
        let fixture = Fixture::rendered_with(&format!("mono-{harness}"), &config, &WORKSPACES)?;
        let with_plugin = rendered_files(&fixture.repo)?;
        let out = fixture.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{harness}: {stdout}");
        assert!(!fixture.marker.exists(), "{harness}: handed to the TS");
        let saved = fs::read_to_string(fixture.repo.join("navori.config.json"))?;
        assert!(!saved.contains("tgrep"), "{harness}: {saved}");
        let after = rendered_files(&fixture.repo)?;
        assert!(
            with_plugin.keys().any(|path| !after.contains_key(path)),
            "{harness}: removed no rendered file"
        );

        let fresh_config = config.replace(r#""plugins":{"tgrep":{"enabled":true}},"#, "");
        let fresh =
            Fixture::rendered_with(&format!("mono-{harness}-fresh"), &fresh_config, &WORKSPACES)?;
        let fresh_files = rendered_files(&fresh.repo)?;
        let differing: Vec<_> = after
            .keys()
            .chain(fresh_files.keys())
            .filter(|path| after.get(*path) != fresh_files.get(*path))
            .collect();
        assert!(
            differing.is_empty(),
            "{harness}: differs from a fresh render: {differing:?}"
        );
    }
    Ok(())
}

/// A shape `render` declines stays delegated: a workspace path that is a regular file.
#[test]
fn remove_still_delegates_a_monorepo_render_declines() -> TestResult {
    let config = MONOREPO_CONFIG.replace("{HARNESS}", "full");
    let fixture = Fixture::rendered_with("mono-file", &config, &["apps/web"])?;
    fs::write(fixture.repo.join("apps/api"), "not a directory\n")?;
    let before = fixture.state()?;
    let out = fixture.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
    assert_eq!(
        out.status.code(),
        Some(69),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(before, fixture.state()?, "wrote something");
    Ok(())
}

/// `remove` never deletes through a managed directory that is a link to outside the repo: the
/// files there stay, the link stays, and the run does not report success.
#[test]
fn remove_containment_never_deletes_through_a_linked_dir() -> TestResult {
    let fixture = Fixture::rendered("contain-linked")?;
    let outside = fixture
        .repo
        .parent()
        .ok_or("no parent")?
        .join("outside-scripts");
    fs::rename(fixture.repo.join(".claude/scripts"), &outside)?;
    std::os::unix::fs::symlink(&outside, fixture.repo.join(".claude/scripts"))?;
    let before = snapshot(&outside)?;
    assert!(!before.is_empty(), "the rendered scripts moved outside");
    let out = fixture.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
    assert_eq!(
        before,
        snapshot(&outside)?,
        "nothing outside was removed: {out:?}"
    );
    assert!(
        fs::symlink_metadata(fixture.repo.join(".claude/scripts"))?.is_symlink(),
        "the link stays"
    );
    assert!(!fixture.marker.exists());
    Ok(())
}

/// A removal that would write through a dangling link at a destination is refused too.
#[test]
fn remove_containment_refuses_a_dangling_leaf_link() -> TestResult {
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
    let out = fixture.run(&["remove", "tgrep", "--yes"], &[("NO_COLOR", "1")])?;
    assert!(
        !missing.exists(),
        "nothing was created behind the link: {out:?}"
    );
    Ok(())
}

const ALL_PLUGINS: [&str; 3] = ["tgrep", "codegraph", "acli"];

/// `config` with every engine and the three plugins that touch the most (`tgrep` scripts,
/// `codegraph` `.mcp.json`, `acli` blocks), minus `without`.
fn all_engines_config(without: Option<&str>) -> String {
    let plugins: Vec<String> = ALL_PLUGINS
        .iter()
        .filter(|id| Some(**id) != without)
        .map(|id| format!(r#""{id}":{{"enabled":true}}"#))
        .collect();
    format!(
        r#"{{"name":"demo","preset":"custom","engines":["claude","codex","pi"],"language":"en","plugins":{{{}}}}}"#,
        plugins.join(",")
    )
}

/// `remove <plugin>` leaves the whole tree (files, bytes and directories) a fresh render of the
/// same config without that plugin writes, for each plugin and every engine (#2094, #2102).
// Divergence: remove-matches-a-fresh-render
#[test]
fn remove_leaves_the_tree_of_a_fresh_render_without_the_plugin() -> TestResult {
    for plugin in ALL_PLUGINS {
        let fixture =
            Fixture::rendered_with(&format!("tree-{plugin}"), &all_engines_config(None), &[])?;
        let out = fixture.run(&["remove", plugin, "--yes"], &[("NO_COLOR", "1")])?;
        assert_eq!(out.status.code(), Some(0), "{plugin}");
        assert!(!fixture.marker.exists(), "{plugin}: handed to the TS");
        let fresh = Fixture::rendered_with(
            &format!("tree-{plugin}-fresh"),
            &all_engines_config(Some(plugin)),
            &[],
        )?;
        let after = rendered_files(&fixture.repo)?;
        let fresh_files = rendered_files(&fresh.repo)?;
        let differing: Vec<_> = after
            .keys()
            .chain(fresh_files.keys())
            .filter(|path| after.get(*path) != fresh_files.get(*path))
            .collect();
        assert!(
            differing.is_empty(),
            "{plugin}: differs from a fresh render: {differing:?}"
        );
    }
    Ok(())
}
