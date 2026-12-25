//! Registry adapter of autonomy-guard (spec 0073 R5 and R6).
//!
//! Before stdin: the accredited extraction profile and the resolved `git`. After stdin the rules
//! run against [`GitHost`], which answers the repository facts the shell reads with the same
//! `git` commands, from the hook's own directory. A missing `git` or a failed command is an
//! unknown fact, never an error.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use navori_core::platform::os_str;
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
    /// Stdout of `git args` without its trailing line breaks, `None` when `git` is missing,
    /// fails or prints nothing.
    fn git_bytes(&self, args: &[OsString]) -> Option<Vec<u8>> {
        let program = self.git.as_ref()?;
        let env = subcommand::child_env(self.env, OsStr::new(self.pwd), None, program, &[]);
        let done = subcommand::run(&Call {
            program,
            args,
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
        let mut out = done.stdout;
        while out.last() == Some(&b'\n') {
            out.pop();
        }
        (!out.is_empty()).then_some(out)
    }

    /// [`Self::git_bytes`] decoded lossily. The shell keeps the bytes, so a value that is not
    /// UTF-8 stays a value that matches no rule: dropping it would turn an unfollowable
    /// `push.default` or `remote.<name>.push` into "none set".
    fn git(&self, args: &[&str]) -> Option<String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        self.git_bytes(&args)
            .map(|out| String::from_utf8_lossy(&out).into_owned())
    }

    /// The first `remote.<name>.push` of the remote `name`, given as the bytes of its key.
    fn refspec(&self, name: &[u8]) -> Option<String> {
        let key = [&b"remote."[..], name, b".push"].concat();
        let args = ["config".into(), "--get-all".into(), os_str::from_bytes(key)];
        let out = self.git_bytes(&args)?;
        // `head -n 1`: a carriage return is part of the value.
        out.split(|byte| *byte == b'\n')
            .next()
            .map(|first| String::from_utf8_lossy(first).into_owned())
    }

    /// The bytes of the upstream's remote `name`: one that went through the lossy decoding of
    /// [`Self::upstream`] is read again, so that `git config` is asked for the real key.
    fn upstream_remote_bytes(&self, name: &str) -> Vec<u8> {
        let raw = name
            .contains(char::REPLACEMENT_CHARACTER)
            .then(|| {
                let args = ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"];
                let up = self.git_bytes(&args.map(OsString::from))?;
                let end = up.iter().position(|byte| *byte == b'/')?;
                up.get(..end).map(<[u8]>::to_vec)
            })
            .flatten()
            .filter(|raw| String::from_utf8_lossy(raw) == name);
        raw.unwrap_or_else(|| name.as_bytes().to_vec())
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
        self.refspec(remote.as_bytes())
    }

    fn upstream_remote_push(&self, remote: &str) -> Option<String> {
        self.refspec(&self.upstream_remote_bytes(remote))
    }

    fn config_text(&self) -> Option<String> {
        let top = self.git_bytes(&["rev-parse".into(), "--show-toplevel".into()])?;
        // Lossy: one stray byte must not hide the integration branches.
        let bytes = fs::read(checkout_config(top)).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn origin_url(&self) -> Option<String> {
        // Strict, unlike the other facts: a lossy name would compare equal to one that holds
        // U+FFFD. Unknown, every named repo asks, as the shell's byte comparison does.
        let bytes = self.git_bytes(&["remote".into(), "get-url".into(), "origin".into()])?;
        String::from_utf8(bytes).ok()
    }
}

/// The project config of the checkout at `toplevel`, as `git rev-parse` printed it.
fn checkout_config(toplevel: Vec<u8>) -> PathBuf {
    PathBuf::from(os_str::from_bytes(toplevel)).join("navori.config.json")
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

#[cfg(test)]
mod tests {
    // The file systems of macOS refuse such a name, so the path is checked and not opened.
    #[cfg(unix)]
    #[test]
    fn a_checkout_path_that_is_not_utf8_keeps_its_bytes() {
        let path = super::checkout_config(b"/work/a\xffb".to_vec());
        assert_eq!(
            navori_core::platform::os_str::to_bytes(path.as_os_str()),
            b"/work/a\xffb/navori.config.json"
        );
    }
}
