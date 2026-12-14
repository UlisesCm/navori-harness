//! The complete `workspace.json`: read as `WorkspaceConfigSchema` validates it, written back in the
//! key order `writeWorkspace` produces (`lib/workspace/workspace.ts`).
//!
//! Unlike the pinned TS, whose zod objects strip what they do not know, every unknown key is kept
//! (at the root, in `defaults`, in a `defaults.plugins` entry and in each repo) and written after
//! the known ones. The hand-edited manifests the retirement of `workspace set-default|rename` sends
//! users to, and keys a newer navori adds, therefore survive a `link` or an `add-repo`.
//!
//! [`registry`](super::registry) reads the few fields the other commands need; this module is the
//! only one that writes.

use std::fmt;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::fs::{Fs, write_file_atomic};
use crate::js_json::{self, JsObject, JsValue, ParseFailure};

use super::registry::kebab;

/// `MANIFEST_NAME`.
pub const MANIFEST_NAME: &str = "workspace.json";

/// `schemaUrl("navori.workspace.v1.json")`.
pub const SCHEMA_URL: &str =
    "https://ulisescm.github.io/navori-harness/schema/navori.workspace.v1.json";

/// Keys of the manifest root; `apps/website/public/schema/navori.workspace.v1.json` declares the
/// same set (`tests/schema_json_parity.rs`).
pub const ROOT_KEYS: [&str; 6] = [
    "$schema",
    "name",
    "description",
    "ticketsDir",
    "defaults",
    "repos",
];
/// Keys of `defaults`.
pub const DEFAULTS_KEYS: [&str; 6] = [
    "branchBase",
    "prTarget",
    "commits",
    "language",
    "engines",
    "plugins",
];
/// Keys of a `defaults.plugins` entry.
pub const PLUGIN_KEYS: [&str; 1] = ["enabled"];
/// Keys of a `repos` entry.
pub const REPO_KEYS: [&str; 5] = ["name", "path", "stack", "description", "branchBase"];
/// Values `defaults.commits` accepts.
pub const COMMITS: [&str; 3] = ["conventional", "conventional-es", "free"];
/// Values `defaults.language` accepts.
pub const LANGUAGES: [&str; 2] = ["es", "en"];
/// `ticketsDir` when the manifest omits it.
pub const DEFAULT_TICKETS_DIR: &str = "tickets";
/// The `ticketsDir` pattern (the `..`-segment rule is applied on top).
pub const TICKETS_DIR_PATTERN: &str = r"^[a-zA-Z0-9][a-zA-Z0-9_\-./]*$";

/// Why a manifest could not be read or written. The text is one line without the file path: the
/// caller names the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// The file is not UTF-8; Node would decode it with replacement characters.
    NotUtf8,
    /// `JSON.parse` fails; the parser's own message.
    Json(String),
    /// JSON this port does not model (a `__proto__` key, a number that overflows, deep nesting).
    Unmodeled,
    /// `WorkspaceConfigSchema` rejects it: the first issue, as `path: message`.
    Invalid {
        /// Dotted path of the field (`repos.0.name`), empty for the root.
        path: String,
        /// What is wrong with it.
        message: String,
    },
    /// The filesystem refused (read, mkdir or the atomic write).
    Io(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8 => f.write_str("the file is not valid UTF-8"),
            Self::Json(message) => write!(f, "invalid JSON ({message})"),
            Self::Unmodeled => f.write_str("JSON this version of navori does not read"),
            Self::Invalid { path, message } if path.is_empty() => f.write_str(message),
            Self::Invalid { path, message } => write!(f, "{path}: {message}"),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ManifestError {}

fn invalid(path: &str, message: &str) -> ManifestError {
    ManifestError::Invalid {
        path: path.to_owned(),
        message: message.to_owned(),
    }
}

/// A `defaults.plugins` entry: `{ enabled }` plus whatever else it carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Plugin {
    /// `enabled`.
    pub enabled: bool,
    /// Unknown keys.
    pub extra: JsObject,
}

/// `defaults`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Defaults {
    /// `branchBase`.
    pub branch_base: Option<String>,
    /// `prTarget`.
    pub pr_target: Option<String>,
    /// `commits`: `conventional`, `conventional-es` or `free`.
    pub commits: Option<String>,
    /// `language`: `es` or `en`.
    pub language: Option<String>,
    /// `engines`.
    pub engines: Option<Vec<String>>,
    /// `plugins`, in `Object.entries` order.
    pub plugins: Option<Vec<(String, Plugin)>>,
    /// Unknown keys.
    pub extra: JsObject,
}

/// One entry of `repos`.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    /// `name`, kebab-case.
    pub name: String,
    /// `path`, non-empty.
    pub path: String,
    /// `stack`.
    pub stack: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `branchBase`.
    pub branch_base: Option<String>,
    /// Unknown keys.
    pub extra: JsObject,
}

impl Repo {
    /// A repo with only the required fields.
    #[must_use]
    pub fn new(name: &str, path: &str) -> Self {
        Self {
            name: name.to_owned(),
            path: path.to_owned(),
            stack: None,
            description: None,
            branch_base: None,
            extra: JsObject::new(),
        }
    }
}

/// A validated `workspace.json`.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    /// `$schema` as found; absent is stamped with [`SCHEMA_URL`] on write.
    pub schema: Option<String>,
    /// `name`, kebab-case.
    pub name: String,
    /// `description`.
    pub description: Option<String>,
    /// `ticketsDir`, `"tickets"` by default.
    pub tickets_dir: String,
    /// `defaults`.
    pub defaults: Defaults,
    /// `repos`.
    pub repos: Vec<Repo>,
    /// Unknown keys.
    pub extra: JsObject,
}

static TICKETS_DIR: std::sync::LazyLock<Option<Regex>> =
    std::sync::LazyLock::new(|| Regex::new(TICKETS_DIR_PATTERN).ok());

/// The `ticketsDir` rule: a relative segment of `[A-Za-z0-9_-./]` without `..`.
fn valid_tickets_dir(dir: &str) -> bool {
    TICKETS_DIR.as_ref().is_some_and(|re| re.is_match(dir)) && !dir.split('/').any(|s| s == "..")
}

fn text_of(value: &JsValue, path: &str) -> Result<String, ManifestError> {
    match value {
        JsValue::String(s) => s
            .to_rust()
            .ok_or_else(|| invalid(path, "contains a lone surrogate")),
        _ => Err(invalid(path, "expected a string")),
    }
}

fn optional(object: &JsObject, key: &str, path: &str) -> Result<Option<String>, ManifestError> {
    object
        .get(key)
        .map(|value| text_of(value, &format!("{path}{key}")))
        .transpose()
}

fn choice(
    object: &JsObject,
    key: &str,
    path: &str,
    allowed: &[&str],
) -> Result<Option<String>, ManifestError> {
    let Some(text) = optional(object, key, path)? else {
        return Ok(None);
    };
    if allowed.contains(&text.as_str()) {
        Ok(Some(text))
    } else {
        Err(invalid(
            &format!("{path}{key}"),
            &format!("expected one of {}", allowed.join(", ")),
        ))
    }
}

fn extras(object: &JsObject, known: &[&str]) -> JsObject {
    let mut extra = JsObject::new();
    for (key, value) in object.ordered() {
        if !known.iter().any(|name| key.is(name)) {
            extra.insert(key.clone(), value.clone());
        }
    }
    extra
}

fn object_of<'a>(value: &'a JsValue, path: &str) -> Result<&'a JsObject, ManifestError> {
    match value {
        JsValue::Object(object) => Ok(object),
        _ => Err(invalid(path, "expected an object")),
    }
}

impl Defaults {
    fn from_object(object: &JsObject) -> Result<Self, ManifestError> {
        let p = "defaults.";
        let engines = match object.get("engines") {
            None => None,
            Some(JsValue::Array(items)) => Some(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| text_of(item, &format!("defaults.engines.{i}")))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => return Err(invalid("defaults.engines", "expected an array")),
        };
        let plugins = match object.get("plugins") {
            None => None,
            Some(value) => {
                let entries = object_of(value, "defaults.plugins")?;
                let mut out = Vec::new();
                for (key, plugin) in entries.ordered() {
                    let key = key
                        .to_rust()
                        .ok_or_else(|| invalid("defaults.plugins", "contains a lone surrogate"))?;
                    let at = format!("defaults.plugins.{key}");
                    let body = object_of(plugin, &at)?;
                    let Some(JsValue::Bool(enabled)) = body.get("enabled") else {
                        return Err(invalid(&format!("{at}.enabled"), "expected a boolean"));
                    };
                    out.push((
                        key,
                        Plugin {
                            enabled: *enabled,
                            extra: extras(body, &PLUGIN_KEYS),
                        },
                    ));
                }
                Some(out)
            }
        };
        Ok(Self {
            branch_base: optional(object, "branchBase", p)?,
            pr_target: optional(object, "prTarget", p)?,
            commits: choice(object, "commits", p, &COMMITS)?,
            language: choice(object, "language", p, &LANGUAGES)?,
            engines,
            plugins,
            extra: extras(object, &DEFAULTS_KEYS),
        })
    }

    fn to_value(&self) -> JsValue {
        let mut out = JsObject::new();
        let mut put = |key: &str, value: &Option<String>| {
            if let Some(text) = value {
                out.insert(key, JsValue::string(text));
            }
        };
        put("branchBase", &self.branch_base);
        put("prTarget", &self.pr_target);
        put("commits", &self.commits);
        put("language", &self.language);
        if let Some(engines) = &self.engines {
            out.insert(
                "engines",
                JsValue::Array(engines.iter().map(|e| JsValue::string(e)).collect()),
            );
        }
        if let Some(plugins) = &self.plugins {
            let mut entries = JsObject::new();
            for (key, plugin) in plugins {
                let mut body = JsObject::new();
                body.insert("enabled", JsValue::Bool(plugin.enabled));
                append(&mut body, &plugin.extra);
                entries.insert(key.as_str(), JsValue::Object(body));
            }
            out.insert("plugins", JsValue::Object(entries));
        }
        append(&mut out, &self.extra);
        JsValue::Object(out)
    }
}

fn append(target: &mut JsObject, extra: &JsObject) {
    for (key, value) in extra.entries() {
        target.insert(key.clone(), value.clone());
    }
}

impl Repo {
    fn from_value(value: &JsValue, index: usize) -> Result<Self, ManifestError> {
        let at = format!("repos.{index}");
        let object = object_of(value, &at)?;
        let p = format!("{at}.");
        let name = object
            .get("name")
            .ok_or_else(|| invalid(&format!("{p}name"), "required"))
            .and_then(|v| text_of(v, &format!("{p}name")))?;
        if !kebab(&name) {
            return Err(invalid(&format!("{p}name"), "repo name must be kebab-case"));
        }
        let path = object
            .get("path")
            .ok_or_else(|| invalid(&format!("{p}path"), "required"))
            .and_then(|v| text_of(v, &format!("{p}path")))?;
        if path.is_empty() {
            return Err(invalid(&format!("{p}path"), "must not be empty"));
        }
        Ok(Self {
            name,
            path,
            stack: optional(object, "stack", &p)?,
            description: optional(object, "description", &p)?,
            branch_base: optional(object, "branchBase", &p)?,
            extra: extras(object, &REPO_KEYS),
        })
    }

    fn to_value(&self) -> JsValue {
        let mut out = JsObject::new();
        out.insert("name", JsValue::string(&self.name));
        out.insert("path", JsValue::string(&self.path));
        for (key, value) in [
            ("stack", &self.stack),
            ("description", &self.description),
            ("branchBase", &self.branch_base),
        ] {
            if let Some(text) = value {
                out.insert(key, JsValue::string(text));
            }
        }
        append(&mut out, &self.extra);
        JsValue::Object(out)
    }
}

impl Manifest {
    /// `WorkspaceConfigSchema.parse({ name })`: the minimal manifest `link` creates.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            schema: None,
            name: name.to_owned(),
            description: None,
            tickets_dir: DEFAULT_TICKETS_DIR.to_owned(),
            defaults: Defaults::default(),
            repos: Vec::new(),
            extra: JsObject::new(),
        }
    }

    /// `WorkspaceConfigSchema.safeParse(value)`, keeping what zod strips.
    ///
    /// # Errors
    /// [`ManifestError::Invalid`] with the first issue in schema order.
    pub fn from_value(value: &JsValue) -> Result<Self, ManifestError> {
        let object = object_of(value, "")?;
        let schema = optional(object, "$schema", "")?;
        let name = object
            .get("name")
            .ok_or_else(|| invalid("name", "required"))
            .and_then(|v| text_of(v, "name"))?;
        if !kebab(&name) {
            return Err(invalid("name", "workspace name must be kebab-case"));
        }
        let description = optional(object, "description", "")?;
        let tickets_dir = optional(object, "ticketsDir", "")?;
        if let Some(dir) = &tickets_dir
            && !valid_tickets_dir(dir)
        {
            return Err(invalid(
                "ticketsDir",
                "must be a relative path (alphanumeric, '-', '_', '.', '/') without '..' segments",
            ));
        }
        let defaults = match object.get("defaults") {
            None => Defaults::default(),
            Some(value) => Defaults::from_object(object_of(value, "defaults")?)?,
        };
        let repos = match object.get("repos") {
            None => Vec::new(),
            Some(JsValue::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(i, item)| Repo::from_value(item, i))
                .collect::<Result<Vec<_>, _>>()?,
            Some(_) => return Err(invalid("repos", "expected an array")),
        };
        Ok(Self {
            schema,
            name,
            description,
            tickets_dir: tickets_dir.unwrap_or_else(|| DEFAULT_TICKETS_DIR.to_owned()),
            defaults,
            repos,
            extra: extras(object, &ROOT_KEYS),
        })
    }

    /// The manifest in `writeWorkspace`'s key order, unknown keys last at each level.
    #[must_use]
    pub fn to_value(&self) -> JsValue {
        let mut out = JsObject::new();
        out.insert(
            "$schema",
            JsValue::string(self.schema.as_deref().unwrap_or(SCHEMA_URL)),
        );
        out.insert("name", JsValue::string(&self.name));
        if let Some(description) = &self.description {
            out.insert("description", JsValue::string(description));
        }
        out.insert("ticketsDir", JsValue::string(&self.tickets_dir));
        out.insert("defaults", self.defaults.to_value());
        out.insert(
            "repos",
            JsValue::Array(self.repos.iter().map(Repo::to_value).collect()),
        );
        append(&mut out, &self.extra);
        JsValue::Object(out)
    }

    /// `JSON.stringify(manifest, null, 2) + "\n"`.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text = self.to_value().stringify(Some(2)).unwrap_or_default();
        text.push('\n');
        text
    }

    /// What `WorkspaceConfigSchema.parse` would reject in a manifest built in memory.
    ///
    /// # Errors
    /// [`ManifestError::Invalid`] naming the field.
    pub fn validate(&self) -> Result<(), ManifestError> {
        Self::from_value(&self.to_value()).map(drop)
    }
}

/// Reads and validates manifest bytes: strips a BOM, `JSON.parse`, then [`Manifest::from_value`].
///
/// # Errors
/// [`ManifestError`] for non-UTF-8, invalid or unmodeled JSON, or a schema failure.
pub fn parse(bytes: &[u8]) -> Result<Manifest, ManifestError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::NotUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value = js_json::parse_checked(text).map_err(|failure| match failure {
        ParseFailure::Invalid(message) => ManifestError::Json(message),
        ParseFailure::Unmodeled => ManifestError::Unmodeled,
    })?;
    Manifest::from_value(&value)
}

/// Reads `path`.
///
/// # Errors
/// [`ManifestError::Io`] when it cannot be read, otherwise as [`parse`].
pub fn read(path: &Path) -> Result<Manifest, ManifestError> {
    let bytes = std::fs::read(path).map_err(|e| ManifestError::Io(e.to_string()))?;
    parse(&bytes)
}

/// `writeWorkspace(manifest)` under `workspaces_root`: creates the root, `<name>/` and
/// `<name>/<ticketsDir>`, then writes `workspace.json` atomically. The manifest is validated
/// first, so a rejected one leaves nothing behind. Returns the manifest path.
///
/// # Errors
/// [`ManifestError::Invalid`] before any write; [`ManifestError::Io`] with the message of the
/// failing step.
pub fn write(
    fs: &mut dyn Fs,
    workspaces_root: &Path,
    manifest: &Manifest,
) -> Result<PathBuf, ManifestError> {
    manifest.validate()?;
    let dir = workspaces_root.join(&manifest.name);
    let io = |e: std::io::Error| ManifestError::Io(e.to_string());
    fs.mkdir_all(workspaces_root).map_err(io)?;
    fs.mkdir_all(&dir).map_err(io)?;
    fs.mkdir_all(&dir.join(&manifest.tickets_dir)).map_err(io)?;
    let path = dir.join(MANIFEST_NAME);
    write_file_atomic(fs, &path, &manifest.to_text()).map_err(|e| ManifestError::Io(e.message))?;
    Ok(path)
}

#[cfg(test)]
mod tests;
