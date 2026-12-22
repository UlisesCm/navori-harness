//! `navori autonomy init|consent|revoke|status` (spec 0073, E1) on the built binary, with a local bare
//! origin, a `gh` stub on `PATH` and, where a terminal is needed, a pseudo-terminal from
//! `script(1)`.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use navori_core::autonomy::consent;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
type TestResult = Result<(), Box<dyn Error>>;

const CONFIG: &str = r#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"orchestrated","integrationBranches":["dev"]}}"#;

/// Installs `body` as an executable through `/bin/cp`, so no descriptor open for writing here is
/// inherited by a forked child (ETXTBSY on exec).
fn executable(path: &Path, body: &str) -> TestResult {
    let staged = path.with_extension("staged");
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    fs::remove_file(&staged)?;
    assert!(status.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

struct World {
    root: PathBuf,
    home: PathBuf,
    repo: PathBuf,
    bin: PathBuf,
}

impl World {
    /// A main checkout on `dev` with `origin` pushed, a config with the key and a `gh` that
    /// answers `default_branch` (empty: `gh` fails, as offline).
    fn new(name: &str, default_branch: &str) -> Result<Self, Box<dyn Error>> {
        let root = fs::canonicalize(env!("CARGO_TARGET_TMPDIR"))?
            .join(format!("autonomy-{name}-{}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        let (home, repo, bin) = (root.join("home"), root.join("repo"), root.join("bin"));
        for dir in [&home, &repo, &bin] {
            fs::create_dir_all(dir)?;
        }
        git(&root, &["init", "--bare", "-q", "origin.git"])?;
        git(&repo, &["init", "-q", "-b", "dev"])?;
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                root.join("origin.git").to_str().ok_or("utf8")?,
            ],
        )?;
        fs::write(repo.join("navori.config.json"), CONFIG)?;
        let world = Self {
            root,
            home,
            repo,
            bin,
        };
        world.gh(default_branch)?;
        Ok(world)
    }

    fn gh(&self, default_branch: &str) -> TestResult {
        let body = if default_branch.is_empty() {
            "#!/bin/sh\nexit 1\n".to_owned()
        } else {
            format!("#!/bin/sh\necho {default_branch}\n")
        };
        executable(&self.bin.join("gh"), &body)
    }

    /// `init` through the binary, then the first commit and the push.
    fn with_rules(&self) -> TestResult {
        assert!(
            self.run(&[
                "autonomy",
                "init",
                "--cwd",
                self.repo.to_str().ok_or("utf8")?
            ])
            .status
            .success()
        );
        git(&self.repo, &["add", "."])?;
        git(&self.repo, &["commit", "-q", "-m", "init"])?;
        git(&self.repo, &["push", "-q", "origin", "dev"])
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.repo)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", format!("{}:/usr/bin:/bin", self.bin.display()))
            .env("TERM", "xterm");
        cmd
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        self.command(BIN)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap_or_else(|error| panic!("cannot run the binary: {error}"))
    }

    fn consent_file(&self) -> Option<PathBuf> {
        let root = self.home.join(".navori/autonomy");
        fs::read_dir(root)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("consent.v2.json"))
            .find(|path| path.exists())
    }

    /// Runs the binary under a pseudo-terminal in `dir`, answering `answer` once `wait_for`
    /// appears on screen (or at once when it is empty). Returns the exit success and the screen.
    fn pty(
        &self,
        dir: &Path,
        args: &[&str],
        wait_for: &str,
        answer: &str,
    ) -> Result<(bool, String), Box<dyn Error>> {
        let line = format!("{BIN} {}", args.join(" "));
        let mut cmd = self.command("script");
        if cfg!(target_os = "macos") {
            cmd.args(["-q", "/dev/null", BIN]).args(args);
        } else {
            cmd.args(["-qec", &line, "/dev/null"]);
        }
        let mut child = cmd
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or("stdin")?;
        let mut stdout = child.stdout.take().ok_or("stdout")?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let reader = std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut chunk) {
                if n == 0 || tx.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut screen = String::new();
        let mut answered = answer.is_empty();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => screen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !answered && screen.contains(wait_for) {
                std::thread::sleep(Duration::from_millis(300));
                let _ = stdin.write_all(answer.as_bytes());
                let _ = stdin.flush();
                answered = true;
            }
        }
        drop(stdin);
        let status = child.wait()?;
        let _ = reader.join();
        while let Ok(bytes) = rx.try_recv() {
            screen.push_str(&String::from_utf8_lossy(&bytes));
        }
        Ok((status.success(), screen))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn init_writes_the_flight_rules_once_and_refuses_to_overwrite() -> TestResult {
    let w = World::new("init", "main")?;
    let first = w.run(&["autonomy", "init"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    let file = w.repo.join(".navori/flight-rules.json");
    let written = fs::read(&file)?;
    fs::write(&file, [written.as_slice(), b" "].concat())?;
    let second = w.run(&["autonomy", "init"]);
    assert_eq!(second.status.code(), Some(1));
    assert!(text(&second.stderr).contains("never overwritten"));
    assert_eq!(fs::read(&file)?, [written.as_slice(), b" "].concat());
    Ok(())
}

#[test]
fn consent_without_a_terminal_exits_non_zero_and_writes_nothing() -> TestResult {
    let w = World::new("notty", "main")?;
    w.with_rules()?;
    let out = w.run(&["autonomy", "consent"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("TTY"), "{}", text(&out.stderr));
    assert!(w.consent_file().is_none());
    Ok(())
}

#[test]
fn consent_in_a_linked_worktree_is_refused_and_writes_nothing() -> TestResult {
    let w = World::new("linked", "main")?;
    w.with_rules()?;
    let linked = w.root.join("linked");
    git(
        &w.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            linked.to_str().ok_or("utf8")?,
        ],
    )?;
    let (ok, screen) = w.pty(&linked, &["autonomy", "consent"], "", "")?;
    assert!(!ok, "{screen}");
    assert!(screen.contains("main checkout"), "{screen}");
    assert!(w.consent_file().is_none());
    Ok(())
}

#[test]
fn consent_in_the_main_checkout_shows_every_rule_and_stores_it_after_a_yes() -> TestResult {
    let w = World::new("consent", "main")?;
    w.with_rules()?;
    let (ok, screen) = w.pty(
        &w.repo,
        &["autonomy", "consent"],
        "Consent to autonomy level",
        "y",
    )?;
    assert!(ok, "{screen}");
    assert!(screen.contains("level: orchestrated"), "{screen}");
    assert!(screen.contains("integration branches: dev"), "{screen}");
    assert!(
        screen.contains(&format!("director checkout: {}", w.repo.display())),
        "{screen}"
    );
    let rules: serde_json::Value =
        serde_json::from_slice(&fs::read(w.repo.join(".navori/flight-rules.json"))?)?;
    for rule in rules["rules"].as_array().ok_or("rules")? {
        let id = rule["id"].as_str().ok_or("id")?;
        assert!(
            screen.contains(&format!("{id}:")),
            "rule {id} missing: {screen}"
        );
    }
    assert!(
        screen.contains("[director]") && screen.contains("[only the owner]"),
        "{screen}"
    );
    assert!(screen.contains("spec 0073 R3"), "{screen}");
    assert!(w.consent_file().is_some());
    let status = w.run(&["autonomy", "status"]);
    assert!(
        text(&status.stdout).contains("consent: valid"),
        "{}",
        text(&status.stdout)
    );
    assert!(text(&status.stdout).contains("effective orchestrated"));
    Ok(())
}

#[test]
fn consent_answered_no_writes_nothing() -> TestResult {
    let w = World::new("no", "main")?;
    w.with_rules()?;
    let (ok, screen) = w.pty(
        &w.repo,
        &["autonomy", "consent"],
        "Consent to autonomy level",
        "n",
    )?;
    assert!(ok, "answering no is an abort, not an error: {screen}");
    assert!(w.consent_file().is_none());
    Ok(())
}

#[test]
fn consent_rejects_the_remote_default_branch() -> TestResult {
    let w = World::new("default", "dev")?;
    w.with_rules()?;
    let (ok, screen) = w.pty(&w.repo, &["autonomy", "consent"], "", "")?;
    assert!(!ok, "{screen}");
    assert!(screen.contains("default branch"), "{screen}");
    assert!(w.consent_file().is_none());
    Ok(())
}

#[test]
fn consent_without_network_refuses_with_sin_conexion() -> TestResult {
    let w = World::new("offline", "")?;
    w.with_rules()?;
    let (ok, screen) = w.pty(&w.repo, &["autonomy", "consent"], "", "")?;
    assert!(!ok, "{screen}");
    assert!(screen.contains("Offline:"), "{screen}");
    assert!(w.consent_file().is_none());
    Ok(())
}

#[test]
fn consent_in_a_repo_without_origin_is_refused() -> TestResult {
    let w = World::new("noorigin", "main")?;
    w.with_rules()?;
    git(&w.repo, &["remote", "remove", "origin"])?;
    let (ok, screen) = w.pty(&w.repo, &["autonomy", "consent"], "", "")?;
    assert!(!ok, "{screen}");
    assert!(screen.contains("no origin"), "{screen}");
    assert!(w.consent_file().is_none());
    Ok(())
}

/// Stores a consent the way the command does, without a terminal.
fn store_consent(w: &World) -> TestResult {
    let prepared = consent::prepare(&w.repo).map_err(|e| e.to_string())?;
    prepared.commit(&w.home, "2026-12-04T00:00:00Z")?;
    Ok(())
}

/// Points `origin` at another bare repo: the remote no longer is the consented one.
fn change_remote(w: &World) -> TestResult {
    git(&w.root, &["init", "--bare", "-q", "other.git"])?;
    git(
        &w.repo,
        &[
            "remote",
            "set-url",
            "origin",
            w.root.join("other.git").to_str().ok_or("utf8")?,
        ],
    )
}

#[test]
fn status_keeps_the_consent_valid_when_the_rules_only_change_in_form() -> TestResult {
    let w = World::new("neutral", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let rules = w.repo.join(".navori/flight-rules.json");
    fs::write(&rules, [fs::read(&rules)?.as_slice(), b"\n"].concat())?;
    let out = w.run(&["autonomy", "status"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("consent: valid"), "{stdout}");
    assert!(stdout.contains("effective orchestrated"), "{stdout}");
    assert!(w.consent_file().is_some());
    Ok(())
}

#[test]
fn status_names_the_stale_component_and_deletes_the_consent() -> TestResult {
    let w = World::new("stale", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    change_remote(&w)?;
    let out = w.run(&["autonomy", "status"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("consent: stale (remote)"), "{stdout}");
    assert!(stdout.contains("effective off"), "{stdout}");
    assert!(w.consent_file().is_none(), "the stale consent was deleted");
    assert!(text(&w.run(&["autonomy", "status"]).stdout).contains("consent: missing"));
    Ok(())
}

#[test]
fn status_in_an_old_worktree_keeps_the_consent() -> TestResult {
    let w = World::new("oldworktree", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let linked = w.root.join("linked");
    let path = linked.to_str().ok_or("utf8")?;
    git(&w.repo, &["worktree", "add", "-q", "-b", "old", path])?;
    fs::write(linked.join("navori.config.json"), "{}")?;
    let out = w
        .command(BIN)
        .args(["autonomy", "status"])
        .current_dir(&linked)
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("not applied here (level)"), "{stdout}");
    assert!(w.consent_file().is_some(), "the shared consent is kept");
    assert!(text(&w.run(&["autonomy", "status"]).stdout).contains("consent: valid"));
    Ok(())
}

/// Issue #2144: `.navori/` is gitignored in real repos, so a linked worktree has no flight rules.
/// Running `status` there must not delete the owner's consent; absent rules are the empty set,
/// narrower than the consented ones, so the consent stays valid there too.
#[test]
fn status_in_a_worktree_without_flight_rules_keeps_the_consent() -> TestResult {
    let w = World::new("norules", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let linked = w.root.join("linked");
    let path = linked.to_str().ok_or("utf8")?;
    git(&w.repo, &["worktree", "add", "-q", "-b", "norules", path])?;
    fs::remove_file(linked.join(".navori/flight-rules.json"))?;
    let out = w
        .command(BIN)
        .args(["autonomy", "status"])
        .current_dir(&linked)
        .stdin(Stdio::null())
        .output()?;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("consent: valid"), "{stdout}");
    assert!(w.consent_file().is_some(), "the shared consent is kept");
    assert!(text(&w.run(&["autonomy", "status"]).stdout).contains("consent: valid"));
    Ok(())
}

#[test]
fn status_names_a_version_mismatch_and_keeps_the_file() -> TestResult {
    let w = World::new("version", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let file = w.consent_file().ok_or("consent")?;
    let kept = fs::read_to_string(&file)?;
    let marker = "\"navoriVersion\": \"";
    assert!(kept.contains(marker), "{kept}");
    fs::write(&file, kept.replace(marker, &format!("{marker}0.0.0-")))?;
    let out = w.run(&["autonomy", "status"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("not applied here (version)"), "{stdout}");
    assert!(stdout.contains("consented with navori 0.0.0-"), "{stdout}");
    assert!(file.exists());
    Ok(())
}

#[test]
fn revoke_needs_a_terminal_and_deletes_the_consent_and_the_legacy_file() -> TestResult {
    let w = World::new("revoke", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let file = w.consent_file().ok_or("consent")?;
    let legacy = file.with_file_name("consent.json");
    fs::write(&legacy, "{}")?;
    let out = w.run(&["autonomy", "revoke"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("interactive terminal"),
        "{}",
        text(&out.stderr)
    );
    assert!(file.exists(), "an agent's Bash cannot revoke");
    let (ok, screen) = w.pty(&w.repo, &["autonomy", "revoke"], "", "")?;
    assert!(ok, "{screen}");
    assert!(screen.contains("Consent deleted"), "{screen}");
    assert!(!file.exists());
    assert!(text(&w.run(&["autonomy", "status"]).stdout).contains("consent: missing"));
    Ok(())
}

#[test]
fn status_reports_a_failed_deletion_and_keeps_nothing_granted() -> TestResult {
    let w = World::new("faildelete", "main")?;
    w.with_rules()?;
    store_consent(&w)?;
    let file = w.consent_file().ok_or("consent")?;
    let dir = file.parent().ok_or("dir")?.to_path_buf();
    change_remote(&w)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500))?;
    let out = w.run(&["autonomy", "status"]);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    if file.exists() {
        // Not root: the deletion really failed.
        assert_eq!(out.status.code(), Some(1));
        assert!(
            text(&out.stderr).contains("cannot delete"),
            "{}",
            text(&out.stderr)
        );
        assert!(text(&out.stdout).contains("effective off"));
    }
    Ok(())
}

#[test]
fn status_with_an_invalid_key_fails_naming_it() -> TestResult {
    let w = World::new("invalid", "main")?;
    fs::write(
        w.repo.join("navori.config.json"),
        r#"{"autonomy":{"mode":"orchestrated","integrationBranches":["main"]}}"#,
    )?;
    let out = w.run(&["autonomy", "status"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("autonomy.integrationBranches[0]"),
        "{}",
        text(&out.stderr)
    );
    Ok(())
}

#[test]
fn status_without_the_key_is_off() -> TestResult {
    let w = World::new("nokey", "main")?;
    fs::write(w.repo.join("navori.config.json"), "{}")?;
    let out = w.run(&["autonomy", "status"]);
    assert!(out.status.success());
    assert!(
        text(&out.stdout).contains("effective off"),
        "{}",
        text(&out.stdout)
    );
    Ok(())
}

#[test]
fn autonomy_key_is_known_to_native_config_where_the_pinned_ts_warns() -> TestResult {
    let config = br#"{"name":"x","version":"1.0.0","harnessVersion":"0.12.2","engines":["claude"],"preset":"custom","language":"en","branchBase":"dev","gitignoreHarness":"off","commits":"conventional-es","autonomy":{"mode":"routine","integrationBranches":["dev"],"knownReds":[{"workflow":"CI","job":"j","issue":1,"expires":"2026-12-31"}]}}"#;
    let read = navori_core::config::read(config).map_err(|_| "config reads")?;
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let typo = config.to_vec();
    let typo = String::from_utf8(typo)?.replace("integrationBranches", "integrationBranchs");
    let read = navori_core::config::read(typo.as_bytes()).map_err(|_| "config reads")?;
    assert!(
        read.warnings
            .iter()
            .any(|w| w.contains("autonomy.integrationBranchs"))
    );
    Ok(())
}

// Divergence: autonomy-help-roots
#[test]
fn root_help_lists_the_autonomy_root_the_pinned_ts_does_not_have() -> TestResult {
    let w = World::new("help", "main")?;
    let out = w.run(&["--help"]);
    assert!(
        text(&out.stdout).contains("autonomy"),
        "{}",
        text(&out.stdout)
    );
    let group = w.run(&["autonomy", "--help"]);
    let stdout = text(&group.stdout);
    for sub in ["init", "consent", "revoke", "status"] {
        assert!(stdout.contains(sub), "{stdout}");
    }
    Ok(())
}

/// The log lines of the repo, parsed; empty when nothing was recorded.
fn log_lines(w: &World) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
    let root = w.home.join(".navori/autonomy");
    let mut lines = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path().join("consent-log.jsonl");
        if let Ok(body) = fs::read_to_string(path) {
            for line in body.lines() {
                lines.push(serde_json::from_str(line)?);
            }
        }
    }
    Ok(lines)
}

/// Spec 0082 R8: consent, revoke and a deletion each append one line, with no absolute path, and
/// `status --log` lists them.
#[test]
fn consent_revoke_and_a_deletion_each_append_one_log_line_that_status_log_lists() -> TestResult {
    let w = World::new("log", "main")?;
    w.with_rules()?;
    let empty = w.run(&["autonomy", "status", "--log"]);
    assert!(empty.status.success(), "{}", text(&empty.stderr));
    assert!(text(&empty.stdout).contains("no consent state changes recorded"));
    let (ok, screen) = w.pty(
        &w.repo,
        &["autonomy", "consent"],
        "Consent to autonomy level",
        "y",
    )?;
    assert!(ok, "{screen}");
    assert_eq!(log_lines(&w)?.len(), 1);
    let (ok, screen) = w.pty(&w.repo, &["autonomy", "revoke"], "", "")?;
    assert!(ok, "{screen}");
    assert_eq!(log_lines(&w)?.len(), 2);
    store_consent(&w)?;
    // Lowering the level in the main checkout deletes the consent: a third state change.
    let lowered = CONFIG.replace("\"mode\":\"orchestrated\"", "\"mode\":\"routine\"");
    fs::write(w.repo.join("navori.config.json"), lowered)?;
    let out = w.run(&["autonomy", "status"]);
    assert!(
        text(&out.stdout).contains("consent: stale (level)"),
        "{}",
        text(&out.stdout)
    );
    assert!(w.consent_file().is_none());
    let lines = log_lines(&w)?;
    let events: Vec<&str> = lines.iter().filter_map(|l| l["event"].as_str()).collect();
    assert_eq!(
        events,
        ["granted", "revoked", "granted", "deleted"],
        "{lines:?}"
    );
    assert_eq!(lines[3]["component"], "level");
    let home = w.home.to_string_lossy();
    for line in &lines {
        let body = line.to_string();
        assert!(
            !body.contains(home.as_ref()) && !body.contains("origin.git"),
            "{body}"
        );
        assert!(
            line["checkout"]
                .as_str()
                .is_some_and(|c| !c.starts_with('/'))
        );
    }
    let listed = w.run(&["autonomy", "status", "--log"]);
    assert!(listed.status.success(), "{}", text(&listed.stderr));
    let stdout = text(&listed.stdout);
    assert_eq!(stdout.lines().count(), 4, "{stdout}");
    assert!(stdout.contains("\"event\":\"deleted\""), "{stdout}");
    assert!(!stdout.contains(home.as_ref()), "{stdout}");
    Ok(())
}
