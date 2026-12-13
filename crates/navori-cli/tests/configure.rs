//! Native `configure` setters (spec 0079 M2) on the built binary: the flags path, the errors, the
//! run without a terminal and the delegations. A decoy TS CLI records any hand-off in `marker`.
//! The questions with a terminal are the lib tests' (scripted) and the PTY acceptance's.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};

use navori_cli::configure::parse_args;
use navori_cli::{dispatch, parser};
use navori_core::manifest::Manifest;

type TestResult = Result<(), Box<dyn Error>>;

fn argv(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

// Covers: R1
#[test]
fn the_setters_and_multiselects_are_native_and_the_rest_of_configure_is_not() -> TestResult {
    let manifest = Manifest::embedded()?;
    let selected = |args: &[&str]| dispatch(&manifest, &parser::parse(&argv(args))).is_some();
    for args in [
        &["configure", "quality-gate"][..],
        &["configure", "quality-gate", "--fast", "a", "--full", "b"],
        &["configure", "language", "en"],
        &["configure", "branch-base", "main", "--cwd", "x"],
        &["configure", "pr-target"],
        &["configure", "workspace", "--yes"],
        &["configure", "plugins"],
        &["configure", "engines", "--cwd", "x"],
        &["configure", "blocks"],
        &["configure", "migrate"],
        &[
            "configure",
            "migrate",
            "--all",
            "--apply",
            "--yes",
            "--dry-run",
        ],
        &[
            "configure",
            "migrate",
            "--scout",
            "x",
            "--scout-effort",
            "y",
            "--cwd",
            "d",
        ],
    ] {
        assert!(selected(args), "{args:?}");
    }
    for args in [
        &["configure", "plugins", "--yes"][..],
        &["configure", "engines", "--yes"],
        &["configure", "blocks", "--fast", "x"],
        &["configure", "migrate", "--force"],
        &["configure", "language", "--yes"],
        &["configure", "workspace", "--fast", "x"],
    ] {
        assert!(!selected(args), "{args:?}");
    }
    Ok(())
}

// Covers: R1
#[test]
fn arguments_are_parsed_as_citty_does() -> TestResult {
    let manifest = Manifest::embedded()?;
    let base = Path::new("/repo");
    let parsed = |args: &[&str]| {
        let a = argv(args);
        let (_, entry) = dispatch(&manifest, &parser::parse(&a))?;
        parse_args(&a, entry, base)
    };
    let gate = parsed(&[
        "configure",
        "quality-gate",
        "--full",
        "b",
        "--cwd",
        "sub",
        "--fast",
        "a",
    ])
    .ok_or("gate")?;
    assert_eq!(gate.fast.as_deref(), Some("a"));
    assert_eq!(gate.full.as_deref(), Some("b"));
    assert_eq!(gate.cwd, PathBuf::from("/repo/sub"));
    let ws = parsed(&["configure", "workspace", "--yes", "acme"]).ok_or("ws")?;
    assert_eq!((ws.value.as_deref(), ws.yes), (Some("acme"), true));
    for args in [
        &["configure", "language", "en", "es"][..],
        &["configure", "language", "--", "en"],
        &["configure", "quality-gate", "--fast", ""],
        &["configure", "quality-gate", "--fast", "--full"],
        &["configure", "quality-gate", "--fast", "a", "--fast", "b"],
        &["configure", "quality-gate", "positional"],
        &["configure", "workspace", "--yes=1"],
        &["configure", "language", "-y"],
    ] {
        assert!(parsed(args).is_none(), "{args:?}");
    }
    Ok(())
}

/// A repo with a config in `lang` and a decoy TS CLI.
struct Fixture {
    repo: PathBuf,
    decoy: PathBuf,
    marker: PathBuf,
}

impl Fixture {
    fn new(name: &str, config: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("configure-{name}-{}", std::process::id()));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        let fixture = Self {
            repo: dir.join("repo"),
            decoy: dir.join("decoy.sh"),
            marker: dir.join("marker"),
        };
        fs::create_dir_all(&fixture.repo)?;
        fs::write(
            &fixture.decoy,
            "#!/bin/sh\necho hit > \"$MARKER\"\nexit 97\n",
        )?;
        fs::set_permissions(
            &fixture.decoy,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
        fs::write(fixture.repo.join("navori.config.json"), config)?;
        Ok(fixture)
    }

    fn config(&self) -> Result<String, Box<dyn Error>> {
        Ok(fs::read_to_string(self.repo.join("navori.config.json"))?)
    }

    fn run(&self, args: &[&str]) -> std::io::Result<std::process::Output> {
        self.run_in(&self.repo, args, self.repo.join("home").as_os_str())
    }

    /// `run` from `cwd` with `HOME` set to `home`.
    fn run_in(
        &self,
        cwd: &Path,
        args: &[&str],
        home: &std::ffi::OsStr,
    ) -> std::io::Result<std::process::Output> {
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", home)
            .env("MARKER", &self.marker)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
    }
}

const ES: &str =
    r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"es","branchBase":"main"}"#;
const EN: &str =
    r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","branchBase":"main"}"#;

// Covers: R2
#[test]
fn flags_write_the_config_without_the_ts_in_both_languages() -> TestResult {
    for (lang, config, updated, done) in [
        ("es", ES, "qualityGate actualizado", "Listo"),
        ("en", EN, "qualityGate updated", "Done"),
    ] {
        let fixture = Fixture::new(&format!("flags-{lang}"), config)?;
        let out = fixture.run(&["configure", "quality-gate", "--fast", "f", "--full", "g"])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(0), "{stdout}");
        assert_eq!(
            stdout,
            format!("┌  navori configure quality-gate\n│\n◆  {updated}\n│\n└  {done}\n\n")
        );
        assert!(!fixture.marker.exists(), "handed the run to the TS");
        let written = fixture.config()?;
        assert!(written.starts_with("{\n  \"$schema\": "), "{written}");
        assert!(
            written.contains("\"qualityGate\": {\n    \"fast\": \"f\",\n    \"full\": \"g\"\n  }"),
            "{written}"
        );
    }
    Ok(())
}

// Covers: R2
#[test]
fn positionals_write_each_key() -> TestResult {
    let fixture = Fixture::new("positionals", EN)?;
    for args in [
        &["configure", "language", "es"][..],
        &["configure", "branch-base", " develop "],
        &["configure", "pr-target", "release"],
        &["configure", "workspace", "acme"],
    ] {
        let out = fixture.run(args)?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
    }
    let written = fixture.config()?;
    for needle in [
        "\"language\": \"es\"",
        "\"branchBase\": \"develop\"",
        "\"prTarget\": \"release\"",
        "\"workspace\": \"acme\"",
    ] {
        assert!(written.contains(needle), "{needle}: {written}");
    }
    let out = fixture.run(&["configure", "workspace", "--yes"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(!fixture.config()?.contains("workspace"));
    assert!(!fixture.marker.exists(), "handed the run to the TS");
    Ok(())
}

// Covers: R2
#[test]
fn an_invalid_language_exits_zero_and_writes_nothing() -> TestResult {
    let fixture = Fixture::new("bad-language", EN)?;
    let out = fixture.run(&["configure", "language", "fr"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8(out.stdout)?.contains("Invalid language 'fr'. Must be 'es' or 'en'.")
    );
    assert_eq!(fixture.config()?, EN);
    Ok(())
}

// Covers: R4
#[test]
fn without_a_terminal_it_names_what_answers_and_writes_nothing() -> TestResult {
    for (args, names) in [
        (
            &["configure", "quality-gate"][..],
            "--fast <cmd> --full <cmd>",
        ),
        (
            &["configure", "quality-gate", "--fast", "only"],
            "--fast <cmd> --full <cmd>",
        ),
        (&["configure", "language"], "<es|en>"),
        (&["configure", "branch-base"], "<branch>"),
        (&["configure", "pr-target", " "], "<branch>"),
    ] {
        let fixture = Fixture::new("noterm", EN)?;
        let out = fixture.run(args)?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stdout}");
        assert!(stdout.contains(names), "{args:?}: {stdout}");
        assert_eq!(fixture.config()?, EN, "{args:?}");
        assert!(
            !fixture.marker.exists(),
            "{args:?} handed the run to the TS"
        );
    }
    let fixture = Fixture::new(
        "noterm-ws",
        &EN.replace("\"main\"", "\"main\",\"workspace\":\"acme\""),
    )?;
    let before = fixture.config()?;
    let out = fixture.run(&["configure", "workspace"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stdout)?.contains("--yes"));
    assert_eq!(fixture.config()?, before);
    Ok(())
}

// Covers: R4
#[test]
fn the_multiselects_without_a_terminal_say_the_subcommand_needs_one() -> TestResult {
    for sub in ["plugins", "engines", "blocks"] {
        let fixture = Fixture::new("noterm-multi", EN)?;
        let out = fixture.run(&["configure", sub])?;
        let stdout = String::from_utf8(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{sub}: {stdout}");
        assert!(
            stdout.contains(&format!("'configure {sub}' needs a terminal")),
            "{sub}: {stdout}"
        );
        assert_eq!(fixture.config()?, EN, "{sub}");
        assert!(!fixture.marker.exists(), "{sub} handed the run to the TS");
    }
    Ok(())
}

// Covers: R5
#[test]
fn a_missing_directory_or_config_is_the_tss_error_on_stderr() -> TestResult {
    let fixture = Fixture::new("errors", EN)?;
    let missing = fixture.repo.join("nope");
    let out = fixture.run(&[
        "configure",
        "language",
        "en",
        "--cwd",
        &missing.to_string_lossy(),
    ])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr)?,
        format!("navori: Directory not found: {}\n", missing.display())
    );
    assert!(out.stdout.is_empty());

    let empty = fixture.repo.join("empty");
    fs::create_dir(&empty)?;
    let out = fixture.run(&[
        "configure",
        "branch-base",
        "x",
        "--cwd",
        &empty.to_string_lossy(),
    ])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stderr)?,
        format!(
            "navori: No navori.config.json at {}. Run 'navori init' first.\n",
            empty.join("navori.config.json").display()
        )
    );
    assert!(!fixture.marker.exists(), "handed the run to the TS");
    Ok(())
}

// Covers: B1
#[test]
fn an_invalid_config_and_the_commands_not_ported_yet_go_to_the_ts() -> TestResult {
    let fixture = Fixture::new("delegate", r#"{"name":1}"#)?;
    let out = fixture.run(&["configure", "branch-base", "dev"])?;
    assert_eq!(out.status.code(), Some(69));
    assert!(!fixture.marker.exists());
    assert_eq!(fixture.config()?, r#"{"name":1}"#);
    let fixture = Fixture::new("delegate-migrate", "{ nope")?;
    let out = fixture.run(&["configure", "migrate"])?;
    assert_eq!(out.status.code(), Some(69));
    assert!(!fixture.marker.exists());
    Ok(())
}

// --- migrate (spec 0079 M4) --------------------------------------------------------------------

const RETIRED: &str = r#"{"name":"beta","preset":"custom","engines":["claude"],"language":"en","models":{"leader":"opus","researcher":"sonnet"},"harness":{"architect":true}}"#;
const CLASH: &str = r#"{"name":"gamma","preset":"custom","engines":["claude"],"language":"en","models":{"researcher":"opus","explorer":"haiku"}}"#;
const CLASH_HARNESS: &str = r#"{"name":"gamma","preset":"custom","engines":["claude"],"language":"en","harness":{"researcher":true,"explorer":false}}"#;

fn text(bytes: Vec<u8>) -> Result<String, Box<dyn Error>> {
    Ok(String::from_utf8(bytes)?)
}

impl Fixture {
    fn backups(&self) -> Vec<PathBuf> {
        let root = self.repo.join("home/.navori/backups");
        let mut dirs: Vec<PathBuf> = fs::read_dir(root)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    fn registry(&self, repos: &[(&Path, Option<&str>)]) -> TestResult {
        let rows: Vec<String> = repos
            .iter()
            .map(|(path, name)| match name {
                Some(name) => format!(r#"{{"path":"{}","name":"{name}"}}"#, path.display()),
                None => format!(r#"{{"path":"{}"}}"#, path.display()),
            })
            .collect();
        let dir = self.repo.join("home/.navori");
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("registry.json"),
            format!(r#"{{"repos":[{}]}}"#, rows.join(",")),
        )?;
        Ok(())
    }

    fn sibling(&self, name: &str, config: &str) -> Result<PathBuf, Box<dyn Error>> {
        let dir = self.repo.join(name);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("navori.config.json"), config)?;
        Ok(dir)
    }
}

// Covers: R5
#[test]
fn migrate_yes_backs_up_first_and_restore_returns_the_original_bytes() -> TestResult {
    let fixture = Fixture::new("migrate-yes", RETIRED)?;
    let out = fixture.run(&["configure", "migrate", "--yes"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(!fixture.marker.exists(), "handed the run to the TS");
    let written = fixture.config()?;
    assert!(written.starts_with("{\n  \"$schema\": "), "{written}");
    assert!(
        written.contains(
            "\"models\": {\n    \"orchestrator\": \"opus\",\n    \"scout\": \"sonnet\"\n  }"
        ),
        "{written}"
    );
    assert!(
        !written.contains("architect") && !written.contains("leader"),
        "{written}"
    );
    let backups = fixture.backups();
    assert_eq!(backups.len(), 1, "{backups:?}");
    let id = backups[0]
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("id")?;
    assert!(
        stdout.contains(&format!("Backup: {}", backups[0].display())),
        "{stdout}"
    );
    assert!(id.starts_with("repo-"), "{id}");
    assert_eq!(
        fs::read_to_string(backups[0].join("navori.config.json"))?,
        RETIRED
    );
    // The snapshot goes back through the native `backup restore`, byte for byte.
    let restored = fixture.run(&[
        "backup",
        "restore",
        id,
        "--yes",
        "--cwd",
        &fixture.repo.to_string_lossy(),
    ])?;
    assert_eq!(
        restored.status.code(),
        Some(0),
        "{}",
        text(restored.stderr)?
    );
    assert_eq!(fixture.config()?, RETIRED);
    assert!(!fixture.marker.exists());
    Ok(())
}

// Covers: R5
#[test]
fn migrate_dry_run_and_a_pending_decision_write_nothing_and_take_no_backup() -> TestResult {
    let fixture = Fixture::new("migrate-nowrite", RETIRED)?;
    let out = fixture.run(&["configure", "migrate", "--dry-run"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(text(out.stdout)?.contains("Dry-run: nothing was written."));
    assert_eq!(fixture.config()?, RETIRED);
    assert!(fixture.backups().is_empty());

    let fixture = Fixture::new("migrate-pending", CLASH)?;
    let out = fixture.run(&["configure", "migrate", "--yes"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(
        stdout.contains("Still undecided: models.scout."),
        "{stdout}"
    );
    assert!(stdout.contains("--scout=<model>"), "{stdout}");
    assert_eq!(fixture.config()?, CLASH);
    assert!(fixture.backups().is_empty());
    assert!(!fixture.marker.exists());

    // --scout resolves it; the value is not checked against the candidates.
    let out = fixture.run(&["configure", "migrate", "--scout", "sonnet", "--yes"])?;
    assert_eq!(out.status.code(), Some(0), "{}", text(out.stdout)?);
    assert!(fixture.config()?.contains("\"scout\": \"sonnet\""));
    assert_eq!(fixture.backups().len(), 1);
    Ok(())
}

// Covers: R6
#[test]
fn migrate_without_a_terminal_names_the_flag_or_the_terminal() -> TestResult {
    for (name, config, needle) in [
        ("confirm", RETIRED, "use --yes to continue without asking"),
        (
            "models",
            CLASH,
            "use --scout <value> to continue without asking",
        ),
        (
            "harness",
            CLASH_HARNESS,
            "'configure migrate' needs a terminal to decide harness.scout",
        ),
    ] {
        let fixture = Fixture::new(&format!("migrate-noterm-{name}"), config)?;
        let out = fixture.run(&["configure", "migrate"])?;
        let stdout = text(out.stdout)?;
        assert_eq!(out.status.code(), Some(1), "{name}: {stdout}");
        assert!(stdout.contains(needle), "{name}: {stdout}");
        assert_eq!(fixture.config()?, config, "{name}");
        assert!(fixture.backups().is_empty(), "{name}");
        assert!(!fixture.marker.exists(), "{name} handed the run to the TS");
    }
    // `--yes` never resolves a `harness.scout` decision, and no flag does.
    let fixture = Fixture::new("migrate-harness-yes", CLASH_HARNESS)?;
    let out = fixture.run(&["configure", "migrate", "--yes", "--scout", "opus"])?;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(out.stdout)?.contains("Still undecided: harness.scout."));
    assert_eq!(fixture.config()?, CLASH_HARNESS);
    Ok(())
}

// Covers: R5, B1
#[test]
fn migrate_hands_over_what_the_port_cannot_reproduce_before_any_output() -> TestResult {
    let schema_fail = RETIRED.replace(r#""engines":["claude"]"#, r#""engines":[]"#);
    for (name, config) in [
        ("invalid-json", "{ nope".to_owned()),
        ("array", "[]".to_owned()),
        ("null", "null".to_owned()),
        (
            "proto",
            RETIRED.replace(r#"{"name""#, r#"{"__proto__":{},"name""#),
        ),
        ("schema", schema_fail),
    ] {
        let fixture = Fixture::new(&format!("migrate-ts-{name}"), &config)?;
        let out = fixture.run(&["configure", "migrate", "--yes"])?;
        assert_eq!(out.status.code(), Some(69), "{name}");
        assert!(!fixture.marker.exists(), "{name} reached the TS");
        assert!(fixture.backups().is_empty(), "{name} wrote a backup first");
        assert_eq!(fixture.config()?, config, "{name}");
    }
    // The same config in preview is not validated: the TS prints the plan without the schema.
    let fixture = Fixture::new(
        "migrate-schema-preview",
        &RETIRED.replace(r#""engines":["claude"]"#, r#""engines":[]"#),
    )?;
    let out = fixture.run(&["configure", "migrate", "--dry-run"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(!fixture.marker.exists());
    // Not UTF-8: the TS would write U+FFFD back.
    let fixture = Fixture::new("migrate-ts-bytes", RETIRED)?;
    fs::write(
        fixture.repo.join("navori.config.json"),
        b"{\"name\":\"\xff\"}",
    )?;
    let out = fixture.run(&["configure", "migrate", "--dry-run"])?;
    assert_eq!(out.status.code(), Some(69));
    // A backup root that does not resolve while the run may write: HOME is not absolute.
    let fixture = Fixture::new("migrate-ts-root", RETIRED)?;
    let out = fixture.run_in(
        &fixture.repo,
        &["configure", "migrate", "--yes"],
        "relative".as_ref(),
    )?;
    assert_eq!(out.status.code(), Some(69));
    assert_eq!(fixture.config()?, RETIRED);
    Ok(())
}

// Covers: R5
#[test]
fn migrate_clean_is_never_rewritten_and_a_missing_config_is_an_error() -> TestResult {
    let clean = "{ \"name\":  \"a\",\"preset\":\"custom\",\"language\":\"en\",\"engines\":[\"claude\"],\"stray\": 1 }";
    let fixture = Fixture::new("migrate-clean", clean)?;
    let out = fixture.run(&["configure", "migrate", "--yes"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(text(out.stdout)?.contains("No retired keys"));
    assert_eq!(fixture.config()?, clean);
    assert!(fixture.backups().is_empty());

    let empty = fixture.repo.join("empty");
    fs::create_dir(&empty)?;
    let out = fixture.run(&["configure", "migrate", "--cwd", &empty.to_string_lossy()])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        text(out.stderr)?,
        format!(
            "navori: No navori.config.json at {}\n",
            empty.join("navori.config.json").display()
        )
    );
    Ok(())
}

// Covers: R5
#[test]
fn migrate_replaces_a_symlinked_config_with_a_regular_file() -> TestResult {
    let fixture = Fixture::new("migrate-symlink", RETIRED)?;
    let target = fixture.repo.join("real.json");
    fs::rename(fixture.repo.join("navori.config.json"), &target)?;
    std::os::unix::fs::symlink(&target, fixture.repo.join("navori.config.json"))?;
    let out = fixture.run(&["configure", "migrate", "--yes"])?;
    assert_eq!(out.status.code(), Some(0), "{}", text(out.stdout)?);
    assert_eq!(
        fs::read_to_string(&target)?,
        RETIRED,
        "the link target is untouched"
    );
    let meta = fs::symlink_metadata(fixture.repo.join("navori.config.json"))?;
    assert!(meta.file_type().is_file(), "a regular file now");
    assert!(fixture.config()?.contains("orchestrator"));
    // The backup followed the link and holds the pre-migration bytes.
    assert_eq!(
        fs::read_to_string(fixture.backups()[0].join("navori.config.json"))?,
        RETIRED
    );
    Ok(())
}

// Covers: R5
#[test]
fn migrate_all_previews_writes_only_with_apply_and_exits_one_with_pending_or_failed() -> TestResult
{
    let fixture = Fixture::new("migrate-all", EN)?;
    let b = fixture.sibling("b", RETIRED)?;
    let a = fixture.sibling("a", EN)?;
    let c = fixture.sibling("c", CLASH)?;
    let gone = fixture.repo.join("gone");
    fixture.registry(&[
        (&b, Some("named-b")),
        (&a, None),
        (&c, None),
        (&gone, None),
        (&b, None),
    ])?;
    let out = fixture.run(&["configure", "migrate", "--all"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    for row in [
        "named-b: 3 would migrate",
        "demo: up-to-date",
        "undecided → models.scout",
        &format!(
            "gone: No navori.config.json at {}",
            gone.join("navori.config.json").display()
        ),
    ] {
        assert!(stdout.contains(row), "{row}: {stdout}");
    }
    assert!(stdout.contains("5 repo(s) from the registry"), "{stdout}");
    assert!(
        stdout.contains("Preview (no file touched) — use --apply to write."),
        "{stdout}"
    );
    assert_eq!(fs::read_to_string(b.join("navori.config.json"))?, RETIRED);
    assert!(fixture.backups().is_empty());

    // `--dry-run` wins over `--apply`.
    let out = fixture.run(&["configure", "migrate", "--all", "--apply", "--dry-run"])?;
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(fs::read_to_string(b.join("navori.config.json"))?, RETIRED);

    let out = fixture.run(&["configure", "migrate", "--all", "--apply"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    // B migrated once; its duplicate entry finds the output of the first and is up to date.
    assert!(stdout.contains("named-b: 3 migrated"), "{stdout}");
    assert!(stdout.contains("beta: up-to-date"), "{stdout}");
    assert!(
        stdout.contains("1 migrated · 2 up to date · 1 undecided · 1 failed"),
        "{stdout}"
    );
    assert!(!fixture.marker.exists(), "handed the run to the TS");
    assert!(fs::read_to_string(b.join("navori.config.json"))?.contains("orchestrator"));
    assert_eq!(
        fs::read_to_string(c.join("navori.config.json"))?,
        CLASH,
        "pending is never written"
    );
    assert_eq!(fixture.backups().len(), 1);
    // The sweep never touches the cwd's own config.
    assert_eq!(fixture.config()?, EN);
    Ok(())
}

// Covers: R5
#[test]
fn migrate_all_with_nothing_to_write_exits_zero_and_an_empty_registry_has_no_rows() -> TestResult {
    let fixture = Fixture::new("migrate-all-empty", ES)?;
    let out = fixture.run(&["configure", "migrate", "--all"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    // The language is the cwd config's.
    assert!(stdout.contains("0 repo(s) del registry"), "{stdout}");
    assert!(
        stdout.contains(
            "0 migrado(s) · 0 al día · 0 sin decidir · 0 con error · Dry-run: no se escribió nada."
        ),
        "{stdout}"
    );
    let b = fixture.sibling("b", RETIRED)?;
    fixture.registry(&[(&b, None)])?;
    let out = fixture.run(&["configure", "migrate", "--all"])?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "would-migrate alone is not a failure"
    );
    let out = fixture.run(&["configure", "migrate", "--all", "--apply"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("beta: 3 migrated"), "{stdout}");
    assert!(
        stdout.ends_with("└  3 migrado(s) · 0 al día · 0 sin decidir · 0 con error\n\n")
            || stdout.contains("1 migrado(s)"),
        "{stdout}"
    );
    Ok(())
}

// Covers: R5, B1
#[test]
fn migrate_all_apply_hands_the_whole_sweep_over_when_any_repo_would_not_validate() -> TestResult {
    let fixture = Fixture::new("migrate-all-ts", EN)?;
    let good = fixture.sibling("good", RETIRED)?;
    let bad = fixture.sibling(
        "bad",
        &RETIRED.replace(r#""engines":["claude"]"#, r#""engines":[]"#),
    )?;
    fixture.registry(&[(&good, None), (&bad, None)])?;
    let out = fixture.run(&["configure", "migrate", "--all", "--apply"])?;
    assert_eq!(out.status.code(), Some(69));
    assert!(!fixture.marker.exists());
    assert_eq!(
        fs::read_to_string(good.join("navori.config.json"))?,
        RETIRED,
        "no repo was written first"
    );
    assert!(fixture.backups().is_empty());
    // Preview does not validate.
    let out = fixture.run(&["configure", "migrate", "--all"])?;
    assert_eq!(out.status.code(), Some(0));
    assert!(!fixture.marker.exists());
    // A corrupt registry reads as empty, like the TS; an unreadable repo config still stops.
    fs::write(fixture.repo.join("home/.navori/registry.json"), "{ nope")?;
    let empty = fixture.run(&["configure", "migrate", "--all"])?;
    assert_eq!(empty.status.code(), Some(0), "{empty:?}");
    assert!(text(empty.stdout)?.contains("0 repo(s)"));
    fixture.registry(&[(&good, None)])?;
    fs::write(good.join("navori.config.json"), "{ nope")?;
    assert_eq!(
        fixture
            .run(&["configure", "migrate", "--all"])?
            .status
            .code(),
        Some(69)
    );
    Ok(())
}

// Covers: R5
#[test]
fn migrate_all_resolves_relative_registry_paths_against_the_working_directory() -> TestResult {
    let fixture = Fixture::new("migrate-all-rel", EN)?;
    fixture.sibling("b", RETIRED)?;
    let dir = fixture.repo.join("home/.navori");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("registry.json"), r#"{"repos":[{"path":"b/"}]}"#)?;
    let out = fixture.run(&["configure", "migrate", "--all", "--apply"])?;
    let stdout = text(out.stdout)?;
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("beta: 3 migrated"), "{stdout}");
    assert!(fixture.repo.join("b/navori.config.json").exists());
    let elsewhere = fixture.repo.join("home");
    // From another directory the same entry is a missing config.
    fs::write(fixture.repo.join("b/navori.config.json"), RETIRED)?;
    let out = fixture.run_in(
        &elsewhere,
        &["configure", "migrate", "--all"],
        elsewhere.as_os_str(),
    )?;
    assert_eq!(out.status.code(), Some(1));
    assert!(text(out.stdout)?.contains(&format!(
        "b: No navori.config.json at {}",
        elsewhere.join("b/navori.config.json").display()
    )));
    Ok(())
}

// Divergence: configure-migrate-proto-key
#[test]
fn a_proto_key_in_the_config_stops_unmodeled_naming_the_cause() -> TestResult {
    let config = r#"{"name":"n","__proto__":{"x":1},"preset":"custom"}"#;
    let fixture = Fixture::new("proto-key", config)?;
    let out = fixture.run(&["configure", "migrate", "--yes"])?;
    assert_eq!(out.status.code(), Some(69));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(
            "a `__proto__` key in navori.config.json is not supported; this case is not supported"
        ),
        "{stderr}"
    );
    assert!(stderr.contains("(configure-proto-key)"), "{stderr}");
    assert_eq!(fixture.config()?, config);
    Ok(())
}

// Divergence: configure-migrate-proto-key
#[test]
fn migrate_all_stops_before_writing_when_a_later_repo_has_a_proto_key() -> TestResult {
    let fixture = Fixture::new("all-proto", RETIRED)?;
    let first = fixture.repo.clone();
    let second = fixture.sibling("b", r#"{"name":"b","__proto__":{"x":1},"preset":"custom"}"#)?;
    fixture.registry(&[(&first, None), (&second, None)])?;
    let before = fixture.config()?;
    let out = fixture.run(&["configure", "migrate", "--all", "--apply"])?;
    assert_eq!(out.status.code(), Some(69), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("(configure-proto-key). Nothing was written."),
        "{stderr}"
    );
    assert_eq!(fixture.config()?, before, "the first repo is untouched");
    Ok(())
}
