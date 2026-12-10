//! Pure policy body of the Claude/Pi subagent background-work guard (spec 0057 T26).
//!
//! This module neither discovers tools nor reads/writes files, launches processes or audits.
//! The caller supplies the original shell's extraction/locale profile. Each evaluation names
//! the shell's audit verdict and reason; recording it, native registration and shadow execution
//! are deliberately separate capabilities.

mod inert;

/// Eligibility planning, shared with every hook that extracts through `extract-cmd`.
pub mod prepare {
    pub use crate::shell::prepare::*;
}

pub use crate::shell::Locale;
pub use crate::shell::capture::{CaptureContext, ShellDialect};
pub use crate::shell::payload::{Extractor, Profile};

use crate::runner::{AuditLabel, Engine, Evaluation, Failure, Verdict};
use crate::shell::inert::Rules;
use crate::shell::{capture, payload};

/// Hosts that register this hook: Codex has no subagent identity to gate on.
pub const ENGINES: &[Engine] = &[Engine::Claude, Engine::Pi];

/// `nv_payload_fields` of subagent-no-background.sh, in the order this module reads them.
const FIELDS: [&str; 3] = [
    "tool_name",
    "tool_input.run_in_background",
    "tool_input.command",
];

/// Extracted values this policy reads.
struct Fields {
    tool: String,
    background: String,
    command: String,
    command_bytes: usize,
    /// Whether every field is valid UTF-8 as the sed lane read it (`nv_payload_utf8`).
    valid: bool,
}

/// `payload_load` over this hook's fields.
fn extract(captured: &[u8], profile: Profile) -> Result<Fields, Failure> {
    let extracted = payload::extract(captured, &FIELDS, profile)?;
    let valid = (0..FIELDS.len()).all(|index| extracted.utf8(index));
    let mut values = extracted.values.into_iter();
    let (Some(tool), Some(background), Some(command)) =
        (values.next(), values.next(), values.next())
    else {
        return Err(Failure("payload extraction lost a field".to_owned()));
    };
    Ok(Fields {
        tool,
        background,
        command,
        command_bytes: extracted.bytes[2],
        valid,
    })
}

/// Evaluate with a preparation's accredited profile and capture context.
///
/// # Errors
/// The failures of [`evaluate_with_capture`].
pub fn evaluate_prepared(
    prepared: &prepare::Prepared<'_>,
    payload: &[u8],
) -> Result<Evaluation, Failure> {
    evaluate_with_capture(
        payload,
        prepared.engine(),
        prepared.profile(),
        prepared.capture(),
    )
}

const EXPLANATION: &str = "[navori] a subagent does not background its own work (verify-before-done: run chained steps one by one in the foreground, or report Status: BLOCKED).\n";

/// Block with `reason`, or allow; the audit label mirrors the shell's final `navori_audit_log`.
fn result(reason: Option<&str>) -> Evaluation {
    Evaluation {
        verdict: if reason.is_some() {
            Verdict::Block
        } else {
            Verdict::Permit
        },
        stdout: Vec::new(),
        stderr: reason.map_or_else(Vec::new, |reason| {
            format!("[navori] BLOCKED by subagent-no-background: {reason}\n{EXPLANATION}")
                .into_bytes()
        }),
        audit: Some(AuditLabel {
            verdict: if reason.is_some() { "block" } else { "allow" },
            reason: reason.unwrap_or("no backgrounded").to_owned(),
        }),
    }
}

/// Out of scope (main thread or an uncovered tool): allowed and audited as `skip`.
fn skip(reason: &str) -> Evaluation {
    Evaluation {
        audit: Some(AuditLabel {
            verdict: "skip",
            reason: reason.to_owned(),
        }),
        ..result(None)
    }
}

/// Evaluate the existing policy without effects. Its body is shared across engine hosts; the
/// registration layer, outside this pure handler, restricts it to Claude and Pi.
///
/// Malformed payloads follow the selected extraction fallback, never a generic parse-error
/// verdict. `profile` must describe the original shell environment, not Rust tool availability.
///
/// # Errors
/// Returns an internal extraction or policy-initialization failure.
pub fn evaluate(payload: &[u8], engine: Engine, profile: Profile) -> Result<Evaluation, Failure> {
    evaluate_captured(payload, engine, profile)
}

/// Evaluate policy plus the original Bash command-substitution diagnostics without effects.
/// The caller provides the real shell dialect, script bytes and expanded-source line locations.
///
/// # Errors
/// Propagates the same internal extraction/policy failures as `evaluate`; no error permits a call.
pub fn evaluate_with_capture(
    payload: &[u8],
    engine: Engine,
    profile: Profile,
    context: CaptureContext<'_>,
) -> Result<Evaluation, Failure> {
    let mut evaluation = evaluate_captured(payload, engine, profile)?;
    evaluation.stderr = capture::prepend(context, payload.contains(&0), evaluation.stderr);
    Ok(evaluation)
}

/// Capture once, then evaluate.
fn evaluate_captured(
    payload: &[u8],
    engine: Engine,
    profile: Profile,
) -> Result<Evaluation, Failure> {
    let captured = payload::capture(payload);
    if !captured
        .windows(b"\"agent_id\"".len())
        .any(|w| w == b"\"agent_id\"")
    {
        return Ok(skip("sin agent_id (hilo principal)"));
    }
    let fields = extract(&captured, profile)?;
    // The sed lane reads invalid bytes raw (LC_ALL=C), and `${#cmd}` and every grep/sed of the script
    // misbehave on them: refuse, like the script's `nv_payload_utf8` (#1895).
    if !fields.valid {
        return Err(Failure("a payload field is not valid UTF-8".to_owned()));
    }
    let evaluation = evaluate_fields(&fields, profile, &captured, engine)?;
    Ok(evaluation)
}

/// The script's `grep -qE` over the raw payload (#1918): the sed lane extracts only JSON strings, so
/// the boolean `run_in_background` arrives empty. Per line, C-locale `[[:space:]]`, then `true` must
/// end at a non-identifier byte or the line end. Inside a JSON string the key's quote is `\"`, so a
/// quoted mention never matches; a crafted duplicate or nested key errs toward block.
fn backgrounded_boolean(captured: &[u8]) -> Result<bool, Failure> {
    let pattern = regex::bytes::RegexBuilder::new(
        r#"(?-u)"run_in_background"[ \t\x0b\x0c\r]*:[ \t\x0b\x0c\r]*true([^A-Za-z0-9_]|$)"#,
    )
    .build()
    .map_err(|error| Failure(format!("run_in_background pattern: {error}")))?;
    Ok(captured
        .split(|byte| *byte == b'\n')
        .any(|line| pattern.is_match(line)))
}

/// Preserve the pure policy after extraction, independently of runtime diagnostic formatting.
fn evaluate_fields(
    fields: &Fields,
    profile: Profile,
    captured: &[u8],
    engine: Engine,
) -> Result<Evaluation, Failure> {
    if fields.tool == "Monitor" {
        return Ok(result(Some("Monitor dentro de un subagente")));
    }
    if fields.tool != "Bash" {
        return Ok(skip("tool_name no cubierto"));
    }
    if fields.background == "true" {
        return Ok(result(Some(
            "Bash run_in_background dentro de un subagente",
        )));
    }
    if fields.background.is_empty() && backgrounded_boolean(captured)? {
        return Ok(result(Some(
            "Bash run_in_background dentro de un subagente",
        )));
    }
    if fields.command.is_empty() {
        // No command is "nothing to inspect" only when the payload carries no command string; one
        // the sed lane could not read fails safe, as the script's `nv_fail_safe` does (#1895).
        if payload::unreadable(captured, "tool_input.command") {
            return payload::unreadable_evaluation(
                captured,
                profile,
                engine,
                "subagent-no-background",
                "tool_input.command",
            );
        }
        return Ok(result(None));
    }
    let length = match profile.locale {
        Locale::Utf8 | Locale::GnuUtf8 => fields.command.chars().count(),
        Locale::C => fields.command_bytes,
    };
    if length > inert::CMD_MAX {
        return Ok(result(Some(&format!(
            "comando demasiado grande para inspeccionarlo ({length} > {})",
            inert::CMD_MAX
        ))));
    }
    Ok(result(
        inert::reason(&fields.command, Rules::get(profile.locale))?.as_deref(),
    ))
}
