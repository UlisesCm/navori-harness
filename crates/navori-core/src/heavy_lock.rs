//! Machine-wide lock for heavy local jobs (#1944): `gate full`, `check:post-cutover`,
//! `oracle:rust` and the hook oracle of every worktree of one repo run one at a time.
//!
//! The lock is `<realpath(git common dir)>/navori-heavy.lock`, one JSON line
//! `{"v":1,"pid":N,"job":"…","worktree":"…","since":"<ISO>"}`, with no directory of its own:
//! a released lock leaves nothing behind in the repo. It is published atomically
//! (write a temp file, then `link` it: `EEXIST` means held), so a reader never sees a partial
//! body. A holder is stale when its pid is gone (`ps -p`; a failure to ask counts as alive) or its
//! body does not parse; staleness is by liveness, not age, so a multi-minute hold is never stolen.
//! PID reuse after a crash makes a waiter wait on an unrelated process until it exits: accepted.
//!
//! Nesting: the holder exports `NAVORI_HEAVY_LOCK_HOLDER=<its pid>` to its children; a child whose
//! variable matches the file's pid passes through ([`Acquired::Nested`]). A stale or leaked
//! variable that does not match is ignored. `NAVORI_HEAVY_LOCK=off` and `GITHUB_ACTIONS=true`
//! bypass the lock. Outside a git checkout, or with an unwritable common dir, the job runs
//! unlocked: a missing lock never blocks it. The TS twin is
//! `packages/cli/src/lib/primitives/heavy-lock.ts`; both speak this format.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::process::Env;

/// `NAVORI_HEAVY_LOCK=off` skips the lock.
pub const BYPASS_VAR: &str = "NAVORI_HEAVY_LOCK";
/// Pid of the lock holder, exported to its children so they pass through.
pub const HOLDER_VAR: &str = "NAVORI_HEAVY_LOCK_HOLDER";
const LOCK_FILE: &str = "navori-heavy.lock";
const POLL: Duration = Duration::from_secs(1);
/// How often a waiter repeats that it is still waiting, with the time it has waited (#2019).
pub const REPORT_EVERY: Duration = Duration::from_secs(5 * 60);

/// Who holds the lock, as the file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// Pid of the holding process.
    pub pid: u32,
    /// What it runs (`gate full`, `oracle:rust`, …).
    pub job: String,
    /// Checkout it runs in.
    pub worktree: String,
    /// ISO-8601 instant it took the lock.
    pub since: String,
}

/// The outcome of [`acquire`].
#[derive(Debug)]
pub enum Acquired {
    /// The lock is ours until the guard drops.
    Held(Guard),
    /// An ancestor already holds it: run without waiting or releasing.
    Nested,
    /// Bypassed, outside git or the lock cannot be written: run without it.
    Unlocked,
}

/// Releases the lock on drop, but only while the file is still ours.
#[derive(Debug)]
pub struct Guard {
    path: PathBuf,
    pid: u32,
}

impl Guard {
    /// The pid to export as [`HOLDER_VAR`] to the children.
    #[must_use]
    pub const fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let ours = fs::read_to_string(&self.path)
            .ok()
            .and_then(|body| parse(&body))
            .is_some_and(|holder| holder.pid == self.pid);
        if ours {
            let _ = crate::fs_write::remove_file(&self.path);
        }
    }
}

/// `env` value of `key`, when set.
fn var<'a>(env: &'a Env, key: &str) -> Option<&'a OsString> {
    env.iter()
        .rev()
        .find(|(name, _)| name.as_bytes() == key.as_bytes())
        .map(|(_, value)| value)
}

/// The message a waiter prints for `holder`.
#[must_use]
pub fn waiting_message(holder: &Holder) -> String {
    let clock = holder.since.get(11..19).unwrap_or(&holder.since);
    format!(
        "navori heavy-lock: waiting for \"{}\" (pid {}, worktree {}, since {clock}) — {BYPASS_VAR}=off to skip",
        holder.job, holder.pid, holder.worktree
    )
}

/// The line a waiter repeats every [`REPORT_EVERY`] while `holder` keeps the lock.
#[must_use]
pub fn still_waiting_message(holder: &Holder, waited: Duration) -> String {
    format!(
        "navori heavy-lock: still waiting for \"{}\" (pid {}) after {} min",
        holder.job,
        holder.pid,
        waited.as_secs() / 60
    )
}

/// The production wait hook: one second between polls.
pub fn sleep_wait(_holder: &Holder) {
    std::thread::sleep(POLL);
}

/// Takes the lock for `job` run from `cwd`, waiting while another live process holds it.
/// `wait` is called with the holder before every poll (production: [`sleep_wait`]; tests free
/// the lock from it, so nothing sleeps). The holder is announced on stderr once, and again only
/// when it changes; while the same holder keeps it, the wait is reported every [`REPORT_EVERY`].
pub fn acquire(cwd: &Path, job: &str, env: &Env, wait: &mut dyn FnMut(&Holder)) -> Acquired {
    let started = std::time::Instant::now();
    acquire_timed(
        cwd,
        job,
        env,
        wait,
        &mut || started.elapsed(),
        &mut |line| {
            eprintln!("{line}");
        },
    )
}

/// [`acquire`] with the clock of the still-waiting report and the sink of its lines: `waited`
/// returns the time since the call began (tests advance it from `wait`, so nothing sleeps) and
/// `log` receives each line [`acquire`] prints on stderr.
pub fn acquire_timed(
    cwd: &Path,
    job: &str,
    env: &Env,
    wait: &mut dyn FnMut(&Holder),
    waited: &mut dyn FnMut() -> Duration,
    log: &mut dyn FnMut(&str),
) -> Acquired {
    let off = var(env, BYPASS_VAR).is_some_and(|value| value == "off");
    let ci = var(env, "GITHUB_ACTIONS").is_some_and(|value| value == "true");
    if off || ci {
        return Acquired::Unlocked;
    }
    let Some((worktree, common)) = locate(cwd) else {
        return Acquired::Unlocked;
    };
    let me = std::process::id();
    let lock = common.join(LOCK_FILE);
    let tmp = common.join(format!("{LOCK_FILE}.{me}.tmp"));
    let body = format!(
        "{{\"v\":1,\"pid\":{me},\"job\":{},\"worktree\":{},\"since\":\"{}\"}}\n",
        serde_json::Value::from(job),
        serde_json::Value::from(worktree.as_str()),
        iso_millis(jiff::Timestamp::now().as_millisecond()),
    );
    if let Err(err) = stage(&tmp, &body) {
        log(&format!("navori heavy-lock: running unlocked ({err})"));
        return Acquired::Unlocked;
    }
    let outcome = acquire_staged(&lock, &tmp, me, var(env, HOLDER_VAR), wait, waited, log);
    let _ = crate::fs_write::remove_file(&tmp);
    outcome
}

fn acquire_staged(
    lock: &Path,
    tmp: &Path,
    me: u32,
    inherited: Option<&OsString>,
    wait: &mut dyn FnMut(&Holder),
    waited: &mut dyn FnMut() -> Duration,
    log: &mut dyn FnMut(&str),
) -> Acquired {
    let mut announced: Option<Holder> = None;
    let mut steals = 0_u32;
    let mut next_report = waited() + REPORT_EVERY;
    loop {
        match crate::fs_write::hard_link(tmp, lock) {
            Ok(()) => {
                return Acquired::Held(Guard {
                    path: lock.to_path_buf(),
                    pid: me,
                });
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                log(&format!("navori heavy-lock: running unlocked ({err})"));
                return Acquired::Unlocked;
            }
        }
        let Ok(seen) = fs::read_to_string(lock) else {
            // Released between the link and the read: take it again.
            continue;
        };
        let holder = parse(&seen);
        if let Some(holder) = &holder {
            if inherited.is_some_and(|value| *value == *holder.pid.to_string()) {
                return Acquired::Nested;
            }
            if alive(holder.pid) {
                if announced.as_ref() != Some(holder) {
                    log(&waiting_message(holder));
                    announced = Some(holder.clone());
                    next_report = waited() + REPORT_EVERY;
                } else {
                    let now = waited();
                    if now >= next_report {
                        log(&still_waiting_message(holder, now));
                        next_report = now + REPORT_EVERY;
                    }
                }
                wait(holder);
                continue;
            }
        }
        steals += 1;
        steal(lock, &seen, me, steals);
    }
}

/// Removes the stale `seen` body: rename it aside, re-read it, and put it back when it turns out
/// to be a fresh holder that won the race.
fn steal(lock: &Path, seen: &str, me: u32, n: u32) {
    let aside = lock.with_file_name(format!("{LOCK_FILE}.{me}.{n}.stale"));
    if crate::fs_write::rename(lock, &aside).is_err() {
        return;
    }
    let renamed = fs::read_to_string(&aside).unwrap_or_default();
    if renamed != seen {
        // A fresh holder; if somebody took the lock meanwhile the link fails and we retry.
        let _ = crate::fs_write::hard_link(&aside, lock);
    }
    let _ = crate::fs_write::remove_file(&aside);
}

/// Writes the staged body beside the lock.
fn stage(tmp: &Path, body: &str) -> io::Result<()> {
    let mut file = crate::fs_write::create(tmp)?;
    file.write_all(body.as_bytes())
}

/// `(worktree toplevel, git common dir)`, both real paths; `None` outside a checkout.
fn locate(cwd: &Path) -> Option<(String, PathBuf)> {
    let output = Command::new("git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let mut lines = text.lines();
    let top = fs::canonicalize(lines.next()?).ok()?;
    let common = fs::canonicalize(lines.next()?).ok()?;
    Some((top.to_str()?.to_owned(), common))
}

/// Whether `pid` is a live process. Asking `ps` rather than `kill(2)` keeps the crate free of
/// `unsafe`; a failure to ask counts as alive, the conservative answer. `/bin/ps` is tried first so
/// a `PATH` without `ps` does not make every dead holder immortal.
fn alive(pid: u32) -> bool {
    let ask = |program: &str| {
        Command::new(program)
            .args(["-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    match ask("/bin/ps") {
        Err(err) if err.kind() == io::ErrorKind::NotFound => ask("ps"),
        other => other,
    }
    .map_or(true, |status| status.success())
}

/// `toISOString()`: exactly three fractional digits and `Z`, as the TS twin writes `since`.
fn iso_millis(millis: i64) -> String {
    jiff::Timestamp::from_millisecond(millis)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

/// Parses a lock body; `None` for anything that is not a `v: 1` holder.
fn parse(body: &str) -> Option<Holder> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    if value.get("v")?.as_u64()? != 1 {
        return None;
    }
    Some(Holder {
        // Pid 0 would name the caller's own process group: never a real holder.
        pid: u32::try_from(value.get("pid")?.as_u64()?)
            .ok()
            .filter(|pid| *pid > 0)?,
        job: value.get("job")?.as_str()?.to_owned(),
        worktree: value.get("worktree")?.as_str()?.to_owned(),
        since: value.get("since")?.as_str()?.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::iso_millis;

    #[test]
    fn since_has_three_fraction_digits_even_when_they_are_zero() {
        assert_eq!(iso_millis(1_796_551_200_000), "2026-12-06T10:00:00.000Z");
        assert_eq!(iso_millis(1_796_551_200_007), "2026-12-06T10:00:00.007Z");
    }
}
