//! `beginReview` and `sealReview` (`lib/handoff/review-evidence.ts`, spec 0042 D5, spec 0070 T3):
//! the producer side of a review's evidence, and the text `receipt review begin|seal|preflight`
//! prints. The verification side lives in [`super::review_evidence`].
//!
//! `Err(Unmodeled)` is only ever answered before the first write: the caller hands the invocation
//! to the TS. Every refusal after that point is the TS's own message.

use std::path::Path;

use super::Unmodeled;
use super::native_actor::native_actor;
use super::ownership::{NativeActor, OwnershipQuery, current_ownership, independent_actor};
use super::review::{iso_now, parse_sidecar};
use super::review_edit_binding::{
    Created, Host, Preflight, create_review_edit_binding, edit_index_name,
};
use super::review_evidence::{
    Current, EvidenceOptions, Stamp, codex_thread, current_identity_full, neutral_advance_of,
    publish_name, read_stamp, review_gate_digest, same_identity, seal_digest, uuid,
};
use crate::atomic::random_uuid;
use crate::content_identity::{CONTENT_ALG, PublishEntry, publish_set};
use crate::js_json::{JsObject, JsValue};
use crate::state_files::{
    Refusal, StateRoot, artifact_path, plan_state_write, resolve_state_root, write_state_file,
};

const WHY_PATH: &str =
    "the feature slug or state directory is not a safe path inside this checkout";
const FIX_PATH: &str = "use a lowercase feature slug and a --dir inside the checkout";
/// `PROGRESS_DIRS`: where a stamp does not change the identity it records.
const PROGRESS_DIRS: [&str; 4] = [
    ".claude/progress/",
    ".codex/progress/",
    ".navori/state/",
    "progress/",
];

/// `EvidenceOptions` as `begin` and `seal` receive them (the options of `resolveReceiptOptions`).
#[derive(Clone, Copy)]
pub struct Request<'a> {
    /// Process, environment and runner.
    pub host: Host<'a>,
    /// The resolved checkout root.
    pub cwd: &'a str,
    /// The feature slug.
    pub feature: &'a str,
    /// The resolved state directory, relative to `cwd`.
    pub dir: &'a str,
    /// `--target ?? prTarget ?? branchBase`.
    pub target: &'a str,
    /// `qualityGate.full`, `""` when none.
    pub gate: &'a str,
}

/// `BeginResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Begin {
    /// `status: "begun"`.
    Begun {
        /// The nonce `seal` takes.
        nonce: String,
        /// Staged blobs differ from the working tree.
        index_diverges: bool,
        /// `supported` or `unavailable`, only for a native reviewer.
        edit_binding: Option<&'static str>,
    },
    /// `status: "error"` with the `ERROR/WHY/FIX` text.
    Error(String),
}

/// `SealResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seal {
    /// `validated`, with the nonce.
    Validated(String),
    /// `changed-during-review`, with the nonce.
    Changed(String),
    /// `status: "error"` with the `ERROR/WHY/FIX` text.
    Error(String),
}

/// What a command prints and its exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// stdout, newline included.
    pub stdout: String,
    /// Exit code.
    pub code: u8,
}

fn fail(error: &str, why: &str, fix: &str) -> String {
    format!("ERROR: {error}\nWHY: {why}\nFIX: {fix}")
}

/// The TS's `catch`: a thrown message with the path-safety hint.
fn caught(message: &str) -> String {
    fail(message, WHY_PATH, FIX_PATH)
}

fn no_identity(why: &str, fix: &str) -> String {
    fail("the content identity could not be computed", why, fix)
}

fn number(n: f64) -> JsValue {
    JsValue::Number(n)
}

fn text(value: &str) -> JsValue {
    JsValue::string(value)
}

fn optional_text(value: Option<&str>) -> JsValue {
    value.map_or(JsValue::Null, text)
}

/// `isUnderProgressDir(path)`.
fn under_progress_dir(path: &str) -> bool {
    PROGRESS_DIRS.iter().any(|prefix| path.starts_with(prefix))
}

/// A `NativeActor` as zod returns it: the schema's keys in order.
fn actor_value(actor: &NativeActor) -> JsValue {
    let mut o = JsObject::new();
    o.insert("host", text(&actor.host));
    o.insert("thread", text(&actor.thread));
    o.insert("root", text(&actor.root));
    o.insert("parent", text(&actor.parent));
    o.insert("role", text(&actor.role));
    o.insert("version", text(&actor.version));
    o.insert("sourceCwd", text(&actor.source_cwd));
    o.insert("sourceHash", text(&actor.source_hash));
    JsValue::Object(o)
}

/// `JSON.stringify(value)` plus the newline the state files end with.
fn line(value: JsObject) -> Result<String, Unmodeled> {
    let text = JsValue::Object(value).stringify(None).ok_or(Unmodeled)?;
    Ok(format!("{text}\n"))
}

/// `resolveStateRoot(options)` with the explicit `dir` the options carry.
fn resolve(req: &Request<'_>) -> Result<Result<StateRoot, String>, Unmodeled> {
    match resolve_state_root(req.cwd, req.host.process_cwd, req.feature, Some(req.dir)) {
        Ok(root) => Ok(Ok(root)),
        Err(Refusal::Message(message)) => Ok(Err(message)),
        Err(Refusal::Unmodeled) => Err(Unmodeled),
    }
}

/// `stateArtifactPath(root, name)`: `Err(message)` is what the TS throws.
fn artifact(root: &StateRoot, name: &str) -> Result<Result<String, String>, Unmodeled> {
    match artifact_path(root, name) {
        Ok(path) => Ok(Ok(path)),
        Err(Refusal::Message(message)) => Ok(Err(message)),
        Err(Refusal::Unmodeled) => Err(Unmodeled),
    }
}

fn options<'a>(req: &Request<'a>) -> EvidenceOptions<'a> {
    EvidenceOptions {
        target: req.target,
        gate: req.gate,
        current_content: None,
        timeout: None,
    }
}

/// A write planned before the first one happens, so nothing is half done when the TS must run.
struct Planned {
    write: crate::state_files::StateWrite,
    content: String,
}

/// `Ok(Err(message))` is the TS's thrown message for the first write that would fail.
fn plan_all(
    root: &StateRoot,
    files: Vec<(String, String)>,
) -> Result<Result<Vec<Planned>, String>, Unmodeled> {
    let mut planned = Vec::new();
    for (name, content) in files {
        match plan_state_write(root, &name, std::process::id()) {
            Err(_) => return Err(Unmodeled),
            Ok(Err(message)) => return Ok(Err(message)),
            Ok(Ok(write)) => planned.push(Planned { write, content }),
        }
    }
    Ok(Ok(planned))
}

/// Runs the planned writes in order; `Err(message)` is Node's text for the failed call.
fn apply(root: &StateRoot, planned: &[Planned]) -> Result<(), String> {
    let mut fs = crate::state_files::state_fs(root)?;
    for item in planned {
        write_state_file(&mut fs, &item.write, &item.content)?;
    }
    Ok(())
}

/// `beginReview(options)`: stamps the identity of the content before the reviewer reads the diff.
///
/// # Errors
/// [`Unmodeled`] where the TS's answer depends on something this port does not reproduce; nothing
/// was written.
pub fn begin_review(req: &Request<'_>) -> Result<Begin, Unmodeled> {
    let root = match resolve(req)? {
        Ok(root) => root,
        Err(message) => return Ok(Begin::Error(caught(&message))),
    };
    if !under_progress_dir(&format!("{}/", root.dir)) {
        return Ok(Begin::Error(fail(
            &format!("unsupported-state-dir: {}", root.dir),
            "a stamp outside the excluded state directories would change the identity it records",
            "omit --dir or point it under .navori/state/",
        )));
    }
    let started_at = iso_now();
    let Some(current) = current_identity_full(&root, &options(req), req.host.env) else {
        return Ok(Begin::Error(no_identity(
            "git failed, the tree is merging, or it exceeds the size/time budget",
            "continue the review without evidence; it will stay uncorrelated",
        )));
    };
    let nonce = random_uuid().map_err(|_| Unmodeled)?;
    let codex = codex_thread(req.host.env);
    let reviewer = if codex {
        native_actor(Path::new(&root.cwd), req.host.env, req.host.runner)?
    } else {
        None
    };
    // Only a native reviewer's stamp carries the ownership; any other answer is not used.
    let ownership = match &reviewer {
        Some(_) => current_ownership(&OwnershipQuery {
            cwd: &root.cwd,
            feature: req.feature,
            target: req.target,
            fingerprint: &current.identity.fingerprint,
            head: &current.head,
            base: current.identity.base.as_deref(),
            dir: Some(&root.dir),
        })?,
        None => None,
    };
    if codex {
        let independent = match (&reviewer, &ownership) {
            (Some(reviewer), Some(ownership)) => independent_actor(reviewer, &ownership.actors),
            _ => false,
        };
        if !independent {
            return Ok(Begin::Error(fail(
                "independent native review unavailable",
                "the current designated producers and reviewer must have distinct verified native contexts",
                "have each producer attest the current delivery, then begin from the native reviewer context",
            )));
        }
    }
    let binding = match &reviewer {
        Some(actor) => match create_review_edit_binding(&req.host, &root, actor, req.target)? {
            Created::Thrown(message) => return Ok(Begin::Error(caught(&message))),
            Created::Skipped => None,
            Created::Binding(binding) => Some(binding),
        },
        None => None,
    };
    // #2025: the publish set lets a later seal tell a neutral advance of the base from a change.
    let publish = current
        .identity
        .base
        .as_deref()
        .and_then(|base| publish_set(Path::new(&root.cwd), req.host.env, base));
    let stamp = stamp_value(
        req,
        &nonce,
        &started_at,
        &current,
        reviewer.as_ref().zip(ownership.as_ref()),
        binding.as_ref().map(|b| b.to_js()),
    );
    let mut files = vec![(
        format!("review_{}.{nonce}.begin.json", req.feature),
        line(stamp)?,
    )];
    if let Some(publish) = &publish {
        files.push((
            publish_name(req.feature, &nonce),
            line(publish_value(&nonce, publish))?,
        ));
    }
    if let (Some(actor), Some(_)) = (&reviewer, &binding) {
        let mut index = JsObject::new();
        index.insert("v", number(1.0));
        index.insert("feature", text(req.feature));
        index.insert("thread", text(&actor.thread));
        index.insert("nonce", text(&nonce));
        files.push((edit_index_name(req.feature, &actor.thread), line(index)?));
    }
    // TODO(hygiene): stamps accumulate one per begin; prune when a state dir passes ~100 stamps.
    let planned = match plan_all(&root, files)? {
        Ok(planned) => planned,
        Err(message) => return Ok(Begin::Error(caught(&message))),
    };
    if let Err(message) = apply(&root, &planned) {
        return Ok(Begin::Error(caught(&message)));
    }
    Ok(Begin::Begun {
        nonce,
        index_diverges: current.index_diverges,
        edit_binding: reviewer.map(|_| {
            if binding.is_some() {
                "supported"
            } else {
                "unavailable"
            }
        }),
    })
}

/// The publish set file of a review: `{ v, nonce, publish: [{ path, blob }] }`.
fn publish_value(nonce: &str, publish: &[PublishEntry]) -> JsObject {
    let entries = publish
        .iter()
        .map(|(path, blob)| {
            let mut e = JsObject::new();
            e.insert("path", text(path));
            e.insert("blob", text(blob));
            JsValue::Object(e)
        })
        .collect();
    let mut o = JsObject::new();
    o.insert("v", number(1.0));
    o.insert("nonce", text(nonce));
    o.insert("publish", JsValue::Array(entries));
    o
}

/// The `ReviewStamp` object, keys in the order `beginReview` writes them.
fn stamp_value(
    req: &Request<'_>,
    nonce: &str,
    started_at: &str,
    current: &Current,
    owner: Option<(&NativeActor, &super::ownership::Ownership)>,
    binding: Option<JsValue>,
) -> JsObject {
    let id = &current.identity;
    let mut o = JsObject::new();
    o.insert("v", number(1.0));
    o.insert("alg", text(CONTENT_ALG));
    o.insert("nonce", text(nonce));
    o.insert("feature", text(req.feature));
    o.insert("target", text(req.target));
    o.insert("fingerprint", text(&id.fingerprint));
    o.insert("base", optional_text(id.base.as_deref()));
    o.insert("head", text(&current.head));
    if let Some(gate) = &id.gate {
        o.insert("gate", text(gate));
    }
    o.insert("inputs", text(&id.inputs));
    o.insert("startedAt", text(started_at));
    if let Some((actor, ownership)) = owner {
        o.insert("reviewer", actor_value(actor));
        o.insert("ownership", text(&ownership.handoff));
    }
    if let Some(binding) = binding {
        o.insert("editBinding", binding);
    }
    o
}

/// `mtimeMs` of `path`, as Node computes it.
fn mtime_ms(path: &str) -> Result<f64, Unmodeled> {
    let modified = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .map_err(|_| Unmodeled)?;
    let since = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Unmodeled)?;
    Ok(since.as_secs_f64().floor() * 1000.0 + f64::from(since.subsec_nanos()) / 1_000_000.0)
}

/// `existsSync(path) ? readJson(path) : undefined`.
fn read_sidecar(path: &str) -> Result<Option<JsValue>, Unmodeled> {
    match std::fs::metadata(path) {
        Err(_) => Ok(None),
        Ok(meta) if meta.is_dir() => Ok(None),
        Ok(_) => read_sidecar_text(path),
    }
}

/// `readJson`: any read failure or text `JSON.parse` rejects is `undefined`, which the schema then
/// refuses. A text that only Rust's parser cannot read (what JS accepts and serde does not:
/// nesting past its limit, an overflowing number, a lone surrogate escape) stays [`Unmodeled`].
fn read_sidecar_text(path: &str) -> Result<Option<JsValue>, Unmodeled> {
    let Ok(bytes) = std::fs::read(path) else {
        return Ok(None);
    };
    // Node decodes invalid UTF-8 with U+FFFD, as `from_utf8_lossy` does.
    let text = String::from_utf8_lossy(&bytes);
    if let Some(value) = crate::js_json::parse(&text) {
        if super::ownership::has_lone_surrogate(&value) {
            return Err(Unmodeled);
        }
        return Ok(Some(value));
    }
    match serde_json::from_str::<serde_json::Value>(&text) {
        Err(error)
            if matches!(
                error.classify(),
                serde_json::error::Category::Syntax | serde_json::error::Category::Eof
            ) =>
        {
            let why = error.to_string();
            let js_accepts = ["recursion limit", "out of range", "surrogate"]
                .iter()
                .any(|marker| why.contains(marker));
            if js_accepts { Err(Unmodeled) } else { Ok(None) }
        }
        _ => Err(Unmodeled),
    }
}

/// `sealReview(options)`: embeds the evidence in the sidecar. Refuses, writing nothing, a missing
/// stamp, an invalid or foreign sidecar, one that already carries evidence and one older than its
/// stamp; a change since `begin` is sealed as `changed-during-review`.
///
/// # Errors
/// [`Unmodeled`] where the TS's answer depends on something this port does not reproduce; nothing
/// was written.
pub fn seal_review(req: &Request<'_>, nonce: &str) -> Result<Seal, Unmodeled> {
    if !uuid(nonce) {
        return Ok(Seal::Error(fail(
            "--nonce is not a valid nonce",
            "begin prints the nonce to pass",
            "re-run begin",
        )));
    }
    let root = match resolve(req)? {
        Ok(root) => root,
        Err(message) => return Ok(Seal::Error(caught(&message))),
    };
    let Some(stamp) = read_stamp(&root, req.feature, nonce)? else {
        return Ok(Seal::Error(fail(
            &format!("no begin stamp for nonce {nonce}"),
            "the evidence must be produced by this CLI before the review",
            "run `navori receipt review begin <feature>` and pass its nonce",
        )));
    };
    let sidecar_name = format!("review_{}.json", req.feature);
    let sidecar_path = match artifact(&root, &sidecar_name)? {
        Ok(path) => path,
        Err(message) => return Ok(Seal::Error(caught(&message))),
    };
    let raw = read_sidecar(&sidecar_path)?;
    let parsed = raw
        .as_ref()
        .and_then(parse_sidecar)
        .filter(|sidecar| sidecar.feature == req.feature);
    let (Some(sidecar), Some(JsValue::Object(document))) = (parsed, raw) else {
        return Ok(Seal::Error(fail(
            &format!("{sidecar_name} is missing, invalid or for another feature"),
            "only a valid sidecar of this feature can be sealed",
            "write the sidecar, then seal",
        )));
    };
    if sidecar.evidence.is_some() {
        return Ok(Seal::Error(fail(
            "the sidecar already carries evidence",
            "sealing a sealed sidecar could relabel an earlier verdict as this round's",
            "rewrite the sidecar for this round (without evidence) and seal again",
        )));
    }
    let stamp_name = format!("review_{}.{nonce}.begin.json", req.feature);
    let stamp_path = match artifact(&root, &stamp_name)? {
        Ok(path) => path,
        Err(message) => return Ok(Seal::Error(caught(&message))),
    };
    // Strict `<`: an mtime tie is accepted on purpose, so coarse-mtime filesystems do not flake.
    if mtime_ms(&sidecar_path)? < mtime_ms(&stamp_path)? {
        return Ok(Seal::Error(fail(
            "the sidecar is older than the begin stamp",
            "it was not written in this round",
            "rewrite review_<feature>.json after begin, then seal",
        )));
    }
    let Some(current) = current_identity_full(&root, &options(req), req.host.env) else {
        return Ok(Seal::Error(no_identity(
            "git failed or the tree exceeds the size/time budget",
            "continue without evidence; the review stays uncorrelated",
        )));
    };
    if !owner_unchanged(req, &root, &stamp, &current)? {
        return Ok(Seal::Error(fail(
            "review ownership changed or unavailable",
            "seal belongs to the native reviewer and the current delivery",
            "begin a fresh independent review",
        )));
    }
    let approved = matches!(&sidecar.verdict, JsValue::String(v) if v.is("APPROVED"));
    let gate_run = if approved {
        let name = format!("review_{}.{}.gate.json", req.feature, stamp.nonce);
        match artifact(&root, &name)? {
            Err(message) => return Ok(Seal::Error(caught(&message))),
            // A reservation a failed gate left, or a run that does not verify: its message is
            // the TS's (zod, ENOENT, ...), so the TS answers.
            Ok(path) if Path::new(&path).exists() => Some(
                review_gate_digest(&root, &stamp, Some(req.target), req.host.env)?
                    .ok_or(Unmodeled)?,
            ),
            Ok(_) => None,
        }
    } else {
        None
    };
    let exact = same_identity(&stamp.shape.identity, &current.identity);
    let advanced = !exact && neutral_advance_of(&root.cwd, req.host.env, &stamp, &current.identity);
    let same = exact || advanced;
    let body = evidence_body(&stamp, &current, same, advanced, gate_run);
    let mut evidence = body.clone();
    evidence.insert(
        "seal",
        text(&seal_digest(&sidecar, &body).ok_or(Unmodeled)?),
    );
    let mut document = document;
    document.insert("evidence", JsValue::Object(evidence));
    let content = JsValue::Object(document)
        .stringify(Some(2))
        .ok_or(Unmodeled)?;
    let planned = match plan_all(&root, vec![(sidecar_name, format!("{content}\n"))])? {
        Ok(planned) => planned,
        Err(message) => return Ok(Seal::Error(caught(&message))),
    };
    if let Err(message) = apply(&root, &planned) {
        return Ok(Seal::Error(caught(&message)));
    }
    Ok(if same {
        Seal::Validated(stamp.nonce)
    } else {
        Seal::Changed(stamp.nonce)
    })
}

/// The stamp's reviewer still owns this delivery (trivially true for a stamp without one).
fn owner_unchanged(
    req: &Request<'_>,
    root: &StateRoot,
    stamp: &Stamp,
    current: &Current,
) -> Result<bool, Unmodeled> {
    let Some(JsValue::Object(then)) = &stamp.shape.reviewer else {
        return Ok(true);
    };
    let Some(then) = super::ownership::parse_actor(&JsValue::Object(then.clone())) else {
        return Ok(false);
    };
    let Some(reviewer) = native_actor(Path::new(&root.cwd), req.host.env, req.host.runner)? else {
        return Ok(false);
    };
    let ownership = current_ownership(&OwnershipQuery {
        cwd: &root.cwd,
        feature: req.feature,
        target: req.target,
        fingerprint: &current.identity.fingerprint,
        head: &current.head,
        base: current.identity.base.as_deref(),
        dir: Some(&root.dir),
    })?;
    Ok(ownership.is_some_and(|ownership| {
        reviewer.thread == then.thread
            && Some(&ownership.handoff) == stamp.shape.ownership.as_ref()
            && independent_actor(&reviewer, &ownership.actors)
    }))
}

/// `Omit<ReviewEvidence, "seal">`, keys in the order `sealReview` builds them.
fn evidence_body(
    stamp: &Stamp,
    current: &Current,
    same: bool,
    advanced: bool,
    gate_run: Option<String>,
) -> JsObject {
    let id = &stamp.shape.identity;
    let mut o = JsObject::new();
    o.insert("v", number(1.0));
    o.insert("alg", text(CONTENT_ALG));
    o.insert(
        "state",
        text(if same {
            "validated"
        } else {
            "changed-during-review"
        }),
    );
    o.insert("nonce", text(&stamp.nonce));
    if let Some(gate_run) = &gate_run {
        o.insert("gateRun", text(gate_run));
    }
    o.insert("fingerprint", text(&id.fingerprint));
    if current.identity.fingerprint != id.fingerprint {
        o.insert("sealedFingerprint", text(&current.identity.fingerprint));
    }
    if advanced {
        // #2025: sealed against the base the content was found on; the stamp's is `baseAdvancedFrom`.
        o.insert("base", optional_text(current.identity.base.as_deref()));
        o.insert("baseAdvancedFrom", optional_text(id.base.as_deref()));
    } else {
        o.insert("base", optional_text(id.base.as_deref()));
    }
    o.insert("head", text(&stamp.shape.head));
    if let Some(gate) = &id.gate {
        o.insert("gate", text(gate));
    }
    o.insert("inputs", text(&id.inputs));
    o.insert("startedAt", text(&stamp.shape.started_at));
    if let Some(JsValue::Object(reviewer)) = &stamp.shape.reviewer {
        let actor = super::ownership::parse_actor(&JsValue::Object(reviewer.clone()));
        o.insert(
            "reviewer",
            actor
                .as_ref()
                .map_or_else(|| JsValue::Object(reviewer.clone()), actor_value),
        );
        if let Some(ownership) = &stamp.shape.ownership {
            o.insert("ownership", text(ownership));
        }
    }
    o.insert("sealedAt", text(&iso_now()));
    o
}

fn json_line(entries: Vec<(&str, JsValue)>) -> String {
    let mut o = JsObject::new();
    for (key, value) in entries {
        o.insert(key, value);
    }
    format!(
        "{}\n",
        JsValue::Object(o).stringify(None).unwrap_or_default()
    )
}

/// What `receipt review begin` prints for `result`.
#[must_use]
pub fn render_begin(result: &Begin, json: bool) -> Rendered {
    match result {
        Begin::Error(message) => error_output(message, json),
        Begin::Begun {
            nonce,
            index_diverges,
            edit_binding,
        } => {
            let stdout = if json {
                let mut fields = vec![
                    ("status", text("begun")),
                    ("nonce", text(nonce)),
                    ("indexDiverges", JsValue::Bool(*index_diverges)),
                ];
                if let Some(binding) = edit_binding {
                    fields.push(("editBinding", text(binding)));
                }
                json_line(fields)
            } else {
                format!("OK: begin nonce={nonce}\n")
            };
            Rendered { stdout, code: 0 }
        }
    }
}

/// What `receipt review seal` prints for `result`.
#[must_use]
pub fn render_seal(result: &Seal, json: bool) -> Rendered {
    let (status, nonce, code) = match result {
        Seal::Error(message) => return error_output(message, json),
        Seal::Validated(nonce) => ("validated", nonce, 0),
        Seal::Changed(nonce) => ("changed-during-review", nonce, 2),
    };
    let stdout = if json {
        json_line(vec![("status", text(status)), ("nonce", text(nonce))])
    } else if code == 0 {
        "OK: sealed (validated)\n".to_owned()
    } else {
        "CHANGED-DURING-REVIEW: the content changed after begin; restart the review from begin and do not report this verdict as the final diff's\n".to_owned()
    };
    Rendered { stdout, code }
}

fn error_output(message: &str, json: bool) -> Rendered {
    let stdout = if json {
        json_line(vec![("status", text("error")), ("message", text(message))])
    } else {
        format!("{message}\n")
    };
    Rendered { stdout, code: 1 }
}

/// What `receipt review begin|seal` print when `resolveReceiptOptions` itself throws.
#[must_use]
pub fn render_resolve_error(message: &str, json: bool) -> Rendered {
    error_output(&format!("ERROR: {message}"), json)
}

/// What `receipt review preflight` prints for `result`.
#[must_use]
pub fn render_preflight(result: &Preflight, json: bool) -> Rendered {
    let status = if result.ok { "ok" } else { "error" };
    let stdout = if json {
        json_line(vec![
            ("status", text(status)),
            ("reason", text(&result.reason)),
        ])
    } else {
        format!("{status}: {}\n", result.reason)
    };
    Rendered {
        stdout,
        code: u8::from(!result.ok),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic, reason = "test fixture")]

    use super::*;

    #[test]
    fn begin_and_seal_print_the_ts_lines() {
        let begun = Begin::Begun {
            nonce: "n".into(),
            index_diverges: false,
            edit_binding: Some("supported"),
        };
        assert_eq!(render_begin(&begun, false).stdout, "OK: begin nonce=n\n");
        assert_eq!(
            render_begin(&begun, true).stdout,
            "{\"status\":\"begun\",\"nonce\":\"n\",\"indexDiverges\":false,\"editBinding\":\"supported\"}\n"
        );
        let changed = render_seal(&Seal::Changed("n".into()), false);
        assert_eq!(changed.code, 2);
        assert!(changed.stdout.starts_with("CHANGED-DURING-REVIEW: "));
        assert_eq!(
            render_seal(&Seal::Validated("n".into()), true).stdout,
            "{\"status\":\"validated\",\"nonce\":\"n\"}\n"
        );
        let error = render_resolve_error("boom", true);
        assert_eq!(
            (error.stdout.as_str(), error.code),
            ("{\"status\":\"error\",\"message\":\"ERROR: boom\"}\n", 1)
        );
    }

    #[test]
    fn the_progress_dirs_are_the_ts_prefixes() {
        assert!(under_progress_dir(".navori/state/handoffs/"));
        assert!(under_progress_dir("progress/"));
        assert!(!under_progress_dir("./"));
        assert!(!under_progress_dir("docs/"));
    }

    use super::test_repo::{DIR, Repo};
    use crate::handoff::review_evidence::{gate_run_follows_stamp, review_evidence_warning};
    use crate::process::RealRunner;

    fn request<'a>(repo: &'a Repo) -> Request<'a> {
        Request {
            host: Host {
                process_cwd: &repo.cwd,
                env: &repo.env,
                runner: &RealRunner,
            },
            cwd: &repo.cwd,
            feature: "f",
            dir: DIR,
            target: "main",
            gate: "true",
        }
    }

    fn begin(repo: &Repo) -> String {
        match begin_review(&request(repo)).expect("modeled") {
            Begin::Begun { nonce, .. } => nonce,
            Begin::Error(message) => panic!("begin failed: {message}"),
        }
    }

    fn sidecar_path(repo: &Repo) -> String {
        format!("{}/{DIR}/review_f.json", repo.cwd)
    }

    fn seal(repo: &Repo, nonce: &str) -> Seal {
        std::fs::write(
            sidecar_path(repo),
            r#"{"feature":"f","verdict":"APPROVED","findings":[]}"#,
        )
        .expect("sidecar");
        seal_review(&request(repo), nonce).expect("modeled")
    }

    /// `review_evidence_warning` for the feature: `None` when the review is current.
    fn warning(repo: &Repo) -> Option<String> {
        let root = resolve_state_root(&repo.cwd, &repo.cwd, "f", Some(DIR)).expect("root");
        let options = EvidenceOptions {
            target: "main",
            gate: "true",
            current_content: None,
            timeout: None,
        };
        review_evidence_warning(&root, "f", Some(&options), &repo.env).expect("modeled")
    }

    // Divergence: base-advance-neutral
    #[test]
    fn review_seal_accepts_a_base_advance_that_touches_nothing_of_the_pr() {
        let repo = Repo::new("neutral");
        let before = repo.git(&["rev-parse", "origin/main"]);
        let nonce = begin(&repo);
        repo.advance_dev("c.txt", "dev\n");
        let after = repo.git(&["rev-parse", "origin/main"]);
        assert_eq!(seal(&repo, &nonce), Seal::Validated(nonce.clone()));
        let sealed = std::fs::read_to_string(sidecar_path(&repo)).expect("sidecar");
        assert!(
            sealed.contains(&format!("\"baseAdvancedFrom\": \"{before}\"")),
            "{sealed}"
        );
        assert!(
            sealed.contains(&format!("\"base\": \"{after}\"")),
            "{sealed}"
        );
        assert_eq!(
            warning(&repo),
            None,
            "the receipt check reads it as current"
        );
    }

    #[test]
    fn review_seal_without_an_advance_is_exact_as_before() {
        let repo = Repo::new("exact");
        let nonce = begin(&repo);
        assert_eq!(seal(&repo, &nonce), Seal::Validated(nonce));
        let sealed = std::fs::read_to_string(sidecar_path(&repo)).expect("sidecar");
        assert!(!sealed.contains("baseAdvancedFrom"), "{sealed}");
        assert_eq!(warning(&repo), None);
    }

    #[test]
    fn review_seal_refuses_an_advance_that_touches_a_file_of_the_pr() {
        let repo = Repo::new("overlap");
        let nonce = begin(&repo);
        repo.advance_dev("a.txt", "dev edit\n");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
        assert!(warning(&repo).is_some_and(|w| w.contains("changed-during-review")));
    }

    #[test]
    fn review_seal_refuses_an_advance_that_changes_a_lockfile() {
        let repo = Repo::new("lockfile");
        let nonce = begin(&repo);
        repo.advance_dev("bun.lock", "lock2\n");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }

    #[test]
    fn review_seal_refuses_a_base_that_was_rewritten() {
        let repo = Repo::new("rewritten");
        let nonce = begin(&repo);
        repo.rewrite_dev();
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }

    #[test]
    fn review_seal_refuses_a_pr_file_changed_after_begin() {
        let repo = Repo::new("edited");
        let nonce = begin(&repo);
        repo.advance_dev("c.txt", "dev\n");
        std::fs::write(format!("{}/a.txt", repo.cwd), "edited after begin\n").expect("edit");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }

    #[test]
    fn review_seal_refuses_a_file_that_joined_the_pr_after_begin() {
        let repo = Repo::new("joined");
        let nonce = begin(&repo);
        repo.advance_dev("c.txt", "dev\n");
        std::fs::write(format!("{}/new.txt", repo.cwd), "new\n").expect("new file");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }

    #[test]
    fn review_seal_refuses_a_rewritten_publish_set_after_the_pr_changed() {
        let repo = Repo::new("rewritten-publish");
        let nonce = begin(&repo);
        repo.advance_dev("c.txt", "dev\n");
        std::fs::write(format!("{}/a.txt", repo.cwd), "edited after begin\n").expect("edit");
        // The publish file is rewritten to describe the edited PR: it no longer proves anything.
        let now = crate::content_identity::publish_set(
            std::path::Path::new(&repo.cwd),
            &repo.env,
            "origin/main",
        )
        .expect("publish set");
        let file = format!("{}/{DIR}/review_f.{nonce}.publish.json", repo.cwd);
        std::fs::write(
            &file,
            super::line(super::publish_value(&nonce, &now)).expect("line"),
        )
        .expect("rewrite");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }

    #[test]
    fn review_gate_run_of_another_fingerprint_does_not_follow_the_stamp() {
        let repo = Repo::new("gate-fingerprint");
        let nonce = begin(&repo);
        repo.advance_dev("c.txt", "dev\n");
        let root = resolve_state_root(&repo.cwd, &repo.cwd, "f", Some(DIR)).expect("root");
        let stamp = read_stamp(&root, "f", &nonce)
            .expect("modeled")
            .expect("stamp");
        let mut run = stamp.shape.identity.clone();
        run.base = Some(repo.git(&["rev-parse", "origin/main"]));
        assert!(gate_run_follows_stamp(&repo.cwd, &repo.env, &stamp, &run));
        run.fingerprint = "0".repeat(64);
        assert!(!gate_run_follows_stamp(&repo.cwd, &repo.env, &stamp, &run));
    }

    #[test]
    fn review_seal_compares_an_old_stamp_without_a_publish_set_exactly() {
        let repo = Repo::new("old-stamp");
        let nonce = begin(&repo);
        let publish = format!("{}/{DIR}/review_f.{nonce}.publish.json", repo.cwd);
        assert!(
            std::fs::metadata(&publish).is_ok(),
            "begin records the publish set"
        );
        std::fs::remove_file(&publish).expect("remove");
        repo.advance_dev("c.txt", "dev\n");
        assert_eq!(seal(&repo, &nonce), Seal::Changed(nonce));
    }
}

/// A throwaway checkout on `feat` that changed `a.txt`, with `origin/main` as a local ref dev can
/// advance (#2025); never the real `HOME`.
#[cfg(test)]
pub(crate) mod test_repo {
    #![allow(clippy::unwrap_used, clippy::expect_used, reason = "test fixture")]

    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::process::Command;

    /// The state directory of the fixture.
    pub(crate) const DIR: &str = ".navori/state/handoffs";

    pub(crate) struct Repo {
        root: PathBuf,
        /// The canonical checkout path.
        pub(crate) cwd: String,
        pub(crate) env: Vec<(OsString, OsString)>,
    }

    impl Repo {
        pub(crate) fn new(label: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "navori-neutral-{label}-{}-{}",
                std::process::id(),
                crate::atomic::random_uuid().expect("uuid")
            ));
            std::fs::create_dir_all(root.join("home")).expect("temp dir");
            std::fs::create_dir_all(root.join("work")).expect("work dir");
            let work =
                crate::platform::paths::canonical_path(&root.join("work")).expect("canonical");
            let path = std::env::var("PATH").unwrap_or_default();
            let env = vec![
                ("PATH".into(), path.into()),
                ("HOME".into(), root.join("home").into()),
                ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ];
            let repo = Self {
                root,
                cwd: work.to_string_lossy().into_owned(),
                env,
            };
            repo.git(&["init", "-q", "-b", "main"]);
            repo.write("a.txt", "a\n");
            repo.write("b.txt", "b\n");
            repo.write("bun.lock", "lock1\n");
            repo.commit("first");
            repo.write("d.txt", "d\n");
            repo.commit("second");
            repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
            // Never contacted: the read-only check does not fetch.
            repo.git(&["remote", "add", "origin", "/nonexistent/origin.git"]);
            repo.git(&["checkout", "-q", "-b", "feat"]);
            repo.write("a.txt", "a changed by the pr\n");
            repo.commit("feat");
            std::fs::create_dir_all(work.join(DIR)).expect("state dir");
            repo
        }

        pub(crate) fn write(&self, path: &str, content: &str) {
            std::fs::write(format!("{}/{path}", self.cwd), content).expect("write");
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A", "--", ".", ":(exclude).navori"]);
            self.git(&["commit", "-q", "-m", message]);
        }

        pub(crate) fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&self.cwd)
                .env_clear()
                .envs(self.env.iter().cloned())
                .output()
                .expect("git");
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout)
                .expect("utf8")
                .trim()
                .to_owned()
        }

        /// Dev commits `path` on `main` and `origin/main` follows; the checkout stays on `feat`.
        pub(crate) fn advance_dev(&self, path: &str, content: &str) {
            self.git(&["checkout", "-q", "main"]);
            self.write(path, content);
            self.commit("dev");
            self.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
            self.git(&["checkout", "-q", "feat"]);
        }

        /// Dev rewrites its last commit: the previous tip is no longer an ancestor.
        pub(crate) fn rewrite_dev(&self) {
            self.git(&["checkout", "-q", "main"]);
            self.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
            self.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
            self.git(&["checkout", "-q", "feat"]);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
