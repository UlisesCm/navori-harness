//! `navori-rust`: parser, native command table and delegation to the TS CLI.

// Test code builds its fixtures with `std::fs` directly; only shipped code goes through `fs_write`.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "test fixtures mutate the filesystem directly"
    )
)]

pub mod add;
pub mod adopt;
mod argv;
pub mod autonomy;
pub mod autonomy_guard_hook;
pub mod backup;
pub mod cause;
pub mod citty_args;
pub(crate) mod clack;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: codex migrates after #2037/#2038/master land"
)]
pub mod codex;
pub mod codex_approval;
pub mod commands;
pub mod configure;
pub mod delegate;
pub mod director;
pub mod doctor;
pub mod dominio;
pub mod dominio_inject;
pub mod facts_cache;
pub(crate) mod fallback;
pub mod gate;
pub mod gate_foreign;
pub mod gate_probe;
pub mod gate_run;
pub mod handoff;
pub mod help;
pub mod hook;
pub mod hook_facts;
pub mod implementer_no_markdown_hook;
pub mod init;
pub(crate) mod init_wizard;
pub mod journal;
pub(crate) mod js_path;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: master migrates after #2037/#2038/master land"
)]
pub mod master;
pub mod merge;
pub mod migrations;
pub mod model_advisor;
pub(crate) mod native_io;
pub(crate) mod native_surface;
pub mod notices;
pub mod parser;
pub mod pii_egress_guard_hook;
pub mod plan;
pub mod plan_gate;
pub mod plan_gate_hook;
pub mod preset;
pub(crate) mod prompt;
pub mod publish_confirm_hook;
pub mod quality_gate;
pub mod receipt_ci;
pub mod receipt_gate;
pub mod receipt_review;
pub mod receipt_sign;
pub mod receipt_usage;
pub mod refresh;
pub mod remove;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: render migrates after #2037/#2038/master land"
)]
pub mod render;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: render_all migrates after #2037/#2038/master land"
)]
pub mod render_all;
pub mod retired;
pub mod scan;
pub mod self_link;
pub mod session_start;
pub mod shadow;
pub mod spec;
pub mod status;
pub mod subagent_stop;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: sync migrates after #2037/#2038/master land"
)]
pub mod sync;
pub mod tools;
pub mod unmodeled;
pub mod update;
pub mod workspace;

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::manifest::{Command, Manifest};

use parser::Invocation;

/// What a native command receives: the argv and the manifest entry that selected it.
pub struct NativeCall<'a> {
    /// The arguments, without the program name.
    pub args: &'a [OsString],
    /// The selecting entry, whose `flags` and `when` bound what runs natively (D3).
    pub entry: &'a Command,
}

/// How a native command ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It ran; the process exits with this code.
    Exit(ExitCode),
    /// The invocation is outside the native subset: the TS runs it. Returned only before any
    /// output or effect (R39).
    Delegate,
    /// A protective, user-facing refusal: stderr names the cause and the fix, the exit is the
    /// domain's. Returned only before any output or effect.
    Refused(cause::Refusal),
    /// This version does not implement the case (exit 69). Returned only before any output or
    /// effect.
    Unmodeled(cause::CauseId),
}

/// An argv-level result of a command not yet migrated: `None` hands the invocation to the TS before
/// any output (D3). Legacy-cut: only the sites of P5/P6 still use it.
fn outcome(code: Option<ExitCode>) -> Outcome {
    code.map_or(Outcome::Delegate, Outcome::Exit)
}

/// An argv-level result of a migrated command: `None` is the unmodeled stop `id`.
pub(crate) fn outcome_or(code: Option<ExitCode>, id: cause::CauseId) -> Outcome {
    code.map_or(Outcome::Unmodeled(id), Outcome::Exit)
}

/// A natively implemented command. Listing one here is not enough to run it: the manifest must
/// also select it (R7).
pub struct NativeCommand {
    /// Command path, equal to the manifest entry's `path`.
    pub path: &'static [&'static str],
    /// The implementation.
    pub run: fn(&NativeCall<'_>) -> Outcome,
}

fn print_version(_: &NativeCall<'_>) -> Outcome {
    println!("{}", navori_core::VERSION);
    Outcome::Exit(ExitCode::SUCCESS)
}

fn print_root_help(_: &NativeCall<'_>) -> Outcome {
    print!("{}", help::root_help(navori_core::VERSION));
    Outcome::Exit(ExitCode::SUCCESS)
}

/// Every native implementation in this build.
pub const NATIVE: &[NativeCommand] = &[
    NativeCommand {
        path: &["--version"],
        run: print_version,
    },
    NativeCommand {
        path: &["--help"],
        run: print_root_help,
    },
    NativeCommand {
        path: &["autonomy", "init"],
        run: autonomy::run_init,
    },
    NativeCommand {
        path: &["autonomy", "consent"],
        run: autonomy::run_consent,
    },
    NativeCommand {
        path: &["autonomy", "status"],
        run: autonomy::run_status,
    },
    NativeCommand {
        path: &["autonomy"],
        run: autonomy::run_group,
    },
    NativeCommand {
        path: &["director", "status"],
        run: director::run_status,
    },
    NativeCommand {
        path: &["director", "verify"],
        run: director::run_verify,
    },
    NativeCommand {
        path: &["director", "log"],
        run: director::run_log,
    },
    NativeCommand {
        path: &["director", "queue", "add"],
        run: director::run_queue_add,
    },
    NativeCommand {
        path: &["director", "queue", "resolve"],
        run: director::run_queue_resolve,
    },
    NativeCommand {
        path: &["director", "queue"],
        run: director::run_queue,
    },
    NativeCommand {
        path: &["director", "report"],
        run: director::run_report,
    },
    NativeCommand {
        path: &["director", "inbox"],
        run: director::run_inbox,
    },
    NativeCommand {
        path: &["director", "release"],
        run: director::run_release,
    },
    NativeCommand {
        path: &["director"],
        run: director::run_group,
    },
    NativeCommand {
        path: &["merge"],
        run: merge::run_merge,
    },
    NativeCommand {
        path: &["gate"],
        run: gate::run,
    },
    NativeCommand {
        path: &["gate", "fast"],
        run: gate_run::run,
    },
    NativeCommand {
        path: &["gate", "full"],
        run: gate_run::run,
    },
    NativeCommand {
        path: &["gate", "foreign"],
        run: gate_foreign::run,
    },
    NativeCommand {
        path: &["gate", "probe"],
        run: gate_probe::run,
    },
    NativeCommand {
        path: &["plan", "gate"],
        run: plan_gate::run,
    },
    NativeCommand {
        path: &["plan", "classify"],
        run: plan::run_classify,
    },
    NativeCommand {
        path: &["plan", "check"],
        run: plan::run_check,
    },
    NativeCommand {
        path: &["plan", "render"],
        run: plan::run_render,
    },
    NativeCommand {
        path: &["plan", "update"],
        run: plan::run_update,
    },
    NativeCommand {
        path: &["plan", "escalation-reset"],
        run: plan::run_escalation_reset,
    },
    NativeCommand {
        path: &["plan", "acknowledge"],
        run: plan::run_acknowledge,
    },
    NativeCommand {
        path: &["plan", "resume"],
        run: plan::run_resume,
    },
    NativeCommand {
        path: &["plan"],
        run: plan::run_group,
    },
    NativeCommand {
        path: &["dominio", "inject"],
        run: dominio_inject::run,
    },
    NativeCommand {
        path: &["dominio", "init"],
        run: dominio::run_init,
    },
    NativeCommand {
        path: &["dominio", "list"],
        run: dominio::run_list,
    },
    NativeCommand {
        path: &["dominio", "show"],
        run: dominio::run_show,
    },
    NativeCommand {
        path: &["dominio", "reindex"],
        run: dominio::run_reindex,
    },
    NativeCommand {
        path: &["dominio", "doctor"],
        run: dominio::run_doctor,
    },
    NativeCommand {
        path: &["dominio"],
        run: dominio::run_group,
    },
    NativeCommand {
        path: &["tools", "notice"],
        run: tools::notice,
    },
    NativeCommand {
        path: &["tools", "session-context"],
        run: tools::session_context_command,
    },
    NativeCommand {
        path: &["tools"],
        run: tools::run_group,
    },
    NativeCommand {
        path: &["init"],
        run: init::run,
    },
    NativeCommand {
        path: &["refresh"],
        run: refresh::run,
    },
    NativeCommand {
        path: &["render"],
        run: render::run,
    },
    NativeCommand {
        path: &["spec", "classify"],
        run: spec::run_classify,
    },
    NativeCommand {
        path: &["spec", "check"],
        run: spec::run_check,
    },
    NativeCommand {
        path: &["spec"],
        run: spec::run_group,
    },
    NativeCommand {
        path: &["handoff", "check"],
        run: handoff::run_check,
    },
    NativeCommand {
        path: &["handoff", "render"],
        run: handoff::run_render,
    },
    NativeCommand {
        path: &["handoff", "log-review"],
        run: handoff::run_log_review,
    },
    NativeCommand {
        path: &["handoff", "attest"],
        run: handoff::run_attest,
    },
    NativeCommand {
        path: &["handoff", "prepare-parallel"],
        run: handoff::run_prepare,
    },
    NativeCommand {
        path: &["handoff", "begin-parallel"],
        run: handoff::run_begin,
    },
    NativeCommand {
        path: &["handoff", "complete-parallel"],
        run: handoff::run_complete,
    },
    NativeCommand {
        path: &["handoff", "finalize-parallel"],
        run: handoff::run_finalize,
    },
    NativeCommand {
        path: &["handoff"],
        run: handoff::run_group,
    },
    NativeCommand {
        path: &["receipt", "review"],
        run: receipt_usage::run_review,
    },
    NativeCommand {
        path: &["receipt"],
        run: receipt_usage::run_receipt,
    },
    NativeCommand {
        path: &["receipt", "review", "begin"],
        run: receipt_review::run_begin,
    },
    NativeCommand {
        path: &["receipt", "review", "seal"],
        run: receipt_review::run_seal,
    },
    NativeCommand {
        path: &["receipt", "review", "preflight"],
        run: receipt_review::run_preflight,
    },
    NativeCommand {
        path: &["receipt", "sign"],
        run: receipt_sign::run_sign,
    },
    NativeCommand {
        path: &["receipt", "check"],
        run: receipt_sign::run_check,
    },
    NativeCommand {
        path: &["receipt", "gate"],
        run: receipt_gate::run_gate,
    },
    NativeCommand {
        path: &["receipt", "ci"],
        run: receipt_ci::run_ci,
    },
    NativeCommand {
        path: &["backup", "list"],
        run: backup::run_list,
    },
    NativeCommand {
        path: &["backup", "restore"],
        run: backup::run_restore,
    },
    NativeCommand {
        path: &["backup", "prune"],
        run: backup::run_prune,
    },
    NativeCommand {
        path: &["backup"],
        run: backup::run_group,
    },
    NativeCommand {
        path: &["migrations", "list"],
        run: migrations::run_list,
    },
    NativeCommand {
        path: &["migrations", "restore"],
        run: migrations::run_restore,
    },
    NativeCommand {
        path: &["migrations"],
        run: migrations::run_group,
    },
    NativeCommand {
        path: &["preset", "init"],
        run: preset::run_init,
    },
    NativeCommand {
        path: &["preset"],
        run: preset::run_group,
    },
    NativeCommand {
        path: &["adopt"],
        run: adopt::run,
    },
    NativeCommand {
        path: &["sync"],
        run: sync::run,
    },
    NativeCommand {
        path: &["remove"],
        run: remove::run,
    },
    NativeCommand {
        path: &["configure", "quality-gate"],
        run: configure::run_quality_gate,
    },
    NativeCommand {
        path: &["configure", "language"],
        run: configure::run_language,
    },
    NativeCommand {
        path: &["configure", "branch-base"],
        run: configure::run_branch_base,
    },
    NativeCommand {
        path: &["configure", "pr-target"],
        run: configure::run_pr_target,
    },
    NativeCommand {
        path: &["configure", "workspace"],
        run: configure::run_workspace,
    },
    NativeCommand {
        path: &["configure", "plugins"],
        run: configure::run_plugins,
    },
    NativeCommand {
        path: &["configure", "engines"],
        run: configure::run_engines,
    },
    NativeCommand {
        path: &["configure", "blocks"],
        run: configure::run_blocks,
    },
    NativeCommand {
        path: &["configure", "migrate"],
        run: configure::run_migrate,
    },
    NativeCommand {
        path: &["add"],
        run: add::run,
    },
    NativeCommand {
        path: &["update"],
        run: update::run,
    },
    NativeCommand {
        path: &["scan"],
        run: scan::run,
    },
    NativeCommand {
        path: &["status"],
        run: status::run,
    },
    NativeCommand {
        path: &["doctor"],
        run: doctor::run,
    },
    NativeCommand {
        path: &["workspace", "init"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["workspace", "ls"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["workspace", "add-repo"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["workspace", "link"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["workspace", "render"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["workspace"],
        run: workspace::run_listed,
    },
    NativeCommand {
        path: &["master", "init"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master", "migrate"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master", "check"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master", "accept"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master", "reject"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master", "status"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["master"],
        run: master::run_listed,
    },
    NativeCommand {
        path: &["codex", "trust"],
        run: codex::run_listed,
    },
    NativeCommand {
        path: &["codex", "approval"],
        run: codex::run_listed,
    },
    NativeCommand {
        path: &["codex"],
        run: codex::run_listed,
    },
];

/// The native command that runs `invocation` and the entry that selected it, or `None` to
/// delegate (R5, R7).
#[must_use]
pub fn dispatch<'m>(
    manifest: &'m Manifest,
    invocation: &Invocation,
) -> Option<(&'static NativeCommand, &'m Command)> {
    let entry = manifest.select(&invocation.path, &invocation.flags)?;
    let native = NATIVE.iter().find(|native| {
        native
            .path
            .iter()
            .copied()
            .eq(entry.path.iter().map(String::as_str))
    })?;
    Some((native, entry))
}

/// Prints a stop on stderr and exits with its code; an unmodeled one goes through the one exit
/// function ([`unmodeled::exit`]: 69 before any write, 72 after).
pub(crate) fn stop_exit(command: &str, stop: &cause::Stop) -> ExitCode {
    match stop {
        cause::Stop::Unmodeled(id) => unmodeled::exit(command, *id),
        cause::Stop::Refused(_) => {
            eprint!("{}", stop.stderr());
            ExitCode::from(stop.code())
        }
    }
}

/// Entry point shared by the binary and the tests.
#[must_use]
pub fn run(args: &[OsString]) -> ExitCode {
    let looped = delegate::is_loop(
        std::env::var_os(delegate::DELEGATED_VAR).as_deref(),
        std::process::id(),
    );
    if looped {
        eprintln!(
            "navori-rust: delegation loop: {} points back to navori-rust (pid {})",
            delegate::TS_CLI_VAR,
            std::process::id()
        );
        return ExitCode::from(delegate::EXIT_LOOP);
    }
    // Internal hooks never delegate, but still obey the global same-process loop guard.
    if args.first().is_some_and(|arg| arg == "hook") {
        return hook::run(&args[1..]);
    }
    // A retired command (`audit`, `ticket`, `registry`, `workspace rename|set-default|show|delete`,
    // `codex evaluation|profile|integration`),
    // with any argv, is answered here: before the manifest (no delegation to the TS, which would
    // still run it) and before stdin, notices and the update worker (no side effect at all).
    if retired::selects(args) {
        return retired::run(args);
    }
    // The rest of `workspace` is native and answered whole, so no argv of the group (an undeclared
    // flag, a bad subcommand) can fall through the manifest to the TS.
    if argv::first_command(args).is_some_and(|command| command == "workspace") {
        return workspace::answer(args);
    }
    // Likewise `codex`: `trust` and `approval` are native, the rest of the group is retired or a
    // usage error, and no argv of it reaches the TS.
    if argv::first_command(args).is_some_and(|command| command == "codex") {
        return codex::answer(args);
    }
    // `master` is native and answered whole too: its v1 subcommands are retired above, and any
    // other argv (an unknown subcommand, a flag in front of the leaf) gets the group's own answer.
    if argv::first_command(args).is_some_and(|command| command == "master") {
        return master::answer(args);
    }
    // `self-link` on a bin that is already the binary: answered before the manifest, like `hook`.
    if self_link::selects(args) {
        return self_link::run();
    }
    // `index.ts`'s order: the private workers, then the update notice, then the command.
    if let Some(code) = notices::worker(args) {
        return code;
    }
    notices::before_command(args);
    dispatch_or_delegate(args)
}

/// How a dispatch ended, before anything is printed for a stop.
pub(crate) enum Dispatched {
    /// A native command ran; the process exits with this code.
    Done(ExitCode),
    /// A native command stopped: `command` is the selected entry's path.
    Stopped {
        /// The command path, space-joined.
        command: String,
        /// Why it stopped.
        stop: cause::Stop,
    },
    /// No native command takes this invocation.
    Delegate,
}

/// Selects and runs the native command for `args`, if any.
pub(crate) fn dispatch_native(args: &[OsString]) -> Dispatched {
    let manifest = match Manifest::embedded() {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("navori-rust: invalid embedded manifest: {error}");
            return Dispatched::Done(ExitCode::FAILURE);
        }
    };
    if let Some(answer) = fallback::pre(args) {
        return answer;
    }
    let invocation = parser::parse(args);
    if let Some((native, entry)) = dispatch(&manifest, &invocation) {
        let command = entry.path.join(" ");
        match (native.run)(&NativeCall { args, entry }) {
            Outcome::Exit(code) => return Dispatched::Done(code),
            Outcome::Refused(refusal) => {
                return Dispatched::Stopped {
                    command,
                    stop: cause::Stop::Refused(refusal),
                };
            }
            Outcome::Unmodeled(id) => {
                return Dispatched::Stopped {
                    command,
                    stop: cause::Stop::Unmodeled(id),
                };
            }
            Outcome::Delegate => {}
        }
    }
    // An argv the manifest does not select: citty's answer, or an unmodeled stop (see `fallback`).
    fallback::answer(args).unwrap_or(Dispatched::Delegate)
}

/// Runs `args` natively when the manifest selects a native command, else hands them to the TS.
/// [`run`] without its guards and notices.
pub(crate) fn dispatch_or_delegate(args: &[OsString]) -> ExitCode {
    match dispatch_native(args) {
        Dispatched::Done(code) => code,
        Dispatched::Stopped { command, stop } => stop_exit(&command, &stop),
        Dispatched::Delegate => {
            let subcommand = args
                .first()
                .map_or_else(|| "(none)".to_owned(), |a| a.to_string_lossy().into_owned());
            delegate::run(args, &subcommand)
        }
    }
}
