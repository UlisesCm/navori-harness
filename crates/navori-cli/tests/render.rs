//! Native `render` (spec 0058 E3 M6): what runs natively and what is handed to the TS (R39).
//! `ENTRY` is the entry `crates/ported.json` lists (T17).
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

use navori_cli::render::{RenderArgs, admit, colorless, parse_args, registry_needs_refresh};
use navori_cli::{dispatch, parser};
use navori_core::manifest::{Command, Manifest};

type TestResult = Result<(), Box<dyn Error>>;

const ENTRY: &str = r#"{"schema":2,"commands":[
    {"path":["render"],"flags":["cwd","dry-run","json","apply","force"],"when":{"engines":["claude","agents-md","cursor","copilot","codex","pi"]}}
]}"#;

fn manifest() -> Result<Manifest, Box<dyn Error>> {
    Ok(Manifest::parse(ENTRY)?)
}

fn entry(manifest: &Manifest) -> Result<&Command, Box<dyn Error>> {
    manifest.commands.first().ok_or_else(|| "no entry".into())
}

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// A fresh scratch directory under cargo's per-target tmp dir.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("render-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

// Covers: R39
#[test]
fn only_the_declared_flags_in_their_plain_form_are_native() -> TestResult {
    let m = manifest()?;
    let e = entry(&m)?;
    let base = Path::new("/repo/sub");
    let parsed = |args: &[&str]| parse_args(&argv(args), e, base);
    assert_eq!(
        parsed(&["render"]),
        Some(RenderArgs {
            cwd: base.to_path_buf(),
            dry_run: false,
            json: false,
            apply: false,
            force: false,
            prune: false,
            workspace: None,
        })
    );
    assert_eq!(
        parsed(&["render", "--cwd", "../other/./x", "--dry-run", "--json"]),
        Some(RenderArgs {
            cwd: PathBuf::from("/repo/other/x"),
            dry_run: true,
            json: true,
            apply: false,
            force: false,
            prune: false,
            workspace: None,
        })
    );
    // `--apply` writes; `--dry-run` wins over it, as in the TS.
    let apply = parsed(&["render", "--apply"]).ok_or("apply")?;
    assert!(apply.apply && !apply.preview());
    let both = parsed(&["render", "--apply", "--dry-run"]).ok_or("both")?;
    assert!(both.preview());
    assert!(parsed(&["render"]).ok_or("plain")?.preview());
    let forced = parsed(&["render", "--force", "--apply"]).ok_or("force")?;
    assert!(forced.force && !forced.preview());
    // `--prune` is native for one repo (spec 0071); `--all` keeps its own meaning for it.
    let embedded = Manifest::embedded()?;
    let prune_args = argv(&["render", "--prune", "--apply"]);
    let (_, wide) = dispatch(&embedded, &parser::parse(&prune_args)).ok_or("embedded render")?;
    let pruned = parse_args(&prune_args, wide, base);
    assert!(pruned.ok_or("prune")?.prune);
    assert!(!parsed(&["render"]).ok_or("plain")?.prune);
    assert_eq!(
        parsed(&["render", "--cwd=/abs"]).map(|a| a.cwd),
        Some(PathBuf::from("/abs"))
    );
    for args in [
        &["render", "--apply=yes"][..],
        &["render", "--apply", "--apply"],
        &["render", "--force=1"],
        &["render", "--all"],
        &["render", "--verbose"],
        &["render", "--workspace", "web"],
        &["render", "--no-json"],
        &["render", "--json=true"],
        &["render", "--json", "--json"],
        &["render", "--cwd", "a", "--cwd", "b"],
        &["render", "--cwd"],
        &["render", "--cwd", ""],
        &["render", "--cwd", "--json"],
        &["render", "-j"],
        &["render", "extra"],
        &["render", "--", "--json"],
        &["sync"],
        &[],
    ] {
        assert_eq!(parsed(args), None, "{args:?}");
    }
    // A flag the entry does not declare is delegated even if the command knows it.
    let narrow =
        Manifest::parse(r#"{"schema":2,"commands":[{"path":["render"],"flags":["cwd"]}]}"#)?;
    assert_eq!(
        parse_args(&argv(&["render", "--json"]), entry(&narrow)?, base),
        None
    );
    Ok(())
}

// Covers: R39
#[test]
fn the_config_decides_before_any_output() -> TestResult {
    let m = manifest()?;
    let e = entry(&m)?;
    let dir = scratch("admit")?;
    let args = || RenderArgs {
        cwd: dir.clone(),
        dry_run: false,
        json: false,
        apply: false,
        force: false,
        prune: false,
        workspace: None,
    };
    // No config, or one readConfig rejects: the TS reports it.
    assert!(admit(args(), e).is_none());
    let write = |body: &str| fs::write(dir.join("navori.config.json"), body);
    for (body, native) in [
        // `engines` is required and non-empty in the schema.
        (r#"{"name":"demo","preset":"custom"}"#, false),
        (
            r#"{"name":"demo","preset":"custom","engines":["claude"]}"#,
            true,
        ),
        (
            r#"{"name":"demo","preset":"custom","engines":["claude","codex"]}"#,
            true,
        ),
        (
            r#"{"name":"demo","preset":"custom","engines":["pi"]}"#,
            true,
        ),
        // Spec 0059 T19, T20: every engine, alone or beside Claude.
        (
            r#"{"name":"demo","preset":"custom","engines":["agents-md","cursor","copilot"]}"#,
            true,
        ),
        (
            r#"{"name":"demo","preset":"custom","engines":["claude","agents-md"]}"#,
            true,
        ),
        (
            r#"{"name":"demo","preset":"custom","engines":["agents-md","codex"]}"#,
            true,
        ),
        (r#"{"name":"demo","preset":"custom","engines":[]}"#, false),
        (
            r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":true,"workspaces":[{"name":"web","path":"apps/web"}]}}"#,
            false,
        ),
        (
            r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":false,"workspaces":[{"name":"web","path":"apps/web"}]}}"#,
            true,
        ),
        ("{not json", false),
        (
            r#"{"name":"demo","preset":"custom","engines":"claude"}"#,
            false,
        ),
    ] {
        write(body)?;
        assert_eq!(admit(args(), e).is_some(), native, "{body}");
    }
    let missing = RenderArgs {
        cwd: dir.join("missing"),
        dry_run: false,
        json: false,
        apply: false,
        force: false,
        prune: false,
        workspace: None,
    };
    assert!(admit(missing, e).is_none());
    Ok(())
}

// Covers: R7, R39
#[test]
fn render_is_dispatched_only_when_an_entry_lists_it() -> TestResult {
    let m = manifest()?;
    let inv = parser::parse(&argv(&["render", "--json"]));
    assert!(dispatch(&m, &inv).is_some());
    let embedded = Manifest::embedded()?;
    let (_, selected) = dispatch(&embedded, &inv).ok_or("embedded manifest lacks render")?;
    assert_eq!(selected.path, entry(&m)?.path);
    // `--all`, `--prune`, `--verbose` and `--workspace` are in the embedded entry; the narrow test
    // entry has none of them.
    let prune = parser::parse(&argv(&["render", "--prune"]));
    assert!(dispatch(&m, &prune).is_none());
    assert!(dispatch(&embedded, &prune).is_some());
    let workspace = parser::parse(&argv(&["render", "--workspace", "web"]));
    assert!(dispatch(&m, &workspace).is_none());
    assert!(dispatch(&embedded, &workspace).is_some());
    Ok(())
}

// Covers: R39
#[test]
fn colorless_adopts_only_a_pipe_without_color_variables() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    };
    // A pipe without color variables: picocolors and styleText are both off.
    assert!(colorless(env(&[]), false));
    assert!(colorless(env(&[("NO_COLOR", "1")]), false));
    assert!(colorless(env(&[("CI", "")]), false));
    assert!(colorless(env(&[("CI", "1"), ("NO_COLOR", "1")]), false));
    // A terminal, FORCE_COLOR (any value) or a non-empty CI color the TS report.
    assert!(!colorless(env(&[]), true));
    assert!(!colorless(env(&[("NO_COLOR", "1")]), true));
    assert!(!colorless(env(&[("FORCE_COLOR", "0")]), false));
    assert!(!colorless(
        env(&[("FORCE_COLOR", ""), ("NO_COLOR", "1")]),
        false
    ));
    assert!(!colorless(env(&[("CI", "true")]), false));
    assert!(!colorless(env(&[("CI", "true"), ("NO_COLOR", "")]), false));
}

/// Relative path \u{2192} (mode, mtime in ns, content).
type Tree = BTreeMap<PathBuf, (u32, i64, Vec<u8>)>;

/// Every file and directory under `root`.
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

/// The preview runs natively (the TS CLI does not exist, so a delegation would fail) and leaves
/// the repo, the home (`~/.navori`) and `NAVORI_BACKUP_ROOT` exactly as they were.
// Covers: R40
#[test]
fn render_without_apply_performs_no_real_operation() -> TestResult {
    let dir = scratch("preview")?;
    let repo = dir.join("repo");
    let home = dir.join("home");
    let backups = dir.join("backups");
    for path in [&repo, &home.join(".navori"), &backups] {
        fs::create_dir_all(path)?;
    }
    fs::write(
        repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","gitignoreHarness":"full","unknownKey":1}"#,
    )?;
    fs::write(
        repo.join("package.json"),
        r#"{"scripts":{"fmt":"prettier --write ."}}"#,
    )?;
    fs::write(repo.join(".gitignore"), "node_modules/\n")?;
    fs::write(
        home.join(".navori/registry.json"),
        r#"{"repos":[{"path":"/elsewhere","name":"old"}]}"#,
    )?;
    let before = [snapshot(&repo)?, snapshot(&home)?, snapshot(&backups)?];
    let run = |args: &[&str]| {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("NAVORI_BACKUP_ROOT", &backups)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    };
    for args in [
        &["render"][..],
        &["render", "--dry-run"],
        &["render", "--json"],
        &["render", "--apply", "--dry-run"],
    ] {
        let out = run(args)?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(0), "{args:?}: {stdout}");
        assert!(stdout.contains("(embedded)"), "{args:?}: {stdout}");
        assert!(stdout.contains(".prettierignore"), "{args:?}: {stdout}");
        // `readConfig` runs twice in the TS command, and warns on each read.
        let stderr = String::from_utf8(out.stderr)?;
        assert_eq!(stderr.matches("unknownKey").count(), 2, "{stderr}");
    }
    let after = [snapshot(&repo)?, snapshot(&home)?, snapshot(&backups)?];
    assert_eq!(before, after);

    // With the registry name in step, the apply is native and writes the repo and its backups
    // only.
    let canonical = fs::canonicalize(&repo)?;
    let registry = |name: &str| {
        fs::write(
            home.join(".navori/registry.json"),
            format!(r#"{{"repos":[{{"path":{canonical:?},"name":"{name}"}}]}}"#),
        )
    };
    registry("demo")?;
    let home_before = snapshot(&home)?;
    let out = run(&["render", "--apply"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("core: (embedded)"), "{stdout}");
    assert!(stdout.contains("Done"), "{stdout}");
    assert!(repo.join("CLAUDE.md").is_file());
    assert!(
        !snapshot(&backups)?.is_empty(),
        "the hand-written .gitignore is backed up"
    );
    assert_eq!(home_before, snapshot(&home)?);

    // Under another name `refreshRepoName` rewrites the cached name and the apply stays native.
    registry("old")?;
    let out = run(&["render", "--apply"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("core: (embedded)"), "{stdout}");
    let rewritten = fs::read_to_string(home.join(".navori/registry.json"))?;
    assert!(rewritten.contains(r#""name": "demo""#), "{rewritten}");
    Ok(())
}

/// #2129: a project `permissions.allow` rule that clashes with the autonomy doctrine stops
/// `render --apply` before anything is written; the preview exits 0 and says what would happen.
#[test]
fn render_refuses_a_clashing_permission_rule_and_writes_nothing() -> TestResult {
    let dir = scratch("permission-clash")?;
    let repo = dir.join("repo");
    let home = dir.join("home");
    let backups = dir.join("backups");
    for path in [&repo, &home.join(".navori"), &backups] {
        fs::create_dir_all(path)?;
    }
    fs::write(
        repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","gitignoreHarness":"full","permissions":{"allow":["Bash(gh pr merge *)","Bash(cd *)"]}}"#,
    )?;
    let canonical = fs::canonicalize(&repo)?;
    fs::write(
        home.join(".navori/registry.json"),
        format!(r#"{{"repos":[{{"path":{canonical:?},"name":"demo"}}]}}"#),
    )?;
    let run = |args: &[&str]| {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("NAVORI_BACKUP_ROOT", &backups)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    };
    let before = [snapshot(&repo)?, snapshot(&backups)?];
    let preview = run(&["render"])?;
    assert_eq!(preview.status.code(), Some(0), "{preview:?}");
    let stderr = String::from_utf8(preview.stderr)?;
    assert!(stderr.contains("render --apply would refuse"), "{stderr}");
    assert!(stderr.contains("Bash(gh pr merge *)"), "{stderr}");
    let apply = run(&["render", "--apply"])?;
    assert_eq!(apply.status.code(), Some(1), "{apply:?}");
    let text = format!(
        "{}{}",
        String::from_utf8(apply.stdout)?,
        String::from_utf8(apply.stderr)?
    );
    for needle in [
        "permissions.allow",
        "Bash(gh pr merge *)",
        "Bash(gh pr merge*)",
        "navori merge",
    ] {
        assert!(text.contains(needle), "{needle}: {text}");
    }
    assert_eq!(before, [snapshot(&repo)?, snapshot(&backups)?]);
    Ok(())
}

/// With `claude` among the engines, `render`, `sync --dry-run` and `remove` stay native: the
/// decoy TS CLI (exit 97, writes a marker) never runs.
#[test]
fn claude_commands_never_hand_the_run_to_the_ts() -> TestResult {
    let dir = scratch("claude-native")?;
    let decoy = dir.join("decoy.sh");
    fs::write(&decoy, "#!/bin/sh\necho hit > \"$MARKER\"\nexit 97\n")?;
    fs::set_permissions(&decoy, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    for (label, args) in [
        ("render", &["render"][..]),
        ("sync", &["sync", "--dry-run"]),
        ("remove", &["remove", "tgrep", "--yes"]),
    ] {
        let case = dir.join(label);
        let repo = case.join("repo");
        let home = case.join("home");
        let backups = case.join("backups");
        let marker = case.join("marker");
        for path in [&repo, &home.join(".navori"), &backups] {
            fs::create_dir_all(path)?;
        }
        fs::write(
            repo.join("navori.config.json"),
            r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#,
        )?;
        let canonical = fs::canonicalize(&repo)?;
        fs::write(
            home.join(".navori/registry.json"),
            format!(r#"{{"repos":[{{"path":{canonical:?},"name":"demo"}}]}}"#),
        )?;
        let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("NAVORI_BACKUP_ROOT", &backups)
            .env("MARKER", &marker)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(0), "{label}: {stdout}");
        assert!(!marker.exists(), "{label} handed the run to the TS");
    }
    Ok(())
}

/// A repo for the `project.localSkills` tests: a config with `engines` and `ids` declared and no
/// home registry.
struct LocalSkills {
    repo: PathBuf,
    home: PathBuf,
    backups: PathBuf,
}

impl LocalSkills {
    fn new(name: &str, engines: &str, ids: &str) -> Result<Self, Box<dyn Error>> {
        let dir = scratch(name)?;
        let world = Self {
            repo: dir.join("repo"),
            home: dir.join("home"),
            backups: dir.join("backups"),
        };
        for path in [&world.repo, &world.home, &world.backups] {
            fs::create_dir_all(path)?;
        }
        fs::write(
            world.repo.join("navori.config.json"),
            format!(
                r#"{{"name":"demo","preset":"custom","engines":{engines},"language":"en","project":{{"localSkills":{ids}}}}}"#
            ),
        )?;
        Ok(world)
    }

    fn source(&self, id: &str, text: &str) -> TestResult {
        let dir = self.repo.join(".claude/skills").join(id);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("SKILL.md"), text)?;
        Ok(())
    }

    fn run(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", &self.backups)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    }
}

/// A `project.localSkills` id with no source under `.claude/skills/<id>/` is `missing`: with Claude
/// and Codex together the render stays native (exit 0), names it once and writes no pointer.
#[test]
fn a_missing_local_skill_with_codex_is_a_warning_not_a_stop() -> TestResult {
    let world = LocalSkills::new(
        "local-skill-missing",
        r#"["claude","codex"]"#,
        r#"["ghost"]"#,
    )?;
    let out = world.run(&["render", "--dry-run"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout.matches("Project-local skill 'ghost'").count(),
        1,
        "{stdout}"
    );
    assert!(!world.repo.join(".agents/skills/ghost").exists());
    Ok(())
}

/// The Codex `config.toml` read check `rust-tree.test.ts` kept in TS: the file a codex render
/// writes parses as TOML and carries a non-empty `hooks` table.
// Covers: R19
#[test]
fn the_codex_config_toml_a_render_writes_parses_with_a_hooks_table() -> TestResult {
    let world = LocalSkills::new("codex-config-toml", r#"["codex"]"#, "[]")?;
    let out = world.run(&["render", "--apply"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    let text = fs::read_to_string(world.repo.join(".codex/config.toml"))?;
    let config: toml::Table = text.parse()?;
    let hooks = config
        .get("hooks")
        .and_then(toml::Value::as_table)
        .ok_or("no [hooks] table in .codex/config.toml")?;
    assert!(!hooks.is_empty(), "{text}");
    Ok(())
}

/// Without Claude the missing-skill warning lands on the first extra engine (codex here), once.
#[test]
fn a_missing_local_skill_without_claude_is_named_once_on_the_first_engine() -> TestResult {
    let world = LocalSkills::new("local-skill-missing-codex", r#"["codex"]"#, r#"["ghost"]"#)?;
    let out = world.run(&["render"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout.matches("Project-local skill 'ghost'").count(),
        1,
        "{stdout}"
    );
    Ok(())
}

/// `emit`: a source that exists gets the `.agents/skills/<id>/SKILL.md` pointer (and the
/// `agents/openai.yaml` sidecar when the source is manual-only); removing the id prunes both.
#[test]
fn an_existing_local_skill_with_codex_gets_a_pointer_and_a_sidecar() -> TestResult {
    let world = LocalSkills::new("local-skill-emit", r#"["codex"]"#, r#"["alpha"]"#)?;
    world.source(
        "alpha",
        "---\nname: alpha\ndescription: Use for alpha\ndisable-model-invocation: true\n---\nbody\n",
    )?;
    let out = world.run(&["render", "--apply"])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stdout)?
    );
    let pointer = fs::read_to_string(world.repo.join(".agents/skills/alpha/SKILL.md"))?;
    assert!(pointer.contains("id=\"alpha-local-pointer\""), "{pointer}");
    assert!(pointer.contains("maintained in `.claude/skills/alpha/SKILL.md`"));
    let sidecar = fs::read_to_string(world.repo.join(".agents/skills/alpha/agents/openai.yaml"))?;
    assert!(
        sidecar.contains("allow_implicit_invocation: false"),
        "{sidecar}"
    );

    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"en"}"#,
    )?;
    let out = world.run(&["render", "--apply"])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8(out.stdout)?
    );
    assert!(!world.repo.join(".agents/skills/alpha/SKILL.md").exists());
    assert!(
        !world
            .repo
            .join(".agents/skills/alpha/agents/openai.yaml")
            .exists()
    );
    Ok(())
}

/// `foreign`: a destination that is not navori's pointer is never written, never pruned, and the
/// render says so.
#[test]
fn a_foreign_local_skill_pointer_is_left_alone_with_a_warning() -> TestResult {
    let world = LocalSkills::new("local-skill-foreign", r#"["codex"]"#, r#"["alpha"]"#)?;
    world.source("alpha", "---\nname: alpha\n---\n")?;
    let dest = world.repo.join(".agents/skills/alpha");
    fs::create_dir_all(&dest)?;
    fs::write(dest.join("SKILL.md"), "# mine\n")?;
    let out = world.run(&["render", "--apply"])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains(".agents/skills/alpha/SKILL.md"), "{stdout}");
    assert_eq!(fs::read_to_string(dest.join("SKILL.md"))?, "# mine\n");
    Ok(())
}

const PLUGIN_SCRIPT: &str = ".codex/scripts/guard-search-routing.sh";
const PLUGIN_CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;

/// A codex repo with the `tgrep` plugin, rendered once, so its guard script is navori's.
fn plugin_script_world(name: &str) -> Result<LocalSkills, Box<dyn Error>> {
    let world = LocalSkills::new(name, r#"["codex"]"#, "[]")?;
    fs::write(world.repo.join("navori.config.json"), PLUGIN_CONFIG)?;
    let out = world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(0), "setup render");
    assert!(world.repo.join(PLUGIN_SCRIPT).exists());
    Ok(world)
}

/// Case 2 of #2081: a plugin script that is not navori's is kept, byte for byte, with a visible
/// warning naming it; the rest of the harness still renders, and neither a non-interactive
/// `sync` nor `--prune` ever writes over or deletes it.
#[test]
fn a_plugin_script_navori_does_not_own_is_kept_with_a_warning() -> TestResult {
    let world = LocalSkills::new("plugin-script-foreign", r#"["codex"]"#, "[]")?;
    fs::write(world.repo.join("navori.config.json"), PLUGIN_CONFIG)?;
    let scripts = world.repo.join(".codex/scripts");
    fs::create_dir_all(&scripts)?;
    fs::write(world.repo.join(PLUGIN_SCRIPT), "#!/bin/sh\necho mine\n")?;
    for args in [
        &["render", "--apply"][..],
        &["sync", "--apply"],
        &["render", "--apply", "--prune"],
    ] {
        let out = world.run(args)?;
        let (stdout, stderr) = (
            String::from_utf8(out.stdout)?,
            String::from_utf8(out.stderr)?,
        );
        assert_eq!(out.status.code(), Some(0), "{args:?}: {stdout}{stderr}");
        assert!(
            stdout.contains(PLUGIN_SCRIPT) || stderr.contains(PLUGIN_SCRIPT),
            "{args:?} does not name the kept script: {stdout}{stderr}"
        );
        assert_eq!(
            fs::read_to_string(world.repo.join(PLUGIN_SCRIPT))?,
            "#!/bin/sh\necho mine\n",
            "{args:?} touched a foreign script"
        );
    }
    assert!(
        world.repo.join(".codex/config.toml").exists(),
        "the rest still renders"
    );
    Ok(())
}

/// A rendered plugin script whose block was edited by hand is kept with a warning; a `newer`
/// one stays the downgrade skip (the anti-rollback guard is untouched).
#[test]
fn an_edited_or_newer_plugin_script_is_kept() -> TestResult {
    let world = plugin_script_world("plugin-script-edited")?;
    let path = world.repo.join(PLUGIN_SCRIPT);
    let rendered = fs::read_to_string(&path)?;
    let edited = rendered.replacen(
        "\n# navori:managed end",
        "\necho edited\n# navori:managed end",
        1,
    );
    assert_ne!(edited, rendered);
    fs::write(&path, &edited)?;
    let out = world.run(&["render", "--apply"])?;
    let (stdout, stderr) = (
        String::from_utf8(out.stdout)?,
        String::from_utf8(out.stderr)?,
    );
    assert_eq!(out.status.code(), Some(0), "{stdout}{stderr}");
    assert!(
        stdout.contains(PLUGIN_SCRIPT) || stderr.contains(PLUGIN_SCRIPT),
        "{stdout}{stderr}"
    );
    assert_eq!(fs::read_to_string(&path)?, edited);

    let newer = rendered.replacen("version=\"0.", "version=\"99.", 1);
    assert_ne!(newer, rendered);
    fs::write(&path, &newer)?;
    let out = world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(&path)?,
        newer,
        "a newer navori's script is never downgraded"
    );
    Ok(())
}

/// `render --apply --prune` over a dropped Pi: every stop is decided while planning, before the
/// first delete. Here a `constructor` model (left to the TS) stops the render (exit 69) while a Pi
/// file that IS navori's waits to be pruned: nothing is deleted, backed up or rewritten.
#[test]
fn a_stop_while_planning_a_prune_leaves_the_tree_byte_identical() -> TestResult {
    let world = LocalSkills::new("prune-stop", r#"["codex"]"#, "[]")?;
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["codex"],"language":"en","models":{"codexProfiles":{"implementer":{"model":"constructor"}}}}"#,
    )?;
    let pi = world.repo.join(".pi/extensions");
    fs::create_dir_all(&pi)?;
    fs::write(
        pi.join("navori.ts"),
        navori_core::render::pi_owned::serialize_pi_source("export {};\n"),
    )?;
    let before = snapshot(&world.repo)?;
    let backups = snapshot(&world.backups)?;
    let out = world.run(&["render", "--apply", "--prune"])?;
    let stderr = String::from_utf8(out.stderr)?;
    assert_eq!(out.status.code(), Some(69), "{stderr}");
    assert!(stderr.contains("Nothing was written."), "{stderr}");
    assert_eq!(before, snapshot(&world.repo)?, "a stop must not delete");
    assert_eq!(backups, snapshot(&world.backups)?, "nor back anything up");
    Ok(())
}

/// Disabling Pi prunes the Pi files that are navori's and spares the rest, with a backup first.
#[test]
fn disabling_pi_prunes_only_what_pi_ownership_says_is_navoris() -> TestResult {
    let world = LocalSkills::new("prune-pi", r#"["claude"]"#, "[]")?;
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#,
    )?;
    let ext = world.repo.join(".pi/extensions");
    fs::create_dir_all(&ext)?;
    fs::write(
        ext.join("navori.ts"),
        navori_core::render::pi_owned::serialize_pi_source("export {};\n"),
    )?;
    fs::write(world.repo.join(".pi/settings.json"), "{\"theme\":\"dark\"}")?;
    let preview = world.run(&["render", "--prune", "--json"])?;
    assert_eq!(preview.status.code(), Some(0), "{preview:?}");
    assert!(ext.join("navori.ts").exists(), "a preview deletes nothing");
    let json: serde_json::Value = serde_json::from_slice(&preview.stdout)?;
    assert_eq!(
        json["prunedEngineOutputs"],
        serde_json::json!([".pi/extensions/navori.ts"])
    );
    let applied = world.run(&["render", "--apply", "--prune", "--json"])?;
    assert_eq!(applied.status.code(), Some(0), "{applied:?}");
    assert!(!ext.join("navori.ts").exists());
    assert!(
        world.repo.join(".pi/settings.json").exists(),
        "foreign stays"
    );
    assert!(
        fs::read_dir(&world.backups)?.next().is_some(),
        "the delete was backed up first"
    );
    Ok(())
}

/// A Pi project whose `.pi/mcp.json` does not parse renders natively: the diagnostics warn with
/// the path only (never the file's content, which a parser message could quote) and read it as
/// absent, and the file itself is left untouched.
#[test]
fn a_malformed_pi_mcp_json_warns_without_echoing_it_and_stays_untouched() -> TestResult {
    let world = LocalSkills::new("pi-mcp-malformed", r#"["pi"]"#, "[]")?;
    fs::write(
        world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["pi"],"language":"en","plugins":{"engram":{"enabled":true}}}"#,
    )?;
    let agent_dir = world.home.join("pi-agent");
    fs::create_dir_all(&agent_dir)?;
    fs::create_dir_all(world.repo.join(".pi"))?;
    let mcp = world.repo.join(".pi/mcp.json");
    let broken = r#"{"mcpServers": {"engram": SECRET-SENTINEL oops"#;
    fs::write(&mcp, broken)?;
    let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
        .args(["render", "--apply"])
        .current_dir(&world.repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &world.home)
        .env("PI_CODING_AGENT_DIR", &agent_dir)
        .env("NAVORI_BACKUP_ROOT", &world.backups)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?;
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{all}");
    assert!(all.contains("Could not read"), "{all}");
    assert!(all.contains("mcp.json; check its JSON."), "{all}");
    assert!(all.contains("pi mcp add engram"), "{all}");
    assert!(!all.contains("SECRET-SENTINEL"), "{all}");
    assert_eq!(fs::read_to_string(&mcp)?, broken);
    Ok(())
}

/// `runRenderCore` answers a directory without a config (`config-missing`) and a `--cwd` that is
/// not there (`directory-missing`) itself: exit 1, the intro first in text, and a JSON line with
/// the stable `reason`. Never the unmodeled stop.
#[test]
fn a_missing_config_or_directory_is_answered_not_stopped() -> TestResult {
    let world = LocalSkills::new("missing-target", r#"["claude"]"#, "[]")?;
    fs::remove_file(world.repo.join("navori.config.json"))?;
    let path = world.repo.display().to_string();
    let json = world.run(&["render", "--json"])?;
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    assert_eq!(
        String::from_utf8_lossy(&json.stdout),
        format!(
            "{{\"command\":\"render\",\"ok\":false,\"reason\":\"config-missing\",\"detail\":\"No navori.config.json at {path}/navori.config.json\"}}\n"
        )
    );
    let text = world.run(&["render"])?;
    assert_eq!(text.status.code(), Some(1), "{text:?}");
    let out = String::from_utf8_lossy(&text.stdout);
    assert!(out.contains("navori render"), "{out}");
    assert!(
        out.contains(&format!(
            "No navori.config.json at {path}/navori.config.json"
        )),
        "{out}"
    );
    let gone = world.run(&["render", "--json", "--cwd", "nope"])?;
    assert_eq!(gone.status.code(), Some(1), "{gone:?}");
    let body = String::from_utf8_lossy(&gone.stdout);
    assert!(body.contains(r#""reason":"directory-missing""#), "{body}");
    Ok(())
}

/// A config `readConfig` throws on (not JSON, a schema failure such as `engines: []`) is answered
/// as `config-invalid`, exit 1, nothing written: the JSON keys and their order and the intro of
/// the text report are the TS's; only the detail sentence is the port's own.
#[test]
fn an_invalid_config_is_answered_as_config_invalid_and_writes_nothing() -> TestResult {
    // The oracle masks `detail` (`config-invalid-detail`), so the cause is pinned here.
    for (body, cause) in [
        ("{bad", "JSON inválido"),
        (
            r#"{"name":"x","preset":"custom","engines":[]}"#,
            "el campo `engines`",
        ),
        (r#"["not an object"]"#, "la raíz debe ser un objeto"),
        (
            r#"{"name":"x","preset":"custom","engines":["claude"],"harness":{"leader":true}}"#,
            "clave retirada `harness.leader`",
        ),
    ] {
        let world = LocalSkills::new("invalid-config", r#"["claude"]"#, "[]")?;
        fs::write(world.repo.join("navori.config.json"), body)?;
        let before = snapshot(&world.repo)?;
        let json = world.run(&["render", "--json"])?;
        assert_eq!(json.status.code(), Some(1), "{body}: {json:?}");
        let text = String::from_utf8(json.stdout)?;
        let path = world.repo.join("navori.config.json");
        let prefix = r#"{"command":"render","ok":false,"reason":"config-invalid","detail":""#;
        assert!(text.starts_with(prefix), "{body}: {text}");
        assert!(
            text.contains(&path.display().to_string()) && text.ends_with("\"}\n"),
            "{body}: {text}"
        );
        assert!(
            text.contains(cause),
            "{body}: the detail names {cause}: {text}"
        );
        for args in [
            &["render"][..],
            &["render", "--apply"],
            &["render", "--apply", "--json"],
        ] {
            let out = world.run(args)?;
            assert_eq!(out.status.code(), Some(1), "{body} {args:?}: {out:?}");
        }
        let human = String::from_utf8(world.run(&["render"])?.stdout)?;
        assert!(
            human.starts_with("┌  navori render\n└  "),
            "{body}: {human}"
        );
        assert!(
            human.contains(cause),
            "{body}: the message names {cause}: {human}"
        );
        assert_eq!(snapshot(&world.repo)?, before, "{body}: tree untouched");
    }
    Ok(())
}

/// A `navori.config.json` that exists but cannot be read (here a directory) is `readConfig`'s
/// "Cannot read": `config-invalid`, exit 1, naming the cause, nothing written.
#[test]
fn an_unreadable_config_is_answered_as_config_invalid() -> TestResult {
    let world = LocalSkills::new("unreadable-config", r#"["claude"]"#, "[]")?;
    fs::remove_file(world.repo.join("navori.config.json"))?;
    fs::create_dir(world.repo.join("navori.config.json"))?;
    let before = snapshot(&world.repo)?;
    let json = world.run(&["render", "--json"])?;
    assert_eq!(json.status.code(), Some(1), "{json:?}");
    let text = String::from_utf8(json.stdout)?;
    assert!(
        text.starts_with(r#"{"command":"render","ok":false,"reason":"config-invalid","detail":""#),
        "{text}"
    );
    assert!(text.contains("no se puede leer"), "{text}");
    let human = String::from_utf8(world.run(&["render"])?.stdout)?;
    assert!(human.starts_with("┌  navori render\n└  "), "{human}");
    assert!(human.contains("no se puede leer"), "{human}");
    assert_eq!(snapshot(&world.repo)?, before, "tree untouched");
    Ok(())
}

/// `preparePiEngine` refuses a Pi parent that is a symlink (dangling or not) before any engine
/// writes: exit 1, empty stdout, the TS message on stderr, and the tree byte-identical, even
/// with another engine in the same render.
#[test]
fn a_symlinked_pi_parent_is_refused_before_any_write() -> TestResult {
    for (link, name) in [(".pi", ".pi"), (".pi/agents", ".pi/agents")] {
        let world = LocalSkills::new("pi-parent-symlink", r#"["claude"]"#, "[]")?;
        fs::write(
            world.repo.join("navori.config.json"),
            r#"{"name":"demo","preset":"custom","engines":["claude","pi"],"language":"en"}"#,
        )?;
        let target = world.repo.join("missing-pi");
        let at = world.repo.join(link);
        if let Some(parent) = at.parent() {
            fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink(&target, &at)?;
        let before = snapshot(&world.repo)?;
        let out = world.run(&["render", "--apply", "--json"])?;
        assert_eq!(out.status.code(), Some(1), "{name}: {out:?}");
        assert!(out.stdout.is_empty(), "{name}: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim_end(),
            format!("Error: Pi resource parent is a symlink: {name}")
        );
        assert_eq!(snapshot(&world.repo)?, before, "{name}: tree untouched");
        assert!(!target.exists(), "{name}: the link target stays missing");
    }
    Ok(())
}

/// `refreshRepoName`'s pre-check: only an entry for this very repo under another name rewrites
/// the registry; an absent, foreign or malformed registry never does.
// Covers: R47
#[test]
fn only_a_stale_name_in_the_registry_needs_a_refresh() -> TestResult {
    let dir = scratch("registry")?;
    let repo = dir.join("repo");
    let home = dir.join("home");
    fs::create_dir_all(&repo)?;
    fs::create_dir_all(home.join(".navori"))?;
    let path = fs::canonicalize(&repo)?;
    let needs = |body: Option<String>| -> Result<bool, Box<dyn Error>> {
        let file = home.join(".navori/registry.json");
        match body {
            Some(text) => fs::write(&file, text)?,
            None => {
                let _ = fs::remove_file(&file);
            }
        }
        Ok(registry_needs_refresh(&home, &repo, Some("demo")))
    };
    let entry = |name: &str| format!(r#"{{"repos":[{{"path":{path:?}{name}}}]}}"#);
    assert!(!needs(None)?);
    assert!(!needs(Some(entry(r#","name":"demo""#)))?);
    assert!(needs(Some(entry(r#","name":"old""#)))?);
    assert!(needs(Some(entry("")))?);
    assert!(!needs(Some(
        r#"{"repos":[{"path":"/elsewhere","name":"old"}]}"#.to_owned()
    ))?);
    // `RegistrySchema` rejects the whole file, which then reads as empty.
    assert!(!needs(Some(entry(r#","name":null"#)))?);
    assert!(!needs(Some("not json".to_owned()))?);
    assert!(!needs(Some(r#"{"repos":{}}"#.to_owned()))?);
    Ok(())
}

/// A skill trigger cut at `TRIGGER_MAX - 1` UTF-16 units lands inside a surrogate pair. The prose
/// engines write U+FFFD there, so the second `render --apply` finds every file as it left it: no
/// write, no backup, an up-to-date summary. The TS reports the same files as `updated` on every
/// render (#1750, a known difference of the oracle with Rust as the correct side).
#[test]
fn a_trigger_cut_inside_a_surrogate_pair_renders_unchanged_the_second_time() -> TestResult {
    let dir = scratch("surrogate-cut")?;
    let repo = dir.join("repo");
    let home = dir.join("home");
    let backups = dir.join("backups");
    let skills = repo.join(".navori/presets/emoji/skills");
    for path in [&skills, &home.join(".navori"), &backups] {
        fs::create_dir_all(path)?;
    }
    fs::write(
        repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"emoji","engines":["agents-md","cursor","copilot"],"language":"en","gitignoreHarness":"full"}"#,
    )?;
    fs::write(
        repo.join(".navori/presets/emoji/emoji.json"),
        r#"{"id":"emoji","displayName":"Emoji","extends":"core","extras":{"managed":[],"agents":[],"skills":[{"id":"emoji-skill","relPath":"skills/emoji-skill.md","destRelPath":".claude/skills/emoji-skill/SKILL.md"}],"hooks":[]}}"#,
    )?;
    let lead = "a".repeat(118);
    fs::write(
        skills.join("emoji-skill.md"),
        format!("---\nname: emoji-skill\ndescription: {lead}\u{1F600}\u{1F600}\n---\n\nBody.\n"),
    )?;
    let run = || {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(["render", "--apply"])
            .current_dir(&repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("NAVORI_BACKUP_ROOT", &backups)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    };
    let first = run()?;
    let stdout = String::from_utf8(first.stdout)?;
    assert_eq!(first.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("core: (embedded)"), "{stdout}");
    let agents = fs::read_to_string(repo.join("AGENTS.md"))?;
    assert!(
        agents.contains(&format!("· {lead}\u{FFFD}\u{2026}")),
        "{agents}"
    );

    let before = [snapshot(&repo)?, snapshot(&backups)?];
    let second = run()?;
    let stdout = String::from_utf8(second.stdout)?;
    assert_eq!(second.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("core: (embedded)"), "{stdout}");
    assert!(!stdout.contains("(updated)"), "{stdout}");
    assert!(!stdout.contains("Backup:"), "{stdout}");
    assert_eq!(before, [snapshot(&repo)?, snapshot(&backups)?]);
    Ok(())
}

/// A rendered `claude` repo (with `tgrep`, so `.claude/hooks` has files) next to a home whose
/// registry is in step and a decoy TS CLI that records any invocation in `marker`.
struct Fixture {
    repo: PathBuf,
    home: PathBuf,
    backups: PathBuf,
    decoy: PathBuf,
    marker: PathBuf,
}

impl Fixture {
    fn rendered(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = scratch(name)?;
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
        fs::write(
            fixture.repo.join("navori.config.json"),
            r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#,
        )?;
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

    /// Wraps `rel`'s content (or `content` when given) in a conflict triple.
    fn conflict(&self, rel: &str, content: Option<&str>) -> TestResult {
        let path = self.repo.join(rel);
        let body = match content {
            Some(text) => text.to_owned(),
            None => fs::read_to_string(&path)?,
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(
            path,
            format!("<<<<<<< HEAD\n{body}\n=======\ntheirs\n>>>>>>> branch\n"),
        )?;
        Ok(())
    }

    /// Repo, home and backups together.
    fn state(&self) -> Result<[Tree; 3], Box<dyn Error>> {
        Ok([
            snapshot(&self.repo)?,
            snapshot(&self.home)?,
            snapshot(&self.backups)?,
        ])
    }

    /// Asserts the refusal of #1660: exit 1, nothing written, no TS, and returns stdout.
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

/// A conflict in a rendered native hook is refused by every mode, `--force` and a colored
/// (TTY-like) run included; the JSON names the file and its line.
// Covers: #1660
#[test]
fn conflict_markers_refuse_render_before_any_write() -> TestResult {
    let fixture = Fixture::rendered("conflict-hook")?;
    let hook = fs::read_dir(fixture.repo.join(".claude/hooks"))?
        .filter_map(Result::ok)
        .find(|entry| entry.path().is_file())
        .ok_or("no rendered hook")?
        .file_name();
    let rel = format!(".claude/hooks/{}", hook.to_string_lossy());
    fixture.conflict(&rel, None)?;

    let stdout = fixture.assert_refused(&["render", "--json"], &[])?;
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let parsed = navori_core::js_json::parse(stdout.trim()).ok_or("not JSON")?;
    let navori_core::js_json::JsValue::Object(root) = parsed else {
        return Err("not an object".into());
    };
    let text = |key: &str| match root.get(key) {
        Some(navori_core::js_json::JsValue::String(s)) => s.to_rust(),
        _ => None,
    };
    assert_eq!(text("command").as_deref(), Some("render"));
    assert_eq!(text("reason").as_deref(), Some("conflict-markers"));
    assert!(
        text("detail").is_some_and(|d| d.contains("with git") && !d.contains("rebase-rerender"))
    );
    assert!(stdout.contains(r#""ok":false"#), "{stdout}");
    assert!(
        stdout.contains(&format!(r#""files":[{{"path":"{rel}","line":1}}]"#)),
        "{stdout}"
    );

    for args in [
        &["render", "--apply"][..],
        &["render", "--apply", "--force"],
        &["render"],
    ] {
        let stdout = fixture.assert_refused(args, &[("NO_COLOR", "1")])?;
        assert!(stdout.contains(&format!("{rel}:1")), "{args:?}: {stdout}");
        assert!(stdout.contains("with git"), "{stdout}");
        assert!(!stdout.contains("rebase-rerender"), "{stdout}");
    }
    // A terminal or FORCE_COLOR used to delegate to the TS: now it is refused first.
    fixture.assert_refused(&["render", "--apply"], &[("FORCE_COLOR", "1")])?;
    fixture.assert_refused(
        &["render", "--json", "--apply", "--force"],
        &[("FORCE_COLOR", "1")],
    )?;
    Ok(())
}

/// Outside a managed block (CLAUDE.md) and in an ignore file the triple is refused too.
#[test]
fn conflict_markers_in_user_text_and_ignore_files_are_refused() -> TestResult {
    for (label, rel, content) in [
        ("user-text", "CLAUDE.md", None),
        ("ignore", ".gitignore", Some("node_modules/")),
    ] {
        let fixture = Fixture::rendered(&format!("conflict-{label}"))?;
        fixture.conflict(rel, content)?;
        let stdout = fixture.assert_refused(&["render", "--apply"], &[("NO_COLOR", "1")])?;
        assert!(stdout.contains(&format!("{rel}:1")), "{label}: {stdout}");
    }
    Ok(())
}

/// A user skill documenting a conflict inside a fenced block is not refused; the same triple
/// outside a fence is.
#[test]
fn conflict_markers_inside_a_fenced_block_of_a_user_skill_are_not_refused() -> TestResult {
    let triple = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch";
    let rel = ".claude/skills/x/SKILL.md";

    let fenced = Fixture::rendered("conflict-fenced")?;
    let path = fenced.repo.join(rel);
    fs::create_dir_all(path.parent().ok_or("no parent")?)?;
    fs::write(&path, format!("# x\n\n```\n{triple}\n```\n"))?;
    let out = fenced.run(&["render", "--json"], &[("NO_COLOR", "1")])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(!stdout.contains("conflict-markers"), "{stdout}");

    let bare = Fixture::rendered("conflict-unfenced")?;
    let path = bare.repo.join(rel);
    fs::create_dir_all(path.parent().ok_or("no parent")?)?;
    fs::write(&path, format!("# x\n\n{triple}\n"))?;
    let stdout = bare.assert_refused(&["render", "--json"], &[("NO_COLOR", "1")])?;
    assert!(
        stdout.contains(rel) && stdout.contains(r#""line":3"#),
        "{stdout}"
    );
    Ok(())
}

/// A clean rendered repo keeps its behavior: preview and apply are native and exit 0.
#[test]
fn conflict_markers_absent_leaves_render_unchanged() -> TestResult {
    let fixture = Fixture::rendered("conflict-clean")?;
    for args in [
        &["render"][..],
        &["render", "--json"],
        &["render", "--apply"],
    ] {
        let out = fixture.run(args, &[("NO_COLOR", "1")])?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
    }
    assert!(!fixture.marker.exists());
    Ok(())
}

/// A6: `.claude/settings.json` and `.mcp.json` are scanned. Before the fix the base `render` never
/// looked at them: a triple inside either was kept as user data (or handed to the TS) and the run
/// exited 0 / delegated; now both are refused like any managed file.
#[test]
fn conflict_markers_json() -> TestResult {
    for rel in [".claude/settings.json", ".mcp.json"] {
        let fixture = Fixture::rendered(&format!("conflict-json{}", rel.replace(['/', '.'], "-")))?;
        fixture.conflict(rel, Some("{}"))?;
        let stdout = fixture.assert_refused(&["render", "--json"], &[])?;
        assert!(
            stdout.contains(r#""reason":"conflict-markers""#),
            "{stdout}"
        );
        assert!(
            stdout.contains(&format!(r#""path":"{rel}","line":1"#)),
            "{stdout}"
        );
        fixture.assert_refused(&["render", "--apply", "--force"], &[("NO_COLOR", "1")])?;
    }
    Ok(())
}

/// Presentation does not decide the route: `FORCE_COLOR` and a non-empty `CI` (stdout a pipe)
/// used to hand `render` to the TS. Now the decoy never runs, the exit is 0 and the report and
/// the tree are those of the plain pipe (#1960).
#[test]
fn force_color_and_ci_do_not_delegate_render() -> TestResult {
    let plain = Fixture::rendered("presentation-plain")?;
    let plain_out = plain.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
    assert_eq!(plain_out.status.code(), Some(0));
    let report = |out: &std::process::Output, repo: &Path| {
        String::from_utf8_lossy(&out.stdout).replace(&*repo.to_string_lossy(), "<repo>")
    };
    let canonical = |repo: &Path| fs::canonicalize(repo);
    let expected = report(&plain_out, &canonical(&plain.repo)?);
    for (label, env) in [
        ("FORCE_COLOR", ("FORCE_COLOR", "1")),
        ("CI", ("CI", "true")),
    ] {
        let fixture = Fixture::rendered(&format!("presentation-{label}"))?;
        let out = fixture.run(&["render", "--apply"], &[env])?;
        assert_eq!(out.status.code(), Some(0), "{label}");
        assert!(!fixture.marker.exists(), "{label} handed the run to the TS");
        assert_eq!(
            report(&out, &canonical(&fixture.repo)?),
            expected,
            "{label}: report changed"
        );
        assert!(!out.stdout.contains(&0x1b), "{label}: a pipe stays plain");
        let contents = |repo: &Path| -> Result<BTreeMap<PathBuf, Vec<u8>>, Box<dyn Error>> {
            Ok(snapshot(repo)?
                .into_iter()
                .map(|(path, (_, _, content))| (path, content))
                .collect())
        };
        assert_eq!(
            contents(&fixture.repo)?,
            contents(&plain.repo)?,
            "{label}: tree changed"
        );
    }
    Ok(())
}

/// `status` shares the rule: `FORCE_COLOR` and `CI` on a pipe no longer delegate it.
#[test]
fn status_does_not_delegate_for_presentation() -> TestResult {
    let fixture = Fixture::rendered("status-presentation")?;
    for env in [("FORCE_COLOR", "1"), ("CI", "true")] {
        let out = fixture.run(&["status"], &[env])?;
        assert!(!fixture.marker.exists(), "{env:?} handed status to the TS");
        assert_ne!(out.status.code(), Some(97), "{env:?}");
        assert!(!out.stdout.contains(&0x1b), "{env:?}");
    }
    Ok(())
}

/// `TERM=linux` makes the TS draw clack's ASCII glyphs, which `status`'s own `Clack` lacks, so a
/// human `status` delegates; `--json` and any other `TERM` stay native.
#[test]
fn status_with_term_linux_stops_unmodeled_unless_json() -> TestResult {
    let fixture = Fixture::rendered("status-term-linux")?;
    let out = fixture.run(&["status"], &[("TERM", "linux")])?;
    assert!(!fixture.marker.exists(), "TERM=linux reached the TS");
    assert_eq!(out.status.code(), Some(69));
    assert!(String::from_utf8_lossy(&out.stderr).contains("(status). Nothing was written."));

    let out = fixture.run(&["status"], &[("TERM", "xterm")])?;
    assert!(!fixture.marker.exists(), "TERM=xterm delegated");
    assert_ne!(out.status.code(), Some(97));

    let out = fixture.run(&["status", "--json"], &[("TERM", "linux")])?;
    assert!(!fixture.marker.exists(), "--json delegated");
    assert_ne!(out.status.code(), Some(97));
    Ok(())
}

/// `status` of a rendered Claude+Codex repo stays native where the TS dry run degrades to an
/// unknown pending count (a relative `CODEX_HOME`) or reads a broken model catalog as empty; a
/// Codex home `config.toml` that cannot be read is absent (untrusted), not a stop.
#[test]
fn status_with_codex_survives_a_relative_codex_home_and_a_broken_catalog() -> TestResult {
    let fixture = Fixture::rendered("status-codex")?;
    fs::write(
        fixture.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en","models":{"implementer":"sonnet"},"plugins":{"tgrep":{"enabled":true}}}"#,
    )?;
    let out = fixture.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
    assert_eq!(out.status.code(), Some(0), "codex render failed");

    let out = fixture.run(&["status"], &[("CODEX_HOME", "relative/dir")])?;
    assert_ne!(out.status.code(), Some(69));
    assert!(!out.stdout.is_empty());

    fs::create_dir_all(fixture.home.join(".codex"))?;
    fs::write(fixture.home.join(".codex/models_cache.json"), "{ nope")?;
    let out = fixture.run(&["status"], &[])?;
    assert_ne!(out.status.code(), Some(69));
    assert!(!out.stdout.is_empty());

    fs::write(fixture.home.join(".codex/config.toml"), "= broken\n")?;
    let out = fixture.run(&["status"], &[])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(69), "{stderr}");
    assert!(!stderr.contains("not supported"), "{stderr}");
    Ok(())
}

/// A `models_cache.json` this CLI cannot model (a `__proto__` key) is read like a broken one: no
/// slugs, the family fallback, a warning, and no stop (#2081, case 4).
// Divergence: codex-catalog-unmodeled-is-empty
#[test]
fn render_with_an_unmodelable_models_cache_falls_back_with_a_warning() -> TestResult {
    let fixture = Fixture::rendered("codex-catalog-unmodeled")?;
    fs::write(
        fixture.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en","models":{"implementer":"sonnet"}}"#,
    )?;
    fs::create_dir_all(fixture.home.join(".codex"))?;
    let cache = fixture.home.join(".codex/models_cache.json");
    fs::write(
        &cache,
        r#"{"__proto__":{},"models":[{"slug":"gpt-99-luna"}]}"#,
    )?;
    let out = fixture.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("uses JSON this CLI cannot read"),
        "{stdout}{stderr}"
    );
    let agent = fs::read_to_string(fixture.repo.join(".codex/agents/implementer.toml"))?;
    assert!(
        agent.contains("model = \"gpt-6-luna\""),
        "the discarded catalog must not choose a model"
    );
    // The same file without the unmodelable key resolves through the catalog.
    fs::write(&cache, r#"{"models":[{"slug":"gpt-99-luna"}]}"#)?;
    let out = fixture.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
    assert_eq!(out.status.code(), Some(0));
    let agent = fs::read_to_string(fixture.repo.join(".codex/agents/implementer.toml"))?;
    assert!(agent.contains("model = \"gpt-99-luna\""));
    Ok(())
}

/// `doctor` with Codex and a relative `CODEX_HOME`: the TS throws after the intro (exit 1).
#[test]
fn doctor_with_codex_refuses_a_relative_codex_home() -> TestResult {
    let fixture = Fixture::rendered("doctor-codex-relative")?;
    fs::write(
        fixture.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en"}"#,
    )?;
    let out = fixture.run(&["render", "--apply"], &[("NO_COLOR", "1")])?;
    assert_eq!(out.status.code(), Some(0), "codex render failed");
    let out = fixture.run(&["doctor"], &[("CODEX_HOME", "relative/dir")])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("CODEX_HOME must be an absolute path (got 'relative/dir')"),
        "{stderr}"
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("navori doctor"));
    Ok(())
}

/// A workspace path that is a regular file: the TS render refuses it, so `status` degrades the
/// pending count to unknown (exit 0) instead of stopping.
#[test]
fn status_survives_a_workspace_path_that_is_a_regular_file() -> TestResult {
    let fixture = Fixture::rendered("status-ws-file")?;
    fs::write(
        fixture.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"web","path":"apps/web"}],"workspaceHarness":"minimal"}}"#,
    )?;
    fs::create_dir_all(fixture.repo.join("apps"))?;
    fs::write(fixture.repo.join("apps/web"), "not a directory\n")?;
    let out = fixture.run(&["status"], &[("NO_COLOR", "1")])?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(69), "{stderr}");
    assert!(!out.stdout.is_empty());
    Ok(())
}

/// `render` resolves `TERM=linux` itself: native, with the ASCII glyphs and no Unicode ones.
#[test]
fn render_with_term_linux_stays_native_with_ascii_glyphs() -> TestResult {
    let fixture = Fixture::rendered("render-term-linux")?;
    let out = fixture.run(&["render", "--apply"], &[("TERM", "linux")])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(
        !fixture.marker.exists(),
        "TERM=linux handed render to the TS"
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("navori render"), "{text}");
    assert!(
        !text.contains(['\u{2502}', '\u{25c7}', '\u{250c}', '\u{2514}']),
        "Unicode glyphs under TERM=linux: {text}"
    );
    Ok(())
}

// --- render --all (spec 0071) -------------------------------------------------------------------

/// A scratch world for `render --all`: repos under `repos/`, a home with the global registry and a
/// decoy TS CLI that records any invocation in `marker`.
struct All {
    repos: PathBuf,
    home: PathBuf,
    backups: PathBuf,
    decoy: PathBuf,
    marker: PathBuf,
}

const CONFIG: &str = r#"{"name":"NAME","preset":"custom","engines":["claude"],"language":"en"}"#;

impl All {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = fs::canonicalize(scratch(&format!("all-{name}"))?)?;
        let world = Self {
            repos: dir.join("repos"),
            home: dir.join("home"),
            backups: dir.join("backups"),
            decoy: dir.join("decoy.sh"),
            marker: dir.join("marker"),
        };
        for path in [&world.repos, &world.home.join(".navori"), &world.backups] {
            fs::create_dir_all(path)?;
        }
        fs::write(&world.decoy, "#!/bin/sh\necho hit > \"$MARKER\"\nexit 97\n")?;
        fs::set_permissions(
            &world.decoy,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
        Ok(world)
    }

    /// A repo directory `rel` under `repos/` with `config` (`NAME` becomes its last component).
    fn repo(&self, rel: &str, config: Option<&str>) -> Result<PathBuf, Box<dyn Error>> {
        let path = self.repos.join(rel);
        fs::create_dir_all(&path)?;
        if let Some(text) = config {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            fs::write(path.join("navori.config.json"), text.replace("NAME", name))?;
        }
        Ok(path)
    }

    fn registry_file(&self) -> PathBuf {
        self.home.join(".navori/registry.json")
    }

    fn set_registry(&self, text: &str) -> TestResult {
        fs::write(self.registry_file(), text)?;
        Ok(())
    }

    fn registry(&self) -> Result<String, Box<dyn Error>> {
        Ok(fs::read_to_string(self.registry_file())?)
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> std::io::Result<std::process::Output> {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&self.repos)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", &self.backups)
            .env("MARKER", &self.marker)
            .env("NO_COLOR", "1")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
    }

    /// Repos, home and backups together.
    fn state(&self) -> Result<[Tree; 3], Box<dyn Error>> {
        Ok([
            snapshot(&self.repos)?,
            snapshot(&self.home)?,
            snapshot(&self.backups)?,
        ])
    }

    /// Runs `args`, asserts the run stopped as unmodeled (69) before any output or effect.
    fn assert_unmodeled(&self, args: &[&str], env: &[(&str, &str)]) -> TestResult {
        let before = self.state()?;
        let out = self.run(args, env)?;
        assert!(!self.marker.exists(), "{args:?} was handed to the TS");
        assert_eq!(out.status.code(), Some(69), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?} printed before stopping");
        assert_eq!(before, self.state()?, "{args:?} wrote before stopping");
        Ok(())
    }
}

fn entry_json(path: &Path, name: Option<&str>) -> String {
    match name {
        Some(name) => format!(r#"{{"path":{:?},"name":{name:?}}}"#, path.to_string_lossy()),
        None => format!(r#"{{"path":{:?}}}"#, path.to_string_lossy()),
    }
}

fn registry_of(entries: &[String]) -> String {
    format!(r#"{{"repos":[{}]}}"#, entries.join(","))
}

// Covers: R5b
#[test]
fn render_all_makes_an_unplannable_repo_an_error_row_and_runs_the_rest() -> TestResult {
    let world = All::new("unplannable")?;
    let first = world.repo("first", Some(CONFIG))?;
    // Zod-invalid: the native render cannot plan it.
    let middle = world.repo("middle", Some(r#"{"name":"middle"}"#))?;
    let last = world.repo("last", Some(CONFIG))?;
    world.set_registry(&registry_of(&[
        entry_json(&first, Some("first")),
        entry_json(&middle, Some("middle")),
        entry_json(&last, Some("last")),
    ]))?;

    let before = world.state()?;
    let out = world.run(&["render", "--all"], &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert_eq!(before, world.state()?, "a preview wrote something");
    assert!(
        stdout.contains("\u{2717} middle  error  The native render cannot plan"),
        "{stdout}"
    );
    assert!(
        stdout.contains("navori.config.json does not match the config schema"),
        "{stdout}"
    );
    for name in ["first", "last"] {
        assert!(stdout.contains(name), "{stdout}");
        assert!(!stdout.contains(&format!("\u{2717} {name}")), "{stdout}");
    }

    let out = world.run(&["render", "--all", "--apply"], &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(first.join("CLAUDE.md").exists(), "{stdout}");
    assert!(last.join("CLAUDE.md").exists(), "{stdout}");
    assert_eq!(
        fs::read_dir(&middle)?.count(),
        1,
        "the unplannable repo was touched"
    );
    assert!(!world.marker.exists(), "handed to the TS");
    Ok(())
}

// Covers: R5b
#[test]
fn render_all_stops_the_whole_run_only_for_run_wide_causes() -> TestResult {
    let world = All::new("runwide")?;
    let good = world.repo("good", Some(CONFIG))?;
    world.set_registry(&registry_of(&[entry_json(&good, Some("good"))]))?;

    // A corrupt or misshaped registry reads as empty, as in the TS: nothing to render.
    for text in ["not json", r#"{"repos":{}}"#] {
        world.set_registry(text)?;
        let out = world.run(&["render", "--all"], &[])?;
        assert_eq!(out.status.code(), Some(0), "{text}: {out:?}");
        assert!(String::from_utf8(out.stdout)?.contains("No repos registered"));
        assert_eq!(world.registry()?, text, "a preview writes nothing");
    }
    world.set_registry(&registry_of(&[entry_json(&good, Some("good"))]))?;

    // An unusable HOME, and a form of the flags the port does not model.
    world.assert_unmodeled(&["render", "--all"], &[("HOME", "relative/home")])?;
    for args in [
        &["render", "--all=yes"][..],
        &["render", "--all", "--all"],
        &["render", "--all", "--apply=1"],
        &["render", "--all", "extra"],
    ] {
        world.assert_unmodeled(args, &[])?;
    }
    Ok(())
}

// Covers: R3
#[test]
fn render_all_walks_every_repo_and_exits_1_on_a_failed_row() -> TestResult {
    let world = All::new("rows")?;
    let good = world.repo("good", Some(CONFIG))?;
    let gone = world.repos.join("gone");
    let bare = world.repo("bare", None)?;
    world.set_registry(&registry_of(&[
        entry_json(&good, Some("good")),
        entry_json(&gone, None),
        entry_json(&bare, Some("bare")),
    ]))?;
    let before = world.state()?;
    let out = world.run(&["render", "--all"], &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(!world.marker.exists(), "handed to the TS");
    assert_eq!(before, world.state()?, "a preview wrote something");
    assert!(
        stdout.starts_with("\u{250c}  navori render --all\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "3 repo(s) from {} \u{b7} preview (no files touched)",
            world.registry_file().display()
        )),
        "{stdout}"
    );
    assert!(stdout.contains("\u{b7} good  would-write  "), "{stdout}");
    assert!(
        stdout.contains(&format!("\u{2717} {}  missing", gone.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "\u{2717} bare  error  No navori.config.json at {}/navori.config.json",
            bare.display()
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("Done with errors 1/3 ok \u{b7} 1 would change \u{b7} 0 conflict \u{b7} 1 warning \u{b7} 2 failed"),
        "{stdout}"
    );
    Ok(())
}

// Covers: R3
#[test]
fn render_all_applies_the_valid_repos_and_json_is_one_object() -> TestResult {
    let world = All::new("apply-json")?;
    let good = world.repo("good", Some(CONFIG))?;
    let gone = world.repos.join("gone");
    world.set_registry(&registry_of(&[
        entry_json(&good, Some("good")),
        entry_json(&gone, None),
    ]))?;
    let out = world.run(
        &["render", "--all", "--apply", "--json", "--cwd", "/nowhere"],
        &[],
    )?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(!world.marker.exists(), "handed to the TS");
    assert!(
        good.join("CLAUDE.md").is_file(),
        "the valid repo was not rendered"
    );
    let parsed = navori_core::js_json::parse(stdout.trim()).ok_or("not one JSON object")?;
    assert!(matches!(parsed, navori_core::js_json::JsValue::Object(_)));
    assert!(stdout.starts_with("{\n  \"command\": \"render\",\n  \"scope\": \"all\",\n  \"ok\": false,\n  \"mode\": \"apply\","), "{stdout}");
    assert!(stdout.contains("\"status\": \"written\""), "{stdout}");
    assert!(stdout.contains("\"status\": \"missing\""), "{stdout}");
    assert!(stdout.contains("\"failed\": 1"), "{stdout}");
    assert!(stdout.ends_with("}\n"), "{stdout}");
    Ok(())
}

// Covers: R4
#[test]
fn render_all_verbose_lists_each_changed_block_under_its_repo() -> TestResult {
    let world = All::new("verbose")?;
    let good = world.repo("good", Some(CONFIG))?;
    world.set_registry(&registry_of(&[entry_json(&good, Some("good"))]))?;
    let quiet = String::from_utf8(world.run(&["render", "--all"], &[])?.stdout)?;
    let loud = String::from_utf8(world.run(&["render", "--all", "--verbose"], &[])?.stdout)?;
    assert!(!quiet.contains("(created)"), "{quiet}");
    assert!(loud.contains("      + "), "{loud}");
    assert!(loud.contains(" (created)\n"), "{loud}");
    assert!(loud.contains("\u{b7} good  would-write  "), "{loud}");
    Ok(())
}

// Covers: R5c
#[test]
fn render_all_prune_and_name_refresh_write_the_registry_like_the_ts() -> TestResult {
    let world = All::new("registry")?;
    let zed = world.repo("zed", Some(CONFIG))?;
    let alpha = world.repo("alpha", Some(CONFIG))?;
    let bare = world.repo("bare", None)?;
    let gone = world.repos.join("gone");
    // Unsorted, with an extra key on the file and on an entry, and a drifted name.
    world.set_registry(&format!(
        r#"{{"version":2,"repos":[{},{},{},{{"path":{:?},"name":"old","extra":1}}]}}"#,
        entry_json(&zed, Some("zed")),
        entry_json(&bare, Some("bare")),
        entry_json(&gone, None),
        alpha.to_string_lossy()
    ))?;

    // `--prune` without `--apply` still prunes (and sorts); it renders nothing.
    let before = snapshot(&world.repos)?;
    let out = world.run(&["render", "--all", "--prune"], &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert_eq!(before, snapshot(&world.repos)?);
    assert!(
        stdout.contains("Pruned 2 missing repo(s) from the registry."),
        "{stdout}"
    );
    assert_eq!(
        world.registry()?,
        format!(
            "{{\n  \"repos\": [\n    {{\n      \"path\": {:?},\n      \"name\": \"old\"\n    }},\n    {{\n      \"path\": {:?},\n      \"name\": \"zed\"\n    }}\n  ]\n}}\n",
            alpha.to_string_lossy(),
            zed.to_string_lossy()
        )
    );
    // Rows follow the pruned, sorted registry: the drifted row keeps its registry name.
    let old = stdout.find("old  would-write").ok_or("no old row")?;
    let zed_row = stdout.find("zed  would-write").ok_or("no zed row")?;
    assert!(old < zed_row, "{stdout}");

    // `--apply` corrects the cached name; a second run has nothing left to write.
    let out = world.run(&["render", "--all", "--apply"], &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(world.registry()?.contains("\"name\": \"alpha\""));
    assert!(!world.registry()?.contains("old"));
    let settled = world.registry()?;
    let out = world.run(&["render", "--all", "--apply"], &[])?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(settled, world.registry()?);
    assert!(!world.marker.exists(), "handed to the TS");
    Ok(())
}

// Covers: R5c
#[test]
fn render_all_renders_the_repo_when_the_name_refresh_cannot_write_the_registry() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let world = All::new("refresh-fails")?;
    let drifted = world.repo("drifted", Some(CONFIG))?;
    world.set_registry(&registry_of(&[entry_json(&drifted, Some("old"))]))?;
    let dir = world.home.join(".navori");
    let registry = world.registry()?;
    // No lock file can be created: the refresh fails, like a TS `refreshRepoName` returning null.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555))?;
    let out = world.run(&["render", "--all", "--apply"], &[]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
    let out = out?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(drifted.join("CLAUDE.md").is_file(), "{stdout}");
    assert!(stdout.contains("old  written"), "{stdout}");
    assert_eq!(registry, world.registry()?, "the registry was touched");
    assert!(!world.marker.exists(), "handed to the TS");
    Ok(())
}

// Divergence: render-all-empty-registry-hint
// Covers: R3
#[test]
fn render_all_with_an_empty_registry_prints_the_notice_and_exits_0() -> TestResult {
    let world = All::new("empty")?;
    for registry in [None, Some(r#"{"repos":[]}"#)] {
        match registry {
            Some(text) => world.set_registry(text)?,
            None => {
                let _ = fs::remove_file(world.registry_file());
            }
        }
        let before = world.state()?;
        let out = world.run(&["render", "--all", "--apply"], &[])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert!(!world.marker.exists(), "handed to the TS");
        assert_eq!(
            stdout,
            "\u{250c}  navori render --all\n\u{2502}\n\u{25cf}  No repos registered. Run 'navori init', or 'navori refresh' in a repo that already uses navori.\n\u{2502}\n\u{2514}  Done\n\n"
        );
        assert_eq!(before, world.state()?, "an empty run wrote something");

        let out = world.run(&["render", "--all", "--json"], &[])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert!(stdout.contains("\"repos\": []"), "{stdout}");
        assert!(stdout.contains("\"mode\": \"preview\""), "{stdout}");
    }
    Ok(())
}

/// R5d, a declared divergence: the pinned TS renders over conflict markers; `--all` marks the
/// repo's row as an error, writes nothing there and goes on with the others.
// Divergence: conflict-markers-render-all
// Covers: R5d
#[test]
fn render_all_conflict_markers_are_an_error_row_and_write_nothing() -> TestResult {
    let world = All::new("conflict")?;
    let clash = world.repo("clash", Some(CONFIG))?;
    let fine = world.repo("fine", Some(CONFIG))?;
    let marked = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n";
    fs::write(clash.join("CLAUDE.md"), marked)?;
    world.set_registry(&registry_of(&[
        entry_json(&clash, Some("old-name")),
        entry_json(&fine, Some("fine")),
    ]))?;
    let registry = world.registry()?;
    let clash_before = snapshot(&clash)?;
    for args in [&["render", "--all"][..], &["render", "--all", "--apply"]] {
        let out = world.run(args, &[])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        assert!(!world.marker.exists(), "handed to the TS");
        assert!(
            stdout.contains("\u{2717} old-name  error  render refused"),
            "{args:?}: {stdout}"
        );
        assert!(stdout.contains("; CLAUDE.md:1"), "{args:?}: {stdout}");
        assert!(stdout.contains("1 failed"), "{args:?}: {stdout}");
        assert_eq!(
            clash_before,
            snapshot(&clash)?,
            "{args:?} wrote into the repo"
        );
        assert_eq!(registry, world.registry()?, "{args:?} refreshed its name");
    }
    assert!(
        fine.join("CLAUDE.md").is_file(),
        "the other repo was not rendered"
    );
    Ok(())
}

/// #82: two repos with the same directory name share one `BackupStore`, so their snapshots land in
/// two folders instead of one mixed folder.
// Covers: R5
#[test]
fn render_all_apply_shares_one_backup_store_across_the_batch() -> TestResult {
    let world = All::new("backups")?;
    let first = world.repo("x/app", Some(CONFIG))?;
    let second = world.repo("y/app", Some(CONFIG))?;
    world.set_registry(&registry_of(&[
        entry_json(&first, Some("app")),
        entry_json(&second, Some("app")),
    ]))?;
    let out = world.run(&["render", "--all", "--apply"], &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // A second render finds a changed file in each repo and backs both up.
    for repo in [&first, &second] {
        fs::write(repo.join(".claude/settings.json"), "{}\n")?;
    }
    let out = world.run(&["render", "--all", "--apply"], &[])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let mut folders: Vec<String> = fs::read_dir(&world.backups)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("app-"))
        .collect();
    folders.sort();
    assert_eq!(folders.len(), 2, "{folders:?}");
    assert!(
        folders[0].ends_with("-0") && folders[1].ends_with("-1"),
        "{folders:?}"
    );
    Ok(())
}

/// A single-repo `--verbose` is ignored as in the TS (it reads it only under `--all`): native.
#[test]
fn single_repo_verbose_is_ignored_natively() -> TestResult {
    let world = All::new("single")?;
    let good = world.repo("good", Some(CONFIG))?;
    {
        let args = ["render", "--verbose"];
        let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&good)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &world.home)
            .env("MARKER", &world.marker)
            .stdin(Stdio::null())
            .output()?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(!world.marker.exists(), "{args:?}");
    }
    Ok(())
}

// Covers: R5
#[test]
fn render_all_apply_keeps_blocks_stamped_by_a_newer_navori_byte_for_byte() -> TestResult {
    let world = All::new("newer-markers")?;
    let newer = world.repo("newer", Some(CONFIG))?;
    let plain = world.repo("plain", Some(CONFIG))?;
    let claude = "# Notes\n\n<!-- navori:managed id=\"tipado-fuerte\" hash=\"f79c1fb7\" version=\"999.0.0\" source=\"@navori/core\" -->\nFrom a newer navori.\n<!-- /navori:managed id=\"tipado-fuerte\" -->\n";
    fs::write(newer.join("CLAUDE.md"), claude)?;
    world.set_registry(&registry_of(&[
        entry_json(&newer, Some("newer")),
        entry_json(&plain, Some("plain")),
    ]))?;
    let out = world.run(&["render", "--all", "--apply"], &[])?;
    let stdout = String::from_utf8(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(!world.marker.exists(), "handed to the TS");
    let after = fs::read_to_string(newer.join("CLAUDE.md"))?;
    assert!(
        after.contains(
            "<!-- navori:managed id=\"tipado-fuerte\" hash=\"f79c1fb7\" version=\"999.0.0\" source=\"@navori/core\" -->\nFrom a newer navori.\n<!-- /navori:managed id=\"tipado-fuerte\" -->\n"
        ),
        "the newer block was rewritten: {after}"
    );
    assert!(
        plain.join("CLAUDE.md").is_file(),
        "the normal repo was not rendered"
    );
    Ok(())
}

// --- path containment ------------------------------------------------------------------------

/// A repo that renders Claude and Codex with `tgrep` (it adds the `scripts` directories), plus an
/// `outside` directory next to it holding one sentinel file.
struct Contained {
    world: LocalSkills,
    outside: PathBuf,
}

impl Contained {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let world = LocalSkills::new(name, r#"["claude","codex"]"#, "[]")?;
        fs::write(world.repo.join("navori.config.json"), CONTAINED_CONFIG)?;
        let outside = world.repo.parent().ok_or("no parent")?.join("outside");
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("sentinel.txt"), "keep\n")?;
        Ok(Self { world, outside })
    }

    /// Replaces `rel` (a directory path in the repo) by a link to `outside`.
    fn link(&self, rel: &str) -> TestResult {
        let at = self.world.repo.join(rel);
        if let Some(parent) = at.parent() {
            fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink(&self.outside, &at)?;
        Ok(())
    }
}

const CONTAINED_CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude","codex"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;

/// Every managed directory a link can redirect: a render of a normal repo writes into each, and
/// with the directory linked outside it is refused, exits non-zero and leaves `outside` and the
/// backup store exactly as they were.
#[test]
fn render_apply_containment_refuses_each_managed_dir_linked_outside() -> TestResult {
    let dirs = [
        ".claude",
        ".claude/scripts",
        ".claude/hooks",
        ".claude/agents",
        ".claude/context",
        ".codex",
        ".codex/scripts",
        ".codex/hooks",
        ".codex/agents",
        ".agents/skills",
    ];
    let control = Contained::new("contain-control")?;
    let out = control.world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for dir in dirs {
        let written = fs::read_dir(control.world.repo.join(dir))?.count();
        assert!(written > 0, "{dir}: the control render writes nothing here");
    }
    for dir in dirs {
        let case = Contained::new(&format!(
            "contain-{}",
            dir.replace('/', "-").replace('.', "")
        ))?;
        case.link(dir)?;
        let outside = snapshot(&case.outside)?;
        let backups = snapshot(&case.world.backups)?;
        let out = case.world.run(&["render", "--apply"])?;
        assert_eq!(out.status.code(), Some(1), "{dir}: {out:?}");
        assert_eq!(
            outside,
            snapshot(&case.outside)?,
            "{dir}: outside is untouched"
        );
        assert_eq!(
            backups,
            snapshot(&case.world.backups)?,
            "{dir}: no backup either"
        );
        assert!(
            fs::symlink_metadata(case.world.repo.join(dir))?.is_symlink(),
            "{dir}: the link is left in place"
        );
        assert!(!out.stderr.is_empty(), "{dir}: the refusal is reported");
    }
    Ok(())
}

/// A dangling link at a destination is refused, not replaced, and nothing is created behind it.
// Divergence: path-containment
#[test]
fn render_apply_containment_refuses_a_dangling_leaf_link() -> TestResult {
    let case = Contained::new("contain-dangling")?;
    let hooks = case.world.repo.join(".claude/hooks");
    fs::create_dir_all(&hooks)?;
    let missing = case.outside.join("missing.sh");
    let leaf = hooks.join("guard-destructive.sh");
    std::os::unix::fs::symlink(&missing, &leaf)?;
    let backups = snapshot(&case.world.backups)?;
    let out = case.world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(fs::symlink_metadata(&leaf)?.is_symlink(), "the link stays");
    assert!(!missing.exists(), "nothing was created behind it");
    assert_eq!(backups, snapshot(&case.world.backups)?);
    assert!(
        !case.world.repo.join("CLAUDE.md").exists(),
        "the refusal is plan-wide: no other file was written"
    );
    Ok(())
}

/// The prose files and the ignore files the sweep writes are held to the same rule.
#[test]
fn render_apply_containment_refuses_linked_prose_and_ignore_files() -> TestResult {
    for rel in [
        "CLAUDE.md",
        "AGENTS.md",
        ".claude/.gitignore",
        ".navori/.gitignore",
    ] {
        let case = Contained::new(&format!("contain-prose-{}", rel.replace(['/', '.'], "-")))?;
        let target = case.outside.join("target.txt");
        fs::write(&target, "keep\n")?;
        let at = case.world.repo.join(rel);
        if let Some(parent) = at.parent() {
            fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink(&target, &at)?;
        let out = case.world.run(&["render", "--apply"])?;
        assert_ne!(out.status.code(), Some(0), "{rel}: {out:?}");
        assert_eq!(
            fs::read_to_string(&target)?,
            "keep\n",
            "{rel}: target untouched"
        );
        assert!(fs::symlink_metadata(&at)?.is_symlink(), "{rel}: link kept");
    }
    Ok(())
}

/// `--prune` never deletes through a linked directory.
#[test]
fn render_apply_containment_prune_never_deletes_through_a_link() -> TestResult {
    let case = Contained::new("contain-prune")?;
    let out = case.world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    // Codex is switched off: its outputs are orphans, and the directory now lives outside.
    let moved = case.outside.join("codex-moved");
    fs::rename(case.world.repo.join(".codex"), &moved)?;
    std::os::unix::fs::symlink(&moved, case.world.repo.join(".codex"))?;
    fs::write(
        case.world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#,
    )?;
    let outside = snapshot(&case.outside)?;
    let out = case.world.run(&["render", "--apply", "--prune"])?;
    // The prune of a linked directory is refused, not fatal: the render itself still succeeds.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        outside,
        snapshot(&case.outside)?,
        "nothing outside was removed"
    );
    Ok(())
}

/// #2077: a relative `HOME` is not a home. `render --apply` stops before any write (exit 69,
/// "not supported"), and nothing lands outside the repo, not even under the relative path.
#[test]
fn render_apply_with_a_relative_home_stops_before_writing_anything() -> TestResult {
    let case = Contained::new("contain-relative-home")?;
    let before = snapshot(&case.world.repo)?;
    let outside = snapshot(&case.outside)?;
    let backups = snapshot(&case.world.backups)?;
    let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
        .args(["render", "--apply"])
        .current_dir(&case.world.repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", "relative-home")
        .env("NAVORI_BACKUP_ROOT", &case.world.backups)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?;
    assert_eq!(out.status.code(), Some(69), "{out:?}");
    let stderr = String::from_utf8(out.stderr)?;
    assert!(
        stderr.contains("this case is not supported") && stderr.contains("Nothing was written"),
        "{stderr}"
    );
    assert!(out.stdout.is_empty());
    assert_eq!(before, snapshot(&case.world.repo)?, "the repo is untouched");
    assert_eq!(outside, snapshot(&case.outside)?);
    assert_eq!(backups, snapshot(&case.world.backups)?, "no backup either");
    Ok(())
}

/// A refused path in a workspace stops the whole run before the root is written.
#[test]
fn render_apply_containment_workspace_link_stops_the_whole_plan() -> TestResult {
    let case = Contained::new("contain-workspace")?;
    fs::write(
        case.world.repo.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","language":"en","engines":["claude"],"monorepo":{"enabled":true,"tool":"pnpm","workspaceHarness":"full","workspaces":[{"name":"api","path":"apps/api","preset":"custom"}]}}"#,
    )?;
    fs::create_dir_all(case.world.repo.join("apps/api"))?;
    case.link("apps/api/.claude")?;
    let outside = snapshot(&case.outside)?;
    let out = case.world.run(&["render", "--apply"])?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(outside, snapshot(&case.outside)?);
    assert!(
        !case.world.repo.join("CLAUDE.md").exists(),
        "the root was not written either"
    );
    Ok(())
}

/// A working directory spelled with the wrong case never lets a write land outside, whatever the
/// filesystem makes of the spelling.
#[test]
fn render_apply_containment_case_flipped_cwd_never_admits_outside() -> TestResult {
    let case = Contained::new("contain-case")?;
    case.link(".claude/scripts")?;
    let outside = snapshot(&case.outside)?;
    let repo = case.world.repo.clone();
    let flipped = repo.parent().ok_or("no parent")?.join("REPO");
    let out = Process::new(env!("CARGO_BIN_EXE_navori-rust"))
        .args(["render", "--apply", "--cwd"])
        .arg(&flipped)
        .current_dir(repo.parent().ok_or("no parent")?)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &case.world.home)
        .env("NAVORI_BACKUP_ROOT", &case.world.backups)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()?;
    assert_ne!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(outside, snapshot(&case.outside)?);
    Ok(())
}

/// `preset init` scaffolds inside the repo only: a `.navori` that is a link outside is refused
/// and nothing is created behind it.
#[test]
fn preset_init_containment_refuses_a_linked_navori_dir() -> TestResult {
    let case = Contained::new("contain-preset")?;
    case.link(".navori")?;
    let outside = snapshot(&case.outside)?;
    let out = case.world.run(&["preset", "init", "demo-kit"])?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(outside, snapshot(&case.outside)?, "nothing landed outside");
    Ok(())
}
