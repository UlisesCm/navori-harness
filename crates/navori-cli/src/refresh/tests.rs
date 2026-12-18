//! `refresh`'s flow over the injected `Ask` and `Sink`: report, question, writes and outcomes,
//! and the guarantee that a delegation prints and writes nothing.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use super::*;
use crate::prompt::Scripted;
use navori_core::backup::local_now;
use navori_core::render::command::{Apply, run_render};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[derive(Default)]
struct Buffer {
    log: Vec<(&'static str, String)>,
}

impl Buffer {
    fn stdout(&self) -> String {
        self.joined("out")
    }

    fn stderr(&self) -> String {
        self.joined("err")
    }

    fn joined(&self, stream: &str) -> String {
        self.log
            .iter()
            .filter(|(s, _)| *s == stream)
            .map(|(_, t)| t.as_str())
            .collect()
    }
}

impl Sink for Buffer {
    fn out(&mut self, text: &str) {
        self.log.push(("out", text.to_owned()));
    }
    fn err(&mut self, text: &str) {
        if !text.is_empty() {
            self.log.push(("err", text.to_owned()));
        }
    }
}

const CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;

struct World {
    dir: PathBuf,
    repo: PathBuf,
    host: Host,
    entry: Command,
}

impl World {
    /// A rendered `claude` repo whose `package.json` now says TypeScript, so detection drifts.
    fn new(name: &str, config: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("navori-cli-refresh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::create_dir_all(dir.join("home")).expect("home");
        std::fs::write(repo.join("navori.config.json"), config).expect("config");
        if let Ok(parsed) = config::read(config.as_bytes()) {
            let mut fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(dir.join("backups")), 1);
            let now = local_now();
            let mut store_fs = RealFs::unscoped("test");
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            let _ = run_render(
                &DiskView(&repo),
                &parsed,
                &repo,
                &render_options(),
                Some(&mut apply),
            );
        }
        std::fs::write(
            repo.join("package.json"),
            r#"{"name":"demo","devDependencies":{"typescript":"5.0.0"}}"#,
        )
        .expect("package");
        let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
        let entry = manifest
            .commands
            .iter()
            .find(|c| c.path == ["refresh"])
            .expect("refresh entry")
            .clone();
        let env = vec![
            (OsString::from("HOME"), dir.join("home").into_os_string()),
            (
                OsString::from("PATH"),
                OsString::from(std::env::var("PATH").unwrap_or_default()),
            ),
        ];
        let host = Host {
            colors: false,
            root: Ok(dir.join("backups")),
            env,
        };
        Self {
            dir,
            repo,
            host,
            entry,
        }
    }

    fn run(&self, flags: &[&str], ask: &mut dyn Ask) -> (Result<u8, Outcome>, Buffer) {
        let mut argv = vec![OsString::from("refresh")];
        argv.extend(flags.iter().map(OsString::from));
        let mut sink = Buffer::default();
        let code = execute(&argv, &self.entry, &self.repo, &self.host, ask, &mut sink);
        (code, sink)
    }

    fn config_text(&self) -> String {
        std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
    }

    /// Every path under the repo and `home`, with its bytes: what a delegation must not change.
    fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push((path.clone(), std::fs::read(&path).unwrap_or_default()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir, &mut out);
        out.sort();
        out
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn yes() -> Scripted {
    Scripted::new(vec![Ok(Answer::Picked(true))])
}

const MONOREPO: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","monorepo":{"enabled":true,"workspaceHarness":"full","workspaces":[{"name":"web","path":"apps/web","libraries":["stale"]},{"name":"gone","path":"apps/gone","libraries":["keep"]}]}}"#;

/// A monorepo `World` with one workspace on disk that ships `hono`.
fn monorepo_world(name: &str) -> World {
    let world = World::new(name, MONOREPO);
    std::fs::create_dir_all(world.repo.join("apps/web")).expect("mkdir");
    std::fs::write(
        world.repo.join("package.json"),
        r#"{"name":"demo","workspaces":["apps/*"],"devDependencies":{"typescript":"5.0.0"}}"#,
    )
    .expect("root package");
    std::fs::write(
        world.repo.join("apps/web/package.json"),
        r#"{"name":"web","dependencies":{"hono":"4.0.0"}}"#,
    )
    .expect("workspace package");
    world
}

#[test]
fn a_monorepo_rehomes_its_workspaces_and_renders_them_natively() {
    let world = monorepo_world("monorepo");
    let (code, out) = world.run(&["--yes"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    let stdout = out.stdout();
    assert!(
        stdout.contains("Re-homed per-workspace library skills"),
        "{stdout}"
    );
    let config = world.config_text();
    assert!(config.contains("\"hono\""), "{config}");
    assert!(!config.contains("\"stale\""), "{config}");
    // A path that is gone is left as it is.
    assert!(config.contains("\"keep\""), "{config}");
    assert!(world.repo.join("apps/web/CLAUDE.md").exists());
    // Re-homed once: the second run finds nothing to do.
    let (code, out) = world.run(&["--yes", "--dry-run"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    assert!(!out.stdout().contains("Re-homed"), "{}", out.stdout());
}

#[test]
fn dry_run_reports_the_drift_and_writes_nothing() {
    let world = World::new("dry", CONFIG);
    let before = world.snapshot();
    let (code, out) = world.run(&["--dry-run"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    let stdout = out.stdout();
    assert!(stdout.starts_with("┌  navori refresh\n"), "{stdout}");
    assert!(stdout.contains("Config drift detected"), "{stdout}");
    assert!(
        stdout.contains("project.codeLanguage: (none) → ts"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Dry-run complete (no files written)"),
        "{stdout}"
    );
    assert_eq!(world.snapshot(), before);
}

#[test]
fn an_accepted_question_writes_the_config_and_renders() {
    let world = World::new("apply", CONFIG);
    let mut ask = yes();
    let (code, out) = world.run(&[], &mut ask);
    assert_eq!(code.expect("native"), 0);
    // The question defaults to yes.
    assert_eq!(ask.confirm_defaults, vec![true]);
    assert_eq!(
        ask.asked,
        vec!["Apply config changes and re-render?".to_owned()]
    );
    let stdout = out.stdout();
    assert!(
        stdout.contains(&format!(
            "Updated {}/navori.config.json",
            world.repo.display()
        )),
        "{stdout}"
    );
    assert!(stdout.ends_with("└  Done\n\n"), "{stdout}");
    assert!(world.config_text().contains("\"codeLanguage\": \"ts\""));
}

#[test]
fn every_way_of_saying_no_leaves_the_repo_untouched() {
    for answer in [Ok(Answer::Picked(false)), Ok(Answer::Cancelled)] {
        let world = World::new("no", CONFIG);
        let before = world.snapshot();
        let (code, out) = world.run(&[], &mut Scripted::new(vec![answer]));
        assert_eq!(code.expect("native"), 0);
        assert!(out.stdout().ends_with("└  Aborted\n\n"), "{}", out.stdout());
        assert_eq!(world.snapshot(), before);
    }
}

// Divergence: refresh-no-tty
#[test]
fn without_a_terminal_the_confirm_fails_naming_yes() {
    let world = World::new("noterm", CONFIG);
    let before = world.snapshot();
    let (code, out) = world.run(&[], &mut Scripted::new(vec![Err(())]));
    assert_eq!(code.expect("native"), 1);
    assert!(
        out.stdout()
            .contains("use --yes to continue without asking"),
        "{}",
        out.stdout()
    );
    assert_eq!(world.snapshot(), before);
}

#[test]
fn yes_applies_without_asking() {
    let world = World::new("yes", CONFIG);
    let mut ask = Scripted::new(Vec::new());
    let (code, _) = world.run(&["--yes"], &mut ask);
    assert_eq!(code.expect("native"), 0);
    assert!(ask.asked.is_empty());
    assert!(world.config_text().contains("\"codeLanguage\": \"ts\""));
}

#[test]
fn config_only_writes_the_config_and_skips_the_render() {
    let world = World::new("only", CONFIG);
    let (code, out) = world.run(&["--yes", "--config-only"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    assert!(out.stdout().contains("Config updated. Run 'navori sync'"));
    assert!(world.config_text().contains("\"codeLanguage\": \"ts\""));
    assert!(!world.dir.join("home/.navori").exists());
}

#[test]
fn an_up_to_date_repo_says_so() {
    let world = World::new("uptodate", CONFIG);
    let (code, _) = world.run(&["--yes"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    let (code, out) = world.run(&[], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    assert!(
        out.stdout()
            .ends_with("└  Up to date — nothing to update\n\n"),
        "{}",
        out.stdout()
    );
}

#[test]
fn a_missing_directory_or_config_stops_with_exit_one() {
    let world = World::new("stops", CONFIG);
    let (code, out) = world.run(&["--cwd", "nowhere"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 1);
    assert!(out.stdout().contains("Directorio no encontrado:"));
    std::fs::remove_file(world.repo.join("navori.config.json")).expect("rm");
    let (code, out) = world.run(&[], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 1);
    assert!(out.stdout().contains("No hay navori.config.json en"));
}

#[test]
fn config_warnings_go_out_in_the_ts_order() {
    let config =
        r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","mystery":1}"#;
    let world = World::new("warn", config);
    let (code, out) = world.run(&["--dry-run"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    // Two reads without an apply, each before the output that follows it.
    let kinds: Vec<&str> = out.log.iter().map(|(s, _)| *s).collect();
    assert_eq!(&kinds[..3], ["out", "err", "err"], "{:?}", out.log);
    assert_eq!(out.stderr().matches("mystery").count(), 2);
}

#[test]
fn what_the_port_does_not_reproduce_delegates_before_any_output() {
    let cases = [
        ("invalid", r#"{"name":1}"#.to_owned(), vec!["--yes"]),
        ("bom", format!("\u{feff}{CONFIG}"), vec!["--yes"]),
        ("argv", CONFIG.to_owned(), vec!["--yes=true"]),
        ("positional", CONFIG.to_owned(), vec!["extra"]),
    ];
    for (name, config, flags) in cases {
        let world = World::new(name, &config);
        let before = world.snapshot();
        let (code, out) = world.run(&flags, &mut Scripted::new(Vec::new()));
        assert!(matches!(code, Err(Outcome::Unmodeled(_))), "{name}");
        assert!(out.log.is_empty(), "{name}: {:?}", out.log);
        assert_eq!(world.snapshot(), before, "{name}");
    }
}

#[test]
fn a_corrupt_registry_is_empty_so_an_apply_overwrites_it_and_a_dry_run_leaves_it() {
    let world = World::new("registry", CONFIG);
    let registry = world.dir.join("home/.navori/registry.json");
    std::fs::create_dir_all(world.dir.join("home/.navori")).expect("mkdir");
    std::fs::write(&registry, "{not json").expect("registry");
    let (code, _) = world.run(&["--dry-run"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    assert_eq!(
        std::fs::read_to_string(&registry).expect("read"),
        "{not json"
    );
    let (code, _) = world.run(&["--yes"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 0);
    let text = std::fs::read_to_string(&registry).expect("read");
    assert!(text.contains("\"repos\""), "{text}");
}

/// Makes `dir` read-only until dropped, so a write into it fails for real (and the world's
/// cleanup can still walk it).
struct ReadOnly(PathBuf);

impl ReadOnly {
    #[cfg(unix)]
    fn new(dir: PathBuf) -> Self {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        Self(dir)
    }
}

#[cfg(unix)]
impl Drop for ReadOnly {
    #[cfg(unix)]
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// Registers the repo under `name` in the world's registry, as `init` would have.
fn register(world: &World, name: &str) {
    let canonical = std::fs::canonicalize(&world.repo).expect("canonical");
    std::fs::create_dir_all(world.dir.join("home/.navori")).expect("mkdir");
    let path = canonical.display().to_string();
    std::fs::write(
        world.dir.join("home/.navori/registry.json"),
        format!("{{\"repos\":[{{\"path\":{path:?},\"name\":{name:?}}}]}}"),
    )
    .expect("registry");
}

fn registry_text(world: &World) -> String {
    std::fs::read_to_string(world.dir.join("home/.navori/registry.json")).expect("registry")
}

#[cfg(unix)]
#[test]
fn a_render_that_fails_after_the_config_write_keeps_the_config_and_exits_one() {
    let world = World::new("renderfail", CONFIG);
    register(&world, "stale");
    // A drift whose render writes files (a library skill), so the read-only directory bites.
    std::fs::write(
        world.repo.join("package.json"),
        r#"{"name":"demo","scripts":{"lint":"eslint .","test":"vitest"},"devDependencies":{"typescript":"5.0.0","vitest":"1.0.0"}}"#,
    )
    .expect("package");
    let _readonly = ReadOnly::new(world.repo.join(".claude"));
    let (code, out) = world.run(&["--yes"], &mut Scripted::new(Vec::new()));
    assert_eq!(code.expect("native"), 1);
    // The config is written before the render runs, and stays.
    assert!(world.config_text().contains("\"codeLanguage\": \"ts\""));
    let stdout = out.stdout();
    assert!(
        stdout.contains(&format!(
            "Updated {}/navori.config.json",
            world.repo.display()
        )),
        "{stdout}"
    );
    assert!(stdout.contains("■  "), "no error line: {stdout}");
    assert!(
        stdout.ends_with(
            "└  Render failed after updating the config — inspect the backup and run 'navori render --apply'\n\n"
        ),
        "{stdout}"
    );
    // `runRenderCore` refreshed the cached name of a registered repo before the render failed.
    let registry = registry_text(&world);
    assert!(registry.contains("\"demo\""), "{registry}");
    assert!(!registry.contains("stale"), "{registry}");
}

/// An `Ask` that runs `change` while the question is open, then answers yes.
struct ChangesTheTree<F: FnMut()>(F);

impl<F: FnMut()> Ask for ChangesTheTree<F> {
    fn confirm(&mut self, _message: &str, _default: bool) -> Result<Answer<bool>, PromptError> {
        (self.0)();
        Ok(Answer::Picked(true))
    }

    fn select(
        &mut self,
        _message: &str,
        _labels: &[&str],
        _default: usize,
    ) -> Result<Answer<usize>, PromptError> {
        Err(PromptError::NotInteractive)
    }
}

// Divergence: refresh-tree-changed
#[test]
fn a_tree_that_changes_during_the_question_cancels_before_the_write() {
    let world = World::new("changed", CONFIG);
    let claude_md = world.repo.join("CLAUDE.md");
    let config_before = world.config_text();
    let mut ask = ChangesTheTree(|| {
        let text = std::fs::read_to_string(&claude_md).expect("CLAUDE.md");
        std::fs::write(
            &claude_md,
            format!("<<<<<<< HEAD\n{text}=======\nx\n>>>>>>> b\n"),
        )
        .expect("write");
    });
    let (code, out) = world.run(&[], &mut ask);
    assert_eq!(code.expect("native"), 1);
    let stdout = out.stdout();
    assert!(
        stdout.ends_with("The repo changed while waiting for your answer; nothing was written. Run 'navori refresh' again.\n\n"),
        "{stdout}"
    );
    assert_eq!(world.config_text(), config_before);
}

#[test]
fn conflict_markers_are_refused_in_every_mode() {
    let world = World::new("markers", CONFIG);
    let claude_md = world.repo.join("CLAUDE.md");
    let text = std::fs::read_to_string(&claude_md).expect("CLAUDE.md");
    std::fs::write(
        &claude_md,
        format!("<<<<<<< HEAD\n{text}=======\nx\n>>>>>>> b\n"),
    )
    .expect("write");
    let before = world.snapshot();
    for flags in [
        vec!["--dry-run"],
        vec!["--yes"],
        vec!["--yes", "--config-only"],
    ] {
        let (code, out) = world.run(&flags, &mut Scripted::new(Vec::new()));
        assert!(matches!(code, Err(Outcome::Exit(_))), "{flags:?}");
        assert!(out.log.is_empty());
        assert_eq!(world.snapshot(), before, "{flags:?}");
    }
}
