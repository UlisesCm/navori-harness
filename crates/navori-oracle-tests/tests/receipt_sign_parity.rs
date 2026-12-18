//! `receipt sign|check` with writes (spec 0070 T4) against the real `receipt.ts`: the same
//! scenario run by the TS command and by `navori_core::diagnose::receipt_sign::execute` on the
//! same checkout, with the state restored in between, must print the same text and `--json`, exit
//! with the same code and leave the same `receipt.txt` bytes. A receipt signed by one side must be
//! checked by the other. Remotes are local bare repositories, never the network.
#![allow(clippy::expect_used, reason = "test assertions")]

mod support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use navori_core::diagnose::receipt_sign::{Action, Invocation, execute};
use navori_core::gate::run::{GateKind, GateOutcome, GateRun, run_gate};
use navori_core::lockfile::LockOptions;
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use serde_json::json;
use support::{Shared, cli_module};

const DIR: &str = ".navori/state/handoffs";
const FEATURE: &str = "feat";
/// A full sign needs a green run of it in the checkout (#2110): `package.json` carries the script.
const GATE: &str = "bun run ok";
const AMBIENT: [&str; 8] = [
    "NAVORI_AUDIT_HOST",
    "NAVORI_AUDIT_SESSION_ID",
    "NAVORI_AUDIT_AGENT_ID",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_HOME",
    "NAVORI_AUDITS_ROOT",
];

fn prelude() -> String {
    format!(
        "const r = await import({:?}); const fs = await import('node:fs');",
        cli_module("commands/receipt.ts"),
    )
}

static NODE: Shared = Shared::new(
    prelude,
    "for (const k of request.ambient) delete process.env[k]; \
     for (const [k, val] of Object.entries(request.env)) process.env[k] = val; \
     process.chdir(request.at); \
     const sub = r.receiptCommand.subCommands[request.sub]; \
     let out = '', err = ''; const w = process.stdout.write, e = process.stderr.write; \
     process.stdout.write = (c) => { out += String(c); return true; }; \
     process.stderr.write = (c) => { err += String(c); return true; }; \
     process.exitCode = undefined; \
     try { await sub.run({ args: request.args }); } finally { process.stdout.write = w; process.stderr.write = e; } \
     const code = process.exitCode ?? 0; process.exitCode = undefined; \
     return { stdout: out, stderr: err, code };",
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    None,
    Local,
    Broken,
}

struct Tree {
    base: PathBuf,
    repo: PathBuf,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

impl Tree {
    fn text(&self) -> String {
        self.repo.to_string_lossy().into_owned()
    }

    fn handoffs(&self) -> PathBuf {
        self.repo.join(DIR)
    }

    fn write(&self, name: &str, content: &[u8]) {
        let path = self.repo.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(path, content).expect("write");
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(&self.repo, args)
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn config(docs: bool, ci: bool) -> String {
    let mut gate = json!({ "fast": GATE, "full": GATE });
    if docs {
        gate["docs"] = json!("bun run docs");
    }
    if ci {
        gate["ci"] = json!({ "workflow": "ci.yml", "jobs": ["test"], "untrustedPaths": [],
            "hookPaths": [], "hooksCommand": "bun run ok" });
    }
    json!({
        "name": "receipt-parity", "version": "1.0.0", "engines": ["claude"], "preset": "custom",
        "language": "en", "branchBase": "main", "prTarget": "main", "gitignoreHarness": "off",
        "commits": "conventional-es", "packageManager": "bun", "qualityGate": gate,
    })
    .to_string()
}

/// A committed checkout on `feat`, with the requested remote.
fn checkout(origin: Origin, docs: bool, ci: bool) -> Tree {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!("navori-sign-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("repo/src")).expect("mkdir");
    let base = fs::canonicalize(&base).expect("canonical");
    let tree = Tree {
        repo: base.join("repo"),
        base,
    };
    tree.write("a.txt", b"a\n");
    tree.write("b.txt", b"b\n");
    tree.write("src/a.ts", b"a");
    tree.write("bun.lock", b"lock\n");
    tree.write("package.json", br#"{"scripts":{"ok":"echo hello"}}"#);
    tree.write("specs/x/spec.md", b"# spec\n");
    tree.write(
        "specs/x/tasks.md",
        b"## E1 \xe2\x80\x94 One\nEstimated LOC: 100\n\n### M1 \xe2\x80\x94 a\n- [x] **T1** (R1) \xe2\x80\x94 a\n\n### M2 \xe2\x80\x94 b\n- [ ] **T2** (R1) \xe2\x80\x94 b\n",
    );
    tree.write(".gitattributes", b"*.crlf text eol=crlf\n");
    tree.write("navori.config.json", config(docs, ci).as_bytes());
    tree.git(&["init", "-q", "-b", "main"]);
    tree.git(&["add", "-A"]);
    tree.git(&["commit", "-q", "-m", "x"]);
    match origin {
        Origin::None => {}
        Origin::Local => {
            let bare = tree.base.join("origin.git");
            git_in(
                &tree.base,
                &["init", "-q", "--bare", "-b", "main", "origin.git"],
            );
            tree.git(&["remote", "add", "origin", &bare.to_string_lossy()]);
            tree.git(&["push", "-q", "origin", "main"]);
            tree.git(&["fetch", "-q", "origin"]);
        }
        Origin::Broken => {
            tree.git(&["remote", "add", "origin", "/nonexistent/navori-origin.git"]);
            tree.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        }
    }
    tree.git(&["checkout", "-q", "-b", "feat"]);
    fs::create_dir_all(tree.handoffs()).expect("mkdir");
    tree
}

/// One `receipt sign|check` call.
#[derive(Clone, Default)]
struct Call {
    check: bool,
    target: Option<&'static str>,
    json: bool,
    include_consumed: bool,
    spec: Option<&'static str>,
    milestone: Option<&'static str>,
    gate_ran: Option<&'static str>,
    phase: Option<&'static str>,
    codex: bool,
}

fn sign() -> Call {
    Call::default()
}

fn check() -> Call {
    Call {
        check: true,
        ..Call::default()
    }
}

fn gate_ran(kind: &'static str) -> Call {
    Call {
        gate_ran: Some(kind),
        ..sign()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    stdout: String,
    stderr: String,
    code: i64,
}

fn ts(t: &Tree, c: &Call) -> Reply {
    let mut args = json!({ "feature": FEATURE, "target": c.target, "json": c.json.then_some(true),
        "include-consumed": c.include_consumed.then_some(true), "spec": c.spec,
        "milestone": c.milestone, "gate-ran": c.gate_ran, "phase": c.phase });
    if let Some(map) = args.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    let env = if c.codex {
        json!({ "CODEX_THREAD_ID": "t1", "CODEX_HOME": t.base.join("codex") })
    } else {
        json!({})
    };
    let reply = NODE
        .ask(
            &json!({ "sub": if c.check { "check" } else { "sign" }, "at": t.text(),
            "ambient": AMBIENT, "env": env, "args": args }),
        )
        .expect("TS receipt");
    Reply {
        stdout: reply["stdout"].as_str().unwrap_or_default().to_owned(),
        stderr: reply["stderr"].as_str().unwrap_or_default().to_owned(),
        code: reply["code"].as_i64().unwrap_or(-1),
    }
}

/// `None` when Rust hands the invocation to the TS. A full sign (explicit or implicit) is first
/// preceded by a green `gate full` on the same bytes, which the pinned TS never asks for (#2110,
/// declared as `receipt-sign-requires-green-full`).
fn rust(t: &Tree, c: &Call) -> Option<Reply> {
    rust_with(t, c, true)
}

/// [`rust`], with or without the gate run that precedes a full sign.
fn rust_with(t: &Tree, c: &Call, gate_first: bool) -> Option<Reply> {
    let mut env: Vec<(OsString, OsString)> = process_env()
        .into_iter()
        .filter(|(k, _)| !AMBIENT.iter().any(|a| k == a))
        .collect();
    if c.codex {
        env.push(("CODEX_THREAD_ID".into(), "t1".into()));
        env.push(("CODEX_HOME".into(), t.base.join("codex").into()));
    }
    let tree = t.text();
    if gate_first && !c.check && matches!(c.gate_ran, None | Some("full")) {
        let req = GateRun {
            kind: GateKind::Full,
            force: false,
            cwd: &t.repo,
            process_cwd: &t.repo,
            env: &env,
            now_millis: None,
            lock: LockOptions::default(),
        };
        match run_gate(&req) {
            GateOutcome::Done(done) => {
                assert_eq!(done.exit_code, 0, "{}{}", done.stdout, done.stderr)
            }
            GateOutcome::Delegate(why) => panic!("the gate delegated: {why}"),
        }
    }
    let rendered = execute(&Invocation {
        action: if c.check { Action::Check } else { Action::Sign },
        feature: FEATURE,
        target: c.target,
        dir: None,
        cwd: None,
        json: c.json,
        include_consumed: c.include_consumed,
        spec: c.spec,
        milestone: c.milestone,
        gate_ran: c.gate_ran,
        phase: c.phase,
        process_cwd: &tree,
        env: &env,
        runner: &RealRunner,
    })?;
    Some(Reply {
        stdout: rendered.stdout,
        stderr: rendered.stderr,
        code: i64::from(rendered.code),
    })
}

type Files = BTreeMap<String, Vec<u8>>;

fn files(t: &Tree) -> Files {
    let mut out = Files::new();
    if let Ok(entries) = fs::read_dir(t.handoffs()) {
        for entry in entries.flatten() {
            if let Ok(bytes) = fs::read(entry.path()) {
                out.insert(entry.file_name().to_string_lossy().into_owned(), bytes);
            }
        }
    }
    out
}

fn reset(t: &Tree, to: &Files) {
    for name in files(t).keys().filter(|n| !to.contains_key(*n)) {
        let _ = fs::remove_file(t.handoffs().join(name));
    }
    for (name, bytes) in to {
        fs::write(t.handoffs().join(name), bytes).expect("restore");
    }
}

/// Runs `c` on the TS and on Rust from the same state; asserts equal output, code and files, and
/// leaves the state the TS produced. `between` runs after the TS pass (to undo what it fetched).
fn same_with(t: &Tree, c: &Call, between: &dyn Fn()) -> (Reply, Files) {
    let before = files(t);
    let theirs = ts(t, c);
    let their_files = files(t);
    reset(t, &before);
    between();
    let ours = rust(t, c).expect("Rust answers natively");
    let our_files = files(t);
    assert_eq!(theirs, ours, "reply");
    assert_eq!(their_files, our_files, "files");
    reset(t, &their_files);
    (theirs, their_files)
}

fn same(t: &Tree, c: &Call) -> (Reply, Files) {
    same_with(t, c, &|| {})
}

fn receipt(files: &Files) -> String {
    String::from_utf8_lossy(files.get("receipt.txt").expect("a receipt")).into_owned()
}

fn dirty(t: &Tree) {
    t.write("a.txt", b"a2\n");
    t.write("c.txt", b"c\n");
    fs::remove_file(t.repo.join("src/a.ts")).expect("rm");
}

#[test]
fn sign_and_check_agree_on_text_json_and_bytes() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let (_, signed) = same(&t, &sign());
    let text = receipt(&signed);
    assert!(text.starts_with("# navori-receipt v2 feature=feat base="));
    assert!(text.contains("deleted  src/a.ts\n"), "{text}");
    assert!(text.contains("  a.txt\n"));
    let (ok, _) = same(&t, &check());
    assert_eq!((ok.stdout.as_str(), ok.code), ("OK\n", 0));
    same(
        &t,
        &Call {
            json: true,
            ..sign()
        },
    );
    let (json_ok, _) = same(
        &t,
        &Call {
            json: true,
            ..check()
        },
    );
    assert!(json_ok.stdout.contains("\"status\":\"ok\""));
}

#[test]
fn drift_uncovered_and_stale_are_reported_the_same() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    same(&t, &sign());
    t.write("a.txt", b"a3\n"); // changed
    fs::remove_file(t.repo.join("c.txt")).expect("rm"); // missing
    t.write("src/a.ts", b"back"); // reappeared
    t.write("d.txt", b"d"); // uncovered
    t.write("bun.lock", b"other\n"); // stale inputs
    let (found, _) = same(&t, &check());
    assert_eq!(found.code, 2);
    for needle in [
        "(changed)\ngit diff ",
        "(missing)\ngit diff ",
        "(reappeared)\n",
        "UNCOVERED: d.txt",
        "STALE: inputs",
    ] {
        assert!(found.stdout.contains(needle), "{needle}: {}", found.stdout);
    }
    same(
        &t,
        &Call {
            json: true,
            ..check()
        },
    );
}

#[test]
fn errors_and_consumed_receipts_read_the_same() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let (absent, _) = same(&t, &check());
    assert_eq!(absent.stdout, "ERROR: receipt is absent\n");
    let (_, signed) = same(&t, &sign());
    fs::rename(
        t.handoffs().join("receipt.txt"),
        t.handoffs().join("receipt.consumed.txt"),
    )
    .expect("rename");
    drop(signed);
    let (hidden, _) = same(&t, &check());
    assert_eq!(hidden.code, 1);
    let (used, _) = same(
        &t,
        &Call {
            include_consumed: true,
            ..check()
        },
    );
    assert_eq!(used.code, 0);
    same(
        &t,
        &Call {
            include_consumed: true,
            json: true,
            ..check()
        },
    );
    fs::write(
        t.handoffs().join("receipt.txt"),
        "# navori-receipt v2 feature=other base=x gate=y inputs=z\n",
    )
    .expect("write");
    same(&t, &check());
    fs::write(t.handoffs().join("receipt.txt"), "nonsense\n").expect("write");
    same(&t, &check());
    fs::write(
        t.handoffs().join("receipt.txt"),
        "# navori-receipt v1 feature=feat\n",
    )
    .expect("write");
    let (old, _) = same(&t, &check());
    assert!(old.stdout.contains("STALE: format"), "{}", old.stdout);
}

#[test]
fn a_behind_branch_and_a_missing_target_fail_the_same() {
    let t = checkout(Origin::None, false, false);
    t.git(&["checkout", "-q", "main"]);
    // main touches a file the branch also changes: behind on both sides (a base advance that
    // touches nothing of the branch is the declared divergence `base-advance-neutral`, below).
    t.write("a.txt", b"main\n");
    t.git(&["add", "-A"]);
    t.git(&["commit", "-q", "-m", "m"]);
    t.git(&["checkout", "-q", "feat"]);
    dirty(&t);
    let (behind, _) = same(&t, &sign());
    assert!(
        behind.stdout.contains("branch is behind main"),
        "{}",
        behind.stdout
    );
    same(
        &t,
        &Call {
            target: Some("nope"),
            ..sign()
        },
    );
    same(
        &t,
        &Call {
            target: Some("nope"),
            ..check()
        },
    );
}

#[test]
fn a_local_origin_is_fetched_like_the_ts_does() {
    let t = checkout(Origin::Local, false, false);
    dirty(&t);
    same(&t, &sign());
    // Another clone advances origin/main over a file the branch changes: the fetch makes the
    // branch behind on both sides.
    let other = t.base.join("other");
    git_in(&t.base, &["clone", "-q", "origin.git", "other"]);
    fs::write(other.join("a.txt"), "other\n").expect("write");
    git_in(&other, &["add", "-A"]);
    git_in(&other, &["commit", "-q", "-m", "n"]);
    git_in(&other, &["push", "-q", "origin", "main"]);
    let old = t.git(&["rev-parse", "origin/main"]);
    let undo = || {
        t.git(&["update-ref", "refs/remotes/origin/main", &old]);
    };
    let (behind, _) = same_with(&t, &check(), &undo);
    assert!(
        behind.stdout.contains("branch is behind origin/main"),
        "{}",
        behind.stdout
    );
    undo();
    same_with(&t, &sign(), &undo);
}

// Divergence: base-advance-neutral
#[test]
fn a_base_advance_that_touches_nothing_of_the_branch_keeps_the_receipt() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    t.git(&["checkout", "-q", "-b", "next", "main"]);
    t.write("m.txt", b"m");
    t.git(&["add", "m.txt"]);
    t.git(&["commit", "-q", "-m", "m"]);
    t.git(&["checkout", "-q", "main"]);
    t.git(&["merge", "-q", "--ff-only", "next"]);
    t.git(&["checkout", "-q", "feat"]);
    let theirs = ts(&t, &sign());
    assert!(
        theirs.stdout.contains("branch is behind main"),
        "{}",
        theirs.stdout
    );
    let before = files(&t);
    let ours = rust(&t, &sign()).expect("Rust answers natively");
    if support::declared("base-advance-neutral") {
        assert_eq!((ours.code, ours.stdout.as_str()), (0, "OK\n"), "{ours:?}");
    } else {
        assert_eq!(ours, theirs);
        assert_eq!(files(&t), before);
    }
}

#[test]
fn a_broken_origin_is_left_to_the_ts() {
    let t = checkout(Origin::Broken, false, false);
    dirty(&t);
    let theirs = ts(&t, &sign());
    assert_eq!(theirs.code, 1);
    assert!(
        theirs.stdout.starts_with("ERROR: git failed:"),
        "{}",
        theirs.stdout
    );
    let before = files(&t);
    assert!(rust(&t, &sign()).is_none());
    assert!(rust(&t, &check()).is_none());
    assert_eq!(files(&t), before, "nothing written before delegating");
}

#[test]
fn filters_are_applied_when_the_blobs_are_stored() {
    let t = checkout(Origin::None, false, false);
    t.write("w.crlf", b"one\r\ntwo\r\n");
    let (_, signed) = same(&t, &sign());
    let text = receipt(&signed);
    let filtered = t.git(&["hash-object", "-w", "--", "w.crlf"]);
    let raw = t.git(&["hash-object", "--no-filters", "--", "w.crlf"]);
    assert_ne!(filtered, raw, "the fixture must exercise the filter");
    assert!(text.contains(&format!("{filtered}  w.crlf")), "{text}");
    same(&t, &check());
}

#[test]
fn paths_sort_by_utf16_and_keep_their_bytes() {
    let t = checkout(Origin::None, false, false);
    for name in [
        "dir/\u{e9} \u{fc}.txt",
        "\u{1F600}.txt",
        "\u{ff5a}.txt",
        "Z.txt",
        "a b.txt",
    ] {
        t.write(name, name.as_bytes());
    }
    let (_, signed) = same(&t, &sign());
    let text = receipt(&signed);
    let (emoji, wide) = (text.find("\u{1F600}.txt"), text.find("\u{ff5a}.txt"));
    assert!(emoji < wide, "UTF-16 order: {text}");
    same(&t, &check());
}

#[test]
fn the_blobs_are_stored_by_rust_itself() {
    let t = checkout(Origin::None, false, false);
    t.write("fresh.txt", b"only rust hashed this\n");
    let reply = rust(&t, &sign()).expect("native");
    assert_eq!(reply.code, 0, "{reply:?}");
    let text = fs::read_to_string(t.handoffs().join("receipt.txt")).expect("receipt");
    let line = text
        .lines()
        .find(|l| l.ends_with("  fresh.txt"))
        .expect("line");
    let blob = line.split("  ").next().expect("blob");
    assert_eq!(t.git(&["cat-file", "-t", blob]), "blob");
}

#[test]
fn a_receipt_signed_by_one_side_is_checked_by_the_other() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let by_rust = rust(&t, &sign()).expect("native");
    assert_eq!(by_rust.code, 0);
    let rust_bytes = files(&t);
    assert_eq!(ts(&t, &check()).stdout, "OK\n");
    fs::remove_file(t.handoffs().join("receipt.txt")).expect("rm");
    let by_ts = ts(&t, &sign());
    assert_eq!(by_ts.code, 0);
    assert_eq!(files(&t), rust_bytes, "same receipt bytes");
    assert_eq!(rust(&t, &check()).expect("native").stdout, "OK\n");
}

#[test]
fn docs_resign_keeps_the_signed_gate_and_refuses_anything_else() {
    let t = checkout(Origin::None, true, false);
    dirty(&t);
    let (_, full) = same(&t, &sign());
    t.write("specs/x/spec.md", b"# spec\nmore\n");
    t.write("docs/new.md", b"# new\n");
    let (docs, resigned) = same(&t, &gate_ran("docs"));
    assert_eq!(docs.code, 0, "{docs:?}");
    let header = |f: &Files| receipt(f).lines().next().map(str::to_owned);
    let gate_of = |h: Option<String>| h.and_then(|h| h.split(" gate=").nth(1).map(str::to_owned));
    assert_eq!(gate_of(header(&full)), gate_of(header(&resigned)));
    t.write("src/b.ts", b"x");
    let (refused, _) = same(&t, &gate_ran("docs"));
    assert_eq!(refused.code, 1);
    assert!(
        refused
            .stdout
            .contains("src/b.ts is not Markdown under specs/ or docs/"),
        "{}",
        refused.stdout
    );
    fs::remove_file(t.repo.join("src/b.ts")).expect("rm");
    t.write("bun.lock", b"changed\n");
    same(&t, &gate_ran("docs"));
    fs::remove_file(t.handoffs().join("receipt.txt")).expect("rm");
    let (none, _) = same(&t, &gate_ran("docs"));
    assert!(
        none.stdout.contains("there is no receipt to extend"),
        "{}",
        none.stdout
    );
    // Without qualityGate.docs the re-sign is refused.
    let plain = checkout(Origin::None, false, false);
    plain.write("docs/new.md", b"x");
    let (undeclared, _) = same(&plain, &gate_ran("docs"));
    assert!(
        undeclared
            .stdout
            .contains("qualityGate.docs is not declared"),
        "{}",
        undeclared.stdout
    );
}

// Divergence: receipt-ci-gate-fresh
#[test]
fn a_ci_receipt_reads_back_as_ci() {
    let t = checkout(Origin::None, false, true);
    dirty(&t);
    let (_, signed) = same(&t, &gate_ran("ci"));
    assert!(
        receipt(&signed)
            .lines()
            .next()
            .unwrap_or_default()
            .contains(" gate=ci ")
    );
    let json_check = Call {
        json: true,
        ..check()
    };
    let theirs = ts(&t, &json_check);
    let read = rust(&t, &json_check).expect("Rust answers natively");
    assert!(
        read.stdout.contains("\"gateKind\":\"ci\""),
        "{}",
        read.stdout
    );
    if support::declared("receipt-ci-gate-fresh") {
        // The TS marks a ci receipt stale (gate); Rust leaves its gate to CI (#2145).
        assert!(
            theirs.stdout.contains("\"stale\":[\"gate\"]"),
            "{}",
            theirs.stdout
        );
        assert!(read.stdout.contains("\"fresh\":true"), "{}", read.stdout);
    } else {
        assert_eq!(theirs, read);
        same(&t, &check());
    }
    let undeclared = checkout(Origin::None, false, false);
    let (refused, _) = same(&undeclared, &gate_ran("ci"));
    assert!(
        refused.stdout.contains("--gate-ran ci refused"),
        "{}",
        refused.stdout
    );
    same(&t, &gate_ran("full"));
}

#[test]
fn scope_flag_errors_print_error_why_fix_on_stderr() {
    let t = checkout(Origin::None, false, false);
    for call in [
        Call {
            phase: Some("p"),
            ..sign()
        },
        Call {
            spec: Some("s"),
            gate_ran: Some("full"),
            ..sign()
        },
        Call {
            milestone: Some("M1"),
            gate_ran: Some("full"),
            ..sign()
        },
        Call {
            spec: Some("s"),
            milestone: Some("M1"),
            phase: Some("p"),
            gate_ran: Some("full"),
            ..sign()
        },
        gate_ran("fast"),
        Call {
            spec: Some("s"),
            ..check()
        },
        Call {
            phase: Some("p"),
            ..check()
        },
    ] {
        let (reply, _) = same(&t, &call);
        assert_eq!(reply.code, 1);
        assert!(reply.stderr.starts_with("ERROR: "), "{reply:?}");
        assert!(reply.stdout.is_empty());
    }
}

fn scoped_spec(milestone: &'static str) -> Call {
    Call {
        spec: Some("x"),
        milestone: Some(milestone),
        ..gate_ran("scoped")
    }
}

fn scoped_phase(phase: Option<&'static str>) -> Call {
    Call {
        phase,
        ..gate_ran("scoped")
    }
}

fn workplan(phases_done: &[&str]) -> String {
    let progress: serde_json::Map<String, serde_json::Value> = phases_done
        .iter()
        .map(|id| ((*id).to_owned(), json!("cumplido")))
        .collect();
    let criterion =
        |id: &str| json!({ "id": id, "description": "d", "command": "c", "expected": "e" });
    json!({
        "feature": FEATURE, "level": 3,
        "classification": { "score": 1, "level": 3, "signals": [] },
        "objective": "o",
        "acceptance": [criterion("A1"), criterion("A2")],
        "phases": [
            { "name": "one", "acceptance": ["A1"] },
            { "name": "two", "acceptance": ["A2"] },
        ],
        "progress": progress,
    })
    .to_string()
}

#[test]
fn a_scoped_sign_follows_the_recomputed_decision() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    // Spec form: M1 has later work pending, so the receipt is signed as scoped.
    let (reply, signed) = same(&t, &scoped_spec("M1"));
    assert_eq!(reply.code, 0, "{reply:?}");
    let header = receipt(&signed)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    assert!(header.contains(" gate=scoped "), "{header}");
    let (json_reply, _) = same(
        &t,
        &Call {
            json: true,
            ..scoped_spec("M1")
        },
    );
    assert!(
        json_reply.stdout.contains("\"gateKind\":\"scoped\""),
        "{json_reply:?}"
    );
    // A scoped receipt reads back as scoped on both sides.
    let (read, _) = same(
        &t,
        &Call {
            json: true,
            ..check()
        },
    );
    assert!(
        read.stdout.contains("\"gateKind\":\"scoped\""),
        "{}",
        read.stdout
    );
    // Every decision that is not `scoped` is refused with the same text.
    for (call, needle) in [
        (scoped_spec("M2"), "(closing-milestone)"),
        (scoped_spec("M9"), "(unknown-milestone)"),
        (
            Call {
                spec: Some("nope"),
                ..scoped_spec("M1")
            },
            "(tasks-unreadable)",
        ),
        (scoped_phase(None), "(workplan-missing)"),
    ] {
        let (refused, _) = same(&t, &call);
        assert_eq!(refused.code, 1, "{needle}");
        assert!(refused.stdout.contains(needle), "{}", refused.stdout);
        assert!(
            refused
                .stdout
                .contains("a scoped receipt cannot stand in for the full gate"),
            "{}",
            refused.stdout
        );
    }
}

#[test]
fn a_scoped_workplan_sign_reads_the_phase() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let missing = same(&t, &scoped_phase(Some("1"))).0;
    assert!(
        missing
            .stdout
            .contains("write the workplan with the plan-simple skill"),
        "{}",
        missing.stdout
    );
    fs::write(t.handoffs().join("workplan_feat.json"), workplan(&[])).expect("write");
    let (scoped, signed) = same(&t, &scoped_phase(Some("1")));
    assert_eq!(scoped.code, 0, "{scoped:?}");
    assert!(receipt(&signed).contains(" gate=scoped "));
    let (by_name, _) = same(&t, &scoped_phase(Some("one")));
    assert_eq!(by_name.code, 0);
    fs::remove_file(t.handoffs().join("receipt.txt")).expect("rm");
    for (phase, needle) in [
        (Some("2"), "(closing-phase)"),
        (Some("zero"), "(unknown-phase)"),
        (None, "(no-completed-phase)"),
    ] {
        let (refused, _) = same(&t, &scoped_phase(phase));
        assert_eq!(refused.code, 1, "{needle}");
        assert!(refused.stdout.contains(needle), "{}", refused.stdout);
        assert!(
            refused.stdout.contains("(or without the spec flags)"),
            "{}",
            refused.stdout
        );
    }
    // A draft gets the plan-simple FIX too; broken JSON is plain `workplan-unreadable`.
    fs::write(
        t.handoffs().join("workplan_feat.json"),
        r#"{"feature":"feat","files":[{"path":"a.ts"}]}"#,
    )
    .expect("write");
    let (draft, _) = same(&t, &scoped_phase(Some("1")));
    assert!(
        draft.stdout.contains("(workplan-draft)"),
        "{}",
        draft.stdout
    );
    assert!(
        draft.stdout.contains("plan-simple skill"),
        "{}",
        draft.stdout
    );
    fs::write(t.handoffs().join("workplan_feat.json"), "{ broken").expect("write");
    let (broken, _) = same(&t, &scoped_phase(Some("1")));
    assert!(
        broken.stdout.contains("(workplan-unreadable)"),
        "{}",
        broken.stdout
    );
    // The progress of the phases decides: with phase one done, the last phase is the next one.
    fs::write(t.handoffs().join("workplan_feat.json"), workplan(&["A1"])).expect("write");
    let (next, _) = same(&t, &scoped_phase(None));
    assert_eq!(next.code, 0, "{next:?}");
}

#[test]
fn a_scoped_spec_sign_repeats_the_config_warnings() {
    let t = checkout(Origin::None, false, false);
    let mut config: serde_json::Value =
        serde_json::from_str(&config(false, false)).expect("config");
    config["bogusKey"] = json!(1);
    t.write("navori.config.json", config.to_string().as_bytes());
    dirty(&t);
    let (reply, _) = same(&t, &scoped_spec("M1"));
    assert_eq!(reply.code, 0, "{reply:?}");
    // `resolveReceiptOptions` and `decideGateFromDisk` each read the config.
    let lines = reply.stderr.lines().count();
    assert!(lines >= 2 && lines.is_multiple_of(2), "{}", reply.stderr);
    // The decision is read for any scope flag, so a full sign with `--spec` warns twice as well.
    let (full, _) = same(
        &t,
        &Call {
            spec: Some("x"),
            milestone: Some("M1"),
            ..gate_ran("full")
        },
    );
    assert_eq!(full.stderr.lines().count(), lines, "{}", full.stderr);
}

#[test]
fn a_codex_thread_without_a_review_fails_the_same() {
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let (reply, _) = same(
        &t,
        &Call {
            codex: true,
            ..sign()
        },
    );
    assert_eq!(reply.code, 1);
    same(
        &t,
        &Call {
            codex: true,
            ..check()
        },
    );
}

#[test]
fn a_config_readconfig_rejects_is_an_uncaught_throw_on_both_sides() {
    use std::os::unix::fs::PermissionsExt as _;
    let t = checkout(Origin::None, false, false);
    let path = t.repo.join("navori.config.json");
    let good = config(false, false);
    // Exit 1 and an empty stdout are the contract; the TS stack trace is not, so the message is
    // compared as a substring (Node appends `JSON.parse`'s wording, the schema issues, the hint).
    let thrown = |what: &str| {
        let theirs = NODE
            .ask(
                &json!({ "sub": "check", "at": t.text(), "ambient": AMBIENT, "env": {},
                "args": { "feature": FEATURE } }),
            )
            .expect_err(what);
        let ours = rust(&t, &check()).unwrap_or_else(|| panic!("{what}: Rust answers natively"));
        assert_eq!((ours.code, ours.stdout.as_str()), (1, ""), "{what}");
        let message = ours
            .stderr
            .trim_end()
            .strip_prefix("navori-rust: ")
            .unwrap_or_else(|| panic!("{what}: {}", ours.stderr))
            .to_owned();
        // The retired-keys text is localized and per key: only its exit and stdout are pinned.
        if what != "retired" {
            assert!(theirs.contains(&message), "{what}: {theirs} vs {message}");
        }
    };
    for (what, text) in [
        ("not json", "{ not json".to_owned()),
        ("empty", String::new()),
        ("schema", r#"{"name":1}"#.to_owned()),
        ("retired", r#"{"models":{"leader":"x"}}"#.to_owned()),
    ] {
        fs::write(&path, text).expect("write");
        thrown(what);
    }
    fs::remove_file(&path).expect("rm");
    thrown("missing");
    fs::create_dir(&path).expect("mkdir");
    thrown("a directory");
    fs::remove_dir(&path).expect("rmdir");
    fs::write(&path, good).expect("write");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod");
    // Root reads anything: only assert where the mode is honored.
    if fs::read(&path).is_err() {
        thrown("unreadable");
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");
}

/// #2110: Rust refuses a full sign that no green full gate on these bytes backs; the pinned TS signs
/// it. Declared divergence `receipt-sign-requires-green-full`; Rust's side is pinned in
/// `gate::cache::tests::full_evidence_classifies_each_cause` and `acceptance_0070`.
#[test]
fn a_full_sign_without_a_green_gate_run_is_refused_by_rust_only() {
    assert!(support::declared("receipt-sign-requires-green-full"));
    let t = checkout(Origin::None, false, false);
    dirty(&t);
    let theirs = ts(&t, &sign());
    assert_eq!((theirs.code, theirs.stdout.as_str()), (0, "OK\n"));
    let before = files(&t);
    reset(&t, &Files::new());
    let ours = rust_with(&t, &sign(), false).expect("Rust answers natively");
    assert_eq!(ours.code, 1, "{ours:?}");
    assert!(
        ours.stdout.contains("no full gate ran in this checkout"),
        "{ours:?}"
    );
    assert!(files(&t).is_empty(), "a refusal writes no receipt");
    // After a green run Rust signs the same bytes the TS did; an edit after it is refused again.
    let signed = rust_with(&t, &sign(), true).expect("Rust answers natively");
    assert_eq!(signed, theirs);
    assert_eq!(files(&t), before);
    t.write("c.txt", b"edited after the gate\n");
    let stale = rust_with(&t, &sign(), false).expect("Rust answers natively");
    assert!(
        stale
            .stdout
            .contains("the last full gate ran on other bytes"),
        "{stale:?}"
    );
}
