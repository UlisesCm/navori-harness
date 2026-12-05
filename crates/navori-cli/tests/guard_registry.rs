//! Spec 0057 T28 (R11, R13): guard-destructive through the production registry. The rendered
//! copies of every engine, signed for the compiled implementation, answer through `navori-rust`
//! exactly as the shell does, and a native decision audits like the shell's exit trap.

use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "../../navori-hooks/tests/support/codex_render.rs"]
mod codex_render;

use navori_cli::hook::{Mode, run_with};
// The child runs the real native hook to assert verdict parity, not latency (R17): the knob keeps
// a loaded gate's probe deadline out of it (#1901, #1920), passed explicitly past `env_clear()`.
use navori_cli::hook_facts::{PROBE_EXTRA_MS_CAP, PROBE_EXTRA_MS_VAR};
use navori_core::integrity::script_hash;
use navori_core::manifest::Manifest;

type TestResult = Result<(), Box<dyn Error>>;

const ROUTING: &str = "scripts/guard-search-routing.sh";
const CHILD: &str = "NAVORI_GUARD_REGISTRY_CHILD";
const ENGINES: [&str; 3] = [".claude", ".codex", ".pi/navori"];

fn workspace() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

fn implementation() -> Result<&'static str, Box<dyn Error>> {
    Ok(navori_hooks::compiled::implementation_hash("guard-destructive").ok_or("compiled hash")?)
}

/// The production `crates/ported.json` entry (blocks, deps and `optionalBlocks` as shipped), in
/// `mode`, for the implementation compiled into this test.
fn manifest(mode: &str) -> Result<Manifest, Box<dyn Error>> {
    let shipped: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(workspace().join("crates/ported.json"))?)?;
    let mut entry = shipped["hooks"]["guard-destructive"].clone();
    assert!(
        entry["optionalBlocks"].is_object(),
        "production entry has optionalBlocks"
    );
    entry["mode"] = mode.into();
    entry["impl"] = implementation()?.into();
    Ok(Manifest::parse(
        &serde_json::json!({"schema":2, "commands":[], "hooks":{"guard-destructive":entry}})
            .to_string(),
    )?)
}

/// How a rendered copy is installed under a project.
#[derive(Clone, Copy, PartialEq)]
enum Variant {
    /// tgrep on: lane block present, routing script installed, signed with it.
    On,
    /// tgrep off: no lane block, no routing script, signed without deps.
    Off,
    /// tgrep off but signed as if the routing script applied.
    OffSignedWithDep,
    /// tgrep on, signed with the dep, routing script missing on disk.
    OnWithoutRouting,
    /// tgrep on and signed, then the lane block is stripped without re-signing.
    OnStripped,
}

/// The script without its `tgrep-search-lane` block (and the blank line that follows it).
fn strip_lane(script: &str) -> String {
    let mut out = Vec::new();
    let mut inside = false;
    let mut skip_blank = false;
    for line in script.split_inclusive('\n') {
        if line.starts_with("# navori:managed start id=\"tgrep-search-lane\" ") {
            inside = true;
        }
        if inside {
            inside = !line.starts_with("# navori:managed end id=\"tgrep-search-lane\"");
            skip_blank = !inside;
            continue;
        }
        if skip_blank && line == "\n" {
            skip_blank = false;
            continue;
        }
        skip_blank = false;
        out.push(line);
    }
    out.concat()
}

/// Install each engine's rendered copy and its search-routing script under `project`, signed
/// for the compiled implementation as the renderer signs it.
fn install(project: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    ENGINES
        .iter()
        .map(|engine| install_engine(project, engine, Variant::On))
        .collect()
}

/// Install one engine's copy as `variant` describes.
fn install_engine(
    project: &Path,
    engine: &str,
    variant: Variant,
) -> Result<PathBuf, Box<dyn Error>> {
    let zero = "0".repeat(64);
    // This repository no longer renders Codex (`dev` dropped it in 318d5eff): its lane
    // reads the Codex mirror rendered for this test binary.
    let rendered_root = if engine == ".codex" {
        codex_render::codex_root()?.to_path_buf()
    } else {
        workspace().to_path_buf()
    };
    let routing = fs::read(rendered_root.join(engine).join(ROUTING))?;
    if !matches!(variant, Variant::Off | Variant::OnWithoutRouting) {
        let dest = project.join(engine).join(ROUTING);
        fs::create_dir_all(dest.parent().ok_or("scripts")?)?;
        fs::write(&dest, &routing)?;
    }
    let rendered = fs::read_to_string(
        rendered_root
            .join(engine)
            .join("hooks/guard-destructive.sh"),
    )?;
    // A checkout copy may already carry the renderer's signature: sign its body again
    // for the implementation compiled into this test.
    let body = match rendered.split_once('\n') {
        Some((first, body)) if first.starts_with("# navori:native-hook ") => body,
        _ => rendered.as_str(),
    };
    let source = if matches!(variant, Variant::Off | Variant::OffSignedWithDep) {
        strip_lane(body)
    } else {
        body.to_owned()
    };
    let unsigned = format!(
        "# navori:native-hook v=1 file=sha256:{zero} impl={}\n{source}",
        implementation()?
    );
    let deps: Vec<&[u8]> = if variant == Variant::Off {
        vec![]
    } else {
        vec![&routing]
    };
    let hash = script_hash(unsigned.as_bytes(), &deps).ok_or("metadata")?;
    let mut signed = unsigned.replacen(&zero, &hash[7..], 1);
    if variant == Variant::OnStripped {
        signed = strip_lane(&signed);
    }
    let script = project.join(engine).join("hooks/guard-destructive.sh");
    fs::create_dir_all(script.parent().ok_or("hooks")?)?;
    fs::write(&script, signed)?;
    Ok(script)
}

fn payload(cwd: &str, command: &str) -> Vec<u8> {
    serde_json::json!({
        "session_id":"s1", "cwd":cwd, "hook_event_name":"PreToolUse", "tool_name":"Bash",
        "tool_input":{"command":command}
    })
    .to_string()
    .into_bytes()
}

fn native(
    script: &Path,
    manifest: &Manifest,
    mode: Mode,
    payload: &[u8],
) -> (u8, Vec<u8>, Vec<u8>) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let argv = vec![
        OsString::from("--via-script"),
        script.as_os_str().to_owned(),
    ];
    let code = run_with(
        &argv,
        manifest,
        &*navori_cli::hook::NATIVE_HOOKS,
        mode,
        &mut &payload[..],
        &mut stdout,
        &mut stderr,
    );
    (code, stdout, stderr)
}

fn shell(script: &Path, payload: &[u8]) -> Result<std::process::Output, Box<dyn Error>> {
    let mut child = Command::new("bash")
        .arg(script)
        .env("NAVORI_HOOK_IMPL", "shell")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    io::Write::write_all(&mut child.stdin.take().ok_or("stdin")?, payload)?;
    Ok(child.wait_with_output()?)
}

/// Spool events with the per-run `ms` and `tsMs` removed, in file-name order.
fn spool_events(spool: &Path) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
    let mut names: Vec<PathBuf> = fs::read_dir(spool)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<_>>()?;
    names.sort();
    names
        .iter()
        .map(|path| {
            let mut event: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
            let metadata = event["metadata"].as_object_mut().ok_or("metadata")?;
            metadata.remove("ms");
            metadata.remove("tsMs");
            Ok(event)
        })
        .collect()
}

fn clear(spool: &Path) -> TestResult {
    for entry in fs::read_dir(spool)? {
        fs::remove_file(entry?.path())?;
    }
    Ok(())
}

/// Sibling projects of the scratch root, one per negative or tgrep-off install.
const VARIANT_DIRS: [(&str, Variant); 4] = [
    ("off", Variant::Off),
    ("off-signed-with-dep", Variant::OffSignedWithDep),
    ("on-without-routing", Variant::OnWithoutRouting),
    ("on-stripped", Variant::OnStripped),
];

/// The guard of a repo without the tgrep plugin decides natively (#1880), and every way of
/// disagreeing with the signed bytes still defers.
fn variants(root: &Path, project: &Path) -> TestResult {
    let cwd = project.to_string_lossy().into_owned();
    let active = manifest("active")?;
    let script = |dir: &str| root.join(dir).join(".claude/hooks/guard-destructive.sh");

    // tgrep off: signed without the routing script, which is absent. A recursive delete of the
    // filesystem root is blocked natively, never deferred.
    let off = script("off");
    assert!(!root.join("off/.claude").join(ROUTING).exists());
    let (code, _, stderr) = native(&off, &active, Mode::Rust, &payload(&cwd, "rm -rf /"));
    let stderr = String::from_utf8_lossy(&stderr);
    assert_eq!(code, 2, "{stderr}");
    assert!(!stderr.contains("hook deferred"), "{stderr}");
    for command in [
        "git status",
        "git reset --hard",
        "grep -rn foo .",
        "rm -rf /",
    ] {
        let case = payload(&cwd, command);
        let (code, stdout, stderr) = native(&off, &active, Mode::Rust, &case);
        let oracle = shell(&off, &case)?;
        assert_eq!(
            (Some(i32::from(code)), &stdout, &stderr),
            (oracle.status.code(), &oracle.stdout, &oracle.stderr),
            "{command}"
        );
        assert!(!String::from_utf8_lossy(&stderr).contains("guard-search-routing"));
    }

    // Negatives: each still defers (Rust mode: exit 1 with the cause).
    for (dir, cause) in [
        (
            "on-without-routing",
            "hook deferred: hook dependency escapes its engine root or is unavailable",
        ),
        ("on-stripped", "hook integrity mismatch"),
        ("off-signed-with-dep", "hook integrity mismatch"),
    ] {
        let (code, _, stderr) = native(
            &script(dir),
            &active,
            Mode::Rust,
            &payload(&cwd, "rm -rf /"),
        );
        let stderr = String::from_utf8_lossy(&stderr);
        assert_eq!(code, 1, "{dir}: {stderr}");
        assert!(stderr.contains(cause), "{dir}: {stderr}");
    }
    Ok(())
}

/// Child half, in the scratch project with a clean environment.
fn child(project: &Path) -> TestResult {
    variants(project.parent().ok_or("root")?, project)?;
    let cwd = project.to_string_lossy().into_owned();
    let scripts: Vec<PathBuf> = ENGINES
        .iter()
        .map(|engine| project.join(engine).join("hooks/guard-destructive.sh"))
        .collect();
    let active = manifest("active")?;
    let mut nul = payload(&cwd, "git push --force origin dev");
    nul.insert(12, 0);
    let mut cases: Vec<Vec<u8>> = [
        "git status",
        "",
        "rm -rf /",
        ":(){ :|:& };:",
        "git push --force origin dev",
        "git commit --no-verify -m x",
        "echo x > CLAUDE.md",
        "git reset --hard",
        "git clean -fdx",
        "grep -rn foo .",
        "engram delete x",
        "cp a .claude/settings.json",
    ]
    .iter()
    .map(|command| payload(&cwd, command))
    .collect();
    cases.push(nul);
    cases.push(b"{".to_vec());
    let mut mismatches = Vec::new();
    for script in &scripts {
        for case in &cases {
            let (code, stdout, stderr) = native(script, &active, Mode::Rust, case);
            let oracle = shell(script, case)?;
            if (Some(i32::from(code)), &stdout, &stderr)
                != (oracle.status.code(), &oracle.stdout, &oracle.stderr)
            {
                mismatches.push(format!(
                    "{} {}\n  shell: {:?} {:?} {:?}\n  rust:  {code} {:?} {:?}",
                    script.display(),
                    String::from_utf8_lossy(case),
                    oracle.status.code(),
                    String::from_utf8_lossy(&oracle.stdout),
                    String::from_utf8_lossy(&oracle.stderr),
                    String::from_utf8_lossy(&stdout),
                    String::from_utf8_lossy(&stderr),
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));

    // A native decision records the event the shell's exit trap records; shadow only the shell.
    let audits = Path::new(&std::env::var_os("NAVORI_AUDITS_ROOT").ok_or("audit root")?)
        .join(project.file_name().ok_or("project name")?);
    let spool = audits.join("spool-s1");
    let claude = scripts.first().ok_or("claude copy")?;
    for (command, verdict) in [
        ("rm -rf /", "block"),
        ("git push origin feature", "allow"),
        ("git status", "skip"),
    ] {
        let case = payload(&cwd, command);
        clear(&spool)?;
        native(claude, &active, Mode::Rust, &case);
        let decided = spool_events(&spool)?;
        assert_eq!(decided.len(), 1, "{command}");
        assert_eq!(decided[0]["metadata"]["verdict"], verdict, "{command}");
        assert_eq!(decided[0]["metadata"]["tool"], "Bash", "{command}");
        shell(claude, &case)?;
        let both = spool_events(&spool)?;
        assert_eq!(both.len(), 2, "{command}");
        assert_eq!(both[0], both[1], "{command}");
        clear(&spool)?;
        native(claude, &manifest("shadow")?, Mode::Auto, &case);
        assert_eq!(spool_events(&spool)?, decided, "{command}");
    }
    Ok(())
}

// Covers: R11, R13
#[test]
fn el_registro_de_produccion_responde_como_cada_copia_renderizada() -> TestResult {
    if let Some(project) = std::env::var_os(CHILD) {
        return child(Path::new(&project));
    }
    // Outside the checkout: under `/.claude/worktrees/` the audit transport would map the
    // project's cwd to the parent repository (as the shell and the TS do).
    let root = std::env::temp_dir().join(format!("navori-guard-registry-{}", std::process::id()));
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    let project = root.join("project");
    fs::create_dir_all(&project)?;
    let project = fs::canonicalize(&project)?;
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&project)
        .status()?;
    assert!(status.success());
    install(&project)?;
    for (dir, variant) in VARIANT_DIRS {
        install_engine(&root.join(dir), ".claude", variant)?;
    }
    let audits = root.join("audits");
    let spool = audits.join("project/spool-s1");
    fs::create_dir_all(&spool)?;
    fs::write(audits.join("project/session-s1.log"), "")?;
    for dir in [&audits, &audits.join("project"), &spool] {
        fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    }
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "el_registro_de_produccion_responde_como_cada_copia_renderizada",
            "--nocapture",
        ])
        .current_dir(&project)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env(PROBE_EXTRA_MS_VAR, PROBE_EXTRA_MS_CAP.to_string())
        .env("HOME", &root)
        .env("PWD", &project)
        .env("LC_ALL", "C")
        .env("CLAUDE_PROJECT_DIR", &project)
        .env("NAVORI_AUDITS_ROOT", &audits)
        .env(CHILD, &project)
        .output()?;
    let _ = fs::remove_dir_all(&root);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    let _ = io::stdout().flush();
    Ok(())
}
