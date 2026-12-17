//! `buildEngineEvidence(config, cwd)` (`commands/doctor.ts`): one row per declared asset of each
//! disk engine at the root and at every enabled workspace, saying what was declared, whether the
//! file is there, whether the engine's registration names it, and whether Codex trusts it.
//!
//! Read-only: files are observed, never executed (`execution` is always `not-run`). What Rust
//! cannot tell from the TS stops the report ([`EvidenceError::Unmodeled`]): a plugin that declares
//! hooks (Codex hook resolution is not modeled for them), a `.codex/config.toml` the TOML parser
//! of this crate rejects, a machine `config.toml` the two TOML parsers may read differently.
//! A relative `CODEX_HOME` makes the TS throw where it reads the trust state; that is
//! [`EvidenceError::CodexHomeRelative`].

use std::path::Path;

use crate::config::Config;
use crate::diagnose::codex_health::codex_home;
use crate::diagnose::doctor_local::collect_hook_script_refs;
use crate::diagnose::engine_inventory::{
    Location, location_preset, locations, plugin_hook_matcher, plugin_hooks, skill_engine,
};
use crate::diagnose::health::{Unmodeled, configured_engines};
use crate::diagnose::jsv::{get, get_text, object, text};
use crate::js_json::{self, JsValue};
use crate::markers::{CommentStyle, InjectStatus};
use crate::posix;
use crate::process::Env;
use crate::render::codex_hooks::{ResolvedCodexHook, codex_hook_command, resolve_codex_hooks};
use crate::render::codex_trust::read_home_config;
use crate::render::codex_trust::{CodexTrustState, TrustStatus, trust_state_from};
use crate::render::collect::DiskView;

use crate::render::harness_plan::resolve_harness_plan;
use crate::render::managed_file::{RenderManagedFileInput, render_managed_file};
use crate::render::plugin_scripts::{
    ScriptEngine, plugin_script_managed_id, plugin_script_placements,
};
use crate::render::plugins::{LoadedPlugin, load_enabled_plugins};
use crate::render::removable::{Authorship, navori_authorship};
use crate::render::skill_scopes::SkillScopes;

/// Why the report stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceError {
    /// This version cannot reproduce the TS here.
    Unmodeled,
    /// The TS throws while reading the Codex trust state: `CODEX_HOME` is not absolute (the
    /// message the TS throws with).
    CodexHomeRelative(String),
}

impl From<Unmodeled> for EvidenceError {
    fn from(_: Unmodeled) -> Self {
        Self::Unmodeled
    }
}

/// `ObservedFact`: `status`, then `reason` and `reference` when present.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fact {
    status: &'static str,
    reason: Option<String>,
    reference: Option<String>,
}

impl Fact {
    fn new(status: &'static str) -> Self {
        Self {
            status,
            reason: None,
            reference: None,
        }
    }

    fn because(mut self, reason: &str) -> Self {
        self.reason = Some(reason.to_owned());
        self
    }

    fn at(mut self, reference: &str) -> Self {
        self.reference = Some(reference.to_owned());
        self
    }

    fn json(&self) -> JsValue {
        let mut entries = vec![("status", text(self.status))];
        if let Some(reason) = &self.reason {
            entries.push(("reason", text(reason)));
        }
        if let Some(reference) = &self.reference {
            entries.push(("reference", text(reference)));
        }
        object(entries)
    }
}

/// `observeFile(path)`.
fn observe_file(path: &str) -> Fact {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            // `accessSync(path, R_OK)`.
            if std::fs::File::open(path).is_ok() {
                Fact::new("verified").at(path)
            } else {
                Fact::new("unverified").because("EACCES").at(path)
            }
        }
        Ok(_) => Fact::new("missing").because("expected a file").at(path),
        Err(error) => match error.raw_os_error() {
            Some(2) => Fact::new("missing").because("file absent").at(path),
            Some(13) => Fact::new("unverified").because("EACCES").at(path),
            Some(20) => Fact::new("unverified").because("ENOTDIR").at(path),
            Some(40 | 62) => Fact::new("unverified").because("ELOOP").at(path),
            Some(36 | 63) => Fact::new("unverified").because("ENAMETOOLONG").at(path),
            _ => Fact::new("unverified")
                .because("file inspection failed")
                .at(path),
        },
    }
}

struct ClaudeHook {
    event: String,
    matcher: String,
    command: String,
    timeout: f64,
}

struct CodexHook {
    event: String,
    matcher: Option<String>,
    command: String,
    timeout: f64,
    status_message: Option<String>,
    handler_count: usize,
    handler_type: String,
}

struct Registration {
    facts: Fact,
    refs: Vec<String>,
    claude_hooks: Vec<ClaudeHook>,
    codex_hooks: Vec<CodexHook>,
}

impl Registration {
    fn of(facts: Fact) -> Self {
        Self {
            facts,
            refs: Vec::new(),
            claude_hooks: Vec::new(),
            codex_hooks: Vec::new(),
        }
    }
}

fn number(value: Option<&JsValue>) -> Option<f64> {
    match value {
        Some(JsValue::Number(n)) => Some(*n),
        _ => None,
    }
}

/// The hooks of a Claude `settings.json` (`readRegistration`, claude).
fn claude_registration(parsed: &JsValue) -> Result<Registration, Unmodeled> {
    let mut out = Registration::of(Fact::new("verified"));
    let JsValue::Object(root) = parsed else {
        return Ok(out);
    };
    let Some(hooks) = root.get("hooks") else {
        return Ok(out);
    };
    collect_hook_script_refs(hooks, &mut out.refs)?;
    let JsValue::Object(events) = hooks else {
        return Ok(out);
    };
    for (event, groups) in events.ordered() {
        let JsValue::Array(groups) = groups else {
            continue;
        };
        for group in groups {
            let Some(JsValue::Array(members)) = get(group, "hooks") else {
                continue;
            };
            if !matches!(group, JsValue::Object(_)) || members.is_empty() {
                continue;
            }
            let matcher = get_text(group, "matcher").unwrap_or_else(|| "*".to_owned());
            for hook in members {
                if let (JsValue::Object(_), Some(command), Some(timeout)) = (
                    hook,
                    get_text(hook, "command"),
                    number(get(hook, "timeout")),
                ) {
                    out.claude_hooks.push(ClaudeHook {
                        event: event.to_rust().ok_or(Unmodeled)?,
                        matcher: matcher.clone(),
                        command,
                        timeout,
                    });
                }
            }
        }
    }
    Ok(out)
}

fn toml_number(value: Option<&toml::Value>) -> Option<f64> {
    match value {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a hook timeout is a few seconds"
        )]
        Some(toml::Value::Integer(n)) => Some(*n as f64),
        Some(toml::Value::Float(n)) => Some(*n),
        _ => None,
    }
}

fn toml_text(value: Option<&toml::Value>) -> Option<String> {
    match value {
        Some(toml::Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// The hooks of a Codex `.codex/config.toml` (`readRegistration`, codex).
fn codex_registration(parsed: &toml::Table) -> Registration {
    let mut out = Registration::of(Fact::new("verified"));
    let Some(toml::Value::Table(events)) = parsed.get("hooks") else {
        return out;
    };
    for (event, groups) in events {
        let toml::Value::Array(groups) = groups else {
            continue;
        };
        for group in groups {
            let toml::Value::Table(group) = group else {
                continue;
            };
            let Some(toml::Value::Array(members)) = group.get("hooks") else {
                continue;
            };
            for hook in members {
                let toml::Value::Table(hook) = hook else {
                    continue;
                };
                let Some(command) = toml_text(hook.get("command")) else {
                    continue;
                };
                out.refs.push(command.clone());
                let (Some(timeout), Some(handler_type)) = (
                    toml_number(hook.get("timeout")),
                    toml_text(hook.get("type")),
                ) else {
                    continue;
                };
                out.codex_hooks.push(CodexHook {
                    event: event.clone(),
                    matcher: toml_text(group.get("matcher")),
                    command,
                    timeout,
                    status_message: toml_text(hook.get("statusMessage")),
                    handler_count: members.len(),
                    handler_type,
                });
            }
        }
    }
    out
}

/// `readRegistration(path, engine)`.
fn read_registration(path: &str, engine: &str) -> Result<Registration, Unmodeled> {
    let file = observe_file(path);
    if file.status != "verified" {
        return Ok(Registration::of(file));
    }
    let bytes = std::fs::read(path).map_err(|_| Unmodeled)?;
    let body = String::from_utf8_lossy(&bytes);
    if engine == "claude" {
        return match js_json::parse_checked(&body) {
            Ok(parsed) => {
                let mut out = claude_registration(&parsed)?;
                out.facts = Fact::new("verified").at(path);
                Ok(out)
            }
            Err(js_json::ParseFailure::Invalid(message)) => Ok(Registration::of(
                Fact::new("unverified").because(&message).at(path),
            )),
            Err(js_json::ParseFailure::Unmodeled) => Err(Unmodeled),
        };
    }
    // A TOML this crate rejects is not necessarily one the TS rejects.
    let parsed: toml::Table = body.parse().map_err(|_| Unmodeled)?;
    let mut out = codex_registration(&parsed);
    out.facts = Fact::new("verified").at(path);
    Ok(out)
}

/// An asset the harness declares.
struct Asset {
    kind: &'static str,
    id: String,
    contract: &'static str,
    path: String,
    plugin_hook: Option<PluginHook>,
    plugin_script: Option<PluginScript>,
}

struct PluginHook {
    command: String,
    timeout: f64,
}

struct PluginScript {
    plugin_dir: String,
    dest: String,
}

impl Asset {
    fn new(kind: &'static str, id: String, contract: &'static str, path: String) -> Self {
        Self {
            kind,
            id,
            contract,
            path,
            plugin_hook: None,
            plugin_script: None,
        }
    }
}

/// Where a plugin's `injectInto` lands for `engine`, as the TS rewrites it (its `replace` chain is
/// kept as is, including `.md` -> `.toml` on a skill path).
fn inject_path(engine: &str, inject_into: &str) -> String {
    if engine == "claude" {
        return inject_into.to_owned();
    }
    if inject_into == ".claude/agents/orchestrator.md" {
        return "AGENTS.md".to_owned();
    }
    let mut path = inject_into.replacen(".claude/agents/", ".codex/agents/", 1);
    if let Some(stem) = path.strip_suffix(".md") {
        path = format!("{stem}.toml");
    }
    path.replacen(".claude/skills/", ".agents/skills/", 1)
}

/// The assets of one engine at one location, in the TS order.
fn declared_assets(
    engine: &str,
    plan: &crate::render::harness_plan::HarnessPlan,
    skill_ids: &[String],
    plugins: &[LoadedPlugin],
    trimmed: bool,
) -> Vec<Asset> {
    let claude = engine == "claude";
    let mut assets = Vec::new();
    for agent in &plan.agents {
        let path = if claude {
            format!(".claude/agents/{}.md", agent.id)
        } else {
            format!(".codex/agents/{}.toml", agent.id)
        };
        assets.push(Asset::new(
            "agent",
            agent.id.clone(),
            "agent discovery",
            path,
        ));
    }
    for id in skill_ids {
        let path = if claude {
            format!(".claude/skills/{id}/SKILL.md")
        } else {
            format!(".agents/skills/{id}/SKILL.md")
        };
        assets.push(Asset::new("skill", id.clone(), "skill discovery", path));
    }
    for hook in &plan.hooks {
        let path = if claude {
            format!(".claude/hooks/{}.sh", hook.id)
        } else {
            format!(".codex/hooks/{}.sh", hook.id)
        };
        assets.push(Asset::new(
            "hook",
            hook.id.clone(),
            "hook registration",
            path,
        ));
    }
    if trimmed {
        return assets;
    }
    for plugin in plugins {
        for skill in &plugin.skill_assets {
            let (contract, path) = match &skill.inject_into {
                Some(target) => ("plugin managed extension", inject_path(engine, target)),
                None if claude => (
                    "plugin skill discovery",
                    format!(".claude/skills/{}/SKILL.md", skill.id),
                ),
                None => (
                    "plugin skill discovery",
                    format!(".agents/skills/{}/SKILL.md", skill.id),
                ),
            };
            assets.push(Asset::new("skill", skill.id.clone(), contract, path));
        }
    }
    for plugin in plugins {
        for script in &plugin.script_assets {
            let mut asset = Asset::new(
                "script",
                script.dest.clone(),
                "plugin script reference",
                format!(".{engine}/scripts/{}", script.dest),
            );
            asset.plugin_script = Some(PluginScript {
                plugin_dir: plugin.dir.clone(),
                dest: script.dest.clone(),
            });
            assets.push(asset);
        }
    }
    for plugin in plugins {
        for hook in plugin_hooks(plugin) {
            let id = format!(
                "{}:{}:{}",
                plugin.manifest_id(),
                get_text(hook, "event").unwrap_or_default(),
                plugin_hook_matcher(hook)
            );
            let path = if claude {
                ".claude/settings.json"
            } else {
                ".codex/config.toml"
            };
            let mut asset = Asset::new("hook", id, "plugin hook registration", path.to_owned());
            asset.plugin_hook = Some(PluginHook {
                command: get_text(hook, "command").unwrap_or_default(),
                timeout: number(get(hook, "timeout")).unwrap_or(0.0),
            });
            assets.push(asset);
        }
    }
    assets
}

/// `a.event === h.event && ... && handlerCount === 1` for one resolved Codex hook.
fn codex_registered(registration: &Registration, hook: &ResolvedCodexHook, ws: &str) -> bool {
    let command = codex_hook_command(hook, ws);
    registration.codex_hooks.iter().any(|observed| {
        observed.event == hook.event
            && observed.matcher == hook.matcher
            && observed.command == command
            && (observed.timeout - f64::from(hook.timeout)).abs() < f64::EPSILON
            && observed.status_message == hook.status_message
            && observed.handler_type == "command"
            && observed.handler_count == 1
    })
}

/// Everything one location and engine needs to judge its assets.
struct Context<'a> {
    engine: &'a str,
    loc: &'a Location,
    registration: &'a Registration,
    registration_path: &'a str,
    resolved: &'a [ResolvedCodexHook],
    trust: Option<&'a CodexTrustState>,
    ws: &'a str,
    plugins: &'a [LoadedPlugin],
}

/// `registered` of one hook or script asset.
fn registered_fact(ctx: &Context<'_>, asset: &Asset) -> Fact {
    let codex = ctx.engine == "codex";
    let at = ctx.registration_path;
    if codex && asset.kind == "script" {
        return Fact::new("not-applicable").because("script invoked by plugin hook");
    }
    if codex && asset.kind == "hook" && ctx.resolved.is_empty() {
        let plugin = asset.contract == "plugin hook registration";
        return Fact::new(if plugin { "missing" } else { "not-applicable" })
            .because(if plugin {
                "plugin hook has no Codex registration"
            } else {
                "no Codex registration declared"
            })
            .at(at);
    }
    if ctx.registration.facts.status != "verified" {
        return ctx.registration.facts.clone();
    }
    if asset.kind == "hook" && asset.id.contains(':') {
        let mut parts = asset.id.split(':').skip(1);
        let (event, matcher) = (parts.next(), parts.next());
        let wanted = asset.plugin_hook.as_ref();
        let found = ctx.registration.claude_hooks.iter().any(|hook| {
            Some(hook.event.as_str()) == event
                && Some(hook.matcher.as_str()) == matcher
                && wanted.is_some_and(|w| {
                    hook.command == w.command && (hook.timeout - w.timeout).abs() < f64::EPSILON
                })
        });
        return if found {
            Fact::new("verified").at(at)
        } else {
            Fact::new("missing")
                .because("hook event/matcher absent")
                .at(at)
        };
    }
    let matched = if codex {
        ctx.resolved
            .iter()
            .filter(|hook| hook.script == asset.id)
            .all(|hook| codex_registered(ctx.registration, hook, ctx.ws))
    } else {
        let needle = if asset.kind == "script" {
            format!(".claude/scripts/{}", asset.id)
        } else {
            format!(".claude/hooks/{}.sh", asset.id)
        };
        ctx.registration
            .refs
            .iter()
            .any(|reference| reference.contains(&needle))
    };
    if matched {
        Fact::new("verified").at(at)
    } else {
        Fact::new("missing")
            .because("resolved registration absent or changed")
            .at(at)
    }
}

/// `trust` of one asset.
fn trust_fact(ctx: &Context<'_>, asset: &Asset, registered: &Fact) -> Fact {
    if ctx.engine != "codex" {
        return Fact::new("not-applicable").because("no per-asset trust store");
    }
    let hook_like = asset.kind == "hook" || asset.kind == "script";
    let Some(trust) = ctx.trust else {
        return if hook_like {
            if registered.status == "not-applicable" {
                Fact::new("not-applicable").because("no per-asset trust store")
            } else {
                Fact::new("unverified")
                    .because("registration not verified")
                    .at(ctx.registration_path)
            }
        } else {
            Fact::new("unverified")
                .because("project trust not inspected")
                .at(ctx.registration_path)
        };
    };
    // The trust state names the registration file it read.
    let config_toml = ctx.registration_path;
    if !hook_like {
        return if trust.project_trusted {
            Fact::new("verified").at(config_toml)
        } else {
            Fact::new("unverified")
                .because("project not trusted")
                .at(config_toml)
        };
    }
    if registered.status != "verified" {
        return if registered.status == "not-applicable" {
            Fact::new("not-applicable").because("no per-asset trust store")
        } else {
            Fact::new("unverified")
                .because("registration not verified")
                .at(ctx.registration_path)
        };
    }
    let entries: Vec<_> = trust
        .hooks
        .iter()
        .filter(|hook| hook.script == asset.id)
        .collect();
    if entries.is_empty() {
        Fact::new("not-applicable").because("no registered Codex hook")
    } else if !trust.project_trusted {
        Fact::new("unverified")
            .because("project not trusted")
            .at(config_toml)
    } else if entries
        .iter()
        .all(|hook| hook.status == TrustStatus::Trusted)
    {
        Fact::new("verified").at(config_toml)
    } else {
        Fact::new("unverified")
            .because("hook approval absent or modified")
            .at(config_toml)
    }
}

/// `materialized` of one asset, with the Codex plugin-script and managed-extension checks.
fn materialized_fact(ctx: &Context<'_>, asset: &Asset) -> Result<Fact, Unmodeled> {
    let cwd = ctx.loc.cwd.to_string_lossy();
    let full = posix::join(&[&cwd, &asset.path]);
    let mut fact = if asset.kind == "hook" && asset.id.contains(':') {
        observe_file(ctx.registration_path)
    } else {
        observe_file(&full)
    };
    if ctx.engine == "codex"
        && let Some(script) = &asset.plugin_script
        && fact.status == "verified"
    {
        fact = check_plugin_script(ctx, asset, script, &full, fact);
    }
    if asset.contract == "plugin managed extension" && fact.status == "verified" {
        fact = match std::fs::read(&full) {
            Ok(bytes) => {
                let needle = format!("id=\"{}\"", asset.id);
                if String::from_utf8_lossy(&bytes).contains(&needle) {
                    fact
                } else {
                    Fact::new("missing")
                        .because("managed extension absent")
                        .at(&full)
                }
            }
            Err(error) => Fact::new("unverified")
                .because(match error.raw_os_error() {
                    Some(13) => "EACCES",
                    Some(21) => "EISDIR",
                    _ => "extension unreadable",
                })
                .at(&full),
        };
    }
    Ok(fact)
}

/// A Codex plugin script that is there must still be what a render would write.
fn check_plugin_script(
    ctx: &Context<'_>,
    asset: &Asset,
    script: &PluginScript,
    full: &str,
    verified: Fact,
) -> Fact {
    let cannot = || {
        Fact::new("unverified")
            .because("plugin script cannot be verified")
            .at(full)
    };
    let Some(plugin) = ctx.plugins.iter().find(|p| p.dir == script.plugin_dir) else {
        return cannot();
    };
    let Some(placement) = plugin_script_placements(plugin, ScriptEngine::Codex)
        .into_iter()
        .find(|p| p.script.dest == script.dest)
    else {
        return cannot();
    };
    let (Some(template), Ok(bytes)) = (placement.template(), std::fs::read(full)) else {
        return cannot();
    };
    let content = String::from_utf8_lossy(&bytes);
    let managed_id = plugin_script_managed_id(&plugin.manifest_id(), &script.dest);
    let source = format!("@navori/plugin-{}", plugin.manifest_id());
    let checked = render_managed_file(&RenderManagedFileInput {
        asset: template,
        style: CommentStyle::Shell,
        existing: Some(&content),
        managed_id: &managed_id,
        source: &source,
        version: crate::STAMP_VERSION,
        config: &ctx.loc.config.data,
        extra_vars: std::collections::BTreeMap::new(),
        transform: None,
        engine: None,
        force_overwrite: false,
        ambient_floor: None,
    });
    let Ok(checked) = checked else {
        return cannot();
    };
    let authorship = navori_authorship(
        &DiskView(&ctx.loc.cwd),
        &asset.path,
        Some(&managed_id),
        false,
    );
    if checked.status != InjectStatus::Unchanged || authorship != Authorship::Ours {
        let why = if authorship == Authorship::Newer {
            "downgrade-skipped"
        } else {
            checked.status.as_str()
        };
        return Fact::new("unverified")
            .because(&format!("managed script {why}"))
            .at(full);
    }
    verified
}

/// `buildEngineEvidence(config, cwd)`.
///
/// # Errors
/// [`EvidenceError`]: see the module.
#[allow(
    clippy::too_many_lines,
    reason = "one pass per `buildEngineEvidence` branch"
)]
pub fn build_engine_evidence(
    config: &Config,
    cwd: &Path,
    env: &Env,
) -> Result<JsValue, EvidenceError> {
    let scopes = SkillScopes::new(config, cwd).map_err(|_| EvidenceError::Unmodeled)?;
    let mut rows = Vec::new();
    for loc in locations(config, cwd, true) {
        let preset = location_preset(&loc)?;
        let plugins = load_enabled_plugins(get(&loc.config.data, "plugins"))
            .map_err(|_| EvidenceError::Unmodeled)?
            .loaded;
        let loc_cwd = loc.cwd.to_string_lossy().into_owned();
        let ws = if loc.path == "." {
            ""
        } else {
            loc.path.as_str()
        };
        for engine in configured_engines(&loc.config.data).ok_or(Unmodeled)? {
            let Some(skill) = skill_engine(&engine) else {
                continue;
            };
            let scope = scopes
                .scope(skill, &loc.path, &loc.config.data)
                .map_err(|_| EvidenceError::Unmodeled)?;
            let mut plan =
                resolve_harness_plan(&loc.config.data, preset.as_ref(), engine == "claude", None);
            if scope.trimmed {
                plan.agents.clear();
                plan.hooks.clear();
            }
            let registration_path = posix::join(&[
                &loc_cwd,
                if engine == "claude" {
                    ".claude/settings.json"
                } else {
                    ".codex/config.toml"
                },
            ]);
            let registration = read_registration(&registration_path, &engine)?;
            let resolved = if engine == "codex" {
                resolve_codex_hooks(&loc.config.data, &plugins).ok_or(Unmodeled)?
            } else {
                Vec::new()
            };
            let trust = if engine == "codex" && registration.facts.status == "verified" {
                let home = match codex_home(env)? {
                    Ok(home) => home,
                    Err(message) => return Err(EvidenceError::CodexHomeRelative(message)),
                };
                let home_config =
                    read_home_config(Path::new(&posix::join(&[&home, "config.toml"])));
                Some(
                    trust_state_from(
                        home_config.as_ref(),
                        &posix::resolve(&loc_cwd, ""),
                        &registration_path,
                        &resolved,
                        ws,
                    )
                    .ok_or(Unmodeled)?,
                )
            } else {
                None
            };
            let ctx = Context {
                engine: &engine,
                loc: &loc,
                registration: &registration,
                registration_path: &registration_path,
                resolved: &resolved,
                trust: trust.as_ref(),
                ws,
                plugins: &plugins,
            };
            for asset in declared_assets(&engine, &plan, &scope.ids, &plugins, scope.trimmed) {
                let materialized = materialized_fact(&ctx, &asset)?;
                let (registered, trust_fact) = if asset.kind == "hook" || asset.kind == "script" {
                    let registered = registered_fact(&ctx, &asset);
                    let trust = trust_fact(&ctx, &asset, &registered);
                    (registered, trust)
                } else {
                    let registered =
                        Fact::new("not-applicable").because("asset uses host discovery");
                    let trust = trust_fact(&ctx, &asset, &registered);
                    (registered, trust)
                };
                rows.push(object(vec![
                    ("engine", text(&engine)),
                    ("location", text(&loc.path)),
                    ("kind", text(asset.kind)),
                    ("id", text(&asset.id)),
                    ("contract", text(asset.contract)),
                    (
                        "declared",
                        Fact::new("verified")
                            .at("resolved harness plan / enabled plugin")
                            .json(),
                    ),
                    ("materialized", materialized.json()),
                    ("registered", registered.json()),
                    ("trust", trust_fact.json()),
                    (
                        "execution",
                        object(vec![
                            ("status", text("not-run")),
                            ("reason", text("doctor does not execute host controls")),
                        ]),
                    ),
                ]));
            }
        }
    }
    Ok(JsValue::Array(rows))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::render::harness_plan::HarnessPlan;

    fn plugin_with_hook() -> LoadedPlugin {
        LoadedPlugin {
            dir: "demo".to_owned(),
            manifest: js_json::parse(
                r#"{"id":"demo","hooks":[{"event":"PreToolUse","matcher":"Bash","command":"bash .claude/scripts/x.sh","timeout":5},{"event":"Stop","command":"echo","timeout":1}]}"#,
            )
            .unwrap_or(JsValue::Null),
            native_hook_omitted: false,
            managed_assets: Vec::new(),
            script_assets: Vec::new(),
            hook_extension_assets: Vec::new(),
            skill_assets: Vec::new(),
        }
    }

    fn location() -> Location {
        Location {
            cwd: PathBuf::from("/repo"),
            config: Config {
                data: JsValue::Null,
                warnings: Vec::new(),
            },
            path: ".".to_owned(),
        }
    }

    // Covers: R73
    #[test]
    fn a_plugin_hook_is_declared_by_event_and_matcher_and_checked_against_settings() {
        let plugins = [plugin_with_hook()];
        let assets = declared_assets("claude", &HarnessPlan::default(), &[], &plugins, false);
        let ids: Vec<&str> = assets.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["demo:PreToolUse:Bash", "demo:Stop:*"]);
        assert!(
            assets
                .iter()
                .all(|a| a.contract == "plugin hook registration")
        );
        assert!(assets.iter().all(|a| a.path == ".claude/settings.json"));
        // A trimmed workspace declares no plugin assets.
        assert!(declared_assets("claude", &HarnessPlan::default(), &[], &plugins, true).is_empty());

        let mut registration =
            Registration::of(Fact::new("verified").at("/repo/.claude/settings.json"));
        registration.claude_hooks.push(ClaudeHook {
            event: "PreToolUse".to_owned(),
            matcher: "Bash".to_owned(),
            command: "bash .claude/scripts/x.sh".to_owned(),
            timeout: 5.0,
        });
        let loc = location();
        let ctx = Context {
            engine: "claude",
            loc: &loc,
            registration: &registration,
            registration_path: "/repo/.claude/settings.json",
            resolved: &[],
            trust: None,
            ws: "",
            plugins: &plugins,
        };
        assert_eq!(registered_fact(&ctx, &assets[0]).status, "verified");
        let missing = registered_fact(&ctx, &assets[1]);
        assert_eq!(
            (missing.status, missing.reason.as_deref()),
            ("missing", Some("hook event/matcher absent"))
        );
    }

    // Covers: R73
    #[test]
    fn a_codex_injection_path_follows_the_ts_replace_chain() {
        assert_eq!(
            inject_path("claude", ".claude/agents/a.md"),
            ".claude/agents/a.md"
        );
        assert_eq!(
            inject_path("codex", ".claude/agents/orchestrator.md"),
            "AGENTS.md"
        );
        assert_eq!(
            inject_path("codex", ".claude/agents/reviewer.md"),
            ".codex/agents/reviewer.toml"
        );
        // The `.md` -> `.toml` step also reaches a skill path, as in the TS.
        assert_eq!(
            inject_path("codex", ".claude/skills/publish/SKILL.md"),
            ".agents/skills/publish/SKILL.toml"
        );
    }

    // Covers: R73
    #[test]
    fn a_file_is_observed_as_verified_missing_or_not_a_file() {
        let dir = std::env::temp_dir().join(format!("navori-evidence-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).ok();
        std::fs::write(dir.join("f"), "x").ok();
        let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
        assert_eq!(observe_file(&path("f")).status, "verified");
        let absent = observe_file(&path("nope"));
        assert_eq!(
            (absent.status, absent.reason.as_deref()),
            ("missing", Some("file absent"))
        );
        let directory = observe_file(&path("sub"));
        assert_eq!(directory.reason.as_deref(), Some("expected a file"));
        let under_file = observe_file(&path("f/inside"));
        assert_eq!(
            (under_file.status, under_file.reason.as_deref()),
            ("unverified", Some("ENOTDIR"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
