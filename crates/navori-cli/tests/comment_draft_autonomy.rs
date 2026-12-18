//! The native-only autonomy branch of comment-draft-confirm (spec 0073 R5): with a valid
//! `orchestrated` consent a main-session issue or comment with a body file in the own repo gets no
//! verdict; everything else keeps asking. The shell form never grants.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use navori_cli::publish_confirm_hook::autonomy_grant;
use navori_core::autonomy::consent;
use navori_hooks::hooks::comment_draft_confirm::{self, Context, Grant};
use navori_hooks::runner::{Engine, Failure};
use navori_hooks::shell::capture::{CaptureContext, ShellDialect};
use navori_hooks::shell::draft_body::DraftHost;
use navori_hooks::shell::payload::Profile;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"MODE","integrationBranches":["dev"]}}"#;

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

struct World {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
}

impl World {
    /// A main checkout on `dev` with a pushed `origin` and the flight rules; no consent yet.
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = navori_core::platform::paths::canonical_path(std::path::Path::new(env!(
            "CARGO_TARGET_TMPDIR"
        )))?
        .join(format!(
            "comment-draft-autonomy-{name}-{}",
            std::process::id()
        ));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (home, repo) = (root.join("home"), root.join("repo"));
        fs::create_dir_all(&home)?;
        fs::create_dir_all(&repo)?;
        git(&root, &["init", "--bare", "-q", "origin.git"])?;
        git(&repo, &["init", "-q", "-b", "dev"])?;
        let origin = root.join("origin.git");
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().ok_or("utf8")?],
        )?;
        fs::write(
            repo.join("navori.config.json"),
            CONFIG.replace("MODE", "orchestrated"),
        )?;
        let init = Command::new(BIN)
            .args(["autonomy", "init", "--cwd"])
            .arg(&repo)
            .output()?;
        assert!(init.status.success());
        git(&repo, &["add", "."])?;
        git(&repo, &["commit", "-q", "-m", "init"])?;
        git(&repo, &["push", "-q", "origin", "dev"])?;
        Ok(Self { root, home, repo })
    }

    fn consent(&self) -> TestResult {
        consent::prepare(&self.repo)
            .map_err(|e| format!("{e:?}"))?
            .commit(&self.home, "2026-12-04T00:00:00Z")?;
        Ok(())
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        vec![(OsString::from("HOME"), self.home.clone().into_os_string())]
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// No draft is ever readable here: an `ask` carries the fixed fallback reason.
struct NoDrafts;

impl DraftHost for NoDrafts {
    fn read_head(&self, _: &str) -> Option<Vec<u8>> {
        None
    }

    fn output(&self, _: &str, _: &[&str]) -> Result<Vec<u8>, Failure> {
        Ok(Vec::new())
    }
}

fn expanded() -> Result<String, Box<dyn Error>> {
    let hooks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/core/core-assets/hooks");
    let mut out = String::new();
    for line in fs::read_to_string(hooks.join("comment-draft-confirm.sh"))?.lines() {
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

/// Whether the hook asks for `command`; `agent` adds an `agent_id`.
fn asks(grant: Option<&Grant>, command: &str, agent: bool) -> Result<bool, Box<dyn Error>> {
    let script = PathBuf::from("comment-draft-confirm.sh");
    let context = Context {
        engine: Engine::Claude,
        profile: Profile::default(),
        capture: CaptureContext {
            shell: ShellDialect::Bash5,
            script: &script,
            input_line: 0,
        },
        rendered: comment_draft_confirm::Rendered::from_script(&expanded()?)?,
    };
    let mut payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": command },
    });
    if agent && let Some(object) = payload.as_object_mut() {
        object.insert("agent_id".to_owned(), serde_json::json!("a1"));
    }
    let out = comment_draft_confirm::evaluate_with_grant(
        payload.to_string().as_bytes(),
        &context,
        &NoDrafts,
        grant,
    )?;
    Ok(String::from_utf8_lossy(&out.stdout).contains("\"permissionDecision\":\"ask\""))
}

const GRANTED: [&str; 3] = [
    "gh issue create --title t --body-file /tmp/b.txt",
    "gh pr comment 5 -F /tmp/b.txt",
    "gh issue comment 3 --body-file /tmp/b.txt",
];

const STILL_ASKS: [&str; 9] = [
    "gh issue create --title t --body inline",
    "gh pr comment 5 --body-file /tmp/b.txt -R other/repo",
    "gh pr comment https://github.com/other/repo/pull/5 -F /tmp/b.txt",
    "gh issue create --title t --body-file /tmp/b.txt && git push",
    "gh pr review 5 --approve --body-file /tmp/b.txt",
    "gh api repos/o/r/issues/1/comments -f body=x",
    "gh api repos/o/r/issues -f title=x",
    "acli jira workitem comment create --key K --body-file /tmp/b.txt",
    "gh issue create --title t --body-file $(echo /tmp/b.txt)",
];

#[test]
fn a_valid_orchestrated_consent_silences_issue_and_comment_in_the_own_repo() -> TestResult {
    let world = World::new("granted")?;
    world.consent()?;
    let grant = autonomy_grant(&world.env(), &world.repo).ok_or("no grant")?;
    for command in GRANTED {
        assert!(!asks(Some(&grant), command, false)?, "{command}");
    }
    for command in STILL_ASKS {
        assert!(asks(Some(&grant), command, false)?, "{command}");
    }
    Ok(())
}

#[test]
fn a_subagent_still_asks_even_with_a_grant() -> TestResult {
    let world = World::new("subagent")?;
    world.consent()?;
    let grant = autonomy_grant(&world.env(), &world.repo).ok_or("no grant")?;
    for command in GRANTED {
        assert!(asks(Some(&grant), command, true)?, "{command}");
    }
    Ok(())
}

#[test]
fn without_a_grant_everything_asks() -> TestResult {
    for command in GRANTED {
        assert!(asks(None, command, false)?, "{command}");
    }
    Ok(())
}

#[test]
fn no_consent_a_stale_one_or_a_lower_level_give_no_grant() -> TestResult {
    let world = World::new("nogrant")?;
    assert!(
        autonomy_grant(&world.env(), &world.repo).is_none(),
        "missing"
    );
    world.consent()?;
    assert!(autonomy_grant(&world.env(), &world.repo).is_some());
    // Another navori version: the consent grants nothing.
    let store = world.home.join(".navori").join("autonomy");
    let file = fs::read_dir(&store)?
        .next()
        .ok_or("no store")??
        .path()
        .join("consent.v2.json");
    let kept = fs::read_to_string(&file)?;
    fs::write(
        &file,
        kept.replace("\"navoriVersion\": \"", "\"navoriVersion\": \"0.0.0-"),
    )?;
    assert!(
        autonomy_grant(&world.env(), &world.repo).is_none(),
        "another version"
    );
    fs::write(&file, kept)?;
    // No HOME at all.
    assert!(autonomy_grant(&[], &world.repo).is_none(), "no home");
    // A lower level in the config.
    fs::write(
        world.repo.join("navori.config.json"),
        CONFIG.replace("MODE", "routine"),
    )?;
    assert!(autonomy_grant(&world.env(), &world.repo).is_none(), "lower");
    Ok(())
}

#[test]
fn the_grant_never_applies_outside_a_repo() -> TestResult {
    let dir = navori_core::platform::paths::canonical_path(std::path::Path::new(env!(
        "CARGO_TARGET_TMPDIR"
    )))?
    .join(format!(
        "comment-draft-autonomy-norepo-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir)?;
    assert!(autonomy_grant(&[], &dir).is_none());
    fs::remove_dir_all(&dir)?;
    Ok(())
}
