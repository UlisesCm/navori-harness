//! `scanModelProfileProvenance(config, cwd)` (`lib/assets/model-profile.ts`), as the JSON value
//! `doctor --json` prints under `modelProfileProvenance`.
//!
//! Core-subagent values projected from the config, never read from a host: Claude rows hold the
//! tier and effort as configured, Codex rows come from [`codex_profile_rows`] (the catalog, the
//! native files and the per-name overrides) plus the catalog evidence. Rows follow `config.engines`
//! order; any other engine has none.

use std::path::Path;

use crate::config::Config;
use crate::diagnose::codex_health::codex_profile_rows;
use crate::diagnose::health::{Unmodeled, configured_engines};
use crate::js_json::{JsObject, JsValue};
use crate::process::Env;
use crate::render::codex_catalog::inspect_codex_catalog;
use crate::render::codex_profile::{ProfileRow, ProfileRowOrigin, ProfileValue};
use crate::render::harness_plan::{ROSTER_AGENTS, is_agent_enabled};

fn text(text: &str) -> JsValue {
    JsValue::string(text)
}

fn nullable(value: Option<&str>) -> JsValue {
    value.map_or(JsValue::Null, text)
}

fn object(entries: Vec<(&str, JsValue)>) -> JsValue {
    let mut out = JsObject::new();
    for (key, value) in entries {
        out.insert(key, value);
    }
    JsValue::Object(out)
}

fn strings(items: &[String]) -> JsValue {
    JsValue::Array(items.iter().map(|item| text(item)).collect())
}

/// `config.<section>?.<key>` as a non-empty string (a tier or an effort).
fn configured(config: &Config, section: &str, key: &str) -> Option<String> {
    let JsValue::Object(root) = &config.data else {
        return None;
    };
    let Some(JsValue::Object(section)) = root.get(section) else {
        return None;
    };
    match section.get(key) {
        Some(JsValue::String(value)) => value.to_rust().filter(|value| !value.is_empty()),
        _ => None,
    }
}

/// A Claude row's `model` / `effort`: the value as configured, or inherited.
fn claude_value(value: Option<&str>) -> JsValue {
    object(vec![
        ("configured", nullable(value)),
        (
            "origin",
            text(if value.is_some() {
                "explicit"
            } else {
                "inherited"
            }),
        ),
        ("wouldRender", nullable(value)),
        ("effectiveObserved", JsValue::Null),
    ])
}

/// A Codex row's `model` / `effort`, with `mapping` and `source` when the model was resolved.
fn codex_value(value: &ProfileValue) -> JsValue {
    let mut out = JsObject::new();
    out.insert("configured", nullable(value.configured.as_deref()));
    out.insert("origin", text(value.origin.as_str()));
    out.insert("wouldRender", nullable(value.would_render.as_deref()));
    out.insert("effectiveObserved", JsValue::Null);
    if let Some(configured) = value.configured_mapping {
        out.insert(
            "mapping",
            text(if configured { "configured" } else { "built-in" }),
        );
    }
    if let Some(source) = value.source {
        out.insert("source", text(source.as_str()));
    }
    JsValue::Object(out)
}

fn codex_row(row: &ProfileRow, catalog: &JsValue) -> JsValue {
    let main = row.origin == ProfileRowOrigin::Main;
    let origin = match row.origin {
        ProfileRowOrigin::Main => "main",
        ProfileRowOrigin::Core => "core",
        ProfileRowOrigin::Extra => "extra",
        ProfileRowOrigin::Local => "local",
    };
    let rendered = row
        .rendered
        .as_ref()
        .map_or(JsValue::Null, |(model, effort)| {
            object(vec![
                ("model", nullable(model.as_deref())),
                ("effort", nullable(effort.as_deref())),
            ])
        });
    object(vec![
        ("engine", text("codex")),
        ("agent", text(&row.native_name)),
        ("nativeName", text(&row.native_name)),
        ("role", nullable(row.role.as_deref())),
        ("scope", text(if main { "principal" } else { "subagent" })),
        ("origin", text(origin)),
        ("path", text(&row.path)),
        ("hostOwned", JsValue::Bool(main)),
        ("model", codex_value(&row.model)),
        ("effort", codex_value(&row.effort)),
        ("diagnostics", strings(&row.diagnostics)),
        ("rendered", rendered),
        ("catalog", catalog.clone()),
        (
            "application",
            object(vec![
                ("status", text("pending")),
                (
                    "remedy",
                    text(
                        "Start a new native Codex context with the requested project profile; verify model and effort support in that host.",
                    ),
                ),
            ]),
        ),
        ("observed", JsValue::Null),
    ])
}

/// `scanModelProfileProvenance`: the rows of the `claude` and `codex` engines, in config order.
///
/// # Errors
/// [`Unmodeled`] where a Codex scan the TS survives cannot be reproduced (see
/// [`codex_profile_rows`]) or `engines` is not a list of strings.
pub fn scan_model_profile_provenance(
    cwd: &Path,
    config: &Config,
    env: &Env,
) -> Result<JsValue, Unmodeled> {
    let mut rows = Vec::new();
    for engine in configured_engines(&config.data).ok_or(Unmodeled)? {
        match engine.as_str() {
            "claude" => {
                for agent in &ROSTER_AGENTS {
                    // The main thread embodies the orchestrator: no spawned agent model.
                    if agent.id == "orchestrator"
                        || !is_agent_enabled(&config.data, agent.harness_key)
                    {
                        continue;
                    }
                    let tier = configured(config, "models", agent.harness_key);
                    let effort = configured(config, "effort", agent.harness_key);
                    rows.push(object(vec![
                        ("engine", text("claude")),
                        ("agent", text(agent.id)),
                        ("model", claude_value(tier.as_deref())),
                        ("effort", claude_value(effort.as_deref())),
                    ]));
                }
            }
            "codex" => {
                let (profiles, catalog) = codex_profile_rows(cwd, config, env)?;
                let evidence = inspect_codex_catalog(catalog.as_deref().map(Path::new))
                    .map_err(|_| Unmodeled)?;
                let catalog = object(vec![
                    ("status", text(evidence.status)),
                    ("slugs", strings(&evidence.slugs)),
                    ("diagnostics", strings(&evidence.diagnostics)),
                ]);
                rows.extend(profiles.iter().map(|row| codex_row(row, &catalog)));
            }
            _ => {}
        }
    }
    Ok(JsValue::Array(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json;

    fn config(json: &str) -> Config {
        Config {
            data: js_json::parse(json).unwrap_or(JsValue::Null),
            warnings: Vec::new(),
        }
    }

    // Covers: R73
    #[test]
    fn claude_rows_skip_the_orchestrator_and_disabled_agents() {
        let cfg = config(
            r#"{"engines":["claude"],"preset":"custom","models":{"implementer":"sonnet"},"effort":{"implementer":"medium"},"harness":{"reviewer":false}}"#,
        );
        let value = scan_model_profile_provenance(Path::new("/nonexistent"), &cfg, &[])
            .map(|v| v.stringify(None).unwrap_or_default());
        let text = value.unwrap_or_default();
        assert!(text.starts_with(r#"[{"engine":"claude","agent":"implementer","model":{"configured":"sonnet","origin":"explicit","wouldRender":"sonnet","effectiveObserved":null},"effort":{"configured":"medium","origin":"explicit","wouldRender":"medium","effectiveObserved":null}}"#), "{text}");
        assert!(!text.contains(r#""agent":"orchestrator""#));
        assert!(!text.contains(r#""agent":"reviewer""#));
        // The scribe is off unless the repo opts in; architect is always on.
        assert!(!text.contains(r#""agent":"scribe""#));
        assert!(
            text.contains(r#""agent":"architect","model":{"configured":null,"origin":"inherited""#)
        );
    }

    // Covers: R73
    #[test]
    fn engines_other_than_claude_and_codex_have_no_rows() {
        let cfg = config(r#"{"engines":["cursor","agents-md"],"preset":"custom"}"#);
        let rows = scan_model_profile_provenance(Path::new("/nonexistent"), &cfg, &[]);
        assert_eq!(rows, Ok(JsValue::Array(Vec::new())));
    }
}
