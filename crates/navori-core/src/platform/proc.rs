//! Child processes: exit status, liveness, program lookup and the system shell.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

/// The signal that ended a child, if it was ended by one.
///
/// Unix: `ExitStatusExt::signal`. Windows: always `None`; see [`shell_exit_code`] for the Ctrl-C
/// status.
#[must_use]
pub fn exit_signal(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        status.signal()
    }
    #[cfg(windows)]
    {
        let _ = status;
        None
    }
}

/// The exit code a shell would report for `status`.
///
/// Unix: the code, or `128 + signal` for a signal. Windows: the code, with `STATUS_CONTROL_C_EXIT`
/// (`0xC000013A`) reported as 130, like a SIGINT; `1` if there is no code.
#[must_use]
pub fn shell_exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return if cfg!(windows) && code.cast_unsigned() == 0xC000_013A {
            130
        } else {
            code
        };
    }
    exit_signal(status).map_or(1, |signal| 128 + signal)
}

/// Whether process `pid` is running. A probe that cannot run counts as alive (never steal a lock).
///
/// Unix: `ps -p <pid>` succeeds, trying `/bin/ps` before `PATH` so a `PATH` without `ps` does not
/// make every dead holder immortal. Windows: `tasklist /FI "PID eq <pid>" /NH` lists the pid.
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    let mut command;
    if cfg!(windows) {
        command = Command::new("tasklist");
        command.args(["/FI", &format!("PID eq {pid}"), "/NH"]);
    } else {
        command = Command::new("/bin/ps");
        command.args(["-p", &pid.to_string()]);
    }
    let mut output = command.stdin(Stdio::null()).stderr(Stdio::null()).output();
    if !cfg!(windows) && matches!(&output, Err(err) if err.kind() == std::io::ErrorKind::NotFound) {
        output = Command::new("ps")
            .args(["-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
    }
    let Ok(output) = output else {
        return true;
    };
    if cfg!(windows) {
        let listing = String::from_utf8_lossy(&output.stdout);
        let needle = pid.to_string();
        !output.status.success() || listing.split_whitespace().any(|word| word == needle)
    } else {
        output.status.success()
    }
}

/// The file that running `name` would execute, searching `env`'s `PATH`.
///
/// Unix: `PATH` split on `:`, a regular file with an execute bit; relative entries are read from
/// `base`, and an empty entry is `base` itself, as `command -v` treats it as the working
/// directory. Windows: `PATH` split on `;`, trying `name` and `name` plus each
/// `PATHEXT` extension (default `.COM;.EXE;.BAT;.CMD`); a `.cmd`/`.bat` result must be run by its
/// full path.
#[must_use]
pub fn resolve_program(env: &[(OsString, OsString)], base: &Path, name: &str) -> Option<PathBuf> {
    let path = super::env::get(env, "PATH")?;
    let extensions = extensions(env);
    std::env::split_paths(path).find_map(|dir| {
        let dir = if dir.as_os_str().is_empty() {
            base.to_path_buf()
        } else {
            base.join(dir)
        };
        extensions
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|candidate| is_runnable(candidate))
    })
}

fn extensions(env: &[(OsString, OsString)]) -> Vec<String> {
    let mut list = vec![String::new()];
    if cfg!(windows) {
        let raw = super::env::get(env, "PATHEXT").map_or_else(
            || ".COM;.EXE;.BAT;.CMD".to_owned(),
            |value| value.to_string_lossy().into_owned(),
        );
        list.extend(
            raw.split(';')
                .filter(|ext| !ext.is_empty())
                .map(str::to_owned),
        );
    }
    list
}

fn is_runnable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && super::fsmeta::is_executable(&meta).unwrap_or(true))
}

/// The program and leading arguments that run one command string through the system shell.
///
/// Unix: `/bin/sh -c`. Windows: `cmd.exe /d /s /c` (no AutoRun, quotes preserved), as Node's
/// `shell: true` does.
#[must_use]
pub fn system_shell() -> (&'static str, &'static [&'static str]) {
    if cfg!(windows) {
        ("cmd.exe", &["/d", "/s", "/c"])
    } else {
        ("/bin/sh", &["-c"])
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;

    fn path_env(dir: &Path) -> Vec<(OsString, OsString)> {
        vec![(OsString::from("PATH"), dir.as_os_str().to_owned())]
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-proc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn own_pid_is_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[test]
    fn shell_runs_a_command_and_reports_its_code() {
        let (program, flags) = system_shell();
        let status = Command::new(program)
            .args(flags)
            .arg("exit 3")
            .status()
            .unwrap();
        assert_eq!(shell_exit_code(status), 3);
    }

    #[test]
    fn unknown_program_is_not_resolved() {
        let dir = scratch("none");
        assert_eq!(resolve_program(&path_env(&dir), &dir, "nope-xyz"), None);
        assert_eq!(resolve_program(&[], &dir, "nope-xyz"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_resolves_executables_only() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::process::ExitStatusExt as _;
        let dir = scratch("unix");
        let tool = dir.join("tool");
        std::fs::write(&tool, b"#!/bin/sh\n").unwrap();
        assert_eq!(resolve_program(&path_env(&dir), &dir, "tool"), None);
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            resolve_program(&path_env(&dir), &dir, "tool"),
            Some(tool.clone())
        );
        let empty_first = vec![(OsString::from("PATH"), OsString::from(":/nonexistent"))];
        assert_eq!(resolve_program(&empty_first, &dir, "tool"), Some(tool));
        let killed = ExitStatus::from_raw(9);
        assert_eq!(exit_signal(killed), Some(9));
        assert_eq!(shell_exit_code(killed), 137);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_resolves_through_pathext() {
        use std::os::windows::process::ExitStatusExt as _;
        let dir = scratch("windows");
        std::fs::write(dir.join("tool.cmd"), b"@echo off\r\n").unwrap();
        let mut env = vec![(OsString::from("Path"), dir.as_os_str().to_owned())];
        assert_eq!(
            resolve_program(&env, &dir, "tool"),
            Some(dir.join("tool.cmd"))
        );
        env.push((OsString::from("PATHEXT"), OsString::from(".EXE")));
        assert_eq!(resolve_program(&env, &dir, "tool"), None);
        let ctrl_c = ExitStatus::from_raw(0xC000_013A);
        assert_eq!(exit_signal(ctrl_c), None);
        assert_eq!(shell_exit_code(ctrl_c), 130);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
