//! Spec 0060 T12 (R70): implementer-no-markdown against the shell's recorded verdicts. Policy
//! parity only: registration and shadow run elsewhere; the end-to-end replay of every corpus
//! case through the binary is `hook-verdict-replay --impl rust`.
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use navori_hooks::hooks::implementer_no_markdown::{Analyzer, Context, Host, Rendered, evaluate};
use navori_hooks::runner::{Engine, Failure, Verdict};
use navori_hooks::shell::Locale;
use navori_hooks::shell::capture::{CaptureContext, ShellDialect};
use navori_hooks::shell::payload::{Extractor, Profile};
use serde_json::Value;

#[macro_use]
mod common;

use common::Shard;

type TestResult = Result<(), Box<dyn Error>>;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "navori-inm-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path.canonicalize()?))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The real tools of this machine, run from the case's cwd as the script runs them.
struct ToolHost {
    cwd: PathBuf,
}

impl ToolHost {
    fn run(&self, program: &str, args: &[&str], input: &[u8]) -> Option<(i32, Vec<u8>)> {
        let mut child = Command::new(program)
            .args(args)
            .current_dir(&self.cwd)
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

fn substitution(mut bytes: Vec<u8>) -> String {
    while bytes.last() == Some(&b'\n') {
        bytes.pop();
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

impl Host for ToolHost {
    fn on_path(&self, name: &str) -> bool {
        Command::new("/bin/sh")
            .args(["-c", "command -v \"$1\" >/dev/null", "probe", name])
            .status()
            .is_ok_and(|status| status.success())
    }

    fn git(&self, args: &[&str]) -> Result<Option<String>, Failure> {
        Ok(match self.run("git", args, &[]) {
            Some((0, out)) => Some(substitution(out)),
            _ => None,
        })
    }

    fn is_symlink(&self, path: &str) -> bool {
        fs::symlink_metadata(self.cwd.join(path)).is_ok_and(|m| m.file_type().is_symlink())
    }

    fn is_dir(&self, path: &str) -> bool {
        self.cwd.join(path).is_dir()
    }

    fn analyze(
        &self,
        analyzer: Analyzer,
        program: &str,
        input: &[u8],
    ) -> Result<Option<String>, Failure> {
        let run = match analyzer {
            Analyzer::Python => self.run("python3", &["-I", "-S", "-c", program], input),
            _ => self.run("node", &["-e", program], input),
        };
        Ok(match run {
            Some((0, out)) => Some(substitution(out)),
            _ => None,
        })
    }
}

/// `text` with the single-quoted path of the block line removed.
fn unquoted(text: &str) -> String {
    match (text.find(" sobre '"), text.find("'\n")) {
        (Some(start), Some(end)) if start < end => format!("{}{}", &text[..start], &text[end..]),
        _ => text.to_owned(),
    }
}

fn code(verdict: Verdict) -> u64 {
    match verdict {
        Verdict::Permit => 0,
        Verdict::Error => 1,
        Verdict::Block => 2,
    }
}

/// How many `#[test]` shards split the corpus loop.
const SHARDS: usize = 8;

/// Whether the case runs here: only the recorded machine PATH (or none) means "the host's own
/// tools"; the cases that shadow a tool with a fixture directory run end to end in the native
/// replay.
fn eligible(case: &Value) -> bool {
    let path = case["envDelta"]["PATH"].as_str().unwrap_or("");
    !(path.starts_with("@CWD@") || case.get("fixture").is_some())
}

fn corpus() -> Result<String, Box<dyn Error>> {
    Ok(fs::read_to_string(repo().join(
        "packages/cli/src/__tests__/fixtures/hook-verdict-corpus/implementer-no-markdown.sh.jsonl",
    ))?)
}

/// The number of eligible cases in `shard`; the whole corpus when `shard` is `None`.
fn eligible_count(shard: Option<Shard>) -> Result<usize, Box<dyn Error>> {
    let mut count = 0;
    for (index, line) in corpus()?.lines().enumerate() {
        let case: Value = serde_json::from_str(line)?;
        if shard.is_none_or(|s| s.has(index)) && eligible(&case) {
            count += 1;
        }
    }
    Ok(count)
}

// Covers: R70
#[test]
fn the_shards_cover_the_corpus_exactly_once() -> TestResult {
    let total = eligible_count(None)?;
    assert!(total >= 650, "corpus shrank to {total} cases");
    let mut sum = 0;
    for shard in 0..SHARDS {
        sum += eligible_count(Some(Shard {
            index: shard,
            count: SHARDS,
        }))?;
    }
    assert_eq!(sum, total, "the shards do not partition the corpus");
    Ok(())
}

fn reproduces_shard(shard: Shard) -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let rendered = Rendered::from_script(&fs::read_to_string(&script)?)?;
    let corpus = corpus()?;
    for (index, line) in corpus.lines().enumerate() {
        if !shard.has(index) {
            continue;
        }
        let case: Value = serde_json::from_str(line)?;
        if !eligible(&case) {
            continue;
        }
        let engine = match case["engine"].as_str() {
            Some("codex") => Engine::Codex,
            Some("pi") => Engine::Pi,
            _ => Engine::Claude,
        };
        let temp = Temp::new()?;
        let token = |text: &str| text.replace("@CWD@", temp.0.to_str().unwrap_or_default());
        let input = token(case["input"].as_str().ok_or("input")?);
        let context = Context {
            engine,
            profile: Profile::default(),
            capture: CaptureContext {
                shell: ShellDialect::Bash5,
                script: &script,
                input_line: 0,
            },
            rendered: rendered.clone(),
            claude_project_dir: case["envDelta"]["CLAUDE_PROJECT_DIR"]
                .as_str()
                .map(token)
                .filter(|dir| !dir.is_empty()),
        };
        let host = ToolHost {
            cwd: temp.0.clone(),
        };
        let actual = evaluate(input.as_bytes(), &context, &host)?;
        let off = &case["expected"]["off"];
        let label = format!("case {}", index + 1);
        assert_eq!(
            code(actual.verdict),
            off["status"].as_u64().ok_or("status")?,
            "{label}"
        );
        // The replay writes temp paths as its own tokens: the quoted path is compared apart.
        assert_eq!(
            unquoted(&String::from_utf8_lossy(&actual.stderr)),
            unquoted(off["stderr"].as_str().ok_or("stderr")?),
            "{label}"
        );
        assert!(actual.stdout.is_empty(), "{label}");
    }
    Ok(())
}

// Covers: R70
sharded!(SHARDS, |shard| reproduces_shard(shard);
    reproduces_recorded_verdicts_shard_0 => 0,
    reproduces_recorded_verdicts_shard_1 => 1,
    reproduces_recorded_verdicts_shard_2 => 2,
    reproduces_recorded_verdicts_shard_3 => 3,
    reproduces_recorded_verdicts_shard_4 => 4,
    reproduces_recorded_verdicts_shard_5 => 5,
    reproduces_recorded_verdicts_shard_6 => 6,
    reproduces_recorded_verdicts_shard_7 => 7,
);

/// #1896: in the C locale the sed lane reads raw bytes; `\xf0\x9f\x98` keeps its length through
/// lossy decoding, so a field that ends in it is refused only by validity on the raw bytes.
#[test]
fn a_truncated_four_byte_field_is_refused_natively_in_the_c_locale() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let context = Context {
        engine: Engine::Claude,
        profile: Profile {
            extractor: Extractor::Sed,
            locale: Locale::C,
        },
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered: Rendered::from_script(&fs::read_to_string(&script)?)?,
        claude_project_dir: None,
    };
    let temp = Temp::new()?;
    let host = ToolHost {
        cwd: temp.0.clone(),
    };
    let mut raw =
        br#"{"agent_type":"implementer","tool_name":"Bash","tool_input":{"command":"echo "#
            .to_vec();
    raw.extend_from_slice(b"\xf0\x9f\x98");
    raw.extend_from_slice(br#""}}"#);
    let result = evaluate(&raw, &context, &host);
    assert!(
        matches!(&result, Err(failure) if failure.0 == "a payload field is not valid UTF-8"),
        "not refused"
    );
    Ok(())
}

/// A hook's observable answer: exit status, stdout and stderr.
type Answer = (i32, Vec<u8>, Vec<u8>);

/// What `runner::run` answers for `result`: a failure becomes `safe_failure`, as in production.
fn answer(result: Result<navori_hooks::runner::Evaluation, Failure>, engine: Engine) -> Answer {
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
                    hook: "implementer-no-markdown",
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

/// The rendered copy of the hook under `hook_dir`, run without jq or node (the sed lane).
fn shell_sed_lane(
    hook_dir: &str,
    payload: &[u8],
    lc_all: &str,
    project: &Path,
) -> Result<Answer, Box<dyn Error>> {
    let source = fs::read(repo().join(".claude/hooks/implementer-no-markdown.sh"))?;
    let script = project.join(hook_dir).join("implementer-no-markdown.sh");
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

/// Payloads the sed lane reads differently since #1895, all from the implementer.
fn sed_lane_payloads() -> Vec<(Vec<u8>, &'static str)> {
    let call = |tool: &str, input: &str, mode: &str| {
        let mode = if mode.is_empty() {
            String::new()
        } else {
            format!(r#""permission_mode":"{mode}","#)
        };
        format!(r#"{{"agent_type":"implementer",{mode}"tool_name":"{tool}","tool_input":{input}}}"#)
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
        for (tool, input) in [
            ("Bash", r#"{"command":"echo x\u001b > a.md"}"#),
            ("Write", r#"{"file_path":"a\u001b.md","content":"x"}"#),
            ("Edit", r#"{"notebook_path":"a\u001b.md"}"#),
            ("NotebookEdit", r#"{"notebook_path":"n\u001b.ipynb"}"#),
            ("apply_patch", r#"{"command":"*** Add File: a\u001b.md"}"#),
        ] {
            cases.push((call(tool, input, mode), "unreadable"));
        }
    }
    for (tool, input) in [
        ("Bash", r#"{"command":"echo \"x\" > a.md"}"#),
        ("Bash", r#"{"command":"echo a\necho b > a.md"}"#),
        ("Bash", r#"{"command":"echo \\u0041 > a.md"}"#),
        ("Bash", r#"{"command":""}"#),
        ("Bash", r#"{}"#),
        ("Write", r#"{"file_path":""}"#),
        ("Write", r#"{"file_path":"docs/a\"b.md"}"#),
        ("NotebookEdit", r#"{"notebook_path":""}"#),
        (
            "apply_patch",
            r#"{"command":"*** Add File: docs/a.md\n*** Add File: b.txt"}"#,
        ),
    ] {
        cases.push((call(tool, input, "default"), "decoded"));
    }
    // A raw 0xff: in the command, in a path, in a field the hook never reads, on an earlier line.
    let raw = |before: &str, after: &str| {
        let mut bytes = before.as_bytes().to_vec();
        bytes.push(0xff);
        bytes.extend_from_slice(after.as_bytes());
        (bytes, "invalid")
    };
    cases.push(raw(
        r#"{"agent_type":"implementer","tool_name":"Bash","tool_input":{"command":"echo x > a.md "#,
        r#""}}"#,
    ));
    cases.push(raw(
        r#"{"agent_type":"implementer","tool_name":"Write","tool_input":{"file_path":"a"#,
        r#".md"}}"#,
    ));
    cases.push(raw(
        r#"{"agent_type":"implementer","cwd":"/t"#,
        r#"","tool_name":"Bash","tool_input":{"command":"ls"}}"#,
    ));
    cases.push(raw(r#"{"description":""#, "\",\n\"agent_type\":\"implementer\",\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"echo x > a.md\"}}"));
    // The main thread never reaches the boundary: no `agent_type` key, skipped as before.
    cases.push(raw(
        r#"{"tool_name":"Bash","tool_input":{"command":"echo "#,
        r#" > a.md"}}"#,
    ));
    cases
}

// Covers: #1895. The sed lane without jq or node, shell and native, in both locales and for each
// engine's copy: an undecodable command or path fails safe by `permission_mode` (ask on Claude where
// the host shows one, exit 2 elsewhere), decoded escapes reach the rules, a raw 0xff in a field the
// hook declares is refused, and an absent value still falls through.
#[test]
fn the_sed_lane_fails_safe_like_the_native_hook() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let rendered = Rendered::from_script(&fs::read_to_string(&script)?)?;
    let utf8 = if cfg!(target_os = "macos") {
        ("en_US.UTF-8", Locale::Utf8)
    } else {
        ("C.UTF-8", Locale::GnuUtf8)
    };
    let mut mismatches = Vec::new();
    let mut kinds = std::collections::BTreeMap::<&str, usize>::new();
    for (hook_dir, engine) in [
        (".claude/hooks", Engine::Claude),
        (".codex/hooks", Engine::Codex),
        (".pi/navori/hooks", Engine::Pi),
    ] {
        for (lc_all, locale) in [utf8, ("C", Locale::C)] {
            let temp = Temp::new()?;
            for (payload, kind) in sed_lane_payloads() {
                let context = Context {
                    engine,
                    profile: Profile {
                        extractor: Extractor::Sed,
                        locale,
                    },
                    capture: CaptureContext {
                        shell: ShellDialect::Bash5,
                        script: &script,
                        input_line: 0,
                    },
                    rendered: rendered.clone(),
                    claude_project_dir: Some(temp.0.to_string_lossy().into_owned()),
                };
                let host = ToolHost {
                    cwd: temp.0.clone(),
                };
                let native = answer(evaluate(&payload, &context, &host), engine);
                let shell = shell_sed_lane(hook_dir, &payload, lc_all, &temp.0)?;
                *kinds.entry(kind).or_default() += 1;
                if native != shell {
                    mismatches.push(format!(
                        "{engine:?} {lc_all} {}\n  shell:  {} {:?} {:?}\n  native: {} {:?} {:?}",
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
    assert!(
        mismatches.is_empty(),
        "{} differ ({kinds:?}):\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    Ok(())
}

// Covers: #1895. The verdicts the differential above must not agree on wrongly.
#[test]
fn an_undecodable_path_asks_in_default_and_blocks_in_plan() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let rendered = Rendered::from_script(&fs::read_to_string(&script)?)?;
    let temp = Temp::new()?;
    let host = ToolHost {
        cwd: temp.0.clone(),
    };
    let run = |engine: Engine, mode: &str| -> Result<Answer, Failure> {
        let context = Context {
            engine,
            profile: Profile {
                extractor: Extractor::Sed,
                locale: Locale::C,
            },
            capture: CaptureContext {
                shell: ShellDialect::Bash5,
                script: &script,
                input_line: 0,
            },
            rendered: rendered.clone(),
            claude_project_dir: None,
        };
        let payload = format!(
            r#"{{"agent_type":"implementer","permission_mode":"{mode}","tool_name":"Write","tool_input":{{"file_path":"a\u001b.md"}}}}"#
        );
        Ok(answer(
            evaluate(payload.as_bytes(), &context, &host),
            engine,
        ))
    };
    let asked = run(Engine::Claude, "default")?;
    assert_eq!(asked.0, 0);
    assert!(String::from_utf8_lossy(&asked.1).contains(r#""permissionDecision":"ask""#));
    assert!(String::from_utf8_lossy(&asked.1).contains("tool_input.file_path could not be read"));
    for mode in ["bypassPermissions", "dontAsk", "plan", ""] {
        let blocked = run(Engine::Claude, mode)?;
        assert_eq!((blocked.0, blocked.1.is_empty()), (2, true), "{mode}");
    }
    assert_eq!(run(Engine::Pi, "default")?.0, 2);
    Ok(())
}

/// The implementer's Bash call carrying `command`, as the hook reads it.
fn bash_payload(command: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(serde_json::to_vec(&serde_json::json!({
        "agent_type": "implementer",
        "tool_name": "Bash",
        "tool_input": { "command": command },
    }))?)
}

// Covers: #2087. The hook decides by the write destination: a `.md` that is only mentioned
// (a -m/--body value, a heredoc body, another segment, a python literal) is permitted, a real
// write stays blocked. The same rows run against the shell in the TS table and the corpus.
#[test]
fn a_mention_is_permitted_and_a_real_write_is_blocked() -> TestResult {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let rendered = Rendered::from_script(&fs::read_to_string(&script)?)?;
    let py = |source: &str, opener: &str| format!("{opener}\n{source}\nPY");
    let rw = "from pathlib import Path\np = Path(\"crates/x/render.rs\")\ns = p.read_text()\n";
    let risky = |source: &str| {
        py(
            &format!("NOTE = \"docs/a.md\"\nopen(\"keep.json\", \"w\")\n{source}"),
            "python3 <<'PY'",
        )
    };
    let dash = "python3 - <<'PY'";
    let bare = "python3 <<'PY'";
    let cases: Vec<(String, u64)> = vec![
        (
            py(
                &format!(
                    "import sys\n{rw}assert \"CLAUDE.md\" in s\nif not s:\n    sys.exit(1)\np.write_text(s)"
                ),
                dash,
            ),
            0,
        ),
        (
            py(
                &format!("{rw}p.write_text(s.replace(\"a\", \"CLAUDE.md\"))"),
                bare,
            ),
            0,
        ),
        (
            py(
                &format!(
                    "import os\n{rw}if os.path.exists(\"CLAUDE.md\"):\n    p.write_text(s + \"CLAUDE.md\")"
                ),
                bare,
            ),
            0,
        ),
        (
            py(
                &format!(
                    "def patch(t):\n    return t.replace(\"a\", \"CLAUDE.md\")\n{rw}p.write_text(patch(s))"
                ),
                bare,
            ),
            0,
        ),
        (
            py(
                &format!(
                    "{rw}try:\n    p.write_text(s.replace(\"a\", \"CLAUDE.md\"))\nexcept OSError:\n    pass"
                ),
                bare,
            ),
            0,
        ),
        (
            "git commit -m \"feat: a -> notes.md updated\"".to_owned(),
            0,
        ),
        (
            "gh pr create --title t --body \"see a > docs/x.md here\"".to_owned(),
            0,
        ),
        (
            "cat > a.rs <<'EOF'\nsed -i s/a/b/ CLAUDE.md\nEOF".to_owned(),
            0,
        ),
        (
            "git commit -F - <<'EOF'\nedit via sed -i on a.md\nEOF".to_owned(),
            0,
        ),
        (
            "cp a.rs b.rs && echo \"updated README.md now\"".to_owned(),
            0,
        ),
        ("sed -i s/a/b/ a.rs; cat CLAUDE.md".to_owned(), 0),
        ("echo hi > notes.md".to_owned(), 2),
        ("cat <<'EOF' > a.md\nx\nEOF".to_owned(), 2),
        ("echo hi | tee notes.md".to_owned(), 2),
        ("sed -i s/a/b/ notes.md".to_owned(), 2),
        ("perl -pi -e s/a/b/ a.md".to_owned(), 2),
        ("cp a.txt notes.md".to_owned(), 2),
        ("mv a.txt notes.MD".to_owned(), 2),
        ("git commit -m x && echo hi >> notes.md".to_owned(), 2),
        ("cp a.rs b.rs && cp a.txt notes.md".to_owned(), 2),
        ("bash <<'EOF'\ncp a b.md\nEOF".to_owned(), 2),
        ("cat > run.sh <<'EOF'\ncp a b.md\nEOF".to_owned(), 2),
        (py("open(\"x.md\", \"w\").write(\"x\")", bare), 2),
        (risky("import os\nos.rename(\"x.json\", \"y.md\")"), 2),
        (risky("import os\nos.system(\"touch notes.md\")"), 2),
        (
            risky("import subprocess\nsubprocess.run([\"cargo\", \"fmt\"])"),
            2,
        ),
        (risky("exec(\"open('notes.md','w')\")"), 2),
        (risky("eval(\"1\")"), 2),
        (
            risky("def w(p):\n    open(p, \"w\").write(\"x\")\nw(\"notes.md\")"),
            2,
        ),
        (
            risky("try:\n    open(\"notes.md\", \"w\").write(\"x\")\nexcept OSError:\n    pass"),
            2,
        ),
    ];
    let temp = Temp::new()?;
    for (command, expected) in cases {
        let payload = bash_payload(&command)?;
        let context = Context {
            engine: Engine::Claude,
            profile: Profile::default(),
            capture: CaptureContext {
                shell: ShellDialect::Bash5,
                script: &script,
                input_line: 0,
            },
            rendered: rendered.clone(),
            claude_project_dir: None,
        };
        let host = ToolHost {
            cwd: temp.0.clone(),
        };
        let native = evaluate(&payload, &context, &host)?;
        assert_eq!(code(native.verdict), expected, "native: {command}");
    }
    Ok(())
}

/// The verdict code of one Bash call by `agent` (`None` is the main thread, which carries no
/// `agent_type` key), through the native port.
fn bash_verdict(command: &str, agent: Option<&str>) -> Result<u64, Box<dyn Error>> {
    let script = repo().join("packages/core/core-assets/hooks/implementer-no-markdown.sh");
    let rendered = Rendered::from_script(&fs::read_to_string(&script)?)?;
    let mut payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
    });
    if let (Some(agent), Some(map)) = (agent, payload.as_object_mut()) {
        map.insert("agent_type".to_owned(), Value::from(agent));
    }
    let context = Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered,
        claude_project_dir: None,
    };
    let temp = Temp::new()?;
    let host = ToolHost {
        cwd: temp.0.clone(),
    };
    Ok(code(
        evaluate(&serde_json::to_vec(&payload)?, &context, &host)?.verdict,
    ))
}

// Covers: #2100. A quoted redirection target and an indirect-execution payload (`bash -c`,
// `eval`, `$(...)`, backticks, a Python process-spawning call) that writes a Markdown path are
// blocked for the implementer only; reads, other targets and mere mentions stay permitted.
#[test]
fn quoted_targets_and_indirect_writes_are_blocked_for_the_implementer_only() -> TestResult {
    let blocked = [
        "echo x > 'a.md'",
        "echo x > \"a.md\"",
        "echo x >> \"docs/a.mdx\"",
        "echo x | tee 'a.md'",
        "echo x | tee -a \"a.md\"",
        "sed -i s/a/b/ 'a.md'",
        "cp a.txt \"b.md\"",
        "mv a.txt 'b.MD'",
        "bash -c 'echo x > a.md'",
        "sh -c \"echo x > a.md\"",
        "bash -lc 'echo x > a.md'",
        "bash -c 'echo x | tee a.md'",
        "bash -c 'cp a.txt b.md'",
        "eval 'echo x > a.md'",
        "echo $(echo x > a.md)",
        "echo `echo x > a.md`",
        "python3 -c 'import os; os.system(\"echo x > a.md\")'",
        "python3 -c 'import os; os.popen(\"cp a b.md\")'",
    ];
    for command in blocked {
        assert_eq!(
            bash_verdict(command, Some("implementer"))?,
            2,
            "implementer: {command}"
        );
        assert_eq!(bash_verdict(command, None)?, 0, "main thread: {command}");
        assert_eq!(
            bash_verdict(command, Some("scribe"))?,
            0,
            "scribe: {command}"
        );
    }
    let permitted = [
        "echo x > 'a.txt'",
        "echo x > \"a.txt\"",
        "echo \"see a.md\" > notes.txt",
        "echo '>a.md'",
        "echo \">a.md\"",
        "grep -n x 'docs/a.md'",
        "grep -n '> a.md' docs/b.txt",
        "grep -n 'tee a.md' docs/b.txt",
        "cat 'a.md'",
        "git commit -m 'update a.md'",
        "git commit -m \"docs: echo x > a.md\"",
        "bash -c 'ls'",
        "bash -c 'cat a.md'",
        "sh -c \"grep x a.md\"",
        "eval 'ls'",
        "echo $(cat a.md)",
        "echo `cat a.md`",
        "echo $(date) > out.txt",
        "bash -c 'echo \"see a.md\" > notes.txt'",
        "cat > notes.txt <<'EOF'\nstep: echo x > a.md\nEOF",
        "git commit -F - <<'EOF'\nwrite with bash -c 'echo x > a.md'\nEOF",
        "python3 -c 'import os; os.system(\"ls\")'",
        "python3 -c 'print(open(\"a.md\").read())'",
    ];
    for command in permitted {
        assert_eq!(
            bash_verdict(command, Some("implementer"))?,
            0,
            "implementer: {command}"
        );
    }
    Ok(())
}
