//! Strings of `packages/cli/src/lib/i18n.ts` emitted by native code, per locale. Only the entries
//! the ported commands print live here; each one is checked against the TS by the parity tests.
//!
//! One file per area, named after the `lib/i18n.ts` key namespace its items mirror (`common`,
//! `engine`, `render`, `sync`, `remove`, `adopt`, `blocks`) or after the command whose text type
//! it holds (`status`, `doctor`, `init`, ...). A new port adds its texts to its own file here and
//! one `mod` plus one `pub use` line below, never to a shared tail, so every path
//! `crate::i18n::<name>` stays flat.

mod add;
mod adopt;
mod blocks;
mod cli_update;
mod codex_trust;
mod common;
mod configure;
mod doctor;
mod engine;
mod init;
mod refresh;
mod remove;
mod render;
mod status;
mod sync;

pub use add::*;
pub use adopt::*;
pub use blocks::*;
pub use cli_update::*;
pub use codex_trust::*;
pub use common::*;
pub use configure::*;
pub use doctor::*;
pub use engine::*;
pub use init::*;
pub use refresh::*;
pub use remove::*;
pub use render::*;
pub use status::*;
pub use sync::*;

#[cfg(test)]
mod tests {
    use crate::config;
    use crate::js_json::JsValue;
    use crate::render::context::Lang;
    use crate::render::interpolate::placeholder_fallback;

    /// Rust twin of the three `placeholderFallback("project.criticalAreas", DEFAULT_LANG)` cases
    /// of `repo-config-gate.test.ts` (#508.2): an undeclared `project.criticalAreas` renders the
    /// generic placeholder (the same identifiers in every locale), this repo's own config
    /// declares real areas instead, and those are not the placeholder's list restated.
    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn placeholder_fallback_fills_missing_keys_from_english() {
        const PLACEHOLDER: &str = "auth, permissions, payments, data integrity";
        // Anti-false-green: the comparison below only means something while this is the fallback.
        for lang in [Lang::Es, Lang::En] {
            assert_eq!(
                placeholder_fallback("project.criticalAreas", lang),
                PLACEHOLDER
            );
        }

        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../navori.config.json");
        let bytes = std::fs::read(path).expect("this repo's navori.config.json");
        let parsed = config::read(&bytes).expect("this repo's config reads");
        let JsValue::Object(root) = &parsed.data else {
            panic!("config data is not an object");
        };
        let Some(JsValue::Object(project)) = root.get("project") else {
            panic!("this repo's config has no `project`");
        };
        let Some(JsValue::Array(areas)) = project.get("criticalAreas") else {
            panic!("this repo's config has no `project.criticalAreas`");
        };
        let declared: Vec<String> = areas
            .iter()
            .filter_map(|area| match area {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect();

        // Declared, so no asset renders the placeholder.
        assert!(
            !declared.is_empty(),
            "project.criticalAreas must be declared"
        );
        // Not the placeholder list restated.
        assert_ne!(declared.join(", "), PLACEHOLDER);
        let generic: Vec<&str> = PLACEHOLDER.split(", ").collect();
        let restated: Vec<&String> = declared
            .iter()
            .filter(|area| generic.contains(&area.trim().to_lowercase().as_str()))
            .collect();
        assert!(
            restated.is_empty(),
            "these are the generic placeholder's areas, not this repo's: {restated:?}"
        );
    }
}
