//! Byte-wise `read` over external text (#1699, #1776): Bash 5.2's `read` swallows the delimiter
//! (a newline, or the NUL of `-d ''`) that follows an incomplete UTF-8 sequence in a multibyte
//! locale, so two lines or two fields became one. Every `read` over external text runs under
//! `LC_ALL=C`; these tests run the real partials and the real guard in `C.UTF-8` with a raw
//! `\351` byte and expect what Bash 3.2 and 5.3 answer. Each expectation is written down and is
//! independent of the Bash version: the CI `bash-52` job proves it on 5.2.
#![cfg(unix)]

use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

const LOCALE: &str = "C.UTF-8";

fn hooks() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/hooks")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir = fs::canonicalize(std::env::temp_dir())?
            .join(format!("navori-b52-{tag}-{}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn locate(tool: &str) -> Result<String, Box<dyn Error>> {
    let output = Command::new("/bin/sh")
        .args(["-c", "command -v \"$1\"", "lookup", tool])
        .output()?;
    let path = String::from_utf8(output.stdout)?.trim().to_owned();
    if path.is_empty() {
        return Err(format!("the test needs {tool}").into());
    }
    Ok(path)
}

/// Run `script` (`$1` is the partials directory, `$2` the optional raw argument) under
/// `set -euo pipefail` in `C.UTF-8`; returns its stdout.
fn run_partial(script: &str, argument: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let output = Command::new(locate("bash")?)
        .args(["-c", script, "b52"])
        .arg(hooks().join("_partials"))
        .arg(OsStr::from_bytes(argument))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", LOCALE)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "the shell exited with {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(output.stdout)
}

const SKELETON: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
cmd=$2
navori_inert_skeleton
printf '%s' "$skeleton"
"#;

#[test]
fn a_heredoc_body_ending_in_an_incomplete_sequence_does_not_hide_the_next_command() -> TestResult {
    let cmd = b"cat <<'EOF'\nbody\xe9\nEOF\nrm -rf /tmp/x";
    let skeleton = run_partial(SKELETON, cmd)?;
    let text = String::from_utf8_lossy(&skeleton);
    assert!(
        text.contains("rm -rf /tmp/x"),
        "the skeleton lost the command after the heredoc: {text:?}"
    );
    Ok(())
}

const FIELDS: &str = r#"
set -euo pipefail
source "$1/extract-cmd.sh"
ok=0
_payload_fields_read a b < <(printf 'a\351\0b\0END\0') || ok=$?
printf '%s|%s|%s' "$ok" "$(printf '%s' "$a" | od -An -tx1 | tr -d ' \n')" "$b"
"#;

#[test]
fn the_end_sentinel_survives_a_field_ending_in_an_incomplete_sequence() -> TestResult {
    // rc 0, `a` is the three bytes `a\351` (61 e9), `b` is `b`: both fields and the sentinel.
    let out = run_partial(FIELDS, b"")?;
    assert_eq!(String::from_utf8(out)?, "0|61e9|b");
    Ok(())
}

const TRIGGERS: &str = r#"
set -euo pipefail
TRIGGER_RE='^git[[:space:]]+commit([[:space:]]|$)'
TRIGGER_TOKENS=$'caf\351 commit'
source "$1/gate-trigger.sh"
navori_count_triggers $'echo x\351; git commit'
tok=0
has_trigger_token 'git commit' || tok=$?
printf '%s|%s' "$navori_trigger_hits" "$tok"
"#;

#[test]
fn the_trigger_gate_counts_a_segment_after_an_incomplete_sequence() -> TestResult {
    // One segment is a gated `git commit` (the one after `echo x\351`), and the token `commit`
    // is found after the token `caf\351`: hits 1, has_trigger_token 0.
    let out = run_partial(TRIGGERS, b"")?;
    assert_eq!(String::from_utf8(out)?, "1|0");
    Ok(())
}

const EXTERNAL: &str = r#"
set -euo pipefail
block() { exit 1; }
source "$1/inert-skeleton.sh"
source "$1/pii-egress.sh"
source "$1/pii-egress-bash.sh"
rc=0
_pii_external $'curl https://api.example.test/x\351 http://localhost/y' || rc=$?
printf '%s' "$rc"
"#;

#[test]
fn the_pii_external_scan_sees_the_url_after_an_incomplete_sequence() -> TestResult {
    // The first URL is external: `_pii_external` returns 0 whatever the Bash version.
    let out = run_partial(EXTERNAL, b"")?;
    assert_eq!(String::from_utf8(out)?, "0");
    Ok(())
}

/// The guard's source with the `# navori:include` lines expanded and its four placeholders
/// filled, as `navori render` does for a script with no engine-specific value. `pi_rules` is the
/// `nv_pi_rules` literal (`-` outside Pi).
fn render_guard(pi_rules: &str) -> Result<String, Box<dyn Error>> {
    let source = fs::read_to_string(hooks().join("guard-destructive.sh"))?;
    let mut out = String::new();
    for line in source.lines() {
        match line.trim().strip_prefix("# navori:include ") {
            Some(name) => {
                out.push_str(&fs::read_to_string(
                    hooks()
                        .join("_partials")
                        .join(format!("{}.sh", name.trim())),
                )?);
                out.push('\n');
            }
            None => {
                let line = line
                    .replace("{{shq:branchBase}}", "'main'")
                    .replace("{{shq:piPermissionRules}}", pi_rules)
                    .replace("{{shq:navoriOwnedPaths}}", "'-'")
                    .replace("{{navori.progressGuardLane}}", "0");
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    Ok(out)
}

/// Run the rendered guard at `script` with a `PATH` that holds no `jq` and no `node`: the `sed`
/// extraction hands the raw bytes to the loops. Returns the exit status, stdout and stderr.
fn run_guard(
    scratch: &Path,
    script: &Path,
    cwd: &Path,
    payload: &[u8],
) -> Result<(i32, String, String), Box<dyn Error>> {
    let bin = scratch.join("bin");
    if !bin.exists() {
        fs::create_dir_all(&bin)?;
        for tool in [
            "awk", "bash", "cat", "date", "dirname", "env", "git", "grep", "head", "id", "locale",
            "ls", "mkdir", "mv", "rm", "touch", "uname", "wc", "od",
        ] {
            std::os::unix::fs::symlink(locate(tool)?, bin.join(tool))?;
        }
        // BSD `sed` and `tr` (macOS) stop at an invalid byte in a UTF-8 locale (#1874, out of scope);
        // the loops are the ones under test, so these two read bytes on every host.
        for tool in ["sed", "tr"] {
            install_executable(
                &bin.join(tool),
                &format!("#!/bin/sh\nLC_ALL=C exec {} \"$@\"\n", locate(tool)?),
            )?;
        }
    }
    let home = scratch.join("home");
    fs::create_dir_all(&home)?;
    let mut child = Command::new(locate("bash")?)
        .arg(script)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", &home)
        .env("PWD", cwd)
        .env("LC_ALL", LOCALE)
        .env("CLAUDE_PROJECT_DIR", cwd)
        .env("NAVORI_AUDITS_ROOT", home.join("no-audits"))
        .env("NAVORI_HOOK_IMPL", "shell")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("stdin")?.write_all(payload)?;
    let output = child.wait_with_output()?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// Install `body` at `path` as an executable that this process never held open for writing
/// (`/bin/cp` writes it in its own process): parallel tests fork, and a write descriptor open
/// here at that moment would make the exec fail with ETXTBSY.
fn install_executable(path: &Path, body: &str) -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let staged = path.with_extension("staged");
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    fs::remove_file(&staged)?;
    if !status.success() {
        return Err(format!("cp exited with {status}").into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn payload(cwd: &Path, command: &[u8]) -> Vec<u8> {
    let mut bytes = format!(
        r#"{{"cwd":"{}","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{{"command":""#,
        cwd.display()
    )
    .into_bytes();
    bytes.extend_from_slice(command);
    bytes.extend_from_slice(br#""}}"#);
    bytes
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(format!("git {args:?} failed").into());
    }
    Ok(())
}

/// What the guard says for a command that is not valid UTF-8 (#1874), as native `safe_failure`.
const NOT_UTF8: &str = "command is not valid UTF-8";

#[test]
fn the_pi_deny_rules_see_the_segment_after_a_multibyte_character_and_refuse_invalid_bytes()
-> TestResult {
    let scratch = Scratch::new("pi")?;
    let project = scratch.0.join("project");
    let script = project.join(".pi/navori/hooks/guard-destructive.sh");
    fs::create_dir_all(script.parent().ok_or("hooks")?)?;
    fs::write(&script, render_guard("'deny rm -rf /tmp/x'")?)?;
    // Valid UTF-8 (`é`): the second segment is denied by the shared rule.
    let (status, _, why) = run_guard(
        &scratch.0,
        &script,
        &project,
        &payload(&project, "echo xé; rm -rf /tmp/x".as_bytes()),
    )?;
    assert_eq!(status, 2, "the Pi deny rule did not see the segment: {why}");
    assert!(
        why.contains("shared permission deny rule"),
        "not the rule: {why}"
    );
    // Control: the same payload without the rule is allowed (the deny came from the rule).
    let (control, _, _) = run_guard(
        &scratch.0,
        &script,
        &project,
        &payload(&project, "echo xé; echo y".as_bytes()),
    )?;
    assert_eq!(control, 0);
    // An incomplete sequence is never evaluated: Pi exits 2 with the reason, even for `echo`.
    let (invalid, stdout, why) = run_guard(
        &scratch.0,
        &script,
        &project,
        &payload(&project, b"echo x\xe9; echo y"),
    )?;
    assert_eq!(invalid, 2, "{why}");
    assert_eq!(stdout, "");
    assert!(why.contains(NOT_UTF8), "{why}");
    Ok(())
}

#[test]
fn the_discard_rule_sees_the_segment_after_a_multibyte_character_and_invalid_bytes_ask()
-> TestResult {
    let scratch = Scratch::new("discard")?;
    let project = scratch.0.join("project");
    let script = project.join(".claude/hooks/guard-destructive.sh");
    fs::create_dir_all(script.parent().ok_or("hooks")?)?;
    fs::write(&script, render_guard("'-'")?)?;
    git(&project, &["init", "-q"])?;
    fs::write(project.join("work.txt"), "one\n")?;
    git(&project, &["add", "work.txt"])?;
    git(&project, &["commit", "-q", "-m", "init"])?;
    fs::write(project.join("work.txt"), "two\n")?;
    // `git reset --hard` in a dirty repository discards work: denied, after a multibyte
    // character (valid UTF-8) as well as plain.
    for command in ["echo xé; git reset --hard", "git reset --hard"] {
        let (status, _, why) = run_guard(
            &scratch.0,
            &script,
            &project,
            &payload(&project, command.as_bytes()),
        )?;
        assert_eq!(status, 2, "{command:?}: {why}");
    }
    // Invalid bytes are not evaluated: Claude asks with the native JSON and exits 0.
    let (status, stdout, why) = run_guard(
        &scratch.0,
        &script,
        &project,
        &payload(&project, b"echo x\xe9; git reset --hard"),
    )?;
    assert_eq!(status, 0, "{why}");
    assert!(stdout.contains(r#""permissionDecision":"ask""#), "{stdout}");
    assert!(stdout.contains(NOT_UTF8), "{stdout}");
    Ok(())
}
