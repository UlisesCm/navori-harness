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
use std::os::unix::fs::PermissionsExt;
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

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

const AUTONOMY_CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

/// A checkout on `feature` with the hook rendered by the built binary. `PATH` carries a `bash`
/// that records the shadow lane's child (the hook script under `NAVORI_HOOK_IMPL=shell`) and a
/// `navori-rust` that records the arguments and exit status of the native runtime.
struct Rendered {
    temp: Temp,
}

impl Rendered {
    fn new() -> Result<Self, Box<dyn Error>> {
        let temp = Temp::new()?;
        let (project, stubs) = (temp.0.join("project"), temp.0.join("stubs"));
        fs::create_dir_all(&project)?;
        fs::create_dir_all(&stubs)?;
        fs::write(project.join("navori.config.json"), AUTONOMY_CONFIG)?;
        let world = Self { temp };
        world.git(&["init", "-q", "-b", "feature"])?;
        world.git(&["remote", "add", "origin", "git@github.com:acme/app.git"])?;
        let out = Command::new(BIN)
            .args(["render", "--apply", "--cwd"])
            .arg(&project)
            .env("HOME", &world.temp.0)
            .output()?;
        assert!(
            out.status.success(),
            "render: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let bash = locate("bash")?;
        world.stub(
            "bash",
            &format!(
                "#!/bin/sh\ncase \"$1\" in */autonomy-guard.sh) [ \"${{NAVORI_HOOK_IMPL:-}}\" = shell ] && : >'{}' ;; esac\nexec '{}' \"$@\"\n",
                world.temp.0.join("shell-lane").display(),
                bash.display()
            ),
        )?;
        world.stub(
            "navori-rust",
            &format!(
                "#!/bin/sh\n'{BIN}' \"$@\"\nrc=$?\nprintf '%s %s\\n' \"$rc\" \"$*\" >>'{}'\nexit \"$rc\"\n",
                world.temp.0.join("native-calls").display()
            ),
        )?;
        Ok(world)
    }

    fn git(&self, args: &[&str]) -> TestResult {
        let status = Command::new("git")
            .arg("-C")
            .arg(self.temp.0.join("project"))
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env("HOME", &self.temp.0)
            .status()?;
        assert!(status.success(), "git {args:?}");
        Ok(())
    }

    fn stub(&self, name: &str, body: &str) -> TestResult {
        let path = self.temp.0.join("stubs").join(name);
        fs::write(&path, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    /// Runs the rendered hook as a host does, in `implementation` mode (empty is automatic).
    /// The locale is pinned so that both lanes print the same diagnostics.
    fn run(&self, command: &str, implementation: &str) -> Result<ShellAnswer, Box<dyn Error>> {
        self.run_in("C", command, implementation)
    }

    fn run_in(
        &self,
        locale: &str,
        command: &str,
        implementation: &str,
    ) -> Result<ShellAnswer, Box<dyn Error>> {
        let project = self.temp.0.join("project");
        let path = format!(
            "{}:{}",
            self.temp.0.join("stubs").display(),
            std::env::var("PATH")?
        );
        let payload = serde_json::json!({
            "cwd": project,
            "hook_event_name": "PreToolUse",
            "permission_mode": "default",
            "tool_name": "Bash",
            "tool_input": { "command": command },
        });
        let mut child = Command::new("/bin/bash")
            .arg(project.join(".claude/hooks/autonomy-guard.sh"))
            .current_dir(&project)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &self.temp.0)
            .env("LC_ALL", locale)
            .env("CLAUDE_PROJECT_DIR", &project)
            .env("NAVORI_HOOK_IMPL", implementation)
            .env(PROBE_EXTRA_MS_VAR, PROBE_EXTRA_MS_CAP.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(payload.to_string().as_bytes())?;
        let output = child.wait_with_output()?;
        Ok((
            output.status.code().ok_or("signal")?,
            output.stdout,
            output.stderr,
        ))
    }

    /// Writes the project config with a byte that is not UTF-8 in an unrelated string.
    fn corrupt_config(&self) -> TestResult {
        let mut bytes = AUTONOMY_CONFIG
            .strip_suffix('}')
            .ok_or("object")?
            .as_bytes()
            .to_vec();
        bytes.extend_from_slice(b",\"note\":\"\xff\"}");
        fs::write(self.temp.0.join("project/navori.config.json"), bytes)?;
        Ok(())
    }
}

fn assert_asks(answer: &ShellAnswer, rule: &str) {
    let (code, stdout, stderr) = answer;
    let stdout = String::from_utf8_lossy(stdout);
    let at = format!("{code} {stdout} {}", String::from_utf8_lossy(stderr));
    assert_eq!(*code, 0, "{at}");
    assert!(stdout.contains(&format!("(rule {rule})")), "{rule}: {at}");
}

#[test]
fn native_reads_a_config_that_is_not_utf8() -> TestResult {
    let world = Rendered::new()?;
    world.corrupt_config()?;
    for lane in ["shell", "rust"] {
        assert_asks(&world.run("git push origin dev", lane)?, "push-integration");
    }
    Ok(())
}

#[test]
fn native_reads_a_remote_push_refspec_that_is_not_utf8() -> TestResult {
    let world = Rendered::new()?;
    let config = world.temp.0.join("project/.git/config");
    let mut bytes = fs::read(&config)?;
    bytes.extend_from_slice(b"[remote \"origin\"]\n\tpush = refs/heads/\xff\n");
    fs::write(&config, bytes)?;
    for lane in ["shell", "rust"] {
        assert_asks(&world.run("git push", lane)?, "push-unknown-destination");
    }
    Ok(())
}

#[test]
fn unusual_whitespace_answers_like_the_shell() -> TestResult {
    let world = Rendered::new()?;
    let utf8 = utf8_available(&[
        ("PATH".into(), std::env::var_os("PATH").ok_or("PATH")?),
        ("LC_ALL".into(), "en_US.UTF-8".into()),
    ])?;
    assert!(
        utf8 || std::env::var_os("CI").is_none(),
        "CI needs en_US.UTF-8"
    );
    let locales = if utf8 {
        &["C", "en_US.UTF-8"][..]
    } else {
        &["C"]
    };
    for branch in ["main", "dev"] {
        world.git(&["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")])?;
        for locale in locales {
            for blank in ["\u{b}", "\u{c}", "\r", "\u{a0}", "\u{2003}"] {
                for command in [
                    format!("git push{blank} origin x"),
                    format!("git{blank}push origin x"),
                    format!("git -c push.default=matching push{blank}origin"),
                    format!("git push{blank} -c remote.origin.push=x"),
                    format!("git push{blank}-c remote.origin.push=x"),
                ] {
                    assert_eq!(
                        world.run_in(locale, &command, "rust")?,
                        world.run_in(locale, &command, "shell")?,
                        "{branch} {locale} {command:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_non_utf8_origin_stays_another_repo() -> TestResult {
    let world = Rendered::new()?;
    let config = world.temp.0.join("project/.git/config");
    let mut bytes = fs::read(&config)?;
    bytes.extend_from_slice(b"[remote \"origin\"]\n\turl = git@github.com:acme/app\xff\n");
    let bytes = without_line(&bytes, b"\turl = git@github.com:acme/app.git");
    fs::write(&config, bytes)?;
    for lane in ["shell", "rust"] {
        assert_asks(
            &world.run("gh issue edit 1 -R acme/app\u{fffd}", lane)?,
            "other-repo",
        );
    }
    Ok(())
}

/// The upstream names the remote of an implicit push: its bytes pick `remote.<name>.push`.
#[test]
fn a_non_utf8_upstream_remote_keeps_its_push_refspec() -> TestResult {
    let world = Rendered::new()?;
    let git_dir = world.temp.0.join("project/.git");
    let mut config = fs::read(git_dir.join("config"))?;
    config.extend_from_slice(
        b"[remote \"o\xff\"]\n\turl = x\n\tfetch = +refs/heads/*:refs/remotes/o\xff/*\n\tpush = HEAD:main\n\
          [branch \"feature\"]\n\tremote = o\xff\n\tmerge = refs/heads/x\n",
    );
    fs::write(git_dir.join("config"), config)?;
    // Packed, because some file systems refuse the name as a loose ref.
    let sha = "1111111111111111111111111111111111111111";
    let mut packed = format!("{sha} refs/remotes/o").into_bytes();
    packed.extend_from_slice(b"\xff/x\n");
    fs::write(git_dir.join("packed-refs"), packed)?;
    for lane in ["shell", "rust"] {
        assert_asks(&world.run("git push", lane)?, "push-unknown-destination");
    }
    Ok(())
}

/// The upstream `o\xff` and a remote spelled with U+FFFD print alike once decoded: a name typed
/// in the command is looked up as typed, the upstream's by its bytes.
#[test]
fn a_typed_remote_is_not_read_as_the_non_utf8_upstream() -> TestResult {
    let world = Rendered::new()?;
    let git_dir = world.temp.0.join("project/.git");
    let mut config = fs::read(git_dir.join("config"))?;
    config.extend_from_slice(
        b"[remote \"o\xff\"]\n\turl = x\n\tfetch = +refs/heads/*:refs/remotes/o\xff/*\n\
          [branch \"feature\"]\n\tremote = o\xff\n\tmerge = refs/heads/x\n",
    );
    config.extend_from_slice("[remote \"o\u{fffd}\"]\n\turl = y\n\tpush = HEAD:main\n".as_bytes());
    fs::write(git_dir.join("config"), config)?;
    let sha = "1111111111111111111111111111111111111111";
    let mut packed = format!("{sha} refs/remotes/o").into_bytes();
    packed.extend_from_slice(b"\xff/x\n");
    fs::write(git_dir.join("packed-refs"), packed)?;

    let typed = world.run("git push o\u{fffd}", "shell")?;
    assert_asks(&typed, "push-unknown-destination");
    assert_eq!(world.run("git push o\u{fffd}", "rust")?, typed);

    let bare = world.run("git push", "shell")?;
    assert_eq!(bare, (0, Vec::new(), Vec::new()));
    assert_eq!(world.run("git push", "rust")?, bare);
    Ok(())
}

fn without_line(bytes: &[u8], line: &[u8]) -> Vec<u8> {
    bytes
        .split(|byte| *byte == b'\n')
        .filter(|found| *found != line)
        .collect::<Vec<_>>()
        .join(&b'\n')
}

#[test]
fn active_guard_decides_natively() -> TestResult {
    let world = Rendered::new()?;
    world.corrupt_config()?;
    assert_asks(&world.run("git push origin dev", "")?, "push-integration");
    let (code, _, stderr) = world.run("git push origin main", "")?;
    assert_eq!(code, 2, "{}", String::from_utf8_lossy(&stderr));

    assert!(
        !world.temp.0.join("shell-lane").exists(),
        "the shell lane ran: the hook is in shadow"
    );
    let calls = fs::read_to_string(world.temp.0.join("native-calls"))?;
    assert_eq!(calls.lines().count(), 2, "{calls}");
    for call in calls.lines() {
        // Exit 3 is a deferral: the shell body would have answered.
        assert!(call.starts_with("0 ") || call.starts_with("2 "), "{call}");
        assert!(!call.contains("--shadow"), "{call}");
    }
    Ok(())
}
