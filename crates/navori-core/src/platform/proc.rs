//! Child processes: exit status, liveness, program lookup, signals and the system shell.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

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

/// An `ExitStatus` that reports `code`, for the recordings and fakes that stand in for a child.
///
/// Unix: the wait status `code << 8`. Windows: the exit code as it is.
#[must_use]
pub fn status_from_code(code: i32) -> ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        ExitStatus::from_raw(code << 8)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt as _;
        ExitStatus::from_raw(code.cast_unsigned())
    }
}

/// Whether process `pid` is running. A probe that cannot run counts as alive (never steal a lock).
///
/// Unix: `ps -p <pid>` succeeds, trying `/bin/ps` before `PATH` so a `PATH` without `ps` does not
/// make every dead holder immortal. Windows: `OpenProcess` and `GetExitCodeProcess` (not
/// `tasklist`, whose failure would read as "alive"): a pid that does not exist is dead, one that
/// cannot be opened for any other reason is alive.
#[must_use]
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let ask = |program: &str| {
            Command::new(program)
                .args(["-p", &pid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
        };
        match ask("/bin/ps") {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ask("ps"),
            other => other,
        }
        .map_or(true, |status| status.success())
    }
    #[cfg(windows)]
    {
        windows_pid_alive(pid)
    }
}

#[cfg(windows)]
#[allow(
    unsafe_code,
    reason = "std cannot ask whether a pid is running; these are plain handle queries"
)]
fn windows_pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    /// The exit code of a process that has not exited (`STILL_ACTIVE`).
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: `OpenProcess` takes plain integers; a null return means failure.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: reads the calling thread's last-error value.
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }
    let mut code = 0_u32;
    // SAFETY: `handle` is a live process handle and `code` a valid out pointer.
    let queried = unsafe { GetExitCodeProcess(handle, &raw mut code) };
    // SAFETY: `handle` came from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    queried == 0 || code == STILL_ACTIVE
}

/// Kills (`SIGKILL`) every process in `pids`, best effort.
///
/// Unix: one `kill -KILL` run, since std cannot signal a process by pid. Windows: does nothing
/// (divergence D10); a caller that times a child out still kills the child it holds with
/// `Child::kill`.
pub fn kill_pids(pids: &[u32]) {
    #[cfg(unix)]
    {
        if pids.is_empty() {
            return;
        }
        let _ = Command::new("kill")
            .arg("-KILL")
            .args(pids.iter().map(u32::to_string))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = pids;
    }
}

/// Makes `command`'s child lead its own process group, so a signal sent to the group reaches its
/// grandchildren too (`detached: true` in Node).
///
/// Unix: `process_group(0)`. Windows: nothing (divergence D9); Ctrl-C reaches the whole console.
pub fn own_group(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0)
    }
    #[cfg(windows)]
    {
        command
    }
}

/// Makes `command`'s child outlive navori, in a group of its own.
///
/// Unix: `process_group(0)`. Windows: `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`.
pub fn detached(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        own_group(command)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        /// `CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS`.
        const FLAGS: u32 = 0x0000_0200 | 0x0000_0008;
        command.creation_flags(FLAGS)
    }
}

/// What an empty `PATH` entry means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyEntry {
    /// It is ignored (`which`).
    Skip,
    /// It is the working directory, `base` (`command -v`).
    Cwd,
}

/// Every file name that running `name` could resolve to, in `PATH` order, without touching the
/// filesystem: `PATH` split with the host's separator, relative entries read from `base`, and on
/// Windows each `PATHEXT` extension tried after the bare name (the bare name only when it already
/// ends in one).
pub fn candidates<'a>(
    env: &'a [(OsString, OsString)],
    base: &'a Path,
    name: &'a str,
    empty: EmptyEntry,
) -> impl Iterator<Item = PathBuf> + 'a {
    let mut extensions = path_extensions(env);
    // Windows runs a bare name only when it already ends in a `PATHEXT` extension: the
    // extensionless `npm` shell script beside `npm.cmd` is no program and must not win.
    if cfg!(windows) {
        let lower = name.to_ascii_lowercase();
        let named = extensions
            .iter()
            .any(|ext| !ext.is_empty() && lower.ends_with(&ext.to_ascii_lowercase()));
        if !named {
            extensions.retain(|ext| !ext.is_empty());
        }
    }
    super::env::get(env, "PATH")
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter_map(move |dir| {
            if dir.as_os_str().is_empty() {
                (empty == EmptyEntry::Cwd).then(|| base.to_path_buf())
            } else {
                Some(base.join(dir))
            }
        })
        .flat_map(move |dir| {
            extensions
                .iter()
                .map(|ext| dir.join(format!("{name}{ext}")))
                .collect::<Vec<_>>()
        })
}

/// The first runnable file `name` resolves to on `env`'s `PATH`.
///
/// Unix: `PATH` split on `:`, a regular file with an execute bit. Windows: `PATH` split on `;`,
/// trying `name` and `name` plus each `PATHEXT` extension (default `.COM;.EXE;.BAT;.CMD`); a
/// `.cmd`/`.bat` result must be run by its full path. Relative entries are read from `base`, and
/// `empty` says what an empty entry stands for.
#[must_use]
pub fn find_on_path(
    env: &[(OsString, OsString)],
    base: &Path,
    name: &str,
    empty: EmptyEntry,
) -> Option<PathBuf> {
    candidates(env, base, name, empty).find(|candidate| is_runnable(candidate))
}

/// The file that running `name` would execute, searching `env`'s `PATH`; an empty entry is `base`
/// itself, as `command -v` treats it as the working directory. See [`find_on_path`].
#[must_use]
pub fn resolve_program(env: &[(OsString, OsString)], base: &Path, name: &str) -> Option<PathBuf> {
    find_on_path(env, base, name, EmptyEntry::Cwd)
}

/// The suffixes to try after a bare program name on `env`'s `PATH`: just `""` on Unix, and on
/// Windows `""` followed by each `PATHEXT` entry (default `.COM;.EXE;.BAT;.CMD`).
#[must_use]
pub fn path_extensions(env: &[(OsString, OsString)]) -> Vec<String> {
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

/// A command that runs `line` through the system shell, like `spawnSync(line, { shell: true })`.
#[must_use]
pub fn run_shell_line(line: &str) -> Command {
    let (program, flags) = system_shell();
    let mut command = Command::new(program);
    command.args(flags).arg(line);
    command
}

/// The `bash` to run hook scripts with.
///
/// Unix: the bare name `bash`, resolved by the OS on the child's `PATH`. Windows: the first `bash`
/// found on `env`'s `PATH`, never one under `%SystemRoot%\System32`, which is the WSL launcher and
/// would run the script in a Linux guest. `None` when no Git for Windows bash is on `PATH`: the
/// caller fails closed and names Git for Windows.
#[must_use]
pub fn git_bash(env: &[(OsString, OsString)], base: &Path) -> Option<PathBuf> {
    if cfg!(not(windows)) {
        return Some(PathBuf::from("bash"));
    }
    let system = super::env::get(env, "SystemRoot")
        .or_else(|| super::env::get(env, "windir"))
        .map(|root| super::paths::windows_key(&Path::new(root).join("System32").to_string_lossy()))
        .map(|dir| dir.to_ascii_lowercase());
    candidates(env, base, "bash", EmptyEntry::Skip).find(|candidate| {
        let parent = candidate
            .parent()
            .map(|dir| super::paths::windows_key(&dir.to_string_lossy()).to_ascii_lowercase());
        is_runnable(candidate) && parent.as_deref() != system.as_deref()
    })
}

/// The read end of a child's stdout or stderr pipe that can be polled without blocking.
#[cfg(unix)]
pub struct ProbeReader(std::os::unix::net::UnixStream);

/// The read end of a child's output pipe; no Windows value exists (divergence D6).
#[cfg(windows)]
pub enum ProbeReader {}

#[cfg(unix)]
impl std::io::Read for ProbeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(windows)]
impl std::io::Read for ProbeReader {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        match *self {}
    }
}

/// A non-blocking reader plus the `Stdio` that feeds it, for a probe that polls a child's output
/// against a deadline.
///
/// Unix: a socket pair, so a read never blocks. Windows: `Unsupported` (divergence D6): std has no
/// pollable pipe, and the caller falls back to its shell path.
///
/// # Errors
/// The socket pair cannot be created, or the host is Windows.
pub fn probe_pipe() -> std::io::Result<(ProbeReader, std::process::Stdio)> {
    #[cfg(unix)]
    {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;
        let (parent, child) = UnixStream::pair()?;
        parent.set_nonblocking(true)?;
        Ok((
            ProbeReader(parent),
            std::process::Stdio::from(OwnedFd::from(child)),
        ))
    }
    #[cfg(windows)]
    {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;
    use std::process::Stdio;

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
    fn pid_alive_reads_the_own_pid_alive() {
        assert!(pid_alive(std::process::id()));
    }

    #[test]
    fn pid_alive_reads_an_exited_pid_dead() {
        let (program, flags) = system_shell();
        let mut child = Command::new(program)
            .args(flags)
            .arg("exit 0")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!pid_alive(pid));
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
        assert_eq!(
            shell_exit_code(run_shell_line("exit 4").status().unwrap()),
            4
        );
        assert_eq!(shell_exit_code(status_from_code(5)), 5);
    }

    #[test]
    fn unknown_program_is_not_resolved() {
        let dir = scratch("none");
        assert_eq!(resolve_program(&path_env(&dir), &dir, "nope-xyz"), None);
        assert_eq!(resolve_program(&[], &dir, "nope-xyz"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_entries_follow_the_requested_meaning() {
        let dir = scratch("empty");
        let env = vec![(OsString::from("PATH"), OsString::from(""))];
        assert_eq!(candidates(&env, &dir, "x", EmptyEntry::Skip).count(), 0);
        assert!(
            candidates(&env, &dir, "x", EmptyEntry::Cwd)
                .next()
                .is_some()
        );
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
        assert_eq!(git_bash(&[], &dir), Some(PathBuf::from("bash")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The path in lower case, for comparing names a case-insensitive file system treats alike.
    #[cfg(windows)]
    fn lower(path: PathBuf) -> String {
        path.to_string_lossy().to_lowercase()
    }

    #[cfg(windows)]
    #[test]
    fn windows_resolves_through_pathext() {
        use std::os::windows::process::ExitStatusExt as _;
        let dir = scratch("windows");
        std::fs::write(dir.join("tool.cmd"), b"@echo off\r\n").unwrap();
        let mut env = vec![(OsString::from("Path"), dir.as_os_str().to_owned())];
        // PATHEXT spells the extension in upper case; the file system does not care.
        assert_eq!(
            resolve_program(&env, &dir, "tool").map(lower),
            Some(lower(dir.join("tool.cmd")))
        );
        env.push((OsString::from("PATHEXT"), OsString::from(".EXE")));
        assert_eq!(resolve_program(&env, &dir, "tool"), None);
        let ctrl_c = ExitStatus::from_raw(0xC000_013A);
        assert_eq!(exit_signal(ctrl_c), None);
        assert_eq!(shell_exit_code(ctrl_c), 130);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_bash_refuses_the_wsl_launcher() {
        let dir = scratch("bash");
        let system = dir.join("Windows").join("System32");
        let git = dir.join("Git").join("bin");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(system.join("bash.exe"), b"").unwrap();
        let mut env = vec![
            (
                OsString::from("SystemRoot"),
                dir.join("Windows").into_os_string(),
            ),
            (
                OsString::from("PATH"),
                std::env::join_paths([&system, &git]).unwrap(),
            ),
        ];
        assert_eq!(git_bash(&env, &dir), None);
        std::fs::write(git.join("bash.exe"), b"").unwrap();
        assert_eq!(
            git_bash(&env, &dir).map(lower),
            Some(lower(git.join("bash.exe")))
        );
        env.clear();
        assert_eq!(git_bash(&env, &dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
