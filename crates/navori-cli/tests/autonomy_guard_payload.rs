//! autonomy-guard's unreadable-command fail-safe (#1895): the shell script and the native
//! evaluation answer byte for byte alike when the command string cannot be read without jq or node
//! (the sed lane cannot decode `\u001b`), for every `permission_mode`, and both skip an empty or
//! absent command. The native side runs under a really probed profile (no jq, no node on `PATH`).
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use navori_cli::hook_facts::{PROBE_EXTRA_MS_CAP, PROBE_EXTRA_MS_VAR, collect};
use navori_hooks::hooks::autonomy_guard::{self as hook, Host};
use navori_hooks::runner::{Engine, Verdict};
use navori_hooks::shell::prepare::{Limits, Request};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

type TestResult = Result<(), Box<dyn Error>>;
/// Exit status, stdout and stderr of a shell run.
type ShellAnswer = (i32, Vec<u8>, Vec<u8>);

const PROBE_LIMITS: Limits = Limits {
    total: Duration::from_millis(500),
};

/// Tools the shell script and the facts probes run; deliberately no `jq` and no `node`.
const TOOLS: [&str; 20] = [
    "awk", "bash", "cat", "date", "dirname", "env", "git", "grep", "head", "id", "locale", "ls",
    "mkdir", "mv", "rm", "sed", "touch", "tr", "uname", "wc",
];

/// A host that knows nothing: the fail-safe answers before any repository fact is read.
struct NoRepo;

impl Host for NoRepo {
    fn current_branch(&self) -> Option<String> {
        None
    }
    fn upstream(&self) -> Option<String> {
        None
    }
    fn push_default(&self) -> Option<String> {
        None
    }
    fn remote_push(&self, _: &str) -> Option<String> {
        None
    }
    fn config_text(&self) -> Option<String> {
        None
    }
    fn origin_url(&self) -> Option<String> {
        None
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "autonomy-payload-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root)?;
        Ok(Self(fs::canonicalize(&root)?))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn locate(tool: &str) -> Result<PathBuf, Box<dyn Error>> {
    let output = Command::new("/bin/sh")
        .args(["-c", "command -v \"$1\"", "lookup", tool])
        .output()?;
    let path = String::from_utf8(output.stdout)?.trim().to_owned();
    if path.is_empty() {
        return Err(format!("the oracle needs {tool}").into());
    }
    Ok(PathBuf::from(path))
}

/// The asset with its `# navori:include` lines expanded, as `navori render` does for it.
fn expanded_script() -> Result<String, Box<dyn Error>> {
    let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/hooks");
    let source = fs::read_to_string(hooks.join("autonomy-guard.sh"))?;
    let mut out = String::new();
    for line in source.lines() {
        match line.trim().strip_prefix("# navori:include ") {
            Some(name) => out.push_str(&fs::read_to_string(
                hooks.join("_partials").join(format!("{}.sh", name.trim())),
            )?),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    Ok(out)
}

fn utf8_available(env: &[(OsString, OsString)]) -> Result<bool, Box<dyn Error>> {
    let probe = Command::new("bash")
        .args(["-c", "true"])
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .output()?;
    Ok(!String::from_utf8_lossy(&probe.stderr).contains("setlocale"))
}

/// The payloads: a trigger word in a command with the residue the sed lane cannot decode, under
/// each `permission_mode`, plus the empty and absent commands (skip, unchanged).
fn payloads() -> Vec<Vec<u8>> {
    let mut cases = Vec::new();
    for mode in [
        "default",
        "acceptEdits",
        "auto",
        "bypassPermissions",
        "dontAsk",
        "plan",
        "x",
    ] {
        cases.push(
            format!(
                r#"{{"permission_mode":"{mode}","tool_name":"Bash","tool_input":{{"command":"gh pr merge 5\u001b"}}}}"#
            )
            .into_bytes(),
        );
    }
    cases.extend([
        br#"{"tool_name":"Bash","tool_input":{"command":"git push origin main\u001b"}}"#.to_vec(),
        br#"{"permission_mode":"default","tool_input":{"command":""},"note":"merge"}"#.to_vec(),
        br#"{"permission_mode":"default","tool_input":{"command":null},"note":"merge"}"#.to_vec(),
        br#"{"permission_mode":"default","tool_input":{},"note":"merge"}"#.to_vec(),
        // No trigger word at all: the cheap gate exits before anything is read.
        br#"{"permission_mode":"default","tool_input":{"command":"ls\u001b"}}"#.to_vec(),
    ]);
    cases
}

fn run_shell(
    script: &Path,
    payload: &[u8],
    cwd: &Path,
    env: &[(OsString, OsString)],
    audit_off: &Path,
) -> Result<ShellAnswer, Box<dyn Error>> {
    let mut child = Command::new("/bin/bash")
        .arg(script)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env("PWD", cwd)
        .env("CLAUDE_PROJECT_DIR", cwd)
        .env("NAVORI_AUDITS_ROOT", audit_off)
        .env("NAVORI_HOOK_IMPL", "shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("stdin")?.write_all(payload)?;
    let output = child.wait_with_output()?;
    Ok((
        output.status.code().ok_or("signal")?,
        output.stdout,
        output.stderr,
    ))
}

fn compare(engine: Engine, hook_dir: &str, locale: &str) -> TestResult {
    let temp = Temp::new()?;
    let bin = temp.0.join("bin");
    fs::create_dir_all(&bin)?;
    for tool in TOOLS {
        std::os::unix::fs::symlink(locate(tool)?, bin.join(tool))?;
    }
    let project = temp.0.join("project");
    let script = project.join(hook_dir).join("autonomy-guard.sh");
    fs::create_dir_all(script.parent().ok_or("hooks dir")?)?;
    let source = expanded_script()?;
    fs::write(&script, &source)?;
    let env: Vec<(OsString, OsString)> = vec![
        ("PATH".into(), bin.clone().into_os_string()),
        ("LC_ALL".into(), locale.into()),
        ("HOME".into(), temp.0.clone().into_os_string()),
    ];
    if !utf8_available(&env)? {
        assert!(
            std::env::var_os("CI").is_none(),
            "the {locale} locale is needed in CI"
        );
        eprintln!("warning: skipping {locale}: the host has no such locale");
        return Ok(());
    }
    let mut probe_env = env.clone();
    probe_env.push((
        PROBE_EXTRA_MS_VAR.into(),
        PROBE_EXTRA_MS_CAP.to_string().into(),
    ));
    let prepared = collect(
        Request {
            engine,
            engines: hook::ENGINES,
            event: matches!(engine, Engine::Claude).then_some("PreToolUse"),
            args: &[],
            script: &script,
            source: source.as_bytes(),
            env: &probe_env,
        },
        &project,
        PROBE_LIMITS,
    )?;
    let audit_off = temp.0.join("no-audits");
    let mut fail_safe = 0;
    for payload in payloads() {
        let shown = String::from_utf8_lossy(&payload).into_owned();
        let (status, stdout, stderr) = run_shell(&script, &payload, &project, &env, &audit_off)?;
        let native = hook::evaluate_prepared(&prepared, &payload, &NoRepo)?;
        let code = match native.verdict {
            Verdict::Permit => 0,
            Verdict::Error => 1,
            Verdict::Block => 2,
        };
        assert_eq!(
            (code, native.stdout.as_slice(), native.stderr.as_slice()),
            (status, stdout.as_slice(), stderr.as_slice()),
            "{engine:?} {locale} {shown}"
        );
        fail_safe += usize::from(status == 2 || !stdout.is_empty());
    }
    // The seven modes and the push case answer (ask or block); the skips stay silent.
    assert_eq!(fail_safe, 8, "{engine:?} {locale}: fail-safe answers");
    Ok(())
}

// Covers: #1895
#[test]
fn an_unreadable_command_fails_safe_like_the_shell_in_claude_and_pi() -> TestResult {
    for locale in ["C", "en_US.UTF-8"] {
        compare(Engine::Claude, ".claude/hooks", locale)?;
        compare(Engine::Pi, ".pi/navori/hooks", locale)?;
    }
    Ok(())
}
