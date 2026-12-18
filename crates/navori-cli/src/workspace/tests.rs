//! Outputs, exit codes and files of the group and its four commands, against a temporary `HOME`.
//! Nothing here reads the process environment or the machine's `~/.navori`.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use navori_core::fs::RealFs;
use navori_core::lockfile::LockOptions;
use navori_core::manifest::{Command as ManifestCommand, Manifest};

use super::{Ctx, run_argv};
use crate::native_io::Output;
use crate::prompt::{Answer, Scripted};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A temporary directory holding a `HOME` and some repos; removed on drop.
struct World {
    base: PathBuf,
    home: PathBuf,
    render: ManifestCommand,
}

impl World {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("navori-ws-{label}-{}-{n}", std::process::id()));
        fs::create_dir_all(base.join("home")).expect("create world");
        let base = navori_core::platform::paths::canonical_path(&base).expect("canonical base");
        let shipped = Manifest::embedded().expect("embedded manifest");
        let render = shipped
            .select(&["render".to_owned()], &BTreeSet::new())
            .expect("render entry")
            .clone();
        Self {
            home: base.join("home"),
            base,
            render,
        }
    }

    fn root(&self) -> PathBuf {
        self.home.join(".navori/workspaces")
    }

    fn manifest_path(&self, name: &str) -> PathBuf {
        self.root().join(name).join("workspace.json")
    }

    fn manifest(&self, name: &str) -> String {
        fs::read_to_string(self.manifest_path(name)).expect("manifest")
    }

    /// A repo directory with a `navori.config.json`.
    fn repo(&self, dir: &str, config: &str) -> PathBuf {
        let path = self.base.join("repos").join(dir);
        fs::create_dir_all(&path).expect("repo dir");
        fs::write(path.join("navori.config.json"), config).expect("config");
        path
    }

    fn ctx<'a>(&'a self, cwd: &Path, ask: &'a mut Scripted, fs: &'a mut RealFs) -> Ctx<'a> {
        Ctx {
            home: Some(OsString::from(&self.home)),
            cwd: cwd.to_string_lossy().into_owned(),
            color: false,
            usage_color: false,
            lock: LockOptions::default(),
            flush: |_| {},
            ask,
            fs,
            env: vec![(OsString::from("HOME"), OsString::from(&self.home))],
            backups: Ok(self.base.join("backups")),
            render: &self.render,
        }
    }

    fn run(&self, cwd: &Path, argv: &[&str]) -> Output {
        self.run_asking(cwd, Scripted::default(), argv).0
    }

    fn run_asking(&self, cwd: &Path, mut ask: Scripted, argv: &[&str]) -> (Output, Scripted) {
        let mut fs = RealFs::unscoped("test");
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
        let out = run_argv(&mut self.ctx(cwd, &mut ask, &mut fs), &argv);
        (out, ask)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

const API: &str = r#"{"name":"api","preset":"custom","engines":["claude"],"language":"en"}"#;
const WEB_ES: &str = r#"{"name":"web","preset":"custom","engines":["claude"]}"#;

fn ok(out: &Output) {
    assert_eq!(
        (out.code, out.stderr.as_str()),
        (0, ""),
        "stdout:\n{}",
        out.stdout
    );
}

fn failed(out: &Output, needle: &str) {
    assert_eq!(
        out.code, 1,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    // Messages print paths in their `/` form.
    let needle = navori_core::platform::paths::to_key(std::path::Path::new(needle));
    assert!(out.stderr.contains(&needle), "stderr: {}", out.stderr);
}

// ---------------------------------------------------------------------------------------------
// the group

#[test]
fn the_group_answers_help_unknown_and_bare_natively() {
    let w = World::new("group");
    let help = w.run(&w.base, &["workspace", "--help"]);
    ok(&help);
    assert!(
        help.stdout
            .starts_with("Manage navori workspaces (cross-repo config) (navori workspace v")
    );
    for leaf in ["init", "ls", "link", "add-repo", "render"] {
        assert!(
            help.stdout.contains(&format!("  {leaf}")),
            "{leaf} in\n{}",
            help.stdout
        );
    }
    assert!(
        help.stdout
            .ends_with("more information about a command.\n\n")
    );
    for retired in ["show", "rename", "delete", "set-default"] {
        assert!(
            !help.stdout.contains(&format!("\n  {retired}")),
            "{retired}"
        );
    }

    let unknown = w.run(&w.base, &["workspace", "show"]);
    assert_eq!(unknown.code, 1);
    assert_eq!(unknown.stderr, "Unknown command show\n");
    assert!(
        unknown
            .stdout
            .contains("USAGE navori workspace init|ls|link|add-repo|render")
    );

    let bare = w.run(&w.base, &["workspace"]);
    assert_eq!(
        (bare.code, bare.stderr.as_str()),
        (1, "No command specified.\n")
    );

    // `-h` is honoured anywhere, even as the value of a flag or after `--`.
    for argv in [
        ["workspace", "link", "--cwd", "-h"],
        ["workspace", "link", "--", "-h"],
        ["workspace", "-h", "link", "x"],
    ] {
        let out = w.run(&w.base, &argv);
        ok(&out);
        assert!(
            out.stdout.contains("USAGE") && !out.stdout.contains("navori workspace init"),
            "{argv:?}"
        );
    }
    assert!(!w.home.join(".navori").exists(), "usage writes nothing");
}

#[test]
fn a_missing_required_argument_prints_the_leaf_usage_and_exits_1() {
    let w = World::new("usage");
    let out = w.run(&w.base, &["workspace", "init"]);
    assert_eq!(out.code, 1);
    assert_eq!(out.stderr, "Missing required positional argument: NAME\n");
    assert!(
        out.stdout.contains("USAGE workspace init [OPTIONS] <NAME>"),
        "{}",
        out.stdout
    );
    let out = w.run(&w.base, &["workspace", "add-repo", "w", "--name", "a"]);
    assert_eq!(out.stderr, "Missing required argument: --path\n");
    assert!(
        out.stdout
            .contains("--name=<name>    Repo name (kebab-case) (Required)")
    );
    assert!(!w.home.join(".navori").exists());
}

// ---------------------------------------------------------------------------------------------
// init

// Divergence: workspace-init-no-tickets-line
#[test]
fn init_yes_writes_the_manifest_and_the_tickets_directory() {
    let w = World::new("init-yes");
    let out = w.run(&w.base, &["workspace", "init", "bonum", "--yes"]);
    ok(&out);
    let path = w.manifest_path("bonum");
    assert_eq!(
        out.stdout,
        format!(
            "┌  navori workspace init bonum\n│\n◆  Escribí {}\n│\n└  Agrégalo a un repo con 'navori init --workspace bonum'.\n\n",
            navori_core::platform::paths::to_key(&path)
        )
    );
    assert_eq!(
        w.manifest("bonum"),
        "{\n  \"$schema\": \"https://ulisescm.github.io/navori-harness/schema/navori.workspace.v1.json\",\n  \"name\": \"bonum\",\n  \"ticketsDir\": \"tickets\",\n  \"defaults\": {},\n  \"repos\": []\n}\n"
    );
    assert!(w.root().join("bonum/tickets").is_dir());
    let entries: Vec<_> = fs::read_dir(w.root()).expect("root").collect();
    assert_eq!(entries.len(), 1, "no lock left behind");
}

#[test]
fn init_takes_the_description_from_the_flag_or_the_question() {
    let w = World::new("init-desc");
    ok(&w.run(
        &w.base,
        &["workspace", "init", "a", "--description", "  Plain  "],
    ));
    assert!(w.manifest("a").contains("\"description\": \"  Plain  \""));

    let ask = Scripted::default().with_texts(vec![Ok(Answer::Picked("  Typed  ".to_owned()))]);
    let (out, ask) = w.run_asking(&w.base, ask, &["workspace", "init", "b"]);
    ok(&out);
    assert!(w.manifest("b").contains("\"description\": \"Typed\""));
    assert_eq!(ask.asked, ["Descripción del workspace (opcional)"]);
    assert!(out.stdout.starts_with("┌  navori workspace init b\n"));

    // Typing nothing leaves the description out.
    let ask = Scripted::default().with_texts(vec![Ok(Answer::Picked(String::new()))]);
    let (out, _) = w.run_asking(&w.base, ask, &["workspace", "init", "c"]);
    ok(&out);
    assert!(!w.manifest("c").contains("description"));
}

#[test]
fn init_asks_again_for_yes_false_and_no_yes() {
    let w = World::new("init-yes-false");
    for (i, flag) in ["--yes=false", "--no-yes"].into_iter().enumerate() {
        let name = format!("w{i}");
        let ask = Scripted::default().with_texts(vec![Ok(Answer::Picked("d".to_owned()))]);
        let (out, ask) = w.run_asking(&w.base, ask, &["workspace", "init", &name, flag]);
        ok(&out);
        assert_eq!(ask.asked.len(), 1, "{flag} must ask");
    }
}

#[test]
fn init_cancelled_exits_0_and_writes_nothing() {
    let w = World::new("init-cancel");
    let ask = Scripted::default().with_texts(vec![Ok(Answer::Cancelled)]);
    let (out, _) = w.run_asking(&w.base, ask, &["workspace", "init", "bonum"]);
    ok(&out);
    assert!(out.stdout.ends_with("└  Cancelado\n\n"), "{}", out.stdout);
    assert!(!w.root().exists(), "nothing was created");
}

#[test]
fn init_without_a_terminal_and_without_yes_exits_1_naming_yes() {
    let w = World::new("init-notty");
    let (out, ask) = w.run_asking(
        &w.base,
        Scripted::default(),
        &["workspace", "init", "bonum"],
    );
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("--yes"), "{}", out.stdout);
    assert_eq!(ask.asked.len(), 1, "asked once, got NotInteractive");
    assert!(!w.root().exists());
}

#[test]
fn init_refuses_bad_names_existing_and_old_format_workspaces() {
    let w = World::new("init-refuse");
    failed(
        &w.run(&w.base, &["workspace", "init", "Bad_Name", "--yes"]),
        "kebab-case: Bad_Name",
    );
    ok(&w.run(&w.base, &["workspace", "init", "bonum", "--yes"]));
    let before = w.manifest("bonum");
    let out = w.run(&w.base, &["workspace", "init", "bonum", "--yes"]);
    failed(&out, "El workspace 'bonum' ya existe en ");
    assert_eq!(out.stdout, "");
    assert_eq!(w.manifest("bonum"), before);

    fs::write(w.root().join("old.json"), r#"{"name":"old","repos":[]}"#).expect("legacy");
    let out = w.run(&w.base, &["workspace", "init", "old", "--yes"]);
    failed(&out, "formato anterior");
    assert!(
        !w.root().join("old").exists(),
        "the old file is not hidden behind a new manifest"
    );
}

#[test]
fn without_home_every_command_ends_with_a_native_error() {
    let w = World::new("nohome");
    for argv in [
        vec!["workspace", "init", "a", "--yes"],
        vec!["workspace", "ls"],
        vec!["workspace", "add-repo", "a", "--name", "r", "--path", "."],
    ] {
        let mut ask = Scripted::default();
        let mut fs = RealFs::unscoped("test");
        let mut ctx = w.ctx(&w.base, &mut ask, &mut fs);
        ctx.home = None;
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
        let out = run_argv(&mut ctx, &argv);
        failed(&out, "No puedo leer los workspaces de esta máquina");
    }
}

// ---------------------------------------------------------------------------------------------
// ls

#[test]
fn ls_empty_text_and_json() {
    let w = World::new("ls-empty");
    let out = w.run(&w.base, &["workspace", "ls"]);
    ok(&out);
    assert_eq!(
        out.stdout,
        "┌  navori workspace ls\n│\n●  No encontré workspaces. Crea uno con 'navori workspace init <name>'.\n│\n└  Listo\n\n"
    );
    let json = w.run(&w.base, &["workspace", "ls", "--json"]);
    ok(&json);
    assert_eq!(json.stdout, "[]\n");
    assert!(
        !w.home.join(".navori").exists(),
        "listing nothing creates nothing"
    );
}

#[test]
fn ls_lists_sorted_with_counts_descriptions_and_broken_rows() {
    let w = World::new("ls-list");
    ok(&w.run(&w.base, &["workspace", "init", "zeta", "--yes"]));
    ok(&w.run(
        &w.base,
        &["workspace", "init", "alpha", "--description", "First one"],
    ));
    let api = w.repo("api", API);
    ok(&w.run(&api, &["workspace", "link", "alpha"]));
    fs::create_dir_all(w.root().join("broken")).expect("dir");
    fs::write(w.root().join("broken/workspace.json"), "{ nope").expect("corrupt");
    fs::create_dir_all(w.root().join("binary")).expect("dir");
    fs::write(w.root().join("binary/workspace.json"), [0xff, 0xfe, 0x00]).expect("non-UTF-8");
    fs::create_dir_all(w.root().join("empty-dir")).expect("dir without a manifest is skipped");

    let out = w.run(&w.base, &["workspace", "ls"]);
    ok(&out);
    assert_eq!(
        out.stdout,
        "┌  navori workspace ls\n│\n\
         │    · alpha — First one  (1 repo)\n\
         │    ✗ binary  (manifest inválido)\n\
         │    ✗ broken  (manifest inválido)\n\
         │    · zeta  (0 repos)\n│\n└  4 workspaces\n\n"
    );
    let json = w.run(&w.base, &["workspace", "ls", "--json"]);
    assert_eq!(
        json.stdout,
        "[\n  \"alpha\",\n  \"binary\",\n  \"broken\",\n  \"zeta\"\n]\n"
    );
}

#[test]
fn ls_migrates_the_old_layout_before_listing() {
    let w = World::new("ls-legacy");
    fs::create_dir_all(w.root()).expect("root");
    let legacy = r#"{"name":"old","repos":[{"name":"r","path":"/somewhere"}],"owner":"me"}"#;
    fs::write(w.root().join("old.json"), legacy).expect("legacy");
    fs::write(w.root().join("Not_Kebab.json"), "x").expect("stray file is skipped");
    let out = w.run(&w.base, &["workspace", "ls", "--json"]);
    ok(&out);
    assert_eq!(out.stdout, "[\n  \"old\"\n]\n");
    assert!(!w.root().join("old.json").exists());
    assert_eq!(
        fs::read_to_string(w.manifest_path("old")).expect("moved"),
        legacy
    );
    assert!(w.root().join("Not_Kebab.json").exists());
}

#[cfg(unix)]
#[test]
fn ls_follows_a_symlinked_workspace_directory() {
    let w = World::new("ls-symlink");
    ok(&w.run(&w.base, &["workspace", "init", "real", "--yes"]));
    symlink(w.root().join("real"), w.root().join("linked")).expect("symlink");
    let out = w.run(&w.base, &["workspace", "ls", "--json"]);
    assert_eq!(out.stdout, "[\n  \"linked\",\n  \"real\"\n]\n");
}

// ---------------------------------------------------------------------------------------------
// add-repo

#[cfg(unix)]
#[test]
fn add_repo_registers_the_canonical_path_in_the_pins_key_order() {
    let w = World::new("add-repo");
    ok(&w.run(&w.base, &["workspace", "init", "bonum", "--yes"]));
    let target = w.base.join("repos/real-api");
    fs::create_dir_all(&target).expect("target");
    symlink(&target, w.base.join("repos/api-link")).expect("symlink");
    let out = w.run(
        &w.base.join("repos"),
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "api",
            "--path",
            "./api-link",
            "--stack",
            "node",
            "--description",
            "The API",
        ],
    );
    ok(&out);
    assert_eq!(
        out.stdout,
        format!(
            "┌  navori workspace add-repo bonum\n│\n◆  Registré 'api' ({})\n│\n└  Listo\n\n",
            w.manifest_path("bonum").display()
        )
    );
    let manifest = w.manifest("bonum");
    assert!(
        manifest.contains(&format!(
            "{{\n      \"name\": \"api\",\n      \"path\": \"{}\",\n      \"stack\": \"node\",\n      \"description\": \"The API\"\n    }}",
            target.display()
        )),
        "{manifest}"
    );
}

#[test]
fn add_repo_refuses_unknown_workspace_duplicate_and_missing_path() {
    let w = World::new("add-repo-refuse");
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "nope",
            "--name",
            "a",
            "--path",
            ".",
        ],
    );
    failed(&out, "Workspace 'nope' no encontrado");
    assert!(
        !w.home.join(".navori").exists(),
        "no root, no lock, nothing created"
    );

    ok(&w.run(&w.base, &["workspace", "init", "bonum", "--yes"]));
    ok(&w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "a",
            "--path",
            ".",
        ],
    ));
    let before = w.manifest("bonum");
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "a",
            "--path",
            ".",
        ],
    );
    failed(
        &out,
        "El repo 'a' ya está registrado en el workspace 'bonum'",
    );
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "b",
            "--path",
            "./gone",
        ],
    );
    failed(&out, "Repo path does not exist: ");
    assert!(out.stderr.contains("Pasa un directorio existente"));
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "Bad Name",
            "--path",
            ".",
        ],
    );
    failed(&out, "kebab-case: Bad Name");
    let out = w.run(
        &w.base,
        &["workspace", "add-repo", "bonum", "--name", "--path", "."],
    );
    // `--name --path` takes `--path` as the name, as citty does; the path flag is then missing.
    assert_eq!(out.stderr, "Missing required argument: --path\n");
    assert_eq!(w.manifest("bonum"), before);
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "Bad_WS",
            "--name",
            "a",
            "--path",
            ".",
        ],
    );
    failed(&out, "kebab-case: Bad_WS");
}

// Divergence: workspace-keeps-unknown-keys
#[test]
fn add_repo_keeps_unknown_keys_and_the_own_schema() {
    let w = World::new("add-repo-keep");
    fs::create_dir_all(w.root().join("bonum")).expect("dir");
    let original = "{\n  \"$schema\": \"https://example.test/mine.json\",\n  \"name\": \"bonum\",\n  \"ticketsDir\": \"tickets\",\n  \"defaults\": {\n    \"branchBase\": \"dev\",\n    \"future\": 1\n  },\n  \"repos\": [\n    {\n      \"name\": \"old\",\n      \"path\": \"/gone\",\n      \"branchBase\": \"develop\",\n      \"owner\": \"x\"\n    }\n  ],\n  \"extra\": [\n    true\n  ]\n}\n";
    fs::write(w.manifest_path("bonum"), original).expect("manifest");
    ok(&w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "new",
            "--path",
            ".",
        ],
    ));
    let now = w.manifest("bonum");
    for kept in [
        "\"$schema\": \"https://example.test/mine.json\"",
        "\"future\": 1",
        "\"branchBase\": \"develop\"",
        "\"owner\": \"x\"",
        "\"extra\": [\n    true\n  ]",
    ] {
        assert!(now.contains(kept), "lost {kept}:\n{now}");
    }
}

#[test]
fn a_corrupt_manifest_is_one_line_that_names_its_file() {
    let w = World::new("corrupt");
    fs::create_dir_all(w.root().join("bonum")).expect("dir");
    fs::write(
        w.manifest_path("bonum"),
        r#"{"name":"bonum","repos":[{"name":"A","path":"/p"}]}"#,
    )
    .expect("manifest");
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "a",
            "--path",
            ".",
        ],
    );
    failed(&out, &w.manifest_path("bonum").to_string_lossy());
    assert!(
        out.stderr.contains("repos.0.name"),
        "first issue: {}",
        out.stderr
    );
    assert_eq!(out.stderr.lines().count(), 1);
    fs::write(w.manifest_path("bonum"), [0xff, 0xfe]).expect("non-UTF-8");
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "add-repo",
            "bonum",
            "--name",
            "a",
            "--path",
            ".",
        ],
    );
    failed(&out, "UTF-8");
    let api = w.repo("api", API);
    let out = w.run(&api, &["workspace", "link", "bonum"]);
    failed(&out, &w.manifest_path("bonum").to_string_lossy());
}

#[test]
fn old_format_manifests_are_migrated_by_add_repo_and_link() {
    let w = World::new("migrate");
    fs::create_dir_all(w.root()).expect("root");
    fs::write(w.root().join("old.json"), r#"{"name":"old","repos":[]}"#).expect("legacy");
    ok(&w.run(
        &w.base,
        &["workspace", "add-repo", "old", "--name", "a", "--path", "."],
    ));
    assert!(!w.root().join("old.json").exists());
    assert!(w.manifest("old").contains("\"name\": \"a\""));

    fs::write(
        w.root().join("older.json"),
        r#"{"name":"older","repos":[]}"#,
    )
    .expect("legacy");
    let api = w.repo("api", API);
    ok(&w.run(&api, &["workspace", "link", "older"]));
    assert!(!w.root().join("older.json").exists());
    assert!(w.manifest("older").contains("\"name\": \"api\""));
}

// ---------------------------------------------------------------------------------------------
// link

#[test]
fn link_creates_the_workspace_and_registers_the_repo_then_is_idempotent() {
    let w = World::new("link");
    let api = w.repo("api", API);
    let out = w.run(&api, &["workspace", "link", "bonum"]);
    ok(&out);
    assert_eq!(
        out.stdout,
        "┌  navori workspace link bonum\n│\n●  Workspace 'bonum' did not exist on this machine — created it at ~/.navori/workspaces/bonum/.\n│\n◆  Registered 'api' in workspace 'bonum'.\n│\n◆  workspace → 'bonum' saved to navori.config.json\n│\n└  Done\n\n"
    );
    let first = w.manifest("bonum");
    assert!(
        first.contains(&format!("\"path\": \"{}\"", api.display())),
        "{first}"
    );
    assert!(w.root().join("bonum/tickets").is_dir());

    let stamp = fs::metadata(w.manifest_path("bonum"))
        .expect("stat")
        .modified()
        .expect("mtime");
    std::thread::sleep(Duration::from_millis(20));
    let again = w.run(&api, &["workspace", "link", "bonum"]);
    ok(&again);
    assert!(
        again
            .stdout
            .contains("●  'api' was already registered in 'bonum' with this path — nothing to do.")
    );
    assert_eq!(w.manifest("bonum"), first);
    assert_eq!(
        fs::metadata(w.manifest_path("bonum"))
            .expect("stat")
            .modified()
            .expect("mtime"),
        stamp,
        "unchanged is not rewritten"
    );
    let entries: Vec<_> = fs::read_dir(w.root()).expect("root").collect();
    assert_eq!(entries.len(), 1, "the lock is released");
}

#[cfg(unix)]
#[test]
fn link_updates_a_stale_path_and_follows_symlinks() {
    let w = World::new("link-path");
    let api = w.repo("api", API);
    ok(&w.run(&api, &["workspace", "link", "bonum"]));
    let moved = w.repo("moved/api", API);
    let out = w.run(&moved, &["workspace", "link", "bonum"]);
    ok(&out);
    assert!(
        out.stdout.contains(&format!(
            "◆  Updated path for 'api': {} → {} (the previous one belonged to another machine or went stale).",
            api.display(),
            moved.display()
        )),
        "{}",
        out.stdout
    );
    // Through a symlink the same directory is "unchanged".
    let alias = w.base.join("alias");
    symlink(&moved, &alias).expect("symlink");
    let out = w.run(
        &w.base,
        &[
            "workspace",
            "link",
            "bonum",
            "--cwd",
            &alias.to_string_lossy(),
        ],
    );
    ok(&out);
    assert!(out.stdout.contains("nothing to do"), "{}", out.stdout);
    assert!(
        w.manifest("bonum")
            .contains(&format!("\"path\": \"{}\"", moved.display()))
    );
}

#[test]
fn link_uses_the_workspace_of_the_config_and_the_language_of_the_repo() {
    let w = World::new("link-config");
    let web = w.repo(
        "web",
        r#"{"name":"web","preset":"custom","engines":["claude"],"workspace":"bonum"}"#,
    );
    let out = w.run(&web, &["workspace", "link"]);
    ok(&out);
    assert!(
        out.stdout
            .contains("◆  Registré 'web' en el workspace 'bonum'."),
        "{}",
        out.stdout
    );
    assert!(out.stdout.ends_with("└  Listo\n\n"));
    let out = w.run(&web, &["workspace", "link", "  "]);
    ok(&out);
    assert!(
        out.stdout.contains("ya estaba registrado"),
        "blank explicit name falls back: {}",
        out.stdout
    );
}

#[test]
fn link_with_an_explicit_name_saves_it_in_a_config_that_has_none() {
    let w = World::new("link-save");
    let api = w.repo("api", r#"{"$schema":"https://x.test/s.json","name":"api","preset":"custom","engines":["claude"],"language":"en"}"#);
    let out = w.run(&api, &["workspace", "link", "bonum"]);
    ok(&out);
    assert!(
        out.stdout
            .contains("◆  workspace → 'bonum' saved to navori.config.json"),
        "{}",
        out.stdout
    );
    let config = fs::read_to_string(api.join("navori.config.json")).expect("config");
    assert!(config.contains("\"workspace\": \"bonum\""), "{config}");
    assert!(
        config.contains("navori-harness/schema/navori.config.v1.json"),
        "writeConfig stamps its own $schema: {config}"
    );
    // Linked once more with the saved name: nothing to save.
    let out = w.run(&api, &["workspace", "link"]);
    ok(&out);
    assert!(!out.stdout.contains("saved to"));
}

#[test]
fn link_warns_and_keeps_a_config_that_names_another_workspace() {
    let w = World::new("link-mismatch");
    let api = w.repo("api", r#"{"name":"api","preset":"custom","engines":["claude"],"language":"en","workspace":"one"}"#);
    let before = fs::read_to_string(api.join("navori.config.json")).expect("config");
    let out = w.run(&api, &["workspace", "link", "two"]);
    ok(&out);
    assert!(
        out.stdout.contains("▲  The config points at workspace 'one' but you linked 'two'. If the change is permanent, run 'navori configure workspace two'."),
        "{}",
        out.stdout
    );
    assert_eq!(
        fs::read_to_string(api.join("navori.config.json")).expect("config"),
        before
    );
    assert!(w.manifest_path("two").exists());
}

#[test]
fn link_name_flag_forms_follow_citty() {
    let w = World::new("link-name");
    let api = w.repo("api", API);
    // `--name X` works: citty leaves X as the positional.
    let out = w.run(&api, &["workspace", "link", "--name", "bonum"]);
    ok(&out);
    assert!(w.manifest_path("bonum").exists());
    // `--name=X` is ignored: no name at all.
    let web = w.repo("web", WEB_ES);
    let out = w.run(&web, &["workspace", "link", "--name=other"]);
    failed(&out, "Este repo no tiene 'workspace' en navori.config.json");
    assert!(!w.manifest_path("other").exists());
}

#[test]
fn link_refuses_without_config_name_or_valid_names() {
    let w = World::new("link-refuse");
    let bare = w.base.join("bare");
    fs::create_dir_all(&bare).expect("dir");
    failed(
        &w.run(&bare, &["workspace", "link", "bonum"]),
        &format!(
            "No hay navori.config.json en {}",
            bare.join("navori.config.json").display()
        ),
    );
    let web = w.repo("web", WEB_ES);
    failed(
        &w.run(&web, &["workspace", "link"]),
        "Este repo no tiene 'workspace' en navori.config.json",
    );
    failed(
        &w.run(&web, &["workspace", "link", "Bad Name"]),
        "kebab-case: Bad Name",
    );
    let api = w.repo("api", API);
    failed(
        &w.run(&api, &["workspace", "link", "Bad Name"]),
        "Workspace name must be kebab-case: Bad Name",
    );
    // The config schema itself requires a kebab-case `name`, so such a repo is a broken config.
    let weird = w.repo(
        "weird",
        r#"{"name":"@scope/Pkg","preset":"custom","engines":["claude"],"language":"en"}"#,
    );
    failed(
        &w.run(&weird, &["workspace", "link", "bonum"]),
        "navori doctor",
    );
    let broken = w.repo("broken", "{ nope");
    failed(
        &w.run(&broken, &["workspace", "link", "bonum"]),
        "navori doctor",
    );
    assert!(
        !w.home.join(".navori").exists(),
        "every refusal happens before anything is created"
    );
    let no_flag = w.run(&api, &["workspace", "link", "--cwd"]);
    // `--cwd` without a value is "" which resolves to the process cwd.
    assert_eq!(no_flag.code, 1, "{}", no_flag.stderr);
}

#[test]
fn link_with_a_bom_config_that_must_be_rewritten_fails_before_registering() {
    let w = World::new("link-bom");
    let repo = w.base.join("repos/bom");
    fs::create_dir_all(&repo).expect("dir");
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend_from_slice(API.as_bytes());
    fs::write(repo.join("navori.config.json"), &bytes).expect("config");
    let out = w.run(&repo, &["workspace", "link", "bonum"]);
    failed(&out, "Nothing was registered");
    assert!(!w.home.join(".navori").exists());
    assert_eq!(
        fs::read(repo.join("navori.config.json")).expect("config"),
        bytes
    );
    // Without an explicit name nothing is rewritten, so a BOM config links fine.
    let with_ws = w.base.join("repos/bom-ws");
    fs::create_dir_all(&with_ws).expect("dir");
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend_from_slice(br#"{"name":"bomws","preset":"custom","engines":["claude"],"language":"en","workspace":"bonum"}"#);
    fs::write(with_ws.join("navori.config.json"), &bytes).expect("config");
    ok(&w.run(&with_ws, &["workspace", "link"]));
    assert!(w.manifest("bonum").contains("\"name\": \"bomws\""));
}

// ---------------------------------------------------------------------------------------------
// concurrency and locks

#[test]
fn concurrent_links_to_one_workspace_lose_no_registration() {
    let w = World::new("race-link");
    let repos: Vec<PathBuf> = (0..6)
        .map(|i| {
            w.repo(
                &format!("r{i}"),
                &format!(
                    r#"{{"name":"r{i}","preset":"custom","engines":["claude"],"language":"en"}}"#
                ),
            )
        })
        .collect();
    std::thread::scope(|scope| {
        for repo in &repos {
            let w = &w;
            scope.spawn(move || {
                let out = w.run(repo, &["workspace", "link", "bonum"]);
                ok(&out);
            });
        }
    });
    let manifest = w.manifest("bonum");
    for i in 0..6 {
        assert!(
            manifest.contains(&format!("\"name\": \"r{i}\"")),
            "lost r{i}:\n{manifest}"
        );
    }
}

#[test]
fn link_and_add_repo_race_without_losing_either() {
    let w = World::new("race-mixed");
    ok(&w.run(&w.base, &["workspace", "init", "bonum", "--yes"]));
    let repos: Vec<PathBuf> = (0..4)
        .map(|i| {
            w.repo(
                &format!("r{i}"),
                &format!(
                    r#"{{"name":"r{i}","preset":"custom","engines":["claude"],"language":"en"}}"#
                ),
            )
        })
        .collect();
    std::thread::scope(|scope| {
        for (i, repo) in repos.iter().enumerate() {
            let w = &w;
            scope.spawn(move || {
                let out = if i % 2 == 0 {
                    w.run(repo, &["workspace", "link", "bonum"])
                } else {
                    let name = format!("r{i}");
                    w.run(
                        repo,
                        &[
                            "workspace",
                            "add-repo",
                            "bonum",
                            "--name",
                            &name,
                            "--path",
                            ".",
                        ],
                    )
                };
                ok(&out);
            });
        }
    });
    let manifest = w.manifest("bonum");
    for i in 0..4 {
        assert!(
            manifest.contains(&format!("\"name\": \"r{i}\"")),
            "lost r{i}:\n{manifest}"
        );
    }
}

#[test]
fn an_expired_lock_is_taken_over_and_a_held_one_names_its_file() {
    let w = World::new("lock");
    let api = w.repo("api", API);
    ok(&w.run(&api, &["workspace", "init", "bonum", "--yes"]));
    let lock = w.root().join(".bonum.lock");

    fs::write(&lock, "1\n").expect("lock");
    fs::File::options()
        .write(true)
        .open(&lock)
        .expect("open")
        .set_modified(SystemTime::now() - Duration::from_secs(120))
        .expect("age");
    ok(&w.run(&api, &["workspace", "link", "bonum"]));
    assert!(!lock.exists(), "stolen and released");

    fs::write(&lock, "1\n").expect("fresh lock");
    let mut ask = Scripted::default();
    let mut fs_ = RealFs::unscoped("test");
    let mut ctx = w.ctx(&api, &mut ask, &mut fs_);
    ctx.lock = LockOptions {
        timeout: Duration::from_millis(150),
        stale: Duration::from_secs(30),
    };
    let argv: Vec<String> = [
        "workspace",
        "add-repo",
        "bonum",
        "--name",
        "z",
        "--path",
        ".",
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    let out = run_argv(&mut ctx, &argv);
    failed(&out, &lock.to_string_lossy());
    assert!(
        !w.manifest("bonum").contains("\"z\""),
        "nothing was written"
    );
    assert!(lock.exists(), "someone else's lock is left alone");
}

// ---------------------------------------------------------------------------------------------
// render

/// Every file under `root` (relative path to bytes); empty when `root` does not exist.
fn files(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = fs::read(&path) {
                out.insert(
                    path.strip_prefix(root).expect("under root").to_owned(),
                    bytes,
                );
            }
        }
    }
    out
}

/// `init <name> --yes` and one `add-repo` per `(name, path)`.
fn workspace(w: &World, name: &str, repos: &[(&str, &Path)]) {
    ok(&w.run(&w.base, &["workspace", "init", name, "--yes"]));
    for (repo, path) in repos {
        let path = path.to_string_lossy();
        ok(&w.run(
            &w.base,
            &[
                "workspace",
                "add-repo",
                name,
                "--name",
                repo,
                "--path",
                &path,
            ],
        ));
    }
}

#[test]
fn render_previews_without_apply_and_writes_nothing() {
    let w = World::new("render-preview");
    let api = w.repo("api", API);
    let web = w.repo("web", WEB_ES);
    workspace(&w, "bonum", &[("api", &api), ("web", &web)]);
    let before = files(&w.base);
    let out = w.run(&w.base, &["workspace", "render", "bonum"]);
    ok(&out);
    assert!(
        out.stdout.starts_with("┌  navori workspace render bonum\n"),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("· api  would-write  "),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("· web  would-write  "),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("Preview 2/2 ok · 2 would change"),
        "{}",
        out.stdout
    );
    assert_eq!(before, files(&w.base), "a preview wrote something");
    assert!(!w.base.join("backups").exists());
}

#[test]
fn render_apply_writes_and_the_second_run_changes_nothing() {
    let w = World::new("render-apply");
    let api = w.repo("api", API);
    let web = w.repo("web", WEB_ES);
    workspace(&w, "bonum", &[("api", &api), ("web", &web)]);
    let out = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    ok(&out);
    assert!(
        out.stdout.contains("Listo 2/2 ok · 2 changed"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("✓ api  written  "), "{}", out.stdout);
    for repo in [&api, &web] {
        assert!(repo.join(".claude/settings.json").exists());
    }
    let again = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    ok(&again);
    assert!(
        again.stdout.contains("Listo 2/2 ok · 0 changed"),
        "{}",
        again.stdout
    );
    assert!(
        again.stdout.contains("· api  up-to-date"),
        "{}",
        again.stdout
    );
    let preview = w.run(&w.base, &["workspace", "render", "bonum"]);
    ok(&preview);
    assert!(
        preview.stdout.contains("Preview 2/2 ok · 0 would change"),
        "{}",
        preview.stdout
    );
}

#[test]
fn render_reads_only_apply_force_and_verbose() {
    let w = World::new("render-flags");
    let api = w.repo("api", API);
    workspace(&w, "bonum", &[("api", &api)]);
    let before = files(&w.base);
    for argv in [
        &["workspace", "render", "bonum", "--apply=false"][..],
        &["workspace", "render", "bonum", "--no-apply"],
        &["workspace", "render", "bonum", "--json", "--all", "--prune"],
        &[
            "workspace",
            "render",
            "bonum",
            "--workspace",
            "x",
            "--cwd",
            "/",
        ],
    ] {
        let out = w.run(&w.base, argv);
        ok(&out);
        assert!(out.stdout.contains("Preview "), "{argv:?}\n{}", out.stdout);
        assert!(!out.stdout.starts_with('{'), "{argv:?} is not JSON");
        assert_eq!(before, files(&w.base), "{argv:?} wrote something");
    }
    // As in the pin, `--dry-run` does not stop `--apply`.
    let out = w.run(
        &w.base,
        &["workspace", "render", "bonum", "--apply", "--dry-run"],
    );
    ok(&out);
    assert!(out.stdout.contains("Listo 1/1 ok"), "{}", out.stdout);
    assert!(api.join(".claude/settings.json").exists());
    // `--verbose` names each changed block under its repo.
    fs::write(api.join(".claude/settings.json"), "{}\n").expect("tamper");
    let quiet = w.run(&w.base, &["workspace", "render", "bonum"]);
    let loud = w.run(&w.base, &["workspace", "render", "bonum", "--verbose"]);
    assert!(!quiet.stdout.contains("      "), "{}", quiet.stdout);
    assert!(loud.stdout.contains("      "), "{}", loud.stdout);
}

// Divergence: workspace-render-missing-names-link
#[test]
fn render_reports_a_missing_path_as_a_row_and_keeps_going() {
    let w = World::new("render-missing");
    let api = w.repo("api", API);
    let gone = w.repo("gone", API);
    workspace(&w, "bonum", &[("gone", &gone), ("api", &api)]);
    fs::remove_dir_all(&gone).expect("remove");
    let out = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert_eq!(out.stderr, "");
    let line = format!(
        "✗ gone  missing  {}; relink it with 'navori workspace link' in that repo, or remove it from workspace.json",
        gone.display()
    );
    assert!(out.stdout.contains(&line), "{}", out.stdout);
    assert!(out.stdout.contains("✓ api  written"), "{}", out.stdout);
    assert!(
        out.stdout.contains("Listo con errores 1/2 ok"),
        "{}",
        out.stdout
    );
    assert!(api.join(".claude/settings.json").exists());
}

#[test]
fn render_turns_every_unplannable_repo_into_an_error_row_and_renders_the_rest() {
    let w = World::new("render-mixed");
    let bare = w.base.join("repos/bare");
    fs::create_dir_all(&bare).expect("bare");
    let corrupt = w.repo("corrupt", "{not json");
    let invalid = w.repo("invalid", r#"{"name":"invalid"}"#);
    let retired = w.repo(
        "retired",
        r#"{"name":"r","preset":"custom","engines":["claude"],"models":{"leader":"opus"}}"#,
    );
    let api = w.repo("api", API);
    // The unplannable repos come first: nothing may be written before every repo is planned.
    workspace(
        &w,
        "bonum",
        &[
            ("bare", &bare),
            ("corrupt", &corrupt),
            ("invalid", &invalid),
            ("retired", &retired),
            ("api", &api),
        ],
    );
    let bad_before: Vec<_> = [&bare, &corrupt, &invalid, &retired]
        .iter()
        .map(|p| files(p))
        .collect();
    for argv in [
        &["workspace", "render", "bonum"][..],
        &["workspace", "render", "bonum", "--apply"],
    ] {
        let out = w.run(&w.base, argv);
        assert_eq!(out.code, 1, "{argv:?}\n{}", out.stdout);
        assert_eq!(out.stderr, "", "{argv:?}");
        let s = &out.stdout;
        assert!(
            s.contains(&format!(
                "✗ bare  error  No navori.config.json at {}/navori.config.json",
                bare.display()
            )),
            "{s}"
        );
        for (name, cause) in [
            ("corrupt", "navori.config.json is not valid JSON"),
            (
                "invalid",
                "navori.config.json does not match the config schema",
            ),
            ("retired", "navori.config.json uses retired keys"),
        ] {
            assert!(
                s.contains(&format!("✗ {name}  error  The native render cannot plan")),
                "{s}"
            );
            assert!(
                s.contains(&format!("{cause}. Run 'navori render' in that repo.")),
                "{s}"
            );
        }
        assert!(
            s.contains("✗ retired  error  The native render cannot plan"),
            "{s}"
        );
        assert!(s.contains("1/5 ok"), "{s}");
        assert!(s.contains("4 failed"), "{s}");
    }
    assert!(
        api.join(".claude/settings.json").exists(),
        "the good repo was applied"
    );
    let bad_after: Vec<_> = [&bare, &corrupt, &invalid, &retired]
        .iter()
        .map(|p| files(p))
        .collect();
    assert_eq!(bad_before, bad_after, "an unplannable repo was written");
}

#[cfg(unix)]
#[test]
fn render_a_failed_write_is_that_repos_error_row_and_the_batch_continues() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("render-partial");
    let locked = w.repo("locked", API);
    let api = w.repo("api", WEB_ES);
    workspace(&w, "bonum", &[("locked", &locked), ("api", &api)]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("chmod");
    // A superuser writes through the mode: nothing to observe then.
    let probe = locked.join(".probe");
    if fs::write(&probe, "x").is_ok() {
        let _ = fs::remove_file(&probe);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("chmod back");
        return;
    }
    let out = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("chmod back");
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stdout.contains("✗ locked  error  "), "{}", out.stdout);
    assert!(out.stdout.contains("✓ api  written"), "{}", out.stdout);
    assert!(
        out.stdout.contains("Listo con errores 1/2 ok"),
        "{}",
        out.stdout
    );
    assert!(api.join(".claude/settings.json").exists());
    assert!(!locked.join(".claude").exists());
}

#[test]
fn render_a_monorepo_repo_renders_its_root_and_workspaces() {
    let w = World::new("render-mono");
    let mono = w.repo(
        "mono",
        r#"{"name":"mono","preset":"custom","engines":["claude"],"language":"en","monorepo":{"enabled":true,"tool":"npm","workspaces":[{"name":"api","path":"apps/api"}],"workspaceHarness":"root"}}"#,
    );
    fs::create_dir_all(mono.join("apps/api")).expect("workspace dir");
    workspace(&w, "bonum", &[("mono", &mono)]);
    let preview = w.run(&w.base, &["workspace", "render", "bonum"]);
    ok(&preview);
    assert!(
        preview.stdout.contains("· mono  would-write"),
        "{}",
        preview.stdout
    );
    let out = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    ok(&out);
    assert!(out.stdout.contains("✓ mono  written"), "{}", out.stdout);
    assert!(mono.join(".claude/settings.json").exists());
    let again = w.run(&w.base, &["workspace", "render", "bonum", "--apply"]);
    ok(&again);
    assert!(again.stdout.contains("0 changed"), "{}", again.stdout);
}

#[test]
fn render_two_repos_with_the_same_directory_name_share_one_backup_store() {
    let w = World::new("render-backup");
    let config = r#"{"name":"app","preset":"custom","engines":["claude"],"language":"en"}"#;
    let first = w.repo("x/app", config);
    let second = w.repo("y/app", config);
    workspace(&w, "bonum", &[("first", &first), ("second", &second)]);
    ok(&w.run(&w.base, &["workspace", "render", "bonum", "--apply"]));
    for repo in [&first, &second] {
        fs::write(repo.join(".claude/settings.json"), "{}\n").expect("tamper");
    }
    ok(&w.run(
        &w.base,
        &["workspace", "render", "bonum", "--apply", "--force"],
    ));
    let mut folders: Vec<String> = fs::read_dir(w.base.join("backups"))
        .expect("backups")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("app-"))
        .collect();
    folders.sort();
    assert_eq!(folders.len(), 2, "{folders:?}");
    assert!(
        folders[0].ends_with("-0") && folders[1].ends_with("-1"),
        "{folders:?}"
    );
}

#[test]
fn render_apply_refreshes_the_cached_name_in_the_machine_registry() {
    let w = World::new("render-registry");
    let api = w.repo("api", API);
    workspace(&w, "bonum", &[("api", &api)]);
    let registry = w.home.join(".navori/registry.json");
    fs::write(
        &registry,
        format!(
            r#"{{"repos":[{{"path":{:?},"name":"old"}}]}}"#,
            api.to_string_lossy()
        ),
    )
    .expect("registry");
    ok(&w.run(&w.base, &["workspace", "render", "bonum"]));
    assert!(
        fs::read_to_string(&registry)
            .expect("read")
            .contains("\"old\"")
    );
    ok(&w.run(&w.base, &["workspace", "render", "bonum", "--apply"]));
    let after = fs::read_to_string(&registry).expect("read");
    assert!(
        after.contains("\"api\"") && !after.contains("\"old\""),
        "{after}"
    );
}

#[test]
fn render_answers_an_empty_unknown_or_corrupt_workspace_before_any_work() {
    let w = World::new("render-edges");
    workspace(&w, "empty", &[]);
    let out = w.run(&w.base, &["workspace", "render", "empty", "--apply"]);
    ok(&out);
    assert!(
        out.stdout
            .contains("No hay repos registrados. Agrega uno con 'navori workspace add-repo'."),
        "{}",
        out.stdout
    );
    assert!(out.stdout.ends_with("└  Listo\n\n"), "{}", out.stdout);
    assert!(!w.base.join("backups").exists());

    let out = w.run(&w.base, &["workspace", "render", "nope"]);
    failed(&out, "Workspace 'nope' no encontrado");
    assert_eq!(out.stdout, "");
    let out = w.run(&w.base, &["workspace", "render", "Not Kebab"]);
    failed(&out, "kebab-case");

    fs::write(w.manifest_path("empty"), "{not json").expect("corrupt");
    let out = w.run(&w.base, &["workspace", "render", "empty"]);
    failed(&out, &w.manifest_path("empty").to_string_lossy());
    assert_eq!(out.stdout, "");
}
