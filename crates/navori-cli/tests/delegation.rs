//! Delegation to the TS CLI (D3): pass-through, 69/70, resolution order and R7 by construction.
//! The "TS CLI" is a stub script, so nothing here depends on node or on a built `dist/`.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use navori_cli::delegate::{self, Locations, NoTs, VersionSource};
use navori_cli::parser::Invocation;
use navori_cli::{NATIVE, NativeCall, Outcome, dispatch};
use navori_core::manifest::Manifest;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");

type TestResult = Result<(), Box<dyn Error>>;

mod support;
use support::install_executable;

/// A fresh scratch directory under cargo's per-target tmp dir.
fn scratch(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn script(path: &Path, body: &str) -> Result<(), Box<dyn Error>> {
    install_executable(path, &format!("#!/bin/sh\n{body}\n"), 0o755)
}

/// Stub TS CLI: records argv, cwd, pid, env and stdin into `$OUT`, then exits 42.
const RECORDER: &str = r#"{
  echo "argc:$#"
  for a in "$@"; do echo "arg:$a"; done
  echo "cwd:$(pwd -P)"
  echo "pid:$$"
  echo "delegated:$NAVORI_DELEGATED"
  echo "marker:$MARKER"
  echo "stdin:$(cat)"
} > "$OUT"
exit 42"#;

fn run_with_stdin(command: &mut Command, stdin: &str) -> Result<Output, Box<dyn Error>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin pipe")?
        .write_all(stdin.as_bytes())?;
    Ok(child.wait_with_output()?)
}

fn line<'a>(record: &'a str, key: &str) -> Option<&'a str> {
    record
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
}

fn manifest(json: &str) -> Result<Manifest, Box<dyn Error>> {
    Ok(Manifest::parse(json)?)
}

// Covers: R5
#[test]
fn argv_stdin_cwd_env_and_exit_code_pass_through() -> TestResult {
    let dir = scratch("passthrough")?;
    let ts = dir.join("ts.sh");
    script(&ts, RECORDER)?;
    let out_file = dir.join("record.txt");
    let cwd = dir.join("work");
    fs::create_dir(&cwd)?;

    let output = run_with_stdin(
        Command::new(BIN)
            .current_dir(&cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("NAVORI_TS_CLI", &ts)
            .env("OUT", &out_file)
            .env("MARKER", "kept as is")
            .args(["render", "--engine=claude", "two words", "--no-color"]),
        "piped input\n",
    )?;

    assert_eq!(output.status.code(), Some(42));
    let record = fs::read_to_string(&out_file)?;
    assert_eq!(line(&record, "argc"), Some("4"));
    assert!(record.contains("arg:render\n"));
    assert!(record.contains("arg:--engine=claude\n"));
    assert!(record.contains("arg:two words\n"));
    assert!(record.contains("arg:--no-color\n"));
    assert_eq!(line(&record, "stdin"), Some("piped input"));
    assert_eq!(line(&record, "marker"), Some("kept as is"));
    assert_eq!(
        line(&record, "cwd").map(PathBuf::from),
        Some(cwd.canonicalize()?)
    );
    // `exec` keeps the pid, and the token is that pid.
    assert_eq!(line(&record, "delegated"), line(&record, "pid"));
    Ok(())
}

// Covers: R5
#[test]
fn a_js_target_runs_through_node_and_warns_once_on_version_mismatch() -> TestResult {
    let dir = scratch("node")?;
    let pkg = dir.join("pkg");
    fs::create_dir_all(pkg.join("dist"))?;
    fs::write(pkg.join("dist/index.js"), "// stub")?;
    fs::write(
        pkg.join("package.json"),
        r#"{"name":"navori","version":"9.9.9"}"#,
    )?;
    let bin = dir.join("bin");
    fs::create_dir(&bin)?;
    let out_file = dir.join("node-args.txt");
    script(&bin.join("node"), r#"printf '%s\n' "$@" > "$OUT"; exit 7"#)?;

    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", &bin)
        .env("NAVORI_TS_CLI", pkg.join("dist/index.js"))
        .env("OUT", &out_file)
        .args(["tools", "rust-shadow"])
        .output()?;

    assert_eq!(output.status.code(), Some(7));
    let node_args = fs::read_to_string(&out_file)?;
    assert_eq!(
        node_args,
        format!(
            "{}\ntools\nrust-shadow\n",
            pkg.join("dist/index.js").display()
        )
    );
    let stderr = String::from_utf8(output.stderr)?;
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.contains("9.9.9") && stderr.contains(navori_core::VERSION));
    assert!(stderr.contains(&pkg.join("dist/index.js").display().to_string()));
    Ok(())
}

// Covers: R6
#[test]
fn without_ts_it_exits_69_and_launches_no_process() -> TestResult {
    let dir = scratch("no-ts")?;
    let marker = dir.join("launched");
    let bin = dir.join("bin");
    fs::create_dir(&bin)?;
    // Anything launched would leave this marker behind: a `navori` in PATH is what resolution
    // would run if it ever fell through to it.
    script(
        &bin.join("navori"),
        &format!("/usr/bin/touch {}", marker.display()),
    )?;

    // Nothing resolvable at all.
    let nothing = Locations {
        ts_cli: Some(dir.join("missing.js").into_os_string()),
        checkout_dist: dir.join("no/dist/index.js"),
        path: Some(dir.join("empty").into_os_string()),
        self_exe: None,
    };
    let NoTs { message } = delegate::plan(&nothing, "render")
        .err()
        .ok_or("resolved?")?;
    assert!(message.contains("`render`"), "{message}");
    assert!(message.contains("NAVORI_TS_CLI="), "{message}");
    assert!(message.contains("no/dist/index.js"), "{message}");
    assert!(message.contains("navori in PATH"), "{message}");

    // A `.js` target but no `node` in PATH: the cause names the missing node.
    let js = dir.join("index.js");
    fs::write(&js, "// stub")?;
    let no_node = Locations {
        ts_cli: Some(js.clone().into_os_string()),
        path: Some(bin.clone().into_os_string()),
        ..nothing
    };
    let NoTs { message } = delegate::plan(&no_node, "sync").err().ok_or("resolved?")?;
    assert!(message.contains("`node` is not in PATH"), "{message}");
    assert!(message.contains("`sync`"), "{message}");

    // Same through the binary (whatever `dist/` the checkout has, there is no `node`): exit 69,
    // message on stderr.
    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", dir.join("empty"))
        .env("NAVORI_TS_CLI", dir.join("missing.js"))
        .arg("nonexistent-subcommand")
        .output()?;
    assert_eq!(output.status.code(), Some(69));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr)?;
    assert!(stderr.contains("`nonexistent-subcommand`"), "{stderr}");
    assert!(stderr.contains("NAVORI_TS_CLI="), "{stderr}");
    assert!(!marker.exists(), "a process was launched");
    Ok(())
}

// Covers: R5, R6
#[test]
fn resolution_order_is_env_then_checkout_then_path_without_itself() -> TestResult {
    let dir = scratch("order")?;
    let bin = dir.join("bin");
    let other = dir.join("other");
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(&other)?;
    let me = Path::new(BIN).canonicalize()?;
    // A `navori` that is this very binary (through a symlink) precedes the real one in PATH.
    symlink(&me, bin.join("navori"))?;
    script(&other.join("navori"), "echo 0.0.1")?;
    let path = std::env::join_paths([&bin, &other])?;

    let env_js = dir.join("env.js");
    let dist = dir.join("dist.js");
    fs::write(&env_js, "")?;
    fs::write(&dist, "")?;
    let mut locations = Locations {
        ts_cli: Some(env_js.clone().into_os_string()),
        checkout_dist: dist.clone(),
        path: Some(path.clone()),
        self_exe: Some(me),
    };
    // The node lookup needs a `node`.
    script(&other.join("node"), "exit 0")?;

    assert_eq!(
        delegate::plan(&locations, "x").ok().map(|p| p.target),
        Some(env_js)
    );
    locations.ts_cli = None;
    assert_eq!(
        delegate::plan(&locations, "x").ok().map(|p| p.target),
        Some(dist)
    );
    locations.checkout_dist = dir.join("absent.js");
    let plan = delegate::plan(&locations, "x").ok().ok_or("no plan")?;
    assert_eq!(plan.target, other.join("navori"));
    assert_eq!(plan.version, VersionSource::Probe(other.join("navori")));
    assert_eq!(
        delegate::version_notice(&plan, navori_core::VERSION).map(|n| n.contains("0.0.1")),
        Some(true)
    );

    // Only itself in PATH: nothing to delegate to.
    locations.path = Some(bin.into_os_string());
    let NoTs { message } = delegate::plan(&locations, "x").err().ok_or("resolved?")?;
    assert!(message.contains("excluded"), "{message}");
    Ok(())
}

// Covers: R22
#[test]
fn an_installed_package_delegates_to_its_frozen_ts_after_the_env_override() -> TestResult {
    let dir = scratch("packaged")?;
    // The npm layout: `<package>/bin/navori` is the binary, reached through `.bin/navori`.
    let package = dir.join("node_modules").join("navori");
    let legacy = package.join("legacy").join("dist").join("index.js");
    fs::create_dir_all(package.join("bin"))?;
    fs::create_dir_all(legacy.parent().ok_or("no parent")?)?;
    fs::write(&legacy, "")?;
    let exe = package.join("bin").join("navori");
    fs::copy(BIN, &exe)?;
    let dot_bin = dir.join("node_modules").join(".bin");
    fs::create_dir_all(&dot_bin)?;
    symlink(&exe, dot_bin.join("navori"))?;
    let other = dir.join("other");
    fs::create_dir_all(&other)?;
    script(&other.join("node"), "exit 0")?;
    script(&other.join("navori"), "echo 0.0.1")?;
    let dist = dir.join("dist.js");
    fs::write(&dist, "")?;

    let mut locations = Locations {
        ts_cli: None,
        checkout_dist: dist.clone(),
        path: Some(other.into_os_string()),
        self_exe: Some(dot_bin.join("navori")),
    };
    let plan = delegate::plan(&locations, "x").ok().ok_or("no plan")?;
    assert_eq!(plan.target, legacy.canonicalize()?);
    // Older on purpose: no version notice on every delegated command.
    assert_eq!(plan.version, VersionSource::Unknown);
    assert_eq!(delegate::version_notice(&plan, navori_core::VERSION), None);

    // The env override still wins; without the frozen TS, the checkout's `dist/` follows.
    let env_js = dir.join("env.js");
    fs::write(&env_js, "")?;
    locations.ts_cli = Some(env_js.clone().into_os_string());
    assert_eq!(
        delegate::plan(&locations, "x").ok().map(|p| p.target),
        Some(env_js)
    );
    locations.ts_cli = None;
    fs::remove_file(&legacy)?;
    assert_eq!(
        delegate::plan(&locations, "x").ok().map(|p| p.target),
        Some(dist)
    );
    Ok(())
}

// Covers: R7
#[test]
fn the_loop_exits_70_only_for_its_own_pid() -> TestResult {
    assert!(delegate::is_loop(Some(std::ffi::OsStr::new("123")), 123));
    assert!(!delegate::is_loop(Some(std::ffi::OsStr::new("124")), 123));
    assert!(!delegate::is_loop(Some(std::ffi::OsStr::new("abc")), 123));
    assert!(!delegate::is_loop(None, 123));

    let dir = scratch("loop")?;
    // A "TS CLI" that `exec`s navori-rust again: same pid, so the token is its own pid.
    let again = dir.join("again.sh");
    script(&again, &format!("exec {BIN:?} \"$@\""))?;
    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("NAVORI_TS_CLI", &again)
        .args(["render", "--no-such-flag"])
        .output()?;
    assert_eq!(output.status.code(), Some(70));
    assert!(String::from_utf8(output.stderr)?.contains("delegation loop"));

    // A legitimate descendant (runs navori-rust as a child, so another pid) is delegated.
    let out_file = dir.join("record.txt");
    let recorder = dir.join("recorder.sh");
    script(&recorder, RECORDER)?;
    let child = dir.join("child.sh");
    script(
        &child,
        &format!("NAVORI_TS_CLI={recorder:?} {BIN:?} \"$@\"; exit $?"),
    )?;
    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("OUT", &out_file)
        .env("NAVORI_TS_CLI", &child)
        .args(["render", "--no-such-flag"])
        .output()?;
    assert_eq!(output.status.code(), Some(42));
    let record = fs::read_to_string(&out_file)?;
    assert_eq!(line(&record, "delegated"), line(&record, "pid"));
    Ok(())
}

fn invocation(path: &[&str], flags: &[&str]) -> Invocation {
    Invocation {
        path: path.iter().map(|p| (*p).to_owned()).collect(),
        flags: flags
            .iter()
            .map(|f| (*f).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

// Covers: R7
#[test]
fn every_implementation_without_a_manifest_entry_is_delegated() -> TestResult {
    let embedded = Manifest::embedded()?;
    let empty = manifest(r#"{"schema":2,"commands":[]}"#)?;
    assert!(!NATIVE.is_empty());
    for native in NATIVE {
        let entry = embedded.commands.iter().find(|c| {
            native
                .path
                .iter()
                .copied()
                .eq(c.path.iter().map(String::as_str))
        });
        let listed = entry.is_some();
        // An entry with `requires` is selected only with one of its alternatives.
        let required: Vec<&str> = entry
            .and_then(|c| c.requires.as_ref())
            .and_then(|alternatives| alternatives.first())
            .map(|flags| flags.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let inv = invocation(native.path, &required);
        // Listed: native. Unlisted (an implementation still in progress): delegated.
        assert_eq!(
            dispatch(&embedded, &inv).is_some(),
            listed,
            "{:?}",
            native.path
        );
        assert!(dispatch(&empty, &inv).is_none(), "{:?}", native.path);
        // One bare entry per path: paths with several `requires` entries would be duplicates.
        let mut others: Vec<String> = embedded
            .commands
            .iter()
            .filter(|c| c.path != native.path)
            .map(|c| format!(r#"{{"path":{:?}}}"#, c.path))
            .collect();
        others.dedup();
        let without = manifest(&format!(
            r#"{{"schema":2,"commands":[{}]}}"#,
            others.join(",")
        ))?;
        // An ancestor entry may still select it by prefix (`spec` for `spec check`): the
        // ancestor's implementation must then hand it to the TS before any output.
        if let Some((ancestor, entry)) = dispatch(&without, &inv) {
            assert!(
                ancestor.path.len() < native.path.len() && native.path.starts_with(ancestor.path),
                "{:?} selected by {:?}",
                native.path,
                ancestor.path
            );
            let argv: Vec<OsString> = native.path.iter().map(OsString::from).collect();
            let call = NativeCall { args: &argv, entry };
            // Never answered natively: it stops (an unmodeled cause or a refusal) or delegates.
            assert!(
                !matches!((ancestor.run)(&call), Outcome::Exit(_)),
                "{:?}",
                native.path
            );
        }
    }
    // Every manifest entry has an implementation, otherwise it would silently delegate.
    for entry in &embedded.commands {
        assert!(
            NATIVE.iter().any(|n| n
                .path
                .iter()
                .copied()
                .eq(entry.path.iter().map(String::as_str))),
            "manifest entry {:?} has no native implementation",
            entry.path
        );
    }
    // A listed command with a flag outside its list is delegated.
    assert!(dispatch(&embedded, &invocation(&["--version"], &["json"])).is_none());
    assert!(dispatch(&embedded, &invocation(&["render"], &["no-such-flag"])).is_none());
    Ok(())
}

// Covers: R7
/// `master` is native end to end (spec 0063, `tests/master.rs`): this REVERSES the earlier
/// assertion that `master` left the binary for good (#1503) and delegated to the TS. The group is
/// answered before the manifest, so its rows exist only for the cutover check, and the retired v1
/// subcommands have no row of their own.
#[test]
fn master_is_listed_for_its_six_leaves_and_not_for_the_retired_subcommands() -> TestResult {
    let embedded = Manifest::embedded()?;
    for leaf in ["init", "migrate", "check", "accept", "reject", "status"] {
        let path = ["master", leaf];
        assert!(
            NATIVE.iter().any(|native| native.path == path.as_slice()),
            "{path:?} must be a native row"
        );
    }
    assert!(NATIVE.iter().any(|native| native.path == ["master"]));
    for retired in ["close", "template", "delivery-slice", "nope"] {
        let path = ["master", retired];
        assert!(
            NATIVE.iter().all(|native| native.path != path.as_slice()),
            "master {retired} must not be a native row"
        );
        let selected = dispatch(&embedded, &invocation(&path, &[]));
        assert!(
            selected.is_none_or(|(native, _)| native.path == ["master"]),
            "{path:?}"
        );
    }
    Ok(())
}

// Covers: R20
/// `codex` is answered by the binary before the manifest (`tests/codex.rs`: no argv of the group
/// reaches the TS). Its rows exist so the cutover check sees `trust` and `approval` as ported;
/// each row's runner only delegates, so a row selected by mistake would still be caught there.
/// The three retired subcommands have no row of their own.
#[test]
fn codex_is_listed_for_trust_and_approval_and_not_for_the_retired_subcommands() -> TestResult {
    let embedded = Manifest::embedded()?;
    for path in [
        vec!["codex"],
        vec!["codex", "trust"],
        vec!["codex", "approval"],
    ] {
        assert!(
            NATIVE.iter().any(|native| native.path == path.as_slice()),
            "{path:?} must be a native row"
        );
    }
    for retired in ["evaluation", "profile", "integration", "nope"] {
        let path = ["codex", retired];
        assert!(
            NATIVE.iter().all(|native| native.path != path.as_slice()),
            "codex {retired} must not be a native row"
        );
        let selected = dispatch(&embedded, &invocation(&path, &[]));
        assert!(
            selected.is_none_or(|(native, _)| native.path == ["codex"]),
            "{path:?}"
        );
    }
    Ok(())
}

#[test]
fn unlisted_commands_reach_the_ts_cli_not_a_native_stub() -> TestResult {
    let dir = scratch("unlisted")?;
    let ts = dir.join("ts.sh");
    script(&ts, "exit 5")?;
    let output = Command::new(BIN)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("NAVORI_TS_CLI", &ts)
        .args(["--version", "extra"])
        .output()?;
    assert_eq!(output.status.code(), Some(5));
    Ok(())
}

/// The `navori audit` argv the hooks (and their Rust equivalents) emit, verbatim:
/// audit-log.sh:162, audit-arm.sh:39, audit-mode-trigger.sh:87, subagent-stop-handoff.sh:129.
const HOOK_AUDIT_ARGVS: &[&[&str]] = &[
    &[
        "audit",
        "--record-metadata",
        "--host",
        "claude",
        "--root-session",
        "sess-1",
        "--repo",
        "my-repo",
        "--root",
        "/tmp/audits",
    ],
    &[
        "audit",
        "--consume-arm",
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work dir",
        "--host",
        "codex",
        "--root",
        "/tmp/audits",
    ],
    &[
        "audit",
        "--start",
        "sess-1",
        "--cwd",
        "/tmp/work",
        "--host",
        "claude",
    ],
    &[
        "audit",
        "--capture-child",
        "child-1",
        "--root-session",
        "sess-1",
        "--rollout",
        "/tmp/rollout.jsonl",
        "--cwd",
        "/tmp/work",
    ],
];

fn flags_of<'a>(argv: &[&'a str]) -> Vec<&'a str> {
    argv.iter().filter_map(|a| a.strip_prefix("--")).collect()
}

// Covers: R7
#[test]
fn hook_audit_argvs_are_not_selected_by_the_manifest() -> TestResult {
    let embedded = Manifest::embedded()?;
    for argv in HOOK_AUDIT_ARGVS {
        let flags = flags_of(argv);
        assert!(
            dispatch(&embedded, &invocation(&["audit"], &flags)).is_none(),
            "{argv:?} must not select a native command"
        );
        for extra in ["arm", "disarm"] {
            let mut combined = flags.clone();
            combined.push(extra);
            assert!(
                dispatch(&embedded, &invocation(&["audit"], &combined)).is_none(),
                "{argv:?} + --{extra} must not select a native command"
            );
        }
    }
    Ok(())
}

// Covers: R7
#[test]
fn the_manifest_declares_no_audit_entry() -> TestResult {
    let embedded = Manifest::embedded()?;
    assert!(
        !embedded.commands.iter().any(|c| c.path == ["audit"]),
        "audit is retired: it is answered before the manifest, not declared in it"
    );
    assert!(
        !embedded.commands.is_empty(),
        "an empty manifest would make the check above vacuous"
    );
    Ok(())
}

// Covers: R5
#[test]
fn hook_audit_argvs_are_answered_as_retired_and_never_reach_the_ts() -> TestResult {
    let dir = scratch("audit-hook-modes")?;
    let ts = dir.join("ts.sh");
    script(&ts, RECORDER)?;
    for (n, argv) in HOOK_AUDIT_ARGVS.iter().enumerate() {
        let out_file = dir.join(format!("record-{n}.txt"));
        let mut child = Command::new(BIN)
            .current_dir(&dir)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("NAVORI_TS_CLI", &ts)
            .env("NAVORI_AUDITS_ROOT", dir.join("audits"))
            .env("HOME", dir.join("home"))
            .env("OUT", &out_file)
            .args(*argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // The command never reads stdin, so the child may be gone before this write.
        let _ = child
            .stdin
            .take()
            .ok_or("no stdin pipe")?
            .write_all(b"{\"metadata\":1}\n");
        let output = child.wait_with_output()?;
        assert_eq!(output.status.code(), Some(1), "{argv:?}");
        assert!(output.stdout.is_empty(), "{argv:?}");
        assert!(
            !out_file.exists(),
            "{argv:?} reached the TS CLI stub (record written)"
        );
        assert!(
            !dir.join("audits").exists() && !dir.join("home").exists(),
            "{argv:?} created audit files"
        );
    }
    Ok(())
}

/// Every file of a tree with its bytes.
type Tree = Vec<(PathBuf, Vec<u8>)>;

/// A repo (`package.json`) and an empty HOME under a scratch dir, with the stub TS CLI recording
/// into `record`.
struct InitWorld {
    root: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    ts: PathBuf,
    record: PathBuf,
}

impl InitWorld {
    fn new(name: &str, package_json: &str) -> Result<Self, Box<dyn Error>> {
        let root = scratch(name)?;
        let (repo, home) = (root.join("repo"), root.join("home"));
        fs::create_dir_all(&repo)?;
        fs::create_dir_all(&home)?;
        fs::write(repo.join("package.json"), package_json)?;
        let ts = root.join("ts.sh");
        script(&ts, RECORDER)?;
        let record = root.join("record");
        Ok(Self {
            root,
            repo,
            home,
            ts,
            record,
        })
    }

    fn run(&self, args: &[&str]) -> Result<Output, Box<dyn Error>> {
        Ok(Command::new(BIN)
            .current_dir(&self.repo)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", self.root.join("backups"))
            .env("NAVORI_TS_CLI", &self.ts)
            .env("OUT", &self.record)
            .args(args)
            .output()?)
    }

    /// Every file under `dir` with its bytes, to compare before and after.
    fn tree(dir: &Path) -> Result<Tree, Box<dyn Error>> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(next) = stack.pop() {
            for entry in fs::read_dir(&next)? {
                let path = entry?.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let bytes = fs::read(&path)?;
                    found.push((path, bytes));
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// The run was refused over unresolved conflict markers (#1660): exit 1, the file named on
    /// stdout, no TS call and no effect on either tree.
    fn assert_refused_by_conflicts(&self, args: &[&str], command: &str) -> TestResult {
        let (repo_before, home_before) = (Self::tree(&self.repo)?, Self::tree(&self.home)?);
        let _ = fs::remove_file(&self.record);
        let output = self.run(args)?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(
            stdout.contains(command) && stdout.contains("CLAUDE.md:1"),
            "{args:?}: {stdout}"
        );
        assert!(!self.record.exists(), "{args:?} reached the TS");
        assert_eq!(
            Self::tree(&self.repo)?,
            repo_before,
            "{args:?} touched the repo"
        );
        assert_eq!(
            Self::tree(&self.home)?,
            home_before,
            "{args:?} touched HOME"
        );
        Ok(())
    }

    /// The run stopped unmodeled (exit 69, its cause named, nothing written): never handed to the
    /// TS, no output of its own and no effect on either tree.
    fn assert_delegated(&self, args: &[&str]) -> TestResult {
        self.assert_stopped(args, 69, args.first().copied().unwrap_or_default())
    }

    /// The run stopped with `code` and a stderr naming a cause that starts with `cause`, with no
    /// stdout, no TS call and no effect on either tree.
    fn assert_stopped(&self, args: &[&str], code: i32, cause: &str) -> TestResult {
        let (repo_before, home_before) = (Self::tree(&self.repo)?, Self::tree(&self.home)?);
        let _ = fs::remove_file(&self.record);
        let output = self.run(args)?;
        if output.status.code() == Some(42) {
            // A flag outside the manifest entry never reaches the command: the dispatch itself
            // still hands it over (legacy-cut P9 turns that into a native usage error).
            assert!(
                output.stdout.is_empty(),
                "{args:?} printed before delegating"
            );
        } else {
            assert_eq!(output.status.code(), Some(code), "{args:?} did not stop");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(&format!("({cause}")), "{args:?}: {stderr}");
            assert!(output.stdout.is_empty(), "{args:?} printed before stopping");
            assert!(!self.record.exists(), "{args:?} reached the TS");
        }
        assert_eq!(
            Self::tree(&self.repo)?,
            repo_before,
            "{args:?} touched the repo"
        );
        assert_eq!(
            Self::tree(&self.home)?,
            home_before,
            "{args:?} touched HOME"
        );
        Ok(())
    }
}

// Covers: R1
#[test]
fn init_with_an_argv_the_port_does_not_model_stops_untouched() -> TestResult {
    let world = InitWorld::new("init-argv", r#"{"name":"demo","version":"1.0.0"}"#)?;
    for args in [
        // Spellings citty reads as the canonical `init --yes` (`--yes --yes`, `--yes=true`, `-y`,
        // an extra positional) run natively through `fallback`: see tests/unmodeled.rs.
        &["init", "--yes", "--lang"][..],
        &["init", "--yes", "--lang", ""],
        &["init", "--yes", "--lang", "--full"],
        &["init", "--yes", "--cwd"],
    ] {
        world.assert_delegated(args)?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn init_over_a_corrupt_registry_overwrites_it_like_the_ts() -> TestResult {
    let world = InitWorld::new("init-registry", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::create_dir_all(world.home.join(".navori"))?;
    fs::write(world.home.join(".navori/registry.json"), "{not json")?;
    let output = world.run(&["init", "--yes"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!world.record.exists(), "the TS must not run");
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("\"repos\""), "{registry}");
    assert!(registry.contains("demo"), "{registry}");
    Ok(())
}

// Covers: R1
#[test]
fn init_full_with_a_git_file_stops_untouched() -> TestResult {
    let world = InitWorld::new("init-full", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(world.repo.join(".git"), "gitdir: ../elsewhere\n")?;
    world.assert_stopped(&["init", "--full"], 1, "init-hook-target")
}

/// #1660, a declared divergence: the pinned TS renders over conflict markers; `init` refuses (exit
/// 1, the files on stdout) before it writes the config or registers the repo.
// Divergence: conflict-markers-init-refresh
// Covers: R1
#[test]
fn init_over_conflict_markers_is_refused_untouched() -> TestResult {
    let world = InitWorld::new("init-conflict", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    world.assert_refused_by_conflicts(&["init", "--yes"], "init")
}

// Covers: R1
#[test]
fn the_interactive_init_delegates_before_the_intro_when_the_port_cannot_reproduce_it() -> TestResult
{
    let mono = InitWorld::new(
        "init-wiz-mono",
        r#"{"name":"mono","private":true,"workspaces":["apps/*"]}"#,
    )?;
    fs::create_dir_all(mono.repo.join("apps/web"))?;
    fs::write(mono.repo.join("apps/web/package.json"), r#"{"name":"web"}"#)?;
    // A monorepo with workspaces is the wizard's own now: without a terminal it fails like any
    // other wizard run, with the TS never reached.
    let output = mono.run(&["init"])?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!mono.record.exists(), "the TS must not run");
    let world = InitWorld::new("init-wiz-ws", r#"{"name":"demo","version":"1.0.0"}"#)?;
    world.assert_delegated(&["init", "--workspace", "ghost"])?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    world.assert_delegated(&["init", "--lang", "en"])?;
    // `--no-render` never renders, so the markers are not in its way.
    let no_render = world.run(&["init", "--no-render", "--lang", "en"])?;
    assert_ne!(no_render.status.code(), Some(42), "{no_render:?}");
    Ok(())
}

// Covers: R1
// Divergence: init-wizard-no-tty
#[test]
fn the_wizard_without_a_terminal_fails_naming_yes_and_writes_nothing() -> TestResult {
    let world = InitWorld::new("init-wiz-notty", r#"{"name":"demo","version":"1.0.0"}"#)?;
    let before_repo = InitWorld::tree(&world.repo)?;
    let output = world.run(&["init"])?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!world.record.exists(), "the TS must not run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--yes"), "{stdout}");
    assert!(
        !stdout.contains("navori init"),
        "nothing before the error: {stdout}"
    );
    assert_eq!(InitWorld::tree(&world.repo)?, before_repo);
    assert!(!world.home.join(".navori").exists());
    Ok(())
}

// Covers: R1
#[test]
fn init_yes_with_no_render_and_pre_commit_hook_runs_natively() -> TestResult {
    let world = InitWorld::new("init-flags", r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::create_dir_all(world.repo.join(".git"))?;
    let output = world.run(&[
        "init",
        "--yes",
        "--no-render",
        "--pre-commit-hook",
        "--lang",
        "en",
    ])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!world.record.exists(), "the TS must not run");
    assert!(world.repo.join("navori.config.json").exists());
    assert!(
        !world.repo.join("CLAUDE.md").exists(),
        "--no-render renders nothing"
    );
    assert!(
        world.repo.join(".git/hooks/pre-commit").exists(),
        "the hook was asked for"
    );
    Ok(())
}

// Covers: R1
#[test]
fn init_yes_runs_natively_and_leaves_a_registered_config() -> TestResult {
    let world = InitWorld::new("init-native", r#"{"name":"demo","version":"1.0.0"}"#)?;
    let output = world.run(&["init", "--yes", "--lang", "en"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!world.record.exists(), "the TS must not run");
    assert!(world.repo.join("navori.config.json").exists());
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("demo"));
    // A second run finds the config and stops with exit 1, still natively.
    let again = world.run(&["init", "--yes"])?;
    assert_eq!(again.status.code(), Some(1));
    assert!(!world.record.exists());
    Ok(())
}

const REFRESH_CONFIG: &str =
    r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en"}"#;

/// A repo with a config `refresh` reads, and the world around it.
fn refresh_world(name: &str, config: &str) -> Result<InitWorld, Box<dyn Error>> {
    let world = InitWorld::new(name, r#"{"name":"demo","version":"1.0.0"}"#)?;
    fs::write(world.repo.join("navori.config.json"), config)?;
    Ok(world)
}

// Covers: R1
#[test]
fn refresh_with_an_argv_the_port_does_not_model_stops_untouched() -> TestResult {
    let world = refresh_world("refresh-argv", REFRESH_CONFIG)?;
    for args in [&["refresh", "--cwd"][..], &["refresh", "--cwd", ""]] {
        world.assert_delegated(args)?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn refresh_over_a_config_or_registry_the_port_does_not_reproduce_stops_untouched() -> TestResult {
    for (name, config) in [
        ("invalid", r#"{"name":1}"#.to_owned()),
        ("bom", format!("\u{feff}{REFRESH_CONFIG}")),
    ] {
        let world = refresh_world(&format!("refresh-{name}"), &config)?;
        world.assert_delegated(&["refresh", "--yes"])?;
        world.assert_delegated(&["refresh", "--dry-run"])?;
    }
    Ok(())
}

// Covers: R1
#[test]
fn refresh_over_a_corrupt_registry_overwrites_it_like_the_ts() -> TestResult {
    let world = refresh_world("refresh-registry", REFRESH_CONFIG)?;
    fs::create_dir_all(world.home.join(".navori"))?;
    fs::write(world.home.join(".navori/registry.json"), "{not json")?;
    let output = world.run(&["refresh", "--yes"])?;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!world.record.exists(), "the TS must not run");
    let registry = fs::read_to_string(world.home.join(".navori/registry.json"))?;
    assert!(registry.contains("\"repos\""), "{registry}");
    Ok(())
}

/// #1660, a declared divergence: the pinned TS refreshes over conflict markers; `refresh` refuses
/// in every mode (exit 1, the files on stdout) before it writes anything.
// Divergence: conflict-markers-init-refresh
// Covers: R1
#[test]
fn refresh_over_conflict_markers_is_refused_untouched() -> TestResult {
    let world = refresh_world("refresh-markers", REFRESH_CONFIG)?;
    fs::write(
        world.repo.join("CLAUDE.md"),
        "<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> branch\n",
    )?;
    for flags in [&["--dry-run"][..], &["--yes"], &["--yes", "--config-only"]] {
        let mut args = vec!["refresh"];
        args.extend_from_slice(flags);
        world.assert_refused_by_conflicts(&args, "refresh")?;
    }
    Ok(())
}
