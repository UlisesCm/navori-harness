//! `navori gate <kind>`, the router (spec 0070 M5a): `gate.ts` is one leaf with a positional kind,
//! so the manifest's `gate` node routes by it. `fast`/`full`, `probe` and `foreign` run in their
//! own modules; an unknown kind is answered here as `gate.ts` does.
//!
//! Left to the TS (it renders `process.cwd()` as the default of `--cwd` in its usage, which the
//! usage renderer does not model): `gate` with no kind and `gate --help`.

use std::ffi::OsString;
use std::io::Write as _;
use std::process::ExitCode;

use crate::{NativeCall, Outcome, gate_foreign, gate_probe, gate_run};

/// What `gate.ts` prints for a kind it does not know.
fn unknown_kind(kind: &str) -> String {
    format!("navori gate: unknown kind \"{kind}\" (expected fast | full | probe | foreign)\n")
}

/// `gate` with the kind as its first argument; anything else is the TS's.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    match call.args {
        [gate, kind, rest @ ..] if gate == "gate" => route(call, kind, rest),
        _ => Outcome::Delegate,
    }
}

fn route(call: &NativeCall<'_>, kind: &OsString, rest: &[OsString]) -> Outcome {
    let Some(kind) = kind.to_str() else {
        return Outcome::Delegate;
    };
    match kind {
        "fast" | "full" => gate_run::run(call),
        "probe" => gate_probe::run(call),
        "foreign" => gate_foreign::run(call),
        // `--help`, a flag before the kind, or any flag at all (the review check runs first in the
        // TS, and `--cwd` could be what citty reads as the kind) is the TS's.
        kind if kind.starts_with('-') || !rest.is_empty() => Outcome::Delegate,
        kind => {
            let _ = std::io::stderr()
                .lock()
                .write_all(unknown_kind(kind).as_bytes());
            Outcome::Exit(ExitCode::from(2))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::unknown_kind;

    #[test]
    fn the_unknown_kind_line_is_the_ts_one() {
        // `gate_router_parity` runs the TS for the same bytes.
        assert_eq!(
            unknown_kind("x"),
            "navori gate: unknown kind \"x\" (expected fast | full | probe | foreign)\n"
        );
    }
}
