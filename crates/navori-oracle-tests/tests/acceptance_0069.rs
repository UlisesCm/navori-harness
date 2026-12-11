//! Acceptance script of spec 0069 on the built `navori-rust`: `add <plugin>`, `add --suggest` and
//! `update` run with the environment cleared and a `PATH` of one test directory plus the system
//! ones.
//!
//! Steps 1-5 (`add`) use the real bundled `tgrep` plugin and a fake `brew` in the test directory:
//! it records its call and, by `BREW_MODE`, drops an executable `tgrep` and exits 0 (`ok`), exits 0
//! leaving nothing (`silent`) or exits 1 (`fail`). Every step starts from a fresh repo copy and
//! proves no `tgrep` resolves on the `PATH`. Steps 6-8 (`update`) use a fake `npm`/`npx` that record
//! their calls, a decoy TS CLI (`NAVORI_TS_CLI`) that would record a delegation, and a
//! local HTTP registry reached through `NAVORI_NPM_REGISTRY` (Rust-only, test-only).
//!
//! The steps map to tests as: 1 `step_1_*`, 2 `step_2_*`, 3 `step_3_*`, 4 `step_4_*`, 5 `step_5_*`,
//! 6 `step_6_*`, 7 `step_7_*`, 8 `step_8_*`. The interactive steps (1 and 3) run under a pty.
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN` overrides
//! the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::os::fd::AsFd as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use expectrl::session::OsSession;
use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

/// The system part of the child `PATH`: `sh`, `stty` and the coreutils the fakes use.
const SYSTEM_PATH: &str = "/usr/bin:/bin";
const CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;
/// The question the TS asks before installing (repo language `en`).
const INSTALL_QUESTION: &str = "This will run: brew install tgrep";

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn install_executable(path: &Path, body: &str) {
    fs::write(path, body).expect("write script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// A fresh scratch world: a repo copy, a `HOME`, a `bin` with the fakes and a decoy TS CLI.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("navori-accept69-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["repo", "home/.navori", "backups", "bin"] {
            fs::create_dir_all(root.join(dir)).expect("mkdir");
        }
        // A canonical root: the fakes record `pwd -P`.
        let root = root.canonicalize().expect("canonicalize");
        fs::write(root.join("repo/navori.config.json"), CONFIG).expect("config");
        fs::write(
            root.join("repo/package.json"),
            r#"{"devDependencies":{"navori":"^1.0.0"}}"#,
        )
        .expect("package.json");
        fs::write(root.join("repo/package-lock.json"), "{}").expect("lock");
        let record = "echo \"$(basename \"$0\") $*\" >> \"$CALL_LOG\"\n";
        install_executable(
            &root.join("bin/brew"),
            &format!(
                "#!/bin/sh\n{record}case \"$BREW_MODE\" in\n\
                 ok) printf '#!/bin/sh\\n' > \"$(dirname \"$0\")/tgrep\"; chmod +x \"$(dirname \"$0\")/tgrep\"; exit 0;;\n\
                 fail) echo 'Error: no such formula' >&2; exit 1;;\n\
                 silent) exit 0;;\n\
                 esac\nexit 9\n"
            ),
        );
        install_executable(
            &root.join("bin/npm"),
            &format!("#!/bin/sh\n{record}exit 0\n"),
        );
        install_executable(
            &root.join("bin/npx"),
            &format!("#!/bin/sh\n{record}exit 0\n"),
        );
        // Stands for `refresh` (and catches any `add` that reaches the TS).
        install_executable(
            &root.join("decoy.sh"),
            &format!("#!/bin/sh\n{record}exit 0\n"),
        );
        let world = Self { root };
        for dir in std::env::split_paths(&world.path()) {
            assert!(
                !dir.join("tgrep").exists() || dir == world.root.join("bin"),
                "a tgrep resolves on the child PATH at {}",
                dir.display()
            );
        }
        world
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn path(&self) -> std::ffi::OsString {
        format!("{}:{SYSTEM_PATH}", self.root.join("bin").display()).into()
    }

    fn config(&self) -> String {
        fs::read_to_string(self.repo().join("navori.config.json")).unwrap_or_default()
    }

    fn tgrep_registered(&self) -> bool {
        self.config().contains("\"tgrep\"")
    }

    /// Calls the fakes recorded, one line each.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.root.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Every file under the repo, sorted, as `path=content` lines.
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
                    out.push(format!(
                        "{}={}",
                        rel.display(),
                        String::from_utf8_lossy(&fs::read(&path).expect("read"))
                    ));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.repo(), &self.repo(), &mut out);
        out
    }

    fn configure(&self, command: &mut Command, args: &[&str], brew: &str, registry: &str) {
        command
            .args(args)
            .current_dir(self.repo())
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("home"))
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("NAVORI_TS_CLI", self.root.join("decoy.sh"))
            .env("CALL_LOG", self.root.join("calls.log"))
            .env("BREW_MODE", brew)
            .env("NAVORI_NPM_REGISTRY", registry)
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "100");
    }

    /// `navori-rust <args>` with stdin closed (no terminal).
    fn run(&self, args: &[&str], brew: &str, registry: &str) -> Output {
        let mut command = Command::new(binary());
        self.configure(&mut command, args, brew, registry);
        command.stdin(Stdio::null()).output().expect("run")
    }

    /// A session of `navori-rust <args>` under a PTY (100 columns), inside the repo.
    fn spawn(&self, args: &[&str], brew: &str) -> Pty {
        let mut command = Command::new("sh");
        command
            .args(["-c", "stty cols 100 rows 24; exec \"$0\" \"$@\""])
            .arg(binary());
        self.configure(&mut command, args, brew, "http://127.0.0.1:1/navori/latest");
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
    label: String,
}

impl Pty {
    fn expect(&mut self, needle: &str) {
        let found = self
            .session
            .expect(needle)
            .unwrap_or_else(|e| panic!("`{needle}` not printed ({e}); saw:\n{}", self.seen));
        self.seen
            .push_str(&String::from_utf8_lossy(found.as_bytes()));
    }

    /// Waits until the terminal is in raw mode: the child reads keys one by one.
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
                .map(|o| text(&o.stdout))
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
            // Keep draining: the child's `tcsetattr(TCSADRAIN)` waits for its output to be read.
            let mut chunk = [0u8; 4096];
            if let Ok(n) = self.session.try_read(&mut chunk) {
                self.seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
            }
            std::thread::yield_now();
        }
    }

    /// Waits for `question`, then for raw mode, then sends `keys`.
    fn answer(&mut self, question: &str, keys: &[u8]) {
        self.expect(question);
        self.ready();
        self.label.push_str(&format!(" keys {keys:?}"));
        self.session.send(keys).expect("send keys");
    }

    fn finish(&mut self) -> i32 {
        let rest = self
            .session
            .expect(Eof)
            .unwrap_or_else(|e| panic!("did not end ({e}): {}; saw:\n{}", self.label, self.seen));
        self.seen
            .push_str(&String::from_utf8_lossy(rest.as_bytes()));
        let status = self.session.get_process().wait().expect("wait");
        let shown = format!("{status:?}");
        let exited = Regex::new(r"^Exited\(Pid\(\d+\), (\d+)\)$").expect("regex");
        match exited.captures(&shown) {
            Some(caps) => caps[1].parse().expect("exit code"),
            None => panic!("child did not exit normally: {shown}; saw:\n{}", self.seen),
        }
    }
}

/// A local registry answering every request with `body`; counts the requests.
struct Registry {
    url: String,
    hits: Arc<AtomicUsize>,
}

impl Registry {
    fn version(version: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!(
            "http://{}/navori/latest",
            listener.local_addr().expect("addr")
        );
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        let body = format!(r#"{{"name":"navori","version":"{version}"}}"#);
        // Ends with the test process.
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut seen = Vec::new();
                let mut chunk = [0u8; 1024];
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => seen.extend_from_slice(&chunk[..n]),
                    }
                }
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        Self { url, hits }
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

/// No registry: nothing listens on port 1.
const NO_REGISTRY: &str = "http://127.0.0.1:1/navori/latest";

// Covers: R1, R2, R3 (step 1)
#[test]
fn step_1_add_and_accept_registers_installs_and_renders() {
    let w = World::new("s1");
    let mut pty = w.spawn(&["add", "tgrep"], "ok");
    pty.answer(INSTALL_QUESTION, b"y");
    let code = pty.finish();
    assert_eq!(code, 0, "{}", pty.seen);
    assert!(pty.seen.contains("Install 'tgrep'?"), "{}", pty.seen);
    assert!(pty.seen.contains("Installed tgrep"), "{}", pty.seen);
    assert!(w.tgrep_registered(), "{}", w.config());
    assert_eq!(w.calls(), ["brew install tgrep"]);
    assert!(w.repo().join("CLAUDE.md").exists(), "render applied");
    assert!(pty.seen.trim_end().ends_with("Done"), "{}", pty.seen);
}

// Covers: R3 (step 2)
#[test]
fn step_2_skip_install_twice_never_calls_the_installer() {
    let w = World::new("s2");
    let first = w.run(&["add", "tgrep", "--skip-install"], "ok", NO_REGISTRY);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first.stdout));
    assert!(w.tgrep_registered());
    assert!(w.repo().join("CLAUDE.md").exists(), "render applied");
    let second = w.run(&["add", "tgrep", "--skip-install"], "ok", NO_REGISTRY);
    let out = text(&second.stdout);
    assert_eq!(second.status.code(), Some(0), "{out}");
    assert!(out.contains("already enabled"), "{out}");
    assert!(out.contains("--skip-install"), "{out}");
    assert!(w.calls().is_empty(), "{:?}", w.calls());
}

// Covers: R3 (step 3)
#[test]
fn step_3_rejecting_the_install_keeps_the_registration_and_exits_0() {
    let w = World::new("s3");
    let mut pty = w.spawn(&["add", "tgrep"], "ok");
    pty.answer(INSTALL_QUESTION, b"n");
    let code = pty.finish();
    assert_eq!(code, 0, "{}", pty.seen);
    assert!(
        pty.seen
            .contains("External tool 'tgrep' was not installed."),
        "{}",
        pty.seen
    );
    assert!(w.tgrep_registered(), "{}", w.config());
    assert!(w.calls().is_empty(), "{:?}", w.calls());
}

// Covers: R3, R4 (step 4)
#[test]
fn step_4_a_failed_install_keeps_the_registration_and_exits_1() {
    for (brew, message) in [("fail", "no such formula"), ("silent", "isn't on PATH")] {
        let w = World::new(&format!("s4-{brew}"));
        let out = w.run(&["add", "tgrep", "--yes"], brew, NO_REGISTRY);
        let stdout = text(&out.stdout);
        assert_eq!(out.status.code(), Some(1), "{brew}: {stdout}");
        assert!(stdout.contains(message), "{brew}: {stdout}");
        assert!(w.tgrep_registered(), "{brew}: registration is not undone");
        assert_eq!(w.calls(), ["brew install tgrep"], "{brew}");
    }
}

// Covers: R2 (step 5)
#[test]
fn step_5_suggest_and_the_errors_write_nothing() {
    let w = World::new("s5");
    let before = w.tree();
    let suggest = w.run(&["add", "--suggest"], "ok", NO_REGISTRY);
    let out = text(&suggest.stdout);
    assert_eq!(suggest.status.code(), Some(0), "{out}");
    assert!(out.starts_with("\u{250c}  navori add --suggest"), "{out}");
    assert!(out.contains("Suggestions only, not applied"), "{out}");
    for (args, message) in [
        (vec!["add", "no-existe"], "Unknown plugin 'no-existe'"),
        (
            vec!["add", "cognitive"],
            "'cognitive' was retired from navori",
        ),
    ] {
        let run = w.run(&args, "ok", NO_REGISTRY);
        let out = text(&run.stdout);
        assert_eq!(run.status.code(), Some(1), "{args:?}: {out}");
        assert!(out.contains(message), "{args:?}: {out}");
    }
    assert_eq!(w.tree(), before, "nothing is written");
    assert!(w.calls().is_empty(), "{:?}", w.calls());
}

// Covers: R5 (step 6)
#[test]
fn step_6_a_current_cli_says_so_and_refreshes() {
    let w = World::new("s6");
    let registry = Registry::version(navori_core::STAMP_VERSION);
    let run = w.run(&["update", "--yes"], "ok", &registry.url);
    let out = text(&run.stdout);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(
        out.contains(&format!(
            "navori {} is up to date",
            navori_core::STAMP_VERSION
        )),
        "{out}"
    );
    assert_eq!(registry.hits(), 1);
    // `refresh` is native since 0068: it runs in this process, with no TS and no npm.
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    assert!(out.contains("┌  navori refresh\n"), "{out}");
    assert!(w.repo().join("CLAUDE.md").exists(), "{out}");
}

// Covers: R5 (step 7)
#[test]
fn step_7_offline_warns_and_refreshes_anyway() {
    let w = World::new("s7");
    let run = w.run(&["update", "--yes"], "ok", NO_REGISTRY);
    let out = text(&run.stdout);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(
        out.contains("Could not check the latest navori version; continuing with refresh."),
        "{out}"
    );
    // `refresh` is native since 0068: it runs in this process, with no TS and no npm.
    assert!(w.calls().is_empty(), "{:?}", w.calls());
    assert!(out.contains("┌  navori refresh\n"), "{out}");
    assert!(w.repo().join("CLAUDE.md").exists(), "{out}");
}

// Covers: R5, R6 (step 8)
#[test]
fn step_8_a_newer_version_without_a_terminal_or_yes_exits_1_without_installing() {
    let w = World::new("s8");
    let registry = Registry::version("999.0.0");
    let run = w.run(&["update"], "ok", &registry.url);
    let out = text(&run.stdout);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("999.0.0"), "{out}");
    assert!(
        out.contains("No interactive terminal, so nothing is installed."),
        "{out}"
    );
    assert_eq!(registry.hits(), 1);
    assert!(w.calls().is_empty(), "no npm, no refresh: {:?}", w.calls());
}
