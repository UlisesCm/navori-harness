//! Spec 0060 T14 (R70, R72): comment-draft-confirm and pr-publisher-confirm against the shell's
//! recorded verdicts. Policy parity only: registration and shadow run elsewhere; the end-to-end
//! replay of every corpus case through the binary is `hook-verdict-replay --impl rust`.
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use navori_hooks::hooks::{comment_draft_confirm, pr_publisher_confirm};
use navori_hooks::runner::{Engine, Evaluation, Failure, Verdict};
use navori_hooks::shell::Locale;
use navori_hooks::shell::capture::{CaptureContext, ShellDialect};
use navori_hooks::shell::draft_body::DraftHost;
use navori_hooks::shell::payload::{Extractor, Profile};
use serde_json::Value;

type TestResult = Result<(), Box<dyn Error>>;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The real asset with its include partials expanded.
fn expanded(name: &str) -> Result<String, Box<dyn Error>> {
    let hooks = repo().join("packages/core/core-assets/hooks");
    let mut out = String::new();
    for line in fs::read_to_string(hooks.join(name))?.lines() {
        // An include may sit indented inside a `case` arm (the Pi arm of pr-publisher-confirm).
        if let Some(partial) = line.trim_start().strip_prefix("# navori:include ") {
            out.push_str(&fs::read_to_string(
                hooks.join("_partials").join(format!("{partial}.sh")),
            )?);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok(out)
}

/// This machine's files and tools, from the process directory.
struct ToolHost;

impl ToolHost {
    fn run(program: &str, args: &[&str], input: &[u8]) -> Option<(i32, Vec<u8>)> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdin = child.stdin.take()?;
        let _ = stdin.write_all(input);
        drop(stdin);
        let out = child.wait_with_output().ok()?;
        Some((out.status.code().unwrap_or(128), out.stdout))
    }
}

impl DraftHost for ToolHost {
    fn read_head(&self, path: &str) -> Option<Vec<u8>> {
        if !Path::new(path).is_file() {
            return None;
        }
        let mut bytes = fs::read(path).ok()?;
        bytes.truncate(200_000);
        Some(bytes)
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
        Ok(Self::run(program, args, &[])
            .map(|(_, out)| out)
            .unwrap_or_default())
    }
}

impl pr_publisher_confirm::Host for ToolHost {
    fn current_branch(&self, _dir: Option<&str>) -> Option<String> {
        None
    }

    fn on_path(&self, name: &str) -> bool {
        Command::new("/bin/sh")
            .args(["-c", "command -v \"$1\" >/dev/null", "probe", name])
            .status()
            .is_ok_and(|status| status.success())
    }

    fn worktree_dir(&self, _path: &str) -> Option<String> {
        None
    }

    fn full_green(&self, _dir: Option<&str>) -> bool {
        false
    }

    fn fast_green(&self, _dir: Option<&str>) -> bool {
        false
    }

    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        Ok(match Self::run("node", &["-e", program], payload) {
            Some((0, out)) => Some(out),
            _ => None,
        })
    }
}

fn code(verdict: Verdict) -> u64 {
    match verdict {
        Verdict::Permit => 0,
        Verdict::Error => 1,
        Verdict::Block => 2,
    }
}

fn engine(case: &Value) -> Engine {
    match case["engine"].as_str() {
        Some("codex") => Engine::Codex,
        Some("pi") => Engine::Pi,
        _ => Engine::Claude,
    }
}

/// Compare one evaluation with the case's recorded `off` verdict.
fn check(case: &Value, actual: &Evaluation, label: &str) {
    let off = &case["expected"]["off"];
    assert_eq!(
        Some(code(actual.verdict)),
        off["status"].as_u64(),
        "{label}"
    );
    assert_eq!(
        String::from_utf8_lossy(&actual.stdout),
        off["stdout"].as_str().unwrap_or_default(),
        "{label}"
    );
    assert_eq!(
        String::from_utf8_lossy(&actual.stderr),
        off["stderr"].as_str().unwrap_or_default(),
        "{label}"
    );
}

/// The Codex reason `navori codex approval request` answers with. A case that recorded it ran with
/// a `navori` on the recorder's PATH, a tool this machine may not have (CI has none).
const APPROVAL_ROUTE: &str = "[navori] PR create remains pending";

/// Corpus cases that run with this machine's own tools: no narrowed PATH, no fixture and no
/// recorded `navori` approval (those replace or need a tool and run end to end in the native
/// replay).
fn cases(hook: &str) -> Result<Vec<Value>, Box<dyn Error>> {
    let text = fs::read_to_string(repo().join(format!(
        "packages/cli/src/__tests__/fixtures/hook-verdict-corpus/{hook}.sh.jsonl"
    )))?;
    let mut out = Vec::new();
    for line in text.lines() {
        let case: Value = serde_json::from_str(line)?;
        let approval = case["expected"]["off"]["stdout"]
            .as_str()
            .is_some_and(|out| out.contains(APPROVAL_ROUTE));
        if case["envDelta"].get("PATH").is_none() && case.get("fixture").is_none() && !approval {
            out.push(case);
        }
    }
    Ok(out)
}

// Covers: R70, R72
#[test]
fn comment_draft_confirm_reproduces_the_recorded_verdicts() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/comment-draft-confirm.sh");
    let source = expanded("comment-draft-confirm.sh")?;
    let rendered = comment_draft_confirm::Rendered::from_script(&source)?;
    let cases = cases("comment-draft-confirm")?;
    for (index, case) in cases.iter().enumerate() {
        let context = comment_draft_confirm::Context {
            engine: engine(case),
            profile: Profile::default(),
            capture: CaptureContext {
                shell: ShellDialect::Bash5,
                script: &script,
                input_line: 0,
            },
            rendered: rendered.clone(),
        };
        let input = case["input"].as_str().ok_or("input")?;
        let actual = comment_draft_confirm::evaluate(input.as_bytes(), &context, &ToolHost)?;
        check(case, &actual, &format!("case {}", index + 1));
    }
    assert!(cases.len() >= 80, "corpus shrank to {}", cases.len());
    Ok(())
}

// Covers: R70, R72
#[test]
fn pr_publisher_confirm_reproduces_the_recorded_verdicts() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let source = expanded("pr-publisher-confirm.sh")?;
    let rendered = pr_publisher_confirm::Rendered::from_script(&source)?;
    let cases = cases("pr-publisher-confirm")?;
    for (index, case) in cases.iter().enumerate() {
        let context = pr_publisher_confirm::Context {
            engine: engine(case),
            profile: Profile::default(),
            capture: CaptureContext {
                shell: ShellDialect::Bash5,
                script: &script,
                input_line: 0,
            },
            rendered: rendered.clone(),
        };
        let input = case["input"].as_str().ok_or("input")?;
        let actual = pr_publisher_confirm::evaluate(input.as_bytes(), &context, &ToolHost)?;
        check(case, &actual, &format!("case {}", index + 1));
    }
    assert!(cases.len() >= 30, "corpus shrank to {}", cases.len());
    Ok(())
}

/// #1896: in the C locale the sed lane reads raw bytes; `\xf0\x9f\x98` keeps its length through
/// lossy decoding, so a command that ends in it is refused only by validity on the raw bytes.
/// `ToolHost` with a fixed answer for the full-gate probe.
struct GateHost(bool);

impl DraftHost for GateHost {
    fn read_head(&self, path: &str) -> Option<Vec<u8>> {
        ToolHost.read_head(path)
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
        ToolHost.output(program, args)
    }
}

impl pr_publisher_confirm::Host for GateHost {
    fn current_branch(&self, _dir: Option<&str>) -> Option<String> {
        None
    }

    fn on_path(&self, name: &str) -> bool {
        ToolHost.on_path(name)
    }

    fn worktree_dir(&self, _path: &str) -> Option<String> {
        None
    }

    fn full_green(&self, _dir: Option<&str>) -> bool {
        self.0
    }

    fn fast_green(&self, _dir: Option<&str>) -> bool {
        false
    }

    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        ToolHost.request_approval(program, payload)
    }
}

// Covers: spec 0075 R10. Claude arm: a main session passes on a green full gate; a miss asks where
// the host shows a prompt and refuses where it does not; a subagent always asks.
#[test]
fn claude_asks_or_passes_by_the_full_gate_green() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let rendered =
        pr_publisher_confirm::Rendered::from_script(&expanded("pr-publisher-confirm.sh")?)?;
    let context = pr_publisher_confirm::Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
    };
    let payload = |mode: &str, agent: bool| {
        let mode = if mode.is_empty() {
            String::new()
        } else {
            format!(r#""permission_mode":"{mode}","#)
        };
        let agent = if agent { r#""agent_id":"a1","# } else { "" };
        format!(
            r#"{{{mode}{agent}"tool_name":"Bash","tool_input":{{"command":"gh pr create --title x"}}}}"#
        )
    };
    let run = |green: bool, mode: &str, agent: bool| {
        pr_publisher_confirm::evaluate(payload(mode, agent).as_bytes(), &context, &GateHost(green))
    };
    // Main session + green: no output, allowed.
    let hit = run(true, "default", false)?;
    assert!(hit.stdout.is_empty() && hit.stderr.is_empty());
    assert_eq!(hit.verdict, Verdict::Permit);
    // Miss, and a subagent even with a green: ask, naming the gate and the command.
    for (green, agent) in [(false, false), (true, true), (false, true)] {
        for mode in ["default", "acceptEdits", "auto"] {
            let out = run(green, mode, agent)?;
            let text = String::from_utf8(out.stdout)?;
            assert_eq!(out.verdict, Verdict::Permit, "{mode}");
            assert!(text.contains(r#""permissionDecision":"ask""#), "{text}");
            let names = if agent {
                "subagent"
            } else {
                "navori gate full"
            };
            assert!(text.contains(names), "{text}");
        }
    }
    // A mode that cannot show the prompt never lets a missing green through.
    for mode in ["", "bypassPermissions", "dontAsk", "plan", "x"] {
        for (green, agent) in [(false, false), (true, true)] {
            let out = run(green, mode, agent)?;
            assert_eq!(out.verdict, Verdict::Block, "{mode:?}");
            assert!(out.stdout.is_empty());
            let names = if agent {
                "subagent"
            } else {
                "navori gate full"
            };
            assert!(String::from_utf8(out.stderr)?.contains(names));
        }
    }
    // A green still passes in those modes (the main session never needed a prompt).
    assert_eq!(run(true, "plan", false)?.verdict, Verdict::Permit);
    Ok(())
}

// Covers: spec 0075 R10. An explicit `--head`/`-H` publishes bytes the local tree does not describe:
// a green never covers it, however it is spelled.
#[test]
fn claude_asks_on_an_explicit_head_even_with_a_green() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let rendered =
        pr_publisher_confirm::Rendered::from_script(&expanded("pr-publisher-confirm.sh")?)?;
    let context = pr_publisher_confirm::Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
    };
    let run = |command: &str| {
        let payload = format!(
            r#"{{"permission_mode":"default","tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#
        );
        pr_publisher_confirm::evaluate(payload.as_bytes(), &context, &GateHost(true))
    };
    for command in [
        "gh pr create --head other --title x",
        "gh pr create --head=other",
        "gh pr create -H other",
        "gh pr create -Hother",
        "gh pr create -dH other",
        "gh pr create --title x --head",
    ] {
        let out = run(command)?;
        let text = String::from_utf8(out.stdout)?;
        assert!(
            text.contains(r#""permissionDecision":"ask""#),
            "{command}: {text}"
        );
    }
    for command in ["gh pr create --title x", "gh pr create --title headers"] {
        let out = run(command)?;
        assert!(out.stdout.is_empty(), "{command}");
    }
    Ok(())
}

fn truncated_command() -> Vec<u8> {
    let mut raw = br#"{"tool_name":"Bash","tool_input":{"command":"gh pr create --title "#.to_vec();
    raw.extend_from_slice(b"\xf0\x9f\x98");
    raw.extend_from_slice(br#""}}"#);
    raw
}

const C_SED: Profile = Profile {
    extractor: Extractor::Sed,
    locale: Locale::C,
};

#[test]
fn comment_draft_confirm_refuses_a_truncated_four_byte_command_in_the_c_locale() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/comment-draft-confirm.sh");
    let rendered =
        comment_draft_confirm::Rendered::from_script(&expanded("comment-draft-confirm.sh")?)?;
    let context = comment_draft_confirm::Context {
        engine: Engine::Claude,
        profile: C_SED,
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
    };
    let result = comment_draft_confirm::evaluate(&truncated_command(), &context, &ToolHost);
    assert!(
        matches!(&result, Err(failure) if failure.0 == "command is not valid UTF-8"),
        "not refused"
    );
    Ok(())
}

#[test]
fn pr_publisher_confirm_refuses_a_truncated_four_byte_command_in_the_c_locale() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let rendered =
        pr_publisher_confirm::Rendered::from_script(&expanded("pr-publisher-confirm.sh")?)?;
    let context = pr_publisher_confirm::Context {
        engine: Engine::Claude,
        profile: C_SED,
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
    };
    let result = pr_publisher_confirm::evaluate(&truncated_command(), &context, &ToolHost);
    assert!(
        matches!(&result, Err(failure) if failure.0 == "a payload field is not valid UTF-8"),
        "not refused"
    );
    Ok(())
}

/// A hook's observable answer: exit status, stdout and stderr.
type Answer = (i32, Vec<u8>, Vec<u8>);

/// What `runner::run` answers for `result`: a failure becomes `safe_failure`, as in production.
fn answer(result: Result<Evaluation, Failure>, engine: Engine, hook: &str) -> Answer {
    match result {
        Ok(evaluation) => (
            i32::try_from(code(evaluation.verdict)).unwrap_or(-1),
            evaluation.stdout,
            evaluation.stderr,
        ),
        Err(failure) => {
            let response = navori_hooks::runner::run(
                navori_hooks::runner::Context {
                    engine,
                    hook,
                    gating: true,
                },
                &mut &br#"{"permission_mode":"default"}"#[..],
                || Ok(true),
                |_| Err(failure),
            );
            (
                i32::from(response.code()),
                response.stdout().to_vec(),
                response.stderr().to_vec(),
            )
        }
    }
}

/// The rendered copy of `hook` under `hook_dir`, run without jq or node (the sed lane).
fn shell_sed_lane(
    hook: &str,
    hook_dir: &str,
    payload: &[u8],
    lc_all: &str,
    project: &Path,
) -> Result<Answer, Box<dyn Error>> {
    let source = fs::read(repo().join(format!(".claude/hooks/{hook}.sh")))?;
    let script = project.join(hook_dir).join(format!("{hook}.sh"));
    fs::create_dir_all(script.parent().ok_or("hooks dir")?)?;
    fs::write(&script, source)?;
    let bin = project.join("bin");
    if !bin.exists() {
        fs::create_dir_all(&bin)?;
        for tool in [
            "awk", "cat", "cut", "date", "dirname", "env", "git", "grep", "head", "id", "ls",
            "mkdir", "mv", "rm", "sed", "tail", "touch", "tr", "uname", "wc",
        ] {
            let located = Command::new("/bin/sh")
                .args(["-c", "command -v \"$1\"", "lookup", tool])
                .output()?;
            let path = String::from_utf8(located.stdout)?.trim().to_owned();
            if !path.is_empty() {
                std::os::unix::fs::symlink(path, bin.join(tool))?;
            }
        }
    }
    let mut child = Command::new("/bin/bash")
        .arg(&script)
        .current_dir(project)
        .env_clear()
        .env("PATH", &bin)
        .env("HOME", project)
        .env("PWD", project)
        .env("LC_ALL", lc_all)
        .env("CLAUDE_PROJECT_DIR", project)
        .env("NAVORI_AUDITS_ROOT", project.join("no-audits"))
        .env("NAVORI_HOOK_IMPL", "shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("stdin")?.write_all(payload)?;
    let out = child.wait_with_output()?;
    Ok((out.status.code().unwrap_or(-1), out.stdout, out.stderr))
}

/// A scratch directory per call, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, Box<dyn Error>> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "navori-publish-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path.canonicalize()?))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Payloads for a publish hook whose trigger word is `word`: the sed lane's residue, decoded
/// escapes, absent values and raw 0xff bytes.
fn sed_lane_payloads(word: &str) -> Vec<Vec<u8>> {
    let call = |command: &str, mode: &str| {
        let mode = if mode.is_empty() {
            String::new()
        } else {
            format!(r#""permission_mode":"{mode}","#)
        };
        format!(r#"{{{mode}"tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#)
            .into_bytes()
    };
    let mut cases = Vec::new();
    for mode in [
        "",
        "default",
        "acceptEdits",
        "auto",
        "bypassPermissions",
        "dontAsk",
        "plan",
        "x",
    ] {
        cases.push(call(&format!("{word} x\\u001b"), mode));
    }
    // Decoded escapes and an absent or empty command keep their verdicts.
    cases.push(call(&format!("echo \\\"{word}\\\""), "default"));
    cases.push(call(&format!("echo a\\n{word} x"), "default"));
    cases.push(call("", "default"));
    cases.push(format!(r#"{{"tool_name":"Bash","tool_input":{{}},"note":"{word}"}}"#).into_bytes());
    // A raw 0xff in the command and on an earlier line.
    for (before, after) in [
        (
            format!(r#"{{"tool_name":"Bash","tool_input":{{"command":"{word} "#),
            r#""}}"#.to_owned(),
        ),
        (
            r#"{"description":""#.to_owned(),
            format!("\",\n\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"{word} x\"}}}}"),
        ),
    ] {
        let mut bytes = before.into_bytes();
        bytes.push(0xff);
        bytes.extend_from_slice(after.as_bytes());
        cases.push(bytes);
    }
    cases
}

fn utf8_locale() -> (&'static str, Locale) {
    if cfg!(target_os = "macos") {
        ("en_US.UTF-8", Locale::Utf8)
    } else {
        ("C.UTF-8", Locale::GnuUtf8)
    }
}

// Covers: #1895. comment-draft-confirm and pr-publisher-confirm without jq or node, in both
// locales and for each engine's copy: the sed lane's residue (`\u001b`) fails safe by
// `permission_mode`, a raw 0xff in the command is refused, and the shell and the native hook answer
// the same bytes.
#[test]
fn the_sed_lane_fails_safe_like_the_native_hooks() -> TestResult {
    let comment = repo().join("packages/core/core-assets/hooks/comment-draft-confirm.sh");
    let pr = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let comment_rendered =
        comment_draft_confirm::Rendered::from_script(&expanded("comment-draft-confirm.sh")?)?;
    // Same rendered facts in both lanes: the reasons name the PR target.
    let pr_rendered = pr_publisher_confirm::Rendered::from_script(&fs::read_to_string(
        repo().join(".claude/hooks/pr-publisher-confirm.sh"),
    )?)?;
    let mut mismatches = Vec::new();
    for (hook_dir, engine) in [
        (".claude/hooks", Engine::Claude),
        (".codex/hooks", Engine::Codex),
        (".pi/navori/hooks", Engine::Pi),
    ] {
        for (lc_all, locale) in [utf8_locale(), ("C", Locale::C)] {
            let profile = Profile {
                extractor: Extractor::Sed,
                locale,
            };
            for hook in ["comment-draft-confirm", "pr-publisher-confirm"] {
                let word = if hook == "comment-draft-confirm" {
                    "gh pr comment"
                } else {
                    "gh pr create"
                };
                let scratch = Scratch::new()?;
                for payload in sed_lane_payloads(word) {
                    let native = if hook == "comment-draft-confirm" {
                        let context = comment_draft_confirm::Context {
                            engine,
                            profile,
                            capture: CaptureContext {
                                shell: ShellDialect::Bash5,
                                script: &comment,
                                input_line: 0,
                            },
                            rendered: comment_rendered.clone(),
                        };
                        comment_draft_confirm::evaluate(&payload, &context, &ToolHost)
                    } else {
                        let context = pr_publisher_confirm::Context {
                            engine,
                            profile,
                            capture: CaptureContext {
                                shell: ShellDialect::Bash5,
                                script: &pr,
                                input_line: 0,
                            },
                            rendered: pr_rendered.clone(),
                        };
                        pr_publisher_confirm::evaluate(&payload, &context, &ToolHost)
                    };
                    let native = answer(native, engine, hook);
                    let shell = shell_sed_lane(hook, hook_dir, &payload, lc_all, &scratch.0)?;
                    if native != shell {
                        mismatches.push(format!(
                            "{hook} {engine:?} {lc_all} {}\n  shell:  {} {:?} {:?}\n  native: {} {:?} {:?}",
                            String::from_utf8_lossy(&payload),
                            shell.0,
                            String::from_utf8_lossy(&shell.1),
                            String::from_utf8_lossy(&shell.2),
                            native.0,
                            String::from_utf8_lossy(&native.1),
                            String::from_utf8_lossy(&native.2),
                        ));
                    }
                }
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} differ:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    Ok(())
}

// Covers: #1895. The verdicts the differential above must not agree on wrongly: an undecodable
// command asks in `default`, exits 2 in `plan` and for Codex and Pi, in both hooks.
#[test]
fn an_undecodable_command_asks_in_default_and_blocks_in_plan() -> TestResult {
    let comment = repo().join("packages/core/core-assets/hooks/comment-draft-confirm.sh");
    let pr = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let comment_rendered =
        comment_draft_confirm::Rendered::from_script(&expanded("comment-draft-confirm.sh")?)?;
    let pr_rendered =
        pr_publisher_confirm::Rendered::from_script(&expanded("pr-publisher-confirm.sh")?)?;
    let capture = |script| CaptureContext {
        shell: ShellDialect::Bash5,
        script,
        input_line: 0,
    };
    for (hook, word) in [
        ("comment-draft-confirm", "gh pr comment"),
        ("pr-publisher-confirm", "gh pr create"),
    ] {
        let run = |engine: Engine, mode: &str| -> Answer {
            let payload = format!(
                r#"{{"permission_mode":"{mode}","tool_name":"Bash","tool_input":{{"command":"{word} x\u001b"}}}}"#
            );
            let result = if hook == "comment-draft-confirm" {
                comment_draft_confirm::evaluate(
                    payload.as_bytes(),
                    &comment_draft_confirm::Context {
                        engine,
                        profile: C_SED,
                        capture: capture(&comment),
                        rendered: comment_rendered.clone(),
                    },
                    &ToolHost,
                )
            } else {
                pr_publisher_confirm::evaluate(
                    payload.as_bytes(),
                    &pr_publisher_confirm::Context {
                        engine,
                        profile: C_SED,
                        capture: capture(&pr),
                        rendered: pr_rendered.clone(),
                    },
                    &ToolHost,
                )
            };
            answer(result, engine, hook)
        };
        let asked = run(Engine::Claude, "default");
        assert_eq!(asked.0, 0, "{hook}");
        assert!(String::from_utf8_lossy(&asked.1).contains(r#""permissionDecision":"ask""#));
        assert!(String::from_utf8_lossy(&asked.1).contains("tool_input.command could not be read"));
        for mode in ["bypassPermissions", "dontAsk", "plan", ""] {
            let blocked = run(Engine::Claude, mode);
            assert_eq!(
                (blocked.0, blocked.1.is_empty()),
                (2, true),
                "{hook} {mode}"
            );
        }
        assert_eq!(run(Engine::Codex, "default").0, 2, "{hook}");
        assert_eq!(run(Engine::Pi, "default").0, 2, "{hook}");
    }
    Ok(())
}

/// `ToolHost` with a fixed answer for each probe: the full gate and the fast gate.
struct Greens {
    full: bool,
    fast: bool,
}

impl DraftHost for Greens {
    fn read_head(&self, path: &str) -> Option<Vec<u8>> {
        ToolHost.read_head(path)
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
        ToolHost.output(program, args)
    }
}

impl pr_publisher_confirm::Host for Greens {
    fn current_branch(&self, _dir: Option<&str>) -> Option<String> {
        Some("feat/x".to_owned())
    }

    fn on_path(&self, name: &str) -> bool {
        ToolHost.on_path(name)
    }

    fn worktree_dir(&self, path: &str) -> Option<String> {
        matches!(path, "/wt/ok" | "/wt/o k").then(|| "/canon/wt".to_owned())
    }

    fn full_green(&self, _dir: Option<&str>) -> bool {
        self.full
    }

    fn fast_green(&self, _dir: Option<&str>) -> bool {
        self.fast
    }

    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        ToolHost.request_approval(program, payload)
    }
}

/// The script as `navori render` leaves it for a project: the two render-time facts filled in.
fn rendered_for(delivery: &str, target: &str) -> Result<pr_publisher_confirm::Rendered, Failure> {
    let source = expanded("pr-publisher-confirm.sh")
        .map_err(|e| Failure(e.to_string()))?
        .replace("{{shq:autonomy.delivery}}", &format!("'{delivery}'"))
        .replace("{{shq:prTarget}}", &format!("'{target}'"));
    pr_publisher_confirm::Rendered::from_script(&source).map_err(Failure)
}

/// Verdict of one Claude command with a PR creation in it: `allow` (no output), `ask` or `block`.
fn verdict(
    delivery: &str,
    command: &str,
    agent: bool,
    greens: &Greens,
) -> Result<&'static str, Box<dyn Error>> {
    verdict_rendered(rendered_for(delivery, "dev")?, command, agent, greens)
}

/// `verdict` over an already rendered script.
fn verdict_rendered(
    rendered: pr_publisher_confirm::Rendered,
    command: &str,
    agent: bool,
    greens: &dyn pr_publisher_confirm::Host,
) -> Result<&'static str, Box<dyn Error>> {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let context = pr_publisher_confirm::Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
    };
    let agent = if agent { r#""agent_id":"a1","# } else { "" };
    let command = command
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\u{1}', "\\u0001")
        .replace('\u{2}', "\\u0002")
        .replace('\r', "\\r");
    let payload = format!(
        r#"{{"permission_mode":"default",{agent}"tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#
    );
    let out = pr_publisher_confirm::evaluate(payload.as_bytes(), &context, greens)?;
    // A return has an empty stdout too: it must not read as a pass.
    Ok(match out.verdict {
        Verdict::Block if String::from_utf8_lossy(&out.stderr).contains("Nothing ran") => "return",
        Verdict::Block => "block",
        _ if String::from_utf8_lossy(&out.stdout).contains(r#""permissionDecision":"ask""#) => {
            "ask"
        }
        _ => "allow",
    })
}

const FAST: Greens = Greens {
    full: false,
    fast: true,
};

// Covers: spec 0076 R3. At delivery pr or merge a main-session draft into
// the PR target passes on the fast green; the base is explicit and may be spelled `dev`, `"dev"`, `-B dev`.
#[test]
fn a_draft_into_the_pr_target_passes_on_the_fast_green() -> TestResult {
    for delivery in ["pr", "merge"] {
        for command in [
            "gh pr create --draft --base dev --title x",
            "gh pr create --draft --base dev --title \"fix: x\" --body \"y\"",
            "gh pr create -d --base dev --title x",
            "gh pr create --draft=true --base=dev",
            "gh pr create --draft --base \"dev\" --title x",
            "gh pr create -B dev -d",
            "gh pr create --draft -Bdev",
            "git push -u origin HEAD && gh pr create --draft --base dev --title x",
            "git push -u origin HEAD 2>&1 | tail -3 && gh pr create --draft --base dev",
        ] {
            assert_eq!(
                verdict(delivery, command, false, &FAST)?,
                "allow",
                "{delivery}: {command}"
            );
        }
    }
    Ok(())
}

// Covers: spec 0076 R3, R8. Everything else keeps today's rule: another base, a repo or head flag, a
// non-draft, delivery commit, a subagent, a missing fast green, or anything the parse cannot read.
#[test]
fn every_other_gh_pr_create_still_asks() -> TestResult {
    for command in [
        "gh pr create --draft",
        "gh pr create --draft --title x",
        "gh pr create -d",
        "cd ../other && gh pr create --draft --base dev --title x",
        "export GH_REPO=org/other; gh pr create --draft --base dev --title x",
        "GH_REPO=org/other gh pr create --draft --base dev --title x",
        "GIT_DIR=/x gh pr create --draft --base dev --title x",
        "pushd ../o && gh pr create --draft --base dev",
        "set -a; gh pr create --draft --base dev",
        "source ./e.sh && gh pr create --draft --base dev",
        ". ./e.sh; gh pr create --draft --base dev",
        "gh pr create --draft --base main",
        "gh pr create --draft --base",
        "gh pr create --draft --base \"fix: x\"",
        "gh pr create --draft --repo o/r",
        "gh pr create --draft --repo=o/r",
        "gh pr create --draft -R o/r",
        "gh pr create --draft -Ro/r",
        "gh pr create --draft --head x",
        "gh pr create --draft -H x",
        "gh pr create --draft=false",
        "gh pr create --draft --draft=false",
        "gh pr create --title x",
        "gh pr create --title \"x --draft\"",
        "gh pr create --title \"-d\" --body \"--draft\"",
        "gh pr create --title x; echo --draft",
        "gh pr create --draft; gh pr create --base main",
        "gh pr create --draft && gh pr create --repo o/r",
        "echo --draft && gh pr create --title x",
        "gh pr create --draft $(echo -R o/r)",
        "gh pr create --draft `echo -R o/r`",
        "gh pr create --draft --base $B",
        "gh pr create --draft \"unbalanced",
        "gh pr create -dB main",
        "gh pr create -df",
        "env X=1 gh pr create --draft && gh pr create --draft",
    ] {
        assert_ne!(verdict("pr", command, false, &FAST)?, "allow", "{command}");
    }
    let ok = "gh pr create --draft --base dev --title x";
    assert_eq!(verdict("pr", ok, false, &FAST)?, "allow");
    assert_eq!(verdict("commit", ok, false, &FAST)?, "ask");
    assert_eq!(verdict("bogus", ok, false, &FAST)?, "ask");
    assert_eq!(
        verdict("{{shq:autonomy.delivery}}", ok, false, &FAST)?,
        "ask"
    );
    assert_eq!(
        verdict("pr", ok, true, &FAST)?,
        "ask",
        "a subagent always asks"
    );
    let no_fast = Greens {
        full: false,
        fast: false,
    };
    assert_eq!(verdict("pr", ok, false, &no_fast)?, "ask");
    // A non-draft keeps the full-green rule (even at delivery commit); a fast green does not cover it.
    let full = Greens {
        full: true,
        fast: false,
    };
    assert_eq!(
        verdict("commit", "gh pr create --title x", false, &full)?,
        "allow"
    );
    assert_eq!(
        verdict("pr", "gh pr create --title x", false, &FAST)?,
        "return"
    );
    Ok(())
}

/// A host whose only worktree is `/wt/ok` and whose gates are green only when probed there.
struct WorktreeHost;

impl DraftHost for WorktreeHost {
    fn read_head(&self, path: &str) -> Option<Vec<u8>> {
        ToolHost.read_head(path)
    }

    fn output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, Failure> {
        ToolHost.output(program, args)
    }
}

impl pr_publisher_confirm::Host for WorktreeHost {
    fn current_branch(&self, _dir: Option<&str>) -> Option<String> {
        None
    }

    fn on_path(&self, name: &str) -> bool {
        ToolHost.on_path(name)
    }

    fn worktree_dir(&self, path: &str) -> Option<String> {
        (path == "/wt/ok").then(|| "/canon/wt".to_owned())
    }

    fn full_green(&self, dir: Option<&str>) -> bool {
        dir == Some("/canon/wt")
    }

    fn fast_green(&self, dir: Option<&str>) -> bool {
        dir == Some("/canon/wt")
    }

    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure> {
        ToolHost.request_approval(program, payload)
    }
}

// Covers: spec 0082 R5. A first segment `cd <worktree of this repo> &&` passes and probes the gates
// in that directory; any other cd (relative, quoted, expanded, nested, later, unknown) still asks.
#[test]
fn a_leading_cd_to_a_worktree_of_this_repo_passes_and_probes_there() -> TestResult {
    let run = |command: &str, agent: bool| -> Result<&'static str, Box<dyn Error>> {
        verdict_rendered(rendered_for("pr", "dev")?, command, agent, &WorktreeHost)
    };
    for command in [
        "cd /wt/ok && gh pr create --draft --base dev --title x",
        "  cd   /wt/ok  &&gh pr create --draft --base dev",
        "cd /wt/ok&& gh pr create --draft --base dev",
        "cd /wt/ok && gh pr ready",
        "cd /wt/ok && git push -u origin HEAD && gh pr create --draft --base dev",
        "cd /wt/ok && gh pr create --base dev --title x",
        "cd \"/wt/ok\" && gh pr create --draft --base dev",
        "cd '/wt/ok' && gh pr create --draft --base dev",
        "cd /wt/ok; gh pr create --draft --base dev",
        "cd /wt/ok\ngh pr create --draft --base dev",
    ] {
        assert_eq!(run(command, false)?, "allow", "{command}");
        assert_eq!(run(command, true)?, "ask", "subagent: {command}");
    }
    for command in [
        "cd /wt/other && gh pr create --draft --base dev",
        "cd wt/ok && gh pr create --draft --base dev",
        "cd ./wt/ok && gh pr create --draft --base dev",
        "cd /wt/ok/../ok && gh pr create --draft --base dev",
        "cd $HOME && gh pr create --draft --base dev",
        "cd ~/wt && gh pr create --draft --base dev",
        "cd /wt/ok\\ x && gh pr create --draft --base dev",
        "cd - && gh pr create --draft --base dev",
        "cd /wt/ok || gh pr create --draft --base dev",
        "git status && cd /wt/ok && gh pr create --draft --base dev",
        "cd /wt/ok && cd /wt/ok && gh pr create --draft --base dev",
        "cd /wt/ok && cd /x && gh pr ready",
        "cd /wt/ok && cd /x && gh pr create --title x",
    ] {
        assert_eq!(run(command, false)?, "ask", "{command}");
    }
    // A leading cd that is no worktree of this repo is not covered by the hook directory's green.
    let full = Greens {
        full: true,
        fast: true,
    };
    for command in [
        "cd /elsewhere && gh pr create --title x",
        "cd sub && gh pr create --title x",
    ] {
        assert_eq!(verdict("pr", command, false, &full)?, "ask", "{command}");
    }
    assert_eq!(
        verdict("pr", "gh pr create --base dev --title x", false, &full)?,
        "allow"
    );
    Ok(())
}

// Covers: issue #1999. Companion segments are an allowlist: a segment that is not empty, `git add`/
// `commit`/`status`, `git push -u origin HEAD` or an output filter makes `ready`/`edit` and the draft
// ask, so `builtin cd`, `command cd`, `declare -x` and `if ...; then cd ..; fi` no longer slip past.
#[test]
fn only_allowed_companion_segments_keep_the_no_dialog_branches() -> TestResult {
    let forms = [
        "builtin cd ../o && ",
        "command cd ../o && ",
        "declare -x GH_REPO=o/r; ",
        "if true; then cd ../o; fi; ",
    ];
    for prefix in forms {
        for command in [
            format!("{prefix}gh pr ready"),
            format!("{prefix}gh pr create --draft --base dev --title x"),
            format!("gh pr create --draft --base dev --title x; {prefix}true"),
        ] {
            assert_eq!(verdict("pr", &command, false, &FAST)?, "ask", "{command}");
        }
    }
    for command in [
        "git add -A && git commit -m x && git push -u origin HEAD && gh pr ready",
        "gh pr edit 1 --body-file f | tail -3",
        "git status; gh pr create --draft --base dev --title x",
        "git status -sb | head -5; gh pr ready",
    ] {
        assert_eq!(verdict("pr", command, false, &FAST)?, "allow", "{command}");
    }
    for command in [
        "git push origin HEAD && gh pr ready",
        "git push -u origin HEAD --force && gh pr ready",
        "git -C ../o add . && gh pr ready",
        "echo x && gh pr ready",
    ] {
        assert_ne!(verdict("pr", command, false, &FAST)?, "allow", "{command}");
    }
    Ok(())
}

// Covers: issue #2173. A read-only `gh pr view` is a companion of the draft create and the
// ready/edit chains (also after `cd <worktree> &&`); a browser, another repo or a URL still asks.
#[test]
fn a_read_only_pr_view_is_a_companion_but_web_and_repo_forms_ask() -> TestResult {
    for command in [
        "gh pr ready && gh pr view --json number,isDraft,state",
        "gh pr edit 1 --title x && gh pr view 12 --json state | head -3",
        "gh pr create --draft --base dev --title x && gh pr view --json number",
        "gh pr ready && gh pr view -c",
    ] {
        assert_eq!(verdict("pr", command, false, &FAST)?, "allow", "{command}");
    }
    let run =
        |command: &str| verdict_rendered(rendered_for("pr", "dev")?, command, false, &WorktreeHost);
    assert_eq!(
        run("cd /wt/ok && gh pr ready && gh pr view --json number,isDraft,state")?,
        "allow"
    );
    assert_eq!(
        run("cd /wt/other && gh pr ready && gh pr view --json number")?,
        "ask"
    );
    for command in [
        "gh pr ready && gh pr view --web",
        "gh pr ready && gh pr view -w",
        "gh pr ready && gh pr view -R o/r",
        "gh pr ready && gh pr view -Ro/r",
        "gh pr ready && gh pr view 12 --repo o/r",
        "gh pr ready && gh pr view --repo=o/r",
        "gh pr ready && gh pr view https://github.com/o/r/pull/1",
        "gh pr create --draft --base dev --title x && gh pr view --web",
        "gh pr ready && gh pr merge 1",
    ] {
        assert_ne!(verdict("pr", command, false, &FAST)?, "allow", "{command}");
    }
    Ok(())
}

// Covers: spec 0076 R3. An unrendered or foreign PR target never matches an explicit base; an absent
// base asks too. The facts are read from the rendered script.
#[test]
fn the_pr_target_comes_from_the_rendered_script() -> TestResult {
    let run = |rendered: pr_publisher_confirm::Rendered, command: &str| {
        verdict_rendered(rendered, command, false, &FAST).map(|got| got == "allow")
    };
    let release = rendered_for("pr", "release/1.x")?;
    assert!(run(
        release.clone(),
        "gh pr create --draft --base release/1.x"
    )?);
    assert!(!run(release, "gh pr create --draft --base dev")?);
    let unset = rendered_for("pr", "<not configured: prTarget>")?;
    assert!(!run(unset.clone(), "gh pr create --draft")?);
    assert!(!run(unset, "gh pr create --draft --base dev")?);
    let odd = rendered_for("pr", "a b")?;
    assert!(!run(odd, "gh pr create --draft --base a")?);
    // Unrendered (the asset as stored): the placeholder is no delivery, so the arm asks.
    let raw = pr_publisher_confirm::Rendered::from_script(&expanded("pr-publisher-confirm.sh")?)?;
    assert!(!run(raw, "gh pr create --draft")?);
    Ok(())
}

// Covers: spec 0076 R9. `gh pr ready`/`gh pr edit` pass only from the main session at delivery pr or
// merge, without a repo, a retarget or a repo/cwd-changing segment; `edit` only with title/body file.
#[test]
fn ready_and_edit_pass_only_when_they_retarget_nothing() -> TestResult {
    for delivery in ["pr", "merge"] {
        for command in [
            "gh pr ready",
            "gh pr ready 12",
            "gh pr ready feat/x",
            "gh pr ready 12 --undo",
            "gh pr edit 12 --body-file /tmp/b",
            "gh pr edit --body-file=/tmp/b --title \"fix: x\"",
            "gh pr edit 12 -F /tmp/b -t \"x y\"",
            "git push -u origin HEAD && gh pr ready",
        ] {
            let want = if command.contains("--undo") {
                "ask"
            } else {
                "allow"
            };
            assert_eq!(
                verdict(delivery, command, false, &no_greens())?,
                want,
                "{delivery}: {command}"
            );
        }
    }
    for command in [
        "gh pr ready -R o/r",
        "gh pr ready --repo o/r",
        "gh pr ready --repo=o/r",
        "gh pr ready https://github.com/o/r/pull/3",
        "cd ../other && gh pr ready",
        "export GH_REPO=org/other; gh pr ready",
        "GH_REPO=org/other gh pr ready",
        "gh pr edit 12 --base main",
        "gh pr edit 12 -B main",
        "gh pr edit 12 --add-reviewer bob",
        "gh pr edit 12 --add-label x",
        "gh pr edit 12 --remove-label x",
        "gh pr edit 12 --body \"x\"",
        "gh pr edit 12 --milestone 1",
        "gh pr edit 12 --add-project p",
        "gh pr edit 12 -R o/r --title x",
        "gh pr edit 12 --repo o/r --title x",
        "gh pr edit 12 --title x --base main",
        "gh pr edit 12 --body-file",
        "gh pr edit 12 --title x $(echo y)",
        "gh pr edit 12 --title x && gh pr create --draft --base dev",
        "gh pr ready && gh pr edit --base main",
    ] {
        assert_ne!(
            verdict("pr", command, false, &no_greens())?,
            "allow",
            "{command}"
        );
    }
    let ok = "gh pr edit 12 --title x";
    assert_eq!(verdict("commit", ok, false, &no_greens())?, "ask");
    assert_eq!(
        verdict("commit", "gh pr ready", false, &no_greens())?,
        "ask"
    );
    assert_eq!(
        verdict("pr", ok, true, &no_greens())?,
        "ask",
        "a subagent asks"
    );
    assert_eq!(verdict("pr", "gh pr ready", true, &no_greens())?, "ask");
    Ok(())
}

fn no_greens() -> Greens {
    Greens {
        full: false,
        fast: false,
    }
}

/// The hook as the real `navori render` interpolation leaves it for this config.
fn rendered_source(config: &str) -> Result<String, Box<dyn Error>> {
    let config = navori_core::js_json::parse(config).ok_or("invalid config json")?;
    Ok(navori_core::render::interpolate::interpolate(
        &expanded("pr-publisher-confirm.sh")?,
        &config,
        &navori_core::render::interpolate::InterpolateOptions::default(),
    ))
}

// Covers: #2045. A project without `autonomy.delivery` renders the hook with delivery `pr`: the file
// is byte-identical to the one rendered from a declared `pr`, so every verdict is too.
#[test]
fn an_absent_delivery_renders_exactly_like_a_declared_pr() -> TestResult {
    let absent = rendered_source(r#"{"prTarget":"dev"}"#)?;
    let declared = rendered_source(r#"{"prTarget":"dev","autonomy":{"delivery":"pr"}}"#)?;
    assert_eq!(absent, declared);
    assert!(absent.contains("navori_pr_delivery='pr'"));
    assert!(!absent.contains("<not configured: autonomy.delivery>"));
    let commands = [
        ("gh pr create --draft --base dev --title x", "allow"),
        ("gh pr create --base dev --title x", "ask"),
        ("gh pr create --draft", "return"),
        ("gh pr ready 12", "allow"),
        ("gh pr edit 12 --body-file /tmp/b", "allow"),
        ("gh pr edit 12 --base main", "ask"),
        ("gh pr ready --repo o/r", "ask"),
    ];
    for (command, want) in commands {
        for source in [&absent, &declared] {
            let rendered = pr_publisher_confirm::Rendered::from_script(source)?;
            assert_eq!(
                verdict_rendered(rendered, command, false, &FAST)?,
                want,
                "{command}"
            );
        }
    }
    Ok(())
}

// A hook rendered by an older version still carries the sentinel; the native accepts it (the new
// template asks there, so the shell/native loops above no longer iterate it).
#[test]
fn a_hook_rendered_by_an_older_version_still_passes_at_the_unset_delivery() -> TestResult {
    let delivery = "<not configured: autonomy.delivery>";
    let create = "gh pr create --draft --base dev --title x";
    assert_eq!(verdict(delivery, create, false, &FAST)?, "allow");
    assert_eq!(
        verdict(delivery, "gh pr ready 12", false, &no_greens())?,
        "allow"
    );
    assert_eq!(
        verdict(delivery, "gh pr create --base dev --title x", false, &FAST)?,
        "ask"
    );
    Ok(())
}

// A non-string `autonomy.delivery` renders as its primitive text, never as the `pr` default, so the
// hook asks even for a draft.
#[test]
fn a_numeric_delivery_makes_a_draft_create_ask() -> TestResult {
    let source = rendered_source(r#"{"prTarget":"dev","autonomy":{"delivery":5}}"#)?;
    assert!(source.contains("navori_pr_delivery='5'"));
    let rendered = pr_publisher_confirm::Rendered::from_script(&source)?;
    let create = "gh pr create --draft --base dev --title x";
    assert_eq!(verdict_rendered(rendered, create, false, &FAST)?, "ask");
    Ok(())
}

// --- pr-publisher-formas: pass, ask, return ---------------------------------

const T: &str = "--title x --body-file b.md";
const D: &str = "gh pr create --draft --base dev --title x --body-file b.md";
const GREEN: Greens = Greens {
    full: true,
    fast: true,
};

/// Verdict at delivery `merge`, target `dev`, from the main session.
fn at(command: &str, greens: &Greens) -> Result<&'static str, Box<dyn Error>> {
    verdict("merge", command, false, greens)
}

/// Every command answers `want` with the three gate states.
fn every_gate(want: &str, commands: &[String]) -> TestResult {
    for command in commands {
        for greens in [&GREEN, &FAST, &no_greens()] {
            assert_eq!(
                at(command, greens)?,
                want,
                "full={} fast={}: {command:?}",
                greens.full,
                greens.fast
            );
        }
    }
    Ok(())
}

#[test]
fn a_destination_in_a_chain_asks_the_person() -> TestResult {
    every_gate(
        "ask",
        &[
            "cd ../other && gh pr ready".to_owned(),
            "GH_REPO=org/other gh pr edit 12 --title x".to_owned(),
            format!("export GH_REPO=o/r && {D}"),
            "gh pr ready 5 -R other/repo && echo ok".to_owned(),
            format!("git fetch origin && gh pr create --base main --head dev {T}"),
            format!("gh pr create -R other/repo --base main {T} && echo ok"),
            format!("pushd /x && {D}"),
            format!("cd /x; {D}"),
            format!("echo ok && gh pr create --draft --base dev \"-R\" o/r {T}"),
            "echo ok; gh pr create $OPTS --base dev".to_owned(),
            format!("echo ok; gh pr create --base $B {T}"),
            format!("source ./e.sh && {D}"),
            format!(". ./e.sh; {D}"),
            format!("echo ok; gh pr create --draft --base dev --head me:x {T}"),
            format!("echo ok; gh pr create --draft --base dev --head other {T}"),
            "echo ok; gh pr edit 5 --base main".to_owned(),
            "echo ok; gh pr edit 5 --add-label l".to_owned(),
            "echo ok; gh pr ready https://github.com/o/r/pull/5".to_owned(),
            format!("for b in a b; do gh pr create --base dev --head $b --fill; done; {D}"),
            format!("(cd ../x && {D})"),
            format!("eval \"$X\"; {D}"),
            "gh pr create --title x -R o/r && echo ok".to_owned(),
            format!("S=1; gh pr create -B main {T}"),
            format!("S=1; gh pr create --base develop {T}"),
            "gh pr create --draft --base develop --title x".to_owned(),
            "S=1; gh pr create --base=main --title x".to_owned(),
            "cd /tmp/x && git commit -m \"x; gh pr create notes\"".to_owned(),
        ],
    )
}

#[test]
fn quoted_flags_and_unknown_forms_ask() -> TestResult {
    every_gate(
        "ask",
        &[
            format!("gh pr create --draft --base dev \"-R\" other/repo {T}"),
            format!("gh pr create --draft --base dev '--repo=other/repo' {T}"),
            format!("gh pr create --draft --base dev --re\"po\" other/repo {T}"),
            format!("gh pr create --draft --base dev \"--base=main\" {T}"),
            format!("gh pr create --draft --base dev \"--base\" main {T}"),
            format!("gh pr create --draft --base dev \"--head=me:x\" {T}"),
            format!("gh pr create --draft --base dev -\"R\" o/r {T}"),
            format!("gh pr create --draft {T} # --base dev"),
            "gh pr ready 5 \"-R\" other/repo".to_owned(),
            format!("gh pr create -R o/r --base dev {T}"),
            format!("gh pr create --draft --base dev -Ro/r {T}"),
            "gh pr create --draft --base dev -dH other".to_owned(),
            format!("gh pr create --base main {T}"),
            format!("gh pr create --draft --base \"main\" {T}"),
            "gh pr ready 5 --undo".to_owned(),
            "gh pr edit 5 --add-reviewer z".to_owned(),
        ],
    )
}

#[test]
fn readable_commands_into_the_target_pass() -> TestResult {
    for command in [
        format!("{D} --label l --reviewer r"),
        "gh pr create --draft --base dev --title \"fix: -R flag, --base main and cd\" --body-file \"/a b/x.md\"".to_owned(),
        format!("{D} 2>&1 | tail -3"),
        format!("{D} > out.txt"),
        format!("{D} 2>/dev/null"),
        "gh pr edit 5 --title \"a: b\" --body-file b.md".to_owned(),
        "gh pr create --draft --base 'dev' --title 'use `x` \"y\"' --body-file b.md".to_owned(),
        format!("git push -u origin HEAD && {D}"),
        "gh pr create --draft --base dev \\\n  --title x --body-file b.md".to_owned(),
        format!("cd \"/wt/o k\" && {D}"),
        format!("cd \"/wt/o k\"; {D}"),
        format!("cd \"/wt/o k\"\n{D}"),
        "cd \"/wt/o k\" && gh pr ready 5".to_owned(),
        format!("cd '/wt/o k' && {D}"),
    ] {
        for greens in [&GREEN, &FAST] {
            assert_eq!(at(&command, greens)?, "allow", "{command:?}");
        }
    }
    Ok(())
}

#[test]
fn special_cd_paths_ask() -> TestResult {
    every_gate(
        "ask",
        &["é", "o (x)", "o & y", "o'q", "o~1", "o:1", "o#1"]
            .map(|name| format!("cd \"/wt/{name}\" && {D}")),
    )
}

/// Text that only mentions `gh pr` behaves as before: a create passes on the full green only.
#[test]
fn text_only_mentions_behave_as_before() -> TestResult {
    for command in [
        "git commit -m \"fix: x; gh pr create notes\"",
        "cat > notes.md <<'EOF'\ngh pr create --draft\nEOF",
        "cat > notes.md <<'EOF'\ngh pr create -R o/r --base main\nit's\nEOF",
        "git commit -m \"docs: a; gh pr create -R o/r\"",
        "git commit -m \"say \\\"x\\\" y\n; gh pr create x\"",
    ] {
        assert_eq!(at(command, &GREEN)?, "allow", "{command:?}");
        assert_eq!(at(command, &FAST)?, "ask", "{command:?}");
        assert_eq!(at(command, &no_greens())?, "ask", "{command:?}");
    }
    every_gate(
        "ask",
        &[
            "echo \"run: git push && gh pr ready 5\"".to_owned(),
            "python3 - <<'EOF'\nprint('a')\ngh pr edit 5 --base x\nEOF".to_owned(),
            "bash <<'EOF'\ngh pr create -R o/r --base main\nEOF".to_owned(),
            "git commit -m \"x; gh pr create --head y\"".to_owned(),
        ],
    )
}

#[test]
fn dropped_text_never_passes_and_hidden_lines_are_seen() -> TestResult {
    const O: &str = "gh pr ready 5 -R other/repo";
    const C: &str = "gh pr create -R other/repo --base main --fill";
    for command in [
        format!("git status  # ; cat > f <<'EOF'\n{O}\nEOF\n{D}"),
        format!("git status  # ; cat > f <<'EOF'\n{C}\nEOF\n{D}"),
        format!("git status  # ; cat > f <<'EOF'\n{C}\nEOF\ngh pr ready 5"),
        format!(
            "git commit -m \"\n; cat > f <<'EOF'\n\"; {O}\nEOF\ngit commit -m \"z\"; gh pr ready 5"
        ),
        format!("{D} # n \\\n{O}"),
        format!("gh pr ready 5 # n \\\n{O}"),
        format!("gh pr edit 5 --body-file b.md # n \\\n{O}"),
        format!("git status  # ; cat > f <<'EOF'\ngh pr merge 5\nEOF\n{D}"),
        format!("cat > f <<'EOF'\n{O}\nEOF\n{D}"),
        format!("# note \\\n{O}\n{D}"),
        format!("echo a \\\\\n{O}\n{D}"),
        format!("cat > f <<'EOF'\nfoo \\\nEOF\n{O}\n{D}"),
        format!("{D} # done"),
        "gh pr ready 5 # done".to_owned(),
    ] {
        for greens in [&GREEN, &FAST, &no_greens()] {
            assert_ne!(at(&command, greens)?, "allow", "{command:?}");
        }
    }
    Ok(())
}

/// Commands returned to the agent, each with the lone form the message asks for.
fn returned() -> Vec<(String, String)> {
    let cd = "cd \"/wt/o k\" && ";
    [
        (format!("S=1; {D}"), D.to_owned()),
        (format!("{D}; {D}"), D.to_owned()),
        (
            "gh pr create --draft --base dev --title x --body \"$(cat b.md)\"".to_owned(),
            D.to_owned(),
        ),
        (
            format!("{cd}cat > b.md <<'EOF'\nit's gh pr create x\nEOF\n{D}"),
            format!("{cd}{D}"),
        ),
        (
            format!("git push && cat > b.md <<'EOF'\nbody\nEOF\n{D}"),
            D.to_owned(),
        ),
        (
            "gh pr edit 5 --body-file b.md && gh pr ready 5".to_owned(),
            "gh pr edit 5 --body-file b.md".to_owned(),
        ),
        (
            format!("gh pr create --draft --base dev --head feat/x {T}"),
            D.to_owned(),
        ),
        (
            format!("echo a; gh pr create --base dev {T}"),
            format!("gh pr create --base dev {T}"),
        ),
        (
            "gh pr create --draft --base dev --title \"$T\" --body-file $S/b.md".to_owned(),
            D.to_owned(),
        ),
        // No base: returned, and the recipe names the base the agent intends.
        (format!("gh pr create --draft {T}"), D.to_owned()),
        (
            "gh pr create --title x".to_owned(),
            "gh pr create --base dev --title x".to_owned(),
        ),
        (
            format!("git push -u origin HEAD && gh pr create {T}"),
            D.to_owned(),
        ),
        (
            format!("gh pr create --draft --head feat/x {T}"),
            D.to_owned(),
        ),
        (
            "git fetch && gh pr create --fill".to_owned(),
            "gh pr create --fill --base dev".to_owned(),
        ),
    ]
    .to_vec()
}

#[test]
fn a_returned_command_never_loops() -> TestResult {
    for (command, recipe) in returned() {
        for greens in [&GREEN, &FAST, &no_greens()] {
            assert_eq!(at(&command, greens)?, "return", "{command:?}");
            assert_eq!(
                verdict("merge", &command, true, greens)?,
                "ask",
                "subagent: {command:?}"
            );
            let back = at(&recipe, greens)?;
            assert!(matches!(back, "allow" | "ask"), "{back}: {recipe:?}");
        }
    }
    Ok(())
}

// Every reproduction of both reviews of PR #2217 asks, whatever the gate says.
#[test]
fn review_reproductions_ask() -> TestResult {
    const O: &str = "gh pr ready 5 -R other/repo";
    let cd = "cd '/wt/o k'; ";
    every_gate(
        "ask",
        &[
            // A redirection is removed before a flag takes its value.
            "gh pr create --draft --base dev --title >f --body --repo=x/y".to_owned(),
            "gh pr create --draft --base dev --title 2>err --body --base=main".to_owned(),
            format!("{cd}gh pr edit 5 --title >f --title --repo=x/y"),
            "gh pr edit 5 --title >f --title --repo=x/y".to_owned(),
            "gh pr create --draft --base dev --title <f --body --repo=x/y".to_owned(),
            "gh pr create --draft --base dev --title --repo=x/y".to_owned(),
            // Persistent state changes are never returned.
            format!("gh repo set-default other/repo && {D}"),
            "gh repo set-default other/repo && gh pr ready 5".to_owned(),
            "gh repo set-default x/y; gh pr edit 5 --title t".to_owned(),
            format!("git remote set-url origin https://github.com/x/y && {D}"),
            format!("git remote add up https://github.com/x/y && {D}"),
            format!("git config remote.origin.url x && {D}"),
            format!("gh auth switch && {D}"),
            "gh pr checkout 7 && gh pr ready".to_owned(),
            "git switch other; gh pr ready".to_owned(),
            "chdir /other && gh pr ready 5".to_owned(),
            format!("git switch other && {D} --head feat/x"),
            "gh pr ready 5 && gh pr merge 5 --merge".to_owned(),
            format!("git -C ../x commit -m y && {D}"),
            format!("git push -u fork HEAD && {D}"),
            format!("git fetch --set-upstream origin x && {D}"),
            format!("git branch -u other/x && {D}"),
            // Escaped quotes: no return loop, and nothing hidden by a wrong pairing.
            "gh pr create --draft --base dev --title \"say \\\"q\\\"\" --body-file b.md".to_owned(),
            "gh pr create --draft --base dev --title \"fix: \\\"foo\\\" bug\" --body-file b.md"
                .to_owned(),
            "gh pr edit 5 --title \"say \\\"hi\\\"\"".to_owned(),
            "gh pr edit 5 --title 'don'\\''t'".to_owned(),
            "gh pr edit 5 --title \"don't say \\\"x\\\"\"".to_owned(),
            "gh pr edit 5 --title x\\ y".to_owned(),
            format!("gh pr edit 5 --title \"\\\"\" ; {O} # \""),
            format!("{D} --body \"\\\"\" ; {O} # \""),
            format!("{cd}gh pr edit 5 --title \"\\\"\" ; {O} # \""),
            "gh pr edit 5 --title \"a\\\"\" --repo=o/r --title 'b\"' --title \\'".to_owned(),
            // Brace expansion, 0x01, non-ASCII, a glued stderr merge.
            "gh pr edit 5 --title {a,-R,other/repo}".to_owned(),
            "gh pr edit 5 --title {a,--repo=x/y}".to_owned(),
            format!("{D} --label {{a,--repo=x/y}}"),
            "gh pr edit 5 --title x\u{1}cat --repo=o/r".to_owned(),
            "gh pr ready \u{f1}".to_owned(),
            "gh pr create --draft --base dev2>&1 --title x".to_owned(),
            // The base marker reads dropped text too.
            format!("cat > f <<'EOF'\nuse --base develop\nEOF\n{D}"),
        ],
    )
}

/// Every step that moves the destination, on both sides of each command, never passes nor returns.
#[test]
fn a_destination_step_never_passes_nor_returns() -> TestResult {
    let steps = [
        "gh repo set-default o/r",
        "gh auth switch",
        "gh pr checkout 7",
        "gh pr -R o/r checkout 7",
        "gh alias set p 'pr create'",
        "git remote set-url origin u",
        "git remote add up u",
        "git config remote.origin.url u",
        "git switch other",
        "git checkout other",
        "git branch -m other",
        "git -C ../x status",
        "git -c remote.pushDefault=up push",
        "git push -u up HEAD",
        "cd ../x",
        "pushd ../x",
        "chdir ../x",
        "export GH_REPO=o/r",
    ];
    let commands = [
        D.to_owned(),
        format!("gh pr create --draft {T}"),
        "gh pr ready 5".to_owned(),
        "gh pr edit 5 --body-file b.md".to_owned(),
    ];
    let mut all = Vec::new();
    for step in steps {
        for command in &commands {
            for join in [" && ", "; ", "\n"] {
                all.push(format!("{step}{join}{command}"));
                all.push(format!("{command}{join}{step}"));
            }
        }
    }
    every_gate("ask", &all)
}

// The credential helper only signs in: in front of `push|fetch` it is returned like a plain push.
#[test]
fn a_credential_helper_push_is_returned_and_other_forms_ask() -> TestResult {
    const HELPER: &str = "-c credential.helper= -c credential.helper='!gh auth git-credential'";
    for push in [
        format!("git {HELPER} push -u origin HEAD"),
        format!("git {HELPER} push -q -u origin HEAD 2>&1"),
        format!("git {HELPER} fetch origin dev"),
        "git -c Credential.HELPER=\"store\" push -u origin HEAD".to_owned(),
        "git push >out.log 2>&1".to_owned(),
    ] {
        let command = format!("{push} && {D}");
        every_gate("return", std::slice::from_ref(&command))?;
    }
    every_gate(
        "ask",
        &[
            "git -c credential.helper= -c remote.origin.url=x push -u origin HEAD",
            "git -c remote.origin.url=x -c credential.helper= push -u origin HEAD",
            "git -c credential.helperx= push -u origin HEAD",
            "git -c credential.https://x.helper= push -u origin HEAD",
            "git -c \"credential.helper\"= push -u origin HEAD",
            "git -c 'credential.helper=' push -u origin HEAD",
            "git -c credential.helper=\"$(git remote add a b)\" push -u origin HEAD",
            "git --config-env=credential.helper=X push -u origin HEAD",
            "git -C ../x -c credential.helper= push -u origin HEAD",
            "git -c credential.helper= remote set-url origin u",
            "git -c credential.helper= push other HEAD",
            "git push other HEAD",
            "git push https://github.com/o/r HEAD",
            "git push >f other HEAD",
            "git push 2>&1 other HEAD",
            "git push &>f other HEAD",
            "git fetch >f --set-upstream origin x",
        ]
        .map(|push| format!("{push} && {D}")),
    )
}

// Round 3 of PR #2217: nested quotes in a substitution, glued redirections and the lane cases.
#[test]
fn substitutions_and_glued_redirections_ask() -> TestResult {
    let cd = "cd '/wt/o k'; ";
    let nested = "--title \"$(echo '\"')\" --repo=x/y --title \"$(echo '\"')\"";
    every_gate(
        "ask",
        &[
            format!("{cd}gh pr edit 5 {nested}"),
            format!("gh pr edit 5 {nested}"),
            format!("gh pr edit 5 \\\n  {nested}"),
            format!("gh pr create --draft --base dev {nested}"),
            "gh pr edit 5 --title \"$(gh pr ready 6 -R o/r)\"".to_owned(),
            "gh pr create --draft --base dev --title \"t\" --body \"$(cat <<'EOF'\nbody -d --repo o/r\nEOF\n)\"".to_owned(),
            "echo \"$(echo '\"')\"; gh pr create -R o/r --base main; echo \"$(echo '\"')\"".to_owned(),
            format!("{cd}gh pr create --base dev --title=t --body=b> --draft"),
            "gh pr create --base dev --title=t --body=b> --draft".to_owned(),
            "gh pr create --base dev --title t --body b >f> --draft".to_owned(),
            "gh pr edit 5 --title=a> -F 6".to_owned(),
            "gh pr create --draft --base dev --title x <f".to_owned(),
            "gh pr create --draft --base dev --title x > >f".to_owned(),
            "gh pr edit 5 --title a\u{3000}#b".to_owned(),
            "gh pr edit 5 --title t\r".to_owned(),
            "gh pr edit 5 --title x\u{2}y".to_owned(),
            // The credential prefix cannot span another step.
            "echo \"git -c credential.helper='\"; gh repo set-default o/r; echo \"' push\"; gh pr ready 5"
                .to_owned(),
            "echo \"; git -c credential.helper='\"; gh repo set-default o/r; echo \"' push\"; gh pr ready 5"
                .to_owned(),
            format!("git -c credential.helper='a;b' push -u origin HEAD && {D}"),
            format!("GIT_TRACE=1 git -c credential.helper= push -u origin HEAD && {D}"),
        ],
    )?;
    // No marker of another destination: unrun, back to the agent.
    every_gate(
        "return",
        &[
            "2>&1 \r && gh pr edit 5 --title t".to_owned(),
            "gh pr edit 5 --title \"${a[@]}\"".to_owned(),
            "gh pr edit 5 --title \"`id`\"".to_owned(),
            "gh pr create --draft --base dev --title x --body \"$(cat b.md)\"".to_owned(),
        ],
    )?;
    // Without a return route, the full green does not cover it either.
    let substituted = "gh pr create --draft --base dev --title \"$(id)\"";
    assert_eq!(verdict("commit", substituted, false, &GREEN)?, "ask");
    for command in [
        "gh pr edit 5 --title \"plain text\"",
        "gh pr edit 5 --title '$(not expanded) `x` ${y}'",
        "gh pr edit 5 --body-file f",
        "gh pr edit 5 --body-file f 2>&1",
        "gh pr edit 5 --body-file f > out.log",
        "gh pr edit 5 --body-file f >>out.log 2>/dev/null",
        "gh pr ready 5 > \"o ut\"",
        "gh pr create --draft --base dev --title \"cost $5\" --body-file f 2>&1 > file",
    ] {
        assert_eq!(at(command, &GREEN)?, "allow", "{command:?}");
    }
    Ok(())
}

/// The missing-base message is shown to the agent: it must not pick the branch for it.
#[test]
fn a_return_for_a_missing_base_names_no_branch() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/pr-publisher-confirm.sh");
    let context = pr_publisher_confirm::Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered: rendered_for("merge", "zz-target")?,
    };
    for mode in ["default", "plan", "bypassPermissions"] {
        let payload = format!(
            r#"{{"permission_mode":"{mode}","tool_name":"Bash","tool_input":{{"command":"gh pr create --draft --title x"}}}}"#
        );
        let out = pr_publisher_confirm::evaluate(payload.as_bytes(), &context, &GREEN)?;
        let text = String::from_utf8(out.stderr)?;
        assert_eq!(out.verdict, Verdict::Block, "{mode}");
        assert!(out.stdout.is_empty(), "{mode}");
        assert!(text.contains("names no base"), "{text}");
        assert!(!text.contains("zz-target"), "{text}");
    }
    Ok(())
}

/// Delivery `commit` and an unusable target never return: they answer as before.
#[test]
fn delivery_commit_and_an_unset_target_never_return() -> TestResult {
    const U: &str = "<not configured: prTarget>";
    let red = no_greens();
    let main = format!("gh pr create --base main {T}");
    let chained = format!("S=1; {D}");
    let repo_flag = format!("{D} -R o/r");
    let chain = format!("{D} && echo");
    let headed = format!("S=1; {D} --head feat/x");
    for (delivery, target, command, greens, want) in [
        ("commit", "dev", D, &GREEN, "allow"),
        (
            "commit",
            "dev",
            "gh pr create --fill --base dev",
            &GREEN,
            "allow",
        ),
        ("commit", "dev", "gh pr create --fill", &GREEN, "allow"),
        ("commit", "dev", "gh pr create --fill", &red, "ask"),
        ("commit", "dev", D, &FAST, "ask"),
        ("commit", "dev", main.as_str(), &GREEN, "ask"),
        ("commit", "dev", chained.as_str(), &GREEN, "allow"),
        ("commit", "dev", chained.as_str(), &red, "ask"),
        ("commit", "dev", headed.as_str(), &GREEN, "ask"),
        ("commit", "dev", "gh pr ready 5", &GREEN, "ask"),
        ("merge", U, D, &GREEN, "allow"),
        ("merge", U, "gh pr create --fill", &GREEN, "allow"),
        ("merge", U, main.as_str(), &GREEN, "allow"),
        ("merge", U, repo_flag.as_str(), &GREEN, "ask"),
        ("merge", U, chain.as_str(), &GREEN, "allow"),
        ("merge", U, D, &FAST, "ask"),
        ("merge", U, "gh pr ready 5", &GREEN, "allow"),
    ] {
        assert_eq!(
            verdict_rendered(rendered_for(delivery, target)?, command, false, greens)?,
            want,
            "{delivery} {target}: {command:?}"
        );
    }
    Ok(())
}

/// A green never covers a command whose text names `--head`, as before.
#[test]
fn a_head_named_in_the_text_still_asks() -> TestResult {
    every_gate(
        "ask",
        &["gh pr create --draft --base dev --title \"no --head here\"".to_owned()],
    )
}
