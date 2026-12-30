//! Registry adapters and host of comment-draft-confirm and pr-publisher-confirm (spec 0060 T14,
//! R70, R72).
//!
//! Before stdin: the accredited extraction profile (which also says whether jq and node are on
//! `PATH`) and the programs the script carries. After stdin the rules run against
//! [`SystemHost`]: the draft file, the `jq`/`node` extraction the script runs on it, and, for the
//! Codex copy of pr-publisher-confirm, the `node` program that runs `navori codex approval
//! request`. That request records an approval, so a shadow call answers "unobserved" there.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use navori_hooks::hooks::{comment_draft_confirm, pr_publisher_confirm};
use navori_hooks::runner::{self, Evaluation, Failure};
use navori_hooks::shell::draft_body::DraftHost;
use navori_hooks::shell::prepare::{self, Limits, Request};
use navori_hooks::shell::subcommand::{self, Call, Capture, Input};

use crate::engine_root;
use crate::facts_cache::FactsCache;
use crate::hook::{Evaluator, Invocation, Recorder, Snapshot};
use crate::hook_facts::{collect_cached, shell_pwd};
use crate::quality_gate::{on_path, resolve};

/// `head -c 200000`.
const HEAD_BYTES: u64 = 200_000;

/// The real host of one invocation.
struct SystemHost<'a> {
    env: &'a [(OsString, OsString)],
    cwd: &'a Path,
    pwd: &'a str,
    shadow: bool,
}

impl SystemHost<'_> {
    /// `name args` from the hook's directory with `input` on stdin: `$?` and stdout, `None` when
    /// `PATH` holds no executable `name`.
    fn run(
        &self,
        name: &str,
        args: &[&str],
        input: &[u8],
    ) -> Result<Option<(i32, Vec<u8>)>, Failure> {
        self.run_with_env(self.env, name, args, input)
    }

    /// As [`Self::run`], with `base` as the environment the child starts from.
    fn run_with_env(
        &self,
        base: &[(OsString, OsString)],
        name: &str,
        args: &[&str],
        input: &[u8],
    ) -> Result<Option<(i32, Vec<u8>)>, Failure> {
        let Some(program) = resolve(base, name, self.pwd) else {
            return Ok(None);
        };
        let env = subcommand::child_env(base, OsStr::new(self.pwd), None, &program, &[]);
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let done = subcommand::run(&Call {
            program: &program,
            args: &args,
            cwd: self.cwd,
            env: &env,
            input: Input::Bytes(input),
            capture: Capture::Separate,
            timeout: None,
        })
        .map_err(|error| Failure(format!("{name} could not run: {error}")))?;
        Ok(Some((done.status, done.stdout)))
    }
}

impl SystemHost<'_> {
    /// Where a gate probe runs and with which environment: the hook's directory, or `dir` (a
    /// worktree reached by `cd`), where a relative `GIT_INDEX_FILE` of the hook's directory means
    /// nothing and is dropped.
    fn probe_scope(&self, dir: Option<&str>) -> (PathBuf, Vec<(OsString, OsString)>) {
        use navori_core::gate::cache;
        let mut env = cache::probe_env(self.env.iter().cloned());
        let cwd = match dir {
            Some(path) => {
                env.retain(|(key, _)| key != "GIT_INDEX_FILE");
                PathBuf::from(path)
            }
            None => self.cwd.to_path_buf(),
        };
        (cwd, env)
    }
}

impl DraftHost for SystemHost<'_> {
    fn read_head(&self, path: &str) -> Option<Vec<u8>> {
        let target = self.cwd.join(path);
        if !fs::metadata(&target).is_ok_and(|meta| meta.is_file()) {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(&target)
            .ok()?
            .take(HEAD_BYTES)
            .read_to_end(&mut bytes)
            .ok()?;
        Some(bytes)
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
        Ok(self
            .run(program, args, &[])?
            .map(|(_, stdout)| stdout)
            .unwrap_or_default())
    }
}

impl pr_publisher_confirm::Host for SystemHost<'_> {
    fn on_path(&self, name: &str) -> bool {
        on_path(self.env, name, self.pwd)
    }

    fn worktree_dir(&self, path: &str) -> Option<String> {
        let wanted = fs::canonicalize(path).ok()?;
        if !wanted.is_dir() {
            return None;
        }
        // Like the shell script, git runs without the hook's `GIT_*` (a `GIT_DIR` or
        // `GIT_WORK_TREE` from the host would list another repository's worktrees).
        let scrubbed = navori_core::gate::cache::probe_env(self.env.iter().cloned());
        let (_, listing) = self
            .run_with_env(&scrubbed, "git", &["worktree", "list", "--porcelain"], &[])
            .ok()??;
        let listing = String::from_utf8(listing).ok()?;
        listing
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .any(|entry| fs::canonicalize(entry).is_ok_and(|real| real == wanted))
            .then(|| wanted.to_str().map(str::to_owned))
            .flatten()
    }

    fn current_branch(&self, dir: Option<&str>) -> Option<String> {
        let (cwd, env) = self.probe_scope(dir);
        let cwd = cwd.to_str()?;
        let args = ["-C", cwd, "symbolic-ref", "-q", "--short", "HEAD"];
        let (status, out) = self.run_with_env(&env, "git", &args, &[]).ok()??;
        let branch = String::from_utf8(out).ok()?;
        (status == 0).then(|| branch.trim_end_matches('\n').to_owned())
    }

    fn full_green(&self, dir: Option<&str>) -> bool {
        use navori_core::gate::cache;
        let (cwd, env) = self.probe_scope(dir);
        cache::probe_full_clean(&cwd, &cwd, &env).is_some()
    }

    fn fast_green(&self, dir: Option<&str>) -> bool {
        use navori_core::gate::cache::ProbeMode;
        let (cwd, env) = self.probe_scope(dir);
        // `navori gate probe --clean`, then an index equal to HEAD: a PR publishes HEAD.
        crate::gate_probe::answer(&cwd, &cwd, &env, ProbeMode::Clean, false)
            .is_some_and(|answer| answer.code == 0)
            && navori_core::content_identity::index_equals_head(&cwd, &env)
    }

    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        if self.shadow {
            return Err(runner::unobserved());
        }
        Ok(match self.run("node", &["-e", program], payload)? {
            Some((0, stdout)) => Some(stdout),
            _ => None,
        })
    }
}

/// The shared preparation: the accredited profile, the script text and `$PWD`.
fn prepared<'a>(
    invocation: &'a Invocation,
    snapshot: &Snapshot<'a>,
    engines: &'a [navori_hooks::runner::Engine],
) -> Result<(navori_hooks::shell::prepare::Prepared<'a>, &'a str, String), String> {
    let request = Request {
        engine: invocation.engine,
        engines,
        event: invocation.event.as_deref(),
        args: &invocation.args,
        script: &invocation.requested,
        source: snapshot.source,
        env: snapshot.env,
    };
    let cache = engine_root::project_root(invocation.engine, &invocation.engine_root)
        .map(FactsCache::in_project);
    let prepared = collect_cached(request, snapshot.cwd, Limits::default(), cache.as_ref())
        .map_err(|e| e.to_string())?;
    let source = std::str::from_utf8(snapshot.source).map_err(|_| "script is not UTF-8")?;
    let inherited = prepare::env_value(snapshot.env, "PWD")
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| "PWD is not UTF-8".to_owned())
        })
        .transpose()?;
    let pwd = shell_pwd(inherited, snapshot.cwd)?;
    Ok((prepared, source, pwd))
}

/// The consent the native comment-draft-confirm honors (spec 0073 R5): the project declares
/// `autonomy.mode: orchestrated` and the stored consent is valid for this checkout. Read only:
/// a hook never writes, so a consent that does not fit simply grants nothing. Any missing fact is no grant.
#[must_use]
pub fn autonomy_grant(
    env: &[(OsString, OsString)],
    cwd: &Path,
) -> Option<comment_draft_confirm::Grant> {
    use navori_core::autonomy::{self, Mode, consent};
    let identity = autonomy::identity(cwd).ok()?;
    let declared = autonomy::read(&identity.toplevel).ok()??;
    if declared.mode != Mode::Orchestrated {
        return None;
    }
    let home = Path::new(prepare::env_value(env, "HOME")?);
    if !home.is_absolute() {
        return None;
    }
    let effective = consent::effective(&identity.toplevel, home);
    (effective.level == Mode::Orchestrated && effective.state == consent::State::Valid).then_some(
        comment_draft_confirm::Grant {
            remote: identity.remote,
        },
    )
}

/// Registry adapter for comment-draft-confirm.
///
/// # Errors
/// The ineligibility cause; the caller defers the call to the shell.
pub fn prepare_comment_draft<'a>(
    invocation: &'a Invocation,
    snapshot: Snapshot<'a>,
) -> Result<Evaluator<'a>, String> {
    let (prepared, source, pwd) = prepared(invocation, &snapshot, comment_draft_confirm::ENGINES)?;
    let context = comment_draft_confirm::Context {
        engine: invocation.engine,
        profile: prepared.profile(),
        capture: prepared.capture(),
        rendered: comment_draft_confirm::Rendered::from_script(source)?,
    };
    let (env, cwd) = (snapshot.env, snapshot.cwd);
    let grant = autonomy_grant(env, cwd);
    Ok(Box::new(
        move |payload: &[u8], recorder: &dyn Recorder| -> Result<Evaluation, Failure> {
            let host = SystemHost {
                env,
                cwd,
                pwd: &pwd,
                shadow: recorder.shadow(),
            };
            comment_draft_confirm::evaluate_with_grant(payload, &context, &host, grant.as_ref())
        },
    ))
}

/// Registry adapter for pr-publisher-confirm.
///
/// # Errors
/// The ineligibility cause; the caller defers the call to the shell.
pub fn prepare_pr_publisher<'a>(
    invocation: &'a Invocation,
    snapshot: Snapshot<'a>,
) -> Result<Evaluator<'a>, String> {
    let (prepared, source, pwd) = prepared(invocation, &snapshot, pr_publisher_confirm::ENGINES)?;
    let context = pr_publisher_confirm::Context {
        engine: invocation.engine,
        profile: prepared.profile(),
        capture: prepared.capture(),
        rendered: pr_publisher_confirm::Rendered::from_script(source)?,
    };
    let (env, cwd) = (snapshot.env, snapshot.cwd);
    Ok(Box::new(
        move |payload: &[u8], recorder: &dyn Recorder| -> Result<Evaluation, Failure> {
            let host = SystemHost {
                env,
                cwd,
                pwd: &pwd,
                shadow: recorder.shadow(),
            };
            pr_publisher_confirm::evaluate(payload, &context, &host)
        },
    ))
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test fixture")]
mod tests {
    use super::*;
    use navori_hooks::hooks::pr_publisher_confirm::Host;

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    // Issue #2167: a foreign GIT_DIR / GIT_WORK_TREE / GIT_INDEX_FILE in the hook env must not
    // hide the linked worktree of the real repository.
    #[test]
    fn worktree_dir_ignores_foreign_git_env() {
        let root = std::env::temp_dir().join(format!("navori-wtdir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("mkdir root");
        let repo = root.join("repo");
        let linked = root.join("linked");
        let foreign = root.join("foreign");
        for dir in [&repo, &foreign] {
            fs::create_dir(dir).expect("mkdir");
            git(dir, &["init", "-q", "-b", "main"]);
            git(
                dir,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    "x",
                ],
            );
        }
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                linked.to_str().expect("utf8"),
                "-b",
                "w",
            ],
        );
        let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(key, _)| !key.as_encoded_bytes().starts_with(b"GIT_"))
            .collect();
        env.push(("GIT_DIR".into(), foreign.join(".git").into()));
        env.push(("GIT_WORK_TREE".into(), foreign.clone().into()));
        env.push(("GIT_INDEX_FILE".into(), foreign.join(".git/index").into()));
        let pwd = repo.to_str().expect("utf8");
        let host = SystemHost {
            env: &env,
            cwd: &repo,
            pwd,
            shadow: false,
        };
        let wanted = fs::canonicalize(&linked).expect("canon");
        let found = host.worktree_dir(linked.to_str().expect("utf8"));
        let _ = fs::remove_dir_all(&root);
        assert_eq!(found, wanted.to_str().map(str::to_owned));
    }
}
