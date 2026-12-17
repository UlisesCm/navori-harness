//! The part of `lib/codex/model-catalog.ts` the render uses (spec 0059 T19, D37): a `codexMap`
//! value resolved against the local Codex catalog (`models_cache.json` under `CODEX_HOME`), with
//! the last-known fallback and the never-downgrade rule against the model already rendered.
//!
//! `inspectCodexCatalog` (catalog freshness evidence) feeds no render output and is not ported.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use crate::js_json::{self, JsValue};

/// `CODEX_FAMILY_FALLBACK`: last-known model id per family (spec 0041 R32).
pub const CODEX_FAMILY_FALLBACK: [(&str, &str); 3] = [
    ("sol", "gpt-6-sol"),
    ("luna", "gpt-6-luna"),
    ("astra", "gpt-6-astra"),
];

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// `CodexModelSource`: how a `codexMap` value became the rendered model id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexModelSource {
    /// Highest catalog model of the family.
    Family,
    /// A full id, kept verbatim.
    Pin,
    /// Last-known id (or the value itself) because the catalog had no model of the family.
    Fallback,
    /// The model already rendered, kept by the never-downgrade rule.
    Rendered,
}

impl CodexModelSource {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Family => "family",
            Self::Pin => "pin",
            Self::Fallback => "fallback",
            Self::Rendered => "rendered",
        }
    }
}

/// `CodexModelResolution`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexModelResolution {
    /// Rendered model id.
    pub model: String,
    /// How it was chosen.
    pub source: CodexModelSource,
    /// The family whose catalog lookup failed, when `source` is `Fallback`.
    pub family: Option<String>,
}

/// The resolution is left to the TS: the family is `constructor` (`CODEX_FAMILY_FALLBACK[value]`
/// reads a function from `Object.prototype`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelDelegate;

/// `isCodexFamily`: `/^[a-z]+$/` — a bare lowercase word names a family, anything else is a pin.
#[must_use]
pub fn is_codex_family(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_lowercase())
}

/// `defaultCodexCatalogPath`: `<codexHome()>/models_cache.json`, or `None` when `CODEX_HOME` is
/// relative or the home directory is unusable (where `codexHome()` throws).
#[must_use]
pub fn default_codex_catalog_path() -> Option<PathBuf> {
    codex_home().map(|home| home.join("models_cache.json"))
}

/// `codexHome()`: `$CODEX_HOME` when set and non-empty (it must be absolute), else `~/.codex`.
#[must_use]
pub fn codex_home() -> Option<PathBuf> {
    match std::env::var_os("CODEX_HOME") {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            path.is_absolute().then_some(path)
        }
        _ => std::env::home_dir()
            .filter(|home| home.is_absolute() && !home.as_os_str().is_empty())
            .map(|home| home.join(".codex")),
    }
}

/// `readCodexCatalogSlugs`: the string `slug` of each `models[]` entry. A missing file or an
/// unexpected shape yields no slugs.
///
/// # Errors
///
/// Divergence: JSON this parser cannot model (a `__proto__` key, a lone surrogate, nesting past
/// the parser's limit, an overflowing number) is read like invalid JSON: no slugs. The TS reads
/// the slugs it holds. `catalog_discarded` names the case so render can warn (#2081).
#[must_use]
pub fn read_codex_catalog_slugs(catalog: Option<&Path>) -> Vec<String> {
    let Some(bytes) = catalog.and_then(|path| std::fs::read(path).ok()) else {
        return Vec::new();
    };
    // `JSON.parse` failing is caught by the TS (no slugs).
    let Ok(JsValue::Object(root)) = js_json::parse_checked(&String::from_utf8_lossy(&bytes)) else {
        return Vec::new();
    };
    let Some(JsValue::Array(models)) = root.get("models") else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|entry| match entry {
            JsValue::Object(entry) => match entry.get("slug") {
                // A slug with a lone surrogate never parses as `gpt-<version>-<family>`, so
                // dropping it here changes no resolution.
                Some(JsValue::String(slug)) => slug.to_rust(),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Whether the catalog is readable JSON that this parser cannot model, so its slugs were dropped
/// ([`read_codex_catalog_slugs`]).
#[must_use]
pub fn catalog_discarded(catalog: Option<&Path>) -> bool {
    catalog
        .and_then(|path| std::fs::read(path).ok())
        .is_some_and(|bytes| {
            matches!(
                js_json::parse_checked(&String::from_utf8_lossy(&bytes)),
                Err(js_json::ParseFailure::Unmodeled)
            )
        })
}

/// `CodexCatalogEvidence`: what a local catalog lists, never proof of its freshness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEvidence {
    /// `unknown` or `degraded`: `doctor` supplies no provenance, so `current` and `obsolete`
    /// cannot be reached.
    pub status: &'static str,
    /// The compatible slugs.
    pub slugs: Vec<String>,
    /// Why the catalog is not trusted.
    pub diagnostics: Vec<String>,
}

/// `inspectCodexCatalog(catalogPath)` without provenance.
///
/// Divergence: JSON this parser cannot model reads as degraded with its own diagnostic, no slugs.
#[must_use]
pub fn inspect_codex_catalog(catalog: Option<&Path>) -> CatalogEvidence {
    let degraded = |message: &str| CatalogEvidence {
        status: "degraded",
        slugs: Vec::new(),
        diagnostics: vec![message.to_owned()],
    };
    let Some(path) = catalog else {
        return degraded("catalog unavailable");
    };
    let Ok(bytes) = std::fs::read(path) else {
        return degraded("catalog unavailable or invalid JSON");
    };
    let parsed = match js_json::parse_checked(&String::from_utf8_lossy(&bytes)) {
        Ok(parsed) => parsed,
        Err(js_json::ParseFailure::Invalid(_)) => {
            return degraded("catalog unavailable or invalid JSON");
        }
        Err(js_json::ParseFailure::Unmodeled) => return degraded("catalog not modelable"),
    };
    let Some(JsValue::Array(models)) = (match &parsed {
        JsValue::Object(root) => root.get("models"),
        _ => None,
    }) else {
        return degraded("malformed catalog");
    };
    let mut slugs = Vec::new();
    let mut diagnostics = Vec::new();
    for entry in models {
        let slug = match entry {
            JsValue::Object(entry) => match entry.get("slug") {
                Some(JsValue::String(slug)) => {
                    slug.to_rust().filter(|slug| parse_slug(slug).is_some())
                }
                _ => None,
            },
            _ => None,
        };
        match slug {
            Some(slug) => slugs.push(slug),
            None => diagnostics.push("unknown catalog entry format".to_owned()),
        }
    }
    if slugs.is_empty() {
        diagnostics.push("no compatible catalog entries".to_owned());
        return CatalogEvidence {
            status: "degraded",
            slugs,
            diagnostics,
        };
    }
    diagnostics.push("catalog freshness lacks bound source/timestamp/context".to_owned());
    CatalogEvidence {
        status: "unknown",
        slugs,
        diagnostics,
    }
}

/// A parsed `gpt-<version>-<family>` slug.
struct Slug<'a> {
    version: Vec<u64>,
    family: &'a str,
}

/// `Number(part)` when it is a safe integer: `/\d+/` digits only, so leading zeros drop.
fn safe_integer(digits: &str) -> Option<u64> {
    let significant = digits.trim_start_matches('0');
    if significant.len() > 16 {
        return None;
    }
    let value = if significant.is_empty() {
        0
    } else {
        significant.parse::<u64>().ok()?
    };
    (value <= MAX_SAFE_INTEGER).then_some(value)
}

/// `parseSlug`: `/^gpt-(\d+(?:\.\d+)*)-([a-z]+)$/` with every version part a safe integer.
fn parse_slug(slug: &str) -> Option<Slug<'_>> {
    let rest = slug.strip_prefix("gpt-")?;
    let (version, family) = rest.rsplit_once('-')?;
    if !is_codex_family(family) {
        return None;
    }
    let parts = version
        .split('.')
        .map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| safe_integer(part))
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Slug {
        version: parts,
        family,
    })
}

/// `compareVersions`: numeric, component-wise, missing parts read as 0.
fn compare_versions(a: &[u64], b: &[u64]) -> Ordering {
    (0..a.len().max(b.len()))
        .map(|i| {
            a.get(i)
                .copied()
                .unwrap_or(0)
                .cmp(&b.get(i).copied().unwrap_or(0))
        })
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// `highestOfFamily`: the highest-version slug of `family`; the first wins a tie.
#[must_use]
pub fn highest_of_family<'a>(family: &str, slugs: &'a [String]) -> Option<&'a str> {
    let mut best: Option<(&str, Vec<u64>)> = None;
    for slug in slugs {
        let Some(parsed) = parse_slug(slug).filter(|parsed| parsed.family == family) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(_, top)| compare_versions(&parsed.version, top).is_gt())
        {
            best = Some((slug, parsed.version));
        }
    }
    best.map(|(slug, _)| slug)
}

/// `resolveCodexModelValue`: a pin verbatim; a family to its highest catalog model, kept at the
/// rendered `previous` when that is newer (stale catalog) or, without a catalog match, when it is
/// at least the last-known fallback.
///
/// # Errors
/// [`ModelDelegate`] for `constructor` without a catalog match.
pub fn resolve_codex_model_value(
    value: &str,
    catalog: Option<&Path>,
    previous: Option<&str>,
) -> Result<CodexModelResolution, ModelDelegate> {
    let resolution = |model: &str, source| CodexModelResolution {
        model: model.to_owned(),
        source,
        family: None,
    };
    if !is_codex_family(value) {
        return Ok(resolution(value, CodexModelSource::Pin));
    }
    let slugs = read_codex_catalog_slugs(catalog);
    let prev = previous.and_then(|previous| {
        parse_slug(previous)
            .filter(|parsed| parsed.family == value)
            .map(|parsed| (previous, parsed.version))
    });
    if let Some(found) = highest_of_family(value, &slugs) {
        if let (Some((previous, version)), Some(top)) = (&prev, parse_slug(found))
            && compare_versions(version, &top.version).is_gt()
        {
            return Ok(resolution(previous, CodexModelSource::Rendered));
        }
        return Ok(resolution(found, CodexModelSource::Family));
    }
    if value == "constructor" {
        return Err(ModelDelegate);
    }
    let fallback = CODEX_FAMILY_FALLBACK
        .iter()
        .find_map(|(family, id)| (*family == value).then_some(*id));
    if let (Some((previous, version)), Some(floor)) = (&prev, fallback.and_then(parse_slug))
        && compare_versions(version, &floor.version).is_ge()
    {
        return Ok(resolution(previous, CodexModelSource::Rendered));
    }
    Ok(CodexModelResolution {
        model: fallback.unwrap_or(value).to_owned(),
        source: CodexModelSource::Fallback,
        family: Some(value.to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R73
    #[test]
    fn the_catalog_evidence_never_claims_freshness() {
        let dir = std::env::temp_dir().join(format!("navori-catalog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        let write = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, body).ok();
            path
        };
        let none = Some(inspect_codex_catalog(None));
        assert_eq!(
            none.map(|e| (e.status, e.diagnostics)),
            Some(("degraded", vec!["catalog unavailable".to_owned()]))
        );
        let missing = Some(inspect_codex_catalog(Some(&dir.join("absent.json"))));
        assert_eq!(
            missing.map(|e| e.diagnostics),
            Some(vec!["catalog unavailable or invalid JSON".to_owned()])
        );
        let malformed = Some(inspect_codex_catalog(Some(&write("m.json", "[]"))));
        assert_eq!(
            malformed.map(|e| e.diagnostics),
            Some(vec!["malformed catalog".to_owned()])
        );
        let mixed = Some(inspect_codex_catalog(Some(&write(
            "x.json",
            r#"{"models":[{"slug":"gpt-6-sol"},{"slug":"bogus"},{"nope":1}]}"#,
        ))));
        assert_eq!(
            mixed,
            Some(CatalogEvidence {
                status: "unknown",
                slugs: vec!["gpt-6-sol".to_owned()],
                diagnostics: vec![
                    "unknown catalog entry format".to_owned(),
                    "unknown catalog entry format".to_owned(),
                    "catalog freshness lacks bound source/timestamp/context".to_owned(),
                ],
            })
        );
        let empty = Some(inspect_codex_catalog(Some(&write(
            "e.json",
            r#"{"models":[{"slug":"x"}]}"#,
        ))));
        assert_eq!(empty.map(|e| e.status), Some("degraded"));
        std::fs::remove_dir_all(&dir).ok();
    }

    // Divergence: codex-catalog-unmodeled-is-empty
    #[test]
    fn a_catalog_this_parser_cannot_model_gives_no_slugs_and_its_own_diagnostic() {
        let dir = std::env::temp_dir().join(format!("navori-catalog-unm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("models_cache.json");
        std::fs::write(&path, r#"{"__proto__":{},"models":[{"slug":"gpt-6-sol"}]}"#).ok();
        assert!(catalog_discarded(Some(&path)));
        assert!(read_codex_catalog_slugs(Some(&path)).is_empty());
        let evidence = inspect_codex_catalog(Some(&path));
        assert_eq!(evidence.status, "degraded");
        assert_eq!(
            evidence.diagnostics,
            vec!["catalog not modelable".to_owned()]
        );
        let resolved = resolve_codex_model_value("sol", Some(&path), None);
        assert_eq!(
            resolved.map(|r| r.source),
            Ok(CodexModelSource::Fallback),
            "a discarded catalog falls back like a broken one"
        );
        std::fs::write(&path, "{ nope").ok();
        assert!(!catalog_discarded(Some(&path)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn versions_compare_numerically_and_leading_zeros_drop() {
        let slugs = ["gpt-6-sol", "gpt-6.1-sol", "gpt-5.10-sol", "gpt-06.1-sol"].map(String::from);
        assert_eq!(highest_of_family("sol", &slugs), Some("gpt-6.1-sol"));
        assert!(parse_slug("gpt-9007199254740992-sol").is_none());
        assert!(parse_slug("gpt-9007199254740991-sol").is_some());
        assert!(parse_slug("gpt-6..1-sol").is_none());
    }
}
