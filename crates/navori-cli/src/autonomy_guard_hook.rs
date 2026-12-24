//! Registry adapter of autonomy-guard (spec 0073 R5 and R6).
//!
//! Before stdin: the accredited extraction profile and the resolved `git`. After stdin the rules
//! run against [`GitHost`], which answers the repository facts the shell reads with the same
//! `git` commands, from the hook's own directory. A missing `git` or a failed command is an
//! unknown fact, never an error.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use navori_hooks::hooks::autonomy_guard::{self as hook, Host};
use navori_hooks::runner::{Evaluation, Failure};
use navori_hooks::shell::prepare::{Limits, Request};
use navori_hooks::shell::subcommand::{self, Call, Capture, Input};

use crate::engine_root;
use crate::facts_cache::FactsCache;
use crate::hook::{Evaluator, Invocation, Recorder, Snapshot};
use crate::hook_facts::{collect_cached, command_v, shell_pwd};

/// The repository facts, read with `git` from the hook's directory.
struct GitHost<'a> {
    git: Option<PathBuf>,
    env: &'a [(OsString, OsString)],
    cwd: &'a Path,
    pwd: &'a str,
}

impl GitHost<'_> {
    /// Trimmed stdout of `git args`, `None` when `git` is missing, fails or prints nothing.
    fn git(&self, args: &[&str]) -> Option<String> {
        let program = self.git.as_ref()?;
        let env = subcommand::child_env(self.env, OsStr::new(self.pwd), None, program, &[]);
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let done = subcommand::run(&Call {
            program,
            args: &args,
            cwd: self.cwd,
            env: &env,
            input: Input::Bytes(&[]),
            capture: Capture::Separate,
            timeout: None,
        })
        .ok()?;
        if done.status != 0 {
            return None;
        }
        // Lossy, as the shell keeps the bytes: a value that is not UTF-8 is still a value, and
        // dropping it would turn an unfollowable `remote.<name>.push` into "no override".
        let text = String::from_utf8_lossy(&done.stdout);
        let text = text.trim_end_matches('\n').to_owned();
        (!text.is_empty()).then_some(text)
    }
}

impl Host for GitHost<'_> {
    fn current_branch(&self) -> Option<String> {
        self.git(&["symbolic-ref", "--quiet", "--short", "HEAD"])
    }

    fn upstream(&self) -> Option<String> {
        self.git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
    }

    fn push_default(&self) -> Option<String> {
        self.git(&["config", "--get", "push.default"])
    }

    fn remote_push(&self, remote: &str) -> Option<String> {
        let text = self.git(&["config", "--get-all", &format!("remote.{remote}.push")])?;
        text.lines().next().map(str::to_owned)
    }

    fn config_text(&self) -> Option<String> {
        let top = self.git(&["rev-parse", "--show-toplevel"])?;
        // Lossy for the same reason: one stray byte must not hide the integration branches.
        let bytes = fs::read(Path::new(&top).join("navori.config.json")).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn origin_url(&self) -> Option<String> {
        self.git(&["remote", "get-url", "origin"])
    }
}

/// Registry adapter for autonomy-guard.
///
/// # Errors
/// The ineligibility cause; the caller defers the call to the shell.
pub fn prepare<'a>(
    invocation: &'a Invocation,
    snapshot: Snapshot<'a>,
) -> Result<Evaluator<'a>, String> {
    let request = Request {
        engine: invocation.engine,
        engines: hook::ENGINES,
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
    let inherited = navori_hooks::shell::prepare::env_value(snapshot.env, "PWD")
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| "PWD is not UTF-8".to_owned())
        })
        .transpose()?;
    let pwd = shell_pwd(inherited, snapshot.cwd)?;
    let git = command_v("git", snapshot.env, snapshot.cwd);
    let (env, cwd) = (snapshot.env, snapshot.cwd);
    Ok(Box::new(
        move |payload: &[u8], _: &dyn Recorder| -> Result<Evaluation, Failure> {
            let host = GitHost {
                git: git.clone(),
                env,
                cwd,
                pwd: &pwd,
            };
            hook::evaluate_prepared(&prepared, payload, &host)
        },
    ))
}
