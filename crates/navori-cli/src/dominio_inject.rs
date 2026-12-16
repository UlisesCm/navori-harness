//! `navori dominio inject`, native (spec 0059 D34, R56): the Dominio index of the workspace(s)
//! the working directory belongs to, or nothing. Like the TS it never fails: a broken store prints
//! nothing and exits 0. A help request prints the usage; every other flag or positional is ignored
//! like citty does. A branch the port does not model stops unmodeled BEFORE anything is moved or
//! printed: the legacy workspace layout is planned first and migrated only after the whole answer
//! is known.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use navori_core::workspace::dominio::inject_text;
use navori_core::workspace::registry::{self, Stop};

/// Runs `dominio inject`; a case the port does not model is an unmodeled stop.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::outcome_or(run_args(call.args), crate::cause::CauseId::DominioInject)
}

/// The argv-level implementation of [`run`]; `None` is an unmodeled stop.
fn run_args(args: &[OsString]) -> Option<ExitCode> {
    // citty prints the usage when `--help` or `-h` appears anywhere; `dominio inject` declares no
    // flag, so everything else (long and short flags, `--no-*`, `--`, positionals) is ignored.
    // After `--` they are positionals.
    if args
        .iter()
        .skip(2)
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h")
    {
        return Some(
            crate::native_io::Output::usage(
                &crate::dominio::INJECT,
                crate::dominio::DOMINIO_PARENT,
                None,
            )
            .emit(),
        );
    }
    let cwd = std::env::current_dir()
        .ok()?
        .into_os_string()
        .into_string()
        .ok()?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    // Plan first, reading a legacy `<name>.json` in place: every stop is decided before the first
    // file moves, so a stop leaves the tree untouched.
    let planned = registry::planning_legacy(|| inject_text(&env, &cwd));
    let text = match planned {
        Ok(text) => Some(text),
        Err(Stop::Throw) => None,
        Err(Stop::Delegate(_)) => return None,
    };
    // `listWorkspaces()` moves a legacy `<name>.json` into its directory before it lists; a failing
    // move makes the TS throw, which the command swallows (nothing printed).
    let moved = match registry::store_fs(&env)
        .and_then(|mut fs| registry::migrate_legacy_all(&mut fs, &env))
    {
        Ok(()) => true,
        Err(Stop::Throw) => false,
        Err(Stop::Delegate(_)) => return None,
    };
    if let (true, Some(text)) = (moved, text) {
        // A closed stdout is the TS's unhandled EPIPE too; nothing else is printed.
        let _ = std::io::stdout().lock().write_all(text.as_bytes());
    }
    Some(ExitCode::SUCCESS)
}
