//! A repo-registry write raises the process WROTE flag, so a later unmodeled stop exits 72 and
//! never claims "nothing was written". This binary runs in its own process: the flag starts down.

#![allow(clippy::expect_used, reason = "test assertions")]
#![allow(
    clippy::disallowed_methods,
    reason = "fixtures must mutate without raising the flag under test"
)]

use navori_core::fs_write::wrote;
use navori_core::workspace::repo_registry::{Register, RepoRegistry};

#[test]
fn registering_a_repo_raises_the_wrote_flag() {
    let home = std::env::temp_dir().join(format!("navori-wrote-registry-{}", std::process::id()));
    let repo = home.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("navori.config.json"), "{}").expect("config");
    let home = std::fs::canonicalize(&home).expect("home");
    let repo_path = std::fs::canonicalize(&repo).expect("repo path");

    assert!(!wrote(), "nothing has written yet");
    let env = Vec::new();
    let registry = RepoRegistry::new(&home, &env);
    let result = registry.register(repo_path.to_str().expect("utf8"), "repo");
    assert_eq!(result, Ok(Register::Added));
    assert!(home.join(".navori/registry.json").exists());
    assert!(wrote(), "the registry write must raise WROTE");
    let _ = std::fs::remove_dir_all(&home);
}
