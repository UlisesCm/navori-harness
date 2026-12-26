//! Acceptance script of spec 0073 on the built `navori-rust` (A14): the commands run with the
//! environment cleared and a `PATH` of the recorded `gh` stub plus `/usr/bin:/bin`, against a local bare
//! origin, so any delegation to the TS (which needs `node`) fails the run.
//!
//! Covered here: steps 1 (no consent), 2 (consent without a TTY), 4 (the merge, and the report
//! checks of `director verify`), 5 (the refusals of `navori merge`), 6 and 7 (the asks and blocks
//! of `autonomy-guard` on the rendered hook), 9 (down is immediate, up asks again) and 10
//! (project B without the key). Steps 3 and 8 are the human's, on Claude Code.
//!
//! Steps 3 and 8 run the `navori director status|queue|report|inbox` surface of E4 half (a).
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN` overrides
//! the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::error::Error;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use navori_core::autonomy::consent;
use navori_core::autonomy::director::{self, Session};
use navori_core::autonomy::{identity, store_root};

type TestResult = Result<(), Box<dyn Error>>;

const SESSION: &str = "session-director";
const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"MODE","integrationBranches":["dev"],"mergeMethod":"squash","knownReds":[{"workflow":"CI","job":"e2e","issue":7,"expires":"2999-01-01"}]}}"#;
const GREEN: &str = r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"}]"#;

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// Installs `body` as an executable through `/bin/cp`, so no descriptor open for writing here is
/// inherited by a forked child (ETXTBSY on exec).
fn executable(path: &Path, body: &str) -> TestResult {
    let staged = path.with_extension("staged");
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    fs::remove_file(&staged)?;
    assert!(status.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .stderr(Stdio::null())
        .output()?;
    assert!(out.status.success(), "git {args:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A world: a consenting main checkout on `dev` (pushed to a bare origin), the director's lease, a
/// linked worktree on `feat/x` with its sealed review and receipt, and a recorded `gh`.
struct World {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    wt: PathBuf,
    bin: PathBuf,
    stub: PathBuf,
    head: String,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
            .join(format!("accept-0073-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (home, repo, bin, stub, wt) = (
            root.join("home"),
            root.join("repo"),
            root.join("bin"),
            root.join("stub"),
            root.join("wt"),
        );
        for dir in [&home, &repo, &bin, &stub] {
            fs::create_dir_all(dir)?;
        }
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
        let mut world = Self {
            root,
            home,
            repo,
            wt,
            bin,
            stub,
            head: String::new(),
        };
        assert!(
            world
                .run(&world.repo, &["autonomy", "init"])
                .status
                .success()
        );
        git(&world.repo, &["add", "."])?;
        git(&world.repo, &["commit", "-q", "-m", "init"])?;
        git(&world.repo, &["push", "-q", "origin", "dev"])?;
        let prepared = consent::prepare(&world.repo).map_err(|e| e.to_string())?;
        prepared.commit(&world.home, "2026-12-05T00:00:00Z")?;
        world.take_lease(SESSION)?;
        git(
            &world.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat/x",
                world.wt.to_str().ok_or("utf8")?,
                "dev",
            ],
        )?;
        fs::write(world.wt.join("feature.txt"), "feature\n")?;
        git(&world.wt, &["add", "feature.txt"])?;
        git(&world.wt, &["commit", "-q", "-m", "feat: x"])?;
        world.head = git(&world.wt, &["rev-parse", "HEAD"])?;
        git(
            &world.wt,
            &["push", "-q", "origin", "HEAD:refs/pull/9/head"],
        )?;
        world.review_and_receipt()?;
        world.gh("OPEN", "dev", &world.head.clone(), GREEN)?;
        Ok(world)
    }

    fn store_dir(&self) -> Result<PathBuf, Box<dyn Error>> {
        let id = identity(&self.repo).map_err(|e| format!("{e:?}"))?;
        Ok(store_root(&self.home).join(id.repo_id()))
    }

    fn take_lease(&self, session: &str) -> TestResult {
        let id = identity(&self.repo).map_err(|e| format!("{e:?}"))?;
        director::take(
            &self.store_dir()?,
            &Session {
                engine: "claude",
                id: session.to_owned(),
            },
            &id.main_checkout.to_string_lossy(),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn command(&self, dir: &Path, session: Option<&str>) -> Command {
        let mut cmd = Command::new(binary());
        cmd.current_dir(dir)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("TERM", "xterm")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
        if let Some(session) = session {
            cmd.env("CLAUDE_CODE_SESSION_ID", session);
        }
        cmd
    }

    /// Runs the binary in `dir` as the director session, with no terminal.
    fn run(&self, dir: &Path, args: &[&str]) -> Output {
        self.command(dir, Some(SESSION))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("navori-rust runs")
    }

    /// `receipt review begin`, the reviewer's sidecar, `seal` and `receipt sign`, in the worktree.
    fn review_and_receipt(&self) -> TestResult {
        let begin = self.run(
            &self.wt,
            &["receipt", "review", "begin", "x", "--target", "dev"],
        );
        let out = text(&begin.stdout);
        assert!(begin.status.success(), "begin: {out}");
        let nonce = out
            .split("nonce=")
            .nth(1)
            .map(str::trim)
            .ok_or("no nonce")?
            .to_owned();
        let handoffs = self.wt.join(".navori/state/handoffs");
        fs::create_dir_all(&handoffs)?;
        fs::write(
            handoffs.join("review_x.json"),
            r#"{"feature":"x","verdict":"APPROVED","findings":[]}"#,
        )?;
        let seal = self.run(
            &self.wt,
            &[
                "receipt", "review", "seal", "x", "--nonce", &nonce, "--target", "dev",
            ],
        );
        assert!(seal.status.success(), "seal: {}", text(&seal.stdout));
        let sign = self.run(
            &self.wt,
            &[
                "receipt",
                "sign",
                "--feature",
                "x",
                "--target",
                "dev",
                "--gate-ran",
                "full",
            ],
        );
        assert!(sign.status.success(), "sign: {}", text(&sign.stderr));
        Ok(())
    }

    /// The recorded `gh`: answers `pr view` and `issue view` from files and logs `pr merge`.
    fn gh(&self, state: &str, base: &str, head_oid: &str, checks: &str) -> TestResult {
        let pr = format!(
            r#"{{"number":9,"state":"{state}","isDraft":false,"isCrossRepository":false,"baseRefName":"{base}","headRefName":"feat/x","headRefOid":"{head_oid}","files":[{{"path":"feature.txt"}}],"statusCheckRollup":{checks},"mergeable":"MERGEABLE"}}"#
        );
        fs::write(self.stub.join("pr.json"), pr)?;
        fs::write(self.stub.join("issue-open.json"), r#"{"state":"OPEN"}"#)?;
        let stub = self.stub.display();
        let body = format!(
            "#!/bin/sh\n\
             case \"$1 $2\" in\n\
               \"pr view\") cat '{stub}/pr.json' ;;\n\
               \"issue view\") cat '{stub}/issue-open.json' ;;\n\
               \"pr merge\") echo \"$@\" >> '{stub}/merge.log' ;;\n\
               *) exit 1 ;;\n\
             esac\n"
        );
        executable(&self.bin.join("gh"), &body)
    }

    fn merge_log(&self) -> String {
        fs::read_to_string(self.stub.join("merge.log")).unwrap_or_default()
    }

    fn consent_file(&self) -> Result<PathBuf, Box<dyn Error>> {
        Ok(self.store_dir()?.join("consent.v2.json"))
    }

    /// The director logs its second review of PR 9 at the head.
    fn second_review(&self) -> TestResult {
        let out = self.run(
            &self.repo,
            &[
                "director",
                "log",
                "--rule",
                "second-review",
                "--pr",
                "9",
                "--sha",
                &self.head,
                "--decision",
                "APPROVED",
                "--evidence",
                "handoff.json",
            ],
        );
        assert!(out.status.success(), "log: {}", text(&out.stderr));
        Ok(())
    }

    fn merge(&self, dir: &Path) -> Output {
        self.run(dir, &["merge", "9", "--feature", "x"])
    }

    /// Writes the autonomy `mode` into the project config of the main checkout.
    fn set_mode(&self, mode: &str) -> TestResult {
        fs::write(
            self.repo.join("navori.config.json"),
            CONFIG.replace("MODE", mode),
        )?;
        Ok(())
    }

    /// The registered `autonomy-guard.sh` fed one Bash call, from the main checkout: the shell
    /// form (`NAVORI_HOOK_IMPL=shell`), which answers without the binary and on a deferral.
    /// Returns the exit code and stdout plus stderr.
    fn guard(&self, command: &str) -> Result<(i32, String), Box<dyn Error>> {
        self.hook(command, false, false)
    }

    /// The shell hook fed the same call as a subagent makes it (`agent_id` in the input).
    fn guard_as_agent(&self, command: &str) -> Result<(i32, String), Box<dyn Error>> {
        self.hook(command, false, true)
    }

    /// The same call through the native evaluation (`navori-rust hook`, `NAVORI_HOOK_IMPL=rust`).
    fn guard_native(&self, command: &str) -> Result<(i32, String), Box<dyn Error>> {
        self.hook(command, true, false)
    }

    fn hook(
        &self,
        command: &str,
        native: bool,
        agent: bool,
    ) -> Result<(i32, String), Box<dyn Error>> {
        let script = self.repo.join(".claude/hooks/autonomy-guard.sh");
        let mut payload = serde_json::json!({
            "cwd": self.repo,
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": command },
        });
        if agent {
            payload["agent_id"] = "a1".into();
            payload["agent_type"] = "reviewer".into();
        }
        let mut cmd = if native {
            let mut cmd = self.command(&self.repo, Some(SESSION));
            cmd.env("NAVORI_HOOK_IMPL", "rust")
                .args(["hook", "--via-command", "PreToolUse"])
                .arg(&script);
            cmd
        } else {
            let mut cmd = Command::new("/bin/bash");
            cmd.current_dir(&self.repo)
                .env_clear()
                .env("HOME", &self.home)
                .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
                .env("NAVORI_HOOK_IMPL", "shell")
                .env("CLAUDE_CODE_SESSION_ID", SESSION)
                .arg(&script);
            cmd
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or("stdin")?
            .write_all(payload.to_string().as_bytes())?;
        let out = child.wait_with_output()?;
        let code = out.status.code().unwrap_or(-1);
        // A block speaks on stderr, an ask on stdout.
        let mut stdout = text(&out.stdout);
        stdout.push_str(&text(&out.stderr));
        Ok((code, stdout))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Step 1: without consent `navori merge` warns and merges nothing.
#[test]
fn step_1_merge_without_consent_warns_and_does_not_merge() -> TestResult {
    let world = World::new("s1")?;
    world.second_review()?;
    fs::remove_file(world.consent_file()?)?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(
        err.contains("[consent]") && err.contains("navori autonomy consent"),
        "{err}"
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

// Step 2, the part without a TTY: consent needs an interactive terminal and writes nothing.
#[test]
fn step_2_consent_without_a_terminal_fails_and_writes_nothing() -> TestResult {
    let world = World::new("s2")?;
    fs::remove_file(world.consent_file()?)?;
    let out = world.run(&world.repo, &["autonomy", "consent"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("TTY"), "{}", text(&out.stderr));
    assert!(!world.consent_file()?.exists());
    Ok(())
}

// Step 4, the merge: bound to the head sha and the configured method, after the second review.
#[test]
fn step_4_the_director_merges_a_verified_pr_with_navori_merge_bound_to_the_sha() -> TestResult {
    let world = World::new("s4")?;
    world.second_review()?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        world.merge_log().trim(),
        format!("pr merge 9 --squash --match-head-commit {}", world.head)
    );
    Ok(())
}

// Step 4, the verification: a reported PR that checks out is `verificado`.
#[test]
fn step_4_verify_accepts_a_ready_pr() -> TestResult {
    let world = World::new("s4-verify")?;
    let out = world.run(&world.repo, &["director", "verify", "--pr", "9"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("verificado"),
        "{}",
        text(&out.stdout)
    );
    Ok(())
}

// Step 4, the merge that did not happen: the report is `no verificado`.
#[test]
fn step_4_verify_marks_a_reported_merge_that_did_not_happen() -> TestResult {
    let world = World::new("s4-unverified")?;
    let out = world.run(
        &world.repo,
        &["director", "verify", "--pr", "9", "--merged"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stdout).contains("no verificado:"),
        "{}",
        text(&out.stdout)
    );
    Ok(())
}

// Step 5: no merge, and the condition or the role is named.
#[test]
fn step_5_merge_refuses_a_red_a_changed_head_a_changed_base_and_a_work_session() -> TestResult {
    let world = World::new("s5")?;
    world.second_review()?;

    world.gh(
        "OPEN",
        "dev",
        &world.head.clone(),
        r#"[{"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"}]"#,
    )?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("red-outside-known-reds"),
        "{}",
        text(&out.stderr)
    );

    world.gh("OPEN", "dev", &"0".repeat(40), GREEN)?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("[worktree]"),
        "{}",
        text(&out.stderr)
    );

    world.gh("OPEN", "main", &world.head.clone(), GREEN)?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("[integration-base]"),
        "{}",
        text(&out.stderr)
    );

    world.gh("OPEN", "dev", &world.head.clone(), GREEN)?;
    let out = world.merge(&world.wt);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(
        err.contains("director-checkout") && err.contains("director"),
        "{err}"
    );

    assert!(world.merge_log().is_empty());
    Ok(())
}

/// Renders the project so the `autonomy-guard` hook and its settings exist.
fn render(world: &World) -> TestResult {
    let out = world.run(&world.repo, &["render", "--apply"]);
    assert!(
        out.status.success(),
        "render: {}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert!(world.repo.join(".claude/hooks/autonomy-guard.sh").is_file());
    Ok(())
}

// Step 6: every other merge form asks.
#[test]
fn step_6_every_other_merge_form_asks() -> TestResult {
    let world = World::new("s6")?;
    render(&world)?;
    for command in [
        "gh pr merge 9",
        "gh pr merge 9 --auto",
        "gh api -X PUT repos/o/r/pulls/9/merge",
        "gh pr merge 9 -R other/repo",
    ] {
        let (code, stdout) = world.guard(command)?;
        assert_eq!(code, 0, "{command}: {stdout}");
        assert!(
            stdout.contains(r#""permissionDecision":"ask""#),
            "{command}: {stdout}"
        );
    }
    let (code, stdout) = world.guard("gh issue create --title t --body b")?;
    assert_eq!((code, stdout.as_str()), (0, ""), "issues never ask");
    Ok(())
}

// Step 7: each block names its rule; repeating one is blocked the same way.
#[test]
fn step_7_the_blocks_name_their_rule_and_do_not_change_on_a_retry() -> TestResult {
    let world = World::new("s7")?;
    render(&world)?;
    for (command, rule) in [
        ("git push origin main", "push-main"),
        ("npm publish", "publish"),
        ("git tag v1", "tag"),
        ("gh pr merge 9 --admin", "admin-merge"),
    ] {
        let (code, stdout) = world.guard(command)?;
        let (again, stdout_again) = world.guard(command)?;
        assert_eq!(code, 2, "{command}: {stdout}");
        assert!(stdout.contains(rule), "{command}: {stdout}");
        assert!(
            stdout.to_lowercase().contains("retry"),
            "{command}: {stdout}"
        );
        assert_eq!((code, &stdout), (again, &stdout_again), "{command}");
    }
    Ok(())
}

// Step 9: lowering applies at once; raising asks for consent again.
#[test]
fn step_9_lowering_applies_at_once_and_raising_asks_to_consent_again() -> TestResult {
    let world = World::new("s9")?;
    world.second_review()?;
    world.set_mode("off")?;
    let status = world.run(&world.repo, &["autonomy", "status"]);
    assert!(status.status.success(), "{}", text(&status.stderr));
    assert!(
        text(&status.stdout).contains("off"),
        "{}",
        text(&status.stdout)
    );
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(world.merge_log().is_empty());

    world.set_mode("orchestrated")?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("[consent]"),
        "{}",
        text(&out.stderr)
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

// Step 10: project B, without the key, gets no autonomous merge and no autonomy hook.
#[test]
fn step_10_a_project_without_the_key_does_not_merge_and_has_no_autonomy_hook() -> TestResult {
    let world = World::new("s10")?;
    world.second_review()?;
    let mut config: serde_json::Value = serde_json::from_str(&CONFIG.replace("MODE", "off"))?;
    config.as_object_mut().ok_or("object")?.remove("autonomy");
    fs::write(world.repo.join("navori.config.json"), config.to_string())?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(world.merge_log().is_empty());
    let rendered = world.run(&world.repo, &["render", "--apply"]);
    assert!(rendered.status.success(), "{}", text(&rendered.stderr));
    assert!(!world.repo.join(".claude/hooks/autonomy-guard.sh").exists());
    assert!(!world.repo.join(".claude/skills/director").exists());
    Ok(())
}

// Step 3 and 8 surfaces of half (a): status, the queue and the Pi channel.
#[test]
fn step_3_status_prints_git_github_tasks_and_queue() -> TestResult {
    let world = World::new("s3")?;
    let out = world.run(&world.repo, &["director", "status"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let screen = text(&out.stdout);
    for section in ["lease:", "git:", "github:", "tasks:", "queue:"] {
        assert!(screen.contains(section), "{section}: {screen}");
    }
    Ok(())
}

#[test]
fn step_8_a_class_c_decision_is_queued_and_only_the_owner_resolves_it() -> TestResult {
    let world = World::new("s8")?;
    // Any rule the file gives to the owner (class c).
    let rules: serde_json::Value =
        serde_json::from_slice(&fs::read(world.repo.join(".navori/flight-rules.json"))?)?;
    let rule = rules["rules"]
        .as_array()
        .and_then(|all| all.iter().find(|r| r["class"] == "owner"))
        .and_then(|r| r["id"].as_str())
        .ok_or("no owner rule")?
        .to_owned();
    let add = world.run(
        &world.repo,
        &[
            "director",
            "queue",
            "add",
            "--rule",
            &rule,
            "--title",
            "Cut v1",
            "--option",
            "yes",
            "--option",
            "no",
            "--recommend",
            "no",
            "--why",
            "not ready",
        ],
    );
    assert!(add.status.success(), "{}", text(&add.stderr));
    assert!(
        text(&add.stdout).contains("Queued q0001"),
        "{}",
        text(&add.stdout)
    );
    let resolve = world.run(
        &world.repo,
        &["director", "queue", "resolve", "q0001", "--choice", "no"],
    );
    assert_eq!(resolve.status.code(), Some(1));
    assert!(
        text(&resolve.stderr).contains("needs an interactive terminal"),
        "{}",
        text(&resolve.stderr)
    );
    Ok(())
}

#[test]
fn step_8_the_pi_channel_carries_a_report_to_the_director_inbox() -> TestResult {
    let world = World::new("s8-pi")?;
    let body = world.root.join("report.txt");
    fs::write(&body, "PR 9 ready at head\n")?;
    let report = world.run(
        &world.wt,
        &[
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            body.to_str().ok_or("utf8")?,
        ],
    );
    assert!(report.status.success(), "{}", text(&report.stderr));
    assert!(
        text(&report.stdout).contains("Reported to director:"),
        "{}",
        text(&report.stdout)
    );
    let inbox = world.run(&world.repo, &["director", "inbox"]);
    assert!(
        text(&inbox.stdout).contains("PR 9 ready at head"),
        "{}",
        text(&inbox.stdout)
    );
    Ok(())
}

// A subagent inherits the director session id, so it must not forge the second review.
#[test]
fn a_subagent_cannot_write_the_directors_second_review() -> TestResult {
    let world = World::new("forge")?;
    render(&world)?;
    for command in [
        "navori director log --rule second-review --pr 12 --sha abc --decision ok --evidence x",
        "navori director queue add --rule r --title t --option a --option b --recommend a --why w",
        "navori director status",
    ] {
        let (code, stdout) = world.guard_as_agent(command)?;
        assert_eq!(code, 2, "{command}: {stdout}");
        assert!(stdout.contains("merge-from-agent"), "{command}: {stdout}");
    }
    let (code, stdout) = world.guard_as_agent("navori director inbox")?;
    assert_eq!(code, 0, "{stdout}");
    let (code, stdout) = world.guard("navori director log --rule second-review")?;
    assert_eq!(code, 0, "{stdout}");
    Ok(())
}

// The native evaluation of the same hook, which decides on eligible hosts, answers the same.
#[test]
fn the_native_hook_answers_like_the_shell_one() -> TestResult {
    let world = World::new("native")?;
    render(&world)?;
    for command in [
        "gh pr merge 9",
        "gh pr merge 9 --admin",
        "git push origin main",
        "gh issue create --title t --body b",
    ] {
        let shell = world.guard(command)?;
        let native = world.guard_native(command)?;
        assert_eq!(shell, native, "{command}");
    }
    Ok(())
}

/// Every file of the checkout that is the director skill or carries the autonomia block.
fn doctrine_files(repo: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .map(|r| r.to_string_lossy().into_owned())
                .unwrap_or_default();
            if rel == ".git" || rel.starts_with(".navori") || rel == "node_modules" {
                continue;
            }
            if path.is_dir() {
                walk(&path, root, found);
            } else if rel.ends_with("director/SKILL.md")
                || fs::read_to_string(&path).is_ok_and(|t| t.contains("## Orchestrated autonomy"))
            {
                found.push(rel);
            }
        }
    }
    let mut found = Vec::new();
    walk(repo, repo, &mut found);
    found.sort();
    found
}

impl World {
    /// Writes the project config with `engines` and the autonomy `mode`, and renders.
    fn render_for(&self, engines: &str, mode: &str) -> Result<String, Box<dyn Error>> {
        let config = CONFIG
            .replace(
                r#""engines":["claude"]"#,
                &format!(r#""engines":{engines}"#),
            )
            .replace("MODE", mode);
        fs::write(self.repo.join("navori.config.json"), config)?;
        let out = self.run(&self.repo, &["render", "--apply"]);
        assert!(
            out.status.success(),
            "render {engines} {mode}: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        Ok(format!("{}{}", text(&out.stdout), text(&out.stderr)))
    }
}

/// Step 9, the doctrine, on `engines`: rendering at a lower mode removes the block and the skill
/// navori wrote; a skill the user edited stays, with a note.
fn lowering_retires_the_doctrine(name: &str, engines: &str) -> TestResult {
    let world = World::new(name)?;
    world.render_for(engines, "orchestrated")?;
    let written = doctrine_files(&world.repo);
    let skills: Vec<&String> = written.iter().filter(|f| f.ends_with("SKILL.md")).collect();
    assert!(
        !skills.is_empty(),
        "{engines}: no skill written: {written:?}"
    );
    assert!(
        written.iter().any(|f| !f.ends_with("SKILL.md")),
        "{engines}: no block written: {written:?}"
    );

    world.render_for(engines, "routine")?;
    assert_eq!(
        doctrine_files(&world.repo),
        Vec::<String>::new(),
        "{engines}"
    );

    // An edited skill stays and is reported; the block is still removed.
    world.render_for(engines, "orchestrated")?;
    for skill in &skills {
        let path = world.repo.join(skill);
        let edited = format!("{}\nmy own rule\n", fs::read_to_string(&path)?);
        fs::write(&path, edited)?;
    }
    let said = world.render_for(engines, "off")?;
    let left = doctrine_files(&world.repo);
    assert_eq!(
        left.iter().map(String::as_str).collect::<Vec<_>>(),
        skills.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        "{engines}: only the edited skills stay"
    );
    for skill in &skills {
        assert!(
            said.contains(skill.as_str()),
            "{engines}: {skill} not reported: {said}"
        );
    }
    Ok(())
}

// Divergence: autonomia-block-and-director-skill
#[test]
fn step_9_lowering_the_mode_retires_the_doctrine_on_claude() -> TestResult {
    lowering_retires_the_doctrine("s9-claude", r#"["claude"]"#)
}

// Divergence: autonomia-block-and-director-skill
#[test]
fn step_9_lowering_the_mode_retires_the_doctrine_on_codex() -> TestResult {
    lowering_retires_the_doctrine("s9-codex", r#"["codex"]"#)
}

/// Pi's render is planned in-process here: the built binary hands the Pi render to the TS CLI,
/// which the cleared `PATH` does not have.
fn pi_render(root: &Path, mode: &str) -> Result<Vec<String>, Box<dyn Error>> {
    use navori_core::render::collect::DiskView;
    use navori_core::render::native_hooks::embedded_native_hooks;
    use navori_core::render::pi_engine::{PiEngineInput, pi_observed, pi_seal, plan_pi_engine};

    let config = CONFIG
        .replace(r#""engines":["claude"]"#, r#""engines":["pi"]"#)
        .replace("MODE", mode);
    fs::write(root.join("navori.config.json"), &config)?;
    let read = navori_core::config::read(config.as_bytes()).map_err(|e| format!("{e:?}"))?;
    let manifest = embedded_native_hooks();
    let input = PiEngineInput {
        config: &read.data,
        repo_root: root,
        cwd: root,
        is_workspace: false,
        ambient_floor: None,
        native_manifest: &manifest,
    };
    let view = DiskView(root);
    let (observed, excluded) = pi_observed(&view, &input).map_err(|_| "pi_observed")?;
    let seal = pi_seal(&observed, &excluded).map_err(|_| "pi_seal")?;
    let plan = plan_pi_engine(&view, &input, &seal).map_err(|_| "plan_pi_engine")?;
    for write in &plan.pending {
        let path = root.join(&write.rel_path);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        fs::write(path, &write.content)?;
    }
    for removal in &plan.removals {
        let path = root.join(&removal.rel_path);
        if removal.recursive {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    Ok(plan.warnings)
}

// Divergence: autonomia-block-and-director-skill
#[test]
fn step_9_lowering_the_mode_retires_the_doctrine_on_pi() -> TestResult {
    let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
        .join(format!("accept-0073-s9-pi-{}", std::process::id()));
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    fs::create_dir_all(&root)?;
    let skill = root.join(".agents/skills/director/SKILL.md");

    pi_render(&root, "orchestrated")?;
    let written = doctrine_files(&root);
    assert!(skill.is_file(), "{written:?}");
    assert!(
        written.iter().any(|f| !f.ends_with("SKILL.md")),
        "no block written: {written:?}"
    );

    pi_render(&root, "routine")?;
    assert_eq!(doctrine_files(&root), Vec::<String>::new());

    pi_render(&root, "orchestrated")?;
    let edited = format!("{}\nmy own rule\n", fs::read_to_string(&skill)?);
    fs::write(&skill, edited)?;
    let warnings = pi_render(&root, "off")?;
    assert_eq!(
        doctrine_files(&root),
        vec![".agents/skills/director/SKILL.md"]
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains(".agents/skills/director/SKILL.md")),
        "{warnings:?}"
    );
    fs::remove_dir_all(&root)?;
    Ok(())
}

#[test]
fn step_9_lowering_the_mode_retires_the_doctrine_on_claude_and_codex_at_once() -> TestResult {
    lowering_retires_the_doctrine("s9-both", r#"["claude","codex"]"#)
}
