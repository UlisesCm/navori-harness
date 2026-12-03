//! Port of `lib/plan/gate-decision.ts` (spec 0045 D7, R10, R11): the gate a workplan phase's
//! review round needs. A wrong `scoped` can over-restrict but never publish without `full`, so
//! every unreadable input decides `full`.
//!
//! `None` from a function here hands the call to the TS: a workplan that depends on something
//! the port does not judge (a `source` projection, a lone surrogate) or JSON the parser does not
//! model.

use std::fs;

use serde::de::IgnoredAny;
use serde_json::error::Category;

use super::check::{Parsed, parse_workplan};
use super::draft::workplan_draft_signals;
use crate::diagnose::receipt_sign::Rendered;
use crate::js_json::{self, JsObject, JsValue};
use crate::spec::gate::{GateDecision, decide_gate_from_disk};
use crate::state_files::{Refusal, StateRoot, artifact_path, resolve_state_root};

/// `WorkplanGateDecision`; `reason` is one of the `WorkplanGateReason` strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkplanGateDecision {
    /// `true` for `scoped`, `false` for `full`.
    pub scoped: bool,
    pub reason: &'static str,
    /// The feature the workplan belongs to; `None` when it could not be read.
    pub unit: Option<String>,
    /// Name of the last phase; `None` when unknown.
    pub closing_phase: Option<String>,
    /// `A<n>` of later phases that are not `cumplido`.
    pub pending_later: Vec<String>,
}

impl WorkplanGateDecision {
    fn full(reason: &'static str, unit: Option<String>, closing_phase: Option<String>) -> Self {
        Self {
            scoped: false,
            reason,
            unit,
            closing_phase,
            pending_later: Vec::new(),
        }
    }

    /// `gateKind`.
    #[must_use]
    pub const fn gate_kind(&self) -> &'static str {
        if self.scoped { "scoped" } else { "full" }
    }

    /// The object `receipt gate --json` prints, in its key order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let text = |v: Option<&String>| v.map_or(JsValue::Null, |s| JsValue::string(s));
        let mut o = JsObject::new();
        o.insert("gateKind", JsValue::string(self.gate_kind()));
        o.insert("reason", JsValue::string(self.reason));
        o.insert("unit", text(self.unit.as_ref()));
        o.insert("closingMilestone", JsValue::Null);
        o.insert("closingPhase", text(self.closing_phase.as_ref()));
        o.insert(
            "pendingLater",
            JsValue::Array(
                self.pending_later
                    .iter()
                    .map(|id| JsValue::string(id))
                    .collect(),
            ),
        );
        JsValue::Object(o)
    }
}

/// `decideWorkplanGate(plan, phase)`: `phase` is an exact name or a 1-based index; without it,
/// the last phase whose criteria are all `cumplido`.
#[must_use]
pub fn decide_workplan_gate(plan: &JsValue, phase: Option<&str>) -> Option<WorkplanGateDecision> {
    let parsed = match parse_workplan(plan) {
        Parsed::Valid(parsed) => parsed,
        Parsed::Rejected => {
            let reason = match workplan_draft_signals(plan)? {
                Some(_) => "workplan-draft",
                None => "workplan-unreadable",
            };
            return Some(WorkplanGateDecision::full(reason, None, None));
        }
        Parsed::Unmodeled => return None,
    };
    let feature = Some(parsed.feature.clone());
    let Some(phases) = parsed.phases.as_deref().filter(|p| !p.is_empty()) else {
        return Some(WorkplanGateDecision::full("no-phases", feature, None));
    };
    let closing = phases.last().map(|(name, _)| name.clone());
    let done = |id: &String| parsed.status(id) == Some("cumplido");
    let index = match phase {
        None => {
            let completed = phases.iter().rposition(|(_, ids)| ids.iter().all(done));
            let Some(index) = completed else {
                return Some(WorkplanGateDecision::full(
                    "no-completed-phase",
                    feature,
                    closing,
                ));
            };
            index
        }
        Some(phase) => {
            let found = phases
                .iter()
                .enumerate()
                .position(|(i, (name, _))| name == phase || (i + 1).to_string() == phase);
            let Some(index) = found else {
                return Some(WorkplanGateDecision::full(
                    "unknown-phase",
                    feature,
                    closing,
                ));
            };
            index
        }
    };
    if index == phases.len() - 1 {
        return Some(WorkplanGateDecision::full(
            "closing-phase",
            feature,
            closing,
        ));
    }
    let pending_later: Vec<String> = phases[index + 1..]
        .iter()
        .flat_map(|(_, ids)| ids.iter())
        .filter(|id| !done(id))
        .cloned()
        .collect();
    if pending_later.is_empty() {
        return Some(WorkplanGateDecision::full(
            "unit-complete",
            feature,
            closing,
        ));
    }
    Some(WorkplanGateDecision {
        scoped: true,
        reason: "pending-later-work",
        unit: feature,
        closing_phase: closing,
        pending_later,
    })
}

/// Whether `JSON.parse` certainly throws on `text`: the text is not JSON at all. A failure that
/// is a limit of the Rust parser (lone surrogate escape, nesting, number range) is not certain.
pub(crate) fn json_rejected(text: &str) -> bool {
    match serde_json::from_str::<IgnoredAny>(text) {
        Ok(_) => false,
        Err(error) => {
            matches!(error.classify(), Category::Syntax | Category::Eof) && {
                let message = error.to_string();
                !message.contains("surrogate") && !message.contains("recursion limit")
            }
        }
    }
}

/// `decideWorkplanGateFromDisk(root, feature, phase)`: reads `workplan_<feature>.json`; a missing
/// or unparsable file decides `full`.
#[must_use]
pub fn decide_workplan_gate_from_disk(
    root: &StateRoot,
    feature: &str,
    phase: Option<&str>,
) -> Option<WorkplanGateDecision> {
    let unreadable = || {
        Some(WorkplanGateDecision::full(
            "workplan-unreadable",
            None,
            None,
        ))
    };
    let path = match artifact_path(root, &format!("workplan_{feature}.json")) {
        Ok(path) => path,
        Err(Refusal::Message(_)) => return unreadable(),
        Err(Refusal::Unmodeled) => return None,
    };
    if fs::metadata(&path).is_err() {
        return Some(WorkplanGateDecision::full("workplan-missing", None, None));
    }
    let Ok(bytes) = fs::read(&path) else {
        return unreadable();
    };
    let text = String::from_utf8(bytes).ok()?;
    match js_json::parse(&text) {
        Some(plan) => decide_workplan_gate(&plan, phase),
        None if json_rejected(&text) => unreadable(),
        None => None,
    }
}

/// One `receipt gate` invocation, after argv parsing. Option values are non-empty (the caller
/// delegates the shapes citty reads differently).
#[derive(Debug, Clone, Copy)]
pub struct GateInvocation<'a> {
    /// `--feature`.
    pub feature: &'a str,
    /// `--dir`.
    pub dir: Option<&'a str>,
    /// `--cwd`.
    pub cwd: Option<&'a str>,
    /// `--spec`.
    pub spec: Option<&'a str>,
    /// `--milestone`.
    pub milestone: Option<&'a str>,
    /// `--phase`.
    pub phase: Option<&'a str>,
    /// `--json`.
    pub json: bool,
    /// The process directory `--cwd` resolves against.
    pub process_cwd: &'a str,
}

/// `executeGate(args)`: the decision as `<gateKind> (<reason>)` or JSON, always exit 0; whatever
/// throws decides `full` (`tasks-unreadable`). `None` hands the invocation to the TS before any
/// output.
#[must_use]
pub fn execute_gate(inv: &GateInvocation<'_>) -> Option<Rendered> {
    let unreadable = || {
        let decision = GateDecision::unreadable();
        let text = format!("{} ({})", decision.gate_kind.as_str(), decision.reason);
        (text, decision.to_js(), Vec::new())
    };
    let (text, js, warnings) = match resolve_state_root(
        inv.cwd.unwrap_or(inv.process_cwd),
        inv.process_cwd,
        inv.feature,
        inv.dir,
    ) {
        Err(Refusal::Unmodeled) => return None,
        Err(Refusal::Message(_)) => unreadable(),
        Ok(root) => {
            if let (Some(spec), Some(milestone)) = (inv.spec, inv.milestone) {
                let decided = decide_gate_from_disk(&root.cwd, spec, milestone)?;
                let d = &decided.decision;
                (
                    format!("{} ({})", d.gate_kind.as_str(), d.reason),
                    d.to_js(),
                    decided.warnings,
                )
            } else {
                let d = decide_workplan_gate_from_disk(&root, inv.feature, inv.phase)?;
                (
                    format!("{} ({})", d.gate_kind(), d.reason),
                    d.to_js(),
                    Vec::new(),
                )
            }
        }
    };
    let body = if inv.json { js.stringify(None)? } else { text };
    Some(Rendered {
        stdout: format!("{body}\n"),
        stderr: warnings.iter().map(|w| format!("{w}\n")).collect(),
        code: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(text: &str, phase: Option<&str>) -> Option<WorkplanGateDecision> {
        decide_workplan_gate(&js_json::parse(text)?, phase)
    }

    fn plan(progress: &str) -> String {
        format!(
            r#"{{"feature":"f","level":3,"classification":{{"score":1,"level":3,"signals":[]}},"objective":"o","acceptance":[{{"id":"A1","description":"d","command":"c","expected":"e"}},{{"id":"A2","description":"d","command":"c","expected":"e"}}],"phases":[{{"name":"one","acceptance":["A1"]}},{{"name":"two","acceptance":["A2"]}}],"progress":{progress}}}"#
        )
    }

    #[test]
    fn phases_decide_scoped_until_the_last_one() {
        let pending = plan("{}");
        let first = decide(&pending, Some("1"));
        assert_eq!(first.as_ref().map(|d| d.reason), Some("pending-later-work"));
        assert_eq!(first.map(|d| d.pending_later), Some(vec!["A2".to_owned()]));
        assert_eq!(
            decide(&pending, Some("two")).map(|d| d.reason),
            Some("closing-phase")
        );
        assert_eq!(
            decide(&pending, Some("x")).map(|d| d.reason),
            Some("unknown-phase")
        );
        assert_eq!(
            decide(&pending, None).map(|d| d.reason),
            Some("no-completed-phase")
        );
        let done = plan(r#"{"A1":"cumplido","A2":"cumplido"}"#);
        assert_eq!(
            decide(&done, Some("one")).map(|d| d.reason),
            Some("unit-complete")
        );
    }

    #[test]
    fn drafts_and_broken_plans_are_told_apart() {
        let draft = r#"{"feature":"f","files":[{"path":"a.ts"}]}"#;
        assert_eq!(
            decide(draft, None).map(|d| d.reason),
            Some("workplan-draft")
        );
        assert_eq!(
            decide(r#"{"feature":"f"}"#, None).map(|d| d.reason),
            Some("workplan-unreadable")
        );
        assert!(json_rejected("{broken"));
        assert!(!json_rejected(r#"{"a":"\ud800"}"#));
    }
}
