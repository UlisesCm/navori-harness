//! Port of `lib/diagnose/master-plan.ts` (`scanMasterPlan`): advisory diagnostics for a v1
//! master-plan registry, built on the native reader of `masterplan::v1`. They never change
//! doctor's health verdict.
//!
//! Declared differences from the pin:
//! - the `detail` of `invalid-index` and `invalid-state` is the native reader's own message, not
//!   a zod one (`<stage dir>: ` prefix kept); the native reader is tolerant, so what only the zod
//!   schemas reject (fields the migration never reads, `state.json` that is JSON but not the
//!   schema, a registry folder without entry) raises no diagnostic;
//! - `checkDeliveryPreparation` has no native equivalent: an active `deliveries` stage that has a
//!   `parts.json` is [`Scan::DeliveriesPartsUnmodeled`], never a guessed diagnostic.

use std::path::Path;

use crate::masterplan::v1::{self, Index, Stage};
use crate::posix;

/// A `repair` of a [`Diagnostic::MissingRawGitignore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitignoreRepair {
    /// The active stage: `navori master init` restores it.
    Init,
    /// A closed stage is read-only: restore the file from git.
    Checkout,
}

/// A `repair` of a [`Diagnostic::FlagRegistryDesync`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesyncRepair {
    /// The flag is on and no stage is active.
    Close,
    /// The flag is off and a stage is active.
    Init,
}

/// One `MasterPlanDiagnostic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Diagnostic {
    /// `invalid-index`.
    InvalidIndex {
        /// The reader's message.
        detail: String,
    },
    /// `missing-raw-gitignore`.
    MissingRawGitignore {
        /// `context/raw/.gitignore` of the stage, relative to the repo.
        path: String,
        /// How to restore it.
        repair: GitignoreRepair,
    },
    /// `flag-registry-desync`.
    FlagRegistryDesync {
        /// How to realign the flag and the registry.
        repair: DesyncRepair,
    },
    /// `invalid-state`.
    InvalidState {
        /// `<stage dir>: <why>`.
        detail: String,
    },
    /// `deliveries-pending`.
    DeliveriesPending {
        /// `<stage dir>: <what is pending>`.
        detail: String,
    },
}

/// The result of [`scan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scan {
    /// The diagnostics, in the order of the TS.
    Report(Vec<Diagnostic>),
    /// The active stage is a `deliveries` one with a `parts.json`, whose checks are not ported.
    DeliveriesPartsUnmodeled,
}

/// The `state.json` and `parts.json` diagnostics of the active stage, or `None` when its
/// `parts.json` needs the delivery checks that are not ported.
fn active_stage_issues(stage_path: &Path, active: &Stage) -> Option<Vec<Diagnostic>> {
    let mut issues = Vec::new();
    let state_path = stage_path.join("state.json");
    if !state_path.exists() {
        issues.push(Diagnostic::InvalidState {
            detail: format!(
                "{}: state.json missing; run master init to resume",
                active.dir
            ),
        });
    } else {
        let parsed = std::fs::read(&state_path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<serde_json::Value>(&bytes)
                    .map_err(|e| format!("JSON inválido: {e}"))
            });
        if let Err(why) = parsed {
            issues.push(Diagnostic::InvalidState {
                detail: format!("{}: {why}", active.dir),
            });
        }
    }
    if active.deliveries {
        if stage_path.join("parts.json").exists() {
            return None;
        }
        issues.push(Diagnostic::DeliveriesPending {
            detail: format!(
                "{}: parts.json missing; write it, then run navori master delivery-check",
                active.dir
            ),
        });
    }
    Some(issues)
}

fn registry_issues(cwd: &Path, master: &Path, index: &Index, enabled: bool) -> Scan {
    let mut issues = Vec::new();
    let active = index.active();
    if let Some(active) = active {
        match active_stage_issues(&master.join(&active.dir), active) {
            Some(found) => issues = found,
            None => return Scan::DeliveriesPartsUnmodeled,
        }
    }
    let root = cwd.to_string_lossy();
    for stage in &index.stages {
        let path = master
            .join(&stage.dir)
            .join("context")
            .join("raw")
            .join(".gitignore");
        if !path.exists() {
            issues.push(Diagnostic::MissingRawGitignore {
                path: posix::relative(&root, &path.to_string_lossy()),
                repair: if stage.state == "activa" {
                    GitignoreRepair::Init
                } else {
                    GitignoreRepair::Checkout
                },
            });
        }
    }
    if enabled && active.is_none() {
        issues.push(Diagnostic::FlagRegistryDesync {
            repair: DesyncRepair::Close,
        });
    }
    if !enabled && active.is_some() {
        issues.push(Diagnostic::FlagRegistryDesync {
            repair: DesyncRepair::Init,
        });
    }
    Scan::Report(issues)
}

/// `scanMasterPlan(cwd, config)`: `specs_dir` is `sdd.specsDir` (default `specs`) and `enabled` is
/// `harness.masterPlan` (default false). It does not gate on the flag: closed stages keep raw
/// context after `close` turns it off.
#[must_use]
pub fn scan(cwd: &Path, specs_dir: &str, enabled: bool) -> Scan {
    match v1::read_index(cwd, specs_dir) {
        Ok(None) => Scan::Report(Vec::new()),
        Err(error) => Scan::Report(vec![Diagnostic::InvalidIndex {
            detail: error.to_string(),
        }]),
        Ok(Some(index)) => registry_issues(cwd, &v1::master_dir(cwd, specs_dir), &index, enabled),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn repo() -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("navori-scan-{}-{n}", std::process::id()));
        fs::create_dir_all(root.join("specs/_master")).expect("temp repo");
        root
    }

    fn index(root: &Path, stages: &str) {
        let body = format!(r#"{{"version":1,"stages":[{stages}]}}"#);
        fs::write(root.join("specs/_master/index.json"), body).expect("index");
    }

    const ACTIVE: &str = r#"{"number":1,"slug":"uno","dir":"01-uno","state":"activa"}"#;
    const CLOSED: &str = r#"{"number":1,"slug":"uno","dir":"01-uno","state":"cerrada"}"#;
    const DELIVERIES: &str =
        r#"{"number":1,"slug":"uno","dir":"01-uno","state":"activa","workflow":"deliveries"}"#;

    fn stage(root: &Path, with_state: bool, with_gitignore: bool) {
        let dir = root.join("specs/_master/01-uno");
        fs::create_dir_all(dir.join("context/raw")).expect("stage");
        if with_state {
            fs::write(dir.join("state.json"), "{}").expect("state");
        }
        if with_gitignore {
            fs::write(dir.join("context/raw/.gitignore"), "*\n").expect("gitignore");
        }
    }

    fn report(root: &Path, enabled: bool) -> Vec<Diagnostic> {
        match scan(root, "specs", enabled) {
            Scan::Report(issues) => issues,
            Scan::DeliveriesPartsUnmodeled => panic!("a report was expected"),
        }
    }

    #[test]
    fn no_registry_is_an_empty_list() {
        let root = repo();
        fs::remove_dir_all(root.join("specs")).expect("no specs");
        assert!(report(&root, false).is_empty());
        assert!(report(&root, true).is_empty());
    }

    #[test]
    fn an_unreadable_index_is_one_invalid_index() {
        let root = repo();
        fs::write(root.join("specs/_master/index.json"), "{ not json").expect("index");
        let issues = report(&root, true);
        assert_eq!(issues.len(), 1);
        assert!(
            matches!(&issues[0], Diagnostic::InvalidIndex { detail } if detail.contains("index.json"))
        );
    }

    #[test]
    fn an_active_stage_without_state_json_is_invalid_state() {
        let root = repo();
        index(&root, ACTIVE);
        stage(&root, false, true);
        assert_eq!(
            report(&root, true),
            vec![Diagnostic::InvalidState {
                detail: "01-uno: state.json missing; run master init to resume".to_owned()
            }]
        );
    }

    #[test]
    fn a_state_json_that_is_not_json_is_invalid_state_with_the_stage_prefix() {
        let root = repo();
        index(&root, ACTIVE);
        stage(&root, true, true);
        fs::write(root.join("specs/_master/01-uno/state.json"), "{").expect("state");
        let issues = report(&root, true);
        assert!(
            matches!(&issues[..], [Diagnostic::InvalidState { detail }] if detail.starts_with("01-uno: "))
        );
    }

    #[test]
    fn a_missing_raw_gitignore_names_the_path_and_the_repair_by_stage_state() {
        let root = repo();
        index(&root, ACTIVE);
        stage(&root, true, false);
        let path = "specs/_master/01-uno/context/raw/.gitignore".to_owned();
        assert_eq!(
            report(&root, true),
            vec![Diagnostic::MissingRawGitignore {
                path: path.clone(),
                repair: GitignoreRepair::Init
            }]
        );
        index(&root, CLOSED);
        assert_eq!(
            report(&root, false),
            vec![Diagnostic::MissingRawGitignore {
                path,
                repair: GitignoreRepair::Checkout
            }]
        );
    }

    #[test]
    fn the_flag_and_the_registry_that_disagree_name_the_repair() {
        let root = repo();
        index(&root, CLOSED);
        stage(&root, true, true);
        assert_eq!(
            report(&root, true),
            vec![Diagnostic::FlagRegistryDesync {
                repair: DesyncRepair::Close
            }]
        );
        assert!(report(&root, false).is_empty());
        index(&root, ACTIVE);
        assert_eq!(
            report(&root, false),
            vec![Diagnostic::FlagRegistryDesync {
                repair: DesyncRepair::Init
            }]
        );
        assert!(report(&root, true).is_empty());
    }

    #[test]
    fn the_diagnostics_keep_the_order_of_the_ts() {
        let root = repo();
        index(&root, DELIVERIES);
        stage(&root, false, false);
        let kinds: Vec<&str> = report(&root, false)
            .iter()
            .map(|d| match d {
                Diagnostic::InvalidIndex { .. } => "invalid-index",
                Diagnostic::InvalidState { .. } => "invalid-state",
                Diagnostic::DeliveriesPending { .. } => "deliveries-pending",
                Diagnostic::MissingRawGitignore { .. } => "missing-raw-gitignore",
                Diagnostic::FlagRegistryDesync { .. } => "flag-registry-desync",
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "invalid-state",
                "deliveries-pending",
                "missing-raw-gitignore",
                "flag-registry-desync"
            ]
        );
    }

    #[test]
    fn a_deliveries_stage_without_parts_json_is_deliveries_pending() {
        let root = repo();
        index(&root, DELIVERIES);
        stage(&root, true, true);
        assert_eq!(
            report(&root, true),
            vec![Diagnostic::DeliveriesPending {
                detail:
                    "01-uno: parts.json missing; write it, then run navori master delivery-check"
                        .to_owned()
            }]
        );
    }

    #[test]
    fn a_deliveries_stage_with_parts_json_is_not_modeled() {
        let root = repo();
        index(&root, DELIVERIES);
        stage(&root, true, true);
        fs::write(root.join("specs/_master/01-uno/parts.json"), "{}").expect("parts");
        assert_eq!(scan(&root, "specs", true), Scan::DeliveriesPartsUnmodeled);
    }
}
