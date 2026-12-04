//! #1880 (C2, C3): the predicate that decides whether the guard's routing dependency applies
//! (`Hook::active_deps`, on bytes) and the one that turns the native search lane on
//! (`Rendered::from_script`, on text) must never disagree. One shared fixture, also asserted by
//! the TS `activeDeps` in `native-hook.test.ts`.

use std::error::Error;

use navori_core::manifest::Manifest;
use navori_hooks::hooks::guard_destructive::Rendered;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../packages/cli/src/__tests__/fixtures/active-deps-cases.json"
);
const ROUTING: &str = "scripts/guard-search-routing.sh";
/// The four assignments `Rendered::from_script` needs before it reads the lane.
const PRELUDE: &str = "base=main\nnv_pi_rules=-\nnv_owned_paths=-\nnavori_pg_lane=0\n";

#[test]
fn the_dependency_and_the_search_lane_follow_the_same_predicate() -> Result<(), Box<dyn Error>> {
    let manifest = Manifest::embedded()?;
    let hook = manifest
        .hooks
        .get("guard-destructive")
        .ok_or("guard-destructive")?;
    let fixture: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(FIXTURE)?)?;
    assert_eq!(fixture["block"], "tgrep-search-lane");
    for case in fixture["cases"].as_array().ok_or("cases")? {
        let name = case["name"].as_str().ok_or("name")?;
        let expected = case["hasBlock"].as_bool().ok_or("hasBlock")?;
        let mut bytes = PRELUDE.as_bytes().to_vec();
        bytes.extend_from_slice(case["script"].as_str().ok_or("script")?.as_bytes());
        if let Some(hex) = case["suffixHex"].as_str() {
            for pair in hex.as_bytes().chunks(2) {
                bytes.push(u8::from_str_radix(std::str::from_utf8(pair)?, 16)?);
            }
        }
        assert_eq!(
            hook.active_deps(&bytes).contains(&ROUTING),
            expected,
            "active_deps: {name}"
        );
        // The guard defers on a script that is not UTF-8 (hook_facts), so only text is compared.
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let rendered = Rendered::from_script(text).ok_or("rendered assignments")?;
            assert_eq!(rendered.search_lane, expected, "from_script: {name}");
        }
    }
    Ok(())
}
