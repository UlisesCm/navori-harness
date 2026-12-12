//! `navori audit`, retired: any argv exits 1 with empty stdout and one stderr line, reads no
//! stdin, never reaches the TS CLI and writes no file. The hooks that older versions rendered
//! (the real v0.13.1 `audit-mode-trigger.sh` and `audit-mode-close.sh`) keep calling it; they
//! must stay silent with exit 0.
//!
//! Every run uses a scratch `HOME` and `NAVORI_AUDITS_ROOT` inside the scratch directory.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

/// A scratch directory outside every checkout.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("navori-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}
/// A snapshot: every path with its bytes (`None` for a directory).
type Tree = Vec<(PathBuf, Option<Vec<u8>>)>;

/// Every path under `dir` with its bytes (`None` for a directory): a snapshot to prove that
/// nothing was created.
fn snapshot(dir: &Path) -> Result<Tree, Box<dyn Error>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)? {
            let path = entry?.path();
            if path.is_dir() {
                out.push((path.clone(), None));
                stack.push(path);
            } else {
                out.push((path.clone(), Some(fs::read(&path)?)));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The argv that every old caller and the CLI's former modes could pass after `audit`.
const ARGVS: &[&[&str]] = &[
    &[],
    &["--help"],
    &["-h"],
    &["--arm"],
    &["--disarm"],
    &["--arm", "--host", "pi", "--json"],
    &[
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work",
        "--host",
        "claude",
    ],
    &[
        "--consume-arm",
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work dir",
        "--host",
        "codex",
        "--root",
        "/tmp/audits",
    ],
    &[
        "--record-metadata",
        "--host",
        "claude",
        "--root-session",
        "sess-1",
        "--repo",
        "my-repo",
        "--root",
        "/tmp/audits",
    ],
    &[
        "--capture-child",
        "child-1",
        "--root-session",
        "sess-1",
        "--rollout",
        "/tmp/rollout.jsonl",
        "--cwd",
        "/tmp/work",
    ],
    &["--collect", "--all-repos", "--by-engine", "--snapshot"],
    &["report", "--days", "7", "--json"],
    &["--stop", "sess-1"],
];

// Divergence: audit-retired-stub
#[test]
fn any_argv_exits_one_with_one_stderr_line_and_touches_nothing() -> TestResult {
    let dir = scratch("retired-audit-argv")?;
    let (home, audits, cwd) = (dir.join("home"), dir.join("audits"), dir.join("cwd"));
    for d in [&home, &audits, &cwd] {
        fs::create_dir_all(d)?;
    }
    let called = dir.join("ts-called");
    let ts = dir.join("ts.sh");
    install_executable(
        &ts,
        &format!("#!/bin/sh\n: > '{}'\nexit 42\n", called.display()),
        0o755,
    )?;
    let before = snapshot(&dir)?;
    let mut failures = Vec::new();
    for argv in ARGVS {
        let mut child = Command::new(BIN)
            .arg("audit")
            .args(*argv)
            .current_dir(&cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("NAVORI_AUDITS_ROOT", &audits)
            .env("NAVORI_TS_CLI", &ts)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // stdin stays open and unwritten: a command that read it would block until the deadline.
        let stdin = child.stdin.take();
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if started.elapsed() > Duration::from_secs(10) {
                child.kill()?;
                child.wait()?;
                break None;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        drop(stdin);
        let out = child.wait_with_output()?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        let one_line = stderr.ends_with('\n') && stderr.trim_end().lines().count() == 1;
        if status.and_then(|s| s.code()) != Some(1)
            || !out.stdout.is_empty()
            || !one_line
            || !stderr.contains("retired")
        {
            failures.push(format!(
                "{argv:?}: status {status:?}, stdout {:?}, stderr {stderr:?}",
                String::from_utf8_lossy(&out.stdout)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(!called.exists(), "a retired audit run reached the TS CLI");
    assert_eq!(before, snapshot(&dir)?, "a retired audit run wrote files");
    Ok(())
}

/// `path` as v0.13.1 shipped it: read from the frozen TS tree (`$NAVORI_FROZEN_TS`, else the
/// pin's tree under `target/frozen-ts/`), the pin of `packaging/legacy.json`, which is v0.13.1.
/// CI checks out without tags but always prepares that tree. Fails loudly: a missing file would
/// turn the tests below into vacuous passes.
fn tagged(path: &str) -> Result<String, Box<dyn Error>> {
    let root = match std::env::var_os("NAVORI_FROZEN_TS") {
        Some(root) => PathBuf::from(root),
        None => {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let pin: serde_json::Value = serde_json::from_str(&fs::read_to_string(
                workspace.join("packaging/legacy.json"),
            )?)?;
            let commit = pin["commit"].as_str().ok_or("legacy.json has no commit")?;
            workspace.join("target/frozen-ts").join(commit)
        }
    };
    let file = root.join(path);
    fs::read_to_string(&file).map_err(|e| {
        format!(
            "cannot read {} ({e}): run `bun run frozen-ts` (or set NAVORI_FROZEN_TS)",
            file.display()
        )
        .into()
    })
}

/// What an old hook run left behind.
struct HookRun {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    /// The `navori audit ...` argv lines the hook ran.
    calls: Vec<String>,
}

struct Scenario {
    /// `session-s1.log` exists in the audit directory of the repo.
    log: bool,
    /// `.armed` exists there.
    armed: bool,
    /// `spool-s1/` exists there.
    spool: bool,
    /// The script is rendered with `audit.mode: "always"` instead of the default opt-in.
    always: bool,
}

const NONE: Scenario = Scenario {
    log: false,
    armed: false,
    spool: false,
    always: false,
};

/// Runs the v0.13.1 hook `script` (one of `audit-mode-trigger`, `audit-mode-close`) with
/// `navori` on `PATH` being a wrapper that records its argv and then runs the new binary.
fn run_hook(name: &str, scenario: &Scenario, label: &str) -> Result<HookRun, Box<dyn Error>> {
    let mut source = tagged(&format!(".claude/hooks/{name}.sh"))?;
    if scenario.always {
        let opt_in = "audit_mode='opt-in'";
        assert!(
            source.contains(opt_in),
            "{name}: no default audit_mode line"
        );
        source = source.replace(opt_in, "audit_mode='always'");
    }
    let dir = scratch(&format!("retired-audit-{label}"))?;
    let (home, audits, proj) = (dir.join("home"), dir.join("audits"), dir.join("proj"));
    let (bin, hooks) = (dir.join("bin"), proj.join(".claude/hooks"));
    for d in [&home, &audits, &bin, &hooks, &audits.join("proj")] {
        fs::create_dir_all(d)?;
    }
    let calls = dir.join("calls.txt");
    install_executable(
        &bin.join("navori"),
        &format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{BIN}' \"$@\"\n",
            calls.display()
        ),
        0o755,
    )?;
    let script = hooks.join(format!("{name}.sh"));
    fs::write(&script, source)?;
    let repo_audits = audits.join("proj");
    if scenario.log {
        fs::write(repo_audits.join("session-s1.log"), "old session\n")?;
    }
    if scenario.armed {
        fs::write(repo_audits.join(".armed"), "{}\n")?;
    }
    if scenario.spool {
        fs::create_dir_all(repo_audits.join("spool-s1"))?;
    }
    let payload = format!(
        r#"{{"session_id":"s1","cwd":"{}","hook_event_name":"UserPromptSubmit","prompt":"hola","reason":"other"}}"#,
        proj.display()
    );
    let mut child = Command::new("bash")
        .arg(&script)
        .current_dir(&proj)
        .env_clear()
        .env(
            "PATH",
            format!(
                "{}:/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin",
                bin.display()
            ),
        )
        .env("HOME", &home)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .env("CLAUDE_PROJECT_DIR", &proj)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(payload.as_bytes())?;
    let out = child.wait_with_output()?;
    let run = HookRun {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        calls: fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect(),
    };
    fs::remove_dir_all(&dir)?;
    Ok(run)
}

/// A hook run is quiet: exit 0, nothing on either stream. `needs_call` additionally proves the
/// scenario reached `navori audit` (otherwise the silence would prove nothing).
fn assert_quiet(run: &HookRun, label: &str, needs_call: Option<&str>) {
    assert_eq!(run.code, Some(0), "{label}: stderr {:?}", run.stderr);
    assert_eq!(run.stdout, "", "{label}");
    assert_eq!(run.stderr, "", "{label}");
    if let Some(flag) = needs_call {
        assert!(
            run.calls
                .iter()
                .any(|c| c.starts_with("audit") && c.contains(flag)),
            "{label}: the hook never ran `navori audit ... {flag}`; calls {:?}",
            run.calls
        );
    }
}

fn require_jq() {
    // The hooks exit 0 before doing anything without jq: silence would prove nothing.
    let jq = Command::new("jq").arg("--version").output();
    assert!(jq.is_ok_and(|o| o.status.success()), "jq is required");
}

#[test]
fn v0_13_1_trigger_stays_quiet_when_armed() -> TestResult {
    require_jq();
    let run = run_hook(
        "audit-mode-trigger",
        &Scenario {
            armed: true,
            ..NONE
        },
        "trigger-armed",
    )?;
    assert_quiet(&run, "trigger armed", Some("--consume-arm"));
    Ok(())
}

#[test]
fn v0_13_1_trigger_stays_quiet_with_audit_mode_always() -> TestResult {
    require_jq();
    let run = run_hook(
        "audit-mode-trigger",
        &Scenario {
            always: true,
            ..NONE
        },
        "trigger-always",
    )?;
    assert_quiet(&run, "trigger always", Some("--start"));
    Ok(())
}

#[test]
fn v0_13_1_trigger_stays_quiet_with_an_existing_log() -> TestResult {
    require_jq();
    let run = run_hook(
        "audit-mode-trigger",
        &Scenario { log: true, ..NONE },
        "trigger-log",
    )?;
    assert_quiet(&run, "trigger existing log", Some("--record-metadata"));
    Ok(())
}

#[test]
fn v0_13_1_close_stays_quiet_with_an_existing_log() -> TestResult {
    require_jq();
    let run = run_hook(
        "audit-mode-close",
        &Scenario { log: true, ..NONE },
        "close-log",
    )?;
    assert_quiet(&run, "close existing log", Some("--record-metadata"));
    Ok(())
}

#[test]
fn v0_13_1_close_stays_quiet_with_a_log_and_a_spool() -> TestResult {
    require_jq();
    let run = run_hook(
        "audit-mode-close",
        &Scenario {
            log: true,
            spool: true,
            ..NONE
        },
        "close-spool",
    )?;
    assert_quiet(&run, "close log and spool", None);
    Ok(())
}

#[test]
fn v0_13_1_opt_in_without_arm_or_log_never_calls_navori_and_is_quiet() -> TestResult {
    // The default scenario: it proves the hooks are inert when nothing is armed, not that the
    // stub works (that is what the scenarios above are for).
    require_jq();
    let run = run_hook("audit-mode-trigger", &NONE, "trigger-default")?;
    assert_quiet(&run, "trigger default", None);
    assert!(run.calls.is_empty(), "calls {:?}", run.calls);
    Ok(())
}
/// Exit code, stdout, stderr and whether the TS stub was reached.
type Ran = (Option<i32>, String, String, bool);

/// Runs the binary with `argv`, a TS stub that records its call, and a scratch HOME and audit
/// root. Returns the exit code, stdout, stderr and whether the TS stub was reached.
fn run_argv(name: &str, argv: &[&str]) -> Result<Ran, Box<dyn Error>> {
    let dir = scratch(name)?;
    let (home, audits, cwd) = (dir.join("home"), dir.join("audits"), dir.join("cwd"));
    for d in [&home, &audits, &cwd] {
        fs::create_dir_all(d)?;
    }
    let called = dir.join("ts-called");
    let ts = dir.join("ts.sh");
    install_executable(
        &ts,
        &format!("#!/bin/sh\n: > '{}'\nexit 42\n", called.display()),
        0o755,
    )?;
    let out = Command::new(BIN)
        .args(argv)
        .current_dir(&cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .env("NAVORI_TS_CLI", &ts)
        .stdin(Stdio::null())
        .output()?;
    let reached = called.exists();
    fs::remove_dir_all(&dir)?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        reached,
    ))
}

#[test]
fn a_flag_before_audit_does_not_bypass_the_stub() -> TestResult {
    for argv in [
        &["--yes", "audit"][..],
        &["--yes", "audit", "--start", "x"],
        &["--cwd=/x", "audit"],
        &["-y", "audit"],
    ] {
        let (code, stdout, stderr, reached) = run_argv("retired-audit-flag", argv)?;
        assert_eq!(code, Some(1), "{argv:?}: {stderr}");
        assert!(stdout.is_empty(), "{argv:?}: {stdout:?}");
        assert!(stderr.contains("retired"), "{argv:?}: {stderr:?}");
        assert!(!reached, "{argv:?} reached the TS CLI");
    }
    Ok(())
}

#[test]
fn audit_as_an_argument_of_another_command_is_not_the_stub() -> TestResult {
    for argv in [
        &["--yes", "render", "audit"][..],
        &["render", "audit"],
        &["--", "audit"],
    ] {
        let (_, _, stderr, _) = run_argv("retired-audit-arg", argv)?;
        assert!(
            !stderr.contains("audit was retired"),
            "{argv:?}: {stderr:?}"
        );
    }
    Ok(())
}

// Divergence: autonomy-help-roots
#[test]
fn the_root_help_no_longer_lists_audit() -> TestResult {
    let (code, stdout, _, reached) = run_argv("retired-audit-root-help", &["--help"])?;
    assert_eq!(code, Some(0));
    assert!(!reached, "the root help reached the TS");
    assert!(stdout.contains("|receipt|"), "{stdout}");
    assert!(!stdout.contains("|audit|"), "{stdout}");
    Ok(())
}
