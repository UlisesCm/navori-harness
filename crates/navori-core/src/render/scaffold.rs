//! What navori itself writes OUTSIDE its managed blocks, for the file kinds a retire path can reach
//! (#1610). A bounded port of `lib/render/scaffold.ts` (#1604): hook/script `.sh`, agent `.toml`,
//! `openai.yaml`, and the `.md` of skills, agents and context. The prose files (`CLAUDE.md`,
//! `AGENTS.md`, copilot, cursor, `config.toml`, `navori.rules`, `.gitignore`) are NOT ported: no
//! retire path reaches them, and a kind without scaffold treats every non-blank line as the user's,
//! which is the safe direction.

use crate::integrity::{is_js_whitespace, js_trim_end};
use crate::js_json::{JsObject, JsValue};
use crate::markers::CommentStyle;
use crate::posix::js_trim;
use crate::render::assets;
use crate::render::interpolate::{InterpolateOptions, interpolate};
use crate::render::managed_file::parse_asset;

/// Which pool of bundled extension zones a file kind compares against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZonePool {
    /// Hook and script `.sh`.
    Script,
    /// Agent, skill and context `.md`.
    Markdown,
}

/// `ScaffoldKind`, without the prose `lines` (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScaffoldKind {
    /// Marker syntax of the writer of this kind, by extension; `None` keeps the file whole.
    pub style: Option<CommentStyle>,
    /// Frontmatter is seeded before the blocks.
    pub frontmatter: bool,
    /// The kind may open with a shebang.
    pub shebang: bool,
    /// The kind ends with an extension zone the bundled assets seed.
    pub seeded_zone: Option<ZonePool>,
}

const FRONTMATTER_DIRS: [&str; 4] = [
    ".claude/skills/",
    ".claude/agents/",
    ".claude/context/",
    ".agents/skills/",
];

const fn style_of_extension(ext: &str) -> Option<CommentStyle> {
    match ext.as_bytes() {
        b".sh" | b".toml" | b".yaml" | b".yml" | b".rules" => Some(CommentStyle::Shell),
        b".md" | b".mdc" => Some(CommentStyle::Html),
        _ => None,
    }
}

/// `scaffoldKindOf` for the ported kinds.
#[must_use]
pub fn scaffold_kind_of(rel: &str) -> ScaffoldKind {
    let base = rel.rsplit('/').next().unwrap_or(rel);
    let ext = match base.rfind('.') {
        Some(dot) if dot > 0 => &base[dot..],
        _ => "",
    };
    let mut kind = ScaffoldKind {
        style: if base == ".gitignore" {
            Some(CommentStyle::Shell)
        } else {
            style_of_extension(ext)
        },
        frontmatter: false,
        shebang: false,
        seeded_zone: None,
    };
    if ext == ".sh" {
        kind.shebang = true;
        kind.seeded_zone = Some(ZonePool::Script);
    } else if ext == ".md" && FRONTMATTER_DIRS.iter().any(|dir| rel.starts_with(dir)) {
        kind.frontmatter = true;
        kind.seeded_zone = Some(ZonePool::Markdown);
    }
    kind
}

/// `normalizeZone`: CRLF folded, trailing whitespace dropped per line, blank runs capped at ONE
/// blank line, ends trimmed.
#[must_use]
pub fn normalize_zone(text: &str) -> String {
    let folded = text.replace("\r\n", "\n");
    let joined = folded
        .split('\n')
        .map(js_trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newlines = 0usize;
    for ch in joined.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(ch);
            }
        } else {
            newlines = 0;
            out.push(ch);
        }
    }
    js_trim(&out).to_owned()
}

/// The zones of the bundled assets, unrendered: `(scripts, markdown)`. `bundledZones`: the walk
/// stops at depth 6 below `core-assets`.
fn bundled_zones() -> (Vec<String>, Vec<String>) {
    const ROOT: &str = "packages/core/core-assets/";
    let (mut script, mut markdown) = (Vec::new(), Vec::new());
    for (path, bytes) in assets::under(ROOT) {
        let relative = &path[ROOT.len()..];
        if relative.matches('/').count() > 6 {
            continue;
        }
        let is_script = relative.ends_with(".sh");
        if !is_script && !relative.ends_with(".md") {
            continue;
        }
        let style = if is_script {
            CommentStyle::Shell
        } else {
            CommentStyle::Html
        };
        let asset = parse_asset(&String::from_utf8_lossy(bytes), style);
        if let Some(template) = asset.user_template {
            if is_script {
                &mut script
            } else {
                &mut markdown
            }
            .push(template);
        }
    }
    (script, markdown)
}

/// `config` as `init` saw it, before `project.criticalAreas` / `project.legacyPaths` were declared.
fn config_at_init(config: &JsValue) -> JsValue {
    let JsValue::Object(root) = config else {
        return config.clone();
    };
    let Some(JsValue::Object(project)) = root.get("project") else {
        return config.clone();
    };
    let mut project: JsObject = project.clone();
    project.insert("criticalAreas", JsValue::Array(Vec::new()));
    project.insert("legacyPaths", JsValue::Array(Vec::new()));
    let mut root = root.clone();
    root.insert("project", JsValue::Object(project));
    JsValue::Object(root)
}

/// Every zone text a render could have left in a file written with `config`: the bundled
/// templates interpolated as the engines do, in the current render and in the `init`-time one.
fn zones_for(pool: ZonePool, config: &JsValue) -> Vec<String> {
    let (script, markdown) = bundled_zones();
    let templates = match pool {
        ZonePool::Script => script,
        ZonePool::Markdown => markdown,
    };
    let at_init = config_at_init(config);
    let options = InterpolateOptions::default();
    templates
        .iter()
        .flat_map(|template| {
            [config, &at_init].map(|cfg| normalize_zone(&interpolate(template, cfg, &options)))
        })
        .collect()
}

/// `isSeededZone`: `text` (normalized) is EXACTLY a zone the bundled assets of this pool seed.
#[must_use]
pub fn is_seeded_zone(pool: ZonePool, text: &str, config: &JsValue) -> bool {
    zones_for(pool, config).iter().any(|zone| zone == text)
}

/// `body.replace(/^\s*#![^\n]*\n?/, "")`.
fn strip_shebang(body: &str) -> &str {
    let rest = body.trim_start_matches(is_js_whitespace);
    if !rest.starts_with("#!") {
        return body;
    }
    rest.find('\n').map_or("", |newline| &rest[newline + 1..])
}

/// `hasUserTextOutside`: something other than navori's scaffold sits in `stripped` (the file with
/// its blocks cut). Conservative: an unrecognised line is the user's.
#[must_use]
pub fn has_user_text_outside(rel: &str, stripped: &str, config: &JsValue) -> bool {
    let kind = scaffold_kind_of(rel);
    let body = if kind.frontmatter {
        crate::render::frontmatter::split_frontmatter(stripped).body
    } else {
        stripped
    };
    let Some(pool) = kind.seeded_zone else {
        return !js_trim(body).is_empty();
    };
    let body = if kind.shebang {
        strip_shebang(body)
    } else {
        body
    };
    let text = normalize_zone(body);
    !text.is_empty() && !is_seeded_zone(pool, &text, config)
}
