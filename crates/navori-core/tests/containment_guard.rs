//! Source-scan guard: a raw mutator of `fs_write` (or a bare `open_write`) is allowed only in a
//! file that writes outside every repository by design. Every other write goes through a scope
//! (`fs_write::scoped`, `RealFs`, `atomic::write_file_atomic`), which admits the path first.
//!
//! The allowlist below only shrinks: a file that gains a raw call fails, and a file that loses
//! one must have its count lowered or its entry removed.

#![allow(clippy::expect_used, reason = "test assertions")]
#![allow(clippy::disallowed_methods, reason = "the guard reads the source tree")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The raw free functions of `fs_write`.
const RAW: [&str; 12] = [
    "write",
    "rename",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "create_dir",
    "create_dir_all",
    "copy",
    "set_permissions",
    "hard_link",
    "create",
    "create_new",
];

/// Files that may hold raw calls, with the exact count and why none touches a repository.
/// Paths are relative to `crates/`.
const ALLOWED: &[(&str, usize, &str)] = &[
    // The primitive layer itself: the scoped wrappers admit before each raw call.
    ("navori-core/src/atomic.rs", 1, "primitive layer"),
    ("navori-core/src/fs.rs", 3, "primitive layer"),
    // State, cache and lock files under the user's state or home directories, never the repo.
    (
        "navori-core/src/heavy_lock.rs",
        7,
        "per-user heavy-work lock",
    ),
    (
        "navori-core/src/workspace/repo_registry.rs",
        3,
        "home registry",
    ),
    (
        "navori-core/src/codex_approval.rs",
        1,
        "per-user codex approval state",
    ),
    (
        "navori-core/src/plan/gate.rs",
        3,
        "plan dispatch claims in the state directory",
    ),
    (
        "navori-core/src/tools/cache.rs",
        3,
        "per-user tool cache lock",
    ),
    (
        "navori-core/src/diagnose/receipt.rs",
        1,
        "state-directory receipt folder",
    ),
    (
        "navori-core/src/diagnose/receipt_sign.rs",
        2,
        "state-directory receipt file",
    ),
    (
        "navori-core/src/autonomy/director.rs",
        6,
        "state-directory director channel",
    ),
    (
        "navori-core/src/autonomy/decisions.rs",
        2,
        "state-directory decisions log",
    ),
    (
        "navori-core/src/autonomy/consent.rs",
        2,
        "state-directory consent files",
    ),
    (
        "navori-core/src/autonomy/flight_rules.rs",
        2,
        "state-directory flight rules",
    ),
    (
        "navori-core/src/gate/run.rs",
        5,
        "gate logs in the state directory",
    ),
    (
        "navori-core/src/gate/cache.rs",
        4,
        "gate cache in the state directory",
    ),
    (
        "navori-core/src/platform/fsmeta.rs",
        1,
        "private-mode helper without repo callers",
    ),
    (
        "navori-cli/src/plan.rs",
        2,
        "plan state lock in the state directory",
    ),
    ("navori-cli/src/subagent_stop.rs", 1, "hook runtime state"),
    (
        "navori-cli/src/session_start.rs",
        4,
        "hook runtime probe and version stamp",
    ),
    (
        "navori-cli/src/codex.rs",
        9,
        "per-user codex configuration under the home directory",
    ),
    ("navori-cli/src/facts_cache.rs", 4, "per-user facts cache"),
];

/// Number of raw calls in `source`: `fs_write::<raw>` and any `.open_write(`.
fn raw_calls(source: &str) -> usize {
    source
        .lines()
        .filter(|line| {
            let code = line.trim_start();
            !code.starts_with("//") && is_raw(code)
        })
        .count()
}

fn is_raw(line: &str) -> bool {
    if line.contains(".open_write(") {
        return true;
    }
    let mut rest = line;
    while let Some(at) = rest.find("fs_write::") {
        let after = &rest[at + "fs_write::".len()..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if RAW.contains(&name.as_str()) {
            return true;
        }
        rest = after;
    }
    false
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Raw-call counts per source file under `crates/*/src`, files without any left out.
fn scan() -> BTreeMap<String, usize> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("crates").flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut counts = BTreeMap::new();
    for file in files {
        let rel = file
            .strip_prefix(&crates)
            .expect("under crates")
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "navori-core/src/fs_write.rs" {
            continue;
        }
        let n = raw_calls(&std::fs::read_to_string(&file).expect("read"));
        if n > 0 {
            counts.insert(rel, n);
        }
    }
    counts
}

#[test]
fn containment_guard_every_raw_call_site_is_allowlisted_and_the_list_only_shrinks() {
    let found = scan();
    let allowed: BTreeMap<&str, usize> = ALLOWED.iter().map(|(p, n, _)| (*p, *n)).collect();
    let mut problems = Vec::new();
    for (file, n) in &found {
        match allowed.get(file.as_str()) {
            None => problems.push(format!(
                "{file}: {n} raw call(s), route them through a scope"
            )),
            Some(max) if n > max => {
                problems.push(format!(
                    "{file}: {n} raw call(s), the allowlist holds {max}"
                ));
            }
            Some(max) if n < max => {
                problems.push(format!(
                    "{file}: {n} raw call(s), lower the allowlist from {max}"
                ));
            }
            Some(_) => {}
        }
    }
    for file in allowed.keys() {
        if !found.contains_key(*file) {
            problems.push(format!(
                "{file}: no raw call left, remove the allowlist entry"
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn containment_guard_detects_a_planted_raw_call() {
    let planted = "fn f(p: &Path) {\n    let _ = crate::fs_write::remove_file(p);\n}\n";
    assert_eq!(raw_calls(planted), 1);
    let planted = "let f = OpenOptions::new().write(true).open_write(path)?;\n";
    assert_eq!(raw_calls(planted), 1);
    let scoped = "fs_write::scoped(&scope).remove_file(p)?;\n// fs_write::remove_file(p)\n";
    assert_eq!(raw_calls(scoped), 0);
    let helpers = "fs_write::create_new_transient(p)?;\nfs_write::wrote();\n";
    assert_eq!(raw_calls(helpers), 0);
}
