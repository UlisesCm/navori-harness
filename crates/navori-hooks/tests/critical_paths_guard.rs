//! Spec 0076 R7: `critical-paths-guard.sh` denies the main session's edit of a critical path.
//! Runs the real asset with its include partials expanded, against a scratch repo root.
#![cfg(unix)]
// Covers: R7

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn Error>>;
static NEXT: AtomicU64 = AtomicU64::new(0);

const CONFIG: &str = r#"{
  "project": {
    "criticalPaths": [
      "crates/navori-core/src/render/**",
      "crates/navori-core/src/sync.rs",
      ".claude/settings.json",
      "packages/*/hooks/*.sh"
    ]
  }
}"#;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Result<Self, Box<dyn Error>> {
        let path = std::env::temp_dir().join(format!(
            "navori-critical-{}-{}",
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

/// The asset with every `# navori:include` replaced by its partial, as `render` does.
fn expanded_script() -> Result<String, Box<dyn Error>> {
    let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/hooks");
    let source = fs::read_to_string(hooks.join("critical-paths-guard.sh"))?;
    let mut expanded = String::new();
    for line in source.lines() {
        if let Some(name) = line.strip_prefix("# navori:include ") {
            expanded.push_str(&fs::read_to_string(
                hooks.join("_partials").join(format!("{name}.sh")),
            )?);
        } else {
            expanded.push_str(line);
        }
        expanded.push('\n');
    }
    Ok(expanded)
}

/// Run the hook in `repo` with `payload`; returns `(exit code, stderr)`.
fn run(
    repo: &Temp,
    config: Option<&str>,
    payload: &Value,
) -> Result<(i32, String), Box<dyn Error>> {
    run_at(repo, &repo.0, config, payload)
}

/// As [`run`], with `project` (maybe a symlink to the repo) as the cwd and project dir.
fn run_at(
    repo: &Temp,
    project: &Path,
    config: Option<&str>,
    payload: &Value,
) -> Result<(i32, String), Box<dyn Error>> {
    if let Some(config) = config {
        fs::write(repo.0.join("navori.config.json"), config)?;
    }
    let script = repo.0.join("critical-paths-guard.sh");
    fs::write(&script, expanded_script()?)?;
    let mut child = Command::new("/bin/bash")
        .arg(&script)
        .current_dir(project)
        .env("NAVORI_AUDITS_ROOT", repo.0.join("audit-off"))
        .env("CLAUDE_PROJECT_DIR", project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(payload.to_string().as_bytes())?;
    let output = child.wait_with_output()?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn edit(repo: &Temp, path: &str) -> Value {
    json!({
        "cwd": repo.0,
        "tool_name": "Edit",
        "tool_input": {"file_path": path}
    })
}

#[test]
fn main_session_on_a_matched_path_is_denied_with_the_glob() -> TestResult {
    let repo = Temp::new()?;
    let (code, stderr) = run(
        &repo,
        Some(CONFIG),
        &edit(&repo, "crates/navori-core/src/render/a/b.rs"),
    )?;
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains(
            "critical area (crates/navori-core/src/render/**): dispatch the implementer with a \
             workplan; the reviewer signs a receipt"
        ),
        "{stderr}"
    );
    for path in [
        "crates/navori-core/src/sync.rs",
        ".claude/settings.json",
        "packages/core/hooks/x.sh",
    ] {
        let (code, stderr) = run(&repo, Some(CONFIG), &edit(&repo, path))?;
        assert_eq!(code, 2, "{path}: {stderr}");
    }
    Ok(())
}

#[test]
fn a_notebook_path_is_checked_too() -> TestResult {
    let repo = Temp::new()?;
    let payload = json!({
        "cwd": repo.0,
        "tool_name": "NotebookEdit",
        "tool_input": {"notebook_path": ".claude/settings.json"}
    });
    assert_eq!(run(&repo, Some(CONFIG), &payload)?.0, 2);
    Ok(())
}

#[test]
fn a_subagent_passes() -> TestResult {
    let repo = Temp::new()?;
    let mut payload = edit(&repo, "crates/navori-core/src/sync.rs");
    payload["agent_id"] = json!("agent-1");
    assert_eq!(run(&repo, Some(CONFIG), &payload)?.0, 0);
    Ok(())
}

#[test]
fn an_unmatched_path_passes() -> TestResult {
    let repo = Temp::new()?;
    for path in [
        "src/main.rs",
        "crates/navori-core/src/other.rs",
        "packages/a/b/hooks/x.sh",
    ] {
        assert_eq!(run(&repo, Some(CONFIG), &edit(&repo, path))?.0, 0, "{path}");
    }
    Ok(())
}

#[test]
fn empty_or_missing_critical_paths_pass() -> TestResult {
    let repo = Temp::new()?;
    let target = edit(&repo, "crates/navori-core/src/sync.rs");
    assert_eq!(run(&repo, None, &target)?.0, 0, "no config");
    for config in [
        r#"{"project":{"criticalPaths":[]}}"#,
        r#"{"project":{}}"#,
        "not json at all",
    ] {
        assert_eq!(run(&repo, Some(config), &target)?.0, 0, "{config}");
    }
    Ok(())
}

#[test]
fn an_absolute_path_inside_the_repo_is_normalized() -> TestResult {
    let repo = Temp::new()?;
    let inside = repo.0.join("crates/navori-core/src/./x/../sync.rs");
    let (code, stderr) = run(
        &repo,
        Some(CONFIG),
        &edit(&repo, inside.to_str().ok_or("utf8")?),
    )?;
    assert_eq!(code, 2, "{stderr}");
    Ok(())
}

#[test]
fn a_path_outside_the_repo_passes() -> TestResult {
    let repo = Temp::new()?;
    let outside = repo
        .0
        .parent()
        .ok_or("parent")?
        .join("crates/navori-core/src/sync.rs");
    let target = edit(&repo, outside.to_str().ok_or("utf8")?);
    assert_eq!(run(&repo, Some(CONFIG), &target)?.0, 0);
    let escaped = edit(&repo, "../crates/navori-core/src/sync.rs");
    assert_eq!(run(&repo, Some(CONFIG), &escaped)?.0, 0);
    Ok(())
}

/// A project reached through a symlink is the same repo: the edit is denied, not read as outside.
#[test]
fn a_symlinked_project_dir_is_still_inside_the_repo() -> TestResult {
    let repo = Temp::new()?;
    let link = std::env::temp_dir().join(format!(
        "navori-critical-link-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::os::unix::fs::symlink(&repo.0, &link)?;
    let target = link.join("crates/navori-core/src/sync.rs");
    let payload = json!({
        "cwd": link,
        "tool_name": "Edit",
        "tool_input": {"file_path": target}
    });
    let result = run_at(&repo, &link, Some(CONFIG), &payload);
    fs::remove_file(&link)?;
    let (code, stderr) = result?;
    assert_eq!(code, 2, "{stderr}");
    Ok(())
}
