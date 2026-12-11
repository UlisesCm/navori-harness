//! `navori master` against real repositories: a bare `origin` and clones of it, in a temporary
//! directory each. Verdicts are recorded and published with real git, two clones race for the
//! branch, and the refusals (flag off, tokens between `master` and the leaf, no `--approved-by`,
//! a refspec in `PLAN.md`) leave no `navori/acceptance` ref behind.
#![allow(clippy::expect_used, reason = "test assertions")]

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
