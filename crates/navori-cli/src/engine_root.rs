//! Where an engine root lives inside its project.

use std::path::Path;

use navori_hooks::runner::Engine;

/// Project root that owns an engine root (`.claude`, `.codex` or `.pi/navori`).
#[must_use]
pub fn project_root(engine: Engine, engine_root: &Path) -> Option<&Path> {
    let parent = engine_root.parent()?;
    match engine {
        Engine::Pi => parent.parent(),
        Engine::Claude | Engine::Codex => Some(parent),
    }
}
