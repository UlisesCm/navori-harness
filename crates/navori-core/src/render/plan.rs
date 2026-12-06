//! Core pieces of `packages/cli/src/lib/render/render-plan.ts` (spec 0058 T14): the core managed
//! asset table, `navori:if`/`navori:if-not` resolution and per-language asset paths.

use std::sync::LazyLock;

use regex::Regex;

use crate::js_json::JsValue;
use crate::render::assets;

/// `"@navori/core"`.
pub const CORE_SOURCE_ID: &str = "@navori/core";

/// Who a core block is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// `CLAUDE.md`, read by every session and subagent.
    Everyone,
    /// `.claude/context/<id>.md`, emitted by the `SessionStart` hook.
    Orchestrator,
}

/// `Layer` (`lib/render/layers.ts`, spec 0064): which file carries a rendered block once
/// `AGENTS.md` is the shared source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// Neutral text every reader can act on.
    Shared,
    /// True only on Claude Code (its tools, paths and permission model).
    Claude,
    /// Doctrine for the main agent, which a child never receives.
    Orchestrator,
}

/// `CoreManagedAsset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoreManagedAsset {
    /// Block id.
    pub id: &'static str,
    /// Path under the core package.
    pub rel_path: &'static str,
    /// Config path that gates the block.
    pub condition: Option<&'static str>,
    /// Language the base file is authored in.
    pub base_language: &'static str,
    /// Omitted from monorepo workspace renders.
    pub root_only: bool,
    /// Destination audience.
    pub audience: Audience,
    /// Explicit layer (`"claude"` keeps the block out of every prose engine).
    pub layer: Option<Layer>,
}

/// Equality condition (`path=value`) that gates the `autonomia` block and the `director` skill.
pub const AUTONOMIA_CONDITION: &str = "autonomy.mode=orchestrated";

/// `CORE_MANAGED_ASSETS`, in emission order.
pub static CORE_MANAGED_ASSETS: LazyLock<Vec<CoreManagedAsset>> = LazyLock::new(|| {
    use Audience::{Everyone, Orchestrator};
    [
        (
            "planificacion",
            "en",
            true,
            Some("harness.planTiers"),
            Orchestrator,
            None,
        ),
        (
            "plan-maestro",
            "en",
            true,
            Some("harness.masterPlan"),
            Orchestrator,
            None,
        ),
        ("orquestacion", "en", true, None, Orchestrator, None),
        ("idioma-rol", "es", true, None, Everyone, None),
        ("formato-respuesta", "es", true, None, Everyone, None),
        (
            "tipado-fuerte",
            "en",
            false,
            Some("project.typedLanguage"),
            Everyone,
            None,
        ),
        ("operaciones-seguras", "en", true, None, Everyone, None),
        ("arranque-sesion", "en", true, None, Orchestrator, None),
        // Spec 0073 E4 (divergence `autonomia-block-and-director-skill`): doctrine for the
        // director role, rendered to every engine only with `autonomy.mode == "orchestrated"`.
        (
            "autonomia",
            "en",
            true,
            Some(AUTONOMIA_CONDITION),
            Orchestrator,
            None,
        ),
        ("sdd", "en", true, Some("sdd.enabled"), Everyone, None),
        ("intake-tickets", "en", true, None, Everyone, None),
        ("code-discovery-routing", "en", true, None, Everyone, None),
        // Spec 0064: what is true only on Claude Code; only `CLAUDE.md` carries it.
        (
            "claude-apendice",
            "en",
            true,
            None,
            Everyone,
            Some(Layer::Claude),
        ),
    ]
    .into_iter()
    .map(
        |(id, base_language, root_only, condition, audience, layer)| CoreManagedAsset {
            id,
            // Built once for the process lifetime, like the TS module constant.
            rel_path: Box::leak(format!("core-assets/managed/{id}.md").into_boxed_str()),
            condition,
            base_language,
            root_only,
            audience,
            layer,
        },
    )
    .collect()
});

/// `EXCLUDABLE_BLOCK_IDS`.
pub const EXCLUDABLE_BLOCK_IDS: [&str; 2] = ["orquestacion", "sdd"];

/// `UnbalancedConditionMarkerError` message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnbalancedConditionMarker(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkerKind {
    If,
    IfNot,
}

impl MarkerKind {
    const fn label(self) -> &'static str {
        match self {
            Self::If => "if",
            Self::IfNot => "if-not",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token<'a> {
    Text(&'a str),
    Open(MarkerKind, &'a str),
    Close(MarkerKind),
}

static CONDITION_TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"<!-- navori:(if|if-not) ([A-Za-z0-9_]+) -->|<!-- /navori:(if|if-not) -->").ok()
});

fn kind(text: &str) -> MarkerKind {
    if text == "if" {
        MarkerKind::If
    } else {
        MarkerKind::IfNot
    }
}

fn tokenize(content: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut last = 0;
    let Some(re) = CONDITION_TOKEN.as_ref() else {
        return vec![Token::Text(content)];
    };
    for captures in re.captures_iter(content) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        if whole.start() > last {
            tokens.push(Token::Text(&content[last..whole.start()]));
        }
        match (captures.get(1), captures.get(2), captures.get(3)) {
            (Some(open), Some(key), _) => {
                tokens.push(Token::Open(kind(open.as_str()), key.as_str()))
            }
            (_, _, Some(close)) => tokens.push(Token::Close(kind(close.as_str()))),
            _ => {}
        }
        last = whole.end();
    }
    if last < content.len() {
        tokens.push(Token::Text(&content[last..]));
    }
    tokens
}

/// `body.startsWith("\n") && body.endsWith("\n") ? body.slice(1, -1) : body`; a lone `"\n"`
/// slices to `""`.
fn without_markers(body: &str) -> &str {
    if body.starts_with('\n') && body.ends_with('\n') {
        body.get(1..body.len() - 1).unwrap_or_default()
    } else {
        body
    }
}

fn resolve(
    tokens: &[Token<'_>],
    pos: &mut usize,
    enabled: &dyn Fn(&str) -> bool,
    depth: usize,
) -> Result<String, UnbalancedConditionMarker> {
    let mut out = String::new();
    while let Some(token) = tokens.get(*pos) {
        let (open_kind, key) = match token {
            Token::Close(close) => {
                if depth == 0 {
                    return Err(UnbalancedConditionMarker(format!(
                        "Unmatched closing marker <!-- /navori:{} --> at token index {} has no opener",
                        close.label(),
                        *pos
                    )));
                }
                return Ok(out);
            }
            Token::Text(text) => {
                *pos += 1;
                out.push_str(text);
                continue;
            }
            Token::Open(open_kind, key) => (*open_kind, *key),
        };
        *pos += 1;
        let open_index = *pos - 1;
        let body = resolve(tokens, pos, enabled, depth + 1)?;
        match tokens.get(*pos) {
            None => {
                return Err(UnbalancedConditionMarker(format!(
                    "Unclosed marker <!-- navori:{} {key} --> opened at token index {open_index} reaches end of input without a matching </navori:{}>",
                    open_kind.label(),
                    open_kind.label()
                )));
            }
            Some(Token::Close(close)) if *close == open_kind => {}
            Some(other) => {
                let label = match other {
                    Token::Close(close) => close.label(),
                    _ => "unknown",
                };
                return Err(UnbalancedConditionMarker(format!(
                    "Marker <!-- navori:{} {key} --> opened at token index {open_index} is closed by mismatched <!-- /navori:{label} --> at token index {}",
                    open_kind.label(),
                    *pos
                )));
            }
        }
        *pos += 1;
        let show = match open_kind {
            MarkerKind::If => enabled(key),
            MarkerKind::IfNot => !enabled(key),
        };
        if show {
            out.push_str(without_markers(&body));
        }
    }
    Ok(out)
}

fn get<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

/// `config.engines?.includes(engine)`: an absent or non-array `engines` includes nothing.
pub(crate) fn engines_include(config: &JsValue, engine: &str) -> bool {
    matches!(get(config, "engines"), Some(JsValue::Array(engines))
        if engines.iter().any(|e| matches!(e, JsValue::String(s) if s.is(engine))))
}

/// `HARNESS_DEFAULTS[key] ?? true` (`HarnessSchema.parse({})`): only the opt-in flags default to
/// off; `authoring` joined them in #1484.
fn harness_default(key: &str) -> bool {
    !matches!(
        key,
        "scribeOwnsMarkdown" | "planTiers" | "codexIntegration" | "masterPlan" | "authoring"
    )
}

/// `conditionOrchestration`: resolves `navori:if`/`navori:if-not` for `engine`.
///
/// # Errors
/// An unbalanced marker structure, with the TS message.
pub fn condition_orchestration(
    content: &str,
    config: &JsValue,
    engine: &str,
) -> Result<String, UnbalancedConditionMarker> {
    let enabled = |key: &str| -> bool {
        match key {
            "onCodex" => engine == "codex",
            "onClaude" => engine == "claude",
            "onPi" => engine == "pi",
            // The layered shape (spec 0064): Claude, or `agents-md` next to Pi.
            "onLayered" => {
                engine == "claude" || (engine == "agents-md" && engines_include(config, "pi"))
            }
            "sdd" => {
                get(config, "sdd").and_then(|sdd| get(sdd, "enabled"))
                    != Some(&JsValue::Bool(false))
            }
            _ => match get(config, "harness").and_then(|harness| get(harness, key)) {
                Some(JsValue::Bool(explicit)) => *explicit,
                _ => harness_default(key),
            },
        }
    };
    let tokens = tokenize(content);
    let mut pos = 0;
    resolve(&tokens, &mut pos, &enabled, 0)
}

/// `resolveAssetPath`: core-relative path served for `language`, and whether that is a fallback
/// from a Spanish base the repo did not ask for.
#[must_use]
pub fn resolve_asset_path(asset: &CoreManagedAsset, language: &str) -> (String, bool) {
    let base = asset.base_language;
    if language == base {
        return (asset.rel_path.to_owned(), false);
    }
    let translated = asset
        .rel_path
        .strip_prefix("core-assets/managed/")
        .map_or_else(
            || asset.rel_path.to_owned(),
            |rest| format!("core-assets/managed/{language}/{rest}"),
        );
    if assets::core(&translated).is_some() {
        return (translated, false);
    }
    (asset.rel_path.to_owned(), base == "es")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{AUTONOMIA_CONDITION, CORE_MANAGED_ASSETS};
    use crate::js_json::{JsValue, parse};
    use crate::render::block_plan::{PlanOptions, compute_render_plan, resolve_condition};
    use crate::render::doc_budget::{CEILINGS, count_words};

    fn config(text: &str) -> JsValue {
        parse(text).unwrap_or(JsValue::Null)
    }

    fn autonomia_body(cfg: &str, engine: &str) -> Option<String> {
        let options = PlanOptions {
            engine: Some(engine.to_owned()),
            ..PlanOptions::default()
        };
        let plan = compute_render_plan("", &config(cfg), Path::new("."), &options).ok()?;
        plan.entries
            .iter()
            .find(|e| e.asset.id() == "autonomia")
            .map(|e| e.new_content.clone().unwrap_or_default())
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn equality_condition_matches_only_the_exact_string() {
        let on = config(r#"{"autonomy":{"mode":"orchestrated"}}"#);
        assert!(resolve_condition(&on, AUTONOMIA_CONDITION));
        for text in [
            r#"{"autonomy":{"mode":"routine"}}"#,
            r#"{"autonomy":{"mode":"off"}}"#,
            r#"{"autonomy":{"mode":true}}"#,
            r#"{"autonomy":"orchestrated"}"#,
            r#"{}"#,
        ] {
            assert!(
                !resolve_condition(&config(text), AUTONOMIA_CONDITION),
                "{text}"
            );
        }
        // The truthy walk is unchanged.
        assert!(resolve_condition(&on, "autonomy.mode"));
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn autonomia_renders_to_every_engine_only_when_orchestrated() {
        let on = r#"{"name":"d","engines":["claude"],"autonomy":{"mode":"orchestrated"}}"#;
        for engine in ["claude", "codex", "pi", "agents-md", "cursor", "copilot"] {
            let body = autonomia_body(on, engine);
            assert!(
                body.is_some_and(|b| b.contains("Orchestrated autonomy")),
                "{engine}"
            );
        }
        for off in [
            r#"{"name":"d","engines":["claude"]}"#,
            r#"{"name":"d","engines":["claude"],"autonomy":{"mode":"off"}}"#,
            r#"{"name":"d","engines":["claude"],"autonomy":{"mode":"routine"}}"#,
        ] {
            assert_eq!(autonomia_body(off, "claude"), None, "{off}");
        }
    }

    // Divergence: autonomia-block-and-director-skill
    #[test]
    fn autonomia_block_stays_within_its_ceiling() {
        let on = r#"{"name":"d","engines":["claude"],"autonomy":{"mode":"orchestrated"}}"#;
        let ceiling = CEILINGS
            .iter()
            .find(|(id, _)| *id == "autonomia")
            .map(|(_, c)| *c);
        let words = autonomia_body(on, "claude").map(|b| count_words(&b));
        assert!(
            matches!((words, ceiling), (Some(w), Some(c)) if w <= c),
            "{words:?} vs {ceiling:?}"
        );
        assert!(CORE_MANAGED_ASSETS.iter().any(|a| a.id == "autonomia"));
    }
}
