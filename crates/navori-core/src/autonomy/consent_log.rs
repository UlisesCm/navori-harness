//! The log of consent state changes (spec 0082, R8): append-only JSON lines in the repo's store,
//! `~/.navori/autonomy/<repoId>/consent-log.jsonl`, outside the work tree.
//!
//! One line per change, written only by the paths that already change the state: `consent`
//! (`granted`), `revoke` (`revoked`) and a [`super::consent::reconcile`] that really deletes
//! (`deleted`, with the component). [`super::consent::effective`] stays pure and never logs. A line
//! carries no absolute path and no remote URL: the checkout is relative to `HOME` (`~/…`).
//! Writing is best effort: a failure never fails the operation that was logged.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::consent::Component;
use super::{RepoIdentity, identity, now_rfc3339, store_root};

/// File name inside the repo's store directory.
pub const LOG_FILE: &str = "consent-log.jsonl";

/// What changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A consent was stored.
    Granted,
    /// The owner revoked the consent.
    Revoked,
    /// A stale consent was deleted by a non-hook path.
    Deleted,
}

impl Event {
    /// The value written in the `event` field.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Revoked => "revoked",
            Self::Deleted => "deleted",
        }
    }
}

/// The log file of a repo.
#[must_use]
pub fn log_path(home: &Path, id: &RepoIdentity) -> PathBuf {
    store_root(home).join(id.repo_id()).join(LOG_FILE)
}

/// `path` relative to `home` as `~/…`; a path outside `HOME` keeps only its last component, so
/// the line never holds an absolute path.
fn display_checkout(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    }
}

/// The JSON line of one state change.
fn line(home: &Path, checkout: &Path, event: Event, component: Option<Component>) -> String {
    let mut value = json!({
        "at": now_rfc3339(),
        "event": event.as_str(),
        "navoriVersion": crate::STAMP_VERSION,
        "checkout": display_checkout(home, checkout),
    });
    if let (Some(component), Some(map)) = (component, value.as_object_mut()) {
        map.insert(
            "component".to_owned(),
            Value::String(component.as_str().to_owned()),
        );
    }
    value.to_string()
}

fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        crate::platform::fsmeta::dir_private(dir)?;
    }
    // Read + atomic rewrite: the log is small and a concurrent append is rare enough to accept.
    let mut content = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    content.extend_from_slice(line.as_bytes());
    content.push(b'\n');
    crate::atomic::write_file_atomic(
        &crate::contain::Scope::Unscoped("per-user autonomy consent log"),
        path,
        &content,
    )
}

/// Appends one line for `event` done in `checkout`. Best effort: a failure is returned for a
/// caller that wants to report it and is otherwise ignored.
///
/// # Errors
/// Any I/O failure creating or appending to the log.
pub fn record(
    home: &Path,
    id: &RepoIdentity,
    checkout: &Path,
    event: Event,
    component: Option<Component>,
) -> std::io::Result<()> {
    append(&log_path(home, id), &line(home, checkout, event, component))
}

/// The lines of the log of the repo `checkout` belongs to (empty when nothing was recorded).
///
/// # Errors
/// A message when the checkout is not in a repo with an `origin`, or the log cannot be read.
pub fn read(checkout: &Path, home: &Path) -> Result<Vec<String>, String> {
    let id =
        identity(checkout).map_err(|_| "not inside a git repository with an origin".to_owned())?;
    let path = log_path(home, &id);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    #[test]
    fn checkout_is_relative_to_home_and_never_absolute() {
        let home = Path::new("/Users/me");
        assert_eq!(
            display_checkout(home, Path::new("/Users/me/dev/repo")),
            "~/dev/repo"
        );
        assert_eq!(display_checkout(home, Path::new("/Users/me")), "~");
        assert_eq!(
            display_checkout(home, Path::new("/tmp/elsewhere/repo")),
            "repo"
        );
    }

    #[test]
    fn a_line_has_the_documented_fields_only() {
        let home = Path::new("/Users/me");
        let text = line(
            home,
            Path::new("/Users/me/dev/repo"),
            Event::Deleted,
            Some(Component::Remote),
        );
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["event"], "deleted");
        assert_eq!(value["component"], "remote");
        assert_eq!(value["checkout"], "~/dev/repo");
        assert_eq!(value["navoriVersion"], crate::STAMP_VERSION);
        assert!(value["at"].as_str().is_some_and(|at| at.ends_with('Z')));
        assert_eq!(value.as_object().map(serde_json::Map::len), Some(5));
        let granted: Value =
            serde_json::from_str(&line(home, home, Event::Granted, None)).expect("json");
        assert!(granted.get("component").is_none());
    }
}
