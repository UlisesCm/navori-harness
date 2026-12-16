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

/// Exit code of an unmodeled cause (there is no TS to fall back to).
pub const EXIT_UNMODELED: u8 = 69;

/// Declares [`CauseId`], its `ALL` list and `as_str` from one table, so a variant, its id and its
/// place in the snapshot cannot drift apart.
macro_rules! causes {
    ($($(#[$doc:meta])* $variant:ident => $id:literal,)+) => {
        /// A stable reason id. `as_str` is kebab-case and never changes once released.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum CauseId {
            $($(#[$doc])* $variant,)+
        }

        impl CauseId {
            /// Every id, in declaration order; the contract test snapshots it.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The stable kebab-case id.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)+
                }
            }
        }
    };
}

causes! {
    /// `navori.config.json` is not valid (JSON, retired key or schema). Refused.
    ConfigInvalid => "config-invalid",
    /// `navori.config.json` exists but cannot be read. Refused.
    ConfigUnreadable => "config-unreadable",
    /// `navori.config.json` is not UTF-8: Node would decode it lossily. Unmodeled.
    ConfigEncoding => "config-encoding",
    /// A relative `CODEX_HOME`: the codex trust state cannot be located. Refused.
    CodexHomeRelative => "codex-home-relative",
    /// A config value of a shape the report does not model (engines, name, preset, progress dir).
    DoctorConfigShape => "doctor-config-shape",
    /// A config the doctor port does not model (`engines` is not an array of strings).
    DoctorConfigUnmodeled => "doctor-config-unmodeled",
    /// An active `deliveries` master-plan stage with a `parts.json` (its checks are not ported).
    DoctorMasterDeliveries => "doctor-master-deliveries",
    /// An enabled plugin the loader does not model (a plugin id or value it cannot load).
    DoctorPluginLoad => "doctor-plugin-load",
    /// The health verdict stopped: a Codex scan that cannot be read, a plugin that declares hooks,
    /// a machine `config.toml` the two TOML parsers might read differently, unreadable settings.
    DoctorHealthVerdict => "doctor-health-verdict",
    /// `doctor` over a Codex home `config.toml` that this crate's TOML parser and the TS's may read
    /// differently (invalid, or valid for one only). Not modeled on purpose.
    DoctorCodexHomeConfig => "doctor-codex-home-config",
    /// The managed-block scans (markers, drift, order, malformed markers).
    DoctorManagedScans => "doctor-managed-scans",
    /// The per-repo scans of `doctor_local` (agents, retired assets, mcp, monorepo, presets).
    DoctorLocalScans => "doctor-local-scans",
    /// The per-machine and tool scans of `doctor_machine`.
    DoctorMachineScans => "doctor-machine-scans",
    /// The repo asset scans of `doctor_assets` (gates, skills, ignore files, hygiene, budgets).
    DoctorAssetScans => "doctor-asset-scans",
    /// The workspace scans (drift, links, dead repos, a workspace path that is a file).
    DoctorWorkspaceScans => "doctor-workspace-scans",
    /// The git-derived scans (distribution, hygiene) and the registry/backup locations.
    DoctorGitScans => "doctor-git-scans",
    /// The user-scope scans (global layer leftovers, foreign harness).
    DoctorUserScopeScans => "doctor-user-scope-scans",
    /// `modelProfileProvenance` is not ported yet.
    DoctorModelProfileProvenance => "doctor-model-profile-provenance",
    /// `engineInventory` is not ported yet.
    DoctorEngineInventory => "doctor-engine-inventory",
    /// `engineEvidence` is not ported yet.
    DoctorEngineEvidence => "doctor-engine-evidence",
    /// `doctor` (text) with an argv shape citty could read differently (a positional, `--`, a
    /// non-UTF-8 argument, an unknown flag) or no readable working directory.
    DoctorTextArgs => "doctor-text-args",
    /// `doctor` (text) stopped in a scan or a note this version cannot print as the report does
    /// (see `doctor.rs`); `doctor --json` names the scan instead.
    DoctorText => "doctor-text",
    /// `gate` with a flag before the kind (or any flag after an unknown one). Refused, usage.
    GateUsage => "gate-usage",
    /// `gate fast|full` with an argv shape or option this version does not read.
    GateArgs => "gate-args",
    /// `gate <kind>` reached through the `gate` node itself, whose flags the manifest does not admit.
    GateRouting => "gate-routing",
    /// `gate fast|full` stopped inside the run (config, lock, cache or command shape).
    GateRun => "gate-run",
    /// `gate foreign` with an argv shape this version does not read.
    GateForeign => "gate-foreign",
    /// `gate probe` with an argv shape this version does not read.
    GateProbe => "gate-probe",
    /// `gate full --review-*` stopped inside the review-bound run.
    GateReview => "gate-review",
    /// `plan gate` with an argv this version does not read. A hook: denied, never 69.
    PlanGateArgs => "plan-gate-args",
    /// `plan gate` could not read stdin. A hook: denied, never 69.
    PlanGateStdin => "plan-gate-stdin",
    /// `plan gate` read a payload whose verdict this version cannot reproduce. A hook: denied.
    PlanGateUnevaluable => "plan-gate-unevaluable",
    /// `plan` alone, `plan --help` or an unknown subcommand shape.
    PlanGroup => "plan-group",
    /// `plan classify` with an argv, request or config this version does not read.
    PlanClassify => "plan-classify",
    /// `plan check` with an argv or artifact this version does not read.
    PlanCheck => "plan-check",
    /// `plan render` with an argv or workplan this version does not read.
    PlanRender => "plan-render",
    /// `plan update` with an argv or workplan this version does not read.
    PlanUpdate => "plan-update",
    /// `plan escalation-reset` with an argv or state this version does not read.
    PlanEscalationReset => "plan-escalation-reset",
    /// `plan acknowledge` with an argv or state this version does not read.
    PlanAcknowledge => "plan-acknowledge",
    /// `plan acknowledge` whose front matter this version does not read.
    PlanAcknowledgeFront => "plan-acknowledge-front",
    /// `plan resume` with an argv or state this version does not read.
    PlanResume => "plan-resume",
    /// `handoff` alone, `handoff --help` or an unknown subcommand shape.
    HandoffGroup => "handoff-group",
    /// `handoff check` with an argv or artifact this version does not read.
    HandoffCheck => "handoff-check",
    /// `handoff render` with an argv or artifact this version does not read.
    HandoffRender => "handoff-render",
    /// `handoff log-review` with an argv or evidence this version does not read.
    HandoffLogReview => "handoff-log-review",
    /// `handoff attest` with an argv or evidence this version does not read.
    HandoffAttest => "handoff-attest",
    /// `handoff prepare-parallel` with an argv or run this version does not read.
    HandoffPrepareParallel => "handoff-prepare-parallel",
    /// `handoff begin-parallel` with an argv or run this version does not read.
    HandoffBeginParallel => "handoff-begin-parallel",
    /// `handoff complete-parallel` with an argv or run this version does not read.
    HandoffCompleteParallel => "handoff-complete-parallel",
    /// `handoff finalize-parallel` with an argv or run this version does not read.
    HandoffFinalizeParallel => "handoff-finalize-parallel",
    /// `receipt ci` with an argv, workflow or git state this version does not read.
    ReceiptCi => "receipt-ci",
    /// `receipt gate` with an argv or state this version does not read.
    ReceiptGate => "receipt-gate",
    /// `receipt review begin|seal|preflight` with an argv or evidence this version does not read.
    ReceiptReview => "receipt-review",
    /// `receipt sign|check` with an argv, key or receipt this version does not read.
    ReceiptSign => "receipt-sign",
    /// `receipt` alone, `receipt review` or a usage shape this version does not read.
    ReceiptUsage => "receipt-usage",
    /// `add` with an argv, config, plugin or render this version does not read.
    Add => "add",
    /// `adopt` with an argv, config or file this version does not read.
    Adopt => "adopt",
    /// `init` (non-interactive) with an argv, fact or plan this version does not read.
    Init => "init",
    /// `init` (interactive) with an argv, fact or plan this version does not read.
    InitWizard => "init-wizard",
    /// `init --full`: the pre-commit hook path is not a plain directory chain. Refused.
    InitHookTarget => "init-hook-target",
    /// `refresh` with an argv, config, registry or plan this version does not read.
    Refresh => "refresh",
    /// `update` with an argv this version does not read.
    Update => "update",
    /// `update`: the refresh that follows the install stopped; the install already ran (exit 72).
    UpdateRefresh => "update-refresh",
    /// `remove` with an argv, config or plan this version does not read.
    Remove => "remove",
    /// `configure <subcommand>` with an argv, config or plan this version does not read.
    Configure => "configure",
    /// `configure migrate` over a `navori.config.json` with a `__proto__` key. Not modeled on
    /// purpose: the shared JSON reader refuses that key and nobody uses it in a config.
    ConfigureProtoKey => "configure-proto-key",
    /// `configure` without a subcommand. Refused, usage.
    ConfigureUsage => "configure-usage",
    /// `migrations` alone, `--help` or an unknown subcommand shape.
    MigrationsGroup => "migrations-group",
    /// `migrations list` with an argv or state this version does not read.
    MigrationsList => "migrations-list",
    /// `migrations restore` with an argv or state this version does not read.
    MigrationsRestore => "migrations-restore",
    /// `scan` with an argv or repo this version does not read.
    Scan => "scan",
    /// `spec` alone, `--help` or an unknown subcommand shape.
    SpecGroup => "spec-group",
    /// `spec classify` with an argv or spec this version does not read.
    SpecClassify => "spec-classify",
    /// `spec check` with an argv or spec this version does not read.
    SpecCheck => "spec-check",
    /// `dominio` alone, `--help` or an unknown subcommand shape.
    DominioGroup => "dominio-group",
    /// `dominio init` with an argv or workspace this version does not read.
    DominioInit => "dominio-init",
    /// `dominio list` with an argv or workspace this version does not read.
    DominioList => "dominio-list",
    /// `dominio show` with an argv or workspace this version does not read.
    DominioShow => "dominio-show",
    /// `dominio reindex` with an argv or workspace this version does not read.
    DominioReindex => "dominio-reindex",
    /// `dominio doctor` with an argv or workspace this version does not read.
    DominioDoctor => "dominio-doctor",
    /// `dominio inject` (hook) with an argv or payload this version does not read.
    DominioInject => "dominio-inject",
    /// `backup` alone, `--help` or an unknown subcommand shape.
    BackupGroup => "backup-group",
    /// `backup list` with an argv or backup root this version does not read.
    BackupList => "backup-list",
    /// `backup restore` with an argv or backup this version does not read.
    BackupRestore => "backup-restore",
    /// `backup prune` with an argv or backup root this version does not read.
    BackupPrune => "backup-prune",
    /// `autonomy` reached through its group node with a subcommand whose own entry is missing.
    AutonomyGroup => "autonomy-group",
    /// `status` with an argv or repo this version does not read.
    Status => "status",
    /// `status` over a Codex home `config.toml` that this crate's TOML parser and the TS's may read
    /// differently (invalid, or valid for one only). Not modeled on purpose.
    StatusCodexHomeConfig => "status-codex-home-config",
    /// `director` reached through its group node with a subcommand whose own entry is missing.
    DirectorGroup => "director-group",
    /// `director queue` reached with a subcommand whose own entry is missing.
    DirectorQueue => "director-queue",
    /// `preset init` with an argv or config this version does not read.
    PresetInit => "preset-init",
    /// `preset` alone, `--help` or an unknown subcommand shape.
    PresetGroup => "preset-group",
    /// `tools` alone, `--help` or an unknown subcommand shape.
    ToolsGroup => "tools-group",
    /// `tools notice` with an argv or state this version does not read.
    ToolsNotice => "tools-notice",
    /// `tools session-context` with an argv or state this version does not read.
    ToolsSessionContext => "tools-session-context",
    /// `render` with an argv, config or plan this version does not read.
    Render => "render",
    /// `render --all` with an argv, registry or plan this version does not read.
    RenderAll => "render-all",
    /// `render`/`sync` with Codex and a plugin that declares `hooks`. Not modeled on purpose.
    RenderCodexPluginHooks => "render-codex-plugin-hooks",
    /// `render`/`sync` with Codex and a plugin script on disk that navori does not own. Not modeled
    /// on purpose.
    RenderCodexPluginScript => "render-codex-plugin-script",
    /// `sync` with an argv, config or plan this version does not read.
    Sync => "sync",
    /// `codex` reached through a manifest row instead of its group answer.
    CodexGroup => "codex-group",
    /// `master` reached through a manifest row instead of its group answer.
    MasterGroup => "master-group",
    /// `workspace` reached through a manifest row instead of its group answer.
    WorkspaceGroup => "workspace-group",
    /// A native command invoked with a flag or shape its manifest entry does not admit and that has no cause of its own.
    NativeArgv => "native-argv",
}

impl CauseId {
    /// What is not supported, for the causes whose stop is a product decision rather than a gap
    /// in the port; the stderr message leads with it.
    #[must_use]
    pub const fn detail(self) -> Option<&'static str> {
        match self {
            Self::RenderCodexPluginHooks => Some("codex: plugin hooks are not supported yet"),
            Self::RenderCodexPluginScript => {
                Some("codex: a plugin script that navori does not own is not supported yet")
            }
            Self::DoctorCodexHomeConfig | Self::StatusCodexHomeConfig => {
                Some("codex: an invalid ~/.codex/config.toml is not supported yet")
            }
            Self::ConfigureProtoKey => {
                Some("a `__proto__` key in navori.config.json is not supported")
            }
            _ => None,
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

impl Refusal {
    /// A usage refusal (exit 2): `message` says what is wrong, `advice` what to run instead.
    #[must_use]
    pub fn usage(id: CauseId, message: impl Into<String>, advice: impl Into<String>) -> Self {
        Self {
            id,
            message: message.into(),
            advice: advice.into(),
            code: 2,
        }
    }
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
            Self::Unmodeled(id) => crate::unmodeled::message("navori", *id, false),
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
    fn cause_ids_snapshot() {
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
                "doctor-master-deliveries",
                "doctor-plugin-load",
                "doctor-health-verdict",
                "doctor-codex-home-config",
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
                "doctor-text-args",
                "doctor-text",
                "gate-usage",
                "gate-args",
                "gate-routing",
                "gate-run",
                "gate-foreign",
                "gate-probe",
                "gate-review",
                "plan-gate-args",
                "plan-gate-stdin",
                "plan-gate-unevaluable",
                "plan-group",
                "plan-classify",
                "plan-check",
                "plan-render",
                "plan-update",
                "plan-escalation-reset",
                "plan-acknowledge",
                "plan-acknowledge-front",
                "plan-resume",
                "handoff-group",
                "handoff-check",
                "handoff-render",
                "handoff-log-review",
                "handoff-attest",
                "handoff-prepare-parallel",
                "handoff-begin-parallel",
                "handoff-complete-parallel",
                "handoff-finalize-parallel",
                "receipt-ci",
                "receipt-gate",
                "receipt-review",
                "receipt-sign",
                "receipt-usage",
                "add",
                "adopt",
                "init",
                "init-wizard",
                "init-hook-target",
                "refresh",
                "update",
                "update-refresh",
                "remove",
                "configure",
                "configure-proto-key",
                "configure-usage",
                "migrations-group",
                "migrations-list",
                "migrations-restore",
                "scan",
                "spec-group",
                "spec-classify",
                "spec-check",
                "dominio-group",
                "dominio-init",
                "dominio-list",
                "dominio-show",
                "dominio-reindex",
                "dominio-doctor",
                "dominio-inject",
                "backup-group",
                "backup-list",
                "backup-restore",
                "backup-prune",
                "autonomy-group",
                "status",
                "status-codex-home-config",
                "director-group",
                "director-queue",
                "preset-init",
                "preset-group",
                "tools-group",
                "tools-notice",
                "tools-session-context",
                "render",
                "render-all",
                "render-codex-plugin-hooks",
                "render-codex-plugin-script",
                "sync",
                "codex-group",
                "master-group",
                "workspace-group",
                "native-argv",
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
