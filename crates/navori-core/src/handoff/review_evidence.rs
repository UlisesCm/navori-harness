//! Verification of a review's producer evidence (`lib/handoff/review-evidence.ts`, spec 0042
//! D5/R16; spec 0060 T10/T11): `checkSealedEvidence`, `correlateReview` and
//! `reviewEvidenceWarning`. Reading only: `begin`, `seal` and the review gate stay in the TS.
//!
//! Every function answers `Err(Unmodeled)` where the TS's answer depends on something this port
//! does not reproduce (a JSON document Rust cannot read exactly, a path the TS would throw on, a
//! parallel authority), and the caller hands the whole command to the TS.

use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::Unmodeled;
use super::ownership::{
    OwnershipQuery, current_ownership, independent_actor, parse_actor, read_json, strict,
};
use super::review::{Sidecar, iso_now, parse_sidecar};
use crate::content_identity::{
    self, CONTENT_ALG, CONTENT_MAX_BYTES, CONTENT_TIMEOUT, PublishEntry, hex,
};
use crate::diagnose::receipt::evidence_identity;
use crate::js_json::{JsObject, JsValue};
use crate::process::Env;
use crate::state_files::{Refusal, StateRoot, artifact_path, resolve_state_root};

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `/^[a-f0-9]{64}$/`.
fn hex64(text: &str) -> bool {
    is_hex(text, 64)
}

/// `/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/`.
fn git_sha(text: &str) -> bool {
    is_hex(text, 40) || is_hex(text, 64)
}

/// `/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z$/`.
fn iso_utc(text: &str) -> bool {
    let b = text.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if b.len() < 20 || !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) {
        return false;
    }
    if b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return false;
    }
    if !digits(14..16) || !digits(17..19) {
        return false;
    }
    match &b[19..] {
        [b'Z'] => true,
        [b'.', rest @ .., b'Z'] => !rest.is_empty() && rest.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}

/// `Date.parse(text)` for `YYYY-MM-DDTHH:MM:SS(.d+)?Z` with V8's reading (a day up to 31 in any
/// month overflows into the next; the fraction keeps its first three digits); `None` for any
/// other text, which the caller hands to the TS.
#[must_use]
pub fn iso_utc_ms(text: &str) -> Option<i64> {
    if !iso_utc(text) {
        return None;
    }
    let b = text.as_bytes();
    let n = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hour, minute, second) = (n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let fraction = &b[19..b.len() - 1];
    let millis = match fraction.split_first() {
        None => 0,
        Some((_, digits)) => {
            let mut ms = 0;
            for i in 0..3 {
                ms = ms * 10 + i64::from(digits.get(i).map_or(0, |d| d - b'0'));
            }
            ms
        }
    };
    // `days_from_civil` (Howard Hinnant) for the first of the month, then the day as an offset.
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468 + (day - 1);
    Some(((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis)
}

/// `/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/`.
pub(super) fn uuid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| is_hex(p, n))
}

/// An optional field: absent is `Some(None)`; present and invalid is `None`.
fn opt<T>(o: &JsObject, key: &str, parse: impl Fn(&JsValue) -> Option<T>) -> Option<Option<T>> {
    o.get(key).map_or(Some(None), |v| parse(v).map(Some))
}

fn str_where(value: &JsValue, check: impl Fn(&str) -> bool) -> Option<String> {
    match value {
        JsValue::String(s) => s.to_rust().filter(|t| check(t)),
        _ => None,
    }
}

fn number_is(value: Option<&JsValue>, expected: f64) -> bool {
    matches!(value, Some(JsValue::Number(n)) if *n == expected)
}

/// The identity half shared by the stamp, the evidence and the gate run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct IdentityFields {
    pub(super) fingerprint: String,
    pub(super) base: Option<String>,
    pub(super) gate: Option<String>,
    pub(super) inputs: String,
}

/// `sameIdentity(a, b)`.
pub(super) fn same_identity(a: &IdentityFields, b: &IdentityFields) -> bool {
    a == b
}

/// Whether `current` is a neutral advance of the base the stamp recorded (#2025): same gate and
/// inputs, the same content fingerprint (only the base moved), a new base that descends from the old one, and a publish set equal to the stamped one
/// that the advance did not touch (see [`content_identity::neutral_advance`]). A stamp without a
/// publish set never is: it keeps the exact comparison.
// Declared limit: a semantic clash without a shared file passes; dev's CI after the merge covers
// it, with an immediate revert if red.
pub(super) fn neutral_advance_of(
    cwd: &str,
    env: &Env,
    stamp: &Stamp,
    current: &IdentityFields,
) -> bool {
    let then = &stamp.shape.identity;
    let (Some(from), Some(to), Some(publish)) = (&then.base, &current.base, &stamp.publish) else {
        return false;
    };
    then.fingerprint == current.fingerprint
        && then.gate == current.gate
        && then.inputs == current.inputs
        && content_identity::neutral_advance(Path::new(cwd), env, from, to, publish)
}

/// The sealed evidence is the stamp's own identity, or the stamp's identity with the base it was
/// sealed against after a neutral advance (`baseAdvancedFrom` names the stamp's base).
fn evidence_follows_stamp(stamp: &Stamp, evidence: &Evidence) -> bool {
    let (then, sealed) = (&stamp.shape.identity, &evidence.shape.identity);
    match &evidence.base_advanced_from {
        None => same_identity(then, sealed),
        Some(from) => {
            evidence.state == "validated"
                && then.base.as_ref() == Some(from)
                && sealed.base.is_some()
                && sealed.base != then.base
                && sealed.fingerprint == then.fingerprint
                && sealed.gate == then.gate
                && sealed.inputs == then.inputs
        }
    }
}

/// The gate run is of the stamp's identity, or of its neutral advance: same fingerprint, gate and
/// inputs and a base that descends from the stamp's (the run itself checked the rest when it started).
pub(super) fn gate_run_follows_stamp(
    cwd: &str,
    env: &Env,
    stamp: &Stamp,
    run: &IdentityFields,
) -> bool {
    let then = &stamp.shape.identity;
    if same_identity(then, run) {
        return true;
    }
    let (Some(from), Some(to)) = (&then.base, &run.base) else {
        return false;
    };
    then.fingerprint == run.fingerprint
        && then.gate == run.gate
        && then.inputs == run.inputs
        && stamp.publish.is_some()
        && content_identity::is_strict_ancestor(Path::new(cwd), env, from, to)
}

/// `IdentityShape`, parsed: the identity, `head`, `startedAt`, `reviewer` and `ownership`.
#[derive(Debug, Clone)]
pub(super) struct Shape {
    pub(super) identity: IdentityFields,
    pub(super) head: String,
    pub(super) started_at: String,
    pub(super) reviewer: Option<JsValue>,
    pub(super) ownership: Option<String>,
}

/// Keys a strict object accepts: required ones must be present, optional ones may be.
fn only_keys(o: &JsObject, required: &[&str], optional: &[&str]) -> bool {
    required.iter().all(|k| o.has(k))
        && o.entries()
            .iter()
            .all(|(k, _)| required.iter().chain(optional).any(|key| k.is(key)))
}

fn shape(o: &JsObject) -> Option<Shape> {
    let base = match o.get("base")? {
        JsValue::Null => None,
        value => Some(str_where(value, git_sha)?),
    };
    let reviewer = opt(o, "reviewer", |v| parse_actor(v).map(|_| v.clone()))?;
    Some(Shape {
        identity: IdentityFields {
            fingerprint: str_where(o.get("fingerprint")?, hex64)?,
            base,
            gate: opt(o, "gate", |v| str_where(v, hex64))?,
            inputs: str_where(o.get("inputs")?, hex64)?,
        },
        head: str_where(o.get("head")?, git_sha)?,
        started_at: str_where(o.get("startedAt")?, iso_utc)?,
        reviewer,
        ownership: opt(o, "ownership", |v| str_where(v, hex64))?,
    })
}

/// `ReviewStampSchema`, parsed.
#[derive(Debug, Clone)]
pub(super) struct Stamp {
    pub(super) nonce: String,
    pub(super) feature: String,
    pub(super) target: Option<String>,
    pub(super) shape: Shape,
    /// The publish set and its blobs at `begin` (#2025), read from its own file next to the stamp;
    /// `None` (a stamp begun without it, or an unreadable file) is compared exactly.
    pub(super) publish: Option<Vec<PublishEntry>>,
}

/// `ReviewEditBindingSchema`.
fn edit_binding(value: &JsValue) -> Option<()> {
    let o = strict(
        value,
        &["v", "checkout", "gitDir", "commonDir", "stateDir", "target"],
    )?;
    if !number_is(o.get("v"), 1.0) {
        return None;
    }
    for key in ["checkout", "gitDir", "commonDir", "target"] {
        str_where(o.get(key)?, |t| !t.is_empty())?;
    }
    str_where(o.get("stateDir")?, |t| t == ".navori/state/handoffs")?;
    Some(())
}

/// `publish`: `[{ path, blob }]`, a blob being a git sha or `deleted`.
fn publish_entries(value: &JsValue) -> Option<Vec<PublishEntry>> {
    let JsValue::Array(items) = value else {
        return None;
    };
    items
        .iter()
        .map(|item| {
            let o = strict(item, &["path", "blob"])?;
            Some((
                str_where(o.get("path")?, |p| !p.is_empty())?,
                str_where(o.get("blob")?, |b| b == "deleted" || git_sha(b))?,
            ))
        })
        .collect()
}

fn parse_stamp(value: &JsValue) -> Option<Stamp> {
    let JsValue::Object(o) = value else {
        return None;
    };
    let optional = ["target", "editBinding", "gate", "reviewer", "ownership"];
    let required = [
        "v",
        "alg",
        "nonce",
        "feature",
        "fingerprint",
        "base",
        "head",
        "inputs",
        "startedAt",
    ];
    if !only_keys(o, &required, &optional) || !number_is(o.get("v"), 1.0) {
        return None;
    }
    str_where(o.get("alg")?, |a| a == CONTENT_ALG)?;
    opt(o, "editBinding", edit_binding)?;
    Some(Stamp {
        nonce: str_where(o.get("nonce")?, uuid)?,
        feature: str_where(o.get("feature")?, |f| !f.is_empty())?,
        target: opt(o, "target", |v| str_where(v, |_| true))?,
        shape: shape(o)?,
        publish: None,
    })
}

/// `ReviewEvidenceSchema`, parsed, with the raw object for the seal.
#[derive(Debug, Clone)]
pub struct Evidence {
    /// `nonce`.
    pub nonce: String,
    /// `state`.
    pub state: String,
    /// `sealedAt`.
    pub sealed_at: String,
    seal: String,
    gate_run: Option<String>,
    /// The base the stamp recorded when the seal accepted a neutral advance of it (#2025).
    base_advanced_from: Option<String>,
    shape: Shape,
    raw: JsObject,
}

impl Evidence {
    /// `startedAt`.
    #[must_use]
    pub fn started_at(&self) -> &str {
        &self.shape.started_at
    }
}

pub(super) fn parse_evidence(value: &JsValue) -> Option<Evidence> {
    let JsValue::Object(o) = value else {
        return None;
    };
    let required = [
        "v",
        "alg",
        "state",
        "nonce",
        "sealedAt",
        "seal",
        "fingerprint",
        "base",
        "head",
        "inputs",
        "startedAt",
    ];
    let optional = [
        "sealedFingerprint",
        "gateRun",
        "gate",
        "reviewer",
        "ownership",
        "baseAdvancedFrom",
    ];
    if !only_keys(o, &required, &optional) || !number_is(o.get("v"), 1.0) {
        return None;
    }
    str_where(o.get("alg")?, |a| a == CONTENT_ALG)?;
    opt(o, "sealedFingerprint", |v| str_where(v, hex64))?;
    Some(Evidence {
        base_advanced_from: opt(o, "baseAdvancedFrom", |v| str_where(v, git_sha))?,
        nonce: str_where(o.get("nonce")?, uuid)?,
        state: str_where(o.get("state")?, |s| {
            s == "validated" || s == "changed-during-review"
        })?,
        sealed_at: str_where(o.get("sealedAt")?, iso_utc)?,
        seal: str_where(o.get("seal")?, hex64)?,
        gate_run: opt(o, "gateRun", |v| str_where(v, hex64))?,
        shape: shape(o)?,
        raw: o.clone(),
    })
}

/// `canonical(value)`: deterministic JSON, keys sorted by UTF-16 code units, `undefined` dropped.
fn canonical(value: &JsValue) -> Option<String> {
    match value {
        JsValue::Array(items) => {
            let parts = items.iter().map(canonical).collect::<Option<Vec<_>>>()?;
            Some(format!("[{}]", parts.join(",")))
        }
        JsValue::Object(o) => {
            let mut entries: Vec<_> = o
                .entries()
                .iter()
                .filter(|(_, v)| !matches!(v, JsValue::Undefined))
                .collect();
            entries.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            let parts = entries
                .iter()
                .map(|(k, v)| {
                    Some(format!(
                        "{}:{}",
                        JsValue::String(k.clone()).stringify(None)?,
                        canonical(v)?
                    ))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(format!("{{{}}}", parts.join(",")))
        }
        other => other.stringify(None),
    }
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `sealDigest(sidecar, body)`.
pub(super) fn seal_digest(sidecar: &Sidecar, body: &JsObject) -> Option<String> {
    let mut head = JsObject::new();
    head.insert("feature", JsValue::string(&sidecar.feature));
    head.insert("verdict", sidecar.verdict.clone());
    let findings = sidecar
        .findings
        .iter()
        .map(|f| {
            let mut o = JsObject::new();
            for (k, v) in &f.fields {
                o.insert(*k, v.clone());
            }
            JsValue::Object(o)
        })
        .collect();
    head.insert("findings", JsValue::Array(findings));
    let text = format!(
        "{}\0{}",
        canonical(&JsValue::Object(head))?,
        canonical(&JsValue::Object(body.clone()))?
    );
    Some(sha256(text.as_bytes()))
}

fn refusal<T>(r: Result<T, Refusal>) -> Result<Option<T>, Unmodeled> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(Refusal::Message(_)) => Ok(None),
        Err(Refusal::Unmodeled) => Err(Unmodeled),
    }
}

/// A state artifact path the TS computes outside any `try`: a thrown message is [`Unmodeled`].
fn artifact(root: &StateRoot, name: &str) -> Result<String, Unmodeled> {
    artifact_path(root, name).map_err(|_| Unmodeled)
}

/// `readStamp(root, feature, nonce)`.
pub(super) fn read_stamp(
    root: &StateRoot,
    feature: &str,
    nonce: &str,
) -> Result<Option<Stamp>, Unmodeled> {
    let path = artifact(root, &format!("review_{feature}.{nonce}.begin.json"))?;
    let Ok(meta) = std::fs::metadata(&path) else {
        return Ok(None);
    };
    // `readJson` swallows the `EISDIR` of a directory: `undefined`, which zod rejects.
    if meta.is_dir() {
        return Ok(None);
    }
    let stamp = read_json(&path)?.as_ref().and_then(parse_stamp);
    let mut stamp = stamp.filter(|s| s.nonce == nonce && s.feature == feature);
    if let Some(stamp) = &mut stamp {
        stamp.publish = read_publish(root, feature, nonce);
    }
    Ok(stamp)
}

/// The name of the file holding a review's publish set (#2025). It lives next to the stamp, not in
/// it: the stamp's schema is strict and the pinned TS refuses a stamp with a key it does not know.
pub(super) fn publish_name(feature: &str, nonce: &str) -> String {
    format!("review_{feature}.{nonce}.publish.json")
}

/// `{ v: 1, nonce, publish: [{ path, blob }] }`, a blob being a git sha or `deleted`. Anything
/// missing or unreadable is `None`: the stamp is then compared exactly.
fn read_publish(root: &StateRoot, feature: &str, nonce: &str) -> Option<Vec<PublishEntry>> {
    let path = artifact_path(root, &publish_name(feature, nonce)).ok()?;
    let value = read_json(&path).ok()??;
    let o = strict(&value, &["v", "nonce", "publish"])?;
    if !number_is(o.get("v"), 1.0) || str_where(o.get("nonce")?, |n| n == nonce).is_none() {
        return None;
    }
    publish_entries(o.get("publish")?)
}

/// `ReviewGateSchema` checks, then `reviewGateDigest(root, stamp)`: the digest of a finished,
/// matching gate run whose log still ends green, or `Ok(None)` where the TS throws.
pub(super) fn review_gate_digest(
    root: &StateRoot,
    stamp: &Stamp,
    target: Option<&str>,
    env: &Env,
) -> Result<Option<String>, Unmodeled> {
    Ok(review_gate_check(root, stamp, target, env)?.ok())
}

/// [`review_gate_digest`] with the message the TS throws: `Err(Some(message))` for the three
/// checks it words itself, `Err(None)` where the throw is a zod, filesystem or state-root error.
pub(super) fn review_gate_check(
    root: &StateRoot,
    stamp: &Stamp,
    target: Option<&str>,
    env: &Env,
) -> Result<Result<String, Option<String>>, Unmodeled> {
    let mismatch = || Ok(Err(Some("gate run does not match this review".to_owned())));
    let path = artifact(
        root,
        &format!("review_{}.{}.gate.json", stamp.feature, stamp.nonce),
    )?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(Err(None)),
    };
    let raw = String::from_utf8(bytes).map_err(|_| Unmodeled)?;
    let value = crate::js_json::parse(&raw).ok_or(Unmodeled)?;
    if super::ownership::has_lone_surrogate(&value) {
        return Err(Unmodeled);
    }
    let Some(run) = gate_run(&value) else {
        return Ok(Err(None));
    };
    let now = iso_now();
    if run.feature != stamp.feature
        || run.nonce != stamp.nonce
        || run.cwd != root.cwd
        || Some(&run.target) != stamp.target.as_ref()
        || target.is_some_and(|t| run.target != t)
        || !gate_run_follows_stamp(&root.cwd, env, stamp, &run.identity)
        || run.started_at < stamp.shape.started_at
        || run.finished_at < run.started_at
        || run.finished_at > now
    {
        return mismatch();
    }
    if run.log.contains('\\') || run.log.contains('\0') {
        return Err(Unmodeled);
    }
    let resolved = crate::posix::resolve(&root.cwd, &run.log);
    let rel = crate::posix::relative(&root.cwd, &resolved);
    if run.log.starts_with('/') || rel.starts_with("..") || !rel.starts_with(".navori/state/gate/")
    {
        return Ok(Err(Some("gate log escapes this checkout".to_owned())));
    }
    let Some(log_root) = refusal(resolve_state_root(
        &root.cwd,
        &root.cwd,
        "gate",
        Some(".navori/state/gate"),
    ))?
    else {
        return Ok(Err(None));
    };
    let name = crate::posix::relative(&log_root.path, &resolved);
    let Some(safe) = refusal(artifact_path(&log_root, &name))? else {
        return Ok(Err(None));
    };
    let Ok(log) = std::fs::read(&safe) else {
        return Ok(Err(None));
    };
    let text = String::from_utf8_lossy(&log);
    let last = crate::integrity::js_trim_end(&text)
        .rsplit('\n')
        .next()
        .unwrap_or_default();
    let sentinel = crate::gate::cache::pass_sentinel("full", &stamp.shape.identity.fingerprint);
    if sha256(&log) != run.log_hash || last != sentinel {
        return Ok(Err(Some(
            "gate log is missing, changed or incomplete".to_owned(),
        )));
    }
    Ok(Ok(sha256(raw.as_bytes())))
}

struct GateRun {
    feature: String,
    nonce: String,
    cwd: String,
    target: String,
    identity: IdentityFields,
    started_at: String,
    finished_at: String,
    log: String,
    log_hash: String,
}

/// `ReviewGateSchema.parse(value)`, `None` where zod throws.
fn gate_run(value: &JsValue) -> Option<GateRun> {
    let JsValue::Object(o) = value else {
        return None;
    };
    let required = [
        "v",
        "feature",
        "nonce",
        "cwd",
        "target",
        "fingerprint",
        "base",
        "gate",
        "inputs",
        "startedAt",
        "finishedAt",
        "executorPid",
        "exitCode",
        "log",
        "logHash",
    ];
    // `cached` and `cachedAt` (spec 0075) mark a run answered by a recorded green.
    if !only_keys(o, &required, &["executorSession", "cached", "cachedAt"])
        || !matches!(o.get("cached"), None | Some(JsValue::Bool(true)))
        || o.has("cached") != o.has("cachedAt")
        || !number_is(o.get("v"), 1.0)
        || !number_is(o.get("exitCode"), 0.0)
    {
        return None;
    }
    match o.get("executorPid")? {
        JsValue::Number(n) if n.fract() == 0.0 && *n > 0.0 && *n <= 9_007_199_254_740_991.0 => {}
        _ => return None,
    }
    opt(o, "executorSession", |v| str_where(v, |_| true))?;
    opt(o, "cachedAt", |v| str_where(v, iso_utc))?;
    let any = |key: &str| str_where(o.get(key)?, |_| true);
    let base = match o.get("base")? {
        JsValue::Null => None,
        value => Some(str_where(value, git_sha)?),
    };
    Some(GateRun {
        feature: any("feature")?,
        nonce: str_where(o.get("nonce")?, uuid)?,
        cwd: any("cwd")?,
        target: any("target")?,
        identity: IdentityFields {
            fingerprint: str_where(o.get("fingerprint")?, hex64)?,
            base,
            gate: Some(str_where(o.get("gate")?, hex64)?),
            inputs: str_where(o.get("inputs")?, hex64)?,
        },
        started_at: str_where(o.get("startedAt")?, iso_utc)?,
        finished_at: str_where(o.get("finishedAt")?, iso_utc)?,
        log: any("log")?,
        log_hash: str_where(o.get("logHash")?, hex64)?,
    })
}

/// `SealedCheck`.
#[derive(Debug, Clone)]
pub enum SealedCheck {
    /// `missing`, `invalid` or `unknown-algorithm`.
    Failed(&'static str),
    /// `sealed` or `changed-during-review`, with the verified evidence and the target the begin
    /// stamp recorded (the TS's `target`).
    Verified(&'static str, Box<Evidence>, Option<String>),
}

impl SealedCheck {
    /// The TS's `status`.
    #[must_use]
    pub fn status(&self) -> &'static str {
        match self {
            Self::Failed(s) | Self::Verified(s, ..) => s,
        }
    }
}

/// `checkSealedEvidence(root, sidecar)`: shape, algorithm, the nonce's stamp and the seal, without
/// recomputing the content identity.
///
/// # Errors
/// [`Unmodeled`] when the TS's answer depends on something this port does not reproduce.
pub fn check_sealed_evidence(
    root: &StateRoot,
    sidecar: &Sidecar,
    env: &Env,
) -> Result<SealedCheck, Unmodeled> {
    let invalid = Ok(SealedCheck::Failed("invalid"));
    let Some(raw) = &sidecar.evidence else {
        return Ok(SealedCheck::Failed("missing"));
    };
    let JsValue::Object(declared) = raw else {
        return invalid;
    };
    if let (Some(JsValue::Number(v)), Some(JsValue::String(alg))) =
        (declared.get("v"), declared.get("alg"))
        && (*v != 1.0 || !alg.is(CONTENT_ALG))
    {
        return Ok(SealedCheck::Failed("unknown-algorithm"));
    }
    if super::ownership::has_lone_surrogate(raw) {
        return Err(Unmodeled);
    }
    let Some(evidence) = parse_evidence(raw) else {
        return invalid;
    };
    let Some(stamp) = read_stamp(root, &sidecar.feature, &evidence.nonce)? else {
        return invalid;
    };
    let reviewer = |v: &Option<JsValue>| v.as_ref().and_then(canonical);
    if !evidence_follows_stamp(&stamp, &evidence)
        || stamp.shape.head != evidence.shape.head
        || stamp.shape.started_at != evidence.shape.started_at
        || reviewer(&stamp.shape.reviewer) != reviewer(&evidence.shape.reviewer)
        || stamp.shape.ownership != evidence.shape.ownership
    {
        return invalid;
    }
    let mut body = evidence.raw.clone();
    body.remove("seal");
    if seal_digest(sidecar, &body).ok_or(Unmodeled)? != evidence.seal {
        return invalid;
    }
    if let Some(gate_run) = &evidence.gate_run
        && review_gate_digest(root, &stamp, None, env)?.as_ref() != Some(gate_run)
    {
        return invalid;
    }
    let status = if evidence.state == "validated" {
        "sealed"
    } else {
        "changed-during-review"
    };
    Ok(SealedCheck::Verified(
        status,
        Box::new(evidence),
        stamp.target.clone(),
    ))
}

/// What `currentIdentity` needs from `EvidenceOptions`.
#[derive(Debug, Clone, Copy)]
pub struct EvidenceOptions<'a> {
    /// The resolved target branch.
    pub target: &'a str,
    /// `qualityGate.full`; `""` when none is configured.
    pub gate: &'a str,
    /// `currentContent`, already computed by the caller.
    pub current_content: Option<&'a Result<content_identity::Identity, content_identity::Failure>>,
    /// Bound on a content identity computed here.
    pub timeout: Option<Duration>,
}

/// `currentIdentity(root, options)` with what `begin` also reports.
pub(super) struct Current {
    pub(super) identity: IdentityFields,
    pub(super) head: String,
    pub(super) index_diverges: bool,
}

/// `currentIdentity(root, options)`.
fn current_identity(
    root: &StateRoot,
    options: &EvidenceOptions<'_>,
    env: &Env,
) -> Option<(IdentityFields, String)> {
    current_identity_full(root, options, env).map(|c| (c.identity, c.head))
}

/// `currentIdentity(root, options)`, with `indexDiverges`.
pub(super) fn current_identity_full(
    root: &StateRoot,
    options: &EvidenceOptions<'_>,
    env: &Env,
) -> Option<Current> {
    let computed;
    let content = match options.current_content {
        Some(content) => content,
        None => {
            computed = content_identity::working_for(
                Path::new(&root.cwd),
                env,
                Some(options.target),
                options.timeout.unwrap_or(CONTENT_TIMEOUT),
                CONTENT_MAX_BYTES,
            );
            &computed
        }
    };
    let content = content.as_ref().ok()?;
    let evidence = evidence_identity(Path::new(&root.cwd), options.gate).ok()?;
    Some(Current {
        identity: IdentityFields {
            fingerprint: content.fingerprint.clone(),
            base: content.base.clone(),
            gate: (!options.gate.is_empty()).then_some(evidence.gate),
            inputs: evidence.inputs,
        },
        head: content.head.clone(),
        index_diverges: content.index_diverges,
    })
}

/// `process.env.CODEX_THREAD_ID` is set and not empty.
#[must_use]
pub fn codex_thread(env: &Env) -> bool {
    env.iter()
        .any(|(k, v)| k == "CODEX_THREAD_ID" && !v.is_empty())
}

/// `ReviewCorrelationResult`.
#[derive(Debug, Clone)]
pub struct Correlation {
    /// `correlation`.
    pub correlation: &'static str,
    /// `evidence`, when it verified.
    pub evidence: Option<Box<Evidence>>,
    /// `differs`: the identity fields that changed, set only for `changed-after-review`.
    pub differs: Vec<&'static str>,
}

/// `correlateReview(root, sidecar, options)`: `checkSealedEvidence` plus the current identity.
///
/// # Errors
/// [`Unmodeled`] when the TS's answer depends on something this port does not reproduce.
pub fn correlate_review(
    root: &StateRoot,
    sidecar: &Sidecar,
    options: Option<&EvidenceOptions<'_>>,
    env: &Env,
) -> Result<Correlation, Unmodeled> {
    let (status, evidence) = match check_sealed_evidence(root, sidecar, env)? {
        SealedCheck::Failed(status) => {
            return Ok(Correlation {
                correlation: status,
                evidence: None,
                differs: Vec::new(),
            });
        }
        SealedCheck::Verified(status, evidence, _) => (status, evidence),
    };
    let done = |correlation: &'static str, evidence: Box<Evidence>| {
        Ok(Correlation {
            correlation,
            evidence: Some(evidence),
            differs: Vec::new(),
        })
    };
    if status == "changed-during-review" {
        return done("changed-during-review", evidence);
    }
    let current = options.and_then(|o| current_identity(root, o, env));
    let Some((current, head)) = current else {
        return done("unavailable", evidence);
    };
    if codex_thread(env) || evidence.shape.reviewer.is_some() {
        let reviewer = evidence.shape.reviewer.as_ref().and_then(parse_actor);
        let ownership = match options {
            Some(o) => current_ownership(&OwnershipQuery {
                cwd: &root.cwd,
                feature: &sidecar.feature,
                target: o.target,
                fingerprint: &current.fingerprint,
                head: &head,
                base: current.base.as_deref(),
                dir: Some(&root.dir),
            })?,
            None => None,
        };
        let independent = match (&reviewer, &ownership) {
            (Some(reviewer), Some(ownership)) => {
                Some(&ownership.handoff) == evidence.shape.ownership.as_ref()
                    && independent_actor(reviewer, &ownership.actors)
            }
            _ => false,
        };
        if !independent {
            return done("unavailable", evidence);
        }
    }
    let advanced = || {
        read_stamp(root, &sidecar.feature, &evidence.nonce)
            .ok()
            .flatten()
            .is_some_and(|stamp| {
                evidence_follows_stamp(&stamp, &evidence)
                    && neutral_advance_of(&root.cwd, env, &stamp, &current)
            })
    };
    if same_identity(&current, &evidence.shape.identity) || advanced() {
        done("correlated", evidence)
    } else {
        let then = &evidence.shape.identity;
        let differs = [
            ("fingerprint", current.fingerprint != then.fingerprint),
            ("base", current.base != then.base),
            ("gate", current.gate != then.gate),
            ("inputs", current.inputs != then.inputs),
        ]
        .into_iter()
        .filter_map(|(field, changed)| changed.then_some(field))
        .collect();
        Ok(Correlation {
            correlation: "changed-after-review",
            evidence: Some(evidence),
            differs,
        })
    }
}

/// `reviewEvidenceWarning(root, feature, options)`: why this review is not current, or `None`.
///
/// # Errors
/// [`Unmodeled`] when the TS's answer depends on something this port does not reproduce.
pub fn review_evidence_warning(
    root: &StateRoot,
    feature: &str,
    options: Option<&EvidenceOptions<'_>>,
    env: &Env,
) -> Result<Option<String>, Unmodeled> {
    let name = format!("review_{feature}.json");
    let path = artifact(root, &name)?;
    let Ok(meta) = std::fs::metadata(&path) else {
        return Ok(Some(format!(
            "{name} not found; the review is uncorrelated"
        )));
    };
    let sidecar = if meta.is_dir() {
        None
    } else {
        read_json(&path)?.as_ref().and_then(parse_sidecar)
    };
    let Some(sidecar) = sidecar else {
        return Ok(Some(format!("{name} is not a valid sidecar")));
    };
    if sidecar.feature != feature
        || !matches!(&sidecar.verdict, JsValue::String(v) if v.is("APPROVED"))
    {
        return Ok(Some(format!("{name} does not approve this feature")));
    }
    let (checked, ok, differs) = match options {
        Some(_) => {
            let found = correlate_review(root, &sidecar, options, env)?;
            (found.correlation, "correlated", found.differs)
        }
        None => (
            check_sealed_evidence(root, &sidecar, env)?.status(),
            "sealed",
            Vec::new(),
        ),
    };
    Ok((checked != ok).then(|| uncorrelated_message(&name, checked, &differs)))
}

/// The warning for a review that is not current. Names the identity fields that changed, so a
/// `changed-after-review` says why without re-deriving it (#1930).
fn uncorrelated_message(name: &str, checked: &str, differs: &[&str]) -> String {
    let detail = if differs.is_empty() {
        checked.to_owned()
    } else {
        format!("{checked}; differs: {}", differs.join(", "))
    };
    format!("{name} has no current independent evidence ({detail}); the review is uncorrelated")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Divergence: uncorrelated-names-differs
    #[test]
    fn uncorrelated_message_names_the_fields_that_differ() {
        assert_eq!(
            uncorrelated_message("review_f.json", "changed-after-review", &["base"]),
            "review_f.json has no current independent evidence (changed-after-review; differs: base); the review is uncorrelated"
        );
        assert_eq!(
            uncorrelated_message(
                "review_f.json",
                "changed-after-review",
                &["fingerprint", "base"]
            ),
            "review_f.json has no current independent evidence (changed-after-review; differs: fingerprint, base); the review is uncorrelated"
        );
        assert_eq!(
            uncorrelated_message("review_f.json", "missing", &[]),
            "review_f.json has no current independent evidence (missing); the review is uncorrelated"
        );
    }

    #[allow(clippy::expect_used, reason = "test fixture")]
    /// A gate file as `run_review_gate` writes it, with `extra` appended (spec 0075).
    fn gate_file(extra: &str) -> JsValue {
        let h = "a".repeat(64);
        let text = format!(
            r#"{{"v":1,"feature":"f","nonce":"01234567-89ab-cdef-0123-456789abcdef","cwd":"/r","target":"main","fingerprint":"{h}","base":null,"gate":"{h}","inputs":"{h}","startedAt":"2026-11-01T00:00:00.000Z","finishedAt":"2026-11-01T00:00:01.000Z","executorPid":1,"exitCode":0,"log":".navori/state/gate/full-1.log","logHash":"{h}"{extra}}}"#
        );
        crate::js_json::parse(&text).expect("json")
    }

    #[test]
    fn a_cached_gate_file_needs_both_marks_and_only_true() {
        assert!(gate_run(&gate_file("")).is_some());
        let ok = r#","cached":true,"cachedAt":"2026-10-31T00:00:00.000Z""#;
        assert!(gate_run(&gate_file(ok)).is_some());
        assert!(gate_run(&gate_file(r#","cached":true"#)).is_none());
        assert!(gate_run(&gate_file(r#","cachedAt":"2026-10-31T00:00:00.000Z""#)).is_none());
        let off = r#","cached":false,"cachedAt":"2026-10-31T00:00:00.000Z""#;
        assert!(gate_run(&gate_file(off)).is_none());
    }

    #[test]
    fn iso_and_uuid_follow_the_ts_patterns() {
        assert!(iso_utc("2026-11-01T00:00:00Z"));
        assert!(iso_utc("2026-11-01T00:00:00.123Z"));
        assert!(!iso_utc("2026-11-01T00:00:00.Z"));
        assert!(!iso_utc("2026-11-01 00:00:00Z"));
        assert!(uuid("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(!uuid("01234567-89ab-cdef-0123-456789abcdeF"));
    }

    #[test]
    fn iso_utc_ms_reads_like_date_parse() {
        // Values printed by Node's `Date.parse`.
        assert_eq!(iso_utc_ms("2026-02-30T00:00:00Z"), Some(1_772_409_600_000));
        assert_eq!(
            iso_utc_ms("2026-02-31T00:00:00.000Z"),
            Some(1_772_496_000_000)
        );
        assert_eq!(
            iso_utc_ms("2026-11-01T00:00:00.1Z"),
            Some(1_793_491_200_100)
        );
        assert_eq!(
            iso_utc_ms("2026-11-01T00:00:00.1234Z"),
            Some(1_793_491_200_123)
        );
        assert_eq!(iso_utc_ms("2026-13-01T00:00:00Z"), None);
        assert_eq!(iso_utc_ms("2026-11-01"), None);
    }

    #[test]
    fn canonical_sorts_keys_by_code_unit() -> Result<(), &'static str> {
        let value =
            crate::js_json::parse(r#"{"b":1,"a":[true,null,"x"],"B":{"z":-0}}"#).ok_or("json")?;
        assert_eq!(
            canonical(&value).as_deref(),
            Some(r#"{"B":{"z":0},"a":[true,null,"x"],"b":1}"#)
        );
        Ok(())
    }
}
