//! `doctor` with the `autonomy` key (spec 0073 R9): warnings only, and only when the project file
//! declares the key. Without it nothing here runs and the output is unchanged.
//!
//! [`findings`] is pure over [`Facts`]; [`scan`] gathers the facts (a read-only `gh api`, the
//! settings files, the consent and the flight rules) and never writes: a consent that grants
//! nothing is reported, never deleted.

use std::path::Path;

use serde_json::Value;

use crate::autonomy::consent::{self, State};
use crate::autonomy::flight_rules::{self, FlightRulesError};
use crate::autonomy::github::Gh;
use crate::autonomy::overlay::has_key;
use crate::autonomy::{Delivery, Mode};
use crate::config::Config;
use crate::process::{Env, ProcessRunner};
use crate::render::presets::load_preset;
use crate::semver;
use crate::win32_gate::{Claude, probe_claude};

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
    /// The consent grants nothing in this checkout: the component that no longer fits.
    pub stale_consent: Option<&'static str>,
    /// The flight rules file is missing or invalid: why.
    pub flight_rules: Option<String>,
    /// Pi is an engine and its render lacks the autonomy guard or the file lane: why.
    pub pi_lane: Option<String>,
    /// Autonomy delivers PRs and a `qualityGate` kind cannot run: `fast`/`full` and why.
    pub gates_not_plain: Vec<(&'static str, GateProblem)>,
    /// Orchestrated mode with the claude engine and the `claude` on PATH was probed (spec 0082 R4).
    pub claude_on_path: Option<Claude>,
}

/// Why `navori gate <kind>` refuses to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateProblem {
    /// `qualityGate.<kind>` is unset or blank.
    NotSet,
    /// It is not a plain command chain (the trimmed command).
    NotPlain(String),
}

/// The first Claude Code release whose hook events carry `agent_id`, the only way the autonomy
/// guard tells a subagent from the director (spec 0082 R4). Claude Code CHANGELOG, 2.1.69: "Added
/// `agent_id` to hook events"; older hosts send no `agent_id`.
pub const MIN_CLAUDE_AGENT_ID: &str = "2.1.69";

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
    /// The consent grants nothing here, naming the component.
    StaleConsent(&'static str),
    /// The flight rules are missing or invalid.
    FlightRules(String),
    /// Pi's render lacks the autonomy guard or the Edit/Write lane.
    PiLane(String),
    /// This linked worktree's branch predates the `autonomy` key the main checkout declares
    /// (spec 0082 R7); carries the main checkout's first integration branch.
    BranchLacksAutonomy(String),
    /// `navori gate <kind>` refuses to run, so no green record backs the PRs autonomy opens.
    GateNotPlain {
        /// `fast` or `full`.
        kind: &'static str,
        /// Why it refuses.
        problem: GateProblem,
    },
    /// The `claude` on PATH predates [`MIN_CLAUDE_AGENT_ID`]: its hooks carry no `agent_id`.
    ClaudeBelowAgentId(String),
    /// Informational, not a warning: no `claude` on PATH to read a version from.
    ClaudeNotOnPath,
}

impl Finding {
    /// Whether this row is informational (shown without the warning marker).
    #[must_use]
    pub fn is_info(&self) -> bool {
        matches!(self, Self::ClaudeNotOnPath)
    }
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
    out.extend(
        facts
            .gates_not_plain
            .iter()
            .map(|(kind, problem)| Finding::GateNotPlain {
                kind,
                problem: problem.clone(),
            }),
    );
    match &facts.claude_on_path {
        Some(Claude::Version(found))
            if semver::compare(Some(found), Some(MIN_CLAUDE_AGENT_ID))
                == Some(std::cmp::Ordering::Less) =>
        {
            out.push(Finding::ClaudeBelowAgentId(found.clone()));
        }
        Some(Claude::Unknown) => out.push(Finding::ClaudeNotOnPath),
        _ => {}
    }
    out
}

/// Probes `claude` only in orchestrated mode with the claude engine (spec 0082 R4, issue #2167).
fn claude_on_path(
    config: &Config,
    autonomy: &crate::autonomy::Autonomy,
    probe: &dyn Fn() -> Claude,
) -> Option<Claude> {
    (autonomy.mode == Mode::Orchestrated && engines_include(&config.data, "claude")).then(probe)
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

/// Whether the project file lists `engine` in `engines`.
fn engines_include(data: &crate::js_json::JsValue, engine: &str) -> bool {
    use crate::js_json::JsValue;
    let JsValue::Object(root) = data else {
        return false;
    };
    let Some(JsValue::Array(items)) = root.get("engines") else {
        return false;
    };
    items
        .iter()
        .any(|item| matches!(item, JsValue::String(s) if s.to_rust().as_deref() == Some(engine)))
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
            "the autonomy consent grants nothing in this checkout ({component}): see `navori autonomy status`; `navori autonomy consent` in the main checkout grants it again"
        ),
        Finding::FlightRules(why) => format!("flight rules: {why}"),
        Finding::PiLane(why) => why.clone(),
        Finding::ClaudeBelowAgentId(found) => format!(
            "the claude on PATH is {found}, older than {MIN_CLAUDE_AGENT_ID}: its hooks send no agent_id, so the autonomy guard cannot tell a subagent from the director and the director commands that run without a question are open to subagents; other machines and IDE hosts are not checked"
        ),
        Finding::ClaudeNotOnPath => format!(
            "no claude on PATH to read a version from: Claude Code {MIN_CLAUDE_AGENT_ID} or newer is needed for the autonomy guard to see agent_id; other machines and IDE hosts are not checked"
        ),
        Finding::BranchLacksAutonomy(branch) => branch_lacks_autonomy_message(branch),
        Finding::GateNotPlain { kind, problem } => {
            let pr = if *kind == "full" { "ready" } else { "draft" };
            let tail = format!(
                "pr-publisher-confirm finds no green {kind} and asks before a main-session {pr} gh pr create"
            );
            match problem {
                GateProblem::NotSet => format!(
                    "qualityGate.{kind} is not set: navori gate {kind} refuses to run, so {tail}"
                ),
                GateProblem::NotPlain(command) => format!(
                    "qualityGate.{kind} is not a plain command chain ({command}): navori gate {kind} refuses it, so {tail}; move env vars or wrappers into a package script"
                ),
            }
        }
    }
}

/// The one-line warning of spec 0082 R7 (the session-start hook prints the same text).
fn branch_lacks_autonomy_message(branch: &str) -> String {
    format!(
        "this branch's navori.config.json has no autonomy key but the main checkout declares it: merge origin/{branch} into this branch"
    )
}

/// The warning when `cwd` is a linked worktree whose project file lacks the `autonomy` key while
/// `origin/<branch>` declares it (spec 0082 R7, issue #2166). Read-only; any unreadable fact means no warning.
fn branch_lacks_autonomy(cwd: &Path, config: &Config) -> Option<Finding> {
    // A main checkout keeps a `.git` directory: no worktree to warn about, and no git call.
    if has_key(&config.data) || cwd.join(".git").is_dir() {
        return None;
    }
    let identity = crate::autonomy::identity(cwd).ok()?;
    if !identity.linked {
        return None;
    }
    let main = crate::autonomy::read(&identity.main_checkout).ok()??;
    let branch = main
        .integration_branches
        .first()
        .cloned()
        .unwrap_or_else(|| "dev".to_owned());
    // Issue #2166: the advice is only useful when the local `origin/<branch>` ref declares the
    // key (no fetch); read after the on-disk gap, so the common path costs nothing.
    let shown = crate::autonomy::git_bytes(
        cwd,
        &["show", &format!("origin/{branch}:navori.config.json")],
    )?;
    let origin = crate::js_json::parse(&String::from_utf8_lossy(&shown))?;
    if !has_key(&origin) {
        return None;
    }
    Some(Finding::BranchLacksAutonomy(branch))
}

/// The gate kinds `navori gate` would refuse, when autonomy delivers PRs on its own.
fn gates_not_plain(
    config: &Config,
    autonomy: &crate::autonomy::Autonomy,
) -> Vec<(&'static str, GateProblem)> {
    use crate::js_json::JsValue;
    if autonomy.mode == Mode::Off || autonomy.delivery == Delivery::Commit {
        return Vec::new();
    }
    let gate = |kind: &str| -> String {
        let JsValue::Object(root) = &config.data else {
            return String::new();
        };
        match root.get("qualityGate") {
            Some(JsValue::Object(gates)) => match gates.get(kind) {
                Some(JsValue::String(text)) => text.to_rust().unwrap_or_default(),
                _ => String::new(),
            },
            _ => String::new(),
        }
    };
    ["fast", "full"]
        .into_iter()
        .filter_map(|kind| {
            let command = gate(kind);
            let command = command.trim();
            if command.is_empty() {
                Some((kind, GateProblem::NotSet))
            } else if !crate::config::is_safe_gate_chain(command) {
                Some((kind, GateProblem::NotPlain(command.to_owned())))
            } else {
                None
            }
        })
        .collect()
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
/// key, so a project without it sees no change (except the R7 warning of a linked worktree whose
/// main checkout declares the key).
#[must_use]
pub fn scan(
    cwd: &Path,
    config: &Config,
    home: Option<&Path>,
    _exe: Option<&Path>,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Option<Vec<Finding>> {
    if !has_key(&config.data) {
        return branch_lacks_autonomy(cwd, config).map(|finding| vec![finding]);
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
        gates_not_plain: Vec::new(),
        claude_on_path: None,
    };
    if engines_include(&config.data, "pi") {
        facts.pi_lane = pi_lane_problem(cwd);
    }
    match crate::autonomy::read(cwd) {
        Err(error) => facts.invalid_key = Some(error.to_string()),
        Ok(None) => {}
        Ok(Some(autonomy)) => {
            facts.gates_not_plain = gates_not_plain(config, &autonomy);
            facts.claude_on_path =
                claude_on_path(config, &autonomy, &|| probe_claude(runner, env, cwd));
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
    if let Some(home) = home
        && let State::Stale(component) = consent::effective(cwd, home).state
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
            gates_not_plain: Vec::new(),
            claude_on_path: None,
        }
    }

    fn autonomy(mode: Mode, delivery: Delivery) -> crate::autonomy::Autonomy {
        crate::autonomy::Autonomy {
            mode,
            delivery,
            delivery_declared: false,
            integration_branches: Vec::new(),
            merge_method: crate::autonomy::MergeMethod::Merge,
            known_reds: Vec::new(),
        }
    }

    fn config_with(gates: &str) -> Config {
        Config {
            data: crate::js_json::parse(&format!(r#"{{"qualityGate":{gates}}}"#)).expect("json"),
            warnings: Vec::new(),
        }
    }

    fn claude_config(engines: &str) -> Config {
        Config {
            data: crate::js_json::parse(&format!(r#"{{"engines":{engines}}}"#)).expect("json"),
            warnings: Vec::new(),
        }
    }

    fn agent_id_rows(found: &str) -> Vec<Finding> {
        let mut facts = clean();
        facts.claude_on_path = Some(Claude::Version(found.to_owned()));
        findings(&facts)
    }

    #[test]
    fn agent_id_floor_warns_below_and_not_at_or_above() {
        for old in ["2.1.68", "2.0.9", "1.9.99"] {
            let found = agent_id_rows(old);
            assert!(
                matches!(found.as_slice(), [Finding::ClaudeBelowAgentId(_)]),
                "{old}"
            );
            let text = row(&found[0]);
            assert!(text.contains("claude on PATH"));
            assert!(text.contains("other machines and IDE hosts are not checked"));
            assert!(!found[0].is_info());
        }
        for ok in ["2.1.69", "2.1.70", "2.2.0", "3.0.0"] {
            assert!(agent_id_rows(ok).is_empty(), "{ok}");
        }
    }

    #[test]
    fn agent_id_floor_unknown_is_informational() {
        let mut facts = clean();
        facts.claude_on_path = Some(Claude::Unknown);
        let found = findings(&facts);
        assert_eq!(found, [Finding::ClaudeNotOnPath]);
        assert!(found[0].is_info());
    }

    #[test]
    fn agent_id_probe_only_in_orchestrated_mode_with_the_claude_engine() {
        let boom = || -> Claude { unreachable!("no probe") };
        let ver = || Claude::Version("2.1.0".to_owned());
        let claude = claude_config(r#"["claude"]"#);
        assert_eq!(
            claude_on_path(&claude, &autonomy(Mode::Routine, Delivery::Pr), &boom),
            None
        );
        assert_eq!(
            claude_on_path(&claude, &autonomy(Mode::Off, Delivery::Pr), &boom),
            None
        );
        assert_eq!(
            claude_on_path(
                &claude_config(r#"["codex","pi"]"#),
                &autonomy(Mode::Orchestrated, Delivery::Pr),
                &boom
            ),
            None
        );
        assert_eq!(
            claude_on_path(&claude, &autonomy(Mode::Orchestrated, Delivery::Pr), &ver),
            Some(Claude::Version("2.1.0".to_owned()))
        );
    }

    #[test]
    fn gate_not_plain_warns_per_kind_when_autonomy_delivers() {
        let config =
            config_with(r#"{"fast":"bun run check","full":"GATE_NO_STATUS=1 bun run gate"}"#);
        for mode in [Mode::Routine, Mode::Orchestrated] {
            for delivery in [Delivery::Pr, Delivery::Merge] {
                let found = gates_not_plain(&config, &autonomy(mode, delivery));
                assert_eq!(
                    found,
                    [(
                        "full",
                        GateProblem::NotPlain("GATE_NO_STATUS=1 bun run gate".to_owned())
                    )]
                );
            }
        }
        let mut facts = clean();
        facts.gates_not_plain =
            gates_not_plain(&config, &autonomy(Mode::Orchestrated, Delivery::Pr));
        let rows: Vec<String> = findings(&facts).iter().map(row).collect();
        assert!(rows[0].contains(
            "qualityGate.full is not a plain command chain (GATE_NO_STATUS=1 bun run gate)"
        ));
        assert!(rows[0].contains("ready gh pr create"));
    }

    #[test]
    fn no_gate_warning_with_mode_off_or_delivery_commit_or_plain_chains() {
        let bad = config_with(r#"{"fast":"A=1 bun run x","full":"A=1 bun run y"}"#);
        assert!(gates_not_plain(&bad, &autonomy(Mode::Off, Delivery::Pr)).is_empty());
        assert!(gates_not_plain(&bad, &autonomy(Mode::Orchestrated, Delivery::Commit)).is_empty());
        let plain = config_with(r#"{"fast":"bun run check:fast","full":"cd app && bun check"}"#);
        assert!(gates_not_plain(&plain, &autonomy(Mode::Orchestrated, Delivery::Pr)).is_empty());
    }

    #[test]
    fn an_unset_full_says_not_set() {
        let config = config_with(r#"{"fast":"bun run check"}"#);
        let found = gates_not_plain(&config, &autonomy(Mode::Orchestrated, Delivery::Pr));
        assert_eq!(found, [("full", GateProblem::NotSet)]);
        let mut facts = clean();
        facts.gates_not_plain = found;
        assert!(row(&findings(&facts)[0]).contains("qualityGate.full is not set"));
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
        assert!(engines_include(
            &value(r#"{"engines":["claude","pi"]}"#),
            "pi"
        ));
        assert!(!engines_include(&value(r#"{"engines":["claude"]}"#), "pi"));
        assert!(!engines_include(&value(r#"{}"#), "pi"));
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

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }

    const WITH_KEY: &str =
        r#"{"name":"x","autonomy":{"mode":"orchestrated","integrationBranches":["next"]}}"#;
    const WITHOUT_KEY: &str = r#"{"name":"x"}"#;

    /// Points the local `origin/<branch>` ref at a commit of `main` whose config is `body`.
    fn origin_ref(main: &Path, branch: &str, body: &str) {
        git_in(main, &["checkout", "-q", "-b", "src"]);
        std::fs::write(main.join("navori.config.json"), body).expect("config");
        git_in(main, &["commit", "-q", "--allow-empty", "-am", "origin"]);
        git_in(
            main,
            &[
                "update-ref",
                &format!("refs/remotes/origin/{branch}"),
                "HEAD",
            ],
        );
        git_in(main, &["checkout", "-q", "dev"]);
        git_in(main, &["branch", "-q", "-D", "src"]);
    }

    /// A main checkout with `main_config` and a linked worktree whose file holds `branch_config`.
    fn linked(
        name: &str,
        main_config: &str,
        branch_config: &str,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = scratch(name);
        let (main, wt) = (root.join("main"), root.join("wt"));
        std::fs::create_dir_all(&main).expect("main");
        git_in(&main, &["init", "-q", "-b", "dev"]);
        git_in(
            &main,
            &["remote", "add", "origin", "https://example.com/o/r.git"],
        );
        std::fs::write(main.join("navori.config.json"), WITHOUT_KEY).expect("config");
        git_in(&main, &["add", "."]);
        git_in(&main, &["commit", "-q", "-m", "init"]);
        git_in(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                wt.to_str().expect("utf8"),
            ],
        );
        origin_ref(&main, "next", WITH_KEY);
        std::fs::write(main.join("navori.config.json"), main_config).expect("config");
        std::fs::write(wt.join("navori.config.json"), branch_config).expect("config");
        (main, wt)
    }

    fn config_of(dir: &Path) -> Config {
        let text = std::fs::read_to_string(dir.join("navori.config.json")).expect("read");
        Config {
            data: crate::js_json::parse(&text).expect("json"),
            warnings: Vec::new(),
        }
    }

    #[test]
    fn doctor_autonomy_linked_worktree_without_the_key_warns_once_with_the_fix() {
        let (_main, wt) = linked("r7-warn", WITH_KEY, WITHOUT_KEY);
        let found = branch_lacks_autonomy(&wt, &config_of(&wt));
        assert_eq!(found, Some(Finding::BranchLacksAutonomy("next".to_owned())));
        let text = row(&found.expect("finding"));
        assert!(text.contains("merge origin/next into this branch"));
    }

    #[test]
    fn doctor_autonomy_no_warning_when_the_branch_has_the_key_or_main_has_none() {
        let (_main, wt) = linked("r7-same", WITH_KEY, WITH_KEY);
        assert_eq!(branch_lacks_autonomy(&wt, &config_of(&wt)), None);
        let (_main, wt) = linked("r7-none", WITHOUT_KEY, WITHOUT_KEY);
        assert_eq!(branch_lacks_autonomy(&wt, &config_of(&wt)), None);
    }

    #[test]
    fn doctor_autonomy_no_warning_when_origin_lacks_the_key_or_the_ref() {
        let (main, wt) = linked("r7-origin-bare", WITH_KEY, WITHOUT_KEY);
        origin_ref(&main, "next", WITHOUT_KEY);
        std::fs::write(main.join("navori.config.json"), WITH_KEY).expect("config");
        assert_eq!(branch_lacks_autonomy(&wt, &config_of(&wt)), None);
        let (main, wt) = linked("r7-origin-none", WITH_KEY, WITHOUT_KEY);
        git_in(&main, &["update-ref", "-d", "refs/remotes/origin/next"]);
        assert_eq!(branch_lacks_autonomy(&wt, &config_of(&wt)), None);
    }

    #[test]
    fn doctor_autonomy_no_warning_in_the_main_checkout() {
        let (main, _wt) = linked("r7-main", WITH_KEY, WITHOUT_KEY);
        std::fs::write(main.join("navori.config.json"), WITHOUT_KEY).expect("config");
        assert_eq!(branch_lacks_autonomy(&main, &config_of(&main)), None);
    }
}
