//! `navori director status|verify|queue|report|inbox|release|log` (spec 0073, E4) on the built
//! binary, with a recorded `gh` on `PATH`, a local bare origin, a consenting main checkout, a linked
//! worktree and, where a terminal is needed, a pseudo-terminal from `script(1)`.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use navori_core::autonomy::consent;
use navori_core::autonomy::director::{self, Session};
use navori_core::autonomy::{identity, store_root};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

const DIRECTOR: &str = "session-director";
const WORKER: &str = "session-worker";

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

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

fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    cmd
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = git_cmd(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = git_cmd(dir).args(args).stderr(Stdio::null()).output()?;
    assert!(out.status.success(), "git {args:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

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
    /// A consenting main checkout on `dev` pushed to a bare origin, and a linked worktree on
    /// `feat/x` with one commit and a review sidecar, a receipt and a workplan under its state.
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
            .join(format!("director-{name}-{}", std::process::id()));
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
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                root.join("origin.git").to_str().ok_or("utf8")?,
            ],
        )?;
        fs::write(repo.join("navori.config.json"), CONFIG)?;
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
                .run(&world.repo, &["autonomy", "init"], Some(DIRECTOR))
                .status
                .success()
        );
        git(&world.repo, &["add", "."])?;
        git(&world.repo, &["commit", "-q", "-m", "init"])?;
        git(&world.repo, &["push", "-q", "origin", "dev"])?;
        consent::prepare(&world.repo)
            .map_err(|e| e.to_string())?
            .commit(&world.home, Path::new(BIN), "2026-12-05T00:00:00Z")?;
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
        world.head = git_out(&world.wt, &["rev-parse", "HEAD"])?;
        let handoffs = world.wt.join(".navori/state/handoffs");
        fs::create_dir_all(&handoffs)?;
        fs::write(handoffs.join("review_x.json"), "{}")?;
        fs::write(handoffs.join("receipt.txt"), "receipt\n")?;
        fs::write(
            handoffs.join("workplan_x.json"),
            r#"{"feature":"x","acceptance":[{"id":"A1"},{"id":"A2"}],"progress":{"A1":"cumplido"}}"#,
        )?;
        let spec = world.repo.join("specs/0001-demo");
        fs::create_dir_all(&spec)?;
        fs::write(
            spec.join("spec.md"),
            "# demo\n\n## Tareas\n\n1. first task\n2. second task\n",
        )?;
        let closed = world.repo.join("specs/0002-done");
        fs::create_dir_all(&closed)?;
        fs::write(
            closed.join("spec.md"),
            "## Tareas\n\n1. finished task\n\n## Cierre\n\ndone\n",
        )?;
        world.gh_pr("OPEN", "", "")?;
        Ok(world)
    }

    fn store_dir(&self) -> Result<PathBuf, Box<dyn Error>> {
        let id = identity(&self.repo).map_err(|e| format!("{e:?}"))?;
        Ok(store_root(&self.home).join(id.repo_id()))
    }

    fn lease_file(&self) -> Result<PathBuf, Box<dyn Error>> {
        Ok(self.store_dir()?.join(director::LEASE_FILE))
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

    fn command(&self, program: &str, dir: &Path, session: Option<&str>) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(dir)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("TERM", "xterm")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        if let Some(session) = session {
            cmd.env("CLAUDE_CODE_SESSION_ID", session);
        }
        cmd
    }

    /// Runs the binary in `dir` as `session` (none: no session variable), with no terminal.
    fn run(&self, dir: &Path, args: &[&str], session: Option<&str>) -> std::process::Output {
        self.command(BIN, dir, session)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("cannot run the binary: {error}"))
    }

    /// The recorded `gh`: `pr view` and `pr list` answer from files, anything else fails.
    /// `state` is OPEN, CLOSED or MERGED; `merged_at` and `merge_commit` are empty for none.
    fn gh_pr(&self, state: &str, merged_at: &str, merge_commit: &str) -> TestResult {
        let quoted = |value: &str| {
            if value.is_empty() {
                "null".to_owned()
            } else {
                format!("\"{value}\"")
            }
        };
        let commit = if merge_commit.is_empty() {
            "null".to_owned()
        } else {
            format!(r#"{{"oid":"{merge_commit}"}}"#)
        };
        let checks = r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"CheckRun","name":"e2e","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"}]"#;
        fs::write(
            self.stub.join("pr.json"),
            format!(
                r#"{{"number":9,"state":"{state}","isDraft":false,"isCrossRepository":false,"baseRefName":"dev","headRefName":"feat/x","headRefOid":"{}","files":[],"statusCheckRollup":{checks},"mergedAt":{},"mergeCommit":{commit}}}"#,
                self.head,
                quoted(merged_at)
            ),
        )?;
        fs::write(
            self.stub.join("list.json"),
            format!(
                r#"[{{"number":9,"title":"feat: x","isDraft":false,"baseRefName":"dev","headRefName":"feat/x","headRefOid":"{}","statusCheckRollup":{checks}}}]"#,
                self.head
            ),
        )?;
        let stub = self.stub.display();
        executable(
            &self.bin.join("gh"),
            &format!(
                "#!/bin/sh\ncase \"$1 $2\" in\n  \"pr view\") cat '{stub}/pr.json' ;;\n  \"pr list\") cat '{stub}/list.json' ;;\n  *) exit 1 ;;\nesac\n"
            ),
        )
    }

    /// Adds `body` to the recorded PR and answers `issue view <n>` as open or closed.
    fn gh_issues(&self, body: &str, open: &[u32], closed: &[u32]) -> TestResult {
        let mut pr: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(self.stub.join("pr.json"))?)?;
        pr["body"] = serde_json::Value::String(body.to_owned());
        fs::write(self.stub.join("pr.json"), pr.to_string())?;
        for (list, state) in [(open, "OPEN"), (closed, "CLOSED")] {
            for number in list {
                fs::write(
                    self.stub.join(format!("issue-{number}.json")),
                    format!(r#"{{"state":"{state}"}}"#),
                )?;
            }
        }
        let stub = self.stub.display();
        executable(
            &self.bin.join("gh"),
            &format!(
                "#!/bin/sh\ncase \"$1 $2\" in\n  \"pr view\") cat '{stub}/pr.json' ;;\n  \"pr list\") cat '{stub}/list.json' ;;\n  \"issue view\") cat '{stub}/issue-'\"$3\"'.json' ;;\n  *) exit 1 ;;\nesac\n"
            ),
        )
    }

    fn gh_offline(&self) -> TestResult {
        executable(&self.bin.join("gh"), "#!/bin/sh\nexit 1\n")
    }

    /// Runs the binary under a pseudo-terminal in `dir`, answering `answer` once `wait_for`
    /// appears on screen (or at once when it is empty). Returns the exit success and the screen.
    fn pty(
        &self,
        dir: &Path,
        args: &[&str],
        wait_for: &str,
        answer: &str,
    ) -> Result<(bool, String), Box<dyn Error>> {
        let line = format!("{BIN} {}", args.join(" "));
        let mut cmd = self.command("script", dir, Some("owner-terminal"));
        if cfg!(target_os = "macos") {
            cmd.args(["-q", "/dev/null", BIN]).args(args);
        } else {
            cmd.args(["-qec", &line, "/dev/null"]);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or("stdin")?;
        let mut stdout = child.stdout.take().ok_or("stdout")?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let reader = std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 || tx.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut screen = String::new();
        let mut answered = answer.is_empty();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => screen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !answered && screen.contains(wait_for) {
                std::thread::sleep(Duration::from_millis(300));
                let _ = stdin.write_all(answer.as_bytes());
                let _ = stdin.flush();
                answered = true;
            }
        }
        drop(stdin);
        let status = child.wait()?;
        let _ = reader.join();
        while let Ok(bytes) = rx.try_recv() {
            screen.push_str(&String::from_utf8_lossy(&bytes));
        }
        Ok((status.success(), screen))
    }

    /// The director queues one class (c) decision.
    fn queue_one(&self) -> TestResult {
        let out = self.run(
            &self.repo,
            &[
                "director",
                "queue",
                "add",
                "--rule",
                "releases",
                "--title",
                "Cut v1?",
                "--option",
                "ship",
                "--option",
                "wait",
                "--recommend",
                "wait",
                "--why",
                "CI is red",
            ],
            Some(DIRECTOR),
        );
        assert!(out.status.success(), "{}", text(&out.stderr));
        Ok(())
    }

    fn queue_file(&self) -> Result<PathBuf, Box<dyn Error>> {
        Ok(self.store_dir()?.join("queue/q0001.json"))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn status_takes_the_lease_and_shows_git_github_tasks_and_queue() -> TestResult {
    let w = World::new("status")?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    let screen = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let origin_head = git_out(&w.repo, &["rev-parse", "dev"])?;
    for needle in [
        "lease: held by this session (claude session-director)",
        &format!("origin/dev: {origin_head}"),
        "[main] dev",
        &format!("[linked] feat/x {} clean", &w.head[..12]),
        "workplan x: 1/2 cumplido",
        "#9 feat/x -> dev: feat: x",
        "checks: 1 passed, 1 failed, 0 pending",
        &format!("worktree: {} (HEAD is the PR head, clean)", w.wt.display()),
        "review: review_x.json",
        "receipt: yes",
        "0001-demo",
        "1. first task",
        "2. second task",
        "no pending decisions",
    ] {
        assert!(screen.contains(needle), "missing {needle:?} in:\n{screen}");
    }
    assert!(!screen.contains("0002-done"), "a closed spec is not active");
    assert!(w.lease_file()?.exists(), "status wrote the lease");
    Ok(())
}

#[test]
fn status_is_read_only_on_git_and_github() -> TestResult {
    let w = World::new("readonly")?;
    let before = git_out(&w.repo, &["for-each-ref"])?;
    let status_before = git_out(&w.repo, &["status", "--porcelain"])?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    assert!(out.status.success());
    assert_eq!(git_out(&w.repo, &["for-each-ref"])?, before);
    assert_eq!(git_out(&w.repo, &["status", "--porcelain"])?, status_before);
    Ok(())
}

#[test]
fn status_ignores_a_lease_with_a_future_date_and_takes_the_role() -> TestResult {
    let w = World::new("future")?;
    let id = identity(&w.repo).map_err(|e| format!("{e:?}"))?;
    fs::create_dir_all(w.store_dir()?)?;
    fs::write(
        w.lease_file()?,
        serde_json::json!({
            "session": WORKER,
            "engine": "claude",
            "checkout": id.main_checkout.to_string_lossy(),
            "renewedAt": "2999-01-01T00:00:00Z",
        })
        .to_string(),
    )?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    let screen = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        screen.contains("lease with a future date, ignored"),
        "{screen}"
    );
    let lease: serde_json::Value = serde_json::from_slice(&fs::read(w.lease_file()?)?)?;
    assert_eq!(lease["session"], DIRECTOR);
    Ok(())
}

#[test]
fn status_warns_when_another_session_holds_a_live_lease_and_does_not_take_it() -> TestResult {
    let w = World::new("foreign")?;
    w.take_lease(DIRECTOR)?;
    let out = w.run(&w.repo, &["director", "status"], Some(WORKER));
    let screen = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        screen.contains("warning: there is already a director (session session-director)"),
        "{screen}"
    );
    assert!(screen.contains("lease: held by another session (session-director)"));
    let lease: serde_json::Value = serde_json::from_slice(&fs::read(w.lease_file()?)?)?;
    assert_eq!(lease["session"], DIRECTOR);
    Ok(())
}

#[test]
fn status_without_a_session_id_or_in_a_worktree_does_not_take_the_lease() -> TestResult {
    let w = World::new("notaken")?;
    let anonymous = w.run(&w.repo, &["director", "status"], None);
    assert!(text(&anonymous.stdout).contains("lease: not taken (this session has no id"));
    let linked = w.run(&w.wt, &["director", "status"], Some(DIRECTOR));
    let screen = text(&linked.stdout);
    assert!(screen.contains("lease: not taken ("), "{screen}");
    assert!(screen.contains("only the director merges"), "{screen}");
    assert!(!w.lease_file()?.exists());
    Ok(())
}

#[test]
fn status_reports_github_unavailable_and_keeps_going() -> TestResult {
    let w = World::new("offline")?;
    w.gh_offline()?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    let screen = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        screen.contains("not available (gh did not answer)"),
        "{screen}"
    );
    assert!(screen.contains("1. first task"), "git and tasks still show");
    Ok(())
}

#[test]
fn status_with_a_damaged_lease_refuses_to_take_it_and_release_clears_it() -> TestResult {
    let w = World::new("damaged")?;
    w.take_lease(DIRECTOR)?;
    fs::write(w.lease_file()?, "garbage")?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    let screen = text(&out.stdout);
    assert!(
        screen.contains("lease: not taken (the director lease is damaged"),
        "{screen}"
    );
    assert_eq!(fs::read_to_string(w.lease_file()?)?, "garbage");
    let (ok, screen) = w.pty(
        &w.repo,
        &["director", "release"],
        "Release the director lease",
        "y",
    )?;
    assert!(ok, "{screen}");
    assert!(!w.lease_file()?.exists());
    let again = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    assert!(text(&again.stdout).contains("lease: held by this session"));
    Ok(())
}

#[test]
fn status_names_a_corrupt_queue_instead_of_hiding_it() -> TestResult {
    let w = World::new("badqueue")?;
    w.take_lease(DIRECTOR)?;
    w.queue_one()?;
    fs::write(w.queue_file()?, "garbage")?;
    let out = w.run(&w.repo, &["director", "status"], Some(DIRECTOR));
    assert!(out.status.success());
    assert!(
        text(&out.stdout).contains("unavailable (queue file q0001.json cannot be trusted"),
        "{}",
        text(&out.stdout)
    );
    let list = w.run(&w.repo, &["director", "queue"], Some(DIRECTOR));
    assert_eq!(list.status.code(), Some(1));
    assert!(text(&list.stderr).contains("cannot be trusted"));
    Ok(())
}

#[test]
fn verify_merged_accepts_a_real_merge_and_rejects_the_one_that_did_not_happen() -> TestResult {
    let w = World::new("merged")?;
    let on_origin = git_out(&w.repo, &["rev-parse", "dev"])?;
    w.gh_pr("MERGED", "2026-12-05T10:00:00Z", &on_origin)?;
    let real = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9", "--merged"],
        Some(DIRECTOR),
    );
    assert_eq!(text(&real.stdout), "verificado\n", "{}", text(&real.stderr));
    assert!(real.status.success());

    w.gh_pr("OPEN", "", "")?;
    let fake = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9", "--merged"],
        Some(DIRECTOR),
    );
    assert_eq!(fake.status.code(), Some(1));
    assert_eq!(
        text(&fake.stdout),
        "no verificado: PR #9 is OPEN, not merged\n"
    );

    w.gh_pr("MERGED", "2026-12-05T10:00:00Z", &w.head)?;
    let unreachable = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9", "--merged"],
        Some(DIRECTOR),
    );
    assert_eq!(unreachable.status.code(), Some(1));
    assert!(
        text(&unreachable.stdout).contains("is not reachable from origin/dev"),
        "{}",
        text(&unreachable.stdout)
    );

    w.gh_pr("MERGED", "", "")?;
    let bare = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9", "--merged"],
        Some(DIRECTOR),
    );
    assert!(text(&bare.stdout).contains("GitHub records no mergedAt"));
    Ok(())
}

#[test]
fn verify_ready_checks_the_worktree_and_its_evidence() -> TestResult {
    let w = World::new("ready")?;
    let ok = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9"],
        Some(DIRECTOR),
    );
    assert_eq!(text(&ok.stdout), "verificado\n", "{}", text(&ok.stderr));

    fs::write(w.wt.join("scratch.txt"), "x")?;
    let dirty = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9"],
        Some(DIRECTOR),
    );
    assert_eq!(dirty.status.code(), Some(1));
    assert!(
        text(&dirty.stdout).contains("has changes"),
        "{}",
        text(&dirty.stdout)
    );
    fs::remove_file(w.wt.join("scratch.txt"))?;

    fs::remove_file(w.wt.join(".navori/state/handoffs/receipt.txt"))?;
    let no_receipt = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9"],
        Some(DIRECTOR),
    );
    assert!(text(&no_receipt.stdout).contains("no receipt in the worktree"));
    fs::write(w.wt.join(".navori/state/handoffs/receipt.txt"), "r")?;

    fs::write(w.wt.join("later.txt"), "x")?;
    git(&w.wt, &["add", "later.txt"])?;
    git(&w.wt, &["commit", "-q", "-m", "more"])?;
    let moved = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9"],
        Some(DIRECTOR),
    );
    assert!(
        text(&moved.stdout).contains("no linked worktree is at the PR head"),
        "{}",
        text(&moved.stdout)
    );
    Ok(())
}

#[test]
fn director_verify_issue_needs_the_body_to_close_it_and_a_ready_claim_an_open_one() -> TestResult {
    let w = World::new("verify-issue")?;
    w.gh_issues("Batch.\n\nCloses #4\nFixes #5", &[4, 6], &[5])?;
    let run = |args: &[&str]| {
        let mut argv = vec!["director", "verify", "--pr", "9"];
        argv.extend_from_slice(args);
        w.run(&w.repo, &argv, Some(DIRECTOR))
    };
    // The body closes #4 and the issue is open: verified, and the line says what it closes.
    let ok = run(&["--issue", "4"]);
    assert_eq!(
        text(&ok.stdout),
        "closes: #4, #5\nverificado\n",
        "{}",
        text(&ok.stderr)
    );
    // #5 is named by the body but already closed; #6 is open but the body never closes it.
    let bad = run(&["--issue", "5", "--issue", "6"]);
    assert_eq!(bad.status.code(), Some(1));
    assert_eq!(
        text(&bad.stdout),
        "closes: #4, #5\nno verificado: issue #5 is already closed; the PR body does not close #6 (Closes/Fixes/Resolves #6)\n"
    );
    // No --issue: the closes line is information and the verdict is unchanged.
    assert_eq!(text(&run(&[]).stdout), "closes: #4, #5\nverificado\n");
    // A merged claim reads the body only.
    let on_origin = git_out(&w.repo, &["rev-parse", "dev"])?;
    w.gh_pr("MERGED", "2026-12-05T10:00:00Z", &on_origin)?;
    w.gh_issues("Closes #5", &[], &[5])?;
    let merged = w.run(
        &w.repo,
        &[
            "director", "verify", "--pr", "9", "--merged", "--issue", "5",
        ],
        Some(DIRECTOR),
    );
    assert_eq!(
        text(&merged.stdout),
        "closes: #5\nverificado\n",
        "{}",
        text(&merged.stderr)
    );
    let bad_number = run(&["--issue", "x"]);
    assert_eq!(bad_number.status.code(), Some(1));
    assert!(text(&bad_number.stderr).contains("--issue must be a number"));
    Ok(())
}

#[test]
fn verify_rejects_bad_arguments_and_unreachable_github() -> TestResult {
    let w = World::new("verify-args")?;
    for args in [
        &["director", "verify"][..],
        &["director", "verify", "--pr", "x"],
        &["director", "verify", "--pr", "9", "--feature", "../x"],
        &["director", "verify", "--pr", "9", "--pr", "10"],
    ] {
        let out = w.run(&w.repo, args, Some(DIRECTOR));
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    w.gh_offline()?;
    let offline = w.run(
        &w.repo,
        &["director", "verify", "--pr", "9"],
        Some(DIRECTOR),
    );
    assert_eq!(offline.status.code(), Some(1));
    assert!(text(&offline.stdout).starts_with("no verificado: GitHub did not answer"));
    Ok(())
}

#[test]
fn queue_add_list_and_the_role_it_needs() -> TestResult {
    let w = World::new("queue")?;
    w.take_lease(DIRECTOR)?;
    w.queue_one()?;
    let file: serde_json::Value = serde_json::from_slice(&fs::read(w.queue_file()?)?)?;
    assert_eq!(file["rule"], "releases");
    assert_eq!(file["recommend"], "wait");
    assert_eq!(file["options"], serde_json::json!(["ship", "wait"]));
    let list = w.run(&w.repo, &["director", "queue"], Some(DIRECTOR));
    let screen = text(&list.stdout);
    assert!(screen.contains("q0001 [releases] Cut v1?"), "{screen}");
    assert!(screen.contains("options: ship | wait"));
    assert!(screen.contains("recommended: wait (CI is red)"));

    let add = |session: Option<&str>, dir: &Path, rule: &str| {
        w.run(
            dir,
            &[
                "director",
                "queue",
                "add",
                "--rule",
                rule,
                "--title",
                "t",
                "--option",
                "a",
                "--option",
                "b",
                "--recommend",
                "a",
                "--why",
                "w",
            ],
            session,
        )
    };
    let foreign = add(Some(WORKER), &w.repo, "npm");
    assert_eq!(foreign.status.code(), Some(1));
    assert!(
        text(&foreign.stderr).contains("there is already a director (session session-director)")
    );
    let from_worktree = add(Some(DIRECTOR), &w.wt, "npm");
    assert_eq!(from_worktree.status.code(), Some(1));
    assert!(text(&from_worktree.stderr).contains("only the director merges"));
    let anonymous = add(None, &w.repo, "npm");
    assert_eq!(anonymous.status.code(), Some(1));
    let class_a = add(Some(DIRECTOR), &w.repo, "create-issues");
    assert_eq!(class_a.status.code(), Some(1));
    assert!(text(&class_a.stderr).contains("class (a)"));
    let unknown = add(Some(DIRECTOR), &w.repo, "nope");
    assert!(text(&unknown.stderr).contains("not a rule"));
    assert!(!w.store_dir()?.join("queue/q0002.json").exists());

    let bad = w.run(
        &w.repo,
        &[
            "director",
            "queue",
            "add",
            "--rule",
            "npm",
            "--title",
            "t",
            "--option",
            "a",
            "--recommend",
            "a",
            "--why",
            "w",
        ],
        Some(DIRECTOR),
    );
    assert_eq!(bad.status.code(), Some(1));
    assert!(text(&bad.stderr).contains("at least two different --option"));
    Ok(())
}

#[test]
fn queue_add_without_a_live_lease_is_refused() -> TestResult {
    let w = World::new("queue-nolease")?;
    let out = w.run(
        &w.repo,
        &[
            "director",
            "queue",
            "add",
            "--rule",
            "npm",
            "--title",
            "t",
            "--option",
            "a",
            "--option",
            "b",
            "--recommend",
            "a",
            "--why",
            "w",
        ],
        Some(DIRECTOR),
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("holds no live director lease"),
        "{}",
        text(&out.stderr)
    );
    assert!(!w.store_dir()?.join("queue").exists());
    Ok(())
}

#[test]
fn queue_resolve_without_a_terminal_fails_and_writes_nothing() -> TestResult {
    let w = World::new("resolve-notty")?;
    w.take_lease(DIRECTOR)?;
    w.queue_one()?;
    let before = fs::read(w.queue_file()?)?;
    let out = w.run(
        &w.repo,
        &["director", "queue", "resolve", "q0001", "--choice", "ship"],
        Some(DIRECTOR),
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("TTY"), "{}", text(&out.stderr));
    assert_eq!(fs::read(w.queue_file()?)?, before);
    Ok(())
}

#[test]
fn queue_resolve_with_a_terminal_asks_and_records_the_choice() -> TestResult {
    let w = World::new("resolve-tty")?;
    w.take_lease(DIRECTOR)?;
    w.queue_one()?;
    let before = fs::read(w.queue_file()?)?;
    let args = ["director", "queue", "resolve", "q0001", "--choice", "ship"];
    let (ok, screen) = w.pty(&w.repo, &args, "Resolve q0001 with ship", "n")?;
    assert!(ok, "answering no is an abort: {screen}");
    assert!(screen.contains("recommended: wait"), "{screen}");
    assert_eq!(fs::read(w.queue_file()?)?, before, "a no writes nothing");
    let (ok, screen) = w.pty(&w.repo, &args, "Resolve q0001 with ship", "y")?;
    assert!(ok, "{screen}");
    let file: serde_json::Value = serde_json::from_slice(&fs::read(w.queue_file()?)?)?;
    assert_eq!(file["resolution"]["choice"], "ship");
    let list = w.run(&w.repo, &["director", "queue"], Some(DIRECTOR));
    assert!(text(&list.stdout).contains("No pending decisions."));
    let (ok, screen) = w.pty(&w.repo, &args, "", "")?;
    assert!(!ok, "already resolved: {screen}");
    Ok(())
}

#[test]
fn queue_resolve_refuses_an_unknown_id_a_bad_choice_and_a_corrupt_file() -> TestResult {
    let w = World::new("resolve-bad")?;
    w.take_lease(DIRECTOR)?;
    w.queue_one()?;
    let before = fs::read(w.queue_file()?)?;
    for args in [
        &["director", "queue", "resolve", "q0009", "--choice", "ship"][..],
        &["director", "queue", "resolve", "q0001", "--choice", "burn"],
        &["director", "queue", "resolve", "../x", "--choice", "ship"],
    ] {
        let (ok, screen) = w.pty(&w.repo, args, "", "")?;
        assert!(!ok, "{args:?}: {screen}");
    }
    assert_eq!(fs::read(w.queue_file()?)?, before);
    fs::write(w.queue_file()?, "garbage")?;
    let (ok, screen) = w.pty(
        &w.repo,
        &["director", "queue", "resolve", "q0001", "--choice", "ship"],
        "",
        "",
    )?;
    assert!(!ok, "{screen}");
    assert_eq!(fs::read_to_string(w.queue_file()?)?, "garbage");
    Ok(())
}

#[test]
fn release_without_a_terminal_fails_and_keeps_the_lease() -> TestResult {
    let w = World::new("release-notty")?;
    w.take_lease(DIRECTOR)?;
    let out = w.run(&w.repo, &["director", "release"], Some(DIRECTOR));
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("TTY"));
    assert!(w.lease_file()?.exists());
    Ok(())
}

#[test]
fn release_with_a_terminal_frees_the_role_for_another_session() -> TestResult {
    let w = World::new("release-tty")?;
    w.take_lease(DIRECTOR)?;
    let (ok, screen) = w.pty(
        &w.repo,
        &["director", "release"],
        "Release the director lease",
        "n",
    )?;
    assert!(ok, "{screen}");
    assert!(w.lease_file()?.exists(), "a no keeps the lease");
    let (ok, screen) = w.pty(
        &w.repo,
        &["director", "release"],
        "Release the director lease",
        "y",
    )?;
    assert!(ok, "{screen}");
    assert!(screen.contains("session-director"), "{screen}");
    assert!(!w.lease_file()?.exists());
    let taken = w.run(&w.repo, &["director", "status"], Some(WORKER));
    assert!(text(&taken.stdout).contains("lease: held by this session (claude session-worker)"));
    Ok(())
}

#[test]
fn log_rejects_a_class_c_rule_and_accepts_a_class_a_one() -> TestResult {
    let w = World::new("log")?;
    w.take_lease(DIRECTOR)?;
    let owner = w.run(
        &w.repo,
        &[
            "director",
            "log",
            "--rule",
            "main",
            "--decision",
            "push",
            "--evidence",
            "x",
        ],
        Some(DIRECTOR),
    );
    assert_eq!(owner.status.code(), Some(1));
    assert!(text(&owner.stderr).contains("class (c)"));
    let ok = w.run(
        &w.repo,
        &[
            "director",
            "log",
            "--rule",
            "create-issues",
            "--decision",
            "opened #4",
            "--evidence",
            "u1",
            "--evidence",
            "u2",
        ],
        Some(DIRECTOR),
    );
    assert!(ok.status.success(), "{}", text(&ok.stderr));
    let line = fs::read_to_string(w.store_dir()?.join("decisions.jsonl"))?;
    let entry: serde_json::Value = serde_json::from_str(line.trim())?;
    assert_eq!(entry["evidence"], serde_json::json!(["u1", "u2"]));
    Ok(())
}

#[test]
fn report_and_inbox_use_files_under_the_director_checkout() -> TestResult {
    let w = World::new("channel")?;
    let body = w.root.join("body.txt");
    fs::write(&body, "PR 9 is ready; A12 green\n")?;
    let body_arg = body.to_str().ok_or("utf8")?;
    let sent = w.run(
        &w.wt,
        &[
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            body_arg,
        ],
        Some(WORKER),
    );
    assert!(sent.status.success(), "{}", text(&sent.stderr));
    let inbox_dir = w.repo.join(".navori/state/director/inbox");
    assert_eq!(
        fs::read_dir(&inbox_dir)?.count(),
        1,
        "the file is in the main checkout"
    );
    assert!(!w.wt.join(".navori/state/director").exists());

    let read = w.run(&w.repo, &["director", "inbox"], Some(DIRECTOR));
    let screen = text(&read.stdout);
    assert!(read.status.success(), "{}", text(&read.stderr));
    assert!(screen.contains("from claude session-worker:"), "{screen}");
    assert!(screen.contains("PR 9 is ready; A12 green"), "{screen}");
    let again = w.run(&w.repo, &["director", "inbox"], Some(DIRECTOR));
    assert_eq!(text(&again.stdout), "No messages.\n");

    let assign = w.root.join("task.txt");
    fs::write(&assign, "take task 2\n")?;
    let assigned = w.run(
        &w.repo,
        &[
            "director",
            "report",
            "--to",
            "worker-1",
            "--body-file",
            assign.to_str().ok_or("utf8")?,
        ],
        Some(DIRECTOR),
    );
    assert!(assigned.status.success(), "{}", text(&assigned.stderr));
    let mine = w.run(
        &w.wt,
        &["director", "inbox", "--for", "worker-1"],
        Some(WORKER),
    );
    assert!(text(&mine.stdout).contains("take task 2"));
    let nothing = w.run(&w.repo, &["director", "inbox"], Some(DIRECTOR));
    assert_eq!(text(&nothing.stdout), "No messages.\n");
    Ok(())
}

#[test]
fn report_and_inbox_refuse_bad_input_and_damaged_files() -> TestResult {
    let w = World::new("channel-bad")?;
    let body = w.root.join("body.txt");
    fs::write(&body, "hello\n")?;
    let body_arg = body.to_str().ok_or("utf8")?;
    let empty = w.root.join("empty.txt");
    fs::write(&empty, "  \n")?;
    let binary = w.root.join("binary.bin");
    fs::write(&binary, [0xff, 0xfe, 0x00])?;
    for args in [
        vec![
            "director",
            "report",
            "--to",
            "../x",
            "--body-file",
            body_arg,
        ],
        vec![
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            "/nonexistent/file",
        ],
        vec![
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            empty.to_str().ok_or("utf8")?,
        ],
        vec![
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            binary.to_str().ok_or("utf8")?,
        ],
        vec!["director", "report", "--to", "director"],
        vec!["director", "inbox", "--for", "a/b"],
    ] {
        let out = w.run(&w.repo, &args, Some(WORKER));
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    assert!(
        !w.repo.join(".navori/state/director").exists(),
        "nothing was written"
    );
    let sent = w.run(
        &w.repo,
        &[
            "director",
            "report",
            "--to",
            "director",
            "--body-file",
            body_arg,
        ],
        Some(WORKER),
    );
    assert!(sent.status.success());
    fs::write(
        w.repo.join(".navori/state/director/inbox/0-bad.json"),
        "garbage",
    )?;
    let read = w.run(&w.repo, &["director", "inbox"], Some(DIRECTOR));
    assert_eq!(read.status.code(), Some(1));
    assert!(text(&read.stderr).contains("cannot be read"));
    Ok(())
}

#[test]
fn director_group_lists_the_subcommands_and_rejects_unknown_ones() -> TestResult {
    let w = World::new("group")?;
    let help = w.run(&w.repo, &["director", "--help"], None);
    let screen = text(&help.stdout);
    for name in [
        "status", "verify", "log", "queue", "report", "inbox", "release",
    ] {
        assert!(screen.contains(name), "{name} missing:\n{screen}");
    }
    let unknown = w.run(&w.repo, &["director", "frobnicate"], None);
    assert_eq!(unknown.status.code(), Some(1));
    let extra = w.run(
        &w.repo,
        &["director", "queue", "frobnicate"],
        Some(DIRECTOR),
    );
    assert_eq!(extra.status.code(), Some(1));
    Ok(())
}

#[test]
fn queue_subcommand_help_names_the_queue_level() -> TestResult {
    let w = World::new("queue-help")?;
    for (sub, usage) in [
        ("add", "director queue add"),
        ("resolve", "director queue resolve"),
    ] {
        let help = w.run(&w.repo, &["director", "queue", sub, "--help"], None);
        let screen = text(&help.stdout);
        assert!(screen.contains(usage), "{sub}:\n{screen}");
    }
    Ok(())
}
