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

/// Under `mode: orchestrated` the director's read-only commands, its writers (`log`, `report`,
/// `queue add`) and `navori worktree reclaim` run without a question (Claude Code only: Pi takes
/// file rules alone and Codex never calls the overlay). Accepted limit (spec 0082 R4): a subagent
/// shares the director's session id, so the only barrier against it is the autonomy guard, which
/// refuses these commands by `agent_id`; a subagent that evades the hook on purpose is outside the
/// guarantee, and so is a host that stops sending `agent_id` (doctor only warns when the `claude`
/// on PATH is older than 2.1.69; other machines and IDE hosts are not checked, issue #2167). `queue resolve` and `release` keep asking (they also check for a terminal
/// themselves), and `ask` wins over `allow`.
const DIRECTOR_ALLOW: [&str; 7] = [
    "Bash(navori director status*)",
    "Bash(navori director inbox*)",
    "Bash(navori director verify*)",
    "Bash(navori director log*)",
    "Bash(navori director report*)",
    "Bash(navori director queue add*)",
    "Bash(navori worktree reclaim*)",
];
const PI_KEPT_ASK: [&str; 3] = [
    "Bash(navori director log*)",
    "Bash(navori director queue add*)",
    "Bash(navori director report*)",
];
const DIRECTOR_ASK: [&str; 2] = [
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

/// Pi has no host permission engine: its `guard-destructive` hook asks for what the rendered `ask`
/// list names and ignores `allow`. The writers the overlay moves to `allow` for Claude Code (spec
/// 0082 R4) must keep asking there, so Pi's list gets them back, just before `queue resolve` where
/// they stood. Nothing changes without `mode: orchestrated`.
pub(crate) fn keep_pi_writers_asking(config: &JsValue, ask: &mut Vec<JsValue>) {
    if permission_overlay(config).is_none() || !is_orchestrated(config) {
        return;
    }
    let at = ask
        .iter()
        .position(|item| {
            matches!(item, JsValue::String(text)
                if text.to_rust().as_deref() == Some("Bash(navori director queue resolve*)"))
        })
        .unwrap_or(ask.len());
    for (offset, rule) in PI_KEPT_ASK.iter().enumerate() {
        let present = ask.iter().any(
            |item| matches!(item, JsValue::String(text) if text.to_rust().as_deref() == Some(*rule)),
        );
        if !present {
            ask.insert(at + offset, JsValue::string(rule));
        }
    }
}

/// The doctrine's `ask` rules, whether or not the project declares `autonomy`: a project rule
/// may never loosen them.
pub(crate) fn doctrine_ask() -> impl Iterator<Item = &'static str> {
    ASK.into_iter().chain(DIRECTOR_ASK)
}

/// The doctrine's `deny` rules (see [`doctrine_ask`]).
pub(crate) fn doctrine_deny() -> impl Iterator<Item = &'static str> {
    DENY.into_iter()
}

/// Drops the overlay's `ask_remove` rules from `ask`, except a rule the project itself lists in
/// `permissions.ask` (its own choice, not the core's). Also used on the merged `ask`, which holds
/// the core base's rules the collected list never had.
fn remove_asks(config: &JsValue, overlay: &Overlay, ask: &mut Vec<JsValue>) {
    let user_ask = crate::render::project_permissions::user_ask(config);
    ask.retain(|item| {
        !matches!(item, JsValue::String(text)
        if overlay.ask_remove.iter().any(|rule| {
            text.to_rust().as_deref() == Some(*rule)
                && !user_ask.iter().any(|own| own == rule)
        }))
    });
}

/// Applies the overlay's `ask_remove` to the merged settings' `permissions.ask`.
pub(crate) fn remove_merged_asks(config: &JsValue, settings: &mut crate::js_json::JsObject) {
    let Some(overlay) = permission_overlay(config) else {
        return;
    };
    if let Some(JsValue::Object(perms)) = settings.get_mut("permissions")
        && let Some(JsValue::Array(ask)) = perms.get_mut("ask")
    {
        remove_asks(config, &overlay, ask);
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
        remove_asks(config, &overlay, ask);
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
    fn autonomy_overlay_orchestrated_allows_writers_and_reclaim_but_asks_resolve_and_release() {
        let allowed = [
            "Bash(navori director log*)",
            "Bash(navori director report*)",
            "Bash(navori director queue add*)",
            "Bash(navori worktree reclaim*)",
        ];
        let asked = [
            "Bash(navori director queue resolve*)",
            "Bash(navori director release*)",
        ];
        let orch = permission_overlay(&config(r#"{"autonomy":{"mode":"orchestrated"}}"#))
            .map(|o| (o.allow, o.ask));
        let (allow, ask) = orch.unwrap_or_default();
        for rule in allowed {
            assert!(allow.contains(&rule) && !ask.contains(&rule), "{rule}");
            assert!(!doctrine_ask().any(|r| r == rule), "{rule}");
        }
        for rule in asked {
            assert!(ask.contains(&rule) && !allow.contains(&rule), "{rule}");
            assert!(doctrine_ask().any(|r| r == rule), "{rule}");
        }
        let routine = permission_overlay(&config(r#"{"autonomy":{"mode":"routine"}}"#))
            .map(|o| o.allow)
            .unwrap_or_default();
        assert!(allowed.iter().all(|rule| !routine.contains(rule)));
    }

    #[test]
    fn pi_keeps_asking_for_the_writers_only_when_orchestrated() {
        let ask_of = |text: &str| {
            let cfg = config(text);
            let (mut allow, mut ask, mut deny) = (Vec::new(), Vec::new(), Vec::new());
            apply(&cfg, &mut allow, &mut ask, &mut deny);
            keep_pi_writers_asking(&cfg, &mut ask);
            ask.iter()
                .filter_map(|i| match i {
                    JsValue::String(t) => t.to_rust(),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let orch = ask_of(r#"{"autonomy":{"mode":"orchestrated"}}"#);
        let at = |rule: &str| orch.iter().position(|r| r == rule);
        for rule in PI_KEPT_ASK {
            assert!(
                at(rule) < at("Bash(navori director queue resolve*)"),
                "{rule}"
            );
            assert!(at(rule).is_some(), "{rule}");
        }
        assert!(!orch.iter().any(|r| r == "Bash(navori worktree reclaim*)"));
        let routine = ask_of(r#"{"autonomy":{"mode":"routine"}}"#);
        assert!(
            PI_KEPT_ASK
                .iter()
                .all(|rule| !routine.iter().any(|r| r == rule))
        );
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

    #[test]
    fn autonomy_overlay_keeps_a_user_ask_for_issue_create() {
        let (mut allow, mut deny) = (Vec::new(), Vec::new());
        let mut ask = vec![JsValue::string(ISSUE_CREATE)];
        let cfg = config(
            r#"{"autonomy":{"mode":"orchestrated"},"permissions":{"ask":["Bash(gh issue create:*)"]}}"#,
        );
        apply(&cfg, &mut allow, &mut ask, &mut deny);
        assert_eq!(ask.first(), Some(&JsValue::string(ISSUE_CREATE)));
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
    fn autonomy_overlay_registers_autonomy_guard_only_with_the_key_and_never_on_codex() {
        assert_eq!(guard_registered("{}", "claude"), (false, false));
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

    fn rules(config_text: &str, list: &str) -> Vec<String> {
        let parsed = crate::js_json::parse(&built(config_text)).unwrap_or(JsValue::Undefined);
        let JsValue::Object(root) = parsed else {
            return Vec::new();
        };
        let Some(JsValue::Object(perms)) = root.get("permissions") else {
            return Vec::new();
        };
        match perms.get(list) {
            Some(JsValue::Array(items)) => items
                .iter()
                .filter_map(|i| match i {
                    JsValue::String(t) => t.to_rust(),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn autonomy_overlay_removes_the_base_issue_create_ask_when_orchestrated() {
        let orch = r#"{"autonomy":{"mode":"orchestrated"}}"#;
        assert!(!rules(orch, "ask").iter().any(|r| r == ISSUE_CREATE));
        assert!(rules(orch, "allow").iter().any(|r| r == ISSUE_CREATE));
        for text in ["{}", r#"{"autonomy":{"mode":"routine"}}"#] {
            assert!(
                rules(text, "ask").iter().any(|r| r == ISSUE_CREATE),
                "{text}"
            );
        }
        let own = r#"{"autonomy":{"mode":"orchestrated"},"permissions":{"ask":["Bash(gh issue create:*)"]}}"#;
        assert!(rules(own, "ask").iter().any(|r| r == ISSUE_CREATE));
    }
}
