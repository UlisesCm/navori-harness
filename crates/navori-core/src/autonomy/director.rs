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

use std::fmt;
use std::path::Path;
use std::str::FromStr as _;

use serde_json::{Value, json};

use super::decisions::{DecisionError, SECOND_REVIEW, locked};
use super::flight_rules::{Class, FlightRules};
use crate::atomic;
use crate::lockfile::LockOptions;

/// Name of the lease inside the repo's store directory.
pub const LEASE_FILE: &str = "director.lease";

/// A lease not renewed for this long is expired.
pub const LEASE_TTL_SECS: i64 = 30 * 60;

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

    /// Whether it was renewed within the TTL of `now`. An unreadable time is not live.
    #[must_use]
    pub fn is_live(&self, now: jiff::Timestamp) -> bool {
        jiff::Timestamp::from_str(&self.renewed_at)
            .ok()
            .is_some_and(|at| now.as_second() - at.as_second() < LEASE_TTL_SECS)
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
    atomic::write_file_atomic(&dir.join(LEASE_FILE), format!("{text}\n").as_bytes())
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

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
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
}
