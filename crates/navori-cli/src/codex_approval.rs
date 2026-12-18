//! `navori codex approval request|relay <id> [--cwd D]` (`commands/codex-approval.ts`): always exit
//! 0 and one JSON line, `deny` for `request` and `pending` for `relay`, never a grant.
//!
//! The pinned TS re-executes itself in a killable process group and answers from the parent at
//! 4 s. Here a worker thread does the work and the main thread waits [`OUTER_DEADLINE`] for its
//! answer (D4). The budgets nest: git inside the worker gets [`INNER_DEADLINE`] so `process::run`
//! kills it first; the answer is due at 4 s, inside the hook's own 5 s `node -e` deadline, inside
//! Codex's 10 s.
//!
//! Only the main thread prints, ignoring a closed pipe (`println!` would panic on EPIPE). The
//! worker only sends its line over a channel and is never joined: stdin that never closes, a hung
//! child or a panic can delay nothing past the deadline, and a late answer has nowhere to go.
//! Stdin is read at most [`STDIN_LIMIT`] + 1 bytes, so an oversized payload never fills memory.
//! The result is always a [`Pending`](navori_core::codex_approval::Pending): the type has no
//! allowed state.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use navori_core::codex_approval::{Context, Pending, Reason, relay_approval, request_approval};

/// When the main thread answers on its own: one second before the hook's outer deadline.
pub const OUTER_DEADLINE: Duration = Duration::from_secs(4);
/// What git and the filesystem work get inside the worker: less than [`OUTER_DEADLINE`].
pub const INNER_DEADLINE: Duration = Duration::from_millis(3_500);
/// The most stdin a `request` reads (`64 KiB`).
pub const STDIN_LIMIT: usize = 64 * 1024;

/// The command as parsed: `operation` is whatever the first positional said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// `request`, `relay` or anything else (answered `unsupported-operation`).
    pub operation: String,
    /// The request UUID of `relay`.
    pub id: Option<String>,
    /// `--cwd`; the process directory when absent.
    pub cwd: Option<String>,
}

/// Where the work runs.
#[derive(Debug, Clone)]
pub struct Host {
    /// Environment handed to git verbatim.
    pub env: Vec<(OsString, OsString)>,
    /// `process.cwd()`.
    pub process_cwd: PathBuf,
}

/// The two budgets (overridable only by tests).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Main-thread deadline.
    pub outer: Duration,
    /// Worker deadline for git and file work.
    pub inner: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            outer: OUTER_DEADLINE,
            inner: INNER_DEADLINE,
        }
    }
}

/// Runs `work` on a worker thread and returns its line, or `fallback` when it does not answer
/// within `outer`, panics, or cannot start. The worker is never joined.
fn within(
    outer: Duration,
    fallback: String,
    work: impl FnOnce() -> String + Send + 'static,
) -> String {
    let (sender, receiver) = mpsc::channel();
    let started = thread::Builder::new()
        .name("codex-approval".to_owned())
        .spawn(move || {
            if let Ok(line) = catch_unwind(AssertUnwindSafe(work)) {
                // The receiver is gone after the deadline; a late line has nowhere to go.
                let _ = sender.send(line);
            }
        });
    if started.is_err() {
        return fallback;
    }
    receiver.recv_timeout(outer).unwrap_or(fallback)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0))
}

/// Reads at most [`STDIN_LIMIT`] + 1 bytes; a read error keeps what arrived.
fn read_payload(stdin: impl Read) -> Vec<u8> {
    let mut raw = Vec::new();
    let _ = stdin.take(STDIN_LIMIT as u64 + 1).read_to_end(&mut raw);
    raw
}

/// The single line the command prints, without its newline.
#[must_use]
pub fn answer(job: Job, stdin: impl Read + Send + 'static, host: Host, limits: Limits) -> String {
    let deadline = Instant::now() + limits.inner;
    let timeout = Pending::new(Reason::HandlerUnavailableOrTimeout);
    match job.operation.as_str() {
        "request" => within(limits.outer, timeout.deny_json(), move || {
            let raw = read_payload(stdin);
            let context = Context {
                env: &host.env,
                process_cwd: &host.process_cwd,
                deadline,
                now_ms: now_ms(),
            };
            request_approval(&raw, &context).deny_json()
        }),
        "relay" => within(limits.outer, timeout.to_json(), move || {
            let context = Context {
                env: &host.env,
                process_cwd: &host.process_cwd,
                deadline,
                now_ms: now_ms(),
            };
            let cwd = job
                .cwd
                .unwrap_or_else(|| host.process_cwd.to_string_lossy().into_owned());
            relay_approval(job.id.as_deref().unwrap_or(""), &cwd, &context).to_json()
        }),
        _ => Pending::new(Reason::UnsupportedOperation).to_json(),
    }
}

/// Prints `line` and a newline, ignoring a closed pipe.
pub fn write_line(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

/// The command over the real process: stdin, stdout, environment and directory. Always exit 0.
#[must_use]
pub fn run(job: Job) -> ExitCode {
    let host = Host {
        env: std::env::vars_os().collect(),
        process_cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    };
    let line = answer(job, std::io::stdin(), host, Limits::default());
    write_line(&mut std::io::stdout().lock(), &line);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]

    use std::fs;
    use std::io::{self, Cursor};
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn git_ok(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "navori-cli-approval-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn repo() -> PathBuf {
        let dir = scratch("repo");
        git_ok(&dir, &["init", "-q", "-b", "feat/x"]);
        fs::write(dir.join("body.md"), "body\n").unwrap();
        git_ok(&dir, &["add", "-A"]);
        git_ok(&dir, &["commit", "-q", "-m", "x"]);
        dir
    }

    fn host(dir: &Path) -> Host {
        Host {
            env: std::env::vars_os().collect(),
            process_cwd: dir.to_path_buf(),
        }
    }

    #[cfg(unix)]
    /// A host whose `git` hangs.
    fn hung_git_host(dir: &Path) -> Host {
        let bin = scratch("bin");
        let fake = bin.join("git");
        fs::write(&fake, "#!/bin/sh\nexec sleep 8\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
            .filter(|(key, _)| key != "PATH")
            .collect();
        env.push((
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.display()).into(),
        ));
        Host {
            env,
            process_cwd: dir.to_path_buf(),
        }
    }

    fn request_job() -> Job {
        Job {
            operation: "request".to_owned(),
            id: None,
            cwd: None,
        }
    }

    fn payload(dir: &Path) -> String {
        serde_json::json!({
            "cwd": dir,
            "tool_name": "Bash",
            "tool_input": { "command": "gh pr create --repo acme/app --base main --head feat/x --title t --body-file body.md" },
        })
        .to_string()
    }

    fn reason_of(line: &str) -> String {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        if let Some(deny) = value.get("hookSpecificOutput") {
            assert_eq!(deny["permissionDecision"], "deny");
            return deny["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .to_owned();
        }
        assert_eq!(value["status"], "pending");
        value["reason"].as_str().unwrap().to_owned()
    }

    /// A reader that blocks until its sender is dropped, as an open pipe does.
    struct Open(mpsc::Receiver<Vec<u8>>);

    impl Read for Open {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.recv() {
                Ok(bytes) => {
                    let n = bytes.len().min(buf.len());
                    buf[..n].copy_from_slice(&bytes[..n]);
                    Ok(n)
                }
                Err(_) => Ok(0),
            }
        }
    }

    #[test]
    fn the_budgets_nest_inside_the_hook_deadlines() {
        assert!(INNER_DEADLINE < OUTER_DEADLINE);
        assert!(OUTER_DEADLINE < Duration::from_secs(5));
    }

    #[test]
    fn request_answers_a_deny_with_a_pending_request_and_relay_a_pending_summary() {
        let dir = repo();
        let line = answer(
            request_job(),
            Cursor::new(payload(&dir).into_bytes()),
            host(&dir),
            Limits::default(),
        );
        let reason = reason_of(&line);
        assert!(
            reason.contains("PR create remains pending (source-unavailable)"),
            "{reason}"
        );
        let id = reason.split("Pending request ").nth(1).unwrap()[..36].to_owned();
        let relay = |id: &str| {
            answer(
                Job {
                    operation: "relay".to_owned(),
                    id: Some(id.to_owned()),
                    cwd: Some(dir.display().to_string()),
                },
                io::empty(),
                host(&dir),
                Limits::default(),
            )
        };
        let first: serde_json::Value = serde_json::from_str(&relay(&id)).unwrap();
        assert_eq!(first["status"], "pending");
        assert_eq!(first["mediation"], "claimed");
        assert_eq!(first["remoteState"], "unverified");
        let second: serde_json::Value = serde_json::from_str(&relay(&id)).unwrap();
        assert_eq!(second["mediation"], "already-claimed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_without_an_id_and_unknown_operations_are_pending() {
        let dir = repo();
        let relay = Job {
            operation: "relay".to_owned(),
            id: None,
            cwd: None,
        };
        let line = answer(relay, io::empty(), host(&dir), Limits::default());
        assert_eq!(reason_of(&line), "invalid-request-id");
        let other = Job {
            operation: "grant".to_owned(),
            id: None,
            cwd: None,
        };
        let line = answer(other, io::empty(), host(&dir), Limits::default());
        assert_eq!(
            line,
            "{\"status\":\"pending\",\"reason\":\"unsupported-operation\"}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_stdin_is_read_up_to_the_cap_and_denied() {
        let dir = repo();
        let started = Instant::now();
        let endless = io::repeat(b'x');
        let line = answer(request_job(), endless, host(&dir), Limits::default());
        assert!(reason_of(&line).contains("(oversized-input)"));
        assert!(started.elapsed() < OUTER_DEADLINE);
        let _ = fs::remove_dir_all(&dir);
    }

    // Divergence: codex-approval-deadline-in-process
    #[test]
    fn an_open_stdin_is_answered_at_the_outer_deadline() {
        let dir = repo();
        let (sender, receiver) = mpsc::channel::<Vec<u8>>();
        sender.send(b"{".to_vec()).unwrap();
        let limits = Limits {
            outer: Duration::from_millis(300),
            inner: Duration::from_millis(200),
        };
        let started = Instant::now();
        let line = answer(request_job(), Open(receiver), host(&dir), limits);
        let took = started.elapsed();
        assert!(
            reason_of(&line).contains("(handler-unavailable-or-timeout)"),
            "{line}"
        );
        assert!(
            took >= Duration::from_millis(300) && took < Duration::from_secs(3),
            "{took:?}"
        );
        drop(sender);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_git_is_killed_by_the_inner_deadline_before_the_outer_one() {
        let dir = repo();
        let limits = Limits {
            outer: Duration::from_millis(2_000),
            inner: Duration::from_millis(300),
        };
        let started = Instant::now();
        let line = answer(
            request_job(),
            Cursor::new(payload(&dir).into_bytes()),
            hung_git_host(&dir),
            limits,
        );
        assert!(
            reason_of(&line).contains("(unsupported-or-unavailable)"),
            "{line}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1_900),
            "{:?}",
            started.elapsed()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_relay_over_a_hung_git_is_pending_at_the_outer_deadline_at_the_latest() {
        let dir = repo();
        let limits = Limits {
            outer: Duration::from_millis(400),
            inner: Duration::from_secs(10),
        };
        let started = Instant::now();
        let relay = Job {
            operation: "relay".to_owned(),
            id: Some("123e4567-e89b-42d3-a456-426614174000".to_owned()),
            cwd: Some(dir.display().to_string()),
        };
        let line = answer(relay, io::empty(), hung_git_host(&dir), limits);
        assert_eq!(reason_of(&line), "handler-unavailable-or-timeout");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_panicking_worker_falls_back_at_once() {
        let started = Instant::now();
        let line = within(Duration::from_secs(5), "fallback".to_owned(), || {
            std::panic::resume_unwind(Box::new("boom"))
        });
        assert_eq!(line, "fallback");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_late_worker_never_prints_a_second_line() {
        let (done, finished) = mpsc::channel();
        let line = within(
            Duration::from_millis(100),
            "fallback".to_owned(),
            move || {
                thread::sleep(Duration::from_millis(300));
                let _ = done.send(());
                "late".to_owned()
            },
        );
        assert_eq!(line, "fallback");
        // The worker finishes after the answer; its line goes nowhere.
        finished.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    /// A pipe whose reader has gone.
    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn a_closed_stdout_does_not_panic() {
        write_line(&mut Broken, "{\"status\":\"pending\"}");
    }

    #[test]
    fn exactly_one_line_is_written() {
        let mut out = Vec::new();
        write_line(&mut out, "{\"a\":1}");
        assert_eq!(out, b"{\"a\":1}\n");
    }
}
