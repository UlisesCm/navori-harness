//! The PII lane under the BSD locale, where it was not measured. pii-egress-guard yields to the
//! shell before it reads a byte of stdin. guard-destructive learns it only after reading, so it
//! runs the shell body with the payload it already holds (#2201).
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use navori_cli::hook::{
    Evaluator, Handler, Invocation, Mode, NATIVE_HOOKS, NativeHook, Recorder, Snapshot, run_with,
};
// The child asserts the verdict, not latency (R17): the knob keeps a loaded gate's probe deadline
// out of it (#1901, #1920).
use navori_cli::hook_facts::{PROBE_EXTRA_MS_CAP, PROBE_EXTRA_MS_VAR};
use navori_core::integrity::script_hash;
use navori_core::manifest::Manifest;
use navori_hooks::hooks::guard_destructive::pii_bash;
use navori_hooks::runner::{Evaluation, Failure};

type TestResult = Result<(), Box<dyn Error>>;

const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHILD: &str = "NAVORI_PII_BSD_CHILD";
const CHILD_TEST: &str = "the_hook_yields_before_reading_stdin";
const HOOK: &str = "pii-egress-guard";
const CAUSE: &str = "hook is ineligible: pii-egress lane not measured under the BSD locale";
use navori_hooks::hooks::subagent_no_background::prepare::CANDIDATES;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Outside the checkout, as the other hook-entry tests do.
        let root = std::env::temp_dir().join(format!(
            "navori-pii-bsd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root)?;
        Ok(Self(fs::canonicalize(&root)?))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A stdin that fails the test if the hook touches it.
struct NeverRead;

impl Read for NeverRead {
    fn read(&mut self, _bytes: &mut [u8]) -> io::Result<usize> {
        panic!("stdin must remain untouched during deferral")
    }
}

/// BSD `en_US.UTF-8` space class, as a macOS host's `grep`/`sed`/`tr` would report it.
fn bsd_space(c: char) -> bool {
    matches!(c,
        '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}'..='\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// What the facts probe's text script prints on a BSD host.
fn bsd_text_probe() -> Vec<u8> {
    let spaces: Vec<(usize, char)> = CANDIDATES
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, c)| bsd_space(*c))
        .collect();
    let mut out = Vec::new();
    for (index, c) in &spaces {
        out.extend_from_slice(format!("{}:{c}\n", index + 1).as_bytes());
    }
    out.push(0);
    out.extend_from_slice("S\n".repeat(spaces.len()).as_bytes());
    out.push(0);
    out.extend_from_slice(b"a b\0x\0y\n\0");
    out.extend_from_slice((CANDIDATES.len() * 2).to_string().as_bytes());
    out
}

/// Install `body` as an executable written by `/bin/cp`, a process of its own, so that no write
/// descriptor of this multithreaded test lives on in a forked sibling (ETXTBSY).
fn install(dir: &Path, name: &str, body: &str) -> TestResult {
    let staged = dir.join(format!("{name}.staged"));
    fs::write(&staged, body)?;
    let path = dir.join(name);
    let status = Command::new("/bin/cp").arg(&staged).arg(&path).status()?;
    assert!(status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Child half: the exact preflight the host runs, with a stdin that panics if it is read.
fn child(project: &Path) -> TestResult {
    let script = project.join(format!(".claude/hooks/{HOOK}.sh"));
    let implementation =
        navori_hooks::compiled::implementation_hash(HOOK).ok_or("compiled hash")?;
    let manifest = Manifest::parse(
        &serde_json::json!({"schema":2, "commands":[], "hooks":{HOOK:{
            "mode":"active", "gating":true,
            "blocks":{"pii-egress-guard-base":HASH}, "impl":implementation
        }}})
        .to_string(),
    )?;
    let args = [
        OsString::from("--via-script"),
        script.as_os_str().to_owned(),
    ];
    for (mode, expected, expected_stderr) in [
        (Mode::Auto, 3, String::new()),
        (
            Mode::Rust,
            1,
            format!("navori-rust: hook deferred: {CAUSE}\n"),
        ),
    ] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_with(
            &args,
            &manifest,
            &*NATIVE_HOOKS,
            mode,
            &mut NeverRead,
            &mut stdout,
            &mut stderr,
        );
        assert_eq!(code, expected, "{mode:?}");
        assert!(stdout.is_empty());
        assert_eq!(String::from_utf8(stderr)?, expected_stderr, "{mode:?}");
    }
    Ok(())
}

#[test]
fn the_hook_yields_before_reading_stdin() -> TestResult {
    if let Some(project) = std::env::var_os(CHILD) {
        return child(Path::new(&project));
    }
    let scratch = Scratch::new()?;
    let project = scratch.0.clone();
    let real_bash = ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or("no bash on the host")?;
    // A signed copy of the rendered hook.
    let zero = "0".repeat(64);
    let implementation =
        navori_hooks::compiled::implementation_hash(HOOK).ok_or("compiled hash")?;
    let rendered = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../.claude/hooks/{HOOK}.sh")),
    )?;
    let body = match rendered.split_once('\n') {
        Some((first, body)) if first.starts_with("# navori:native-hook ") => body,
        _ => rendered.as_str(),
    };
    let unsigned =
        format!("# navori:native-hook v=1 file=sha256:{zero} impl={implementation}\n{body}");
    let hash = script_hash(unsigned.as_bytes(), &[]).ok_or("metadata")?;
    let script = project.join(format!(".claude/hooks/{HOOK}.sh"));
    fs::create_dir_all(script.parent().ok_or("hooks")?)?;
    fs::write(&script, unsigned.replacen(&zero, &hash[7..], 1))?;
    // A macOS-looking host: `uname` says Darwin, `locale charmap` says UTF-8 and the text probe
    // answers with the BSD space class. Every other probe runs on the real bash.
    let bin = project.join("bin");
    fs::create_dir(&bin)?;
    // `cat` lives only in `/bin` on macOS; a dangling link would read as an absent tool.
    for tool in ["sed", "grep", "tr", "cat"] {
        let real = ["/usr/bin", "/bin"]
            .into_iter()
            .map(|dir| Path::new(dir).join(tool))
            .find(|path| path.is_file())
            .ok_or(format!("no {tool} on the host"))?;
        symlink(real, bin.join(tool))?;
    }
    let canned = project.join("text-probe.out");
    fs::write(&canned, bsd_text_probe())?;
    install(&bin, "uname", "#!/bin/sh\necho Darwin\n")?;
    install(&bin, "locale", "#!/bin/sh\necho UTF-8\n")?;
    install(
        &bin,
        "bash",
        &format!(
            "#!/bin/sh\n[ \"$3\" = text-probe ] && exec /bin/cat '{}'\nexec {real_bash} \"$@\"\n",
            canned.display()
        ),
    )?;
    let output = Command::new(std::env::current_exe()?)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .current_dir(&project)
        .env_clear()
        .env("PATH", &bin)
        .env(PROBE_EXTRA_MS_VAR, PROBE_EXTRA_MS_CAP.to_string())
        .env("HOME", &project)
        .env("LC_ALL", "C.UTF-8")
        .env("CLAUDE_PROJECT_DIR", &project)
        .env(CHILD, &project)
        .output()?;
    assert!(
        output.status.success(),
        "child failed: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    Ok(())
}

// guard-destructive: the shell answers what the native lane cannot measure (#2201).

const GUARD: &str = "guard-destructive";
const GUARD_CHILD: &str = "NAVORI_GUARD_BSD_CHILD";
const GUARD_CHILD_TEST: &str = "an_unmeasured_url_command_gets_the_shells_verdict";

/// Sign `body` as the rendered copy of `hook` in a scratch project.
fn signed_script(project: &Path, hook: &str, body: &str) -> Result<PathBuf, Box<dyn Error>> {
    let zero = "0".repeat(64);
    let implementation =
        navori_hooks::compiled::implementation_hash(hook).ok_or("compiled hash")?;
    let unsigned =
        format!("# navori:native-hook v=1 file=sha256:{zero} impl={implementation}\n{body}");
    let hash = script_hash(unsigned.as_bytes(), &[]).ok_or("metadata")?;
    let script = project.join(format!(".claude/hooks/{hook}.sh"));
    fs::create_dir_all(script.parent().ok_or("hooks")?)?;
    fs::write(&script, unsigned.replacen(&zero, &hash[7..], 1))?;
    Ok(script)
}

fn guard_manifest() -> Result<Manifest, Box<dyn Error>> {
    let implementation =
        navori_hooks::compiled::implementation_hash(GUARD).ok_or("compiled hash")?;
    Ok(Manifest::parse(
        &serde_json::json!({"schema":2, "commands":[], "hooks":{GUARD:{
            "mode":"active", "gating":true,
            "blocks":{"guard-destructive-base":HASH}, "impl":implementation
        }}})
        .to_string(),
    )?)
}

/// What one call answered.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    code: u8,
    stdout: String,
    stderr: String,
}

fn call(
    script: &Path,
    registry: &[NativeHook],
    mode: Mode,
    payload: &[u8],
) -> Result<Answer, Box<dyn Error>> {
    let args = [
        OsString::from("--via-script"),
        script.as_os_str().to_owned(),
    ];
    let mut input = payload;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = run_with(
        &args,
        &guard_manifest()?,
        registry,
        mode,
        &mut input,
        &mut stdout,
        &mut stderr,
    );
    Ok(Answer {
        code,
        stdout: String::from_utf8(stdout)?,
        stderr: String::from_utf8(stderr)?,
    })
}

/// The payload of the stand-in calls; `default` mode, so the safe failure is an `ask`.
const ASKING: &[u8] = br#"{"permission_mode":"default"}"#;

/// A native lane that cannot measure the call.
fn unmeasured<'a>(_: &'a Invocation, _: Snapshot<'a>) -> Result<Evaluator<'a>, String> {
    Ok(Box::new(|_: &[u8], _: &dyn Recorder| {
        Err(Failure(pii_bash::UNMEASURED.to_owned()))
    }))
}

/// Unmeasured, and the script is gone by the time the shell would read it.
fn unmeasured_then_gone<'a>(
    invocation: &'a Invocation,
    _: Snapshot<'a>,
) -> Result<Evaluator<'a>, String> {
    Ok(Box::new(move |_: &[u8], _: &dyn Recorder| {
        fs::remove_file(&invocation.requested).map_err(|error| Failure(error.to_string()))?;
        Err(Failure(pii_bash::UNMEASURED.to_owned()))
    }))
}

/// A real native failure.
fn failing<'a>(_: &'a Invocation, _: Snapshot<'a>) -> Result<Evaluator<'a>, String> {
    Ok(Box::new(|_: &[u8], _: &dyn Recorder| {
        Err(Failure("native bug".to_owned()))
    }))
}

/// A native panic.
fn panicking<'a>(_: &'a Invocation, _: Snapshot<'a>) -> Result<Evaluator<'a>, String> {
    Ok(Box::new(
        |_: &[u8], _: &dyn Recorder| -> Result<Evaluation, Failure> { panic!("native bug") },
    ))
}

type Prepare = for<'a> fn(&'a Invocation, Snapshot<'a>) -> Result<Evaluator<'a>, String>;

fn stand_in(prepare: Prepare) -> Result<[NativeHook; 1], Box<dyn Error>> {
    Ok([NativeHook {
        id: GUARD,
        implementation: navori_hooks::compiled::implementation_hash(GUARD)
            .ok_or("compiled hash")?,
        handler: Handler::Prepared(prepare),
        phase: |_| Some("PreToolUse"),
    }])
}

/// A scratch project whose shell body records that it ran and then does `body`.
struct Stub {
    _scratch: Scratch,
    script: PathBuf,
    marker: PathBuf,
}

impl Stub {
    fn new(body: &str) -> Result<Self, Box<dyn Error>> {
        let scratch = Scratch::new()?;
        let marker = scratch.0.join("shell-ran");
        let script = signed_script(
            &scratch.0,
            GUARD,
            &format!(
                "#!/usr/bin/env bash\necho ran >>'{}'\n{body}\n",
                marker.display()
            ),
        )?;
        Ok(Self {
            _scratch: scratch,
            script,
            marker,
        })
    }

    fn call(&self, prepare: Prepare, mode: Mode) -> Result<Answer, Box<dyn Error>> {
        call(&self.script, &stand_in(prepare)?, mode, ASKING)
    }

    fn runs(&self) -> usize {
        fs::read_to_string(&self.marker)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }
}

/// Today's safe failure of the unmeasured lane, as `Mode::Rust` shows it.
fn safe_ask(answer: &Answer) -> bool {
    answer.code == 0
        && answer.stdout.contains(r#""permissionDecision":"ask""#)
        && answer.stdout.contains("not measured under the BSD locale")
}

#[test]
fn the_shell_verdict_replaces_an_unmeasured_lane() -> TestResult {
    let allow = Stub::new("cat; echo shell-note >&2")?;
    assert_eq!(
        allow.call(unmeasured, Mode::Auto)?,
        Answer {
            code: 0,
            stdout: String::from_utf8(ASKING.to_vec())?,
            stderr: "shell-note\n".to_owned(),
        }
    );
    assert_eq!(allow.runs(), 1);
    let block = Stub::new("echo shell-block >&2; exit 2")?;
    assert_eq!(
        block.call(unmeasured, Mode::Auto)?,
        Answer {
            code: 2,
            stdout: String::new(),
            stderr: "shell-block\n".to_owned(),
        }
    );
    assert_eq!(block.runs(), 1);
    Ok(())
}

#[test]
fn rust_mode_never_starts_the_shell() -> TestResult {
    let stub = Stub::new("exit 0")?;
    let answer = stub.call(unmeasured, Mode::Rust)?;
    assert!(safe_ask(&answer), "{answer:?}");
    assert_eq!(stub.runs(), 0);
    Ok(())
}

/// Only the unmeasured lane reaches the shell: any other failure and a panic stay safe failures.
#[test]
fn a_native_failure_or_panic_never_reaches_the_shell() -> TestResult {
    for (prepare, cause) in [
        (failing as Prepare, "native bug"),
        (panicking as Prepare, "panic: native bug"),
    ] {
        let stub = Stub::new("exit 0")?;
        let answer = stub.call(prepare, Mode::Auto)?;
        assert_eq!(answer.code, 0, "{answer:?}");
        assert!(
            answer.stdout.contains(r#""permissionDecision":"ask""#),
            "{answer:?}"
        );
        assert!(answer.stdout.contains(cause), "{answer:?}");
        assert_eq!(stub.runs(), 0, "{cause}");
    }
    Ok(())
}

/// Only exits 0 and 2 are verdicts: everything else keeps the safe failure.
#[test]
fn a_shell_that_cannot_answer_keeps_the_safe_failure() -> TestResult {
    for body in ["exit 1", "kill -KILL $$", "exit 127", "exit 3"] {
        let stub = Stub::new(body)?;
        let answer = stub.call(unmeasured, Mode::Auto)?;
        assert!(safe_ask(&answer), "{body}: {answer:?}");
        assert_eq!(stub.runs(), 1, "{body}");
    }
    let gone = Stub::new("exit 0")?;
    let answer = gone.call(unmeasured_then_gone, Mode::Auto)?;
    assert!(safe_ask(&answer), "{answer:?}");
    assert_eq!(gone.runs(), 0);
    Ok(())
}

/// Bash exits 2 on a syntax error, so the call blocks. The registered Claude command checks the
/// body with `bash -n` and asks instead, so this is the stricter of the two.
#[test]
fn an_unparsable_shell_never_allows() -> TestResult {
    let stub = Stub::new("if then")?;
    let answer = stub.call(unmeasured, Mode::Auto)?;
    assert_eq!(answer.code, 2, "{answer:?}");
    assert!(answer.stdout.is_empty(), "{answer:?}");
    Ok(())
}

/// Past the deadline the call blocks: an `ask` here could stand where the shell would block.
#[test]
fn an_expired_shell_blocks() -> TestResult {
    let stub = Stub::new("exec sleep 30")?;
    let started = Instant::now();
    let answer = stub.call(unmeasured, Mode::Auto)?;
    assert_eq!(answer.code, 2, "{answer:?}");
    assert!(answer.stdout.is_empty(), "{answer:?}");
    assert!(answer.stderr.contains("in time"), "{answer:?}");
    // Under the 10 s the host registers for the hook.
    assert!(started.elapsed() < Duration::from_secs(10));
    Ok(())
}

/// A macOS-looking host with the tools the guard-destructive body uses: `uname` says Darwin,
/// `locale charmap` says UTF-8, the text probe answers with the BSD space class and `bash`
/// translates its diagnostics (#2197) and records every run of the hook script.
fn fake_mac_path(project: &Path, script: &Path) -> Result<(OsString, PathBuf), Box<dyn Error>> {
    let real_bash = ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or("no bash on the host")?;
    let bin = project.join("bin");
    fs::create_dir(&bin)?;
    let canned = project.join("text-probe.out");
    fs::write(&canned, bsd_text_probe())?;
    let marker = project.join("shell-ran");
    install(&bin, "uname", "#!/bin/sh\necho Darwin\n")?;
    install(&bin, "locale", "#!/bin/sh\necho UTF-8\n")?;
    install(
        &bin,
        "bash",
        &format!(
            "#!/bin/sh\n[ \"$3\" = text-probe ] && exec /bin/cat '{}'\n\
             if [ \"$3\" = messages-probe ]; then echo 'messages-probe: línea 1: No es un directorio'; exit 1; fi\n\
             [ \"$1\" = '{}' ] && echo ran >>'{}'\nexec {real_bash} \"$@\"\n",
            canned.display(),
            script.display(),
            marker.display()
        ),
    )?;
    // git, awk, ps, grep, sed, jq and the rest come from the host, behind the three fakes.
    let path = std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])?;
    Ok((path, marker))
}

/// Child half: every expectation is the shell's own answer on the same host and payload.
fn guard_child(project: &Path) -> TestResult {
    let script = project.join(format!(".claude/hooks/{GUARD}.sh"));
    let marker = project.join("shell-ran");
    let runs = || {
        fs::read_to_string(&marker)
            .map(|text| text.lines().count())
            .unwrap_or(0)
    };
    for (command, shell_code, shell_runs) in [
        ("git clone https://github.com/a/b", 0, 1),
        ("curl https://api.example.test/x", 0, 1),
        (
            "curl https://api.example.test/dev.fixture@example.test",
            2,
            1,
        ),
        // No URL: the native lane decides alone.
        ("git commit --no-verify -m x", 2, 0),
    ] {
        for permission in ["default", "bypassPermissions"] {
            let payload = serde_json::json!({
                "cwd": project, "hook_event_name": "PreToolUse", "permission_mode": permission,
                "tool_name": "Bash", "tool_input": {"command": command},
            })
            .to_string();
            let before = runs();
            let answer = call(&script, &*NATIVE_HOOKS, Mode::Auto, payload.as_bytes())?;
            assert_eq!(runs() - before, shell_runs, "{command}: {answer:?}");
            let shell = shell_answer(project, &script, payload.as_bytes())?;
            assert_eq!(shell.code, shell_code, "{command}: {shell:?}");
            assert_eq!(answer, shell, "{command} ({permission})");
            // `rust` mode shows the native lane was reached, and never starts the shell.
            let before = runs();
            let native = call(&script, &*NATIVE_HOOKS, Mode::Rust, payload.as_bytes())?;
            assert_eq!(runs(), before, "{command}");
            let unmeasured = format!("{}{}", native.stdout, native.stderr)
                .contains("not measured under the BSD locale");
            assert_eq!(unmeasured, shell_runs == 1, "{command}: {native:?}");
        }
    }
    Ok(())
}

fn shell_answer(project: &Path, script: &Path, payload: &[u8]) -> Result<Answer, Box<dyn Error>> {
    let input = project.join("payload.json");
    fs::write(&input, payload)?;
    let real_bash = ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .ok_or("no bash on the host")?;
    let output = Command::new(real_bash)
        .arg(script)
        .env("NAVORI_HOOK_IMPL", "shell")
        .stdin(fs::File::open(input)?)
        .output()?;
    Ok(Answer {
        code: u8::try_from(output.status.code().ok_or("signal")?)?,
        stdout: String::from_utf8(output.stdout)?,
        stderr: String::from_utf8(output.stderr)?,
    })
}

#[test]
fn an_unmeasured_url_command_gets_the_shells_verdict() -> TestResult {
    if let Some(project) = std::env::var_os(GUARD_CHILD) {
        return guard_child(Path::new(&project));
    }
    let scratch = Scratch::new()?;
    let project = scratch.0.clone();
    let rendered = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../.claude/hooks/{GUARD}.sh")),
    )?;
    let body = match rendered.split_once('\n') {
        Some((first, body)) if first.starts_with("# navori:native-hook ") => body,
        _ => rendered.as_str(),
    };
    let script = signed_script(&project, GUARD, body)?;
    let (path, _marker) = fake_mac_path(&project, &script)?;
    let output = Command::new(std::env::current_exe()?)
        .args(["--exact", GUARD_CHILD_TEST, "--nocapture"])
        .current_dir(&project)
        .env_clear()
        .env("PATH", &path)
        .env(PROBE_EXTRA_MS_VAR, PROBE_EXTRA_MS_CAP.to_string())
        .env("HOME", &project)
        .env("PWD", &project)
        .env("LC_ALL", "C.UTF-8")
        .env("LANGUAGE", "es")
        .env("CLAUDE_PROJECT_DIR", &project)
        .env("NAVORI_PERSONAL_IDS", "dev.fixture@example.test")
        .env(GUARD_CHILD, &project)
        .output()?;
    assert!(
        output.status.success(),
        "child failed: {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    Ok(())
}
