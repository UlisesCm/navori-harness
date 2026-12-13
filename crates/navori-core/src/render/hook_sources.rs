//! `readHookSources` of `lib/diagnose/native-hooks.ts` (spec 0071 R2): every file that may invoke
//! a script by name — git hooks, husky, lefthook, pre-commit, `package.json`, `Makefile` and the
//! GitHub workflows — read bounded, so `render --prune` can keep a retired script something
//! still calls.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;

/// One file that can run a command when a commit, a push or CI fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSource {
    /// Absolute path of the file.
    pub path: PathBuf,
    /// Its first [`HOOK_SOURCE_MAX_BYTES`] bytes, UTF-8 decoded lossily as Node does.
    pub text: String,
}

const HOOK_SOURCE_MAX_BYTES: u64 = 256 * 1024;
const HOOK_SOURCE_MAX_FILES: usize = 200;
const HOOK_SOURCE_MAX_DEPTH: usize = 4;

/// `DELEGATED_PATH`: a repo-relative path token a hook text names (`[\w.@+-]` is ASCII in JS).
static DELEGATED_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[ \t\n\x0B\x0C\r\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}"'=(])((?:\.{1,2}/)?[A-Za-z0-9_.@+-]+(?:/[A-Za-z0-9_.@+-]+)+)"#)
        .ok()
});

/// `git -C cwd args`, trimmed stdout; `None` on any failure.
fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned(),
    )
}

/// `path.resolve(base, p)` without touching the disk: absolute, `.`/`..` folded.
fn resolve(base: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `readCapped`: the first bytes of a regular file (symlinks followed); `None` for anything else.
fn read_capped(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(HOOK_SOURCE_MAX_BYTES)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Entry names of `dir`, byte-sorted; empty when it cannot be read.
fn names(dir: &Path) -> Vec<(OsString, std::fs::FileType)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(OsString, std::fs::FileType)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Some((e.file_name(), e.file_type().ok()?)))
        .collect();
    out.sort_by(|a, b| {
        std::os::unix::ffi::OsStrExt::as_bytes(a.0.as_os_str())
            .cmp(std::os::unix::ffi::OsStrExt::as_bytes(b.0.as_os_str()))
    });
    out
}

/// `filesUnder`: regular files under `dir`, depth- and count-capped; symlinks are not followed.
fn files_under(dir: &Path, depth: usize, left: &mut usize) -> Vec<PathBuf> {
    if depth > HOOK_SOURCE_MAX_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (name, kind) in names(dir) {
        if *left == 0 {
            break;
        }
        let abs = dir.join(name);
        if kind.is_dir() {
            out.extend(files_under(&abs, depth + 1, left));
        } else if kind.is_file() {
            *left -= 1;
            out.push(abs);
        }
    }
    out
}

fn lefthook_name(name: &str) -> bool {
    name.strip_prefix('.')
        .unwrap_or(name)
        .starts_with("lefthook")
}

/// `readHookSources(cwd)`: spawns `git` twice, so callers invoke it lazily, once per render.
/// One hop of delegation is followed from the hook entry files (the hooks directory and
/// `.husky/**`).
#[must_use]
pub fn read_hook_sources(cwd: &Path) -> Vec<HookSource> {
    let top = git(cwd, &["rev-parse", "--show-toplevel"]).filter(|t| !t.is_empty());
    let cwd_abs = resolve(&std::env::current_dir().unwrap_or_default(), cwd);
    let mut roots = vec![cwd_abs.clone()];
    if let Some(top) = &top {
        let top_abs = resolve(&cwd_abs, Path::new(top));
        if !roots.contains(&top_abs) {
            roots.push(top_abs);
        }
    }
    // Insertion-ordered map by absolute path.
    let mut order: Vec<PathBuf> = Vec::new();
    let mut seen: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut add = |path: &Path| -> Option<String> {
        let abs = resolve(Path::new("/"), path);
        if let Some(text) = seen.get(&abs) {
            return Some(text.clone());
        }
        let text = read_capped(&abs)?;
        seen.insert(abs.clone(), text.clone());
        order.push(abs);
        Some(text)
    };

    let mut entries: Vec<PathBuf> = Vec::new();
    let hooks_rel = top
        .as_ref()
        .and_then(|t| git(Path::new(t), &["rev-parse", "--git-path", "hooks"]))
        .filter(|h| !h.is_empty());
    if let (Some(top), Some(hooks_rel)) = (&top, hooks_rel) {
        let hooks_dir = resolve(Path::new(top), Path::new(&hooks_rel));
        for (name, _) in names(&hooks_dir) {
            if !name.to_string_lossy().ends_with(".sample") {
                entries.push(hooks_dir.join(name));
            }
        }
    }
    for root in &roots {
        let mut left = HOOK_SOURCE_MAX_FILES;
        entries.extend(files_under(&root.join(".husky"), 0, &mut left));
    }

    let delegated = DELEGATED_PATH.as_ref();
    for entry in &entries {
        let Some(text) = add(entry) else { continue };
        for captures in delegated.into_iter().flat_map(|re| re.captures_iter(&text)) {
            let Some(candidate) = captures.get(1) else {
                continue;
            };
            for root in &roots {
                let abs = resolve(root, Path::new(candidate.as_str()));
                let inside = abs
                    .strip_prefix(root)
                    .is_ok_and(|rel| !rel.as_os_str().is_empty());
                if inside {
                    add(&abs);
                }
            }
        }
    }

    for root in &roots {
        for dir in [root.clone(), root.join(".config")] {
            for (name, _) in names(&dir) {
                if lefthook_name(&name.to_string_lossy()) {
                    add(&dir.join(name));
                }
            }
        }
        let mut left = HOOK_SOURCE_MAX_FILES;
        for file in files_under(&root.join(".lefthook"), 0, &mut left) {
            add(&file);
        }
        for name in [
            ".pre-commit-config.yaml",
            ".overcommit.yml",
            "package.json",
            "Makefile",
        ] {
            add(&root.join(name));
        }
        for (name, _) in names(&root.join(".github/workflows")) {
            let name = name.to_string_lossy();
            if name.ends_with(".yml") || name.ends_with(".yaml") {
                add(&root.join(".github/workflows").join(&*name));
            }
        }
    }
    order
        .into_iter()
        .filter_map(|path| {
            let text = seen.remove(&path)?;
            Some(HookSource { path, text })
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-hooksrc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn reads_manifest_workflows_and_husky_with_one_hop() {
        let dir = tmp("one-hop");
        std::fs::write(dir.join("package.json"), "{\"scripts\":{\"a\":\"x.sh\"}}").expect("w");
        std::fs::create_dir_all(dir.join(".github/workflows")).expect("m");
        std::fs::write(dir.join(".github/workflows/ci.yml"), "run: ./check.sh").expect("w");
        std::fs::write(dir.join(".github/workflows/notes.txt"), "no").expect("w");
        std::fs::create_dir_all(dir.join(".husky")).expect("m");
        std::fs::write(dir.join(".husky/pre-commit"), "sh scripts/lint.sh\n").expect("w");
        std::fs::create_dir_all(dir.join("scripts")).expect("m");
        std::fs::write(dir.join("scripts/lint.sh"), "echo cognitive-tool").expect("w");
        let sources = read_hook_sources(&dir);
        let has = |needle: &str| sources.iter().any(|s| s.text.contains(needle));
        assert!(has("x.sh"));
        assert!(has("./check.sh"));
        assert!(has("cognitive-tool"), "one hop from .husky/pre-commit");
        assert!(!has("no"), "only .yml/.yaml workflows");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_each_file_and_skips_directories() {
        let dir = tmp("cap");
        let mut big = "a".repeat(HOOK_SOURCE_MAX_BYTES as usize);
        big.push_str("TAIL");
        std::fs::write(dir.join("Makefile"), big).expect("w");
        std::fs::create_dir_all(dir.join("package.json")).expect("m");
        let sources = read_hook_sources(&dir);
        let make = sources
            .iter()
            .find(|s| s.path.ends_with("Makefile"))
            .expect("makefile");
        assert_eq!(make.text.len(), HOOK_SOURCE_MAX_BYTES as usize);
        assert!(!sources.iter().any(|s| s.path.ends_with("package.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `dir` as a git checkout, with `files` written under it.
    fn checkout(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = tmp(name);
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .expect("git init");
        assert!(init.success());
        for (rel, text) in files {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("w");
        }
        dir
    }

    fn reads(dir: &Path, needle: &str) -> bool {
        read_hook_sources(dir)
            .iter()
            .any(|s| s.text.contains(needle))
    }

    #[test]
    fn reads_every_git_hook_event_but_no_sample() {
        let dir = checkout(
            "events",
            &[
                (".git/hooks/post-merge", "#!/bin/sh\nPOST_MERGE\n"),
                (".git/hooks/pre-commit.sample", "SAMPLE\n"),
            ],
        );
        assert!(
            reads(&dir, "POST_MERGE"),
            "any hook event, not only pre-commit"
        );
        assert!(!reads(&dir, "SAMPLE"), ".sample hooks are skipped");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn honours_core_hooks_path() {
        let dir = checkout(
            "hooks-path",
            &[(".githooks/pre-push", "#!/bin/sh\nPRE_PUSH\n")],
        );
        let config = Command::new("git")
            .args(["config", "core.hooksPath", ".githooks"])
            .current_dir(&dir)
            .status()
            .expect("git config");
        assert!(config.success());
        assert!(reads(&dir, "PRE_PUSH"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follows_one_hop_from_a_git_hook_and_never_two() {
        let dir = checkout(
            "hops",
            &[
                (
                    ".git/hooks/pre-commit",
                    "#!/bin/sh\nexec scripts/git-hooks/pre-commit\n",
                ),
                (
                    "scripts/git-hooks/pre-commit",
                    "#!/bin/sh\nONE_HOP\nexec scripts/git-hooks/gate.sh\n",
                ),
                ("scripts/git-hooks/gate.sh", "#!/bin/sh\nTWO_HOPS\n"),
            ],
        );
        assert!(reads(&dir, "ONE_HOP"));
        assert!(!reads(&dir, "TWO_HOPS"), "documented limit: one hop only");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_every_hook_manager_and_ci_source() {
        let sources = [
            (".husky/nested/helper.sh", "HUSKY_NESTED"),
            ("lefthook.yml", "LEFTHOOK_ROOT"),
            (".config/lefthook.yml", "LEFTHOOK_CONFIG"),
            (".lefthook/pre-commit/gate.sh", "LEFTHOOK_DIR"),
            (".pre-commit-config.yaml", "PRE_COMMIT"),
            (".overcommit.yml", "OVERCOMMIT"),
            ("Makefile", "MAKEFILE"),
        ];
        let dir = checkout("managers", &sources);
        for (rel, needle) in sources {
            assert!(reads(&dir, needle), "{rel}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delegated_path_tokens_follow_the_ts_regex() {
        let found: Vec<&str> = DELEGATED_PATH
            .as_ref()
            .expect("regex")
            .captures_iter("run \"./a/b.sh\" and x=scripts/y.sh (z/w) plain")
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str())
            .collect();
        assert_eq!(found, ["./a/b.sh", "scripts/y.sh", "z/w"]);
    }
}
