//! #2077: stops the TS CLI never had. A registry write orders its entries under any default
//! locale and with non-ASCII paths, `HOME` falls back to the passwd entry, and `add` / `remove`
//! refresh the registry name instead of stopping. Every case runs in its own temp HOME.

#![cfg(unix)] // a Windows host refuses a repo without `project.platforms` win32 (69), pinned by win32_gate (#2095)

#![allow(
    clippy::disallowed_methods,
    reason = "test fixtures mutate the filesystem directly"
)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Output, Stdio};

type TestResult = Result<(), Box<dyn Error>>;

const BIN: &str = env!("CARGO_BIN_EXE_navori-rust");
const CONFIG: &str = r#"{"name":"demo","preset":"custom","engines":["claude"],"language":"en","plugins":{"tgrep":{"enabled":true}}}"#;

/// A temp tree with a `home` (holding `.navori`) and a backup root.
struct World {
    dir: PathBuf,
    home: PathBuf,
    backups: PathBuf,
}

impl World {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "registry-locale-home-{name}-{}",
            std::process::id()
        ));
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        let world = Self {
            home: dir.join("home"),
            backups: dir.join("backups"),
            dir,
        };
        fs::create_dir_all(world.home.join(".navori"))?;
        fs::create_dir_all(&world.backups)?;
        Ok(world)
    }

    /// A repo directory named `name` with a navori config.
    fn repo(&self, name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let repo = self.dir.join(name);
        fs::create_dir_all(&repo)?;
        fs::write(repo.join("navori.config.json"), CONFIG)?;
        Ok(fs::canonicalize(repo)?)
    }

    fn registry(&self) -> PathBuf {
        self.home.join(".navori/registry.json")
    }

    fn seed(&self, entries: &[(&Path, &str)]) -> Result<(), Box<dyn Error>> {
        let repos: Vec<String> = entries
            .iter()
            .map(|(path, name)| format!(r#"{{"path":{path:?},"name":"{name}"}}"#))
            .collect();
        fs::write(
            self.registry(),
            format!(r#"{{"repos":[{}]}}"#, repos.join(",")),
        )?;
        Ok(())
    }

    /// The binary in `cwd` with a clean environment, this HOME and these extra variables.
    fn run(&self, cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> std::io::Result<Output> {
        Process::new(BIN)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("NAVORI_BACKUP_ROOT", &self.backups)
            .env("NO_COLOR", "1")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// `render --all --prune` rewrites the registry sorted, so it needs the ordering the stop used to
/// refuse: a default locale without a model, or a repo path with `ñ`.
#[test]
fn the_registry_write_orders_under_an_unmodeled_locale() -> TestResult {
    let world = World::new("locale")?;
    let zeta = world.repo("zeta")?;
    let alpha = world.repo("alpha")?;
    let gone = world.dir.join("gone");
    fs::create_dir_all(&gone)?;
    world.seed(&[(&zeta, "zeta"), (&gone, "gone"), (&alpha, "alpha")])?;
    let out = world.run(
        &world.dir,
        &["render", "--all", "--prune"],
        &[("LANG", "fr_FR.UTF-8")],
    )?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = fs::read_to_string(world.registry())?;
    let (a, z) = (text.find("alpha"), text.find("zeta"));
    assert!(a.is_some() && z.is_some() && a < z, "{text}");
    assert!(!text.contains("gone"), "{text}");
    Ok(())
}

#[test]
fn the_registry_write_orders_a_non_ascii_repo_path() -> TestResult {
    let world = World::new("non-ascii")?;
    let zeta = world.repo("zeta")?;
    let accented = world.repo("ñandú")?;
    let gone = world.dir.join("gone");
    fs::create_dir_all(&gone)?;
    world.seed(&[(&zeta, "zeta"), (&gone, "gone"), (&accented, "ñandú")])?;
    let out = world.run(&world.dir, &["render", "--all", "--prune"], &[])?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = fs::read_to_string(world.registry())?;
    let (n, z) = (text.find("ñandú"), text.find("zeta"));
    assert!(n.is_some() && z.is_some() && n < z, "{text}");
    Ok(())
}

/// The registry entry of `repo`, as `(path, name)` pairs.
fn registry_names(world: &World) -> Result<Vec<String>, Box<dyn Error>> {
    let text = fs::read_to_string(world.registry())?;
    let parsed: serde_json::Value = serde_json::from_str(&text)?;
    Ok(parsed["repos"]
        .as_array()
        .ok_or("repos")?
        .iter()
        .filter_map(|r| r["name"].as_str().map(str::to_owned))
        .collect())
}

/// `add` and `remove` refresh a registry name that drifted from `config.name` (the TS did it in
/// the render they run) instead of stopping.
#[test]
fn add_refreshes_a_drifted_registry_name() -> TestResult {
    let world = World::new("add")?;
    let repo = world.dir.join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(
        repo.join("navori.config.json"),
        CONFIG.replace(r#","plugins":{"tgrep":{"enabled":true}}"#, ""),
    )?;
    let repo = fs::canonicalize(repo)?;
    world.seed(&[(&repo, "old")])?;
    let out = world.run(&repo, &["add", "tgrep", "--yes", "--skip-install"], &[])?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(fs::read_to_string(repo.join("navori.config.json"))?.contains("tgrep"));
    assert_eq!(registry_names(&world)?, ["demo"]);
    Ok(())
}

#[test]
fn remove_refreshes_a_drifted_registry_name() -> TestResult {
    let world = World::new("remove")?;
    let repo = world.repo("repo")?;
    world.seed(&[(&repo, "demo")])?;
    let rendered = world.run(&repo, &["render", "--apply"], &[])?;
    assert_eq!(rendered.status.code(), Some(0), "{rendered:?}");
    world.seed(&[(&repo, "old")])?;
    let out = world.run(&repo, &["remove", "tgrep", "--yes"], &[])?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(registry_names(&world)?, ["demo"]);
    Ok(())
}
