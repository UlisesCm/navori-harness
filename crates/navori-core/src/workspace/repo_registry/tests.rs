//! `repo_registry` over a temp HOME: bytes, sorting, name refresh, prune, lock and delegations.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::{Delegate, Entry, Refresh, Register, RepoRegistry};
use crate::lockfile::LockOptions;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A temp HOME with an optional registry file; removed on drop.
struct Home(PathBuf);

impl Home {
    fn new(registry: Option<&str>) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("navori-repo-reg-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("home");
        let home = Self(PathBuf::from(crate::platform::paths::to_key(
            &fs::canonicalize(dir).expect("canonical home"),
        )));
        if let Some(text) = registry {
            fs::create_dir_all(home.0.join(".navori")).expect("navori dir");
            fs::write(home.registry(), text).expect("seed registry");
        }
        home
    }

    fn registry(&self) -> PathBuf {
        self.0.join(".navori/registry.json")
    }

    fn lock(&self) -> PathBuf {
        self.0.join(".navori/.registry.lock")
    }

    /// A repo directory under the home, with or without its `navori.config.json`.
    fn repo(&self, name: &str, configured: bool) -> String {
        // `/` joins keep every path in the one form the registry stores.
        let dir = PathBuf::from(format!("{}/{name}", self.0.display()));
        fs::create_dir_all(&dir).expect("repo dir");
        if configured {
            fs::write(dir.join("navori.config.json"), "{}").expect("config");
        }
        dir.to_str().expect("utf8").to_owned()
    }

    fn text(&self) -> String {
        fs::read_to_string(self.registry()).expect("registry text")
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn no_env() -> Vec<(OsString, OsString)> {
    Vec::new()
}

fn quick_lock() -> LockOptions {
    LockOptions {
        timeout: Duration::from_millis(120),
        stale: Duration::from_secs(30),
    }
}

fn entry(path: &str, name: Option<&str>) -> Entry {
    Entry {
        path: path.to_owned(),
        name: name.map(str::to_owned),
    }
}

#[test]
fn repo_registry_refresh_sorts_an_unsorted_registry_and_drops_extra_keys() {
    let home = Home::new(None);
    let (a, b) = (home.repo("a", true), home.repo("B", true));
    let seed = format!(
        r#"{{"version":3,"repos":[{{"path":"{b}","name":"old","extra":1}},{{"path":"{a}","name":"a"}}]}}"#
    );
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), seed).expect("seed");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert_eq!(registry.refresh_name(&b, "new"), Ok(Refresh::Updated));
    let expected = format!(
        "{{\n  \"repos\": [\n    {{\n      \"path\": \"{a}\",\n      \"name\": \"a\"\n    }},\n    {{\n      \"path\": \"{b}\",\n      \"name\": \"new\"\n    }}\n  ]\n}}\n"
    );
    assert_eq!(home.text(), expected);
    assert!(!home.lock().exists());
}

#[test]
fn repo_registry_refresh_name_reports_unchanged_and_not_registered_without_writing() {
    let home = Home::new(None);
    let (a, other) = (home.repo("a", true), home.repo("other", true));
    let seed = format!(r#"{{"repos":[{{"path":"{a}","name":"a"}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), &seed).expect("seed");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert_eq!(registry.refresh_name(&a, "a"), Ok(Refresh::Unchanged));
    assert_eq!(
        registry.refresh_name(&other, "x"),
        Ok(Refresh::NotRegistered)
    );
    assert_eq!(home.text(), seed, "neither outcome rewrites the file");
}

#[test]
fn repo_registry_prune_without_removals_takes_the_lock_and_does_not_write() {
    let home = Home::new(None);
    let a = home.repo("a", true);
    // Unsorted on purpose: a no-op prune must leave the bytes alone.
    let seed = format!(r#"{{"repos":[{{"path":"{a}","extra":true}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), &seed).expect("seed");
    let env = no_env();
    let pruned = RepoRegistry::new(&home.0, &env).prune().expect("prune");
    assert!(pruned.removed.is_empty());
    assert_eq!(pruned.kept, vec![entry(&a, None)]);
    assert_eq!(home.text(), seed);
    assert!(!home.lock().exists(), "the lock is released");
}

#[test]
fn repo_registry_prune_with_no_registry_creates_the_directory_and_releases_the_lock() {
    let home = Home::new(None);
    let env = no_env();
    let pruned = RepoRegistry::new(&home.0, &env).prune().expect("prune");
    assert!(pruned.removed.is_empty() && pruned.kept.is_empty());
    assert!(home.0.join(".navori").is_dir());
    assert!(!home.registry().exists());
    assert!(!home.lock().exists());
}

#[test]
fn repo_registry_prune_removes_repos_without_a_config_and_rewrites_sorted() {
    let home = Home::new(None);
    let (z, gone, a) = (
        home.repo("z", true),
        home.repo("gone", false),
        home.repo("a", true),
    );
    let seed = format!(
        r#"{{"repos":[{{"path":"{z}"}},{{"path":"{gone}","name":"g"}},{{"path":"{a}","name":"a"}}]}}"#
    );
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), seed).expect("seed");
    let env = no_env();
    let pruned = RepoRegistry::new(&home.0, &env).prune().expect("prune");
    assert_eq!(pruned.removed, vec![entry(&gone, Some("g"))]);
    assert_eq!(pruned.kept, vec![entry(&z, None), entry(&a, Some("a"))]);
    let expected = format!(
        "{{\n  \"repos\": [\n    {{\n      \"path\": \"{a}\",\n      \"name\": \"a\"\n    }},\n    {{\n      \"path\": \"{z}\"\n    }}\n  ]\n}}\n"
    );
    assert_eq!(home.text(), expected);
    assert!(!home.lock().exists());
}

#[test]
fn repo_registry_prune_emptying_the_registry_writes_an_empty_array() {
    let home = Home::new(None);
    let gone = home.repo("gone", false);
    let seed = format!(r#"{{"repos":[{{"path":"{gone}"}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), seed).expect("seed");
    let env = no_env();
    RepoRegistry::new(&home.0, &env).prune().expect("prune");
    assert_eq!(home.text(), "{\n  \"repos\": []\n}\n");
}

// Divergence: scan-locale-collation
#[test]
fn repo_registry_non_ascii_path_is_ordered_not_delegated() {
    let home = Home::new(None);
    let gone = home.repo("gone", false);
    let zeta = home.repo("zeta", true);
    let accented = home.repo("ñandú", true);
    let alpha = home.repo("alpha", true);
    let seed = format!(
        r#"{{"repos":[{{"path":"{zeta}"}},{{"path":"{gone}"}},{{"path":"{accented}"}},{{"path":"{alpha}"}}]}}"#
    );
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), &seed).expect("seed");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert!(registry.prune().is_ok());
    let paths: Vec<String> = registry
        .read()
        .expect("read")
        .into_iter()
        .map(|e| e.path)
        .collect();
    // ñ sorts as n (alpha < ñandú < zeta); the ASCII entries keep their exact relative order.
    assert_eq!(paths, [alpha, accented, zeta]);
    assert!(!home.lock().exists());
}

// Divergence: scan-locale-collation
#[test]
fn repo_registry_uncovered_locale_orders_like_the_approximation() {
    let home = Home::new(None);
    let gone = home.repo("gone", false);
    let b = home.repo("b", true);
    let a = home.repo("a", true);
    let seed = format!(r#"{{"repos":[{{"path":"{b}"}},{{"path":"{gone}"}},{{"path":"{a}"}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), &seed).expect("seed");
    let env = vec![(OsString::from("LANG"), OsString::from("da_DK.UTF-8"))];
    let registry = RepoRegistry::new(&home.0, &env);
    assert!(registry.prune().is_ok());
    let paths: Vec<String> = registry
        .read()
        .expect("read")
        .into_iter()
        .map(|e| e.path)
        .collect();
    assert_eq!(paths, [a, b]);
}

#[test]
fn repo_registry_corrupt_or_misshaped_registry_is_empty_like_the_ts() {
    let env = no_env();
    for text in [
        "not json",
        "[]",
        r#"{"repos":null}"#,
        r#"{"repos":[{"path":""}]}"#,
        r#"{"repos":[{"path":"/a","name":3}]}"#,
        r#"{"repos":["/a"]}"#,
    ] {
        let home = Home::new(Some(text));
        let registry = RepoRegistry::new(&home.0, &env);
        assert_eq!(registry.read(), Ok(Vec::new()), "{text}");
        let pruned = registry.prune().expect("prune");
        assert!(
            pruned.kept.is_empty() && pruned.removed.is_empty(),
            "{text}"
        );
        assert_eq!(home.text(), text, "pruning nothing writes nothing: {text}");
    }
    // A directory where the file should be cannot be read at all.
    let home = Home::new(None);
    fs::create_dir_all(home.registry()).expect("dir as registry");
    assert_eq!(
        RepoRegistry::new(&home.0, &env).prune(),
        Err(Delegate("registry unreadable"))
    );
}

#[test]
fn repo_registry_missing_repos_key_or_empty_object_is_an_empty_registry() {
    let home = Home::new(Some("{}"));
    let env = no_env();
    let pruned = RepoRegistry::new(&home.0, &env).prune().expect("prune");
    assert!(pruned.kept.is_empty() && pruned.removed.is_empty());
}

#[test]
fn repo_registry_lock_timeout_delegates_and_leaves_the_lock_alone() {
    let home = Home::new(None);
    let a = home.repo("a", true);
    let seed = format!(r#"{{"repos":[{{"path":"{a}","name":"old"}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), &seed).expect("seed");
    fs::write(home.lock(), "1\n").expect("held lock");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env).with_lock(quick_lock());
    assert_eq!(
        registry.refresh_name(&a, "new"),
        Err(Delegate("registry lock timeout"))
    );
    assert_eq!(registry.prune(), Err(Delegate("registry lock timeout")));
    assert!(home.lock().exists());
    assert_eq!(home.text(), seed);
}

#[cfg(unix)]
#[test]
fn repo_registry_refresh_name_canonicalizes_a_symlinked_repo_path() {
    let home = Home::new(None);
    let real = home.repo("real", true);
    let link = home.0.join("link");
    std::os::unix::fs::symlink(&real, &link).expect("symlink");
    let seed = format!(r#"{{"repos":[{{"path":"{real}"}}]}}"#);
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::write(home.registry(), seed).expect("seed");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    let link = link.to_str().expect("utf8");
    assert_eq!(registry.refresh_name(link, "named"), Ok(Refresh::Updated));
    assert_eq!(
        registry.read().expect("read"),
        vec![entry(&real, Some("named"))]
    );
    let _ = Path::new(link);
}

#[cfg(unix)]
#[test]
fn repo_registry_write_truncates_in_place_keeping_the_mode_and_inode() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let home = Home::new(Some(
        r#"{"repos":[{"path":"/zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"}]}"#,
    ));
    let a = home.repo("a", true);
    fs::set_permissions(home.registry(), fs::Permissions::from_mode(0o600)).expect("chmod");
    let inode = fs::metadata(home.registry()).expect("meta").ino();
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    registry.write(&[entry(&a, None)]).expect("write");
    let meta = fs::metadata(home.registry()).expect("meta");
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(meta.ino(), inode);
    assert_eq!(
        home.text(),
        format!("{{\n  \"repos\": [\n    {{\n      \"path\": \"{a}\"\n    }}\n  ]\n}}\n")
    );
}

#[cfg(unix)]
#[test]
fn repo_registry_write_goes_through_a_symlinked_registry_like_write_file_sync() {
    let home = Home::new(None);
    let a = home.repo("a", true);
    let target = home.0.join("elsewhere.json");
    fs::write(&target, "{}").expect("target");
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    std::os::unix::fs::symlink(&target, home.registry()).expect("symlink");
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    registry.write(&[entry(&a, Some("x"))]).expect("write");
    assert!(
        fs::symlink_metadata(home.registry())
            .expect("meta")
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::read_to_string(&target)
            .expect("target text")
            .contains(&a)
    );
}

#[test]
fn register_adds_updates_and_leaves_an_unchanged_entry_alone() {
    let home = Home::new(None);
    let (a, b) = (home.repo("a", true), home.repo("b", true));
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert_eq!(registry.plan_register(&b, "b"), Ok(Register::Added));
    assert_eq!(registry.register(&b, "b"), Ok(Register::Added));
    assert_eq!(registry.register(&a, "a"), Ok(Register::Added));
    let before = home.text();
    assert_eq!(registry.register(&a, "a"), Ok(Register::Unchanged));
    assert_eq!(home.text(), before);
    assert_eq!(registry.register(&a, "renamed"), Ok(Register::Updated));
    let text = home.text();
    assert!(
        text.find(&a).expect("a") < text.find(&b).expect("b"),
        "sorted: {text}"
    );
    assert!(text.contains("renamed"));
    assert!(!home.lock().exists());
}

#[test]
fn a_corrupt_registry_is_planned_empty_and_register_overwrites_it() {
    let home = Home::new(Some("{not json"));
    let repo = home.repo("r", true);
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert_eq!(registry.plan_register(&repo, "r"), Ok(Register::Added));
    assert_eq!(home.text(), "{not json", "the plan writes nothing");
    assert_eq!(registry.register(&repo, "r"), Ok(Register::Added));
    assert!(home.text().contains("\"name\": \"r\""), "{}", home.text());
}

#[test]
fn a_register_that_fails_after_a_good_plan_is_silent_for_the_caller() {
    // `registerRepoSafe`: the plan passed, then the registry became unreadable; `register` errs and the
    // caller ignores it, so init still exits 0 without a line.
    let home = Home::new(None);
    let repo = home.repo("r", true);
    let env = no_env();
    let registry = RepoRegistry::new(&home.0, &env);
    assert_eq!(registry.plan_register(&repo, "r"), Ok(Register::Added));
    fs::create_dir_all(home.0.join(".navori")).expect("dir");
    fs::create_dir_all(home.registry()).expect("a directory where the file was");
    assert!(registry.register(&repo, "r").is_err());
}
