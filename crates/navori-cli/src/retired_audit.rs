//! `navori audit`, retired: answered here with any argv, before the manifest.
//!
//! Hooks and `CLAUDE.md` text rendered by older versions still call `navori audit ...` (guarded:
//! `|| return 1`, `|| :`, `if ... 2>&1`, a Pi `code === 0` check). A command that is no longer in
//! the manifest would be delegated to the frozen TS, which still records; so the command is
//! caught before the manifest, like `hook` and `self-link`. It reads no stdin, delegates to
//! nothing and writes nothing: exit 1, empty stdout and one stderr line. A non-zero exit makes
//! every old caller go quiet instead of announcing an audit mode that is not running, and the
//! line says "retired" so a model that runs the command does not retry it.

use std::ffi::OsString;
use std::process::ExitCode;

/// The one stderr line.
pub const MESSAGE: &str =
    "navori: audit was retired; `navori audit` records nothing and does nothing. Do not retry it.";

/// Whether `args` select the retired `audit` command: it is the first token that is not a flag, so
/// `navori --yes audit` is caught too (the TS CLI would run it). Any argv follows it.
#[must_use]
pub fn selects(args: &[OsString]) -> bool {
    crate::argv::first_command(args).is_some_and(|command| command == "audit")
}

/// Prints [`MESSAGE`] and exits 1.
#[must_use]
pub fn run() -> ExitCode {
    eprintln!("{MESSAGE}");
    ExitCode::FAILURE
}
