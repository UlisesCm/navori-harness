//! The class-(a) decision log: `~/.navori/autonomy/<repoId>/decisions.jsonl`, append-only.
//!
//! Every line is `{at, rule, decision, signer: {engine, session, checkout}, evidence: [...]}`,
//! plus `pr` and `sha` for the entries a merge is bound to. A line is appended under
//! [`with_file_lock`] with one `O_APPEND` write and an `fsync`, so concurrent writers produce one
//! intact line each. A lock or write failure is an error: `navori merge` then refuses, because no
//! log means no merge (spec 0073 C8).

use crate::fs_write::OpenWrite as _;
use crate::platform::fsmeta::DirBuilderModeExt as _;
use std::fmt;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use crate::lockfile::{LockError, LockOptions, with_file_lock};

/// Name of the log inside the repo's store directory.
pub const DECISIONS_FILE: &str = "decisions.jsonl";

/// The lock every write of the store (log and lease) takes.
pub const LOCK_FILE: &str = "store.lock";

/// The rule id of the director's independent review of a PR at a sha. It is not a flight rule: it
/// is the evidence `navori merge` asks for on every autonomous merge.
pub const SECOND_REVIEW: &str = "second-review";

/// Who signed a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signer {
    /// `claude` or `pi`.
    pub engine: String,
    /// The session id the engine exports.
    pub session: String,
    /// The checkout the command ran in.
    pub checkout: String,
}

/// One log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// RFC 3339 time.
    pub at: String,
    /// The flight rule id, or [`SECOND_REVIEW`].
    pub rule: String,
    /// What was decided.
    pub decision: String,
    /// Who signed it.
    pub signer: Signer,
    /// URLs, paths and hashes that back it.
    pub evidence: Vec<String>,
    /// The PR the decision is about, when it is about one.
    pub pr: Option<u64>,
    /// The head sha the decision is about.
    pub sha: Option<String>,
}

impl Entry {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "at": self.at,
            "rule": self.rule,
            "decision": self.decision,
            "signer": {
                "engine": self.signer.engine,
                "session": self.signer.session,
                "checkout": self.signer.checkout,
            },
            "evidence": self.evidence,
        });
        if let Some(pr) = self.pr {
            value["pr"] = json!(pr);
        }
        if let Some(sha) = &self.sha {
            value["sha"] = json!(sha);
        }
        value
    }
}

/// Why a line was not appended.
#[derive(Debug)]
pub enum DecisionError {
    /// The store directory could not be created.
    Directory(std::io::Error),
    /// The lock could not be taken.
    Lock(LockError),
    /// The line could not be written.
    Write(std::io::Error),
}

impl fmt::Display for DecisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Directory(error) => write!(f, "cannot create the autonomy store: {error}"),
            Self::Lock(LockError::Timeout) => {
                write!(f, "the autonomy store lock stayed held past its timeout")
            }
            Self::Lock(LockError::Io(error)) => {
                write!(f, "cannot take the autonomy store lock: {error}")
            }
            Self::Write(error) => write!(f, "cannot write {DECISIONS_FILE}: {error}"),
        }
    }
}

impl std::error::Error for DecisionError {}

/// Creates the store directory (mode 0700) when it does not exist.
///
/// # Errors
/// Any I/O failure other than the directory already existing.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    if let Some(parent) = dir.parent() {
        crate::fs_write::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// Runs `f` holding the store lock of `dir`.
///
/// # Errors
/// [`DecisionError::Directory`] or [`DecisionError::Lock`]; `f` did not run.
pub fn locked<T>(
    dir: &Path,
    options: LockOptions,
    f: impl FnOnce() -> T,
) -> Result<T, DecisionError> {
    ensure_dir(dir).map_err(DecisionError::Directory)?;
    with_file_lock(&dir.join(LOCK_FILE), options, f).map_err(DecisionError::Lock)
}

fn write_line(dir: &Path, entry: &Entry) -> std::io::Result<()> {
    let mut line = entry.to_json().to_string();
    line.push('\n');
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open_write(dir.join(DECISIONS_FILE))?;
    file.write_all(line.as_bytes())?;
    file.sync_all()
}

/// Appends `entry` under the store lock.
///
/// # Errors
/// [`DecisionError`]: nothing is written when the lock cannot be taken.
pub fn append(dir: &Path, entry: &Entry) -> Result<(), DecisionError> {
    append_with(dir, entry, LockOptions::default())
}

/// [`append`] with an explicit lock budget.
///
/// # Errors
/// [`DecisionError`].
pub fn append_with(dir: &Path, entry: &Entry, options: LockOptions) -> Result<(), DecisionError> {
    locked(dir, options, || write_line(dir, entry))?.map_err(DecisionError::Write)
}

/// Every well-formed line of the log, oldest first; a missing log is empty and a damaged line is
/// skipped (it grants nothing).
///
/// # Errors
/// The log exists and cannot be read.
pub fn read_all(dir: &Path) -> std::io::Result<Vec<Value>> {
    match std::fs::read_to_string(dir.join(DECISIONS_FILE)) {
        Ok(text) => Ok(text
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(Value::is_object)
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Whether the log holds the director's second review of `pr` at `sha`.
///
/// # Errors
/// The log exists and cannot be read.
pub fn has_second_review(dir: &Path, pr: u64, sha: &str) -> std::io::Result<bool> {
    Ok(read_all(dir)?.iter().any(|line| {
        line.get("rule").and_then(Value::as_str) == Some(SECOND_REVIEW)
            && line.get("pr").and_then(Value::as_u64) == Some(pr)
            && line.get("sha").and_then(Value::as_str) == Some(sha)
    }))
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .expect("tmp")
            .join(format!("navori-decisions-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn entry(rule: &str, n: u64) -> Entry {
        Entry {
            at: "2026-12-05T00:00:00Z".to_owned(),
            rule: rule.to_owned(),
            decision: format!("decision {n}"),
            signer: Signer {
                engine: "claude".to_owned(),
                session: "s1".to_owned(),
                checkout: "/repo".to_owned(),
            },
            evidence: vec![format!("pr:#{n}")],
            pr: Some(n),
            sha: Some("a".repeat(40)),
        }
    }

    #[test]
    fn decisions_append_writes_one_json_line_with_signer_and_evidence() {
        let dir = scratch("one");
        append(&dir, &entry("merge-integration", 7)).expect("append");
        let lines = read_all(&dir).expect("read");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["rule"], "merge-integration");
        assert_eq!(lines[0]["signer"]["session"], "s1");
        assert_eq!(lines[0]["evidence"][0], "pr:#7");
        assert_eq!(lines[0]["pr"], 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decisions_concurrent_appenders_produce_one_line_each() {
        let dir = Arc::new(scratch("many"));
        ensure_dir(&dir).expect("dir");
        let writers: Vec<_> = (0..8)
            .map(|n| {
                let dir = Arc::clone(&dir);
                std::thread::spawn(move || {
                    let options = LockOptions {
                        timeout: Duration::from_secs(30),
                        ..LockOptions::default()
                    };
                    append_with(&dir, &entry("merge-integration", n), options)
                })
            })
            .collect();
        for writer in writers {
            writer.join().expect("thread").expect("append");
        }
        let text = std::fs::read_to_string(dir.join(DECISIONS_FILE)).expect("log");
        assert_eq!(text.lines().count(), 8);
        assert_eq!(read_all(&dir).expect("read").len(), 8, "every line intact");
        let _ = std::fs::remove_dir_all(&*dir);
    }

    #[test]
    fn decisions_a_held_lock_refuses_and_writes_nothing() {
        let dir = scratch("lock");
        ensure_dir(&dir).expect("dir");
        std::fs::write(dir.join(LOCK_FILE), "1\n").expect("held lock");
        let options = LockOptions {
            timeout: Duration::from_millis(120),
            ..LockOptions::default()
        };
        let result = append_with(&dir, &entry("merge-integration", 1), options);
        assert!(matches!(
            result,
            Err(DecisionError::Lock(LockError::Timeout))
        ));
        assert!(!dir.join(DECISIONS_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decisions_a_write_failure_refuses() {
        let dir = scratch("write");
        ensure_dir(&dir).expect("dir");
        std::fs::create_dir(dir.join(DECISIONS_FILE)).expect("a directory in its place");
        let result = append(&dir, &entry("merge-integration", 1));
        assert!(matches!(result, Err(DecisionError::Write(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decisions_second_review_matches_the_pr_and_the_sha() {
        let dir = scratch("second");
        append(&dir, &entry(SECOND_REVIEW, 5)).expect("append");
        append(&dir, &entry("merge-integration", 6)).expect("append");
        let sha = "a".repeat(40);
        assert!(has_second_review(&dir, 5, &sha).expect("read"));
        assert!(!has_second_review(&dir, 5, &"b".repeat(40)).expect("read"));
        assert!(
            !has_second_review(&dir, 6, &sha).expect("read"),
            "another rule"
        );
        assert!(!has_second_review(&dir, 9, &sha).expect("read"));
        let missing = scratch("none");
        assert!(!has_second_review(&missing, 5, &sha).expect("read"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
