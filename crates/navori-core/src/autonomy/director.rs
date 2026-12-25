//! The director role: the main checkout recorded at consent plus a session lease.
//!
//! The lease lives in `~/.navori/autonomy/<repoId>/director.lease` as
//! `{session, engine, checkout, renewedAt}`. While it is live (renewed within [`LEASE_TTL_SECS`]) a
//! second session in the main checkout is refused as director. `merge` and `director log` need the
//! checkout and a live lease of the calling session; they renew it, they never take it. Writes go
//! under the same lock as the decision log. After `/clear` the session id changes, so the old
//! lease blocks until it expires.
//!
//! This is a seatbelt: a session that exports the director's session id passes.

use crate::fs_write::OpenWrite as _;
use std::fmt;
use std::path::Path;
use std::str::FromStr as _;

use serde_json::{Value, json};

use super::decisions::{DecisionError, SECOND_REVIEW, Signer, locked};
use super::flight_rules::{Class, FlightRules};
use super::github::{Check, CheckState, PrState, PrSummary, closing_issues};
use super::merge::{ReceiptState, ReviewState, Worktree};
use crate::atomic;
use crate::contain::Scope;
use crate::lockfile::LockOptions;

/// Name of the lease inside the repo's store directory.
pub const LEASE_FILE: &str = "director.lease";

/// A lease not renewed for this long is expired.
pub const LEASE_TTL_SECS: i64 = 30 * 60;

/// How far past `now` a `renewedAt` may be (clock skew between sessions) and still count as live.
pub const LEASE_FUTURE_SKEW_SECS: i64 = 5 * 60;

/// The calling session, as the engine exports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// `claude` or `pi`.
    pub engine: &'static str,
    /// The session id.
    pub id: String,
}

impl Session {
    /// `CLAUDE_CODE_SESSION_ID` or `PI_SESSION_ID`, in that order; `None` when neither is set.
    #[must_use]
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let known = |name: &str| get(name).filter(|value| !value.trim().is_empty());
        known("CLAUDE_CODE_SESSION_ID")
            .map(|id| Self {
                engine: "claude",
                id,
            })
            .or_else(|| known("PI_SESSION_ID").map(|id| Self { engine: "pi", id }))
    }
}

/// The stored lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The session id that holds it.
    pub session: String,
    /// The engine of that session.
    pub engine: String,
    /// The director checkout.
    pub checkout: String,
    /// RFC 3339 time of the last renewal.
    pub renewed_at: String,
}

impl Lease {
    fn to_json(&self) -> Value {
        json!({
            "session": self.session,
            "engine": self.engine,
            "checkout": self.checkout,
            "renewedAt": self.renewed_at,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            session: text("session")?,
            engine: text("engine")?,
            checkout: text("checkout")?,
            renewed_at: text("renewedAt")?,
        })
    }

    /// Whether it was renewed within the TTL of `now`. An unreadable time is not live, and neither
    /// is one more than [`LEASE_FUTURE_SKEW_SECS`] ahead of `now` (it would never expire).
    #[must_use]
    pub fn is_live(&self, now: jiff::Timestamp) -> bool {
        jiff::Timestamp::from_str(&self.renewed_at)
            .ok()
            .is_some_and(|at| {
                let age = now.as_second() - at.as_second();
                (-LEASE_FUTURE_SKEW_SECS..LEASE_TTL_SECS).contains(&age)
            })
    }

    /// Whether the time is readable but more than [`LEASE_FUTURE_SKEW_SECS`] ahead of `now`.
    #[must_use]
    pub fn is_future_dated(&self, now: jiff::Timestamp) -> bool {
        jiff::Timestamp::from_str(&self.renewed_at)
            .ok()
            .is_some_and(|at| at.as_second() - now.as_second() > LEASE_FUTURE_SKEW_SECS)
    }
}

/// What the lease says about the calling session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseState {
    /// No lease, or an expired or unreadable one.
    None,
    /// A live lease of this session in this checkout.
    Mine(Lease),
    /// A live lease of another session.
    Foreign(Lease),
}

/// The lease file of a repo store, when it holds a well-formed lease.
#[must_use]
pub fn read(dir: &Path) -> Option<Lease> {
    let bytes = std::fs::read(dir.join(LEASE_FILE)).ok()?;
    Lease::from_json(&serde_json::from_slice::<Value>(&bytes).ok()?)
}

/// The lease file when it is dated in the future beyond the skew, so [`state`] ignores it.
#[must_use]
pub fn read_future_dated(dir: &Path) -> Option<Lease> {
    read(dir).filter(|lease| lease.is_future_dated(jiff::Timestamp::now()))
}

/// The state of the lease for `session` in `checkout` at `now`.
#[must_use]
pub fn state(dir: &Path, session: &Session, checkout: &str, now: jiff::Timestamp) -> LeaseState {
    match read(dir) {
        Some(lease) if lease.is_live(now) => {
            if lease.session == session.id
                && lease.engine == session.engine
                && lease.checkout == checkout
            {
                LeaseState::Mine(lease)
            } else {
                LeaseState::Foreign(lease)
            }
        }
        _ => LeaseState::None,
    }
}

/// The lease file, strictly: a missing file is `None`, but a file that cannot be read or parsed (or
/// whose time is not a time) is an error. A damaged lease may hide a live one, so taking the role
/// over it is refused until the owner releases it.
fn read_strict(dir: &Path) -> Result<Option<Lease>, LeaseError> {
    let bytes = match std::fs::read(dir.join(LEASE_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(LeaseError::Store(format!(
                "the director lease cannot be read ({error}): the owner releases it with `navori director release`"
            )));
        }
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| Lease::from_json(&value))
        .filter(|lease| jiff::Timestamp::from_str(&lease.renewed_at).is_ok())
        .map(Some)
        .ok_or_else(|| {
            LeaseError::Store(
                "the director lease is damaged: the owner releases it with `navori director release`"
                    .to_owned(),
            )
        })
}

/// Why a lease was not written.
#[derive(Debug)]
pub enum LeaseError {
    /// Another session holds a live lease.
    Foreign(Lease),
    /// The store could not be locked or written.
    Store(String),
}

impl fmt::Display for LeaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Foreign(lease) => write!(
                f,
                "there is already a director (session {}, {})",
                lease.session, lease.engine
            ),
            Self::Store(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for LeaseError {}

fn write_lease(dir: &Path, lease: &Lease) -> Result<(), LeaseError> {
    let text = serde_json::to_string_pretty(&lease.to_json())
        .map_err(|error| LeaseError::Store(error.to_string()))?;
    atomic::write_file_atomic(
        &Scope::Unscoped("git common dir director state"),
        &dir.join(LEASE_FILE),
        format!("{text}\n").as_bytes(),
    )
    .map_err(|error| LeaseError::Store(format!("cannot write the director lease: {error}")))
}

fn store_error(error: &DecisionError) -> LeaseError {
    LeaseError::Store(error.to_string())
}

/// Takes the lease for `session`, or renews it when it already holds it. Refused while another
/// session's lease is live.
///
/// # Errors
/// [`LeaseError::Foreign`] with the holder; [`LeaseError::Store`] when the store fails.
pub fn acquire(
    dir: &Path,
    session: &Session,
    checkout: &str,
    now: jiff::Timestamp,
) -> Result<Lease, LeaseError> {
    locked(dir, LockOptions::default(), || {
        read_strict(dir)?;
        if let LeaseState::Foreign(lease) = state(dir, session, checkout, now) {
            return Err(LeaseError::Foreign(lease));
        }
        let lease = Lease {
            session: session.id.clone(),
            engine: session.engine.to_owned(),
            checkout: checkout.to_owned(),
            renewed_at: now.to_string(),
        };
        write_lease(dir, &lease)?;
        Ok(lease)
    })
    .map_err(|error| store_error(&error))?
}

/// [`acquire`] at the current instant.
///
/// # Errors
/// As [`acquire`].
pub fn take(dir: &Path, session: &Session, checkout: &str) -> Result<Lease, LeaseError> {
    acquire(dir, session, checkout, jiff::Timestamp::now())
}

/// Renews the live lease of `session`: the new time replaces the old one. Anything but its own
/// live lease is refused, so a renewal never takes the role.
///
/// # Errors
/// [`LeaseError::Foreign`] when another session holds it; [`LeaseError::Store`] when there is
/// none or the store fails.
pub fn renew(
    dir: &Path,
    session: &Session,
    checkout: &str,
    now: jiff::Timestamp,
) -> Result<Lease, LeaseError> {
    locked(dir, LockOptions::default(), || {
        match state(dir, session, checkout, now) {
            LeaseState::Mine(mut lease) => {
                lease.renewed_at = now.to_string();
                write_lease(dir, &lease)?;
                Ok(lease)
            }
            LeaseState::Foreign(lease) => Err(LeaseError::Foreign(lease)),
            LeaseState::None => Err(LeaseError::Store(
                "there is no live director lease for this session".to_owned(),
            )),
        }
    })
    .map_err(|error| store_error(&error))?
}

/// Why `director log` refuses an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogError {
    /// The rule id is not in the flight rules (and is not `second-review`).
    UnknownRule(String),
    /// A class (c) rule: only the owner decides it, so it goes to the queue.
    OwnerRule(String),
    /// No decision text.
    NoDecision,
    /// A class (a) decision is logged with its evidence.
    NoEvidence,
    /// A second review names the PR and the sha it covers.
    SecondReviewTarget,
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRule(id) => write!(f, "{id} is not a rule of .navori/flight-rules.json"),
            Self::OwnerRule(id) => write!(
                f,
                "{id} is a class (c) rule: only the owner decides it, so it goes to the queue, not to the log"
            ),
            Self::NoDecision => write!(f, "--decision is required"),
            Self::NoEvidence => {
                write!(f, "at least one --evidence (url, path or hash) is required")
            }
            Self::SecondReviewTarget => write!(
                f,
                "a second-review entry needs --pr <number> and --sha <40 or 64 hex digits>"
            ),
        }
    }
}

impl std::error::Error for LogError {}

fn is_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Validates a `director log` entry against the flight rules: the rule must be class (a) (or the
/// reserved [`SECOND_REVIEW`](super::decisions::SECOND_REVIEW)), and it carries its evidence.
///
/// # Errors
/// [`LogError`] naming what is wrong.
pub fn validate_log(
    rules: &FlightRules,
    rule: &str,
    decision: &str,
    evidence: &[String],
    pr: Option<u64>,
    sha: Option<&str>,
) -> Result<(), LogError> {
    if rule == SECOND_REVIEW {
        if pr.is_none() || !sha.is_some_and(is_sha) {
            return Err(LogError::SecondReviewTarget);
        }
    } else {
        match rules.rules.iter().find(|r| r.id == rule) {
            None => return Err(LogError::UnknownRule(rule.to_owned())),
            Some(found) if found.class == Class::Owner => {
                return Err(LogError::OwnerRule(rule.to_owned()));
            }
            Some(_) => {}
        }
    }
    if decision.trim().is_empty() {
        return Err(LogError::NoDecision);
    }
    if evidence.iter().all(|item| item.trim().is_empty()) {
        return Err(LogError::NoEvidence);
    }
    Ok(())
}

/// Deletes the lease: the owner's way out after a `/clear` or a lost session. The caller checks
/// for a terminal first. A missing lease is not an error. Returns whether one was removed.
///
/// # Errors
/// [`LeaseError::Store`] when the store cannot be locked or the file cannot be removed.
pub fn release(dir: &Path) -> Result<bool, LeaseError> {
    locked(
        dir,
        LockOptions::default(),
        || match crate::fs_write::remove_file(dir.join(LEASE_FILE)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(LeaseError::Store(format!(
                "cannot remove the director lease: {error}"
            ))),
        },
    )
    .map_err(|error| store_error(&error))?
}

// ---------------------------------------------------------------------------------------------
// Queue of class (c) decisions
// ---------------------------------------------------------------------------------------------

/// Name of the queue directory inside the repo's store directory.
pub const QUEUE_DIR: &str = "queue";

/// How a queued decision was closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The option the owner chose.
    pub choice: String,
    /// RFC 3339 time.
    pub at: String,
}

/// One decision waiting for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    /// `q0001`, `q0002`...
    pub id: String,
    /// The class (c) flight rule that sent it here.
    pub rule: String,
    /// What has to be decided.
    pub title: String,
    /// The options, at least two.
    pub options: Vec<String>,
    /// The director's recommendation, one of the options.
    pub recommend: String,
    /// Why that one.
    pub why: String,
    /// RFC 3339 time it was queued.
    pub created_at: String,
    /// Who queued it.
    pub signer: Signer,
    /// Set once the owner resolved it.
    pub resolution: Option<Resolution>,
}

impl QueueItem {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "v": 1,
            "id": self.id,
            "rule": self.rule,
            "title": self.title,
            "options": self.options,
            "recommend": self.recommend,
            "why": self.why,
            "createdAt": self.created_at,
            "signer": {
                "engine": self.signer.engine,
                "session": self.signer.session,
                "checkout": self.signer.checkout,
            },
        });
        if let Some(resolution) = &self.resolution {
            value["resolution"] = json!({ "choice": resolution.choice, "at": resolution.at });
        }
        value
    }

    fn from_json(value: &Value) -> Option<Self> {
        if value.get("v").and_then(Value::as_u64) != Some(1) {
            return None;
        }
        let text =
            |parent: &Value, key: &str| parent.get(key).and_then(Value::as_str).map(str::to_owned);
        let signer = value.get("signer")?;
        let options = value
            .get("options")?
            .as_array()?
            .iter()
            .map(|option| option.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let resolution = match value.get("resolution") {
            None => None,
            Some(found) => Some(Resolution {
                choice: text(found, "choice")?,
                at: text(found, "at")?,
            }),
        };
        Some(Self {
            id: text(value, "id")?,
            rule: text(value, "rule")?,
            title: text(value, "title")?,
            options,
            recommend: text(value, "recommend")?,
            why: text(value, "why")?,
            created_at: text(value, "createdAt")?,
            signer: Signer {
                engine: text(signer, "engine")?,
                session: text(signer, "session")?,
                checkout: text(signer, "checkout")?,
            },
            resolution,
        })
    }

    /// Whether the owner has not decided it yet.
    #[must_use]
    pub const fn is_pending(&self) -> bool {
        self.resolution.is_none()
    }
}

/// What the director sends to the queue.
#[derive(Debug, Clone, Copy)]
pub struct NewItem<'a> {
    /// The class (c) rule.
    pub rule: &'a str,
    /// What has to be decided.
    pub title: &'a str,
    /// The options.
    pub options: &'a [String],
    /// The recommended option.
    pub recommend: &'a str,
    /// The reason.
    pub why: &'a str,
}

/// Why the queue refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError {
    /// The rule is not in the flight rules.
    UnknownRule(String),
    /// A class (a) rule: the director decides it and logs it.
    DirectorRule(String),
    /// A required text is empty.
    Empty(&'static str),
    /// Fewer than two distinct options.
    Options,
    /// The recommendation is not one of the options.
    Recommend(String),
    /// Not an id of this queue.
    BadId(String),
    /// No such item.
    NotFound(String),
    /// Already resolved.
    Resolved(String),
    /// The choice is not one of the options.
    Choice(String, String),
    /// A queue file that cannot be trusted: nothing is listed or resolved past it.
    Corrupt(String, String),
    /// The store failed.
    Store(String),
}

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRule(id) => write!(f, "{id} is not a rule of .navori/flight-rules.json"),
            Self::DirectorRule(id) => write!(
                f,
                "{id} is a class (a) rule: the director decides it and logs it with `navori director log`"
            ),
            Self::Empty(what) => write!(f, "--{what} is required"),
            Self::Options => write!(f, "at least two different --option values are required"),
            Self::Recommend(choice) => {
                write!(f, "--recommend {choice} is not one of the --option values")
            }
            Self::BadId(id) => write!(f, "{id} is not a queue id"),
            Self::NotFound(id) => write!(f, "there is no queued decision {id}"),
            Self::Resolved(id) => write!(f, "{id} is already resolved"),
            Self::Choice(id, choice) => {
                write!(f, "{choice} is not one of the options of {id}")
            }
            Self::Corrupt(file, why) => write!(f, "queue file {file} cannot be trusted: {why}"),
            Self::Store(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for QueueError {}

fn queue_store_error(error: &DecisionError) -> QueueError {
    QueueError::Store(error.to_string())
}

/// `q` followed by digits.
fn is_queue_id(id: &str) -> bool {
    id.len() > 1
        && id.len() <= 12
        && id.starts_with('q')
        && id[1..].bytes().all(|b| b.is_ascii_digit())
}

fn read_item(dir: &Path, id: &str) -> Result<QueueItem, QueueError> {
    let file = format!("{id}.json");
    let corrupt = |why: &str| QueueError::Corrupt(file.clone(), why.to_owned());
    let bytes = match std::fs::read(dir.join(QUEUE_DIR).join(&file)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(QueueError::NotFound(id.to_owned()));
        }
        Err(error) => return Err(corrupt(&error.to_string())),
    };
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| corrupt(&error.to_string()))?;
    let item = QueueItem::from_json(&value).ok_or_else(|| corrupt("not a queue item"))?;
    if item.id != id {
        return Err(corrupt("its id is not its file name"));
    }
    Ok(item)
}

fn write_item(dir: &Path, item: &QueueItem) -> Result<(), QueueError> {
    let text = serde_json::to_string_pretty(&item.to_json())
        .map_err(|error| QueueError::Store(error.to_string()))?;
    atomic::write_file_atomic(
        &Scope::Unscoped("git common dir director state"),
        &dir.join(QUEUE_DIR).join(format!("{}.json", item.id)),
        format!("{text}\n").as_bytes(),
    )
    .map_err(|error| QueueError::Store(format!("cannot write the queue: {error}")))
}

fn queue_ids(dir: &Path) -> Result<Vec<String>, QueueError> {
    let entries = match std::fs::read_dir(dir.join(QUEUE_DIR)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(QueueError::Store(format!("cannot read the queue: {error}"))),
    };
    let mut ids = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| QueueError::Store(format!("cannot read the queue: {error}")))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_suffix(".json").filter(|id| is_queue_id(id)) {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    Ok(ids)
}

/// Queues a class (c) decision for the owner. The id is the next free one, chosen under the store
/// lock, and the file is written atomically.
///
/// # Errors
/// [`QueueError`] naming what is wrong; nothing is written then.
pub fn queue_add(
    dir: &Path,
    rules: &FlightRules,
    new: &NewItem<'_>,
    signer: &Signer,
    now: &str,
) -> Result<QueueItem, QueueError> {
    match rules.rules.iter().find(|rule| rule.id == new.rule) {
        None => return Err(QueueError::UnknownRule(new.rule.to_owned())),
        Some(found) if found.class != Class::Owner => {
            return Err(QueueError::DirectorRule(new.rule.to_owned()));
        }
        Some(_) => {}
    }
    for (name, value) in [("title", new.title), ("why", new.why)] {
        if value.trim().is_empty() {
            return Err(QueueError::Empty(name));
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for option in new.options.iter().map(String::as_str) {
        if option.trim().is_empty() {
            return Err(QueueError::Options);
        }
        if !seen.contains(&option) {
            seen.push(option);
        }
    }
    if seen.len() < 2 || seen.len() != new.options.len() {
        return Err(QueueError::Options);
    }
    if !seen.contains(&new.recommend) {
        return Err(QueueError::Recommend(new.recommend.to_owned()));
    }
    locked(dir, LockOptions::default(), || {
        crate::fs_write::create_dir_all(dir.join(QUEUE_DIR))
            .map_err(|error| QueueError::Store(format!("cannot create the queue: {error}")))?;
        let next = queue_ids(dir)?
            .iter()
            .filter_map(|id| id[1..].parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let item = QueueItem {
            id: format!("q{next:04}"),
            rule: new.rule.to_owned(),
            title: new.title.to_owned(),
            options: new.options.to_vec(),
            recommend: new.recommend.to_owned(),
            why: new.why.to_owned(),
            created_at: now.to_owned(),
            signer: signer.clone(),
            resolution: None,
        };
        write_item(dir, &item)?;
        Ok(item)
    })
    .map_err(|error| queue_store_error(&error))?
}

/// Every queued decision, oldest first, resolved ones included. One damaged file fails the whole
/// listing: a hidden decision is worse than a loud error.
///
/// # Errors
/// [`QueueError::Corrupt`] or [`QueueError::Store`].
pub fn queue_list(dir: &Path) -> Result<Vec<QueueItem>, QueueError> {
    queue_ids(dir)?
        .iter()
        .map(|id| read_item(dir, id))
        .collect()
}

/// Resolves `id` with `choice`. The caller has checked for a terminal: this function does not
/// know who is asking.
///
/// # Errors
/// [`QueueError`]; nothing is written then.
pub fn queue_resolve(
    dir: &Path,
    id: &str,
    choice: &str,
    now: &str,
) -> Result<QueueItem, QueueError> {
    if !is_queue_id(id) {
        return Err(QueueError::BadId(id.to_owned()));
    }
    locked(dir, LockOptions::default(), || {
        let mut item = read_item(dir, id)?;
        if !item.is_pending() {
            return Err(QueueError::Resolved(id.to_owned()));
        }
        if !item.options.iter().any(|option| option == choice) {
            return Err(QueueError::Choice(id.to_owned(), choice.to_owned()));
        }
        item.resolution = Some(Resolution {
            choice: choice.to_owned(),
            at: now.to_owned(),
        });
        write_item(dir, &item)?;
        Ok(item)
    })
    .map_err(|error| queue_store_error(&error))?
}

// ---------------------------------------------------------------------------------------------
// verify
// ---------------------------------------------------------------------------------------------

/// What a session reported about a PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// "The PR is ready": open, not a draft, one clean worktree at its head.
    Ready,
    /// "The PR is merged".
    Merged,
}

/// Whether the merge commit is reachable from `origin/<base>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reachable {
    /// It is.
    Yes,
    /// It is not.
    No,
    /// Git could not tell (the reason).
    Unknown(String),
}

/// The mismatches between a report and what GitHub and git say; empty means verified. Anything the
/// facts cannot confirm is a mismatch: an unverifiable report is escalated, never believed.
#[must_use]
pub fn verify(
    claim: Claim,
    pr: &PrState,
    worktrees: &[Worktree],
    reachable: &Reachable,
    evidence_problems: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    match claim {
        Claim::Merged => {
            if pr.state != "MERGED" {
                out.push(format!("PR #{} is {}, not merged", pr.number, pr.state));
                return out;
            }
            if pr.merged_at.is_none() {
                out.push("GitHub records no mergedAt".to_owned());
            }
            match (&pr.merge_commit, reachable) {
                (None, _) => out.push("GitHub records no merge commit".to_owned()),
                (Some(sha), Reachable::No) => out.push(format!(
                    "merge commit {sha} is not reachable from origin/{}",
                    pr.base
                )),
                (Some(sha), Reachable::Unknown(why)) => out.push(format!(
                    "cannot confirm that merge commit {sha} is reachable from origin/{}: {why}",
                    pr.base
                )),
                (Some(_), Reachable::Yes) => {}
            }
        }
        Claim::Ready => {
            if pr.state != "OPEN" {
                out.push(format!("PR #{} is {}, not open", pr.number, pr.state));
                return out;
            }
            if pr.draft {
                out.push(format!("PR #{} is a draft", pr.number));
            }
            let at_head: Vec<&Worktree> = worktrees
                .iter()
                .filter(|worktree| worktree.linked && worktree.head == pr.head_oid)
                .collect();
            match at_head.as_slice() {
                [] => out.push(format!(
                    "no linked worktree is at the PR head {}",
                    pr.head_oid
                )),
                [one] => {
                    if !one.clean {
                        out.push(format!("the worktree {} has changes", one.path.display()));
                    }
                }
                _ => out.push(format!(
                    "more than one linked worktree is at the PR head {}",
                    pr.head_oid
                )),
            }
            out.extend(evidence_problems.iter().cloned());
        }
    }
    out
}

/// `closes: #a, #b`: what the PR body says it closes, or `None` when it names nothing. Information
/// only; GitHub links no closing keyword on a PR into a non-default base.
#[must_use]
pub fn closes_line(body: &str) -> Option<String> {
    let issues = closing_issues(body);
    (!issues.is_empty()).then(|| {
        let list: Vec<String> = issues.iter().map(|n| format!("#{n}")).collect();
        format!("closes: {}", list.join(", "))
    })
}

/// The mismatches of `--issue` claims: each issue the PR body does not close, and, for a ready
/// claim, each that is no longer open (an already-closed issue in a batch is a wrong claim).
/// `is_open` answers from GitHub; a failed read is a mismatch, never a pass. `--merged` checks the
/// body only: on a non-default base GitHub closes nothing, so the issue's state says nothing.
#[must_use]
pub fn issue_mismatches(
    claim: Claim,
    body: &str,
    issues: &[u64],
    is_open: &dyn Fn(u64) -> Result<bool, String>,
) -> Vec<String> {
    let closing = closing_issues(body);
    let mut out = Vec::new();
    for issue in issues {
        if !closing.contains(issue) {
            out.push(format!(
                "the PR body does not close #{issue} (Closes/Fixes/Resolves #{issue})"
            ));
        }
        if claim == Claim::Ready {
            match is_open(*issue) {
                Ok(true) => {}
                Ok(false) => out.push(format!("issue #{issue} is already closed")),
                Err(why) => out.push(format!("cannot read issue #{issue} ({why})")),
            }
        }
    }
    out
}

/// `verificado`, or `no verificado: <what does not match>`.
#[must_use]
pub fn verdict_line(mismatches: &[String]) -> String {
    if mismatches.is_empty() {
        "verificado".to_owned()
    } else {
        format!("no verificado: {}", mismatches.join("; "))
    }
}

// ---------------------------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------------------------

/// Progress of one workplan: acceptance criteria marked `cumplido` over all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkplanProgress {
    /// The feature slug.
    pub feature: String,
    /// Criteria done.
    pub done: usize,
    /// Criteria in total.
    pub total: usize,
}

/// Reads a `workplan_<feature>.json`.
///
/// # Errors
/// Why it is unreadable; the caller prints it instead of a count.
pub fn workplan_progress(bytes: &[u8]) -> Result<WorkplanProgress, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("not valid JSON ({error})"))?;
    let feature = value
        .get("feature")
        .and_then(Value::as_str)
        .ok_or("no feature")?
        .to_owned();
    let total = value
        .get("acceptance")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let done = value
        .get("progress")
        .and_then(Value::as_object)
        .map_or(0, |progress| {
            progress
                .values()
                .filter(|state| state.as_str() == Some("cumplido"))
                .count()
        });
    Ok(WorkplanProgress {
        feature,
        done,
        total,
    })
}

/// The task lines of a `spec.md` (`## Tareas` or `## Tasks`), or `None` for a spec that already has
/// a `## Cierre` or `## Closure` section: it is no longer active.
#[must_use]
pub fn spec_tasks(text: &str) -> Option<Vec<String>> {
    let mut tasks = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            let heading = heading.trim();
            if matches!(heading, "Cierre" | "Closure") {
                return None;
            }
            inside = matches!(heading, "Tareas" | "Tasks");
        } else if inside && !line.trim().is_empty() {
            tasks.push(line.trim_end().to_owned());
        }
    }
    Some(tasks)
}

/// One worktree line of the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLine {
    /// The worktree facts.
    pub worktree: Worktree,
    /// Workplan progress, or why a workplan cannot be read.
    pub workplans: Vec<Result<WorkplanProgress, String>>,
}

/// One open PR line of the snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrLine {
    /// What `gh pr list` gave.
    pub pr: PrSummary,
    /// The worktree whose branch is the PR head: its path, whether its HEAD is the PR head, clean.
    pub worktree: Option<(String, bool, bool)>,
    /// `review_*.json` files of that worktree.
    pub reviews: Vec<String>,
    /// Whether it holds a receipt.
    pub receipt: bool,
}

/// What `director status` prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The lease, in one line.
    pub lease: String,
    /// Integration branches with the head of `origin/<branch>`, or why it is unknown.
    pub integration: Vec<(String, Result<String, String>)>,
    /// The worktrees, or why they cannot be listed.
    pub worktrees: Result<Vec<WorktreeLine>, String>,
    /// The open PRs, or why GitHub did not answer.
    pub prs: Result<Vec<PrLine>, String>,
    /// Active specs with their task lines.
    pub specs: Vec<(String, Vec<String>)>,
    /// The pending queue, or why it cannot be read.
    pub queue: Result<Vec<QueueItem>, String>,
    /// Warnings (another session, unreadable files...).
    pub warnings: Vec<String>,
}

fn checks_summary(checks: &[Check]) -> String {
    let count = |wanted: CheckState| checks.iter().filter(|c| c.state == wanted).count();
    format!(
        "{} passed, {} failed, {} pending",
        count(CheckState::Passed),
        count(CheckState::Failed),
        count(CheckState::Pending)
    )
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

/// Renders the snapshot as the text `director status` prints.
#[must_use]
pub fn render_status(snapshot: &Snapshot) -> String {
    let mut out = String::from("director status\n");
    out.push_str(&format!("lease: {}\n", snapshot.lease));
    for warning in &snapshot.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out.push_str("\ngit:\n");
    for (branch, head) in &snapshot.integration {
        match head {
            Ok(sha) => out.push_str(&format!("  origin/{branch}: {sha}\n")),
            Err(why) => out.push_str(&format!("  origin/{branch}: unknown ({why})\n")),
        }
    }
    match &snapshot.worktrees {
        Err(why) => out.push_str(&format!("  worktrees: unavailable ({why})\n")),
        Ok(lines) => {
            out.push_str("  worktrees:\n");
            for line in lines {
                let worktree = &line.worktree;
                out.push_str(&format!(
                    "    {} [{}] {} {} {}\n",
                    worktree.path.display(),
                    if worktree.linked { "linked" } else { "main" },
                    worktree.branch.as_deref().unwrap_or("detached"),
                    short(&worktree.head),
                    if worktree.clean { "clean" } else { "dirty" }
                ));
                for plan in &line.workplans {
                    match plan {
                        Ok(plan) => out.push_str(&format!(
                            "      workplan {}: {}/{} cumplido\n",
                            plan.feature, plan.done, plan.total
                        )),
                        Err(why) => out.push_str(&format!("      workplan unreadable: {why}\n")),
                    }
                }
            }
        }
    }
    out.push_str("\ngithub:\n");
    match &snapshot.prs {
        Err(why) => out.push_str(&format!("  not available ({why})\n")),
        Ok(prs) if prs.is_empty() => out.push_str("  open PRs: none\n"),
        Ok(prs) => {
            out.push_str("  open PRs:\n");
            for line in prs {
                let pr = &line.pr;
                out.push_str(&format!(
                    "    #{} {} -> {}{}: {} (head {}) checks: {}\n",
                    pr.number,
                    pr.head_ref,
                    pr.base,
                    if pr.draft { " [draft]" } else { "" },
                    pr.title,
                    short(&pr.head_oid),
                    checks_summary(&pr.checks)
                ));
                match &line.worktree {
                    None => out.push_str("      worktree: none on that branch\n"),
                    Some((path, at_head, clean)) => out.push_str(&format!(
                        "      worktree: {path} ({}, {})\n",
                        if *at_head {
                            "HEAD is the PR head"
                        } else {
                            "HEAD is not the PR head"
                        },
                        if *clean { "clean" } else { "dirty" }
                    )),
                }
                out.push_str(&format!(
                    "      review: {}\n      receipt: {}\n",
                    if line.reviews.is_empty() {
                        "none".to_owned()
                    } else {
                        line.reviews.join(", ")
                    },
                    if line.receipt { "yes" } else { "none" }
                ));
            }
        }
    }
    out.push_str("\ntasks:\n");
    if snapshot.specs.is_empty() {
        out.push_str("  no active specs\n");
    }
    for (name, tasks) in &snapshot.specs {
        out.push_str(&format!("  {name}\n"));
        for task in tasks {
            out.push_str(&format!("    {task}\n"));
        }
    }
    out.push_str("\nqueue:\n");
    match &snapshot.queue {
        Err(why) => out.push_str(&format!("  unavailable ({why})\n")),
        Ok(items) if items.is_empty() => out.push_str("  no pending decisions\n"),
        Ok(items) => out.push_str(&render_queue(items)),
    }
    out
}

/// The queue as text: one block per pending decision.
#[must_use]
pub fn render_queue(items: &[QueueItem]) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str(&format!(
            "  {} [{}] {}\n    options: {}\n    recommended: {} ({})\n",
            item.id,
            item.rule,
            item.title,
            item.options.join(" | "),
            item.recommend,
            item.why
        ));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// What status and verify read from git and the worktrees
// ---------------------------------------------------------------------------------------------

/// The head of `origin/<branch>` as the remote says it (`git ls-remote`: no fetch, no write).
///
/// # Errors
/// Why it is unknown.
pub fn origin_head(checkout: &Path, branch: &str) -> Result<String, String> {
    let reference = format!("refs/heads/{branch}");
    let text = super::git_text(checkout, &["ls-remote", "origin", &reference])
        .ok_or_else(|| "git ls-remote origin failed".to_owned())?;
    text.split_whitespace()
        .next()
        .map(str::to_owned)
        .ok_or_else(|| "the branch is not on origin".to_owned())
}

/// Whether `commit` is reachable from `origin/<base>`, after fetching that one branch (the only
/// thing `verify` writes in git: a remote-tracking ref).
#[must_use]
pub fn reachable_from_origin(checkout: &Path, commit: &str, base: &str) -> Reachable {
    if super::git_bytes(checkout, &["fetch", "--quiet", "origin", base]).is_none() {
        return Reachable::Unknown(format!("git fetch origin {base} failed"));
    }
    let target = format!("origin/{base}");
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["merge-base", "--is-ancestor", commit, &target])
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status.map(|status| status.code()) {
        Ok(Some(0)) => Reachable::Yes,
        Ok(Some(1)) => Reachable::No,
        _ => Reachable::Unknown(format!("git could not compare {commit} with {target}")),
    }
}

/// What a worktree's neutral state directory holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorktreeFiles {
    /// Progress of each `workplan_*.json`, or why one is unreadable.
    pub workplans: Vec<Result<WorkplanProgress, String>>,
    /// The `review_*.json` files.
    pub reviews: Vec<String>,
    /// A `receipt.txt` or `receipt.consumed.txt`.
    pub receipt: bool,
}

/// Reads `<worktree>/.navori/state/handoffs`: workplans, review sidecars and the receipt. Existence
/// only: the sealed check is [`ReviewState`]'s, through `verify --feature` and `navori merge`.
#[must_use]
pub fn worktree_files(worktree: &Path) -> WorktreeFiles {
    let dir = worktree.join(".navori/state/handoffs");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut out = WorktreeFiles::default();
    for name in &names {
        if name.starts_with("workplan_") && name.ends_with(".json") {
            out.workplans.push(
                std::fs::read(dir.join(name))
                    .map_err(|error| format!("{name}: {error}"))
                    .and_then(|bytes| {
                        workplan_progress(&bytes).map_err(|why| format!("{name}: {why}"))
                    }),
            );
        } else if name.starts_with("review_") && name.ends_with(".json") {
            out.reviews.push(name.clone());
        } else if name == "receipt.txt" || name == "receipt.consumed.txt" {
            out.receipt = true;
        }
    }
    out
}

/// The active specs of a checkout (`specs/*/spec.md` without a closure) with their task lines, and
/// a warning for each spec file that cannot be read.
#[must_use]
pub fn active_specs(checkout: &Path) -> (Vec<(String, Vec<String>)>, Vec<String>) {
    let mut names: Vec<String> = std::fs::read_dir(checkout.join("specs"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let (mut specs, mut warnings) = (Vec::new(), Vec::new());
    for name in names {
        let path = checkout.join("specs").join(&name).join("spec.md");
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if let Some(tasks) = spec_tasks(&text) {
                    specs.push((name, tasks));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => warnings.push(format!("specs/{name}/spec.md cannot be read: {error}")),
        }
    }
    (specs, warnings)
}

/// What is wrong with a review state for a `verify --feature` of a ready PR, or `None`. The
/// tolerance is `navori merge`'s: a drift of the base alone is fine.
#[must_use]
pub fn review_problem(state: &ReviewState) -> Option<String> {
    match state {
        ReviewState::Missing(why) => Some(format!("no usable review: {why}")),
        ReviewState::NotApproved => Some("the review is not APPROVED".to_owned()),
        ReviewState::Unsealed(status) => Some(format!("the review is not sealed ({status})")),
        ReviewState::TargetMismatch(found) => Some(format!(
            "the review was sealed against {}, not the PR base",
            found.as_deref().unwrap_or("no target")
        )),
        ReviewState::Checked {
            correlation,
            differs,
            ..
        } => {
            let base_only = correlation == "changed-after-review" && differs == &["base"];
            (correlation != "correlated" && !base_only).then(|| {
                format!(
                    "the review is of other content ({correlation}{})",
                    if differs.is_empty() {
                        String::new()
                    } else {
                        format!(": {} differs", differs.join(", "))
                    }
                )
            })
        }
    }
}

/// What is wrong with a receipt state, or `None`.
#[must_use]
pub fn receipt_problem(state: &ReceiptState) -> Option<String> {
    match state {
        ReceiptState::Unavailable(why) => Some(format!("no receipt covers the delivery: {why}")),
        ReceiptState::Findings { uncovered, drift } => Some(format!(
            "the receipt does not cover the delivery (uncovered: {}; drift: {})",
            uncovered.join(", "),
            drift.join(", ")
        )),
        ReceiptState::Stale(why) => Some(format!("the receipt is stale ({})", why.join(", "))),
        ReceiptState::Ok { .. } => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Pi channel: files under <directorCheckout>/.navori/state/director/{inbox,outbox}/
// ---------------------------------------------------------------------------------------------

/// The channel directory, relative to the director checkout.
pub const CHANNEL_DIR: &str = ".navori/state/director";

/// The most a message body may hold.
pub const MAX_BODY: usize = 64 * 1024;

/// The recipient the director goes by.
pub const DIRECTOR: &str = "director";

/// One message of the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// RFC 3339 time.
    pub at: String,
    /// Who wrote it.
    pub from: Signer,
    /// The recipient name.
    pub to: String,
    /// The text.
    pub body: String,
}

/// Why the channel refuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelError {
    /// The recipient is not a plain name.
    BadName(String),
    /// Empty body.
    EmptyBody,
    /// Body over [`MAX_BODY`].
    TooLong,
    /// A message file that cannot be trusted.
    Corrupt(String, String),
    /// A filesystem failure.
    Io(String),
    /// The repo store could not be locked.
    Store(String),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadName(name) => write!(
                f,
                "{name:?} is not a valid name (letters, digits, '.', '_' and '-', at most 64)"
            ),
            Self::EmptyBody => write!(f, "the body is empty"),
            Self::TooLong => write!(f, "the body is longer than {MAX_BODY} bytes"),
            Self::Corrupt(file, why) => write!(f, "message {file} cannot be read: {why}"),
            Self::Io(why) | Self::Store(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for ChannelError {}

/// A recipient or session name that is safe as a directory name.
#[must_use]
pub fn is_channel_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn mailbox(checkout: &Path, name: &str) -> Result<std::path::PathBuf, ChannelError> {
    if !is_channel_name(name) {
        return Err(ChannelError::BadName(name.to_owned()));
    }
    let base = checkout.join(CHANNEL_DIR);
    Ok(if name == DIRECTOR {
        base.join("inbox")
    } else {
        base.join("outbox").join(name)
    })
}

/// Writes `body` for `to`: the director's inbox, or the outbox of a work session. It is a pull
/// channel: nothing wakes the reader.
///
/// # Errors
/// [`ChannelError`]; nothing is written then.
pub fn report(
    checkout: &Path,
    to: &str,
    from: &Signer,
    body: &str,
    now: jiff::Timestamp,
) -> Result<std::path::PathBuf, ChannelError> {
    use std::io::Write as _;

    let dir = mailbox(checkout, to)?;
    if body.trim().is_empty() {
        return Err(ChannelError::EmptyBody);
    }
    if body.len() > MAX_BODY {
        return Err(ChannelError::TooLong);
    }
    crate::fs_write::create_dir_all(&dir).map_err(|error| ChannelError::Io(error.to_string()))?;
    let text = serde_json::to_string_pretty(&json!({
        "v": 1,
        "at": now.to_string(),
        "from": {
            "engine": from.engine,
            "session": from.session,
            "checkout": from.checkout,
        },
        "to": to,
        "body": body,
    }))
    .map_err(|error| ChannelError::Io(error.to_string()))?;
    for attempt in 0..100_u32 {
        let name = format!(
            "{:015}-{}-{attempt}.json",
            now.as_millisecond(),
            std::process::id()
        );
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open_write(&path)
        {
            Ok(mut file) => {
                file.write_all(format!("{text}\n").as_bytes())
                    .and_then(|()| file.sync_all())
                    .map_err(|error| ChannelError::Io(error.to_string()))?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(ChannelError::Io(error.to_string())),
        }
    }
    Err(ChannelError::Io(
        "cannot find a free message name".to_owned(),
    ))
}

/// [`report`] at the current instant.
///
/// # Errors
/// As [`report`].
pub fn report_now(
    checkout: &Path,
    to: &str,
    from: &Signer,
    body: &str,
) -> Result<std::path::PathBuf, ChannelError> {
    report(checkout, to, from, body, jiff::Timestamp::now())
}

fn read_message(path: &Path) -> Result<Message, ChannelError> {
    let file = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let corrupt = |why: String| ChannelError::Corrupt(file.clone(), why);
    let bytes = std::fs::read(path).map_err(|error| corrupt(error.to_string()))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| corrupt(error.to_string()))?;
    let text =
        |parent: &Value, key: &str| parent.get(key).and_then(Value::as_str).map(str::to_owned);
    let from = value
        .get("from")
        .ok_or_else(|| corrupt("no sender".to_owned()))?;
    let build = || {
        Some(Message {
            at: text(&value, "at")?,
            from: Signer {
                engine: text(from, "engine")?,
                session: text(from, "session")?,
                checkout: text(from, "checkout")?,
            },
            to: text(&value, "to")?,
            body: text(&value, "body")?,
        })
    };
    build().ok_or_else(|| corrupt("not a message".to_owned()))
}

/// Reads every message waiting for `name` (oldest first) and moves each into `read/`, so the next
/// call returns only new ones. One damaged file fails the call before anything is moved. The
/// read-and-move runs under the lock of the repo store `store` (the one the queue uses), so two
/// readers never deliver the same message; a file already gone at the move is not delivered.
///
/// # Errors
/// [`ChannelError`].
pub fn take_inbox(store: &Path, checkout: &Path, name: &str) -> Result<Vec<Message>, ChannelError> {
    let dir = mailbox(checkout, name)?;
    locked(store, LockOptions::default(), || take_inbox_locked(&dir))
        .map_err(|error| ChannelError::Store(error.to_string()))?
}

fn take_inbox_locked(dir: &Path) -> Result<Vec<Message>, ChannelError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(ChannelError::Io(error.to_string())),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ChannelError::Io(error.to_string()))?;
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "json") {
            paths.push(path);
        }
    }
    paths.sort();
    let messages = paths
        .iter()
        .map(|path| read_message(path))
        .collect::<Result<Vec<_>, _>>()?;
    let mut delivered = Vec::with_capacity(messages.len());
    if !paths.is_empty() {
        let archive = dir.join("read");
        crate::fs_write::create_dir_all(&archive)
            .map_err(|error| ChannelError::Io(error.to_string()))?;
        for (path, message) in paths.iter().zip(messages) {
            let Some(file) = path.file_name() else {
                continue;
            };
            match crate::fs_write::rename(path, archive.join(file)) {
                Ok(()) => delivered.push(message),
                // Someone else already moved it: they delivered it.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(ChannelError::Io(error.to_string())),
            }
        }
    }
    Ok(delivered)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::autonomy::decisions::ensure_dir;
    use crate::autonomy::flight_rules;

    fn rules() -> FlightRules {
        flight_rules::parse(flight_rules::default_file("2026-12-05").as_bytes()).expect("rules")
    }

    #[test]
    fn director_log_accepts_a_class_a_rule_with_evidence() {
        let evidence = vec!["https://example.com/pull/1".to_owned()];
        assert_eq!(
            validate_log(
                &rules(),
                "create-issues",
                "opened #4",
                &evidence,
                None,
                None
            ),
            Ok(())
        );
    }

    #[test]
    fn director_log_rejects_class_c_unknown_and_bare_entries() {
        let evidence = vec!["x".to_owned()];
        assert_eq!(
            validate_log(&rules(), "main", "push", &evidence, None, None),
            Err(LogError::OwnerRule("main".to_owned()))
        );
        assert_eq!(
            validate_log(&rules(), "nope", "x", &evidence, None, None),
            Err(LogError::UnknownRule("nope".to_owned()))
        );
        assert_eq!(
            validate_log(&rules(), "comment", " ", &evidence, None, None),
            Err(LogError::NoDecision)
        );
        assert_eq!(
            validate_log(&rules(), "comment", "x", &[], None, None),
            Err(LogError::NoEvidence)
        );
        assert_eq!(
            validate_log(&rules(), "comment", "x", &[" ".to_owned()], None, None),
            Err(LogError::NoEvidence)
        );
    }

    #[test]
    fn director_log_second_review_needs_the_pr_and_a_full_sha() {
        let evidence = vec!["handoff.json".to_owned()];
        let sha = "a".repeat(40);
        assert_eq!(
            validate_log(
                &rules(),
                SECOND_REVIEW,
                "APPROVED",
                &evidence,
                Some(3),
                Some(&sha)
            ),
            Ok(())
        );
        for (pr, sha) in [
            (None, Some(sha.as_str())),
            (Some(3), None),
            (Some(3), Some("abc")),
        ] {
            assert_eq!(
                validate_log(&rules(), SECOND_REVIEW, "APPROVED", &evidence, pr, sha),
                Err(LogError::SecondReviewTarget)
            );
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .expect("tmp")
            .join(format!("navori-lease-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn session(id: &str) -> Session {
        Session {
            engine: "claude",
            id: id.to_owned(),
        }
    }

    fn at(text: &str) -> jiff::Timestamp {
        text.parse().expect("timestamp")
    }

    #[test]
    fn director_session_reads_the_engine_variable() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        assert_eq!(
            Session::from_env(env(&[
                ("CLAUDE_CODE_SESSION_ID", "c1"),
                ("PI_SESSION_ID", "p1")
            ])),
            Some(session("c1"))
        );
        assert_eq!(
            Session::from_env(env(&[("PI_SESSION_ID", "p1")])),
            Some(Session {
                engine: "pi",
                id: "p1".to_owned()
            })
        );
        assert_eq!(
            Session::from_env(env(&[("CLAUDE_CODE_SESSION_ID", " ")])),
            None
        );
        assert_eq!(Session::from_env(env(&[])), None);
    }

    #[test]
    fn director_lease_is_mine_foreign_or_none() {
        let dir = scratch("states");
        let now = at("2026-12-05T10:00:00Z");
        assert_eq!(state(&dir, &session("a"), "/repo", now), LeaseState::None);
        let lease = acquire(&dir, &session("a"), "/repo", now).expect("take");
        assert_eq!(
            state(&dir, &session("a"), "/repo", now),
            LeaseState::Mine(lease.clone())
        );
        assert_eq!(
            state(&dir, &session("b"), "/repo", now),
            LeaseState::Foreign(lease.clone())
        );
        assert!(matches!(
            state(&dir, &session("a"), "/elsewhere", now),
            LeaseState::Foreign(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_lease_expires_after_thirty_minutes_without_renewal() {
        let dir = scratch("expiry");
        let start = at("2026-12-05T10:00:00Z");
        acquire(&dir, &session("a"), "/repo", start).expect("take");
        let before = at("2026-12-05T10:29:59Z");
        let after = at("2026-12-05T10:30:00Z");
        assert!(matches!(
            state(&dir, &session("b"), "/repo", before),
            LeaseState::Foreign(_)
        ));
        assert_eq!(state(&dir, &session("a"), "/repo", after), LeaseState::None);
        assert!(matches!(
            renew(&dir, &session("a"), "/repo", after),
            Err(LeaseError::Store(_))
        ));
        assert!(
            acquire(&dir, &session("b"), "/repo", after).is_ok(),
            "an expired lease can be taken"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_renew_extends_only_the_holders_lease() {
        let dir = scratch("renew");
        acquire(&dir, &session("a"), "/repo", at("2026-12-05T10:00:00Z")).expect("take");
        let later = at("2026-12-05T10:20:00Z");
        let renewed = renew(&dir, &session("a"), "/repo", later).expect("renew");
        assert_eq!(renewed.renewed_at, later.to_string());
        assert!(matches!(
            renew(&dir, &session("b"), "/repo", later),
            Err(LeaseError::Foreign(_))
        ));
        assert!(matches!(
            acquire(&dir, &session("b"), "/repo", later),
            Err(LeaseError::Foreign(_))
        ));
        assert_eq!(
            state(&dir, &session("a"), "/repo", at("2026-12-05T10:45:00Z")),
            LeaseState::Mine(renewed)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_lease_damaged_file_is_not_taken_over_and_release_clears_it() {
        let dir = scratch("damaged");
        let now = at("2026-12-05T10:00:00Z");
        ensure_dir(&dir).expect("dir");
        for body in ["not json", r#"{"session":"a"}"#] {
            std::fs::write(dir.join(LEASE_FILE), body).expect("write");
            assert!(matches!(
                acquire(&dir, &session("a"), "/repo", now),
                Err(LeaseError::Store(_))
            ));
            assert_eq!(state(&dir, &session("a"), "/repo", now), LeaseState::None);
        }
        std::fs::write(
            dir.join(LEASE_FILE),
            r#"{"session":"a","engine":"claude","checkout":"/repo","renewedAt":"soon"}"#,
        )
        .expect("write");
        assert!(matches!(
            acquire(&dir, &session("a"), "/repo", now),
            Err(LeaseError::Store(_))
        ));
        assert!(release(&dir).expect("release"));
        assert!(!release(&dir).expect("again"));
        assert!(acquire(&dir, &session("a"), "/repo", now).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_release_frees_a_live_lease_of_another_session() {
        let dir = scratch("release");
        let now = at("2026-12-05T10:00:00Z");
        acquire(&dir, &session("a"), "/repo", now).expect("take");
        assert!(matches!(
            acquire(&dir, &session("b"), "/repo", now),
            Err(LeaseError::Foreign(_))
        ));
        assert!(release(&dir).expect("release"));
        assert!(acquire(&dir, &session("b"), "/repo", now).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn signer() -> Signer {
        Signer {
            engine: "claude".to_owned(),
            session: "a".to_owned(),
            checkout: "/repo".to_owned(),
        }
    }

    fn options() -> Vec<String> {
        vec!["merge".to_owned(), "wait".to_owned()]
    }

    fn new_item<'a>(rule: &'a str, options: &'a [String]) -> NewItem<'a> {
        NewItem {
            rule,
            title: "Cut a release?",
            options,
            recommend: "wait",
            why: "CI is red",
        }
    }

    #[test]
    fn director_queue_add_list_and_resolve() {
        let dir = scratch("queue");
        let opts = options();
        let first = queue_add(
            &dir,
            &rules(),
            &new_item("releases", &opts),
            &signer(),
            "2026-12-05T10:00:00Z",
        )
        .expect("add");
        let second = queue_add(
            &dir,
            &rules(),
            &new_item("npm", &opts),
            &signer(),
            "2026-12-05T10:01:00Z",
        )
        .expect("add");
        assert_eq!((first.id.as_str(), second.id.as_str()), ("q0001", "q0002"));
        let listed = queue_list(&dir).expect("list");
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(QueueItem::is_pending));
        let done = queue_resolve(&dir, "q0001", "merge", "2026-12-05T11:00:00Z").expect("resolve");
        assert_eq!(
            done.resolution.as_ref().map(|r| r.choice.as_str()),
            Some("merge")
        );
        assert_eq!(
            queue_resolve(&dir, "q0001", "wait", "2026-12-05T11:00:00Z"),
            Err(QueueError::Resolved("q0001".to_owned()))
        );
        let third = queue_add(
            &dir,
            &rules(),
            &new_item("tags", &opts),
            &signer(),
            "2026-12-05T12:00:00Z",
        )
        .expect("add");
        assert_eq!(third.id, "q0003", "ids never repeat, resolved or not");
        let pending: Vec<_> = queue_list(&dir)
            .expect("list")
            .into_iter()
            .filter(|item| item.is_pending())
            .collect();
        assert_eq!(pending.len(), 2);
        assert!(render_queue(&pending).contains("q0002 [npm] Cut a release?"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_queue_add_rejects_bad_input_and_writes_nothing() {
        let dir = scratch("queue-bad");
        let opts = options();
        let good = new_item("releases", &opts);
        let add = |new: &NewItem<'_>| queue_add(&dir, &rules(), new, &signer(), "t");
        assert_eq!(
            add(&new_item("create-issues", &opts)),
            Err(QueueError::DirectorRule("create-issues".to_owned()))
        );
        assert_eq!(
            add(&new_item("nope", &opts)),
            Err(QueueError::UnknownRule("nope".to_owned()))
        );
        assert_eq!(
            add(&NewItem { title: " ", ..good }),
            Err(QueueError::Empty("title"))
        );
        assert_eq!(
            add(&NewItem { why: "", ..good }),
            Err(QueueError::Empty("why"))
        );
        let one = vec!["a".to_owned()];
        let same = vec!["a".to_owned(), "a".to_owned()];
        let blank = vec!["a".to_owned(), " ".to_owned()];
        for bad in [&one, &same, &blank] {
            assert_eq!(
                add(&NewItem {
                    options: bad,
                    recommend: "a",
                    ..good
                }),
                Err(QueueError::Options)
            );
        }
        assert_eq!(
            add(&NewItem {
                recommend: "other",
                ..good
            }),
            Err(QueueError::Recommend("other".to_owned()))
        );
        assert_eq!(queue_list(&dir).expect("list"), Vec::new());
        assert!(!dir.join(QUEUE_DIR).exists());
    }

    #[test]
    fn director_queue_resolve_validates_id_choice_and_item() {
        let dir = scratch("queue-resolve");
        let opts = options();
        queue_add(&dir, &rules(), &new_item("releases", &opts), &signer(), "t").expect("add");
        for bad in ["../x", "q", "x1", "q1/../q1", ""] {
            assert_eq!(
                queue_resolve(&dir, bad, "merge", "t"),
                Err(QueueError::BadId(bad.to_owned()))
            );
        }
        assert_eq!(
            queue_resolve(&dir, "q0009", "merge", "t"),
            Err(QueueError::NotFound("q0009".to_owned()))
        );
        assert_eq!(
            queue_resolve(&dir, "q0001", "ship", "t"),
            Err(QueueError::Choice("q0001".to_owned(), "ship".to_owned()))
        );
        assert!(queue_list(&dir).expect("list")[0].is_pending());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_queue_a_corrupt_file_fails_closed() {
        let dir = scratch("queue-corrupt");
        let opts = options();
        queue_add(&dir, &rules(), &new_item("releases", &opts), &signer(), "t").expect("add");
        let file = dir.join(QUEUE_DIR).join("q0001.json");
        for body in ["garbage", r#"{"v":2}"#, r#"{"v":1,"id":"q0001"}"#] {
            std::fs::write(&file, body).expect("write");
            assert!(matches!(queue_list(&dir), Err(QueueError::Corrupt(..))));
            assert!(matches!(
                queue_resolve(&dir, "q0001", "merge", "t"),
                Err(QueueError::Corrupt(..))
            ));
            assert_eq!(
                std::fs::read_to_string(&file).expect("read"),
                body,
                "untouched"
            );
        }
        // An item whose id disagrees with its file name is not trusted either.
        std::fs::write(&file, "x").expect("write");
        let other = dir.join(QUEUE_DIR).join("q0002.json");
        std::fs::remove_file(&file).expect("rm");
        queue_add(&dir, &rules(), &new_item("npm", &opts), &signer(), "t").expect("add");
        let moved = std::fs::read_to_string(&file).expect("q0001 again");
        std::fs::write(&other, moved).expect("copy");
        assert!(matches!(queue_list(&dir), Err(QueueError::Corrupt(..))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn pr_state(state: &str, merged: bool) -> PrState {
        PrState {
            number: 9,
            state: state.to_owned(),
            draft: false,
            base: "dev".to_owned(),
            head_oid: "h".repeat(40),
            merged_at: merged.then(|| "2026-12-05T10:00:00Z".to_owned()),
            merge_commit: merged.then(|| "m".repeat(40)),
            body: String::new(),
        }
    }

    fn worktree(head: &str, clean: bool) -> Worktree {
        Worktree {
            path: "/wt".into(),
            branch: Some("feat/x".to_owned()),
            head: head.to_owned(),
            linked: true,
            clean,
        }
    }

    #[test]
    fn director_verify_issue_claims_need_the_body_and_an_open_issue() {
        let body = "Batch.\n\nCloses #4\nFixes #5";
        let open = |n: u64| Ok(n != 5);
        // The body closes #4 and #5; #5 is already closed, so a ready claim names it.
        assert_eq!(
            issue_mismatches(Claim::Ready, body, &[4, 5], &open),
            ["issue #5 is already closed"]
        );
        // A merged claim reads the body only: closed issues are what a merge leaves.
        assert!(issue_mismatches(Claim::Merged, body, &[4, 5], &open).is_empty());
        // An issue the body does not name is a mismatch in both claims.
        for claim in [Claim::Ready, Claim::Merged] {
            let got = issue_mismatches(claim, body, &[6], &|_| Ok(true));
            assert_eq!(
                got,
                ["the PR body does not close #6 (Closes/Fixes/Resolves #6)"],
                "{claim:?}"
            );
        }
        // No --issue, no mismatch; an unreadable issue is never a pass.
        assert!(issue_mismatches(Claim::Ready, "", &[], &open).is_empty());
        let unreadable = issue_mismatches(Claim::Ready, body, &[4], &|_| Err("offline".to_owned()));
        assert_eq!(unreadable, ["cannot read issue #4 (offline)"]);
    }

    #[test]
    fn director_verify_prints_what_the_body_closes() {
        assert_eq!(
            closes_line("Closes #3, fixes #9").as_deref(),
            Some("closes: #3, #9")
        );
        assert_eq!(closes_line("Refs #3"), None);
    }

    #[test]
    fn director_verify_merged_claims() {
        let real = pr_state("MERGED", true);
        assert_eq!(
            verify(Claim::Merged, &real, &[], &Reachable::Yes, &[]),
            Vec::<String>::new()
        );
        assert_eq!(verdict_line(&[]), "verificado");
        let reported_but_open = pr_state("OPEN", false);
        let mismatches = verify(Claim::Merged, &reported_but_open, &[], &Reachable::Yes, &[]);
        assert_eq!(mismatches, ["PR #9 is OPEN, not merged"]);
        assert_eq!(
            verdict_line(&mismatches),
            "no verificado: PR #9 is OPEN, not merged"
        );
        let unreachable = verify(Claim::Merged, &real, &[], &Reachable::No, &[]);
        assert!(unreachable[0].contains("is not reachable from origin/dev"));
        let unknown = verify(
            Claim::Merged,
            &real,
            &[],
            &Reachable::Unknown("no fetch".to_owned()),
            &[],
        );
        assert!(unknown[0].contains("cannot confirm") && unknown[0].contains("no fetch"));
        let mut bare = pr_state("MERGED", false);
        bare.merge_commit = None;
        let missing = verify(Claim::Merged, &bare, &[], &Reachable::Yes, &[]);
        assert_eq!(
            missing.len(),
            2,
            "no mergedAt and no merge commit: {missing:?}"
        );
    }

    #[test]
    fn director_verify_ready_claims() {
        let open = pr_state("OPEN", false);
        let head = "h".repeat(40);
        let ok = verify(
            Claim::Ready,
            &open,
            &[worktree(&head, true)],
            &Reachable::Yes,
            &[],
        );
        assert!(ok.is_empty(), "{ok:?}");
        let dirty = verify(
            Claim::Ready,
            &open,
            &[worktree(&head, false)],
            &Reachable::Yes,
            &[],
        );
        assert!(dirty[0].contains("has changes"));
        let moved = verify(
            Claim::Ready,
            &open,
            &[worktree(&"x".repeat(40), true)],
            &Reachable::Yes,
            &[],
        );
        assert!(moved[0].contains("no linked worktree is at the PR head"));
        let two = verify(
            Claim::Ready,
            &open,
            &[worktree(&head, true), worktree(&head, true)],
            &Reachable::Yes,
            &[],
        );
        assert!(two[0].contains("more than one"));
        let mut draft = open.clone();
        draft.draft = true;
        assert!(
            verify(
                Claim::Ready,
                &draft,
                &[worktree(&head, true)],
                &Reachable::Yes,
                &[]
            )[0]
            .contains("draft")
        );
        let closed = pr_state("MERGED", true);
        assert_eq!(
            verify(Claim::Ready, &closed, &[], &Reachable::Yes, &[]),
            ["PR #9 is MERGED, not open"]
        );
        let with_evidence = verify(
            Claim::Ready,
            &open,
            &[worktree(&head, true)],
            &Reachable::Yes,
            &["no review".to_owned()],
        );
        assert_eq!(with_evidence, ["no review"]);
    }

    #[test]
    fn director_status_reads_workplans_and_spec_tasks() {
        let plan = br#"{"feature":"x","acceptance":[{"id":"A1"},{"id":"A2"},{"id":"A3"}],"progress":{"A1":"cumplido","A2":"pendiente"}}"#;
        assert_eq!(
            workplan_progress(plan),
            Ok(WorkplanProgress {
                feature: "x".to_owned(),
                done: 1,
                total: 3
            })
        );
        assert!(workplan_progress(b"nope").is_err());
        assert!(workplan_progress(b"{}").is_err());
        let spec = "# t\n\n## Tareas\n\n1. one\n2. two\n\n## Fuera\n\n3. no\n";
        assert_eq!(
            spec_tasks(spec),
            Some(vec!["1. one".to_owned(), "2. two".to_owned()])
        );
        assert_eq!(
            spec_tasks("## Tasks\n- [ ] a\n- [x] b\n").map(|t| t.len()),
            Some(2)
        );
        assert_eq!(spec_tasks("## Tareas\n1. a\n\n## Cierre\ndone\n"), None);
        assert_eq!(spec_tasks("# no tasks\n"), Some(Vec::new()));
    }

    #[test]
    fn director_status_renders_every_section() {
        let snapshot = Snapshot {
            lease: "held by this session".to_owned(),
            integration: vec![
                ("dev".to_owned(), Ok("a".repeat(40))),
                ("next".to_owned(), Err("no remote".to_owned())),
            ],
            worktrees: Ok(vec![WorktreeLine {
                worktree: worktree(&"b".repeat(40), false),
                workplans: vec![
                    Ok(WorkplanProgress {
                        feature: "x".to_owned(),
                        done: 2,
                        total: 4,
                    }),
                    Err("not valid JSON".to_owned()),
                ],
            }]),
            prs: Ok(vec![PrLine {
                pr: PrSummary {
                    number: 9,
                    title: "feat: x".to_owned(),
                    draft: false,
                    base: "dev".to_owned(),
                    head_ref: "feat/x".to_owned(),
                    head_oid: "b".repeat(40),
                    checks: vec![Check {
                        workflow: "CI".to_owned(),
                        job: "build".to_owned(),
                        state: CheckState::Failed,
                        succeeded: false,
                        run: None,
                    }],
                },
                worktree: Some(("/wt".to_owned(), true, false)),
                reviews: vec!["review_x.json".to_owned()],
                receipt: false,
            }]),
            specs: vec![("0073".to_owned(), vec!["1. one".to_owned()])],
            queue: Ok(Vec::new()),
            warnings: vec!["another session shares this directory".to_owned()],
        };
        let text = render_status(&snapshot);
        for needle in [
            "lease: held by this session",
            "warning: another session shares this directory",
            &format!("origin/dev: {}", "a".repeat(40)),
            "origin/next: unknown (no remote)",
            "[linked] feat/x bbbbbbbbbbbb dirty",
            "workplan x: 2/4 cumplido",
            "workplan unreadable: not valid JSON",
            "#9 feat/x -> dev: feat: x",
            "checks: 0 passed, 1 failed, 0 pending",
            "worktree: /wt (HEAD is the PR head, dirty)",
            "review: review_x.json",
            "receipt: none",
            "0073",
            "1. one",
            "no pending decisions",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }
        let offline = Snapshot {
            prs: Err("gh did not answer".to_owned()),
            worktrees: Err("git failed".to_owned()),
            queue: Err("corrupt".to_owned()),
            specs: Vec::new(),
            ..snapshot
        };
        let text = render_status(&offline);
        for needle in [
            "not available (gh did not answer)",
            "worktrees: unavailable (git failed)",
            "no active specs",
            "unavailable (corrupt)",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
        }
    }

    #[test]
    fn director_worktree_files_reads_workplans_reviews_and_receipt() {
        let wt = scratch("wt-files");
        assert_eq!(worktree_files(&wt), WorktreeFiles::default());
        let handoffs = wt.join(".navori/state/handoffs");
        std::fs::create_dir_all(&handoffs).expect("dir");
        std::fs::write(
            handoffs.join("workplan_x.json"),
            r#"{"feature":"x","acceptance":[{"id":"A1"}],"progress":{"A1":"cumplido"}}"#,
        )
        .expect("write");
        std::fs::write(handoffs.join("workplan_bad.json"), "nope").expect("write");
        std::fs::write(handoffs.join("workplan_x.md"), "ignored").expect("write");
        std::fs::write(handoffs.join("review_x.json"), "{}").expect("write");
        std::fs::write(handoffs.join("receipt.consumed.txt"), "r").expect("write");
        let files = worktree_files(&wt);
        assert_eq!(files.reviews, ["review_x.json"]);
        assert!(files.receipt);
        assert_eq!(files.workplans.len(), 2);
        assert!(
            files.workplans[0]
                .as_ref()
                .is_err_and(|why| why.starts_with("workplan_bad.json"))
        );
        assert_eq!(
            files.workplans[1].as_ref().map(|p| (p.done, p.total)),
            Ok((1, 1))
        );
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn director_active_specs_skips_closed_ones_and_warns_on_unreadable_ones() {
        let root = scratch("specs");
        let write = |name: &str, text: &str| {
            let dir = root.join("specs").join(name);
            std::fs::create_dir_all(&dir).expect("dir");
            std::fs::write(dir.join("spec.md"), text).expect("write");
        };
        write("0001-open", "## Tareas\n\n1. a\n");
        write("0002-closed", "## Tareas\n\n1. a\n\n## Cierre\n\ndone\n");
        std::fs::create_dir_all(root.join("specs/0003-none")).expect("dir");
        std::fs::create_dir_all(root.join("specs/0004-dir/spec.md")).expect("a directory as spec");
        let (specs, warnings) = active_specs(&root);
        assert_eq!(
            specs,
            vec![("0001-open".to_owned(), vec!["1. a".to_owned()])]
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("0004-dir"));
        assert_eq!(active_specs(&scratch("no-specs")), (Vec::new(), Vec::new()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn director_review_and_receipt_problems_follow_the_merge_tolerance() {
        let checked = |correlation: &str, differs: &[&str]| ReviewState::Checked {
            correlation: correlation.to_owned(),
            differs: differs.iter().map(|d| (*d).to_owned()).collect(),
            hash: "h".to_owned(),
        };
        assert_eq!(review_problem(&checked("correlated", &[])), None);
        assert_eq!(
            review_problem(&checked("changed-after-review", &["base"])),
            None
        );
        assert!(
            review_problem(&checked("changed-after-review", &["content"]))
                .is_some_and(|w| w.contains("content differs"))
        );
        assert!(review_problem(&checked("unavailable", &[])).is_some());
        assert!(review_problem(&ReviewState::Missing("none".to_owned())).is_some());
        assert!(review_problem(&ReviewState::NotApproved).is_some_and(|w| w.contains("APPROVED")));
        assert!(review_problem(&ReviewState::Unsealed("changed".to_owned())).is_some());
        assert!(
            review_problem(&ReviewState::TargetMismatch(None))
                .is_some_and(|w| w.contains("no target"))
        );
        assert_eq!(
            receipt_problem(&ReceiptState::Ok {
                hash: "h".to_owned()
            }),
            None
        );
        for state in [
            ReceiptState::Unavailable("gone".to_owned()),
            ReceiptState::Stale(vec!["gate".to_owned()]),
            ReceiptState::Findings {
                uncovered: vec!["a".to_owned()],
                drift: vec![],
            },
        ] {
            assert!(receipt_problem(&state).is_some());
        }
    }

    fn inbox_of(checkout: &Path, name: &str) -> Result<Vec<Message>, ChannelError> {
        take_inbox(&checkout.join("store"), checkout, name)
    }

    fn channel_checkout(name: &str) -> std::path::PathBuf {
        let dir = scratch(name);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn director_inbox_concurrent_readers_deliver_each_message_once() {
        let checkout = channel_checkout("channel-race");
        report(
            &checkout,
            DIRECTOR,
            &signer(),
            "only once",
            at("2026-12-05T10:00:00Z"),
        )
        .expect("report");
        let total: usize = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| inbox_of(&checkout, DIRECTOR).expect("inbox").len()))
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().expect("thread"))
                .sum()
        });
        assert_eq!(total, 1);
        let _ = std::fs::remove_dir_all(&checkout);
    }

    #[test]
    fn director_lease_future_dated_beyond_skew_is_not_live() {
        let now = at("2026-12-05T10:00:00Z");
        let lease = |renewed_at: &str| Lease {
            session: "s".to_owned(),
            engine: "claude".to_owned(),
            checkout: "/c".to_owned(),
            renewed_at: renewed_at.to_owned(),
        };
        assert!(lease("2026-12-05T10:04:00Z").is_live(now));
        assert!(!lease("2026-12-05T10:04:00Z").is_future_dated(now));
        assert!(!lease("2026-12-05T11:00:00Z").is_live(now));
        assert!(lease("2026-12-05T11:00:00Z").is_future_dated(now));
        assert!(!lease("garbage").is_live(now));
        assert!(!lease("garbage").is_future_dated(now));
    }

    #[test]
    fn director_channel_report_then_inbox_moves_messages_to_read() {
        let checkout = channel_checkout("channel");
        let t1 = at("2026-12-05T10:00:00Z");
        let t2 = at("2026-12-05T10:00:01Z");
        report(&checkout, DIRECTOR, &signer(), "PR 9 ready", t1).expect("report");
        report(&checkout, DIRECTOR, &signer(), "blocked on CI", t2).expect("report");
        report(&checkout, "worker-1", &signer(), "take task 3", t1).expect("assign");
        let inbox = inbox_of(&checkout, DIRECTOR).expect("inbox");
        assert_eq!(
            inbox.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            ["PR 9 ready", "blocked on CI"]
        );
        assert_eq!(inbox[0].from, signer());
        assert_eq!(inbox[0].to, "director");
        assert!(inbox_of(&checkout, DIRECTOR).expect("again").is_empty());
        assert!(checkout.join(CHANNEL_DIR).join("inbox/read").is_dir());
        let outbox = inbox_of(&checkout, "worker-1").expect("outbox");
        assert_eq!(outbox.len(), 1);
        assert!(checkout.join(CHANNEL_DIR).join("outbox/worker-1").is_dir());
        assert!(inbox_of(&checkout, "nobody").expect("none").is_empty());
        let _ = std::fs::remove_dir_all(&checkout);
    }

    #[test]
    fn director_channel_same_instant_reports_do_not_collide() {
        let checkout = channel_checkout("channel-same");
        let now = at("2026-12-05T10:00:00Z");
        for n in 0..3 {
            report(&checkout, DIRECTOR, &signer(), &format!("m{n}"), now).expect("report");
        }
        assert_eq!(inbox_of(&checkout, DIRECTOR).expect("inbox").len(), 3);
        let _ = std::fs::remove_dir_all(&checkout);
    }

    #[test]
    fn director_channel_refuses_bad_names_bodies_and_corrupt_files() {
        let checkout = channel_checkout("channel-bad");
        let now = at("2026-12-05T10:00:00Z");
        for name in ["", "../x", "a/b", ".hidden", "a b", &"x".repeat(65)] {
            assert_eq!(
                report(&checkout, name, &signer(), "hi", now),
                Err(ChannelError::BadName(name.to_owned()))
            );
            assert_eq!(
                inbox_of(&checkout, name),
                Err(ChannelError::BadName(name.to_owned()))
            );
        }
        assert_eq!(
            report(&checkout, DIRECTOR, &signer(), "  ", now),
            Err(ChannelError::EmptyBody)
        );
        assert_eq!(
            report(
                &checkout,
                DIRECTOR,
                &signer(),
                &"x".repeat(MAX_BODY + 1),
                now
            ),
            Err(ChannelError::TooLong)
        );
        assert!(!checkout.join(CHANNEL_DIR).exists(), "nothing was written");
        report(&checkout, DIRECTOR, &signer(), "ok", now).expect("report");
        let inbox_dir = checkout.join(CHANNEL_DIR).join("inbox");
        std::fs::write(inbox_dir.join("999-bad.json"), "garbage").expect("write");
        assert!(matches!(
            inbox_of(&checkout, DIRECTOR),
            Err(ChannelError::Corrupt(..))
        ));
        assert!(
            !inbox_dir.join("read").exists(),
            "a damaged file fails the call before anything moves"
        );
        let _ = std::fs::remove_dir_all(&checkout);
    }
}
