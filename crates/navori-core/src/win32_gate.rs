//! The Windows opt-in and the Claude Code version floor (Q6). `render --apply`, `init` and
//! `sync --apply` refuse with exit 69 before any write in two cases, on any host:
//!
//! - `win32` is in `project.platforms` and Claude Code is older than [`MIN_CLAUDE_VERSION`] (or
//!   missing, or unreadable: fail closed);
//! - the host is Windows and `win32` is not in `project.platforms`.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::platform::{host, proc};
use crate::process::{Env, ProcessRunner, Request};
use crate::semver;

/// The first Claude Code release whose hooks run through Git Bash on Windows.
pub const MIN_CLAUDE_VERSION: &str = "2.1.295";

/// How long `claude --version` may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// What the probe of `claude` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claude {
    /// Not on `PATH`, or it did not run or answer a version.
    Unknown,
    /// `major.minor.patch`.
    Version(String),
}

/// Why the apply stops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The host is Windows and `project.platforms` does not list `win32`.
    NoOptIn,
    /// `win32` is on and `claude` is missing, unreadable or older than the floor.
    ClaudeBelowFloor(Claude),
}

impl Refusal {
    /// The line printed on stderr.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::NoOptIn => "navori: this is a Windows host and project.platforms does not list \"win32\"; add it to navori.config.json to render the Windows harness. Nothing was written.".to_owned(),
            Self::ClaudeBelowFloor(Claude::Unknown) => format!(
                "navori: project.platforms lists \"win32\" but Claude Code was not found or its version could not be read; Claude Code {MIN_CLAUDE_VERSION} or newer is required. Nothing was written."
            ),
            Self::ClaudeBelowFloor(Claude::Version(found)) => format!(
                "navori: project.platforms lists \"win32\" but Claude Code {found} is older than {MIN_CLAUDE_VERSION}. Nothing was written."
            ),
        }
    }
}

/// The decision, as a pure function. `claude` is only read when `win32` is on.
#[must_use]
pub fn decide(win32: bool, windows_host: bool, claude: &dyn Fn() -> Claude) -> Option<Refusal> {
    if windows_host && !win32 {
        return Some(Refusal::NoOptIn);
    }
    if !win32 {
        return None;
    }
    match claude() {
        Claude::Version(found)
            if semver::compare(Some(&found), Some(MIN_CLAUDE_VERSION)) != Some(Ordering::Less) =>
        {
            None
        }
        other => Some(Refusal::ClaudeBelowFloor(other)),
    }
}

/// Finds `claude` on `env`'s `PATH` (PATHEXT on Windows, so `claude.cmd` counts) and reads
/// `--version`.
#[must_use]
pub fn probe_claude(runner: &dyn ProcessRunner, env: &Env, cwd: &Path) -> Claude {
    let Some(program) = proc::resolve_program(env, cwd, "claude") else {
        return Claude::Unknown;
    };
    let program = program.to_string_lossy().into_owned();
    let request = Request {
        program: &program,
        args: &["--version"],
        cwd,
        env,
        input: None,
        timeout: PROBE_TIMEOUT,
    };
    let Ok(done) = runner.run(&request) else {
        return Claude::Unknown;
    };
    let text = String::from_utf8_lossy(&done.stdout);
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|word| semver::parse(word).is_some())
        .map_or(Claude::Unknown, |word| Claude::Version(word.to_owned()))
}

/// The refusal for an apply of `win32` / `platforms` on this host, probing `claude` only when the
/// config opted in to `win32`.
#[must_use]
pub fn check(
    win32: bool,
    runner: &dyn ProcessRunner,
    env: &[(OsString, OsString)],
    cwd: &Path,
) -> Option<Refusal> {
    decide(win32, host::is_windows(), &|| {
        probe_claude(runner, env, cwd)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &'static str) -> impl Fn() -> Claude {
        move || Claude::Version(text.to_owned())
    }

    #[test]
    fn floor_below_floor_refuses_and_at_floor_passes() {
        assert_eq!(
            decide(true, false, &version("2.1.294")),
            Some(Refusal::ClaudeBelowFloor(Claude::Version("2.1.294".into())))
        );
        assert_eq!(decide(true, false, &version("2.1.295")), None);
        assert_eq!(decide(true, true, &version("3.0.0")), None);
    }

    #[test]
    fn floor_missing_claude_refuses_while_win32_is_on() {
        assert_eq!(
            decide(true, false, &|| Claude::Unknown),
            Some(Refusal::ClaudeBelowFloor(Claude::Unknown))
        );
    }

    #[test]
    fn floor_without_win32_never_probes_on_unix() {
        assert_eq!(decide(false, false, &|| unreachable!("no probe")), None);
    }

    #[test]
    fn floor_a_windows_host_without_the_opt_in_refuses() {
        assert_eq!(
            decide(false, true, &|| unreachable!("no probe")),
            Some(Refusal::NoOptIn)
        );
    }

    #[test]
    fn floor_probe_reads_the_version_from_cmd_style_output() {
        let line = "2.1.300 (Claude Code)";
        let found = line
            .split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .find(|word| semver::parse(word).is_some());
        assert_eq!(found, Some("2.1.300"));
    }
}
