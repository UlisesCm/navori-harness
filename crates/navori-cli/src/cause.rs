//! Why a native command stops where the TS used to answer instead (legacy-cut design, A4).
//!
//! Two outcomes, never the TS:
//! - [`Refusal`]: a protective, user-facing refusal. It is native behavior, ends with the exit code
//!   the domain defines (1, or 2 for usage), and says what to fix ([`Outcome::Refused`]).
//! - an unmodeled cause: "this version does not implement it", exit [`EXIT_UNMODELED`]
//!   ([`Outcome::Unmodeled`]).
//!
//! Both name their cause with a [`CauseId`], one enum for the whole CLI. The strings are a contract
//! (they reach scripts and issue reports): [`CauseId::ALL`] is snapshotted by a test, so a rename is
//! a visible change. Doctor's causes come first; later commands extend the enum, they do not get a
//! parallel one.
//!
//! [`Outcome::Refused`]: crate::Outcome::Refused
//! [`Outcome::Unmodeled`]: crate::Outcome::Unmodeled

use navori_core::js_json::JsValue;

/// Exit code of an unmodeled cause (same number as "no TS to delegate to").
pub const EXIT_UNMODELED: u8 = 69;

/// A stable reason id. `as_str` is kebab-case and never changes once released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CauseId {
    /// `navori.config.json` is not valid (JSON, retired key or schema). Refused.
    ConfigInvalid,
    /// `navori.config.json` exists but cannot be read. Refused.
    ConfigUnreadable,
    /// `navori.config.json` is not UTF-8: Node would decode it lossily. Unmodeled.
    ConfigEncoding,
    /// A relative `CODEX_HOME`: the codex trust state cannot be located. Refused.
    CodexHomeRelative,
    /// A config value of a shape the report does not model (engines, name, preset, progress dir).
    DoctorConfigShape,
    /// A config the doctor port does not model (`engines` is not an array of strings).
    DoctorConfigUnmodeled,
    /// A master plan registry under the specs directory (`masterPlan` entries).
    DoctorMasterRegistry,
    /// An enabled plugin the loader does not model (a plugin id or value it cannot load).
    DoctorPluginLoad,
    /// The health verdict stopped: a Codex scan that cannot be read, a plugin that declares hooks,
    /// a machine `config.toml` the two TOML parsers might read differently, unreadable settings.
    DoctorHealthVerdict,
    /// The managed-block scans (markers, drift, order, malformed markers).
    DoctorManagedScans,
    /// The per-repo scans of `doctor_local` (agents, retired assets, mcp, monorepo, presets).
    DoctorLocalScans,
    /// The per-machine and tool scans of `doctor_machine`.
    DoctorMachineScans,
    /// The repo asset scans of `doctor_assets` (gates, skills, ignore files, hygiene, budgets).
    DoctorAssetScans,
    /// The workspace scans (drift, links, dead repos, a workspace path that is a file).
    DoctorWorkspaceScans,
    /// The git-derived scans (distribution, hygiene) and the registry/backup locations.
    DoctorGitScans,
    /// The user-scope scans (global layer leftovers, foreign harness).
    DoctorUserScopeScans,
    /// `modelProfileProvenance` is not ported yet.
    DoctorModelProfileProvenance,
    /// `engineInventory` is not ported yet.
    DoctorEngineInventory,
    /// `engineEvidence` is not ported yet.
    DoctorEngineEvidence,
}

impl CauseId {
    /// Every id, in declaration order; the contract test snapshots it.
    pub const ALL: &'static [Self] = &[
        Self::ConfigInvalid,
        Self::ConfigUnreadable,
        Self::ConfigEncoding,
        Self::CodexHomeRelative,
        Self::DoctorConfigShape,
        Self::DoctorConfigUnmodeled,
        Self::DoctorMasterRegistry,
        Self::DoctorPluginLoad,
        Self::DoctorHealthVerdict,
        Self::DoctorManagedScans,
        Self::DoctorLocalScans,
        Self::DoctorMachineScans,
        Self::DoctorAssetScans,
        Self::DoctorWorkspaceScans,
        Self::DoctorGitScans,
        Self::DoctorUserScopeScans,
        Self::DoctorModelProfileProvenance,
        Self::DoctorEngineInventory,
        Self::DoctorEngineEvidence,
    ];

    /// The stable kebab-case id.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConfigInvalid => "config-invalid",
            Self::ConfigUnreadable => "config-unreadable",
            Self::ConfigEncoding => "config-encoding",
            Self::CodexHomeRelative => "codex-home-relative",
            Self::DoctorConfigShape => "doctor-config-shape",
            Self::DoctorConfigUnmodeled => "doctor-config-unmodeled",
            Self::DoctorMasterRegistry => "doctor-master-registry",
            Self::DoctorPluginLoad => "doctor-plugin-load",
            Self::DoctorHealthVerdict => "doctor-health-verdict",
            Self::DoctorManagedScans => "doctor-managed-scans",
            Self::DoctorLocalScans => "doctor-local-scans",
            Self::DoctorMachineScans => "doctor-machine-scans",
            Self::DoctorAssetScans => "doctor-asset-scans",
            Self::DoctorWorkspaceScans => "doctor-workspace-scans",
            Self::DoctorGitScans => "doctor-git-scans",
            Self::DoctorUserScopeScans => "doctor-user-scope-scans",
            Self::DoctorModelProfileProvenance => "doctor-model-profile-provenance",
            Self::DoctorEngineInventory => "doctor-engine-inventory",
            Self::DoctorEngineEvidence => "doctor-engine-evidence",
        }
    }
}

/// A protective refusal: what happened, what to do, and the exit code the domain defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable cause.
    pub id: CauseId,
    /// What is wrong.
    pub message: String,
    /// What to do about it.
    pub advice: String,
    /// The exit code (1, or 2 for a usage error).
    pub code: u8,
}

/// Where a native command stopped before its first byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// A refusal; native behavior.
    Refused(Refusal),
    /// This version does not implement the case.
    Unmodeled(CauseId),
}

impl Stop {
    /// The exit code.
    #[must_use]
    pub const fn code(&self) -> u8 {
        match self {
            Self::Refused(refusal) => refusal.code,
            Self::Unmodeled(_) => EXIT_UNMODELED,
        }
    }

    /// The cause.
    #[must_use]
    pub const fn id(&self) -> CauseId {
        match self {
            Self::Refused(refusal) => refusal.id,
            Self::Unmodeled(id) => *id,
        }
    }

    /// The human text for stderr, `navori:`-prefixed, ending in a newline.
    #[must_use]
    pub fn stderr(&self) -> String {
        match self {
            Self::Refused(refusal) => {
                let advice = if refusal.advice.is_empty() {
                    String::new()
                } else {
                    format!("{}\n", refusal.advice)
                };
                format!(
                    "navori: {} ({})\n{advice}",
                    refusal.message,
                    refusal.id.as_str()
                )
            }
            Self::Unmodeled(id) => format!(
                "navori: this version does not implement this case ({}); exit {EXIT_UNMODELED}\n",
                id.as_str()
            ),
        }
    }

    /// The machine-readable body of a `--json` command that stopped:
    /// `{"ok":false,"error":<id>,"message":...}`, plus `advice` for a refusal and `cause` for an
    /// unmodeled case (`error` is then `"unmodeled"`). Compact, as the TS prints its error bodies.
    #[must_use]
    pub fn json(&self) -> JsValue {
        let mut object = navori_core::js_json::JsObject::new();
        object.insert("ok", JsValue::Bool(false));
        match self {
            Self::Refused(refusal) => {
                object.insert("error", JsValue::string(refusal.id.as_str()));
                object.insert("message", JsValue::string(&refusal.message));
                if !refusal.advice.is_empty() {
                    object.insert("advice", JsValue::string(&refusal.advice));
                }
            }
            Self::Unmodeled(id) => {
                object.insert("error", JsValue::string("unmodeled"));
                object.insert("cause", JsValue::string(id.as_str()));
                object.insert(
                    "message",
                    JsValue::string("this version does not implement this case"),
                );
            }
        }
        JsValue::Object(object)
    }
}

/// `Option`/`Result` to [`Stop::Unmodeled`] with the cause of the scan that declined.
pub trait Cause<T> {
    /// The value, or the unmodeled stop for `id`.
    ///
    /// # Errors
    /// [`Stop::Unmodeled`] when the scan declined.
    fn cause(self, id: CauseId) -> Result<T, Stop>;
}

impl<T> Cause<T> for Option<T> {
    fn cause(self, id: CauseId) -> Result<T, Stop> {
        self.ok_or(Stop::Unmodeled(id))
    }
}

impl<T, E> Cause<T> for Result<T, E> {
    fn cause(self, id: CauseId) -> Result<T, Stop> {
        self.map_err(|_| Stop::Unmodeled(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id list is a contract: adding an id is a reviewed change, renaming one a breaking one.
    #[test]
    fn the_cause_id_list_is_the_released_contract() {
        let ids: Vec<&str> = CauseId::ALL.iter().map(|id| id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "config-invalid",
                "config-unreadable",
                "config-encoding",
                "codex-home-relative",
                "doctor-config-shape",
                "doctor-config-unmodeled",
                "doctor-master-registry",
                "doctor-plugin-load",
                "doctor-health-verdict",
                "doctor-managed-scans",
                "doctor-local-scans",
                "doctor-machine-scans",
                "doctor-asset-scans",
                "doctor-workspace-scans",
                "doctor-git-scans",
                "doctor-user-scope-scans",
                "doctor-model-profile-provenance",
                "doctor-engine-inventory",
                "doctor-engine-evidence",
            ]
        );
    }

    #[test]
    fn ids_are_unique_kebab_case() {
        let mut seen = std::collections::BTreeSet::new();
        for id in CauseId::ALL {
            let text = id.as_str();
            assert!(seen.insert(text), "{text} repeats");
            assert!(
                !text.is_empty()
                    && text
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && !text.starts_with('-')
                    && !text.ends_with('-'),
                "{text} is not kebab-case"
            );
        }
    }

    #[test]
    fn an_unmodeled_stop_exits_69_and_a_refusal_keeps_its_code() {
        assert_eq!(Stop::Unmodeled(CauseId::DoctorLocalScans).code(), 69);
        let refused = Stop::Refused(Refusal {
            id: CauseId::ConfigInvalid,
            message: "m".to_owned(),
            advice: "a".to_owned(),
            code: 1,
        });
        assert_eq!(refused.code(), 1);
        assert_eq!(
            refused.json().stringify(None).as_deref(),
            Some(r#"{"ok":false,"error":"config-invalid","message":"m","advice":"a"}"#)
        );
        assert_eq!(
            Stop::Unmodeled(CauseId::DoctorLocalScans)
                .json()
                .stringify(None)
                .as_deref(),
            Some(
                r#"{"ok":false,"error":"unmodeled","cause":"doctor-local-scans","message":"this version does not implement this case"}"#
            )
        );
    }
}
