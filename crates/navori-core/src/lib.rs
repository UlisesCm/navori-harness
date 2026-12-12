//! Shared core of the navori Rust migration.

// Test code builds its fixtures with `std::fs` directly; only shipped code goes through `fs_write`.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "test fixtures mutate the filesystem directly"
    )
)]

/// Internal prerelease of `navori-rust`, declared once in the workspace `Cargo.toml` (R25).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Version stamped into markers, `$navori.version` and `harnessVersion` while the migration is
/// open: the TS CLI of the checkout this binary was built from, never [`VERSION`] (spec 0058 D20,
/// R38). `parseSemver` drops the prerelease, so stamping `0.13.0-rust.<n>` would make every block
/// written by Rust look newer than the TS CLI and freeze it behind the anti-rollback guard.
pub const STAMP_VERSION: &str = env!("NAVORI_TS_CLI_VERSION");

pub mod add;
pub mod adopt;
pub mod atomic;
pub mod autonomy;
pub mod backup;
pub mod codex_approval;
pub mod codex_trust_edit;
pub mod collate;
pub mod commit;
pub mod config;
pub mod config_migrate;
pub mod configure;
pub mod conflict_markers;
pub mod content_identity;
pub mod diagnose;
pub mod diff;
pub mod fs;
pub mod fs_write;
pub mod gate;
pub mod handoff;
pub mod heavy_lock;
pub mod http;
pub mod i18n;
pub mod init;
pub mod integrity;
pub mod js_json;
pub mod js_re;
pub mod lockfile;
pub mod manifest;
pub mod markers;
pub mod masterplan;
pub mod plan;
pub mod platform;
pub mod posix;
pub mod process;
pub mod refresh;
pub mod remove;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: render/codex/master code migrates after #2037/#2038/master land"
)]
pub mod render;
pub mod semver;
pub mod spec;
pub mod state_files;
pub mod state_root;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: sync migrates after #2037/#2038/master land"
)]
pub mod sync;
pub mod tools;
pub mod v8_json;
pub mod zod_lite;
// legacy-cut P6: migrated after #2037/#2038/master land
#[allow(
    clippy::disallowed_methods,
    reason = "legacy-cut P6: workspace migrates after #2037/#2038/master land"
)]
pub mod workspace;
mod zod;

/// Embedded managed assets as `(repo-relative path, bytes)`, sorted by path.
pub mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}
