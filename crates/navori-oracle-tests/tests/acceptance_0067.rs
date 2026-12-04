//! Acceptance script of spec 0067 on the built `navori-rust` (task 6): the native prompts of
//! `backup restore`, `migrations restore`, `remove` and `sync` run under a pseudo terminal, or
//! with a non-terminal stdin where a step checks the R4 error, with the environment cleared and a
//! `PATH` of the system directories only. Every test first proves `node` is not resolvable on
//! that `PATH`, so a delegation to the TS (which needs `node`) fails the run. Only the Rust side
//! runs here: the TS parity of the same keys is `prompts_pty.rs`.
//!
//! The steps map to tests as: 1-3 `restore_*`, 4 and 9 `remove_*`, 5-7 `sync_*`, 8
//! `*_without_a_terminal_*`, 10 `restore_missing_or_empty_*`. The fixture of `sync` is rendered by
//! `navori-rust render --apply` itself, then edited as in `prompts_pty.rs`.
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN` overrides
//! the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use expectrl::session::OsSession;
use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

/// The only `PATH` of the child: enough for `sh` and `stty` (the PTY wrapper), nothing else.
const CHILD_PATH: &str = "/usr/bin:/bin";

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// Panics when `node` (or the TS CLI's launcher) resolves on the child `PATH`: the run would not
/// prove the binary works without Node.
fn assert_no_node() {
    for dir in std::env::split_paths(CHILD_PATH) {
        assert!(
            !dir.join("node").exists(),
            "node resolves on the child PATH at {}",
            dir.display()
        );
    }
}

/// A fixture: a scratch `HOME`, a backup root with one backup, a migration and a repo.
struct World {
    root: PathBuf,
}

impl World {
    /// The backup id: it encodes the repo label `repo`, as navori names them.
    const BACKUP: &'static str = "repo-2026-01-02T03-04-05-006-p7";
    const MIGRATION: &'static str = "2026-10-01T10-00-00";

    fn new(name: &str) -> Self {
        assert_no_node();
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("navori-accept67-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).expect("mkdir home");
        let backup = root.join("backups").join(Self::BACKUP);
        fs::create_dir_all(backup.join("sub")).expect("mkdir backup");
        fs::write(backup.join("a.txt"), "from-backup-a\n").expect("write");
        fs::write(backup.join("sub/b.txt"), "from-backup-b\n").expect("write");
        let migration = root.join("home/.navori/migrations").join(Self::MIGRATION);
        fs::create_dir_all(migration.join("repo/sub")).expect("mkdir migration");
        fs::write(migration.join("repo/a.txt"), "from-migration-a\n").expect("write");
        fs::write(migration.join("repo/sub/b.txt"), "from-migration-b\n").expect("write");
        fs::create_dir_all(root.join("repo")).expect("mkdir repo");
        fs::write(root.join("repo/a.txt"), "current-a\n").expect("write");
        Self { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// Every file under `repo`, sorted, as `path=content` lines.
    fn tree(&self) -> Vec<String> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            let mut entries: Vec<_> = fs::read_dir(dir)
                .expect("read_dir")
                .map(|e| e.expect("entry").path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let rel = path.strip_prefix(base).expect("prefix");
                    let text = fs::read_to_string(&path).expect("read");
                    out.push(format!("{}={}", rel.display(), text.trim_end()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.repo(), &self.repo(), &mut out);
        out
    }

    /// Arguments, working directory and the cleared environment for `command`.
    fn configure(&self, command: &mut Command, args: &[&str]) {
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", CHILD_PATH)
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "80");
    }

    /// `navori-rust <args>` with stdin closed (`/dev/null`: never read).
    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.configure(&mut command, args);
        command.stdin(Stdio::null()).output().expect("run")
    }

    /// `navori-rust <args>` with `piped` written to a pipe on stdin, which is then closed.
    fn run_piped(&self, args: &[&str], piped: &[u8]) -> Output {
        let mut command = Command::new(binary());
        self.configure(&mut command, args);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn");
        // The child may exit without reading: a broken pipe here is the expected outcome.
        let _ = child.stdin.take().expect("stdin").write_all(piped);
        child.wait_with_output().expect("wait")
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
        session.set_expect_timeout(Some(Duration::from_secs(20)));
        Pty {
            session,
            seen: String::new(),
            label: format!("{args:?}"),
        }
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
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What each `restore` asks (the TS text, always Spanish) and its argv.
const RESTORES: [(&str, &str); 2] = [
    ("backup", "sobrescribirán. ¿Continuar?"),
    ("migrations", "SOBRESCRIBIRÁN"),
];

fn restore_args(kind: &str) -> Vec<&'static str> {
    match kind {
        "backup" => vec!["backup", "restore", World::BACKUP],
        _ => vec!["migrations", "restore", World::MIGRATION, "repo"],
    }
}

/// Runs `restore` of `kind` under a PTY, sends `keys` at the question and returns the exit code,
/// the tree and what was printed.
fn restore_with(kind: &str, keys: &[u8]) -> (i32, Vec<String>, String) {
    let (_, question) = RESTORES.iter().find(|(k, _)| *k == kind).expect("kind");
    let world = World::new(&format!("restore-{kind}"));
    let mut pty = world.spawn(&restore_args(kind));
    pty.answer(question, keys);
    let code = pty.finish();
    (code, world.tree(), pty.seen)
}

/// The tree `restore <kind> --yes` leaves, with no terminal.
fn restore_yes_tree(kind: &str) -> Vec<String> {
    let world = World::new(&format!("restore-yes-{kind}"));
    let mut args = restore_args(kind);
    args.push("--yes");
    let out = world.run(&args);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    world.tree()
}

// Covers: R1, R2, R3 (steps 1 and 3, first half)
#[test]
fn restore_enter_takes_the_default_no() {
    for (kind, _) in RESTORES {
        let (code, tree, seen) = restore_with(kind, b"\r");
        assert_eq!(code, 0, "{kind}: {seen}");
        assert!(seen.contains("Abortado"), "{kind}: {seen}");
        assert!(
            tree.iter().any(|l| l == "a.txt=current-a"),
            "{kind}: {tree:?}"
        );
        assert_eq!(tree.len(), 1, "{kind} writes nothing: {tree:?}");
    }
}

// Covers: R2, R5 (steps 2 and 3, second half)
#[test]
fn restore_yes_answer_matches_the_yes_flag() {
    for (kind, _) in RESTORES {
        let yes = restore_yes_tree(kind);
        assert!(yes.iter().any(|l| l.starts_with("a.txt=from-")), "{yes:?}");
        let (code, tree, seen) = restore_with(kind, b"y");
        assert_eq!(code, 0, "{kind}: {seen}");
        assert_eq!(tree, yes, "{kind}");
    }
}

// Covers: R4 (step 8, `echo y | navori backup restore <ts>`)
#[test]
fn restore_without_a_terminal_names_yes() {
    for (kind, _) in RESTORES {
        let world = World::new(&format!("restore-pipe-{kind}"));
        let before = world.tree();
        let out = world.run_piped(&restore_args(kind), b"y\n");
        let stdout = text(&out.stdout);
        assert_eq!(out.status.code(), Some(1), "{kind}: {stdout}");
        assert!(stdout.contains("--yes"), "{kind}: {stdout}");
        assert_eq!(
            world.tree(),
            before,
            "{kind} reads no pipe and writes nothing"
        );
    }
}

// Covers: R2 (step 10)
#[test]
fn restore_missing_or_empty_backup_has_no_question() {
    let world = World::new("restore-empty");
    fs::create_dir_all(world.root.join("backups/empty")).expect("empty backup");
    let before = world.tree();
    for (ts, message) in [
        ("nope", "Backup no encontrado"),
        ("empty", "El backup está vacío"),
    ] {
        let mut pty = world.spawn(&["backup", "restore", ts]);
        let code = pty.finish();
        assert_eq!(code, 1, "{ts}:\n{}", pty.seen);
        assert!(pty.seen.contains(message), "{ts}: {}", pty.seen);
        assert!(!pty.seen.contains("¿Continuar?"), "{ts}: {}", pty.seen);
    }
    assert_eq!(world.tree(), before);
}

/// The plugin every `remove` case removes.
const REMOVED: &str = "codegraph";

/// A world whose repo holds a config declaring `engram`, `tgrep` and `codegraph`, in `lang`.
fn remove_world(name: &str, lang: &str) -> World {
    let world = World::new(name);
    let config = format!(
        "{{\n  \"name\": \"x\",\n  \"version\": \"1.0.0\",\n  \"harnessVersion\": \"0.12.2\",\n  \"engines\": [\"claude\"],\n  \"preset\": \"custom\",\n  \"language\": \"{lang}\",\n  \"branchBase\": \"main\",\n  \"plugins\": {{ \"engram\": {{ \"enabled\": true }}, \"tgrep\": {{ \"enabled\": true }}, \"codegraph\": {{ \"enabled\": true }} }}\n}}\n"
    );
    fs::write(world.repo().join("navori.config.json"), config).expect("write config");
    world
}

/// Whether the config of a tree still declares `codegraph`.
fn declares_removed(tree: &[String]) -> bool {
    tree.iter()
        .any(|l| l.starts_with("navori.config.json=") && l.contains(&format!("\"{REMOVED}\"")))
}

/// Runs `remove codegraph` in `lang` under a PTY, sends `keys` at `question`.
fn remove_with(lang: &str, question: &str, keys: &[u8]) -> (i32, Vec<String>, String) {
    let world = remove_world(&format!("remove-{lang}"), lang);
    let mut pty = world.spawn(&["remove", REMOVED]);
    pty.answer(question, keys);
    let code = pty.finish();
    (code, world.tree(), pty.seen)
}

// Covers: R2, R3, R8 (step 4, first half)
#[test]
fn remove_enter_takes_the_default_no() {
    let (code, tree, seen) = remove_with("es", "¿Quitar 'codegraph'?", b"\r");
    assert_eq!(code, 0, "{seen}");
    assert!(declares_removed(&tree), "{tree:?}");
    assert!(seen.contains("Abortado"), "{seen}");
}

// Covers: R5 (step 4, second half)
#[test]
fn remove_yes_answer_matches_the_yes_flag() {
    let world = remove_world("remove-yes", "es");
    let out = world.run(&["remove", REMOVED, "--yes"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let yes = world.tree();
    assert!(!declares_removed(&yes), "{yes:?}");
    let (code, tree, seen) = remove_with("es", "¿Quitar 'codegraph'?", b"y");
    assert_eq!(code, 0, "{seen}");
    assert_eq!(tree, yes);
}

// Covers: R4 (step 8, `navori remove <plugin> < /dev/null`)
#[test]
fn remove_without_a_terminal_names_yes() {
    let world = remove_world("remove-pipe", "es");
    let before = world.tree();
    let out = world.run(&["remove", REMOVED]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("--yes"), "{stdout}");
    assert_eq!(world.tree(), before, "nothing is written");
}

// Covers: R2 (step 9: with an English config `backup restore` still asks in Spanish and
// `remove` asks in English)
#[test]
fn english_config_keeps_backup_in_spanish_and_remove_in_english() {
    let world = remove_world("english", "en");
    let before = world.tree();
    let mut pty = world.spawn(&["backup", "restore", World::BACKUP]);
    pty.answer("sobrescribirán. ¿Continuar?", b"\r");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(pty.seen.contains("Abortado"), "{}", pty.seen);
    assert_eq!(world.tree(), before);
    let (code, tree, seen) = remove_with("en", "Remove 'codegraph'?", b"\r");
    assert_eq!(code, 0, "{seen}");
    assert!(seen.contains("Aborted"), "{seen}");
    assert!(declares_removed(&tree), "{tree:?}");
}

/// The two `CLAUDE.md` blocks and the hook every `sync` case edits, and the hook it deletes.
const BLOCK_A: &str = "idioma-rol";
const BLOCK_B: &str = "tipado-fuerte";
const FILE_EDITED: &str = ".claude/hooks/bash-outcome-watch.sh";
const FILE_MISSING: &str = ".claude/hooks/subagent-stop-handoff.sh";

/// A repo rendered by `navori-rust render --apply` itself (no TS, no node), then edited: with
/// `conflicts`, two blocks of `CLAUDE.md` and a hook that kept its markers are changed; either
/// way a rendered hook is deleted, so there is a pending write.
fn sync_world(name: &str, conflicts: bool) -> World {
    let world = World::new(name);
    let config = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;
    fs::write(world.repo().join("navori.config.json"), config).expect("write config");
    let out = world.run(&["render", "--apply"]);
    assert!(out.status.success(), "setup render: {}", text(&out.stdout));
    let edit = |rel: &str, f: &dyn Fn(&str) -> String| {
        let path = world.repo().join(rel);
        let current = fs::read_to_string(&path).expect("read");
        fs::write(&path, f(&current)).expect("write");
    };
    if conflicts {
        for id in [BLOCK_A, BLOCK_B] {
            let close = format!("<!-- /navori:managed id=\"{id}\" -->");
            edit("CLAUDE.md", &|t| {
                t.replacen(&close, &format!("my edit of {id}\n{close}"), 1)
            });
        }
        edit(FILE_EDITED, &|t| {
            let end = t.rfind("# navori:managed end").unwrap_or(t.len());
            format!("{}# my edit\n{}", &t[..end], &t[end..])
        });
    }
    fs::remove_file(world.repo().join(FILE_MISSING)).expect("delete a hook");
    world
}

/// What a `sync` session left behind.
struct SyncRun {
    code: i32,
    tree: Vec<String>,
    seen: String,
}

/// Runs `sync <args>` under a PTY and plays `script`: for each step wait for the literal, wait
/// for raw mode and send the keys.
fn sync_with(conflicts: bool, args: &[&str], script: &[(&str, &[u8])]) -> SyncRun {
    let world = sync_world("sync", conflicts);
    let mut argv = vec!["sync"];
    argv.extend(args);
    let mut pty = world.spawn(&argv);
    for (question, keys) in script {
        pty.answer(question, keys);
    }
    let code = pty.finish();
    SyncRun {
        code,
        tree: world.tree(),
        seen: pty.seen,
    }
}

const ENTER: &[u8] = b"\r";
const DOWN_ENTER: &[u8] = b"\x1b[B\r";
const DOWN_DOWN_ENTER: &[u8] = b"\x1b[B\x1b[B\r";
const GATE: &str = "conflict(s). What do you want to do?";
const ASK_A: &str = "idioma-rol: keep your edit or accept the new version?";
const ASK_B: &str = "tipado-fuerte: keep your edit or accept the new version?";
/// The path is long: the message wraps at 80 columns, so only its start is matched.
const ASK_FILE: &str = ".claude/hooks/bash-outcome-watch.sh: keep your edit";

fn edited_block_kept(tree: &[String], id: &str) -> bool {
    tree.iter()
        .any(|l| l.starts_with("CLAUDE.md=") && l.contains(&format!("my edit of {id}")))
}

fn file_restored(tree: &[String]) -> bool {
    tree.iter()
        .any(|l| l.starts_with(&format!("{FILE_MISSING}=")))
}

// Covers: R2 (step 5, `skip-conflicts`)
#[test]
fn sync_skip_conflicts_applies_what_does_not_conflict() {
    let run = sync_with(true, &[], &[(GATE, ENTER)]);
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(edited_block_kept(&run.tree, BLOCK_A), "{}", run.seen);
    assert!(edited_block_kept(&run.tree, BLOCK_B));
    assert!(file_restored(&run.tree), "the pending write is applied");
}

// Covers: R2, R3 (step 5, `abort`)
#[test]
fn sync_abort_writes_nothing_and_exits_zero() {
    let before = sync_with(true, &["--dry-run"], &[]).tree;
    let run = sync_with(true, &[], &[(GATE, DOWN_DOWN_ENTER)]);
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(run.seen.contains("Aborted"), "{}", run.seen);
    assert_eq!(run.tree, before, "abort is a dry run on disk");
}

// Covers: R2 (step 5, `interactive` asks block by block, then file by file)
#[test]
fn sync_interactive_from_the_gate_asks_block_by_block() {
    let run = sync_with(
        true,
        &[],
        &[
            (GATE, DOWN_ENTER),
            (ASK_A, ENTER),
            (ASK_B, DOWN_ENTER),
            (ASK_FILE, ENTER),
        ],
    );
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(edited_block_kept(&run.tree, BLOCK_A), "A is kept");
    assert!(!edited_block_kept(&run.tree, BLOCK_B), "B is accepted");
}

// Covers: R2 (step 6)
#[test]
fn sync_interactive_flag_keeps_one_block_and_accepts_the_other() {
    let run = sync_with(
        true,
        &["--interactive"],
        &[(ASK_A, ENTER), (ASK_B, DOWN_ENTER), (ASK_FILE, ENTER)],
    );
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(edited_block_kept(&run.tree, BLOCK_A), "A is kept");
    assert!(!edited_block_kept(&run.tree, BLOCK_B), "B is accepted");
    assert!(
        run.seen.contains("my edit of tipado-fuerte"),
        "the diff is shown"
    );
}

// Covers: R3 (step 7). Accepted divergence (spec 0067, coordinator 4 Dec): the TS asks the file
// question after a cancelled block; Rust stops at the first Ctrl-C, writes nothing, exits 0.
#[test]
fn sync_ctrl_c_after_the_first_block_stops_and_writes_nothing() {
    let before = sync_with(true, &["--dry-run"], &[]).tree;
    let run = sync_with(
        true,
        &["--interactive"],
        &[(ASK_A, DOWN_ENTER), (ASK_B, b"\x03")],
    );
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(run.seen.contains("Aborted"), "{}", run.seen);
    assert!(!run.seen.contains(ASK_FILE), "{}", run.seen);
    assert_eq!(run.tree, before, "the accepted block A was not written");
}

// Covers: R2, R8 (the "apply changes?" gate defaults to no when nothing conflicts)
#[test]
fn sync_apply_gate_enter_takes_the_default_no() {
    let run = sync_with(false, &[], &[("Apply changes?", ENTER)]);
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(run.seen.contains("Aborted"), "{}", run.seen);
    assert!(!file_restored(&run.tree), "Enter keeps the write pending");
    let yes = sync_with(false, &[], &[("Apply changes?", b"y")]);
    assert_eq!(yes.code, 0, "{}", yes.seen);
    assert!(file_restored(&yes.tree), "`y` applies it");
}

// Covers: R4 (step 8, `sync` side: names the bulk flags)
#[test]
fn sync_without_a_terminal_names_the_flags() {
    for args in [&["sync"][..], &["sync", "--interactive"]] {
        let world = sync_world("sync-pipe", true);
        let before = world.tree();
        let out = world.run_piped(args, b"y\n");
        let stdout = text(&out.stdout);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        for flag in ["--apply", "--yes", "--accept-new", "--keep-mine"] {
            assert!(stdout.contains(flag), "{args:?} names {flag}: {stdout}");
        }
        assert_eq!(world.tree(), before, "{args:?} writes nothing");
    }
}
