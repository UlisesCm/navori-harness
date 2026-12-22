//! `navori remove <plugin> [--yes]` (spec 0058 T30, R48; spec 0067 M2).
//!
//! Native inside the manifest entry: one positional plugin id, `--yes` and `--cwd`; a config
//! `readConfig` accepts before and after the plugin is disabled, both within `when.engines` and
//! without workspaces or in a monorepo whose `workspaceHarness` is `full`, `minimal` or `root`
//! (admitted as `render --apply` does, rendering the root and every workspace: #2078); and a render
//! that plans natively over the disabled config. The `engram` refusal, a
//! missing config and everything else are handed to the TS before any output, question or
//! effect (B1). Without `--yes` the run asks natively, with default no (R8, an intended
//! divergence from the TS's yes), and R4 refuses without a terminal.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use lexopt::Arg;
use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::{self, Config, HarnessRecord};
use navori_core::conflict_markers;
use navori_core::diagnose::health::render_refuses_workspaces;
use navori_core::fs::write_file_atomic;
use navori_core::i18n;
use navori_core::manifest::Command;
use navori_core::remove::{declared, disable, prune};
use navori_core::render::claude_md::has_monorepo_workspaces;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{Apply, RenderOptions, plan_render, run_render};
use navori_core::render::monorepo::{WorkspaceMode, workspace_harness};
use navori_core::render::report::Clack;

use crate::clack::{paint, stdout_colors};
use crate::native_io::Output;
use crate::prompt::{self, Ask, Decision, Terminal};
use crate::render::refuse_conflicts;
use crate::render::{configured_engines, home, refresh_registry_name, resolve};
use crate::{NativeCall, Outcome};

/// The arguments of a native `remove`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveArgs {
    /// The positional plugin id, verbatim.
    pub plugin: String,
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--yes`: skip the confirmation.
    pub yes: bool,
}

/// Parses `args` (`remove …`): one positional, `--yes` and `--cwd`. `None` delegates.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<RemoveArgs> {
    if args.iter().any(|arg| arg == "--") {
        return None;
    }
    let declared_flag = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "remove" => {}
        _ => return None,
    }
    let mut plugin: Option<String> = None;
    let mut cwd: Option<OsString> = None;
    let mut yes = false;
    while let Some(arg) = parser.next().ok()? {
        match arg {
            Arg::Value(value) if plugin.is_none() => {
                let text = value.into_string().ok()?;
                if text.is_empty() {
                    return None;
                }
                plugin = Some(text);
            }
            Arg::Long("cwd") if declared_flag("cwd") && cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.to_str()?;
                if text.is_empty() || text.starts_with('-') {
                    return None;
                }
                cwd = Some(value);
            }
            Arg::Long("yes") if declared_flag("yes") && !yes => {
                parser.optional_value().is_none().then_some(())?;
                yes = true;
            }
            _ => return None,
        }
    }
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(RemoveArgs {
        plugin: plugin?,
        cwd,
        yes,
    })
}

/// A config inside the entry's subset.
fn within(config: &Config, entry: &Command) -> bool {
    if let Some(allowed) = entry.when.as_ref().and_then(|w| w.engines.as_ref()) {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return false;
        }
    }
    // Same admission as `render --apply`: a monorepo whose `workspaceHarness` is `full`, `minimal`
    // or `root` renders its root and workspaces together; any other shape stays delegated.
    !has_monorepo_workspaces(&config.data)
        || matches!(
            workspace_harness(&config.data).as_str(),
            "full" | "minimal" | "root"
        )
}

/// The options of `render --apply` without flags: the root and every declared workspace.
fn render_options() -> RenderOptions {
    RenderOptions {
        workspaces: WorkspaceMode::Full,
        ..RenderOptions::default()
    }
}

fn warnings(config: &Config) -> String {
    config.warnings.iter().map(|w| format!("{w}\n")).collect()
}

/// What the host decides for a run, apart from `execute` so a test states each case.
struct Host {
    /// `$HOME`, when absolute.
    home: Option<PathBuf>,
    /// The backup root, or why it does not resolve.
    root: Result<PathBuf, String>,
    /// Stdout is a terminal that takes colour: the clack glyphs are painted.
    colors: bool,
}

impl Host {
    fn from_env() -> Self {
        Self {
            home: home(),
            root: backup_root(),
            colors: stdout_colors(),
        }
    }
}

/// The native `remove`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Remove);
    };
    let host = Host::from_env();
    match execute(call.args, call.entry, &base, &host, &mut Terminal) {
        Ok(mut out) => {
            out.stdout = paint(&out.stdout, host.colors);
            Outcome::Exit(out.emit())
        }
        Err(outcome) => outcome,
    }
}

/// Prints what the run holds so far, so a question comes after its preamble and the warnings.
fn flush_all(out: &mut Output, colors: bool) {
    out.stdout = paint(&out.stdout, colors);
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    out.stderr.clear();
    prompt::flush(out);
}

/// `removeCommand.run`, branch for branch. `Err` is a run that is not this function's output: a
/// delegation (always before any output, effect or question: B1, Q5) or the conflict refusal.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `removeCommand.run`, branch for branch"
)]
fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    host: &Host,
    ask: &mut dyn Ask,
) -> Result<Output, Outcome> {
    let delegate = || Err(Outcome::Unmodeled(CauseId::Remove));
    let Some(args) = parse_args(argv, entry, base) else {
        return delegate();
    };
    if args.plugin == "engram" && args.cwd.join("navori.config.json").exists() {
        // Always on (#68): the TS cancels its own intro on stdout, in the default locale (it reads
        // the repo's language only after this check), and exits 1.
        let clack = Clack::from_env();
        return Ok(Output {
            stdout: format!(
                "{}{}",
                clack.intro("navori remove engram"),
                clack.cancel(i18n::remove_engram_always_on(
                    navori_core::render::context::Lang::Es
                ))
            ),
            stderr: String::new(),
            code: 1,
        });
    }
    if args.cwd.to_str().is_none() {
        return delegate();
    }
    let config_path = args.cwd.join("navori.config.json");
    let Ok(text) = std::fs::read_to_string(&config_path) else {
        return delegate();
    };
    let Ok(config) = config::read(text.as_bytes()) else {
        return delegate();
    };
    if !within(&config, entry) {
        return delegate();
    }
    // Only after admission: a root that delegates earlier (monorepo workspaces) is the TS's.
    let conflicts = conflict_markers::scan(&args.cwd, &configured_engines(&config.data));
    if !conflicts.is_empty() {
        return Err(refuse_conflicts("remove", &config, false, &conflicts));
    }
    let lang = config.lang();
    let clack = Clack::from_env();
    let mut o = Output {
        stdout: clack.intro(&format!("navori remove {}", args.plugin)),
        stderr: warnings(&config),
        code: 0,
    };
    let id = &args.plugin;

    let Some(native_hook) = declared(&config, id) else {
        o.stdout
            .push_str(&clack.info(&i18n::remove_not_declared(lang, id)));
        o.stdout.push_str(&clack.outro(i18n::remove_done(lang)));
        return Ok(o);
    };

    // Everything the run will need is decided before the question and the first write.
    let Ok(disabled_text) = disable(&text, id, native_hook) else {
        return delegate();
    };
    let Ok(disabled) = config::read(disabled_text.as_bytes()) else {
        return delegate();
    };
    let view = DiskView(&args.cwd);
    if host.home.is_none() {
        return delegate();
    }
    // A workspace path that is a regular file: the TS render refuses it (nothing written), the
    // native plan does not, and the write would fail after the config was disabled.
    if !within(&disabled, entry)
        || render_refuses_workspaces(&args.cwd, &disabled.data)
        || host.root.is_err()
        || plan_render(&view, &disabled, &args.cwd, &render_options()).is_err()
    {
        return delegate();
    }

    if !args.yes {
        flush_all(&mut o, host.colors);
        match prompt::decide(ask, &i18n::remove_confirm(lang, id)) {
            Decision::Go => {}
            Decision::Stop => {
                o.stdout.push_str(&clack.cancel(i18n::common_aborted(lang)));
                return Ok(o);
            }
            Decision::NoTerminal => {
                o.stdout
                    .push_str(&clack.cancel(&i18n::prompt_not_interactive(lang, "--yes")));
                o.code = 1;
                return Ok(o);
            }
            Decision::Failed(error) => {
                o.stderr = prompt::failed_message(&error);
                o.code = 1;
                return Ok(o);
            }
        }
    }

    let mut backups = BackupStore::new(host.root.clone(), std::process::id());
    let fail = |mut o: Output, message: &str| {
        o.stderr.push_str(message);
        o.stderr.push('\n');
        o.code = 1;
        Ok(o)
    };
    // The repository and the backup store are separate roles; a refused store stops the command
    // before any write.
    let (mut fs, mut store_fs) = match repo_and_store_fs(&args.cwd, &backups) {
        Ok(pair) => pair,
        Err(error) => return fail(o, &error.message),
    };
    // Phase 1: disabled, then the render that strips the plugin's artifacts.
    if let Err(error) = write_file_atomic(&mut fs, &config_path, &disabled_text) {
        return fail(o, &error.message);
    }
    o.stderr.push_str(&warnings(&disabled));
    // `runRender` refreshes the registry name before it renders (#589), never failing the run.
    if let Some(home) = host.home.as_deref() {
        refresh_registry_name(home, &args.cwd, &disabled);
    }
    let now = local_now();
    let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
    match navori_core::markers::with_tidy_removal(|| {
        run_render(
            &view,
            &disabled,
            &args.cwd,
            &render_options(),
            Some(&mut apply),
        )
    }) {
        Ok(plan) => {
            if let Some(outcome @ (HarnessRecord::NonCanonical | HarnessRecord::Unreadable)) =
                plan.applied.as_ref().and_then(|a| a.harness.as_ref())
            {
                o.stderr
                    .push_str(&i18n::harness_version_not_recorded(outcome.as_str()));
                o.stderr.push('\n');
            }
        }
        Err(error) => {
            o.stdout.push_str(&clack.error(&error.message()));
            o.stdout
                .push_str(&clack.outro(i18n::remove_render_crashed(lang)));
            o.code = 1;
            return Ok(o);
        }
    }

    // Phase 2: drop the key, over the file the render may have restamped.
    let after = std::fs::read_to_string(&config_path).unwrap_or_default();
    let Ok(pruned) = prune(&after, id) else {
        return fail(o, "navori.config.json: cannot drop the plugin entry");
    };
    if let Err(error) = write_file_atomic(&mut fs, &config_path, &pruned) {
        return fail(o, &error.message);
    }
    o.stdout
        .push_str(&clack.success(&i18n::remove_removed(lang, id)));
    o.stdout.push_str(&clack.outro(i18n::remove_done(lang)));
    Ok(o)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::prompt::{Answer, Scripted};

    const CONFIG: &str = r#"{
  "name": "x",
  "version": "1.0.0",
  "harnessVersion": "0.12.2",
  "engines": ["claude"],
  "preset": "custom",
  "language": "LANG",
  "branchBase": "main",
  "plugins": { "engram": { "enabled": true }, "tgrep": { "enabled": true } }
}
"#;

    /// A repo with `CONFIG` in `lang`, next to a home with no registry and a backup root.
    struct World {
        base: PathBuf,
        repo: PathBuf,
        host: Host,
    }

    fn world(name: &str, lang: &str) -> World {
        let base = std::env::temp_dir().join(format!("navori-rm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).expect("mkdir repo");
        std::fs::write(
            repo.join("navori.config.json"),
            CONFIG.replace("LANG", lang),
        )
        .expect("write config");
        let host = Host {
            home: Some(base.join("home")),
            root: Ok(base.join("backups")),
            colors: false,
        };
        World { base, repo, host }
    }

    impl World {
        fn config(&self) -> String {
            std::fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
        }

        /// Runs `remove` with `extra` flags; `None` is a delegation.
        fn run(&self, plugin: &str, extra: &[&str], ask: &mut dyn Ask) -> Option<Output> {
            let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
            let mut argv: Vec<OsString> = ["remove", plugin].map(OsString::from).to_vec();
            argv.extend(extra.iter().map(OsString::from));
            argv.push("--cwd".into());
            argv.push(self.repo.clone().into_os_string());
            let (_, entry) = crate::dispatch(&manifest, &crate::parser::parse(&argv))
                .expect("remove is declared and ported");
            execute(&argv, entry, &self.base, &self.host, ask).ok()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn answers(list: Vec<Result<Answer<bool>, ()>>) -> Scripted {
        Scripted::new(list)
    }

    // Covers: R4
    #[test]
    fn yes_removes_without_asking() {
        let world = world("yes", "es");
        let mut ask = answers(vec![]);
        let out = world.run("tgrep", &["--yes"], &mut ask).expect("native");
        assert_eq!(out.code, 0);
        assert!(ask.asked.is_empty());
        assert!(!world.config().contains("tgrep"));
    }

    // Covers: R8
    #[test]
    fn a_yes_answer_removes_and_asks_in_the_config_language() {
        for (lang, text) in [
            (
                "es",
                "¿Quitar 'tgrep'? Se desactiva y se limpian sus bloques, sub-bloques y scripts.",
            ),
            (
                "en",
                "Remove 'tgrep'? It's disabled and its blocks, sub-blocks and scripts are cleaned up.",
            ),
        ] {
            let world = world(&format!("ask-{lang}"), lang);
            let mut ask = answers(vec![Ok(Answer::Picked(true))]);
            let out = world.run("tgrep", &[], &mut ask).expect("native");
            assert_eq!(out.code, 0);
            assert_eq!(ask.asked, [text]);
            assert!(!world.config().contains("tgrep"));
        }
    }

    // Covers: R3, R8
    #[test]
    fn no_and_cancel_write_nothing_and_exit_zero() {
        for answer in [Answer::Picked(false), Answer::Cancelled] {
            let world = world("stop", "en");
            let before = world.config();
            let mut ask = answers(vec![Ok(answer)]);
            let out = world.run("tgrep", &[], &mut ask).expect("native");
            assert_eq!(out.code, 0);
            assert!(out.stdout.contains("Aborted"), "{}", out.stdout);
            assert_eq!(world.config(), before);
        }
    }

    // Covers: R4
    #[test]
    fn without_a_terminal_it_names_yes_and_writes_nothing() {
        let world = world("noterm", "es");
        let before = world.config();
        let mut ask = answers(vec![Err(())]);
        let out = world.run("tgrep", &[], &mut ask).expect("native");
        assert_eq!(out.code, 1);
        assert!(out.stdout.contains("--yes"), "{}", out.stdout);
        assert_eq!(world.config(), before);
    }

    // Covers: B1
    #[test]
    fn every_delegation_comes_before_the_question() {
        let mut ask = answers(vec![Ok(Answer::Picked(true))]);
        let world = world("delegate", "es");
        // engram is cancelled natively (exit 1) before any question.
        let engram = world
            .run("engram", &[], &mut ask)
            .expect("cancelled natively");
        assert_eq!(engram.code, 1);
        let mut host_off = world;
        host_off.host.home = None;
        assert!(host_off.run("tgrep", &[], &mut ask).is_none());
        host_off.host.home = Some(host_off.base.join("home"));
        host_off.host.root = Err("no home".to_owned());
        assert!(host_off.run("tgrep", &[], &mut ask).is_none());
        std::fs::remove_file(host_off.repo.join("navori.config.json")).expect("rm config");
        assert!(host_off.run("tgrep", &[], &mut ask).is_none());
        assert!(ask.asked.is_empty(), "{:?}", ask.asked);
    }

    // Covers: R48
    #[test]
    fn an_undeclared_plugin_prints_the_info_and_asks_nothing() {
        let world = world("undeclared", "en");
        let mut ask = answers(vec![]);
        let out = world.run("gh", &[], &mut ask).expect("native");
        assert_eq!(out.code, 0);
        assert!(out.stdout.contains("not in this repo's config"));
        assert!(ask.asked.is_empty());
    }
}
