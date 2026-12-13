//! `navori dominio inject`, native (spec 0059 D34, R56): the Dominio index of the workspace(s)
//! the working directory belongs to, or nothing. Like the TS it never fails: a broken store prints
//! nothing and exits 0. Any argv beyond `dominio inject`, and every branch the port does not model
//! (a legacy layout to migrate, a title order outside the modeled collation), goes to the TS
//! before any output.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use navori_core::workspace::dominio::inject_text;
use navori_core::workspace::registry::Stop;

/// Runs `dominio inject`, or `None` to hand it to the TS untouched.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::outcome_or(run_args(call.args), crate::cause::CauseId::DominioInject)
}

/// The argv-level implementation of [`run`].
fn run_args(args: &[OsString]) -> Option<ExitCode> {
    if args.len() == 3 && (args[2] == "--help" || args[2] == "-h") {
        return Some(
            crate::native_io::Output::usage(
                &crate::dominio::INJECT,
                crate::dominio::DOMINIO_PARENT,
                None,
            )
            .emit(),
        );
    }
    // `dominio inject` declares no flag: citty ignores long flags (and the value one takes) and
    // positionals; a help request, a `--no-*`, a short flag or `--` is read by the TS.
    if args[2..].iter().any(|a| {
        let a = a.to_str().unwrap_or("-");
        a == "--" || a == "--help" || a == "-h" || a.starts_with("--no-") || {
            a.starts_with('-') && !a.starts_with("--")
        }
    }) {
        return None;
    }
    let cwd = std::env::current_dir()
        .ok()?
        .into_os_string()
        .into_string()
        .ok()?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    // `listWorkspaces()` moves a legacy `<name>.json` into its directory before it lists.
    match navori_core::workspace::registry::migrate_legacy_all(
        &mut navori_core::fs::RealFs::default(),
        &env,
    ) {
        Ok(()) | Err(Stop::Throw) => {}
        Err(Stop::Delegate(_)) => return None,
    }
    match inject_text(&env, &cwd) {
        Ok(text) => {
            // A closed stdout is the TS's unhandled EPIPE too; nothing else is printed.
            let _ = std::io::stdout().lock().write_all(text.as_bytes());
        }
        Err(Stop::Throw) => {}
        Err(Stop::Delegate(_)) => return None,
    }
    Some(ExitCode::SUCCESS)
}
