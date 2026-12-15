//! `navori sync` (spec 0058 T29, R48; every engine since spec 0059 T21, R63; asks natively since
//! spec 0067 M3).
//!
//! Native inside the manifest entry: its flags (`--workspace` included), `when.engines`, a
//! config `readConfig` accepts, a monorepo with any workspace layout `workspaceHarness` allows (its
//! questions span the root and every workspace, each conflict labelled with its target) and a
//! usable backup root. Presentation never decides the route:
//! `FORCE_COLOR`, `CI`, `TERM=linux` and a terminal stay native, the clack glyph painted when
//! stdout is a colour terminal (#1965). `--accept-new` with `--keep-mine`,
//! `--interactive` with a bulk flag (the TS's contradiction errors), a render step the engines
//! delegate, an accepted file the TS cannot bind to its apply and every other form are handed to
//! the TS before any output, question or effect (B1).
//!
//! When no flag answers, the core returns the questions as data ([`SyncRun::Ask`]). This module
//! prints what the run holds, asks them through [`crate::prompt`] and, only with every answer,
//! calls [`navori_core::sync::resume`]: Esc, Ctrl-C, end of input and "abort" leave the repo
//! untouched and exit 0; without a terminal the question is the R4 error and nothing is read.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lexopt::Arg;
use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::{self, Config};
use navori_core::conflict_markers;
use navori_core::i18n;
use navori_core::manifest::Command;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{Apply, RenderError};
use navori_core::render::report::Clack;
use navori_core::sync::{
    GateAnswer, ResolverQuestion, SyncAnswers, SyncFlags, SyncGate, SyncQuestions, SyncRun, resume,
    run_sync,
};

use crate::cause::CauseId;
use crate::clack::{paint, stdout_colors};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::{configured_engines, refuse_conflicts, resolve};
use crate::{NativeCall, Outcome};

/// What R4 names as the way to continue without asking: `--apply`/`--yes`, and the bulk flags
/// that answer the conflicts.
const NO_TERMINAL_FLAGS: &str =
    "--apply/--yes (with --accept-new, --keep-mine or --accept-new-files to answer conflicts)";

/// The arguments of a native `sync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncArgs {
    /// `resolve(args.cwd ?? process.cwd())`.
    pub cwd: PathBuf,
    /// `--workspace <name>`: sync only that workspace of a monorepo.
    pub workspace: Option<String>,
    /// The boolean flags.
    pub flags: SyncFlags,
}

/// Parses `args` (`sync …`) against the entry's flags, resolving `--cwd` against `base`.
/// `None` delegates.
#[must_use]
pub fn parse_args(args: &[OsString], entry: &Command, base: &Path) -> Option<SyncArgs> {
    let declared = |name: &str| entry.flags.iter().any(|flag| flag == name);
    let mut parser = lexopt::Parser::from_args(args.iter().cloned());
    match parser.next().ok()?? {
        Arg::Value(value) if value == "sync" => {}
        _ => return None,
    }
    let mut cwd: Option<OsString> = None;
    let mut workspace: Option<String> = None;
    let mut flags = SyncFlags::default();
    while let Some(arg) = parser.next().ok()? {
        let Arg::Long(name) = arg else {
            return None;
        };
        if name == "cwd" && declared("cwd") && cwd.is_none() {
            let value = parser.value().ok()?;
            let text = value.to_str()?;
            if text.is_empty() || text.starts_with('-') {
                return None;
            }
            cwd = Some(value);
            continue;
        }
        // An empty name is falsy in the TS (`if (workspaceFilter)`): the whole monorepo syncs, a
        // run this parser leaves to it.
        if name == "workspace" && declared("workspace") && workspace.is_none() {
            let value = parser.value().ok()?;
            let text = value.to_str()?;
            if text.is_empty() || text.starts_with('-') {
                return None;
            }
            workspace = Some(text.to_owned());
            continue;
        }
        let slot = match name {
            "dry-run" => &mut flags.dry_run,
            "apply" => &mut flags.apply,
            "yes" => &mut flags.yes,
            "json" => &mut flags.json,
            "accept-new" => &mut flags.accept_new,
            "keep-mine" => &mut flags.keep_mine,
            "accept-new-files" => &mut flags.accept_new_files,
            "interactive" => &mut flags.interactive,
            _ => return None,
        };
        if !declared(name) || *slot {
            return None;
        }
        parser.optional_value().is_none().then_some(())?;
        *slot = true;
    }
    // The TS rejects these pairs with its own message; that run is the TS's.
    if flags.keep_mine && (flags.accept_new || flags.accept_new_files) {
        return None;
    }
    if flags.interactive && (flags.accept_new || flags.keep_mine || flags.accept_new_files) {
        return None;
    }
    let cwd = match cwd {
        Some(value) => resolve(base, Path::new(&value)),
        None => base.to_path_buf(),
    };
    Some(SyncArgs {
        cwd,
        workspace,
        flags,
    })
}

/// A config inside the entry's subset, or `None` to delegate. A monorepo is inside it: `run_sync`
/// decides its workspaces.
fn admit(cwd: &Path, entry: &Command) -> Option<Config> {
    if !cwd.is_dir() {
        return None;
    }
    let config = config::read(&std::fs::read(cwd.join("navori.config.json")).ok()?).ok()?;
    if let Some(allowed) = entry.when.as_ref().and_then(|w| w.engines.as_ref()) {
        let configured = configured_engines(&config.data);
        if configured.is_empty() || !configured.iter().all(|e| allowed.contains(e)) {
            return None;
        }
    }
    Some(config)
}

/// Where a run prints: the process in the binary, a buffer in the tests. Stdout is flushed on
/// every call so a question always comes after its preamble.
trait Sink {
    fn out(&mut self, text: &str);
    fn err(&mut self, text: &str);
}

/// The process's own stdout and stderr.
struct Process;

impl Sink for Process {
    fn out(&mut self, text: &str) {
        // A closed stream is not an error of the command, as in `Output::emit`.
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(text.as_bytes());
        let _ = stdout.flush();
    }

    fn err(&mut self, text: &str) {
        let _ = io::stderr().write_all(text.as_bytes());
    }
}

/// What the host decides for a run, apart from `execute` so a test states each case.
struct Host {
    /// Stdout is a terminal that takes colour: the clack glyphs are painted.
    colors: bool,
    /// The backup root, or why it does not resolve.
    root: Result<PathBuf, String>,
}

impl Host {
    fn from_env() -> Self {
        Self {
            colors: stdout_colors(),
            root: backup_root(),
        }
    }
}

/// The native `sync`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Sync);
    };
    match execute(
        call.args,
        call.entry,
        &base,
        &Host::from_env(),
        &mut Terminal,
        &mut Process,
    ) {
        Ok(code) => Outcome::Exit(ExitCode::from(code)),
        Err(outcome) => outcome,
    }
}

/// How the questions ended when they did not produce answers.
#[derive(Debug)]
enum Stopped {
    /// "Abort", Esc, Ctrl-C or end of input: nothing is written, exit 0.
    Aborted,
    /// No terminal to ask on (R4): exit 1 naming the flags.
    NoTerminal,
    /// The terminal failed.
    Failed(io::Error),
}

/// The value of an answered question, or why the run stops.
fn picked<T>(answer: Result<Answer<T>, PromptError>) -> Result<T, Stopped> {
    match answer {
        Ok(Answer::Picked(value)) => Ok(value),
        Ok(Answer::Cancelled) => Err(Stopped::Aborted),
        Err(PromptError::NotInteractive) => Err(Stopped::NoTerminal),
        Err(PromptError::Io(error)) => Err(Stopped::Failed(error)),
    }
}

/// One keep/accept question, preamble first: `true` to accept the new version.
fn resolve_one(
    ask: &mut dyn Ask,
    show: &mut dyn FnMut(&str),
    question: &ResolverQuestion,
) -> Result<bool, Stopped> {
    show(&question.preamble);
    let labels = [question.keep.as_str(), question.accept.as_str()];
    Ok(picked(ask.select(&question.message, &labels, 0))? == 1)
}

/// Asks the gate and, when the run goes interactive, every block question and then every file
/// question. Nothing is returned until the last answer: a cancel anywhere is [`Stopped`] and the
/// caller never reaches [`resume`].
fn converse(
    questions: &SyncQuestions,
    ask: &mut dyn Ask,
    show: &mut dyn FnMut(&str),
) -> Result<SyncAnswers, Stopped> {
    let gate = match &questions.gate {
        SyncGate::None => GateAnswer::Interactive,
        SyncGate::Select { message, choices } => {
            let labels: Vec<&str> = choices.iter().map(|(_, label)| label.as_str()).collect();
            let index = picked(ask.select(message, &labels, 0))?;
            choices
                .get(index)
                .map_or(GateAnswer::Abort, |(gate, _)| *gate)
        }
        SyncGate::Confirm { message } => {
            if picked(ask.confirm(message, false))? {
                GateAnswer::Proceed
            } else {
                GateAnswer::Abort
            }
        }
    };
    if gate == GateAnswer::Abort {
        return Err(Stopped::Aborted);
    }
    let mut accept_blocks = Vec::new();
    let mut accept_files = Vec::new();
    if gate == GateAnswer::Interactive {
        for question in &questions.blocks {
            accept_blocks.push(resolve_one(ask, show, question)?);
        }
        for question in &questions.files {
            accept_files.push(resolve_one(ask, show, question)?);
        }
    }
    Ok(SyncAnswers {
        gate,
        accept_blocks,
        accept_files,
    })
}

/// `syncCommand.run` over the native pieces: `Err` is a run that is not this function's output,
/// a delegation (always before any output, question or effect: B1) or the conflict refusal.
/// `Ok` is the exit code.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `syncCommand.run`: admit, plan, ask, resume"
)]
fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    host: &Host,
    ask: &mut dyn Ask,
    sink: &mut dyn Sink,
) -> Result<u8, Outcome> {
    let Some(args) = parse_args(argv, entry, base) else {
        return Err(Outcome::Unmodeled(CauseId::Sync));
    };
    // Only after admission: a root that delegates earlier is the TS's.
    let Some(config) = admit(&args.cwd, entry) else {
        return Err(Outcome::Unmodeled(CauseId::Sync));
    };
    let conflicts = conflict_markers::scan(&args.cwd, &configured_engines(&config.data));
    if !conflicts.is_empty() {
        return Err(refuse_conflicts(
            "sync",
            &config,
            args.flags.json,
            &conflicts,
        ));
    }
    if (args.flags.apply || args.flags.yes) && host.root.is_err() {
        return Err(Outcome::Unmodeled(CauseId::Sync));
    }
    let colors = host.colors && !args.flags.json;
    let lang = config.lang();
    let clack = Clack::from_env();
    let mut backups = BackupStore::new(host.root.clone(), std::process::id());
    // The repository and the backup store are separate roles; a refused store stops the command
    // before any write.
    let (mut fs, mut store_fs) = match repo_and_store_fs(&args.cwd, &backups) {
        Ok(pair) => pair,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{}", error.message);
            return Err(Outcome::Exit(ExitCode::FAILURE));
        }
    };
    let now = local_now();
    let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
    let view = DiskView(&args.cwd);
    // Printed once, before the first byte of stdout of a run that stays native.
    let mut warnings: String = config.warnings.iter().map(|w| format!("{w}\n")).collect();
    let run = run_sync(
        &view,
        &config,
        &args.cwd,
        args.flags,
        args.workspace.as_deref(),
        clack,
        &mut apply,
    );
    let (stdout, questions, back) = match run {
        Ok(SyncRun::Delegate) | Err(RenderError::Delegate) => {
            return Err(Outcome::Unmodeled(crate::render::delegate_cause(
                &args.cwd,
                &config,
                CauseId::Sync,
            )));
        }
        Ok(SyncRun::Done {
            stdout,
            stderr,
            code,
        }) => {
            sink.err(&format!("{warnings}{stderr}"));
            sink.out(&paint(&stdout, colors));
            return Ok(code);
        }
        Err(error) => {
            sink.err(&format!("{warnings}{}\n", error.message()));
            return Ok(1);
        }
        // A missing backup root would only show at the first write, after the questions: the
        // run is the TS's while nothing has been asked.
        Ok(SyncRun::Ask { .. }) if host.root.is_err() => {
            return Err(Outcome::Unmodeled(CauseId::Sync));
        }
        Ok(SyncRun::Ask {
            stdout,
            questions,
            resume,
        }) => (stdout, questions, *resume),
    };
    sink.err(&std::mem::take(&mut warnings));
    sink.out(&paint(&stdout, colors));
    let answers = converse(&questions, ask, &mut |text| sink.out(&paint(text, colors)));
    let answers = match answers {
        Ok(answers) => answers,
        Err(Stopped::Aborted) => {
            sink.out(&paint(&clack.cancel(i18n::common_aborted(lang)), colors));
            return Ok(0);
        }
        Err(Stopped::NoTerminal) => {
            let message = i18n::prompt_not_interactive(lang, NO_TERMINAL_FLAGS);
            sink.out(&paint(&clack.cancel(&message), colors));
            return Ok(1);
        }
        Err(Stopped::Failed(error)) => {
            sink.err(&prompt::failed_message(&error));
            return Ok(1);
        }
    };
    match resume(&view, &config, &args.cwd, &mut apply, clack, back, &answers) {
        Ok(SyncRun::Done {
            stdout,
            stderr,
            code,
        }) => {
            sink.err(&stderr);
            sink.out(&paint(&stdout, colors));
            Ok(code)
        }
        Ok(_) => {
            sink.err("navori-rust: sync: the run asked again after its answers\n");
            Ok(1)
        }
        Err(error) => {
            sink.err(&format!("{}\n", error.message()));
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::prompt::Scripted;
    use navori_core::fs::RealFs;
    use navori_core::render::command::{RenderOptions, run_render};
    use navori_core::render::monorepo::WorkspaceMode;

    const BLOCK_A: &str = "idioma-rol";
    const BLOCK_B: &str = "tipado-fuerte";
    const FILE_EDITED: &str = ".claude/hooks/bash-outcome-watch.sh";

    /// Buffers what a run prints, in order: `(stream, text)`.
    #[derive(Default)]
    struct Buffer {
        log: Vec<(&'static str, String)>,
    }

    impl Buffer {
        fn stdout(&self) -> String {
            self.log
                .iter()
                .filter(|(stream, _)| *stream == "out")
                .map(|(_, text)| text.as_str())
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

    /// A rendered `claude` repo with two edited blocks, an edited hook and a deleted one.
    struct World {
        dir: PathBuf,
        repo: PathBuf,
        host: Host,
        entry: Command,
    }

    impl World {
        fn new(name: &str, lang: &str) -> Self {
            Self::with_config(
                name,
                &format!(
                    r#"{{"name":"demo","preset":"custom","engines":["claude"],"language":"{lang}","plugins":{{"tgrep":{{"enabled":true}}}}}}"#
                ),
            )
        }

        /// A rendered monorepo (`workspaceHarness: full`) of the workspaces `api` and `web`.
        fn monorepo(name: &str) -> Self {
            let world = Self::with_config(
                name,
                r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}},"monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"api","path":"apps/api"},{"name":"web","path":"apps/web"}],"workspaceHarness":"full"}}"#,
            );
            for (rel, id) in [
                ("CLAUDE.md", "idioma-rol"),
                ("apps/web/CLAUDE.md", "contexto-monorepo"),
            ] {
                let close = format!("<!-- /navori:managed id=\"{id}\" -->");
                world.edit(rel, |t| {
                    t.replacen(&close, &format!("mine in {rel}\n{close}"), 1)
                });
            }
            world
        }

        fn with_config(name: &str, config: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("navori-cli-sync-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let repo = dir.join("repo");
            std::fs::create_dir_all(repo.join("apps/api")).expect("mkdir");
            std::fs::create_dir_all(repo.join("apps/web")).expect("mkdir");
            let bytes = config.to_owned();
            std::fs::write(repo.join("navori.config.json"), &bytes).expect("config");
            let config = config::read(bytes.as_bytes()).expect("read");
            let mut fs = RealFs::unscoped("test");
            let mut store_fs = RealFs::unscoped("test");
            let mut backups = BackupStore::new(Ok(dir.join("backups")), 1);
            let now = local_now();
            let mut apply = Apply::new(&mut fs, &mut store_fs, &mut backups, &now);
            run_render(
                &DiskView(&repo),
                &config,
                &repo,
                &RenderOptions {
                    workspaces: WorkspaceMode::Full,
                    ..RenderOptions::default()
                },
                Some(&mut apply),
            )
            .expect("render");
            let manifest = navori_core::manifest::Manifest::embedded().expect("manifest");
            let mut entry = manifest
                .commands
                .iter()
                .find(|c| c.path == ["sync"])
                .expect("sync entry")
                .clone();
            // The shape of the entry after the cutover (step 5).
            entry.requires = None;
            entry.flags.push("interactive".to_owned());
            let host = Host {
                colors: false,
                root: Ok(dir.join("backups")),
            };
            Self {
                dir,
                repo,
                host,
                entry,
            }
        }

        fn edit(&self, rel: &str, f: impl FnOnce(&str) -> String) {
            let text = std::fs::read_to_string(self.repo.join(rel)).expect("read");
            std::fs::write(self.repo.join(rel), f(&text)).expect("write");
        }

        fn conflicted(name: &str, lang: &str) -> Self {
            let world = Self::new(name, lang);
            for id in [BLOCK_A, BLOCK_B] {
                let close = format!("<!-- /navori:managed id=\"{id}\" -->");
                world.edit("CLAUDE.md", |t| {
                    t.replacen(&close, &format!("my edit of {id}\n{close}"), 1)
                });
            }
            world.edit(FILE_EDITED, |t| {
                let end = t.rfind("# navori:managed end").unwrap_or(t.len());
                format!("{}# my edit\n{}", &t[..end], &t[end..])
            });
            world
        }

        fn tree(&self) -> Vec<(PathBuf, Vec<u8>)> {
            let mut out = Vec::new();
            let mut stack = vec![self.dir.clone()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).expect("dir") {
                    let path = entry.expect("entry").path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        let bytes = std::fs::read(&path).expect("file");
                        out.push((path, bytes));
                    }
                }
            }
            out.sort();
            out
        }

        fn run(&self, flags: &[&str], ask: &mut dyn Ask) -> Result<(u8, Buffer), Outcome> {
            let mut argv: Vec<OsString> = vec!["sync".into()];
            argv.extend(flags.iter().map(OsString::from));
            argv.push("--cwd".into());
            argv.push(self.repo.clone().into_os_string());
            let mut sink = Buffer::default();
            execute(&argv, &self.entry, &self.dir, &self.host, ask, &mut sink)
                .map(|code| (code, sink))
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const KEEP: usize = 0;
    const ACCEPT: usize = 1;

    fn selects(list: &[Answer<usize>]) -> Scripted {
        Scripted::new(vec![]).with_selects(
            list.iter()
                .map(|a| {
                    Ok(match a {
                        Answer::Picked(n) => Answer::Picked(*n),
                        Answer::Cancelled => Answer::Cancelled,
                    })
                })
                .collect(),
        )
    }

    // Covers: R4
    #[test]
    fn interactive_flag_parses_and_contradictions_delegate() {
        let world = World::new("parse", "en");
        let base = Path::new("/repo");
        let parse = |args: &[&str]| {
            let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
            parse_args(&argv, &world.entry, base)
        };
        assert!(parse(&["sync", "--interactive"]).is_some_and(|a| a.flags.interactive));
        assert!(parse(&["sync"]).is_some());
        for flags in ["--accept-new", "--keep-mine", "--accept-new-files"] {
            assert!(
                parse(&["sync", "--interactive", flags]).is_none(),
                "{flags}"
            );
        }
        assert!(parse(&["sync", "--interactive", "--interactive"]).is_none());
    }

    // Covers: R4
    #[test]
    fn without_a_terminal_the_first_question_is_the_guard_and_nothing_is_written() {
        let world = World::conflicted("noterm", "en");
        let before = world.tree();
        // A script with no answer plays a pipe: the first question is refused.
        let (code, out) = world.run(&[], &mut Scripted::new(vec![])).expect("native");
        assert_eq!(code, 1);
        let text = out.stdout();
        assert!(text.contains("There is no interactive terminal"), "{text}");
        assert!(text.contains("--apply/--yes"), "{text}");
        assert!(text.contains("--accept-new"), "{text}");
        assert!(text.contains("--keep-mine"), "{text}");
        assert_eq!(before, world.tree());
    }

    // Covers: R4
    #[test]
    fn an_up_to_date_sync_prints_and_never_asks() {
        let world = World::new("clean", "en");
        let mut ask = Scripted::new(vec![]);
        let (code, out) = world.run(&[], &mut ask).expect("native");
        assert_eq!(code, 0);
        assert!(ask.asked.is_empty());
        assert!(out.stdout().contains("navori sync"));
    }

    // Covers: R3
    #[test]
    fn the_gate_offers_its_choices_in_order_and_skip_applies_what_does_not_conflict() {
        let world = World::conflicted("skip", "en");
        std::fs::remove_file(world.repo.join(".claude/hooks/subagent-stop-handoff.sh"))
            .expect("rm");
        let mut ask = selects(&[Answer::Picked(0)]);
        let (code, out) = world.run(&[], &mut ask).expect("native");
        assert_eq!(code, 0, "{}", out.stdout());
        assert_eq!(ask.offered.len(), 1);
        assert_eq!(
            ask.offered[0],
            [
                "Apply the non-conflicting changes, keep my edits intact",
                "Resolve one by one (see diff, keep/accept)",
                "Abort \u{2014} write nothing",
            ]
        );
        assert!(
            world
                .repo
                .join(".claude/hooks/subagent-stop-handoff.sh")
                .exists()
        );
        let claude = std::fs::read_to_string(world.repo.join("CLAUDE.md")).expect("claude");
        assert!(claude.contains(&format!("my edit of {BLOCK_A}")));
    }

    // Covers: R3
    #[test]
    fn abort_and_every_cancel_write_nothing_and_exit_zero() {
        // Gate abort (third choice), Esc on the gate, EOF on the gate, Esc on the second
        // block, and Esc on the first file question.
        let cases: Vec<(Vec<&str>, Vec<Answer<usize>>)> = vec![
            (vec![], vec![Answer::Picked(2)]),
            (vec![], vec![Answer::Cancelled]),
            (
                vec!["--interactive"],
                vec![Answer::Picked(KEEP), Answer::Cancelled],
            ),
            (
                vec!["--interactive"],
                vec![
                    Answer::Picked(ACCEPT),
                    Answer::Picked(ACCEPT),
                    Answer::Cancelled,
                ],
            ),
        ];
        for (flags, answers) in cases {
            let world = World::conflicted("abort", "en");
            let before = world.tree();
            let (code, out) = world.run(&flags, &mut selects(&answers)).expect("native");
            assert_eq!(code, 0, "{flags:?}");
            assert!(
                out.stdout().contains("Aborted"),
                "{flags:?}: {}",
                out.stdout()
            );
            assert_eq!(before, world.tree(), "{flags:?} wrote something");
        }
    }

    // Covers: R3
    #[test]
    fn interactive_asks_blocks_then_files_and_writes_only_after_the_last_answer() {
        let world = World::conflicted("interactive", "en");
        // Block A keep, block B accept, then the edited file accept.
        let mut ask = selects(&[
            Answer::Picked(KEEP),
            Answer::Picked(ACCEPT),
            Answer::Picked(ACCEPT),
        ]);
        let (code, out) = world.run(&["--interactive"], &mut ask).expect("native");
        assert_eq!(code, 0, "{}", out.stdout());
        // The first preamble is on stdout before the first question; every preamble is.
        let text = out.stdout();
        assert!(text.contains(BLOCK_A), "{text}");
        assert!(text.contains(BLOCK_B), "{text}");
        assert!(
            text.find(BLOCK_A) < text.find(BLOCK_B),
            "blocks in order: {text}"
        );
        assert_eq!(ask.asked.len(), 3);
        assert!(ask.asked[0].contains(BLOCK_A));
        assert!(ask.asked[1].contains(BLOCK_B));
        assert!(ask.asked[2].contains(FILE_EDITED));
        let claude = std::fs::read_to_string(world.repo.join("CLAUDE.md")).expect("claude");
        assert!(claude.contains(&format!("my edit of {BLOCK_A}")), "kept");
        assert!(
            !claude.contains(&format!("my edit of {BLOCK_B}")),
            "accepted"
        );
        let hook = std::fs::read_to_string(world.repo.join(FILE_EDITED)).expect("hook");
        assert!(!hook.contains("# my edit"), "file accepted");
    }

    // Covers: R3 (spec 0078 F5)
    #[test]
    fn a_monorepo_asks_every_target_labelled_and_resolves_each_in_its_own_target() {
        let world = World::monorepo("mono-ask");
        // Gate: resolve one by one; the root keeps its block, the workspace accepts the new one.
        let mut ask = selects(&[
            Answer::Picked(1),
            Answer::Picked(KEEP),
            Answer::Picked(ACCEPT),
        ]);
        let (code, out) = world.run(&[], &mut ask).expect("native");
        assert_eq!(code, 0, "{}", out.stdout());
        let text = out.stdout();
        let root = text
            .find("Conflict [root] CLAUDE.md:idioma-rol")
            .expect("root");
        let web = text
            .find("Conflict [workspace:web] CLAUDE.md:contexto-monorepo")
            .expect("web");
        assert!(root < web, "targets in order: {text}");
        assert_eq!(ask.asked.len(), 3);
        assert!(ask.asked[1].contains("idioma-rol"), "{:?}", ask.asked);
        assert!(
            ask.asked[2].contains("contexto-monorepo"),
            "{:?}",
            ask.asked
        );
        let root_md = std::fs::read_to_string(world.repo.join("CLAUDE.md")).expect("root");
        let web_md = std::fs::read_to_string(world.repo.join("apps/web/CLAUDE.md")).expect("web");
        assert!(root_md.contains("mine in CLAUDE.md"), "root kept");
        assert!(
            !web_md.contains("mine in apps/web/CLAUDE.md"),
            "web accepted"
        );
    }

    // Covers: R3 (spec 0078 F5)
    #[test]
    fn cancelling_a_question_over_several_targets_writes_nothing() {
        let world = World::monorepo("mono-cancel");
        let before = world.tree();
        let mut ask = selects(&[Answer::Picked(1), Answer::Picked(ACCEPT), Answer::Cancelled]);
        let (code, out) = world.run(&[], &mut ask).expect("native");
        assert_eq!(code, 0);
        assert!(out.stdout().contains("Aborted"), "{}", out.stdout());
        assert_eq!(before, world.tree());
    }

    // Covers: R8
    #[test]
    fn the_apply_changes_gate_defaults_to_no_and_asks_in_the_config_language() {
        // No conflicts, one pending write: the gate is a confirm.
        for (lang, text) in [("en", "Apply changes?"), ("es", "Aplicar cambios?")] {
            let world = World::new("confirm", lang);
            std::fs::remove_file(world.repo.join(".claude/hooks/subagent-stop-handoff.sh"))
                .expect("rm");
            let mut ask = Scripted::new(vec![Ok(Answer::Picked(false))]);
            let (code, out) = world.run(&[], &mut ask).expect("native");
            assert_eq!(code, 0);
            assert_eq!(ask.asked.len(), 1);
            assert!(ask.asked[0].contains(text), "{lang}: {:?}", ask.asked);
            assert!(
                !world
                    .repo
                    .join(".claude/hooks/subagent-stop-handoff.sh")
                    .exists(),
                "no wrote: {}",
                out.stdout()
            );
            let mut yes = Scripted::new(vec![Ok(Answer::Picked(true))]);
            let (code, _) = world.run(&[], &mut yes).expect("native");
            assert_eq!(code, 0);
            assert!(
                world
                    .repo
                    .join(".claude/hooks/subagent-stop-handoff.sh")
                    .exists()
            );
        }
    }

    // Covers: B1
    #[test]
    fn a_missing_backup_root_delegates_before_the_first_question() {
        let mut world = World::conflicted("noroot", "en");
        world.host.root = Err("no root".to_owned());
        let mut ask = Scripted::new(vec![]);
        let outcome = world.run(&[], &mut ask);
        assert!(matches!(outcome, Err(Outcome::Unmodeled(CauseId::Sync))));
        assert!(ask.asked.is_empty());
    }

    #[test]
    fn a_terminal_failure_is_reported_on_stderr_with_exit_one() {
        struct Broken;
        impl Ask for Broken {
            fn confirm(&mut self, _: &str, _: bool) -> Result<Answer<bool>, PromptError> {
                Err(PromptError::Io(io::Error::other("boom")))
            }
            fn select(
                &mut self,
                _: &str,
                _: &[&str],
                _: usize,
            ) -> Result<Answer<usize>, PromptError> {
                Err(PromptError::Io(io::Error::other("boom")))
            }
        }
        let world = World::conflicted("broken", "en");
        let before = world.tree();
        let (code, out) = world.run(&[], &mut Broken).expect("native");
        assert_eq!(code, 1);
        assert!(
            out.log
                .iter()
                .any(|(s, t)| *s == "err" && t.contains("boom"))
        );
        assert_eq!(before, world.tree());
    }

    #[test]
    fn colour_paints_the_glyph_of_the_questions_output_only_when_asked() {
        let mut world = World::conflicted("paint", "en");
        world.host.colors = true;
        let (_, out) = world
            .run(&[], &mut selects(&[Answer::Cancelled]))
            .expect("native");
        assert!(
            out.stdout().contains("\x1b[90m┌\x1b[39m"),
            "{:?}",
            out.stdout()
        );
    }
}
