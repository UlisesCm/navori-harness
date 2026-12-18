//! A run that changes nothing must not raise the process WROTE flag (it would turn a legitimate
//! unmodeled stop, exit 69, into 72). One test function: the flag is process-wide and monotonic,
//! so the steps run in order inside this binary's own process.

#![allow(clippy::expect_used, reason = "test assertions")]
#![allow(
    clippy::disallowed_methods,
    reason = "fixtures must mutate without raising the flag under test"
)]

use navori_core::fs_write::{create_dir, create_dir_all, wrote};
use navori_core::workspace::repo_registry::{Register, RepoRegistry};

#[test]
fn only_a_real_change_raises_the_wrote_flag() {
    let base = std::env::temp_dir().join(format!("navori-wrote-idem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("base");
    let base = navori_core::platform::paths::canonical_path(&base).expect("canonical base");

    // An existing directory is not a mutation, whichever creator is used.
    create_dir_all(&base).expect("existing, all");
    assert!(create_dir(&base).is_err(), "AlreadyExists");
    assert!(!wrote(), "existing directories do not write");

    // A registry that already holds the repo: `register` finds nothing to change, and the
    // transient lock file it takes and removes is not a write either.
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("navori.config.json"), "{}").expect("config");
    let repo_path = navori_core::platform::paths::canonical_path(&repo).expect("repo path");
    let repo_text = repo_path.to_str().expect("utf8");
    std::fs::create_dir_all(base.join(".navori")).expect("navori dir");
    std::fs::write(
        base.join(".navori/registry.json"),
        format!(
            "{{\n  \"repos\": [\n    {{\n      \"path\": \"{repo_text}\",\n      \"name\": \"repo\"\n    }}\n  ]\n}}\n"
        ),
    )
    .expect("registry");
    let env = Vec::new();
    let registry = RepoRegistry::new(&base, &env);
    assert_eq!(
        registry.register(repo_text, "repo"),
        Ok(Register::Unchanged)
    );
    assert!(!base.join(".navori/.registry.lock").exists());
    assert!(!wrote(), "a refresh that changes nothing does not write");

    // A directory that really is created does.
    create_dir_all(base.join("new/dir")).expect("new");
    assert!(wrote(), "creating a directory writes");
    let _ = std::fs::remove_dir_all(&base);
}
