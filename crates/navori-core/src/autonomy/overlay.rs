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
const ASK: [&str; 5] = [
    "Bash(navori autonomy consent*)",
    "Edit(/.navori/flight-rules.json)",
    "Write(/.navori/flight-rules.json)",
    "Edit(/navori.config.json)",
    "Write(/navori.config.json)",
];

/// Allow: reading the effective level.
const ALLOW: [&str; 1] = ["Bash(navori autonomy status*)"];

/// The rules the overlay adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlay {
    /// Rules added to `allow`.
    pub allow: Vec<&'static str>,
    /// Rules added to `ask`.
    pub ask: Vec<&'static str>,
    /// Rules added to `deny`.
    pub deny: Vec<&'static str>,
}

/// Whether the (raw, project) config declares the `autonomy` key.
fn has_key(config: &JsValue) -> bool {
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
    has_key(config).then(|| Overlay {
        allow: ALLOW.to_vec(),
        ask: ASK.to_vec(),
        deny: DENY.to_vec(),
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
                    });
            assert!(overlay.deny.contains(&"Edit(~/.navori/autonomy/**)"));
            assert!(overlay.deny.contains(&"Write(~/.navori/autonomy/**)"));
            assert!(overlay.ask.contains(&"Bash(navori autonomy consent*)"));
            assert!(overlay.ask.contains(&"Edit(/.navori/flight-rules.json)"));
            assert!(overlay.ask.contains(&"Write(/navori.config.json)"));
            assert_eq!(overlay.allow, ["Bash(navori autonomy status*)"]);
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

    fn built(config_text: &str) -> String {
        use crate::render::claude_settings::build_claude_settings;
        use crate::render::harness_plan::HarnessPlan;
        let cfg = config(config_text);
        build_claude_settings(&cfg, &HarnessPlan::default(), &[])
            .ok()
            .and_then(|settings| settings.stringify(None))
            .unwrap_or_default()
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
