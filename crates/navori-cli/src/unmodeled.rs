//! The one exit of a case this version does not implement (legacy-cut, design A1/A2).
//!
//! `navori-rust` never hands a case to another CLI. A command that cannot answer stops with
//! [`exit`]: stderr names the command, the cause id ([`CauseId`]), the way out and where to report
//! it, and the process exits
//! - [`EXIT_UNMODELED`] (69) when nothing was written (`navori_core::fs_write::wrote()` is false:
//!   every filesystem mutation goes through that module, so this is checked, not asserted), or
//! - [`EXIT_UNMODELED_WROTE`] (72) when the run may have written files before it stopped.
//!
//! A hook never leaves the process as 69/72: [`deny`] exits 2 with the cause on stderr.
//!
//! In debug builds an unmodeled stop after a write panics, so the test suite and the oracle (debug
//! binary) surface every command that stops after its first mutation.

use std::process::ExitCode;

use crate::cause::{CauseId, EXIT_UNMODELED};

/// Exit code of an unmodeled stop after the run may have written.
pub const EXIT_UNMODELED_WROTE: u8 = 72;

/// Exit code of a hook that could not decide (the deny of the hook contract).
pub const EXIT_DENY: u8 = 2;

/// Where to report an unmodeled case.
pub const ISSUES_URL: &str = "https://github.com/UlisesCm/navori-harness/issues";

/// What to do about any unmodeled case: there is no per-cause fix, so the id is what a report and
/// a decision to model the case key on.
const WAY_OUT: &str = "Retry with a simpler invocation of this command, or pin navori@0.13.1 (the last release with the TypeScript CLI)";

/// The exit code of an unmodeled stop.
#[must_use]
pub const fn code(wrote: bool) -> u8 {
    if wrote {
        EXIT_UNMODELED_WROTE
    } else {
        EXIT_UNMODELED
    }
}

/// The stderr text of an unmodeled stop, `navori:`-prefixed and ending in a newline.
#[must_use]
pub fn message(command: &str, id: CauseId, wrote: bool) -> String {
    let state = if wrote {
        "This run may have written files before stopping; run `navori status` and `navori backup restore` if needed."
    } else {
        "Nothing was written."
    };
    let what = id
        .detail()
        .map_or_else(String::new, |detail| format!("{detail}; "));
    format!(
        "navori: {command}: {what}this case is not supported by navori {} ({}). {state} {WAY_OUT}. Report it: {ISSUES_URL} with the command and `navori --version`.\n",
        navori_core::VERSION,
        id.as_str()
    )
}

/// Prints the unmodeled stop for `command` and returns its exit code (69, or 72 after a write).
///
/// # Panics
/// In debug builds, when something was written before the stop (outside unit tests, where the
/// flag is shared by threads): that command must model the case or stop before its first write.
#[must_use]
pub fn exit(command: &str, id: CauseId) -> ExitCode {
    let wrote = navori_core::fs_write::wrote();
    eprint!("{}", message(command, id, wrote));
    assert!(
        !(wrote && cfg!(debug_assertions) && !cfg!(test)),
        "navori: {command}: unmodeled stop ({}) after a filesystem write",
        id.as_str()
    );
    ExitCode::from(code(wrote))
}

/// An unmodeled stop in a run whose earlier steps already had effects outside `fs_write` (the
/// install of `update`): always [`EXIT_UNMODELED_WROTE`], and no debug panic, since those effects
/// are known and intended.
#[must_use]
pub fn exit_after_effects(command: &str, id: CauseId) -> ExitCode {
    eprint!("{}", message(command, id, true));
    ExitCode::from(EXIT_UNMODELED_WROTE)
}

/// The stderr text of a hook that denies because it could not decide.
#[must_use]
pub fn deny_message(command: &str, id: CauseId) -> String {
    format!(
        "navori: {command}: blocked, this version cannot decide this call ({}). Report it: {ISSUES_URL} with the command and `navori --version`.\n",
        id.as_str()
    )
}

/// A hook that could not decide: the cause on stderr and exit 2 (deny), never 69/72.
#[must_use]
pub fn deny(command: &str, id: CauseId) -> ExitCode {
    eprint!("{}", deny_message(command, id));
    ExitCode::from(EXIT_DENY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmodeled_exit_codes() {
        assert_eq!(code(false), 69);
        assert_eq!(code(true), 72);
    }

    #[test]
    fn the_message_names_command_cause_way_out_and_report_link() {
        let clean = message("plan update", CauseId::PlanUpdate, false);
        assert!(clean.starts_with("navori: plan update: "), "{clean}");
        assert!(
            clean.contains("(plan-update). Nothing was written."),
            "{clean}"
        );
        assert!(clean.contains("pin navori@0.13.1"), "{clean}");
        assert!(
            clean.contains(&format!("Report it: {ISSUES_URL}")),
            "{clean}"
        );
        assert!(clean.ends_with('\n'));
        let dirty = message("plan update", CauseId::PlanUpdate, true);
        assert!(dirty.contains("may have written files"), "{dirty}");
        assert!(!dirty.contains("Nothing was written"), "{dirty}");
    }

    // Divergence: codex-plugin-hooks-unmodeled
    #[test]
    fn a_product_decision_stop_says_what_is_not_supported() {
        let hooks = message("render", CauseId::RenderCodexPluginHooks, false);
        assert!(
            hooks.starts_with(
                "navori: render: codex: plugin hooks are not supported yet; this case is not supported"
            ),
            "{hooks}"
        );
        assert!(
            hooks.contains("(render-codex-plugin-hooks). Nothing was written."),
            "{hooks}"
        );
        let script = message("sync", CauseId::RenderCodexPluginScript, false);
        assert!(
            script.contains("codex: a plugin script that navori does not own is not supported yet"),
            "{script}"
        );
    }

    // Divergence: codex-home-config-unmodeled
    #[test]
    fn an_invalid_codex_home_config_says_what_is_not_supported() {
        for (command, id) in [
            ("doctor", CauseId::DoctorCodexHomeConfig),
            ("status", CauseId::StatusCodexHomeConfig),
        ] {
            let text = message(command, id, false);
            assert!(
                text.contains("codex: an invalid ~/.codex/config.toml is not supported yet"),
                "{text}"
            );
            assert!(text.contains("Nothing was written."), "{text}");
        }
    }

    #[test]
    fn a_stop_after_effects_outside_fs_write_is_exit_72() {
        // `update` installs through a child process before it re-enters refresh: the flag is down
        // but the run did write, so that stop is 72 whatever the flag says.
        assert_eq!(code(true), 72);
        let text = message("update", CauseId::UpdateRefresh, true);
        assert!(
            text.contains("(update-refresh). This run may have written files"),
            "{text}"
        );
    }

    #[test]
    fn a_hook_denial_is_exit_2_with_the_cause() {
        let text = deny_message("plan gate", CauseId::PlanGateStdin);
        assert!(text.contains("(plan-gate-stdin)"), "{text}");
        assert_eq!(EXIT_DENY, 2);
    }
}
