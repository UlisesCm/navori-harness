//! `navori master` against real repositories: a bare `origin` and clones of it, in a temporary
//! directory each. Verdicts are recorded and published with real git, two clones race for the
//! branch, and the refusals (flag off, tokens between `master` and the leaf, no `--approved-by`,
//! a refspec in `PLAN.md`) leave no `navori/acceptance` ref behind.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test assertions")]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use navori_cli::master::{Ran, execute};

static COUNTER: AtomicU32 = AtomicU32::new(0);

const CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"es","harness":{"masterPlan":true}}"#;
const CONFIG_OFF: &str =
    r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"es"}"#;
const PLAN: &str = "# Plan: demo\n\n## Objetivo\n\nUsuarios pagan.\n\n## Aceptación\n\n- Entorno: qa — https://qa.example.test\n- Rama de aceptación: qa\n- Rama destino: main\n- WIP: 2\n\n## Slices\n\n| ID | Actor → resultado | Spec | Commit |\n|---|---|---|---|\n| S1 | Cliente → paga | | |\n| S2 | Cliente → ve | | |\n\n## Decisiones\n\n| ID | Decisión |\n|---|---|\n| D1 | Usar stripe |\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_raw(dir, args);
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_raw(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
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
        .expect("git runs")
}

/// A bare `origin` and its clones.
struct World {
    root: PathBuf,
    origin: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl World {
    /// `origin` with `main` and `qa` at the plan commit, and a clone `a` of it.
    fn new(plan: &str, config: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("navori-master-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("root");
        let root = fs::canonicalize(root).expect("canonical");
        let origin = root.join("origin.git");
        git(&root, &["init", "--bare", "-q", "origin.git"]);
        let world = Self { root, origin };
        let a = world.clone_as("a");
        fs::create_dir_all(a.join("specs/_plan")).expect("plan dir");
        fs::write(a.join("specs/_plan/PLAN.md"), plan).expect("plan");
        fs::write(a.join("navori.config.json"), config).expect("config");
        git(&a, &["add", "."]);
        git(&a, &["commit", "-q", "-m", "plan"]);
        git(&a, &["branch", "-M", "main"]);
        git(&a, &["push", "-q", "origin", "main", "main:qa"]);
        git(&a, &["fetch", "-q", "origin"]);
        world
    }

    fn clone_as(&self, name: &str) -> PathBuf {
        git(&self.root, &["clone", "-q", "origin.git", name]);
        self.root.join(name)
    }

    fn remote(&self, args: &[&str]) -> std::process::Output {
        git_raw(&self.origin, args)
    }

    fn remote_has_log(&self) -> bool {
        self.remote(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/heads/navori/acceptance",
        ])
        .status
        .success()
    }

    fn remote_log(&self) -> Vec<String> {
        git(
            &self.origin,
            &["show", "refs/heads/navori/acceptance:acceptance.jsonl"],
        )
        .lines()
        .map(str::to_owned)
        .collect()
    }
}

/// A slice marked on `main` and `qa`.
fn integrate(dir: &Path, id: &str) {
    git(
        dir,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            &format!("feat: work\n\nSlice: {id}"),
        ],
    );
    git(dir, &["push", "-q", "origin", "main", "main:qa"]);
}

fn run(dir: &Path, args: &[&str]) -> Ran {
    let argv: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    execute(&argv, dir, false)
}

fn ok(ran: &Ran) {
    assert_eq!(
        ran.code, 0,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
}

fn refused(ran: &Ran, needle: &str) {
    assert_eq!(
        ran.code, 1,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(
        ran.stdout.is_empty() || ran.stdout.contains("USAGE"),
        "{:?}",
        ran.stdout
    );
    assert!(
        ran.stderr.contains(needle),
        "{:?} lacks {needle:?}",
        ran.stderr
    );
}

#[test]
fn status_and_check_report_the_plan() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    let status = run(&a, &["master", "status"]);
    ok(&status);
    assert_eq!(
        status.stdout,
        "aceptación en qa (https://qa.example.test), rama qa · destino main · WIP 0/2\nS1   pendiente  Cliente → paga\nS2   pendiente  Cliente → ve\nD1   propuesta  Usar stripe\n"
    );
    assert_eq!(status.stderr, "");
    let check = run(&a, &["master", "check"]);
    ok(&check);
    assert_eq!(
        check.stdout,
        "plan ok · aceptación en qa (https://qa.example.test), rama qa · destino main · WIP 0/2\n"
    );
    // `--no-fetch` says so (C4).
    let local = run(&a, &["master", "check", "--no-fetch"]);
    ok(&local);
    assert!(
        local.stderr.contains("aviso: sin fetch: refs locales"),
        "{:?}",
        local.stderr
    );

    integrate(&a, "S1");
    let line = run(&a, &["master", "status", "--line"]);
    ok(&line);
    assert_eq!(
        line.stdout,
        "Plan maestro — estado local, sin fetch: 1 integrado · 1 pendiente. Detalle: navori master status.\n"
    );
    let json = run(&a, &["master", "status", "--json", "--no-fetch"]);
    ok(&json);
    assert!(
        json.stdout.starts_with("{\"acceptance\":{\"env\":\"qa\""),
        "{}",
        json.stdout
    );
    assert!(
        json.stdout.contains("\"counted\":[\"S1\"]"),
        "{}",
        json.stdout
    );
    let detail = run(&a, &["master", "status", "s01"]);
    ok(&detail);
    assert_eq!(detail.stdout, "S1   integrado  Cliente → paga\n");
    refused(
        &run(&a, &["master", "status", "S9"]),
        "S9 no está en el índice",
    );
}

#[test]
fn accept_records_publishes_and_closes_the_slice() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    let ran = run(
        &a,
        &[
            "master",
            "accept",
            "S1",
            "--approved-by",
            "user",
            "--evidence",
            "https://e.test/1",
        ],
    );
    ok(&ran);
    let lines: Vec<&str> = ran.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("S1 aceptado 20"), "{}", lines[0]);
    assert!(
        lines[0].ends_with(" · evidencia https://e.test/1"),
        "{}",
        lines[0]
    );
    assert_eq!(lines[1], "publicado en origin/navori/acceptance");
    assert_eq!(ran.stderr, "");

    let log = world.remote_log();
    assert_eq!(log.len(), 1);
    let entry = &log[0];
    assert!(
        entry.starts_with(r#"{"id":"S1","verdict":"accepted","at":""#),
        "{entry}"
    );
    assert!(entry.contains(r#""env":"qa","commit":""#), "{entry}");
    assert!(
        entry.ends_with(r#""by":"user","evidence":"https://e.test/1"}"#),
        "{entry}"
    );
    let author = git(
        &world.origin,
        &[
            "log",
            "-1",
            "--format=%an <%ae>",
            "refs/heads/navori/acceptance",
        ],
    );
    assert_eq!(author, "navori <navori@localhost>");
    // HEAD, the index and the tree are untouched.
    assert_eq!(git(&a, &["status", "--porcelain"]), "");
    assert_eq!(git(&a, &["rev-parse", "--abbrev-ref", "HEAD"]), "main");

    let status = run(&a, &["master", "status", "--no-fetch"]);
    ok(&status);
    assert!(
        status.stdout.contains("S1   aceptado   Cliente → paga"),
        "{}",
        status.stdout
    );
    assert!(status.stdout.contains("WIP 0/2\n"), "{}", status.stdout);
    // A decision is accepted apart from slices.
    let decision = run(&a, &["master", "accept", "D1", "--approved-by", "user"]);
    ok(&decision);
    assert_eq!(world.remote_log().len(), 2);
    refused(
        &run(&a, &["master", "accept", "D1", "--approved-by", "user"]),
        "D1 ya está aceptada",
    );
}

#[test]
fn reject_keeps_the_open_tasks() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    refused(
        &run(&a, &["master", "reject", "S1", "--approved-by", "user"]),
        "reject requiere al menos un --notes con la tarea pendiente",
    );
    assert!(!world.remote_has_log());
    let ran = run(
        &a,
        &[
            "master",
            "reject",
            "S1",
            "--approved-by",
            "user",
            "--notes",
            "fix total",
            "--notes=retest",
        ],
    );
    ok(&ran);
    assert!(ran.stdout.starts_with("S1 rechazado 20"), "{}", ran.stdout);
    assert!(ran.stdout.contains(" · 2 nota(s)\n"), "{}", ran.stdout);
    assert!(world.remote_log()[0].ends_with(r#""notes":["fix total","retest"]}"#));
    let detail = run(&a, &["master", "status", "S1"]);
    assert_eq!(
        detail.stdout,
        "S1   en curso   Cliente → paga · rechazado: 2 tareas\n- [ ] fix total\n- [ ] retest\n"
    );
}

#[test]
fn an_invalid_batch_records_nothing() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    refused(
        &run(
            &a,
            &["master", "accept", "S1", "S2", "--approved-by", "user"],
        ),
        "S2 está pendiente: solo se acepta un slice integrado",
    );
    refused(
        &run(
            &a,
            &["master", "accept", "S1", "S1", "--approved-by", "user"],
        ),
        "hay IDs repetidos",
    );
    refused(
        &run(
            &a,
            &["master", "accept", "S1", "D1", "--approved-by", "user"],
        ),
        "no lo mezcles",
    );
    refused(
        &run(
            &a,
            &[
                "master",
                "accept",
                "S1",
                "--evidence",
                "ftp://x",
                "--approved-by",
                "user",
            ],
        ),
        "URL http(s)",
    );
    refused(
        &run(&a, &["master", "accept", "--approved-by", "user"]),
        "indica al menos un ID",
    );
    assert!(!world.remote_has_log());
    assert!(
        !git_raw(
            &a,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/navori/acceptance"
            ]
        )
        .status
        .success()
    );
}

// Divergence: master-verdicts-fail-closed
#[test]
fn a_verdict_needs_the_user_flag_the_master_plan_flag_and_a_plain_argv() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    let nothing_written = |why: &str| {
        assert!(!world.remote_has_log(), "{why}: remote");
        assert!(
            !git_raw(
                &a,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/heads/navori/acceptance"
                ]
            )
            .status
            .success(),
            "{why}: local"
        );
    };
    refused(
        &run(&a, &["master", "accept", "S1"]),
        "requieren --approved-by user",
    );
    refused(
        &run(&a, &["master", "accept", "S1", "--approved-by", "bot"]),
        "requieren --approved-by user",
    );
    nothing_written("no --approved-by user");
    // A token between `master` and the leaf: citty would run it, the hook would not see it.
    for argv in [
        &["master", "-x", "accept", "S1", "--approved-by", "user"][..],
        &["master", "--cwd=.", "accept", "S1", "--approved-by", "user"],
        &["master", "--yes", "accept", "S1", "--approved-by", "user"],
    ] {
        refused(
            &run(&a, argv),
            "no admite banderas ni argumentos entre 'master' y",
        );
    }
    // The group declares no `--cwd`, so its value is read as the subcommand: citty fails too.
    refused(
        &run(
            &a,
            &[
                "master",
                "--cwd",
                ".",
                "reject",
                "S1",
                "--approved-by",
                "user",
                "--notes",
                "x",
            ],
        ),
        "Unknown command",
    );
    nothing_written("interleaved tokens");
    // The flag the confirmation hook hangs from.
    fs::write(a.join("navori.config.json"), CONFIG_OFF).expect("config");
    let off = run(&a, &["master", "accept", "S1", "--approved-by", "user"]);
    refused(&off, "requiere harness.masterPlan: true");
    assert!(off.stderr.contains("navori master init"), "{}", off.stderr);
    nothing_written("flag off");
    // No plan at all.
    fs::remove_file(a.join("specs/_plan/PLAN.md")).expect("rm");
    refused(
        &run(&a, &["master", "accept", "S1", "--approved-by", "user"]),
        "accept requiere specs/_plan/PLAN.md",
    );
    nothing_written("no plan");
}

#[test]
fn two_clones_that_race_for_the_branch_keep_both_verdicts() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    integrate(&a, "S2");
    let b = world.clone_as("b");
    git(&b, &["fetch", "-q", "origin"]);

    // `a` records S1 while its remote is unreachable: the verdict stays local, unpublished.
    let url = git(&a, &["remote", "get-url", "origin"]);
    git(
        &a,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    let offline = run(
        &a,
        &[
            "master",
            "accept",
            "S1",
            "--approved-by",
            "user",
            "--no-fetch",
        ],
    );
    ok(&offline);
    assert!(
        offline
            .stderr
            .contains("sin publicar: sin conexión o sin remoto"),
        "{}",
        offline.stderr
    );
    git(&a, &["remote", "set-url", "origin", &url]);
    assert!(!world.remote_has_log());

    // `b` reads an empty remote, then, inside its own push, `a` publishes: `b` loses the race.
    let hook = b.join(".git/hooks/pre-push");
    let marker = world.root.join("raced");
    let script = format!(
        "#!/bin/sh\nunset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE\nif [ ! -f '{marker}' ]; then\n  touch '{marker}'\n  git -C '{a}' push -q origin refs/heads/navori/acceptance:refs/heads/navori/acceptance || exit 1\nfi\n",
        marker = marker.display(),
        a = a.display(),
    );
    support::install_executable(&hook, &script, 0o755).expect("hook");
    let raced = run(&b, &["master", "accept", "S2", "--approved-by", "user"]);
    ok(&raced);
    assert!(marker.exists(), "the race did not happen");
    assert!(raced.stdout.starts_with("S2 aceptado"), "{}", raced.stdout);
    assert!(
        raced
            .stdout
            .ends_with("publicado en origin/navori/acceptance\n"),
        "{}",
        raced.stdout
    );
    let log = world.remote_log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(
        log[0].contains(r#""id":"S1""#) && log[1].contains(r#""id":"S2""#),
        "{log:?}"
    );
    // The branch keeps its history: S1's commit is the parent of S2's.
    let parents = git(
        &world.origin,
        &["rev-list", "--count", "refs/heads/navori/acceptance"],
    );
    assert_eq!(parents, "2");
}

#[test]
fn an_unpublished_verdict_is_read_by_status_and_published_with_the_next_one() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    integrate(&a, "S2");
    git(
        &a,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    ok(&run(
        &a,
        &[
            "master",
            "accept",
            "S1",
            "--approved-by",
            "user",
            "--no-fetch",
        ],
    ));
    let status = run(&a, &["master", "status", "--no-fetch"]);
    ok(&status);
    assert!(status.stdout.contains("S1   aceptado"), "{}", status.stdout);
    git(
        &a,
        &[
            "remote",
            "set-url",
            "origin",
            world.origin.to_str().expect("utf-8"),
        ],
    );
    let next = run(&a, &["master", "accept", "S2", "--approved-by", "user"]);
    ok(&next);
    assert_eq!(world.remote_log().len(), 2);
}

// Divergence: master-state-reads
#[test]
fn a_branch_that_is_a_refspec_is_refused_before_git_touches_a_ref() {
    let plan = PLAN.replace(
        "Rama de aceptación: qa",
        "Rama de aceptación: +refs/heads/main:refs/heads/work",
    );
    let world = World::new(&plan, CONFIG);
    let a = world.root.join("a");
    git(&a, &["branch", "work"]);
    let before = git(&a, &["rev-parse", "work"]);
    git(&a, &["commit", "-q", "--allow-empty", "-m", "ahead"]);
    for argv in [
        &["master", "status"][..],
        &["master", "check"],
        &["master", "accept", "S1", "--approved-by", "user"],
    ] {
        refused(&run(&a, argv), "nombre de rama inválido");
    }
    assert_eq!(git(&a, &["rev-parse", "work"]), before);
}

// Divergence: master-verdicts-fail-closed
#[test]
fn an_unreadable_log_stops_the_verdict_instead_of_hiding_the_earlier_ones() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    ok(&run(
        &a,
        &["master", "accept", "S1", "--approved-by", "user"],
    ));
    // Someone force-pushed a log that is not one.
    let blob = git(&a, &["hash-object", "-w", "specs/_plan/PLAN.md"]);
    let tree = {
        use std::io::Write as _;
        let mut child = Command::new("git")
            .arg("mktree")
            .current_dir(&a)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("mktree");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(format!("100644 blob {blob}\tacceptance.jsonl\n").as_bytes())
            .expect("write");
        String::from_utf8_lossy(&child.wait_with_output().expect("wait").stdout)
            .trim()
            .to_owned()
    };
    let bad = git(&a, &["commit-tree", &tree, "-m", "junk"]);
    git(&a, &["update-ref", "refs/heads/navori/acceptance", &bad]);
    git(
        &a,
        &["update-ref", "refs/remotes/origin/navori/acceptance", &bad],
    );
    let before = git(
        &world.origin,
        &["rev-parse", "refs/heads/navori/acceptance"],
    );
    integrate(&a, "S2");
    let ran = run(
        &a,
        &[
            "master",
            "accept",
            "S2",
            "--approved-by",
            "user",
            "--no-fetch",
        ],
    );
    refused(&ran, "acceptance.jsonl ilegible");
    assert_eq!(
        git(
            &world.origin,
            &["rev-parse", "refs/heads/navori/acceptance"]
        ),
        before
    );
}

#[test]
fn the_wip_gate_reads_the_base_and_counts_the_marks_of_the_pr() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    integrate(&a, "S1");
    integrate(&a, "S2");
    git(&a, &["checkout", "-q", "-b", "slice/s03-extra"]);
    git(
        &a,
        &["commit", "-q", "--allow-empty", "-m", "feat: extra [S3]"],
    );
    let over = run(
        &a,
        &["master", "check", "--incoming", "HEAD", "--base", "main"],
    );
    refused(&over, "S3 no se integra: S1, S2 sin aceptar (WIP 2)");
    let fits = run(
        &a,
        &["master", "check", "--incoming", "main", "--base", "main"],
    );
    ok(&fits);
    assert_eq!(fits.stdout, "WIP ok · trae: ningún slice\n");
    refused(
        &run(&a, &["master", "check", "--incoming", "HEAD"]),
        "--incoming exige --base",
    );
    refused(
        &run(
            &a,
            &[
                "master",
                "check",
                "--incoming",
                "HEAD",
                "--base",
                "main",
                "--branch",
                "slice/S3-extra",
                "--title",
                "feat: extra",
            ],
        ),
        "la rama slice/S3-… exige [S3] en el título del PR",
    );
    // `--no-fetch` says so on a passing gate too.
    let local = run(
        &a,
        &[
            "master",
            "check",
            "--incoming",
            "main",
            "--base",
            "main",
            "--no-fetch",
        ],
    );
    ok(&local);
    assert!(
        local.stderr.contains("sin fetch: refs locales"),
        "{}",
        local.stderr
    );
}

// Divergence: master-errors-one-line
#[test]
fn without_a_plan_status_and_check_say_how_to_create_one() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    fs::remove_file(a.join("specs/_plan/PLAN.md")).expect("rm");
    refused(&run(&a, &["master", "status"]), "navori master init <slug>");
    refused(&run(&a, &["master", "check"]), "navori master init <slug>");
    let line = run(&a, &["master", "status", "--line"]);
    assert_eq!(
        (line.code, line.stdout.as_str(), line.stderr.as_str()),
        (1, "", "")
    );
}

// Divergence: master-help-surface
#[test]
fn the_group_answers_help_and_unknown_commands_itself() {
    let world = World::new(PLAN, CONFIG);
    let a = world.root.join("a");
    let help = run(&a, &["master", "--help"]);
    ok(&help);
    for leaf in ["check", "accept", "reject", "status"] {
        assert!(help.stdout.contains(leaf), "{}", help.stdout);
    }
    let accept = run(&a, &["master", "accept", "--help"]);
    ok(&accept);
    assert!(accept.stdout.contains("--no-fetch"), "{}", accept.stdout);
    assert!(
        accept.stdout.contains("(Default: true)"),
        "{}",
        accept.stdout
    );
    let unknown = run(&a, &["master", "close"]);
    assert_eq!(unknown.code, 1);
    assert!(
        unknown.stderr.contains("Unknown command close"),
        "{}",
        unknown.stderr
    );
    let bare = run(&a, &["master"]);
    assert_eq!(bare.code, 1);
    assert!(
        bare.stderr.contains("No command specified."),
        "{}",
        bare.stderr
    );
}

// ---------------------------------------------------------------------------------------------
// `migrate` and `init`.

const CANONICAL: &str = "{\n  \"name\": \"demo\",\n  \"preset\": \"custom\",\n  \"engines\": [\n    \"claude\"\n  ],\n  \"language\": \"es\"\n}\n";
const CANONICAL_CODEX: &str = "{\n  \"name\": \"demo\",\n  \"preset\": \"custom\",\n  \"engines\": [\n    \"claude\",\n    \"codex\"\n  ],\n  \"language\": \"es\"\n}\n";
const INDEX_V1: &str = r#"{"version":1,"stages":[{"number":1,"slug":"demo","dir":"01-demo","state":"activa","openedAt":"2026-01-01","closedAt":null,"spec":null}]}"#;

/// A clone with no plan, a `config` and a legacy v1 stage whose first part names a marked commit.
fn v1_repo(config: &str) -> (World, PathBuf, String) {
    let world = World::new(PLAN, config);
    let a = world.root.join("a");
    fs::remove_dir_all(a.join("specs/_plan")).expect("rm plan");
    fs::write(a.join("navori.config.json"), config).expect("config");
    git(
        &a,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "feat: pay\n\nSlice: S3",
        ],
    );
    let sha = git(&a, &["rev-parse", "HEAD"]);
    let stage = a.join("specs/_master/01-demo");
    fs::create_dir_all(&stage).expect("stage");
    fs::write(a.join("specs/_master/index.json"), INDEX_V1).expect("index");
    let parts = format!(
        r#"{{"version":1,"parts":[
        {{"id":"P1","objective":"Cliente → paga","spec":"specs/pay/spec.md","state":"hecho","acceptance":[{{"id":"A1","evidence":{{"kind":"run","commit":"{sha}"}}}}]}},
        {{"id":"P2","objective":"ve pedidos | todos","state":"pendiente","acceptance":[]}},
        {{"id":"P3","objective":"x","state":"descartada","acceptance":[]}}]}}"#
    );
    fs::write(stage.join("parts.json"), parts).expect("parts");
    (world, a, sha)
}

fn plan_file(dir: &Path) -> PathBuf {
    dir.join("specs/_plan/PLAN.md")
}

#[test]
fn migrate_previews_a_legacy_stage_and_writes_nothing() {
    let (_world, a, sha) = v1_repo(CANONICAL);
    let ran = run(&a, &["master", "migrate"]);
    ok(&ran);
    assert!(ran.stdout.starts_with("# Plan: demo\n"), "{}", ran.stdout);
    assert!(
        ran.stdout
            .contains("|---|---|---|---|\n| S3 | Cliente → paga | specs/pay/spec.md | |\n| S4 | ve pedidos / todos |  | |\n"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.ends_with(&format!(
            "\nMapeo:\nP1 → S3 (marca del commit {})\nP2 → S4 (siguiente libre)\n",
            &sha[..7]
        )),
        "{}",
        ran.stdout
    );
    for warning in [
        "aviso: P3: descartada, no se migra\n",
        "aviso: S4: sin \"actor → resultado\"; edítalo en PLAN.md\n",
        "aviso: revisa Entorno y Rama de aceptación de PLAN.md (valores de la plantilla)\n",
    ] {
        assert!(ran.stderr.contains(warning), "{}", ran.stderr);
    }
    assert!(!plan_file(&a).exists());
    assert_eq!(
        fs::read_to_string(a.join("navori.config.json")).expect("config"),
        CANONICAL
    );
    // The stage is left exactly as it was.
    assert!(a.join("specs/_master/01-demo/parts.json").exists());
}

#[test]
fn migrate_write_creates_the_plan_turns_the_flag_on_and_renders() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    let preview = run(&a, &["master", "migrate"]);
    let ran = run(&a, &["master", "migrate", "--write"]);
    ok(&ran);
    assert!(
        ran.stdout
            .starts_with("Creado specs/_plan/PLAN.md. Siguiente:"),
        "{}",
        ran.stdout
    );
    assert!(ran.stdout.contains("\nMapeo:\nP1 → S3"), "{}", ran.stdout);
    let plan = fs::read_to_string(plan_file(&a)).expect("plan");
    assert!(preview.stdout.starts_with(&plan), "the preview is the plan");
    let config = fs::read_to_string(a.join("navori.config.json")).expect("config");
    assert!(
        config.contains("\"harness\": {\n    \"masterPlan\": true\n  }"),
        "{config}"
    );
    assert!(config.ends_with("}\n"));
    // The render ran: the harness of the flag is on disk.
    assert!(a.join("CLAUDE.md").exists(), "no render");
    // The new plan reads like any other.
    let status = run(&a, &["master", "status", "--no-fetch"]);
    ok(&status);
    assert!(
        status.stdout.contains("S4   pendiente"),
        "{}",
        status.stdout
    );
    // The v1 stage stays.
    assert!(a.join("specs/_master/01-demo/parts.json").exists());
}

// Divergence: master-migrate-tolerant
#[test]
fn migrate_write_again_finishes_a_pending_step_and_never_overwrites() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    ok(&run(&a, &["master", "migrate", "--write"]));
    // The step that was cut: the flag is off again, the plan is the one migrate would write.
    fs::write(a.join("navori.config.json"), CANONICAL).expect("config");
    let again = run(&a, &["master", "migrate", "--write"]);
    ok(&again);
    assert!(
        fs::read_to_string(a.join("navori.config.json"))
            .expect("config")
            .contains("\"masterPlan\": true")
    );
    // An edited plan is never replaced.
    let plan = plan_file(&a);
    fs::write(&plan, "# Plan: mine\n").expect("edit");
    let refused = run(&a, &["master", "migrate", "--write"]);
    refused_with(
        &refused,
        "specs/_plan/PLAN.md ya existe: no se sobreescribe",
    );
    assert_eq!(fs::read_to_string(&plan).expect("plan"), "# Plan: mine\n");
}

fn refused_with(ran: &Ran, needle: &str) {
    assert_eq!(
        ran.code, 1,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(
        ran.stderr.contains(needle),
        "{:?} lacks {needle:?}",
        ran.stderr
    );
}

#[test]
fn migrate_write_leaves_a_hand_formatted_config_alone_and_says_how_to_finish() {
    let (_world, a, _sha) = v1_repo(CONFIG_OFF);
    let ran = run(&a, &["master", "migrate", "--write"]);
    refused_with(&ran, "no reformateo");
    assert!(
        ran.stderr.contains(r#""harness": { "masterPlan": true }"#),
        "{}",
        ran.stderr
    );
    assert_eq!(
        fs::read_to_string(a.join("navori.config.json")).expect("config"),
        CONFIG_OFF
    );
    // The plan is in place, as the message says.
    assert!(plan_file(&a).exists());
}

#[test]
fn migrate_write_stops_before_the_plan_when_the_flag_cannot_be_written() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    let broken = CANONICAL.replace("\"language\"", "\"harness\": 5,\n  \"language\"");
    fs::write(a.join("navori.config.json"), &broken).expect("config");
    let ran = run(&a, &["master", "migrate", "--write"]);
    assert_eq!(
        ran.code, 1,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(!plan_file(&a).exists(), "PLAN.md written before the flag");
    // Once the config is fixed the same command finishes.
    fs::write(a.join("navori.config.json"), CANONICAL).expect("config");
    ok(&run(&a, &["master", "migrate", "--write"]));
    assert!(plan_file(&a).exists());
}

// Divergence: master-migrate-tolerant
#[test]
fn migrate_refuses_to_write_through_a_symlink() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    let elsewhere = a.join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("dir");
    std::os::unix::fs::symlink(&elsewhere, a.join("specs/_plan")).expect("link");
    let ran = run(&a, &["master", "migrate", "--write"]);
    refused_with(&ran, "es un enlace simbólico");
    assert!(!elsewhere.join("PLAN.md").exists());
    assert_eq!(
        fs::read_to_string(a.join("navori.config.json")).expect("config"),
        CANONICAL
    );
    fs::remove_file(a.join("specs/_plan")).expect("unlink");
    fs::create_dir_all(a.join("specs/_plan")).expect("dir");
    std::os::unix::fs::symlink(a.join("navori.config.json"), plan_file(&a)).expect("link");
    refused_with(
        &run(&a, &["master", "migrate", "--write"]),
        "es un enlace simbólico",
    );
}

// Divergence: master-migrate-tolerant
#[test]
fn migrate_warns_about_codex_only_when_the_flag_turns_on() {
    let (_world, a, _sha) = v1_repo(CANONICAL_CODEX);
    let first = run(&a, &["master", "migrate", "--write"]);
    ok(&first);
    assert!(
        first
            .stderr
            .contains("aviso: Codex: corre `navori codex trust`\n"),
        "{}",
        first.stderr
    );
    let second = run(&a, &["master", "migrate", "--write"]);
    ok(&second);
    assert!(
        !second.stderr.contains("navori codex trust"),
        "{}",
        second.stderr
    );
}

#[test]
fn migrate_reads_a_deliveries_stage_and_suggests_its_acceptances() {
    let world = World::new(PLAN, CANONICAL);
    let a = world.root.join("a");
    fs::remove_dir_all(a.join("specs/_plan")).expect("rm plan");
    let stage = a.join("specs/_master/02-jey");
    fs::create_dir_all(&stage).expect("stage");
    fs::write(
        a.join("specs/_master/index.json"),
        r#"{"version":2,"stages":[{"number":2,"slug":"jey","dir":"02-jey","state":"activa","openedAt":"2026-01-01","closedAt":null,"spec":null,"workflow":"deliveries"}]}"#,
    )
    .expect("index");
    fs::write(
        stage.join("parts.json"),
        r#"{"deliveries":[
        {"id":"E1","outcome":"Cliente → paga","git":{"branch":"slice/s05-pay","integrationTarget":"main"}},
        {"id":"E2","outcome":"Cliente → ve","git":{"branch":"feature/see","integrationTarget":"main"}}],
        "parts":[{"deliveryId":"E1","spec":"specs/a/spec.md"},{"deliveryId":"E1","spec":"specs/b/spec.md"}]}"#,
    )
    .expect("parts");
    fs::write(
        stage.join("state.json"),
        r#"{"decisions":[{"deliveryId":"E1","decision":"accepted"},{"deliveryId":"E2","decision":"declined"}]}"#,
    )
    .expect("state");
    let ran = run(&a, &["master", "migrate"]);
    ok(&ran);
    assert!(
        ran.stdout
            .contains("| S5 | Cliente → paga | specs/a/spec.md | |\n| S6 | Cliente → ve |  | |\n"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout
            .contains("E1 → S5 (rama slice/s05-pay)\nE2 → S6 (siguiente libre)\n"),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stdout.ends_with(
            "\nAceptaciones de la v1 (hazlas tú):\nnavori master accept S5 --approved-by user   # aceptada en la v1 (E1)\n"
        ),
        "{}",
        ran.stdout
    );
    assert!(
        ran.stderr.contains("aviso: E1: 2 specs; uso la primera\n"),
        "{}",
        ran.stderr
    );
}

// Divergence: master-migrate-tolerant
#[test]
fn migrate_rescues_a_registry_with_an_orphan_folder_and_names_what_it_cannot_do() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    fs::create_dir_all(a.join("specs/_master/07-ghost")).expect("orphan");
    let ran = run(&a, &["master", "migrate"]);
    ok(&ran);
    assert!(
        ran.stderr
            .contains("aviso: 07-ghost/ no tiene entrada en index.json\n"),
        "{}",
        ran.stderr
    );

    refused_with(
        &run(&a, &["master", "migrate", "--stage", "9"]),
        "no hay etapa v1 activa que migrar",
    );
    for bad in ["x", "0", "-1", "1.5", ""] {
        let ran = run(&a, &["master", "migrate", "--stage", bad]);
        assert_eq!(ran.code, 1, "{bad:?}");
        assert_eq!(
            ran.stderr,
            format!("--stage debe ser un número de etapa (recibí \"{bad}\")\n")
        );
    }
    fs::write(
        a.join("specs/_master/index.json"),
        INDEX_V1
            .replace("\"activa\"", "\"cerrada\"")
            .replace("null,\"spec\"", "\"2026-02-01\",\"spec\""),
    )
    .expect("index");
    refused_with(
        &run(&a, &["master", "migrate", "--stage", "1"]),
        "01-demo está cerrada: no se migra",
    );
    fs::write(a.join("specs/_master/index.json"), "{").expect("index");
    refused_with(&run(&a, &["master", "migrate"]), "no pude leer la etapa v1");
}

#[test]
fn migrate_without_a_v1_stage_says_so() {
    let world = World::new(PLAN, CANONICAL);
    let a = world.root.join("a");
    refused_with(
        &run(&a, &["master", "migrate"]),
        "no hay etapa v1 activa que migrar (usa --stage <n>)",
    );
}

#[test]
fn status_and_check_without_a_plan_point_to_migrate_when_a_v1_stage_is_active() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    refused_with(
        &run(&a, &["master", "status"]),
        "corre 'navori master migrate'",
    );
    refused_with(
        &run(&a, &["master", "check"]),
        "corre 'navori master migrate'",
    );
}

#[test]
fn init_creates_the_plan_and_the_flag_then_keeps_it() {
    let world = World::new(PLAN, CANONICAL);
    let a = world.root.join("a");
    fs::remove_dir_all(a.join("specs/_plan")).expect("rm plan");
    refused_with(&run(&a, &["master", "init"]), "requiere un slug");
    refused_with(
        &run(&a, &["master", "init", "Bad Slug"]),
        "slug inválido \"Bad Slug\"",
    );
    assert!(!plan_file(&a).exists());
    let ran = run(&a, &["master", "init", "pagos"]);
    ok(&ran);
    assert!(
        ran.stdout.starts_with("Creado specs/_plan/PLAN.md."),
        "{}",
        ran.stdout
    );
    assert!(
        fs::read_to_string(plan_file(&a))
            .expect("plan")
            .starts_with("# Plan: pagos\n")
    );
    assert!(
        fs::read_to_string(a.join("navori.config.json"))
            .expect("config")
            .contains("\"masterPlan\": true")
    );
    let again = run(&a, &["master", "init", "otro"]);
    ok(&again);
    assert!(
        again
            .stdout
            .starts_with("specs/_plan/PLAN.md ya existe: no se sobreescribe. Estado actual:\n"),
        "{}",
        again.stdout
    );
    assert!(
        again.stdout.contains("aceptación en qa"),
        "{}",
        again.stdout
    );
    assert!(
        fs::read_to_string(plan_file(&a))
            .expect("plan")
            .starts_with("# Plan: pagos\n")
    );
}

// Divergence: master-errors-one-line
#[test]
fn init_refuses_a_v1_stage_a_workflow_and_an_unreadable_registry() {
    let (_world, a, _sha) = v1_repo(CANONICAL);
    refused_with(
        &run(&a, &["master", "init", "x"]),
        "ya no escribe: la v1 del plan maestro es de solo lectura",
    );
    refused_with(
        &run(&a, &["master", "init", "x", "--workflow", "deliveries"]),
        "ya no escribe",
    );
    fs::write(a.join("specs/_master/index.json"), "not json").expect("index");
    refused_with(&run(&a, &["master", "init", "x"]), "index.json");
    assert!(!plan_file(&a).exists());
    assert_eq!(
        fs::read_to_string(a.join("navori.config.json")).expect("config"),
        CANONICAL
    );
}

// ---------------------------------------------------------------------------------------------
// The binary: every `master` argv is answered natively, never by the TS CLI.

/// A scratch repo with a plan, a `HOME`, and a TS CLI stub that records any call and exits 42.
struct Bin {
    root: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Bin {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("navori-master-bin-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).expect("home");
        fs::create_dir_all(root.join("repo")).expect("repo");
        let called = root.join("ts-called");
        let ts = root.join("ts.sh");
        support::install_executable(
            &ts,
            &format!("#!/bin/sh\n: > '{}'\nexit 42\n", called.display()),
            0o755,
        )
        .expect("stub");
        Self { root }
    }

    fn run(&self, argv: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(argv)
            .current_dir(self.root.join("repo"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("binary runs")
    }
}

#[test]
fn no_argv_of_the_master_group_reaches_the_ts() {
    let bin = Bin::new();
    let argvs: &[&[&str]] = &[
        &["master"],
        &["master", "--help"],
        &["master", "foo"],
        &["master", "status"],
        &["master", "status", "--line"],
        &["master", "check", "--no-fetch"],
        &["master", "accept", "S1", "--approved-by", "user"],
        &[
            "master",
            "reject",
            "S1",
            "--approved-by",
            "user",
            "--notes",
            "x",
        ],
        &["master", "-x", "accept", "S1", "--approved-by", "user"],
        &["master", "--cwd=.", "reject", "S1", "--approved-by", "user"],
        &["master", "init", "--workflow", "legacy"],
        &["master", "migrate"],
        &["--yes", "master", "status"],
        &["--yes", "master", "close"],
        &["master", "close", "--help"],
        &["master", "--x", "close"],
        &["master", "template"],
        &["master", "mode", "legacy"],
        &["master", "delivery-check"],
        &["master", "delivery-slice", "x"],
        &["master", "advance"],
        &["master", "ux"],
        &["master", "part"],
    ];
    for argv in argvs {
        let output = bin.run(argv);
        assert_ne!(output.status.code(), Some(42), "{argv:?}");
    }
    assert!(!bin.root.join("repo/navori.config.json").exists());
    assert_eq!(
        fs::read_dir(bin.root.join("repo")).expect("repo").count(),
        0
    );
}

// Divergence: master-help-surface
#[test]
fn the_v1_subcommands_exit_1_naming_the_replacement_and_touch_nothing() {
    let bin = Bin::new();
    for (argv, replacement) in [
        (&["master", "close"][..], "navori master migrate"),
        (
            &["--yes", "master", "close", "--help"],
            "navori master migrate",
        ),
        (
            &["master", "--x", "delivery-queue"],
            "navori master migrate",
        ),
        (&["master", "template"], "navori master init <slug>"),
    ] {
        let output = bin.run(argv);
        assert_eq!(output.status.code(), Some(1), "{argv:?}");
        assert!(output.stdout.is_empty(), "{argv:?}");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(stderr.lines().count(), 1, "{argv:?}: {stderr}");
        assert!(stderr.contains(replacement), "{argv:?}: {stderr}");
    }
    assert_eq!(
        fs::read_dir(bin.root.join("repo")).expect("repo").count(),
        0
    );
}

/// The plan folder's ancestor linked outside the repo: `init` writes nothing through it.
#[test]
fn master_containment_init_never_writes_through_a_linked_ancestor() {
    let world = World::new(PLAN, CANONICAL);
    let a = world.root.join("a");
    let outside = world.root.join("outside");
    fs::create_dir_all(&outside).expect("outside");
    fs::remove_dir_all(a.join("specs")).expect("rm specs");
    std::os::unix::fs::symlink(&outside, a.join("specs")).expect("link");
    let ran = run(&a, &["master", "init", "pagos"]);
    assert_eq!(
        ran.code, 1,
        "stdout {:?} stderr {:?}",
        ran.stdout, ran.stderr
    );
    assert!(
        fs::read_dir(&outside).expect("outside").next().is_none(),
        "nothing landed outside"
    );
}
