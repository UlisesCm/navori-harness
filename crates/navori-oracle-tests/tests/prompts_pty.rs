//! Interactive prompt parity (spec 0067): the frozen TS and `navori-rust` run under the same pseudo
//! terminal with the same fixture and the same key script, and the tests compare the question
//! text, the exit code and the resulting tree. Keys are the ones both sides share: Enter, `y`,
//! `n`, the arrows, Esc and Ctrl-C.
//!
//! The PTY crate (`expectrl`) is a dev-dependency of this crate only: it never ships in the
//! binary (`cargo tree -p navori-cli -e normal` lists none of it).
//!
//! `navori-rust` is `$NAVORI_RUST_BIN` or `target/debug/navori-rust`; the TS is `$NAVORI_TS_CLI`
//! or the frozen tree's `dist` (`bun run frozen-ts`).
#![allow(clippy::expect_used, reason = "test assertions")]

#[allow(
    dead_code,
    reason = "shared module: this binary uses only the frozen-tree locator"
)]
mod support;

use std::fs;
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use expectrl::process::Termios as _;
use expectrl::session::OsSession;
use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

/// The frozen TS entry point.
fn ts_cli() -> PathBuf {
    std::env::var_os("NAVORI_TS_CLI").map_or_else(
        || support::frozen_root().join("packages/cli/dist/index.js"),
        PathBuf::from,
    )
}

/// The binary under test.
fn rust_bin() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

/// Which implementation a case runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Ts,
    Rust,
}

/// A fixture: a `HOME`, a backup root with one backup and a destination repo.
struct World {
    root: PathBuf,
}

impl World {
    /// The backup id used by every case: it encodes the repo label `repo`, as navori names them.
    const BACKUP: &'static str = "repo-2026-01-02T03-04-05-006-p7";
    /// The migration id used by every case; its repo is `repo`.
    const MIGRATION: &'static str = "2026-10-01T10-00-00";

    fn new(name: &str, side: Side) -> Self {
        let tag = format!("{side:?}").to_lowercase();
        // Unique per world: tests of one binary run side by side.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "navori-pty-{name}-{tag}-{}-{n}",
            std::process::id()
        ));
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

    /// Arguments, working directory and a clean environment (no color) for `command`.
    fn configure(&self, command: &mut Command, args: &[&str]) {
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "80");
    }

    /// A session of `navori <args>` on `side` under a PTY, inside `repo`, with a clean
    /// environment (no color, 80 columns) and this world's `HOME` and backup root.
    fn spawn(&self, side: Side, args: &[&str]) -> Pty {
        // `stty` first: a fresh PTY is 0x0 and clack wraps by the terminal's columns.
        let mut command = Command::new("sh");
        command.args(["-c", "stty cols 80 rows 24; exec \"$0\" \"$@\""]);
        match side {
            Side::Ts => command.arg("node").arg(ts_cli()),
            Side::Rust => command.arg(rust_bin()),
        };
        self.configure(&mut command, args);
        let mut session = Session::spawn(command).expect("spawn under a pty");
        session.set_expect_timeout(Some(Duration::from_secs(20)));
        Pty {
            session,
            seen: String::new(),
            label: format!("{side:?} {args:?}"),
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
    /// Side, arguments and keys sent, named in every failure.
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

    /// Waits until the child reads keys one by one: the terminal is in raw mode (`-icanon
    /// -isig`). A key sent earlier meets a cooked tty, where Ctrl-C is a SIGINT instead of a
    /// byte. `stty -a` reads the termios of a duplicate of the PTY master, polled until a
    /// deadline, never a fixed wait. (`echo` is no signal: the PTY starts with it off.)
    fn ready(&mut self) {
        self.wait_for_tty("never read keys", |flags| {
            flags.contains("-icanon") && flags.contains("-isig")
        });
    }

    /// Waits until the terminal is cooked again (`icanon` and `isig` on, matched as whole words:
    /// `-icanon` contains `icanon`), the state after the child's last question. A Ctrl-C sent
    /// earlier meets raw mode, where it is an unread byte instead of a SIGINT.
    fn cooked(&mut self) {
        self.wait_for_tty("never went back to cooked mode", |flags| {
            let on = |name: &str| flags.split_whitespace().any(|word| word == name);
            on("icanon") && on("isig")
        });
    }

    /// Polls `stty -a` on a duplicate of the PTY master, draining it meanwhile, until `done` holds
    /// for its output or a deadline passes.
    fn wait_for_tty(&mut self, what: &str, done: impl Fn(&str) -> bool) {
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
                .stdin(std::process::Stdio::from(master))
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .expect("stty");
            if done(&flags) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{} {what}; saw:\n{}",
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

    /// Reads to the end and returns the exit code (`128 + n` for a signal).
    fn finish(&mut self) -> i32 {
        let rest = match self.session.expect(Eof) {
            Ok(rest) => rest,
            Err(e) => {
                let pid = self.session.get_process().pid();
                let state = Command::new("ps")
                    .args(["-o", "pid=,state=,wchan=,command=", "-p", &pid.to_string()])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
                let echo = self.session.get_process().is_echo();
                panic!(
                    "process did not end ({e}): {}; ps: {state}; echo: {echo:?}; saw:\n{}",
                    self.label, self.seen
                )
            }
        };
        self.seen
            .push_str(&String::from_utf8_lossy(rest.as_bytes()));
        let status = self
            .session
            .get_process()
            .wait()
            .expect("wait for the child");
        // `WaitStatus` is nix's; its Debug is `Exited(Pid(n), code)` / `Signaled(Pid(n), SIG, _)`.
        let shown = format!("{status:?}");
        let exited = Regex::new(r"^Exited\(Pid\(\d+\), (\d+)\)$").expect("regex");
        if let Some(caps) = exited.captures(&shown) {
            return caps[1].parse().expect("exit code");
        }
        // A death by SIGINT is 130, as a shell reports it; both sides must end this way.
        if shown.starts_with("Signaled(") && shown.contains("SIGINT") {
            return 130;
        }
        panic!("child did not exit normally: {shown}; saw:\n{}", self.seen);
    }
}

/// Smoke test of the PTY crate on this platform (spec 0067 A1): both implementations run under a
/// terminal, print the confirm of `backup restore`, take Enter as "no" and leave the tree alone.
/// It holds before and after `navori-rust` asks natively: the TS asks in both cases, and
/// `navori-rust` either delegates to it or asks itself.
#[test]
fn smoke() {
    for side in [Side::Ts, Side::Rust] {
        let world = World::new("smoke", side);
        let before = world.tree();
        let mut pty = world.spawn(side, &["backup", "restore", World::BACKUP]);
        pty.expect("sobrescribirán. ¿Continuar?");
        pty.ready();
        pty.send(b"\r");
        let code = pty.finish();
        assert_eq!(
            code, 0,
            "{side:?} exits 0 on the default answer:\n{}",
            pty.seen
        );
        assert!(pty.seen.contains("Abortado"), "{side:?}:\n{}", pty.seen);
        assert_eq!(world.tree(), before, "{side:?} writes nothing on `no`");
    }
}

/// What `restore` asks, per command: the argv and a literal of the question (the TS text).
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

/// Runs `restore` of `kind` on `side`, waits for the question, sends `keys` and returns the exit
/// code, the tree of the repo and what was printed.
fn restore_with(kind: &str, side: Side, keys: &[u8]) -> (i32, Vec<String>, String) {
    let (_, question) = RESTORES.iter().find(|(k, _)| *k == kind).expect("kind");
    let world = World::new(&format!("restore-{kind}"), side);
    let mut pty = world.spawn(side, &restore_args(kind));
    pty.expect(question);
    pty.ready();
    pty.send(keys);
    let code = pty.finish();
    (code, world.tree(), pty.seen)
}

/// The same keys on both sides must leave the same exit code and tree.
fn restore_parity(keys: &[u8]) -> Vec<(String, i32, Vec<String>)> {
    let mut seen = Vec::new();
    for (kind, _) in RESTORES {
        let ts = restore_with(kind, Side::Ts, keys);
        let rust = restore_with(kind, Side::Rust, keys);
        assert_eq!(
            (rust.0, &rust.1),
            (ts.0, &ts.1),
            "{kind} {keys:?}:\nTS:\n{}\nRust:\n{}",
            ts.2,
            rust.2
        );
        seen.push((kind.to_owned(), rust.0, rust.1));
    }
    seen
}

/// Steps 1 and 3: Enter takes "no": nothing changes, exit 0, `Abortado`.
#[test]
fn restore_enter_takes_the_default_no() {
    for (kind, code, tree) in restore_parity(b"\r") {
        assert_eq!(code, 0, "{kind}");
        assert!(
            tree.iter().any(|l| l == "a.txt=current-a"),
            "{kind}: {tree:?}"
        );
    }
    let (_, _, seen) = restore_with("backup", Side::Rust, b"\r");
    assert!(seen.contains("Abortado"), "{seen}");
}

/// Steps 2 and 3: `y` (any case) restores like `--yes`.
#[test]
fn restore_y_restores() {
    for keys in [&b"y"[..], b"Y"] {
        for (kind, code, tree) in restore_parity(keys) {
            assert_eq!(code, 0, "{kind}");
            assert!(
                tree.iter().any(|l| l.starts_with("a.txt=from-")),
                "{kind}: {tree:?}"
            );
        }
    }
}

/// `n`, Esc and Ctrl-C write nothing and exit 0 (R3).
#[test]
fn restore_cancel_keys_write_nothing() {
    for keys in [&b"n"[..], b"\x1b", b"\x03"] {
        for (kind, code, tree) in restore_parity(keys) {
            assert_eq!(code, 0, "{kind} {keys:?}");
            assert!(
                tree.iter().any(|l| l == "a.txt=current-a"),
                "{kind}: {tree:?}"
            );
        }
    }
}

/// The keys the TS has and a library would not: the arrows and Space toggle a confirm, and `q`
/// does not cancel (challenge C3, decision Q1-B).
#[test]
fn restore_arrows_toggle_and_q_does_not_cancel() {
    for keys in [&b"\x1b[C\r"[..], b"\x1b[D\r", b" \r", b"qy"] {
        for (kind, code, tree) in restore_parity(keys) {
            assert_eq!(code, 0, "{kind} {keys:?}");
            assert!(
                tree.iter().any(|l| l.starts_with("a.txt=from-")),
                "{kind} {keys:?}: {tree:?}"
            );
        }
    }
}

/// Step 8 (R4): without a terminal on stdin Rust neither reads nor waits: exit non-zero naming
/// `--yes`, nothing written. Stdin is `/dev/null`: it is never read.
#[test]
fn restore_without_a_terminal_names_yes() {
    for (kind, _) in RESTORES {
        let world = World::new(&format!("restore-pipe-{kind}"), Side::Rust);
        let before = world.tree();
        let mut command = Command::new(rust_bin());
        world.configure(&mut command, &restore_args(kind));
        let out = command
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(1), "{kind}: {stdout}");
        assert!(stdout.contains("--yes"), "{kind}: {stdout}");
        assert_eq!(world.tree(), before, "{kind} writes nothing");
    }
}

/// Step 10: a missing backup is the TS message and exit 1, without a question.
#[test]
fn restore_missing_backup_has_no_question() {
    for side in [Side::Ts, Side::Rust] {
        let world = World::new("restore-missing", side);
        let mut pty = world.spawn(side, &["backup", "restore", "nope"]);
        let code = pty.finish();
        assert_eq!(code, 1, "{side:?}:\n{}", pty.seen);
        assert!(
            pty.seen.contains("Backup no encontrado"),
            "{side:?}: {}",
            pty.seen
        );
        assert!(!pty.seen.contains("¿Continuar?"), "{side:?}: {}", pty.seen);
    }
}

/// Step 7 and challenge B2: after the last answer a Ctrl-C has its normal effect again. The copy
/// blocks on a FIFO nobody reads (`a.txt` is one), so the process is provably past the question
/// when the key arrives; both sides must die by SIGINT (130) and not hang, which is what a
/// handler left behind by the question would cause.
#[test]
fn restore_ctrl_c_after_the_last_answer_ends_the_run() {
    for (kind, question) in RESTORES {
        for side in [Side::Ts, Side::Rust] {
            let world = World::new(&format!("restore-sigint-{kind}"), side);
            let fifo = world.repo().join("a.txt");
            fs::remove_file(&fifo).expect("remove a.txt");
            let made = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
            assert!(made.success(), "mkfifo");
            let mut pty = world.spawn(side, &restore_args(kind));
            pty.expect(question);
            pty.ready();
            pty.send(b"y");
            // The submit frame is drawn before the copy starts, with the terminal back in cooked mode.
            pty.expect("│  Yes");
            // The submit frame is drawn while the tty is still raw: wait for cooked mode.
            pty.cooked();
            pty.send(b"\x03");
            assert_eq!(pty.finish(), 130, "{kind} {side:?}:\n{}", pty.seen);
        }
    }
}

/// The plugin every `remove` case removes. Not `tgrep`: removing it leaves no plugin supplying the
/// guard's tgrep lane, so Rust signs the guard natively while the pinned TS does not (divergence
/// `guard-without-tgrep`) and the two trees could not be compared whole.
/// Not `engram` either: it is refused before any question (it still delegates), so it cannot
/// exercise the native prompt.
const REMOVED: &str = "codegraph";

/// The config of every `remove` case: `engram`, `tgrep` and `codegraph` declared, in `lang`.
fn remove_config(lang: &str) -> String {
    format!(
        "{{\n  \"name\": \"x\",\n  \"version\": \"1.0.0\",\n  \"harnessVersion\": \"0.12.2\",\n  \"engines\": [\"claude\"],\n  \"preset\": \"custom\",\n  \"language\": \"{lang}\",\n  \"branchBase\": \"main\",\n  \"plugins\": {{ \"engram\": {{ \"enabled\": true }}, \"tgrep\": {{ \"enabled\": true }}, \"codegraph\": {{ \"enabled\": true }} }}\n}}\n"
    )
}

/// A world whose repo holds `remove_config(lang)`.
fn remove_world(name: &str, side: Side, lang: &str) -> World {
    let world = World::new(name, side);
    fs::write(world.repo().join("navori.config.json"), remove_config(lang)).expect("write config");
    world
}

/// Runs `remove codegraph` on `side` in `lang`, waits for `question`, sends `keys` and returns
/// the exit code, the tree of the repo and what was printed.
fn remove_with(side: Side, lang: &str, question: &str, keys: &[u8]) -> (i32, Vec<String>, String) {
    let world = remove_world(&format!("remove-{lang}"), side, lang);
    let mut pty = world.spawn(side, &["remove", REMOVED]);
    pty.expect(question);
    pty.ready();
    pty.send(keys);
    let code = pty.finish();
    (code, world.tree(), pty.seen)
}

/// Whether the config of a tree still declares `codegraph`.
fn declares_removed(tree: &[String]) -> bool {
    tree.iter()
        .any(|l| l.starts_with("navori.config.json=") && l.contains(&format!("\"{REMOVED}\"")))
}

/// The same keys on both sides must leave the same exit code and tree.
fn remove_parity(keys: &[u8]) -> (i32, Vec<String>) {
    let ts = remove_with(Side::Ts, "es", "¿Quitar 'codegraph'?", keys);
    let rust = remove_with(Side::Rust, "es", "¿Quitar 'codegraph'?", keys);
    assert_eq!(
        (rust.0, &rust.1),
        (ts.0, &ts.1),
        "remove {keys:?}:\nTS:\n{}\nRust:\n{}",
        ts.2,
        rust.2
    );
    (rust.0, rust.1)
}

/// R8: Enter takes "no" on Rust (the intended divergence from the TS's "yes"): everything stays.
#[test]
fn remove_enter_takes_the_default_no() {
    let (code, tree, seen) = remove_with(Side::Rust, "es", "¿Quitar 'codegraph'?", b"\r");
    assert_eq!(code, 0, "{seen}");
    assert!(declares_removed(&tree), "{tree:?}");
    assert!(seen.contains("Abortado"), "{seen}");
    let (ts_code, ts_tree, _) = remove_with(Side::Ts, "es", "¿Quitar 'codegraph'?", b"\r");
    assert_eq!(ts_code, 0);
    assert!(!declares_removed(&ts_tree), "the TS's default is yes");
}

/// Steps 4 and 9: `y` (any case) removes, with the tree `--yes` gives.
#[test]
fn remove_y_gives_the_yes_tree() {
    let world = remove_world("remove-yes", Side::Rust, "es");
    let mut command = Command::new(rust_bin());
    world.configure(&mut command, &["remove", REMOVED, "--yes"]);
    let out = command
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0));
    let yes_tree = world.tree();
    assert!(!declares_removed(&yes_tree), "{yes_tree:?}");
    for keys in [&b"y"[..], b"Y"] {
        let (code, tree) = remove_parity(keys);
        assert_eq!(code, 0);
        assert_eq!(tree, yes_tree, "{keys:?}");
    }
}

/// `n`, Esc and Ctrl-C write nothing and exit 0 (R3).
#[test]
fn remove_cancel_keys_write_nothing() {
    for keys in [&b"n"[..], b"\x1b", b"\x03"] {
        let (code, tree) = remove_parity(keys);
        assert_eq!(code, 0, "{keys:?}");
        assert!(declares_removed(&tree), "{keys:?}: {tree:?}");
    }
}

/// Step 8 (R4): without a terminal on stdin Rust neither reads nor waits: exit non-zero naming
/// `--yes`, nothing written.
#[test]
fn remove_without_a_terminal_names_yes() {
    let world = remove_world("remove-pipe", Side::Rust, "es");
    let before = world.tree();
    let mut command = Command::new(rust_bin());
    world.configure(&mut command, &["remove", REMOVED]);
    let out = command
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("--yes"), "{stdout}");
    assert_eq!(world.tree(), before, "nothing is written");
}

/// R2: an English config asks in English, and `y` removes.
#[test]
fn remove_asks_in_the_config_language() {
    let ts = remove_with(Side::Ts, "en", "Remove 'codegraph'?", b"y");
    let rust = remove_with(Side::Rust, "en", "Remove 'codegraph'?", b"y");
    assert_eq!(
        (rust.0, &rust.1),
        (ts.0, &ts.1),
        "TS:\n{}\nRust:\n{}",
        ts.2,
        rust.2
    );
    assert!(!declares_removed(&rust.1));
}

/// A plugin the config does not declare prints the info and asks nothing.
#[test]
fn remove_not_declared_has_no_question() {
    for side in [Side::Ts, Side::Rust] {
        let world = remove_world("remove-missing", side, "en");
        let before = world.tree();
        let mut pty = world.spawn(side, &["remove", "gh"]);
        let code = pty.finish();
        assert_eq!(code, 0, "{side:?}:\n{}", pty.seen);
        assert!(
            pty.seen.contains("not in this repo's config"),
            "{side:?}: {}",
            pty.seen
        );
        assert!(!pty.seen.contains("Remove 'gh'?"), "{side:?}: {}", pty.seen);
        assert_eq!(world.tree(), before, "{side:?}");
    }
}

/// The two `CLAUDE.md` blocks and the hook every `sync` case edits, and the hook it deletes.
const SYNC_BLOCK_A: &str = "idioma-rol";
const SYNC_BLOCK_B: &str = "tipado-fuerte";
const SYNC_FILE_EDITED: &str = ".claude/hooks/bash-outcome-watch.sh";
const SYNC_FILE_MISSING: &str = ".claude/hooks/subagent-stop-handoff.sh";

/// What a `sync` session left behind.
struct SyncRun {
    code: i32,
    tree: Vec<String>,
    seen: String,
}

/// A repo rendered by the frozen TS (both sides start from the same bytes) in `lang`, then
/// edited: with `conflicts`, two blocks of `CLAUDE.md` and a hook that kept its markers are
/// changed; either way a rendered hook is deleted, so there is a pending write.
fn sync_world(name: &str, side: Side, lang: &str, conflicts: bool) -> World {
    let world = World::new(name, side);
    let config = format!(
        r#"{{"name":"demo","preset":"custom","engines":["claude"],"language":"{lang}","plugins":{{"tgrep":{{"enabled":true}}}}}}"#
    );
    fs::write(world.repo().join("navori.config.json"), config).expect("write config");
    let mut render = Command::new("node");
    render.arg(ts_cli());
    world.configure(&mut render, &["render", "--apply"]);
    let out = render
        .stdin(std::process::Stdio::null())
        .output()
        .expect("render");
    assert!(
        out.status.success(),
        "setup render: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let edit = |rel: &str, f: &dyn Fn(&str) -> String| {
        let path = world.repo().join(rel);
        let text = fs::read_to_string(&path).expect("read");
        fs::write(&path, f(&text)).expect("write");
    };
    if conflicts {
        for id in [SYNC_BLOCK_A, SYNC_BLOCK_B] {
            let close = format!("<!-- /navori:managed id=\"{id}\" -->");
            edit("CLAUDE.md", &|t| {
                t.replacen(&close, &format!("my edit of {id}\n{close}"), 1)
            });
        }
        edit(SYNC_FILE_EDITED, &|t| {
            let end = t.rfind("# navori:managed end").unwrap_or(t.len());
            format!("{}# my edit\n{}", &t[..end], &t[end..])
        });
    }
    fs::remove_file(world.repo().join(SYNC_FILE_MISSING)).expect("delete a hook");
    world
}

/// Runs `sync <args>` on `side` and plays `script`: for each step wait for the literal, wait for
/// raw mode and send the keys.
fn sync_with(
    side: Side,
    lang: &str,
    conflicts: bool,
    args: &[&str],
    script: &[(&str, &[u8])],
) -> SyncRun {
    let world = sync_world("sync", side, lang, conflicts);
    let mut argv = vec!["sync"];
    argv.extend(args);
    let mut pty = world.spawn(side, &argv);
    for (question, keys) in script {
        pty.expect(question);
        pty.ready();
        pty.send(keys);
    }
    let code = pty.finish();
    SyncRun {
        code,
        tree: world.tree(),
        seen: pty.seen,
    }
}

/// The same script on both sides must leave the same exit code and tree.
fn sync_parity(lang: &str, args: &[&str], script: &[(&str, &[u8])]) -> SyncRun {
    let ts = sync_with(Side::Ts, lang, true, args, script);
    let rust = sync_with(Side::Rust, lang, true, args, script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "sync {args:?}:\nTS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    rust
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

/// Spec step 5: the first gate choice applies what does not conflict and keeps every edit.
#[test]
fn sync_skip_conflicts_matches_the_ts() {
    let run = sync_parity("en", &[], &[(GATE, ENTER)]);
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(edited_block_kept(&run.tree, SYNC_BLOCK_A), "{}", run.seen);
    assert!(edited_block_kept(&run.tree, SYNC_BLOCK_B));
    assert!(
        run.tree
            .iter()
            .any(|l| l.starts_with(&format!("{SYNC_FILE_MISSING}="))),
        "the pending write is applied"
    );
}

/// Spec step 5: the last gate choice writes nothing.
#[test]
fn sync_abort_writes_nothing_and_exits_zero() {
    let before = sync_with(Side::Rust, "en", true, &["--dry-run"], &[]).tree;
    let run = sync_parity("en", &[], &[(GATE, DOWN_DOWN_ENTER)]);
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(run.seen.contains("Aborted"), "{}", run.seen);
    assert_eq!(run.tree, before, "abort is a dry run on disk");
}

/// Spec step 5: "interactive" from the gate resolves block by block, then file by file.
#[test]
fn sync_interactive_from_the_gate_matches_the_ts() {
    let run = sync_parity(
        "en",
        &[],
        &[
            (GATE, DOWN_ENTER),
            (ASK_A, ENTER),
            (ASK_B, DOWN_ENTER),
            (ASK_FILE, ENTER),
        ],
    );
    assert_eq!(run.code, 0, "{}", run.seen);
}

/// Spec step 6: `--interactive` keeps block A and accepts block B: the TS's diff, question order
/// and tree.
#[test]
fn sync_interactive_flag_keeps_one_block_and_accepts_the_other() {
    let run = sync_parity(
        "en",
        &["--interactive"],
        &[(ASK_A, ENTER), (ASK_B, DOWN_ENTER), (ASK_FILE, ENTER)],
    );
    assert_eq!(run.code, 0, "{}", run.seen);
    assert!(edited_block_kept(&run.tree, SYNC_BLOCK_A), "A is kept");
    assert!(!edited_block_kept(&run.tree, SYNC_BLOCK_B), "B is accepted");
    assert!(
        run.seen.contains("my edit of tipado-fuerte"),
        "the diff is shown"
    );
}

/// Spec step 7: Ctrl-C after the first block writes nothing and exits 0 (R3), like the TS.
#[test]
fn sync_ctrl_c_after_the_first_block_writes_nothing() {
    let before = sync_with(Side::Rust, "en", true, &["--dry-run"], &[]).tree;
    let args = ["--interactive"];
    // The TS walks on to the file questions after a cancelled block (`sync.ts:373-374` awaits
    // both resolvers before testing for `null`), so it needs a second Ctrl-C; Rust stops asking
    // at the first cancel. Both end with the same tree, exit code and message.
    let ts = sync_with(
        Side::Ts,
        "en",
        true,
        &args,
        &[(ASK_A, DOWN_ENTER), (ASK_B, b"\x03"), (ASK_FILE, b"\x03")],
    );
    let rust = sync_with(
        Side::Rust,
        "en",
        true,
        &args,
        &[(ASK_A, DOWN_ENTER), (ASK_B, b"\x03")],
    );
    for (side, run) in [("TS", &ts), ("Rust", &rust)] {
        assert_eq!(run.code, 0, "{side}: {}", run.seen);
        assert!(run.seen.contains("Aborted"), "{side}: {}", run.seen);
        assert_eq!(
            run.tree, before,
            "{side}: the accepted block A was not written"
        );
    }
    // Deliberate divergence (spec 0067, accepted by the coordinator on 4 Dec): the first cancel
    // ends the run, so Rust never shows the file question the TS still asks.
    assert!(ts.seen.contains(ASK_FILE), "TS: {}", ts.seen);
    assert!(!rust.seen.contains(ASK_FILE), "Rust: {}", rust.seen);
}

/// R8: with no conflicts, the "apply changes?" gate takes "no" on Enter (the intended divergence
/// from the TS's "yes"): the pending write stays pending.
#[test]
fn sync_gate_enter_takes_the_default_no() {
    let question = "Apply changes?";
    let rust = sync_with(Side::Rust, "en", false, &[], &[(question, ENTER)]);
    assert_eq!(rust.code, 0, "{}", rust.seen);
    assert!(rust.seen.contains("Aborted"), "{}", rust.seen);
    let missing = |tree: &[String]| {
        !tree
            .iter()
            .any(|l| l.starts_with(&format!("{SYNC_FILE_MISSING}=")))
    };
    assert!(missing(&rust.tree), "Rust keeps everything on Enter");
    let ts = sync_with(Side::Ts, "en", false, &[], &[(question, ENTER)]);
    assert_eq!(ts.code, 0);
    assert!(!missing(&ts.tree), "the TS's default is yes");
    // `y` applies on both sides, with the same tree.
    let ts = sync_with(Side::Ts, "en", false, &[], &[(question, b"y")]);
    let rust = sync_with(Side::Rust, "en", false, &[], &[(question, b"y")]);
    assert_eq!((rust.code, &rust.tree), (ts.code, &ts.tree));
    assert!(!missing(&rust.tree));
}

/// Spec step 8 (R4): without a terminal on stdin Rust neither reads nor waits at the question:
/// exit non-zero naming `--apply`/`--yes` and the bulk flags, nothing written.
#[test]
fn sync_without_a_terminal_names_the_flags() {
    for args in [&["sync"][..], &["sync", "--interactive"]] {
        let world = sync_world("sync-pipe", Side::Rust, "en", true);
        let before = world.tree();
        let mut command = Command::new(rust_bin());
        world.configure(&mut command, args);
        let out = command
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        for flag in ["--apply", "--yes", "--accept-new", "--keep-mine"] {
            assert!(stdout.contains(flag), "{args:?} names {flag}: {stdout}");
        }
        assert_eq!(world.tree(), before, "{args:?} writes nothing");
    }
}

/// R2: an English config asks in English and a Spanish one in Spanish, on both sides.
#[test]
fn sync_asks_in_the_config_language() {
    let en = sync_parity("en", &[], &[(GATE, DOWN_DOWN_ENTER)]);
    assert!(en.seen.contains("Found 3 conflict(s)"), "{}", en.seen);
    let es = sync_parity("es", &[], &[("conflict(s). ¿Qué hago?", DOWN_DOWN_ENTER)]);
    assert!(es.seen.contains("Abortado"), "{}", es.seen);
}

// ---- init wizard (spec 0068 M3) ----

/// What an `init` session left behind.
struct InitRun {
    code: i32,
    tree: Vec<String>,
    seen: String,
    world: World,
}

/// Runs `init <args>` on `side` in a repo with `setup` applied and plays `script`.
fn init_with(
    side: Side,
    setup: &dyn Fn(&World),
    args: &[&str],
    script: &[(&str, &[u8])],
) -> InitRun {
    // The inputs the pinned TS answers differently stay out of these cases: every run has a
    // terminal (never a piped stdin) and a repo whose render the native port plans.
    assert!(support::declared("init-wizard-no-tty"));
    assert!(support::declared("init-wizard-render-unmodeled"));
    let world = World::new("init", side);
    fs::write(
        world.repo().join("package.json"),
        "{\"name\":\"demo\",\"version\":\"1.0.0\"}\n",
    )
    .expect("package.json");
    setup(&world);
    let mut argv = vec!["init"];
    argv.extend(args);
    let mut pty = world.spawn(side, &argv);
    for (question, keys) in script {
        pty.expect(question);
        pty.ready();
        pty.send(keys);
    }
    let code = pty.finish();
    InitRun {
        code,
        tree: world.tree(),
        seen: pty.seen,
        world,
    }
}

const LANG_Q: &str = "¿En qué idioma quieres el wizard?";
const ACCEPT_Q: &str = "¿Usar estos valores?";
const PLUGINS_Q: &str = "Plugins a activar";
const PREVIEW_Q: &str = "¿Está bien?";
const PROJECT_Q: &str = "¿Quieres contestarlas ahora?";
const RENDER_Q: &str = "¿Renderizar CLAUDE.md ahora?";
const ADOPT_Q: &str = "¿Cómo quieres adoptar navori?";
const REPLACE_Q: &str = "¿Continuar?";

/// The happy path: accept, no plugins, save, skip the project questions, then `render_key`.
fn happy_script(render_key: &'static [u8]) -> Vec<(&'static str, &'static [u8])> {
    vec![
        (LANG_Q, ENTER),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, render_key),
    ]
}

// Covers: R1, R2
#[test]
fn init_wizard_accept_without_render_matches_the_ts() {
    let script = happy_script(b"n");
    let nothing = |_: &World| {};
    let ts = init_with(Side::Ts, &nothing, &[], &script);
    let rust = init_with(Side::Rust, &nothing, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert_eq!(rust.code, 0);
    assert!(
        rust.tree
            .iter()
            .any(|l| l.starts_with("navori.config.json="))
    );
}

// Covers: R1, R2
#[test]
fn init_wizard_accept_and_render_matches_the_ts() {
    let script = happy_script(b"y");
    let nothing = |_: &World| {};
    let ts = init_with(Side::Ts, &nothing, &[], &script);
    let rust = init_with(Side::Rust, &nothing, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert!(
        rust.tree.iter().any(|l| l.starts_with("CLAUDE.md=")),
        "rendered"
    );
}

// Covers: R1
#[test]
fn init_wizard_adjust_name_and_engines_matches_the_ts() {
    // Reject the values, pick name and engines, type a name, toggle codex on, save.
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ACCEPT_Q, b"n"),
        ("¿Qué quieres cambiar?", b"\x1b[B\x1b[B\x1b[B \r"),
        ("Engines a generar", b"\x1b[B \r"),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, b"n"),
    ];
    let nothing = |_: &World| {};
    let ts = init_with(Side::Ts, &nothing, &[], &script);
    let rust = init_with(Side::Rust, &nothing, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
}

/// A foreign harness, with a live worktree under `.claude/`.
fn foreign_harness(world: &World) {
    let repo = world.repo();
    for (rel, text) in [
        ("CLAUDE.md", "# mine\n"),
        (".claude/agents/mine.md", "agent\n"),
        (".claude/worktrees/x/file", "uncommitted\n"),
        ("specs/one/spec.md", "spec\n"),
    ] {
        let path = repo.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }
}

fn migrations_of(world: &World) -> Vec<PathBuf> {
    let root = world.root.join("home/.navori/migrations");
    let Ok(stamps) = fs::read_dir(root) else {
        return Vec::new();
    };
    stamps
        .filter_map(Result::ok)
        .flat_map(|s| fs::read_dir(s.path()).into_iter().flatten())
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.ends_with("demo"))
        .collect()
}

// Covers: R7
// Divergence: init-replace-keeps-worktrees
#[test]
fn init_wizard_replace_backs_up_removes_and_keeps_the_worktrees() {
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, b"n"),
    ];
    let run = init_with(Side::Rust, &foreign_harness, &[], &script);
    assert_eq!(run.code, 0, "{}", run.seen);
    let repo = run.world.repo();
    assert!(repo.join("navori.config.json").is_file());
    assert!(!repo.join("CLAUDE.md").exists());
    assert!(!repo.join("specs").exists());
    assert!(!repo.join(".claude/agents").exists());
    assert_eq!(
        fs::read_to_string(repo.join(".claude/worktrees/x/file")).expect("kept"),
        "uncommitted\n"
    );
    let backups = migrations_of(&run.world);
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert!(backups[0].join("CLAUDE.md").is_file());
    assert!(backups[0].join(".claude/agents/mine.md").is_file());
    assert!(
        !backups[0].join(".claude/worktrees").exists(),
        "worktrees are not backed up"
    );
}

// Covers: R3, R7
#[test]
fn init_wizard_cancel_after_the_backup_leaves_the_repo_intact() {
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, b"\x03"),
    ];
    let run = init_with(Side::Rust, &foreign_harness, &[], &script);
    assert_eq!(run.code, 0, "{}", run.seen);
    let repo = run.world.repo();
    assert!(!repo.join("navori.config.json").exists());
    assert!(repo.join("CLAUDE.md").is_file());
    assert!(repo.join(".claude/agents/mine.md").is_file());
    assert!(repo.join("specs/one/spec.md").is_file());
    assert_eq!(migrations_of(&run.world).len(), 1, "the backup stays");
    assert!(run.seen.contains("Cancelado"), "{}", run.seen);
}

// Covers: R1
#[test]
fn init_wizard_hook_is_offered_only_after_a_render_inside_git() {
    let git = |w: &World| fs::create_dir_all(w.repo().join(".git")).expect("git");
    let mut script = happy_script(b"y");
    script.push(("pre-commit hook", b"y"));
    let ts = init_with(Side::Ts, &git, &[], &script);
    let rust = init_with(Side::Rust, &git, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert!(run_has_hook(&rust.world));
}

fn run_has_hook(world: &World) -> bool {
    world.repo().join(".git/hooks/pre-commit").is_file()
}

/// A foreign harness without live worktrees: replace behaves the same on both sides.
fn foreign_harness_plain(world: &World) {
    let repo = world.repo();
    for (rel, text) in [
        ("CLAUDE.md", "# mine\n"),
        (".claude/agents/mine.md", "agent\n"),
        ("specs/one/spec.md", "spec\n"),
    ] {
        let path = repo.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    }
}

/// Every file under `HOME/.navori/migrations` as `path=content`, with the timestamp directory of
/// the new backup masked (the fixture's own fixed one is kept).
fn migrations_tree(world: &World) -> Vec<String> {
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
                let rel = path
                    .strip_prefix(base)
                    .expect("prefix")
                    .display()
                    .to_string();
                let text = fs::read_to_string(&path).unwrap_or_default();
                out.push(format!("{rel}={}", text.trim_end()));
            }
        }
    }
    let base = world.root.join("home/.navori/migrations");
    let mut out = Vec::new();
    walk(&base, &base, &mut out);
    let stamp = Regex::new(r"^\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d/").expect("regex");
    let mut masked: Vec<String> = out
        .into_iter()
        .map(|line| {
            if line.starts_with(World::MIGRATION) {
                line
            } else {
                stamp.replace(&line, "<stamp>/").into_owned()
            }
        })
        .collect();
    masked.sort();
    masked
}

/// The "backed up N item(s) in <path>" line with its path masked.
fn backed_up_line(seen: &str) -> String {
    let line = seen
        .lines()
        .find(|l| l.contains("Respaldé"))
        .expect("the backed up line")
        .to_owned();
    let path = Regex::new(r"en \S+").expect("regex");
    path.replace(&line, "en <path>").into_owned()
}

// Covers: R7 (acceptance step 10)
#[test]
fn init_wizard_replace_with_render_matches_the_ts() {
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, b"y"),
    ];
    // Live worktrees under `.claude/worktrees` are the input the pinned TS answers differently.
    let setup: &dyn Fn(&World) = if support::declared("init-replace-keeps-worktrees") {
        &foreign_harness_plain
    } else {
        &foreign_harness
    };
    let ts = init_with(Side::Ts, setup, &[], &script);
    let rust = init_with(Side::Rust, setup, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert_eq!(migrations_tree(&rust.world), migrations_tree(&ts.world));
    assert!(
        migrations_tree(&rust.world)
            .iter()
            .any(|l| l.starts_with("<stamp>/demo/CLAUDE.md="))
    );
    assert_eq!(backed_up_line(&rust.seen), backed_up_line(&ts.seen));
}

// Covers: R3, R7
#[test]
fn init_wizard_replace_then_cancel_leaves_both_sides_intact_with_a_backup() {
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ADOPT_Q, DOWN_ENTER),
        (REPLACE_Q, b"y"),
        (ACCEPT_Q, b"\x03"),
    ];
    let ts = init_with(Side::Ts, &foreign_harness_plain, &[], &script);
    let rust = init_with(Side::Rust, &foreign_harness_plain, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert!(rust.tree.iter().any(|l| l.starts_with("CLAUDE.md=")));
    assert!(
        !rust
            .tree
            .iter()
            .any(|l| l.starts_with("navori.config.json="))
    );
    assert_eq!(migrations_tree(&rust.world), migrations_tree(&ts.world));
    assert!(
        migrations_tree(&rust.world)
            .iter()
            .any(|l| l.starts_with("<stamp>/demo/"))
    );
}

// Covers: R1
#[test]
fn init_wizard_preview_edit_loop_matches_the_ts() {
    // Preview: adjust; pick "Branch base" (5th); type a value; back at the preview: save.
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, DOWN_ENTER),
        ("¿Qué quieres ajustar?", b"\x1b[B\x1b[B\x1b[B\x1b[B\r"),
        // "Branch base" alone also matches the select's "Editar Branch base" option, still on
        // screen while the select is open: typing then races the select closing. The active-step
        // mark appears only on the opened text prompt (the select's options use ●/○).
        ("◆  Branch base", b"develop\r"),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, DOWN_ENTER),
        (RENDER_Q, b"n"),
    ];
    let nothing = |_: &World| {};
    let ts = init_with(Side::Ts, &nothing, &[], &script);
    let rust = init_with(Side::Rust, &nothing, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert!(
        rust.tree
            .iter()
            .any(|l| l.starts_with("navori.config.json=") && l.contains("\"develop\"")),
        "{:?}",
        rust.tree
    );
}

// Covers: R2
#[test]
fn init_wizard_project_prompts_match_the_ts() {
    // Run them; answer the posture, skip the rest.
    let script: Vec<(&str, &[u8])> = vec![
        (LANG_Q, ENTER),
        (ACCEPT_Q, ENTER),
        (PLUGINS_Q, ENTER),
        (PREVIEW_Q, ENTER),
        (PROJECT_Q, ENTER),
        ("¿En qué etapa está este repo?", DOWN_ENTER),
        ("¿Qué tan estricto quieres el review?", DOWN_DOWN_ENTER),
        ("regla de arquitectura", ENTER),
        ("¿Qué áreas necesitan review extra?", ENTER),
        (
            "¿El código nuevo debe traer tests?",
            b"\x1b[B\x1b[B\x1b[B\r",
        ),
        (RENDER_Q, b"n"),
    ];
    let nothing = |_: &World| {};
    let ts = init_with(Side::Ts, &nothing, &[], &script);
    let rust = init_with(Side::Rust, &nothing, &[], &script);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert!(
        rust.tree
            .iter()
            .any(|l| l.starts_with("navori.config.json=") && l.contains("\"production\"")),
        "{:?}",
        rust.tree
    );
}

// --- refresh (spec 0068 M4): the apply confirm -------------------------------------------------

const REFRESH_Q: &str = "Apply config changes and re-render?";

/// A config with an unknown key (a stderr warning) and gate commands detection will not replace
/// (an info), over a repo whose `package.json` says TypeScript (a config diff, so a question).
const REFRESH_CONFIG: &str = "{\n  \"name\": \"x\",\n  \"version\": \"1.0.0\",\n  \"engines\": [\"claude\"],\n  \"preset\": \"custom\",\n  \"language\": \"en\",\n  \"branchBase\": \"main\",\n  \"qualityGate\": { \"fast\": \"custom.sh\", \"full\": \"custom.sh\" },\n  \"mystery\": 1\n}\n";

/// What one refresh run left: the exit code, the repo's tree and the merged stream.
struct RefreshRun {
    code: i32,
    tree: Vec<String>,
    seen: String,
}

/// Runs `refresh` on `side` in a repo that drifts, sends `keys` at the question.
fn refresh_with(side: Side, keys: &[u8]) -> RefreshRun {
    let world = World::new("refresh", side);
    fs::write(world.repo().join("navori.config.json"), REFRESH_CONFIG).expect("config");
    fs::write(
        world.repo().join("package.json"),
        "{\"name\":\"x\",\"version\":\"1.0.0\",\"scripts\":{\"lint\":\"eslint .\",\"test\":\"vitest\"},\"devDependencies\":{\"typescript\":\"5.0.0\"}}\n",
    )
    .expect("package");
    let mut pty = world.spawn(side, &["refresh"]);
    pty.expect(REFRESH_Q);
    pty.ready();
    pty.send(keys);
    let code = pty.finish();
    RefreshRun {
        code,
        tree: world.tree(),
        seen: pty.seen,
    }
}

/// The same keys on both sides must leave the same exit code and tree.
fn refresh_parity(keys: &[u8]) -> RefreshRun {
    let ts = refresh_with(Side::Ts, keys);
    let rust = refresh_with(Side::Rust, keys);
    assert_eq!(
        (rust.code, &rust.tree),
        (ts.code, &ts.tree),
        "refresh {keys:?}:\nTS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    rust
}

fn refresh_applied(tree: &[String]) -> bool {
    tree.iter()
        .any(|l| l.starts_with("navori.config.json=") && l.contains("\"codeLanguage\": \"ts\""))
}

/// `y` and Enter (the default is yes) apply, with the TS's tree.
#[test]
fn refresh_confirm_yes_and_enter_match_the_ts() {
    for keys in [&b"y"[..], b"\r"] {
        let run = refresh_parity(keys);
        assert_eq!(run.code, 0, "{keys:?}:\n{}", run.seen);
        assert!(refresh_applied(&run.tree), "{keys:?}: {:?}", run.tree);
        assert!(run.seen.contains("Done"), "{}", run.seen);
    }
}

/// `n`, Esc and Ctrl-C write nothing and exit 0, as the TS does.
#[test]
fn refresh_confirm_cancel_keys_match_the_ts() {
    for keys in [&b"n"[..], b"\x1b", b"\x03"] {
        let run = refresh_parity(keys);
        assert_eq!(run.code, 0, "{keys:?}:\n{}", run.seen);
        assert!(!refresh_applied(&run.tree), "{keys:?}: {:?}", run.tree);
        assert!(run.seen.contains("Aborted"), "{}", run.seen);
    }
}

/// Without a terminal the question is the R4 error naming `--yes`, and nothing is written
/// (divergence `refresh-no-tty`); `--dry-run` asks nothing and works on a pipe.
#[test]
fn refresh_without_a_terminal_names_yes() {
    assert!(support::declared("refresh-no-tty"));
    // A tree that changes during the question is not reachable through a PTY (the answer is the
    // only moment it can change); its unit test pins the cancel.
    assert!(support::declared("refresh-tree-changed"));
    let world = World::new("refresh-notty", Side::Rust);
    fs::write(world.repo().join("navori.config.json"), REFRESH_CONFIG).expect("config");
    fs::write(
        world.repo().join("package.json"),
        "{\"name\":\"x\",\"version\":\"1.0.0\",\"devDependencies\":{\"typescript\":\"5.0.0\"}}\n",
    )
    .expect("package");
    let before = world.tree();
    let run = |args: &[&str]| {
        let mut command = Command::new(rust_bin());
        world.configure(&mut command, args);
        command
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run")
    };
    let out = run(&["refresh"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("use --yes"));
    assert_eq!(world.tree(), before);
    assert_eq!(run(&["refresh", "--dry-run"]).status.code(), Some(0));
    assert_eq!(world.tree(), before);
}

/// The merged stream keeps the TS order: the first warning batch, the notice, the second batch,
/// then the report (F1).
#[test]
fn refresh_warning_batches_keep_the_ts_order_on_the_merged_stream() {
    let order = |seen: &str| -> Vec<&'static str> {
        let mut found: Vec<(usize, &'static str)> = Vec::new();
        for (marker, name) in [
            ("mystery", "warning"),
            ("keeping your value", "notice"),
            ("Config drift detected", "drift"),
        ] {
            found.extend(seen.match_indices(marker).map(|(at, _)| (at, name)));
        }
        found.sort_by_key(|(at, _)| *at);
        found.into_iter().map(|(_, name)| name).collect()
    };
    let ts = refresh_with(Side::Ts, b"n");
    let rust = refresh_with(Side::Rust, b"n");
    assert_eq!(
        order(&rust.seen),
        order(&ts.seen),
        "TS:\n{}\nRust:\n{}",
        ts.seen,
        rust.seen
    );
    assert_eq!(order(&rust.seen), ["warning", "notice", "warning", "drift"]);
}
