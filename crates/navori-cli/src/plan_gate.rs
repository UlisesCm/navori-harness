//! `navori plan gate`, native (spec 0059 D33, R56, R57): reads the `PreToolUse(Agent)` payload
//! from stdin and allows (exit 0) or blocks (exit 2, one stderr line) like `applyPlanGate`.
//!
//! An argv with anything after `plan gate`, an unreadable stdin and every branch
//! [`navori_core::plan::gate`] cannot reproduce exactly are a denial (exit 2) with the cause on
//! stderr: this is a hook, so it fails closed and never leaves as 69/72 (legacy-cut, design A1).

use std::ffi::OsString;
use std::io::Read as _;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use navori_core::plan::gate::{Context, evaluate};

use crate::cause::CauseId;
use crate::unmodeled;

/// Runs `plan gate`.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::Outcome::Exit(run_args(call.args))
}

/// The argv-level implementation of [`run`].
fn run_args(args: &[OsString]) -> ExitCode {
    const COMMAND: &str = "plan gate";
    if args.len() != 2 {
        return unmodeled::deny(COMMAND, CauseId::PlanGateArgs);
    }
    let Ok(process_cwd) = std::env::current_dir() else {
        return unmodeled::deny(COMMAND, CauseId::PlanGateUnevaluable);
    };
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut stdin = Vec::new();
    if std::io::stdin().read_to_end(&mut stdin).is_err() {
        return unmodeled::deny(COMMAND, CauseId::PlanGateStdin);
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let ctx = Context {
        process_cwd: &process_cwd,
        env: &env,
        now_ms: now_ms as f64,
        pid: std::process::id(),
    };
    let codex = std::env::var_os("NAVORI_HOOK_ENGINE").is_some_and(|v| v == "codex");
    let Some((code, stderr)) = evaluate(&stdin, codex, &ctx).report() else {
        return unmodeled::deny(COMMAND, CauseId::PlanGateUnevaluable);
    };
    eprint!("{stderr}");
    ExitCode::from(code)
}
