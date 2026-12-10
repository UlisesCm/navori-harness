//! `permissions.denySecretReads` in the Claude settings: born after the pinned TS, so the behaviour
//! is pinned here instead of by the oracle (the parity tests never generate the key).

use std::error::Error;

use navori_core::js_json::{self, JsValue};
use navori_core::render::claude_settings::build_claude_settings;
use navori_core::render::harness_plan::HarnessPlan;

type Check = Result<(), Box<dyn Error>>;

const RULES: [&str; 5] = [
    "Read(**/.env)",
    "Read(**/.env.*)",
    "Read(!**/.env.example)",
    "Read(!**/.env.sample)",
    "Read(!**/.env.template)",
];

/// `permissions.deny` of the settings built for `config`.
fn deny(config: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let config = js_json::parse(config).ok_or("config")?;
    let built =
        build_claude_settings(&config, &HarnessPlan::default(), &[]).map_err(|_| "settings")?;
    let JsValue::Object(settings) = built else {
        return Err("settings is not an object".into());
    };
    let Some(JsValue::Object(permissions)) = settings.get("permissions") else {
        return Err("no permissions".into());
    };
    let Some(JsValue::Array(rules)) = permissions.get("deny") else {
        return Err("no deny".into());
    };
    Ok(rules
        .iter()
        .filter_map(|rule| match rule {
            JsValue::String(text) => text.to_rust(),
            _ => None,
        })
        .collect())
}

#[test]
fn nothing_is_added_without_the_flag_or_with_it_off() -> Check {
    let base = deny("{}")?;
    assert!(base.iter().all(|rule| !rule.starts_with("Read(")));
    assert_eq!(deny(r#"{"permissions":{}}"#)?, base);
    assert_eq!(deny(r#"{"permissions":{"denySecretReads":false}}"#)?, base);
    Ok(())
}

#[test]
fn the_flag_appends_the_env_rules_and_then_the_template_carve_outs() -> Check {
    let base = deny("{}")?;
    let with = deny(r#"{"permissions":{"denySecretReads":true}}"#)?;
    // The base list is untouched and the new rules come last, in order: a `!` carve-out only
    // relaxes the `path` rules listed before it in the same list.
    assert_eq!(with[..base.len()], base[..]);
    assert_eq!(with[base.len()..], RULES.map(String::from));
    Ok(())
}
