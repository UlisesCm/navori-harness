//! `navori director log`, native only (spec 0073, E3). The rest of the `director` group
//! (status, verify, queue, report, inbox) ships in E4.
//!
//! `log` appends a class (a) decision to the repo's log, signed and with its evidence. It checks
//! the role first, exactly as `navori merge` does: the director checkout and a live lease of this
//! session. A class (c) rule is refused: only the owner decides it, so it goes to the queue.

use std::ffi::OsString;
use std::path::PathBuf;

use navori_core::autonomy::decisions::{self, Entry};
use navori_core::autonomy::director::{Session, validate_log};
use navori_core::autonomy::flight_rules;
use navori_core::autonomy::live::Live;
use navori_core::autonomy::merge::{Facts as _, check_role};
use navori_core::autonomy::now_rfc3339;
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;

use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

const LOG: CommandDef = CommandDef {
    name: "log",
    description: "Log a class (a) decision with its evidence (director checkout and live lease only)",
    args: &[
        ArgDef {
            name: "rule",
            kind: ArgKind::RequiredString,
            description: "Flight rule id, or second-review",
        },
        ArgDef {
            name: "decision",
            kind: ArgKind::RequiredString,
            description: "What was decided",
        },
        ArgDef {
            name: "evidence",
            kind: ArgKind::String,
            description: "Url, path or hash that backs it (repeat the flag for several)",
        },
        ArgDef {
            name: "pr",
            kind: ArgKind::String,
            description: "PR number (second-review)",
        },
        ArgDef {
            name: "sha",
            kind: ArgKind::String,
            description: "Head sha the decision covers (second-review)",
        },
        ArgDef {
            name: "cwd",
            kind: ArgKind::String,
            description: "Director checkout (default: current)",
        },
    ],
    sub_commands: &[],
};

const DIRECTOR: CommandDef = CommandDef {
    name: "director",
    description: "The director session of an orchestrated project",
    args: &[],
    sub_commands: &[("log", LOG.description)],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const DIRECTOR_PARENT: Parent<'static> = Parent {
    name: "director",
    version: None,
};

/// `director` alone. A subcommand reaches the group only when its own manifest entry is missing,
/// so it is handed on like any unlisted implementation.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    let sub = call.args.get(1).and_then(|arg| arg.to_str());
    if DIRECTOR
        .sub_commands
        .iter()
        .any(|(name, _)| Some(*name) == sub)
    {
        return Outcome::Delegate;
    }
    Outcome::Exit(group(call.args).emit())
}

/// `director log`.
#[must_use]
pub fn run_log(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(log(call.args).emit())
}

fn fail(stderr: String) -> Output {
    Output {
        stderr,
        code: 1,
        ..Output::default()
    }
}

fn usage(message: &str) -> Output {
    Output::usage(&LOG, DIRECTOR_PARENT, Some(message.to_owned()))
}

fn group(args: &[OsString]) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let rest: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let help = rest.iter().any(|a| *a == "--help" || *a == "-h");
    let error = match rest.iter().find(|a| !a.starts_with('-')) {
        None => (!help).then(|| "No command specified.".to_owned()),
        Some(name) => {
            let paint = Paint {
                color: !citty_no_color(),
            };
            (!help).then(|| format!("Unknown command {}", paint.cyan(name)))
        }
    };
    Output::usage(&DIRECTOR, ROOT, error)
}

/// The options of `log`; `evidence` may repeat.
#[derive(Default)]
struct LogOptions {
    rule: Option<String>,
    decision: Option<String>,
    evidence: Vec<String>,
    pr: Option<String>,
    sha: Option<String>,
    cwd: Option<String>,
}

fn parse_log(tokens: &[&str]) -> Option<LogOptions> {
    let mut out = LogOptions::default();
    let mut index = 0;
    while index < tokens.len() {
        let body = tokens[index].strip_prefix("--")?;
        index += 1;
        let (name, inline) = body
            .split_once('=')
            .map_or((body, None), |(n, v)| (n, Some(v)));
        let value = match inline {
            Some(value) => value,
            None => {
                let next = *tokens.get(index)?;
                index += 1;
                next
            }
        };
        if value.is_empty() || value.starts_with('-') {
            return None;
        }
        let value = value.to_owned();
        let single =
            |slot: &mut Option<String>| slot.replace(value.clone()).is_none().then_some(());
        match name {
            "rule" => single(&mut out.rule)?,
            "decision" => single(&mut out.decision)?,
            "pr" => single(&mut out.pr)?,
            "sha" => single(&mut out.sha)?,
            "cwd" => single(&mut out.cwd)?,
            "evidence" => out.evidence.push(value),
            _ => return None,
        }
    }
    Some(out)
}

fn log(args: &[OsString]) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let rest: Vec<&str> = argv.iter().skip(2).map(String::as_str).collect();
    if rest.iter().any(|a| *a == "--help" || *a == "-h") {
        return Output::usage(&LOG, DIRECTOR_PARENT, None);
    }
    let Some(options) = parse_log(&rest) else {
        return usage("Invalid arguments.");
    };
    let (Some(rule), Some(decision)) = (&options.rule, &options.decision) else {
        return usage("Missing required argument: --rule and --decision");
    };
    let pr = match options.pr.as_deref().map(str::parse::<u64>) {
        None => None,
        Some(Ok(pr)) => Some(pr),
        Some(Err(_)) => return usage("--pr must be a number"),
    };
    let cwd = match &options.cwd {
        Some(dir) => PathBuf::from(dir),
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(_) => {
                return fail("navori director log: cannot read the current directory\n".to_owned());
            }
        },
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute());
    let exe = std::env::current_exe().ok();
    let env = process_env();
    let session = Session::from_env(|name| std::env::var(name).ok());
    let live = Live {
        checkout: &cwd,
        home: home.as_deref(),
        exe: exe.as_deref(),
        env: &env,
        runner: &RealRunner,
        session: session.clone(),
    };
    let denied =
        |refusal: &dyn std::fmt::Display| fail(format!("navori director log: {refusal}\n"));
    let role = match live.role_checked(false) {
        Ok(role) => role,
        Err(refusal) => return denied(&refusal),
    };
    if let Err(refusal) = check_role(&role) {
        return denied(&refusal);
    }
    if let Err(refusal) = live.renew_lease() {
        return denied(&refusal);
    }
    let rules = match flight_rules::read(&cwd) {
        Ok(rules) => rules,
        Err(error) => return fail(format!("navori director log: {error}\n")),
    };
    if let Err(error) = validate_log(
        &rules,
        rule,
        decision,
        &options.evidence,
        pr,
        options.sha.as_deref(),
    ) {
        return fail(format!("navori director log: {error}\n"));
    }
    let dir = match live.store() {
        Ok(dir) => dir,
        Err(refusal) => return denied(&refusal),
    };
    let entry = Entry {
        at: now_rfc3339(),
        rule: rule.clone(),
        decision: decision.clone(),
        signer: live.signer(),
        evidence: options.evidence.clone(),
        pr,
        sha: options.sha.clone(),
    };
    match decisions::append(&dir, &entry) {
        Ok(()) => Output {
            stdout: format!("Logged {rule}: {decision}\n"),
            ..Output::default()
        },
        Err(error) => fail(format!("navori director log: {error}\n")),
    }
}
