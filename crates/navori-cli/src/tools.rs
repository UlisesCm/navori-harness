//! `navori tools`, `tools notice` and `tools session-context`, native (spec 0059 D34, R56, R59).
//!
//! The argv shapes citty reads one way only are native, usage and `--help` included; any other
//! stops unmodeled before stdin, output or a write. The refresh worker is
//! [`crate::notices::spawn_worker`].

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use navori_core::tools::{Printed, notice::notice_reserve, notice_command, session_context};
use navori_core::workspace::registry::Stop;

use crate::backup::{Leaf, PROTOTYPE_KEYS, parse_leaf};
use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::notices::spawn_worker;
use crate::{NativeCall, Outcome};

const NOTICE: CommandDef = CommandDef {
    name: "notice",
    description: "Emit pending tool update notices for the SessionStart hook",
    args: &[ArgDef {
        name: "ack",
        kind: ArgKind::String,
        description: "Comma-separated pluginId@x.y.z pairs to mark as delivered",
    }],
    sub_commands: &[],
};

const SESSION_CONTEXT: CommandDef = CommandDef {
    name: "session-context",
    description: "Emit the notice and Dominio sections for the SessionStart hook in one call",
    args: &[ArgDef {
        name: "notice-reserve",
        kind: ArgKind::String,
        description: "UTF-8 bytes reserved for notice delivery",
    }],
    sub_commands: &[],
};

const TOOLS: CommandDef = CommandDef {
    name: "tools",
    description: "Machine commands about external tools",
    args: &[],
    sub_commands: &[
        ("notice", NOTICE.description),
        ("session-context", SESSION_CONTEXT.description),
    ],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const PARENT: Parent<'static> = Parent {
    name: "tools",
    version: None,
};

fn emit(printed: &Printed) -> ExitCode {
    let mut stderr = std::io::stderr().lock();
    for line in &printed.stderr {
        let _ = writeln!(stderr, "{line}");
    }
    let _ = std::io::stdout()
        .lock()
        .write_all(printed.stdout.as_bytes());
    if printed.failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn context() -> Option<(Vec<(OsString, OsString)>, std::path::PathBuf)> {
    Some((std::env::vars_os().collect(), std::env::current_dir().ok()?))
}

fn is_help(arg: &&str) -> bool {
    *arg == "--help" || *arg == "-h"
}

/// `tools` alone: usage, `--help` and unknown subcommands.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(group_args(call.args), crate::cause::CauseId::ToolsGroup)
}

/// The argv-level implementation of [`run_group`].
fn group_args(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (first, rest) = argv.split_first()?;
    if *first != "tools" || rest.contains(&"--") {
        return None;
    }
    let help = rest.iter().any(is_help);
    let at = rest.iter().position(|a| !a.starts_with('-'));
    if rest[..at.unwrap_or(rest.len())].iter().any(|a| !is_help(a)) {
        return None;
    }
    let error = match at.map(|at| rest[at]) {
        None => "No command specified.".to_owned(),
        // Their own rows, or the TS's.
        Some("notice" | "session-context") => return None,
        Some(name) if PROTOTYPE_KEYS.contains(&name) => return None,
        Some(name) => {
            let paint = Paint {
                color: !citty_no_color(),
            };
            format!("Unknown command {}", paint.cyan(name))
        }
    };
    Some(Output::usage(&TOOLS, ROOT, (!help).then_some(error)).emit())
}

/// What the argv of a subcommand asks for.
enum Request<'a> {
    Usage,
    Run(Leaf<'a>),
}

/// `tools <subcommand> …` with its one string flag, or `None` for the TS. Positionals are
/// ignored, as citty does with the ones a command does not declare.
fn request<'a>(argv: &[&'a str], flag: &'static str) -> Option<Request<'a>> {
    let rest = argv.get(2..)?;
    if rest.contains(&"--") {
        return None;
    }
    if rest.iter().any(is_help) {
        return Some(Request::Usage);
    }
    parse_leaf(&without_undeclared(rest, &[flag, "help"]), &[flag], &[]).map(Request::Run)
}

/// `rest` without the long flags the command does not declare (mri reads them, citty ignores
/// them): `--x`, `--x=v` and the one value `--x v` takes when the next token is not a flag.
pub(crate) fn without_undeclared<'a>(rest: &[&'a str], declared: &[&str]) -> Vec<&'a str> {
    let mut kept = Vec::with_capacity(rest.len());
    let mut index = 0;
    while index < rest.len() {
        let token = rest[index];
        index += 1;
        let Some(body) = token.strip_prefix("--") else {
            kept.push(token);
            continue;
        };
        let name = body.split_once('=').map_or(body, |(name, _)| name);
        if declared.contains(&name) {
            kept.push(token);
        } else if !body.contains('=') && rest.get(index).is_some_and(|next| !next.starts_with('-'))
        {
            index += 1;
        }
    }
    kept
}

/// `tools notice [--ack <pairs>]`, or `None` for the TS.
pub fn notice(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(notice_args(call.args), crate::cause::CauseId::ToolsNotice)
}

/// The argv-level implementation of [`notice`].
fn notice_args(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let options = match request(&argv, "ack")? {
        Request::Usage => return Some(Output::usage(&NOTICE, PARENT, None).emit()),
        Request::Run(options) => options,
    };
    let (env, cwd) = context()?;
    match notice_command(&env, &cwd, options.get("ack"), &spawn_worker) {
        Ok(printed) => Some(emit(&printed)),
        Err(Stop::Delegate(_)) => None,
        Err(Stop::Throw) => Some(ExitCode::SUCCESS),
    }
}

/// `tools session-context [--notice-reserve <bytes>]`, or `None` for the TS.
pub fn session_context_command(call: &NativeCall<'_>) -> Outcome {
    crate::outcome_or(
        session_context_command_args(call.args),
        crate::cause::CauseId::ToolsSessionContext,
    )
}

/// The argv-level implementation of [`session_context_command`].
fn session_context_command_args(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let options = match request(&argv, "notice-reserve")? {
        Request::Usage => return Some(Output::usage(&SESSION_CONTEXT, PARENT, None).emit()),
        Request::Run(options) => options,
    };
    let reserve = options.get("notice-reserve").map(notice_reserve);
    let (env, cwd) = context()?;
    match session_context(&env, &cwd, reserve, &spawn_worker) {
        Ok(printed) => Some(emit(&printed)),
        Err(Stop::Delegate(_)) => None,
        Err(Stop::Throw) => Some(ExitCode::FAILURE),
    }
}
