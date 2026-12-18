//! The Pi extension's evidence recorder (`.pi/extensions/navori.ts`, rendered by
//! [`render_pi_extension`]) against the tree fingerprint `plan update` validates with
//! ([`fingerprint_tree`]). The extension computes the fingerprint in JavaScript, so the cases
//! run the rendered source under `node` with a stubbed Pi API and real fs, git and spawn, then
//! compare the line it appended to the evidence log with what the Rust side computes. Precedent:
//! `tree_fingerprint_shell.rs`, which pins the hooks' shell function the same way.
//! Unix-only: the fixtures set executable bits and symlinks.

#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use navori_core::js_json::{JsValue, parse};
use navori_core::plan::evidence::{
    DeliveryBinding, EvidenceVerdict, Fingerprint, FingerprintOptions, Git, ValidateInput,
    fingerprint_tree, process_env, validate_evidence,
};
use navori_core::process::RealRunner;
use navori_core::render::pi_extension::render_pi_extension;
use navori_core::render::pi_roles::PiKnowledgeGrants;
use navori_core::state_files::resolve_state_root;

type TestResult = Result<(), Box<dyn Error>>;

/// The criterion the fixture repos index, run verbatim by the recorded bash call.
const COMMAND: &str = "bun run --cwd packages/cli test first-class";
const STATE: &str = ".navori/state/handoffs";

/// Loads the rendered extension `loads` times in one process (each load has its own module
/// state), fires one successful verbatim bash `tool_result` per load concurrently, and prints
/// the scratch index names the loads asked git for as JSON.
const DRIVER: &str = r#"
const { createRequire, stripTypeScriptTypes } = require("node:module");
const { runInNewContext } = require("node:vm");
const realChild = require("node:child_process");
const { readFileSync } = require("node:fs");
const [, , file, cwd, loads, piVersion, command] = process.argv;
const names = [];
const modules = {
  "node:child_process": {
    ...realChild,
    spawn: (cmd, args, ...rest) => {
      const at = args ? args.indexOf("--git-path") : -1;
      if (at >= 0) names.push(String(args[at + 1]));
      return realChild.spawn(cmd, args, ...rest);
    },
  },
  "@earendil-works/pi-ai": { Type: new Proxy({}, { get: () => () => ({}) }) },
  "@earendil-works/pi-coding-agent": { VERSION: piVersion, defineTool: (value) => value },
};
const require_ = createRequire(file);
const source = stripTypeScriptTypes(readFileSync(file, "utf8"))
  .replace(/^import \{ (.+) \} from "(.+)";$/gm, 'const { $1 } = require("$2");')
  .replace("export default function", "exports.default = function");
const builtin = [{ name: "bash", sourceInfo: { path: "builtin:bash", source: "builtin" } }];
const results = [];
for (let load = 0; load < Number(loads); load += 1) {
  const exports = {};
  runInNewContext(source, {
    exports,
    require: (id) => modules[id] ?? require_(id),
    process: {
      env: { ...process.env, NAVORI_PI_CHILD_DEPTH: "", NAVORI_PI_CHILD_ROLE: "", NAVORI_PI_CHILD_ID: "", NAVORI_PI_PARENT_SESSION: "" },
      platform: process.platform,
      versions: { node: "22.19.0" },
      getBuiltinModule: process.getBuiltinModule.bind(process),
      stderr: { write: () => true },
    },
    Buffer,
    setTimeout,
    clearTimeout,
  });
  let result;
  exports.default({
    exec: async () => ({ code: 1, stdout: "" }),
    getAllTools: () => builtin,
    on: (name, handler) => { if (name === "tool_result") result = handler; },
    registerTool: () => {},
  });
  results.push(result);
}
const event = (index) => ({
  type: "tool_result", toolName: "bash", toolCallId: "call-" + index, input: { command },
  isError: false, structuredContent: { output: "", truncated: false, exit_code: 0, wall_time_seconds: 0.1 },
});
const ctx = { cwd, sessionManager: { getSessionId: () => "sess-1" } };
Promise.all(results.map((handler, index) => handler(event(index), ctx))).then(() => {
  process.stdout.write(JSON.stringify({ names }));
});
"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "navori-rust-pi-fp-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(fs::canonicalize(path)?))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

fn commit(dir: &Path, message: &str) -> TestResult {
    git(
        dir,
        &[
            "-c",
            "user.email=a@b.c",
            "-c",
            "user.name=n",
            "commit",
            "-qm",
            message,
        ],
    )
}

fn write(path: &Path, body: &str) -> TestResult {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, body)?;
    Ok(())
}

/// A git repo with one empty commit and `a.txt`.
fn project(dir: &Path) -> TestResult {
    git(dir, &["init", "-q", "-b", "master"])?;
    git(
        dir,
        &[
            "-c",
            "user.email=a@b.c",
            "-c",
            "user.name=n",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    )?;
    write(&dir.join("a.txt"), "a\n")
}

/// The acceptance index row the recorder matches the bash call against.
fn index(dir: &Path, binding: Option<(&str, &str)>) -> TestResult {
    let state = dir.join(STATE);
    let mut row = format!("{COMMAND}\tdemo\tA1\t{}", state.display());
    if let Some((json, stage)) = binding {
        row = format!("{row}\t{json}\t{stage}");
    }
    write(&state.join("acceptance-index"), &format!("{row}\n"))
}

/// The pinned Pi runtime the extension verifies, from `packages/cli/package.json`.
fn pinned_pi_version() -> Result<String, Box<dyn Error>> {
    let manifest = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/cli/package.json"),
    )?;
    let value: serde_json::Value = serde_json::from_str(&manifest)?;
    value["devDependencies"]["@earendil-works/pi-coding-agent"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "packages/cli lacks the pinned Pi runtime".into())
}

/// Runs the rendered extension `loads` times against `dir`; returns the scratch index names it
/// asked git for.
fn record(dir: &Path, loads: u32) -> Result<Vec<String>, Box<dyn Error>> {
    let scratch = TempDir::new("driver")?;
    let extension = scratch.0.join("navori.ts");
    write(
        &extension,
        &render_pi_extension(&[], &PiKnowledgeGrants::default(), None),
    )?;
    let driver = scratch.0.join("driver.cjs");
    write(&driver, DRIVER)?;
    let out = Command::new("node")
        .arg(&driver)
        .arg(&extension)
        .arg(dir)
        .arg(loads.to_string())
        .arg(pinned_pi_version()?)
        .arg(COMMAND)
        .output()?;
    if !out.status.success() {
        return Err(format!("driver failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    Ok(parsed["names"]
        .as_array()
        .ok_or("driver printed no names")?
        .iter()
        .filter_map(|n| n.as_str().map(str::to_owned))
        .collect())
}

/// Every line the recorder appended to the feature's evidence log.
fn evidence_lines(dir: &Path) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
    let path = dir.join(STATE).join("workplan_demo.evidence.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}

/// The tree [`fingerprint_tree`] computes for `dir`.
fn rust_fingerprint(dir: &Path, stage: Option<&str>) -> Result<String, Box<dyn Error>> {
    let env = process_env();
    let git = Git {
        runner: &RealRunner,
        env: &env,
        deadline: None,
    };
    let options = FingerprintOptions {
        stage_path: stage,
        legacy: false,
    };
    match fingerprint_tree(&git, dir, options) {
        Fingerprint::Ok(tree) => Ok(tree),
        other => Err(format!("fingerprint_tree failed: {other:?}").into()),
    }
}

fn recorded_tree(line: &serde_json::Value) -> Result<String, Box<dyn Error>> {
    line["worktreeTree"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "the recorded line has no worktreeTree".into())
}

// Covers: R7
#[test]
fn the_extension_port_yields_the_same_tree_as_fingerprint_tree_on_a_mixed_fixture_repo()
-> TestResult {
    let tmp = TempDir::new("mixed")?;
    let dir = &tmp.0;
    project(dir)?;
    write(&dir.join("tracked.txt"), "one\n")?;
    write(&dir.join("gone.txt"), "bye\n")?;
    write(&dir.join("run.sh"), "#!/bin/sh\n")?;
    fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755))?;
    symlink("tracked.txt", dir.join("link"))?;
    git(dir, &["add", "-A"])?;
    commit(dir, "base")?;
    write(&dir.join("tracked.txt"), "two\n")?;
    fs::remove_file(dir.join("gone.txt"))?;
    write(&dir.join("untracked.txt"), "new\n")?;
    write(&dir.join("sub/deep file.txt"), "d\n")?;
    symlink("untracked.txt", dir.join("link2"))?;
    fs::set_permissions(dir.join("untracked.txt"), fs::Permissions::from_mode(0o755))?;
    index(dir, None)?;

    record(dir, 1)?;

    let lines = evidence_lines(dir)?;
    assert_eq!(lines.len(), 1);
    let recorded = recorded_tree(&lines[0])?;
    assert!(!recorded.is_empty());
    assert_eq!(recorded, rust_fingerprint(dir, None)?);
    Ok(())
}

// Covers: R7
#[test]
fn concurrent_extension_fingerprints_agree_and_leave_no_scratch_index_behind() -> TestResult {
    let tmp = TempDir::new("concurrent")?;
    let dir = &tmp.0;
    project(dir)?;
    index(dir, None)?;

    let names = record(dir, 2)?;

    // Two loads in one process (fresh module counters) must never pick the same scratch index.
    assert!(names.len() >= 2, "scratch names: {names:?}");
    let mut unique = names.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), names.len(), "scratch names: {names:?}");
    let trees: Vec<String> = evidence_lines(dir)?
        .iter()
        .map(recorded_tree)
        .collect::<Result<_, _>>()?;
    assert!(!trees.is_empty());
    let expected = rust_fingerprint(dir, None)?;
    assert!(trees.iter().all(|tree| *tree == expected), "{trees:?}");
    let leftovers: Vec<String> = fs::read_dir(dir.join(".git"))?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("navori-fp-index"))
        .collect();
    assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
    Ok(())
}

/// A stage directory with valid lifecycle files.
fn stage(dir: &Path, path: &str) -> TestResult {
    write(&dir.join(path).join("state.json"), "{}\n")?;
    write(&dir.join(path).join("STATUS.md"), "# status\n")
}

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const STAGE: &str = "specs/_master/02-demo";

fn binding_json(generation: u32) -> String {
    format!(
        r#"{{"policy":"deliveries-content-v1","authorityGeneration":{generation},"stagePath":"{STAGE}","sourceIdentity":"{HASH}","baselineIdentity":"{HASH}","queueIdentity":"{HASH}","qualifiedId":"P1.A2","criterionIdentity":"{HASH}"}}"#
    )
}

fn binding(generation: u32) -> Result<DeliveryBinding, Box<dyn Error>> {
    let value: JsValue = parse(&binding_json(generation)).ok_or("binding is not JSON")?;
    DeliveryBinding::parse(&value).ok_or_else(|| "binding does not parse".into())
}

/// `plan update`'s verdict on the criterion, under `binding`.
fn verdict(
    dir: &Path,
    binding: Option<&DeliveryBinding>,
) -> Result<EvidenceVerdict, Box<dyn Error>> {
    let cwd = dir.to_str().ok_or("non-UTF-8 temp dir")?;
    let root = resolve_state_root(cwd, cwd, "demo", None).map_err(|_| "no state root")?;
    let env = process_env();
    let git = Git {
        runner: &RealRunner,
        env: &env,
        deadline: None,
    };
    validate_evidence(
        &git,
        &ValidateInput {
            root: &root,
            feature: "demo",
            id: "A1",
            command: COMMAND,
            expected: "exit0",
            impl_worktree: None,
            delivery_binding: binding,
            current: None,
        },
    )
    .ok_or_else(|| "validate_evidence could not judge the line".into())
}

// Covers: R7
#[test]
fn a_delivery_row_the_extension_records_validates_only_under_its_binding() -> TestResult {
    let tmp = TempDir::new("delivery")?;
    let dir = &tmp.0;
    project(dir)?;
    stage(dir, STAGE)?;
    write(&dir.join("progress/current.md"), "state\n")?;
    index(dir, Some((&binding_json(1), STAGE)))?;

    record(dir, 1)?;

    let lines = evidence_lines(dir)?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["fp"], 2);
    assert_eq!(
        recorded_tree(&lines[0])?,
        rust_fingerprint(dir, Some(STAGE))?
    );
    // Lifecycle and progress writes after the run (delivery-criterion itself) must not stale the proof.
    write(&dir.join(STAGE).join("state.json"), "{\"criteria\":[]}\n")?;
    write(&dir.join(STAGE).join("STATUS.md"), "# changed\n")?;
    write(&dir.join("progress/current.md"), "next\n")?;

    let accepted = verdict(dir, Some(&binding(1)?))?;
    assert!(
        matches!(accepted, EvidenceVerdict::Ok(_)),
        "same binding: {accepted:?}"
    );
    let other_generation = verdict(dir, Some(&binding(2)?))?;
    assert!(
        matches!(other_generation, EvidenceVerdict::Failed { .. }),
        "another authority generation: {other_generation:?}"
    );
    let unbound = verdict(dir, None)?;
    assert!(
        matches!(unbound, EvidenceVerdict::Failed { .. }),
        "no binding: {unbound:?}"
    );
    Ok(())
}
