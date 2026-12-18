//! The consent of a repo to autonomy, stored outside the work tree at
//! `~/.navori/autonomy/<repoId>/consent.v2.json`.
//!
//! The store is keyed by the git common directory and the `origin` remote, so worktrees share it
//! and a second clone or a fork does not inherit it. The consent binds the repo (remote, common
//! directory, main checkout), the navori version and the policy as it was consented: the level,
//! the integration branches, the director's flight rules (and the text of the owner floor) and the
//! `knownReds` of the integration branches.
//!
//! A checkout is granted only what fits inside that consent: a policy that is equal or narrower is
//! `Valid`; a wider one grants nothing in that checkout. [`effective`] is pure: it never writes,
//! so a hook can call it. [`reconcile`], which the non-hook paths run, deletes the shared file only
//! for facts that are the same in every worktree (the file itself, the remote, the common
//! directory and the main checkout) and when the level is lowered in the director checkout. A
//! worktree on an old branch, or a binary of another version, only pauses the consent for that
//! call. `consent` and `revoke` are the only other writers.
//!
//! The legacy `consent.json` (schema 1, bound to the bytes of the binary) is never honored: it is
//! reported as `Stale(Version)`, and `consent` removes it once the new file is written.

use crate::platform::fsmeta::DirBuilderModeExt as _;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr as _;

use serde_json::{Map, Value, json};

use super::flight_rules::{self, Class, FlightRules, FlightRulesError, OWNER_FLOOR};
use super::{
    Autonomy, AutonomyError, IdentityError, KnownRed, Mode, RepoIdentity, consent_log, identity,
    known_reds_of_base, sha256_hex, store_root,
};
use crate::atomic;
use crate::contain::Scope;

/// File name inside the repo's store directory.
pub const CONSENT_FILE: &str = "consent.v2.json";

/// The schema-1 file: bound to the bytes of the binary, so it can never be honored again.
pub const LEGACY_CONSENT_FILE: &str = "consent.json";

/// What a stale consent no longer matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// The config level is lower than the consented one (or the key is gone).
    Level,
    /// The `origin` remote is not the consented one.
    Remote,
    /// The git common directory is not the consented one.
    CommonDir,
    /// The main checkout moved: the director role needs a new consent.
    Checkout,
    /// The checkout lists an integration branch that was not consented.
    Autonomy,
    /// A `knownReds` entry of a base branch is new or expires later than the consented one.
    KnownReds,
    /// The flight rules widen what the director may decide, or an owner rule changed its text.
    FlightRules,
    /// The consent was given under another navori version (or is a legacy file).
    Version,
    /// The consent file is unreadable or malformed.
    File,
}

impl Component {
    /// The name `status` and `doctor` print.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Level => "level",
            Self::Remote => "remote",
            Self::CommonDir => "commonDir",
            Self::Checkout => "checkout",
            Self::Autonomy => "autonomy",
            Self::KnownReds => "knownReds",
            Self::FlightRules => "flightRules",
            Self::Version => "version",
            Self::File => "file",
        }
    }

    /// Whether a stale consent for this component may be deleted by [`reconcile`]. True only for
    /// facts that are the same in every worktree and every binary; the rest only grant nothing for
    /// the call that observed them. `Checkout` and `File` also need the main checkout and an
    /// undegraded identity (see `deletion_allowed`).
    #[must_use]
    pub const fn deletes(self) -> bool {
        matches!(
            self,
            Self::File | Self::Remote | Self::CommonDir | Self::Checkout
        )
    }
}

/// Whether the repo's consent grants anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Every component matches or is narrower than the consent.
    Valid,
    /// There is no consent (or no identity to look one up).
    Missing,
    /// There is one and a component no longer fits: nothing is granted.
    Stale(Component),
}

/// The effective autonomy of a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// The level that applies: the consented level when valid, `off` otherwise.
    pub level: Mode,
    /// The state of the consent.
    pub state: State,
    /// The consent file a stale state refers to; `None` for a legacy file, which is never deleted
    /// by [`reconcile`].
    pub consent_path: Option<PathBuf>,
    /// Whether [`reconcile`] deletes `consent_path`.
    pub delete: bool,
}

impl Effective {
    fn off(state: State, consent_path: Option<PathBuf>) -> Self {
        Self {
            level: Mode::Off,
            state,
            consent_path,
            delete: false,
        }
    }
}

/// The policy a consent binds, as values: a checkout is granted what fits inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The integration branches `navori merge` may target.
    pub integration_branches: BTreeSet<String>,
    /// Class-(a) flight rules: id to the sha256 of the rule text.
    pub director_rules: BTreeMap<String, String>,
    /// The text hash of every `OWNER_FLOOR` rule: the director reads that prose.
    pub owner_floor: BTreeMap<String, String>,
    /// Per integration branch, the tolerated reds `(workflow, job)` and their `expires`.
    pub known_reds: BTreeMap<String, BTreeMap<RedKey, String>>,
}

/// `(workflow, job)` of a tolerated red.
pub type RedKey = (Option<String>, String);

impl Policy {
    /// The policy of a checkout, as it declares it now: `knownReds` are read from
    /// `origin/<branch>`, the copy `navori merge` reads.
    fn of(checkout: &Path, autonomy: &Autonomy, rules: &FlightRules) -> Self {
        let mut director_rules = BTreeMap::new();
        let mut owner_floor = BTreeMap::new();
        for rule in &rules.rules {
            let sha = sha256_hex(rule.text.as_bytes());
            match rule.class {
                Class::Director => {
                    director_rules.insert(rule.id.clone(), sha);
                }
                Class::Owner if OWNER_FLOOR.contains(&rule.id.as_str()) => {
                    owner_floor.insert(rule.id.clone(), sha);
                }
                Class::Owner => {}
            }
        }
        Self {
            integration_branches: autonomy.integration_branches.iter().cloned().collect(),
            director_rules,
            owner_floor,
            known_reds: autonomy
                .integration_branches
                .iter()
                .map(|branch| (branch.clone(), reds_map(&base_reds(checkout, branch))))
                .collect(),
        }
    }

    fn to_json(&self) -> Value {
        let reds: Map<String, Value> = self
            .known_reds
            .iter()
            .map(|(branch, reds)| {
                let entries = reds.iter().map(|((workflow, job), expires)| {
                    let mut entry = json!({ "job": job, "expires": expires });
                    if let (Some(workflow), Some(map)) = (workflow, entry.as_object_mut()) {
                        map.insert("workflow".to_owned(), Value::String(workflow.clone()));
                    }
                    entry
                });
                (branch.clone(), Value::Array(entries.collect()))
            })
            .collect();
        json!({
            "integrationBranches": self.integration_branches,
            "directorRules": self.director_rules,
            "ownerFloor": self.owner_floor,
            "knownReds": reds,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let strings = |key: &str| -> Option<BTreeMap<String, String>> {
            value
                .get(key)?
                .as_object()?
                .iter()
                .map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        };
        let integration_branches = value
            .get("integrationBranches")?
            .as_array()?
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<BTreeSet<_>>>()?;
        let known_reds = value
            .get("knownReds")?
            .as_object()?
            .iter()
            .map(|(branch, list)| {
                let reds = list
                    .as_array()?
                    .iter()
                    .map(|entry| {
                        Some((
                            (
                                entry
                                    .get("workflow")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                entry.get("job")?.as_str()?.to_owned(),
                            ),
                            entry.get("expires")?.as_str()?.to_owned(),
                        ))
                    })
                    .collect::<Option<BTreeMap<_, _>>>()?;
                Some((branch.clone(), reds))
            })
            .collect::<Option<BTreeMap<_, _>>>()?;
        Some(Self {
            integration_branches,
            director_rules: strings("directorRules")?,
            owner_floor: strings("ownerFloor")?,
            known_reds,
        })
    }
}

/// The `knownReds` of `origin/<branch>`; an unreadable copy tolerates nothing.
fn base_reds(checkout: &Path, branch: &str) -> Vec<KnownRed> {
    known_reds_of_base(checkout, branch).unwrap_or_default()
}

fn reds_map(reds: &[KnownRed]) -> BTreeMap<RedKey, String> {
    let mut map: BTreeMap<RedKey, String> = BTreeMap::new();
    for red in reds {
        let key = (red.workflow.clone(), red.job.clone());
        match map.get(&key) {
            Some(known) if !expires_later(&red.expires, known) => {}
            _ => {
                map.insert(key, red.expires.clone());
            }
        }
    }
    map
}

/// The last instant a tolerated red counts: a date counts through its whole UTC day.
fn expiry_instant(text: &str) -> Option<jiff::Timestamp> {
    if let Ok(date) = jiff::civil::Date::from_str(text) {
        return date
            .at(23, 59, 59, 999_999_999)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .ok()
            .map(|zoned| zoned.timestamp());
    }
    jiff::Timestamp::from_str(text).ok()
}

/// Whether `current` expires after `consented`; an unreadable value counts as later.
fn expires_later(current: &str, consented: &str) -> bool {
    match (expiry_instant(current), expiry_instant(consented)) {
        (Some(current), Some(consented)) => current > consented,
        _ => true,
    }
}

/// The stored consent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    /// Canonical git common directory.
    pub common_dir: String,
    /// Normalised consented remote.
    pub remote: String,
    /// The consented level.
    pub level: Mode,
    /// The main checkout recorded as the director checkout.
    pub director_checkout: String,
    /// The navori version the consent was given under.
    pub navori_version: String,
    /// The consented policy.
    pub policy: Policy,
    /// RFC 3339 time of the consent.
    pub at: String,
}

impl Consent {
    fn to_json(&self) -> Value {
        json!({
            "v": 2,
            "repo": { "commonDir": self.common_dir, "remote": self.remote },
            "level": self.level.as_str(),
            "directorCheckout": self.director_checkout,
            "navoriVersion": self.navori_version,
            "policy": self.policy.to_json(),
            "at": self.at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value.get("v") != Some(&json!(2)) {
            return None;
        }
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let repo = value.get("repo")?;
        Some(Self {
            common_dir: text(repo, "commonDir")?,
            remote: text(repo, "remote")?,
            level: match value.get("level")?.as_str()? {
                "routine" => Mode::Routine,
                "orchestrated" => Mode::Orchestrated,
                _ => return None,
            },
            director_checkout: text(value, "directorCheckout")?,
            navori_version: text(value, "navoriVersion")?,
            policy: Policy::from_json(value.get("policy")?)?,
            at: text(value, "at")?,
        })
    }
}

fn consent_dir(home: &Path, repo_id: &str) -> PathBuf {
    store_root(home).join(repo_id)
}

/// The consent file of a repo.
#[must_use]
pub fn consent_path(home: &Path, id: &RepoIdentity) -> PathBuf {
    consent_dir(home, &id.repo_id()).join(CONSENT_FILE)
}

/// The file named `name` that belongs to this repo: its own, or, when the remote changed, the one
/// stored under the old remote for the same common directory (so the change is a `Stale`, not a
/// silent `Missing` that a revert would bring back).
fn locate(home: &Path, id: &RepoIdentity, name: &str) -> Option<PathBuf> {
    let own = consent_dir(home, &id.repo_id()).join(name);
    if own.exists() {
        return Some(own);
    }
    let common = id.common_dir.to_string_lossy();
    let mut files: Vec<PathBuf> = std::fs::read_dir(store_root(home))
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path().join(name)))
        .collect();
    files.sort();
    files.into_iter().find(|path| {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| {
                v.get("repo")?
                    .get("commonDir")?
                    .as_str()
                    .map(|c| c == common)
            })
            .unwrap_or(false)
    })
}

/// Deletes a consent file: `Ok(false)` when it was already gone.
fn delete(path: &Path) -> std::io::Result<bool> {
    match crate::fs_write::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// What [`evaluate`] found: the effective autonomy and, for a stale state, what no longer fits.
struct Evaluation {
    effective: Effective,
    detail: Option<String>,
}

impl Evaluation {
    fn missing() -> Self {
        Self {
            effective: Effective::off(State::Missing, None),
            detail: None,
        }
    }

    fn stale(component: Component, path: Option<&PathBuf>, delete: bool, why: String) -> Self {
        Self {
            effective: Effective {
                delete,
                ..Effective::off(State::Stale(component), path.cloned())
            },
            detail: Some(why),
        }
    }
}

/// The wider-than-consented fact of a checkout's flight rules, if any. A missing file declares no
/// rules, which is narrower.
fn flight_rules_widened(checkout: &Path, policy: &Policy) -> Option<String> {
    let rules = match flight_rules::read(checkout) {
        Ok(rules) => rules,
        Err(FlightRulesError::Missing) => return None,
        Err(error) => return Some(error.to_string()),
    };
    for rule in &rules.rules {
        let sha = sha256_hex(rule.text.as_bytes());
        match rule.class {
            Class::Director if policy.director_rules.get(&rule.id) != Some(&sha) => {
                return Some(format!("director rule {} is new or changed", rule.id));
            }
            Class::Owner
                if OWNER_FLOOR.contains(&rule.id.as_str())
                    && policy.owner_floor.get(&rule.id) != Some(&sha) =>
            {
                return Some(format!("the text of owner rule {} changed", rule.id));
            }
            _ => {}
        }
    }
    None
}

/// The first `knownReds` entry of an integration branch that the consent does not cover: new, or
/// expiring later. Removed or shortened entries are narrower.
fn known_reds_widened(checkout: &Path, autonomy: &Autonomy, policy: &Policy) -> Option<String> {
    for branch in &autonomy.integration_branches {
        let consented = policy.known_reds.get(branch);
        for ((workflow, job), expires) in reds_map(&base_reds(checkout, branch)) {
            let covered = consented
                .and_then(|reds| reds.get(&(workflow.clone(), job.clone())))
                .is_some_and(|known| !expires_later(&expires, known));
            if !covered {
                let name = workflow.map_or(job.clone(), |w| format!("{w}/{job}"));
                return Some(format!(
                    "knownReds of {branch}: {name} is new or expires later than consented"
                ));
            }
        }
    }
    None
}

/// The checks that depend on the checkout or the binary: they never delete a shared consent,
/// except a lowered level in the director checkout (the owner's way of revoking).
fn check_policy(
    checkout: &Path,
    id: &RepoIdentity,
    consent: &Consent,
    path: &PathBuf,
    version: &str,
) -> Option<Evaluation> {
    if consent.navori_version != version {
        return Some(Evaluation::stale(
            Component::Version,
            Some(path),
            false,
            format!(
                "consented with navori {}, this is {version}",
                consent.navori_version
            ),
        ));
    }
    let config = super::read(checkout);
    let declared = config.as_ref().ok().and_then(Option::as_ref);
    let mode = declared.map_or(Mode::Off, |a| a.mode);
    if mode < consent.level {
        let at_director = !id.linked && id.toplevel == id.main_checkout;
        let why = declared.map_or_else(
            || "navori.config.json has no valid autonomy key".to_owned(),
            |a| {
                format!(
                    "the level is {}, the consented one is {}",
                    a.mode.as_str(),
                    consent.level.as_str()
                )
            },
        );
        return Some(Evaluation::stale(
            Component::Level,
            Some(path),
            at_director && declared.is_some(),
            why,
        ));
    }
    let autonomy = declared?;
    let stale = |component, why| Some(Evaluation::stale(component, Some(path), false, why));
    if let Some(branch) = autonomy
        .integration_branches
        .iter()
        .find(|b| !consent.policy.integration_branches.contains(*b))
    {
        return stale(
            Component::Autonomy,
            format!("integration branch {branch} is not consented"),
        );
    }
    if let Some(why) = flight_rules_widened(checkout, &consent.policy) {
        return stale(Component::FlightRules, why);
    }
    known_reds_widened(checkout, autonomy, &consent.policy)
        .and_then(|why| stale(Component::KnownReds, why))
}

/// Whether a stale `component` may delete the shared file from the checkout `id` describes.
/// The component must be one that [`Component::deletes`] marks, and `Checkout` and `File` add a
/// condition: they delete only from the main checkout (never a linked worktree, whose view of the
/// repo is partial) and only when the identity was resolved without degrading.
fn deletion_allowed(id: &RepoIdentity, component: Component) -> bool {
    match component {
        Component::Checkout | Component::File => !id.linked && !id.degraded,
        other => other.deletes(),
    }
}

/// [`effective`] for an explicit navori `version`, with the detail of a stale state.
fn evaluate(checkout: &Path, home: &Path, version: &str) -> Evaluation {
    let Ok(id) = identity(checkout) else {
        return Evaluation::missing();
    };
    evaluate_for(checkout, &id, home, version)
}

/// [`evaluate`] for an identity already resolved.
fn evaluate_for(checkout: &Path, id: &RepoIdentity, home: &Path, version: &str) -> Evaluation {
    let Some(path) = locate(home, id, CONSENT_FILE) else {
        return if locate(home, id, LEGACY_CONSENT_FILE).is_some() {
            Evaluation::stale(
                Component::Version,
                None,
                false,
                format!("consented with an earlier navori ({LEGACY_CONSENT_FILE})"),
            )
        } else {
            Evaluation::missing()
        };
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        // A read error that is not a missing file says nothing about the file: grant nothing,
        // delete nothing.
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Evaluation::stale(
                Component::File,
                Some(&path),
                false,
                format!("the consent file cannot be read: {error}"),
            );
        }
        Err(_) => return Evaluation::missing(),
    };
    let Some(consent) = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| Consent::from_json(&value))
    else {
        return Evaluation::stale(
            Component::File,
            Some(&path),
            deletion_allowed(id, Component::File),
            "the consent file is unreadable".to_owned(),
        );
    };
    let repo_level = if consent.remote != id.remote {
        Some((
            Component::Remote,
            "the origin remote is not the consented one",
        ))
    } else if Path::new(&consent.common_dir) != id.common_dir {
        Some((
            Component::CommonDir,
            "the git common directory is not the consented one",
        ))
    } else if Path::new(&consent.director_checkout) != id.main_checkout {
        Some((
            Component::Checkout,
            "the main checkout moved: the director role needs a new consent",
        ))
    } else {
        None
    };
    if let Some((component, why)) = repo_level {
        return Evaluation::stale(
            component,
            Some(&path),
            deletion_allowed(id, component),
            why.to_owned(),
        );
    }
    check_policy(checkout, id, &consent, &path, version).unwrap_or_else(|| Evaluation {
        effective: Effective {
            level: consent.level,
            state: State::Valid,
            consent_path: Some(path.clone()),
            delete: false,
        },
        detail: None,
    })
}

/// The effective autonomy of `checkout`. Pure: it reads and never writes, so a hook may call it.
/// A policy wider than the consented one gives `Stale(component)` and grants nothing.
#[must_use]
pub fn effective(checkout: &Path, home: &Path) -> Effective {
    evaluate(checkout, home, crate::STAMP_VERSION).effective
}

/// An [`Effective`] after a non-hook path acted on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciled {
    /// What [`effective`] said; a stale consent stays stale for this call.
    pub effective: Effective,
    /// What no longer fits, for a stale state: the one evaluation the caller prints.
    pub detail: Option<String>,
    /// Set when a stale consent could not be deleted: the path must report it as an error.
    pub deletion_error: Option<String>,
}

/// [`effective`], plus the deletion of a consent that [`Effective::delete`] marks. Only non-hook
/// paths may call it. A failed deletion is returned, never hidden, and the consent keeps granting
/// nothing.
#[must_use]
pub fn reconcile(checkout: &Path, home: &Path) -> Reconciled {
    reconcile_as(checkout, home, crate::STAMP_VERSION)
}

fn reconcile_as(checkout: &Path, home: &Path, version: &str) -> Reconciled {
    let Evaluation { effective, detail } = evaluate(checkout, home, version);
    let mut deletion_error = None;
    if effective.delete
        && let Some(path) = &effective.consent_path
    {
        match delete(path) {
            Ok(true) => {
                if let State::Stale(component) = effective.state
                    && let Ok(id) = identity(checkout)
                {
                    // Best effort: a log failure never fails the reconcile.
                    let _ = consent_log::record(
                        home,
                        &id,
                        checkout,
                        consent_log::Event::Deleted,
                        Some(component),
                    );
                }
            }
            Ok(false) => {}
            Err(error) => {
                deletion_error = Some(format!("cannot delete {}: {error}", path.display()));
            }
        }
    }
    Reconciled {
        effective,
        detail,
        deletion_error,
    }
}

/// Deletes the consent of the repo `checkout` belongs to, the legacy file included. Returns the
/// files removed (none when there was no consent). Only an interactive command may call it.
///
/// # Errors
/// The identity problem, or the first file that cannot be deleted.
pub fn revoke(checkout: &Path, home: &Path) -> Result<Vec<PathBuf>, String> {
    let id = identity(checkout).map_err(|error| match error {
        IdentityError::NotARepo => "not inside a git repository".to_owned(),
        IdentityError::NoOrigin => "the repo has no origin remote".to_owned(),
    })?;
    let mut removed = Vec::new();
    for name in [CONSENT_FILE, LEGACY_CONSENT_FILE] {
        if let Some(path) = locate(home, &id, name) {
            match delete(&path) {
                Ok(true) => removed.push(path),
                Ok(false) => {}
                Err(error) => return Err(format!("cannot delete {}: {error}", path.display())),
            }
        }
    }
    if !removed.is_empty() {
        // Best effort: a log failure never fails the revoke.
        let _ = consent_log::record(home, &id, &id.toplevel, consent_log::Event::Revoked, None);
    }
    Ok(removed)
}

/// Why consent cannot be given.
#[derive(Debug)]
pub enum PrepareError {
    /// Not inside a git repository.
    NotARepo,
    /// No `origin` remote.
    NoOrigin,
    /// Inside a linked worktree: consent only runs in the main checkout.
    LinkedWorktree {
        /// The main checkout to run it from.
        main_checkout: PathBuf,
    },
    /// Invalid project file or key.
    Config(AutonomyError),
    /// No `autonomy` key, or `mode` is `off`.
    NothingToConsent,
    /// `integrationBranches` is empty.
    NoIntegrationBranch,
    /// The flight rules are missing or invalid.
    FlightRules(FlightRulesError),
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotARepo => write!(f, "not inside a git repository"),
            Self::NoOrigin => write!(
                f,
                "the repo has no origin remote: without it there is no autonomy"
            ),
            Self::LinkedWorktree { main_checkout } => write!(
                f,
                "consent runs only in the main checkout ({}), not in a linked worktree",
                main_checkout.display()
            ),
            Self::Config(error) => write!(f, "{error}"),
            Self::NothingToConsent => write!(
                f,
                "autonomy.mode is off or the autonomy key is missing: nothing to consent to"
            ),
            Self::NoIntegrationBranch => write!(f, "autonomy.integrationBranches is empty"),
            Self::FlightRules(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PrepareError {}

/// Everything consent shows and binds, validated and not yet written.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// The repo identity.
    pub identity: RepoIdentity,
    /// The parsed key.
    pub autonomy: Autonomy,
    /// The validated flight rules.
    pub flight_rules: FlightRules,
    /// The checkout it was prepared in.
    pub checkout: PathBuf,
}

/// Validates what `consent` needs, in the main checkout. Writes nothing.
///
/// # Errors
/// [`PrepareError`].
pub fn prepare(checkout: &Path) -> Result<Prepared, PrepareError> {
    let id = identity(checkout).map_err(|error| match error {
        IdentityError::NotARepo => PrepareError::NotARepo,
        IdentityError::NoOrigin => PrepareError::NoOrigin,
    })?;
    if id.linked {
        return Err(PrepareError::LinkedWorktree {
            main_checkout: id.main_checkout,
        });
    }
    let autonomy = super::read(checkout)
        .map_err(PrepareError::Config)?
        .filter(|a| a.mode != Mode::Off)
        .ok_or(PrepareError::NothingToConsent)?;
    if autonomy.integration_branches.is_empty() {
        return Err(PrepareError::NoIntegrationBranch);
    }
    let flight_rules = flight_rules::read(checkout).map_err(PrepareError::FlightRules)?;
    Ok(Prepared {
        identity: id,
        autonomy,
        flight_rules,
        checkout: checkout.to_path_buf(),
    })
}

/// Why the default branch of the remote could not be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultBranchError {
    /// `gh` failed or answered nothing: offline, no `gh`, or not authenticated.
    Offline,
}

/// The default branch of the remote, through `gh repo view`.
///
/// # Errors
/// [`DefaultBranchError::Offline`] when `gh` fails.
pub fn remote_default_branch(checkout: &Path) -> Result<String, DefaultBranchError> {
    let output = Command::new("gh")
        .current_dir(checkout)
        .args([
            "repo",
            "view",
            "--json",
            "defaultBranchRef",
            "--jq",
            ".defaultBranchRef.name",
        ])
        .env_remove("GIT_DIR")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| DefaultBranchError::Offline)?;
    let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.status.success() && !name.is_empty() {
        Ok(name)
    } else {
        Err(DefaultBranchError::Offline)
    }
}

impl Prepared {
    /// Whether any integration branch is the remote default branch (not allowed).
    #[must_use]
    pub fn integration_is_default(&self, default_branch: &str) -> bool {
        self.autonomy
            .integration_branches
            .iter()
            .any(|branch| branch == default_branch)
    }

    /// The consent this would store, binding the policy as it is now and this navori version.
    #[must_use]
    pub fn consent(&self, at: &str) -> Consent {
        Consent {
            common_dir: self.identity.common_dir.to_string_lossy().into_owned(),
            remote: self.identity.remote.clone(),
            level: self.autonomy.mode,
            director_checkout: self.identity.main_checkout.to_string_lossy().into_owned(),
            navori_version: crate::STAMP_VERSION.to_owned(),
            policy: Policy::of(&self.checkout, &self.autonomy, &self.flight_rules),
            at: at.to_owned(),
        }
    }

    /// Writes the consent into the store, atomically, replacing a previous one, and removes the
    /// legacy `consent.json` so an older binary cannot keep honoring it.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn commit(&self, home: &Path, at: &str) -> std::io::Result<PathBuf> {
        let consent = self.consent(at);
        let dir = consent_dir(home, &self.identity.repo_id());
        for dir in [store_root(home), dir.clone()] {
            if let Some(parent) = dir.parent() {
                crate::fs_write::create_dir_all(parent)?;
            }
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let target = dir.join(CONSENT_FILE);
        let text =
            serde_json::to_string_pretty(&consent.to_json()).map_err(std::io::Error::other)?;
        atomic::write_file_atomic(
            &Scope::Unscoped("per-user autonomy consent"),
            &target,
            format!("{text}\n").as_bytes(),
        )?;
        if let Some(legacy) = locate(home, &self.identity, LEGACY_CONSENT_FILE) {
            delete(&legacy).map_err(|error| {
                std::io::Error::other(format!(
                    "the consent was stored, but the legacy {} cannot be deleted: {error}",
                    legacy.display()
                ))
            })?;
        }
        // Best effort: a log failure never fails the consent.
        let _ = consent_log::record(
            home,
            &self.identity,
            &self.checkout,
            consent_log::Event::Granted,
            None,
        );
        Ok(target)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    /// A scratch world: HOME, a main checkout with `origin/dev` and valid files.
    struct World {
        root: PathBuf,
        home: PathBuf,
        repo: PathBuf,
    }

    const CONFIG: &str = r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;
    const LOWER: &str = r#"{"autonomy":{"mode":"routine","integrationBranches":["dev"]}}"#;

    fn world(name: &str) -> World {
        let root = crate::platform::paths::canonical_path(&std::env::temp_dir())
            .expect("tmp")
            .join(format!("navori-consent-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let repo = root.join("repo");
        let origin = root.join("origin.git");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&repo).expect("repo");
        git(&root, &["init", "--bare", "-q", "origin.git"]);
        git(&repo, &["init", "-q", "-b", "dev"]);
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().expect("utf8")],
        );
        std::fs::write(repo.join("navori.config.json"), CONFIG).expect("config");
        flight_rules::init(&repo, "2026-12-04").expect("rules");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        git(&repo, &["push", "-q", "origin", "dev"]);
        World { root, home, repo }
    }

    impl World {
        fn consent(&self) {
            let prepared = prepare(&self.repo).expect("prepares");
            prepared
                .commit(&self.home, "2026-12-04T00:00:00Z")
                .expect("writes");
        }

        fn effective(&self) -> Effective {
            effective(&self.repo, &self.home)
        }

        fn set_config(&self, text: &str) {
            std::fs::write(self.repo.join("navori.config.json"), text).expect("config");
        }

        fn consent_file(&self) -> PathBuf {
            let id = identity(&self.repo).expect("identity");
            consent_path(&self.home, &id)
        }

        /// Edits the flight rules: `edit` gets the parsed `rules` array.
        fn edit_rules(&self, edit: impl FnOnce(&mut Vec<Value>)) {
            let path = flight_rules::path(&self.repo);
            let mut root: Value =
                serde_json::from_slice(&std::fs::read(&path).expect("rules")).expect("json");
            edit(root["rules"].as_array_mut().expect("array"));
            std::fs::write(&path, serde_json::to_string_pretty(&root).expect("json"))
                .expect("write rules");
        }

        /// Pushes a `knownReds` list to `origin/dev` and restores the checkout copy.
        fn push_reds(&self, expires: &str) {
            let with_red = format!(
                r#"{{"autonomy":{{"mode":"orchestrated","integrationBranches":["dev"],
                "knownReds":[{{"workflow":"CI","job":"j","issue":1,"expires":"{expires}"}}]}}}}"#
            );
            self.set_config(&with_red);
            git(&self.repo, &["commit", "-qam", "red"]);
            git(&self.repo, &["push", "-q", "origin", "dev"]);
            self.set_config(CONFIG);
        }

        fn linked(&self, name: &str) -> PathBuf {
            let linked = self.root.join(name);
            git(
                &self.repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    name,
                    linked.to_str().expect("utf8"),
                ],
            );
            linked
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn autonomy_consent_valid_after_consent_and_missing_before() {
        let w = world("valid");
        assert_eq!(w.effective().state, State::Missing);
        assert_eq!(w.effective().level, Mode::Off);
        w.consent();
        let e = w.effective();
        assert_eq!((e.state, e.level), (State::Valid, Mode::Orchestrated));
    }

    #[test]
    fn autonomy_consent_other_version_is_stale_and_keeps_the_file() {
        let w = world("version");
        w.consent();
        let path = w.consent_file();
        let other = evaluate(&w.repo, &w.home, "0.0.0");
        assert_eq!(other.effective.state, State::Stale(Component::Version));
        assert_eq!(other.effective.level, Mode::Off);
        assert!(other.detail.expect("detail").contains("0.0.0"));
        let done = reconcile_as(&w.repo, &w.home, "0.0.0");
        assert!(done.deletion_error.is_none());
        assert!(path.exists(), "a build of another version deletes nothing");
        assert_eq!(w.effective().state, State::Valid);
    }

    #[test]
    fn autonomy_consent_old_branch_worktree_grants_nothing_there_and_deletes_nothing() {
        let w = world("oldbranch");
        w.consent();
        let linked = w.linked("old");
        std::fs::write(linked.join("navori.config.json"), "{}").expect("config");
        let path = w.consent_file();
        let done = reconcile(&linked, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::Level));
        assert_eq!(done.effective.level, Mode::Off);
        assert!(done.deletion_error.is_none());
        assert!(path.exists());
        assert_eq!(w.effective().state, State::Valid);
        // A lowered level in a worktree pauses too; it never deletes.
        std::fs::write(linked.join("navori.config.json"), LOWER).expect("config");
        let done = reconcile(&linked, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::Level));
        assert!(path.exists());
    }

    #[test]
    fn autonomy_consent_linked_worktree_without_flight_rules_stays_valid_and_keeps_the_file() {
        let w = world("wt-norules");
        w.consent();
        let path = w.consent_file();
        // A commit without the flight rules: a worktree created from it never has the file.
        git(&w.repo, &["rm", "-q", ".navori/flight-rules.json"]);
        git(&w.repo, &["commit", "-qm", "drop rules"]);
        let linked = w.linked("norules");
        assert!(!flight_rules::path(&linked).exists());
        let done = reconcile(&linked, &w.home);
        assert_eq!(done.effective.state, State::Valid);
        assert_eq!(done.effective.level, Mode::Orchestrated);
        assert!(done.deletion_error.is_none());
        assert!(path.exists(), "a worktree never deletes the shared consent");
        // The same worktree with the file removed after checkout.
        let other = w.linked("removed");
        let _ = std::fs::remove_file(flight_rules::path(&other));
        assert_eq!(reconcile(&other, &w.home).effective.state, State::Valid);
        assert!(path.exists());
    }

    #[test]
    fn autonomy_consent_checkout_and_file_delete_only_from_an_undegraded_main_checkout() {
        let w = world("deletion-guard");
        w.consent();
        let path = w.consent_file();
        let id = identity(&w.repo).expect("identity");
        assert!(!id.degraded && !id.linked);
        let mut degraded = id.clone();
        degraded.degraded = true;
        let mut linked = id.clone();
        linked.linked = true;
        // A moved main checkout: the consent names another one.
        let original = std::fs::read_to_string(&path).expect("consent");
        let moved = original.replace(
            &format!(
                "\"directorCheckout\": {}",
                Value::String(id.main_checkout.display().to_string())
            ),
            "\"directorCheckout\": \"/elsewhere\"",
        );
        assert_ne!(moved, original);
        std::fs::write(&path, &moved).expect("moved");
        let at = |id: &RepoIdentity| evaluate_for(&w.repo, id, &w.home, crate::STAMP_VERSION);
        let main = at(&id);
        assert_eq!(main.effective.state, State::Stale(Component::Checkout));
        assert!(main.effective.delete);
        for id in [&degraded, &linked] {
            let skipped = at(id);
            assert_eq!(skipped.effective.state, State::Stale(Component::Checkout));
            assert!(!skipped.effective.delete, "{id:?}");
        }
        // A malformed file: same rule.
        std::fs::write(&path, "not json").expect("corrupt");
        assert!(at(&id).effective.delete);
        for id in [&degraded, &linked] {
            let skipped = at(id);
            assert_eq!(skipped.effective.state, State::Stale(Component::File));
            assert!(!skipped.effective.delete, "{id:?}");
        }
        // Remote and common dir stay the same in every worktree: unchanged behavior.
        assert!(deletion_allowed(&linked, Component::Remote));
        assert!(deletion_allowed(&degraded, Component::CommonDir));
        assert!(!deletion_allowed(&id, Component::Level));
        // The real path: a linked worktree keeps a malformed file, the main checkout deletes it.
        let wt = w.linked("corrupt");
        assert!(reconcile(&wt, &w.home).deletion_error.is_none());
        assert!(path.exists(), "a linked worktree never deletes");
        let done = reconcile(&w.repo, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::File));
        assert!(!path.exists());
    }

    #[test]
    fn autonomy_consent_a_read_error_other_than_not_found_grants_nothing_and_deletes_nothing() {
        let w = world("read-error");
        w.consent();
        let path = w.consent_file();
        std::fs::remove_file(&path).expect("rm");
        // Reading a directory fails with an error that is not NotFound.
        std::fs::create_dir(&path).expect("dir in place of the file");
        let stale = w.effective();
        assert_eq!(stale.state, State::Stale(Component::File));
        assert_eq!(stale.level, Mode::Off);
        assert!(!stale.delete);
        let done = reconcile(&w.repo, &w.home);
        assert!(done.deletion_error.is_none());
        assert!(path.is_dir(), "nothing was deleted");
        assert!(done.detail.expect("detail").contains("cannot be read"));
    }

    fn log_lines(w: &World) -> Vec<Value> {
        let id = identity(&w.repo).expect("identity");
        std::fs::read_to_string(consent_log::log_path(&w.home, &id))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).expect("json line"))
            .collect()
    }

    #[test]
    fn autonomy_consent_log_records_each_state_change_and_effective_stays_pure() {
        let w = world("log");
        w.consent();
        assert_eq!(w.effective().state, State::Valid);
        let lines = log_lines(&w);
        assert_eq!(lines.len(), 1, "effective() does not log");
        assert_eq!(lines[0]["event"], "granted");
        // A deletion by reconcile logs the component.
        w.set_config(LOWER);
        assert_eq!(w.effective().state, State::Stale(Component::Level));
        assert_eq!(log_lines(&w).len(), 1);
        let _ = reconcile(&w.repo, &w.home);
        let lines = log_lines(&w);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[1]["event"].clone(), lines[1]["component"].clone()),
            (json!("deleted"), json!("level"))
        );
        // A reconcile that deletes nothing logs nothing.
        let _ = reconcile(&w.repo, &w.home);
        assert_eq!(log_lines(&w).len(), 2);
        w.set_config(CONFIG);
        w.consent();
        revoke(&w.repo, &w.home).expect("revokes");
        let lines = log_lines(&w);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[3]["event"], "revoked");
        assert!(revoke(&w.repo, &w.home).expect("again").is_empty());
        assert_eq!(log_lines(&w).len(), 4, "nothing revoked, nothing logged");
        for line in &lines {
            let checkout = line["checkout"].as_str().expect("checkout");
            assert!(!checkout.starts_with('/'), "{checkout}");
            assert!(line.get("remote").is_none());
        }
    }

    #[test]
    fn autonomy_consent_log_failure_never_fails_the_operation() {
        let w = world("log-fail");
        let id = identity(&w.repo).expect("identity");
        // A directory in place of the log: every append fails.
        std::fs::create_dir_all(consent_log::log_path(&w.home, &id)).expect("dir");
        w.consent();
        assert_eq!(w.effective().state, State::Valid);
        assert_eq!(revoke(&w.repo, &w.home).expect("revokes").len(), 1);
    }

    #[test]
    fn autonomy_consent_lowering_in_the_director_checkout_deletes_it() {
        let w = world("lower");
        w.consent();
        let path = w.consent_file();
        w.set_config(LOWER);
        let stale = w.effective();
        assert_eq!(stale.state, State::Stale(Component::Level));
        assert_eq!(stale.level, Mode::Off);
        assert!(path.exists(), "effective() does not delete");
        let done = reconcile(&w.repo, &w.home);
        assert!(done.deletion_error.is_none());
        assert!(
            !path.exists(),
            "raising it back must not revive the consent"
        );
        w.set_config(CONFIG);
        assert_eq!(w.effective().state, State::Missing);
    }

    #[test]
    fn autonomy_consent_missing_key_in_the_director_checkout_only_pauses() {
        let w = world("nokey");
        w.consent();
        w.set_config("{}");
        let done = reconcile(&w.repo, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::Level));
        assert!(w.consent_file().exists(), "an old branch is not a lowering");
        w.set_config("not json");
        assert_eq!(w.effective().state, State::Stale(Component::Level));
        w.set_config(CONFIG);
        assert_eq!(w.effective().state, State::Valid);
    }

    #[test]
    fn autonomy_consent_narrow_or_neutral_flight_rules_stay_valid() {
        let w = world("rules-ok");
        w.consent();
        let rules = flight_rules::path(&w.repo);
        let mut edited = std::fs::read(&rules).expect("rules");
        edited.push(b'\n');
        std::fs::write(&rules, &edited).expect("edit");
        assert_eq!(w.effective().state, State::Valid, "a trailing newline");
        w.edit_rules(|rules| {
            for rule in rules.iter_mut() {
                rule["origin"]["date"] = json!("2030-01-01");
            }
        });
        assert_eq!(w.effective().state, State::Valid, "a re-dated origin");
        w.edit_rules(|rules| rules.push(json!({"id":"extra","class":"owner","text":"x","origin":{"date":"2026-12-04","source":"s"}})));
        assert_eq!(w.effective().state, State::Valid, "a non-floor owner rule");
        w.edit_rules(|rules| rules.retain(|r| r["id"] != "comment" && r["id"] != "extra"));
        assert_eq!(w.effective().state, State::Valid, "a removed director rule");
        std::fs::remove_file(&rules).expect("rm");
        assert_eq!(
            w.effective().state,
            State::Valid,
            "no file declares nothing"
        );
    }

    #[test]
    fn autonomy_consent_wider_flight_rules_grant_nothing_and_delete_nothing() {
        let w = world("rules-wide");
        w.consent();
        let path = w.consent_file();
        let before = std::fs::read(&path).expect("consent");
        let original = std::fs::read(flight_rules::path(&w.repo)).expect("rules");
        type Edit = Box<dyn Fn(&mut Vec<Value>)>;
        let widen: [Edit; 4] = [
            Box::new(|r| {
                r.push(json!({"id":"new","class":"director","text":"t","origin":{"date":"2026-12-04","source":"s"}}))
            }),
            Box::new(|r| {
                if let Some(rule) = r.iter_mut().find(|x| x["id"] == "comment") {
                    rule["text"] = json!("Comment on anything");
                }
            }),
            Box::new(|r| {
                if let Some(rule) = r.iter_mut().find(|x| x["id"] == "npm") {
                    rule["class"] = json!("director");
                }
            }),
            Box::new(|r| {
                if let Some(rule) = r.iter_mut().find(|x| x["id"] == "main") {
                    rule["text"] = json!("The director may change main");
                }
            }),
        ];
        for edit in widen {
            w.edit_rules(|rules| edit(rules));
            let done = reconcile(&w.repo, &w.home);
            assert_eq!(done.effective.state, State::Stale(Component::FlightRules));
            assert_eq!(done.effective.level, Mode::Off);
            assert!(path.exists());
            std::fs::write(flight_rules::path(&w.repo), &original).expect("restore");
            assert_eq!(w.effective().state, State::Valid);
        }
        assert_eq!(std::fs::read(&path).expect("still there"), before);
    }

    #[test]
    fn autonomy_consent_integration_branches_subset_valid_superset_stale() {
        let w = world("branches");
        w.consent();
        let method = r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"],"mergeMethod":"squash","delivery":"merge"}}"#;
        w.set_config(method);
        assert_eq!(
            w.effective().state,
            State::Valid,
            "method and delivery do not bind"
        );
        w.set_config(
            r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev","release"]}}"#,
        );
        let done = reconcile(&w.repo, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::Autonomy));
        assert!(done.detail.expect("detail").contains("release"));
        assert!(w.consent_file().exists());
        w.set_config(r#"{"autonomy":{"mode":"orchestrated","integrationBranches":[]}}"#);
        assert_eq!(
            w.effective().state,
            State::Valid,
            "fewer branches are narrower"
        );
    }

    #[test]
    fn autonomy_consent_known_reds_only_widening_grants_nothing() {
        let w = world("reds");
        w.consent();
        let path = w.consent_file();
        // A red that reaches the base after the consent widens it.
        w.push_reds("2030-01-01");
        let done = reconcile(&w.repo, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::KnownReds));
        assert!(done.detail.expect("detail").contains("CI/j"));
        assert!(path.exists());
        // Consenting again covers it; a later expiry is wider, an earlier one is not.
        w.consent();
        assert_eq!(w.effective().state, State::Valid);
        w.push_reds("2029-01-01");
        assert_eq!(w.effective().state, State::Valid, "a shorter expiry");
        w.push_reds("2031-01-01");
        assert_eq!(w.effective().state, State::Stale(Component::KnownReds));
        w.consent();
        w.set_config(CONFIG);
        git(&w.repo, &["commit", "-qam", "drop"]);
        git(&w.repo, &["push", "-q", "origin", "dev"]);
        assert_eq!(w.effective().state, State::Valid, "a removed red");
        assert!(path.exists());
    }

    #[test]
    fn autonomy_consent_another_remote_stays_stale_after_a_revert() {
        let w = world("remote");
        w.consent();
        let origin = w.root.join("origin.git");
        let other = w.root.join("other.git");
        git(&w.root, &["init", "--bare", "-q", "other.git"]);
        git(
            &w.repo,
            &["remote", "set-url", "origin", other.to_str().expect("utf8")],
        );
        let stale = w.effective();
        assert_eq!(stale.state, State::Stale(Component::Remote));
        let path = stale.consent_path.expect("path");
        assert!(path.exists(), "effective() does not delete");
        // A non-hook path deletes it; reverting the remote must not revive the consent.
        let done = reconcile(&w.repo, &w.home);
        assert!(done.deletion_error.is_none());
        assert!(!path.exists());
        git(
            &w.repo,
            &[
                "remote",
                "set-url",
                "origin",
                origin.to_str().expect("utf8"),
            ],
        );
        assert_eq!(w.effective().state, State::Missing);
    }

    #[test]
    fn autonomy_consent_another_checkout_is_stale() {
        let w = world("checkout");
        w.consent();
        let moved = w.root.join("moved");
        std::fs::rename(&w.repo, &moved).expect("move the checkout");
        let e = effective(&moved, &w.home);
        // The common dir moved with it: the consent no longer matches that repo at all.
        assert_ne!(e.state, State::Valid);
        assert_eq!(e.level, Mode::Off);
    }

    #[test]
    fn autonomy_consent_no_origin_is_missing_and_refuses() {
        let w = world("noorigin");
        w.consent();
        git(&w.repo, &["remote", "remove", "origin"]);
        assert_eq!(w.effective().state, State::Missing);
        assert!(matches!(prepare(&w.repo), Err(PrepareError::NoOrigin)));
    }

    #[cfg(unix)]
    #[test]
    fn autonomy_consent_reconcile_deletes_and_a_failed_delete_stays_stale_with_an_error() {
        let w = world("delete");
        w.consent();
        let path = w.consent_file();
        std::fs::write(&path, "not json").expect("corrupt");
        // Make the deletion impossible: the directory is read-only.
        let dir = path.parent().expect("dir").to_path_buf();
        let mut ro = std::fs::metadata(&dir).expect("meta").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut ro, 0o500);
        std::fs::set_permissions(&dir, ro).expect("ro");
        let blocked = reconcile(&w.repo, &w.home);
        let mut rw = std::fs::metadata(&dir).expect("meta").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut rw, 0o700);
        std::fs::set_permissions(&dir, rw).expect("rw");
        if blocked.deletion_error.is_some() {
            assert_eq!(blocked.effective.state, State::Stale(Component::File));
            assert!(path.exists());
            assert_eq!(w.effective().level, Mode::Off);
        }
        let done = reconcile(&w.repo, &w.home);
        assert!(done.deletion_error.is_none());
        assert!(!path.exists());
        assert_eq!(w.effective().state, State::Missing);
    }

    #[test]
    fn autonomy_consent_legacy_file_is_stale_version_never_deleted_and_consent_removes_it() {
        let w = world("legacy");
        let id = identity(&w.repo).expect("identity");
        let dir = consent_dir(&w.home, &id.repo_id());
        std::fs::create_dir_all(&dir).expect("dir");
        let legacy = dir.join(LEGACY_CONSENT_FILE);
        let body = json!({"v":1,"repo":{"commonDir":id.common_dir,"remote":id.remote},"level":"orchestrated"});
        std::fs::write(&legacy, body.to_string()).expect("legacy");
        let done = reconcile(&w.repo, &w.home);
        assert_eq!(done.effective.state, State::Stale(Component::Version));
        assert_eq!(done.effective.consent_path, None);
        assert!(done.deletion_error.is_none());
        assert!(legacy.exists());
        w.consent();
        assert!(!legacy.exists(), "consent removes the v1 file");
        assert_eq!(w.effective().state, State::Valid);
    }

    #[test]
    fn autonomy_consent_legacy_file_under_another_remote_is_found_and_revoke_removes_both() {
        let w = world("legacy-remote");
        let id = identity(&w.repo).expect("identity");
        let old = store_root(&w.home).join("0123456789abcdef");
        std::fs::create_dir_all(&old).expect("dir");
        let legacy = old.join(LEGACY_CONSENT_FILE);
        let body = json!({"v":1,"repo":{"commonDir":id.common_dir,"remote":"x/y/z"},"level":"orchestrated"});
        std::fs::write(&legacy, body.to_string()).expect("legacy");
        assert_eq!(w.effective().state, State::Stale(Component::Version));
        w.consent();
        assert!(
            !legacy.exists(),
            "consent removes the legacy file found by common dir"
        );
        std::fs::write(&legacy, body.to_string()).expect("legacy again");
        let removed = revoke(&w.repo, &w.home).expect("revokes");
        assert_eq!(removed.len(), 2, "{removed:?}");
        assert!(!legacy.exists());
        assert_eq!(w.effective().state, State::Missing);
        assert!(revoke(&w.repo, &w.home).expect("again").is_empty());
    }

    #[test]
    fn autonomy_consent_prepare_refuses_a_linked_worktree_and_bad_inputs() {
        let w = world("prepare");
        let linked = w.linked("feat");
        match prepare(&linked) {
            Err(PrepareError::LinkedWorktree { main_checkout }) => {
                assert_eq!(main_checkout, w.repo);
            }
            other => panic!("expected LinkedWorktree, got {other:?}"),
        }
        w.set_config(r#"{"autonomy":{"mode":"off"}}"#);
        assert!(matches!(
            prepare(&w.repo),
            Err(PrepareError::NothingToConsent)
        ));
        w.set_config(r#"{"autonomy":{"mode":"orchestrated"}}"#);
        assert!(matches!(
            prepare(&w.repo),
            Err(PrepareError::NoIntegrationBranch)
        ));
        w.set_config(r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["main"]}}"#);
        assert!(matches!(prepare(&w.repo), Err(PrepareError::Config(_))));
        w.set_config(CONFIG);
        std::fs::remove_file(flight_rules::path(&w.repo)).expect("rm");
        assert!(matches!(
            prepare(&w.repo),
            Err(PrepareError::FlightRules(FlightRulesError::Missing))
        ));
    }

    #[test]
    fn autonomy_consent_default_branch_is_rejected() {
        let w = world("default");
        let prepared = prepare(&w.repo).expect("prepares");
        assert!(prepared.integration_is_default("dev"));
        assert!(!prepared.integration_is_default("main"));
    }
}
