//! Spec 0073 file lane of the rendered Pi extension: the overlay's Edit/Write rules are evaluated by
//! the real `tool_call` handler under Node (`support/pi_extension_harness.mjs`), on the path Pi will
//! write (`@`, `~`, `file://`, `../`, case, symlinks, `HOME` under a symlinked `/tmp`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use navori_core::autonomy::overlay::permission_overlay;
use navori_core::js_json::parse;
use navori_core::render::pi_extension::{PiFileRules, render_pi_extension};
use serde_json::{Value, json};

type TestResult = Result<(), String>;

const CONFIG: &str = r#"{"name":"x","engines":["pi"],"autonomy":{"mode":"orchestrated"}}"#;
const PHRASE: &str = "yes, run it";
static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A scratch project: `<base>/repo` (cwd), `<base>/home` (HOME) and the rendered extension. The
/// base lives under `/tmp`, a symlink to `/private/tmp` on macOS, so real and given paths differ.
struct World {
    base: PathBuf,
    repo: PathBuf,
    home: PathBuf,
    extension: PathBuf,
}

impl World {
    fn new(autonomy: bool) -> Result<Self, String> {
        let base = PathBuf::from("/tmp").join(format!(
            "navori-pi-rules-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let repo = base.join("repo");
        let home = base.join("home");
        fs::create_dir_all(repo.join(".pi")).map_err(|e| e.to_string())?;
        fs::create_dir_all(home.join(".navori/autonomy/r")).map_err(|e| e.to_string())?;
        fs::write(
            repo.join(".pi/navori.json"),
            r#"{"schemaVersion":2,"hooks":[],"ownedPaths":[]}"#,
        )
        .map_err(|e| e.to_string())?;
        fs::write(home.join(".navori/autonomy/r/consent.json"), "{}").map_err(|e| e.to_string())?;
        let rules = if autonomy { Some(file_rules()?) } else { None };
        let extension = base.join("extension.ts");
        fs::write(
            &extension,
            render_pi_extension(&[], &Vec::new(), rules.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            base,
            repo,
            home,
            extension,
        })
    }

    fn store(&self) -> PathBuf {
        self.home.join(".navori/autonomy/r/consent.json")
    }

    /// One `tool_call` of `tool` on `path`; returns the handler's `{result, asked}`.
    fn call(&self, tool: &str, path: &str, ui: Option<&str>, child: bool) -> Result<Value, String> {
        let harness =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/pi_extension_harness.mjs");
        let mut command = Command::new("node");
        command
            .arg(harness)
            .arg(&self.extension)
            .env("HOME", &self.home)
            .env_remove("USERPROFILE")
            .env_remove("NAVORI_PI_CHILD_DEPTH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if child {
            command.env("NAVORI_PI_CHILD_DEPTH", "1");
        }
        let mut process = command
            .spawn()
            .map_err(|e| format!("cannot start node: {e}"))?;
        let request = json!({
            "event": {
                "toolName": tool,
                "toolCallId": "t1",
                "input": { "path": path, "content": "x" },
            },
            "ctx": { "cwd": self.repo, "hasUI": ui.is_some(), "phrase": ui },
        });
        process
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(request.to_string().as_bytes())
            .map_err(|e| e.to_string())?;
        let out = process.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "harness failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("bad harness output: {e}"))
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// The Edit/Write rules of the real overlay (orchestrated), as the engine hands them to the lane.
fn file_rules() -> Result<PiFileRules, String> {
    let config = parse(CONFIG).ok_or("config parses")?;
    let overlay = permission_overlay(&config).ok_or("autonomy key gives an overlay")?;
    let keep = |rules: &[&str]| -> Vec<String> {
        rules
            .iter()
            .filter(|r| r.starts_with("Edit(") || r.starts_with("Write("))
            .map(|r| (*r).to_owned())
            .collect()
    };
    Ok(PiFileRules {
        deny: keep(&overlay.deny),
        ask: keep(&overlay.ask),
    })
}

fn blocked(value: &Value) -> Option<String> {
    let result = value.get("result")?;
    (result.get("block")? == &json!(true))
        .then(|| result["reason"].as_str().unwrap_or("").to_owned())
}

fn expect_deny(world: &World, tool: &str, path: &str) -> TestResult {
    let value = world.call(tool, path, Some(PHRASE), false)?;
    match blocked(&value) {
        Some(reason) if reason.contains("autonomy") && reason.contains("Do not retry") => Ok(()),
        other => Err(format!(
            "{tool} {path}: expected an autonomy deny, got {other:?} / {value}"
        )),
    }
}

#[test]
fn pi_file_rules_deny_the_consent_store_by_every_spelling() -> TestResult {
    let world = World::new(true)?;
    let store = world.store();
    let abs = store.display().to_string();
    let real = fs::canonicalize(&store).map_err(|e| e.to_string())?;
    let spellings = [
        abs.clone(),
        real.display().to_string(),
        "~/.navori/autonomy/r/consent.json".to_owned(),
        "~/.navori/autonomy/new-repo/consent.json".to_owned(),
        "@~/.navori/autonomy/r/consent.json".to_owned(),
        "../home/.navori/autonomy/r/consent.json".to_owned(),
        format!("file://{abs}"),
        format!("@file://{abs}"),
        abs.to_uppercase(),
        "~/.NAVORI/Autonomy/R/Consent.json".to_owned(),
    ];
    for tool in ["write", "edit"] {
        for path in &spellings {
            expect_deny(&world, tool, path)?;
        }
    }
    Ok(())
}

#[test]
fn pi_file_rules_deny_symlinks_into_the_store_live_and_dangling() -> TestResult {
    let world = World::new(true)?;
    std::os::unix::fs::symlink(world.store(), world.repo.join("live"))
        .map_err(|e| e.to_string())?;
    std::os::unix::fs::symlink(
        world.home.join(".navori/autonomy/r/missing.json"),
        world.repo.join("dangling"),
    )
    .map_err(|e| e.to_string())?;
    std::os::unix::fs::symlink(world.home.join(".navori/autonomy"), world.repo.join("dir"))
        .map_err(|e| e.to_string())?;
    for tool in ["write", "edit"] {
        for path in [
            "live",
            "dangling",
            "dir/r/consent.json",
            "dir/fresh/consent.json",
        ] {
            expect_deny(&world, tool, path)?;
        }
    }
    Ok(())
}

/// `<dir>/lnk` is a symlink to `<base>/elsewhere/deep`: textually `lnk/..` is `<dir>`, physically
/// it is `<base>/elsewhere`. Pi resolves `..` textually, so the lane must too.
fn link_dir(world: &World, dir: &Path) -> Result<(), String> {
    let deep = world.base.join("elsewhere/deep");
    fs::create_dir_all(&deep).map_err(|e| e.to_string())?;
    std::os::unix::fs::symlink(&deep, dir.join("lnk")).map_err(|e| e.to_string())
}

#[test]
fn pi_file_rules_dotdot_after_a_symlinked_dir_is_resolved_textually_like_pi() -> TestResult {
    let world = World::new(true)?;
    link_dir(&world, &world.base)?;
    link_dir(&world, &world.repo)?;
    let base = world.base.display().to_string();
    let store = ".navori/autonomy/r/consent.json";
    for tool in ["write", "edit"] {
        for path in [
            format!("{base}/lnk/../home/{store}"),
            format!("lnk/../../home/{store}"),
            format!("@{base}/lnk/../home/{store}"),
            format!("file://{base}/lnk/../home/{store}"),
        ] {
            expect_deny(&world, tool, &path)?;
        }
    }
    for path in [
        format!("{base}/lnk/../repo/navori.config.json"),
        "lnk/../navori.config.json".to_owned(),
    ] {
        let value = world.call("write", &path, Some(PHRASE), false)?;
        assert_eq!(value["asked"], json!(true), "{path}: {value}");
    }
    Ok(())
}

#[test]
fn pi_file_rules_home_outside_the_store_and_other_paths_are_not_denied() -> TestResult {
    let world = World::new(true)?;
    for path in [
        "src/main.rs",
        "../home/.navori/other.json",
        "~/.navori/autonomy-notes.json",
    ] {
        let value = world.call("write", path, None, false)?;
        assert_eq!(value["result"], Value::Null, "{path}: {value}");
        assert_eq!(value["asked"], json!(false), "{path}");
    }
    Ok(())
}

#[test]
fn pi_file_rules_ask_for_flight_rules_and_config_needs_the_typed_phrase() -> TestResult {
    let world = World::new(true)?;
    for tool in ["write", "edit"] {
        for path in [".navori/flight-rules.json", "navori.config.json"] {
            // No UI: refused.
            let value = world.call(tool, path, None, false)?;
            let reason = blocked(&value).ok_or(format!("{tool} {path} without UI: {value}"))?;
            assert!(reason.contains("no interactive UI"), "{reason}");
            // A child session: refused.
            let value = world.call(tool, path, Some(PHRASE), true)?;
            let reason = blocked(&value).ok_or(format!("{tool} {path} child: {value}"))?;
            assert!(reason.contains("headless Navori children"), "{reason}");
            // Wrong phrase: refused, and the question was asked.
            let value = world.call(tool, path, Some("sure"), false)?;
            assert!(
                blocked(&value).is_some(),
                "{tool} {path} wrong phrase: {value}"
            );
            assert_eq!(value["asked"], json!(true));
            // UI and the typed phrase: allowed.
            let value = world.call(tool, path, Some(PHRASE), false)?;
            assert_eq!(value["result"], Value::Null, "{tool} {path}: {value}");
            assert_eq!(value["asked"], json!(true));
        }
    }
    // The same files through other spellings still ask.
    let abs = world.repo.join("navori.config.json").display().to_string();
    for path in [
        abs.clone(),
        format!("@{abs}"),
        format!("file://{abs}"),
        "./sub/../navori.config.json".to_owned(),
    ] {
        let value = world.call("write", &path, Some(PHRASE), false)?;
        assert_eq!(value["asked"], json!(true), "{path}: {value}");
    }
    Ok(())
}

#[test]
fn pi_file_rules_another_file_in_the_repo_asks_nothing() -> TestResult {
    let world = World::new(true)?;
    for path in ["src/lib.rs", "navori.config.json.bak", ".navori/other.json"] {
        let value = world.call("write", path, Some(PHRASE), false)?;
        assert_eq!(value["result"], Value::Null, "{path}: {value}");
        assert_eq!(value["asked"], json!(false), "{path}");
    }
    Ok(())
}

#[test]
fn pi_file_rules_without_the_autonomy_key_the_store_write_is_not_blocked_by_this_lane() -> TestResult
{
    let world = World::new(false)?;
    let abs = world.store().display().to_string();
    for path in [abs, "~/.navori/autonomy/r/consent.json".to_owned()] {
        let value = world.call("write", &path, Some(PHRASE), false)?;
        assert_eq!(value["result"], Value::Null, "{path}: {value}");
    }
    let value = world.call("write", "navori.config.json", Some(PHRASE), false)?;
    assert_eq!(value["asked"], json!(false), "{value}");
    Ok(())
}
