//! `permissions.allow` / `permissions.ask` of the project (#2129) in the rendered settings: born
//! after the pinned TS, so the behaviour is pinned here (the parity tests never generate the keys).

use std::error::Error;

use navori_core::js_json::{self, JsValue};
use navori_core::render::claude_settings::{build_claude_settings, collect_shell_permission_rules};
use navori_core::render::harness_plan::HarnessPlan;

type Check = Result<(), Box<dyn Error>>;

fn texts(items: &[JsValue]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            JsValue::String(text) => text.to_rust(),
            _ => None,
        })
        .collect()
}

/// `permissions.<list>` of the settings built for `config`.
fn list(config: &str, name: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let config = js_json::parse(config).ok_or("config")?;
    let built =
        build_claude_settings(&config, &HarnessPlan::default(), &[]).map_err(|_| "settings")?;
    let JsValue::Object(settings) = built else {
        return Err("settings is not an object".into());
    };
    let Some(JsValue::Object(permissions)) = settings.get("permissions") else {
        return Err("no permissions".into());
    };
    let Some(JsValue::Array(rules)) = permissions.get(name) else {
        return Err("no list".into());
    };
    Ok(texts(rules))
}

#[test]
fn nothing_changes_without_the_keys_or_with_empty_lists() -> Check {
    for name in ["allow", "ask"] {
        let base = list("{}", name)?;
        assert_eq!(list(r#"{"permissions":{}}"#, name)?, base);
        assert_eq!(
            list(r#"{"permissions":{"allow":[],"ask":[]}}"#, name)?,
            base
        );
    }
    Ok(())
}

#[test]
fn valid_rules_are_appended_after_the_core_ones() -> Check {
    let gate = r#""qualityGate":{"fast":"bun run check"}"#;
    let base_allow = list(&format!("{{{gate}}}"), "allow")?;
    let cfg = format!(
        r#"{{{gate},"permissions":{{"allow":["Bash(gh pr view:*)","Bash(git worktree:*)"],"ask":["Bash(git merge:*)"]}}}}"#
    );
    let allow = list(&cfg, "allow")?;
    assert_eq!(allow[..base_allow.len()], base_allow[..]);
    assert_eq!(
        allow[base_allow.len()..],
        ["Bash(gh pr view:*)", "Bash(git worktree:*)"].map(String::from)
    );
    assert!(list(&cfg, "ask")?.contains(&"Bash(git merge:*)".to_owned()));
    Ok(())
}

#[test]
fn a_clashing_rule_is_never_emitted() -> Check {
    let cfg = r#"{"permissions":{"allow":["Bash(gh pr merge *)","Bash(ls:*)"],"ask":["Write(~/.navori/autonomy/**)"]}}"#;
    let allow = list(cfg, "allow")?;
    assert!(allow.contains(&"Bash(ls:*)".to_owned()));
    assert!(!allow.contains(&"Bash(gh pr merge *)".to_owned()));
    assert!(!list(cfg, "ask")?.contains(&"Write(~/.navori/autonomy/**)".to_owned()));
    Ok(())
}

#[test]
fn the_shared_collector_carries_the_user_ask_for_codex_and_pi() -> Check {
    let config =
        js_json::parse(r#"{"permissions":{"allow":["Bash(ls:*)"],"ask":["Bash(git merge:*)"]}}"#)
            .ok_or("config")?;
    let rules = collect_shell_permission_rules(&config, &[]).map_err(|_| "rules")?;
    assert!(texts(&rules.ask).contains(&"Bash(git merge:*)".to_owned()));
    Ok(())
}

#[test]
fn a_user_ask_survives_the_orchestrated_overlay() -> Check {
    let rule = "Bash(gh issue create:*)".to_owned();
    let orchestrated = r#"{"autonomy":{"mode":"orchestrated"}"#;
    // The shared collector plus the overlay is what Pi renders from.
    let ask_of = |config: String| -> Result<Vec<String>, Box<dyn Error>> {
        let config = js_json::parse(&config).ok_or("config")?;
        let mut rules = collect_shell_permission_rules(&config, &[]).map_err(|_| "rules")?;
        navori_core::autonomy::overlay::apply(
            &config,
            &mut rules.allow,
            &mut rules.ask,
            &mut rules.deny,
        );
        Ok(texts(&rules.ask))
    };
    assert!(!ask_of(format!("{orchestrated}}}"))?.contains(&rule));
    assert!(
        ask_of(format!(
            r#"{orchestrated},"permissions":{{"ask":["{rule}"]}}}}"#
        ))?
        .contains(&rule)
    );
    Ok(())
}
