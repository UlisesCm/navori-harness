//! `navori merge` and `navori director log` (spec 0073, E3) on the built binary, with a recorded
//! `gh` on `PATH` (a script that answers from files and logs `pr merge`), a local bare origin, a
//! main checkout that consented, a lease, and a linked worktree whose review and receipt are
//! produced by the real `navori receipt` commands.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use navori_core::autonomy::consent;
use navori_core::autonomy::director::{self, Session};
use navori_core::autonomy::{identity, store_root};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

const SESSION: &str = "session-director";

/// `{mergeMethod}` is filled in by the world; `ci` is the `qualityGate.ci.untrustedPaths` of a
/// world whose receipt is signed with `--gate-ran ci`.
fn config(method: &str, ci: Option<&str>) -> String {
    let gate = ci.map_or_else(String::new, |untrusted| {
        format!(
            r#""qualityGate":{{"fast":"true","full":"true","ci":{{"workflow":".github/workflows/ci.yml","jobs":["checks"],"label":"full","untrustedPaths":[{untrusted}],"hookPaths":["hooks/**"],"hooksCommand":"bun run hooks:replay"}}}},"#
        )
    });
    format!(
        r#"{{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es",{gate}"autonomy":{{"mode":"orchestrated","integrationBranches":["dev"],"mergeMethod":"{method}","knownReds":[{{"workflow":"CI","job":"e2e","issue":7,"expires":"2999-01-01"}},{{"job":"Workers Builds","issue":8,"expires":"2999-01-01"}}]}}}}"#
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

/// What the recorded `gh` answers for `pr view`.
struct PrFacts {
    state: &'static str,
    base: &'static str,
    head_oid: String,
    checks: String,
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
    /// A consenting main checkout on `dev` (pushed to a bare origin), a lease of `SESSION`, a
    /// linked worktree on `feat/x` with a commit, and its sealed APPROVED review and receipt.
    fn new(name: &str, method: &str) -> Result<Self, Box<dyn Error>> {
        Self::build(name, method, None)
    }

    /// A world whose receipt is signed with `--gate-ran ci`; `untrusted` is the JSON list of
    /// `qualityGate.ci.untrustedPaths`.
    fn with_ci(name: &str, untrusted: &str) -> Result<Self, Box<dyn Error>> {
        Self::build(name, "merge", Some(untrusted))
    }

    fn build(name: &str, method: &str, ci: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
            .join(format!("merge-{name}-{}", std::process::id()));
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
        fs::write(repo.join("navori.config.json"), config(method, ci))?;
        let mut world = Self {
            root,
            home,
            repo,
            wt,
            bin,
            stub,
            head: String::new(),
        };
        let init = world.run(&world.repo, &["autonomy", "init"], &[]);
        assert!(init.status.success(), "autonomy init");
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
        world.head = git_out(&world.wt, &["rev-parse", "HEAD"])?;
        git(
            &world.wt,
            &["push", "-q", "origin", "HEAD:refs/pull/9/head"],
        )?;
        world.review_and_receipt(if ci.is_some() { "ci" } else { "full" })?;
        world.ci_run("success", "success")?;
        world.gh_ok(&PrFacts {
            state: "OPEN",
            base: "dev",
            head_oid: world.head.clone(),
            checks: r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"}]"#.to_owned(),
        })?;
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

    /// Runs the binary in `dir` as `session` (none: no session variable).
    fn run(&self, dir: &Path, args: &[&str], extra: &[(&str, &str)]) -> std::process::Output {
        let session = extra
            .iter()
            .find(|(k, _)| *k == "SESSION")
            .map(|(_, v)| *v)
            .or(Some(SESSION));
        let session = session.filter(|s| !s.is_empty());
        self.command(BIN, dir, session)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("cannot run the binary: {error}"))
    }

    /// `receipt review begin`, the reviewer's sidecar, `seal`, and `receipt sign`, in the worktree.
    fn review_and_receipt(&self, gate_ran: &str) -> TestResult {
        let begin = self.run(
            &self.wt,
            &["receipt", "review", "begin", "x", "--target", "dev"],
            &[],
        );
        let text = String::from_utf8_lossy(&begin.stdout).into_owned();
        assert!(
            begin.status.success(),
            "begin: {text}{}",
            String::from_utf8_lossy(&begin.stderr)
        );
        let nonce = text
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
        fs::write(handoffs.join("review_x.md"), "APPROVED\n")?;
        let seal = self.run(
            &self.wt,
            &[
                "receipt", "review", "seal", "x", "--nonce", &nonce, "--target", "dev",
            ],
            &[],
        );
        assert!(
            seal.status.success(),
            "seal: {}",
            String::from_utf8_lossy(&seal.stdout)
        );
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
                gate_ran,
            ],
            &[],
        );
        assert!(
            sign.status.success(),
            "sign: {}{}",
            String::from_utf8_lossy(&sign.stdout),
            String::from_utf8_lossy(&sign.stderr)
        );
        Ok(())
    }

    /// The recorded `gh`: answers `pr view` and `issue view` from files and logs `pr merge`.
    fn gh_ok(&self, pr: &PrFacts) -> TestResult {
        let pr_json = format!(
            r#"{{"number":9,"state":"{}","isDraft":false,"isCrossRepository":false,"baseRefName":"{}","headRefName":"feat/x","headRefOid":"{}","files":[{{"path":"feature.txt"}}],"statusCheckRollup":{},"mergeable":"MERGEABLE"}}"#,
            pr.state, pr.base, pr.head_oid, pr.checks
        );
        fs::write(self.stub.join("pr.json"), pr_json)?;
        fs::write(self.stub.join("issue-open.json"), r#"{"state":"OPEN"}"#)?;
        let stub = self.stub.display();
        let body = format!(
            "#!/bin/sh\n\
             case \"$1 $2\" in\n\
               \"pr view\") cat '{stub}/pr.json' ;;\n\
               \"issue view\") cat '{stub}/issue-open.json' ;;\n\
               \"api repos/{{owner}}/{{repo}}/actions/workflows/\"*) cat '{stub}/runs.json' ;;\n\
               \"api repos/{{owner}}/{{repo}}/actions/runs/71\") cat '{stub}/run-71.json' ;;\n\
               \"api repos/{{owner}}/{{repo}}/actions/runs/72\") cat '{stub}/run-72.json' ;;\n\
               \"api repos/{{owner}}/{{repo}}/actions/runs/\"*) cat '{stub}/jobs.json' ;;\n\
               \"pr merge\") echo \"$@\" >> '{stub}/merge.log' ;;\n\
               *) exit 1 ;;\n\
             esac\n"
        );
        executable(&self.bin.join("gh"), &body)
    }

    /// What the recorded `gh api` answers for the CI run of the head: its conclusion and the
    /// conclusion of the required job `checks`. An empty `run` means no run of that SHA.
    fn ci_run(&self, run: &str, job: &str) -> TestResult {
        let runs = if run.is_empty() {
            r#"{"workflow_runs":[]}"#.to_owned()
        } else {
            format!(
                r#"{{"workflow_runs":[{{"id":1,"run_attempt":1,"head_sha":"{}","status":"completed","conclusion":"{run}"}}]}}"#,
                self.head
            )
        };
        fs::write(self.stub.join("runs.json"), runs)?;
        fs::write(
            self.stub.join("jobs.json"),
            format!(r#"{{"jobs":[{{"name":"checks","conclusion":"{job}"}}]}}"#),
        )?;
        Ok(())
    }

    fn gh_offline(&self) -> TestResult {
        executable(&self.bin.join("gh"), "#!/bin/sh\nexit 1\n")
    }

    fn merge_log(&self) -> String {
        fs::read_to_string(self.stub.join("merge.log")).unwrap_or_default()
    }

    fn decisions(&self) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
        let text =
            fs::read_to_string(self.store_dir()?.join("decisions.jsonl")).unwrap_or_default();
        text.lines()
            .map(|line| serde_json::from_str(line).map_err(Into::into))
            .collect()
    }

    /// The director logs its second review of PR 9 at the head through the binary.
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
            &[],
        );
        assert!(
            out.status.success(),
            "log: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    }

    fn merge(&self, dir: &Path) -> std::process::Output {
        self.run(dir, &["merge", "9", "--feature", "x"], &[])
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn merge_merges_the_eligible_pr_with_the_head_sha_and_the_configured_method() -> TestResult {
    let world = World::new("ok", "squash")?;
    world.second_review()?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        world.merge_log().trim(),
        format!("pr merge 9 --squash --match-head-commit {}", world.head)
    );
    let rows = world.decisions()?;
    let merge = rows
        .iter()
        .find(|row| row["rule"] == "merge-integration")
        .ok_or("no merge row")?;
    assert_eq!(merge["sha"], world.head.as_str());
    assert_eq!(merge["pr"], 9);
    assert_eq!(merge["signer"]["session"], SESSION);
    assert_eq!(merge["signer"]["engine"], "claude");
    assert!(
        merge["evidence"]
            .as_array()
            .is_some_and(|e| e.iter().any(|x| x == "base:dev"))
    );
    Ok(())
}

#[test]
fn merge_defaults_to_the_merge_method_and_tolerates_a_known_red() -> TestResult {
    let world = World::new("red", "merge")?;
    world.second_review()?;
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: world.head.clone(),
        checks: r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"CheckRun","name":"e2e","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.merge_log().contains("--merge --match-head-commit"));
    assert!(String::from_utf8_lossy(&out.stdout).contains("CI/e2e#7"));
    Ok(())
}

#[test]
fn merge_tolerates_a_workflowless_known_red_for_an_app_check_and_a_status() -> TestResult {
    let world = World::new("red-app", "merge")?;
    world.second_review()?;
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: world.head.clone(),
        checks: r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"CheckRun","name":"Workers Builds","workflowName":"","status":"COMPLETED","conclusion":"FAILURE"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Workers Builds#8"));
    Ok(())
}

#[test]
fn merge_refuses_a_workflowless_name_under_a_real_workflow() -> TestResult {
    let world = World::new("red-app-ci", "merge")?;
    world.second_review()?;
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: world.head.clone(),
        checks: r#"[{"__typename":"CheckRun","name":"Workers Builds","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("CI/Workers Builds is red"),
        "{}",
        stderr(&out)
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

/// Run 71 was cancelled, so its `if: always()` job is red; run 72 of the same commit ends in
/// `conclusion` with that job green (#2199).
fn cancelled_run_world(name: &str, conclusion: &str) -> Result<World, Box<dyn std::error::Error>> {
    let world = World::new(name, "merge")?;
    world.second_review()?;
    let job = |run: u32, conclusion: &str| {
        format!(
            r#"{{"__typename":"CheckRun","name":"checks","workflowName":"CI","status":"COMPLETED","conclusion":"{conclusion}","detailsUrl":"https://github.com/o/r/actions/runs/{run}/job/1"}}"#
        )
    };
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: world.head.clone(),
        checks: format!("[{},{}]", job(71, "FAILURE"), job(72, "SUCCESS")),
    })?;
    for (run, conclusion) in [(71, "cancelled"), (72, conclusion)] {
        fs::write(
            world.stub.join(format!("run-{run}.json")),
            format!(
                r#"{{"id":{run},"workflow_id":5,"head_sha":"{}","event":"pull_request","status":"completed","conclusion":"{conclusion}"}}"#,
                world.head
            ),
        )?;
    }
    Ok(world)
}

#[test]
fn merge_passes_over_a_cancelled_run_when_another_run_of_the_commit_is_green() -> TestResult {
    let world = cancelled_run_world("cancelled-green", "success")?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.merge_log().contains("--match-head-commit"));
    let rows = world.decisions()?;
    let merge = rows
        .iter()
        .find(|row| row["rule"] == "merge-integration")
        .ok_or("no merge row")?;
    assert!(
        merge["evidence"]
            .as_array()
            .is_some_and(|e| e.iter().any(|x| x == "superseded-run:71"))
    );
    Ok(())
}

#[test]
fn merge_refuses_a_cancelled_run_when_the_other_run_failed() -> TestResult {
    let world = cancelled_run_world("cancelled-red", "failure")?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("red-outside-known-reds"),
        "{}",
        stderr(&out)
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_refuses_a_red_outside_the_known_reds_and_never_runs_gh_pr_merge() -> TestResult {
    let world = World::new("unknown-red", "merge")?;
    world.second_review()?;
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: world.head.clone(),
        checks: r#"[{"__typename":"CheckRun","name":"lint","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("red-outside-known-reds"),
        "{}",
        stderr(&out)
    );
    assert!(world.merge_log().is_empty());
    assert!(
        world
            .decisions()?
            .iter()
            .all(|r| r["rule"] != "merge-integration")
    );
    Ok(())
}

#[test]
fn merge_refuses_a_changed_head_a_changed_base_and_a_missing_second_review() -> TestResult {
    let world = World::new("moved", "merge")?;
    // No second review yet: that condition is named.
    let out = world.merge(&world.repo);
    assert!(stderr(&out).contains("second-review"), "{}", stderr(&out));
    world.second_review()?;
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "dev",
        head_oid: "f".repeat(40),
        checks: r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(
        stderr(&out).contains("[worktree]"),
        "head changed: {}",
        stderr(&out)
    );
    world.gh_ok(&PrFacts {
        state: "OPEN",
        base: "main",
        head_oid: world.head.clone(),
        checks: r#"[{"__typename":"CheckRun","name":"build","workflowName":"CI","status":"COMPLETED","conclusion":"SUCCESS"}]"#.to_owned(),
    })?;
    let out = world.merge(&world.repo);
    assert!(
        stderr(&out).contains("[integration-base]"),
        "base: {}",
        stderr(&out)
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_without_gh_says_sin_conexion() -> TestResult {
    let world = World::new("offline", "merge")?;
    world.second_review()?;
    world.gh_offline()?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("Sin conexion"), "{}", stderr(&out));
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_refuses_without_consent() -> TestResult {
    let world = World::new("noconsent", "merge")?;
    world.second_review()?;
    fs::remove_file(world.store_dir()?.join("consent.v2.json"))?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("[consent]"), "{}", stderr(&out));
    assert!(stderr(&out).contains("navori autonomy consent"));
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_from_a_worktree_checkout_names_the_director_role() -> TestResult {
    let world = World::new("worktree", "merge")?;
    world.second_review()?;
    let out = world.merge(&world.wt);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(
        text.contains("director-checkout") && text.contains("director"),
        "{text}"
    );
    assert!(text.contains(world.repo.to_str().ok_or("utf8")?), "{text}");
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_from_a_second_session_while_another_lease_is_live_is_refused() -> TestResult {
    let world = World::new("second-session", "merge")?;
    world.second_review()?;
    let out = world.run(
        &world.repo,
        &["merge", "9", "--feature", "x"],
        &[("SESSION", "another-session")],
    );
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("director-lease"), "{text}");
    assert!(
        text.contains("already a director") && text.contains(SESSION),
        "{text}"
    );
    assert!(world.merge_log().is_empty());
    // A session without any id cannot hold the role either.
    let out = world.run(
        &world.repo,
        &["merge", "9", "--feature", "x"],
        &[("SESSION", "")],
    );
    assert!(stderr(&out).contains("director-lease"), "{}", stderr(&out));
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn director_log_appends_a_signed_class_a_entry() -> TestResult {
    let world = World::new("log", "merge")?;
    let out = world.run(
        &world.repo,
        &[
            "director",
            "log",
            "--rule",
            "create-issues",
            "--decision",
            "opened issue 12",
            "--evidence",
            "https://example.com/issues/12",
            "--evidence",
            "notes.txt",
        ],
        &[],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let rows = world.decisions()?;
    let row = rows.last().ok_or("no row")?;
    assert_eq!(row["rule"], "create-issues");
    assert_eq!(row["signer"]["session"], SESSION);
    assert_eq!(row["evidence"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn director_log_refuses_class_c_rules_and_a_bare_decision() -> TestResult {
    let world = World::new("log-c", "merge")?;
    let out = world.run(
        &world.repo,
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
        &[],
    );
    assert!(!out.status.success());
    assert!(stderr(&out).contains("class (c)"), "{}", stderr(&out));
    let out = world.run(
        &world.repo,
        &["director", "log", "--rule", "comment", "--decision", "hi"],
        &[],
    );
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--evidence"), "{}", stderr(&out));
    assert!(world.decisions()?.is_empty());
    Ok(())
}

#[test]
fn director_log_refuses_outside_the_director_checkout_or_without_the_live_lease() -> TestResult {
    let world = World::new("log-role", "merge")?;
    let args = [
        "director",
        "log",
        "--rule",
        "comment",
        "--decision",
        "commented",
        "--evidence",
        "x",
    ];
    // From a linked worktree.
    let out = world.run(&world.wt, &args, &[]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("director-checkout"),
        "{}",
        stderr(&out)
    );
    // Another session while the lease is live.
    let out = world.run(&world.repo, &args, &[("SESSION", "intruder")]);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("already a director"),
        "{}",
        stderr(&out)
    );
    // No lease at all.
    fs::remove_file(world.store_dir()?.join("director.lease"))?;
    let out = world.run(&world.repo, &args, &[]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("director lease"), "{}", stderr(&out));
    assert!(world.decisions()?.is_empty());
    Ok(())
}

#[test]
fn merge_and_director_are_native_roots_with_usage() {
    for args in [["merge", "--help"], ["director", "--help"]] {
        let out = Command::new(BIN)
            .args(args)
            .env_clear()
            .output()
            .unwrap_or_else(|error| panic!("cannot run the binary: {error}"));
        assert!(out.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains(args[0]));
    }
    let out = Command::new(BIN)
        .args(["merge", "--feature", "x"])
        .env_clear()
        .output()
        .unwrap_or_else(|error| panic!("cannot run the binary: {error}"));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("PR"));
}

#[test]
fn merge_reports_a_moved_base_gate_as_stale() -> TestResult {
    let world = World::new("gatemoved", "merge")?;
    world.second_review()?;
    // The base gains a gate after the branch forked and after the receipt was signed.
    let config = fs::read_to_string(world.repo.join("navori.config.json"))?.replacen(
        "\"autonomy\"",
        "\"qualityGate\":{\"fast\":\"true\",\"full\":\"true\"},\"autonomy\"",
        1,
    );
    fs::write(world.repo.join("navori.config.json"), config)?;
    git(&world.repo, &["commit", "-q", "-am", "chore: gate"])?;
    git(&world.repo, &["push", "-q", "origin", "dev"])?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("the receipt is stale (gate)"),
        "{}",
        stderr(&out)
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}

#[test]
fn merge_accepts_a_ci_receipt_when_the_ci_run_is_green_on_the_head() -> TestResult {
    let world = World::with_ci("ci-green", r#"".github/**""#)?;
    world.second_review()?;
    let out = world.merge(&world.repo);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(world.merge_log().contains("--merge --match-head-commit"));
    Ok(())
}

#[test]
fn merge_refuses_a_ci_receipt_not_backed_by_a_green_run_naming_the_cause() -> TestResult {
    for (name, run, job, cause) in [
        (
            "ci-red",
            "success",
            "failure",
            "required jobs not green: checks=failure",
        ),
        ("ci-none", "", "success", "no CI run found for this SHA"),
    ] {
        let world = World::with_ci(name, r#"".github/**""#)?;
        world.second_review()?;
        world.ci_run(run, job)?;
        let out = world.merge(&world.repo);
        assert!(!out.status.success(), "{name}");
        let text = stderr(&out);
        assert!(
            text.contains("the ci receipt is not backed by a green CI run") && text.contains(cause),
            "{name}: {text}"
        );
        assert!(world.merge_log().is_empty(), "{name}");
    }
    Ok(())
}

// #2168: `director verify` reads a ci receipt against the PR's CI run, as `navori merge` does.
#[test]
fn director_verify_reads_a_ci_receipt_against_the_ci_run_of_the_pr() -> TestResult {
    let world = World::with_ci("verify-ci", r#"".github/**""#)?;
    let verify = |world: &World| {
        let out = world.run(
            &world.repo,
            &["director", "verify", "--pr", "9", "--feature", "x"],
            &[],
        );
        format!("{}{}", String::from_utf8_lossy(&out.stdout), stderr(&out))
    };
    let green = verify(&world);
    assert!(!green.contains("the ci receipt is not backed"), "{green}");
    world.ci_run("success", "failure")?;
    let red = verify(&world);
    assert!(
        red.contains("the ci receipt is not backed by a green CI run")
            && red.contains("required jobs not green: checks=failure"),
        "{red}"
    );
    Ok(())
}

#[test]
fn merge_refuses_a_ci_receipt_when_the_diff_touches_an_untrusted_path() -> TestResult {
    let world = World::with_ci("ci-untrusted", r#""feature.txt""#)?;
    world.second_review()?;
    let out = world.merge(&world.repo);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(
        text.contains("the ci receipt is not backed by a green CI run")
            && text.contains("feature.txt"),
        "{text}"
    );
    assert!(world.merge_log().is_empty());
    Ok(())
}
