//! `safe_failure` (a handler error or a panic) obeys the same permission-mode rule as the
//! unmodeled route (see `unmodeled_matrix.rs`): `ask` only on Claude in default, acceptEdits and
//! auto; exit 2 everywhere else (bypassPermissions, dontAsk, plan, unknown, other engines), and
//! exit 1 for an advisory hook.

use navori_hooks::runner::{self, Context, Engine, Failure};

const HOOKS: [&str; 3] = ["guard-destructive", "plan-gate", "model-advisor"];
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
fn safe_failure_asks_only_where_the_host_shows_the_prompt() {
    for hook in HOOKS {
        for mode in MODES {
            for engine in [Engine::Claude, Engine::Codex, Engine::Pi] {
                for gating in [true, false] {
                    for panics in [false, true] {
                        let payload = format!(r#"{{"permission_mode":"{mode}"}}"#);
                        let context = Context {
                            engine,
                            hook,
                            gating,
                        };
                        let response = runner::run(
                            context,
                            &mut payload.as_bytes(),
                            || Ok(true),
                            |_| {
                                if panics {
                                    panic!("forced panic");
                                }
                                Err(Failure("forced handler error".to_owned()))
                            },
                        );
                        let at = format!("{hook} {mode} {engine:?} gating={gating} panic={panics}");
                        let asks = gating
                            && engine == Engine::Claude
                            && matches!(mode, "default" | "acceptEdits" | "auto");
                        if asks {
                            assert_eq!(response.code(), 0, "{at}");
                            let stdout = String::from_utf8_lossy(response.stdout());
                            assert!(stdout.contains(r#""permissionDecision":"ask""#), "{at}");
                        } else {
                            assert_eq!(response.code(), if gating { 2 } else { 1 }, "{at}");
                            assert!(response.stdout().is_empty(), "{at}");
                        }
                    }
                }
            }
        }
    }
}
