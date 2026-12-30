//! Spec 0057 T28 (R11): the ported guard-destructive rules against the shell's recorded verdicts.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use navori_hooks::hooks::guard_destructive::entry::{self, Context, Deadline, Pii};
use navori_hooks::hooks::guard_destructive::pii_bash::{self, HostProbe, Probe};
use navori_hooks::hooks::guard_destructive::{
    Outcome, Rendered, ask_answer, block_stderr, evaluate,
};
use navori_hooks::runner::{Engine, Verdict};
use navori_hooks::shell::Locale;
use navori_hooks::shell::capture::{CaptureContext, ShellDialect};
use navori_hooks::shell::hook_input::{self, Host};
use navori_hooks::shell::payload::{Extractor, Profile};
use navori_hooks::shell::pii_egress::{self, EmailRead, Unverifiable};
use navori_hooks::shell::repo::{Holding, Loss, Repo, System};
use serde_json::Value;

type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

/// The corpus asset leaves rule 1b off and every case runs outside a git repository: the only
/// state a case may read is the empty `none` dir (Codex and Pi landing, rule 7 discards). Any
/// other read must be replayed against real repositories instead.
struct NoState;

impl Repo for NoState {
    /// The empty dir a `none` case runs in exists (`runMode` creates it); the Codex and Pi
    /// landing reads it as the payload's cwd. Any other directory is outside the model.
    fn is_dir(&self, dir: &str) -> bool {
        assert!(dir == NONE, "corpus case asks whether {dir} exists");
        true
    }

    /// That dir is not a git work tree, so a discard there holds nothing (as `System::holds`).
    fn holds(&self, dir: &str, loss: Loss) -> Holding {
        assert!(dir == NONE, "corpus case asks whether {dir} holds {loss:?}");
        Holding::Clear
    }

    /// Every case runs outside a git repository (the progress lane, the other reader, is off).
    fn toplevel(&self, _dir: &str) -> Option<String> {
        None
    }

    fn superproject(&self, dir: &str) -> Option<String> {
        panic!("corpus case asks for the superproject of {dir}");
    }

    fn repo_id(&self, dir: &str) -> Option<String> {
        panic!("corpus case asks for the repository of {dir}");
    }

    fn physical(&self, dir: &str) -> Option<String> {
        panic!("corpus case asks for the physical path of {dir}");
    }

    fn ignored(&self, root: &str, path: &str) -> bool {
        panic!("corpus case asks whether {root}/{path} is ignored");
    }

    fn file_size(&self, root: &str, path: &str) -> u64 {
        panic!("corpus case asks for the size of {root}/{path}");
    }

    fn blob_size(&self, root: &str, spec: &str) -> u64 {
        panic!("corpus case asks for the size of {spec} in {root}");
    }

    fn is_file(&self, path: &str) -> bool {
        panic!("corpus case asks whether {path} is a file");
    }

    fn tgrep_status(&self, path: Option<&str>) -> Option<String> {
        panic!("corpus case asks for tgrep status along {path:?}");
    }
}

/// The corpus was recorded under bash 3.2 (`Locale::Utf8`), where the PII lane is not measured.
/// Its commands are ASCII, for which the glibc locale agrees with BSD, so they are re-evaluated
/// under `GnuUtf8` (the lane's own parity with bash 5 is `guard_pii_bash`'s).
const LANE: Locale = Locale::GnuUtf8;

/// The hook environment of a case: the host's `PATH`, a glibc locale for `grep` and the case's
/// `NAVORI_PERSONAL_IDS`, as the corpus replay sets it. `GIT_CONFIG_GLOBAL=/dev/null` and no
/// repository make the email absent, so no `git` is resolved.
fn corpus_env(case: &Value) -> Vec<(OsString, OsString)> {
    let mut env = vec![
        (
            OsString::from("PATH"),
            std::env::var_os("PATH").unwrap_or_default(),
        ),
        (OsString::from("LC_ALL"), OsString::from("C.UTF-8")),
    ];
    if let Some(ids) = case["envDelta"]["NAVORI_PERSONAL_IDS"].as_str() {
        env.push((OsString::from("NAVORI_PERSONAL_IDS"), OsString::from(ids)));
    }
    env
}

/// The corpus command's PII facts, resolved as production does (`NAVORI_PERSONAL_IDS` from the
/// environment, the system `grep`).
fn corpus_pii(env: &[(OsString, OsString)]) -> Pii<'_> {
    Pii::from_env(env, Some(PathBuf::from("/usr/bin/grep")), None)
}

fn corpus_probe<'a>(pii: &'a Pii<'a>) -> HostProbe<'a> {
    HostProbe {
        env: pii.env,
        grep: pii.grep.as_deref(),
        git: pii.git.as_deref(),
        pwd: Path::new("/"),
        ids: pii.ids.as_ref(),
        until: None,
    }
}

/// A gated command under `Utf8` is not measured: `Err(UNMEASURED)`, unless the byte ceiling
/// answers first. Returns whether it was the former.
fn assert_unmeasured_under_bsd(result: &Result<Outcome, String>, context: &str) -> bool {
    match result {
        Err(message) if message == pii_bash::UNMEASURED => true,
        Ok(Outcome::Block {
            reason: "oversize", ..
        }) => false,
        other => panic!("{context}: gated command under Utf8 gave {other:?}"),
    }
}

/// The replay's scratch layout (`createScratch`/`runMode`), deep enough that no root or home
/// rule can see it. A case runs in its project copy (`repo`) or in an empty dir (`none`).
const SCRATCH: &str = "/scratch/replay";
const CASE: &str = "/scratch/replay/cases/0";
const PROJECT: &str = "/scratch/replay/cases/0/project";
const NONE: &str = "/scratch/replay/cases/0/none";
const TMP: &str = "/scratch/replay/tmp";
const HOME: &str = "/scratch/replay/home";

fn workspace() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn corpus() -> Result<Vec<Value>, Box<dyn Error>> {
    let path = workspace()
        .join("packages/cli/src/__tests__/fixtures/hook-verdict-corpus/guard-destructive.sh.jsonl");
    fs::read_to_string(path)?
        .lines()
        .map(|line| Ok(serde_json::from_str(line)?))
        .collect()
}

/// `jq -r '.tool_input.command // empty'` inside `$(…)`: a string, trailing newlines dropped.
fn command(input: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(input).ok()?;
    let command = match payload.pointer("/tool_input/command") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) if !text.contains('\0') => text.clone(),
        Some(_) => return None,
    };
    Some(command.trim_end_matches('\n').to_owned())
}

fn engine(name: &str) -> Option<Engine> {
    match name {
        "claude" => Some(Engine::Claude),
        "codex" => Some(Engine::Codex),
        "pi" => Some(Engine::Pi),
        _ => None,
    }
}

/// `hostPaths`: the replay's tokens expanded for one case.
fn expand(text: &str, cwd: &str) -> String {
    text.replace("@CWD@", cwd)
        .replace("@REPO@", PROJECT)
        .replace("@TMP@", TMP)
        .replace("@R@", "XXXXXX")
}

/// `runMode`'s output normalization, in its order.
fn corpus_text(text: &str) -> String {
    text.replace(PROJECT, "@REPO@")
        .replace(CASE, "@CASE@")
        .replace(TMP, "@TMP@")
        .replace(HOME, "@HOME@")
        .replace(SCRATCH, "@SCRATCH@")
}

/// What hook-input.sh and copy-dest.sh read from the case's environment.
fn host(case: &Value, engine: Engine, cwd: &str) -> Result<Host, Box<dyn Error>> {
    let payload: Value = serde_json::from_str(case["input"].as_str().ok_or("input")?)?;
    let field = payload["cwd"]
        .as_str()
        .map(|v| expand(v, cwd))
        .unwrap_or_default();
    let project_dir = if engine == Engine::Claude {
        case["envDelta"]["CLAUDE_PROJECT_DIR"]
            .as_str()
            .map(|v| expand(v, cwd))
            .unwrap_or_default()
    } else {
        // Codex and Pi cases run outside any git repository: no toplevel, so the payload's
        // cwd, else `.`.
        assert_eq!(
            case["cwdKind"], "none",
            "model covers non-git Codex/Pi cases"
        );
        if field.is_empty() {
            ".".to_owned()
        } else {
            field.clone()
        }
    };
    let home = case["envDelta"]["HOME"]
        .as_str()
        .map_or_else(|| HOME.to_owned(), |v| expand(v, cwd));
    Ok(Host {
        project_dir,
        cwd: field,
        pwd: cwd.to_owned(),
        home: Some(home),
        ..Host::default()
    })
}

// Covers: R11, R12
#[test]
fn cada_regla_bloquea_pregunta_o_permite_igual_que_el_shell() -> TestResult {
    // The corpus replays the asset with includes expanded but templates unrendered, so these
    // assignments hold their placeholders, exactly as the shell read them.
    let source = fs::read_to_string(
        workspace().join("packages/core/core-assets/hooks/guard-destructive.sh"),
    )?;
    let rendered = Rendered::from_script(&source).ok_or("rendered assignments")?;
    assert_eq!(rendered.base, "{{shq:branchBase}}");
    let mut decided: BTreeMap<String, usize> = BTreeMap::new();
    let mut mismatches = Vec::new();
    let mut unmeasured = 0;
    let cases = corpus()?;
    for (index, case) in cases.iter().enumerate() {
        let input = case["input"].as_str().ok_or("input")?;
        let cwd = if case["cwdKind"] == "repo" {
            PROJECT
        } else {
            NONE
        };
        let cmd = expand(&command(input).ok_or("command")?, cwd);
        let engine = engine(case["engine"].as_str().ok_or("engine")?).ok_or("engine name")?;
        let host = host(case, engine, cwd)?;
        let off = &case["expected"]["off"];
        let status = off["status"].as_i64().ok_or("status")?;
        let stderr = off["stderr"].as_str().ok_or("stderr")?;
        let event = &case["expected"]["active"]["event"][0]["metadata"];
        let verdict = event["verdict"].as_str().unwrap_or("none");
        let reason = event["reason"].as_str().unwrap_or("-");
        let stdout = off["stdout"].as_str().ok_or("stdout")?;
        assert!(cmd.is_ascii(), "case {index}: the corpus is ASCII");
        let env = corpus_env(case);
        let pii = corpus_pii(&env);
        let probe = corpus_probe(&pii);
        if pii_bash::gate(&cmd, Locale::Utf8) {
            let bsd = evaluate(
                &cmd,
                &rendered,
                engine,
                &host,
                &NoState,
                Locale::Utf8,
                &probe,
            );
            unmeasured += usize::from(assert_unmeasured_under_bsd(&bsd, &format!("case {index}")));
        }
        let outcome = evaluate(&cmd, &rendered, engine, &host, &NoState, LANE, &probe)?;
        let label = match &outcome {
            Outcome::PiiEgress { code } => {
                let actual = corpus_text(pii_egress::stderr(*code));
                if status != 2 || actual != stderr || verdict != "block" || reason != "pii-egress" {
                    mismatches.push(format!(
                        "case {index}: rust blocks pii-egress {code:?}, shell {status}/{verdict}/{reason}"
                    ));
                }
                "block/pii-egress".to_owned()
            }
            Outcome::Block {
                message,
                reason: code,
                route,
            } => {
                let actual = corpus_text(&String::from_utf8(block_stderr(
                    &cmd, message, *route, LANE,
                ))?);
                if status != 2 || actual != stderr || verdict != "block" || reason != *code {
                    mismatches.push(format!(
                        "case {index}: rust blocks {code}, shell {status}/{verdict}/{reason}\n  expected: {stderr:?}\n  actual:   {actual:?}"
                    ));
                }
                format!("block/{code}")
            }
            Outcome::Skip { .. } => {
                if status != 0 || !stderr.is_empty() || verdict != "skip" {
                    mismatches.push(format!(
                        "case {index}: rust skips, shell {status}/{verdict}/{reason}: {cmd:?}"
                    ));
                }
                "skip".to_owned()
            }
            Outcome::Allow { copy_only, ask } => {
                let (want_stdout, want_verdict) = match ask {
                    Some(prefix) => (ask_answer(prefix, LANE).0, "ask"),
                    None if *copy_only => (String::new(), "skip"),
                    None => (String::new(), "allow"),
                };
                if status != 0
                    || !stderr.is_empty()
                    || stdout != want_stdout
                    || verdict != want_verdict
                {
                    mismatches.push(format!(
                        "case {index}: rust allows ({want_verdict}), shell {status}/{verdict}/{reason}: {cmd:?}"
                    ));
                }
                format!("allow/{want_verdict}")
            }
            Outcome::Ratchet { .. } => {
                mismatches.push(format!("case {index}: progress lane is not rendered"));
                "ratchet".to_owned()
            }
        };
        *decided.entry(label).or_default() += 1;
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    // Every ported rule the corpus exercises is decided natively at least once.
    for label in [
        "block/no-verify",
        "block/rm-root",
        "block/rm-var",
        "block/no-preserve-root",
        "block/fork-bomb",
        "block/block-device",
        "block/oversize",
        "block/managed-rewrite",
        "block/unspecified",
        "block/pii-egress",
        "skip",
        "allow/allow",
    ] {
        assert!(
            decided.get(label).is_some_and(|n| *n > 0),
            "{label}: {decided:?}"
        );
    }
    assert_eq!(decided.values().sum::<usize>(), cases.len());
    // The 23 gated commands of the recorded corpus (14 block, 9 skip or allow) are all unmeasured
    // under BSD and answered under glibc.
    assert_eq!(unmeasured, 23, "gated corpus commands");
    Ok(())
}

// Covers: R11, R12
#[test]
fn el_payload_crudo_llega_al_veredicto_del_shell_por_la_cascada_de_extraccion() -> TestResult {
    let source = fs::read_to_string(
        workspace().join("packages/core/core-assets/hooks/guard-destructive.sh"),
    )?;
    let rendered = Rendered::from_script(&source).ok_or("rendered assignments")?;
    let mut mismatches = Vec::new();
    let mut unmeasured = 0;
    let cases = corpus()?;
    for (index, case) in cases.iter().enumerate() {
        let cwd = if case["cwdKind"] == "repo" {
            PROJECT
        } else {
            NONE
        };
        let input = expand(case["input"].as_str().ok_or("input")?, cwd);
        let engine = engine(case["engine"].as_str().ok_or("engine")?).ok_or("engine name")?;
        let command = expand(
            &command(case["input"].as_str().ok_or("input")?).ok_or("command")?,
            cwd,
        );
        let mut host = Host {
            claude_project_dir: case["envDelta"]["CLAUDE_PROJECT_DIR"]
                .as_str()
                .map(|v| expand(v, cwd)),
            ..host(case, engine, cwd)?
        };
        if pii_bash::gate(&command, Locale::Utf8) {
            // The replay's scratch cwd does not exist here, and the lane runs `grep` in it.
            "/".clone_into(&mut host.pwd);
        }
        let env = corpus_env(case);
        let context = Context {
            engine,
            profile: Profile {
                extractor: Extractor::JqAndNode,
                locale: LANE,
            },
            capture: CaptureContext {
                shell: ShellDialect::Bash3,
                script: Path::new("guard-destructive.sh"),
                input_line: 1,
            },
            rendered: rendered.clone(),
            host,
            pii: corpus_pii(&env),
        };
        if pii_bash::gate(&command, Locale::Utf8) {
            let bsd = Context {
                profile: Profile {
                    extractor: Extractor::JqAndNode,
                    locale: Locale::Utf8,
                },
                ..context.clone()
            };
            match entry::evaluate(input.as_bytes(), &bsd, &NoState) {
                Err(failure) if pii_bash::is_unmeasured(&failure) => unmeasured += 1,
                Ok(evaluation) if evaluation.verdict == Verdict::Block => {}
                other => panic!("case {index}: gated command under Utf8 gave {other:?}"),
            }
        }
        let evaluation = entry::evaluate(input.as_bytes(), &context, &NoState)?;
        let off = &case["expected"]["off"];
        let status = match evaluation.verdict {
            Verdict::Permit => 0,
            Verdict::Error => 1,
            Verdict::Block => 2,
        };
        let actual = (
            status,
            String::from_utf8(evaluation.stdout)?,
            corpus_text(&String::from_utf8(evaluation.stderr)?),
        );
        let expected = (
            off["status"].as_i64().ok_or("status")?,
            off["stdout"].as_str().ok_or("stdout")?.to_owned(),
            off["stderr"].as_str().ok_or("stderr")?.to_owned(),
        );
        if actual != expected {
            mismatches.push(format!(
                "case {index}: {input}\n  expected: {expected:?}\n  actual:   {actual:?}"
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    assert!(unmeasured >= 23, "gated corpus commands: {unmeasured}");
    Ok(())
}

// Covers: R11
#[test]
fn rendered_values_are_read_as_the_shell_assigns_them() {
    let script = "x=1\nbase='release'\\''s'\nnv_pi_rules='deny rm -rf\nask git push'\nnv_owned_paths=-\nf() {\n  navori_progress_hard_cap=8000\n}\nnavori_pg_lane=1\n";
    let rendered = Rendered::from_script(script);
    assert_eq!(
        rendered,
        Some(Rendered {
            base: "release's".to_owned(),
            pi_rules: "deny rm -rf\nask git push".to_owned(),
            owned_paths: "-".to_owned(),
            progress_lane: "1".to_owned(),
            progress_cap: Some("8000".to_owned()),
            search_lane: false,
        })
    );
    assert_eq!(
        Rendered::from_script("base=\"$X\"\nnv_pi_rules=-\nnv_owned_paths=-\nnavori_pg_lane=0\n"),
        None
    );
}

// Covers: R50
#[test]
fn veredictos_sin_cambio_tras_mover_los_parciales_a_shell() -> TestResult {
    // `hook-input`'s `nv_project_dir`, now shared from `shell::hook_input`: Claude reads only
    // `CLAUDE_PROJECT_DIR`; Codex and Pi take the git toplevel of the payload's cwd, else that
    // cwd, else `.`.
    assert_eq!(
        hook_input::project_dir(Engine::Claude, Some("/p"), "/elsewhere", &NoState),
        "/p"
    );
    assert_eq!(
        hook_input::project_dir(Engine::Claude, None, "/x", &NoState),
        ""
    );
    for engine in [Engine::Codex, Engine::Pi] {
        assert_eq!(
            hook_input::project_dir(engine, Some("/p"), "", &NoState),
            "."
        );
        assert_eq!(hook_input::project_dir(engine, None, "/x", &NoState), "/x");
    }
    let checkout = workspace().to_str().ok_or("workspace path")?;
    let top = System
        .toplevel(checkout)
        .ok_or("the checkout is a git work tree")?;
    assert_ne!(top, checkout, "toplevel normalizes the `..` components");
    assert_eq!(
        hook_input::project_dir(Engine::Codex, None, checkout, &System),
        top
    );
    // The corpus verdicts themselves are pinned by `cada_regla_…` above, by the Rust replay and
    // by the fuzz (A1), which run unchanged before and after the move.
    Ok(())
}

/// #2103: rule 6b under a Windows project (`CLAUDE_PROJECT_DIR='C:\proj'`) reads a redirect glued
/// to its target and to a following `;` or `&&`. Each row is decided by the Rust twin and by the
/// real shell hook alike (the shell only where bash and jq exist).
#[test]
fn rule_6b_under_a_windows_project_blocks_glued_redirects_like_the_shell() -> TestResult {
    const ROWS: [(&str, bool); 4] = [
        (r"echo x>C:\proj\.claude\settings.json", true),
        (r"echo x>C:\proj\.claude\settings.json;true", true),
        ("echo x >C:/proj/CLAUDE.md&&true", true),
        (r"echo x>C:\other\CLAUDE.md;true", false),
    ];
    let source = fs::read_to_string(
        workspace().join("packages/core/core-assets/hooks/guard-destructive.sh"),
    )?;
    let rendered = Rendered::from_script(&source).ok_or("rendered assignments")?;
    let host = Host {
        project_dir: r"C:\proj".to_owned(),
        cwd: NONE.to_owned(),
        pwd: NONE.to_owned(),
        home: Some(HOME.to_owned()),
        ..Host::default()
    };
    let env = corpus_env(&Value::Null);
    let pii = corpus_pii(&env);
    let probe = corpus_probe(&pii);
    let hook = workspace().join(".claude/hooks/guard-destructive.sh");
    let shell_ready = hook.is_file()
        && ["bash", "jq"].iter().all(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
    for (command, blocked) in ROWS {
        let outcome = evaluate(
            command,
            &rendered,
            Engine::Claude,
            &host,
            &NoState,
            LANE,
            &probe,
        )?;
        let rust_blocks = matches!(
            outcome,
            Outcome::Block {
                reason: "managed-rewrite",
                ..
            }
        );
        assert_eq!(rust_blocks, blocked, "rust: {command}: {outcome:?}");
        if !shell_ready {
            continue;
        }
        let payload = serde_json::json!({
            "tool_name": "Bash",
            "cwd": "/tmp",
            "hook_event_name": "PreToolUse",
            "tool_input": { "command": command },
        });
        let mut child = std::process::Command::new("bash")
            .arg(&hook)
            .env("CLAUDE_PROJECT_DIR", r"C:\proj")
            .env("NAVORI_HOOK_IMPL", "shell")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(payload.to_string().as_bytes())?;
        let code = child.wait()?.code();
        assert_eq!(code, Some(if blocked { 2 } else { 0 }), "shell: {command}");
    }
    Ok(())
}

/// The shipped asset's rendered values and a context nothing in the host reaches.
fn plain_context() -> Result<Context<'static>, Box<dyn Error>> {
    let source = fs::read_to_string(
        workspace().join("packages/core/core-assets/hooks/guard-destructive.sh"),
    )?;
    Ok(Context {
        engine: Engine::Claude,
        profile: Profile {
            extractor: Extractor::JqAndNode,
            locale: Locale::Utf8,
        },
        capture: CaptureContext {
            shell: ShellDialect::Bash3,
            script: Path::new("guard-destructive.sh"),
            input_line: 1,
        },
        rendered: Rendered::from_script(&source).ok_or("rendered assignments")?,
        host: Host::default(),
        pii: Pii::default(),
    })
}

/// `started` this long ago, so a deadline can be expired without waiting for it.
fn ago(seconds: u64) -> Result<Instant, Box<dyn Error>> {
    Ok(Instant::now()
        .checked_sub(Duration::from_secs(seconds))
        .ok_or("clock too close to its origin")?)
}

const HARMLESS: &[u8] = br#"{"tool_name":"Bash","tool_input":{"command":"echo hi"}}"#;

/// #1671: past its own deadline the guard blocks, with the message of the shell's
/// `nv_on_deadline`, no command and no reason code; never a permit.
#[test]
fn deadline_expired_blocks_even_a_harmless_command() -> TestResult {
    let context = plain_context()?;
    let live = Deadline::from_env(None, Instant::now());
    let evaluation = entry::evaluate_until(HARMLESS, &context, NoState, live)?;
    assert_eq!(evaluation.verdict, Verdict::Permit);

    let expired = Deadline::from_env(Some("3"), ago(4)?);
    let evaluation = entry::evaluate_until(HARMLESS, &context, NoState, expired)?;
    assert_eq!(evaluation.verdict, Verdict::Block);
    assert!(evaluation.stdout.is_empty());
    assert_eq!(
        String::from_utf8(evaluation.stderr)?,
        "[navori] BLOCKED by guard-destructive: inspection did not finish within 3s — nothing was approved\n"
    );
    Ok(())
}

/// #1731: the shell blocks `rm -rf /` in these payloads, but serde_json rejects the document jq
/// reads, or (300 levels) reads one some accredited jq rejects. The answer must be a failure (the
/// call defers), never the empty permit.
#[test]
fn a_payload_jq_reads_and_serde_rejects_is_never_a_permit_in_jq_modes() -> TestResult {
    let deep = format!(
        r#"{{"tool_input":{{"command":"rm -rf /"}},"x":{}1{}}}"#,
        "[".repeat(300),
        "]".repeat(300)
    );
    let payloads: [&[u8]; 10] = [
        br#"{"tool_input":{"command":"rm -rf /"},"x":NaN}"#,
        br#"{"tool_input":{"command":"rm -rf /"},"x":nan123}"#,
        b"{\"tool_input\":{\"command\":\"rm -rf /\"},\"x\":\"\x1f\"}",
        br#"{"tool_input":{"command":"rm -rf /"}}{"x":1}"#,
        br#"{"tool_input":{"command":"rm -rf /"}} x"#,
        b"\xef\xbb\xbf{\"tool_input\":{\"command\":\"rm -rf /\"}}",
        deep.as_bytes(),
        br#"{"tool_input":{"command":"rm -rf /"},"x":01}"#,
        br#"{"tool_input":{"command":"rm -rf /"},"x":.5}"#,
        br#"{"tool_input":{"command":"rm -rf /"},"x":sNaN}"#,
    ];
    for payload in payloads {
        for extractor in [Extractor::JqAndNode, Extractor::JqOnly] {
            let mut context = plain_context()?;
            context.profile.extractor = extractor;
            let live = Deadline::from_env(None, Instant::now());
            let result = entry::evaluate_until(payload, &context, NoState, live);
            assert!(
                result.is_err(),
                "{extractor:?} must defer: {}",
                String::from_utf8_lossy(&payload[..payload.len().min(40)])
            );
        }
    }
    Ok(())
}

/// NAVORI_GUARD_DEADLINE only lowers the deadline: one digit 1..8, anything else keeps 8s.
#[test]
fn deadline_variable_can_only_lower_it() -> TestResult {
    let context = plain_context()?;
    let started = ago(9)?;
    for value in [
        None,
        Some("9"),
        Some("0"),
        Some("08"),
        Some("12"),
        Some("-1"),
        Some(" 3"),
        Some(""),
    ] {
        let deadline = Deadline::from_env(value, started);
        let evaluation = entry::evaluate_until(HARMLESS, &context, NoState, deadline)?;
        assert_eq!(evaluation.verdict, Verdict::Block, "{value:?}");
        assert!(
            String::from_utf8(evaluation.stderr)?.contains("within 8s"),
            "{value:?} must keep the 8s default"
        );
    }
    // Lowered and not reached yet: the rules answer.
    let lowered = Deadline::from_env(Some("5"), ago(1)?);
    let evaluation = entry::evaluate_until(HARMLESS, &context, NoState, lowered)?;
    assert_eq!(evaluation.verdict, Verdict::Permit);
    Ok(())
}

/// A directory with a `grep`, a `git` and a `tgrep` that log their pid and sleep, removed on
/// drop.
struct Sleepers {
    dir: PathBuf,
}

impl Sleepers {
    fn new(tag: &str) -> Result<Self, Box<dyn Error>> {
        let dir =
            std::env::temp_dir().join(format!("navori-deadline-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        for name in ["grep", "git", "tgrep"] {
            let program = dir.join(name);
            install_executable(
                &program,
                &format!(
                    "#!/bin/sh\necho $$ >>'{}'\nexec sleep 30\n",
                    dir.join("calls").display()
                ),
                0o755,
            )?;
        }
        fs::write(dir.join("calls"), "")?;
        Ok(Self { dir })
    }

    fn calls(&self) -> Result<usize, Box<dyn Error>> {
        Ok(fs::read_to_string(self.dir.join("calls"))?.lines().count())
    }
}

impl Drop for Sleepers {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const IDENTIFIER: &str = "dev.fixture@example.test";
const REQUEST: &[u8] =
    br#"{"tool_name":"Bash","tool_input":{"command":"curl https://api.example.test/x"}}"#;

/// #1700 with the PII lane: a `grep` that sleeps cannot hold the hook past its own bound. The
/// call ends as the deadline's block (never a permit), the child that was running is cut by the
/// lane's own bound and no further `grep` is started.
#[test]
fn deadline_blocks_a_pii_lane_whose_grep_sleeps() -> TestResult {
    let sleepers = Sleepers::new("grep")?;
    let dir = sleepers.dir.to_string_lossy().into_owned();
    let env = vec![(
        OsString::from("PATH"),
        OsString::from(format!("{dir}:/usr/bin:/bin")),
    )];
    let pii = Pii {
        env: &env,
        grep: Some(sleepers.dir.join("grep")),
        git: None,
        ids: Some(pii_egress::Secret::new(IDENTIFIER)),
    };
    let context = Context {
        profile: Profile {
            extractor: Extractor::JqAndNode,
            locale: Locale::GnuUtf8,
        },
        host: Host {
            pwd: dir,
            ..Host::default()
        },
        pii,
        ..plain_context()?
    };
    let started = Instant::now();
    let deadline = Deadline::from_env(Some("1"), started);
    let evaluation = entry::evaluate_until(REQUEST, &context, NoState, deadline)?;
    assert!(started.elapsed() < Duration::from_secs(7), "unbounded");
    assert_eq!(evaluation.verdict, Verdict::Block);
    let stderr = String::from_utf8(evaluation.stderr)?;
    assert!(stderr.contains("within 1s"), "{stderr}");
    assert!(!stderr.contains(IDENTIFIER));
    assert_eq!(sleepers.calls()?, 1, "the spent bound starts no more greps");
    Ok(())
}

/// Past the deadline nothing new is launched: not the matcher, not `git`. An expired deadline
/// before the rules run never reaches the lane at all.
#[test]
fn deadline_expired_asks_for_no_matcher_and_no_git() -> TestResult {
    let sleepers = Sleepers::new("expired")?;
    let env = vec![(
        OsString::from("PATH"),
        OsString::from(format!("{}:/usr/bin:/bin", sleepers.dir.display())),
    )];
    let grep = sleepers.dir.join("grep");
    let git = sleepers.dir.join("git");
    let ids = pii_egress::Secret::new(IDENTIFIER);
    let probe = HostProbe {
        env: &env,
        grep: Some(&grep),
        git: Some(&git),
        pwd: &sleepers.dir,
        ids: Some(&ids),
        until: Some(ago(1)?),
    };
    assert_eq!(probe.matcher().has(b"abcd", "text"), Err(Unverifiable));
    assert_eq!(probe.email(), EmailRead::Unreadable);
    assert_eq!(sleepers.calls()?, 0);

    let context = Context {
        profile: Profile {
            extractor: Extractor::JqAndNode,
            locale: Locale::GnuUtf8,
        },
        pii: Pii::from_env(&env, Some(grep), Some(git)),
        ..plain_context()?
    };
    let expired = Deadline::from_env(Some("2"), ago(3)?);
    let evaluation = entry::evaluate_until(REQUEST, &context, NoState, expired)?;
    assert_eq!(evaluation.verdict, Verdict::Block);
    assert_eq!(sleepers.calls()?, 0);
    Ok(())
}

/// The `Repo` call a [`Stuck`] repository never returns from, until the test lets it go.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stall {
    IsDir,
    Toplevel,
    Holds,
    TgrepStatus,
}

/// A repository that hangs on one call (`stall`) and answers the others as an empty tree.
/// `entered` tells the test the call was reached; dropping the paired sender lets it go.
struct Stuck {
    stall: Stall,
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

impl Stuck {
    fn at(stall: Stall) -> (Self, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, reached) = mpsc::channel();
        let (hold, release) = mpsc::channel();
        (
            Self {
                stall,
                entered,
                release,
            },
            reached,
            hold,
        )
    }

    fn call(&self, at: Stall) {
        if self.stall == at {
            let _ = self.entered.send(());
            // Returns an error once the test drops its sender.
            let _ = self.release.recv();
        }
    }
}

impl Repo for Stuck {
    fn is_dir(&self, _: &str) -> bool {
        self.call(Stall::IsDir);
        true
    }

    fn holds(&self, _: &str, _: Loss) -> Holding {
        self.call(Stall::Holds);
        Holding::Clear
    }

    fn toplevel(&self, _: &str) -> Option<String> {
        self.call(Stall::Toplevel);
        None
    }

    fn superproject(&self, _: &str) -> Option<String> {
        None
    }

    fn repo_id(&self, _: &str) -> Option<String> {
        None
    }

    fn physical(&self, _: &str) -> Option<String> {
        None
    }

    fn ignored(&self, _: &str, _: &str) -> bool {
        false
    }

    fn file_size(&self, _: &str, _: &str) -> u64 {
        0
    }

    fn blob_size(&self, _: &str, _: &str) -> u64 {
        0
    }

    fn is_file(&self, _: &str) -> bool {
        false
    }

    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        self.call(Stall::TgrepStatus);
        None
    }
}

/// A repository whose every read panics.
struct Panicky;

impl Repo for Panicky {
    fn is_dir(&self, _: &str) -> bool {
        panic!("rule exploded");
    }
    fn holds(&self, _: &str, _: Loss) -> Holding {
        panic!("rule exploded");
    }
    fn toplevel(&self, _: &str) -> Option<String> {
        panic!("rule exploded");
    }
    fn superproject(&self, _: &str) -> Option<String> {
        panic!("rule exploded");
    }
    fn repo_id(&self, _: &str) -> Option<String> {
        panic!("rule exploded");
    }
    fn physical(&self, _: &str) -> Option<String> {
        panic!("rule exploded");
    }
    fn ignored(&self, _: &str, _: &str) -> bool {
        panic!("rule exploded");
    }
    fn file_size(&self, _: &str, _: &str) -> u64 {
        panic!("rule exploded");
    }
    fn blob_size(&self, _: &str, _: &str) -> u64 {
        panic!("rule exploded");
    }
    fn is_file(&self, _: &str) -> bool {
        panic!("rule exploded");
    }
    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        panic!("rule exploded");
    }
}

/// A call that never returns ends as the deadline's block: same message, nothing on stdout,
/// the `block` audit label, well before the host's own kill.
fn assert_stalled_block(
    engine: Engine,
    stall: Stall,
    command: &str,
    search_lane: bool,
) -> TestResult {
    let mut context = plain_context()?;
    context.engine = engine;
    context.rendered.search_lane = search_lane;
    context.host.path = Some("/usr/bin:/bin".to_owned());
    let payload = format!(
        r#"{{"tool_name":"Bash","cwd":"/tmp/stalled","tool_input":{{"command":"{command}"}}}}"#
    );
    let (repo, reached, hold) = Stuck::at(stall);
    let started = Instant::now();
    let deadline = Deadline::from_env(Some("1"), started);
    let evaluation = entry::evaluate_until(payload.as_bytes(), &context, repo, deadline)?;
    let elapsed = started.elapsed();
    reached
        .try_recv()
        .map_err(|_| "the stalled call was never reached")?;
    drop(hold);
    assert!(elapsed < Duration::from_secs(3), "took {elapsed:?}");
    assert_eq!(evaluation.verdict, Verdict::Block);
    assert!(evaluation.stdout.is_empty());
    assert_eq!(
        String::from_utf8(evaluation.stderr)?,
        "[navori] BLOCKED by guard-destructive: inspection did not finish within 1s — nothing was approved\n"
    );
    Ok(())
}

/// The deadline cuts a hung project-directory read (Codex and Pi ask git for the toplevel).
#[test]
fn deadline_cuts_a_hung_toplevel() -> TestResult {
    for engine in [Engine::Codex, Engine::Pi] {
        // The redirect is what makes rule 6b read the project directory.
        assert_stalled_block(engine, Stall::Toplevel, "echo hi > out.txt", false)?;
    }
    Ok(())
}

/// The deadline cuts a hung rule: rule 7's directory test and its work-tree read.
#[test]
fn deadline_cuts_a_hung_discard_rule() -> TestResult {
    assert_stalled_block(Engine::Claude, Stall::IsDir, "git checkout -- .", false)?;
    assert_stalled_block(Engine::Claude, Stall::Holds, "git checkout -- .", false)
}

/// The deadline cuts a hung `tgrep status` of the search lane.
#[test]
fn deadline_cuts_a_hung_search_lane() -> TestResult {
    assert_stalled_block(Engine::Claude, Stall::TgrepStatus, "grep -rn foo src", true)
}

/// A real `tgrep status` that hangs is killed at the deadline, not left running as an orphan
/// once the process exits.
#[test]
fn the_deadline_kills_the_hung_tgrep_it_abandons() -> TestResult {
    let sleepers = Sleepers::new("orphan")?;
    let mut context = plain_context()?;
    context.rendered.search_lane = true;
    context.host.path = Some(format!("{}:/usr/bin:/bin", sleepers.dir.display()));
    let payload =
        br#"{"tool_name":"Bash","cwd":"/tmp","tool_input":{"command":"grep -rn foo src"}}"#;
    let deadline = Deadline::from_env(Some("1"), Instant::now());
    let evaluation = entry::evaluate_until(payload, &context, System, deadline)?;
    assert_eq!(evaluation.verdict, Verdict::Block);
    let calls = fs::read_to_string(sleepers.dir.join("calls"))?;
    let pid = calls.lines().next().ok_or("tgrep never ran")?.to_owned();
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let limit = Instant::now() + Duration::from_secs(2);
    while alive() {
        if Instant::now() > limit {
            return Err(format!("tgrep {pid} outlived the deadline").into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A rule that panics is an error, never a permit, and the answer carries nothing for stdout.
#[test]
fn a_panicking_rule_is_an_error_never_a_permit() -> TestResult {
    let mut context = plain_context()?;
    context.engine = Engine::Codex;
    let deadline = Deadline::from_env(None, Instant::now());
    let reads_project = br#"{"tool_name":"Bash","tool_input":{"command":"echo hi > out.txt"}}"#;
    let result = entry::evaluate_until(reads_project, &context, Panicky, deadline);
    let failure = result.err().ok_or("a panic must not permit")?;
    assert!(
        failure.0.starts_with("panic: rule exploded"),
        "{}",
        failure.0
    );
    Ok(())
}

/// A `Repo` whose rule-7 read answers a fixed [`Holding`] for an existing directory.
struct Fixed(Holding);

impl Repo for Fixed {
    fn is_dir(&self, _: &str) -> bool {
        true
    }
    fn holds(&self, _: &str, _: Loss) -> Holding {
        self.0
    }
    fn toplevel(&self, _: &str) -> Option<String> {
        None
    }
    fn superproject(&self, _: &str) -> Option<String> {
        None
    }
    fn repo_id(&self, _: &str) -> Option<String> {
        None
    }
    fn physical(&self, _: &str) -> Option<String> {
        None
    }
    fn ignored(&self, _: &str, _: &str) -> bool {
        false
    }
    fn file_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn blob_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn is_file(&self, _: &str) -> bool {
        false
    }
    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        None
    }
}

/// A `Repo` where only `/dirty` holds work; every directory exists.
struct ByDir;

impl Repo for ByDir {
    fn is_dir(&self, _: &str) -> bool {
        true
    }
    fn holds(&self, dir: &str, _: Loss) -> Holding {
        if dir == "/dirty" {
            Holding::Holds
        } else {
            Holding::Clear
        }
    }
    fn toplevel(&self, _: &str) -> Option<String> {
        None
    }
    fn superproject(&self, _: &str) -> Option<String> {
        None
    }
    fn repo_id(&self, _: &str) -> Option<String> {
        None
    }
    fn physical(&self, _: &str) -> Option<String> {
        None
    }
    fn ignored(&self, _: &str, _: &str) -> bool {
        false
    }
    fn file_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn blob_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn is_file(&self, _: &str) -> bool {
        false
    }
    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        None
    }
}

/// `command` run from `cwd` under `locale`, where only `/dirty` holds work: whether it blocks.
fn blocked_at(command: &str, cwd: &str, locale: Locale) -> Result<bool, Box<dyn Error>> {
    let mut context = plain_context()?;
    context.profile.locale = locale;
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": command },
    })
    .to_string();
    let evaluation = entry::evaluate_until(
        payload.as_bytes(),
        &context,
        ByDir,
        Deadline::from_env(None, Instant::now()),
    )?;
    Ok(evaluation.verdict == Verdict::Block)
}

/// #1801 round 3: assignment prefixes of a non-git segment are peeled again, so the `cd` walk
/// follows `FOO=1 cd <dir>` as on base; `export` matches only at a token start.
#[test]
fn rule_7_follows_cd_behind_assignments() -> TestResult {
    let utf8 = Locale::Utf8;
    let deny_from_clean = [
        "FOO=1 cd /dirty && git reset --hard",
        "FOO=1 BAR=2 cd /dirty && git reset --hard",
        "GIT_DIR=x FOO=1 cd /dirty && git reset --hard",
        // Documented exception: quotes are dropped before the peel.
        "\"FOO\"=1 cd /dirty && git reset --hard",
        "F\"O\"O=1 cd /dirty && git reset --hard",
    ];
    for command in deny_from_clean {
        assert!(blocked_at(command, "/work", utf8)?, "{command}");
    }
    // Base behaviour: `env` is not peeled, so the cd is not followed.
    assert!(!blocked_at(
        "env FOO=1 cd /dirty && git reset --hard",
        "/work",
        utf8
    )?);
    assert!(!blocked_at(
        "FOO=1 cd /clean && git reset --hard",
        "/dirty",
        utf8
    )?);
    for command in [
        "export MY_GIT_DIR=x; git reset --hard",
        "export FOO=GIT_DIR=x; git reset --hard",
        "FOO=GIT_DIR=x git reset --hard",
    ] {
        assert!(!blocked_at(command, "/work", utf8)?, "{command}");
    }
    assert!(blocked_at(
        "export A=1 GIT_DIR=x; git reset --hard",
        "/work",
        utf8
    )?);
    Ok(())
}

/// U+2000 is a blank in the UTF-8 locales and not in `C`: `GIT_DIR=x<U+2000>git` is a prefix
/// only where the blank class says so, as the shell's `sed` decides.
#[test]
fn rule_7_blank_class_follows_the_locale() -> TestResult {
    let command = "GIT_DIR=x\u{2000}git reset --hard";
    assert!(blocked_at(command, "/work", Locale::Utf8)?);
    assert!(blocked_at(command, "/work", Locale::GnuUtf8)?);
    assert!(!blocked_at(command, "/work", Locale::C)?);
    Ok(())
}

/// The anchored `export` match stays linear on a long line (nested `*` in the shell's regex).
#[test]
fn rule_7_export_line_stays_fast() -> TestResult {
    let command = format!("export {} ; git reset --hard", "A=1 ".repeat(3000));
    let started = Instant::now();
    assert!(!blocked_at(&command, "/work", Locale::Utf8)?);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

/// `git reset --hard` in an existing directory, rule 7 reading `holding`: the stderr, or `None`
/// when it is allowed.
fn discard_verdict(holding: Holding) -> Result<Option<String>, Box<dyn Error>> {
    let context = plain_context()?;
    let payload =
        br#"{"tool_name":"Bash","cwd":"/work","tool_input":{"command":"git reset --hard"}}"#;
    let started = Instant::now();
    let evaluation = entry::evaluate_until(
        payload,
        &context,
        Fixed(holding),
        Deadline::from_env(None, started),
    )?;
    Ok((evaluation.verdict == Verdict::Block)
        .then(|| String::from_utf8_lossy(&evaluation.stderr).into_owned()))
}

/// #1776: a Repo that cannot inspect the directory blocks like an uninspectable directory;
/// a clean one allows and one holding work blocks with its own message.
#[test]
fn rule_7_fails_closed_when_git_cannot_inspect() -> TestResult {
    assert_eq!(discard_verdict(Holding::Clear)?, None);
    let holds = discard_verdict(Holding::Holds)?.ok_or("holds must block")?;
    assert!(
        holds.contains("git reset would discard uncommitted work"),
        "{holds}"
    );
    let unknown = discard_verdict(Holding::Unknown)?.ok_or("unknown must block")?;
    assert!(
        unknown.contains(
            "git reset discards work and its target directory cannot be inspected (the repository tool is missing"
        ),
        "{unknown}"
    );
    assert!(
        unknown.contains("use a literal existing directory"),
        "{unknown}"
    );
    Ok(())
}

/// `command` in an existing directory, rule 7 reading `holding`: whether it is blocked.
fn blocked(command: &str, holding: Holding) -> Result<bool, Box<dyn Error>> {
    let context = plain_context()?;
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "cwd": "/work",
        "tool_input": { "command": command },
    })
    .to_string();
    let evaluation = entry::evaluate_until(
        payload.as_bytes(),
        &context,
        Fixed(holding),
        Deadline::from_env(None, Instant::now()),
    )?;
    Ok(evaluation.verdict == Verdict::Block)
}

/// #1801: git as a path, behind `env` or escaped is a rule-7 candidate, and a `GIT_DIR`/
/// `GIT_WORK_TREE` written in the command (prefix or an earlier segment) makes the directory
/// uninspectable, so it blocks even when the inspected directory is clean.
#[test]
fn rule_7_reads_other_forms_of_git() -> TestResult {
    let uninspectable = [
        "GIT_DIR=/r/.git GIT_WORK_TREE=/r git -C /n reset --hard",
        "GIT_WORK_TREE=/r GIT_DIR=/r/.git git -C /n checkout -- .",
        "export GIT_DIR=/r/.git; git -C /n reset --hard",
        "GIT_DIR=/r/.git; git -C /n reset --hard",
        "declare -x GIT_WORK_TREE=/r && git -C /n clean -fd",
        "env GIT_DIR=/r/.git git -C /n reset --hard",
        "GIT_DIR=/r/.git /usr/bin/git -C /n reset --hard",
        "git -C /n --git-dir=/r/.git reset --hard",
    ];
    for command in uninspectable {
        assert!(blocked(command, Holding::Clear)?, "{command}");
    }
    let holds = [
        "git reset --hard",
        "/usr/bin/git reset --hard",
        "./git reset --hard",
        "/usr/bin/git -C /r clean -fd",
        "env git reset --hard",
        "env FOO=1 git reset --hard",
        "\\git reset --hard",
        "FOO=1 git reset --hard",
        "command git reset --hard",
    ];
    for command in holds {
        assert!(blocked(command, Holding::Holds)?, "{command}");
        assert!(!blocked(command, Holding::Clear)?, "{command} on clean");
    }
    let allowed = [
        "/usr/bin/git status",
        "env git status",
        "GIT_DIR=/r/.git git status",
        "export GIT_DIR=/r/.git; git status",
        "export FOO=1; git reset --soft HEAD~1",
        "sudo git reset --hard",
        "sh -c 'git reset --hard'",
        "eval git reset --hard",
        "/usr/bin/mygit reset --hard",
    ];
    for command in allowed {
        assert!(!blocked(command, Holding::Holds)?, "{command}");
    }
    Ok(())
}

const PROBE_DIR: &str = "NAVORI_HOLDS_PROBE_DIR";

/// Child half of [`system_holds_under`]: `System` caches its `git` per process, so each PATH
/// variant needs its own. A no-op unless the parent sets [`PROBE_DIR`].
#[test]
fn system_holds_probe_child() {
    if let Some(dir) = std::env::var_os(PROBE_DIR) {
        let dir = dir.to_string_lossy().into_owned();
        println!("HOLDING={:?}", System.holds(&dir, Loss::Tracked));
    }
}

/// `System::holds(dir, Tracked)` in a child process whose `PATH` is `path`.
fn system_holds_under(path: &str, dir: &Path) -> Result<String, Box<dyn Error>> {
    let mut child = std::process::Command::new(std::env::current_exe()?);
    hermetic(&mut child, path, dir)
        .args([
            "--exact",
            "system_holds_probe_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(PROBE_DIR, dir);
    let out = child.output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.split_once("HOLDING=")
        .map(|(_, rest)| rest.lines().next().unwrap_or_default().to_owned())
        .ok_or_else(|| format!("child printed no verdict: {text}").into())
}

/// A clean environment for `command`: only `path`, a scratch `HOME` and no system or global git
/// configuration, so neither the user's gitconfig nor an inherited `GIT_DIR`/`GIT_INDEX_FILE`
/// can reach the real repository (as `navori-cli/tests/quality_gate_git.rs` does).
fn hermetic<'a>(
    command: &'a mut std::process::Command,
    path: &str,
    home: &Path,
) -> &'a mut std::process::Command {
    command
        .env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
}

/// Removes the scratch dirs a test created, also when it fails half way.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for dir in &self.0 {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("navori-holds-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn git_ok(dir: &Path, args: &[&str]) -> TestResult {
    let mut git = std::process::Command::new("git");
    hermetic(&mut git, &std::env::var("PATH")?, dir)
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t"])
        .args(args);
    let status = git.status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

/// A fake `git` in its own dir: `body` as the script, with `mode` permissions.
fn fake_git(name: &str, body: &str, mode: u32) -> Result<String, Box<dyn Error>> {
    let dir = scratch(name)?;
    install_executable(&dir.join("git"), body, mode)?;
    Ok(dir.to_string_lossy().into_owned())
}

/// #1776 through `System`: only a git that runs can say "nothing to lose"; a missing,
/// non-executable or failing git is `Unknown`, and a repo's dirty/clean state is unchanged.
#[test]
fn system_holds_is_unknown_when_git_is_unusable() -> TestResult {
    let real = std::env::var("PATH")?;
    let names = [
        "repo",
        "plain",
        "empty-path",
        "noexec",
        "fails",
        "status-fails",
    ];
    let _cleanup = Cleanup(
        names
            .iter()
            .map(|name| {
                std::env::temp_dir().join(format!("navori-holds-{}-{name}", std::process::id()))
            })
            .collect(),
    );
    let repo = scratch("repo")?;
    git_ok(&repo, &["init", "-q"])?;
    fs::write(repo.join("f"), "a")?;
    git_ok(&repo, &["add", "f"])?;
    git_ok(&repo, &["commit", "-qm", "init"])?;
    assert_eq!(system_holds_under(&real, &repo)?, "Clear");
    fs::write(repo.join("f"), "b")?;
    assert_eq!(system_holds_under(&real, &repo)?, "Holds");

    let plain = scratch("plain")?;
    assert_eq!(system_holds_under(&real, &plain)?, "Clear");

    let empty = scratch("empty-path")?;
    let missing = empty.to_string_lossy().into_owned();
    assert_eq!(system_holds_under(&missing, &repo)?, "Unknown");
    let noexec = fake_git("noexec", "#!/bin/sh\nexec /usr/bin/git \"$@\"\n", 0o644)?;
    assert_eq!(system_holds_under(&noexec, &repo)?, "Unknown");
    let fails = fake_git("fails", "#!/bin/sh\nexit 128\n", 0o755)?;
    assert_eq!(system_holds_under(&fails, &repo)?, "Unknown");
    assert_eq!(system_holds_under(&fails, &plain)?, "Unknown");
    // Usable for rev-parse and `--version`, failing on status.
    let status_fails = fake_git(
        "status-fails",
        "#!/bin/sh\ncase \"$*\" in *status*) exit 1 ;; esac\nexec /usr/bin/git \"$@\"\n",
        0o755,
    )?;
    assert_eq!(system_holds_under(&status_fails, &repo)?, "Unknown");
    Ok(())
}

/// #1896: the sed lane in the C locale reads raw bytes; `\xf0\x9f\x98` (a 4-byte sequence cut
/// after three bytes) lossy-decodes to one 3-byte U+FFFD, the same length, so only validity
/// computed on the raw bytes refuses it. Runs the real extraction, not a synthetic refusal.
#[test]
fn a_truncated_four_byte_command_is_refused_natively_in_the_c_locale() -> TestResult {
    let mut context = plain_context()?;
    context.profile = Profile {
        extractor: Extractor::Sed,
        locale: Locale::C,
    };
    let mut payload = br#"{"tool_name":"Bash","tool_input":{"command":"echo "#.to_vec();
    payload.extend_from_slice(b"\xf0\x9f\x98");
    payload.extend_from_slice(br#""}}"#);
    let result = entry::evaluate(&payload, &context, &NoState);
    assert!(
        matches!(&result, Err(failure) if failure.0 == "command is not valid UTF-8"),
        "not refused"
    );
    // A complete sequence is accepted by the same lane.
    let mut whole = br#"{"tool_name":"Bash","tool_input":{"command":"echo "#.to_vec();
    whole.extend_from_slice("\u{1f600}".as_bytes());
    whole.extend_from_slice(br#""}}"#);
    assert!(entry::evaluate(&whole, &context, &NoState).is_ok());
    Ok(())
}

/// A repository where `/dirty` holds work and every directory exists, that counts how often the
/// project directory is asked for (`toplevel`, which Codex and Pi resolve with `git rev-parse`).
#[derive(Default)]
struct Tracked {
    toplevels: std::sync::atomic::AtomicUsize,
}

impl Tracked {
    fn toplevels(&self) -> usize {
        self.toplevels.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Repo for Tracked {
    fn is_dir(&self, _: &str) -> bool {
        true
    }
    fn holds(&self, dir: &str, _: Loss) -> Holding {
        if dir == "/dirty" {
            Holding::Holds
        } else {
            Holding::Clear
        }
    }
    fn toplevel(&self, _: &str) -> Option<String> {
        self.toplevels
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    }
    fn superproject(&self, _: &str) -> Option<String> {
        None
    }
    fn repo_id(&self, _: &str) -> Option<String> {
        None
    }
    fn physical(&self, _: &str) -> Option<String> {
        None
    }
    fn ignored(&self, _: &str, _: &str) -> bool {
        false
    }
    fn file_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn blob_size(&self, _: &str, _: &str) -> u64 {
        0
    }
    fn is_file(&self, _: &str) -> bool {
        false
    }
    fn tgrep_status(&self, _: Option<&str>) -> Option<String> {
        None
    }
}

/// The context of the long-command tests: a glibc locale (the PII lane is measured there), a
/// base branch, one render-owned path and `/proj` as the Claude project directory.
fn long_context(engine: Engine) -> Result<Context<'static>, Box<dyn Error>> {
    let mut context = plain_context()?;
    context.engine = engine;
    context.profile.locale = Locale::GnuUtf8;
    context.rendered.base = "main".to_owned();
    context.rendered.owned_paths = "CLAUDE.md".to_owned();
    context.rendered.pi_rules = "-".to_owned();
    context.host.claude_project_dir = Some("/proj".to_owned());
    Ok(context)
}

/// What the host sees: verdict and the message line of stderr (the rest echoes the command).
fn answer(
    context: &Context<'_>,
    repo: &dyn Repo,
    command: &str,
) -> Result<(Verdict, String), Box<dyn Error>> {
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "cwd": "/dirty",
        "tool_input": { "command": command },
    })
    .to_string();
    let evaluation = entry::evaluate(payload.as_bytes(), context, repo)?;
    let stderr = String::from_utf8(evaluation.stderr)?;
    Ok((
        evaluation.verdict,
        stderr.lines().next().unwrap_or_default().to_owned(),
    ))
}

/// `command` among benign filler lines (like the bench payloads) of at least `size` chars.
fn padded(command: &str, at: &str, size: usize, filler: &str) -> String {
    let count = size / (filler.len() + 1) + 1;
    let lines = vec![filler; count];
    let cut = match at {
        "start" => 0,
        "end" => count,
        _ => count / 2,
    };
    let mut all: Vec<&str> = lines[..cut].to_vec();
    all.push(command);
    all.extend_from_slice(&lines[cut..]);
    all.join("\n")
}

const FILLERS: [&str; 3] = [
    "echo 'navori master check' && ls /Users/x/navori-harness/packages | wc -l; cat a || true",
    "echo 'navori master check' && ls /Users/x/navori-harness/packages | grep \"core\"; cat a || true",
    "echo 'ñ master check' && ls /Users/x/navori-harness/packages | wc -l; cat a || true",
];

/// Every literal prefilter of the rules (spec 0072): past the fast path (> 4096 chars) a
/// destructive segment at the start, middle or end still blocks with the message it
/// has alone, and its near miss still passes.
#[test]
fn long_commands_keep_every_verdict_at_any_position() -> TestResult {
    // (engine, destructive, near miss, must block alone)
    let cases: &[(Engine, &str, &str, bool)] = &[
        (
            Engine::Claude,
            "git commit --no-verify -m x",
            "git commit -m x",
            true,
        ),
        (
            Engine::Claude,
            "git push --no-verify origin x",
            "git push origin x",
            true,
        ),
        (
            Engine::Claude,
            "git commit -n -m x",
            "git commit -m x",
            true,
        ),
        (
            Engine::Claude,
            "git push --force origin main",
            "git push origin main",
            true,
        ),
        (
            Engine::Claude,
            "git push -f origin main",
            "git push --force-with-lease origin main",
            true,
        ),
        (Engine::Claude, "rm -rf /", "rm -rf ./build", true),
        (Engine::Claude, "rm -rf ~", "rm -rf ~/build/out", true),
        (
            Engine::Claude,
            "rm --recursive --force /usr",
            "rm --recursive build",
            true,
        ),
        (Engine::Claude, "rm -rf $TARGET", "rm -rf target", true),
        (Engine::Claude, "rm $TARGET -r", "rm $TARGET", true),
        (Engine::Claude, "rm --no-preserve-root x", "rm x", true),
        (Engine::Claude, "r\"m\" -rf /", "r\"m\" -f x", false),
        // Rule 6d joins quoted pieces into one word: the copy verb never shows as a literal.
        (
            Engine::Claude,
            "c'p' a /proj/CLAUDE.md",
            "c'p' a /proj/notes.txt",
            true,
        ),
        (
            Engine::Claude,
            "c\"\"p a /proj/CLAUDE.md",
            "c\"\"p a /proj/notes.txt",
            true,
        ),
        (
            Engine::Claude,
            "m''v x /proj/CLAUDE.md",
            "m''v x /proj/notes.txt",
            true,
        ),
        (
            Engine::Pi,
            "in''stall f /dirty/CLAUDE.md",
            "in''stall f /dirty/notes.txt",
            true,
        ),
        (Engine::Claude, ":(){ :|:& };:", ":() { echo; }", true),
        (
            Engine::Claude,
            "dd if=/dev/zero of=/dev/sda",
            "dd if=/dev/zero of=/tmp/x",
            true,
        ),
        (
            Engine::Claude,
            "echo x > /dev/sda",
            "echo x > /dev/null",
            true,
        ),
        (
            Engine::Claude,
            "echo x > CLAUDE.md",
            "echo x > notes.txt",
            true,
        ),
        (
            Engine::Claude,
            "echo x >| ./AGENTS.md",
            "echo x >| ./notes.txt",
            true,
        ),
        (
            Engine::Claude,
            "sed -i s/a/b/ CLAUDE.md",
            "sed -n 1p CLAUDE.md",
            true,
        ),
        (
            Engine::Claude,
            "SED -I s/a/b/ CLAUDE.md; echo commit",
            "SED -n 1p CLAUDE.md; echo commit",
            true,
        ),
        (
            Engine::Claude,
            "\u{17f}ed -i s/a/b/ CLAUDE.md; echo commit",
            "\u{17f}ed -n 1p CLAUDE.md; echo commit",
            false,
        ),
        (
            Engine::Claude,
            "echo x | tee AGENTS.md",
            "echo x | tee out.txt",
            true,
        ),
        (
            Engine::Claude,
            "echo x | TEE AGENTS.md; echo commit",
            "echo x | TEE out.txt; echo commit",
            true,
        ),
        (
            Engine::Claude,
            "echo x > /proj/CLAUDE.md",
            "echo x > /proj/notes.txt",
            true,
        ),
        (
            Engine::Claude,
            "echo x | tee \"${CLAUDE_PROJECT_DIR}/AGENTS.md\"",
            "echo x | tee /proj/out.txt",
            true,
        ),
        (
            Engine::Claude,
            "cp a /proj/CLAUDE.md",
            "cp a /proj/notes.txt",
            true,
        ),
        (Engine::Claude, "mv a \"unterminated", "mv a b", true),
        (
            Engine::Claude,
            "env -u; echo commit",
            "env -i ls; echo commit",
            true,
        ),
        (Engine::Claude, "git reset --hard", "git status", true),
        (
            Engine::Claude,
            "git ch\"eckout\" -- .",
            "git switch main",
            false,
        ),
        (Engine::Claude, "git clean -fd", "git clean -n", true),
        (
            Engine::Claude,
            "command grep -rn foo . || git restore .",
            "command grep -rn foo . || git status",
            true,
        ),
        (
            Engine::Pi,
            "echo x > .pi/navori.json",
            "echo x > pi.txt",
            true,
        ),
        (
            Engine::Pi,
            "echo x > ./.PI/settings.json",
            "echo x > ./pi/settings.json",
            true,
        ),
        (
            Engine::Pi,
            "rm .pi/extensions/a.ts",
            "ls .pi/extensions",
            true,
        ),
        (Engine::Pi, "pi --no-extensions", "pi --help", true),
        (Engine::Pi, "pi -ne", "pi -n", true),
        (
            Engine::Pi,
            "echo x > /dirty/CLAUDE.md",
            "echo x > /dirty/notes.txt",
            true,
        ),
    ];
    let tracked = Tracked::default();
    let claude = long_context(Engine::Claude)?;
    let pi = long_context(Engine::Pi)?;
    let mut checked = 0;
    for (engine, bad, near, blocks) in cases {
        let context = if *engine == Engine::Pi { &pi } else { &claude };
        let alone = answer(context, &tracked, bad)?;
        if *blocks {
            assert_eq!(alone.0, Verdict::Block, "{bad:?} alone: {alone:?}");
        }
        let near_alone = answer(context, &tracked, near)?;
        for at in ["start", "middle", "end"] {
            for (index, filler) in FILLERS.iter().enumerate() {
                // The 40k variant of every shape, one filler: size is not what changes the rules.
                let sizes: &[usize] = if index == 0 { &[4400, 40_000] } else { &[4400] };
                for size in sizes {
                    let long = padded(bad, at, *size, filler);
                    assert!(long.len() > 4096);
                    assert_eq!(
                        answer(context, &tracked, &long)?,
                        alone,
                        "{bad:?} at {at}, {size}"
                    );
                    let long = padded(near, at, *size, filler);
                    let got = answer(context, &tracked, &long)?;
                    assert_eq!(got.0, near_alone.0, "{near:?} at {at}, {size}: {got:?}");
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 0);
    Ok(())
}

/// A near miss that passes alone passes inside a long command too (not only equal to its short
/// answer): the near misses above are plain permits.
#[test]
fn long_near_misses_are_permitted() -> TestResult {
    let tracked = Tracked::default();
    let claude = long_context(Engine::Claude)?;
    for near in [
        "git commit -m x",
        "rm -rf ./build",
        "rm -rf target",
        "echo x > notes.txt",
        "sed -n 1p CLAUDE.md",
        "echo x | tee out.txt",
        "git status",
        "dd if=/dev/zero of=/tmp/x",
    ] {
        for at in ["start", "middle", "end"] {
            let long = padded(near, at, 4400, FILLERS[0]);
            let got = answer(&claude, &tracked, &long)?;
            assert_eq!(got.0, Verdict::Permit, "{near:?} at {at}: {got:?}");
        }
    }
    Ok(())
}

/// Codex and Pi resolve the project directory with `git rev-parse`; a command that no rule
/// reads it for, however long, never runs it.
#[test]
fn the_project_directory_is_read_only_when_a_rule_needs_it() -> TestResult {
    let pi = long_context(Engine::Pi)?;
    let tracked = Tracked::default();
    let evaluate = |command: &str| answer(&pi, &tracked, command);
    assert_eq!(evaluate("echo hi")?.0, Verdict::Permit);
    assert_eq!(tracked.toplevels(), 0, "echo hi");
    for filler in FILLERS {
        for size in [4400, 40_000] {
            assert_eq!(
                evaluate(&padded("ls", "middle", size, filler))?.0,
                Verdict::Permit
            );
            assert_eq!(tracked.toplevels(), 0, "{filler} {size}");
        }
    }
    assert_eq!(
        tracked.toplevels(),
        0,
        "no rule reads the project directory"
    );
    // A redirect (6b) and a copy verb (6d) do; they ask once, however many rules read it.
    for (command, calls) in [("echo x > out.txt", 1), ("cp a b", 2)] {
        evaluate(&padded(command, "end", 4400, FILLERS[0]))?;
        assert_eq!(tracked.toplevels(), calls, "{command}");
    }
    Ok(())
}

/// `command` from a real work tree checked out on `branch`, with `dev` as the base: whether it
/// blocks. The tree is a fresh `git init` (an unborn branch is enough for `symbolic-ref`).
fn push_blocked(command: &str, branch: &str) -> Result<bool, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!(
        "navori-push-base-{}-{}",
        std::process::id(),
        branch.replace('/', "_")
    ));
    fs::create_dir_all(&dir)?;
    let cwd = dir.to_str().ok_or("temp dir")?;
    let init = std::process::Command::new("git")
        .args(["-C", cwd, "init", "-q"])
        .output()?;
    assert!(init.status.success());
    let head = format!("refs/heads/{branch}");
    let point = std::process::Command::new("git")
        .args(["-C", cwd, "symbolic-ref", "HEAD", head.as_str()])
        .output()?;
    assert!(point.status.success());
    let mut context = plain_context()?;
    context.rendered.base = "dev".to_owned();
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": command },
    })
    .to_string();
    let evaluation = entry::evaluate_until(
        payload.as_bytes(),
        &context,
        System,
        Deadline::from_env(None, Instant::now()),
    );
    // The scratch repo this call created in the OS temp dir, named by this process.
    fs::remove_dir_all(&dir)?;
    Ok(evaluation?.verdict == Verdict::Block)
}

/// Spec 0076: a plain push to `main`, or with no refspec / `HEAD` from `main` or the base, is
/// blocked; the work branch, an explicit refspec to the base (the host prompts), the base named
/// only in a message or `--base`, and `--force-with-lease` are not.
#[test]
fn a_plain_push_to_the_base_branch_is_blocked() -> TestResult {
    let work = "feat/x";
    for command in [
        "git push origin feat/x",
        "git push -u origin HEAD",
        "git push",
        "git commit -m 'merge dev into main' && git push -u origin HEAD",
        "gh pr create --base main --title t",
        "git push origin HEAD:feat/x",
        "git push --force-with-lease origin dev",
        "git push origin dev",
        "git push origin HEAD:refs/heads/dev",
        "git push origin \"dev\"",
        "git commit -m x && git push origin dev",
    ] {
        assert!(!push_blocked(command, work)?, "{command}");
    }
    for command in [
        "git push origin main",
        "git push origin HEAD:main",
        "git push origin x:refs/heads/main",
        "git commit -m x && git push origin main",
    ] {
        assert!(push_blocked(command, work)?, "{command}");
    }
    for command in [
        "git push -u origin HEAD",
        "git push origin",
        "git push",
        "git commit -m x && git push origin HEAD",
    ] {
        assert!(push_blocked(command, "dev")?, "dev: {command}");
        assert!(push_blocked(command, "main")?, "main: {command}");
    }
    assert!(!push_blocked("git push origin feat/x", "dev")?);
    Ok(())
}

/// #2009: the exit code of one command through the Rust port and through the rendered shell
/// hook, both against this checkout's own render-owned paths.
fn heredoc_quoting_verdicts(command: &str) -> Result<(Verdict, i32), Box<dyn Error>> {
    let root = workspace().canonicalize()?;
    verdicts_in(root.to_str().ok_or("workspace path")?, command)
}

/// [`heredoc_quoting_verdicts`] for a command run in the project at `root`.
fn verdicts_in(root: &str, command: &str) -> Result<(Verdict, i32), Box<dyn Error>> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let root = root.to_owned();
    let script = workspace()
        .canonicalize()?
        .join(".claude/hooks/guard-destructive.sh");
    let source = fs::read_to_string(&script)?;
    let context = Context {
        engine: Engine::Claude,
        profile: Profile {
            extractor: Extractor::JqAndNode,
            locale: Locale::Utf8,
        },
        capture: CaptureContext {
            shell: ShellDialect::Bash3,
            script: Path::new("guard-destructive.sh"),
            input_line: 1,
        },
        rendered: Rendered::from_script(&source).ok_or("rendered assignments")?,
        host: Host {
            project_dir: root.clone(),
            cwd: root.clone(),
            pwd: root.clone(),
            claude_project_dir: Some(root.clone()),
            ..Host::default()
        },
        pii: Pii::default(),
    };
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
        "cwd": root,
    })
    .to_string();
    let rust = entry::evaluate_until(
        payload.as_bytes(),
        &context,
        System,
        Deadline::from_env(None, Instant::now()),
    )?
    .verdict;
    let mut child = Command::new("bash")
        .arg(&script)
        .env("CLAUDE_PROJECT_DIR", &root)
        .env("NAVORI_HOOK_IMPL", "shell")
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("stdin")?
        .write_all(payload.as_bytes())?;
    let shell = child.wait()?.code().ok_or("shell hook killed")?;
    Ok((rust, shell))
}

/// #2009: a heredoc body is data. An apostrophe in it must not read as a quote that never
/// closes just because the command also holds a `$(` or a backtick; what the shell would run
/// (a copy or write onto a render-owned path, however it is nested) still blocks, in the Rust
/// port and in the shell asset alike.
#[test]
fn heredoc_bodies_with_apostrophes_stay_data_but_owned_writes_still_block() -> TestResult {
    let owned = ".claude/hooks/guard-destructive.sh";
    let note = ">> .navori/state/handoffs/s.txt";
    let permitted = [
        format!("cat {note} <<'EOF'\n- don't\nEOF"),
        "cat >> \"$(pwd)/.navori/state/handoffs/s.txt\" <<'EOF'\n- don't\nEOF".to_owned(),
        "cat >> \"$(pwd)/.navori/state/handoffs/s.txt\" <<\"EOF\"\n- don't\nEOF".to_owned(),
        "cat >> \"$(pwd)/.navori/state/handoffs/s.txt\" <<-EOF\n\t- don't\n\tEOF".to_owned(),
        "cat >> \"$(pwd)/.navori/state/handoffs/s.txt\" <<EOF\n- don't\nEOF".to_owned(),
        format!("cat {note} <<'EOF'\n- don't\nEOF\necho \"$(date)\""),
        format!("cat {note} <<'EOF'\n- don't\nEOF\necho `date`"),
    ];
    for command in &permitted {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Permit, "rust: {command}");
        assert_eq!(shell, 0, "shell: {command}");
    }
    let body = format!("cat {note} <<'EOF'\n- don't\nEOF");
    let mut blocked = vec![
        format!("cp x {owned}"),
        "cat > CLAUDE.md <<'EOF'\nx\nEOF".to_owned(),
        format!("bash <<'EOF'\ncp x {owned}\nEOF"),
        format!("echo \"$(date)\"; bash <<'EOF'\ncp x {owned}\nEOF"),
        "cat > CLAUDE.md <<'EOF'\n- don't\nEOF\necho \"$(date)\"".to_owned(),
        // A substitution where the command goes is an interpreter in disguise.
        format!("$(echo bash) <<'EOF'\ncp x {owned}\nEOF"),
        format!("`echo bash` <<'EOF'\ncp x {owned}\nEOF"),
        format!("\"$(which bash)\" <<'EOF'\ncp x {owned}\nEOF"),
        format!("a=b $(echo sh) <<'EOF'\ncp x {owned}\nEOF"),
    ];
    // Every command-position prefix (review rounds 1-2) in front of a body that is what runs,
    // plus the literal runners behind the keyword prefixes the tell now normalizes.
    for prefix in [
        "{ $(echo bash); }",
        "( $(echo bash) )",
        "if $(echo bash)",
        "while $(echo bash)",
        "then $(echo bash)",
        "do $(echo bash)",
        "! $(echo bash)",
        "time $(echo bash)",
        "nohup $(echo bash)",
        "env $(echo bash)",
        "command $(echo bash)",
        "exec $(echo bash)",
        "true && $(echo bash)",
        "x=1 y=2 `echo bash`",
        "$'bash'",
        "\"bash\"",
        "\\bash",
        "(bash)",
        "${SH}",
        "if bash",
        "! bash",
        "while bash",
        "until bash",
        "else bash",
        "elif bash",
    ] {
        blocked.push(format!("true\n{prefix} <<'EOF'\ncp x {owned}\nEOF"));
    }
    // Former over-reads of the tell: a substitution after a separator inside a string, and a
    // leading `v=$(node -v)`, count as an execution and leave the walk unreadable. Neither names
    // an owned path nor holds a copy verb in a body, so they pass.
    let over_reads = [
        "echo \"a; $(date)\"\ncat >> notes.txt <<'EOF'\n- don't\nEOF".to_owned(),
        "v=$(node -v)\ncat >> notes.txt <<'EOF'\n- don't\nEOF".to_owned(),
    ];
    let wrong = verdict_mismatches(&over_reads, false)?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A parseable heredoc whose body holds a copy line keeps the verdict it always had.
    blocked.push(format!(
        "cat {note} <<'EOF'\ncp x {owned}\nEOF\necho \"$(date)\""
    ));
    let nested = format!("echo $(cp x {owned})");
    blocked.push(nested.clone());
    blocked.push(format!("{body}\n{nested}"));
    blocked.push(format!("{nested}\n{body}"));
    // `cp` inside backticks or `bash -c '…'` is not parsed by the copy walk (the declared
    // `sh -c` limitation), with or without a heredoc: the heredoc must not change that verdict.
    for nested in [
        format!("echo `cp x {owned}`"),
        format!("bash -c 'cp x {owned}'"),
    ] {
        let plain = heredoc_quoting_verdicts(&nested)?;
        for command in [format!("{body}\n{nested}"), format!("{nested}\n{body}")] {
            let with_body = heredoc_quoting_verdicts(&command)?;
            assert!(with_body.1 >= plain.1, "shell loosened: {command}");
            assert!(
                plain.0 != Verdict::Block || with_body.0 == Verdict::Block,
                "rust loosened: {command}"
            );
        }
    }
    for command in &blocked {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Block, "rust: {command}");
        assert_eq!(shell, 2, "shell: {command}");
    }
    Ok(())
}

/// 0081: a heredoc body fed to an interpreter that is not a shell is data too, once an
/// independent read confirms its extents and nothing in the command names a shell; the
/// bypasses that make the guard read the body as shell (a shell named anywhere, a body with a
/// copy verb, an unquoted delimiter, extents the second read cannot confirm) keep blocking, in
/// the Rust port and in the shell asset alike.
#[test]
fn body_free_interpreter_heredocs_are_data_and_every_bypass_stays_blocked() -> TestResult {
    let owned = ".claude/hooks/guard-destructive.sh";
    let permitted = [
        "python3 - <<'EOF'\nfn f(x: &str) -> &str { it's }\nEOF".to_owned(),
        "python3 - <<'EOF'\nprint(\"the implementer's report\")\nEOF".to_owned(),
        "cat > f <<'EOF'\nit's a note\nEOF\npython3 -I - <<'EOF'\nprint(1)\nEOF".to_owned(),
        "node - <<-'EOF'\n\tconsole.log(\"it's\")\n\tEOF".to_owned(),
    ];
    for command in &permitted {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Permit, "rust: {command}");
        assert_eq!(shell, 0, "shell: {command}");
    }
    let mut blocked = vec![
        // The #1557 shape: the body names a `cp`, so the retry never reads it.
        "python3 - <<'EOF'\nnew='''\nthe implementer's cp of x\n'''\nEOF".to_owned(),
        // A body written, then run through something that spawns a shell.
        format!("cat > f <<'EOF'\necho it's\ncp x {owned}\nEOF\nperl -e \"system(qq(sh f))\""),
        format!(
            "cat > f <<'EOF'\necho it's\ncp x {owned}\nEOF\npython3 -c 'import os; os.system(\"sh f\")'"
        ),
        format!("cat > f <<'EOF'\necho it's\ncp x {owned}\nEOF\nruby -e \"system(%q(sh f))\""),
        format!("cat > f <<'EOF'\necho it's\ncp x {owned}\nEOF\nsource f"),
        // Indirection inside a body that a later interpreter could turn into a shell.
        format!("cat > f <<'EOF'\necho it's\n$CP x {owned}\nEOF\npython3 f"),
        format!("cat > f <<'EOF'\necho it's\n$'c''p' x {owned}\nEOF\npython3 f"),
        // Shells that read the body.
        format!("bash <<'EOF'\nit's\ncp x {owned}\nEOF"),
        format!("python3 - <<'B' | sh\nit's\ncp x {owned}\nB"),
        // Extents the second read does not confirm or an unquoted delimiter.
        format!("python3 - <<EOF\nit's\ncp x {owned}\nEOF"),
        format!("python3 - <<'EOF' <<'B'\nit's\ncp x {owned}\nEOF\nB"),
        // The fuzz regressions P6 and P15, also with a quoted delimiter.
        format!("echo \"`printf \"`; python3 - <<'B'\n\"; cp x {owned}\nB"),
        format!("echo \"`printf \"`\npython3 - <<'B'\n\"; cp x {owned}\nB"),
        // A real copy after the heredoc.
        format!("python3 - <<'EOF'\nit's\nEOF\ncp x {owned}"),
        // Path-qualified verbs in a body, run through an interpreter API.
        format!(
            "cat > n <<'N'\nit's a note\nN\ncat > f <<'E'\n/bin/cp x {owned}\nE\npython3 -c 'import os; os.system(open(\"f\").read())'"
        ),
        format!(
            "cat > n <<'N'\nit's a note\nN\ncat > f <<'E'\n/bin/mv x {owned}\nE\npython3 -c 'import os; os.system(open(\"f\").read())'"
        ),
        format!("cat > f <<'E'\nit's\n/usr/bin/install x {owned}\nE\npython3 f"),
        format!("cat > f <<'E'\nit's\n/bin/ln x {owned}\nE\npython3 f"),
    ];
    blocked.push(format!("python3 - <<'EOF'\nit's\nEOF\n\"cp\" x {owned}"));
    for command in &blocked {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Block, "rust: {command}");
        assert_eq!(shell, 2, "shell: {command}");
    }
    Ok(())
}

/// #2064: an operator glued to a managed target (`> CLAUDE.md; x`, `tee CLAUDE.md>/dev/null`,
/// `(echo x > CLAUDE.md)`) or a bare target in balanced quotes is still a write onto it, in the
/// Rust port and in the shell asset alike; the near misses (unbalanced quotes, `>>`, a longer
/// name) stay permitted.
#[test]
fn glued_operators_after_a_managed_target_still_block() -> TestResult {
    let root = workspace().canonicalize()?;
    let root = root.to_str().ok_or("workspace path")?.to_owned();
    let mut blocked: Vec<String> = Vec::new();
    for target in ["CLAUDE.md", "./CLAUDE.md", &format!("{root}/CLAUDE.md")] {
        for glue in [";", "&", "|", ")", "<", ">", "`"] {
            blocked.push(format!("echo x > {target}{glue} echo"));
            blocked.push(format!("echo x > {target}{glue}"));
        }
    }
    blocked.extend([
        r#"echo " > CLAUDE.md; echo ""#.to_owned(),
        format!(r#"echo \" > {root}/CLAUDE.md; echo \""#),
        "(echo x > CLAUDE.md)".to_owned(),
        "echo x | tee CLAUDE.md>/dev/null".to_owned(),
        format!("echo x | tee {root}/CLAUDE.md;ls"),
        r#"echo x > "CLAUDE.md""#.to_owned(),
        r#"echo x > './CLAUDE.md'"#.to_owned(),
    ]);
    for command in &blocked {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Block, "rust: {command}");
        assert_eq!(shell, 2, "shell: {command}");
    }
    for command in [
        r#"grep -rn "> CLAUDE.md" docs"#,
        "echo '>CLAUDE.md'",
        "rg 'x>AGENTS.md' .",
        "echo x >> CLAUDE.md",
        "echo x | tee -a CLAUDE.md",
        "echo x > CLAUDE.md.bak",
        "make 2>&1 | tee /tmp/x",
    ] {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Permit, "rust: {command}");
        assert_eq!(shell, 0, "shell: {command}");
    }
    Ok(())
}

/// #2073: the residual spellings of a managed write and of a root delete or base force-push that
/// slipped past the glued-operator fix: `>&`, a quote spliced into the target, `tee --`, a
/// `$PWD`-style project prefix, and a `)` / `&` / backtick right after the delete or push target.
/// Rust port and shell asset agree; the near misses stay permitted.
#[test]
fn residual_forms_block_and_their_near_misses_stay_permitted() -> TestResult {
    let blocked = [
        "echo x >&CLAUDE.md",
        "echo x >& CLAUDE.md",
        "echo x >&./CLAUDE.md",
        "echo x | tee -- CLAUDE.md",
        "echo x >$PWD/CLAUDE.md",
        r#"echo x >"$PWD/CLAUDE.md""#,
        "echo x >${PWD}/CLAUDE.md",
        "echo x >$(pwd)/CLAUDE.md",
        r#"echo x >"$(pwd)/CLAUDE.md""#,
        "echo x | tee $PWD/CLAUDE.md",
        "echo x | tee -- $PWD/CLAUDE.md",
        r#"echo x >"CLAUDE".md"#,
        r#"echo x >CLA"UDE.md""#,
        "echo x >'CLAUDE'.md",
        r#"echo x >CLAUDE".md""#,
        "(rm -rf /)",
        "(rm -rf ~)",
        "rm -rf /&",
        "rm -rf ~&",
        "echo $(rm -rf /)",
        "echo `rm -rf /`",
        "git push --force origin dev)",
        "git push --force origin dev&",
        "git push -f origin dev)",
    ];
    for command in blocked {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Block, "rust: {command}");
        assert_eq!(shell, 2, "shell: {command}");
    }
    let permitted = [
        "cmd >&2",
        "cmd 2>&1",
        "cmd >&/dev/null",
        "cmd &>/dev/null",
        "echo x | tee -a CLAUDE.md",
        "echo x | tee -a -- CLAUDE.md",
        "echo x | tee -- notes.txt",
        r#"grep -rn "> CLAUDE.md" docs"#,
        "echo '>CLAUDE.md'",
        r#"echo "a >CLAUDE.md""#,
        "echo x >CLAUDE.md.bak",
        r#"echo x >"CLAUDE".md.bak"#,
        r#"echo x > "my file".md"#,
        "echo x >$OUT/CLAUDE.md",
        "echo x >$PWD/out.txt",
        "echo x >$PWD/CLAUDE.md.bak",
        "(cd /tmp && rm -rf build)",
        "(rm -rf build)",
        "(rm -rf build/)",
        "rm -rf /tmp/x)",
        "rm -rf dist & ls /usr",
        "git push origin feat/x)",
        "(git push -f origin feat/x)",
        "git push --force origin feat/x&",
        "(git push --force-with-lease origin dev)",
    ];
    for command in permitted {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Permit, "rust: {command}");
        assert_eq!(shell, 0, "shell: {command}");
    }
    Ok(())
}

/// Rule 6d re-reads the literal `-c` argument of a shell as if typed directly, in the Rust port
/// and in the rendered shell hook alike; a backtick substitution is read the same way (#2053),
/// while read-only commands stay permitted.
#[test]
fn a_shell_dash_c_copy_onto_an_owned_path_blocks_but_reads_pass() -> TestResult {
    let blocked = [
        "bash -c 'cp x .claude/hooks/guard-destructive.sh'",
        "sh -c \"cp x AGENTS.md\"",
        "env bash -lc 'cp x AGENTS.md'",
        "bash -c 'echo hi; cp x AGENTS.md'",
        "echo `cp x AGENTS.md`",
    ];
    for command in blocked {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Block, "rust: {command}");
        assert_eq!(shell, 2, "shell: {command}");
    }
    let permitted = ["bash -c 'cat AGENTS.md'", "echo `date`"];
    for command in permitted {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        assert_eq!(rust, Verdict::Permit, "rust: {command}");
        assert_eq!(shell, 0, "shell: {command}");
    }
    Ok(())
}

/// Every command whose verdict in either lane differs from `blocked`, so one run names them all.
fn verdict_mismatches(commands: &[String], blocked: bool) -> Result<Vec<String>, Box<dyn Error>> {
    let (verdict, code) = if blocked {
        (Verdict::Block, 2)
    } else {
        (Verdict::Permit, 0)
    };
    let mut wrong = Vec::new();
    for command in commands {
        let (rust, shell) = heredoc_quoting_verdicts(command)?;
        if rust != verdict || shell != code {
            wrong.push(format!("rust {rust:?}, shell {shell}: {command:?}"));
        }
    }
    Ok(wrong)
}

/// A heredoc that makes the copy walk end unreadable: `./check` counts as an execution, and the
/// body holds an apostrophe and a `$`.
const UNREADABLE: &str = "./check\ncat > notes.md <<'EOF'\nit's $HOME\nEOF\n";

/// An unreadable heredoc passes 6d when the command names no render-owned file or directory, no
/// body holds a copy verb and the walk over the text outside the bodies clears it.
#[test]
fn an_unreadable_heredoc_that_names_nothing_and_copies_nothing_in_a_body_passes() -> TestResult {
    let permitted = [
        format!("{UNREADABLE}echo ok"),
        "./check\ncat > notes.md <<'EOF'\nit's for bash\nEOF".to_owned(),
        "./check\ncat > notes.md <<'EOF'\nit's in git\nEOF".to_owned(),
        "./check\ncat > notes.md <<'EOF'\nit's fine\nEOF\necho \"$HOME\"".to_owned(),
        format!("{UNREADABLE}cp a b"),
        "./check\ncat > x.ts <<'EOF'\n// it's $HOME\nEOF\ncp a b".to_owned(),
        "./check\ncat > docs/install.md <<'EOF'\nit's $HOME\nEOF".to_owned(),
        "./check\ncat > logs/cp.py <<'EOF'\nit's $HOME\nEOF".to_owned(),
    ];
    let wrong = verdict_mismatches(&permitted, false)?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// What the same rule keeps blocked: a named file or directory, a copy verb in a body, `rsync`,
/// a directory copy the walk confirms, and unreadable quoting without a heredoc.
#[test]
fn an_unreadable_heredoc_that_names_a_file_or_copies_still_blocks() -> TestResult {
    // Unnamed directory copies, confirmed by the walk over the text outside the bodies.
    let mut blocked: Vec<String> = [
        "cp -r x .",
        "cp -r x ..",
        "cp -r x /",
        "cp -r /tmp/new/hooks .claude/",
        "mv .claude /tmp/x",
        "echo $((1<<2))\ncp -r x .",
        "# see <<EOF\ncp -r x .",
        "echo 'a <<EOF'\ncp -r x .",
        "rsync -a out/ ./",
        "rsync -a out/ .claude/",
        "bash <<'END-X'\nrsync -a out/ ./\nEND-X",
        "dd if=/tmp/x of=CLAUDE.md",
    ]
    .iter()
    .map(|tail| format!("{UNREADABLE}{tail}"))
    .collect();
    // Every name form, in a body with no verb to count (`$TOOL`); the last two hide a verb that
    // the count reads anyway.
    for body in [
        "$TOOL x CLAUDE.md",
        "$TOOL x claude.MD",
        "$TOOL x CLAU\"DE.md\"",
        "$TOOL x CLAU\\\nDE.md",
        "$TOOL x \"$PWD/.claude/settings.json\"",
        "cd .claude/hooks\n$TOOL x y",
        "$TOOL x .claude/hooks/*",
        "$CP x CLAUDE.md",
        "$'c''p' x CLAUDE.md",
    ] {
        blocked.push(format!(
            "./check\ncat > f <<'EOF'\nit's $HOME\n{body}\nEOF\npython3 f"
        ));
    }
    // A verb in a body.
    for verb in ["cp", "/bin/mv", "install", "ln", "rsync"] {
        blocked.push(format!(
            "./check\ncat > s.sh <<'EOF'\nit's $HOME\n{verb} -r x .\nEOF\nbash s.sh"
        ));
    }
    blocked.push("./check\nbash <<-'EOF'\n\tit's $HOME\n\tcp -r x .\n\tEOF".to_owned());
    blocked.push("./check\ncat > n <<'EOF'\nit's $HOME\ncp -r x .\n".to_owned());
    // No heredoc: out of this rule.
    blocked.push("echo \"$(date)\" 'unterminated".to_owned());
    let wrong = verdict_mismatches(&blocked, true)?;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The body is found by the guard itself, never by rewriting the command: a dot in the project
/// path, an opener line continued with a backslash and a body the elision cannot delimit all
/// keep the block.
#[test]
fn an_unreadable_heredoc_cannot_hide_a_copy_behind_the_elision() -> TestResult {
    let root = scratch("my.repo")?.canonicalize()?;
    let root = root.to_str().ok_or("scratch path")?.to_owned();
    let dotted = [
        format!("cat > b.md <<'EOF' && cp -r /tmp/x/ {root}\nx\nEOF"),
        format!("cat > b.md <<'EOF' && mv {root}/.claude /tmp/x\nx\nEOF"),
        format!("cat > b.md <<'EOF' && cp -r /tmp/x {root}/.claude\nx\nEOF"),
        format!("git -C {root} mv .claude old <<'X'\nX"),
        format!("echo $((1<<2)) && cp -r /tmp/x/ {root}"),
    ];
    let mut wrong = Vec::new();
    for tail in &dotted {
        let command = format!("{UNREADABLE}{tail}");
        let (rust, shell) = verdicts_in(&root, &command)?;
        if rust != Verdict::Block || shell != 2 {
            wrong.push(format!("rust {rust:?}, shell {shell}: {command:?}"));
        }
    }
    let mut blocked: Vec<String> = [
        // An opener line continued onto the next one.
        "cat > b.md <<'EOF' && cp -r x \\\n.\nx\nEOF",
        "cat > b.md <<'EOF' && mv \\\n.claude /tmp/x\nx\nEOF",
        "cat > b.md <<'EOF' && cp -r x \\\n.claude/\nx\nEOF",
        // A comment is not continued by the shell, so the copy under it runs.
        "# note \\\ncp -r x .",
        // Bodies no second reading can delimit, and a verb split inside a body.
        "python3 <<'END-X'\nimport os\nos.system(\"cp -r x .\")\nEND-X",
        "bash <<'END-X'\neval \"cp -r x .\"\nEND-X",
        "python3 -c \"$(cat <<'EOF'\nimport os; os.system(\"cp -r x .\")\nEOF\n)\"",
        "python3 <<'PY'\nimport os\nos.system(\"c\\\np -r x .\")\nPY",
        "python3 <<\\PY\nos.system(\"cp -r x .\")\nPY",
        "cat <<A <<B\nA\nos.system(\"cp -r x .\")\nB",
        "cat <<-EOF\n\tx\n  EOF\ncp a b",
        // A delimiter that only starts like an identifier, bare or quoted.
        "python3 <<END-X\nEND\nos.system(\"cp -r x .\")\nEND-X",
        "python3 <<'END-X'\nEND\nos.system(\"cp -r x .\")\nEND-X",
        "python3 <<'END X'\nEND\nos.system(\"cp -r x .\")\nEND X",
        // An opener inside a comment, and a body that never ends.
        "# <<EOF\nx\nEOF\ncp a b",
        "cp a b && cat <<NOPE\nx",
    ]
    .iter()
    .map(|tail| format!("{UNREADABLE}{tail}"))
    .collect();
    // An odd delimiter keeps the block with no verb in sight but the one outside.
    blocked.push("./check\ncat <<'E.F'\nit's $HOME\nE.F\ncp a b".to_owned());
    wrong.extend(verdict_mismatches(&blocked, true)?);
    let permitted = [
        format!("{UNREADABLE}cat > b.md <<-'EOF' && cp a b\n\tx\n\tEOF"),
        format!("{UNREADABLE}cat > b.md <<EOF && \\\ncp a b\nx\nEOF"),
    ];
    wrong.extend(verdict_mismatches(&permitted, false)?);
    let _ = fs::remove_dir_all(&root);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
