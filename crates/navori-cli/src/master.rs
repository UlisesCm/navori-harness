//! `navori master init | migrate | status | check | accept | reject`
//! of the master plan v2 (spec 0063), ported from `commands/master.ts` and `lib/masterplan/report.ts`
//! of the pinned TS. The binary answers every argv of the group through [`answer`] before the
//! manifest; [`execute`] is the same thing as a function.
//!
//! The group answers every argv itself, as citty does ([`citty_args`]); texts live in [`text`],
//! not in `i18n.rs`.
//!
//! # DIVERGENCES
//!
//! Declared differences from the pinned TS, in the order `scripts/js/rust-oracle/divergences.json`
//! will list them (P6 moves them there):
//!
//! - **D1** an unreadable log or config is one line naming the file, exit 1; the pin prints a
//!   stack trace (also exit 1).
//! - **D2** `accept` / `reject` fail when the log branch exists and cannot be read; the pin takes
//!   it for empty (`accept.ts` `linesAt`) and publishes a record without the earlier verdicts.
//! - **D6** no token is accepted between `master` and `accept` / `reject` (`master -x accept`,
//!   `master --cwd=. accept`): exit 1, nothing read or written. citty would run them, and the
//!   confirmation hook only recognizes the adjacent form.
//! - **D7** without `PLAN.md`, `status` and `check` exit 1 naming `navori master init <slug>`
//!   (the v1 flow they used to fall back to is gone); `status --line` exits 1 silently.
//! - **D9** `master --help` lists the six native subcommands; `check` no longer declares
//!   `--stage`, `--part`, `--fit` or `--json`, and the group no longer says "v1 read-only".
//! - **D10** the warnings `readConfig` prints on stderr (retired or unknown keys) are not
//!   repeated by `master`.
//! - **B1(1)** `accept` / `reject` need `harness.masterPlan: true` (the hook that asks for the
//!   user's confirmation only exists with the flag): exit 1 naming `navori master init`.
//! - **C1** a branch of `PLAN.md` is validated (`git check-ref-format --branch` plus a refusal
//!   list) and handed to git as an explicit, fully qualified refspec after `--`; the pin passes
//!   the raw text as a `git fetch` argument, where a value like `+refs/heads/a:refs/heads/b`
//!   rewrites a local branch.
//! - **C2** `status` and `check` fetch `navori/acceptance` too, and read the descendant of the
//!   local and the remote ref (the pin reads the local one first, hiding other people's
//!   verdicts); when they diverge the read fails closed naming both.
//! - **C3** an absent ref and a ref whose `git show` fails are different: the second is an error
//!   (the pin reads both as an empty log).
//! - **C4** `--no-fetch` stays for parity; the report adds `aviso: sin fetch: refs locales`.
//! - **C8** marks are read from `refs/heads/*` and `refs/remotes/origin/*`, not from `--all`
//!   (no stash, no other remotes); a git timeout fails closed.
//! - **Refs** every ref the state reads is spelled in full (`refs/remotes/origin/<b>`), so a
//!   local branch named `origin/<b>` cannot shadow it.
//! - **Heading** `\p{Diacritic}` also strips ``^`´¨¯·¸`` from headings, as the pin does; the
//!   rest of that property (spacing modifier letters) is not reproduced.
//! - **D3** `migrate` puts the slice table into the template literally; the pin's
//!   `replace(…, "$1${table}")` reads `$&` and friends inside an outcome.
//! - **D4** `migrate` reads v1 with a tolerant reader (`core::masterplan::v1`): it checks only the
//!   fields it uses, so a document the pin rejects over another field can be rescued; a folder
//!   with no entry (or an entry with no folder) is a warning, not an error. Unknown versions and
//!   two active stages still fail.
//! - **D5** `init` fails naming `_master/index.json` when it exists and cannot be read; the pin
//!   took it for "no stage" and went on.
//! - **D8** `init` and `migrate --write` re-render natively; a repo the native render cannot plan
//!   is an error naming `navori render --apply`, never a delegate to the TS.
//! - **C5** `migrate --write` turns the flag on first, writes the plan last and atomically, then
//!   renders; running it again with the plan it would write finishes the pending step (exit 0).
//!   A hand-formatted config still gets the plan written, as the message says.
//! - **C6** turning the flag on in a repo with the `codex` engine prints
//!   `aviso: Codex: corre \`navori codex trust\``, from `init` and `migrate --write`.
//! - **Symlinks** `init` and `migrate --write` refuse (`symlink_metadata`) when `PLAN.md` or its
//!   folder is a symlink.
//! - **Stage** `migrate --stage` takes decimal forms only (`Number("0x10")` would give 16).
//! - **Wip** a `WIP:` beyond 2^53 loses the digits JS keeps no better.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use navori_core::backup::{BackupStore, backup_root};
use navori_core::js_json::{self, JsValue, number_to_js};
use navori_core::masterplan::Result;
use navori_core::masterplan::accept::{Recorded, VerdictOptions, record_verdicts};
use navori_core::masterplan::plan::{PlanFinding, Severity, canonical_slice_id, check_plan};
use navori_core::masterplan::state::{
    Fetch, IncomingOptions, LOG_BRANCH, PlanState, ReadOptions, SliceState, SliceStatus, Verdict,
    check_incoming, has_plan, plan_path, read_config, read_plan, read_plan_state,
};
use navori_core::masterplan::v1;
use navori_core::posix;
use navori_core::render::collect::DiskView;
use navori_core::render::command::plan_render;
use navori_core::render::context::Lang;

use crate::citty_args::{self, Arg, Command, Parsed, Resolved, Target, Value};
use crate::help::citty_no_color;
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

mod text;

// ---------------------------------------------------------------------------------------------
// The command tree, as `commands/master.ts` declares it (without the retired leaves).

const CWD: Arg = Arg::string("cwd", "Repo root");

const INIT_ARGS: &[Arg] = &[
    Arg::positional("slug", "Ignored by the v2 plan").optional(),
    CWD,
    Arg::string("workflow", "v1 only: refused, run navori master migrate"),
];
const MIGRATE_ARGS: &[Arg] = &[
    Arg::string("stage", "Stage number (default: the active one)"),
    Arg::boolean(
        "write",
        "Write PLAN.md, enable harness.masterPlan, re-render",
    ),
    CWD,
];

const STATUS_ARGS: &[Arg] = &[
    Arg::positional("id", "v2: one slice in detail").optional(),
    Arg::boolean(
        "qa",
        "v2: environment and acceptance scripts for a QA round",
    ),
    Arg::boolean("fetch", "v2: fetch the plan branches first").default_bool(true),
    Arg::boolean("json", "Read-only JSON status"),
    Arg::boolean("line", "Read-only SessionStart line"),
    CWD,
];
const CHECK_ARGS: &[Arg] = &[
    Arg::string("incoming", "v2: WIP gate for the slices this ref brings"),
    Arg::string("base", "v2: PR target branch; required with --incoming"),
    Arg::string("branch", "v2: PR branch; slice/S<n>-… counts as a mark"),
    Arg::string("title", "v2: PR title; its [S<n>] marks count"),
    Arg::boolean("fetch", "v2: fetch the plan branches first").default_bool(true),
    CWD,
];
const ACCEPT_ARGS: &[Arg] = &[
    Arg::positional("ids", "S<n> slices or D<n> decisions").optional(),
    Arg::string("evidence", "accept: external evidence URL (http/https)"),
    Arg::string("notes", "reject: open task (repeatable, required)"),
    Arg::string("approved-by", "must be user"),
    Arg::boolean("fetch", "fetch the plan branches first").default_bool(true),
    CWD,
];

const fn leaf(name: &'static str, description: &'static str, args: &'static [Arg]) -> Command {
    Command {
        name,
        description,
        version: None,
        args,
        subs: &[],
    }
}

/// The `master` group (D9: only what the Rust answers).
pub const GROUP: Command = Command {
    name: "master",
    description: "Master-plan project flow (v2 plan)",
    version: None,
    args: &[],
    subs: &[
        leaf(
            "init",
            "Create the master plan (PLAN.md); v1 stages (--workflow) are read-only",
            INIT_ARGS,
        ),
        leaf(
            "migrate",
            "Turn a v1 stage into the v2 PLAN.md (one release); prints it without --write",
            MIGRATE_ARGS,
        ),
        leaf(
            "check",
            "Validate the master plan, or with --incoming the WIP gate of a PR",
            CHECK_ARGS,
        ),
        leaf(
            "accept",
            "v2: record the user's accept verdict in navori/acceptance",
            ACCEPT_ARGS,
        ),
        leaf(
            "reject",
            "v2: record the user's reject verdict in navori/acceptance",
            ACCEPT_ARGS,
        ),
        leaf(
            "status",
            "Show derived master-plan status (read-only)",
            STATUS_ARGS,
        ),
    ],
};

/// The root the group hangs from: it supplies `navori` and the version of the group's usage.
const ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some(navori_core::VERSION),
    args: &[],
    subs: &[GROUP],
};

// ---------------------------------------------------------------------------------------------
// Running.

/// What a run printed and exited with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    /// stdout.
    pub stdout: String,
    /// stderr.
    pub stderr: String,
    /// The exit code.
    pub code: u8,
}

impl Ran {
    fn out(stdout: String) -> Self {
        Self {
            stdout,
            ..Self::default()
        }
    }
}

/// `fail(message)`: `[navori] <message>` on stderr, exit 1.
fn fail(message: &str) -> Ran {
    Ran {
        stderr: text::error_line(message),
        code: 1,
        ..Ran::default()
    }
}

fn guarded<T>(result: Result<T>, then: impl FnOnce(T) -> Ran) -> Ran {
    match result {
        Ok(value) => then(value),
        Err(error) => fail(&error.0),
    }
}

/// The row of the native table for `master` and its leaves: the cutover check reads the manifest
/// to see them as ported, and the group is answered before the manifest ([`answer`]), so a row
/// selected by mistake only hands the argv to the TS.
#[must_use]
pub fn run_listed(_call: &NativeCall<'_>) -> Outcome {
    Outcome::Delegate
}

/// `navori master …`: every argv of the group, answered natively, as citty does: an unknown or
/// missing subcommand prints the group's usage and exits 1, `-h` and `--help` print the usage of
/// the command they follow. Nothing under `master` reaches the TS. The retired v1 subcommands are
/// caught earlier ([`crate::retired`]). `args` is the whole argv, flags before `master` included.
#[must_use]
pub fn answer(args: &[OsString]) -> ExitCode {
    let argv: Vec<String> = args
        .iter()
        .map(|a: &OsString| a.to_string_lossy().into_owned())
        .collect();
    let ran = match std::env::current_dir() {
        Ok(cwd) => execute(&argv, &cwd, !citty_no_color()),
        Err(_) => fail("No puedo leer el directorio actual."),
    };
    Output {
        stdout: ran.stdout,
        stderr: ran.stderr,
        code: ran.code,
    }
    .emit()
}

fn usage(target: Target<'_>, color: bool, error: Option<String>) -> Ran {
    let mut ran = Ran::out(format!("{}\n\n", citty_args::render_usage(target, color)));
    if let Some(message) = error {
        ran.stderr = format!("{message}\n");
        ran.code = 1;
    }
    ran
}

/// Tokens between `master` and the leaf (`master -x accept`): citty runs them, the confirmation
/// hook does not recognize them.
fn tokens_before_leaf(argv: &[String]) -> bool {
    let Some(at) = citty_args::find_sub_command_index(argv, ROOT.args) else {
        return false;
    };
    citty_args::find_sub_command_index(&argv[at + 1..], GROUP.args).is_some_and(|i| i > 0)
}

/// Runs `argv` (starting at `master`) from `process_cwd`.
#[must_use]
pub fn execute(argv: &[String], process_cwd: &Path, usage_color: bool) -> Ran {
    match citty_args::run_main(&ROOT, argv, usage_color) {
        Resolved::Help(target) => usage(target, usage_color, None),
        Resolved::Fail { target, message } => usage(target, usage_color, Some(message)),
        Resolved::Run { cmd, args, .. } => {
            if matches!(cmd.name, "accept" | "reject") && tokens_before_leaf(argv) {
                return fail(&text::interleaved(cmd.name));
            }
            let cwd = match repo_root(&args, process_cwd) {
                Ok(cwd) => cwd,
                Err(message) => return fail(&message),
            };
            match cmd.name {
                "init" => init(&args, &cwd),
                "migrate" => migrate(&args, &cwd),
                "status" => status(&args, &cwd),
                "check" => check(&args, &cwd),
                "accept" => verdict_command("accept", Verdict::Accepted, &args, &cwd),
                _ => verdict_command("reject", Verdict::Rejected, &args, &cwd),
            }
        }
    }
}

/// `resolve(args.cwd ?? process.cwd())`.
fn repo_root(args: &Parsed, process_cwd: &Path) -> std::result::Result<PathBuf, String> {
    let base = process_cwd.to_string_lossy();
    match args.get("cwd") {
        None => Ok(process_cwd.to_path_buf()),
        Some(Value::Str(dir)) => Ok(PathBuf::from(posix::resolve(&base, dir))),
        Some(Value::Bool(_)) => Err(text::flag_negated("cwd")),
    }
}

/// `resolveLang(config.language)` when the config exists.
fn lang_of(cwd: &Path) -> Lang {
    read_config(cwd).map_or(Lang::Es, |config| config.lang())
}

/// A string flag's value; a `--no-x` (a boolean) is no value.
fn flag_text<'a>(args: &'a Parsed, key: &str) -> Option<&'a str> {
    args.text(key)
}

// ---------------------------------------------------------------------------------------------
// Report formatting (`report.ts`).

fn pad_end(text: &str, width: usize) -> String {
    let len = text.encode_utf16().count();
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

fn slice_line(slice: &SliceStatus) -> String {
    let mut extra: Vec<String> = Vec::new();
    if slice.no_env {
        extra.push("sin entorno".to_owned());
    }
    if !slice.notes.is_empty() {
        extra.push(format!("rechazado: {} tareas", slice.notes.len()));
    }
    format!(
        "{} {} {}{}",
        pad_end(&slice.id, 4),
        pad_end(slice.state.as_str(), 10),
        slice.outcome,
        if extra.is_empty() {
            String::new()
        } else {
            format!(" · {}", extra.join(" · "))
        }
    )
}

fn header(state: &PlanState) -> String {
    let a = &state.acceptance;
    let counted = if state.counted.is_empty() {
        String::new()
    } else {
        format!(": {}", state.counted.join(", "))
    };
    format!(
        "aceptación en {}{}, rama {} · destino {} · WIP {}/{}{counted}",
        a.env,
        if a.url.is_empty() {
            String::new()
        } else {
            format!(" ({})", a.url)
        },
        a.branch,
        a.target,
        state.counted.len(),
        number_to_js(a.wip),
    )
}

fn warning_lines(state: &PlanState) -> String {
    state
        .warnings
        .iter()
        .map(|w| format!("aviso: {w}\n"))
        .collect()
}

/// `/^## (Guion de aceptaci[oó]n|Acceptance script)/im` over the spec.
fn has_acceptance_script(content: &str) -> bool {
    fn heading_at(rest: &str) -> bool {
        let Some(rest) = rest.strip_prefix("## ") else {
            return false;
        };
        let eq = |a: char, b: char| a.eq_ignore_ascii_case(&b);
        let starts = |text: &str, pattern: &str| {
            let mut chars = text.chars();
            pattern
                .chars()
                .all(|p| chars.next().is_some_and(|c| eq(c, p)))
        };
        if starts(rest, "acceptance script") {
            return true;
        }
        let Some(after) = rest
            .char_indices()
            .nth("guion de aceptaci".chars().count())
            .map(|(i, _)| i)
        else {
            return false;
        };
        starts(rest, "guion de aceptaci")
            && rest[after..]
                .chars()
                .next()
                .is_some_and(|c| matches!(c, 'o' | 'O' | 'ó' | 'Ó'))
    }
    let mut at_start = true;
    for (i, c) in content.char_indices() {
        if at_start && heading_at(&content[i..]) {
            return true;
        }
        at_start = matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    }
    false
}

/// The slice's spec (a repo-relative path from the index) has an acceptance script.
fn has_script(cwd: &Path, spec: &str) -> bool {
    if spec.is_empty() {
        return false;
    }
    let mut file = PathBuf::from(posix::join(&[&cwd.to_string_lossy(), spec]));
    if file.is_dir() {
        file.push("spec.md");
    }
    std::fs::read(&file).is_ok_and(|bytes| has_acceptance_script(&String::from_utf8_lossy(&bytes)))
}

/// `planLine`: the single local-state line (no fetch) for the SessionStart hook.
fn plan_line(cwd: &Path, lang: Lang) -> Result<String> {
    if read_plan(cwd)?.slices.is_empty() {
        return Ok(text::line_empty(lang).to_owned());
    }
    let state = read_plan_state(cwd, &ReadOptions::default())?;
    let mut counts: Vec<(SliceState, usize)> = Vec::new();
    for slice in &state.slices {
        match counts.iter_mut().find(|(s, _)| *s == slice.state) {
            Some(slot) => slot.1 += 1,
            None => counts.push((slice.state, 1)),
        }
    }
    let open: Vec<&SliceStatus> = state
        .slices
        .iter()
        .filter(|s| !s.notes.is_empty())
        .collect();
    let tasks = if open.is_empty() {
        String::new()
    } else {
        let ids: Vec<&str> = open.iter().take(6).map(|s| s.id.as_str()).collect();
        text::line_tasks(
            lang,
            open.iter().map(|s| s.notes.len()).sum(),
            &format!(
                "{}{}",
                ids.join(", "),
                if open.len() > 6 { ", …" } else { "" }
            ),
        )
    };
    let counts = counts
        .iter()
        .map(|(state, n)| format!("{n} {}", state.as_str()))
        .collect::<Vec<_>>()
        .join(" · ");
    Ok(text::line(lang, &counts, &tasks))
}

// ---------------------------------------------------------------------------------------------
// The leaves.

fn status(args: &Parsed, cwd: &Path) -> Ran {
    let planned = match has_plan(cwd) {
        Ok(planned) => planned,
        Err(error) => return fail(&error.0),
    };
    if !planned {
        // D7: `--line` stays silent for the SessionStart hook.
        return if args.flag("line") {
            Ran {
                code: 1,
                ..Ran::default()
            }
        } else {
            no_plan(cwd)
        };
    }
    let lang = lang_of(cwd);
    if args.flag("line") {
        return guarded(plan_line(cwd, lang), |line| Ran::out(format!("{line}\n")));
    }
    let fetch = args.flag("fetch");
    let state = read_plan_state(
        cwd,
        &ReadOptions {
            fetch: if fetch { Fetch::Yes } else { Fetch::No },
            ..ReadOptions::default()
        },
    );
    guarded(state, |state| {
        let mut warnings = warning_lines(&state);
        let report = |mut ran: Ran, mut warnings: String| {
            if !fetch {
                warnings.push_str(&format!("aviso: {}\n", text::NO_FETCH));
            }
            ran.stderr = warnings;
            ran
        };
        if args.flag("json") {
            let json = state.to_js().stringify(None).unwrap_or_default();
            return report(Ran::out(format!("{json}\n")), warnings);
        }
        if let Some(id) = flag_text(args, "id").filter(|id| !id.is_empty()) {
            let wanted = canonical_slice_id(id);
            let Some(slice) = state.slices.iter().find(|s| s.id == wanted) else {
                return fail(&format!("{id} no está en el índice"));
            };
            let notes: String = slice.notes.iter().map(|n| format!("- [ ] {n}\n")).collect();
            let evidence = slice
                .evidence
                .as_ref()
                .map_or_else(String::new, |e| format!("evidencia: {e}\n"));
            let spec = if slice.spec.is_empty() {
                String::new()
            } else {
                format!("spec: {}\n", slice.spec)
            };
            return report(
                Ran::out(format!("{}\n{spec}{evidence}{notes}", slice_line(slice))),
                warnings,
            );
        }
        if args.flag("qa") {
            let a = &state.acceptance;
            let round: Vec<&SliceStatus> = state
                .slices
                .iter()
                .filter(|s| s.state == SliceState::Integrado)
                .collect();
            let mut lines = vec![format!(
                "Ronda de QA en {}{}",
                a.env,
                if a.url.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", a.url)
                }
            )];
            lines.extend(round.iter().map(|s| {
                format!(
                    "{} {}: guion en {}",
                    s.id,
                    s.outcome,
                    if s.spec.is_empty() {
                        "(sin spec)"
                    } else {
                        s.spec.as_str()
                    }
                )
            }));
            for s in &round {
                if !has_script(cwd, &s.spec) {
                    warnings.push_str(&format!("aviso: {} sin guion de aceptación\n", s.id));
                }
            }
            return report(Ran::out(format!("{}\n", lines.join("\n"))), warnings);
        }
        let mut lines = vec![header(&state)];
        lines.extend(state.slices.iter().map(slice_line));
        for d in state.decisions.iter().filter(|d| !d.approved) {
            lines.push(format!("{}   propuesta  {}", d.id, d.text));
        }
        report(Ran::out(format!("{}\n", lines.join("\n"))), warnings)
    })
}

fn check(args: &Parsed, cwd: &Path) -> Ran {
    let incoming = flag_text(args, "incoming").filter(|v| !v.is_empty());
    let planned = match has_plan(cwd) {
        Ok(planned) => planned,
        Err(error) => return fail(&error.0),
    };
    if !planned && incoming.is_none() {
        return no_plan(cwd);
    }
    let fetch = args.flag("fetch");
    let mode = if fetch { Fetch::Required } else { Fetch::No };
    let no_fetch_note = if fetch {
        String::new()
    } else {
        format!("aviso: {}\n", text::NO_FETCH)
    };
    let Some(rev) = incoming else {
        let path = match plan_path(cwd) {
            Ok(path) => path,
            Err(error) => return fail(&error.0),
        };
        let content = match std::fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => return fail(&format!("no puedo leer {}: {e}", path.display())),
        };
        let errors: Vec<String> = check_plan(&content)
            .into_iter()
            .filter(|f: &PlanFinding| f.severity == Severity::Error)
            .map(|f| f.message)
            .collect();
        if !errors.is_empty() {
            return fail(&errors.join("\n[navori] "));
        }
        return guarded(
            read_plan_state(
                cwd,
                &ReadOptions {
                    fetch: mode,
                    ..ReadOptions::default()
                },
            ),
            |state| {
                let mut warnings = warning_lines(&state);
                if number_exceeds(state.counted.len(), state.acceptance.wip) {
                    warnings.push_str(&format!(
                        "aviso: {} integrados sin aceptar (WIP {}): {}\n",
                        state.counted.len(),
                        number_to_js(state.acceptance.wip),
                        state.counted.join(", ")
                    ));
                }
                warnings.push_str(&no_fetch_note);
                Ran {
                    stdout: format!("plan ok · {}\n", header(&state)),
                    stderr: warnings,
                    code: 0,
                }
            },
        );
    };
    let Some(base) = flag_text(args, "base").filter(|b| !b.is_empty()) else {
        return fail(text::INCOMING_NEEDS_BASE);
    };
    let result = check_incoming(
        cwd,
        rev,
        base,
        &IncomingOptions {
            read: ReadOptions {
                fetch: mode,
                ..ReadOptions::default()
            },
            branch: flag_text(args, "branch").map(str::to_owned),
            title: flag_text(args, "title").map(str::to_owned),
        },
    );
    guarded(result, |result| {
        if result.no_plan {
            return Ran {
                stderr: format!(
                    "aviso: sin PLAN.md en origin/{}: no hay WIP que aplicar\n{no_fetch_note}",
                    result.base
                ),
                ..Ran::default()
            };
        }
        if let Some(id) = &result.title_missing {
            return fail(&format!(
                "la rama slice/{id}-… exige [{id}] en el título del PR"
            ));
        }
        if result.ok {
            let list = if result.incoming.is_empty() {
                "ningún slice".to_owned()
            } else {
                result.incoming.join(", ")
            };
            return Ran {
                stdout: format!("WIP ok · trae: {list}\n"),
                stderr: no_fetch_note,
                code: 0,
            };
        }
        fail(&format!(
            "{} no se integra: {} sin aceptar (WIP {})",
            result.new_slices.join(", "),
            result.counted.join(", "),
            number_to_js(result.limit)
        ))
    })
}

/// `count > limit` with the limit as the JS number it is.
#[expect(clippy::cast_precision_loss, reason = "a handful of slices")]
fn number_exceeds(count: usize, limit: f64) -> bool {
    count as f64 > limit
}

/// `harness.masterPlan === true` in the repo's config.
fn master_plan_flag(cwd: &Path) -> Result<bool> {
    let config = read_config(cwd)?;
    Ok(match &config.data {
        JsValue::Object(data) => match data.get("harness") {
            Some(JsValue::Object(harness)) => {
                matches!(harness.get("masterPlan"), Some(JsValue::Bool(true)))
            }
            _ => false,
        },
        _ => false,
    })
}

/// The `--notes` of the leaf, from its raw argv: citty keeps only the last value of a repeated
/// flag. A value equal to `--notes` counts, as in the pin.
fn notes_of(raw: &[String]) -> Vec<String> {
    raw.iter()
        .enumerate()
        .flat_map(|(i, a)| {
            if a == "--notes" {
                vec![raw.get(i + 1).cloned().unwrap_or_default()]
            } else if let Some(value) = a.strip_prefix("--notes=") {
                vec![value.to_owned()]
            } else {
                Vec::new()
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// `init` and `migrate`.

/// The language template of the plan, as the bundled assets carry it (not `PLAN.md`: it would
/// collide with v1's `plan.md` on a case-insensitive filesystem).
fn plan_template(lang: Lang) -> Option<String> {
    let path = match lang {
        Lang::En => "core-assets/master-plan/en/plan-v2.md",
        Lang::Es => "core-assets/master-plan/plan-v2.md",
    };
    navori_core::render::assets::core(path).map(|b| String::from_utf8_lossy(b).into_owned())
}

/// A key of an object value.
fn member<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

/// `config.branchBase ?? "main"`.
fn branch_base(data: &JsValue) -> String {
    match member(data, "branchBase") {
        Some(JsValue::String(s)) => s.to_rust().unwrap_or_else(|| "main".to_owned()),
        _ => "main".to_owned(),
    }
}

/// Whether `config.engines` names `engine`.
fn has_engine(data: &JsValue, engine: &str) -> bool {
    matches!(member(data, "engines"), Some(JsValue::Array(items))
        if items.iter().any(|e| matches!(e, JsValue::String(s) if s.is(engine))))
}

/// `PLAN.md` or the folder it lives in is a symlink (`symlink_metadata`): nothing is written.
fn plan_symlink(file: &Path) -> bool {
    let link = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    link(file) || file.parent().is_some_and(link)
}

/// No plan: `migrate` when a v1 stage is active (or the registry cannot be read: `migrate` says
/// why), `init` otherwise (D7).
fn no_plan(cwd: &Path) -> Ran {
    let specs = read_config(cwd).map(|c| navori_core::masterplan::state::specs_dir(&c.data));
    let migrate = specs.is_ok_and(|dir| v1::has_active_stage(cwd, &dir).unwrap_or(true));
    fail(if migrate {
        text::NO_PLAN_MIGRATE
    } else {
        text::NO_PLAN_INIT
    })
}

/// What `enableFlag` did to the config.
enum Flag {
    Set,
    Unchanged,
    NonCanonical,
}

/// `enableFlag(configPath)`: sets `harness.masterPlan` with a raw JSON round trip, only when the
/// file is in the canonical shape `writeConfig` produces; a hand-formatted file stays
/// byte-identical.
fn enable_flag(path: &Path) -> std::result::Result<Flag, ()> {
    let bytes = std::fs::read(path).map_err(|_| ())?;
    let text = String::from_utf8(bytes).map_err(|_| ())?;
    let Some(JsValue::Object(raw)) = js_json::parse(&text) else {
        return Err(());
    };
    let mut harness = match raw.get("harness") {
        None => js_json::JsObject::new(),
        Some(JsValue::Object(h)) => h.clone(),
        Some(_) => return Err(()),
    };
    if matches!(harness.get("masterPlan"), Some(JsValue::Bool(true))) {
        return Ok(Flag::Unchanged);
    }
    let canonical = JsValue::Object(raw.clone()).stringify(Some(2));
    if canonical.is_none_or(|c| format!("{c}\n") != text) {
        return Ok(Flag::NonCanonical);
    }
    harness.insert("masterPlan", JsValue::Bool(true));
    let mut next = raw;
    next.insert("harness", JsValue::Object(harness));
    let out = JsValue::Object(next).stringify(Some(2)).ok_or(())?;
    navori_core::atomic::write_file_atomic(path, format!("{out}\n").as_bytes()).map_err(|_| ())?;
    Ok(Flag::Set)
}

/// `runRender(cwd)` through the native render: the flag changed what the harness projects, so the
/// repo is rendered again. A repo the native render cannot plan is an error, never a delegate
/// (D8). Returns the stderr of the apply.
fn rerender(cwd: &Path) -> std::result::Result<String, String> {
    let config = read_config(cwd).map_err(|e| e.0)?;
    let options = crate::init::render_options();
    if navori_core::diagnose::health::existing_workspaces(cwd, &config.data).is_err()
        || plan_render(&DiskView(cwd), &config, cwd, &options).is_err()
    {
        return Err(text::RENDER_NOT_PLANNABLE.to_owned());
    }
    let mut backups = BackupStore::new(backup_root(), std::process::id());
    crate::render::apply_render(cwd, &config, &options, &mut backups).map(|(_, stderr)| stderr)
}

/// The path of `file` relative to the repo, as `file.slice(cwd.length + 1)`.
fn relative(cwd: &Path, file: &Path) -> String {
    file.strip_prefix(cwd)
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned()
}

fn valid_slug(slug: &str) -> bool {
    let mut bytes = slug.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A v1 writing leaf points to `migrate` and writes nothing.
fn v1_refused(name: &str) -> Ran {
    fail(&text::v1_read_only(name))
}

/// `navori master init [slug]`: creates the one-page plan from the language template, turns
/// `harness.masterPlan` on and re-renders. It never overwrites a plan and never reformats the
/// config.
fn init(args: &Parsed, cwd: &Path) -> Ran {
    let config_path = cwd.join("navori.config.json");
    let default_lang = Lang::resolve(None);
    let config = read_config(cwd).ok();
    let specs = config
        .as_ref()
        .map(|c| navori_core::masterplan::state::specs_dir(&c.data));
    if flag_text(args, "workflow").is_some_and(|w| !w.is_empty()) {
        return v1_refused("init");
    }
    if let Some(dir) = &specs {
        match v1::has_active_stage(cwd, dir) {
            Ok(true) => return v1_refused("init"),
            Ok(false) => {}
            // D5: an unreadable registry is not "no stage": the pin resumed nothing and went on.
            Err(error) => return fail(&error.0),
        }
    }
    let Some(config) = config else {
        return fail(&text::init_no_config(
            default_lang,
            &config_path.to_string_lossy(),
        ));
    };
    let lang = config.lang();
    if matches!(
        member(&config.data, "sdd").and_then(|s| member(s, "enabled")),
        Some(JsValue::Bool(false))
    ) {
        return fail(text::init_needs_sdd(lang));
    }
    let file = match navori_core::masterplan::state::plan_path(cwd) {
        Ok(file) => file,
        Err(error) => return fail(&error.0),
    };
    let rel = relative(cwd, &file);
    let existed = file.exists();
    if !existed {
        let slug = flag_text(args, "slug")
            .map(str::to_owned)
            .or_else(|| args.positionals().first().cloned())
            .unwrap_or_default();
        if slug.is_empty() {
            return fail(text::init_needs_slug(lang));
        }
        if !valid_slug(&slug) {
            return fail(&text::init_bad_slug(lang, &slug));
        }
        if plan_symlink(&file) {
            return fail(&text::symlink(&rel));
        }
        let Some(template) = plan_template(lang) else {
            return fail("falta la plantilla del plan en los assets");
        };
        let body = template
            .replace("{{slug}}", &slug)
            .replace("{{target}}", &branch_base(&config.data));
        if let Some(parent) = file.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            return fail(&format!("no puedo crear {}", parent.display()));
        }
        if navori_core::atomic::write_file_atomic(&file, body.as_bytes()).is_err() {
            return fail(&format!("no puedo escribir {rel}"));
        }
    }
    let flag = match enable_flag(&config_path) {
        Ok(Flag::NonCanonical) => {
            return fail(&text::init_flag_edit(
                lang,
                &rel,
                &config_path.to_string_lossy(),
            ));
        }
        Ok(flag) => flag,
        Err(()) => {
            return fail(&text::init_no_config(lang, &config_path.to_string_lossy()));
        }
    };
    let mut stderr = match rerender(cwd) {
        Ok(stderr) => stderr,
        Err(reason) => return fail(&text::init_render_failed(lang, &reason)),
    };
    if matches!(flag, Flag::Set) && has_engine(&config.data, "codex") {
        stderr.push_str(&format!("aviso: {}\n", text::CODEX_TRUST));
    }
    if !existed {
        return Ran {
            stdout: format!("{}\n", text::init_created(lang, &rel)),
            stderr,
            code: 0,
        };
    }
    // A status failure (no remote yet) is reported, but the flag work above succeeded.
    let status = execute(
        &[
            "master".to_owned(),
            "status".to_owned(),
            "--no-fetch".to_owned(),
            "--cwd".to_owned(),
            cwd.to_string_lossy().into_owned(),
        ],
        cwd,
        false,
    );
    Ran {
        stdout: format!("{}\n{}", text::init_kept(lang, &rel), status.stdout),
        stderr: format!("{stderr}{}", status.stderr),
        code: 0,
    }
}

/// `Number(text)` kept to the decimal forms: `Some` only for a positive integer.
fn stage_number(args: &Parsed) -> std::result::Result<Option<u64>, String> {
    let received = match args.get("stage") {
        None => return Ok(None),
        Some(Value::Str(text)) => text.clone(),
        Some(Value::Bool(b)) => b.to_string(),
    };
    let trimmed = posix::js_trim(&received);
    let number = match trimmed {
        "true" => 1.0,
        "false" | "" => 0.0,
        other => other.parse::<f64>().unwrap_or(f64::NAN),
    };
    if number.is_finite()
        && number.fract() == 0.0
        && (1.0..=9_007_199_254_740_991.0).contains(&number)
    {
        #[expect(clippy::cast_possible_truncation, reason = "checked above")]
        #[expect(clippy::cast_sign_loss, reason = "checked above")]
        return Ok(Some(number as u64));
    }
    Err(text::bad_stage(&received))
}

/// `navori master migrate`: turns a v1 stage into the v2 plan. Prints the plan and the mapping
/// without `--write`. With it, the flag goes on first, the plan is written last and atomically
/// (C5), and the repo is rendered again; running it again with the plan it would write completes
/// the step that was left pending.
fn migrate(args: &Parsed, cwd: &Path) -> Ran {
    let stage = match stage_number(args) {
        Ok(stage) => stage,
        Err(message) => {
            return Ran {
                stderr: format!("{message}\n"),
                code: 1,
                ..Ran::default()
            };
        }
    };
    let config_path = cwd.join("navori.config.json");
    let Ok(config) = read_config(cwd) else {
        return fail(&text::init_no_config(
            Lang::resolve(None),
            &config_path.to_string_lossy(),
        ));
    };
    let lang = config.lang();
    let specs = navori_core::masterplan::state::specs_dir(&config.data);
    let Some(template) = plan_template(lang) else {
        return fail("falta la plantilla del plan en los assets");
    };
    let built = match v1::migrate(&v1::MigrateInput {
        cwd,
        specs_dir: &specs,
        branch_base: &branch_base(&config.data),
        stage,
        template: &template,
    }) {
        Ok(built) => built,
        Err(error) => return fail(&error.0),
    };
    let mut stderr: String = built
        .warnings
        .iter()
        .map(|w| format!("aviso: {w}\n"))
        .collect();
    let mapping = built.mapping.join("\n");
    if !args.flag("write") {
        return Ran {
            stdout: format!("{}\nMapeo:\n{mapping}\n{}", built.text, built.tail),
            stderr,
            code: 0,
        };
    }
    let file = match navori_core::masterplan::state::plan_path(cwd) {
        Ok(file) => file,
        Err(error) => return fail(&error.0),
    };
    let rel = relative(cwd, &file);
    if plan_symlink(&file) {
        return fail(&text::symlink(&rel));
    }
    let resume = match std::fs::read(&file) {
        Ok(existing) if existing == built.text.as_bytes() => true,
        Ok(_) => return fail(&format!("{rel} ya existe: no se sobreescribe")),
        Err(_) if file.exists() => return fail(&format!("no puedo leer {rel}")),
        Err(_) => false,
    };
    // C5: the flag first; a config that cannot take it stops here, before PLAN.md exists.
    let Ok(flag) = enable_flag(&config_path) else {
        return fail(&text::init_no_config(lang, &config_path.to_string_lossy()));
    };
    if !resume {
        if let Some(parent) = file.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            return fail(&format!("no puedo crear {}", parent.display()));
        }
        if navori_core::atomic::write_file_atomic(&file, built.text.as_bytes()).is_err() {
            return fail(&format!("no puedo escribir {rel}"));
        }
    }
    if matches!(flag, Flag::NonCanonical) {
        return fail(&text::init_flag_edit(
            lang,
            &rel,
            &config_path.to_string_lossy(),
        ));
    }
    match rerender(cwd) {
        Ok(render_stderr) => stderr.push_str(&render_stderr),
        Err(reason) => return fail(&text::init_render_failed(lang, &reason)),
    }
    if matches!(flag, Flag::Set) && has_engine(&config.data, "codex") {
        stderr.push_str(&format!("aviso: {}\n", text::CODEX_TRUST));
    }
    Ran {
        stdout: format!(
            "{}\nMapeo:\n{mapping}\n{}",
            text::init_created(lang, &rel),
            built.tail
        ),
        stderr,
        code: 0,
    }
}

fn recorded_output(recorded: &Recorded, lang: Lang) -> Ran {
    let mut stdout = String::new();
    for e in &recorded.entries {
        let date: String = e.at.chars().take(10).collect();
        let commit: String = e.commit.chars().take(7).collect();
        stdout.push_str(&text::verdict(
            lang,
            &e.id,
            e.verdict == Verdict::Accepted,
            &date,
            &commit,
            e.evidence.as_deref(),
            e.notes.as_ref().map_or(0, Vec::len),
        ));
        stdout.push('\n');
    }
    if recorded.published {
        stdout.push_str(&text::published(lang, LOG_BRANCH));
        stdout.push('\n');
    }
    Ran {
        stdout,
        stderr: if recorded.published {
            String::new()
        } else {
            text::error_line(&text::unpublished(lang, &recorded.reason))
        },
        code: 0,
    }
}

/// `accept` / `reject` of a v2 plan: the user's QA verdict on slices or decisions.
fn verdict_command(name: &str, verdict: Verdict, args: &Parsed, cwd: &Path) -> Ran {
    match has_plan(cwd) {
        Ok(true) => {}
        Ok(false) => return fail(&text::needs_plan(name)),
        Err(error) => return fail(&error.0),
    }
    // B1(1): the hook that asks for the user's confirmation only exists with the flag.
    match master_plan_flag(cwd) {
        Ok(true) => {}
        Ok(false) => return fail(&text::needs_flag(name)),
        Err(error) => return fail(&error.0),
    }
    let options = VerdictOptions {
        verdict,
        ids: args.positionals().to_vec(),
        evidence: flag_text(args, "evidence").map(str::to_owned),
        notes: notes_of(args.raw_args()),
        approved_by: flag_text(args, "approved-by").map(str::to_owned),
        fetch: args.flag("fetch"),
    };
    let lang = lang_of(cwd);
    guarded(record_verdicts(cwd, &options), |recorded| {
        recorded_output(&recorded, lang)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn notes_come_from_the_raw_argv() {
        assert_eq!(
            notes_of(&v(&["S1", "--notes", "a", "--notes=b", "--notes"])),
            ["a", "b", ""]
        );
    }

    #[test]
    fn tokens_between_master_and_the_leaf_are_found() {
        for (argv, between) in [
            (&["master", "accept"][..], false),
            (&["master", "-x", "accept"], true),
            (&["master", "--cwd=.", "accept", "S1"], true),
            (&["--yes", "master", "accept"], false),
            (&["master", "accept", "--cwd", "x"], false),
            (&["master", "--cwd", "x", "accept"], true),
        ] {
            assert_eq!(tokens_before_leaf(&v(argv)), between, "{argv:?}");
        }
    }

    #[test]
    fn the_acceptance_script_heading_is_found_like_the_pin() {
        for (content, found) in [
            ("# t\n## Guion de aceptación\n1.", true),
            ("## guion de aceptacion", true),
            ("x\r\n## ACCEPTANCE SCRIPT\r\n", true),
            ("## Guion de aceptaci", false),
            ("  ## Guion de aceptación", false),
            ("text ## Acceptance script", false),
            ("", false),
        ] {
            assert_eq!(has_acceptance_script(content), found, "{content:?}");
        }
    }
}
