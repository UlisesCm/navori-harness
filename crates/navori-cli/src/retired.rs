//! Retired commands, answered here with any argv, before the manifest: `audit`, `ticket`,
//! `registry`, `workspace rename | set-default | show | delete` and `codex evaluation | profile |
//! integration`, plus the v1 subcommands of `master` (`mode`, `ux`, `advance`, `part`, `close`,
//! `delivery-*`, `template`).
//!
//! A command that is no longer in the manifest would be delegated to the frozen TS, which still
//! runs it; so each one is caught before the manifest, like `hook` and `self-link`. The rule is the
//! TS CLI's own (citty 0.2.2 `findSubCommandIndex`): the command is the first token that is not a
//! flag, and the subcommand is the first such token after it, because neither `navori` nor these
//! groups declare flags that take a value. So `--yes workspace rename`, `workspace --yes rename`
//! and `--foo=x ticket` are caught, and `--help` is no way around it.
//!
//! The answer reads no stdin, delegates to nothing and writes nothing: exit 1, empty stdout and
//! one stderr line that says "retired" (so a model that runs the command does not retry it) and,
//! where there is one, names what replaces it. A command not listed here is delegated to the TS as
//! usual: this table is the only place a retirement is declared.
//!
//! `audit` is called by hooks and `CLAUDE.md` text rendered by older versions (guarded:
//! `|| return 1`, `|| :`, `if ... 2>&1`, a Pi `code === 0` check); a non-zero exit makes every old
//! caller go quiet instead of announcing an audit mode that is not running.

use std::ffi::{OsStr, OsString};
use std::process::ExitCode;

/// The `navori audit` line.
pub const MESSAGE: &str =
    "navori: audit was retired; `navori audit` records nothing and does nothing. Do not retry it.";

/// The `navori ticket` line: any subcommand.
const TICKET: &str = "navori: ticket was retired. Tickets are plain files: read and write the .md files under ~/.navori/workspaces/<name>/tickets/. Do not retry it.";

/// The `navori registry` line for a subcommand with no replacement of its own.
const REGISTRY: &str = "navori: registry was retired. `navori refresh` registers a repo (and re-renders it), `navori render --all` previews and renders every registered repo, and ~/.navori/registry.json is plain JSON. Do not retry it.";

/// `registry ls | prune`: both are `render --all`.
const REGISTRY_LS: &str = "navori: registry ls was retired; `navori render --all` previews every registered repo (it reports the missing ones), `navori render --all --prune` drops them. Do not retry it.";

/// `registry add | scan`.
const REGISTRY_ADD: &str = "navori: registry add and registry scan were retired; run `navori refresh` in each repo: it registers the repo and also re-detects and re-renders it. Do not retry it.";

/// `registry remove`.
const REGISTRY_REMOVE: &str = "navori: registry remove was retired; delete the entry from ~/.navori/registry.json by hand (a repo whose folder is gone is dropped by `navori render --all --prune`). Do not retry it.";

/// `workspace show | set-default`.
const WORKSPACE_DEFAULTS: &str = "navori: workspace show and workspace set-default were retired; read or edit `defaults` in ~/.navori/workspaces/<name>/workspace.json. Do not retry it.";

/// `workspace rename`.
const WORKSPACE_RENAME: &str = "navori: workspace rename was retired; rename the folder under ~/.navori/workspaces/ and the `name` inside its workspace.json, then run `navori configure workspace <new-name>` in each repo that used it. Do not retry it.";

/// `workspace delete`.
const WORKSPACE_DELETE: &str = "navori: workspace delete was retired; move the folder ~/.navori/workspaces/<name>/ out of ~/.navori/workspaces/ (nothing else refers to it). Do not retry it.";

/// `codex evaluation`: any subcommand.
const CODEX_EVALUATION: &str = "navori: codex evaluation was retired; nothing replaces it (it captured live-evaluation evidence for a host boundary that no longer exists). Do not retry it.";

/// `codex profile`: any subcommand.
const CODEX_PROFILE: &str = "navori: codex profile was retired; nothing replaces it. Codex model profiles come from `models.codexProfiles` and are written by `navori render --apply`. Do not retry it.";

/// `codex integration`: any subcommand.
const CODEX_INTEGRATION: &str = "navori: codex integration was retired; the native PR-publication boundary no longer exists, and `harness.codexIntegration` has no effect. `navori codex approval request|relay` still prepares a pending PR request. Do not retry it.";

/// The v1 `master` subcommands: the stage flow they drove is gone, `migrate` rescues what is open.
const MASTER_V1: &str = "navori: este subcomando de master se retiró con la v1 del plan maestro; corre `navori master migrate` para pasar la etapa abierta al plan v2 (PLAN.md).";

/// `master template`.
const MASTER_TEMPLATE: &str = "navori: master template se retiró; las plantillas v1 ya no existen, `navori master init <slug>` crea el plan v2 (PLAN.md).";

/// The v1 subcommands of `master` that answer [`MASTER_V1`] (`template` answers its own line).
const MASTER_V1_SUBS: &[&str] = &[
    "mode",
    "ux",
    "advance",
    "part",
    "close",
    "delivery-slice",
    "delivery-baseline",
    "delivery-queue",
    "delivery-revoke",
    "delivery-criterion",
    "delivery-review",
    "delivery-present",
    "delivery-decision",
    "delivery-publication",
    "delivery-check",
];

/// The line that answers `args`, if they select a retired command.
#[must_use]
pub fn message(args: &[OsString]) -> Option<&'static str> {
    let (command, rest) = crate::argv::split_command(args)?;
    let sub = || crate::argv::split_command(rest).map(|(sub, _)| sub);
    match command.to_str()? {
        "audit" => Some(MESSAGE),
        "ticket" => Some(TICKET),
        "registry" => match sub().and_then(OsStr::to_str) {
            Some("add" | "scan") => Some(REGISTRY_ADD),
            Some("ls" | "prune") => Some(REGISTRY_LS),
            Some("remove") => Some(REGISTRY_REMOVE),
            _ => Some(REGISTRY),
        },
        "workspace" => match sub().and_then(OsStr::to_str) {
            Some("show" | "set-default") => Some(WORKSPACE_DEFAULTS),
            Some("rename") => Some(WORKSPACE_RENAME),
            Some("delete") => Some(WORKSPACE_DELETE),
            _ => None,
        },
        "master" => match sub().and_then(OsStr::to_str) {
            Some("template") => Some(MASTER_TEMPLATE),
            Some(name) if MASTER_V1_SUBS.contains(&name) => Some(MASTER_V1),
            _ => None,
        },
        "codex" => match sub().and_then(OsStr::to_str) {
            Some("evaluation") => Some(CODEX_EVALUATION),
            Some("profile") => Some(CODEX_PROFILE),
            Some("integration") => Some(CODEX_INTEGRATION),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `args` select a retired command (any argv follows it).
#[must_use]
pub fn selects(args: &[OsString]) -> bool {
    message(args).is_some()
}

/// Prints the line that answers `args` and exits 1.
#[must_use]
pub fn run(args: &[OsString]) -> ExitCode {
    eprintln!("{}", message(args).unwrap_or(MESSAGE));
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    fn said(parts: &[&str]) -> Option<&'static str> {
        message(&argv(parts))
    }

    #[test]
    fn the_command_is_the_first_token_that_is_not_a_flag() {
        for parts in [
            ["ticket"].as_slice(),
            &["--yes", "ticket"],
            &["-y", "ticket", "--help"],
            &["--foo=x", "ticket", "ls"],
            &["ticket", "--help"],
        ] {
            assert_eq!(said(parts), Some(TICKET), "{parts:?}");
        }
        assert_eq!(said(&["--", "ticket"]), None);
        assert_eq!(said(&["render", "ticket"]), None);
        assert_eq!(said(&[]), None);
    }

    #[test]
    fn a_workspace_subcommand_is_found_past_flags_at_both_levels() {
        for parts in [
            ["workspace", "rename", "a", "b"].as_slice(),
            &["--yes", "workspace", "rename", "a", "b"],
            &["workspace", "--yes", "rename"],
            &["--yes", "workspace", "--yes", "rename", "--help"],
        ] {
            assert_eq!(said(parts), Some(WORKSPACE_RENAME), "{parts:?}");
        }
        assert_eq!(said(&["workspace", "show", "x"]), Some(WORKSPACE_DEFAULTS));
        assert_eq!(
            said(&["workspace", "set-default", "x"]),
            Some(WORKSPACE_DEFAULTS)
        );
        assert_eq!(said(&["workspace", "delete", "x"]), Some(WORKSPACE_DELETE));
        // The ported leaves, the bare group and `--` are not retired.
        for parts in [
            ["workspace"].as_slice(),
            &["workspace", "ls"],
            &["workspace", "--help"],
            &["workspace", "--", "rename"],
            &["workspace", "link", "rename"],
        ] {
            assert_eq!(said(parts), None, "{parts:?}");
        }
    }

    #[test]
    fn every_registry_argv_is_retired_and_names_its_replacement() {
        assert_eq!(said(&["registry", "add", "/x"]), Some(REGISTRY_ADD));
        assert_eq!(said(&["registry", "scan"]), Some(REGISTRY_ADD));
        assert_eq!(said(&["registry", "ls"]), Some(REGISTRY_LS));
        assert_eq!(said(&["registry", "prune"]), Some(REGISTRY_LS));
        assert_eq!(said(&["registry", "remove", "x"]), Some(REGISTRY_REMOVE));
        assert_eq!(said(&["registry"]), Some(REGISTRY));
        assert_eq!(said(&["registry", "--help"]), Some(REGISTRY));
        assert_eq!(said(&["registry", "nope"]), Some(REGISTRY));
    }

    #[test]
    fn the_three_retired_codex_subcommands_are_found_past_flags() {
        for (parts, line) in [
            (["codex", "evaluation"].as_slice(), CODEX_EVALUATION),
            (
                &["--yes", "codex", "evaluation", "--help"],
                CODEX_EVALUATION,
            ),
            (&["codex", "--cwd=x", "profile", "hook"], CODEX_PROFILE),
            (&["-y", "codex", "-y", "integration"], CODEX_INTEGRATION),
        ] {
            assert_eq!(said(parts), Some(line), "{parts:?}");
        }
        // The kept leaves, the bare group and `--` are answered by the codex group, not retired.
        for parts in [
            ["codex"].as_slice(),
            &["codex", "trust", "--yes"],
            &["codex", "approval", "request"],
            &["codex", "--help"],
            &["codex", "--", "profile"],
            &["codex", "nope"],
        ] {
            assert_eq!(said(parts), None, "{parts:?}");
        }
    }

    #[test]
    fn the_v1_master_subcommands_are_found_past_flags_at_both_levels() {
        for name in MASTER_V1_SUBS {
            for parts in [
                vec!["master", name],
                vec!["--yes", "master", name, "--help"],
                vec!["master", "--x", name, "S1"],
            ] {
                assert_eq!(said(&parts), Some(MASTER_V1), "{parts:?}");
            }
        }
        assert_eq!(
            said(&["--yes", "master", "template"]),
            Some(MASTER_TEMPLATE)
        );
        // The native leaves, the bare group, unknown names and `--` are answered by the group.
        for parts in [
            ["master"].as_slice(),
            &["master", "status"],
            &["master", "init", "close"],
            &["master", "--help"],
            &["master", "nope"],
            &["master", "--", "close"],
            &["status", "close"],
        ] {
            assert_eq!(said(parts), None, "{parts:?}");
        }
    }

    #[test]
    fn the_master_lines_are_one_line_naming_the_replacement() {
        for text in [MASTER_V1, MASTER_TEMPLATE] {
            assert!(!text.contains('\n') && text.contains("retir"), "{text}");
            assert!(text.contains("navori master "), "{text}");
        }
    }

    #[test]
    fn audit_is_caught_with_any_argv() {
        assert_eq!(said(&["audit"]), Some(MESSAGE));
        assert_eq!(said(&["--yes", "audit", "--start"]), Some(MESSAGE));
    }

    #[test]
    fn every_line_is_one_line_that_says_retired() {
        for text in [
            MESSAGE,
            TICKET,
            REGISTRY,
            REGISTRY_LS,
            REGISTRY_ADD,
            REGISTRY_REMOVE,
            WORKSPACE_DEFAULTS,
            WORKSPACE_RENAME,
            WORKSPACE_DELETE,
            CODEX_EVALUATION,
            CODEX_PROFILE,
            CODEX_INTEGRATION,
        ] {
            assert!(!text.contains('\n') && text.contains("retired"), "{text}");
        }
    }
}
