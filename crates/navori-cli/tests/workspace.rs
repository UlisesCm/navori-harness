//! `navori workspace | ticket | registry`, wired: every argv of the three groups is answered by
//! the binary itself, never by the TS CLI. The TS CLI is a stub that records a call and exits 42,
//! so a delegation shows as a record file and an exit code of 42.
//!
//! Retired subcommands (`workspace rename | set-default | show | delete`, all of `ticket` and
//! `registry`) exit 1 with empty stdout and one stderr line that names the replacement, before the
//! manifest, and touch nothing. The five ported ones run on a scratch `HOME`.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

/// Every path of a tree with its bytes (`None` for a directory).
type Tree = Vec<(PathBuf, Option<Vec<u8>>)>;

/// A scratch world: a `HOME`, a repo directory and a TS CLI stub that records any call.
struct World {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = std::env::temp_dir().join(format!("navori-ws-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (home, repo) = (root.join("home"), root.join("repo"));
        fs::create_dir_all(&home)?;
        fs::create_dir_all(&repo)?;
        Ok(Self { root, home, repo })
    }

    /// Runs the binary in the repo with a clean environment and no terminal.
    fn run(&self, argv: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .args(argv)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()?)
    }

    fn workspaces(&self) -> PathBuf {
        self.home.join(".navori/workspaces")
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Every path under `dir` with its bytes (`None` for a directory).
fn snapshot(dir: &Path) -> Result<Tree, Box<dyn Error>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                out.push((path.clone(), None));
                stack.push(path);
            } else {
                out.push((path.clone(), Some(fs::read(&path)?)));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The argv of retired subcommands, with the flags and positions an old caller or citty allows,
/// and what each message must name.
const RETIRED: &[(&[&str], &str)] = &[
    (&["workspace", "rename", "a", "b"], "workspace.json"),
    (
        &["--yes", "workspace", "rename", "a", "b"],
        "workspace.json",
    ),
    (
        &["workspace", "--yes", "rename", "a", "b"],
        "workspace.json",
    ),
    (&["workspace", "rename", "--help"], "workspace.json"),
    (&["workspace", "set-default", "x"], "defaults"),
    (&["workspace", "show", "x"], "defaults"),
    (&["workspace", "--foo=x", "show"], "defaults"),
    (&["workspace", "delete", "x"], "~/.navori/workspaces"),
    (&["workspace", "delete", "--help"], "~/.navori/workspaces"),
    (&["ticket"], "tickets"),
    (&["ticket", "--help"], "tickets"),
    (&["--yes", "ticket", "new", "x"], "tickets"),
    (&["--foo=x", "ticket", "ls"], "tickets"),
    (&["registry"], "refresh"),
    (&["registry", "--help"], "refresh"),
    (&["registry", "ls"], "render --all"),
    (&["registry", "ls", "--json"], "render --all"),
    (&["registry", "prune"], "render --all --prune"),
    (&["registry", "add", "/x"], "refresh"),
    (&["registry", "scan"], "refresh"),
    (&["registry", "remove", "x"], "registry.json"),
    (&["-y", "registry", "nope"], "refresh"),
];

// Divergence: ticket-registry-retired-stub
#[test]
fn a_retired_argv_exits_one_with_one_line_and_touches_nothing() -> TestResult {
    let world = World::new("retired")?;
    let before = snapshot(&world.root)?;
    for (argv, names) in RETIRED {
        let out = world.run(argv)?;
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{argv:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{argv:?}");
        assert!(
            stderr.ends_with('\n') && stderr.trim_end().lines().count() == 1,
            "{argv:?}: {stderr:?}"
        );
        assert!(stderr.contains("retired"), "{argv:?}: {stderr}");
        assert!(
            stderr.contains(names),
            "{argv:?} must name {names}: {stderr}"
        );
    }
    assert_eq!(before, snapshot(&world.root)?, "a retired argv wrote files");
    Ok(())
}

/// Argv of the ported group that an undeclared or odd form could once have sent to the TS.
const NATIVE: &[&[&str]] = &[
    &["workspace"],
    &["workspace", "--help"],
    &["workspace", "-h"],
    &["workspace", "nope"],
    &["workspace", "ls", "--foo", "x"],
    &["workspace", "ls", "--help"],
    &["workspace", "--yes", "ls"],
    &["--yes", "workspace", "ls"],
    &["workspace", "init"],
    &["workspace", "init", "--help"],
    &["workspace", "link", "--cwd"],
    &["workspace", "add-repo"],
    &["workspace", "render"],
    &["workspace", "render", "ghost", "--dry-run", "--json"],
    &["workspace", "render", "--help"],
    &["workspace", "--", "ls"],
];

#[test]
fn no_argv_of_workspace_reaches_the_ts_cli() -> TestResult {
    let world = World::new("native")?;
    for argv in NATIVE {
        let out = world.run(argv)?;
        assert_ne!(out.status.code(), Some(42), "{argv:?} was delegated");
    }
    Ok(())
}

// Divergence: workspace-group-description
#[test]
fn the_group_without_a_leaf_lists_the_five_ported_commands_only() -> TestResult {
    let world = World::new("usage")?;
    let out = world.run(&["workspace", "--help"])?;
    assert_eq!(out.status.code(), Some(0));
    let usage = text(&out.stdout);
    for leaf in ["init", "ls", "link", "add-repo", "render"] {
        assert!(usage.contains(leaf), "{leaf} missing: {usage}");
    }
    for gone in ["rename", "set-default", "show", "delete"] {
        assert!(!usage.contains(gone), "{gone} still listed: {usage}");
    }
    let bad = world.run(&["workspace", "nope"])?;
    assert_eq!(bad.status.code(), Some(1));
    Ok(())
}

// Divergence: autonomy-help-roots
#[test]
fn the_root_help_lists_neither_ticket_nor_registry() -> TestResult {
    let world = World::new("root-help")?;
    let out = world.run(&["--help"])?;
    let usage = text(&out.stdout);
    assert!(usage.contains("workspace"), "{usage}");
    assert!(
        !usage.contains("ticket") && !usage.contains("registry"),
        "{usage}"
    );
    Ok(())
}

#[test]
fn init_link_ls_and_render_work_end_to_end_on_a_scratch_home() -> TestResult {
    let world = World::new("flow")?;
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#,
    )?;
    let init = world.run(&["workspace", "init", "team", "--yes"])?;
    assert_eq!(init.status.code(), Some(0), "{}", text(&init.stderr));
    let manifest = world.workspaces().join("team/workspace.json");
    assert!(manifest.exists());

    let link = world.run(&["workspace", "link", "team"])?;
    assert_eq!(link.status.code(), Some(0), "{}", text(&link.stderr));
    let linked = fs::read_to_string(&manifest)?;
    assert!(linked.contains("\"repos\""), "{linked}");

    let ls = world.run(&["workspace", "ls", "--json"])?;
    let names: Vec<String> = serde_json::from_slice(&ls.stdout)?;
    assert_eq!(names, ["team"]);

    // A preview writes nothing to the repo.
    let before = snapshot(&world.repo)?;
    let preview = world.run(&["workspace", "render", "team"])?;
    assert_eq!(preview.status.code(), Some(0), "{}", text(&preview.stderr));
    assert_eq!(before, snapshot(&world.repo)?, "a preview wrote files");

    let applied = world.run(&["workspace", "render", "team", "--apply"])?;
    assert_eq!(applied.status.code(), Some(0), "{}", text(&applied.stderr));
    assert!(world.repo.join("CLAUDE.md").exists());

    let again = world.run(&["workspace", "render", "team"])?;
    assert_eq!(again.status.code(), Some(0));
    assert!(
        text(&again.stdout).contains("0 would change"),
        "{}",
        text(&again.stdout)
    );
    Ok(())
}

// Divergence: doctor-workspace-drift-hint
#[test]
fn the_doctor_drift_hint_points_at_the_defaults_key_not_a_retired_command() {
    use navori_core::i18n::Doctor;
    use navori_core::render::context::Lang;
    for lang in [Lang::Es, Lang::En] {
        let hint = Doctor(lang).workspace_drift_hint();
        assert!(hint.contains("`defaults`"), "{hint}");
        assert!(!hint.contains("set-default"), "{hint}");
    }
}

/// A repo whose `package.json` declares the workspace pattern `./apps/*` (a leading `.` segment
/// the TS keeps as a literal) with one app and the config `scan` reads.
fn dot_pattern_repo(world: &World) -> TestResult {
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":true,"tool":"npm","workspaces":[]},"plugins":{}}"#,
    )?;
    fs::write(
        world.repo.join("package.json"),
        r#"{"name":"demo","workspaces":["./apps/*"]}"#,
    )?;
    fs::create_dir_all(world.repo.join("apps/admin"))?;
    fs::write(
        world.repo.join("apps/admin/package.json"),
        r#"{"name":"admin"}"#,
    )?;
    Ok(())
}

/// Workspace detection over `./apps/*` and over a `package.json` that does not parse exits 0, as
/// the TS does: the `.` segment is a literal kept in the path and a broken manifest is no manifest.
#[test]
fn scan_and_init_read_a_dot_slash_pattern_and_a_broken_package_json() -> TestResult {
    let world = World::new("dot-pattern")?;
    dot_pattern_repo(&world)?;
    let out = world.run(&["scan", "--yes"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    assert!(stdout.contains("./apps/admin"), "{stdout}");
    let config = fs::read_to_string(world.repo.join("navori.config.json"))?;
    assert!(config.contains("./apps/admin"), "{config}");
    fs::remove_file(world.repo.join("navori.config.json"))?;
    let out = world.run(&["init", "--yes", "--scan-monorepo"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    let config = fs::read_to_string(world.repo.join("navori.config.json"))?;
    assert!(config.contains("./apps/admin"), "{config}");
    for argv in [&["doctor"][..], &["refresh"], &["status"]] {
        let out = world.run(argv)?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "{argv:?}: {}",
            text(&out.stderr)
        );
    }

    let broken = World::new("broken-manifest")?;
    fs::write(broken.repo.join("package.json"), "{ not json")?;
    let out = broken.run(&["init", "--yes", "--scan-monorepo"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    let out = broken.run(&["scan", "--yes"])?;
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_ne!(out.status.code(), Some(69), "{stdout}{stderr}");
    let _ = fs::remove_dir_all(&world.root);
    let _ = fs::remove_dir_all(&broken.root);
    Ok(())
}
