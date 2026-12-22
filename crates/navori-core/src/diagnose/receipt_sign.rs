//! `receipt sign` and `receipt check` with their writes (`commands/receipt.ts` `executeReceipt`,
//! `lib/diagnose/receipt.ts` `signReceipt`, `formatReceipt`; spec 0070 T4).
//!
//! Anything the TS would answer in a way this port does not reproduce returns `None` and the
//! caller hands the invocation to the TS: an error thrown outside the command's own `try`
//! (state root, config), a gate decision the port does not model, a failed `git fetch`
//! (its message is git's stderr) and a non-`ENOENT` errno while hashing. Every writing step is
//! idempotent, so the TS can repeat it: the state directory, `hash-object -w` and the receipt
//! rename. The early `mkdir` of the state directory is done like the TS does it, before any
//! other check, so a delegation after it leaves nothing the TS would not leave.

use crate::fs_write::OpenWrite as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use regex::Regex;

use super::receipt::{
    CI_GATE, CheckOptions, EvidenceIdentity, GateMismatch, Git, Inspected, ReceiptResult,
    SCOPED_GATE, Step, Stop, check_receipt_writing, ensure_state_directory, evidence_identity,
    exists, governing_full_gate, inspect, live_blob, read_receipt, receipt_delta, refusal,
    require_current_review,
};
use crate::config;
use crate::content_identity;
use crate::fs::{Syscall, node_message};
use crate::gate::cache::{self, Context, FullEvidence};
use crate::js_json::JsValue;
use crate::js_re::DOT;
use crate::plan::gate_decision::decide_workplan_gate_from_disk;
use crate::posix::{js_trim, resolve};
use crate::process::{Env, ProcessRunner};
use crate::spec::gate::{GateKind, decide_gate_from_disk};
use crate::state_files::{Refusal, StateRoot, artifact_path, resolve_state_root};
use crate::state_root::checkout_root;

/// `receipt sign` or `receipt check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `receipt sign`.
    Sign,
    /// `receipt check`.
    Check,
}

/// What the command prints and the code it exits with.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rendered {
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
    /// Exit code.
    pub code: u8,
}

/// One `receipt sign|check` invocation, after argv parsing. Option values are non-empty (the
/// caller delegates the shapes citty reads differently).
#[derive(Clone, Copy)]
pub struct Invocation<'a> {
    /// `sign` or `check`.
    pub action: Action,
    /// `--feature`.
    pub feature: &'a str,
    /// `--target`.
    pub target: Option<&'a str>,
    /// `--dir`.
    pub dir: Option<&'a str>,
    /// `--cwd`.
    pub cwd: Option<&'a str>,
    /// `--json`.
    pub json: bool,
    /// `check --include-consumed`.
    pub include_consumed: bool,
    /// `sign --spec`.
    pub spec: Option<&'a str>,
    /// `sign --milestone`.
    pub milestone: Option<&'a str>,
    /// `sign --gate-ran`.
    pub gate_ran: Option<&'a str>,
    /// `sign --phase`.
    pub phase: Option<&'a str>,
    /// The process directory `--cwd` resolves against.
    pub process_cwd: &'a str,
    /// The process environment.
    pub env: &'a Env,
    /// Where git runs.
    pub runner: &'a dyn ProcessRunner,
}

/// The gate a sign declares to have run (`--gate-ran`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRan {
    /// The full gate, or no declaration.
    Full,
    /// A scoped cycle: only valid when the recomputed decision is `scoped`.
    Scoped,
    /// A Markdown-only delta over a current full receipt.
    Docs,
    /// The CI run is the full gate.
    Ci,
}

/// The inputs of `signReceipt` that `CheckOptions` does not carry.
#[derive(Clone, Copy)]
pub struct SignOptions<'a> {
    /// The shared receipt options (`include_consumed` is ignored by `sign`).
    pub check: CheckOptions<'a>,
    /// `gateRan`.
    pub gate_ran: GateRan,
    /// The resolved `qualityGate.docs`.
    pub docs_gate: Option<&'a str>,
    /// `qualityGate.ci` is declared.
    pub ci_declared: bool,
    /// `gateDecision`: whether it is `scoped`, and its `reason`; `None` when no spec flags
    /// were given.
    pub gate_decision: Option<(bool, &'a str)>,
}

const WHY_FLAGS: &str = "the gate kind is recomputed from the spec and milestone (or the workplan), so all the flags of one form are needed";
const FIX_FLAGS: &str = "pass --spec <spec> --milestone M<n> --gate-ran <scoped|full>, or --gate-ran <scoped|full> [--phase <p>], or none of them";
const WHY_DOCS: &str = "the docs re-sign only covers Markdown under specs/ or docs/ on top of a current full-gate receipt";
const FIX_FULL: &str = "run qualityGate.full and sign again with --gate-ran full";

/// `signSpecFlags`: the message of a flag problem, `Ok(None)` when no scope flag was given.
fn flag_problem(inv: &Invocation<'_>) -> Option<String> {
    let given = inv.spec.is_some()
        || inv.milestone.is_some()
        || inv.gate_ran.is_some()
        || inv.phase.is_some();
    if !given {
        return None;
    }
    let paired = inv.spec.is_some() == inv.milestone.is_some();
    if inv.action != Action::Sign {
        return Some(
            "--spec, --milestone, --phase and --gate-ran apply to `receipt sign` only".to_owned(),
        );
    }
    let Some(gate_ran) = inv.gate_ran.filter(|_| paired) else {
        return Some(
            "--gate-ran is required, and --spec and --milestone must be given together".to_owned(),
        );
    };
    if inv.spec.is_some() && inv.phase.is_some() {
        return Some("--phase applies to workplans, not to --spec".to_owned());
    }
    (!["scoped", "full", "docs", "ci"].contains(&gate_ran)).then(|| {
        format!("--gate-ran must be \"scoped\", \"full\", \"docs\" or \"ci\", got \"{gate_ran}\"")
    })
}

/// The facts `resolveReceiptOptions` reads from `navori.config.json`.
pub struct Facts {
    pub target: String,
    pub gate: String,
    docs_gate: Option<String>,
    ci_declared: bool,
    /// `qualityGate.ci`, as validated.
    pub ci: Option<JsValue>,
    pub warnings: Vec<String>,
}

fn member<'a>(value: Option<&'a JsValue>, key: &str) -> Option<&'a JsValue> {
    match value {
        Some(JsValue::Object(object)) => object.get(key),
        _ => None,
    }
}

/// Why `readConfig` throws on `<cwd>/navori.config.json`, for the failures Rust words exactly: a
/// missing file, text `JSON.parse` certainly rejects, or a retired key. `None` for a config that
/// reads, or one whose failure the TS words (engine-specific JSON message, zod issues).
fn config_failure(cwd: &str) -> Option<String> {
    let path = format!("{cwd}/navori.config.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(format!(
                "Cannot read {path}: ENOENT: no such file or directory, open '{path}'"
            ));
        }
        Err(error) => {
            return crate::gate::run::node_read_error(&error, &path)
                .map(|why| format!("Cannot read {path}: {why}"));
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    match config::read(text.as_bytes()) {
        Err(config::Delegate::RetiredKeys) => {
            Some("navori.config.json contains retired keys".to_owned())
        }
        // The issues and the "newer navori" hint are part of the TS stack trace, not of the
        // contract (exit 1, empty stdout).
        Err(config::Delegate::Schema) => Some(format!("Validation failed for {path}")),
        Err(config::Delegate::Json) if crate::plan::gate_decision::json_rejected(&text) => {
            Some(format!("Invalid JSON in {path}"))
        }
        _ => None,
    }
}

/// `resolveReceiptOptions`' config half; `None` when the TS must handle the config (absent,
/// unreadable, invalid, or a value of a type Rust does not model).
#[must_use]
pub fn read_facts(cwd: &str, explicit_target: Option<&str>) -> Option<Facts> {
    let bytes = fs::read(format!("{cwd}/navori.config.json")).ok()?;
    // Node decodes invalid UTF-8 with U+FFFD, as `from_utf8_lossy` does.
    let config = config::read(String::from_utf8_lossy(&bytes).as_bytes()).ok()?;
    let data = Some(&config.data);
    let target = match explicit_target {
        Some(target) => target.to_owned(),
        None => match (member(data, "prTarget"), member(data, "branchBase")) {
            (Some(JsValue::String(t)), _) | (None, Some(JsValue::String(t))) => t.to_rust()?,
            _ => return None,
        },
    };
    let quality = member(data, "qualityGate");
    let optional = |key: &str| match member(quality, key) {
        None | Some(JsValue::Undefined) => Some(None),
        Some(JsValue::String(t)) => Some(Some(t.to_rust()?)),
        Some(_) => None,
    };
    Some(Facts {
        target,
        gate: optional("full")?.unwrap_or_default(),
        docs_gate: optional("docs")?,
        // `qualityGate.ci` is an object; `!== undefined` is all `--gate-ran ci` asks.
        ci_declared: !matches!(member(quality, "ci"), None | Some(JsValue::Undefined)),
        ci: member(quality, "ci")
            .filter(|ci| !matches!(ci, JsValue::Undefined))
            .cloned(),
        warnings: config.warnings,
    })
}

/// `formatReceipt`.
#[must_use]
pub fn format_receipt(result: &ReceiptResult) -> String {
    if result.status == "error" {
        return format!(
            "ERROR: {}",
            result.error.as_deref().unwrap_or("receipt failed")
        );
    }
    let mut findings: Vec<String> = result
        .uncovered
        .iter()
        .map(|path| format!("UNCOVERED: {path}"))
        .collect();
    for drift in &result.drift {
        let hint = drift
            .blob
            .as_deref()
            .filter(|blob| !blob.is_empty())
            .map_or_else(String::new, |blob| {
                format!("\ngit diff {blob} {}", drift.path)
            });
        findings.push(format!("DRIFT: {} ({}){hint}", drift.path, drift.kind));
    }
    if !result.fresh {
        findings.push(format!("STALE: {}", result.stale.join(", ")));
    }
    if findings.is_empty() {
        "OK".to_owned()
    } else {
        findings.join("\n")
    }
}

/// Case-sensitive: only Markdown under `specs/` or `docs/` (spec 0054 R21, D6).
fn docs_resign_path() -> Step<Regex> {
    Regex::new(&format!(r"^(specs|docs)/{DOT}*\.md$")).map_err(|_| Stop::Unmodeled)
}

fn refuse_docs(why: &str) -> Stop {
    Stop::Message(format!(
        "--gate-ran docs refused: {why}\nWHY:   {WHY_DOCS}\nFIX:   {FIX_FULL}"
    ))
}

/// `docsResignHeader`: the `gate=`/`inputs=` of a current `full` receipt, kept only when every
/// change since it is Markdown under `specs/` or `docs/`.
fn docs_resign_header(
    root: &StateRoot,
    options: &SignOptions<'_>,
    git: &Git<'_>,
    state: &Inspected,
    identity: &EvidenceIdentity,
) -> Step<(String, String)> {
    let check = &options.check;
    if options
        .docs_gate
        .is_none_or(|gate| js_trim(gate).is_empty())
    {
        return Err(refuse_docs(
            "qualityGate.docs is not declared in navori.config.json",
        ));
    }
    let path = artifact_path(root, "receipt.txt").map_err(refusal)?;
    if !exists(&path) {
        return Err(refuse_docs("there is no receipt to extend"));
    }
    let (header, records) = read_receipt(&path)?;
    if header.feature != check.feature {
        return Err(refuse_docs("the receipt belongs to another feature"));
    }
    let (Some(gate), Some(inputs), true) = (&header.gate, &header.inputs, header.version == 2.0)
    else {
        return Err(refuse_docs("the receipt predates v2"));
    };
    if gate == "scoped" || gate == CI_GATE || *gate != identity.gate {
        return Err(refuse_docs(
            "the receipt was not signed after the current full gate",
        ));
    }
    if *inputs != identity.inputs {
        return Err(refuse_docs("the lockfiles changed since the receipt"));
    }
    if header.base.as_deref() != Some(state.target_sha.as_str()) {
        return Err(refuse_docs("the base moved since the receipt"));
    }
    let (uncovered, drift) = receipt_delta(git, &root.cwd, true, &state.paths, &records)?;
    let markdown = docs_resign_path()?;
    let mut seen: Vec<&str> = Vec::new();
    for changed in uncovered.iter().chain(drift.iter().map(|d| &d.path)) {
        if seen.contains(&changed.as_str()) {
            continue;
        }
        seen.push(changed);
        if !markdown.is_match(changed) || changed.split('/').any(|part| part == "..") {
            return Err(refuse_docs(&format!(
                "{changed} is not Markdown under specs/ or docs/"
            )));
        }
        let absolute = resolve(&root.cwd, changed);
        if !exists(&absolute) {
            continue; // a deleted Markdown file
        }
        let meta = fs::symlink_metadata(&absolute).map_err(|_| Stop::Unmodeled)?;
        if !meta.is_file() {
            return Err(refuse_docs(&format!("{changed} is not a regular file")));
        }
    }
    Ok((gate.clone(), inputs.clone()))
}

/// One line of the receipt body: `<blob>  <path>`, or `deleted  <path>` only on `ENOENT`.
fn body_line(git: &Git<'_>, cwd: &str, path: &str) -> Step<String> {
    match fs::symlink_metadata(resolve(cwd, path)) {
        Ok(_) => Ok(format!("{}  {path}\n", live_blob(git, cwd, path, true)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(format!("deleted  {path}\n"))
        }
        Err(_) => Err(Stop::Unmodeled),
    }
}

/// `writeFileSync(temporary, text, { flag: "wx" })` then `renameSync`: the TS's temporary name
/// (no leading dot), default mode, no `fsync`; a failed step leaves the temporary behind.
fn write_receipt(root: &StateRoot, text: &str) -> Step<()> {
    let destination = artifact_path(root, "receipt.txt").map_err(refusal)?;
    let name = format!("receipt.txt.tmp-{}", std::process::id());
    let temporary = artifact_path(root, &name).map_err(refusal)?;
    let (temp_path, dest_path) = (Path::new(&temporary), Path::new(&destination));
    let message = |error: &std::io::Error, syscall, dest| {
        Stop::Message(node_message(error, syscall, temp_path, dest))
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open_write(temp_path)
        .map_err(|e| message(&e, Syscall::Open, None))?;
    file.write_all(text.as_bytes())
        .map_err(|e| message(&e, Syscall::Write, None))?;
    drop(file);
    artifact_path(root, &name).map_err(refusal)?;
    artifact_path(root, "receipt.txt").map_err(refusal)?;
    crate::fs_write::rename(temp_path, dest_path)
        .map_err(|e| message(&e, Syscall::Rename, Some(dest_path)))
}

const WHY_FULL: &str = "a full receipt claims a green qualityGate.full over the signed bytes";
const CONFIG_PATH: &str = "navori.config.json";

/// `qualityGate.full` of the config at `commit`: `None` when the commit has no config or no gate.
/// Anything else that goes wrong (git, parse, a non-text gate) refuses: a base that cannot be read
/// must never read as "no gate", or a branch could pick its own.
fn gate_at(git: &Git<'_>, commit: &str, label: &str) -> Step<Option<String>> {
    let short = commit.get(..8).unwrap_or(commit);
    let fail = |why: &str| {
        Stop::Message(format!(
            "cannot read qualityGate.full of {label} at {short}: {why}\nWHY:   {WHY_FULL}, and the gate is the base's\nFIX:   fetch {label} and sign again"
        ))
    };
    let git_failed = |stop: Stop| match stop {
        Stop::Unmodeled => fail("git failed"),
        other => other,
    };
    let listed = git
        .run(
            &["ls-tree", "--name-only", commit, "--", CONFIG_PATH],
            false,
        )
        .map_err(git_failed)?;
    if listed.is_empty() {
        return Ok(None);
    }
    let text = git
        .run(&["show", &format!("{commit}:{CONFIG_PATH}")], true)
        .map_err(git_failed)?;
    let parsed = config::read(text.as_bytes())
        .map_err(|_| fail("the config is outside what navori models"))?;
    let gate = config::full_gate(&parsed.data).map_err(|_| fail("qualityGate.full is not text"))?;
    Ok(gate.filter(|gate| !js_trim(gate).is_empty()))
}

/// A full (or docs) receipt proves the BASE's `qualityGate.full` (#2110): refuses when the branch's
/// differs, telling a base that moved after the fork (update the branch) from a branch that
/// changed its own gate (the owner merges it).
fn require_base_gate(git: &Git<'_>, state: &Inspected, check: &CheckOptions<'_>) -> Step<()> {
    let target = check.target;
    let base = gate_at(git, &state.target_sha, target)?;
    let verdict = governing_full_gate(base.as_deref(), check.gate, || {
        let fork = git
            .run(&["merge-base", "HEAD", &state.target_sha], false)
            .map_err(|_| {
                Stop::Message(format!(
                    "cannot find the fork point of this branch and {target}"
                ))
            })?;
        gate_at(git, &fork, "the fork point")
    })?;
    let short = state.target_sha.get(..8).unwrap_or(&state.target_sha);
    match verdict {
        Ok(_) => Ok(()),
        Err(GateMismatch::BaseMoved) => Err(Stop::Message(format!(
            "full receipt refused: qualityGate.full changed on {target} since this branch forked ({short})\nWHY:   the receipt proves the base's gate; a branch cannot choose its own\nFIX:   update the branch from {target}, run navori gate full, sign again"
        ))),
        Err(GateMismatch::BranchChanged) => Err(Stop::Message(format!(
            "full receipt refused: this branch changes qualityGate.full (it differs from {target}'s at {short})\nWHY:   the receipt proves the base's gate; a branch cannot choose its own\nFIX:   a PR that changes its own gate is merged by the owner"
        ))),
    }
}

/// A full receipt needs a green `navori gate full` of this checkout on the bytes being signed
/// (#2110, #2108). `results.json`, `last-full.json` and the logs sit under `.navori/state`: the
/// fingerprint excludes it and any shell can write it, so this guards against mistakes (signing
/// after a red run, signing other bytes), not against a session that forges the record. A docs
/// re-sign skips it by design (spec 0054 R21): it rides on a current full receipt.
fn require_green_full(check: &CheckOptions<'_>, root: &StateRoot) -> Step<()> {
    let refuse = |why: String, fix: &str| {
        Stop::Message(format!(
            "full receipt refused: {why}\nWHY:   {WHY_FULL}\nFIX:   {fix}"
        ))
    };
    let (cwd, process_cwd) = (Path::new(&root.cwd), Path::new(check.process_cwd));
    let repo = checkout_root(cwd, process_cwd, check.env).map_err(|_| {
        refuse(
            "the checkout root is refused".into(),
            "run navori gate full",
        )
    })?;
    let fingerprint = content_identity::working(&repo, check.env)
        .map_err(|_| {
            refuse(
                "the content identity of the tree cannot be computed".into(),
                "run navori gate full on a smaller tree, or sign --gate-ran ci",
            )
        })?
        .fingerprint;
    let ctx = Context {
        repo: &repo,
        process_cwd,
        env: check.env,
    };
    match cache::full_evidence(&ctx, &fingerprint, check.gate) {
        FullEvidence::Green => Ok(()),
        FullEvidence::Red { exit, log } => Err(refuse(
            format!("the last full gate on these bytes exited {exit} (log {log})"),
            "fix it, run navori gate full, sign again",
        )),
        FullEvidence::Stale { why } => Err(refuse(why, "run navori gate full, sign again")),
        FullEvidence::OtherBytes { ts } => Err(refuse(
            format!("the last full gate ran on other bytes ({ts}): the tree changed since"),
            "run navori gate full, sign again",
        )),
        FullEvidence::Missing => Err(refuse(
            "no full gate ran in this checkout".into(),
            "run navori gate full, sign again",
        )),
        FullEvidence::Unreadable => Err(refuse(
            ".navori/state/gate/results.json cannot be read".into(),
            "run navori gate full --force, sign again",
        )),
    }
}

fn sign(options: &SignOptions<'_>) -> Step<ReceiptResult> {
    let check = &options.check;
    let root = resolve_state_root(check.cwd, check.process_cwd, check.feature, Some(check.dir))
        .map_err(refusal)?;
    ensure_state_directory(&root)?;
    require_current_review(&root, check)?;
    if options.gate_ran == GateRan::Scoped {
        let (scoped, reason) = options.gate_decision.unwrap_or((false, "no-spec-flags"));
        if !scoped {
            let no_workplan = reason == "workplan-missing" || reason == "workplan-draft";
            let fix = if no_workplan {
                "write the workplan with the plan-simple skill; without it the gate is full. Otherwise run qualityGate.full and sign again with --gate-ran full"
            } else {
                "run qualityGate.full and sign again with --gate-ran full (or without the spec flags)"
            };
            return Err(Stop::Message(format!(
                "this cycle needs qualityGate.full ({reason}), but --gate-ran scoped was declared\nWHY:   a scoped receipt cannot stand in for the full gate\nFIX:   {fix}"
            )));
        }
    }
    if options.gate_ran == GateRan::Ci && !options.ci_declared {
        return Err(Stop::Message(format!(
            "--gate-ran ci refused: qualityGate.ci is not declared in navori.config.json\nWHY:   without it there is no CI run to verify\nFIX:   {FIX_FULL}"
        )));
    }
    let cwd = root.cwd.as_str();
    let git = Git::new(Path::new(cwd), check);
    let state = inspect(&git, cwd, check.target, true)?;
    if matches!(options.gate_ran, GateRan::Full | GateRan::Docs) {
        require_base_gate(&git, &state, check)?;
    }
    if options.gate_ran == GateRan::Full && !js_trim(check.gate).is_empty() {
        require_green_full(check, &root)?;
    }
    let identity = evidence_identity(Path::new(cwd), check.gate)?;
    let (gate, inputs) = match options.gate_ran {
        GateRan::Docs => docs_resign_header(&root, options, &git, &state, &identity)?,
        GateRan::Scoped => (SCOPED_GATE.to_owned(), identity.inputs.clone()),
        GateRan::Ci => (CI_GATE.to_owned(), identity.inputs.clone()),
        GateRan::Full => (identity.gate.clone(), identity.inputs.clone()),
    };
    let mut text = format!(
        "# navori-receipt v2 feature={} base={} gate={gate} inputs={inputs}\n",
        check.feature, state.target_sha
    );
    for path in &state.paths {
        text.push_str(&body_line(&git, cwd, path)?);
    }
    write_receipt(&root, &text)?;
    Ok(ReceiptResult {
        target: check.target.to_owned(),
        target_sha: Some(state.target_sha),
        head_sha: Some(state.head_sha),
        status: "ok",
        uncovered: Vec::new(),
        drift: Vec::new(),
        fresh: true,
        stale: Vec::new(),
        consumed: false,
        gate_kind: Some(match options.gate_ran {
            GateRan::Ci => CI_GATE,
            GateRan::Scoped => SCOPED_GATE,
            GateRan::Full | GateRan::Docs => "full",
        }),
        error: None,
    })
}

/// `signReceipt(options)`: signs exactly the working-tree content that differs from the remote
/// target. `None` hands the call to the TS.
#[must_use]
pub fn sign_receipt(options: &SignOptions<'_>) -> Option<ReceiptResult> {
    match sign(options) {
        Ok(result) => Some(result),
        Err(Stop::Message(message)) => Some(ReceiptResult::error(options.check.target, message)),
        Err(Stop::Unmodeled) => None,
    }
}

fn flag_error(problem: &str) -> Rendered {
    Rendered {
        stdout: String::new(),
        stderr: format!("ERROR: {problem}\nWHY:   {WHY_FLAGS}\nFIX:   {FIX_FLAGS}\n"),
        code: 1,
    }
}

/// The `gateDecision` of `executeReceipt` for a scoped sign: `decideGateFromDisk` for the spec
/// form, `decideWorkplanGateFromDisk` for the workplan form. The workplan form re-resolves the
/// state root from the resolved checkout and the original `--dir`; a throw there is the TS's.
/// A spec read appends the `readConfig` warnings of its own read.
fn decide(
    inv: &Invocation<'_>,
    root: &StateRoot,
    warnings: &mut Vec<String>,
) -> Option<(bool, &'static str)> {
    if let (Some(spec), Some(milestone)) = (inv.spec, inv.milestone) {
        let decided = decide_gate_from_disk(&root.cwd, spec, milestone)?;
        warnings.extend(decided.warnings);
        return Some((
            decided.decision.gate_kind == GateKind::Scoped,
            decided.decision.reason,
        ));
    }
    let again = resolve_state_root(&root.cwd, inv.process_cwd, inv.feature, inv.dir).ok()?;
    let decision = decide_workplan_gate_from_disk(&again, inv.feature, inv.phase)?;
    Some((decision.scoped, decision.reason))
}

/// `executeReceipt(action, args)`: validate, resolve, run and print. `None` hands the invocation
/// to the TS before any output.
#[must_use]
pub fn execute(inv: &Invocation<'_>) -> Option<Rendered> {
    // The TS maps `--gate-ran` to `gateRan` only for `sign`: `check` never sees it.
    let inv = &Invocation {
        gate_ran: inv.gate_ran.filter(|_| inv.action == Action::Sign),
        ..*inv
    };
    if let Some(problem) = flag_problem(inv) {
        return Some(flag_error(&problem));
    }
    let gate_ran = match inv.gate_ran {
        Some("scoped") => GateRan::Scoped,
        Some("docs") => GateRan::Docs,
        Some("ci") => GateRan::Ci,
        _ => GateRan::Full,
    };
    // The command does not catch what `resolveStateRoot` and `readConfig` throw: an uncaught
    // exception, whose stack trace is the TS's. Only the exit code (1), the empty stdout and the
    // cause on stderr are the contract.
    let root = match resolve_state_root(
        inv.cwd.unwrap_or(inv.process_cwd),
        inv.process_cwd,
        inv.feature,
        inv.dir,
    ) {
        Ok(root) => root,
        Err(Refusal::Message(message)) => {
            return Some(Rendered {
                stdout: String::new(),
                stderr: format!("navori-rust: {message}\n"),
                code: 1,
            });
        }
        Err(Refusal::Unmodeled) => return None,
    };
    let Some(facts) = read_facts(&root.cwd, inv.target) else {
        // The same uncaught throw, for a config `readConfig` rejects.
        return config_failure(&root.cwd).map(|message| Rendered {
            stdout: String::new(),
            stderr: format!("navori-rust: {message}\n"),
            code: 1,
        });
    };
    let check = CheckOptions {
        cwd: &root.cwd,
        process_cwd: inv.process_cwd,
        feature: inv.feature,
        target: &facts.target,
        dir: &root.dir,
        gate: &facts.gate,
        include_consumed: inv.include_consumed,
        deadline: None,
        current_content: None,
        runner: inv.runner,
        env: inv.env,
    };
    let mut warnings = facts.warnings;
    // The TS decides for any scope flag, used or not: the read can print `readConfig` warnings.
    let decision = if inv.action == Action::Sign && inv.gate_ran.is_some() {
        Some(decide(inv, &root, &mut warnings)?)
    } else {
        None
    };
    let result = match inv.action {
        Action::Sign => sign_receipt(&SignOptions {
            check,
            gate_ran,
            docs_gate: facts.docs_gate.as_deref(),
            ci_declared: facts.ci_declared,
            gate_decision: decision,
        })?,
        Action::Check => check_receipt_writing(&check)?,
    };
    let body = if inv.json {
        result.to_js().stringify(None)?
    } else {
        format_receipt(&result)
    };
    Some(Rendered {
        stdout: format!("{body}\n"),
        stderr: warnings.iter().map(|w| format!("{w}\n")).collect(),
        code: result.exit_code(),
    })
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::process::RealRunner;

    fn inv<'a>(action: Action, env: &'a Env) -> Invocation<'a> {
        Invocation {
            action,
            feature: "f",
            target: None,
            dir: None,
            cwd: None,
            json: false,
            include_consumed: false,
            spec: None,
            milestone: None,
            gate_ran: None,
            phase: None,
            process_cwd: "/",
            env,
            runner: &RealRunner,
        }
    }

    #[test]
    fn scope_flags_follow_sign_spec_flags() {
        let env: Vec<_> = Vec::new();
        let base = inv(Action::Sign, &env);
        assert_eq!(flag_problem(&base), None);
        let check = Invocation {
            spec: Some("s"),
            ..inv(Action::Check, &env)
        };
        assert!(
            flag_problem(&check)
                .unwrap_or_default()
                .contains("apply to `receipt sign` only")
        );
        let missing = Invocation {
            phase: Some("p"),
            ..base
        };
        assert!(
            flag_problem(&missing)
                .unwrap_or_default()
                .starts_with("--gate-ran is required")
        );
        let unpaired = Invocation {
            spec: Some("s"),
            gate_ran: Some("full"),
            ..base
        };
        assert!(
            flag_problem(&unpaired)
                .unwrap_or_default()
                .starts_with("--gate-ran is required")
        );
        let both = Invocation {
            spec: Some("s"),
            milestone: Some("M1"),
            phase: Some("p"),
            gate_ran: Some("full"),
            ..base
        };
        assert_eq!(
            flag_problem(&both).as_deref(),
            Some("--phase applies to workplans, not to --spec")
        );
        let invalid = Invocation {
            gate_ran: Some("fast"),
            ..base
        };
        assert_eq!(
            flag_problem(&invalid).as_deref(),
            Some("--gate-ran must be \"scoped\", \"full\", \"docs\" or \"ci\", got \"fast\"")
        );
        let valid = Invocation {
            gate_ran: Some("ci"),
            ..base
        };
        assert_eq!(flag_problem(&valid), None);
    }

    #[test]
    fn a_config_readconfig_rejects_is_an_uncaught_throw() {
        let dir = std::env::temp_dir().join(format!("navori-sign-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let cwd = dir.to_str().expect("utf8");
        let path = dir.join("navori.config.json");
        assert!(config_failure(cwd).is_some_and(|m| m.contains("ENOENT")));
        for (text, expected) in [
            ("{ not json", Some("Invalid JSON in")),
            ("", Some("Invalid JSON in")),
            (r#"{"models":{"leader":"x"}}"#, Some("retired keys")),
            // Valid JSON the schema rejects: `name` is required, as in the TS zod schema.
            ("{}", Some("Validation failed")),
        ] {
            std::fs::write(&path, text).expect("write");
            let found = config_failure(cwd);
            assert_eq!(
                found
                    .as_deref()
                    .map(|m| expected.is_some_and(|e| m.contains(e))),
                expected.map(|_| true),
                "{text:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_state_root_is_an_uncaught_throw_with_exit_one() {
        let env: Vec<_> = Vec::new();
        let rendered = execute(&Invocation {
            feature: "Bad Slug",
            ..inv(Action::Check, &env)
        })
        .expect("answered natively");
        assert_eq!(rendered.code, 1);
        assert!(rendered.stdout.is_empty());
        assert!(
            rendered
                .stderr
                .starts_with("navori-rust: invalid feature slug")
        );
    }

    #[test]
    fn a_missing_config_is_the_ts() {
        let env: Vec<_> = Vec::new();
        let rendered = execute(&Invocation {
            spec: Some("s"),
            ..inv(Action::Sign, &env)
        });
        assert_eq!(rendered.map(|r| r.code), Some(1));
    }

    fn result(status: &'static str) -> ReceiptResult {
        ReceiptResult {
            target: "main".to_owned(),
            target_sha: Some("a".repeat(40)),
            head_sha: Some("b".repeat(40)),
            status,
            uncovered: vec!["u.txt".to_owned()],
            drift: vec![
                crate::diagnose::receipt::Drift {
                    path: "d.txt".to_owned(),
                    blob: Some("c".repeat(40)),
                    kind: "changed",
                },
                crate::diagnose::receipt::Drift {
                    path: "r.txt".to_owned(),
                    blob: None,
                    kind: "reappeared",
                },
            ],
            fresh: false,
            stale: vec!["gate", "inputs"],
            consumed: false,
            gate_kind: Some("full"),
            error: None,
        }
    }

    #[test]
    fn the_text_lists_findings_with_the_diff_hint() {
        let text = format_receipt(&result("findings"));
        assert_eq!(
            text,
            format!(
                "UNCOVERED: u.txt\nDRIFT: d.txt (changed)\ngit diff {} d.txt\nDRIFT: r.txt (reappeared)\nSTALE: gate, inputs",
                "c".repeat(40)
            )
        );
        let mut error = result("error");
        error.error = Some("boom".to_owned());
        assert_eq!(format_receipt(&error), "ERROR: boom");
        let mut ok = result("ok");
        (ok.uncovered, ok.drift, ok.stale, ok.fresh) = (Vec::new(), Vec::new(), Vec::new(), true);
        assert_eq!(format_receipt(&ok), "OK");
    }
}
