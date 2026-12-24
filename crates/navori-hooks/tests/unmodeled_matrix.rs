//! Legacy-cut A1: a hook that meets a case this version cannot decide never leaves as 69/72 and
//! never allows. It asks on the Claude copy when the host shows the prompt (default, acceptEdits,
//! auto) and blocks (exit 2) everywhere else. Each hook is forced into the unmodeled branch through
//! the handler seam of `runner::run`, so no environment variable is honored.

use navori_hooks::runner::{self, Context, Engine, Failure, Route};

const HOOKS: [&str; 5] = [
    "guard-destructive",
    "critical-paths-guard",
    "pii-egress-guard",
    "plan-gate",
    "autonomy-guard",
];
const MODES: [&str; 7] = [
    "default",
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "dontAsk",
    "plan",
    "mystery",
];

#[test]
fn every_hook_mode_and_engine_asks_or_blocks_and_never_allows() {
    for hook in HOOKS {
        for mode in MODES {
            for engine in [Engine::Claude, Engine::Codex, Engine::Pi] {
                let payload = format!(r#"{{"permission_mode":"{mode}","tool_name":"Bash"}}"#);
                let context = Context {
                    engine,
                    hook,
                    gating: true,
                };
                let response = runner::run(
                    context,
                    &mut payload.as_bytes(),
                    || Ok(true),
                    |_| Err(Failure::unmodeled("forced for the matrix")),
                );
                let asks =
                    engine == Engine::Claude && matches!(mode, "default" | "acceptEdits" | "auto");
                let at = format!("{hook} {mode} {engine:?}");
                let stdout = String::from_utf8_lossy(response.stdout());
                let stderr = String::from_utf8_lossy(response.stderr());
                if asks {
                    assert_eq!(response.code(), 0, "{at}");
                    assert!(
                        stdout.contains(r#""permissionDecision":"ask""#),
                        "{at}: {stdout}"
                    );
                } else {
                    assert_eq!(response.code(), 2, "{at}");
                    assert!(stdout.is_empty(), "{at}: {stdout}");
                    assert!(
                        stderr.contains("could not evaluate this call"),
                        "{at}: {stderr}"
                    );
                }
                assert!(![69, 72].contains(&response.code()), "{at}");
            }
        }
    }
}

#[test]
fn a_payload_without_a_mode_never_asks() {
    let context = Context {
        engine: Engine::Claude,
        hook: "guard-destructive",
        gating: true,
    };
    for payload in ["{}", "not json", r#"{"permission_mode":7}"#] {
        let response = runner::run(
            context,
            &mut payload.as_bytes(),
            || Ok(true),
            |_| Err(Failure::unmodeled("forced")),
        );
        assert_eq!(response.code(), 2, "{payload}");
    }
}

#[test]
fn an_advisory_hook_exits_1_never_asking() {
    let context = Context {
        engine: Engine::Claude,
        hook: "model-advisor",
        gating: false,
    };
    let response = runner::run(
        context,
        &mut r#"{"permission_mode":"default"}"#.as_bytes(),
        || Ok(true),
        |_| Err(Failure::unmodeled("forced")),
    );
    assert_eq!(response.code(), 1);
}

// The autonomy-guard entry is inert: `route` has no production caller, so the active hook takes
// the safe failure like the others. The entry goes with the next shared-runtime change.
#[test]
fn the_route_table_defaults_to_safe_failure_and_defers_only_autonomy_guard() {
    assert_eq!(runner::route("autonomy-guard"), Route::DeferToShell);
    for hook in HOOKS.iter().filter(|hook| **hook != "autonomy-guard") {
        assert_eq!(runner::route(hook), Route::SafeFailure, "{hook}");
    }
    assert_eq!(runner::route("a-hook-nobody-listed"), Route::SafeFailure);
    assert!(runner::shows_ask(Some("auto")));
    assert!(!runner::shows_ask(Some("plan")));
    assert!(!runner::shows_ask(None));
}
