//! No delegation (legacy cut): a native command never hands an invocation to another CLI. What it
//! does not model stops unmodeled (69 before any write, 72 after), and a configured `NAVORI_TS_CLI`
//! is ignored with a warning.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use navori_cli::parser::Invocation;
use navori_cli::{NATIVE, NativeCall, Outcome, dispatch};
use navori_core::manifest::Manifest;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

/// A fresh scratch directory under cargo's per-target tmp dir.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn script(path: &Path, body: &str) -> Result<(), Box<dyn Error>> {
    install_executable(path, &format!("#!/bin/sh\n{body}\n"), 0o755)
}

fn manifest(json: &str) -> Result<Manifest, Box<dyn Error>> {
    Ok(Manifest::parse(json)?)
}

fn invocation(path: &[&str], flags: &[&str]) -> Invocation {
    Invocation {
        path: path.iter().map(|p| (*p).to_owned()).collect(),
        flags: flags
            .iter()
            .map(|f| (*f).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

// Covers: R7
#[test]
fn every_implementation_without_a_manifest_entry_is_delegated() -> TestResult {
    let embedded = Manifest::embedded()?;
    let empty = manifest(r#"{"schema":2,"commands":[]}"#)?;
    assert!(!NATIVE.is_empty());
    for native in NATIVE {
        let entry = embedded.commands.iter().find(|c| {
            native
                .path
                .iter()
                .copied()
                .eq(c.path.iter().map(String::as_str))
        });
        let listed = entry.is_some();
        // An entry with `requires` is selected only with one of its alternatives.
        let required: Vec<&str> = entry
            .and_then(|c| c.requires.as_ref())
            .and_then(|alternatives| alternatives.first())
            .map(|flags| flags.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let inv = invocation(native.path, &required);
        // Listed: native. Unlisted (an implementation still in progress): delegated.
        assert_eq!(
            dispatch(&embedded, &inv).is_some(),
            listed,
            "{:?}",
            native.path
        );
        assert!(dispatch(&empty, &inv).is_none(), "{:?}", native.path);
        // One bare entry per path: paths with several `requires` entries would be duplicates.
        let mut others: Vec<String> = embedded
            .commands
            .iter()
            .filter(|c| c.path != native.path)
            .map(|c| format!(r#"{{"path":{:?}}}"#, c.path))
            .collect();
        others.dedup();
        let without = manifest(&format!(
            r#"{{"schema":2,"commands":[{}]}}"#,
            others.join(",")
        ))?;
        // An ancestor entry may still select it by prefix (`spec` for `spec check`): the
        // ancestor's implementation must then hand it to the TS before any output.
        if let Some((ancestor, entry)) = dispatch(&without, &inv) {
            assert!(
                ancestor.path.len() < native.path.len() && native.path.starts_with(ancestor.path),
                "{:?} selected by {:?}",
                native.path,
                ancestor.path
            );
            let argv: Vec<OsString> = native.path.iter().map(OsString::from).collect();
            let call = NativeCall { args: &argv, entry };
            // Never answered natively: it stops (an unmodeled cause or a refusal) or delegates.
            assert!(
                !matches!((ancestor.run)(&call), Outcome::Exit(_)),
                "{:?}",
                native.path
            );
        }
    }
    // Every manifest entry has an implementation, otherwise it would silently delegate.
    for entry in &embedded.commands {
        assert!(
            NATIVE.iter().any(|n| n
                .path
                .iter()
                .copied()
                .eq(entry.path.iter().map(String::as_str))),
            "manifest entry {:?} has no native implementation",
            entry.path
        );
    }
    // A listed command with a flag outside its list is delegated.
    assert!(dispatch(&embedded, &invocation(&["--version"], &["json"])).is_none());
    assert!(dispatch(&embedded, &invocation(&["render"], &["no-such-flag"])).is_none());
    Ok(())
}

// Covers: R7
/// `master` is native end to end (spec 0063, `tests/master.rs`): this REVERSES the earlier
/// assertion that `master` left the binary for good (#1503) and delegated to the TS. The group is
/// answered before the manifest, so its rows exist only for the cutover check, and the retired v1
/// subcommands have no row of their own.
#[test]
fn master_is_listed_for_its_six_leaves_and_not_for_the_retired_subcommands() -> TestResult {
    let embedded = Manifest::embedded()?;
    for leaf in ["init", "migrate", "check", "accept", "reject", "status"] {
        let path = ["master", leaf];
        assert!(
            NATIVE.iter().any(|native| native.path == path.as_slice()),
            "{path:?} must be a native row"
        );
    }
    assert!(NATIVE.iter().any(|native| native.path == ["master"]));
    for retired in ["close", "template", "delivery-slice", "nope"] {
        let path = ["master", retired];
        assert!(
            NATIVE.iter().all(|native| native.path != path.as_slice()),
            "master {retired} must not be a native row"
        );
        let selected = dispatch(&embedded, &invocation(&path, &[]));
        assert!(
            selected.is_none_or(|(native, _)| native.path == ["master"]),
            "{path:?}"
        );
    }
    Ok(())
}

// Covers: R20
/// `codex` is answered by the binary before the manifest (`tests/codex.rs`: no argv of the group
/// reaches the TS). Its rows exist so the cutover check sees `trust` and `approval` as ported;
/// each row's runner only delegates, so a row selected by mistake would still be caught there.
/// The three retired subcommands have no row of their own.
#[test]
fn codex_is_listed_for_trust_and_approval_and_not_for_the_retired_subcommands() -> TestResult {
    let embedded = Manifest::embedded()?;
    for path in [
        vec!["codex"],
        vec!["codex", "trust"],
        vec!["codex", "approval"],
    ] {
        assert!(
            NATIVE.iter().any(|native| native.path == path.as_slice()),
            "{path:?} must be a native row"
        );
    }
    for retired in ["evaluation", "profile", "integration", "nope"] {
        let path = ["codex", retired];
        assert!(
            NATIVE.iter().all(|native| native.path != path.as_slice()),
            "codex {retired} must not be a native row"
        );
        let selected = dispatch(&embedded, &invocation(&path, &[]));
        assert!(
            selected.is_none_or(|(native, _)| native.path == ["codex"]),
            "{path:?}"
        );
    }
    Ok(())
}

/// A configured `NAVORI_TS_CLI` has nothing to select any more: one stderr line says it is ignored
/// and the TS script it points at never runs.
#[test]
fn a_configured_ts_cli_is_ignored_with_a_warning_and_never_runs() -> TestResult {
    let dir = scratch("ts-cli-ignored")?;
    let ts = dir.join("ts.sh");
    let record = dir.join("record");
    script(&ts, "echo ran > \"$OUT\"\nexit 5")?;
    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("NAVORI_TS_CLI", &ts)
        .env("OUT", &record)
        .args(["--version", "extra"])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("NAVORI_TS_CLI is ignored"), "{stderr}");
    assert_ne!(output.status.code(), Some(5), "{output:?}");
    assert!(!record.exists(), "the TS script ran");
    // An empty value selects nothing, so it warns about nothing.
    let silent = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("NAVORI_TS_CLI", "")
        .arg("--version")
        .output()?;
    assert!(!String::from_utf8_lossy(&silent.stderr).contains("NAVORI_TS_CLI"));
    Ok(())
}

/// What no native command takes is an unmodeled stop (exit 69, the cause named): the process is
/// never handed to another CLI.
#[test]
fn an_argv_no_native_command_takes_stops_unmodeled() -> TestResult {
    let dir = scratch("unknown-argv")?;
    for args in [&["no-such-command"][..], &["render", "--no-such-flag", "x"]] {
        let output = Command::new(BIN)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .args(args)
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(69), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(stderr.contains("this case is not supported"), "{stderr}");
    }
    Ok(())
}

/// The `navori audit` argv the hooks (and their Rust equivalents) emit, verbatim:
/// audit-log.sh:162, audit-arm.sh:39, audit-mode-trigger.sh:87, subagent-stop-handoff.sh:129.
const HOOK_AUDIT_ARGVS: &[&[&str]] = &[
    &[
        "audit",
        "--record-metadata",
        "--host",
        "claude",
        "--root-session",
        "sess-1",
        "--repo",
        "my-repo",
        "--root",
        "/tmp/audits",
    ],
    &[
        "audit",
        "--consume-arm",
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work dir",
        "--host",
        "codex",
        "--root",
        "/tmp/audits",
    ],
    &[
        "audit",
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work",
        "--host",
        "claude",
    ],
    &[
        "audit",
        "--capture-child",
        "child-1",
        "--root-session",
        "sess-1",
        "--rollout",
        "/tmp/rollout.jsonl",
        "--cwd",
        "/tmp/work",
    ],
];

fn flags_of<'a>(argv: &[&'a str]) -> Vec<&'a str> {
    argv.iter().filter_map(|a| a.strip_prefix("--")).collect()
}

// Covers: R7
#[test]
fn hook_audit_argvs_are_not_selected_by_the_manifest() -> TestResult {
    let embedded = Manifest::embedded()?;
    for argv in HOOK_AUDIT_ARGVS {
        let flags = flags_of(argv);
        assert!(
            dispatch(&embedded, &invocation(&["audit"], &flags)).is_none(),
            "{argv:?} must not select a native command"
        );
        for extra in ["arm", "disarm"] {
            let mut combined = flags.clone();
            combined.push(extra);
            assert!(
                dispatch(&embedded, &invocation(&["audit"], &combined)).is_none(),
                "{argv:?} + --{extra} must not select a native command"
            );
        }
    }
    Ok(())
}

// Covers: R7
#[test]
fn the_manifest_declares_no_audit_entry() -> TestResult {
    let embedded = Manifest::embedded()?;
    assert!(
        !embedded.commands.iter().any(|c| c.path == ["audit"]),
        "audit is retired: it is answered before the manifest, not declared in it"
    );
    assert!(
        !embedded.commands.is_empty(),
        "an empty manifest would make the check above vacuous"
    );
    Ok(())
}

// Covers: R5
#[test]
fn hook_audit_argvs_are_answered_as_retired() -> TestResult {
    let dir = scratch("audit-hook-modes")?;
    for argv in HOOK_AUDIT_ARGVS {
        let mut child = Command::new(BIN)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("NAVORI_AUDITS_ROOT", dir.join("audits"))
            .env("HOME", dir.join("home"))
            .args(*argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // The command never reads stdin, so the child may be gone before this write.
        let _ = child
            .stdin
            .take()
            .ok_or("no stdin pipe")?
            .write_all(b"{\"metadata\":1}\n");
        let output = child.wait_with_output()?;
        assert_eq!(output.status.code(), Some(1), "{argv:?}");
        assert!(output.stdout.is_empty(), "{argv:?}");
        assert!(
            !dir.join("audits").exists() && !dir.join("home").exists(),
            "{argv:?} created audit files"
        );
    }
    Ok(())
}

/// Every file of a tree with its bytes.
type Tree = Vec<(PathBuf, Vec<u8>)>;

/// A repo (`package.json`) and an empty HOME under a scratch dir.
struct InitWorld {
    root: PathBuf,
    repo: PathBuf,
    home: PathBuf,
}

impl InitWorld {
    fn new(name: &str, package_json: &str) -> Result<Self, Box<dyn Error>> {
        let root = scratch(name)?;
        let (repo, home) = (root.join("repo"), root.join("home"));
        fs::create_dir_all(&repo)?;
        fs::create_dir_all(&home)?;
        fs::write(repo.join("package.json"), package_json)?;
        Ok(Self { root, repo, home })
    }

    fn run(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .args(args)
            .output()?)
    }

    /// Every file under `dir` with its bytes, to compare before and after.
    fn tree(dir: &Path) -> Result<Tree, Box<dyn Error>> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(next) = stack.pop() {
            for entry in fs::read_dir(&next)? {
                let path = entry?.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let bytes = fs::read(&path)?;
                    found.push((path, bytes));
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// The run was refused over unresolved conflict markers (#1660): exit 1, the file named on
    /// stdout, no effect on either tree.
    fn assert_refused_by_conflicts(&self, args: &[&str], command: &str) -> TestResult {
        let (repo_before, home_before) = (Self::tree(&self.repo)?, Self::tree(&self.home)?);
        let output = self.run(args)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(
            stdout.contains(command) && stdout.contains("CLAUDE.md:1"),
            "{args:?}: {stdout}"
        );
        assert_eq!(
            Self::tree(&self.repo)?,
            repo_before,
            "{args:?} touched the repo"
        );
        assert_eq!(
            Self::tree(&self.home)?,
            home_before,
            "{args:?} touched HOME"
        );
        Ok(())
    }

    /// The run stopped unmodeled (exit 69, its cause named, nothing written): no output of its own and no effect on either tree.
    fn assert_unmodeled(&self, args: &[&str]) -> TestResult {
        self.assert_stopped(args, 69, args.first().copied().unwrap_or_default())
    }

    /// The run stopped with `code` and a stderr naming a cause that starts with `cause`, with no
    /// stdout, no effect on either tree.
    fn assert_stopped(&self, args: &[&str], code: i32, cause: &str) -> TestResult {
        let (repo_before, home_before) = (Self::tree(&self.repo)?, Self::tree(&self.home)?);
        let output = self.run(args)?;
        if output.status.code() == Some(42) {
            // A flag outside the manifest entry never reaches the command: the dispatch itself
            // still hands it over (legacy-cut P9 turns that into a native usage error).
            assert!(
                output.stdout.is_empty(),
                "{args:?} printed before delegating"
            );
        } else {
            assert_eq!(output.status.code(), Some(code), "{args:?} did not stop");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(&format!("({cause}")), "{args:?}: {stderr}");
            assert!(output.stdout.is_empty(), "{args:?} printed before stopping");
        }
        assert_eq!(
            Self::tree(&self.repo)?,
            repo_before,
            "{args:?} touched the repo"
        );
        assert_eq!(
            Self::tree(&self.home)?,
            home_before,
            "{args:?} touched HOME"
        );
        Ok(())
    }
}

// Covers: R1
#[test]
fn init_with_an_argv_the_port_does_not_model_stops_untouched() -> TestResult {
    let world = InitWorld::new("init-argv", r#"{"name":"demo","version":"1.0.0"}"#)?;
    for args in [
        // Spellings citty reads as the canonical `init --yes` (`--yes --yes`, `--yes=true`, `-y`,
        // an extra positional) run natively through `fallback`: see tests/unmodeled.rs.
        &["init", "--yes", "--lang"][..],
        &["init", "--yes", "--lang", ""],
        &["init", "--yes", "--lang", "--full"],
        &["init", "--yes", "--cwd"],
    ] {
        world.assert_unmodeled(args)?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn init_over_a_corrupt_registry_overwrites_it_like_the_ts() -> TestResult {
    let world = InitWorld::new("init-registry", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::create_dir_all(world.home.join(".navori"))?;
    fs::write(world.home.join(".navori/registry.json"), "{not json")?;
    let output = world.run(&["init", "--yes"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("\"repos\""), "{registry}");
    assert!(registry.contains("demo"), "{registry}");
    Ok(())
}

// Covers: R1
#[test]
fn init_full_with_a_git_file_stops_untouched() -> TestResult {
    let world = InitWorld::new("init-full", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(world.repo.join(".git"), "gitdir: ../elsewhere\n")?;
    world.assert_stopped(&["init", "--full"], 1, "init-hook-target")
}

/// #1660, a declared divergence: the pinned TS renders over conflict markers; `init` refuses (exit
/// 1, the files on stdout) before it writes the config or registers the repo.
// Divergence: conflict-markers-init-refresh
// Covers: R1
#[test]
fn init_over_conflict_markers_is_refused_untouched() -> TestResult {
    let world = InitWorld::new("init-conflict", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    world.assert_refused_by_conflicts(&["init", "--yes"], "init")
}

// Covers: R1
#[test]
fn the_interactive_init_delegates_before_the_intro_when_the_port_cannot_reproduce_it() -> TestResult
{
    let mono = InitWorld::new(
        "init-wiz-mono",
        r#"{"name":"mono","private":true,"workspaces":["apps/*"]}"#,
    )?;
    fs::create_dir_all(mono.repo.join("apps/web"))?;
    fs::write(mono.repo.join("apps/web/package.json"), r#"{"name":"web"}"#)?;
    // A monorepo with workspaces is the wizard's own now: without a terminal it fails like any
    // other wizard run, with the TS never reached.
    let output = mono.run(&["init"])?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let world = InitWorld::new("init-wiz-ws", r#"{"name":"demo","version":"1.0.0"}"#)?;
    world.assert_unmodeled(&["init", "--workspace", "ghost"])?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    world.assert_unmodeled(&["init", "--lang", "en"])?;
    // `--no-render` never renders, so the markers are not in its way.
    let no_render = world.run(&["init", "--no-render", "--lang", "en"])?;
    assert_ne!(no_render.status.code(), Some(69), "{no_render:?}");
    Ok(())
}

// Covers: R1
// Divergence: init-wizard-no-tty
#[test]
fn the_wizard_without_a_terminal_fails_naming_yes_and_writes_nothing() -> TestResult {
    let world = InitWorld::new("init-wiz-notty", r#"{"name":"demo","version":"1.0.0"}"#)?;
    let before_repo = InitWorld::tree(&world.repo)?;
    let output = world.run(&["init"])?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--yes"), "{stdout}");
    assert!(
        !stdout.contains("navori init"),
        "nothing before the error: {stdout}"
    );
    assert_eq!(InitWorld::tree(&world.repo)?, before_repo);
    assert!(!world.home.join(".navori").exists());
    Ok(())
}

// Covers: R1
#[test]
fn init_yes_with_no_render_and_pre_commit_hook_runs_natively() -> TestResult {
    let world = InitWorld::new("init-flags", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::create_dir_all(world.repo.join(".git"))?;
    let output = world.run(&[
        "init",
        "--yes",
        "--no-render",
        "--pre-commit-hook",
        "--lang",
        "en",
    ])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(world.repo.join("navori.config.json").exists());
    assert!(
        !world.repo.join("CLAUDE.md").exists(),
        "--no-render renders nothing"
    );
    assert!(
        world.repo.join(".git/hooks/pre-commit").exists(),
        "the hook was asked for"
    );
    Ok(())
}

// Covers: R1
#[test]
fn init_yes_runs_natively_and_leaves_a_registered_config() -> TestResult {
    let world = InitWorld::new("init-native", r#"{"name":"demo","version":"1.0.0"}"#)?;
    let output = world.run(&["init", "--yes", "--lang", "en"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(world.repo.join("navori.config.json").exists());
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("demo"));
    // A second run finds the config and stops with exit 1, still natively.
    let again = world.run(&["init", "--yes"])?;
    assert_eq!(again.status.code(), Some(1));
    Ok(())
}

const REFRESH_CONFIG: &str =
    r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;

/// A repo with a config `refresh` reads, and the world around it.
fn refresh_world(name: &str, config: &str) -> Result<InitWorld, Box<dyn Error>> {
    let world = InitWorld::new(name, r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(world.repo.join("navori.config.json"), config)?;
    Ok(world)
}

// Covers: R1
#[test]
fn refresh_with_an_argv_the_port_does_not_model_stops_untouched() -> TestResult {
    let world = refresh_world("refresh-argv", REFRESH_CONFIG)?;
    for args in [&["refresh", "--cwd"][..], &["refresh", "--cwd", ""]] {
        world.assert_unmodeled(args)?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn refresh_over_a_config_or_registry_the_port_does_not_reproduce_stops_untouched() -> TestResult {
    for (name, config) in [
        ("invalid", r#"{"name":1}"#.to_owned()),
        ("bom", format!("\u{feff}{REFRESH_CONFIG}")),
    ] {
        let world = refresh_world(&format!("refresh-{name}"), &config)?;
        world.assert_unmodeled(&["refresh", "--yes"])?;
        world.assert_unmodeled(&["refresh", "--dry-run"])?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn refresh_over_a_corrupt_registry_overwrites_it_like_the_ts() -> TestResult {
    let world = refresh_world("refresh-registry", REFRESH_CONFIG)?;
    fs::create_dir_all(world.home.join(".navori"))?;
    fs::write(world.home.join(".navori/registry.json"), "{not json")?;
    let output = world.run(&["refresh", "--yes"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("\"repos\""), "{registry}");
    Ok(())
}

/// #1660, a declared divergence: the pinned TS refreshes over conflict markers; `refresh` refuses
/// in every mode (exit 1, the files on stdout) before it writes anything.
// Divergence: conflict-markers-init-refresh
// Covers: R1
#[test]
fn refresh_over_conflict_markers_is_refused_untouched() -> TestResult {
    let world = refresh_world("refresh-markers", REFRESH_CONFIG)?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    for flags in [&["--dry-run"][..], &["--yes"], &["--yes", "--config-only"]] {
        let mut args = vec!["refresh"];
        args.extend_from_slice(flags);
        world.assert_refused_by_conflicts(&args, "refresh")?;
    }
    Ok(())
}

/// `render --help` and `sync --help` print citty's usage (exit 0), as the TS does.
#[test]
fn render_and_sync_help_print_the_usage() -> TestResult {
    let dir = scratch("render-sync-help")?;
    for (command, headline) in [
        (
            "render",
            "Render every configured engine from navori.config.json",
        ),
        ("sync", "Sync every configured engine from the bundle"),
    ] {
        let output = Command::new(BIN)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir)
            .env("NO_COLOR", "1")
            .args([command, "--help"])
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{command}: {output:?}");
        assert!(stdout.starts_with(headline), "{command}: {stdout}");
        assert!(
            stdout.contains(&format!("USAGE navori {command} [OPTIONS]")),
            "{stdout}"
        );
    }
    Ok(())
}
