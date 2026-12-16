//! What `plan gate` needs of `lib/plan/check.ts` (`checkWorkplan`): whether a workplan passes,
//! and its level. A failing workplan is never judged here: its message quotes zod issues and
//! evidence notes the gate hands to the TS, so every failure is [`Checked::NeedsTs`]. Rejecting
//! more than the TS is therefore safe; accepting what the TS rejects is a parity bug.

use std::collections::BTreeSet;

use crate::js_json::{JsObject, JsValue};
use crate::plan::classify::{ClassifyInput, classify, declared_flags_from_signals};
use crate::plan::expected::{Expected, parse_expected};
use crate::posix::js_trim;

/// The verdict of [`check_workplan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// `checkWorkplan(...).ok` with the workplan's `level` and `feature`.
    Ok { level: u8, feature: String },
    /// A failing workplan, or one Rust cannot judge exactly.
    NeedsTs,
}

/// Project context of `projectClassifyContext`: `project.criticalPaths` and `project.localSkills`.
#[derive(Debug, Clone, Default)]
pub struct ProjectContext {
    pub critical_paths: Option<Vec<String>>,
    pub local_skill_ids: Option<Vec<String>>,
}

type V<T> = Option<T>;

fn object(value: &JsValue) -> V<&JsObject> {
    match value {
        JsValue::Object(object) => Some(object),
        _ => None,
    }
}

fn text(value: &JsValue) -> V<String> {
    match value {
        JsValue::String(s) => s.to_rust(),
        _ => None,
    }
}

fn non_empty(value: &JsValue) -> V<String> {
    text(value).filter(|s| !s.is_empty())
}

/// `z.number().int()` within `[min, max]`.
fn int_in(value: &JsValue, min: f64, max: f64) -> V<f64> {
    match value {
        JsValue::Number(n) if n.fract() == 0.0 && *n >= min && *n <= max => Some(*n),
        _ => None,
    }
}

fn level(value: &JsValue) -> V<u8> {
    let n = int_in(value, 0.0, 3.0)?;
    // `z.literal(0)` also matches `-0`; the cast keeps it 0.
    Some(n.abs() as u8)
}

fn array(value: &JsValue) -> V<&[JsValue]> {
    match value {
        JsValue::Array(items) => Some(items),
        _ => None,
    }
}

/// An optional field: absent is fine, present must satisfy `check`.
fn optional<T>(object: &JsObject, key: &str, check: impl Fn(&JsValue) -> V<T>) -> V<Option<T>> {
    match object.get(key) {
        None | Some(JsValue::Undefined) => Some(None),
        Some(value) => check(value).map(Some),
    }
}

/// `^A\d+$` on a record key or an id.
fn acceptance_id(id: &str) -> bool {
    id.strip_prefix('A')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn string_array(value: &JsValue) -> V<Vec<String>> {
    array(value)?.iter().map(text).collect()
}

fn record(value: &JsValue) -> V<Vec<(String, &JsValue)>> {
    let object = object(value)?;
    object
        .ordered()
        .into_iter()
        .map(|(key, value)| {
            let key = key.to_rust().filter(|k| acceptance_id(k))?;
            Some((key, value))
        })
        .collect()
}

pub(crate) struct Criterion {
    pub(crate) id: String,
    pub(crate) description: String,
    pub(crate) command: String,
    pub(crate) expected: String,
}

fn criterion(value: &JsValue) -> V<Criterion> {
    let o = object(value)?;
    let id = text(o.get("id")?).filter(|id| acceptance_id(id))?;
    let description = non_empty(o.get("description")?)?;
    Some(Criterion {
        id,
        description,
        command: non_empty(o.get("command")?)?,
        expected: non_empty(o.get("expected")?)?,
    })
}

fn progress_status(value: &JsValue) -> V<String> {
    let status = text(value)?;
    matches!(status.as_str(), "pendiente" | "cumplido" | "bloqueado").then_some(status)
}

/// One `evidence` entry (`AcceptanceEvidenceSchema`), with what `evidenceCase` reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Evidence {
    Recorded {
        command: String,
        head: String,
        ran_at: String,
        exit: Option<f64>,
        expected: Option<String>,
        outcome: Option<String>,
    },
    Unevidenced,
}

fn evidence(value: &JsValue) -> V<Evidence> {
    let o = object(value)?;
    match text(o.get("kind")?)?.as_str() {
        "recorded" => {
            for key in ["tree", "worktreeTree"] {
                non_empty(o.get(key)?)?;
            }
            let command = non_empty(o.get("command")?)?;
            let ran_at = non_empty(o.get("ranAt")?)?;
            let head = text(o.get("head")?)?;
            matches!(o.get("dirty")?, JsValue::Bool(_)).then_some(())?;
            let exit = optional(o, "exit", |v| int_in(v, 0.0, 255.0))?;
            let expected = optional(o, "expected", text)?;
            let outcome = optional(o, "outcome", |v| {
                let t = text(v)?;
                matches!(t.as_str(), "pass" | "fail" | "unevaluated").then_some(t)
            })?;
            Some(Evidence::Recorded {
                command,
                head,
                ran_at,
                exit,
                expected,
                outcome,
            })
        }
        "unevidenced" => {
            (text(o.get("reason")?)? == "engine-without-signal").then_some(Evidence::Unevidenced)
        }
        _ => None,
    }
}

fn pair(value: &JsValue, a: &str, b: &str) -> V<(String, String)> {
    let o = object(value)?;
    Some((non_empty(o.get(a)?)?, non_empty(o.get(b)?)?))
}

/// A workplan `WorkplanSchema` accepts, as zod returns it (defaults filled in).
pub(crate) struct Plan {
    pub(crate) feature: String,
    pub(crate) level: u8,
    pub(crate) score: f64,
    pub(crate) classification_level: u8,
    pub(crate) signals: Vec<String>,
    pub(crate) objective: String,
    pub(crate) request: Option<String>,
    pub(crate) acceptance: Vec<Criterion>,
    pub(crate) out_of_scope: Vec<String>,
    /// `(path, new)`.
    pub(crate) files: Vec<(String, bool)>,
    /// `(id, status)` in key order.
    pub(crate) progress: Vec<(String, String)>,
    pub(crate) evidence: Vec<(String, Evidence)>,
    /// `(text, date)`.
    pub(crate) decisions: Vec<(String, String)>,
    /// `(path, verdict)`.
    pub(crate) solution: Option<(String, String)>,
    pub(crate) phases: Option<Vec<(String, Vec<String>)>>,
    /// `(risk, rollback)`.
    pub(crate) risks: Option<Vec<(String, String)>>,
}

impl Plan {
    fn file_paths(&self) -> Vec<String> {
        self.files.iter().map(|(path, _)| path.clone()).collect()
    }

    pub(crate) fn status(&self, id: &str) -> Option<&str> {
        self.progress
            .iter()
            .rev()
            .find(|(key, _)| key == id)
            .map(|(_, status)| status.as_str())
    }

    pub(crate) fn evidence_of(&self, id: &str) -> Option<&Evidence> {
        self.evidence
            .iter()
            .rev()
            .find(|(key, _)| key == id)
            .map(|(_, evidence)| evidence)
    }
}

/// `WorkplanSchema.safeParse(raw).success`, with the fields the rules need. `source` (a master
/// delivery projection) is never judged here.
pub(crate) fn schema(raw: &JsValue) -> V<Plan> {
    let o = object(raw)?;
    let feature = non_empty(o.get("feature")?)?;
    let level = level(o.get("level")?)?;
    let classification = object(o.get("classification")?)?;
    let score = int_in(classification.get("score")?, 0.0, 10.0)?;
    let classification_level = self::level(classification.get("level")?)?;
    let signals = string_array(classification.get("signals")?)?;
    let objective = non_empty(o.get("objective")?)?;
    let request = optional(o, "request", |v| match v {
        JsValue::String(s) if !s.units().is_empty() && s.units().len() <= 20_000 => s.to_rust(),
        _ => None,
    })?;
    let acceptance: Vec<Criterion> = array(o.get("acceptance")?)?
        .iter()
        .map(criterion)
        .collect::<V<_>>()?;
    if acceptance.is_empty() {
        return None;
    }
    let out_of_scope = optional(o, "outOfScope", string_array)?.unwrap_or_default();
    let files = optional(o, "files", |v| {
        array(v)?
            .iter()
            .map(|f| {
                let f = object(f)?;
                let JsValue::Bool(new) = f.get("new")? else {
                    return None;
                };
                Some((non_empty(f.get("path")?)?, *new))
            })
            .collect::<V<Vec<_>>>()
    })?
    .unwrap_or_default();
    let progress = optional(o, "progress", |v| {
        record(v)?
            .into_iter()
            .map(|(k, v)| progress_status(v).map(|status| (k, status)))
            .collect::<V<Vec<_>>>()
    })?
    .unwrap_or_default();
    let evidence = optional(o, "evidence", |v| {
        record(v)?
            .into_iter()
            .map(|(k, v)| evidence(v).map(|e| (k, e)))
            .collect::<V<Vec<_>>>()
    })?
    .unwrap_or_default();
    let decisions = optional(o, "decisions", |v| {
        array(v)?
            .iter()
            .map(|d| pair(d, "text", "date"))
            .collect::<V<Vec<_>>>()
    })?
    .unwrap_or_default();
    let solution = optional(o, "solution", |v| {
        let s = object(v)?;
        let path = non_empty(s.get("path")?)?;
        let verdict = text(s.get("verdict")?)?;
        matches!(verdict.as_str(), "READY" | "CONCERNS" | "BLOCKED").then_some((path, verdict))
    })?;
    let phases = optional(o, "phases", |v| {
        array(v)?
            .iter()
            .map(|p| {
                let p = object(p)?;
                let name = non_empty(p.get("name")?)?;
                let ids = string_array(p.get("acceptance")?)?;
                ids.iter()
                    .all(|id| acceptance_id(id))
                    .then_some((name, ids))
            })
            .collect::<V<Vec<_>>>()
    })?;
    let risks = optional(o, "risks", |v| {
        array(v)?
            .iter()
            .map(|r| pair(r, "risk", "rollback"))
            .collect::<V<Vec<_>>>()
    })?;
    if o.get("source")
        .is_some_and(|s| !matches!(s, JsValue::Undefined))
    {
        return None;
    }
    Some(Plan {
        feature,
        level,
        classification_level,
        signals,
        score,
        objective,
        request,
        acceptance,
        out_of_scope,
        files,
        progress,
        evidence,
        decisions,
        solution,
        phases,
        risks,
    })
}

/// What `WorkplanSchema.safeParse(raw)` decides, as far as Rust can tell.
pub(crate) enum Parsed {
    /// Accepted.
    Valid(Box<Plan>),
    /// Rejected by zod for a reason Rust models.
    Rejected,
    /// Depends on something Rust does not judge: a `source` projection or a lone surrogate.
    Unmodeled,
}

/// Whether `value` holds a string (or key) with a lone surrogate, which Rust cannot represent.
fn has_lone_surrogate(value: &JsValue) -> bool {
    match value {
        JsValue::String(s) => s.to_rust().is_none(),
        JsValue::Array(items) => items.iter().any(has_lone_surrogate),
        JsValue::Object(object) => object
            .entries()
            .iter()
            .any(|(key, item)| key.to_rust().is_none() || has_lone_surrogate(item)),
        _ => false,
    }
}

/// [`schema`] told apart: [`schema`] returns `None` for a zod rejection, a `source` field and a
/// lone surrogate alike, and only the first is a verdict. A workplan [`schema`] accepts without
/// its `source`, or that holds a lone surrogate, is [`Parsed::Unmodeled`]: the caller hands the
/// call to the TS. Rejecting a workplan whose only fault Rust sees is a fault zod sees too stays
/// exact; the conservative cases never reach a verdict.
pub(crate) fn parse_workplan(raw: &JsValue) -> Parsed {
    if let Some(plan) = schema(raw) {
        return Parsed::Valid(Box::new(plan));
    }
    if has_lone_surrogate(raw) {
        return Parsed::Unmodeled;
    }
    if let JsValue::Object(object) = raw
        && let Some(source) = object
            .get("source")
            .filter(|s| !matches!(s, JsValue::Undefined))
    {
        let mut stripped = object.clone();
        stripped.remove("source");
        // A well-formed projection depends on the master delivery; a malformed one is zod's
        // verdict, whatever the rest of the plan says.
        if schema(&JsValue::Object(stripped)).is_some() && source_is_well_formed(source) {
            return Parsed::Unmodeled;
        }
    }
    Parsed::Rejected
}

/// The plan of a workplan whose only unmodeled part is a well-formed `source` projection.
fn delivery_plan(raw: &JsValue) -> V<Box<Plan>> {
    if has_lone_surrogate(raw) {
        return None;
    }
    let JsValue::Object(object) = raw else {
        return None;
    };
    let source = object
        .get("source")
        .filter(|s| !matches!(s, JsValue::Undefined))?;
    let mut stripped = object.clone();
    stripped.remove("source");
    if !source_is_well_formed(source) {
        return None;
    }
    schema(&JsValue::Object(stripped)).map(Box::new)
}

/// zod 4's word for the type of a rejected value.
const fn zod_received(value: &JsValue) -> &'static str {
    match value {
        JsValue::Undefined => "undefined",
        JsValue::Null => "null",
        JsValue::Bool(_) => "boolean",
        JsValue::Number(_) => "number",
        JsValue::String(_) => "string",
        JsValue::Array(_) => "array",
        JsValue::Object(_) => "object",
    }
}

/// zod's issue for a `z.string().min(1)` field, if it has one.
fn zod_string(path: &str, value: Option<&JsValue>, out: &mut Vec<String>) {
    match value.unwrap_or(&JsValue::Undefined) {
        JsValue::String(s) if s.units().is_empty() => out.push(format!(
            "{path}: Too small: expected string to have >=1 characters"
        )),
        JsValue::String(_) => {}
        other => out.push(format!(
            "{path}: Invalid input: expected string, received {}",
            zod_received(other)
        )),
    }
}

/// `schema: <path>: <zod message>` for a workplan zod rejects, in zod's order, when every issue
/// is of a class this port words exactly: a required string left empty or of another type
/// (`feature`, `objective`, a criterion's `description`, `command`, `expected`), an empty or
/// non-array `acceptance`, a criterion that is not an object or whose `id` fails its pattern. A
/// workplan with any other fault is `None`: zod's text for it is not reproduced.
fn zod_findings(raw: &JsValue) -> V<Vec<(String, String)>> {
    let o = object(raw)?;
    if diagnose(raw).iter().any(|(path, _)| {
        !matches!(
            path.split('.').next(),
            Some("feature" | "objective" | "acceptance")
        )
    }) {
        return None;
    }
    let mut issues = Vec::new();
    zod_string("feature", o.get("feature"), &mut issues);
    zod_string("objective", o.get("objective"), &mut issues);
    match o.get("acceptance").unwrap_or(&JsValue::Undefined) {
        JsValue::Array(items) => {
            if items.is_empty() {
                issues.push("acceptance: Too small: expected array to have >=1 items".to_owned());
            }
            for (index, item) in items.iter().enumerate() {
                let at = |key: &str| format!("acceptance.{index}.{key}");
                let JsValue::Object(c) = item else {
                    issues.push(format!(
                        "acceptance.{index}: Invalid input: expected object, received {}",
                        zod_received(item)
                    ));
                    continue;
                };
                match c.get("id").unwrap_or(&JsValue::Undefined) {
                    JsValue::String(s) if s.to_rust().is_some_and(|id| acceptance_id(&id)) => {}
                    JsValue::String(_) => issues.push(format!(
                        "{}: acceptance id must look like A1, A2, ...",
                        at("id")
                    )),
                    other => issues.push(format!(
                        "{}: Invalid input: expected string, received {}",
                        at("id"),
                        zod_received(other)
                    )),
                }
                for key in ["description", "command", "expected"] {
                    zod_string(&at(key), c.get(key), &mut issues);
                }
            }
        }
        other => issues.push(format!(
            "acceptance: Invalid input: expected array, received {}",
            zod_received(other)
        )),
    }
    (!issues.is_empty()).then(|| {
        issues
            .into_iter()
            .map(|issue| ("schema".to_owned(), issue))
            .collect()
    })
}

/// One schema problem of a rejected workplan: `(path, reason)`, the path dotted like zod's
/// (`acceptance.0`, `classification.level`) or `(root)`.
pub type SchemaIssue = (String, String);

/// Records `path` when `value` is absent while `required`, or present and not `ok`.
fn note(
    issues: &mut Vec<SchemaIssue>,
    path: &str,
    value: Option<&JsValue>,
    required: bool,
    ok: impl Fn(&JsValue) -> bool,
) {
    match value {
        None | Some(JsValue::Undefined) if required => {
            issues.push((path.to_owned(), "is required".to_owned()));
        }
        None | Some(JsValue::Undefined) => {}
        Some(value) if !ok(value) => {
            issues.push((path.to_owned(), "has an invalid value".to_owned()));
        }
        Some(_) => {}
    }
}

/// Like [`note`] for an array: names each invalid element as `path.<index>`.
fn note_items(
    issues: &mut Vec<SchemaIssue>,
    path: &str,
    value: Option<&JsValue>,
    required: bool,
    non_empty_array: bool,
    ok: impl Fn(&JsValue) -> bool,
) {
    note(issues, path, value, required, |v| array(v).is_some());
    let Some(items) = value.and_then(|v| array(v)) else {
        return;
    };
    if non_empty_array && items.is_empty() {
        issues.push((path.to_owned(), "must not be empty".to_owned()));
    }
    for (index, item) in items.iter().enumerate() {
        if !ok(item) {
            issues.push((format!("{path}.{index}"), "has an invalid value".to_owned()));
        }
    }
}

/// Names what is wrong with a workplan [`schema`] rejects, in this port's own wording.
fn diagnose(raw: &JsValue) -> Vec<SchemaIssue> {
    let Some(o) = object(raw) else {
        return vec![("(root)".to_owned(), "must be an object".to_owned())];
    };
    let mut issues = Vec::new();
    let i = &mut issues;
    note(i, "feature", o.get("feature"), true, |v| {
        non_empty(v).is_some()
    });
    note(i, "level", o.get("level"), true, |v| level(v).is_some());
    match o.get("classification").map(object) {
        Some(Some(c)) => {
            note(i, "classification.score", c.get("score"), true, |v| {
                int_in(v, 0.0, 10.0).is_some()
            });
            note(i, "classification.level", c.get("level"), true, |v| {
                level(v).is_some()
            });
            note(i, "classification.signals", c.get("signals"), true, |v| {
                string_array(v).is_some()
            });
        }
        _ => note(i, "classification", o.get("classification"), true, |_| {
            false
        }),
    }
    note(i, "objective", o.get("objective"), true, |v| {
        non_empty(v).is_some()
    });
    note(
        i,
        "request",
        o.get("request"),
        false,
        |v| matches!(v, JsValue::String(s) if !s.units().is_empty() && s.units().len() <= 20_000),
    );
    note_items(i, "acceptance", o.get("acceptance"), true, true, |v| {
        criterion(v).is_some()
    });
    note(i, "outOfScope", o.get("outOfScope"), false, |v| {
        string_array(v).is_some()
    });
    note_items(i, "files", o.get("files"), false, false, |f| {
        object(f).is_some_and(|f| {
            f.get("path").and_then(non_empty).is_some()
                && matches!(f.get("new"), Some(JsValue::Bool(_)))
        })
    });
    note(i, "progress", o.get("progress"), false, |v| {
        record(v).is_some_and(|r| r.iter().all(|(_, v)| progress_status(v).is_some()))
    });
    note(i, "evidence", o.get("evidence"), false, |v| {
        record(v).is_some_and(|r| r.iter().all(|(_, v)| evidence(v).is_some()))
    });
    note_items(i, "decisions", o.get("decisions"), false, false, |d| {
        pair(d, "text", "date").is_some()
    });
    note(i, "solution", o.get("solution"), false, |v| {
        object(v).is_some_and(|s| {
            s.get("path").and_then(non_empty).is_some()
                && s.get("verdict").and_then(text).is_some_and(|verdict| {
                    matches!(verdict.as_str(), "READY" | "CONCERNS" | "BLOCKED")
                })
        })
    });
    note_items(i, "phases", o.get("phases"), false, false, |p| {
        object(p).is_some_and(|p| {
            p.get("name").and_then(non_empty).is_some()
                && p.get("acceptance")
                    .and_then(string_array)
                    .is_some_and(|ids| ids.iter().all(|id| acceptance_id(id)))
        })
    });
    note_items(i, "risks", o.get("risks"), false, false, |r| {
        pair(r, "risk", "rollback").is_some()
    });
    if issues.is_empty()
        && o.get("source")
            .is_some_and(|s| !matches!(s, JsValue::Undefined))
    {
        issues.push((
            "source".to_owned(),
            "is not a valid delivery source".to_owned(),
        ));
    }
    issues
}

/// The problems of a workplan the schema rejects, or `None` when the workplan is accepted or
/// Rust cannot tell (a `source` projection, a lone surrogate: see [`Parsed::Unmodeled`]). Never
/// `Some` of an empty list: what cannot be named is `(root): does not match the workplan schema`.
///
/// Deviation from the TS, on purpose: `checkWorkplan` prints one finding per zod issue with
/// zod's own message; the paths here follow zod's, the reasons are this port's own wording.
#[must_use]
pub fn schema_issues(raw: &JsValue) -> Option<Vec<SchemaIssue>> {
    if !matches!(parse_workplan(raw), Parsed::Rejected) {
        return None;
    }
    let mut issues = diagnose(raw);
    if issues.is_empty() {
        issues.push((
            "(root)".to_owned(),
            "does not match the workplan schema".to_owned(),
        ));
    }
    Some(issues)
}

/// `DeliveryPlanSourceSchema.safeParse(value).success`: a strict object of fixed keys.
fn source_is_well_formed(value: &JsValue) -> bool {
    const KEYS: [&str; 12] = [
        "kind",
        "stageSlug",
        "deliveryId",
        "partId",
        "baselineIdentity",
        "queueIdentity",
        "authorityGeneration",
        "contractDigest",
        "sourceDigest",
        "designDigest",
        "masterDigest",
        "criterionMap",
    ];
    const DIGESTS: [&str; 6] = [
        "baselineIdentity",
        "queueIdentity",
        "contractDigest",
        "sourceDigest",
        "designDigest",
        "masterDigest",
    ];
    let digits = |s: &str, prefix: char| {
        s.strip_prefix(prefix)
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    };
    let Some(o) = object(value) else {
        return false;
    };
    if o.entries()
        .iter()
        .any(|(k, _)| k.to_rust().is_none_or(|k| !KEYS.contains(&k.as_str())))
    {
        return false;
    }
    let field = |key: &str| text(o.get(key).unwrap_or(&JsValue::Undefined));
    let slug = |s: &str| {
        let mut chars = s.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let digest = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    let generation = match o.get("authorityGeneration") {
        None | Some(JsValue::Undefined) => true,
        Some(JsValue::Number(n)) => n.fract() == 0.0 && *n >= 1.0,
        Some(_) => false,
    };
    let map_ok = o.get("criterionMap").and_then(object).is_some_and(|map| {
        map.entries().iter().all(|(key, value)| {
            let part = text(value).and_then(|v| {
                let (p, a) = v.split_once('.')?;
                (digits(p, 'P') && digits(a, 'A')).then_some(())
            });
            key.to_rust().is_some_and(|k| acceptance_id(&k)) && part.is_some()
        })
    });
    generation
        && map_ok
        && field("kind").as_deref() == Some("master-delivery")
        && field("stageSlug").is_some_and(|s| slug(&s))
        && field("deliveryId").is_some_and(|s| digits(&s, 'E'))
        && field("partId").is_some_and(|s| digits(&s, 'P'))
        && DIGESTS
            .iter()
            .all(|key| field(key).is_some_and(|s| digest(&s)))
}

/// `checkStructural` has no finding.
fn structural(plan: &Plan, feature: &str) -> V<()> {
    let blocked = plan
        .solution
        .as_ref()
        .is_some_and(|(_, verdict)| verdict == "BLOCKED");
    if plan.feature != feature || blocked {
        return None;
    }
    let mut seen = BTreeSet::new();
    for c in &plan.acceptance {
        if !seen.insert(c.id.as_str())
            || js_trim(&c.command).is_empty()
            || js_trim(&c.expected).is_empty()
        {
            return None;
        }
        match parse_expected(&c.expected)? {
            Expected::Invalid(_) => return None,
            Expected::Free | Expected::Exit(_) | Expected::Contains(_) | Expected::NeedsJs => {}
        }
    }
    if plan
        .progress
        .iter()
        .any(|(id, _)| !seen.contains(id.as_str()))
    {
        return None;
    }
    let phases = plan.phases.as_deref().unwrap_or_default();
    if phases
        .iter()
        .flat_map(|(_, ids)| ids)
        .any(|id| !seen.contains(id.as_str()))
    {
        return None;
    }
    level_gate_findings(plan).is_empty().then_some(())
}

/// The sections a workplan owes at its level, as `(rule, message)` pairs in report order.
///
/// Levels 2 and 3 need phases and risks; only level 2 also needs a `solution`, because a level-3
/// feature carries its design in the approved spec. Every caller goes through here so the boolean
/// verdict and both finding lists agree. Rule ids keep the `level2-` prefix; the message names
/// the workplan's real level.
pub(crate) fn level_gate_findings(plan: &Plan) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if plan.level < 2 {
        return out;
    }
    let level = plan.level;
    if level == 2 && plan.solution.is_none() {
        out.push((
            "level2-solution",
            format!("level {level} requires a solution section"),
        ));
    }
    if plan.phases.as_ref().is_none_or(Vec::is_empty) {
        out.push((
            "level2-phases",
            format!("level {level} requires at least one phase"),
        ));
    }
    if plan.risks.as_ref().is_none_or(Vec::is_empty) {
        out.push((
            "level2-risks",
            format!("level {level} requires at least one risk with rollback"),
        ));
    }
    out
}

/// `checkLevel` has no finding.
fn level_ok(plan: &Plan, project: &ProjectContext) -> V<()> {
    let input = ClassifyInput {
        files: plan.file_paths(),
        critical_paths: project.critical_paths.clone().unwrap_or_default(),
        local_skill_ids: project
            .local_skill_ids
            .as_ref()
            .map(|ids| ids.iter().cloned().collect()),
        ..declared_flags_from_signals(&plan.signals)
    };
    let recomputed = classify(&input)?.level;
    (plan.classification_level.max(recomputed) <= plan.level).then_some(())
}

/// `readWorkplan(path)`'s `level` and `classification.signals` for a workplan zod accepts;
/// `None` for one it rejects or a `source` projection, which the caller hands to the TS.
#[must_use]
pub fn workplan_level_signals(raw: &JsValue) -> Option<(u8, Vec<String>)> {
    schema(raw).map(|plan| (plan.level, plan.signals))
}

/// `checkWorkplan(raw, { cwd, feature }).ok` (evidence notes never fail it), with the level.
#[must_use]
pub fn check_workplan(raw: &JsValue, feature: &str, project: &ProjectContext) -> Checked {
    let verdict = schema(raw).and_then(|plan| {
        structural(&plan, feature)?;
        level_ok(&plan, project)?;
        Some(Checked::Ok {
            level: plan.level,
            feature: plan.feature,
        })
    });
    verdict.unwrap_or(Checked::NeedsTs)
}

/// What `checkWorkplan(raw, { cwd, feature })` reports, with the findings the gate prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckReport {
    /// `ok`, with the workplan's `level` and `feature`.
    Ok {
        /// The declared level.
        level: u8,
        /// The declared feature.
        feature: String,
    },
    /// Not ok: `(rule, message)` per finding, in the TS's order.
    Failed(Vec<(String, String)>),
    /// A schema failure outside the classes [`zod_findings`] words, a `source` that is not a
    /// well-formed delivery projection, a lone surrogate or evidence notes: Rust does not
    /// reproduce the TS's output for it.
    NeedsTs,
}

/// [`check_workplan`] that also names each finding (`checkStructural` and `checkLevel`).
#[must_use]
pub fn check_workplan_report(
    raw: &JsValue,
    feature: &str,
    project: &ProjectContext,
) -> CheckReport {
    let (plan, delivery_v1) = match parse_workplan(raw) {
        Parsed::Valid(plan) => (plan, false),
        // A well-formed `source` makes `checkWorkplan` add the `delivery-v1-workplan` finding.
        Parsed::Unmodeled => match delivery_plan(raw) {
            Some(plan) => (plan, true),
            None => return CheckReport::NeedsTs,
        },
        Parsed::Rejected => {
            return zod_findings(raw).map_or(CheckReport::NeedsTs, CheckReport::Failed);
        }
    };
    let mut findings: Vec<(String, String)> = Vec::new();
    let mut add = |rule: &str, message: String| findings.push((rule.to_owned(), message));
    if plan.feature != feature {
        add(
            "feature-mismatch",
            format!("workplan feature \"{}\" is not \"{feature}\"", plan.feature),
        );
    }
    if let Some((path, verdict)) = &plan.solution
        && verdict == "BLOCKED"
    {
        add(
            "solution-blocked",
            format!("solution {path} has verdict BLOCKED"),
        );
    }
    let mut seen = BTreeSet::new();
    for c in &plan.acceptance {
        if !seen.insert(c.id.as_str()) {
            add(
                "acceptance-duplicate-id",
                format!("acceptance id {} is declared more than once", c.id),
            );
        }
    }
    for c in &plan.acceptance {
        if js_trim(&c.command).is_empty() {
            add(
                "acceptance-command",
                format!("{} is missing a command", c.id),
            );
        }
        if js_trim(&c.expected).is_empty() {
            add(
                "acceptance-expected",
                format!("{} is missing expected output", c.id),
            );
        }
        match parse_expected(&c.expected) {
            None => return CheckReport::NeedsTs,
            Some(Expected::Invalid(reason)) => {
                add("acceptance-expected-invalid", format!("{}: {reason}", c.id));
            }
            Some(_) => {}
        }
    }
    for (id, _) in &plan.progress {
        if !seen.contains(id.as_str()) {
            add(
                "progress-unknown-id",
                format!("progress references unknown id {id}"),
            );
        }
    }
    for (name, ids) in plan.phases.as_deref().unwrap_or_default() {
        for id in ids {
            if !seen.contains(id.as_str()) {
                add(
                    "phase-unknown-id",
                    format!("phase \"{name}\" references unknown id {id}"),
                );
            }
        }
    }
    for (rule, message) in level_gate_findings(&plan) {
        add(rule, message);
    }
    let input = ClassifyInput {
        files: plan.file_paths(),
        critical_paths: project.critical_paths.clone().unwrap_or_default(),
        local_skill_ids: project
            .local_skill_ids
            .as_ref()
            .map(|ids| ids.iter().cloned().collect()),
        ..declared_flags_from_signals(&plan.signals)
    };
    let Some(recomputed) = classify(&input).map(|r| r.level) else {
        return CheckReport::NeedsTs;
    };
    let expected = plan.classification_level.max(recomputed);
    if expected > plan.level {
        let winner = if recomputed > plan.classification_level {
            format!("recomputed level {recomputed}")
        } else {
            format!("embedded level {}", plan.classification_level)
        };
        add(
            "level-below-classification",
            format!(
                "declared level {} is below classify's level {expected} ({winner})",
                plan.level
            ),
        );
    }
    if delivery_v1 {
        add(
            "delivery-v1-workplan",
            "es un workplan de entrega v1 (source.kind master-delivery); la v1 del plan maestro es de solo lectura: corre navori master migrate".to_owned(),
        );
    }
    if findings.is_empty() {
        return CheckReport::Ok {
            level: plan.level,
            feature: plan.feature.clone(),
        };
    }
    // `formatCheckResult` appends evidence warnings after the findings: not reproduced.
    if plan.progress.iter().any(|(_, status)| status == "cumplido") {
        return CheckReport::NeedsTs;
    }
    CheckReport::Failed(findings)
}

#[cfg(test)]
mod source_tests {
    use super::{Parsed, parse_workplan};
    use crate::js_json::parse;

    fn verdict(source: &str) -> &'static str {
        let text = format!(
            r#"{{"feature":"f","level":1,"classification":{{"score":0,"level":0,"signals":[]}},"objective":"o","acceptance":[{{"id":"A1","description":"d","command":"c","expected":"exit 0"}}],"source":{source}}}"#
        );
        match parse(&text).as_ref().map(parse_workplan) {
            Some(Parsed::Valid(_)) => "valid",
            Some(Parsed::Rejected) => "rejected",
            Some(Parsed::Unmodeled) => "unmodeled",
            None => "unparsed",
        }
    }

    // Covers: R73
    #[test]
    fn a_malformed_source_is_zods_verdict_and_a_well_formed_one_is_the_masters() {
        let digest = "a".repeat(64);
        let full = format!(
            r#"{{"kind":"master-delivery","stageSlug":"s-1","deliveryId":"E1","partId":"P2","baselineIdentity":"{digest}","queueIdentity":"{digest}","contractDigest":"{digest}","sourceDigest":"{digest}","designDigest":"{digest}","masterDigest":"{digest}","criterionMap":{{"A1":"P2.A1"}}}}"#
        );
        assert_eq!(verdict(&full), "unmodeled");
        assert_eq!(verdict(r#"{"kind":"master-delivery"}"#), "rejected");
        assert_eq!(verdict("7"), "rejected");
        assert_eq!(
            verdict(&full.replace(r#""A1":"P2.A1""#, r#""A1":"P2""#)),
            "rejected"
        );
        assert_eq!(
            verdict(&full.replace(r#""E1""#, r#""E1","extra":1"#)),
            "rejected"
        );
    }
}

#[cfg(test)]
mod zod_text_tests {
    #![allow(clippy::expect_used, reason = "test assertions")]

    use super::{CheckReport, ProjectContext, check_workplan_report};
    use crate::js_json::parse;

    const HEAD: &str = r#""feature":"f","level":1,"classification":{"score":0,"level":0,"signals":[]},"objective":"o""#;

    fn report(extra: &str) -> CheckReport {
        let text = format!("{{{HEAD}{extra}}}");
        let raw = parse(&text).expect("test JSON parses");
        check_workplan_report(&raw, "f", &ProjectContext::default())
    }

    fn schema(lines: &[&str]) -> CheckReport {
        CheckReport::Failed(
            lines
                .iter()
                .map(|l| ("schema".to_owned(), (*l).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn a_rejected_workplan_gets_zods_words_for_the_modelled_faults() {
        assert_eq!(
            report(""),
            schema(&["acceptance: Invalid input: expected array, received undefined"])
        );
        assert_eq!(
            report(r#","acceptance":[]"#),
            schema(&["acceptance: Too small: expected array to have >=1 items"])
        );
        assert_eq!(
            report(r#","acceptance":[7,{"id":"x","description":"","command":3}]"#),
            schema(&[
                "acceptance.0: Invalid input: expected object, received number",
                "acceptance.1.id: acceptance id must look like A1, A2, ...",
                "acceptance.1.description: Too small: expected string to have >=1 characters",
                "acceptance.1.command: Invalid input: expected string, received number",
                "acceptance.1.expected: Invalid input: expected string, received undefined",
            ])
        );
    }

    #[test]
    fn level_three_drops_only_the_solution_requirement() {
        let acceptance =
            r#","acceptance":[{"id":"A1","description":"d","command":"c","expected":"exit 0"}]"#;
        let phases = r#","phases":[{"name":"p","acceptance":["A1"]}]"#;
        let risks = r#","risks":[{"risk":"r","rollback":"b"}]"#;
        let failed = |rule: &str, message: &str| {
            CheckReport::Failed(vec![(rule.to_owned(), message.to_owned())])
        };
        assert_eq!(
            report(&format!(r#","level":3{acceptance}{phases}{risks}"#)),
            CheckReport::Ok {
                level: 3,
                feature: "f".to_owned()
            }
        );
        assert_eq!(
            report(&format!(r#","level":3{acceptance}{risks}"#)),
            failed("level2-phases", "level 3 requires at least one phase")
        );
        assert_eq!(
            report(&format!(r#","level":3{acceptance}{phases}"#)),
            failed(
                "level2-risks",
                "level 3 requires at least one risk with rollback"
            )
        );
        assert_eq!(
            report(&format!(r#","level":2{acceptance}{phases}{risks}"#)),
            failed("level2-solution", "level 2 requires a solution section")
        );
    }

    #[test]
    fn a_fault_outside_the_modelled_classes_stays_with_the_ts() {
        // A fault outside feature/objective/acceptance: zod's wording is not modelled.
        let raw = parse(r#"{"feature":"f","level":7}"#).expect("test JSON parses");
        assert_eq!(
            check_workplan_report(&raw, "f", &ProjectContext::default()),
            CheckReport::NeedsTs
        );
    }
}
