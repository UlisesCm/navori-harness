//! `config::read` outcomes that hand the invocation back to the TS (spec 0058 T9, Q4). The exact
//! acceptance and output parity against zod lives in `navori-oracle-tests/tests/config_parity.rs`.

use navori_core::config::{self, Delegate};
use navori_core::js_json::{self, JsValue};
use navori_core::render::context::Lang;

const MINIMAL: &str = r#"{"name":"my-repo","engines":["claude"],"preset":"node"}"#;

// Covers: R33
#[test]
fn every_config_the_ts_must_report_is_delegated() {
    let cases: [(&[u8], Delegate); 6] = [
        (b"{\"name\":\"a\xff\"}", Delegate::NotUtf8),
        (b"{\"name\":\"my-repo\",}", Delegate::Json),
        (b"", Delegate::Json),
        (
            br#"{"name":"my-repo","engines":["claude"],"preset":"node","harness":{"leader":true}}"#,
            Delegate::RetiredKeys,
        ),
        (
            br#"{"name":"My Repo","engines":["claude"],"preset":"node"}"#,
            Delegate::Schema,
        ),
        (
            br#"{"name":"my-repo","engines":[],"preset":"node"}"#,
            Delegate::Schema,
        ),
    ];
    for (bytes, expected) in cases {
        assert_eq!(
            config::read(bytes).err(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(bytes)
        );
    }
}

// Covers: R33
#[test]
fn text_the_rust_parser_does_not_model_is_delegated_not_guessed() {
    // JS accepts these; Rust declines them, which only costs a delegation.
    for text in [
        r#"{"name":"my-repo","engines":["claude"],"preset":"node","x":"\ud800"}"#,
        r#"{"name":"my-repo","engines":["claude"],"preset":"node","x":1e400}"#,
        r#"{"name":"my-repo","engines":["claude"],"preset":"node","__proto__":{}}"#,
    ] {
        assert_eq!(
            config::read(text.as_bytes()).err(),
            Some(Delegate::Json),
            "{text}"
        );
    }
}

// Covers: R32, R34
#[test]
fn a_leading_bom_is_ignored_and_defaults_are_filled() {
    let with_bom = format!("\u{feff}{MINIMAL}");
    let config = config::read(with_bom.as_bytes()).map_err(|e| format!("{e:?}"));
    let Ok(config) = config else {
        panic!("minimal config rejected: {config:?}");
    };
    assert_eq!(config.lang(), Lang::Es);
    assert_eq!(config.harness_version(), None);
    assert!(config.warnings.is_empty());
    let JsValue::Object(data) = &config.data else {
        panic!("config data is not an object");
    };
    assert_eq!(data.get("branchBase"), Some(&JsValue::string("main")));
    assert_eq!(
        data.get("commits"),
        Some(&JsValue::string("conventional-es"))
    );
}

fn with_claude_plugins(value: &str) -> String {
    format!(r#"{{"name":"my-repo","engines":["claude"],"preset":"node","claudePlugins":{value}}}"#)
}

// Covers: R33
#[test]
fn claude_plugins_accepts_ids_with_boolean_values_like_the_ts_schema() {
    for value in ["{}", r#"{"b@m":true,"a@m":false}"#, r#"{"x-y.z@mkt":true}"#] {
        assert!(
            config::read(with_claude_plugins(value).as_bytes()).is_ok(),
            "{value}"
        );
    }
}

// Covers: R33
#[test]
fn claude_plugins_rejects_bad_ids_and_non_boolean_values() {
    for value in [
        r#"{"noat":true}"#,
        r#"{"a@b@c":true}"#,
        r#"{"@m":true}"#,
        r#"{"p@":true}"#,
        r#"{"a b@m":true}"#,
        r#"{"a@m":"yes"}"#,
        r#"{"a@m":1}"#,
        r#"{"a@m":null}"#,
        "[]",
        r#""a@m""#,
        "null",
    ] {
        assert_eq!(
            config::read(with_claude_plugins(value).as_bytes()).err(),
            Some(Delegate::Schema),
            "{value}"
        );
    }
}

// Covers: R33
#[test]
fn claude_plugins_ids_follow_js_whitespace_not_unicode_whitespace() {
    // JS `\s` includes U+FEFF, U+00A0 and U+2028, but not U+0085 or U+180E.
    for value in [
        r#"{"a\ufeff@m":true}"#,
        r#"{"a\u00a0@m":true}"#,
        r#"{"a\u2028@m":true}"#,
        r#"{"a@m\u00a0":true}"#,
    ] {
        assert_eq!(
            config::read(with_claude_plugins(value).as_bytes()).err(),
            Some(Delegate::Schema),
            "{value}"
        );
    }
    for value in [r#"{"a\u0085@m":true}"#, r#"{"a\u180e@m":false}"#] {
        assert!(
            config::read(with_claude_plugins(value).as_bytes()).is_ok(),
            "{value}"
        );
    }
}

fn parsed(text: &str) -> JsValue {
    js_json::parse(text).unwrap_or_else(|| panic!("not JSON: {text}"))
}

fn member(value: &JsValue, key: &str) -> Option<JsValue> {
    match value {
        JsValue::Object(object) => object.get(key).cloned(),
        _ => None,
    }
}

/// Values for the retired `audit` key: the valid ones and everything the old schema rejected.
const RETIRED_AUDIT_VALUES: [&str; 11] = [
    r#"{"mode":"opt-in"}"#,
    r#"{"mode":"always"}"#,
    r#"{"mode":"never"}"#,
    r#"{"mode":true,"extra":[1,2,{"a":null}]}"#,
    r#"{"unknown":"x"}"#,
    "{}",
    r#""always""#,
    "42",
    "null",
    "true",
    "[1]",
];

// Covers: R32, R33
#[test]
fn config_loads_any_value_of_the_retired_audit_key_without_a_warning() {
    for value in RETIRED_AUDIT_VALUES {
        let text =
            format!(r#"{{"name":"my-repo","engines":["claude"],"preset":"node","audit":{value}}}"#);
        let config = config::read(text.as_bytes()).unwrap_or_else(|e| panic!("{value}: {e:?}"));
        assert!(config.warnings.is_empty(), "{value}: {:?}", config.warnings);
        assert_eq!(
            member(&config.data, "audit"),
            Some(parsed(value)),
            "{value}"
        );
    }
}

// Covers: R32, R33
#[test]
fn config_loads_any_value_of_the_retired_hooks_audit_mode_without_a_warning() {
    for value in ["true", "false", r#""yes""#, "0", "null", "{}", "[true]"] {
        let text = format!(
            r#"{{"name":"my-repo","engines":["claude"],"preset":"node","hooks":{{"modelAdvisor":true,"auditMode":{value}}}}}"#
        );
        let config = config::read(text.as_bytes()).unwrap_or_else(|e| panic!("{value}: {e:?}"));
        assert!(config.warnings.is_empty(), "{value}: {:?}", config.warnings);
        let hooks = member(&config.data, "hooks");
        assert_eq!(
            hooks.as_ref().and_then(|h| member(h, "auditMode")),
            Some(parsed(value)),
            "{value}"
        );
    }
}

// Covers: R32, R34
#[test]
fn config_never_injects_the_retired_audit_keys() {
    let text =
        r#"{"name":"my-repo","engines":["claude"],"preset":"node","hooks":{"modelAdvisor":true}}"#;
    let config = config::read(text.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(member(&config.data, "audit"), None);
    let hooks = member(&config.data, "hooks");
    assert_eq!(hooks.as_ref().and_then(|h| member(h, "auditMode")), None);
    let JsValue::Object(input) = parsed(text) else {
        panic!("not an object");
    };
    let written = config::write_config(&input).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(!written.contains("audit"), "{written}");
}

// Covers: R14
#[test]
fn config_write_keeps_an_existing_retired_audit_key_as_it_was() {
    for value in RETIRED_AUDIT_VALUES {
        let text = format!(
            r#"{{"name":"my-repo","engines":["claude"],"preset":"node","audit":{value},"hooks":{{"auditMode":"x"}}}}"#
        );
        let JsValue::Object(input) = parsed(&text) else {
            panic!("not an object");
        };
        let written = config::write_config(&input).unwrap_or_else(|e| panic!("{value}: {e:?}"));
        let again = parsed(&written);
        assert_eq!(member(&again, "audit"), Some(parsed(value)), "{value}");
        assert_eq!(
            member(&again, "hooks").and_then(|h| member(&h, "auditMode")),
            Some(JsValue::string("x")),
            "{value}"
        );
        // The value is written as `JSON.stringify(_, null, 2)` writes it at that depth.
        let pretty = parsed(value)
            .stringify(Some(2))
            .unwrap_or_default()
            .replace('\n', "\n  ");
        assert!(
            written.contains(&format!("\"audit\": {pretty}")),
            "{value}: {written}"
        );
    }
}

// Covers: R32
#[test]
fn the_retired_audit_keys_no_longer_plan_or_register_anything() {
    use navori_core::render::claude_settings::build_claude_settings;
    use navori_core::render::harness_plan::resolve_harness_plan;
    for text in [
        r#"{"audit":{"mode":"always"}}"#,
        r#"{"hooks":{"auditMode":true}}"#,
        r#"{"audit":{"mode":"always"},"hooks":{"auditMode":true}}"#,
    ] {
        let config = parsed(text);
        let plan = resolve_harness_plan(&config, None, true, Some("claude"));
        assert!(
            plan.hooks.iter().all(|h| !h.id.starts_with("audit-")),
            "{text}"
        );
        let settings = build_claude_settings(&config, &plan, &[]);
        let rendered = settings
            .map(|s| s.stringify(Some(2)).unwrap_or_default())
            .unwrap_or_default();
        assert!(!rendered.contains("audit-mode"), "{text}: {rendered}");
        assert!(!rendered.contains("navori audit"), "{text}: {rendered}");
        assert!(!rendered.contains("OTEL"), "{text}: {rendered}");
    }
}

// Covers: R32
#[test]
fn the_deprecated_harness_codex_integration_key_loads_but_plans_nothing() {
    use navori_core::render::codex_hooks::resolve_codex_hooks;
    use navori_core::render::harness_plan::resolve_harness_plan;
    for value in ["true", "false"] {
        let text = format!(
            r#"{{"name":"my-repo","engines":["codex"],"preset":"node","harness":{{"codexIntegration":{value}}}}}"#
        );
        let config = config::read(text.as_bytes()).unwrap_or_else(|e| panic!("{value}: {e:?}"));
        assert!(config.warnings.is_empty(), "{value}: {:?}", config.warnings);
        let harness = member(&config.data, "harness");
        assert_eq!(
            harness.as_ref().and_then(|h| member(h, "codexIntegration")),
            Some(parsed(value)),
            "{value}"
        );
        // No `model-advisor` script and no `codex-pretool-profile` row, whatever the value.
        let plan = resolve_harness_plan(&config.data, None, true, Some("codex"));
        assert!(
            plan.hooks.iter().all(|h| h.id != "model-advisor"),
            "{value}"
        );
        let hooks = resolve_codex_hooks(&config.data, &[]).unwrap_or_default();
        assert!(
            hooks
                .iter()
                .all(|h| h.args.as_deref() != Some("codex-pretool-profile")),
            "{value}"
        );
        assert!(hooks.iter().all(|h| h.script != "model-advisor"), "{value}");
    }
}

#[test]
fn platforms_accepts_the_three_oses_and_rejects_an_unknown_one() -> Result<(), Delegate> {
    let with = |value: &str| {
        format!(
            r#"{{"name":"my-repo","engines":["claude"],"preset":"node","project":{{"platforms":{value}}}}}"#
        )
    };
    let config = config::read(with(r#"["linux","win32"]"#).as_bytes())?;
    assert_eq!(config.platforms(), ["linux", "win32"]);
    assert!(config.win32());
    let none = config::read(MINIMAL.as_bytes())?;
    assert!(none.platforms().is_empty() && !none.win32());
    assert_eq!(
        config::read(with(r#"["beos"]"#).as_bytes()).err(),
        Some(Delegate::Schema)
    );
    Ok(())
}
