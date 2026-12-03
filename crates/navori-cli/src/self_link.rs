//! `navori self-link` once the bins are already this binary.
//!
//! The command exists for npm installs whose `postinstall` was blocked: the Node launcher of the
//! `navori` package answers it and swaps the three bins for the platform binary
//! (`packaging/npm/lib/self-link.js`). When the user runs it again, the bin is the binary and it
//! lands here: nothing is left to link, so this only says so. It writes nothing, never delegates to
//! the frozen TS, and, like `hook`, is answered before the manifest.

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::render::context::Lang;
use navori_core::tools::update_notice;

/// What the rerun prints, in the config's language (Spanish without one, as the other notes).
#[must_use]
pub fn message(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "navori self-link: ya es el binario nativo; no hay nada que enlazar",
        Lang::En => "navori self-link: this is already the native binary; nothing to link",
    }
}

/// Entry point of `navori self-link` (the arguments after the command name are ignored).
#[must_use]
pub fn run() -> ExitCode {
    let lang = std::env::current_dir().map_or(Lang::Es, |cwd| update_notice::language(&[], &cwd));
    println!("{}", message(lang));
    ExitCode::SUCCESS
}

/// Whether `args` select `self-link`.
#[must_use]
pub fn selects(args: &[OsString]) -> bool {
    args.first().is_some_and(|arg| arg == "self-link")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_link_is_selected_only_as_the_first_argument() {
        assert!(selects(&[OsString::from("self-link")]));
        assert!(selects(&[OsString::from("self-link"), OsString::from("x")]));
        assert!(!selects(&[]));
        assert!(!selects(&[
            OsString::from("doctor"),
            OsString::from("self-link")
        ]));
    }

    #[test]
    fn self_link_message_follows_the_language() {
        assert!(message(Lang::Es).contains("ya es el binario"));
        assert!(message(Lang::En).contains("already the native binary"));
    }
}
