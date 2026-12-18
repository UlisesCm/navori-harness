//! The consent of a repo to autonomy, stored outside the work tree at
//! `~/.navori/autonomy/<repoId>/consent.json`.
//!
//! The store is keyed by the git common directory and the `origin` remote, so worktrees share it
//! and a second clone or a fork does not inherit it. The file also keeps the consented remote and
//! the main checkout, and the hashes of `autonomy`, of the `knownReds` read from the base branches,
//! of the flight rules and of the binary.
//!
//! [`effective`] is pure: it never writes, so a hook can call it. A stale consent is deleted only
//! by [`reconcile`], which the non-hook paths (`autonomy status`, `merge`, `director`, `render`,
//! `doctor`) run. If the deletion fails the consent stays stale and the error is reported.

use crate::platform::fsmeta::DirBuilderModeExt as _;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use super::flight_rules::{self, FlightRules, FlightRulesError};
use super::{
    Autonomy, AutonomyError, IdentityError, Mode, RepoIdentity, hash_autonomy, hash_known_reds,
    identity, known_reds_of_base, sha256_hex, store_root,
};
use crate::atomic;
use crate::contain::Scope;

/// File name inside the repo's store directory.
pub const CONSENT_FILE: &str = "consent.json";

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
    /// The `autonomy` subtree changed.
    Autonomy,
    /// The `knownReds` of a base branch changed.
    KnownReds,
    /// `.navori/flight-rules.json` changed.
    FlightRules,
    /// The navori binary changed (a reinstall).
    Binary,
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
            Self::Binary => "binary",
            Self::File => "file",
        }
    }
}

/// Whether the repo's consent grants anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Every component matches.
    Valid,
    /// There is no consent (or no identity to look one up).
    Missing,
    /// There is one and a component no longer matches: nothing is granted.
    Stale(Component),
}

/// The effective autonomy of a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// The level that applies: the consented level when valid, `off` otherwise.
    pub level: Mode,
    /// The state of the consent.
    pub state: State,
    /// The `consent.json` a stale state should delete.
    pub consent_path: Option<PathBuf>,
}

impl Effective {
    fn off(state: State, consent_path: Option<PathBuf>) -> Self {
        Self {
            level: Mode::Off,
            state,
            consent_path,
        }
    }
}

/// The four hashes a consent binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashes {
    /// The `autonomy` subtree without `knownReds`.
    pub autonomy: String,
    /// The `knownReds` of each integration branch, read from `origin/<branch>`.
    pub known_reds: String,
    /// The bytes of `.navori/flight-rules.json`.
    pub flight_rules: String,
    /// The navori binary.
    pub binary: String,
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
    /// The bound hashes.
    pub hashes: Hashes,
    /// RFC 3339 time of the consent.
    pub at: String,
}

impl Consent {
    fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "repo": { "commonDir": self.common_dir, "remote": self.remote },
            "level": self.level.as_str(),
            "directorCheckout": self.director_checkout,
            "hashes": {
                "autonomy": self.hashes.autonomy,
                "knownReds": self.hashes.known_reds,
                "flightRules": self.hashes.flight_rules,
                "binary": self.hashes.binary,
            },
            "at": self.at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value.get("v") != Some(&json!(1)) {
            return None;
        }
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let repo = value.get("repo")?;
        let hashes = value.get("hashes")?;
        Some(Self {
            common_dir: text(repo, "commonDir")?,
            remote: text(repo, "remote")?,
            level: match value.get("level")?.as_str()? {
                "routine" => Mode::Routine,
                "orchestrated" => Mode::Orchestrated,
                _ => return None,
            },
            director_checkout: text(value, "directorCheckout")?,
            hashes: Hashes {
                autonomy: text(hashes, "autonomy")?,
                known_reds: text(hashes, "knownReds")?,
                flight_rules: text(hashes, "flightRules")?,
                binary: text(hashes, "binary")?,
            },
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

/// The consent that belongs to this repo: its own file, or, when the remote changed, the file
/// stored under the old remote for the same common directory (so the change is a `Stale`, not a
/// silent `Missing` that a revert would bring back).
fn locate(home: &Path, id: &RepoIdentity) -> Option<PathBuf> {
    let own = consent_path(home, id);
    if own.exists() {
        return Some(own);
    }
    let root = store_root(home);
    let common = id.common_dir.to_string_lossy();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path().join(CONSENT_FILE)))
        .collect();
    dirs.sort();
    dirs.into_iter().find(|path| {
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

fn binary_hash(exe: &Path) -> String {
    std::fs::read(exe).map_or_else(|_| "unreadable".to_owned(), |bytes| sha256_hex(&bytes))
}

fn flight_hash(checkout: &Path) -> String {
    flight_rules::read_bytes(checkout).map_or_else(|_| "absent".to_owned(), |b| sha256_hex(&b))
}

fn current_hashes(checkout: &Path, autonomy: &Autonomy, exe: &Path) -> Hashes {
    let by_branch: BTreeMap<String, _> = autonomy
        .integration_branches
        .iter()
        .map(|branch| (branch.clone(), known_reds_of_base(checkout, branch)))
        .collect();
    Hashes {
        autonomy: hash_autonomy(autonomy),
        known_reds: hash_known_reds(&by_branch),
        flight_rules: flight_hash(checkout),
        binary: binary_hash(exe),
    }
}

/// The effective autonomy of `checkout`. Pure: it reads and never writes, so a hook may call it.
/// Any observed difference gives `Stale(component)` and grants nothing.
#[must_use]
pub fn effective(checkout: &Path, home: &Path, exe: &Path) -> Effective {
    let Ok(id) = identity(checkout) else {
        return Effective::off(State::Missing, None);
    };
    let Some(path) = locate(home, &id) else {
        return Effective::off(State::Missing, None);
    };
    let stale = |component| Effective::off(State::Stale(component), Some(path.clone()));
    let Some(consent) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| Consent::from_json(&value))
    else {
        return stale(Component::File);
    };
    let config = super::read(checkout);
    let mode = config
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map_or(Mode::Off, |a| a.mode);
    if mode < consent.level {
        return stale(Component::Level);
    }
    if consent.remote != id.remote {
        return stale(Component::Remote);
    }
    if Path::new(&consent.common_dir) != id.common_dir {
        return stale(Component::CommonDir);
    }
    if Path::new(&consent.director_checkout) != id.main_checkout {
        return stale(Component::Checkout);
    }
    let Ok(Some(autonomy)) = config else {
        return stale(Component::Autonomy);
    };
    let now = current_hashes(checkout, &autonomy, exe);
    let component = if now.autonomy != consent.hashes.autonomy {
        Some(Component::Autonomy)
    } else if now.known_reds != consent.hashes.known_reds {
        Some(Component::KnownReds)
    } else if now.flight_rules != consent.hashes.flight_rules {
        Some(Component::FlightRules)
    } else if now.binary != consent.hashes.binary {
        Some(Component::Binary)
    } else {
        None
    };
    component.map_or(
        Effective {
            level: consent.level,
            state: State::Valid,
            consent_path: Some(path.clone()),
        },
        stale,
    )
}

/// An [`Effective`] after a non-hook path acted on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciled {
    /// What [`effective`] said; a stale consent stays stale for this call.
    pub effective: Effective,
    /// Set when a stale consent could not be deleted: the path must report it as an error.
    pub deletion_error: Option<String>,
}

/// [`effective`], plus the deletion of a stale consent. Only non-hook paths may call it. A failed
/// deletion is returned, never hidden, and the consent keeps granting nothing.
#[must_use]
pub fn reconcile(checkout: &Path, home: &Path, exe: &Path) -> Reconciled {
    let effective = effective(checkout, home, exe);
    let mut deletion_error = None;
    if let (State::Stale(_), Some(path)) = (effective.state, &effective.consent_path)
        && let Err(error) = crate::fs_write::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        deletion_error = Some(format!("cannot delete {}: {error}", path.display()));
    }
    Reconciled {
        effective,
        deletion_error,
    }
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

    /// The consent this would store, hashing the state as it is now.
    #[must_use]
    pub fn consent(&self, exe: &Path, at: &str) -> Consent {
        Consent {
            common_dir: self.identity.common_dir.to_string_lossy().into_owned(),
            remote: self.identity.remote.clone(),
            level: self.autonomy.mode,
            director_checkout: self.identity.main_checkout.to_string_lossy().into_owned(),
            hashes: current_hashes(&self.checkout, &self.autonomy, exe),
            at: at.to_owned(),
        }
    }

    /// Writes the consent into the store, atomically, replacing a previous one.
    ///
    /// # Errors
    /// Any I/O failure.
    pub fn commit(&self, home: &Path, exe: &Path, at: &str) -> std::io::Result<PathBuf> {
        let consent = self.consent(exe, at);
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

    /// A scratch world: HOME, a main checkout with `origin/dev`, a fake binary and valid files.
    struct World {
        root: PathBuf,
        home: PathBuf,
        repo: PathBuf,
        exe: PathBuf,
    }

    const CONFIG: &str = r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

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
        let exe = root.join("navori-bin");
        std::fs::write(&exe, b"binary-v1").expect("exe");
        World {
            root,
            home,
            repo,
            exe,
        }
    }

    impl World {
        fn consent(&self) {
            let prepared = prepare(&self.repo).expect("prepares");
            prepared
                .commit(&self.home, &self.exe, "2026-12-04T00:00:00Z")
                .expect("writes");
        }

        fn effective(&self) -> Effective {
            effective(&self.repo, &self.home, &self.exe)
        }

        fn set_config(&self, text: &str) {
            std::fs::write(self.repo.join("navori.config.json"), text).expect("config");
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
    fn autonomy_consent_each_changed_hash_is_stale_and_effective_writes_nothing() {
        let w = world("hashes");
        w.consent();
        let path = w.effective().consent_path.expect("path");
        let before = std::fs::read(&path).expect("consent");

        // Binary (a reinstall).
        std::fs::write(&w.exe, b"binary-v2").expect("exe");
        assert_eq!(w.effective().state, State::Stale(Component::Binary));
        std::fs::write(&w.exe, b"binary-v1").expect("exe");
        assert_eq!(w.effective().state, State::Valid);

        // Flight rules.
        let rules = flight_rules::path(&w.repo);
        let original = std::fs::read(&rules).expect("rules");
        let mut edited = original.clone();
        edited.push(b'\n');
        std::fs::write(&rules, &edited).expect("edit");
        assert_eq!(w.effective().state, State::Stale(Component::FlightRules));
        std::fs::write(&rules, &original).expect("restore");

        // The autonomy subtree (the method), and a raised level.
        w.set_config(r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"],"mergeMethod":"squash"}}"#);
        assert_eq!(w.effective().state, State::Stale(Component::Autonomy));

        // knownReds are read from the base branch, not from the checkout.
        w.set_config(CONFIG);
        assert_eq!(w.effective().state, State::Valid);
        let with_red = r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"],
            "knownReds":[{"workflow":"CI","job":"j","issue":1,"expires":"2030-01-01"}]}}"#;
        w.set_config(with_red);
        assert_eq!(
            w.effective().state,
            State::Valid,
            "the checkout copy does not count"
        );
        git(&w.repo, &["commit", "-qam", "red"]);
        git(&w.repo, &["push", "-q", "origin", "dev"]);
        assert_eq!(w.effective().state, State::Stale(Component::KnownReds));

        assert_eq!(std::fs::read(&path).expect("still there"), before);
    }

    #[test]
    fn autonomy_consent_lower_level_or_missing_key_is_stale() {
        let w = world("level");
        w.consent();
        w.set_config(r#"{"autonomy":{"mode":"routine","integrationBranches":["dev"]}}"#);
        assert_eq!(w.effective().state, State::Stale(Component::Level));
        assert_eq!(w.effective().level, Mode::Off);
        w.set_config("{}");
        assert_eq!(w.effective().state, State::Stale(Component::Level));
        w.set_config("not json");
        assert_eq!(w.effective().state, State::Stale(Component::Level));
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
        let done = reconcile(&w.repo, &w.home, &w.exe);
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
        let e = effective(&moved, &w.home, &w.exe);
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
        let path = w.effective().consent_path.expect("path");
        std::fs::write(&w.exe, b"binary-v2").expect("exe");
        // Make the deletion impossible: the directory is read-only.
        let dir = path.parent().expect("dir").to_path_buf();
        let mut ro = std::fs::metadata(&dir).expect("meta").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut ro, 0o500);
        std::fs::set_permissions(&dir, ro).expect("ro");
        let blocked = reconcile(&w.repo, &w.home, &w.exe);
        let mut rw = std::fs::metadata(&dir).expect("meta").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut rw, 0o700);
        std::fs::set_permissions(&dir, rw).expect("rw");
        if blocked.deletion_error.is_some() {
            assert_eq!(blocked.effective.state, State::Stale(Component::Binary));
            assert!(path.exists());
            assert_eq!(w.effective().level, Mode::Off);
        }
        let done = reconcile(&w.repo, &w.home, &w.exe);
        assert!(done.deletion_error.is_none());
        assert!(!path.exists());
        assert_eq!(w.effective().state, State::Missing);
    }

    #[test]
    fn autonomy_consent_prepare_refuses_a_linked_worktree_and_bad_inputs() {
        let w = world("prepare");
        let linked = w.root.join("linked");
        git(
            &w.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat",
                linked.to_str().expect("utf8"),
            ],
        );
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
