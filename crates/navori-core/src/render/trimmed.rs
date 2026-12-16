//! What `workspaceHarness: "minimal"` stops writing into a workspace, and its removal
//! (`WORKSPACE_TRIMMED_PATHS`, `emptyDirsToSweep` and `reconcileTrimmedWorkspace` of
//! `commands/render.ts`, spec 0018 R4/R5, spec 0043 F13).
//!
//! The plan is pure (it only reads), so a preview shows the verdict before anything is deleted.
//! It reuses [`plan_orphan_removal`] rather than growing a second judge of authorship; the commit
//! stays the only deleter ([`crate::render::command`]'s prune commit: backup, then delete, then the
//! empty-directory sweep), and a file that is not navori's is kept and reported, never touched.

use std::path::Path;

use crate::js_json::JsValue;
use crate::render::monorepo::workspace_harness;
use crate::render::nested_gitignore::EPHEMERAL_HARNESS_PATHS;
use crate::render::prune::{PruneDelegate, PrunePlan, plan_orphan_removal};

/// What a trimmed workspace no longer owns. `.claude/scripts/` is deliberately absent: a plugin
/// script is judged where its plugin is known (the plugin loop, the retired-asset sweep and
/// `render --prune`), never by a third judge that knows nothing about the hooks calling it.
pub const WORKSPACE_TRIMMED_PATHS: [&str; 5] = [
    ".claude/agents",
    ".claude/hooks",
    ".claude/context",
    ".claude/settings.json",
    ".mcp.json",
];

/// `isTrimmedHarness(config.monorepo?.workspaceHarness ?? "minimal")`.
#[must_use]
pub fn is_trimmed_harness(config: &JsValue) -> bool {
    workspace_harness(config) != "full"
}

/// `emptyDirsToSweep(config)`: the directories a trimmed workspace may be left with empty once its
/// generated files are gone. Claude's under `minimal` and `root`; under `root` with Codex, Codex's
/// too (`minimal` leaves the Codex tree as it was).
#[must_use]
pub fn empty_dirs_to_sweep(config: &JsValue) -> Vec<String> {
    let codex = workspace_harness(config) == "root" && has_engine(config, "codex");
    let mut dirs = vec![".claude/skills".to_owned(), ".claude".to_owned()];
    if codex {
        dirs.extend([".agents/skills", ".agents", ".codex"].map(str::to_owned));
    }
    dirs
}

fn has_engine(config: &JsValue, engine: &str) -> bool {
    let JsValue::Object(object) = config else {
        return false;
    };
    match object.get("engines") {
        Some(JsValue::Array(items)) => items
            .iter()
            .any(|e| matches!(e, JsValue::String(s) if s.to_rust().as_deref() == Some(engine))),
        _ => false,
    }
}

/// The trimmed paths that exist in the workspace (`existsSync`, which follows a link).
#[must_use]
pub fn present_trimmed_paths(ws_cwd: &Path) -> Vec<String> {
    WORKSPACE_TRIMMED_PATHS
        .iter()
        .filter(|rel| ws_cwd.join(rel).exists())
        .map(|rel| (*rel).to_owned())
        .collect()
}

/// The plan of `reconcileTrimmedWorkspace`: what goes (`remove`) and what stays with its reason
/// (`keep`). A file that mixes navori's blocks with the user's text is left whole and reported as
/// `modified`: this path only ever deleted navori's own files, never rewrote the user's.
///
/// # Errors
/// [`PruneDelegate`] for a non-UTF-8 entry name.
pub fn plan_trimmed_workspace(
    ws_cwd: &Path,
    present: &[String],
    ws_config: &JsValue,
) -> Result<PrunePlan, PruneDelegate> {
    if present.is_empty() {
        return Ok(PrunePlan::default());
    }
    let mut plan = plan_orphan_removal(
        ws_cwd,
        present,
        ws_config,
        &EPHEMERAL_HARNESS_PATHS,
        &mut |_| None,
    )?;
    for (rel, _) in std::mem::take(&mut plan.strip) {
        plan.keep
            .push((rel, crate::render::removable::KeepReason::Modified));
    }
    Ok(plan)
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::*;
    use crate::js_json::parse;

    fn config(text: &str) -> JsValue {
        parse(text).expect("json")
    }

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-trimmed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn sweep_roots_follow_the_mode_and_the_engines() {
        let minimal =
            config(r#"{"engines":["claude","codex"],"monorepo":{"workspaceHarness":"minimal"}}"#);
        assert_eq!(empty_dirs_to_sweep(&minimal), [".claude/skills", ".claude"]);
        let root =
            config(r#"{"engines":["claude","codex"],"monorepo":{"workspaceHarness":"root"}}"#);
        assert_eq!(empty_dirs_to_sweep(&root).len(), 5);
        let root_claude = config(r#"{"monorepo":{"workspaceHarness":"root"}}"#);
        assert_eq!(empty_dirs_to_sweep(&root_claude).len(), 2);
    }

    #[test]
    fn minimal_is_the_default_and_full_is_not_trimmed() {
        assert!(is_trimmed_harness(&config("{}")));
        assert!(!is_trimmed_harness(&config(
            r#"{"monorepo":{"workspaceHarness":"full"}}"#
        )));
    }

    #[test]
    fn a_workspace_without_trimmed_paths_plans_nothing() {
        let dir = fixture("empty");
        assert!(present_trimmed_paths(&dir).is_empty());
        let plan = plan_trimmed_workspace(&dir, &[], &config("{}")).expect("plan");
        assert_eq!(plan, PrunePlan::default());
    }

    #[test]
    fn a_user_file_in_a_trimmed_dir_is_kept_never_removed() {
        let dir = fixture("keep");
        std::fs::create_dir_all(dir.join(".claude/agents")).expect("mkdir");
        std::fs::write(dir.join(".claude/agents/mine.md"), "mine\n").expect("write");
        let present = present_trimmed_paths(&dir);
        assert_eq!(present, [".claude/agents"]);
        let plan = plan_trimmed_workspace(&dir, &present, &config("{}")).expect("plan");
        assert!(plan.remove.is_empty());
        assert_eq!(plan.keep.len(), 1);
        assert_eq!(plan.keep[0].0, ".claude/agents/mine.md");
    }
}
