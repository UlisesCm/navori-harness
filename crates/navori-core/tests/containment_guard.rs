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
const RAW: [&str; 15] = [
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
    "create_new_transient",
    "remove_transient",
    "rename_transient",
];

/// Files that may hold raw calls, with the exact count and the store each one writes.
/// Paths are relative to `crates/`.
const ALLOWED: &[(&str, usize, &str)] = &[
    // The primitive layer itself: the scoped wrappers admit before each raw call.
    (
        "navori-core/src/atomic.rs",
        2,
        "primitive layer: write_file_atomic and replace_file_checked each open their own exclusive temporary",
    ),
    ("navori-core/src/fs.rs", 3, "primitive layer"),
    // Advisory lock files that exist only while their holder runs; never repository content.
    (
        "navori-core/src/lockfile.rs",
        4,
        "advisory lock files (transient create/rename/remove) beside the state they guard, never repo content",
    ),
    // Stores under the user's home or the git common dir, never the work tree.
    (
        "navori-core/src/heavy_lock.rs",
        7,
        "<git common dir>/navori-heavy.lock and its .tmp/.stale siblings",
    ),
    (
        "navori-core/src/workspace/repo_registry.rs",
        3,
        "~/.navori/registry.json and the ~/.navori directory",
    ),
    (
        "navori-core/src/tools/cache.rs",
        3,
        "`lock` directory inside ~/.navori/tool-versions and ~/.navori/update-notice",
    ),
    (
        "navori-core/src/autonomy/consent.rs",
        2,
        "~/.navori/autonomy/<repo id>/consent.v2.json (the one deletion helper) and its store directories",
    ),
    (
        "navori-core/src/autonomy/decisions.rs",
        2,
        "decisions.jsonl and the store directory of the autonomy store (~/.navori/autonomy)",
    ),
    (
        "navori-cli/src/codex.rs",
        7,
        "$CODEX_HOME or ~/.codex/config.toml (temp sibling, rename) and its backup under the navori backup root",
    ),
    (
        "navori-cli/src/facts_cache.rs",
        4,
        "<root>/.navori/state/rust-facts/<name>.json (temp file, rename) in the git-ignored state tree",
    ),
    (
        "navori-core/src/platform/fsmeta.rs",
        3,
        "create_private (0600) and the unscoped set_mode (its only caller chmods the codex config temp and backup under $CODEX_HOME or the backup root); the third is a unit-test fixture file in a scratch dir. set_mode_scoped goes through Scoped::set_permissions",
    ),
    // Git-ignored runtime state under `<state root>/.navori/state/`.
    (
        "navori-core/src/codex_approval.rs",
        1,
        ".navori/state/handoffs claim file (create_new, 0600) of a codex approval request",
    ),
    (
        "navori-core/src/plan/gate.rs",
        3,
        ".navori/state/handoffs `.<file>.claim-<pid>-<ts>-<uuid>`: rename, link back and removal of a workplan dispatch",
    ),
    (
        "navori-core/src/diagnose/receipt.rs",
        1,
        "mkdir of the .navori/state directories that hold the receipt",
    ),
    (
        "navori-core/src/diagnose/receipt_sign.rs",
        2,
        ".navori/state/receipt.txt.tmp-<pid> (create_new) renamed onto .navori/state/receipt.txt",
    ),
    (
        "navori-core/src/autonomy/director.rs",
        6,
        "director store: director.lease, queue/ and the .navori/state/director inbox/outbox/read channel",
    ),
    (
        "navori-core/src/autonomy/flight_rules.rs",
        2,
        "the flight-rules file `init` creates once in the checkout (create_new, never overwrites)",
    ),
    (
        "navori-core/src/gate/run.rs",
        5,
        ".navori/state/gate/<kind>-<ts>.log, the foreign fast-<ts>.log private dir, pruning of old log dirs",
    ),
    (
        "navori-core/src/gate/cache.rs",
        4,
        ".navori/state/gate/<name> (hidden .tmp-<pid>, then rename) and the gate state directories",
    ),
    (
        "navori-cli/src/plan.rs",
        2,
        ".navori/state/.plan-update.lock (create_new, removed on drop)",
    ),
    (
        "navori-cli/src/subagent_stop.rs",
        1,
        "hook runtime: a shell redirection `>path` of a hook script, replayed under the hook's cwd",
    ),
    (
        "navori-cli/src/session_start.rs",
        4,
        "hook runtime: the navori-sc.<rand> writability probe, the version memo and the kept-notice file a hook script names",
    ),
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
    let helpers = "fs_write::wrote();\nfs_write::scoped(&scope);\n";
    assert_eq!(raw_calls(helpers), 0);
    // The lock-file helpers are raw mutators too: a new caller outside lockfile.rs must trip.
    for name in [
        "create_new_transient",
        "remove_transient",
        "rename_transient",
    ] {
        assert_eq!(
            raw_calls(&format!("crate::fs_write::{name}(p)?;\n")),
            1,
            "{name}"
        );
    }
}
