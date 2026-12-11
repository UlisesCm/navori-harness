//! Acceptance script of spec 0068 on the built `navori-rust` (tasks 5-8): `init` (wizard, `--yes`,
//! `--recommended`, `--full`) and `refresh` run on four repos with the environment cleared and a
//! `PATH` of the system directories only. Every test first proves `node` is not resolvable on that
//! `PATH`, so a delegation to the TS (which needs `node`) fails the run. Only the Rust side runs
//! here: the TS parity of the same inputs is the oracle (`--only init`, `--only refresh`) and the
//! keys of `prompts_pty.rs`.
//!
//! THE NODE REPO IS A MONOREPO WITHOUT DETECTABLE WORKSPACES, ON PURPOSE. Its `turbo.json` makes
//! detection report a monorepo, but no `package.json` workspace pattern matches anything. `init`
//! and `refresh` hand a monorepo WITH workspaces to the TS until spec 0078 ports the workspace
//! render: that run needs Node, which this script proves absent. Do not "fix" the fixture by
//! giving it workspaces; the day 0078 lifts that delegation, this script can.
//!
//! The four repos: the Node monorepo (a foreign harness of its own, or none), a Python repo
//! without harness, an already initialized repo and a repo whose name cannot be detected.
//!
//! The steps map to tests as: 1 `step_1_*`, 2 `step_2_*`, 3 `step_3_*`, 4 `step_4_*`, 5 `step_5_*`,
//! 6 `step_6_*`, 7 `step_7_*`, 8 `step_8_*`, 9 `step_9_*`, 10 `step_10_*`.
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN` overrides
//! the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use expectrl::session::OsSession;
use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

/// The only `PATH` of the child: enough for `sh`, `stty` and `git`, nothing else.
const CHILD_PATH: &str = "/usr/bin:/bin";

const ENTER: &[u8] = b"\r";
const DOWN_ENTER: &[u8] = b"\x1b[B\r";

const LANG_Q: &str = "¿En qué idioma quieres el wizard?";
const ACCEPT_Q: &str = "¿Usar estos valores?";
const PLUGINS_Q: &str = "Plugins a activar";
const PREVIEW_Q: &str = "¿Está bien?";
const PROJECT_Q: &str = "¿Quieres contestarlas ahora?";
const RENDER_Q: &str = "¿Renderizar CLAUDE.md ahora?";
const ADOPT_Q: &str = "¿Cómo quieres adoptar navori?";
const REPLACE_Q: &str = "¿Continuar?";
const REFRESH_Q: &str = "¿Aplicar cambios de config y volver a renderizar?";

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// Panics when `node` resolves on the child `PATH`: the run would not prove the binary works
/// without Node.
fn assert_no_node() {
    for dir in std::env::split_paths(CHILD_PATH) {
        assert!(
            !dir.join("node").exists(),
            "node resolves on the child PATH at {}",
            dir.display()
        );
    }
}

/// A scratch `HOME`, a backup root and one repo.
struct World {
    root: PathBuf,
}

/// A file layout to put in a repo: `(relative path, text)`.
type Files = &'static [(&'static str, &'static str)];

/// The Node repo: a monorepo (`turbo.json`) with NO detectable workspaces (see the module doc).
const NODE_REPO: Files = &[
    (
        "package.json",
        "{\"name\":\"demo\",\"version\":\"1.0.0\",\"private\":true,\"devDependencies\":{\"prettier\":\"3.0.0\"}}\n",
    ),
    ("turbo.json", "{\"tasks\":{\"build\":{}}}\n"),
];

/// The foreign harness the Node repo may carry: its own agents and notes under `.claude/`.
const FOREIGN: Files = &[
    ("CLAUDE.md", "# mine\n"),
    (".claude/agents/mine.md", "agent\n"),
    ("specs/one/spec.md", "spec\n"),
];

/// The Python repo, without harness.
const PYTHON_REPO: Files = &[(
    "pyproject.toml",
    "[project]\nname = \"pydemo\"\nversion = \"1.0.0\"\ndependencies = [\"fastapi\"]\n",
)];

/// A repo whose project name cannot be detected.
const NAMELESS_REPO: Files = &[("package.json", "{\"name\":\"!!!\"}\n")];

impl World {
    fn new(name: &str, files: &[Files]) -> Self {
        assert_no_node();
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("navori-accept68-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).expect("mkdir home");
        fs::create_dir_all(root.join("repo")).expect("mkdir repo");
        let world = Self { root };
        for group in files {
            world.put(group);
        }
        world
    }

    fn put(&self, files: &[(&str, &str)]) {
        for (rel, text) in files {
            let path = self.repo().join(rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(path, text).expect("write");
        }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// An empty `.git` (the hook of `--full` is written only inside git).
    fn with_git(self) -> Self {
        fs::create_dir_all(self.repo().join(".git")).expect("git");
        self
    }

    /// Every file under `dir`, sorted, as `path=content` lines.
    fn tree_of(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            let Ok(read) = fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = read.filter_map(Result::ok).map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let rel = path.strip_prefix(base).expect("prefix");
                    let bytes = fs::read(&path).unwrap_or_default();
                    out.push(format!(
                        "{}={}",
                        rel.display(),
                        String::from_utf8_lossy(&bytes).trim_end()
                    ));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out
    }

    fn tree(&self) -> Vec<String> {
        Self::tree_of(&self.repo())
    }

    /// The repo and the whole `HOME` (registry, backups): what a refused run must not touch.
    fn everything(&self) -> (Vec<String>, Vec<String>) {
        // The update-notice cache is written by any command on a terminal, not by the command
        // under test.
        let home = Self::tree_of(&self.home())
            .into_iter()
            .filter(|l| !l.starts_with(".navori/update-notice/"))
            .collect();
        (self.tree(), home)
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.repo().join(rel)).unwrap_or_default()
    }

    /// Arguments, working directory and the cleared environment for `command`.
    fn configure(&self, command: &mut Command, args: &[&str]) {
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", CHILD_PATH)
            .env("HOME", self.home())
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "80");
    }

    /// `navori-rust <args>` with stdin closed (never read).
    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.configure(&mut command, args);
        command.stdin(Stdio::null()).output().expect("run")
    }

    /// A session of `navori-rust <args>` under a PTY (80 columns), inside `repo`.
    fn spawn(&self, args: &[&str]) -> Pty {
        // `stty` first: a fresh PTY is 0x0 and the prompts wrap by the terminal's columns.
        let mut command = Command::new("sh");
        command
            .args(["-c", "stty cols 80 rows 24; exec \"$0\" \"$@\""])
            .arg(binary());
        self.configure(&mut command, args);
        let mut session = Session::spawn(command).expect("spawn under a pty");
        session.set_expect_timeout(Some(Duration::from_secs(30)));
        Pty {
            session,
            seen: String::new(),
            label: format!("{args:?}"),
        }
    }

    /// Plays `script` (question, keys) under a PTY and returns the exit code and what it printed.
    fn play(&self, args: &[&str], script: &[(&str, &[u8])]) -> (i32, String) {
        let mut pty = self.spawn(args);
        for (question, keys) in script {
            pty.answer(question, keys);
        }
        let code = pty.finish();
        (code, pty.seen)
    }

    /// The migration backups the "replace" mode left, as the repo's directories inside them.
    fn backups(&self) -> Vec<PathBuf> {
        let Ok(stamps) = fs::read_dir(self.home().join(".navori/migrations")) else {
            return Vec::new();
        };
        stamps
            .filter_map(Result::ok)
            .flat_map(|s| fs::read_dir(s.path()).into_iter().flatten())
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect()
    }

    fn registry(&self) -> String {
        fs::read_to_string(self.home().join(".navori/registry.json")).unwrap_or_default()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A process under a PTY and everything it has printed so far.
struct Pty {
    session: OsSession,
    seen: String,
    /// Arguments and keys sent, named in every failure.
    label: String,
}

impl Pty {
    /// Waits for `needle` (a literal) and keeps what was printed up to it.
    fn expect(&mut self, needle: &str) {
        let found = self
            .session
            .expect(needle)
            .unwrap_or_else(|e| panic!("`{needle}` not printed ({e}); saw:\n{}", self.seen));
        self.seen
            .push_str(&String::from_utf8_lossy(found.as_bytes()));
    }

    /// Waits until the terminal is in raw mode (`-icanon -isig`): the child reads keys one by one,
    /// so a Ctrl-C sent now is a byte and not a SIGINT.
    fn ready(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let master = self
                .session
                .get_stream()
                .as_fd()
                .try_clone_to_owned()
                .expect("dup the master");
            let flags = Command::new("stty")
                .arg("-a")
                .stdin(Stdio::from(master))
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .expect("stty");
            if flags.contains("-icanon") && flags.contains("-isig") {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{} never read keys; saw:\n{}",
                self.label,
                self.seen
            );
            // Keep draining the PTY: the child's `tcsetattr(TCSADRAIN)` waits for its output to be
            // read, so a poll that reads nothing would hold the child out of raw mode itself.
            let mut chunk = [0u8; 4096];
            if let Ok(n) = self.session.try_read(&mut chunk) {
                self.seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
            std::thread::yield_now();
        }
    }

    fn send(&mut self, keys: &[u8]) {
        self.label.push_str(&format!(" keys {keys:?}"));
        self.session.send(keys).expect("send keys");
    }

    /// Waits for `question`, then for raw mode, then sends `keys`.
    fn answer(&mut self, question: &str, keys: &[u8]) {
        self.expect(question);
        self.ready();
        self.send(keys);
    }

    /// Reads to the end and returns the exit code.
    fn finish(&mut self) -> i32 {
        let rest = self
            .session
            .expect(Eof)
            .unwrap_or_else(|e| panic!("did not end ({e}): {}; saw:\n{}", self.label, self.seen));
        self.seen
            .push_str(&String::from_utf8_lossy(rest.as_bytes()));
        let status = self
            .session
            .get_process()
            .wait()
            .expect("wait for the child");
        // `WaitStatus` is nix's; its Debug is `Exited(Pid(n), code)`.
        let shown = format!("{status:?}");
        let exited = Regex::new(r"^Exited\(Pid\(\d+\), (\d+)\)$").expect("regex");
        match exited.captures(&shown) {
            Some(caps) => caps[1].parse().expect("exit code"),
            None => panic!("child did not exit normally: {shown}; saw:\n{}", self.seen),
        }
    }
}

/// Asserts two snapshots are equal, naming the entries that differ instead of dumping both.
fn assert_same(after: &(Vec<String>, Vec<String>), before: &(Vec<String>, Vec<String>)) {
    for (a, b) in [(&after.0, &before.0), (&after.1, &before.1)] {
        let changed: Vec<String> = a
            .iter()
            .filter(|l| !b.contains(l))
            .chain(b.iter().filter(|l| !a.contains(l)))
            .map(|l| l.chars().take(120).collect())
            .collect();
        assert!(changed.is_empty(), "changed entries: {changed:#?}");
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn exited(out: &Output, code: i32) -> String {
    let stdout = text(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(code),
        "{stdout}\n{}",
        text(&out.stderr)
    );
    stdout
}

/// The wizard's answers when it replaces a foreign harness and renders: language, "replace",
/// confirm, accept the detected values, no plugins, save, skip the project questions, render.
fn replace_script(last: &'static [u8]) -> Vec<(&'static str, &'static [u8])> {
    vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, last),
    ]
}

/// An initialized Node repo with no foreign harness, changed afterwards to a TypeScript stack:
/// the repo steps 6-8 refresh.
fn initialized_node_repo(name: &str) -> World {
    let world = World::new(name, &[NODE_REPO]);
    exited(&world.run(&["init", "--yes"]), 0);
    assert!(world.repo().join("navori.config.json").is_file());
    world.put(&[(
        "package.json",
        "{\"name\":\"demo\",\"version\":\"1.0.0\",\"private\":true,\"devDependencies\":{\"prettier\":\"3.0.0\",\"typescript\":\"5.0.0\"}}\n",
    )]);
    world
}

// Covers: R1, R2, R3, R7 (step 1)
#[test]
fn step_1_wizard_replaces_a_foreign_harness_and_renders() {
    let world = World::new("s1", &[NODE_REPO, FOREIGN]);
    let (code, seen) = world.play(&["init"], &replace_script(b"y"));
    assert_eq!(code, 0, "{seen}");
    let repo = world.repo();
    assert!(repo.join("navori.config.json").is_file());
    assert!(
        !repo.join(".claude/agents/mine.md").exists(),
        "original retired"
    );
    assert!(!repo.join("specs").exists(), "original retired");
    // The rendered tree replaces the original `CLAUDE.md`.
    assert!(!world.read("CLAUDE.md").contains("# mine"));
    assert!(world.read("CLAUDE.md").contains("navori"));
    let backups = world.backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(backups[0].join(".claude/agents/mine.md").is_file());
    assert!(world.registry().contains("demo"), "{}", world.registry());
}

// Covers: R3 (step 2)
#[test]
fn step_2_yes_renders_a_new_python_repo_and_coexists_with_a_foreign_node_harness() {
    let python = World::new("s2py", &[PYTHON_REPO]);
    exited(&python.run(&["init", "--yes"]), 0);
    assert!(python.repo().join("navori.config.json").is_file());
    assert!(
        python
            .read("navori.config.json")
            .contains("\"codeLanguage\": \"python\"")
    );
    assert!(
        python.repo().join("CLAUDE.md").is_file(),
        "new mode renders"
    );
    assert!(
        python.registry().contains("pydemo"),
        "{}",
        python.registry()
    );

    let node = World::new("s2node", &[NODE_REPO, FOREIGN]);
    exited(&node.run(&["init", "--yes"]), 0);
    assert!(node.repo().join("navori.config.json").is_file());
    // Coexist: the config, and nothing rendered over the foreign files.
    assert_eq!(node.read("CLAUDE.md"), "# mine\n");
    assert_eq!(node.read(".claude/agents/mine.md"), "agent\n");
    assert!(!node.repo().join(".prettierignore").exists());
    assert!(node.backups().is_empty(), "coexist backs nothing up");
}

// Covers: R1, R3 (step 3)
#[test]
fn step_3_recommended_and_full_render_with_prettier_and_the_hook() {
    let recommended = World::new("s3rec", &[NODE_REPO]).with_git();
    exited(
        &recommended.run(&["init", "--recommended", "--lang", "en"]),
        0,
    );
    assert!(
        recommended
            .read("navori.config.json")
            .contains("\"language\": \"en\"")
    );
    assert!(recommended.repo().join("CLAUDE.md").is_file());
    assert!(recommended.read(".prettierignore").contains("navori"));
    assert!(!recommended.repo().join(".git/hooks/pre-commit").exists());

    let full = World::new("s3full", &[NODE_REPO]).with_git();
    exited(&full.run(&["init", "--full"]), 0);
    assert!(
        full.read("navori.config.json")
            .contains("\"language\": \"es\"")
    );
    assert!(full.repo().join("CLAUDE.md").is_file());
    assert!(full.read(".prettierignore").contains("navori"));
    assert!(
        full.repo().join(".git/hooks/pre-commit").is_file(),
        "--full writes the hook"
    );
}

// Covers: R4 (step 4)
#[test]
fn step_4_init_over_an_initialized_repo_fails_and_changes_nothing() {
    let world = World::new("s4", &[NODE_REPO]);
    exited(&world.run(&["init", "--yes"]), 0);
    let before = world.everything();
    let stdout = exited(&world.run(&["init", "--yes"]), 1);
    assert!(stdout.contains("ya existe"), "{stdout}");
    assert_same(&world.everything(), &before);
}

// Covers: R7 (step 5)
#[test]
fn step_5_a_missing_workspace_and_a_nameless_repo_fail_without_writing() {
    let node = World::new("s5ws", &[NODE_REPO]);
    let before = node.everything();
    exited(&node.run(&["init", "--yes", "--workspace", "demo"]), 1);
    assert_eq!(node.everything(), before);

    let nameless = World::new("s5name", &[NAMELESS_REPO]);
    let before = nameless.everything();
    exited(&nameless.run(&["init", "--yes"]), 1);
    assert_eq!(nameless.everything(), before);
}

// Covers: R1, R5 (step 6)
#[test]
fn step_6_refresh_dry_run_shows_the_drift_and_writes_nothing() {
    let world = initialized_node_repo("s6");
    let before = world.everything();
    let stdout = exited(&world.run(&["refresh", "--dry-run"]), 0);
    assert!(stdout.contains("Drift de config detectado"), "{stdout}");
    assert!(stdout.contains("project.codeLanguage"), "{stdout}");
    assert!(stdout.contains("Dry-run completo"), "{stdout}");
    assert_same(&world.everything(), &before);
}

// Covers: R4 (step 7)
#[test]
fn step_7_refresh_answered_no_writes_neither_config_nor_render() {
    let world = initialized_node_repo("s7");
    let before = world.everything();
    let (code, seen) = world.play(&["refresh"], &[(REFRESH_Q, b"n")]);
    assert_eq!(code, 0, "{seen}");
    assert!(seen.contains("Abortado"), "{seen}");
    assert_same(&world.everything(), &before);
}

// Covers: R1, R4 (step 8)
#[test]
fn step_8_yes_applies_the_config_and_the_render_and_config_only_the_config() {
    let full = initialized_node_repo("s8yes");
    let stdout = exited(&full.run(&["refresh", "--yes"]), 0);
    assert!(
        full.read("navori.config.json")
            .contains("\"codeLanguage\": \"ts\"")
    );
    assert!(stdout.contains("Listo"), "{stdout}");

    let only = initialized_node_repo("s8only");
    let rendered = only.tree();
    let stdout = exited(&only.run(&["refresh", "--yes", "--config-only"]), 0);
    assert!(
        only.read("navori.config.json")
            .contains("\"codeLanguage\": \"ts\"")
    );
    assert!(stdout.contains("Config actualizado"), "{stdout}");
    // Only the config and its `package.json` differ from before the run.
    let after: Vec<String> = only
        .tree()
        .into_iter()
        .filter(|l| !l.starts_with("navori.config.json="))
        .collect();
    let before: Vec<String> = rendered
        .into_iter()
        .filter(|l| !l.starts_with("navori.config.json="))
        .collect();
    assert_eq!(after, before, "--config-only touches only the config");
}

// Covers: R3 (step 9)
#[test]
fn step_9_full_warns_for_each_missing_binary_and_writes_the_config_anyway() {
    // `PATH` has no `tgrep` and no `acli`.
    let world = World::new("s9", &[NODE_REPO]).with_git();
    let stdout = exited(&world.run(&["init", "--full"]), 0);
    assert!(stdout.contains("tgrep"), "{stdout}");
    assert!(stdout.contains("acli"), "{stdout}");
    assert!(world.repo().join("navori.config.json").is_file());
}

// Covers: R3, R7 (step 10)
#[test]
fn step_10_cancelling_after_the_backup_leaves_the_repo_intact() {
    let world = World::new("s10", &[NODE_REPO, FOREIGN]);
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, b"\x03"),
    ];
    let (code, seen) = world.play(&["init"], &script);
    assert_eq!(code, 0, "{seen}");
    let repo = world.repo();
    assert!(!repo.join("navori.config.json").exists());
    assert_eq!(world.read("CLAUDE.md"), "# mine\n");
    assert!(repo.join(".claude/agents/mine.md").is_file());
    assert!(repo.join("specs/one/spec.md").is_file());
    assert_eq!(
        world.backups().len(),
        1,
        "the backup stays in ~/.navori/migrations"
    );
}
