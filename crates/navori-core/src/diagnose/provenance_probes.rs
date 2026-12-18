//! `buildDoctorProvenance` (`commands/doctor.ts`): the child processes it runs on every `doctor`,
//! text included (`git rev-parse HEAD`, then one `--version` per CLI found on `PATH`: `navori`,
//! `claude`, `codex`, through `inspectPathCli`), and what `--json` prints of them.
//!
//! A native run spawns the same programs, in the same order and number, as the TS run, which a
//! recorded tool (`codex`, `git`) makes observable. The text report drops the results; the JSON
//! report reads them from [`ProvenanceProbes`]. The running binary's own identity
//! ([`describe_entrypoint`]) is the native replacement of `process.argv[1]`.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use sha2::{Digest, Sha256};

use crate::content_identity::hex;
use crate::diagnose::doctor_machine::Host;
use crate::platform::{env, fsmeta, proc};
use crate::posix;
use crate::process::{Failure, Request};

/// Both probes' limit.
const PROBE_TIMEOUT: Duration = Duration::from_millis(5000);

/// `CliPathObservation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliObservation {
    /// `verified`, `missing` or `unverified`.
    pub status: &'static str,
    /// The `PATH` candidate that was tried.
    pub invoked: Option<String>,
    /// Its real path.
    pub resolved: Option<String>,
    /// `--version`, trimmed.
    pub version: Option<String>,
    /// Why it is not `verified`.
    pub reason: Option<String>,
}

impl CliObservation {
    fn missing() -> Self {
        Self {
            status: "missing",
            invoked: None,
            resolved: None,
            version: None,
            reason: Some("binary absent from PATH".to_owned()),
        }
    }

    fn unverified(invoked: &str, resolved: Option<String>, reason: &str) -> Self {
        Self {
            status: "unverified",
            invoked: Some(invoked.to_owned()),
            resolved,
            version: None,
            reason: Some(reason.to_owned()),
        }
    }
}

/// What the probes of `buildDoctorProvenance` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceProbes {
    /// `git rev-parse HEAD`, trimmed; `None` when git fails (`checkoutReason`).
    pub checkout_sha: Option<String>,
    /// `inspectPathCli("navori")`.
    pub path_cli: CliObservation,
    /// `inspectPathCli("claude")`.
    pub claude: CliObservation,
    /// `inspectPathCli("codex")`.
    pub codex: CliObservation,
}

/// `buildDoctorProvenance`'s child processes, in the TS order.
#[must_use]
pub fn run_provenance_probes(host: &Host<'_>, cwd: &str) -> ProvenanceProbes {
    let checkout_sha = host
        .runner
        .run(&Request {
            program: "git",
            args: &["-C", cwd, "rev-parse", "HEAD"],
            cwd: host.process_cwd,
            env: host.env,
            input: None,
            timeout: PROBE_TIMEOUT,
        })
        .ok()
        .filter(|output| output.status.code() == Some(0))
        .map(|output| posix::js_trim(&String::from_utf8_lossy(&output.stdout)).to_owned());
    ProvenanceProbes {
        checkout_sha,
        path_cli: inspect_path_cli(host, "navori"),
        claude: inspect_path_cli(host, "claude"),
        codex: inspect_path_cli(host, "codex"),
    }
}

/// The reason `inspectPathCli` gives for a `--version` that did not answer.
fn version_failure(failure: &Failure, stderr: &str) -> String {
    static CERT: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)cert|certificate|tls|ssl").ok());
    static NETWORK: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?i)network|en(et|host|net)|econn|dns").ok());
    let matches = |re: &LazyLock<Option<Regex>>| re.as_ref().is_some_and(|re| re.is_match(stderr));
    let code = match failure {
        Failure::Timeout => Some("ETIMEDOUT"),
        Failure::Spawn(error) => match error.kind() {
            ErrorKind::NotFound => Some("ENOENT"),
            ErrorKind::PermissionDenied => Some("EACCES"),
            _ => None,
        },
    };
    if code == Some("ETIMEDOUT") {
        "version probe timeout".to_owned()
    } else if matches(&CERT) {
        "version probe certificate failure".to_owned()
    } else if matches(&NETWORK) {
        "version probe network failure".to_owned()
    } else if code == Some("ENOENT") {
        "version probe dependency absent".to_owned()
    } else {
        format!(
            "version probe failed{}",
            code.map_or_else(String::new, |code| format!(": {code}"))
        )
    }
}

/// `inspectPathCli(name)`: the first `PATH` entry holding an executable regular file `name` is run
/// with `--version` and the walk stops there, whatever the answer.
fn inspect_path_cli(host: &Host<'_>, name: &str) -> CliObservation {
    let Some(path) = env::get(host.env, "PATH") else {
        return CliObservation::missing();
    };
    let extensions = proc::path_extensions(host.env);
    for (dir, ext) in std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| extensions.iter().map(move |ext| (dir.clone(), ext)))
    {
        let candidate = posix::join(&[&dir.to_string_lossy(), &format!("{name}{ext}")]);
        let resolved = host.process_cwd.join(&candidate);
        let denied = || CliObservation::unverified(&candidate, None, "permission denied");
        match std::fs::metadata(&resolved) {
            Ok(meta) if meta.is_file() => {
                // `accessSync(X_OK)` failing with `EACCES` ends the walk without a spawn.
                if fsmeta::is_executable(&meta) == Some(false) {
                    return denied();
                }
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return denied(),
            _ => continue,
        }
        let real = match std::fs::canonicalize(&resolved) {
            Ok(real) => real.to_string_lossy().into_owned(),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return denied(),
            Err(_) => continue,
        };
        let request = Request {
            program: &candidate,
            args: &["--version"],
            cwd: host.process_cwd,
            env: host.env,
            input: None,
            timeout: PROBE_TIMEOUT,
        };
        return match host.runner.run_captured(&request) {
            Ok(done) if done.status.code() == Some(0) => CliObservation {
                status: "verified",
                invoked: Some(candidate),
                resolved: Some(real),
                version: Some(posix::js_trim(&String::from_utf8_lossy(&done.stdout)).to_owned()),
                reason: None,
            },
            Ok(done) => {
                let reason = version_failure(
                    &Failure::Spawn(std::io::Error::other("exit")),
                    &String::from_utf8_lossy(&done.stderr),
                );
                CliObservation::unverified(&candidate, Some(real), &reason)
            }
            Err(failure) => {
                let reason = version_failure(&failure, "");
                CliObservation::unverified(&candidate, Some(real), &reason)
            }
        };
    }
    CliObservation::missing()
}

/// The running binary as `buildDoctorProvenance` reports its entrypoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entrypoint {
    /// What was invoked.
    pub invoked: Option<String>,
    /// Its real path.
    pub resolved: Option<String>,
    /// sha256 of the file at `resolved`.
    pub sha256: Option<String>,
    /// Why `resolved` and `sha256` are absent (the same text for both).
    pub reason: Option<String>,
}

/// `realpath(invoked)` and the sha256 of that file; `None` is "not supplied by the host".
#[must_use]
pub fn describe_entrypoint(invoked: Option<&Path>) -> Entrypoint {
    let Some(invoked) = invoked else {
        return Entrypoint {
            invoked: None,
            resolved: None,
            sha256: None,
            reason: Some("running entrypoint not supplied by host".to_owned()),
        };
    };
    let text = invoked.to_string_lossy().into_owned();
    let found = std::fs::canonicalize(invoked).and_then(|real| {
        let bytes = std::fs::read(&real)?;
        Ok((real, bytes))
    });
    match found {
        Ok((real, bytes)) => Entrypoint {
            invoked: Some(text),
            resolved: Some(real.to_string_lossy().into_owned()),
            sha256: Some(hex(&Sha256::digest(&bytes))),
            reason: None,
        },
        Err(error) => Entrypoint {
            invoked: Some(text),
            resolved: None,
            sha256: None,
            reason: Some(error.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    #![cfg_attr(
        not(unix),
        allow(
            unused_imports,
            dead_code,
            reason = "Unix-only tests are gated, so their helpers are unused on Windows"
        )
    )]
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::Path;
    use std::process::ExitStatus;
    use std::sync::Mutex;

    use std::io::ErrorKind;

    use super::{describe_entrypoint, run_provenance_probes, version_failure};
    use crate::diagnose::doctor_machine::Host;
    use crate::process::{Failure, Output, ProcessRunner, Request};

    /// Keeps `program args` of every call; every call succeeds.
    struct Calls(Mutex<Vec<String>>);

    #[cfg(unix)]
    impl ProcessRunner for Calls {
        #[cfg(unix)]
        fn run(&self, request: &Request<'_>) -> Result<Output, Failure> {
            if let Ok(mut calls) = self.0.lock() {
                calls.push(format!("{} {}", request.program, request.args.join(" ")));
            }
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: Vec::new(),
            })
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-provenance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[cfg(unix)]
    fn tool(dir: &Path, name: &str, mode: u32) {
        let path = dir.join(name);
        let _ = std::fs::write(&path, "#!/bin/sh\n");
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn a_native_run_repeats_the_git_head_and_the_cli_probes_in_order() {
        let (first, second) = (dir("first"), dir("second"));
        tool(&first, "codex", 0o755);
        tool(&second, "codex", 0o755);
        tool(&second, "claude", 0o755);
        // Not executable: the walk ends there without a spawn, as `accessSync(X_OK)` throws.
        tool(&first, "navori", 0o644);
        tool(&second, "navori", 0o755);
        let path = format!("{}::{}", first.display(), second.display());
        let env = vec![(OsString::from("PATH"), OsString::from(path))];
        let runner = Calls(Mutex::new(Vec::new()));
        let host = Host {
            env: &env,
            process_cwd: &first,
            runner: &runner,
        };
        let found = run_provenance_probes(&host, "/repo");
        let calls = runner.0.lock().map(|c| c.clone()).unwrap_or_default();
        assert_eq!(
            calls,
            [
                "git -C /repo rev-parse HEAD".to_owned(),
                format!("{}/claude --version", second.display()),
                format!("{}/codex --version", first.display()),
            ]
        );
        let _ = std::fs::remove_dir_all(&first);
        // The probes' answers: a stubbed git HEAD, a verified CLI, a permission-denied `navori`.
        assert_eq!(found.checkout_sha.as_deref(), Some(""));
        assert_eq!(found.claude.status, "verified");
        assert_eq!(
            found.claude.invoked,
            Some(format!("{}/claude", second.display()))
        );
        assert_eq!(found.path_cli.status, "unverified");
        assert_eq!(found.path_cli.reason.as_deref(), Some("permission denied"));
        assert_eq!(found.path_cli.resolved, None);
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn a_cli_absent_from_path_is_missing() {
        let empty = dir("empty");
        let env = vec![(OsString::from("PATH"), OsString::from(empty.as_os_str()))];
        let runner = Calls(Mutex::new(Vec::new()));
        let host = Host {
            env: &env,
            process_cwd: &empty,
            runner: &runner,
        };
        let found = run_provenance_probes(&host, "/repo");
        for cli in [&found.path_cli, &found.claude, &found.codex] {
            assert_eq!(cli.status, "missing");
            assert_eq!(cli.reason.as_deref(), Some("binary absent from PATH"));
            assert_eq!(
                (&cli.invoked, &cli.resolved, &cli.version),
                (&None, &None, &None)
            );
        }
        let _ = std::fs::remove_dir_all(&empty);
    }

    // Covers: R73
    #[test]
    fn a_version_probe_failure_has_the_five_ts_reasons() {
        let spawn = |kind| Failure::Spawn(std::io::Error::from(kind));
        assert_eq!(
            version_failure(&Failure::Timeout, "x"),
            "version probe timeout"
        );
        assert_eq!(
            version_failure(&spawn(ErrorKind::Other), "TLS handshake"),
            "version probe certificate failure"
        );
        assert_eq!(
            version_failure(&spawn(ErrorKind::Other), "getaddrinfo ENOTFOUND dns"),
            "version probe network failure"
        );
        assert_eq!(
            version_failure(&spawn(ErrorKind::NotFound), ""),
            "version probe dependency absent"
        );
        assert_eq!(
            version_failure(&spawn(ErrorKind::PermissionDenied), ""),
            "version probe failed: EACCES"
        );
        assert_eq!(
            version_failure(&spawn(ErrorKind::Other), "boom"),
            "version probe failed"
        );
    }

    // Covers: R73
    #[cfg(unix)]
    #[test]
    fn the_entrypoint_is_hashed_from_the_file_it_resolved() {
        let root = dir("entry");
        let real = root.join("real-bin");
        let _ = std::fs::write(&real, "abc");
        let link = root.join("link");
        let _ = std::os::unix::fs::symlink(&real, &link);
        let found = describe_entrypoint(Some(&link));
        assert_eq!(found.invoked, Some(link.to_string_lossy().into_owned()));
        let resolved = std::fs::canonicalize(&real).ok();
        assert_eq!(
            found.resolved,
            resolved.map(|p| p.to_string_lossy().into_owned())
        );
        // sha256("abc")
        assert_eq!(
            found.sha256.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(found.reason, None);
        let gone = describe_entrypoint(Some(&root.join("nope")));
        assert_eq!((&gone.resolved, &gone.sha256), (&None, &None));
        assert!(gone.reason.is_some());
        let unsupplied = describe_entrypoint(None);
        assert_eq!(
            unsupplied.reason.as_deref(),
            Some("running entrypoint not supplied by host")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
