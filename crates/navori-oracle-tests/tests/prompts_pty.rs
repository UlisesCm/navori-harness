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
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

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

    fn new(name: &str, side: Side) -> Self {
        let tag = format!("{side:?}").to_lowercase();
        let root =
            std::env::temp_dir().join(format!("navori-pty-{name}-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).expect("mkdir home");
        let backup = root.join("backups").join(Self::BACKUP);
        fs::create_dir_all(backup.join("sub")).expect("mkdir backup");
        fs::write(backup.join("a.txt"), "from-backup-a\n").expect("write");
        fs::write(backup.join("sub/b.txt"), "from-backup-b\n").expect("write");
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
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("NAVORI_TS_CLI", ts_cli())
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "80");
        let mut session = Session::spawn(command).expect("spawn under a pty");
        session.set_expect_timeout(Some(Duration::from_secs(20)));
        Pty {
            session,
            seen: String::new(),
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

    fn send(&mut self, keys: &[u8]) {
        self.session.send(keys).expect("send keys");
    }

    /// Reads to the end and returns the exit code (`128 + n` for a signal).
    fn finish(&mut self) -> i32 {
        let rest = self.session.expect(Eof).expect("process did not end");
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
