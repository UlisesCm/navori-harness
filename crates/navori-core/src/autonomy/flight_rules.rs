//! The flight rules: one versioned file, `.navori/flight-rules.json`, where each rule carries a
//! dated origin and a class. Class `director` (a) is decided by the director session; class
//! `ulises` (c) is only decided by the human. The (c) floor lives in code, so no edit of the file
//! can lower it.

use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use serde_json::{Value, json};

/// Repo-relative path of the file.
pub const FLIGHT_RULES_FILE: &str = ".navori/flight-rules.json";

/// The class of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// (a): the director decides and logs the decision.
    Director,
    /// (c): only Ulises decides; the director queues it.
    Ulises,
}

impl Class {
    /// The value written in the file.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Director => "director",
            Self::Ulises => "ulises",
        }
    }
}

/// Where a rule comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The spec, decision or incident that created the rule.
    pub source: String,
}

/// One rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Stable id.
    pub id: String,
    /// Who decides.
    pub class: Class,
    /// What the rule says.
    pub text: String,
    /// Its dated origin.
    pub origin: Origin,
}

/// The ids that must exist with class `ulises`: `main`, npm, tags, releases, accepting specs,
/// changing invariants, the level-2 design choice, `escalation-reset` and what is irreversible or
/// of scope.
pub const ULISES_FLOOR: [&str; 9] = [
    "main",
    "npm",
    "tags",
    "releases",
    "accept-spec",
    "change-invariant",
    "level2-design",
    "escalation-reset",
    "irreversible-or-scope",
];

/// The validated file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightRules {
    /// Rules in file order.
    pub rules: Vec<Rule>,
}

/// Why the file is not usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlightRulesError {
    /// The file does not exist.
    Missing,
    /// It could not be read.
    Unreadable(String),
    /// Invalid JSON or an invalid value; the message names the key path or the rule id.
    Invalid(String),
}

impl fmt::Display for FlightRulesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(
                f,
                "{FLIGHT_RULES_FILE} does not exist; run `navori autonomy init`"
            ),
            Self::Unreadable(why) => write!(f, "{FLIGHT_RULES_FILE} cannot be read: {why}"),
            Self::Invalid(why) => write!(f, "{FLIGHT_RULES_FILE}: {why}"),
        }
    }
}

impl std::error::Error for FlightRulesError {}

fn bad(message: impl Into<String>) -> FlightRulesError {
    FlightRulesError::Invalid(message.into())
}

fn text_of<'a>(value: &'a Value, key: &str, path: &str) -> Result<&'a str, FlightRulesError> {
    match value.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
        _ => Err(bad(format!("{path}.{key} must be a non-empty string"))),
    }
}

/// Validates the bytes of a flight-rules file.
///
/// # Errors
/// [`FlightRulesError::Invalid`] naming the key path, or the id of a floor rule that is missing or
/// has another class.
pub fn parse(bytes: &[u8]) -> Result<FlightRules, FlightRulesError> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|error| bad(format!("invalid JSON: {error}")))?;
    if root.get("v") != Some(&json!(1)) {
        return Err(bad("v must be 1"));
    }
    let Some(Value::Array(items)) = root.get("rules") else {
        return Err(bad("rules must be an array"));
    };
    let mut rules: Vec<Rule> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let path = format!("rules[{index}]");
        let id = text_of(item, "id", &path)?.to_owned();
        if rules.iter().any(|rule| rule.id == id) {
            return Err(bad(format!("{path}.id \"{id}\" is repeated")));
        }
        let class = match item.get("class").and_then(Value::as_str) {
            Some("director") => Class::Director,
            Some("ulises") => Class::Ulises,
            _ => {
                return Err(bad(format!(
                    "{path}.class (rule \"{id}\") must be \"director\" or \"ulises\""
                )));
            }
        };
        let text = text_of(item, "text", &path)?.to_owned();
        let origin = item
            .get("origin")
            .ok_or_else(|| bad(format!("{path}.origin is required")))?;
        let date = text_of(origin, "date", &format!("{path}.origin"))?;
        if jiff::civil::Date::from_str(date).is_err() {
            return Err(bad(format!("{path}.origin.date must be YYYY-MM-DD")));
        }
        let source = text_of(origin, "source", &format!("{path}.origin"))?;
        rules.push(Rule {
            id,
            class,
            text,
            origin: Origin {
                date: date.to_owned(),
                source: source.to_owned(),
            },
        });
    }
    for floor in ULISES_FLOOR {
        match rules.iter().find(|rule| rule.id == floor) {
            None => {
                return Err(bad(format!(
                    "rule \"{floor}\" is required and must have class ulises"
                )));
            }
            Some(rule) if rule.class != Class::Ulises => {
                return Err(bad(format!("rule \"{floor}\" must have class ulises")));
            }
            Some(_) => {}
        }
    }
    Ok(FlightRules { rules })
}

/// The absolute path of the file in `checkout`.
#[must_use]
pub fn path(checkout: &Path) -> PathBuf {
    checkout.join(FLIGHT_RULES_FILE)
}

/// Reads the raw bytes of the file; they are what the consent hashes.
///
/// # Errors
/// [`FlightRulesError::Missing`] or [`FlightRulesError::Unreadable`].
pub fn read_bytes(checkout: &Path) -> Result<Vec<u8>, FlightRulesError> {
    match std::fs::read(path(checkout)) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(FlightRulesError::Missing)
        }
        Err(error) => Err(FlightRulesError::Unreadable(error.to_string())),
    }
}

/// Reads and validates the file of `checkout`.
///
/// # Errors
/// [`FlightRulesError`].
pub fn read(checkout: &Path) -> Result<FlightRules, FlightRulesError> {
    parse(&read_bytes(checkout)?)
}

/// The (c) floor, then the (a) rules of the spec, all dated `date`.
#[must_use]
pub fn default_file(date: &str) -> String {
    let floor: [(&str, &str); 9] = [
        ("main", "Any change to main"),
        ("npm", "Publishing a package to npm"),
        ("tags", "Creating or moving tags"),
        ("releases", "Creating or editing releases"),
        ("accept-spec", "Accepting a spec"),
        (
            "change-invariant",
            "Changing an invariant of docs/DIRECTION.md",
        ),
        ("level2-design", "Choosing the design of a level-2 change"),
        ("escalation-reset", "navori plan escalation-reset"),
        (
            "irreversible-or-scope",
            "Anything irreversible or that widens the scope",
        ),
    ];
    let director: [(&str, &str); 5] = [
        (
            "merge-integration",
            "Merge into an integration branch with navori merge",
        ),
        ("create-issues", "Create issues in the own repo"),
        ("comment", "Comment on PRs and issues of the own repo"),
        ("assign-tasks", "Assign tasks to work sessions"),
        ("request-reviews", "Ask for reviews"),
    ];
    let rule = |id: &str, class: Class, text: &str, source: &str| {
        json!({
            "id": id,
            "class": class.as_str(),
            "text": text,
            "origin": { "date": date, "source": source },
        })
    };
    let mut rules: Vec<Value> = director
        .iter()
        .map(|(id, text)| rule(id, Class::Director, text, "spec 0073 R3"))
        .collect();
    rules.extend(
        floor
            .iter()
            .map(|(id, text)| rule(id, Class::Ulises, text, "spec 0073 R3")),
    );
    let text = serde_json::to_string_pretty(&json!({ "v": 1, "rules": rules })).unwrap_or_default();
    format!("{text}\n")
}

/// Why `init` did not write.
#[derive(Debug)]
pub enum InitError {
    /// The file already exists: it is never overwritten.
    Exists,
    /// An I/O failure.
    Io(std::io::Error),
}

/// Writes the default file once; an existing file is never touched.
///
/// # Errors
/// [`InitError::Exists`] when the file is there, [`InitError::Io`] otherwise.
pub fn init(checkout: &Path, date: &str) -> Result<PathBuf, InitError> {
    let target = path(checkout);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(InitError::Io)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                InitError::Exists
            } else {
                InitError::Io(error)
            }
        })?;
    file.write_all(default_file(date).as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(InitError::Io)?;
    Ok(target)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    type Edit = fn(&mut Value);

    fn rewrite(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut value: Value =
            serde_json::from_str(&default_file("2026-12-04")).expect("default is JSON");
        edit(&mut value);
        value.to_string().into_bytes()
    }

    #[test]
    fn autonomy_flight_rules_default_file_is_valid_and_has_both_classes() {
        let rules = parse(default_file("2026-12-04").as_bytes()).expect("valid");
        assert!(rules.rules.iter().any(|r| r.class == Class::Director));
        for floor in ULISES_FLOOR {
            assert!(
                rules
                    .rules
                    .iter()
                    .any(|r| r.id == floor && r.class == Class::Ulises)
            );
        }
    }

    #[test]
    fn autonomy_flight_rules_floor_cannot_be_removed_or_downgraded() {
        for floor in ULISES_FLOOR {
            let removed = rewrite(|v| {
                if let Some(Value::Array(rules)) = v.get_mut("rules") {
                    rules.retain(|r| r["id"] != floor);
                }
            });
            let error = parse(&removed).expect_err("removed floor rule");
            assert!(error.to_string().contains(floor), "{error}");
            let lowered = rewrite(|v| {
                if let Some(Value::Array(rules)) = v.get_mut("rules") {
                    for r in rules.iter_mut().filter(|r| r["id"] == floor) {
                        r["class"] = json!("director");
                    }
                }
            });
            let error = parse(&lowered).expect_err("lowered floor rule");
            assert!(error.to_string().contains(floor), "{error}");
        }
    }

    #[test]
    fn autonomy_flight_rules_invalid_shapes_name_the_key() {
        let cases: [(&str, Edit); 5] = [
            ("v", |v| v["v"] = json!(2)),
            ("rules[0].class", |v| v["rules"][0]["class"] = json!("any")),
            ("rules[0].origin.date", |v| {
                v["rules"][0]["origin"]["date"] = json!("yesterday")
            }),
            ("rules[0].origin.source", |v| {
                v["rules"][0]["origin"]["source"] = json!("")
            }),
            ("rules[1].id", |v| {
                v["rules"][1]["id"] = v["rules"][0]["id"].clone()
            }),
        ];
        for (key, edit) in cases {
            let error = parse(&rewrite(edit)).expect_err(key);
            assert!(error.to_string().contains(key), "{key}: {error}");
        }
        assert!(parse(b"nope").is_err());
    }

    #[test]
    fn autonomy_flight_rules_init_writes_once_and_refuses_to_overwrite() {
        let dir = std::env::temp_dir().join(format!("navori-flight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let written = init(&dir, "2026-12-04").expect("first init writes");
        let before = std::fs::read(&written).expect("readable");
        assert!(matches!(init(&dir, "2027-01-01"), Err(InitError::Exists)));
        assert_eq!(std::fs::read(&written).expect("readable"), before);
        assert!(read(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
