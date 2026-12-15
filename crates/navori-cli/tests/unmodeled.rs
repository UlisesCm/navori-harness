//! Legacy-cut P4: the former delegation sites of gate, plan, handoff, doctor and receipt end in a
//! native stop that names its cause. Each case checks the exit code, the message shape and that the
//! working tree is byte-identical afterwards (an unmodeled stop writes nothing).
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::collections::BTreeMap;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

/// A scratch repo with a config and a few files, under cargo's per-target tmp dir.
fn repo(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("unmodeled-{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(dir.join("src"))?;
    fs::create_dir_all(dir.join(".navori/state/handoffs"))?;
    fs::write(dir.join("navori.config.json"), "{}\n")?;
    fs::write(dir.join("src/a.ts"), "export const a = 1;\n")?;
    fs::write(dir.join(".navori/state/handoffs/note.json"), "{\"x\":1}\n")?;
    Ok(dir)
}

/// Every file under `root`, relative path to bytes.
fn snapshot(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, Box<dyn Error>> {
    fn walk(
        dir: &Path,
        root: &Path,
        out: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<(), Box<dyn Error>> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, root, out)?;
            } else {
                out.insert(
                    path.strip_prefix(root)?.display().to_string(),
                    fs::read(&path)?,
                );
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

/// Runs the binary in `dir` with a decoy TS that would fail the test if it were reached.
fn run(dir: &Path, args: &[OsString], stdin: &[u8]) -> Result<Output, Box<dyn Error>> {
    let mut child = Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("stdin")?.write_all(stdin)?;
    Ok(child.wait_with_output()?)
}

fn words(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

/// `items` followed by one argument that is not UTF-8.
fn with_bad_utf8(items: &[&str]) -> Vec<OsString> {
    let mut args = words(items);
    args.push(OsString::from_vec(vec![b'f', 0xff, b'x']));
    args
}

/// One migrated command that stops unmodeled: exit 69, the cause in the message, nothing written.
fn assert_unmodeled(name: &str, args: &[OsString], command: &str, cause: &str) -> TestResult {
    let dir = repo(name)?;
    let before = snapshot(&dir)?;
    let out = run(&dir, args, b"")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(69), "{name}: {stderr}");
    assert!(
        stderr.starts_with(&format!(
            "navori: {command}: this case is not supported by navori "
        )),
        "{name}: {stderr}"
    );
    assert!(
        stderr.contains(&format!("({cause}). Nothing was written.")),
        "{name}: {stderr}"
    );
    assert!(stderr.contains("pin navori@0.13.1"), "{name}: {stderr}");
    assert!(
        stderr.contains("Report it: https://github.com/"),
        "{name}: {stderr}"
    );
    assert!(out.stdout.is_empty(), "{name}: stdout {:?}", out.stdout);
    assert_eq!(snapshot(&dir)?, before, "{name}: the tree changed");
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn doctor_text_stops_unmodeled() -> TestResult {
    assert_unmodeled("doctor", &words(&["doctor"]), "doctor", "doctor-text")
}

#[test]
fn gate_run_stops_unmodeled() -> TestResult {
    assert_unmodeled(
        "gate-fast",
        &words(&["gate", "fast", "--", "x"]),
        "gate fast",
        "gate-args",
    )
}

#[test]
fn gate_through_the_node_with_an_unadmitted_flag_is_unmodeled() -> TestResult {
    assert_unmodeled(
        "gate-foreign",
        &words(&["gate", "foreign", "--no-cwd"]),
        "gate foreign",
        "gate-foreign",
    )
}

#[test]
fn plan_verbs_stop_unmodeled() -> TestResult {
    for (verb, cause) in [
        ("classify", "plan-classify"),
        ("check", "plan-check"),
        ("render", "plan-render"),
        ("update", "plan-update"),
        ("escalation-reset", "plan-escalation-reset"),
        ("acknowledge", "plan-acknowledge"),
        ("resume", "plan-resume"),
    ] {
        assert_unmodeled(
            &format!("plan-{verb}"),
            &words(&["plan", verb, "feat", "--", "x"]),
            &format!("plan {verb}"),
            cause,
        )?;
    }
    assert_unmodeled(
        "plan-group",
        &words(&["plan", "--", "x"]),
        "plan",
        "plan-group",
    )
}

#[test]
fn handoff_verbs_stop_unmodeled() -> TestResult {
    for (verb, cause) in [
        ("check", "handoff-check"),
        ("render", "handoff-render"),
        ("log-review", "handoff-log-review"),
        ("attest", "handoff-attest"),
        ("prepare-parallel", "handoff-prepare-parallel"),
        ("begin-parallel", "handoff-begin-parallel"),
        ("complete-parallel", "handoff-complete-parallel"),
        ("finalize-parallel", "handoff-finalize-parallel"),
    ] {
        assert_unmodeled(
            &format!("handoff-{verb}"),
            &words(&["handoff", verb, "feat", "--", "x"]),
            &format!("handoff {verb}"),
            cause,
        )?;
    }
    assert_unmodeled(
        "handoff-group",
        &words(&["handoff", "--", "x"]),
        "handoff",
        "handoff-group",
    )
}

#[test]
fn receipt_commands_stop_unmodeled() -> TestResult {
    assert_unmodeled(
        "receipt",
        &words(&["receipt", "--", "x"]),
        "receipt",
        "receipt-usage",
    )?;
    for (args, command, cause) in [
        (
            with_bad_utf8(&["receipt", "sign"]),
            "receipt sign",
            "receipt-sign",
        ),
        (
            with_bad_utf8(&["receipt", "check"]),
            "receipt check",
            "receipt-sign",
        ),
        (
            with_bad_utf8(&["receipt", "ci"]),
            "receipt ci",
            "receipt-ci",
        ),
        (
            with_bad_utf8(&["receipt", "gate"]),
            "receipt gate",
            "receipt-gate",
        ),
        (
            with_bad_utf8(&["receipt", "review", "begin"]),
            "receipt review begin",
            "receipt-review",
        ),
    ] {
        assert_unmodeled(cause, &args, command, cause)?;
    }
    Ok(())
}

#[test]
fn a_gate_flag_before_the_kind_is_a_usage_refusal_with_exit_2() -> TestResult {
    let dir = repo("gate-usage")?;
    let before = snapshot(&dir)?;
    let out = run(&dir, &words(&["gate", "--cwd", "x"]), b"")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("expected the kind first"), "{stderr}");
    assert!(stderr.contains("(gate-usage)"), "{stderr}");
    assert!(
        !stderr.contains("Report it"),
        "a refusal is not a bug report: {stderr}"
    );
    assert_eq!(snapshot(&dir)?, before);
    Ok(())
}

#[test]
fn plan_gate_denies_with_exit_2_never_69() -> TestResult {
    let dir = repo("plan-gate")?;
    let before = snapshot(&dir)?;
    let out = run(&dir, &words(&["plan", "gate", "extra"]), b"{}")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("(plan-gate-args)"), "{stderr}");
    assert!(stderr.contains("blocked"), "{stderr}");
    assert_eq!(snapshot(&dir)?, before);
    Ok(())
}

#[test]
fn doctor_json_keeps_its_own_stop_codes() -> TestResult {
    // `--json` never goes through the text exit; a positional after `--` is ignored, as citty does.
    let dir = repo("doctor-json")?;
    let out = run(&dir, &words(&["doctor", "--json", "--", "x"]), b"")?;
    let plain = run(&dir, &words(&["doctor", "--json"]), b"")?;
    assert_eq!(out.status.code(), plain.status.code());
    assert_eq!(out.stdout, plain.stdout);
    assert_ne!(out.status.code(), Some(69));
    Ok(())
}

/// P5: the commands that used to hand a non-UTF-8 argument to the TS now stop with their cause.
#[test]
fn p5_commands_stop_unmodeled_on_an_argument_they_cannot_read() -> TestResult {
    let cases: &[(&[&str], &str, &str)] = &[
        (&["add"], "add", "add"),
        (&["adopt"], "adopt", "adopt"),
        (&["refresh"], "refresh", "refresh"),
        (&["update"], "update", "update"),
        (&["remove"], "remove", "remove"),
        (&["scan"], "scan", "scan"),
        (&["status"], "status", "status"),
        (&["preset", "init"], "preset init", "preset-init"),
        (&["spec", "check"], "spec check", "spec-check"),
        (&["spec", "classify"], "spec classify", "spec-classify"),
        (&["backup", "list"], "backup list", "backup-list"),
        (&["backup", "restore"], "backup restore", "backup-restore"),
        (&["backup", "prune"], "backup prune", "backup-prune"),
        (
            &["migrations", "list"],
            "migrations list",
            "migrations-list",
        ),
        (
            &["migrations", "restore"],
            "migrations restore",
            "migrations-restore",
        ),
        (&["dominio", "list"], "dominio list", "dominio-list"),
        (&["dominio", "show"], "dominio show", "dominio-show"),
        (&["dominio", "init"], "dominio init", "dominio-init"),
        (
            &["dominio", "reindex"],
            "dominio reindex",
            "dominio-reindex",
        ),
        (&["dominio", "doctor"], "dominio doctor", "dominio-doctor"),
        (
            &["configure", "language"],
            "configure language",
            "configure",
        ),
    ];
    for (verb, command, cause) in cases {
        assert_unmodeled(cause, &with_bad_utf8(verb), command, cause)?;
    }
    Ok(())
}

#[test]
fn p5_group_commands_stop_unmodeled() -> TestResult {
    for (verb, cause) in [
        ("spec", "spec-group"),
        ("backup", "backup-group"),
        ("migrations", "migrations-group"),
        ("dominio", "dominio-group"),
        ("preset", "preset-group"),
    ] {
        assert_unmodeled(cause, &words(&[verb, "--", "x"]), verb, cause)?;
    }
    Ok(())
}

#[test]
fn bare_configure_prints_citty_usage_and_exits_1() -> TestResult {
    let dir = repo("configure-usage")?;
    let before = snapshot(&dir)?;
    let out = run(&dir, &words(&["configure"]), b"")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(
        stdout.contains("COMMANDS") && stdout.contains("quality-gate"),
        "{stdout}"
    );
    assert_eq!(stderr, "No command specified.\n");
    assert_eq!(snapshot(&dir)?, before);
    Ok(())
}

/// An unknown flag and another spelling of a known one read as citty reads them: the command runs
/// natively as if the canonical argv had been typed, never through the TS.
#[test]
fn unknown_flags_and_other_spellings_run_the_canonical_argv_natively() -> TestResult {
    let dir = repo("spelling")?;
    for (typed, canonical) in [
        (&["status", "-x"][..], &["status"][..]),
        (&["status", "--bogus", "extra"], &["status"]),
        (&["refresh", "--yes=true"], &["refresh", "--yes"]),
        (&["refresh", "-y"], &["refresh", "--yes"]),
    ] {
        let typed_run = run(&dir, &words(typed), b"")?;
        let canonical_run = run(&dir, &words(canonical), b"")?;
        assert_eq!(
            typed_run.status.code(),
            canonical_run.status.code(),
            "{typed:?}"
        );
        assert_eq!(typed_run.stdout, canonical_run.stdout, "{typed:?}");
        assert_eq!(typed_run.stderr, canonical_run.stderr, "{typed:?}");
    }
    Ok(())
}

/// `--help` of a native command the manifest does not list it for is citty's usage, exit 0.
#[test]
fn help_of_the_older_native_commands_is_citty_usage() -> TestResult {
    let dir = repo("help-native")?;
    for (args, needle) in [
        (&["init", "--help"][..], "navori init [OPTIONS]"),
        (&["update", "-h"], "navori update [OPTIONS]"),
        (&["configure", "language", "--help"], "configure language"),
        (&["adopt", "--help"], "navori adopt [OPTIONS] <PATH>"),
    ] {
        let out = run(&dir, &words(args), b"")?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {stdout}");
        assert!(stdout.contains(needle), "{args:?}: {stdout}");
        assert!(out.stderr.is_empty());
    }
    Ok(())
}

/// `remove` of a retired plugin that left files behind is not modeled: it stops with exit 69 and
/// writes nothing. Pins the two TS cases (plain, and with `nativeHook`) that used to clean up the
/// seeded script and drop the config key.
#[test]
fn remove_of_a_retired_plugin_with_seeded_leftovers_is_unmodeled() -> TestResult {
    let configs = [
        r#"{"name":"demo","engines":["claude"],"preset":"custom","qualityGate":{"fast":"true","full":"true"},"plugins":{"cognitive":{"enabled":true}}}"#,
        r#"{"name":"demo","engines":["claude"],"preset":"custom","qualityGate":{"fast":"true","full":"true"},"plugins":{"cognitive":{"enabled":true,"nativeHook":true}}}"#,
    ];
    for (i, config) in configs.iter().enumerate() {
        let dir = repo(&format!("remove-retired-{i}"))?;
        fs::write(dir.join("navori.config.json"), config)?;
        fs::create_dir_all(dir.join(".claude/scripts"))?;
        fs::write(
            dir.join(".claude/scripts/check-cognitive.sh"),
            "#!/usr/bin/env bash\necho cognitive\n",
        )?;
        let before = snapshot(&dir)?;
        let mut args = words(&["remove", "cognitive", "--yes", "--cwd"]);
        args.push(dir.clone().into_os_string());
        let out = run(&dir, &args, b"")?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(69), "case {i}: {stderr}");
        assert!(
            stderr.starts_with("navori: remove: this case is not supported by navori "),
            "case {i}: {stderr}"
        );
        assert!(
            stderr.contains("(remove). Nothing was written."),
            "case {i}: {stderr}"
        );
        assert!(out.stdout.is_empty(), "case {i}: stdout {:?}", out.stdout);
        assert_eq!(snapshot(&dir)?, before, "case {i}: the tree changed");
        fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

#[test]
fn removing_engram_cancels_on_stdout_like_the_ts() -> TestResult {
    let dir = repo("remove-engram")?;
    let before = snapshot(&dir)?;
    let out = run(&dir, &words(&["remove", "engram"]), b"")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("navori remove engram"), "{stdout}");
    assert!(
        stdout.contains("engram es always-on con navori"),
        "{stdout}"
    );
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(snapshot(&dir)?, before);
    Ok(())
}

#[test]
fn init_with_an_unwritable_hook_path_is_refused_before_any_write() -> TestResult {
    let dir = repo("init-hook")?;
    // `.git` is a file (a linked worktree's pointer): the hook path is not a directory chain.
    fs::write(dir.join(".git"), "gitdir: /nonexistent\n")?;
    fs::write(
        dir.join("package.json"),
        "{\"name\":\"x\",\"version\":\"1.0.0\"}\n",
    )?;
    fs::remove_file(dir.join("navori.config.json"))?;
    let before = snapshot(&dir)?;
    let out = run(
        &dir,
        &words(&[
            "init",
            "--yes",
            "--full",
            "--cwd",
            dir.to_str().ok_or("path")?,
        ]),
        b"",
    )?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stderr}{stdout}");
    assert!(stderr.contains("(init-hook-target)"), "{stderr}{stdout}");
    assert_eq!(snapshot(&dir)?, before, "the refusal came after a write");
    Ok(())
}

/// P5 follow-up: valid input the TS answers is answered natively, never stopped.
#[test]
fn modeled_cases_answer_like_the_ts() -> TestResult {
    // `dominio inject --help` is the usage, exit 0.
    let dir = repo("modeled-inject")?;
    let out = run(&dir, &words(&["dominio", "inject", "--help"]), b"")?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("dominio inject"));

    // A flag that is not a non-negative integer is the TS's `p.cancel` on stdout, exit 1.
    let out = run(&dir, &words(&["backup", "list", "--limit", "abc"]), b"")?;
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("--limit must be a non-negative integer, got 'abc'")
    );

    // `preset init` over a config that is not JSON scaffolds first, then throws on the rewrite.
    let dir = repo("modeled-preset")?;
    fs::write(dir.join("navori.config.json"), "{")?;
    let out = run(&dir, &words(&["preset", "init", "x"]), b"")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("Invalid JSON in"), "{stderr}");
    assert!(dir.join(".navori/presets/x/x.json").is_file());
    Ok(())
}

/// `dominio list` with colour (`FORCE_COLOR`) is the TS's exact bytes: bold cyan brand, grey
/// borders, `\x1b[0m` around the title, cyan bullet and dim tags. Captured from the frozen TS.
#[test]
fn dominio_list_paints_like_the_ts_with_force_color() -> TestResult {
    let base = repo("dominio-color")?;
    let home = base.join("home");
    let workspace = home.join(".navori/workspaces/acme");
    fs::create_dir_all(workspace.join("dominio"))?;
    fs::create_dir_all(base.join("work"))?;
    fs::write(
        workspace.join("workspace.json"),
        format!(
            r#"{{"name":"acme","defaults":{{"language":"en"}},"repos":[{{"name":"repo","path":"{}"}}]}}"#,
            base.join("work").display()
        ),
    )?;
    fs::write(
        workspace.join("dominio/users.md"),
        "---\ntitle: Users\ntype: architecture\napplies-to: [api, web]\nstatus: canonical\n---\n# The user model\nbody\n",
    )?;
    let out = Command::new(BIN)
        .args(["dominio", "list", "--workspace", "acme"])
        .current_dir(base.join("work"))
        .env("HOME", &home)
        .env("FORCE_COLOR", "1")
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env_remove("NO_COLOR")
        .stdin(Stdio::null())
        .output()?;
    let expected = "\u{1b}[90m┌\u{1b}[39m  \u{1b}[1m\u{1b}[36mnavori\u{1b}[39m\u{1b}[22m \u{1b}[2mdominio list\u{1b}[22m\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[32m◇\u{1b}[39m  \u{1b}[0mDominio for 'acme' — 1 entry\u{1b}[0m \u{1b}[90m──────────────────╮\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m                                                 \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m    \u{1b}[36m·\u{1b}[39m Users \u{1b}[2m[users · api, web]\u{1b}[22m \u{1b}[2m— The user model\u{1b}[22m  \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m                                                 \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m├─────────────────────────────────────────────────╯\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[90m└\u{1b}[39m  \u{1b}[2mRead a full entry with 'navori dominio show <id>'.\u{1b}[22m\n\n";
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    assert_eq!(out.status.code(), Some(0));
    Ok(())
}

/// A scratch HOME with the workspace `acme` (one entry) and a repo that belongs to it.
fn dominio_world(name: &str) -> Result<(PathBuf, PathBuf, PathBuf), Box<dyn Error>> {
    let base = repo(name)?;
    let home = base.join("home");
    let work = base.join("work");
    let workspace = home.join(".navori/workspaces/acme");
    fs::create_dir_all(workspace.join("dominio"))?;
    fs::create_dir_all(&work)?;
    fs::write(
        workspace.join("workspace.json"),
        format!(
            r#"{{"name":"acme","defaults":{{"language":"en"}},"repos":[{{"name":"repo","path":"{}"}}]}}"#,
            work.display()
        ),
    )?;
    fs::write(
        workspace.join("dominio/users.md"),
        "---\ntitle: Users\ntype: architecture\napplies-to: [api, web]\nstatus: canonical\n---\n# The user model\nbody\n",
    )?;
    Ok((base, home, work))
}

fn dominio_run(
    home: &Path,
    work: &Path,
    args: &[&str],
    env: &[(&str, &str)],
) -> Result<Output, Box<dyn Error>> {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .current_dir(work)
        .env("HOME", home)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CI")
        .stdin(Stdio::null());
    for (key, value) in env {
        command.env(key, value);
    }
    Ok(command.output()?)
}

/// Every `dominio` subcommand answers colour, `TERM=linux` and the coloured cancels with the TS's
/// exact bytes (captured from the frozen TS).
#[test]
fn dominio_styles_and_glyphs_match_the_ts() -> TestResult {
    let (_base, home, work) = dominio_world("dominio-styles")?;
    // `TERM=linux`: clack's ASCII guides.
    let out = dominio_run(
        &home,
        &work,
        &["dominio", "list", "--workspace", "acme"],
        &[("TERM", "linux")],
    )?;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "T  navori dominio list\n|\no  Dominio for 'acme' — 1 entry ------------------+\n|                                                 |\n|    · Users [users · api, web] — The user model  |\n|                                                 |\n+-------------------------------------------------+\n|\n—  Read a full entry with 'navori dominio show <id>'.\n\n"
    );
    // A cancel is red and exits 1.
    let out = dominio_run(
        &home,
        &work,
        &["dominio", "show", "nope", "--workspace", "acme"],
        &[("FORCE_COLOR", "1")],
    )?;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "\u{1b}[90m└\u{1b}[39m  \u{1b}[31mNo entry 'nope' in the Dominio.\u{1b}[39m\n\n"
    );
    assert_eq!(out.status.code(), Some(1));
    // `reindex`: a green outro.
    let out = dominio_run(
        &home,
        &work,
        &["dominio", "reindex", "--workspace", "acme"],
        &[("FORCE_COLOR", "1")],
    )?;
    let index = home.join(".navori/workspaces/acme/dominio/DOMINIO.md");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!(
            "\u{1b}[90m┌\u{1b}[39m  \u{1b}[1m\u{1b}[36mnavori\u{1b}[39m\u{1b}[22m \u{1b}[2mdominio reindex\u{1b}[22m\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[90m└\u{1b}[39m  \u{1b}[32mIndex rebuilt (1 entry): {}\u{1b}[39m\n\n",
            index.display()
        )
    );
    // `doctor` with a finding: yellow bullet, dim id, yellow outro.
    fs::remove_file(&index)?;
    let out = dominio_run(
        &home,
        &work,
        &["dominio", "doctor", "--workspace", "acme"],
        &[("FORCE_COLOR", "1")],
    )?;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "\u{1b}[90m┌\u{1b}[39m  \u{1b}[1m\u{1b}[36mnavori\u{1b}[39m\u{1b}[22m \u{1b}[2mdominio doctor\u{1b}[22m\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[32m◇\u{1b}[39m  \u{1b}[0mDominio for 'acme'\u{1b}[0m \u{1b}[90m────────────────────────────────────────────╮\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m                                                                 \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m    \u{1b}[33m⇡\u{1b}[39m \u{1b}[2m[DOMINIO.md]\u{1b}[22m index missing — run `navori dominio reindex`  \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m                                                                 \u{1b}[90m│\u{1b}[39m\n\u{1b}[90m├─────────────────────────────────────────────────────────────────╯\u{1b}[39m\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[90m└\u{1b}[39m  \u{1b}[33m1 warning(s) — check the above\u{1b}[39m\n\n"
    );
    // No workspace for the directory: the cancel after the intro, in red.
    let outside = dominio_world("dominio-outside")?;
    let out = dominio_run(
        &outside.1,
        &outside.0,
        &["dominio", "list"],
        &[("FORCE_COLOR", "1")],
    )?;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "\u{1b}[90m┌\u{1b}[39m  \u{1b}[1m\u{1b}[36mnavori\u{1b}[39m\u{1b}[22m \u{1b}[2mdominio list\u{1b}[22m\n\u{1b}[90m└\u{1b}[39m  \u{1b}[31mEste directorio no pertenece a ningún workspace. Pasa --workspace <nombre> o corre desde un repo registrado.\u{1b}[39m\n\n"
    );
    Ok(())
}

/// A group node reached for a subcommand whose own manifest entry is missing stops with its cause.
#[test]
fn group_nodes_without_their_subcommand_entry_are_unmodeled() -> TestResult {
    use navori_cli::cause::CauseId;
    use navori_cli::{NativeCall, Outcome, autonomy, director};
    use navori_core::manifest::Manifest;

    let manifest = Manifest::parse(
        r#"{"schema":2,"commands":[{"path":["autonomy"]},{"path":["director"]},{"path":["director","queue"]}]}"#,
    )?;
    let call = |index: usize, argv: &[&str], run: fn(&NativeCall<'_>) -> Outcome| {
        let args = words(argv);
        run(&NativeCall {
            args: &args,
            entry: &manifest.commands[index],
        })
    };
    assert_eq!(
        call(0, &["autonomy", "status"], autonomy::run_group),
        Outcome::Unmodeled(CauseId::AutonomyGroup)
    );
    assert_eq!(
        call(1, &["director", "status"], director::run_group),
        Outcome::Unmodeled(CauseId::DirectorGroup)
    );
    assert_eq!(
        call(2, &["director", "queue", "add"], director::run_queue),
        Outcome::Unmodeled(CauseId::DirectorQueue)
    );
    Ok(())
}

/// `scan --yes` over a directory it cannot write to prints its summary and then fails with the
/// write error and exit 1, as the TS does; it is neither an unmodeled stop nor a panic.
#[test]
fn scan_yes_with_an_unwritable_config_prints_the_summary_then_the_write_error() -> TestResult {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = repo("scan-readonly")?;
    fs::write(
        dir.join("navori.config.json"),
        r#"{"name":"demo","preset":"custom","engines":["claude"],"monorepo":{"enabled":true,"tool":"pnpm","workspaces":[]},"plugins":{}}"#,
    )?;
    fs::write(
        dir.join("package.json"),
        r#"{"name":"demo","workspaces":["apps/*"]}"#,
    )?;
    fs::create_dir_all(dir.join("apps/admin"))?;
    fs::write(dir.join("apps/admin/package.json"), r#"{"name":"admin"}"#)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555))?;
    let out = run(&dir, &words(&["scan", "--yes"]), b"");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
    let out = out?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("apps/admin"), "{stdout}");
    assert!(stderr.starts_with("Error: Cannot write "), "{stderr}");
    assert!(stderr.contains("permission denied"), "{stderr}");
    Ok(())
}

/// The `plan` group and `plan resume` read what citty reads: a name found on `Object.prototype`
/// answers as the TS does, and a positional `resume` does not declare is ignored.
#[test]
fn plan_reads_prototype_keys_and_extra_positionals_like_citty() -> TestResult {
    let dir = repo("plan-citty")?;
    for (key, code, stderr) in [
        ("toString", 0, ""),
        ("constructor", 0, ""),
        (
            "valueOf",
            1,
            "TypeError: Cannot convert undefined or null to object\n",
        ),
    ] {
        let out = run(&dir, &words(&["plan", key]), b"")?;
        assert_eq!(out.status.code(), Some(code), "{key}");
        assert!(out.stdout.is_empty(), "{key}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), stderr, "{key}");
    }
    let out = run(&dir, &words(&["plan", "resume", "extra"]), b"")?;
    assert_ne!(out.status.code(), Some(69), "{out:?}");
    Ok(())
}

/// A home with one workspace whose repo is `repo`, optionally in the legacy `<name>.json` layout,
/// and a Dominio entry; returns the home.
fn dominio_home(repo: &Path, legacy: bool) -> Result<PathBuf, Box<dyn Error>> {
    let home = repo.join("home");
    let root = home.join(".navori/workspaces");
    fs::create_dir_all(&root)?;
    let manifest = format!(
        "{{\"name\":\"acme\",\"defaults\":{{\"language\":\"en\"}},\"repos\":[{{\"name\":\"r\",\"path\":{:?}}}]}}",
        repo.to_str().ok_or("path")?
    );
    if legacy {
        fs::write(root.join("acme.json"), &manifest)?;
    } else {
        fs::create_dir_all(root.join("acme"))?;
        fs::write(root.join("acme/workspace.json"), &manifest)?;
    }
    fs::create_dir_all(root.join("acme/dominio"))?;
    fs::write(
        root.join("acme/dominio/a.md"),
        "---\ntitle: \u{c1}rbol\n---\nbody\n",
    )?;
    fs::write(
        root.join("acme/dominio/b.md"),
        "---\ntitle: Zeta\n---\nbody\n",
    )?;
    Ok(home)
}

fn run_with_home(dir: &Path, home: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("NAVORI_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .output()?)
}

/// `dominio inject` ignores flags and positionals it does not declare (citty), and reads a legacy
/// workspace layout by migrating it first, as `listWorkspaces()` does.
#[test]
fn dominio_inject_ignores_undeclared_argv_and_migrates_the_legacy_layout() -> TestResult {
    let dir = repo("dominio-inject")?;
    let home = dominio_home(&dir, true)?;
    let plain = run_with_home(&dir, &home, &["dominio", "inject"])?;
    assert_eq!(plain.status.code(), Some(0), "{plain:?}");
    let text = String::from_utf8(plain.stdout)?;
    // Accented title sorts with its base letter, before `Zeta`.
    assert!(text.find("\u{c1}rbol") < text.find("Zeta"), "{text}");
    assert!(home.join(".navori/workspaces/acme/workspace.json").exists());
    assert!(!home.join(".navori/workspaces/acme.json").exists());
    let extra = run_with_home(&dir, &home, &["dominio", "inject", "--x", "extra"])?;
    assert_eq!(extra.status.code(), Some(0), "{extra:?}");
    assert_eq!(String::from_utf8(extra.stdout)?, text);
    Ok(())
}

/// `gate probe|foreign` ignore a long flag they do not declare, like citty.
#[test]
fn gate_probe_and_foreign_ignore_undeclared_flags() -> TestResult {
    let dir = repo("gate-flags")?;
    let home = dominio_home(&dir, true)?;
    for kind in ["probe", "foreign"] {
        let out = run_with_home(&dir, &home, &["gate", kind, "--force"])?;
        assert_ne!(out.status.code(), Some(69), "{kind}: {out:?}");
        assert_ne!(out.status.code(), Some(72), "{kind}: {out:?}");
    }
    Ok(())
}

/// `gate probe --full` (spec 0075) answers natively: with no green `full` recorded it misses with
/// exit 1 and its line, never the `gate` node's unmodeled stop (#2058).
#[test]
fn gate_probe_full_answers_natively() -> TestResult {
    let dir = repo("gate-probe-full")?;
    let home = dominio_home(&dir, true)?;
    let out = run_with_home(&dir, &home, &["gate", "probe", "--full"])?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "navori gate probe --full: no green full gate for the current tree\n"
    );
    Ok(())
}

/// A stop decided while planning leaves the tree byte-identical: the legacy layout is moved only
/// after everything that can stop has been read.
#[test]
fn a_dominio_inject_stop_leaves_the_legacy_layout_untouched() -> TestResult {
    let dir = repo("dominio-stop")?;
    let home = dominio_home(&dir, true)?;
    // A second workspace whose manifest is not UTF-8: the port cannot read it, so it stops.
    let bad = home.join(".navori/workspaces/bad");
    fs::create_dir_all(&bad)?;
    fs::write(bad.join("workspace.json"), [0xff, 0xfe, 0xfd])?;
    let before = snapshot(&dir)?;
    let out = run_with_home(&dir, &home, &["dominio", "inject"])?;
    assert_eq!(out.status.code(), Some(69), "{out:?}");
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("Nothing was written."),
        "{out:?}"
    );
    assert_eq!(snapshot(&dir)?, before, "a stop must not move anything");
    assert!(home.join(".navori/workspaces/acme.json").exists());
    Ok(())
}

/// `dominio inject` prints the usage on a help request anywhere, ignores every other flag, and
/// skips a workspace whose manifest is invalid JSON (the TS throws and the loop moves on).
#[test]
fn dominio_inject_reads_help_and_ignores_other_flags_and_invalid_manifests() -> TestResult {
    let dir = repo("dominio-flags")?;
    let home = dominio_home(&dir, false)?;
    let broken = home.join(".navori/workspaces/broken");
    fs::create_dir_all(&broken)?;
    fs::write(broken.join("workspace.json"), "{nope")?;
    let plain = run_with_home(&dir, &home, &["dominio", "inject"])?;
    assert_eq!(plain.status.code(), Some(0), "{plain:?}");
    let text = String::from_utf8(plain.stdout)?;
    assert!(text.contains("Zeta"), "{text}");
    for args in [
        &["dominio", "inject", "-x"][..],
        &["dominio", "inject", "--no-x"],
        &["dominio", "inject", "--", "extra"],
        &["dominio", "inject", "-x", "y", "--z=1"],
    ] {
        let out = run_with_home(&dir, &home, args)?;
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        assert_eq!(String::from_utf8(out.stdout)?, text, "{args:?}");
    }
    // After `--` a help flag is a positional: the inject runs.
    let after = run_with_home(&dir, &home, &["dominio", "inject", "--", "--help"])?;
    assert_eq!(after.status.code(), Some(0), "{after:?}");
    assert_eq!(String::from_utf8(after.stdout)?, text);
    for args in [
        &["dominio", "inject", "-h"][..],
        &["dominio", "inject", "--x", "--help"],
    ] {
        let out = run_with_home(&dir, &home, args)?;
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("USAGE"),
            "{args:?}"
        );
    }
    Ok(())
}

/// #2074: `scan`, `adopt`, `preset init`, `backup list|restore|prune` and `migrations list|restore`
/// answer natively under `FORCE_COLOR`, `CI` and `TERM=linux` (stdout a pipe): never exit 69, the
/// same clack text on every run but the ASCII guides `TERM=linux` draws.
#[test]
fn native_commands_ignore_force_color_ci_and_term_linux() -> TestResult {
    let base = repo("native-color")?;
    let home = base.join("home");
    let work = base.join("work");
    fs::create_dir_all(&home)?;
    fs::create_dir_all(&work)?;
    fs::create_dir_all(work.join(".claude"))?;
    fs::write(work.join(".claude/rules.md"), "# Rules\nBe kind.\n")?;
    let timestamp = "20990101-000000";
    let restore_backup = format!("backup restore {timestamp}");
    let restore_migrations = format!("migrations restore {timestamp}/repo");
    // (args, intro after the `navori ` brand, exit code)
    let cases: [(Vec<&str>, &str, i32); 8] = [
        (vec!["scan"], "scan", 1),
        (
            vec!["adopt", ".claude/rules.md"],
            "adopt .claude/rules.md",
            0,
        ),
        (vec!["preset", "init", "mine"], "preset init mine", 0),
        (vec!["backup", "list"], "backup list", 0),
        (
            vec!["backup", "restore", timestamp],
            restore_backup.as_str(),
            1,
        ),
        (vec!["backup", "prune"], "backup prune", 0),
        (vec!["migrations", "list"], "migrations list", 0),
        (
            vec!["migrations", "restore", timestamp, "repo"],
            restore_migrations.as_str(),
            1,
        ),
    ];
    let envs: [(&str, &str); 3] = [("FORCE_COLOR", "1"), ("CI", "true"), ("TERM", "linux")];
    for (args, intro, code) in &cases {
        let mut previous: Option<String> = None;
        for env in envs {
            // `preset init` scaffolds: each run starts without the previous one.
            let _ = fs::remove_dir_all(work.join(".navori"));
            let out = dominio_run(&home, &work, args, &[env])?;
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr);
            let label = format!("{args:?} with {env:?}: {stdout}{stderr}");
            assert_eq!(out.status.code(), Some(*code), "{label}");
            if env.0 == "TERM" {
                assert!(
                    stdout.starts_with(&format!("T  navori {intro}\n")),
                    "{label}"
                );
                assert!(!stdout.contains(['┌', '│', '└', '●', '◆', '▲']), "{label}");
            } else {
                assert!(
                    stdout.starts_with(&format!("┌  navori {intro}\n")),
                    "{label}"
                );
                assert!(!stdout.contains('\u{1b}'), "{label}");
                // `FORCE_COLOR` and `CI` print what a plain pipe prints.
                if let Some(first) = &previous {
                    assert_eq!(&stdout, first, "{label}");
                }
                previous = Some(stdout);
            }
        }
    }
    Ok(())
}
