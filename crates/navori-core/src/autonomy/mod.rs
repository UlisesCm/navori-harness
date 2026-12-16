//! Per-project autonomy (spec 0073): the `autonomy` key of the project's `navori.config.json`, the
//! repo identity, the flight rules and the consent that ties them together.
//!
//! The key is read only from the project file of the checkout, in raw form, never from an
//! inherited layer. Everything here is a seatbelt against skipping a step by accident, not a
//! boundary: the agent runs as the same user. Rulesets and credentials are the boundary.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr as _;

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

pub mod consent;
pub mod decisions;
pub mod director;
pub mod flight_rules;
pub mod github;
pub mod live;
pub mod merge;
pub mod overlay;

/// The project file the key lives in.
pub const CONFIG_FILE: &str = "navori.config.json";

/// The autonomy scale. Order matters: a lower level never grants what a higher one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    /// Nothing beyond today's behaviour.
    Off,
    /// Spec 0065. Validated here; it grants nothing beyond `off` in 0073.
    Routine,
    /// A director session merges through `navori merge`.
    Orchestrated,
}

impl Mode {
    /// The value as written in the config and in `consent.json`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Routine => "routine",
            Self::Orchestrated => "orchestrated",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Self::Off),
            "routine" => Some(Self::Routine),
            "orchestrated" => Some(Self::Orchestrated),
            _ => None,
        }
    }
}

/// How far the main session delivers on its own (spec 0076 R1). Unlike [`Mode`] it needs no consent:
/// it only removes questions the host would ask, never a guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Commit locally; push and PR stay with the user.
    Commit,
    /// Push the work branch and open a draft PR into the PR target (the default).
    Pr,
    /// As `pr`, and merge through the director. Without `mode: orchestrated` and a valid
    /// consent it behaves as `pr` at runtime; the parse accepts it.
    Merge,
}

impl Delivery {
    /// The value as written in the config.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Pr => "pr",
            Self::Merge => "merge",
        }
    }

    /// Whether the session may publish a draft PR without asking: `pr` and `merge`.
    #[must_use]
    pub const fn publishes_pr(self) -> bool {
        matches!(self, Self::Pr | Self::Merge)
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "commit" => Some(Self::Commit),
            "pr" => Some(Self::Pr),
            "merge" => Some(Self::Merge),
            _ => None,
        }
    }
}

/// How `navori merge` asks GitHub to merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    /// A merge commit (the default).
    Merge,
    /// A squash commit.
    Squash,
    /// A rebase.
    Rebase,
}

impl MergeMethod {
    /// The value as written in the config.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
}

/// A red check the project tolerates, with the issue that tracks it and the day it stops counting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownRed {
    /// Workflow name of the check; `None` for a check that has no workflow (a GitHub-app check or a
    /// commit status).
    pub workflow: Option<String>,
    /// Job name of the check.
    pub job: String,
    /// The open issue that tracks the red.
    pub issue: u64,
    /// ISO date (`YYYY-MM-DD`) or RFC 3339 timestamp, as written.
    pub expires: String,
}

/// The parsed `autonomy` key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autonomy {
    /// The level the project declares.
    pub mode: Mode,
    /// How far the session delivers; `pr` when not declared.
    pub delivery: Delivery,
    /// Whether `delivery` was written in the config (it only enters the consent hash then).
    pub delivery_declared: bool,
    /// Exact branch names `navori merge` may target; never `main`.
    pub integration_branches: Vec<String>,
    /// The merge method.
    pub merge_method: MergeMethod,
    /// Tolerated reds. Only the copy read from the base branch counts when merging.
    pub known_reds: Vec<KnownRed>,
}

/// An invalid `autonomy` key or project file, naming the key path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutonomyError {
    /// Key path, e.g. `autonomy.knownReds[0].expires`.
    pub path: String,
    /// What is wrong with it.
    pub message: String,
}

impl fmt::Display for AutonomyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for AutonomyError {}

fn invalid(path: impl Into<String>, message: impl Into<String>) -> AutonomyError {
    AutonomyError {
        path: path.into(),
        message: message.into(),
    }
}

const KEYS: [&str; 5] = [
    "mode",
    "delivery",
    "integrationBranches",
    "mergeMethod",
    "knownReds",
];
const RED_KEYS: [&str; 4] = ["workflow", "job", "issue", "expires"];

fn string_field<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a str, AutonomyError> {
    match object.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
        Some(_) => Err(invalid(
            format!("{path}.{key}"),
            "must be a non-empty string",
        )),
        None => Err(invalid(format!("{path}.{key}"), "is required")),
    }
}

fn valid_expiry(text: &str) -> bool {
    jiff::civil::Date::from_str(text).is_ok() || jiff::Timestamp::from_str(text).is_ok()
}

fn parse_known_red(value: &Value, path: &str) -> Result<KnownRed, AutonomyError> {
    let Value::Object(object) = value else {
        return Err(invalid(path, "must be an object"));
    };
    if let Some(extra) = object.keys().find(|k| !RED_KEYS.contains(&k.as_str())) {
        return Err(invalid(format!("{path}.{extra}"), "unknown key"));
    }
    let workflow = if object.contains_key("workflow") {
        Some(string_field(object, "workflow", path)?.to_owned())
    } else {
        None
    };
    let job = string_field(object, "job", path)?.to_owned();
    let issue = match object.get("issue") {
        Some(Value::Number(n)) => n
            .as_u64()
            .filter(|n| *n >= 1)
            .ok_or_else(|| invalid(format!("{path}.issue"), "must be a positive integer"))?,
        Some(_) => {
            return Err(invalid(
                format!("{path}.issue"),
                "must be a positive integer",
            ));
        }
        None => return Err(invalid(format!("{path}.issue"), "is required")),
    };
    let expires = string_field(object, "expires", path)?;
    if !valid_expiry(expires) {
        return Err(invalid(
            format!("{path}.expires"),
            "must be an ISO date (YYYY-MM-DD) or timestamp",
        ));
    }
    Ok(KnownRed {
        workflow,
        job,
        issue,
        expires: expires.to_owned(),
    })
}

fn parse_branches(value: &Value, path: &str) -> Result<Vec<String>, AutonomyError> {
    let Value::Array(items) = value else {
        return Err(invalid(path, "must be an array of branch names"));
    };
    let mut out: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let at = format!("{path}[{index}]");
        let Value::String(name) = item else {
            return Err(invalid(at, "must be a string"));
        };
        if name.trim().is_empty() || name.trim() != name {
            return Err(invalid(at, "must be a non-empty branch name"));
        }
        if name.contains(['*', '?', '[', ']', '{', '}']) {
            return Err(invalid(
                at,
                "must be an exact branch name, without wildcards",
            ));
        }
        if name == "main" {
            return Err(invalid(at, "must not be main: main is only for the owner"));
        }
        if out.contains(name) {
            return Err(invalid(at, "is repeated"));
        }
        out.push(name.clone());
    }
    Ok(out)
}

/// Parses the value of the `autonomy` key.
///
/// # Errors
/// [`AutonomyError`] naming the first invalid key path.
pub fn parse(value: &Value) -> Result<Autonomy, AutonomyError> {
    let Value::Object(object) = value else {
        return Err(invalid("autonomy", "must be an object"));
    };
    if let Some(extra) = object.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(invalid(format!("autonomy.{extra}"), "unknown key"));
    }
    let mode = match object.get("mode") {
        None => Mode::Off,
        Some(Value::String(text)) => Mode::parse(text).ok_or_else(|| {
            invalid(
                "autonomy.mode",
                "must be \"off\", \"routine\" or \"orchestrated\"",
            )
        })?,
        Some(_) => {
            return Err(invalid(
                "autonomy.mode",
                "must be \"off\", \"routine\" or \"orchestrated\"",
            ));
        }
    };
    let delivery = match object.get("delivery") {
        None => Delivery::Pr,
        Some(Value::String(text)) => Delivery::parse(text).ok_or_else(|| {
            invalid(
                "autonomy.delivery",
                "must be \"commit\", \"pr\" or \"merge\"",
            )
        })?,
        Some(_) => {
            return Err(invalid(
                "autonomy.delivery",
                "must be \"commit\", \"pr\" or \"merge\"",
            ));
        }
    };
    let integration_branches = match object.get("integrationBranches") {
        None => Vec::new(),
        Some(value) => parse_branches(value, "autonomy.integrationBranches")?,
    };
    let merge_method = match object.get("mergeMethod") {
        None => MergeMethod::Merge,
        Some(Value::String(text)) => match text.as_str() {
            "merge" => MergeMethod::Merge,
            "squash" => MergeMethod::Squash,
            "rebase" => MergeMethod::Rebase,
            _ => {
                return Err(invalid(
                    "autonomy.mergeMethod",
                    "must be \"merge\", \"squash\" or \"rebase\"",
                ));
            }
        },
        Some(_) => {
            return Err(invalid(
                "autonomy.mergeMethod",
                "must be \"merge\", \"squash\" or \"rebase\"",
            ));
        }
    };
    let known_reds = match object.get("knownReds") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_known_red(item, &format!("autonomy.knownReds[{index}]")))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(invalid("autonomy.knownReds", "must be an array")),
    };
    Ok(Autonomy {
        mode,
        delivery,
        delivery_declared: object.contains_key("delivery"),
        integration_branches,
        merge_method,
        known_reds,
    })
}

/// Reads the `autonomy` key from the bytes of a `navori.config.json`: `Ok(None)` without the key.
///
/// # Errors
/// [`AutonomyError`] for invalid JSON or an invalid key.
pub fn read_bytes(bytes: &[u8]) -> Result<Option<Autonomy>, AutonomyError> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|error| invalid(CONFIG_FILE, format!("invalid JSON: {error}")))?;
    match root.get("autonomy") {
        None => Ok(None),
        Some(value) => parse(value).map(Some),
    }
}

/// The effective delivery of a read `autonomy` key: no key means `pr` (spec 0076 R1).
#[must_use]
pub fn effective_delivery(declared: Option<&Autonomy>) -> Delivery {
    declared.map_or(Delivery::Pr, |autonomy| autonomy.delivery)
}

/// Reads the key from the project file of `checkout` (never from an inherited layer): `Ok(None)`
/// without the file or without the key.
///
/// # Errors
/// [`AutonomyError`] for an unreadable file, invalid JSON or an invalid key.
pub fn read(checkout: &Path) -> Result<Option<Autonomy>, AutonomyError> {
    let path = checkout.join(CONFIG_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => read_bytes(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(invalid(CONFIG_FILE, format!("cannot be read: {error}"))),
    }
}

fn reds_value(reds: &[KnownRed]) -> Value {
    Value::Array(
        reds.iter()
            .map(|red| {
                let mut entry = json!({
                    "job": red.job,
                    "issue": red.issue,
                    "expires": red.expires,
                });
                if let (Some(workflow), Some(map)) = (&red.workflow, entry.as_object_mut()) {
                    map.insert("workflow".to_owned(), Value::String(workflow.clone()));
                }
                entry
            })
            .collect(),
    )
}

/// Hex sha256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Hash of the subtree without `knownReds`, over canonical JSON (sorted keys, defaults applied).
#[must_use]
pub fn hash_autonomy(autonomy: &Autonomy) -> String {
    let mut value = json!({
        "mode": autonomy.mode.as_str(),
        "integrationBranches": autonomy.integration_branches,
        "mergeMethod": autonomy.merge_method.as_str(),
    });
    // Only when declared: consents given before `delivery` existed keep their hash.
    if autonomy.delivery_declared
        && let Value::Object(map) = &mut value
    {
        map.insert("delivery".to_owned(), json!(autonomy.delivery.as_str()));
    }
    sha256_hex(value.to_string().as_bytes())
}

/// Hash of the `knownReds` of each integration branch as read from `origin/<branch>`: the same
/// copy `navori merge` reads, so the checkout's own list never counts. A branch whose copy cannot
/// be read hashes as `null`.
#[must_use]
pub fn hash_known_reds(by_branch: &BTreeMap<String, Option<Vec<KnownRed>>>) -> String {
    let mut map = Map::new();
    for (branch, reds) in by_branch {
        map.insert(
            branch.clone(),
            reds.as_deref().map_or(Value::Null, reds_value),
        );
    }
    sha256_hex(Value::Object(map).to_string().as_bytes())
}

/// The `knownReds` of `origin/<branch>:navori.config.json`; `None` when that cannot be read or is
/// invalid. A copy without the key is an empty list.
#[must_use]
pub fn known_reds_of_base(checkout: &Path, branch: &str) -> Option<Vec<KnownRed>> {
    let bytes = git_bytes(
        checkout,
        &["show", &format!("origin/{branch}:{CONFIG_FILE}")],
    )?;
    match read_bytes(&bytes) {
        Ok(None) => Some(Vec::new()),
        Ok(Some(autonomy)) => Some(autonomy.known_reds),
        Err(_) => None,
    }
}

// --- repo identity ------------------------------------------------------------------------------

/// Runs `git -C dir args` with the variables that redirect git removed, so the answer is about
/// `dir` and not about a repo the caller's environment points at.
pub(crate) fn git_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

/// Trimmed stdout of a git command run in `dir`.
pub(crate) fn git_text(dir: &Path, args: &[&str]) -> Option<String> {
    let bytes = git_bytes(dir, args)?;
    Some(String::from_utf8_lossy(&bytes).trim().to_owned())
}

/// Why a repo has no autonomy identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    /// `dir` is not inside a git repository.
    NotARepo,
    /// The repo has no `origin` remote: without it there is no autonomy.
    NoOrigin,
}

/// Where a checkout is, in terms of the repo it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoIdentity {
    /// Canonical git common directory, shared by every worktree.
    pub common_dir: PathBuf,
    /// Normalised `origin` remote (`host/owner/name`).
    pub remote: String,
    /// The main checkout: the first entry of `git worktree list`.
    pub main_checkout: PathBuf,
    /// The top level of the checkout `identity` was asked about.
    pub toplevel: PathBuf,
    /// Whether that checkout is a linked worktree.
    pub linked: bool,
}

impl RepoIdentity {
    /// `sha256(common dir + "\n" + remote)[..16]`: the name of the repo's store.
    #[must_use]
    pub fn repo_id(&self) -> String {
        let seed = format!("{}\n{}", self.common_dir.display(), self.remote);
        sha256_hex(seed.as_bytes())[..16].to_owned()
    }
}

/// Normalises a remote URL to `host/owner/name`: no scheme, user, trailing `.git` or slash, and
/// the scp form `git@host:owner/name` spelled like the URL form. Local paths stay as they are.
#[must_use]
pub fn normalize_remote(url: &str) -> String {
    let url = url.trim();
    let rest = if let Some((_, after)) = url.split_once("://") {
        match after.split_once('/') {
            Some((authority, path)) => {
                let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
                format!("{host}/{path}")
            }
            None => after.to_owned(),
        }
    } else if !url.starts_with(['/', '.', '~']) && url.contains(':') {
        let (authority, path) = url.split_once(':').unwrap_or((url, ""));
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        format!("{host}/{}", path.trim_start_matches('/'))
    } else {
        url.to_owned()
    };
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    match rest.split_once('/') {
        Some((host, path)) if !url.starts_with(['/', '.', '~']) => {
            format!("{}/{path}", host.to_lowercase())
        }
        _ => rest.to_owned(),
    }
}

/// The identity of the repo `dir` is in.
///
/// # Errors
/// [`IdentityError::NotARepo`] outside a repo, [`IdentityError::NoOrigin`] without `origin`.
pub fn identity(dir: &Path) -> Result<RepoIdentity, IdentityError> {
    let canon = |text: String| std::fs::canonicalize(&text).unwrap_or_else(|_| PathBuf::from(text));
    let common = git_text(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok_or(IdentityError::NotARepo)?;
    let git_dir = git_text(dir, &["rev-parse", "--path-format=absolute", "--git-dir"])
        .ok_or(IdentityError::NotARepo)?;
    let toplevel =
        git_text(dir, &["rev-parse", "--show-toplevel"]).ok_or(IdentityError::NotARepo)?;
    let common_dir = canon(common);
    let linked = canon(git_dir) != common_dir;
    let main_checkout = git_text(dir, &["worktree", "list", "--porcelain"])
        .and_then(|text| {
            text.lines()
                .next()
                .and_then(|line| line.strip_prefix("worktree "))
                .map(|path| canon(path.to_owned()))
        })
        .unwrap_or_else(|| canon(toplevel.clone()));
    let remote = git_text(dir, &["remote", "get-url", "origin"])
        .filter(|url| !url.is_empty())
        .ok_or(IdentityError::NoOrigin)?;
    Ok(RepoIdentity {
        common_dir,
        remote: normalize_remote(&remote),
        main_checkout,
        toplevel: canon(toplevel),
        linked,
    })
}

/// Today's UTC date as `YYYY-MM-DD`.
#[must_use]
pub fn today_utc() -> String {
    jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .to_string()
}

/// The current instant as an RFC 3339 timestamp.
#[must_use]
pub fn now_rfc3339() -> String {
    jiff::Timestamp::now().to_string()
}

/// `<home>/.navori/autonomy`: the store outside the work tree.
#[must_use]
pub fn store_root(home: &Path) -> PathBuf {
    home.join(".navori").join("autonomy")
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn read_value(text: &str) -> Result<Option<Autonomy>, AutonomyError> {
        read_bytes(text.as_bytes())
    }

    fn err_path(text: &str) -> String {
        read_value(text).map_or_else(|e| e.path, |_| String::new())
    }

    #[test]
    fn autonomy_absent_key_and_defaults() {
        assert_eq!(read_value("{}"), Ok(None));
        let parsed = read_value(r#"{"autonomy":{}}"#).ok().flatten();
        let parsed = parsed.expect("key present");
        assert_eq!(parsed.mode, Mode::Off);
        assert_eq!(parsed.delivery, Delivery::Pr);
        assert!(!parsed.delivery_declared);
        assert_eq!(parsed.merge_method, MergeMethod::Merge);
        assert!(parsed.integration_branches.is_empty());
    }

    #[test]
    fn autonomy_delivery_defaults_to_pr_with_or_without_the_key() {
        assert_eq!(effective_delivery(None), Delivery::Pr);
        let declared = read_value(r#"{"autonomy":{"mode":"off"}}"#).ok().flatten();
        assert_eq!(effective_delivery(declared.as_ref()), Delivery::Pr);
        assert!(Delivery::Pr.publishes_pr() && Delivery::Merge.publishes_pr());
        assert!(!Delivery::Commit.publishes_pr());
    }

    #[test]
    fn autonomy_delivery_accepts_each_value_and_rejects_others() {
        for (text, want) in [
            ("commit", Delivery::Commit),
            ("pr", Delivery::Pr),
            ("merge", Delivery::Merge),
        ] {
            let json = format!(r#"{{"autonomy":{{"delivery":"{text}"}}}}"#);
            let parsed = read_value(&json).ok().flatten().expect("valid");
            assert_eq!(parsed.delivery, want);
            assert!(parsed.delivery_declared);
        }
        assert_eq!(
            err_path(r#"{"autonomy":{"delivery":"push"}}"#),
            "autonomy.delivery"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"delivery":true}}"#),
            "autonomy.delivery"
        );
    }

    #[test]
    fn autonomy_delivery_enters_the_hash_only_when_declared() {
        let plain = read_value(r#"{"autonomy":{"mode":"orchestrated"}}"#)
            .ok()
            .flatten()
            .expect("valid");
        // The hash of a key without `delivery` is the pre-0076 one: its three fields, nothing else.
        let legacy = json!({
            "mode": "orchestrated",
            "integrationBranches": Vec::<String>::new(),
            "mergeMethod": "merge",
        });
        assert_eq!(
            hash_autonomy(&plain),
            sha256_hex(legacy.to_string().as_bytes())
        );
        let declared = read_value(r#"{"autonomy":{"mode":"orchestrated","delivery":"pr"}}"#)
            .ok()
            .flatten()
            .expect("valid");
        assert_ne!(hash_autonomy(&plain), hash_autonomy(&declared));
    }

    #[test]
    fn autonomy_valid_key_round_trips() {
        let text = r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"],
            "mergeMethod":"squash","knownReds":[{"workflow":"CI","job":"e2e","issue":12,
            "expires":"2026-12-31"}]}}"#;
        let a = read_value(text).ok().flatten().expect("valid");
        assert_eq!(a.mode, Mode::Orchestrated);
        assert_eq!(a.integration_branches, ["dev"]);
        assert_eq!(a.merge_method, MergeMethod::Squash);
        assert_eq!(a.known_reds[0].issue, 12);
        let ts = r#"{"autonomy":{"knownReds":[{"workflow":"CI","job":"e2e","issue":1,
            "expires":"2026-12-31T10:00:00Z"}]}}"#;
        assert!(read_value(ts).is_ok());
    }

    #[test]
    fn autonomy_invalid_values_name_their_key_path() {
        assert_eq!(err_path(r#"{"autonomy":[]}"#), "autonomy");
        assert_eq!(err_path(r#"{"autonomy":{"mode":"max"}}"#), "autonomy.mode");
        assert_eq!(err_path(r#"{"autonomy":{"mode":1}}"#), "autonomy.mode");
        assert_eq!(err_path(r#"{"autonomy":{"x":1}}"#), "autonomy.x");
        assert_eq!(
            err_path(r#"{"autonomy":{"integrationBranches":["dev","main"]}}"#),
            "autonomy.integrationBranches[1]"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"integrationBranches":["release/*"]}}"#),
            "autonomy.integrationBranches[0]"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"integrationBranches":["dev","dev"]}}"#),
            "autonomy.integrationBranches[1]"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"integrationBranches":"dev"}}"#),
            "autonomy.integrationBranches"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"mergeMethod":"fast"}}"#),
            "autonomy.mergeMethod"
        );
        assert_eq!(
            err_path(r#"{"autonomy":{"knownReds":{}}}"#),
            "autonomy.knownReds"
        );
        let red = |body: &str| format!(r#"{{"autonomy":{{"knownReds":[{body}]}}}}"#);
        let good = r#""workflow":"CI","job":"j","issue":3,"expires":"2026-01-01""#;
        assert_eq!(
            err_path(&red(
                r#"{"workflow":"CI","job":"j","issue":3,"expires":"soon"}"#
            )),
            "autonomy.knownReds[0].expires"
        );
        assert_eq!(
            err_path(&red(
                r#"{"workflow":"CI","job":"j","issue":0,"expires":"2026-01-01"}"#
            )),
            "autonomy.knownReds[0].issue"
        );
        for workflow in [r#""""#, "null", "7", r#""  ""#] {
            assert_eq!(
                err_path(&red(&format!(
                    r#"{{"workflow":{workflow},"job":"j","issue":3,"expires":"2026-01-01"}}"#
                ))),
                "autonomy.knownReds[0].workflow",
                "{workflow}"
            );
        }
        assert_eq!(
            err_path(&red(&format!("{{{good},\"extra\":1}}"))),
            "autonomy.knownReds[0].extra"
        );
        assert_eq!(err_path("not json"), CONFIG_FILE);
    }

    #[test]
    fn known_red_workflow_is_optional_and_hash_is_stable() {
        let parse = |body: &str| {
            read_value(&format!(r#"{{"autonomy":{{"knownReds":[{body}]}}}}"#))
                .ok()
                .flatten()
                .expect("valid")
                .known_reds
        };
        let reds = parse(r#"{"job":"Workers Builds","issue":3,"expires":"2026-01-01"}"#);
        assert_eq!(reds[0].workflow, None);
        let reds = parse(r#"{"workflow":"CI","job":"e2e","issue":12,"expires":"2026-01-01"}"#);
        assert_eq!(reds[0].workflow.as_deref(), Some("CI"));
        let by_branch = BTreeMap::from([("dev".to_owned(), Some(reds))]);
        // Computed with the code before `workflow` became optional. It holds because serde_json
        // sorts object keys (no `preserve_order` feature): enabling it would change every consent.
        assert_eq!(
            hash_known_reds(&by_branch),
            "66f5bc8496da598a2feb4d78b5c41267bc44dabc531b6b556d073a0e0422a01e"
        );
        let bare = vec![KnownRed {
            workflow: None,
            job: "j".into(),
            issue: 1,
            expires: "2026-01-01".into(),
        }];
        assert_eq!(
            reds_value(&bare).to_string(),
            r#"[{"expires":"2026-01-01","issue":1,"job":"j"}]"#
        );
    }

    #[test]
    fn autonomy_hashes_ignore_known_reds_and_follow_the_base_copy() {
        let base =
            read_value(r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#)
                .ok()
                .flatten()
                .expect("valid");
        let mut with_reds = base.clone();
        with_reds.known_reds.push(KnownRed {
            workflow: Some("CI".into()),
            job: "j".into(),
            issue: 1,
            expires: "2026-01-01".into(),
        });
        assert_eq!(hash_autonomy(&base), hash_autonomy(&with_reds));
        let mut other = base.clone();
        other.mode = Mode::Routine;
        assert_ne!(hash_autonomy(&base), hash_autonomy(&other));
        let none = BTreeMap::from([("dev".to_owned(), Some(Vec::new()))]);
        let some = BTreeMap::from([("dev".to_owned(), Some(with_reds.known_reds.clone()))]);
        let unreadable = BTreeMap::from([("dev".to_owned(), None)]);
        assert_ne!(hash_known_reds(&none), hash_known_reds(&some));
        assert_ne!(hash_known_reds(&none), hash_known_reds(&unreadable));
    }

    #[test]
    fn autonomy_remote_urls_normalise_to_one_form() {
        for url in [
            "https://github.com/Owner/repo.git",
            "git@GitHub.com:Owner/repo.git",
            "ssh://git@github.com/Owner/repo",
            "https://token@github.com/Owner/repo/",
        ] {
            assert_eq!(normalize_remote(url), "github.com/Owner/repo", "{url}");
        }
        assert_eq!(normalize_remote("/tmp/x/origin.git"), "/tmp/x/origin");
    }
}
