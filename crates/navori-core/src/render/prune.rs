//! `render --prune` for one repo (spec 0071 R2): `planOrphanRemoval` and `removeEmptyDirs` of
//! `lib/render/removable.ts`, and the `--prune` block of `runRenderCore`
//! (`commands/render.ts`, #312, #496, #521, #1291, #1604).
//!
//! The plan is pure (it only reads), so a preview computes the same verdict an apply acts on.
//! Deletes and rewrites go through [`crate::commit::commit_writes`]; the only second mutation is
//! the empty-directory sweep, which goes through [`Fs::remove_empty_dir`].
//!
//! A file under `.pi/` is re-judged by Pi's own validators afterwards (`applyPiOwnership`, spec
//! 0047 R11). An entry whose name is not UTF-8 is delegated (Node would stringify it lossily).

use std::path::Path;

use crate::fs::Fs;
use crate::js_json::JsValue;
use crate::platform::os_str;
use crate::render::collect::{DiskView, PendingWrite};
use crate::render::nested_gitignore::should_have_nested_gitignore;
use crate::render::pi_owned::{
    owns_pi_agent, owns_pi_manifest, owns_pi_orchestrator, owns_pi_source,
};
use crate::render::pi_roles::is_pi_rendered_role;
use crate::render::removable::{
    KeepReason, RetireDecision, navori_authorship, retire_decision_of, strip_write,
};

/// The walk meets something the Rust port does not model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneDelegate;

/// `OrphanRemovalPlan`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrunePlan {
    /// Files navori wrote: back up, then delete.
    pub remove: Vec<String>,
    /// Files that mix navori's blocks with the user's text, with their content minus the blocks.
    pub strip: Vec<(String, String)>,
    /// Paths left in place, with the reason.
    pub keep: Vec<(String, KeepReason)>,
}

impl PrunePlan {
    /// The paths of `strip`.
    #[must_use]
    pub fn stripped(&self) -> Vec<String> {
        self.strip.iter().map(|(rel, _)| rel.clone()).collect()
    }

    /// The writes an apply commits for `strip`.
    #[must_use]
    pub fn strip_writes(&self) -> Vec<PendingWrite> {
        self.strip
            .iter()
            .map(|(rel, content)| strip_write(rel, content.clone()))
            .collect()
    }
}

/// `MAX_DEPTH`: the walk and the sweep stop below this nesting.
const MAX_DEPTH: usize = 8;

fn matches_prefix(rel: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|ex| {
        rel == *ex
            || rel
                .strip_prefix(ex)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

struct Walk<'a> {
    cwd: &'a Path,
    view: DiskView<'a>,
    config: &'a JsValue,
    skip: Vec<&'a str>,
    keep_rule: &'a mut dyn FnMut(&Path) -> Option<KeepReason>,
    plan: PrunePlan,
}

impl Walk<'_> {
    fn keep(&mut self, rel: &str, reason: KeepReason) {
        if !self.plan.keep.iter().any(|(path, _)| path == rel) {
            self.plan.keep.push((rel.to_owned(), reason));
        }
    }

    fn visit(&mut self, rel: &str, depth: usize) -> Result<(), PruneDelegate> {
        if matches_prefix(rel, &self.skip) {
            self.keep(rel, KeepReason::Ephemeral);
            return Ok(());
        }
        // `lstat`, never `stat`: a link is the user's whatever it points at, roots included.
        let abs = self.cwd.join(rel);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else {
            return Ok(());
        };
        if meta.file_type().is_symlink() {
            self.keep(rel, KeepReason::Symlink);
            return Ok(());
        }
        if meta.is_file() {
            return self.visit_file(rel, &abs);
        }
        if !meta.is_dir() || depth > MAX_DEPTH {
            self.keep(rel, KeepReason::Foreign);
            return Ok(());
        }
        let Ok(entries) = std::fs::read_dir(&abs) else {
            self.keep(rel, KeepReason::Foreign);
            return Ok(());
        };
        // Node's `readdirSync` order is byte order on the platforms the oracle covers.
        let mut names: Vec<std::ffi::OsString> = entries
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        names.sort_by(|a, b| os_str::to_bytes(a).cmp(os_str::to_bytes(b)));
        for name in names {
            let name = name.to_str().ok_or(PruneDelegate)?;
            self.visit(&format!("{rel}/{name}"), depth + 1)?;
        }
        Ok(())
    }

    fn visit_file(&mut self, rel: &str, abs: &Path) -> Result<(), PruneDelegate> {
        if let Some(reason) = (self.keep_rule)(abs) {
            self.keep(rel, reason);
            return Ok(());
        }
        let authorship = navori_authorship(&self.view, rel, None, false);
        if let Some(reason) = KeepReason::of_authorship(authorship) {
            self.keep(rel, reason);
            return Ok(());
        }
        // Removing an engine removes its blocks, not the user's text (#1604).
        match retire_decision_of(&self.view, rel, self.config) {
            RetireDecision::Keep => self.keep(rel, KeepReason::Modified),
            RetireDecision::Strip(content) => self.plan.strip.push((rel.to_owned(), content)),
            RetireDecision::Remove => self.plan.remove.push(rel.to_owned()),
        }
        Ok(())
    }
}

/// `isPiShellScript`: a Pi hook or script, marker-managed shell rather than a whole-file owned one.
fn is_pi_shell_script(rel: &str) -> bool {
    let Some(rest) = rel.strip_prefix(".pi/navori/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".sh") else {
        return false;
    };
    if let Some(name) = stem.strip_prefix("hooks/") {
        return !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    }
    stem.strip_prefix("scripts/").is_some_and(|name| {
        name.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-'))
    })
}

/// `piOwnershipVerdict`: `None` for ours, else why the file stays.
fn pi_verdict(cwd: &Path, rel: &str) -> Option<KeepReason> {
    let path = cwd.join(rel);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Some(KeepReason::Foreign);
    };
    if !meta.is_file() {
        return Some(KeepReason::Foreign);
    }
    if is_pi_shell_script(rel) {
        return match navori_authorship(&DiskView(cwd), rel, None, true) {
            crate::render::removable::Authorship::Ours => None,
            crate::render::removable::Authorship::Foreign => Some(KeepReason::Foreign),
            _ => Some(KeepReason::Modified),
        };
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Some(KeepReason::Foreign);
    };
    let content = String::from_utf8_lossy(&bytes);
    let agent = rel
        .strip_prefix(".pi/agents/")
        .and_then(|name| name.strip_suffix(".md"))
        .filter(|name| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        });
    let owned = match rel {
        ".pi/navori.json" => owns_pi_manifest(&content),
        ".pi/extensions/navori.ts" => owns_pi_source(&content),
        ".pi/navori/orchestrator.md" => owns_pi_orchestrator(&content),
        _ => agent.is_some_and(|name| is_pi_rendered_role(name) && owns_pi_agent(&content, name)),
    };
    if owned {
        return None;
    }
    let claims = content.contains("navori:managed-file id=\"pi-") || pi_runtime_claim(&content);
    Some(if claims {
        KeepReason::Modified
    } else {
        KeepReason::Foreign
    })
}

/// `/"_navori"\s*:\s*{\s*"id": "pi-runtime"/`.
fn pi_runtime_claim(content: &str) -> bool {
    static CLAIM: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""_navori"\s*:\s*\{\s*"id": "pi-runtime""#).ok()
    });
    CLAIM.as_ref().is_some_and(|re| re.is_match(content))
}

/// `applyPiOwnership`: for `.pi/` only, Pi's verdict replaces the generic one (symlinks and
/// ephemerals keep theirs). A Pi shell script is cut around the user's text when still ours; any
/// other mixed `.pi` file stays whole.
fn apply_pi_ownership(cwd: &Path, plan: PrunePlan) -> PrunePlan {
    let is_pi = |rel: &str| rel.starts_with(".pi/");
    let mut out = PrunePlan::default();
    for (rel, content) in plan.strip {
        if !is_pi(&rel) {
            out.strip.push((rel, content));
        } else if !is_pi_shell_script(&rel) {
            out.keep.push((rel, KeepReason::Modified));
        } else if let Some(reason) = pi_verdict(cwd, &rel) {
            out.keep.push((rel, reason));
        } else {
            out.strip.push((rel, content));
        }
    }
    for rel in plan.remove {
        if !is_pi(&rel) {
            out.remove.push(rel);
        } else if let Some(reason) = pi_verdict(cwd, &rel) {
            out.keep.push((rel, reason));
        } else {
            out.remove.push(rel);
        }
    }
    for (rel, reason) in plan.keep {
        let rejudge = is_pi(&rel)
            && !is_pi_shell_script(&rel)
            && matches!(reason, KeepReason::Foreign | KeepReason::Modified);
        if !rejudge {
            out.keep.push((rel, reason));
        } else if let Some(reason) = pi_verdict(cwd, &rel) {
            out.keep.push((rel, reason));
        } else {
            out.remove.push(rel);
        }
    }
    out
}

/// `planOrphanRemoval(cwd, paths, config, skip, keepRule)`: what `render --prune` may delete out
/// of the orphaned outputs of a disabled engine, file by file. `skip` are the ephemeral harness
/// paths (a trailing `/` is dropped); the walk never descends into them.
///
/// # Errors
/// [`PruneDelegate`] for a non-UTF-8 entry name.
pub fn plan_orphan_removal(
    cwd: &Path,
    paths: &[String],
    config: &JsValue,
    skip: &[&str],
    keep_rule: &mut dyn FnMut(&Path) -> Option<KeepReason>,
) -> Result<PrunePlan, PruneDelegate> {
    let mut walk = Walk {
        cwd,
        view: DiskView(cwd),
        config,
        skip: skip
            .iter()
            .map(|s| s.strip_suffix('/').unwrap_or(s))
            .collect(),
        keep_rule,
        plan: PrunePlan::default(),
    };
    for path in paths {
        walk.visit(path, 0)?;
    }
    Ok(apply_pi_ownership(cwd, walk.plan))
}

/// The `--prune` verdict of `runRenderCore`: the plan with the nested `.gitignore` of an engine
/// that still needs it (#1291) taken out of `remove`.
///
/// # Errors
/// [`PruneDelegate`], see [`plan_orphan_removal`].
pub fn plan_prune(
    cwd: &Path,
    paths: &[String],
    effective: &JsValue,
    engines: &[String],
    skip: &[&str],
    keep_rule: &mut dyn FnMut(&Path) -> Option<KeepReason>,
) -> Result<PrunePlan, PruneDelegate> {
    let mut plan = plan_orphan_removal(cwd, paths, effective, skip, keep_rule)?;
    let view = DiskView(cwd);
    plan.remove.retain(|rel| {
        !(matches!(rel.as_str(), ".claude/.gitignore" | ".codex/.gitignore")
            && rel
                .strip_suffix("/.gitignore")
                .is_some_and(|dir| should_have_nested_gitignore(&view, dir, engines)))
    });
    Ok(plan)
}

/// `removeEmptyDirs(cwd, roots)`: drop the directories a prune emptied, deepest first, under each
/// root (the root included). A directory that still holds anything stays; a symlink is not swept.
///
/// # Errors
/// The OS error of a removal that is not "not empty".
pub fn remove_empty_dirs(fs: &mut dyn Fs, cwd: &Path, roots: &[String]) -> std::io::Result<()> {
    fn sweep(fs: &mut dyn Fs, cwd: &Path, rel: &str, depth: usize) -> std::io::Result<()> {
        if depth > MAX_DEPTH {
            return Ok(());
        }
        let abs = cwd.join(rel);
        match std::fs::symlink_metadata(&abs) {
            Ok(meta) if meta.is_dir() => {}
            _ => return Ok(()),
        }
        let Ok(entries) = std::fs::read_dir(&abs) else {
            return Ok(());
        };
        let mut dirs: Vec<std::ffi::OsString> = entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name())
            .collect();
        dirs.sort_by(|a, b| os_str::to_bytes(a).cmp(os_str::to_bytes(b)));
        for name in dirs {
            let Some(name) = name.to_str() else { continue };
            sweep(fs, cwd, &format!("{rel}/{name}"), depth + 1)?;
        }
        fs.remove_empty_dir(&abs)
    }
    for root in roots {
        sweep(fs, cwd, root, 0)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::fs::RealFs;
    use crate::render::nested_gitignore::EPHEMERAL_HARNESS_PATHS;

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-prune-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn write(dir: &Path, rel: &str, content: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    }

    fn plan(dir: &Path, paths: &[&str], engines: &[&str]) -> Result<PrunePlan, PruneDelegate> {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        let engines: Vec<String> = engines.iter().map(|e| (*e).to_owned()).collect();
        let config = JsValue::Object(crate::js_json::JsObject::default());
        plan_prune(
            dir,
            &paths,
            &config,
            &engines,
            &EPHEMERAL_HARNESS_PATHS,
            &mut |_| None,
        )
    }

    #[cfg(unix)]
    #[test]
    fn foreign_files_ephemerals_and_symlinks_are_kept_byte_sorted() {
        let dir = fixture("keep");
        write(&dir, ".cursor/rules/b.mdc", "mine");
        write(&dir, ".cursor/mcp.json", "{}");
        write(&dir, ".codex/progress/state.json", "{}");
        std::fs::create_dir_all(dir.join("elsewhere")).expect("mkdir");
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join(".cursor/link")).expect("link");
        let plan = plan(&dir, &[".cursor", ".codex"], &["claude"]).expect("plan");
        assert!(plan.remove.is_empty() && plan.strip.is_empty());
        assert_eq!(
            plan.keep,
            [
                (".cursor/link".to_owned(), KeepReason::Symlink),
                (".cursor/mcp.json".to_owned(), KeepReason::Foreign),
                (".cursor/rules/b.mdc".to_owned(), KeepReason::Foreign),
                (".codex/progress".to_owned(), KeepReason::Ephemeral),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_nested_gitignore_is_removed_unless_its_engine_or_state_remains() {
        let block = "# navori:managed start id=\"nested-gitignore-harness\" hash=\"0\" version=\"0.12.2\" source=\"@navori/core\"\nprogress/\n# navori:managed end id=\"nested-gitignore-harness\"\n";
        let dir = fixture("nested");
        write(&dir, ".codex/.gitignore", block);
        let gone = plan(&dir, &[".codex"], &["claude"]).expect("plan");
        assert_eq!(gone.remove, [".codex/.gitignore"]);
        let enabled = plan(&dir, &[".codex"], &["claude", "codex"]).expect("plan");
        assert!(enabled.remove.is_empty() && enabled.keep.is_empty());
        write(&dir, ".codex/progress/state.json", "{}");
        let state = plan(&dir, &[".codex"], &["claude"]).expect("plan");
        assert!(state.remove.is_empty(), "state still needs the file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_root_is_never_walked() {
        let dir = fixture("root-link");
        write(&dir, "outside/a.md", "x");
        std::os::unix::fs::symlink(dir.join("outside"), dir.join(".cursor")).expect("link");
        let plan = plan(&dir, &[".cursor"], &["claude"]).expect("plan");
        assert!(plan.remove.is_empty());
        assert_eq!(plan.keep, [(".cursor".to_owned(), KeepReason::Symlink)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pi_file_is_judged_by_pi_ownership_not_the_generic_markers() {
        let dir = fixture("pi-verdicts");
        // Ours: the extension carries Pi's own header; deleting it is the point of the prune.
        write(
            &dir,
            ".pi/extensions/navori.ts",
            &crate::render::pi_owned::serialize_pi_source("export {};\n"),
        );
        // Claims navori but fails Pi's validators: edited, kept.
        write(
            &dir,
            ".pi/navori/orchestrator.md",
            "<!-- navori:managed-file id=\"pi-orchestrator\" -->\nedited\n",
        );
        // Carries nothing of navori's: foreign, kept, even with a generic marker inside.
        write(&dir, ".pi/settings.json", "{\"theme\":\"dark\"}");
        write(
            &dir,
            ".pi/notes.txt",
            "# navori:managed start id=\"x\" hash=\"0\"\n# navori:managed end id=\"x\"\n",
        );
        let plan = plan(&dir, &[".pi"], &["claude"]).expect("plan");
        assert_eq!(plan.remove, [".pi/extensions/navori.ts"]);
        assert!(plan.strip.is_empty());
        let kept: std::collections::BTreeMap<_, _> = plan.keep.iter().cloned().collect();
        assert_eq!(
            kept.get(".pi/navori/orchestrator.md"),
            Some(&KeepReason::Modified)
        );
        assert_eq!(kept.get(".pi/settings.json"), Some(&KeepReason::Foreign));
        assert_eq!(kept.get(".pi/notes.txt"), Some(&KeepReason::Foreign));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_pi_symlink_keeps_its_generic_verdict_and_a_pi_script_is_judged_by_authorship() {
        let dir = fixture("pi-links");
        write(&dir, "elsewhere/a.ts", "x");
        std::fs::create_dir_all(dir.join(".pi/extensions")).expect("mkdir");
        std::os::unix::fs::symlink(
            dir.join("elsewhere/a.ts"),
            dir.join(".pi/extensions/navori.ts"),
        )
        .expect("link");
        // A hook that is the user's own text, no navori block: foreign, never stripped.
        write(&dir, ".pi/navori/hooks/mine.sh", "#!/bin/sh\necho mine\n");
        let plan = plan(&dir, &[".pi"], &["claude"]).expect("plan");
        assert!(plan.remove.is_empty() && plan.strip.is_empty());
        let kept: std::collections::BTreeMap<_, _> = plan.keep.iter().cloned().collect();
        assert_eq!(
            kept.get(".pi/extensions/navori.ts"),
            Some(&KeepReason::Symlink)
        );
        assert_eq!(
            kept.get(".pi/navori/hooks/mine.sh"),
            Some(&KeepReason::Foreign)
        );
        assert!(std::fs::read_to_string(dir.join("elsewhere/a.ts")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pi_shell_script_paths_match_the_ts_pattern() {
        for yes in [
            ".pi/navori/hooks/guard-destructive.sh",
            ".pi/navori/scripts/a_b/c-d.e.sh",
        ] {
            assert!(is_pi_shell_script(yes), "{yes}");
        }
        for no in [
            ".pi/navori/hooks/Guard.sh",
            ".pi/navori/hooks/a/b.sh",
            ".pi/navori/scripts/.hidden.sh",
            ".pi/navori/hooks/a.txt",
            ".pi/hooks/a.sh",
        ] {
            assert!(!is_pi_shell_script(no), "{no}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_names_delegate() {
        let dir = fixture("delegate");
        let odd = dir.join(".cursor");
        std::fs::create_dir_all(&odd).expect("mkdir");
        // APFS rejects non-UTF-8 names; where the filesystem takes one, the walk delegates.
        if std::fs::write(odd.join(os_str::from_bytes(b"\xff.md".to_vec())), "x").is_ok() {
            assert_eq!(plan(&dir, &[".cursor"], &["claude"]), Err(PruneDelegate));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_dirs_go_deepest_first_and_a_non_empty_one_stays() {
        let dir = fixture("sweep");
        std::fs::create_dir_all(dir.join(".codex/a/b")).expect("mkdir");
        write(&dir, ".cursor/keep/mine.md", "x");
        std::fs::create_dir_all(dir.join(".cursor/empty")).expect("mkdir");
        let roots = vec![".codex".to_owned(), ".cursor".to_owned()];
        remove_empty_dirs(&mut RealFs::unscoped("test"), &dir, &roots).expect("sweep");
        assert!(!dir.join(".codex").exists());
        assert!(!dir.join(".cursor/empty").exists());
        assert!(dir.join(".cursor/keep/mine.md").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_dir_is_not_swept() {
        let dir = fixture("sweep-link");
        std::fs::create_dir_all(dir.join("outside/empty")).expect("mkdir");
        std::os::unix::fs::symlink(dir.join("outside"), dir.join(".codex")).expect("link");
        remove_empty_dirs(&mut RealFs::unscoped("test"), &dir, &[".codex".to_owned()])
            .expect("sweep");
        assert!(dir.join("outside/empty").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
