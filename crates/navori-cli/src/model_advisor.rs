//! Registry adapter and host of model-advisor (spec 0059 T16, D31, D40).
//!
//! The script has no payload-extraction partial: its fields are read by `node`. The shared
//! planner still supplies the one fact the port needs, the Bash dialect of the NUL warning, so it
//! is handed the two contract lines it looks for. `node` must be on `PATH`, or the call defers.
//! Scratchpad writes are skipped in shadow: nothing after them reads them.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use navori_core::contain::{RepoRoot, Scope, StoreRoot};
use navori_core::platform::fsmeta;
use navori_hooks::hooks::model_advisor::{self as hook, Context, Host};
use navori_hooks::runner::{Engine, Evaluation, Failure};
use navori_hooks::shell::capture::CaptureContext;
use navori_hooks::shell::prepare::{self, Limits, Request};

use crate::engine_root;
use crate::facts_cache::FactsCache;
use crate::hook::{Evaluator, Invocation, Recorder, Snapshot};
use crate::hook_facts::{collect_cached, shell_pwd};
use crate::quality_gate::on_path;

const ENGINES: &[Engine] = &[Engine::Claude, Engine::Codex];
const BLOCK_END: &str = "# navori:managed end id=\"model-advisor-base\"";
const INPUT: &str = "payload=$(cat 2>/dev/null) || payload=\"\"";
/// The extract-cmd lines the planner locates; this script does not carry them.
const CONTRACT: &[u8] = b"payload=${payload-\"$(cat)\"}\n    printf -v \"${_pf_spec%%=*}\" '%s' \"$(payload_field \"${_pf_spec#*=}\")\"\n";
const SENTINELS: [&str; 2] = [
    "navori-model-advisor.skip",
    "navori-model-advisor.effort-gated",
];

struct SystemHost<'a> {
    cwd: &'a Path,
    shadow: bool,
}

impl SystemHost<'_> {
    /// What the writes under the scratchpad `dir` may touch: the repository when `dir` is in it,
    /// otherwise `dir` alone. A relative or `..` path, and one whose ancestor resolves into the
    /// repository (a link leading out of it included), stays under the repository rule. A path
    /// through any `.git`, this checkout's or another's, is refused (#2189).
    fn scope(&self, dir: &str) -> Result<Scope, Failure> {
        // The hook may run from a subdirectory: the rule covers the whole checkout, `.git` included.
        let root = self
            .cwd
            .ancestors()
            .find(|a| a.join(".git").exists())
            .unwrap_or(self.cwd);
        let repo = RepoRoot::new(root).map_err(|e| thrown(&e))?;
        // Rebuilt from components: a trailing separator would make the link check follow.
        let full: PathBuf = self.path(dir).components().collect();
        if crosses_git_dir(&full) {
            return Err(Failure(format!(
                "node would throw: the scratchpad is inside a .git directory: {dir}"
            )));
        }
        if full.components().any(|c| c == Component::ParentDir)
            || full
                .ancestors()
                .any(|a| fs::canonicalize(a).is_ok_and(|real| real.starts_with(repo.path())))
        {
            return Ok(Scope::Repo(repo));
        }
        // The store root is canonical, so a linked `dir` would be followed: refuse it here.
        if fsmeta::is_link(&full).map_err(|e| thrown(&e))? {
            return Err(Failure(format!(
                "node would throw: the scratchpad is a link: {dir}"
            )));
        }
        StoreRoot::new(&full, Some(&repo))
            .map(Scope::Store)
            .map_err(|e| match e.kind() {
                // The store's own refusal speaks of a backup directory.
                io::ErrorKind::InvalidInput => Failure(format!(
                    "node would throw: the scratchpad is not a dedicated directory outside the repository: {dir}"
                )),
                _ => thrown(&e),
            })
    }

    fn path(&self, path: &str) -> PathBuf {
        self.cwd.join(path)
    }
}

/// Whether `path`, as written or once its existing part is resolved, goes through a `.git`.
fn crosses_git_dir(path: &Path) -> bool {
    let named = |p: &Path| {
        p.components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case(".git"))
    };
    named(path)
        || path
            .ancestors()
            .find_map(|a| fs::canonicalize(a).ok())
            .is_some_and(|real| named(&real))
}

fn thrown(error: &io::Error) -> Failure {
    Failure(format!("node would throw: {error}"))
}

impl Host for SystemHost<'_> {
    fn is_file(&self, path: &str) -> bool {
        fs::metadata(self.path(path)).is_ok_and(|meta| meta.is_file())
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        fs::read(self.path(path)).ok()
    }

    fn write_state(&self, dir: &str, path: &str, content: &str) -> Result<(), Failure> {
        if self.shadow {
            return Ok(());
        }
        let scope = self.scope(dir)?;
        let scoped = navori_core::fs_write::scoped(&scope);
        scoped
            .create_dir_all(self.path(dir))
            .map_err(|e| thrown(&e))?;
        scoped
            .write(self.path(path), content)
            .map_err(|e| thrown(&e))
    }

    fn sentinel(&self, dir: &str, name: Option<&str>) -> Result<(), Failure> {
        if self.shadow {
            return Ok(());
        }
        let scope = self.scope(dir)?;
        let scoped = navori_core::fs_write::scoped(&scope);
        for other in SENTINELS {
            if Some(other) == name {
                continue;
            }
            match scoped.remove_file(self.path(&format!("{dir}/{other}"))) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(thrown(&e)),
                _ => {}
            }
        }
        if let Some(name) = name {
            scoped
                .write(self.path(&format!("{dir}/{name}")), "")
                .map_err(|e| thrown(&e))?;
        }
        Ok(())
    }
}

/// Registry adapter for model-advisor.
///
/// # Errors
/// The ineligibility cause; the caller defers the call to the shell.
pub fn prepare<'a>(
    invocation: &'a Invocation,
    snapshot: Snapshot<'a>,
) -> Result<Evaluator<'a>, String> {
    let phase = hook::phase(&invocation.args).ok_or("hook mode is not ported")?;
    if !invocation
        .event
        .as_deref()
        .is_none_or(|event| event == phase)
    {
        return Err("unsupported hook event".to_owned());
    }
    let mode = invocation.args[0]
        .to_str()
        .ok_or("mode is not UTF-8")?
        .to_owned();
    let source = std::str::from_utf8(snapshot.source).map_err(|_| "script is not UTF-8")?;
    if let Some(end) = source.find(BLOCK_END)
        && source[end + BLOCK_END.len()..].lines().any(|line| {
            let line = line.trim_start_matches([' ', '\t']);
            !line.is_empty() && !line.starts_with('#')
        })
    {
        return Err("the user section holds commands".to_owned());
    }
    let mut inputs = source.split('\n').enumerate().filter(|(_, l)| *l == INPUT);
    let input_line = inputs.next().ok_or("the payload capture is missing")?.0 + 1;
    if inputs.next().is_some() {
        return Err("the payload capture is ambiguous".to_owned());
    }
    let request = Request {
        engine: invocation.engine,
        engines: ENGINES,
        event: None,
        args: &[],
        script: &invocation.requested,
        source: CONTRACT,
        env: snapshot.env,
    };
    let cache = engine_root::project_root(invocation.engine, &invocation.engine_root)
        .map(FactsCache::in_project);
    let prepared = collect_cached(request, snapshot.cwd, Limits::default(), cache.as_ref())
        .map_err(|e| e.to_string())?;
    let text = |name: &str| -> Result<Option<String>, String> {
        prepare::env_value(snapshot.env, name)
            .map(|value| {
                value
                    .to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{name} is not UTF-8"))
            })
            .transpose()
    };
    let pwd = shell_pwd(text("PWD")?, snapshot.cwd)?;
    if !on_path(snapshot.env, "node", &pwd) {
        return Err("node is not on PATH".to_owned());
    }
    let context = Context {
        capture: CaptureContext {
            input_line,
            ..prepared.capture()
        },
        mode,
        effort: text("CLAUDE_EFFORT")?.filter(|e| !e.is_empty()),
    };
    let cwd = snapshot.cwd;
    Ok(Box::new(
        move |payload: &[u8], recorder: &dyn Recorder| -> Result<Evaluation, Failure> {
            let host = SystemHost {
                cwd,
                shadow: recorder.shadow(),
            };
            hook::evaluate(payload, &context, &host)
        },
    ))
}

#[cfg(test)]
#[allow(
    clippy::mixed_attributes_style,
    reason = "unix-only: the tests link directories"
)]
mod tests {
    #![cfg(unix)]
    #![allow(clippy::expect_used, reason = "test assertions")]
    #![allow(
        clippy::disallowed_methods,
        reason = "test fixtures mutate the filesystem directly"
    )]
    use super::*;

    /// A state directory that is a link outside the repo takes neither the state file nor the
    /// sentinel, and the link is left alone.
    #[test]
    fn containment_state_writes_never_follow_a_linked_directory() {
        let base = std::env::temp_dir().join(format!("navori-ma-contain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let outside = base.join("outside");
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::create_dir_all(&outside).expect("outside");
        let repo = std::fs::canonicalize(&repo).expect("canonical");
        std::os::unix::fs::symlink(&outside, repo.join("state")).expect("link");
        let host = SystemHost {
            cwd: &repo,
            shadow: false,
        };
        assert!(host.write_state("state", "state/f.json", "{}").is_err());
        assert!(host.sentinel("state", Some(SENTINELS[0])).is_err());
        assert!(
            std::fs::read_dir(&outside)
                .expect("outside")
                .next()
                .is_none(),
            "nothing landed outside"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A repo and an empty directory beside it, both left uncanonicalized on purpose (macOS
    /// reaches the temp directory through a link).
    fn fixture(tag: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("navori-ma-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo")).expect("repo");
        std::fs::create_dir_all(base.join("outside")).expect("outside");
        (base.clone(), base.join("repo"))
    }

    /// The host scratchpad lives outside the repo: it takes the state file and swaps sentinels,
    /// whether or not it exists yet.
    #[test]
    fn a_scratchpad_outside_the_repo_takes_state_and_sentinels() {
        let (base, repo) = fixture("outside");
        let host = SystemHost {
            cwd: &repo,
            shadow: false,
        };
        for pad in [base.join("outside"), base.join("missing/scratchpad")] {
            let dir = pad.to_str().expect("utf-8");
            host.write_state(dir, &format!("{dir}/f.json"), "{}")
                .expect("state");
            host.sentinel(dir, Some(SENTINELS[0])).expect("first");
            host.sentinel(dir, Some(SENTINELS[1])).expect("second");
            assert_eq!(std::fs::read(pad.join("f.json")).expect("read"), b"{}");
            assert!(!pad.join(SENTINELS[0]).exists());
            assert!(pad.join(SENTINELS[1]).is_file());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Outside the repo, a linked state file, sentinel or scratchpad is refused and the link
    /// target is left as it was.
    #[test]
    fn containment_outside_scratchpad_writes_never_follow_a_link() {
        let (base, repo) = fixture("links");
        let pad = base.join("outside");
        let victim = base.join("victim");
        std::fs::write(&victim, "keep").expect("victim");
        std::os::unix::fs::symlink(&victim, pad.join("f.json")).expect("state link");
        std::os::unix::fs::symlink(&victim, pad.join(SENTINELS[0])).expect("sentinel link");
        std::os::unix::fs::symlink(&pad, base.join("linked")).expect("dir link");
        let host = SystemHost {
            cwd: &repo,
            shadow: false,
        };
        let dir = pad.to_str().expect("utf-8");
        assert!(
            host.write_state(dir, &format!("{dir}/f.json"), "{}")
                .is_err()
        );
        assert!(host.sentinel(dir, Some(SENTINELS[0])).is_err());
        assert_eq!(std::fs::read(&victim).expect("read"), b"keep");
        for linked in ["linked", "linked/"] {
            let dir = format!("{}/{linked}", base.display());
            assert!(
                host.write_state(&dir, &format!("{dir}/g.json"), "{}")
                    .is_err()
            );
        }
        assert!(!pad.join("g.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// From a subdirectory the whole checkout is the repository: its `.git` is refused, by path or
    /// through a link, and the rest of the checkout is writable.
    #[test]
    fn containment_from_a_subdirectory_covers_the_checkout() {
        let (base, repo) = fixture("subdir");
        std::fs::create_dir_all(repo.join(".git/y")).expect("git dir");
        std::fs::create_dir_all(repo.join("sub")).expect("sub");
        std::os::unix::fs::symlink(repo.join(".git"), base.join("alias")).expect("link");
        let sub = repo.join("sub");
        let host = SystemHost {
            cwd: &sub,
            shadow: false,
        };
        for dir in [repo.join(".git/y"), base.join("alias/y")] {
            let dir = dir.to_str().expect("utf-8");
            assert!(
                host.write_state(dir, &format!("{dir}/f.json"), "{}")
                    .is_err(),
                "{dir}"
            );
            assert!(host.sentinel(dir, Some(SENTINELS[0])).is_err(), "{dir}");
        }
        assert!(
            std::fs::read_dir(repo.join(".git/y"))
                .expect("git dir")
                .next()
                .is_none(),
            "nothing landed in .git"
        );
        let pad = repo.join("pad");
        let dir = pad.to_str().expect("utf-8");
        host.write_state(dir, &format!("{dir}/f.json"), "{}")
            .expect("state");
        assert!(pad.join("f.json").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Asserts that neither the state file nor a sentinel lands in `pad` for a hook run from `cwd`.
    fn assert_git_dir_refused(cwd: &Path, pad: &Path) {
        let host = SystemHost { cwd, shadow: false };
        let dir = pad.to_str().expect("utf-8");
        let Failure(message) = host
            .write_state(dir, &format!("{dir}/f.json"), "{}")
            .expect_err("a scratchpad inside .git");
        assert!(message.contains("inside a .git directory"), "{message}");
        assert!(host.sentinel(dir, Some(SENTINELS[0])).is_err(), "{dir}");
        assert!(!pad.join("f.json").exists(), "{dir}");
        assert!(!pad.join(SENTINELS[0]).exists(), "{dir}");
    }

    /// From a linked worktree (its `.git` is a file) the main checkout's `.git` is refused: by path,
    /// before the directory exists, and through a link.
    #[test]
    fn containment_a_linked_worktree_refuses_the_main_git_dir() {
        let (base, main) = fixture("linked-worktree");
        std::fs::create_dir_all(main.join(".git/y")).expect("git dir");
        let worktree = main.join("wt");
        std::fs::create_dir_all(worktree.join("s")).expect("worktree");
        std::fs::write(worktree.join(".git"), "gitdir: ../.git/worktrees/wt\n").expect("git file");
        std::os::unix::fs::symlink(main.join(".git"), base.join("alias")).expect("link");
        for pad in [
            main.join(".git/y"),
            main.join(".git/new/pad"),
            base.join("alias/y"),
            base.join("alias/new"),
        ] {
            assert_git_dir_refused(&worktree.join("s"), &pad);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A nested repository and the one around it refuse each other's `.git`.
    #[test]
    fn containment_nested_repos_refuse_each_others_git_dir() {
        let (base, outer) = fixture("nested");
        let inner = outer.join("inner");
        std::fs::create_dir_all(outer.join(".git/y")).expect("outer git dir");
        std::fs::create_dir_all(inner.join(".git/y")).expect("inner git dir");
        assert_git_dir_refused(&inner, &outer.join(".git/y"));
        assert_git_dir_refused(&outer, &inner.join(".git/y"));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A scratchpad that contains the repo is refused with a message about the scratchpad.
    #[test]
    fn containment_a_scratchpad_around_the_repo_is_refused() {
        let (base, repo) = fixture("around");
        let host = SystemHost {
            cwd: &repo,
            shadow: false,
        };
        let dir = base.to_str().expect("utf-8");
        let Failure(message) = host
            .write_state(dir, &format!("{dir}/f.json"), "{}")
            .expect_err("a scratchpad around the repo");
        assert!(message.contains("the scratchpad is not"), "{message}");
        assert!(!base.join("f.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A directory inside the repo that links outside stays refused when it is written as an
    /// absolute, uncanonicalized path, and so do `..` paths.
    #[test]
    fn containment_repo_aliases_and_parent_paths_stay_contained() {
        let (base, repo) = fixture("alias");
        std::os::unix::fs::symlink(base.join("outside"), repo.join("state")).expect("link");
        let canonical = std::fs::canonicalize(&repo).expect("canonical");
        let host = SystemHost {
            cwd: &canonical,
            shadow: false,
        };
        let aliases = [
            format!("{}/state", repo.display()),
            format!("{}/state/sub", repo.display()),
            "../outside".to_owned(),
            format!("{}/outside/../outside", base.display()),
        ];
        for dir in aliases {
            assert!(
                host.write_state(&dir, &format!("{dir}/f.json"), "{}")
                    .is_err(),
                "{dir}"
            );
            assert!(host.sentinel(&dir, Some(SENTINELS[0])).is_err(), "{dir}");
        }
        assert!(
            std::fs::read_dir(base.join("outside"))
                .expect("outside")
                .next()
                .is_none(),
            "nothing landed outside"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
