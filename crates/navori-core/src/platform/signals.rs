//! Signal names and the SIGINT/SIGTERM relay of the gate chain runner.
//!
//! Unix: the relay catches SIGINT and SIGTERM while a chain runs, forwards them to the running
//! step's process group and ends the chain. Windows (divergence D9): no relay, because Ctrl-C
//! reaches every process on the console by itself; there is no SIGTERM and no group to signal.

use std::sync::{Mutex, MutexGuard, Once, PoisonError};

/// SIGINT, on every host (Ctrl-C).
pub const SIGINT: i32 = 2;
/// SIGTERM; only Unix delivers it.
pub const SIGTERM: i32 = 15;

/// Node's `signo_string` for the platform's signal numbers: the name, or `None` without one.
#[must_use]
pub fn name(number: i32) -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    const TABLE: &[(i32, &str)] = &[
        (1, "SIGHUP"),
        (2, "SIGINT"),
        (3, "SIGQUIT"),
        (4, "SIGILL"),
        (5, "SIGTRAP"),
        (6, "SIGABRT"),
        (7, "SIGBUS"),
        (8, "SIGFPE"),
        (9, "SIGKILL"),
        (10, "SIGUSR1"),
        (11, "SIGSEGV"),
        (12, "SIGUSR2"),
        (13, "SIGPIPE"),
        (14, "SIGALRM"),
        (15, "SIGTERM"),
        (16, "SIGSTKFLT"),
        (17, "SIGCHLD"),
        (18, "SIGCONT"),
        (19, "SIGSTOP"),
        (20, "SIGTSTP"),
        (21, "SIGTTIN"),
        (22, "SIGTTOU"),
        (23, "SIGURG"),
        (24, "SIGXCPU"),
        (25, "SIGXFSZ"),
        (26, "SIGVTALRM"),
        (27, "SIGPROF"),
        (28, "SIGWINCH"),
        (29, "SIGIO"),
        (30, "SIGPWR"),
        (31, "SIGSYS"),
    ];
    #[cfg(target_os = "macos")]
    const TABLE: &[(i32, &str)] = &[
        (1, "SIGHUP"),
        (2, "SIGINT"),
        (3, "SIGQUIT"),
        (4, "SIGILL"),
        (5, "SIGTRAP"),
        (6, "SIGABRT"),
        (8, "SIGFPE"),
        (9, "SIGKILL"),
        (10, "SIGBUS"),
        (11, "SIGSEGV"),
        (12, "SIGSYS"),
        (13, "SIGPIPE"),
        (14, "SIGALRM"),
        (15, "SIGTERM"),
        (16, "SIGURG"),
        (17, "SIGSTOP"),
        (18, "SIGTSTP"),
        (19, "SIGCONT"),
        (20, "SIGCHLD"),
        (21, "SIGTTIN"),
        (22, "SIGTTOU"),
        (23, "SIGIO"),
        (24, "SIGXCPU"),
        (25, "SIGXFSZ"),
        (26, "SIGVTALRM"),
        (27, "SIGPROF"),
        (28, "SIGWINCH"),
        (29, "SIGINFO"),
        (30, "SIGUSR1"),
        (31, "SIGUSR2"),
    ];
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    const TABLE: &[(i32, &str)] = &[];
    TABLE
        .iter()
        .find(|(value, _)| *value == number)
        .map(|(_, signal)| *signal)
}

/// What the signal thread and the chain loop share: the running step's group leader, the last
/// signal navori received, and how many chains are running. One lock makes forwarding exact:
/// whichever side sees both the pid and the signal forwards it.
struct State {
    pid: Option<u32>,
    received: Option<i32>,
    chains: usize,
}

/// One per process. The TS adds and removes its handlers per chain; here the handler stays
/// registered and `chains == 0` stands for "no handler", the default disposition.
static STATE: Mutex<State> = Mutex::new(State {
    pid: None,
    received: None,
    chains: 0,
});
static SIGNAL_THREAD: Once = Once::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `number` to the process group led by `pid` (`process.kill(-pid, signal)`), best effort.
/// std has no safe `kill(2)`, so the shell builtin does it.
#[cfg(unix)]
fn kill_group(pid: u32, number: i32) {
    use std::process::{Command, Stdio};
    let _ = Command::new("/bin/sh")
        .args(["-c", "kill -s \"$0\" -- \"-$1\" 2>/dev/null"])
        .arg(number.to_string())
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Catches SIGINT and SIGTERM while alive, that is, while a chain runs (Unix); a no-op that never
/// receives anything on Windows.
pub struct Relay;

impl Relay {
    /// Starts relaying for one chain; the signal thread is spawned once per process.
    #[must_use]
    pub fn install() -> Self {
        #[cfg(unix)]
        SIGNAL_THREAD.call_once(|| {
            use signal_hook::consts::{SIGINT, SIGTERM};
            let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGINT, SIGTERM]) else {
                return;
            };
            std::thread::spawn(move || {
                for number in signals.forever() {
                    let mut relay = state();
                    if relay.chains == 0 {
                        // No chain: the TS has removed its handlers, so the default kills navori.
                        drop(relay);
                        let _ = signal_hook::low_level::emulate_default_handler(number);
                        continue;
                    }
                    // `received = signal`: the last one wins.
                    relay.received = Some(number);
                    if let Some(pid) = relay.pid {
                        kill_group(pid, number);
                    }
                }
            });
        });
        #[cfg(windows)]
        let _ = &SIGNAL_THREAD;
        let mut relay = state();
        if relay.chains == 0 {
            relay.pid = None;
            relay.received = None;
        }
        relay.chains += 1;
        Self
    }

    /// The last signal received while this chain ran.
    #[must_use]
    pub fn received(&self) -> Option<i32> {
        state().received
    }

    /// Registers the running step; forwards a signal that arrived before it was known.
    pub fn running(&self, pid: Option<u32>) {
        let mut relay = state();
        relay.pid = pid;
        #[cfg(unix)]
        if let (Some(pid), Some(number)) = (pid, relay.received) {
            kill_group(pid, number);
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let mut relay = state();
        relay.chains = relay.chains.saturating_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_interrupt_and_terminate_signals_on_unix_only() {
        if cfg!(windows) {
            assert_eq!(name(2), None);
        } else {
            assert_eq!(name(2), Some("SIGINT"));
            assert_eq!(name(15), Some("SIGTERM"));
            assert_eq!(name(0), None);
        }
    }

    #[test]
    fn a_relay_without_a_signal_receives_nothing() {
        let relay = Relay::install();
        assert_eq!(relay.received(), None);
        relay.running(None);
    }
}
