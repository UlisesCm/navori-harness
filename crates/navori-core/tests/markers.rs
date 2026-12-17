//! Marker primitives that do not depend on the parser (spec 0058 T10). The inject/remove parity
//! lives in `navori-oracle-tests` (T11, T12).

use navori_core::markers::{
    CommentStyle, remove_extension_section, remove_managed_section, with_tidy_removal,
};
use navori_core::render::context::{Lang, Mode, RenderContext, max_semver};

fn context(floor: Option<&str>) -> RenderContext {
    RenderContext {
        cli_version: "0.12.2".to_owned(),
        floor: floor.map(str::to_owned),
        lang: Lang::Es,
        mode: Mode::Preview,
        now_ms: 0.0,
        pid: 1,
    }
}

// Covers: R34
#[test]
fn the_floor_only_comes_from_the_context_or_the_block_meta() {
    // Two runs side by side: no state leaks from one context to the other (the TS module
    // variable would have made the second run inherit the first floor).
    let guarded = context(Some("0.13.0"));
    let open = context(None);
    assert_eq!(guarded.floor_for(None), Some("0.13.0"));
    assert_eq!(open.floor_for(None), None);
    // `meta.floorVersion` wins over the run-wide floor, as `??` does in `marker.ts:463`.
    assert_eq!(guarded.floor_for(Some("0.1.0")), Some("0.1.0"));
    assert_eq!(open.floor_for(Some("0.1.0")), Some("0.1.0"));
}

// Covers: R34, R37
#[test]
fn max_semver_matches_marker_ts() {
    assert_eq!(max_semver(Some("0.12.0"), Some("0.13.0")), Some("0.13.0"));
    assert_eq!(max_semver(Some("0.13.0"), Some("0.12.0")), Some("0.13.0"));
    // Equal cores keep `a`, prerelease included.
    assert_eq!(
        max_semver(Some("0.13.0-rust.1"), Some("0.13.0")),
        Some("0.13.0-rust.1")
    );
    // Absent or unparseable `b` returns `a` as is, even when `a` does not parse either.
    assert_eq!(max_semver(Some("garbage"), None), Some("garbage"));
    assert_eq!(max_semver(Some("garbage"), Some("x")), Some("garbage"));
    // Absent or unparseable `a` loses to a parseable `b`.
    assert_eq!(max_semver(None, Some("1.0.0")), Some("1.0.0"));
    assert_eq!(max_semver(Some("garbage"), Some("1.0.0")), Some("1.0.0"));
}

// Covers: R40
#[test]
fn dry_run_wins_over_apply_and_unknown_languages_fall_back_to_spanish() {
    assert_eq!(Mode::from_flags(true, false), Mode::Apply);
    assert_eq!(Mode::from_flags(true, true), Mode::Preview);
    assert_eq!(Mode::from_flags(false, false), Mode::Preview);
    assert_eq!(Lang::resolve(Some("en")), Lang::En);
    assert_eq!(Lang::resolve(Some("fr")), Lang::Es);
    assert_eq!(Lang::resolve(None), Lang::Es);
}

/// #1880: removing a hook-extension block gives back the host without the block and the one
/// separator blank line the injection put before it; user text around it survives byte for byte.
/// Same fixture as the TS `removeExtensionSection` test.
// Covers: R34
#[test]
fn removing_an_extension_block_keeps_every_user_line() -> Result<(), Box<dyn std::error::Error>> {
    let fixture: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../packages/cli/src/__tests__/fixtures/extension-removal-cases.json"
    ))?)?;
    let id = fixture["id"].as_str().ok_or("id")?;
    let block = fixture["block"].as_str().ok_or("block")?;
    for case in fixture["cases"].as_array().ok_or("cases")? {
        let name = case["name"].as_str().ok_or("name")?;
        let text = format!(
            "{}{block}{}",
            case["before"].as_str().ok_or("before")?,
            case["after"].as_str().ok_or("after")?
        );
        let expected = case["expected"].as_str().ok_or("expected")?;
        assert_eq!(remove_extension_section(&text, id), expected, "{name}");
        // Nothing left to remove: unchanged.
        assert_eq!(remove_extension_section(expected, id), expected, "{name}");
    }
    Ok(())
}

const BLOCK: &str =
    "<!-- navori:managed id=\"x\" hash=\"h\" -->\nbody\n<!-- /navori:managed id=\"x\" -->";

// Covers: R34
// Divergence: remove-matches-a-fresh-render
#[test]
fn removing_a_block_keeps_the_spacing_of_a_never_injected_one() {
    let remove =
        |text: &str| with_tidy_removal(|| remove_managed_section(text, "x", CommentStyle::Html));
    // Between two blocks or paragraphs: one blank line stays (#2094).
    assert_eq!(remove(&format!("A\n\n{BLOCK}\n\nB\n")), "A\n\nB\n");
    // Last in the file: the blank line before it goes too.
    assert_eq!(remove(&format!("A\n\n{BLOCK}\n")), "A\n");
    // Not set apart by blank lines: nothing else is touched.
    assert_eq!(remove(&format!("A\n{BLOCK}\nB\n")), "A\nB\n");
    assert_eq!(remove(&format!("A\n\n{BLOCK}\nB\n")), "A\n\nB\n");
}

// Covers: R34
#[test]
fn removal_outside_remove_keeps_the_pinned_spacing() {
    let out = remove_managed_section(&format!("A\n\n{BLOCK}\n\nB\n"), "x", CommentStyle::Html);
    assert_eq!(out, "A\n\n\nB\n");
}
