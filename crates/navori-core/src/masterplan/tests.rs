//! Unit tests of the master plan against real repositories: a bare `origin` and a clone, in a
//! temporary directory each.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use super::state::{
    Fetch, IncomingOptions, LOCAL_REF, LOG_FILE, REMOTE_REF, ReadOptions, SliceState,
    check_incoming, marks_of, parse_log, plan_path, read_log, read_plan_state, rev_commit, show_at,
    specs_dir,
};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A temporary directory with an `origin.git` and a clone `work`.
struct Repo {
    root: PathBuf,
    work: PathBuf,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

const PLAN: &str = "# Plan: x\n\n## Objetivo\n\nUsuarios pagan.\n\n## Aceptación\n\n- Entorno: qa — https://qa.example.test\n- Rama de aceptación: qa\n- Rama destino: main\n- WIP: 1\n\n## Slices\n\n| ID | Actor → resultado | Spec | Commit |\n|---|---|---|---|\n| S1 | Cliente → paga | | |\n| S2 | Cliente → ve | | |\n\n## Decisiones\n\n| ID | Decisión |\n|---|---|\n| D1 | Usar stripe |\n";

impl Repo {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("navori-mp-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let root = crate::platform::paths::canonical_path(&root).expect("canonical");
        git(&root, &["init", "--bare", "-q", "origin.git"]);
        let work = root.join("work");
        git(&root, &["clone", "-q", "origin.git", "work"]);
        fs::create_dir_all(work.join("specs/_plan")).expect("plan dir");
        fs::write(work.join("specs/_plan/PLAN.md"), PLAN).expect("plan");
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", "plan"]);
        git(&work, &["branch", "-M", "main"]);
        git(&work, &["push", "-q", "origin", "main"]);
        git(&work, &["push", "-q", "origin", "main:qa"]);
        git(&work, &["fetch", "-q", "origin"]);
        Self { root, work }
    }

    fn commit(&self, message: &str) -> String {
        git(
            &self.work,
            &["commit", "-q", "--allow-empty", "-m", message],
        );
        git(&self.work, &["rev-parse", "HEAD"])
    }

    fn state(&self, now: f64) -> super::Result<super::state::PlanState> {
        read_plan_state(
            &self.work,
            &ReadOptions {
                now_secs: Some(now),
                ..ReadOptions::default()
            },
        )
    }
}

#[test]
fn marks_follow_the_three_forms() {
    for (message, want) in [
        ("feat: x\n\nSlice: S1", vec!["S1"]),
        ("feat: x\n\n  - Slice: s02  \n", vec!["S2"]),
        ("[S3] feat", vec!["S3"]),
        ("feat [s4] and [S5]", vec!["S4", "S5"]),
        ("feat on slice/S6-pay", vec!["S6"]),
        ("feat on Slice/s6-pay", vec!["S6"]),
        ("xslice/S6-pay", vec![]),
        ("Slice: S0", vec![]),
        ("[S0] [S00]", vec![]),
        ("Slice: S1 trailing", vec![]),
        ("Slice: S1\nSlice: S2\n\nSlice: S1", vec!["S1", "S2"]),
        ("a\nSlice: S1\r\nSlice: S2", vec!["S1", "S2"]),
        ("see Slice: S1", vec![]),
        ("[S1]\nSlice: S1\n[S9] later", vec!["S1"]),
        ("", vec![]),
    ] {
        assert_eq!(marks_of(message), want, "{message:?}");
    }
}

#[test]
fn the_state_follows_the_marks_and_the_branches() {
    let repo = Repo::new();
    let state = repo.state(0.0).expect("state");
    assert!(
        state
            .slices
            .iter()
            .all(|s| s.state == SliceState::Pendiente)
    );
    assert!(state.counted.is_empty());

    repo.commit("feat: pay\n\nSlice: S1");
    git(&repo.work, &["push", "-q", "origin", "main"]);
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[0].state, SliceState::EnCurso);
    assert!(state.slices[0].no_env);
    assert_eq!(state.counted, ["S1"]);

    git(&repo.work, &["push", "-q", "origin", "main:qa"]);
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[0].state, SliceState::Integrado);
    assert!(!state.slices[0].no_env);
    assert_eq!(state.slices[1].state, SliceState::Pendiente);
    assert!(!state.decisions[0].approved);
}

#[test]
fn an_unmerged_mark_warns_after_three_days() {
    let repo = Repo::new();
    git(&repo.work, &["checkout", "-q", "-b", "feature"]);
    repo.commit("feat: wip\n\nSlice: S2");
    let now = 4.0 * 86_400.0 + 4_000_000_000.0;
    let state = repo.state(now).expect("state");
    assert_eq!(state.slices[1].state, SliceState::EnCurso);
    assert!(
        state
            .warnings
            .iter()
            .any(|w| w.starts_with("S2: ") && w.contains("días sin integrarse")),
        "{:?}",
        state.warnings
    );
}

// Divergence: master-state-reads
#[test]
fn marks_outside_the_local_and_origin_branches_do_not_count() {
    let repo = Repo::new();
    git(&repo.work, &["checkout", "-q", "-b", "feature"]);
    let sha = repo.commit("feat: other\n\nSlice: S2");
    git(&repo.work, &["checkout", "-q", "main"]);
    git(&repo.work, &["branch", "-D", "feature"]);
    // Only a stash-like ref and another remote keep the commit: C8 reads neither.
    git(&repo.work, &["update-ref", "refs/stash", &sha]);
    git(&repo.work, &["update-ref", "refs/remotes/other/x", &sha]);
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[1].state, SliceState::Pendiente);
}

// Divergence: master-state-reads
#[test]
fn a_branch_name_that_is_a_refspec_is_refused_before_git_runs() {
    let repo = Repo::new();
    let plan = PLAN.replace(
        "Rama de aceptación: qa",
        "Rama de aceptación: +refs/heads/other:refs/heads/work",
    );
    fs::write(repo.work.join("specs/_plan/PLAN.md"), plan).expect("plan");
    git(&repo.work, &["branch", "work"]);
    let before = git(&repo.work, &["rev-parse", "work"]);
    for fetch in [Fetch::No, Fetch::Yes, Fetch::Required] {
        let error = read_plan_state(
            &repo.work,
            &ReadOptions {
                fetch,
                ..ReadOptions::default()
            },
        )
        .expect_err("refused");
        assert!(error.0.starts_with("nombre de rama inválido"), "{error}");
    }
    assert_eq!(git(&repo.work, &["rev-parse", "work"]), before);
}

#[test]
fn a_missing_tracking_ref_names_the_fetch_to_run() {
    let repo = Repo::new();
    let plan = PLAN.replace("Rama de aceptación: qa", "Rama de aceptación: nada");
    fs::write(repo.work.join("specs/_plan/PLAN.md"), plan).expect("plan");
    let error = repo.state(0.0).expect_err("missing");
    assert!(error.0.contains("no puedo resolver origin/nada"), "{error}");
}

#[test]
fn a_shallow_clone_fails_closed() {
    let repo = Repo::new();
    repo.commit("feat: more history");
    git(&repo.work, &["push", "-q", "origin", "main"]);
    let url = format!("file://{}", repo.root.join("origin.git").display());
    git(
        &repo.root,
        &["clone", "-q", "--depth", "1", &url, "shallow"],
    );
    let error =
        read_plan_state(&repo.root.join("shallow"), &ReadOptions::default()).expect_err("shallow");
    assert!(error.0.starts_with("clon superficial"), "{error}");
}

fn write_log(repo: &Repo, branch_ref: &str, parent: Option<&str>, lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    fs::write(repo.root.join("log.tmp"), body).expect("tmp");
    let blob = git(&repo.work, &["hash-object", "-w", "../log.tmp"]);
    let tree = {
        let out = Command::new("git")
            .args(["mktree"])
            .current_dir(&repo.work)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("mktree");
        use std::io::Write as _;
        let mut child = out;
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(format!("100644 blob {blob}\t{LOG_FILE}\n").as_bytes())
            .expect("write");
        let done = child.wait_with_output().expect("wait");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    };
    let mut args = vec!["commit-tree", tree.as_str(), "-m", "log"];
    if let Some(parent) = parent {
        args.extend(["-p", parent]);
    }
    let commit = git(&repo.work, &args);
    git(&repo.work, &["update-ref", branch_ref, &commit]);
    commit
}

fn line(id: &str, verdict: &str, commit: &str, extra: &str) -> String {
    format!(
        r#"{{"id":"{id}","verdict":"{verdict}","at":"2026-01-01T00:00:00.000Z","env":"qa","commit":"{commit}","by":"user"{extra}}}"#
    )
}

// Divergence: master-state-reads
#[test]
fn the_log_is_the_descendant_of_the_local_and_the_remote_branch() {
    let repo = Repo::new();
    let head = git(&repo.work, &["rev-parse", "HEAD"]);
    let first = write_log(
        &repo,
        REMOTE_REF,
        None,
        &[&line("S1", "accepted", &head, "")],
    );
    // The local branch is ahead: unpublished verdicts win.
    write_log(
        &repo,
        LOCAL_REF,
        Some(&first),
        &[
            &line("S1", "accepted", &head, ""),
            &line("S2", "accepted", &head, ""),
        ],
    );
    assert_eq!(read_log(&repo.work).expect("log").len(), 2);
    // The remote moved on from the local one: it wins.
    git(&repo.work, &["update-ref", LOCAL_REF, &first]);
    let newer = write_log(
        &repo,
        REMOTE_REF,
        Some(&first),
        &[
            &line("S1", "accepted", &head, ""),
            &line("S2", "rejected", &head, r#","notes":["x"]"#),
        ],
    );
    let entries = read_log(&repo.work).expect("log");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].id, "S2");
    // Both moved: fail closed, naming both.
    write_log(
        &repo,
        LOCAL_REF,
        Some(&first),
        &[
            &line("S1", "accepted", &head, ""),
            &line("S3", "accepted", &head, ""),
        ],
    );
    let error = read_log(&repo.work).expect_err("diverged");
    assert!(error.0.contains("divergen"), "{error}");
    assert!(error.0.contains(&newer[..7]), "{error}");
    assert!(error.0.contains("navori master accept"), "{error}");
    assert!(error.0.contains("perderías los veredictos"), "{error}");
}

// Divergence: master-state-reads
#[test]
fn an_absent_log_is_empty_but_an_unreadable_one_is_an_error() {
    let repo = Repo::new();
    assert!(read_log(&repo.work).expect("absent").is_empty());
    let head = git(&repo.work, &["rev-parse", "HEAD"]);
    let log = write_log(
        &repo,
        LOCAL_REF,
        None,
        &[&line("S1", "accepted", &head, "")],
    );
    assert_eq!(read_log(&repo.work).expect("log").len(), 1);
    // The ref is there, its blob is not: `show` fails and the log is NOT read as empty (C3).
    let blob = git(&repo.work, &["rev-parse", &format!("{log}:{LOG_FILE}")]);
    let object = repo
        .work
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    fs::remove_file(object).expect("remove the blob");
    assert!(read_log(&repo.work).is_err());
    assert!(show_at(&repo.work, &log, LOG_FILE).is_err());
    // A commit without the file is absent, not failed.
    assert_eq!(show_at(&repo.work, "HEAD", LOG_FILE).expect("absent"), None);
    assert_eq!(
        rev_commit(&repo.work, "refs/heads/nope").expect("absent"),
        None
    );
}

#[test]
fn log_lines_are_validated_like_the_schema() {
    let ok = line("S01", "rejected", "abcd1234", r#","notes":["a"],"x":1"#);
    let parsed = parse_log(&[&ok, "", "  "]).expect("parses");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].id, "S1");
    assert_eq!(parsed[0].notes.as_deref(), Some(&["a".to_owned()][..]));
    for bad in [
        "not json",
        "[]",
        r#"{"id":"x1","verdict":"accepted","at":"t","env":"e","commit":"abcd","by":"user"}"#,
        r#"{"id":"S1","verdict":"maybe","at":"t","env":"e","commit":"abcd","by":"user"}"#,
        r#"{"id":"S1","verdict":"accepted","at":"t","env":"e","commit":"xyz","by":"user"}"#,
        r#"{"id":"S1","verdict":"accepted","at":"t","env":"e","commit":"abcd","by":"bot"}"#,
        r#"{"id":"S1","verdict":"accepted","at":"t","env":"e","commit":"abcd","by":"user","evidence":3}"#,
    ] {
        let error = parse_log(&[bad]).expect_err("rejected");
        assert!(
            error.0.starts_with("acceptance.jsonl ilegible (línea 1)"),
            "{error}"
        );
    }
    let round = parse_log(&[&ok]).expect("parses")[0].line();
    assert_eq!(
        round,
        line("S1", "rejected", "abcd1234", r#","notes":["a"]"#)
    );
}

#[test]
fn a_rejection_holds_until_a_marked_commit_reaches_the_acceptance_branch() {
    let repo = Repo::new();
    repo.commit("feat: pay\n\nSlice: S1");
    git(
        &repo.work,
        &["push", "-q", "origin", "main:qa", "main:main"],
    );
    let acc = git(&repo.work, &["rev-parse", "origin/qa"]);
    write_log(
        &repo,
        LOCAL_REF,
        None,
        &[&line(
            "S1",
            "rejected",
            &acc,
            r#","notes":["fix the total"]"#,
        )],
    );
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[0].state, SliceState::EnCurso);
    assert_eq!(state.slices[0].notes, ["fix the total"]);

    repo.commit("fix: total\n\nSlice: S1");
    git(&repo.work, &["push", "-q", "origin", "main:qa"]);
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[0].state, SliceState::Integrado);
    assert_eq!(state.slices[0].notes, ["fix the total"]);
}

#[test]
fn an_accepted_slice_is_closed_and_leaves_the_count() {
    let repo = Repo::new();
    repo.commit("feat: pay\n\nSlice: S1");
    git(
        &repo.work,
        &["push", "-q", "origin", "main:qa", "main:main"],
    );
    let acc = git(&repo.work, &["rev-parse", "origin/qa"]);
    write_log(
        &repo,
        LOCAL_REF,
        None,
        &[
            &line("S1", "accepted", &acc, r#","evidence":"https://e.test/1""#),
            &line("D1", "accepted", &acc, ""),
        ],
    );
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.slices[0].state, SliceState::Aceptado);
    assert_eq!(
        state.slices[0].evidence.as_deref(),
        Some("https://e.test/1")
    );
    assert!(state.counted.is_empty());
    assert!(state.decisions[0].approved);
}

#[test]
fn an_orphan_mark_warns_and_counts() {
    let repo = Repo::new();
    repo.commit("feat: ghost\n\nSlice: S9");
    git(&repo.work, &["push", "-q", "origin", "main"]);
    let state = repo.state(0.0).expect("state");
    assert_eq!(state.counted, ["S9"]);
    assert!(
        state
            .warnings
            .iter()
            .any(|w| w.starts_with("S9: marca huérfana")),
        "{:?}",
        state.warnings
    );
}

#[test]
fn the_wip_gate_reads_the_plan_of_the_base_and_counts_the_marks_of_the_pr() {
    let repo = Repo::new();
    repo.commit("feat: pay\n\nSlice: S1");
    git(&repo.work, &["push", "-q", "origin", "main"]);
    git(&repo.work, &["checkout", "-q", "-b", "slice/s2-view"]);
    repo.commit("feat: view\n\nSlice: S2");
    let options = IncomingOptions::default();
    // S1 already counts and the limit is 1: S2 does not fit.
    let result = check_incoming(&repo.work, "HEAD", "main", &options).expect("incoming");
    assert!(!result.ok);
    assert_eq!(result.incoming, ["S2"]);
    assert_eq!(result.new_slices, ["S2"]);
    assert_eq!(result.counted, ["S1"]);
    assert!((result.limit - 1.0).abs() < f64::EPSILON);
    // Its own PLAN.md cannot raise the limit: the base's wins.
    let raised = PLAN.replace("WIP: 1", "WIP: 9");
    fs::write(repo.work.join("specs/_plan/PLAN.md"), raised).expect("plan");
    git(&repo.work, &["commit", "-q", "-am", "raise"]);
    assert!(
        !check_incoming(&repo.work, "HEAD", "main", &options)
            .expect("incoming")
            .ok
    );
    // Naming the branch without the title mark is its own failure.
    let result = check_incoming(
        &repo.work,
        "HEAD",
        "main",
        &IncomingOptions {
            branch: Some("slice/S2-view".to_owned()),
            title: Some("feat: view".to_owned()),
            ..IncomingOptions::default()
        },
    )
    .expect("incoming");
    assert_eq!(result.title_missing.as_deref(), Some("S2"));
    // A base without PLAN.md has no WIP to apply.
    git(&repo.work, &["checkout", "-q", "-b", "bare", "main"]);
    git(&repo.work, &["rm", "-q", "-r", "specs"]);
    git(&repo.work, &["commit", "-q", "-m", "no plan"]);
    git(&repo.work, &["push", "-q", "origin", "bare"]);
    let result = check_incoming(&repo.work, "HEAD", "bare", &options).expect("incoming");
    assert!(result.ok && result.no_plan);
}

#[test]
fn the_plan_lives_in_the_specs_dir_of_the_config() {
    let repo = Repo::new();
    assert_eq!(
        plan_path(&repo.work).expect("path"),
        repo.work.join("specs/_plan/PLAN.md")
    );
    fs::write(
        repo.work.join("navori.config.json"),
        r#"{"sdd":{"specsDir":"docs/../plans/"}}"#,
    )
    .expect("config");
    // A config the schema does not accept is a line naming the file (D1).
    let error = plan_path(&repo.work).expect_err("unreadable");
    assert!(error.0.contains("navori.config.json"), "{error}");
    let config = super::state::read_config(&repo.work);
    if let Ok(config) = config {
        assert_eq!(specs_dir(&config.data), "docs/../plans/");
    }
}
