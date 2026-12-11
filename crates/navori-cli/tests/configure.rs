//! Native `configure` setters (spec 0079 M2) on the built binary: the flags path, the errors, the
//! run without a terminal and the delegations. A decoy TS CLI records any hand-off in `marker`.
//! The questions with a terminal are the lib tests' (scripted) and the PTY acceptance's.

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
    ] {
        assert!(selected(args), "{args:?}");
    }
    for args in [
        &["configure"][..],
        &["configure", "plugins", "--yes"],
        &["configure", "engines", "--yes"],
        &["configure", "blocks", "--fast", "x"],
        &["configure", "migrate"],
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
        Process::new(env!("CARGO_BIN_EXE_navori-rust"))
            .args(args)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.repo.join("home"))
            .env("NAVORI_TS_CLI", &self.decoy)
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
    assert_eq!(out.status.code(), Some(97));
    assert!(fixture.marker.exists());
    assert_eq!(fixture.config()?, r#"{"name":1}"#);
    fs::remove_file(&fixture.marker)?;
    let fixture = Fixture::new("delegate-migrate", EN)?;
    let out = fixture.run(&["configure", "migrate"])?;
    assert_eq!(out.status.code(), Some(97));
    assert!(fixture.marker.exists());
    Ok(())
}
