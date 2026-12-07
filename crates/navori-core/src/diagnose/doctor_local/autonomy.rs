//! `doctor` with the `autonomy` key (spec 0073 R9): warnings only, and only when the project file
//! declares the key. Without it nothing here runs and the output is unchanged.
//!
//! [`findings`] is pure over [`Facts`]; [`scan`] gathers the facts (a read-only `gh api`, the
//! settings files, the consent and the flight rules) and never writes: a stale consent is
//! reported, not deleted.

use std::path::Path;

use serde_json::Value;

use crate::autonomy::consent::{self, State};
use crate::autonomy::flight_rules::{self, FlightRulesError};
use crate::autonomy::github::Gh;
use crate::autonomy::overlay::has_key;
use crate::config::Config;
use crate::process::{Env, ProcessRunner};
use crate::render::presets::load_preset;

/// What GitHub says about the rules of an integration branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchRules {
    /// The branch has a `required_status_checks` rule.
    HasChecks,
    /// The rules were read and none requires status checks.
    NoChecks,
    /// `gh` or the network did not answer.
    NotCheckable,
}

/// The facts the warnings are computed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The key is invalid: its message names the key path.
    pub invalid_key: Option<String>,
    /// Each integration branch with what its ruleset says.
    pub branches: Vec<(String, BranchRules)>,
    /// A layer other than the project file (a preset) declares `autonomy`.
    pub outside_project_layer: Vec<String>,
    /// User settings files with `gh issue create` in `permissions.ask`.
    pub user_issue_create_ask: Vec<String>,
    /// Settings files whose `crossSessionInbound` is `hold` or `refuse`, with the value.
    pub cross_session_inbound: Vec<(String, String)>,
    /// The consent is stale: the component that no longer matches.
    pub stale_consent: Option<&'static str>,
    /// The flight rules file is missing or invalid: why.
    pub flight_rules: Option<String>,
    /// Pi is an engine and its render lacks the autonomy guard or the file lane: why.
    pub pi_lane: Option<String>,
}

/// One warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The `autonomy` key is invalid.
    InvalidKey(String),
    /// The integration branch has no ruleset requiring status checks.
    NoStatusChecks(String),
    /// The ruleset of the integration branch cannot be read.
    NotCheckable(String),
    /// A layer other than the project file declares `autonomy` (it is ignored).
    OutsideProjectLayer(String),
    /// A user-scope `ask` rule keeps `gh issue create` asking (rules from all scopes combine).
    UserIssueCreateAsk(String),
    /// `crossSessionInbound` holds or refuses the director's reports.
    CrossSessionInbound(String, String),
    /// The consent is stale, naming the component.
    StaleConsent(&'static str),
    /// The flight rules are missing or invalid.
    FlightRules(String),
    /// Pi's render lacks the autonomy guard or the Edit/Write lane.
    PiLane(String),
}

/// The warnings of `facts`, in a fixed order.
#[must_use]
pub fn findings(facts: &Facts) -> Vec<Finding> {
    let mut out = Vec::new();
    out.extend(facts.invalid_key.clone().map(Finding::InvalidKey));
    for (branch, rules) in &facts.branches {
        match rules {
            BranchRules::HasChecks => {}
            BranchRules::NoChecks => out.push(Finding::NoStatusChecks(branch.clone())),
            BranchRules::NotCheckable => out.push(Finding::NotCheckable(branch.clone())),
        }
    }
    out.extend(
        facts
            .outside_project_layer
            .iter()
            .cloned()
            .map(Finding::OutsideProjectLayer),
    );
    out.extend(
        facts
            .user_issue_create_ask
            .iter()
            .cloned()
            .map(Finding::UserIssueCreateAsk),
    );
    out.extend(
        facts
            .cross_session_inbound
            .iter()
            .map(|(path, value)| Finding::CrossSessionInbound(path.clone(), value.clone())),
    );
    out.extend(facts.stale_consent.map(Finding::StaleConsent));
    out.extend(facts.flight_rules.clone().map(Finding::FlightRules));
    out.extend(facts.pi_lane.clone().map(Finding::PiLane));
    out
}

/// A token that exists only in the lane block `autonomy-file-lane.ts.in` injects.
const LANE_SENTINEL: &str = "malformed autonomy file rules";

/// Why Pi's render does not enforce the overlay (read-only), or `None` when it does.
fn pi_lane_problem(cwd: &Path) -> Option<String> {
    let pending = |what: &str| {
        Some(format!(
            "Pi {what}: render pending, run `navori render --apply` (Pi would not enforce the autonomy file rules)"
        ))
    };
    let Some(manifest) = read_json(&cwd.join(".pi/navori.json")) else {
        return pending("manifest .pi/navori.json is missing or unreadable");
    };
    let guard_rows = manifest
        .get("hooks")
        .and_then(Value::as_array)
        .map_or(0, |hooks| {
            hooks
                .iter()
                .filter(|hook| {
                    hook.get("script").and_then(Value::as_str) == Some("autonomy-guard")
                        && hook.get("on").and_then(Value::as_str) == Some("tool_call")
                        && hook
                            .get("tools")
                            .and_then(Value::as_array)
                            .is_some_and(|t| t.iter().any(|v| v.as_str() == Some("bash")))
                })
                .count()
        });
    if guard_rows != 1 {
        return pending("manifest has no single autonomy-guard row on tool_call/bash");
    }
    let lane = std::fs::read_to_string(cwd.join(".pi/extensions/navori.ts"))
        .is_ok_and(|text| text.contains(LANE_SENTINEL));
    if !lane {
        return pending("extension .pi/extensions/navori.ts lacks the autonomy file lane");
    }
    None
}

/// Whether the project file lists `pi` in `engines`.
fn engines_include_pi(data: &crate::js_json::JsValue) -> bool {
    use crate::js_json::JsValue;
    let JsValue::Object(root) = data else {
        return false;
    };
    let Some(JsValue::Array(items)) = root.get("engines") else {
        return false;
    };
    items
        .iter()
        .any(|item| matches!(item, JsValue::String(s) if s.to_rust().as_deref() == Some("pi")))
}

/// The text of one warning.
#[must_use]
pub fn row(finding: &Finding) -> String {
    match finding {
        Finding::InvalidKey(why) => format!("autonomy key invalid: {why}"),
        Finding::NoStatusChecks(branch) => format!(
            "integration branch {branch} has no ruleset with required_status_checks: the merge has no CI behind it"
        ),
        Finding::NotCheckable(branch) => {
            format!("the ruleset of {branch} is not checkable (gh or the network did not answer)")
        }
        Finding::OutsideProjectLayer(layer) => format!(
            "{layer} declares autonomy: it is ignored, the key is read only from the project's navori.config.json"
        ),
        Finding::UserIssueCreateAsk(path) => format!(
            "{path} keeps `gh issue create` in permissions.ask; rules of all scopes combine, so it keeps asking"
        ),
        Finding::CrossSessionInbound(path, value) => format!(
            "{path} sets crossSessionInbound to {value}: the reports of the work sessions do not reach the director"
        ),
        Finding::StaleConsent(component) => format!(
            "the autonomy consent is stale ({component}) and grants nothing: run `navori autonomy consent`"
        ),
        Finding::FlightRules(why) => format!("flight rules: {why}"),
        Finding::PiLane(why) => why.clone(),
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn asks_issue_create(settings: &Value) -> bool {
    settings
        .pointer("/permissions/ask")
        .and_then(Value::as_array)
        .is_some_and(|rules| {
            rules
                .iter()
                .filter_map(Value::as_str)
                .any(|rule| rule.starts_with("Bash(gh issue create"))
        })
}

/// Whether the preset the config names declares an `autonomy` key.
fn preset_declares(cwd: &Path, config: &Config) -> bool {
    let crate::js_json::JsValue::Object(root) = &config.data else {
        return false;
    };
    let Some(crate::js_json::JsValue::String(id)) = root.get("preset") else {
        return false;
    };
    let Some(id) = id.to_rust() else {
        return false;
    };
    matches!(
        load_preset(&id, cwd),
        Ok(Some(preset)) if matches!(
            &preset.def,
            crate::js_json::JsValue::Object(def) if def.get("autonomy").is_some()
        )
    )
}

/// Gathers the facts and returns the warnings; `None` when the project file has no `autonomy`
/// key, so a project without it sees no change.
#[must_use]
pub fn scan(
    cwd: &Path,
    config: &Config,
    home: Option<&Path>,
    exe: Option<&Path>,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Option<Vec<Finding>> {
    if !has_key(&config.data) {
        return None;
    }
    let mut facts = Facts {
        invalid_key: None,
        branches: Vec::new(),
        outside_project_layer: Vec::new(),
        user_issue_create_ask: Vec::new(),
        cross_session_inbound: Vec::new(),
        stale_consent: None,
        flight_rules: None,
        pi_lane: None,
    };
    if engines_include_pi(&config.data) {
        facts.pi_lane = pi_lane_problem(cwd);
    }
    match crate::autonomy::read(cwd) {
        Err(error) => facts.invalid_key = Some(error.to_string()),
        Ok(None) => {}
        Ok(Some(autonomy)) => {
            let gh = Gh { runner, env, cwd };
            for branch in &autonomy.integration_branches {
                let rules = match gh.branch_rule_types(branch) {
                    Ok(types) if types.iter().any(|t| t == "required_status_checks") => {
                        BranchRules::HasChecks
                    }
                    Ok(_) => BranchRules::NoChecks,
                    Err(_) => BranchRules::NotCheckable,
                };
                facts.branches.push((branch.clone(), rules));
            }
        }
    }
    if preset_declares(cwd, config) {
        facts.outside_project_layer.push("the preset".to_owned());
    }
    let mut settings = vec![
        cwd.join(".claude/settings.json"),
        cwd.join(".claude/settings.local.json"),
    ];
    if let Some(home) = home {
        let user = home.join(".claude/settings.json");
        if read_json(&user).is_some_and(|s| asks_issue_create(&s)) {
            facts.user_issue_create_ask.push(user.display().to_string());
        }
        settings.push(user);
    }
    for path in settings {
        let value = read_json(&path).and_then(|s| {
            s.get("crossSessionInbound")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        if let Some(value) = value.filter(|v| v == "hold" || v == "refuse") {
            facts
                .cross_session_inbound
                .push((path.display().to_string(), value));
        }
    }
    if let (Some(home), Some(exe)) = (home, exe)
        && let State::Stale(component) = consent::effective(cwd, home, exe).state
    {
        facts.stale_consent = Some(component.as_str());
    }
    match flight_rules::read(cwd) {
        Ok(_) => {}
        Err(error @ (FlightRulesError::Missing | FlightRulesError::Invalid(_))) => {
            facts.flight_rules = Some(error.to_string());
        }
        Err(error) => facts.flight_rules = Some(error.to_string()),
    }
    Some(findings(&facts))
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn clean() -> Facts {
        Facts {
            invalid_key: None,
            branches: vec![("dev".to_owned(), BranchRules::HasChecks)],
            outside_project_layer: Vec::new(),
            user_issue_create_ask: Vec::new(),
            cross_session_inbound: Vec::new(),
            stale_consent: None,
            flight_rules: None,
            pi_lane: None,
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "navori-doctor-autonomy-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".pi/extensions")).expect("scratch");
        dir
    }

    const HEALTHY_MANIFEST: &str =
        r#"{"hooks":[{"script":"autonomy-guard","on":"tool_call","tools":["bash"]}]}"#;

    #[test]
    fn doctor_autonomy_pi_lane_sentinel_lives_in_the_lane_asset() {
        let asset = include_str!("../../../assets/pi/autonomy-file-lane.ts.in");
        assert!(asset.contains(LANE_SENTINEL));
        let template = include_str!("../../../assets/pi/extension.ts.in");
        assert!(!template.contains(LANE_SENTINEL));
    }

    #[test]
    fn doctor_autonomy_pi_engine_is_required_to_look_at_the_pi_files() {
        let value = |text: &str| crate::js_json::parse(text).expect("json");
        assert!(engines_include_pi(&value(r#"{"engines":["claude","pi"]}"#)));
        assert!(!engines_include_pi(&value(r#"{"engines":["claude"]}"#)));
        assert!(!engines_include_pi(&value(r#"{}"#)));
    }

    #[test]
    fn doctor_autonomy_pi_lane_missing_manifest_or_sentinel_or_row_is_a_finding() {
        let dir = scratch("bad");
        let missing = pi_lane_problem(&dir).expect("no manifest");
        assert!(missing.contains("navori render --apply"));
        std::fs::write(dir.join(".pi/navori.json"), r#"{"hooks":[]}"#).expect("write");
        assert!(
            pi_lane_problem(&dir)
                .expect("no row")
                .contains("autonomy-guard")
        );
        std::fs::write(dir.join(".pi/navori.json"), HEALTHY_MANIFEST).expect("write");
        std::fs::write(dir.join(".pi/extensions/navori.ts"), "export {}").expect("write");
        assert!(pi_lane_problem(&dir).expect("no lane").contains("lane"));
        let row = r#"{"script":"autonomy-guard","on":"tool_call","tools":["bash"]}"#;
        std::fs::write(
            dir.join(".pi/navori.json"),
            format!(r#"{{"hooks":[{row},{row}]}}"#),
        )
        .expect("write");
        assert!(
            pi_lane_problem(&dir)
                .expect("two rows")
                .contains("autonomy-guard")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_autonomy_pi_lane_healthy_render_has_no_finding() {
        let dir = scratch("ok");
        std::fs::write(dir.join(".pi/navori.json"), HEALTHY_MANIFEST).expect("write");
        std::fs::write(
            dir.join(".pi/extensions/navori.ts"),
            format!("x \"{LANE_SENTINEL}\""),
        )
        .expect("write");
        assert_eq!(pi_lane_problem(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_autonomy_a_healthy_setup_has_no_findings() {
        assert!(findings(&clean()).is_empty());
    }

    #[test]
    fn doctor_autonomy_warns_per_branch_without_status_checks_or_not_checkable() {
        let mut facts = clean();
        facts.branches = vec![
            ("dev".to_owned(), BranchRules::NoChecks),
            ("next".to_owned(), BranchRules::NotCheckable),
            ("ok".to_owned(), BranchRules::HasChecks),
        ];
        let found = findings(&facts);
        assert_eq!(
            found,
            [
                Finding::NoStatusChecks("dev".to_owned()),
                Finding::NotCheckable("next".to_owned())
            ]
        );
        assert!(row(&found[0]).contains("required_status_checks"));
        assert!(row(&found[1]).contains("not checkable"));
    }

    #[test]
    fn doctor_autonomy_reports_layers_user_rules_inbound_consent_and_flight_rules() {
        let mut facts = clean();
        facts.invalid_key = Some("autonomy.mode: must be off".to_owned());
        facts.outside_project_layer = vec!["the preset".to_owned()];
        facts.user_issue_create_ask = vec!["/h/.claude/settings.json".to_owned()];
        facts.cross_session_inbound =
            vec![("/h/.claude/settings.json".to_owned(), "hold".to_owned())];
        facts.stale_consent = Some("flightRules");
        facts.flight_rules = Some(".navori/flight-rules.json does not exist".to_owned());
        let rows: Vec<String> = findings(&facts).iter().map(row).collect();
        assert_eq!(rows.len(), 6);
        assert!(rows[0].contains("autonomy.mode"));
        assert!(rows[1].contains("project's navori.config.json"));
        assert!(rows[2].contains("gh issue create"));
        assert!(rows[3].contains("crossSessionInbound") && rows[3].contains("hold"));
        assert!(rows[4].contains("flightRules"));
        assert!(rows[5].contains("flight rules"));
    }

    #[test]
    fn doctor_autonomy_reads_the_ask_rule_and_ignores_other_asks() {
        let with: Value = serde_json::json!({"permissions": {"ask": ["Bash(gh issue create:*)"]}});
        let without: Value = serde_json::json!({"permissions": {"ask": ["Bash(git push:*)"]}});
        assert!(asks_issue_create(&with));
        assert!(!asks_issue_create(&without));
        assert!(!asks_issue_create(&serde_json::json!({})));
    }
}
