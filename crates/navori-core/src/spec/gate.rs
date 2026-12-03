//! Port of `decideGate` (`lib/spec/classify.ts`, spec 0044 R25) and its disk front
//! `decideGateFromDisk` (`lib/spec/gate.ts`, spec 0044 D5): the gate a review cycle for one
//! milestone needs. Every unreadable input decides `full`, so a stale checkbox can only over-gate.

use std::fs;

use super::classify::{
    Classification, DEFAULT_THRESHOLDS, Shape, Thresholds, classify, resolve_delivery_thresholds,
};
use super::locate::locate_spec_dir;
use super::tasks::{Format, ParsedTasks, parse};
use crate::config;
use crate::js_json::{JsObject, JsValue};

/// `GateKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateKind {
    /// Commit-only publication: later work is pending.
    Scoped,
    /// `qualityGate.full` is needed.
    Full,
}

impl GateKind {
    /// The `GateKind` string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scoped => "scoped",
            Self::Full => "full",
        }
    }
}

/// `GateDecision`: `reason` is one of the `GateReason` strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateDecision {
    pub gate_kind: GateKind,
    pub reason: &'static str,
    /// The PR unit of the milestone; `None` when unknown.
    pub unit: Option<String>,
    /// Last milestone of that unit; `None` when unknown.
    pub closing_milestone: Option<String>,
}

fn optional(value: Option<&String>) -> JsValue {
    value.map_or(JsValue::Null, |v| JsValue::string(v))
}

impl GateDecision {
    fn full(reason: &'static str, unit: Option<String>, closing: Option<String>) -> Self {
        Self {
            gate_kind: GateKind::Full,
            reason,
            unit,
            closing_milestone: closing,
        }
    }

    /// The decision of an unreadable `tasks.md` (or anything that threw).
    #[must_use]
    pub fn unreadable() -> Self {
        Self::full("tasks-unreadable", None, None)
    }

    /// The object `receipt gate --json` prints, in its key order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let mut o = JsObject::new();
        o.insert("gateKind", JsValue::string(self.gate_kind.as_str()));
        o.insert("reason", JsValue::string(self.reason));
        o.insert("unit", optional(self.unit.as_ref()));
        o.insert(
            "closingMilestone",
            optional(self.closing_milestone.as_ref()),
        );
        JsValue::Object(o)
    }
}

/// `decideGate(parsed, classification, milestoneId)`: `scoped` only for the new format, an
/// existing milestone and at least one unchecked task in a LATER milestone of the same PR unit.
#[must_use]
pub fn decide_gate(
    parsed: &ParsedTasks,
    classification: &Classification,
    milestone_id: &str,
) -> GateDecision {
    if parsed.format == Format::Legacy || classification.format == Format::Legacy {
        return GateDecision::full("legacy-format", None, None);
    }
    let split = classification.shape == Shape::Split;
    let Some(owner) = classification
        .deliveries
        .iter()
        .find(|d| d.milestones.iter().any(|m| m.id == milestone_id))
    else {
        return GateDecision::full("unknown-milestone", None, None);
    };
    let unit_milestones: Vec<_> = if split {
        owner.milestones.iter().collect()
    } else {
        classification
            .deliveries
            .iter()
            .flat_map(|d| d.milestones.iter())
            .collect()
    };
    let unit = if split {
        owner.id.clone()
    } else {
        "spec".to_owned()
    };
    let closing = unit_milestones.last().map(|m| m.id.clone());
    let at = unit_milestones
        .iter()
        .position(|m| m.id == milestone_id)
        .map_or(0, |i| i + 1);
    let later = &unit_milestones[at.min(unit_milestones.len())..];
    if later.is_empty() {
        return GateDecision::full("closing-milestone", Some(unit), closing);
    }
    if later.iter().all(|m| m.tasks.iter().all(|(_, done)| *done)) {
        return GateDecision::full("unit-complete", Some(unit), closing);
    }
    GateDecision {
        gate_kind: GateKind::Scoped,
        reason: "pending-later-work",
        unit: Some(unit),
        closing_milestone: closing,
    }
}

/// A decision with the advisory lines `readConfig` wrote to stderr while reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided<T> {
    pub decision: T,
    /// `readConfig` warnings, without the trailing newline, in order.
    pub warnings: Vec<String>,
}

/// `decideGateFromDisk(cwd, spec, milestone)` for an absolute `cwd`. `None` hands the call to the
/// TS: a config or `tasks.md` Rust does not model exactly (not UTF-8, unparsable by the port).
#[must_use]
pub fn decide_gate_from_disk(
    cwd: &str,
    spec: &str,
    milestone: &str,
) -> Option<Decided<GateDecision>> {
    let unreadable = |warnings: Vec<String>| {
        Some(Decided {
            decision: GateDecision::unreadable(),
            warnings,
        })
    };
    let mut specs_dir = "specs".to_owned();
    let mut thresholds: Thresholds = DEFAULT_THRESHOLDS;
    let mut warnings = Vec::new();
    let config_path = format!("{cwd}/navori.config.json");
    if fs::metadata(&config_path).is_ok() {
        let bytes = match fs::read(&config_path) {
            Ok(bytes) => bytes,
            // `existsSync` held, `readFileSync` threw (a directory, no permission).
            Err(_) => return unreadable(warnings),
        };
        // Node decodes invalid UTF-8 with U+FFFD, as `from_utf8_lossy` does.
        let text = String::from_utf8_lossy(&bytes);
        let read = match config::read(text.as_bytes()) {
            Ok(read) => read,
            // `readConfig` throws and the whole decision is caught: `tasks-unreadable`, with no
            // warnings (they are written only after a valid parse).
            Err(config::Delegate::RetiredKeys) => return unreadable(warnings),
            Err(config::Delegate::Json) if crate::plan::gate_decision::json_rejected(&text) => {
                return unreadable(warnings);
            }
            // A schema failure Rust may word differently, or a limit of the Rust parser.
            Err(_) => return None,
        };
        warnings = read.warnings;
        if let Some(JsValue::Object(sdd)) = member(&read.data, "sdd")
            && let Some(dir) = sdd.get("specsDir")
            && !matches!(dir, JsValue::Undefined | JsValue::Null)
        {
            let JsValue::String(dir) = dir else {
                return None;
            };
            specs_dir = dir.to_rust()?;
        }
        thresholds = resolve_delivery_thresholds(&read.data)?;
    }
    let dir = match locate_spec_dir(cwd, &specs_dir, spec)? {
        Ok(dir) => dir,
        Err(_) => return unreadable(warnings),
    };
    let bytes = match fs::read(format!("{dir}/tasks.md")) {
        Ok(bytes) => bytes,
        Err(_) => return unreadable(warnings),
    };
    let text = String::from_utf8(bytes).ok()?;
    let parsed = parse(&text);
    let decision = decide_gate(&parsed, &classify(&parsed, thresholds), milestone);
    Some(Decided { decision, warnings })
}

fn member<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(text: &str, milestone: &str) -> GateDecision {
        let parsed = parse(text);
        decide_gate(&parsed, &classify(&parsed, DEFAULT_THRESHOLDS), milestone)
    }

    const TASKS: &str = "## E1 — one\n\n### M1 — a\n- [x] **T1** x\n\n### M2 — b\n- [ ] **T2** y\n\n### M3 — c\n- [ ] **T3** z\n";

    #[test]
    fn scoped_only_with_pending_later_work() {
        let first = decide(TASKS, "M1");
        assert_eq!(first.gate_kind, GateKind::Scoped);
        assert_eq!(first.reason, "pending-later-work");
        assert_eq!(first.unit.as_deref(), Some("spec"));
        assert_eq!(first.closing_milestone.as_deref(), Some("M3"));
        assert_eq!(decide(TASKS, "M3").reason, "closing-milestone");
        assert_eq!(decide(TASKS, "M9").reason, "unknown-milestone");
        assert_eq!(decide("- [ ] t\n", "M1").reason, "legacy-format");
    }

    #[test]
    fn a_missing_spec_is_unreadable() {
        let out = decide_gate_from_disk("/nonexistent-navori-gate", "s", "M1");
        assert_eq!(out.map(|d| d.decision.reason), Some("tasks-unreadable"));
    }
}
