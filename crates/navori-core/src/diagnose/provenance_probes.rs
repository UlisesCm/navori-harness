//! The child processes `buildDoctorProvenance` (`commands/doctor.ts`) runs on every `doctor`, text
//! included: `git rev-parse HEAD` and one `--version` per CLI found on `PATH` (`navori`, `claude`,
//! `codex`), through `inspectPathCli`.
//!
//! Only the text report is native here, and it prints none of their results (the JSON report does),
//! so this module only repeats the calls: a native run spawns the same programs, in the same order
//! and number, as the TS run, which a recorded tool (`codex`, `git`) makes observable. The results
//! are dropped; the JSON provenance (PR2) will read them from here.

use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use crate::diagnose::doctor_machine::Host;
use crate::posix;
use crate::process::Request;

/// Both probes' limit.
const PROBE_TIMEOUT: Duration = Duration::from_millis(5000);

/// `buildDoctorProvenance`'s child processes, results dropped.
pub fn run_provenance_probes(host: &Host<'_>, cwd: &str) {
    let _ = host.runner.run(&Request {
        program: "git",
        args: &["-C", cwd, "rev-parse", "HEAD"],
        cwd: host.process_cwd,
        env: host.env,
        input: None,
        timeout: PROBE_TIMEOUT,
    });
    for name in ["navori", "claude", "codex"] {
        inspect_path_cli(host, name);
    }
}

/// `inspectPathCli(name)`'s spawn: the first `PATH` entry holding an executable regular file
/// `name` is run with `--version` and the walk stops there, whatever the answer.
fn inspect_path_cli(host: &Host<'_>, name: &str) {
    let Some(path) = host
        .env
        .iter()
        .rev()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.to_string_lossy().into_owned())
    else {
        return;
    };
    for dir in path.split(':').filter(|dir| !dir.is_empty()) {
        let candidate = posix::join(&[dir, name]);
        let resolved = host.process_cwd.join(&candidate);
        match std::fs::metadata(&resolved) {
            Ok(meta) if meta.is_file() => {
                // `accessSync(X_OK)` failing with `EACCES` ends the walk without a spawn.
                if meta.permissions().mode() & 0o111 == 0 {
                    return;
                }
            }
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return,
            _ => continue,
        }
        match std::fs::canonicalize(&resolved) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return,
            Err(_) => continue,
        }
        let _ = host.runner.run(&Request {
            program: &candidate,
            args: &["--version"],
            cwd: host.process_cwd,
            env: host.env,
            input: None,
            timeout: PROBE_TIMEOUT,
        });
        return;
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt as _;
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::Path;
    use std::process::ExitStatus;
    use std::sync::Mutex;

    use super::run_provenance_probes;
    use crate::diagnose::doctor_machine::Host;
    use crate::process::{Failure, Output, ProcessRunner, Request};

    /// Keeps `program args` of every call; every call succeeds.
    struct Calls(Mutex<Vec<String>>);

    impl ProcessRunner for Calls {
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

    fn tool(dir: &Path, name: &str, mode: u32) {
        let path = dir.join(name);
        let _ = std::fs::write(&path, "#!/bin/sh\n");
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
    }

    // Covers: R73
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
        run_provenance_probes(&host, "/repo");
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
        let _ = std::fs::remove_dir_all(&second);
    }
}
