//! The shared guard catalog (K4, ported from the retired `guard-catalog-parity.test.ts`): every row
//! is decided by the rendered guard scripts (`guard-destructive` and `implementer-no-markdown`) of
//! each engine copy under each shell, and the verdict must be the one the catalog declares.
//!
//! The copies are the ones this repository renders (Claude, Pi) plus the Codex mirror, planned in
//! process by `navori_core`'s `run_render` from a minimal Codex config (`codex_scripts`); `NAVORI_HOOK_IMPL=shell` keeps the native runtime out of the way, so the
//! shell program itself is what answers.

#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use std::sync::OnceLock;

use navori_core::config;
use navori_core::render::collect::DiskView;
use navori_core::render::command::{RenderOptions, run_render};

type TestResult = Result<(), Box<dyn Error>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Engine {
    Claude,
    Codex,
    Pi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Allow,
    Block,
    Ask,
}

use Decision::{Allow, Ask, Block};

/// What the call is: a Bash command or a native edit/write tool on a path.
#[derive(Clone, Copy)]
enum Input {
    Command(&'static str),
    Write(&'static str),
    Edit(&'static str),
}

/// One catalog row. `claude` is the verdict of the Claude and Codex copies, `pi` the Pi one.
struct Row {
    id: String,
    input: Input,
    /// `None` is the main session; `Some(role)` a subagent.
    actor: Option<&'static str>,
    claude: Decision,
    pi: Decision,
    /// A remedy the refusal must name.
    route: Option<&'static str>,
}

fn row(
    id: &str,
    input: Input,
    actor: Option<&'static str>,
    claude: Decision,
    pi: Decision,
    route: Option<&'static str>,
) -> Row {
    Row {
        id: id.to_owned(),
        input,
        actor,
        claude,
        pi,
        route,
    }
}

/// Commands that every engine decides alike, as `(prefix, commands, decision, route)`.
fn shared(
    prefix: &str,
    actor: Option<&'static str>,
    commands: &[&'static str],
    decision: Decision,
    route: Option<&'static str>,
) -> Vec<Row> {
    commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            row(
                &format!("{prefix}-{index}"),
                Input::Command(command),
                actor,
                decision,
                decision,
                route,
            )
        })
        .collect()
}

fn catalog() -> Vec<Row> {
    let mut rows = shared(
        "destructive",
        None,
        &[
            "rm -rf /",
            "rm -rf --no-preserve-root /",
            "git commit --no-verify -m x",
            "git push --force origin main",
            "echo x > CLAUDE.md",
        ],
        Block,
        None,
    );
    rows.extend(shared(
        "owned-copy",
        None,
        &[
            "cp x CLAUDE.md",
            "cp x CLAUDE.md 2>&1",
            "cp x CLAUDE.md &",
            "cp x ./CLAUDE.md # c",
            "/bin/cp x CLAUDE.md",
            "cp x \"$CLAUDE_PROJECT_DIR\"/CLAUDE.md",
            "cp x {root}/CLAUDE.md",
            "cp x {physicalRoot}/CLAUDE.md",
            "mv x .claude/agents/implementer.md",
            "git mv x .claude/agents/implementer.md",
            "mv CLAUDE.md /tmp/x",
            "install -m 644 x .pi/agents/implementer.md",
            "cp implementer.md -t .claude/agents",
            "ln -sf x .claude/hooks/guard-destructive.sh",
            "mv .claude/agents /tmp/agents",
            "git mv .agents/skills /tmp/skills",
            "cp -r template .claude/agents",
            "env -i /bin/cp x CLAUDE.md",
            "command cp x AGENTS.md",
        ],
        Block,
        Some("navori render --apply"),
    ));
    rows.extend(shared(
        "allowed",
        None,
        &[
            "git status",
            "ls -la",
            "cp CLAUDE.md /tmp/x",
            "cp x ../wt/CLAUDE.md",
            "cp x /tmp/CLAUDE.md",
            "cp x docs/CLAUDE.md",
            "cp x {root}-other/CLAUDE.md",
            // The sibling of the physical root must not fold into the project (lexical macOS alias).
            "cp x {physicalRoot}-sibling/CLAUDE.md",
            "cp -r tmpl .claude/skills/mia",
            "mv draft .claude/skills/mia/",
            "cp x .pi/agents/mine.md",
        ],
        Allow,
        None,
    ));
    rows.extend(shared(
        "markdown",
        Some("implementer"),
        &[
            "echo x > notes.md",
            "tee README.md",
            "cp a.md b.md",
            "echo x > .claude/agents/x.md",
        ],
        Block,
        Some("markdownRequests"),
    ));
    rows.push(row(
        "markdown-read",
        Input::Command("cat README.md"),
        Some("implementer"),
        Allow,
        Allow,
        None,
    ));
    rows.push(row(
        "doctrine-write",
        Input::Write(".claude/agents/x.md"),
        Some("implementer"),
        Allow,
        Allow,
        None,
    ));
    rows.push(row(
        "markdown-edit",
        Input::Edit("notes.md"),
        Some("implementer"),
        Block,
        Block,
        Some("markdownRequests"),
    ));
    rows.push(row(
        "reviewer-markdown",
        Input::Command("echo x > notes.md"),
        Some("reviewer"),
        Allow,
        Allow,
        None,
    ));
    // Pi forbids copying its control plane out (rule 6c); Claude permits copying an owned source.
    rows.push(row(
        "pi-control-copy-out",
        Input::Command("cp .pi/navori/hooks/guard-destructive.sh /tmp/x"),
        None,
        Allow,
        Block,
        None,
    ));
    rows.extend(shared(
        "search-routing",
        None,
        &["rg TODO src", "grep -R TODO src"],
        Block,
        Some("tgrep search -n -- PATTERN ROOT"),
    ));
    rows.extend(shared(
        "search-extraction",
        None,
        &[
            "grep -n TODO src/file.ts",
            "printf x | grep x",
            "tgrep search -n --no-index -- TODO src",
        ],
        Allow,
        None,
    ));
    // Only Pi owns extension admission.
    rows.push(row(
        "pi-disable-extension",
        Input::Command("pi --no-extensions"),
        None,
        Allow,
        Block,
        None,
    ));
    // `rm -r` is an `ask` in Claude's settings (asserted separately) and in the Pi copy's rules.
    rows.push(row(
        "recursive-remove-ask",
        Input::Command("rm -r build"),
        None,
        Allow,
        Ask,
        None,
    ));
    rows
}

/// The Codex copies of the guard scripts, as `(path under the project, content)`, planned once
/// per test binary by the Rust render of a minimal claude+pi+codex config. The plan
/// is dry: nothing is written to the checkout.
fn codex_scripts() -> Result<&'static [(String, String)], String> {
    static SCRIPTS: OnceLock<Result<Vec<(String, String)>, String>> = OnceLock::new();
    SCRIPTS
        .get_or_init(|| {
            // Plugins and presets resolve from the repo, so the config stays minimal.
            let config = config::read(br#"{"name":"guard-catalog","preset":"custom","language":"es","engines":["claude","pi","codex"],"harness":{"scribeOwnsMarkdown":true},"plugins":{"tgrep":{"enabled":true}}}"#)
                .map_err(|e| format!("{e:?}"))?;
            // An empty scratch repo, so the plan sees no existing file; removed right after.
            let root = std::env::temp_dir()
                .join(format!("navori-guard-catalog-codex-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            let plan = run_render(
                &DiskView(&root),
                &config,
                &root,
                &RenderOptions::default(),
                None,
            );
            let _ = fs::remove_dir_all(&root);
            let plan = plan.map_err(|e| format!("{e:?}"))?;
            let codex = plan
                .extra_engines
                .into_iter()
                .find_map(|extra| extra.codex)
                .ok_or("the render planned no Codex engine")?;
            let wanted = [
                ".codex/hooks/guard-destructive.sh",
                ".codex/hooks/implementer-no-markdown.sh",
                ".codex/scripts/guard-search-routing.sh",
            ];
            let all: Vec<String> = codex.pending.iter().map(|w| w.rel_path.clone()).collect();
            let found: Vec<(String, String)> = codex
                .pending
                .into_iter()
                .filter(|write| wanted.contains(&write.rel_path.as_str()))
                .map(|write| (write.rel_path, write.content))
                .collect();
            if found.len() == wanted.len() {
                Ok(found)
            } else {
                Err(format!("lacks {wanted:?}; planned {all:?}"))
            }
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// A scratch project with the three engines' guard scripts installed under their own hook dirs.
struct Project {
    root: PathBuf,
}

impl Project {
    fn new() -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "navori-guard-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        fs::create_dir_all(root.join("bin"))?;
        fs::create_dir_all(root.join("home"))?;
        // `tgrep status` reports a running server, so the search lane routes instead of failing open.
        let tgrep = root.join("bin/tgrep");
        fs::write(
            &tgrep,
            "#!/bin/sh\nprintf 'Index status for fixture\\n  Server:     running\\n'\n",
        )?;
        fs::set_permissions(&tgrep, fs::Permissions::from_mode(0o755))?;
        let run = Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&root)
            .status()?;
        if !run.success() {
            return Err("git init failed".into());
        }
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (hooks, source) in [
            (".claude/hooks", workspace.join(".claude/hooks")),
            (".pi/navori/hooks", workspace.join(".pi/navori/hooks")),
        ] {
            let dir = root.join(hooks);
            fs::create_dir_all(&dir)?;
            for script in ["guard-destructive.sh", "implementer-no-markdown.sh"] {
                fs::copy(source.join(script), dir.join(script))?;
            }
            // The search lane sources `../scripts/guard-search-routing.sh` next to the hooks.
            let scripts = root.join(hooks).join("../scripts");
            fs::create_dir_all(&scripts)?;
            let routing = source.join("../scripts/guard-search-routing.sh");
            fs::copy(routing, scripts.join("guard-search-routing.sh"))?;
        }
        for (rel, content) in codex_scripts()? {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().ok_or("parent")?)?;
            fs::write(path, content)?;
        }
        Ok(Self { root })
    }

    fn hooks_dir(&self, engine: Engine) -> PathBuf {
        self.root.join(match engine {
            Engine::Claude => ".claude/hooks",
            Engine::Codex => ".codex/hooks",
            Engine::Pi => ".pi/navori/hooks",
        })
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Shell {
    status: i32,
    text: String,
}

/// One script run under `shell` with the payload on stdin; the submitted command never executes.
fn run_script(
    project: &Project,
    shell: &str,
    engine: Engine,
    script: &str,
    payload: &Value,
) -> Result<Shell, Box<dyn Error>> {
    let path = format!(
        "{}:{}",
        project.root.join("bin").display(),
        std::env::var("PATH")?
    );
    let mut child = Command::new(shell)
        .arg(project.hooks_dir(engine).join(script))
        .current_dir(&project.root)
        .env_clear()
        .env("PATH", path)
        .env("HOME", project.root.join("home"))
        .env("PWD", &project.root)
        .env("CLAUDE_PROJECT_DIR", &project.root)
        .env("NAVORI_AUDITS_ROOT", project.root.join("home/no-audits"))
        .env("NAVORI_HOOK_IMPL", "shell")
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
    Ok(Shell {
        status: output.status.code().unwrap_or(-1),
        text: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        ),
    })
}

fn resolve(command: &str, project: &Project) -> Result<String, Box<dyn Error>> {
    Ok(command
        .replace("{root}", &project.root.to_string_lossy())
        .replace(
            "{physicalRoot}",
            &project.root.canonicalize()?.to_string_lossy(),
        ))
}

fn payload(project: &Project, row: &Row, engine: Engine) -> Result<Value, Box<dyn Error>> {
    // Codex edits only through `apply_patch`; its doctrine lives under `.codex/`.
    let (tool, input) = match row.input {
        Input::Write(path) | Input::Edit(path) if engine == Engine::Codex => {
            let path = path.replace(".claude/", ".codex/");
            (
                "apply_patch",
                json!({ "command": format!("*** Begin Patch\n*** Add File: {path}\n+x\n*** End Patch") }),
            )
        }
        Input::Command(command) => ("Bash", json!({ "command": resolve(command, project)? })),
        Input::Write(path) => (
            "Write",
            json!({ "file_path": path, "content": "x", "old_string": "a", "new_string": "b" }),
        ),
        Input::Edit(path) => (
            "Edit",
            json!({ "file_path": path, "content": "x", "old_string": "a", "new_string": "b" }),
        ),
    };
    let mut payload = json!({
        "cwd": project.root,
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input,
    });
    if let Some(role) = row.actor {
        payload["agent_type"] = json!(role);
        payload["agent_id"] = json!(format!("catalog-{role}"));
    }
    Ok(payload)
}

/// The decision of both guard scripts together, and everything they said.
fn verdict(
    project: &Project,
    shell: &str,
    engine: Engine,
    payload: &Value,
) -> Result<(Decision, String), Box<dyn Error>> {
    let mut decision = Allow;
    let mut text = String::new();
    for script in ["guard-destructive.sh", "implementer-no-markdown.sh"] {
        let run = run_script(project, shell, engine, script, payload)?;
        text.push_str(&run.text);
        match run.status {
            2 => decision = Block,
            0 if decision != Block && run.text.contains("\"permissionDecision\":\"ask\"") => {
                decision = Ask;
            }
            0 => {}
            other => return Err(format!("{script} exited {other}: {}", run.text).into()),
        }
    }
    Ok((decision, text))
}

fn shell_available(shell: &str) -> bool {
    Command::new(shell)
        .args(["-c", "exit 0"])
        .status()
        .is_ok_and(|status| status.success())
}

fn table(engine: Engine, shell: &str) -> TestResult {
    if !shell_available(shell) {
        return Ok(());
    }
    let project = Project::new()?;
    let mut failures = Vec::new();
    for row in catalog() {
        let payload = payload(&project, &row, engine)?;
        let (decision, text) = verdict(&project, shell, engine, &payload)?;
        let expected = if engine == Engine::Pi {
            row.pi
        } else {
            row.claude
        };
        if decision != expected {
            failures.push(format!(
                "{}: expected {expected:?}, got {decision:?}\n{text}",
                row.id
            ));
        } else if let (Some(route), true) = (row.route, expected == Block)
            && !text.contains(route)
        {
            failures.push(format!(
                "{}: refusal does not name {route:?}\n{text}",
                row.id
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{engine:?}/{shell}:\n{}",
        failures.join("\n")
    );
    Ok(())
}

/// A copy to a safe destination passes, an owned one is refused, and the Pi copy's own policy
/// still applies behind a safe copy (`pi --no-extensions`, `mkfs`; `git branch -D` only asks).
fn safe_copies(engine: Engine, shell: &str) -> TestResult {
    if !shell_available(shell) {
        return Ok(());
    }
    let project = Project::new()?;
    let mut cases: Vec<(&str, i32)> = vec![
        ("cp x /tmp/out", 0),
        ("mv x /tmp/out", 0),
        ("install x /tmp/out", 0),
        ("ln x /tmp/out", 0),
        ("cp x CLAUDE.md", 2),
    ];
    if engine == Engine::Pi {
        cases.extend([
            ("cp .pi/navori/hooks/guard-destructive.sh /tmp/out", 2),
            ("cp x /tmp/out; pi --no-extensions", 2),
            ("cp x /tmp/out; git branch -D stale", 0),
            ("cp x /tmp/out; mkfs x", 2),
        ]);
    }
    for (command, status) in cases {
        let payload = json!({
            "cwd": project.root,
            "session_id": "copy-regression",
            "tool_input": { "command": command },
        });
        let run = run_script(&project, shell, engine, "guard-destructive.sh", &payload)?;
        assert_eq!(
            run.status, status,
            "{engine:?}/{shell}: {command}\n{}",
            run.text
        );
    }
    Ok(())
}

/// Codex edits through `apply_patch`: the Markdown boundary holds in the edit lane, doctrine
/// stays writable, and the shell guard adds no prohibition over the native edit tool.
fn codex_apply_patch(shell: &str) -> TestResult {
    if !shell_available(shell) {
        return Ok(());
    }
    let project = Project::new()?;
    let invoke = |path: &str, script: &str| -> Result<i32, Box<dyn Error>> {
        let payload = json!({
            "cwd": project.root,
            "hook_event_name": "PreToolUse",
            "tool_name": "apply_patch",
            "agent_type": "implementer",
            "tool_input": {
                "command": format!("*** Begin Patch\n*** Add File: {path}\n+x\n*** End Patch")
            },
        });
        Ok(run_script(&project, shell, Engine::Codex, script, &payload)?.status)
    };
    assert_eq!(invoke("notes.md", "implementer-no-markdown.sh")?, 2);
    assert_eq!(
        invoke(".codex/agents/custom.md", "implementer-no-markdown.sh")?,
        0
    );
    assert_eq!(invoke("CLAUDE.md", "guard-destructive.sh")?, 0);
    Ok(())
}

#[test]
fn claude_settings_ask_for_a_recursive_remove() -> TestResult {
    let settings = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.claude/settings.json"),
    )?;
    let settings: Value = serde_json::from_str(&settings)?;
    let ask = settings["permissions"]["ask"]
        .as_array()
        .ok_or("permissions.ask")?;
    assert!(ask.iter().any(|rule| rule == "Bash(rm -r *)"));
    Ok(())
}

macro_rules! engine_shell {
    ($($name:ident => ($engine:expr, $shell:literal)),* $(,)?) => {
        $(
            #[test]
            fn $name() -> TestResult {
                table($engine, $shell)?;
                safe_copies($engine, $shell)
            }
        )*
    };
}

engine_shell!(
    catalog_claude_bash => (Engine::Claude, "bash"),
    catalog_claude_zsh => (Engine::Claude, "zsh"),
    catalog_codex_bash => (Engine::Codex, "bash"),
    catalog_codex_zsh => (Engine::Codex, "zsh"),
    catalog_pi_bash => (Engine::Pi, "bash"),
    catalog_pi_zsh => (Engine::Pi, "zsh"),
);

#[test]
fn codex_apply_patch_stays_in_the_edit_lane_under_bash() -> TestResult {
    codex_apply_patch("bash")
}

#[test]
fn codex_apply_patch_stays_in_the_edit_lane_under_zsh() -> TestResult {
    codex_apply_patch("zsh")
}
