//! `navori autonomy init|consent|status`, native only (spec 0073, E1).
//!
//! `init` writes the flight rules once. `consent` shows what it binds and asks, and only runs in
//! the main checkout with a terminal on stdin and stdout: an agent's Bash has neither. `status`
//! reads the effective level, deletes a stale consent and reports a failed deletion.
//!
//! These commands have no counterpart in the frozen TS, so nothing here delegates: every shape
//! ends in an exit code.

use std::ffi::OsString;
use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};

use navori_core::autonomy::consent::{
    self, Component, DefaultBranchError, PrepareError, Prepared, State,
};
use navori_core::autonomy::flight_rules::{self, Class, InitError};
use navori_core::autonomy::{self, Mode};

use crate::backup::parse_leaf;
use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::prompt::{self, Ask, Decision, Terminal};
use crate::{NativeCall, Outcome};

const CWD: ArgDef = ArgDef {
    name: "cwd",
    kind: ArgKind::String,
    description: "Project directory (default: current)",
};

const INIT: CommandDef = CommandDef {
    name: "init",
    description: "Write .navori/flight-rules.json once (never overwrites)",
    args: &[CWD],
    sub_commands: &[],
};

const CONSENT: CommandDef = CommandDef {
    name: "consent",
    description: "Consent to the autonomy of this repo (main checkout, interactive terminal only)",
    args: &[CWD],
    sub_commands: &[],
};

const STATUS: CommandDef = CommandDef {
    name: "status",
    description: "Show the effective autonomy level and the state of the consent",
    args: &[CWD],
    sub_commands: &[],
};

const AUTONOMY: CommandDef = CommandDef {
    name: "autonomy",
    description: "Per-project autonomy: flight rules, consent and status",
    args: &[],
    sub_commands: &[
        ("init", INIT.description),
        ("consent", CONSENT.description),
        ("status", STATUS.description),
    ],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const AUTONOMY_PARENT: Parent<'static> = Parent {
    name: "autonomy",
    version: None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Group,
    Init,
    Consent,
    Status,
}

/// `autonomy` alone. A subcommand reaches the group only when its own manifest entry is
/// missing, so it is handed on like any unlisted implementation.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    let sub = call.args.get(1).and_then(|arg| arg.to_str());
    if AUTONOMY
        .sub_commands
        .iter()
        .any(|(name, _)| Some(*name) == sub)
    {
        return Outcome::Unmodeled(crate::cause::CauseId::AutonomyGroup);
    }
    dispatch(call.args, Row::Group)
}

/// `autonomy init`.
#[must_use]
pub fn run_init(call: &NativeCall<'_>) -> Outcome {
    dispatch(call.args, Row::Init)
}

/// `autonomy consent`.
#[must_use]
pub fn run_consent(call: &NativeCall<'_>) -> Outcome {
    dispatch(call.args, Row::Consent)
}

/// `autonomy status`.
#[must_use]
pub fn run_status(call: &NativeCall<'_>) -> Outcome {
    dispatch(call.args, Row::Status)
}

fn fail(stderr: String) -> Output {
    Output {
        stderr,
        code: 1,
        ..Output::default()
    }
}

fn usage_error(def: &CommandDef, parent: Parent<'_>, message: String) -> Output {
    Output::usage(def, parent, Some(message))
}

fn dispatch(args: &[OsString], row: Row) -> Outcome {
    let out = run(args, row, &mut Terminal, &Env::real());
    Outcome::Exit(out.emit())
}

/// What the commands read from the process: kept apart so a test can pin each one.
struct Env {
    home: Option<PathBuf>,
    exe: Option<PathBuf>,
    cwd: Option<PathBuf>,
    stdin_tty: bool,
    stdout_tty: bool,
}

impl Env {
    fn real() -> Self {
        Self {
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute()),
            exe: std::env::current_exe().ok(),
            cwd: std::env::current_dir().ok(),
            stdin_tty: std::io::stdin().is_terminal(),
            stdout_tty: std::io::stdout().is_terminal(),
        }
    }
}

fn run(args: &[OsString], row: Row, ask: &mut dyn Ask, env: &Env) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let rest: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let is_help = |a: &&str| *a == "--help" || *a == "-h";
    let help = rest.iter().any(is_help);
    let at = rest.iter().position(|a| !a.starts_with('-'));
    let Some(at) = at else {
        if row != Row::Group {
            return usage_error(&AUTONOMY, ROOT, "No command specified.".to_owned());
        }
        let error = (!help).then(|| "No command specified.".to_owned());
        return Output::usage(&AUTONOMY, ROOT, error);
    };
    let (def, leaf_row) = match rest[at] {
        "init" => (&INIT, Row::Init),
        "consent" => (&CONSENT, Row::Consent),
        "status" => (&STATUS, Row::Status),
        name => {
            let paint = Paint {
                color: !citty_no_color(),
            };
            let error = (!help).then(|| format!("Unknown command {}", paint.cyan(name)));
            return Output::usage(&AUTONOMY, ROOT, error);
        }
    };
    if leaf_row != row {
        return usage_error(&AUTONOMY, ROOT, format!("Unknown command {}", rest[at]));
    }
    if help {
        return Output::usage(def, AUTONOMY_PARENT, None);
    }
    let Some(options) = parse_leaf(&rest[at + 1..], &["cwd"], &[]) else {
        return usage_error(def, AUTONOMY_PARENT, "Invalid arguments.".to_owned());
    };
    let cwd = match options.get("cwd") {
        Some(dir) => PathBuf::from(dir),
        None => match &env.cwd {
            Some(dir) => dir.clone(),
            None => return fail("navori: cannot read the current directory\n".to_owned()),
        },
    };
    match row {
        Row::Init => init(&cwd),
        Row::Consent => consent_command(&cwd, ask, env),
        Row::Status => status(&cwd, env),
        Row::Group => Output::usage(&AUTONOMY, ROOT, None),
    }
}

fn init(cwd: &Path) -> Output {
    match flight_rules::init(cwd, &autonomy::today_utc()) {
        Ok(path) => Output {
            stdout: format!(
                "Wrote {}. Review it: every rule carries its dated origin and its class.\n",
                path.display()
            ),
            ..Output::default()
        },
        Err(InitError::Exists) => fail(format!(
            "{} already exists; it is never overwritten\n",
            flight_rules::FLIGHT_RULES_FILE
        )),
        Err(InitError::Io(error)) => {
            fail(format!("navori: cannot write the flight rules: {error}\n"))
        }
    }
}

fn class_label(class: Class) -> &'static str {
    match class {
        Class::Director => "director",
        Class::Owner => "only the owner",
    }
}

/// What consent shows before asking: the level, the integration branches, the director checkout
/// and every flight rule with its dated origin and its class.
fn summary(prepared: &Prepared) -> String {
    let mut text = format!(
        "Autonomy consent for {}\n  level: {}\n  integration branches: {}\n  merge method: {}\n  director checkout: {}\n  flight rules ({}):\n",
        prepared.identity.remote,
        prepared.autonomy.mode.as_str(),
        prepared.autonomy.integration_branches.join(", "),
        prepared.autonomy.merge_method.as_str(),
        prepared.identity.main_checkout.display(),
        flight_rules::FLIGHT_RULES_FILE,
    );
    for rule in &prepared.flight_rules.rules {
        text.push_str(&format!(
            "    [{}] {}: {} ({}, {})\n",
            class_label(rule.class),
            rule.id,
            rule.text,
            rule.origin.date,
            rule.origin.source
        ));
    }
    text.push_str(
        "Consent binds the autonomy key, the knownReds of the integration branches, the flight rules and this binary.\nLowering the level revokes it at once; raising it, or changing any of those, needs a new consent.\n",
    );
    text
}

fn consent_command(cwd: &Path, ask: &mut dyn Ask, env: &Env) -> Output {
    if prompt::ensure_interactive(env.stdin_tty, env.stdout_tty).is_err() {
        return fail(
            "navori autonomy consent needs an interactive terminal (stdin and stdout must be a TTY): run it yourself in the main checkout\n"
                .to_owned(),
        );
    }
    let (Some(home), Some(exe)) = (&env.home, &env.exe) else {
        return fail(
            "navori: HOME is not an absolute path or the binary cannot be found\n".to_owned(),
        );
    };
    let prepared = match consent::prepare(cwd) {
        Ok(prepared) => prepared,
        Err(error) => return fail(refusal(&error)),
    };
    match consent::remote_default_branch(cwd) {
        Err(DefaultBranchError::Offline) => {
            return fail(
                "Offline: the default branch of the remote cannot be read (gh), so the consent is refused\n"
                    .to_owned(),
            );
        }
        Ok(default) if prepared.integration_is_default(&default) => {
            return fail(format!(
                "autonomy.integrationBranches contains {default}, the default branch of the remote: it is not allowed\n"
            ));
        }
        Ok(_) => {}
    }
    let mut out = Output {
        stdout: summary(&prepared),
        ..Output::default()
    };
    prompt::flush(&mut out);
    let question = format!(
        "Consent to autonomy level {}?",
        prepared.autonomy.mode.as_str()
    );
    match prompt::decide(ask, &question) {
        Decision::Go => {}
        Decision::Stop => {
            out.stdout = "Aborted: nothing was written.\n".to_owned();
            return out;
        }
        Decision::NoTerminal => {
            return fail(prompt::not_interactive_message("consent"));
        }
        Decision::Failed(error) => return fail(prompt::failed_message(&error)),
    }
    match prepared.commit(home, exe, &autonomy::now_rfc3339()) {
        Ok(path) => {
            out.stdout = format!("Consent stored in {}\n", path.display());
            out
        }
        Err(error) => fail(format!("navori: cannot store the consent: {error}\n")),
    }
}

fn refusal(error: &PrepareError) -> String {
    format!("navori autonomy consent: {error}\n")
}

fn describe(component: Component) -> &'static str {
    match component {
        Component::Level => "the level in navori.config.json is lower than the consented one",
        Component::Remote => "the origin remote is not the consented one",
        Component::CommonDir => "the git common directory is not the consented one",
        Component::Checkout => "the main checkout moved: the director role needs a new consent",
        Component::Autonomy => "the autonomy key changed",
        Component::KnownReds => "the knownReds of an integration branch changed",
        Component::FlightRules => "the flight rules changed",
        Component::Binary => "the navori binary changed",
        Component::File => "the consent file is unreadable",
    }
}

fn status(cwd: &Path, env: &Env) -> Output {
    let config = match autonomy::read(cwd) {
        Ok(config) => config,
        Err(error) => return fail(format!("navori autonomy status: {error}\n")),
    };
    let declared = config.as_ref().map_or(Mode::Off, |a| a.mode);
    let (Some(home), Some(exe)) = (&env.home, &env.exe) else {
        return Output {
            stdout: "autonomy: off (HOME is not an absolute path: nothing is granted)\n".to_owned(),
            ..Output::default()
        };
    };
    let done = consent::reconcile(cwd, home, exe);
    let mut stdout = format!(
        "autonomy: declared {}, effective {}\n",
        if config.is_some() {
            declared.as_str()
        } else {
            "none (no autonomy key)"
        },
        done.effective.level.as_str()
    );
    let mut out = Output::default();
    match done.effective.state {
        State::Valid => stdout.push_str("consent: valid\n"),
        State::Missing => stdout.push_str("consent: missing\n"),
        State::Stale(component) => {
            stdout.push_str(&format!(
                "consent: stale ({}): {}\n",
                component.as_str(),
                describe(component)
            ));
            match done.deletion_error {
                None => {
                    stdout.push_str("the stale consent was deleted; consent again to grant it\n")
                }
                Some(error) => {
                    out.stderr = format!(
                        "navori autonomy status: {error}; the consent stays stale and grants nothing\n"
                    );
                    out.code = 1;
                }
            }
        }
    }
    out.stdout = stdout;
    out
}
