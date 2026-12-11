//! Acceptance script of spec 0079 on the built `navori-rust`: every `configure` subcommand with the
//! environment cleared, a fake `HOME` and three registered repos.
//!
//! The world has repo A (clean config), repo B (retired keys, no clash) and repo C (the
//! `researcher`/`explorer` clash that needs a `models.scout` decision), all listed in the global
//! registry of the fake `HOME`. `NAVORI_TS_CLI` points at a decoy that records any hand-over, so a
//! step that reaches the TS fails. Every step starts from a fresh copy of the world.
//!
//! The steps map to tests as: 1 `step_1_*` … 8 `step_8_*`. The interactive questions (multiselect,
//! text, select and confirm) run under a pty; the rest runs with stdin closed.
//!
//! The binary under test is built with `cargo build -p navori-cli`; `NAVORI_RUST_BIN` overrides
//! the path.
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::os::fd::AsFd as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use expectrl::session::OsSession;
use expectrl::{Eof, Expect as _, Session};
use regex::Regex;

const SYSTEM_PATH: &str = "/usr/bin:/bin";
const SCHEMA: &str = "https://ulisescm.github.io/navori-harness/schema/navori.config.v1.json";

/// Repo A as the user has it: clean.
const A: &str = r#"{"name":"alpha","preset":"custom","engines":["claude"],"language":"en","branchBase":"main"}"#;
/// Repo B: `models.leader` and `models.researcher` and `harness.architect` are retired keys.
const B: &str = r#"{"name":"beta","preset":"custom","engines":["claude"],"language":"en","models":{"leader":"opus","researcher":"sonnet"},"harness":{"architect":true}}"#;
/// Repo C: two retired keys map to `models.scout`.
const C: &str = r#"{"name":"gamma","preset":"custom","engines":["claude"],"language":"en","models":{"researcher":"opus","explorer":"haiku"}}"#;

fn binary() -> PathBuf {
    std::env::var_os("NAVORI_RUST_BIN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/navori-rust"),
        PathBuf::from,
    )
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The bytes the TS writes for a config: `$schema` first, the schema defaults it fills in, then the
/// members the step set. `tail` is what follows `audit` (no leading comma); `quality_gate` is the
/// body of `qualityGate`, which sits before `audit`.
struct Shape<'a> {
    name: &'a str,
    engines: &'a [&'a str],
    language: &'a str,
    branch_base: &'a str,
    pr_target: Option<&'a str>,
    quality_gate: Option<&'a str>,
    tail: &'a str,
}

impl Shape<'_> {
    fn bytes(&self) -> String {
        let engines: Vec<String> = self
            .engines
            .iter()
            .map(|e| format!("    \"{e}\""))
            .collect();
        let mut out = format!(
            "{{\n  \"$schema\": \"{SCHEMA}\",\n  \"name\": \"{}\",\n  \"version\": \"1.0.0\",\n  \"engines\": [\n{}\n  ],\n  \"preset\": \"custom\",\n  \"language\": \"{}\",\n  \"branchBase\": \"{}\",\n  \"gitignoreHarness\": \"off\",\n",
            self.name,
            engines.join(",\n"),
            self.language,
            self.branch_base
        );
        if let Some(target) = self.pr_target {
            out.push_str(&format!("  \"prTarget\": \"{target}\",\n"));
        }
        out.push_str("  \"commits\": \"conventional-es\",\n");
        if let Some(gate) = self.quality_gate {
            out.push_str(&format!("  \"qualityGate\": {{\n{gate}\n  }},\n"));
        }
        // audit is retired: configure no longer writes its default, so `commits` (or
        // `qualityGate`) closes the members before the tail.
        out.truncate(out.len() - ",\n".len());
        if !self.tail.is_empty() {
            out.push_str(&format!(",\n{}", self.tail));
        }
        out.push_str("\n}\n");
        out
    }
}

/// Repo A as the TS rewrites it, with `tail` after `commits` (or `qualityGate`).
fn alpha(tail: &str) -> String {
    Shape {
        name: "alpha",
        engines: &["claude"],
        language: "en",
        branch_base: "main",
        pr_target: None,
        quality_gate: None,
        tail,
    }
    .bytes()
}

/// A fresh scratch world: a `HOME` with the registry of the three repos, and the decoy TS CLI.
struct World {
    root: PathBuf,
}

impl World {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("navori-accept79-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home/.navori")).expect("mkdir home");
        fs::create_dir_all(root.join("bin")).expect("mkdir bin");
        let root = root.canonicalize().expect("canonicalize");
        let world = Self { root };
        for (dir, config) in [("a", A), ("b", B), ("c", C)] {
            fs::create_dir_all(world.repo(dir)).expect("mkdir repo");
            fs::write(world.repo(dir).join("navori.config.json"), config).expect("config");
        }
        fs::write(
            world.root.join("home/.navori/registry.json"),
            format!(
                r#"{{"repos":[{{"path":"{}"}},{{"path":"{}"}},{{"path":"{}"}}]}}"#,
                world.repo("a").display(),
                world.repo("b").display(),
                world.repo("c").display()
            ),
        )
        .expect("registry");
        let decoy = world.root.join("decoy.sh");
        fs::write(
            &decoy,
            "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/handover.log\"\nexit 97\n",
        )
        .expect("decoy");
        fs::set_permissions(&decoy, fs::Permissions::from_mode(0o755)).expect("chmod");
        world
    }

    fn repo(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn config(&self, name: &str) -> String {
        fs::read_to_string(self.repo(name).join("navori.config.json")).unwrap_or_default()
    }

    /// Writes `config` as the repo's file (a step that needs a precondition).
    fn set_config(&self, name: &str, config: &str) {
        fs::write(self.repo(name).join("navori.config.json"), config).expect("config");
    }

    /// The hand-overs to the TS the decoy saw: always empty on a native run.
    fn handovers(&self) -> String {
        fs::read_to_string(self.root.join("handover.log")).unwrap_or_default()
    }

    /// The backups the run took, newest last.
    fn backups(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = fs::read_dir(self.root.join("home/.navori/backups"))
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    fn prepare(&self, command: &mut Command, repo: &str, args: &[&str]) {
        command
            .args(args)
            .current_dir(self.repo(repo))
            .env_clear()
            .env(
                "PATH",
                format!("{}:{SYSTEM_PATH}", self.root.join("bin").display()),
            )
            .env("HOME", self.root.join("home"))
            .env("NAVORI_TS_CLI", self.root.join("decoy.sh"))
            .env("TERM", "xterm")
            .env("NO_COLOR", "1")
            .env("COLUMNS", "100");
    }

    /// `navori-rust <args>` in `repo` with stdin closed (no terminal).
    fn run(&self, repo: &str, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        self.prepare(&mut command, repo, args);
        command.stdin(Stdio::null()).output().expect("run")
    }

    /// A session of `navori-rust <args>` under a pty (100 columns), inside `repo`.
    fn spawn(&self, repo: &str, args: &[&str]) -> Pty {
        let mut command = Command::new("sh");
        command
            .args(["-c", "stty cols 100 rows 40; exec \"$0\" \"$@\""])
            .arg(binary());
        self.prepare(&mut command, repo, args);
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

/// A process under a pty and everything it has printed so far.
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

/// Space-toggles the rows at `indexes` (ascending) of a multiselect whose cursor starts on row 0,
/// then confirms.
fn toggle(indexes: &[usize]) -> Vec<u8> {
    let mut keys = Vec::new();
    let mut at = 0;
    for &index in indexes {
        keys.extend(std::iter::repeat_n(b'j', index - at));
        keys.push(b' ');
        at = index;
    }
    keys.push(b'\r');
    keys
}

/// The row of `id` in the plugins multiselect: the bundled plugins, alphabetically.
fn plugin_row(id: &str) -> usize {
    navori_core::render::plugins::bundled_plugin_ids()
        .iter()
        .position(|plugin| plugin == id)
        .unwrap_or_else(|| panic!("no bundled plugin {id}"))
}

// Covers: R1, R2, R3, R4 (step 1)
#[test]
fn step_1_plugins_enables_tgrep_and_keeps_engram_on() {
    let w = World::new("s1");
    // A has engram and codegraph enabled; the user unchecks engram and checks tgrep.
    w.set_config(
        "a",
        r#"{"name":"alpha","preset":"custom","engines":["claude"],"language":"en","branchBase":"main","plugins":{"engram":{"enabled":true},"codegraph":{"enabled":true}}}"#,
    );
    let mut pty = w.spawn("a", &["configure", "plugins"]);
    pty.answer(
        "Plugins enabled in this repo",
        &toggle(&[
            plugin_row("codegraph"),
            plugin_row("engram"),
            plugin_row("tgrep"),
        ]),
    );
    let code = pty.finish();
    assert_eq!(code, 0, "{}", pty.seen);
    assert!(pty.seen.contains("Enabled: tgrep"), "{}", pty.seen);
    assert!(
        pty.seen
            .contains("engram is always on with navori — kept enabled."),
        "{}",
        pty.seen
    );
    assert_eq!(
        w.config("a"),
        alpha(
            r#"  "plugins": {
    "engram": {
      "enabled": true
    },
    "codegraph": {
      "enabled": false
    },
    "tgrep": {
      "enabled": true
    }
  }"#
        ),
        "{}",
        w.config("a")
    );
    assert!(
        !w.repo("a").join("CLAUDE.md").exists(),
        "nothing is rendered"
    );
    assert_eq!(w.handovers(), "");
}

// Covers: R1, R3, R6 (step 2)
#[test]
fn step_2_quality_gate_by_flags_by_proposal_and_cancelled() {
    let w = World::new("s2");
    let out = w.run(
        "a",
        &[
            "configure",
            "quality-gate",
            "--fast",
            "bun run check:fast",
            "--full",
            "bun check",
        ],
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let expected = Shape {
        name: "alpha",
        engines: &["claude"],
        language: "en",
        branch_base: "main",
        pr_target: None,
        quality_gate: Some("    \"fast\": \"bun run check:fast\",\n    \"full\": \"bun check\""),
        tail: "",
    }
    .bytes();
    assert_eq!(w.config("a"), expected);

    // The proposed values accepted: the TS proposes `fast` and `full` from the repo itself.
    let w2 = World::new("s2b");
    let mut pty = w2.spawn("a", &["configure", "quality-gate"]);
    pty.answer("Fast gate command (runs on the Stop hook)", b"\r");
    pty.answer("Full gate command (runs before closing the session)", b"\r");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(
        w2.config("a").contains("\"qualityGate\""),
        "{}",
        w2.config("a")
    );

    // Esc on the first question: the notice and the config intact.
    let w3 = World::new("s2c");
    let mut pty = w3.spawn("a", &["configure", "quality-gate"]);
    pty.answer("Fast gate command (runs on the Stop hook)", b"\x1b");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(pty.seen.contains("Cancelled"), "{}", pty.seen);
    assert_eq!(w3.config("a"), A);
    assert_eq!(w.handovers() + &w2.handovers() + &w3.handovers(), "");
}

// Covers: R1, R3 (step 3)
#[test]
fn step_3_language_changes_and_an_invalid_one_writes_nothing() {
    let w = World::new("s3");
    let out = w.run("a", &["configure", "language", "en"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains(
            "Run 'navori render --apply' to re-render managed blocks in the new language."
        ),
        "{stdout}"
    );
    assert_eq!(w.config("a"), alpha(""));
    // A repo in Spanish answers in Spanish and switches to English.
    let w2 = World::new("s3b");
    w2.set_config("a", &A.replace("\"en\"", "\"es\""));
    let out = w2.run("a", &["configure", "language", "en"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains("Corre 'navori render --apply' para volver a renderizar"),
        "{stdout}"
    );
    assert_eq!(w2.config("a"), alpha(""));
    let before = w.config("a");
    let out = w.run("a", &["configure", "language", "fr"]);
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("Invalid language 'fr'. Must be 'es' or 'en'."),
        "{stdout}"
    );
    assert_eq!(w.config("a"), before, "nothing is written");
    assert_eq!(w.handovers(), "");
}

// Covers: R1, R3 (step 4)
#[test]
fn step_4_branch_base_pr_target_and_the_required_branch() {
    let w = World::new("s4");
    let out = w.run("a", &["configure", "branch-base", "develop"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("branchBase → develop"));
    let out = w.run("a", &["configure", "pr-target", "develop"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("prTarget → develop"), "{stdout}");
    assert!(
        stdout.contains("Same as branchBase — PRs still target develop."),
        "{stdout}"
    );
    assert_eq!(
        w.config("a"),
        Shape {
            name: "alpha",
            engines: &["claude"],
            language: "en",
            branch_base: "develop",
            pr_target: Some("develop"),
            quality_gate: None,
            tail: "",
        }
        .bytes()
    );

    // Only blanks typed (Enter alone takes the default): the required-branch notice, nothing written.
    let before = w.config("a");
    let mut pty = w.spawn("a", &["configure", "pr-target"]);
    pty.answer("Branch PRs open against (gh pr create --base)", b"   \r");
    let code = pty.finish();
    assert_eq!(code, 0, "{}", pty.seen);
    assert!(
        pty.seen.contains("Branch name cannot be empty"),
        "{}",
        pty.seen
    );
    assert_eq!(w.config("a"), before);
    assert_eq!(w.handovers(), "");
}

// Covers: R1, R4 (step 5)
#[test]
fn step_5_engines_and_blocks() {
    let w = World::new("s5");
    // engines: claude stays, codex (row 2) is added.
    let mut pty = w.spawn("a", &["configure", "engines"]);
    pty.answer("Target engines", &toggle(&[2]));
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(pty.seen.contains("engines → claude, codex"), "{}", pty.seen);
    assert_eq!(
        w.config("a"),
        Shape {
            name: "alpha",
            engines: &["claude", "codex"],
            language: "en",
            branch_base: "main",
            pr_target: None,
            quality_gate: None,
            tail: "",
        }
        .bytes()
    );

    // blocks: `sdd` (row 1) excluded, and the unknown id already in the config is kept.
    w.set_config(
        "a",
        r#"{"name":"alpha","preset":"custom","engines":["claude"],"language":"en","branchBase":"main","blocks":{"exclude":["futuro"]}}"#,
    );
    let mut pty = w.spawn("a", &["configure", "blocks"]);
    pty.answer("Core managed blocks to EXCLUDE", &toggle(&[1]));
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(
        pty.seen.contains("blocks.exclude → sdd, futuro"),
        "{}",
        pty.seen
    );
    assert_eq!(
        w.config("a"),
        alpha(
            r#"  "blocks": {
    "exclude": [
      "sdd",
      "futuro"
    ]
  }"#
        ),
        "{}",
        w.config("a")
    );

    // Nothing checked and no unknown ids: the `blocks` key goes away.
    w.set_config(
        "a",
        r#"{"name":"alpha","preset":"custom","engines":["claude"],"language":"en","branchBase":"main","blocks":{"exclude":["sdd"]}}"#,
    );
    let mut pty = w.spawn("a", &["configure", "blocks"]);
    pty.answer("Core managed blocks to EXCLUDE", &toggle(&[1]));
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(!w.config("a").contains("blocks"), "{}", w.config("a"));
    assert_eq!(w.handovers(), "");
}

// Covers: R1, R3 (step 6)
#[test]
fn step_6_workspace_links_unlinks_and_has_nothing_to_remove() {
    let w = World::new("s6");
    let out = w.run("a", &["configure", "workspace", "bonum"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("workspace → bonum"), "{stdout}");
    assert!(
        stdout.contains(
            "Run 'navori workspace link' to register this repo in the workspace's local registry."
        ),
        "{stdout}"
    );
    assert!(
        w.config("a").contains("\"workspace\": \"bonum\""),
        "{}",
        w.config("a")
    );

    // Without a value, the association is removed after a confirmation.
    let mut pty = w.spawn("a", &["configure", "workspace"]);
    pty.answer("?", b"y");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(
        pty.seen.contains("Workspace association removed"),
        "{}",
        pty.seen
    );
    assert!(
        pty.seen.contains("Done. Rendered files are unaffected."),
        "{}",
        pty.seen
    );
    assert!(!w.config("a").contains("workspace"), "{}", w.config("a"));
    let out = w.run("a", &["configure", "workspace", "--yes"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(
        stdout.contains("No workspace associated. Nothing to remove."),
        "{stdout}"
    );
    assert_eq!(w.handovers(), "");
}

/// B after `migrate`: `leader` is `orchestrator`, `researcher` is `scout`, `architect` is gone.
const B_MIGRATED_TAIL: &str = r#"  "harness": {
    "orchestrator": true,
    "implementer": true,
    "reviewer": true,
    "scout": true,
    "auditor": true,
    "publisher": true,
    "scribe": true,
    "scribeOwnsMarkdown": false,
    "planTiers": false,
    "codexIntegration": false,
    "masterPlan": false,
    "authoring": false,
    "sessionState": true,
    "compactAdviceTokens": 175000
  },
  "models": {
    "orchestrator": "opus",
    "scout": "sonnet"
  }"#;

fn b_migrated() -> String {
    Shape {
        name: "beta",
        engines: &["claude"],
        language: "en",
        branch_base: "main",
        pr_target: None,
        quality_gate: None,
        tail: B_MIGRATED_TAIL,
    }
    .bytes()
}

// Covers: R1, R5 (step 7)
#[test]
fn step_7_migrate_previews_backs_up_restores_and_decides() {
    let w = World::new("s7");
    let out = w.run("b", &["configure", "migrate", "--dry-run"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("Dry-run: nothing was written."), "{stdout}");
    assert_eq!(w.config("b"), B);
    assert!(w.backups().is_empty());

    // Confirming rewrites after a backup that `backup restore` puts back.
    let mut pty = w.spawn("b", &["configure", "migrate"]);
    pty.answer("Rewrite navori.config.json with 3 change(s)?", b"y");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert_eq!(w.config("b"), b_migrated(), "{}", w.config("b"));
    let backups = w.backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(
        fs::read_to_string(backups[0].join("navori.config.json")).expect("backup"),
        B
    );
    let id = backups[0].file_name().and_then(|n| n.to_str()).expect("id");
    let restored = w.run("b", &["backup", "restore", id, "--yes"]);
    assert_eq!(
        restored.status.code(),
        Some(0),
        "{}",
        text(&restored.stderr)
    );
    assert_eq!(w.config("b"), B, "restore returns the original bytes");

    // C with --yes: the decision is pending, exit 1, nothing written, no backup taken.
    let before = w.backups().len();
    let out = w.run("c", &["configure", "migrate", "--yes"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.contains("Still undecided: models.scout."),
        "{stdout}"
    );
    assert_eq!(w.config("c"), C);
    assert_eq!(w.backups().len(), before);

    // Choosing the value in the select, and --scout on another copy.
    let mut pty = w.spawn("c", &["configure", "migrate"]);
    pty.answer(
        "Two retired keys map to models.scout. Which value wins?",
        b"\r",
    );
    pty.answer("Rewrite navori.config.json with", b"y");
    assert_eq!(pty.finish(), 0, "{}", pty.seen);
    assert!(
        w.config("c").contains("\"scout\": \"opus\""),
        "{}",
        w.config("c")
    );
    assert!(!w.config("c").contains("researcher"), "{}", w.config("c"));

    let w2 = World::new("s7b");
    let out = w2.run("c", &["configure", "migrate", "--scout", "haiku", "--yes"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(
        w2.config("c").contains("\"scout\": \"haiku\""),
        "{}",
        w2.config("c")
    );
    assert_eq!(w.handovers() + &w2.handovers(), "");
}

// Covers: R5 (step 8)
#[test]
fn step_8_migrate_all_previews_then_applies_and_exits_1_with_c_pending() {
    let w = World::new("s8");
    let out = w.run("a", &["configure", "migrate", "--all"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    for row in [
        "alpha: up-to-date",
        "beta: 3 would migrate",
        "gamma: undecided → models.scout",
        "3 repo(s) from the registry",
        "Preview (no file touched) — use --apply to write.",
    ] {
        assert!(stdout.contains(row), "{row}: {stdout}");
    }
    assert_eq!(
        (w.config("a"), w.config("b"), w.config("c")),
        (A.to_owned(), B.to_owned(), C.to_owned()),
        "the preview writes nothing"
    );
    assert!(w.backups().is_empty());

    let out = w.run("a", &["configure", "migrate", "--all", "--apply"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("beta: 3 migrated"), "{stdout}");
    assert!(
        stdout.contains("1 migrated · 1 up to date · 1 undecided · 0 failed"),
        "{stdout}"
    );
    assert_eq!(w.config("b"), b_migrated(), "{}", w.config("b"));
    assert_eq!(w.config("a"), A, "up to date is never rewritten");
    assert_eq!(w.config("c"), C, "pending is never written");
    assert_eq!(w.backups().len(), 1);
    assert_eq!(w.handovers(), "");
}
