//! The permission overlay of the `autonomy` key: static rules added to Claude Code and Pi, after
//! the shared collector, and only when the project declares the key. Without the key nothing is
//! added, so the render stays byte-identical to what it was.
//!
//! Each rule enters with the delivery that creates what it protects or enables (spec 0073 §4).
//! E1 ships the store overlay: the agent cannot write the consent store, and consent, the flight
//! rules and the project config always ask. Codex never calls this.

use crate::js_json::JsValue;

/// Deny: the agent never writes the consent store with a file tool.
const DENY: [&str; 2] = [
    "Edit(~/.navori/autonomy/**)",
    "Write(~/.navori/autonomy/**)",
];

/// Ask: consenting, and editing what the consent binds. `navori.config.json` asks as a whole: the
/// permission rules cannot tell one key from another, so this is a conservative superset of
/// "the autonomy key".
const ASK: [&str; 6] = [
    "Bash(navori autonomy consent*)",
    "Bash(gh pr merge*)",
    "Edit(/.navori/flight-rules.json)",
    "Write(/.navori/flight-rules.json)",
    "Edit(/navori.config.json)",
    "Write(/navori.config.json)",
];

/// Allow: reading the effective level.
const ALLOW: [&str; 1] = ["Bash(navori autonomy status*)"];

/// Under `mode: orchestrated`, `navori merge` is the only autonomous merge: it re-reads the
/// conditions of R4 itself, so running it needs no question. The raw `gh pr merge` stays in `ask`.
const MERGE: &str = "Bash(navori merge:*)";

/// Under `mode: orchestrated` only the director's read-only commands run without a question. The
/// writers (`log`, `queue add`, `report`) ask: a subagent inherits the director's session id, so an
/// auto-allowed writer could forge the second review. `queue resolve` and `release` also check for
/// a terminal themselves, and `ask` wins over `allow`.
const DIRECTOR_ALLOW: [&str; 3] = [
    "Bash(navori director status*)",
    "Bash(navori director inbox*)",
    "Bash(navori director verify*)",
];
const DIRECTOR_ASK: [&str; 5] = [
    "Bash(navori director log*)",
    "Bash(navori director queue add*)",
    "Bash(navori director report*)",
    "Bash(navori director queue resolve*)",
    "Bash(navori director release*)",
];

/// Under `mode: orchestrated` (read from the config, without waiting for consent) creating an
/// issue in the project's own repository is low risk: the rule leaves `ask` and joins `allow`.
/// Without valid consent the only protection of that call is the `comment-draft-confirm` hook.
const ISSUE_CREATE: &str = "Bash(gh issue create:*)";

/// Whether the raw config declares `autonomy.mode` as `orchestrated`.
fn is_orchestrated(config: &JsValue) -> bool {
    let JsValue::Object(root) = config else {
        return false;
    };
    matches!(
        root.get("autonomy"),
        Some(JsValue::Object(autonomy)) if matches!(
            autonomy.get("mode"),
            Some(JsValue::String(text)) if text.to_rust().as_deref() == Some("orchestrated")
        )
    )
}

/// Allow, only at delivery `pr` or `merge` (spec 0076 R3): marking the draft PR ready and editing
/// its body. They are rendered without the `autonomy` key too: the default delivery is `pr`.
const DELIVERY_ALLOW: [&str; 2] = ["Bash(gh pr ready*)", "Bash(gh pr edit*)"];

/// The effective delivery of the raw (project) config (spec 0076 R1): no key, or a key without
/// `delivery`, is `pr`; an invalid value is `commit`, the side that asks (the parse reports it).
#[must_use]
pub fn delivery(config: &JsValue) -> super::Delivery {
    use super::Delivery;
    let JsValue::Object(root) = config else {
        return Delivery::Pr;
    };
    let Some(JsValue::Object(autonomy)) = root.get("autonomy") else {
        // No key, `null`, or a malformed key: only a non-object key is invalid.
        return match root.get("autonomy") {
            None | Some(JsValue::Undefined | JsValue::Null) => Delivery::Pr,
            Some(_) => Delivery::Commit,
        };
    };
    match autonomy.get("delivery") {
        None | Some(JsValue::Undefined) => Delivery::Pr,
        Some(JsValue::String(text)) => match text.to_rust().as_deref() {
            Some("pr") => Delivery::Pr,
            Some("merge") => Delivery::Merge,
            _ => Delivery::Commit,
        },
        Some(_) => Delivery::Commit,
    }
}

/// Whether the Claude render registers `autonomy-guard`: with the key (spec 0073 R6) or, without
/// it, at delivery `pr` or `merge` (spec 0076 R8).
pub(crate) fn guard_registered(config: &JsValue) -> bool {
    has_key(config) || delivery(config).publishes_pr()
}

/// Adds the delivery rules of `config` to the Claude allow list; nothing at delivery `commit`.
pub fn apply_delivery(config: &JsValue, allow: &mut Vec<JsValue>) {
    if delivery(config).publishes_pr() {
        add(allow, &DELIVERY_ALLOW);
    }
}

/// The rules the overlay adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// Rules removed from `ask`.
    pub ask_remove: Vec<&'static str>,
    /// Rules added to `allow`.
    pub allow: Vec<&'static str>,
    /// Rules added to `ask`.
    pub ask: Vec<&'static str>,
    /// Rules added to `deny`.
    pub deny: Vec<&'static str>,
}

/// Whether the (raw, project) config declares the `autonomy` key.
pub(crate) fn has_key(config: &JsValue) -> bool {
    matches!(
        config,
        JsValue::Object(root) if root.get("autonomy").is_some_and(
            |value| !matches!(value, JsValue::Undefined | JsValue::Null)
        )
    )
}

/// The overlay of `config`: `None` without the `autonomy` key.
#[must_use]
pub fn permission_overlay(config: &JsValue) -> Option<Overlay> {
    has_key(config).then(|| {
        let orchestrated = is_orchestrated(config);
        let mut allow = ALLOW.to_vec();
        let mut ask_remove = Vec::new();
        let mut ask = ASK.to_vec();
        if orchestrated {
            allow.push(ISSUE_CREATE);
            allow.push(MERGE);
            allow.extend(DIRECTOR_ALLOW);
            ask.extend(DIRECTOR_ASK);
            ask_remove.push(ISSUE_CREATE);
        }
        Overlay {
            ask_remove,
            allow,
            ask,
            deny: DENY.to_vec(),
        }
    })
}

fn add(list: &mut Vec<JsValue>, rules: &[&str]) {
    for rule in rules {
        let present = list.iter().any(
            |item| matches!(item, JsValue::String(text) if text.to_rust().as_deref() == Some(rule)),
        );
        if !present {
            list.push(JsValue::string(rule));
        }
    }
}

/// Appends the overlay of `config` to the three rule lists the shared collector produced. Without
/// the key the lists are left as they are.
pub fn apply(
    config: &JsValue,
    allow: &mut Vec<JsValue>,
    ask: &mut Vec<JsValue>,
    deny: &mut Vec<JsValue>,
) {
    if let Some(overlay) = permission_overlay(config) {
        add(allow, &overlay.allow);
        ask.retain(|item| {
            !matches!(item, JsValue::String(text)
                if overlay.ask_remove.iter().any(|rule| text.to_rust().as_deref() == Some(*rule)))
        });
        add(ask, &overlay.ask);
        add(deny, &overlay.deny);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> JsValue {
        crate::js_json::parse(text).unwrap_or(JsValue::Undefined)
    }

    #[test]
    fn autonomy_overlay_is_absent_without_the_key() {
        assert_eq!(permission_overlay(&config("{}")), None);
        assert_eq!(permission_overlay(&config(r#"{"autonomy":null}"#)), None);
        let (mut allow, mut ask, mut deny) = (Vec::new(), Vec::new(), Vec::new());
        apply(&config(r#"{"sdd":{}}"#), &mut allow, &mut ask, &mut deny);
        assert!(allow.is_empty() && ask.is_empty() && deny.is_empty());
    }

    #[test]
    fn autonomy_overlay_with_the_key_adds_store_deny_consent_asks_and_status_allow() {
        for mode in ["off", "routine", "orchestrated"] {
            let overlay =
                permission_overlay(&config(&format!(r#"{{"autonomy":{{"mode":"{mode}"}}}}"#)))
                    .unwrap_or_else(|| Overlay {
                        allow: vec![],
                        ask: vec![],
                        deny: vec![],
                        ask_remove: vec![],
                    });
            assert!(overlay.deny.contains(&"Edit(~/.navori/autonomy/**)"));
            assert!(overlay.deny.contains(&"Write(~/.navori/autonomy/**)"));
            assert!(overlay.ask.contains(&"Bash(navori autonomy consent*)"));
            assert!(overlay.ask.contains(&"Edit(/.navori/flight-rules.json)"));
            assert!(overlay.ask.contains(&"Write(/navori.config.json)"));
            assert!(overlay.ask.contains(&"Bash(gh pr merge*)"));
            let orchestrated = mode == "orchestrated";
            assert_eq!(overlay.allow.contains(&ISSUE_CREATE), orchestrated);
            assert_eq!(overlay.allow.contains(&MERGE), orchestrated);
            for rule in DIRECTOR_ALLOW {
                assert_eq!(overlay.allow.contains(&rule), orchestrated, "{mode} {rule}");
            }
            assert!(!overlay.allow.contains(&"Bash(navori director:*)"));
            for rule in DIRECTOR_ASK {
                assert_eq!(overlay.ask.contains(&rule), orchestrated, "{mode} {rule}");
            }
            assert_eq!(overlay.ask_remove.contains(&ISSUE_CREATE), orchestrated);
            assert!(overlay.allow.contains(&"Bash(navori autonomy status*)"));
        }
    }

    #[test]
    fn autonomy_overlay_apply_is_idempotent_and_keeps_existing_rules() {
        let cfg = config(r#"{"autonomy":{}}"#);
        let (mut allow, mut ask, mut deny) = (
            vec![JsValue::string("Bash(ls)")],
            vec![JsValue::string("Bash(navori autonomy consent*)")],
            Vec::new(),
        );
        apply(&cfg, &mut allow, &mut ask, &mut deny);
        let once = (allow.len(), ask.len(), deny.len());
        apply(&cfg, &mut allow, &mut ask, &mut deny);
        assert_eq!(once, (allow.len(), ask.len(), deny.len()));
        assert_eq!(allow.len(), 2);
        assert_eq!(ask.len(), ASK.len());
    }

    #[test]
    fn autonomy_overlay_moves_issue_create_from_ask_to_allow_only_when_orchestrated() {
        let has = |list: &[JsValue]| {
            list.iter().any(
                |item| matches!(item, JsValue::String(t) if t.to_rust().as_deref() == Some(ISSUE_CREATE)),
            )
        };
        for (mode, moved) in [("off", false), ("routine", false), ("orchestrated", true)] {
            let (mut allow, mut deny) = (Vec::new(), Vec::new());
            let mut ask = vec![JsValue::string(ISSUE_CREATE), JsValue::string("Bash(x)")];
            let cfg = config(&format!(r#"{{"autonomy":{{"mode":"{mode}"}}}}"#));
            apply(&cfg, &mut allow, &mut ask, &mut deny);
            assert_eq!(has(&ask), !moved, "{mode}");
            assert_eq!(has(&allow), moved, "{mode}");
        }
        let (mut allow, mut deny) = (Vec::new(), Vec::new());
        let mut ask = vec![JsValue::string(ISSUE_CREATE)];
        apply(&config("{}"), &mut allow, &mut ask, &mut deny);
        assert_eq!(ask.len(), 1);
        assert!(allow.is_empty());
    }

    fn built(config_text: &str) -> String {
        use crate::render::claude_settings::build_claude_settings;
        use crate::render::harness_plan::HarnessPlan;
        let cfg = config(config_text);
        build_claude_settings(&cfg, &HarnessPlan::default(), &[])
            .ok()
            .and_then(|settings| settings.stringify(None))
            .unwrap_or_default()
    }

    fn guard_registered(config_text: &str, engine: &str) -> (bool, bool) {
        use crate::render::claude_settings::build_claude_settings;
        use crate::render::harness_plan::resolve_harness_plan;
        let cfg = config(config_text);
        let plan = resolve_harness_plan(&cfg, None, true, Some(engine));
        let in_plan = plan.hooks.iter().any(|h| h.id == "autonomy-guard");
        let settings = build_claude_settings(&cfg, &plan, &[])
            .ok()
            .and_then(|settings| settings.stringify(None))
            .unwrap_or_default();
        (in_plan, settings.contains("autonomy-guard.sh"))
    }

    #[test]
    fn autonomy_delivery_of_the_raw_config() {
        use super::super::Delivery;
        assert_eq!(delivery(&config("{}")), Delivery::Pr);
        assert_eq!(delivery(&config(r#"{"autonomy":null}"#)), Delivery::Pr);
        assert_eq!(delivery(&config(r#"{"autonomy":{}}"#)), Delivery::Pr);
        for (text, want) in [
            ("commit", Delivery::Commit),
            ("pr", Delivery::Pr),
            ("merge", Delivery::Merge),
            ("bogus", Delivery::Commit),
        ] {
            let cfg = config(&format!(r#"{{"autonomy":{{"delivery":"{text}"}}}}"#));
            assert_eq!(delivery(&cfg), want, "{text}");
        }
        assert_eq!(delivery(&config(r#"{"autonomy":[]}"#)), Delivery::Commit);
    }

    // Divergence: autonomy-guard-without-the-key
    #[test]
    fn autonomy_delivery_allow_is_conditional_and_idempotent() {
        for (text, granted) in [
            ("{}", true),
            (r#"{"autonomy":{"mode":"off"}}"#, true),
            (r#"{"autonomy":{"delivery":"pr"}}"#, true),
            (r#"{"autonomy":{"delivery":"merge"}}"#, true),
            (r#"{"autonomy":{"delivery":"commit"}}"#, false),
        ] {
            let mut allow = Vec::new();
            apply_delivery(&config(text), &mut allow);
            apply_delivery(&config(text), &mut allow);
            assert_eq!(
                allow.len(),
                if granted { DELIVERY_ALLOW.len() } else { 0 },
                "{text}"
            );
            let rendered = built(text);
            for rule in DELIVERY_ALLOW {
                assert_eq!(rendered.contains(rule), granted, "{text} {rule}");
            }
        }
    }

    // Divergence: autonomy-guard-without-the-key
    #[test]
    fn autonomy_overlay_registers_autonomy_guard_only_with_the_key_and_never_on_codex() {
        // Spec 0076 R8: without the key the guard follows the effective delivery (default `pr`).
        assert_eq!(guard_registered("{}", "claude"), (true, true));
        assert_eq!(
            guard_registered(r#"{"autonomy":{"delivery":"commit"}}"#, "claude"),
            (true, true)
        );
        assert!(!guard_registered("{}", "pi").0);
        assert!(!guard_registered("{}", "codex").0);
        let keyed = r#"{"autonomy":{"mode":"off"}}"#;
        assert_eq!(guard_registered(keyed, "claude"), (true, true));
        assert!(guard_registered(keyed, "pi").0);
        assert!(!guard_registered(keyed, "codex").0);
        assert!(!guard_registered(keyed, "cursor").0);
        let bindings = crate::render::pi_projection::active_pi_hook_bindings(&config(keyed));
        assert!(bindings.iter().any(|b| b.script == "autonomy-guard"));
        let none = crate::render::pi_projection::active_pi_hook_bindings(&config("{}"));
        assert!(!none.iter().any(|b| b.script == "autonomy-guard"));
    }

    #[test]
    fn autonomy_overlay_renders_into_claude_settings_only_with_the_key() {
        let without = built("{}");
        assert!(!without.contains("navori autonomy"));
        assert!(!without.contains(".navori/autonomy"));
        let with = built(r#"{"autonomy":{"mode":"orchestrated"}}"#);
        for rule in ASK.iter().chain(&ALLOW).chain(&DENY) {
            assert!(with.contains(rule), "missing {rule}");
        }
    }
}
