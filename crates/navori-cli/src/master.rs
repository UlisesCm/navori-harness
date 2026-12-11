//! `navori master status | check | accept | reject` (and, in the next phase, `init` and `migrate`)
//! of the master plan v2 (spec 0063), ported from `commands/master.ts` and `lib/masterplan/report.ts`
//! of the pinned TS. The group is not wired into the binary yet: [`run_group`] is the entry the
//! wiring phase will register, [`execute`] the same thing as a function.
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
//! - **Wip** a `WIP:` beyond 2^53 loses the digits JS keeps no better.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use navori_core::js_json::{JsValue, number_to_js};
use navori_core::masterplan::Result;
use navori_core::masterplan::accept::{Recorded, VerdictOptions, record_verdicts};
use navori_core::masterplan::plan::{PlanFinding, Severity, canonical_slice_id, check_plan};
use navori_core::masterplan::state::{
    Fetch, IncomingOptions, LOG_BRANCH, PlanState, ReadOptions, SliceState, SliceStatus, Verdict,
    check_incoming, has_plan, plan_path, read_config, read_plan, read_plan_state,
};
use navori_core::posix;
use navori_core::render::context::Lang;

use crate::citty_args::{self, Arg, Command, Parsed, Resolved, Target, Value};
use crate::help::citty_no_color;
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

mod text;

// ---------------------------------------------------------------------------------------------
// The command tree, as `commands/master.ts` declares it (without the retired leaves).

const CWD: Arg = Arg::string("cwd", "Repo root");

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

/// `navori master …`: every argv of the group, answered natively. `argv` starts at `master`.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    let argv: Vec<String> = call
        .args
        .iter()
        .map(|a: &OsString| a.to_string_lossy().into_owned())
        .collect();
    let ran = match std::env::current_dir() {
        Ok(cwd) => execute(&argv, &cwd, !citty_no_color()),
        Err(_) => fail("No puedo leer el directorio actual."),
    };
    Outcome::Exit(
        Output {
            stdout: ran.stdout,
            stderr: ran.stderr,
            code: ran.code,
        }
        .emit(),
    )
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
            fail(text::NO_PLAN_INIT)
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
        return fail(text::NO_PLAN_INIT);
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
