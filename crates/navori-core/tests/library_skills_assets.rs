//! Registry integrity of the library skills: every id in `LIBRARY_SKILLS` ships its asset under
//! `packages/core/core-assets/lib-skills/`. Ported from the retired TS suite
//! `lib/assets/__tests__/library-skills.test.ts` (#2183).

use navori_core::render::library_skills::LIBRARY_SKILLS;
use std::path::Path;

#[test]
fn every_registry_id_has_a_backing_asset() {
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/lib-skills");
    for (id, _) in LIBRARY_SKILLS {
        let path = dir.join(format!("{id}.md"));
        assert!(
            path.is_file(),
            "missing asset for library skill '{id}': {}",
            path.display()
        );
    }
}
