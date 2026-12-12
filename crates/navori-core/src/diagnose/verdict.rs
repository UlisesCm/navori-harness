//! Port of `computeHealthVerdict` (`commands/doctor.ts`, spec 0060 T23, R73, R76): every check
//! that flips `ok` and drives exit code 2, shared by `status` and `doctor`.
//!
//! Native subset, each exit to the TS an [`Unmodeled`]: a preset the loader delegates, text that
//! is not UTF-8 and the branches [`scan_codex_health`] lists (Codex health is native).

use std::path::Path;

use crate::config::Config;
use crate::diagnose::codex_health::{CodexHealth, scan_codex_health};
use crate::diagnose::health::{
    DuplicateMarker, JsonFile, MissingPlugin, Unmodeled, collect_missing_plugins,
    configured_engines, existing_workspaces, read_json_file, read_rendered_text,
    scan_duplicate_markers,
};
use crate::diagnose::native_hooks::{NativeHooksReport, scan_native_hooks};
use crate::js_json::JsValue;
use crate::posix::js_trim;
use crate::process::{Env, ProcessRunner};
use crate::render::assets;
use crate::render::monorepo::{effective_config_for_workspace, enabled_workspaces};
use crate::render::plugins::PluginsLoadResult;
use crate::render::presets::{AssetRoot, load_preset, resolve_preset};
use crate::render::trimmed::is_trimmed_harness;

/// Engines that materialize plugin blocks (`PLUGIN_BLOCK_ENGINES`).
const PLUGIN_BLOCK_ENGINES: [&str; 3] = ["claude", "codex", "pi"];

/// `MissingInvariant`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingInvariant {
    /// The load-bearing substring absent from the output.
    pub invariant: String,
    /// `plugin:<id>` or `preset:<id>`.
    pub source: String,
}

/// A preset extra whose source file is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingPresetFile {
    /// The extra's id.
    pub id: String,
    /// `path` of the TS row: where the file should be, relative to the repo root.
    pub path: String,
}

/// `CorruptedSettingsReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorruptedSettings {
    /// Always `.claude/settings.json`.
    pub path: String,
    /// Why it does not parse. Human text, not contract: the runtime's own message differs.
    pub error: String,
}

/// `HealthVerdict`, without the branches the native subset delegates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthVerdict {
    /// No hard issue: what `doctor` and `status` exit 0 on.
    pub ok: bool,
    /// `missingPlugins`.
    pub missing_plugins: Vec<MissingPlugin>,
    /// `corruptedSettings`: a `.claude/settings.json` that cannot be read or parsed.
    pub corrupted_settings: Vec<CorruptedSettings>,
    /// `missingInvariants`.
    pub missing_invariants: Vec<MissingInvariant>,
    /// A declared preset that resolves to nothing.
    pub missing_preset: Option<String>,
    /// `missingPresetFiles`.
    pub missing_preset_files: Vec<MissingPresetFile>,
    /// `duplicateMarkers`.
    pub duplicate_markers: Vec<DuplicateMarker>,
    /// `codexHealth`: `None` unless the config enables `codex` and `.codex/` exists. A malformed
    /// managed block and an untrusted project flip `ok`.
    pub codex_health: Option<CodexHealth>,
    /// `nativeHooks`: `None` outside git when nothing is declared. Its errors flip `ok`.
    pub native_hooks: Option<NativeHooksReport>,
}

fn member<'a>(value: &'a JsValue, key: &str) -> Option<&'a JsValue> {
    match value {
        JsValue::Object(object) => object.get(key),
        _ => None,
    }
}

/// A string array field, `[]` when absent.
fn strings(value: &JsValue, key: &str) -> Result<Vec<String>, Unmodeled> {
    match member(value, key) {
        None | Some(JsValue::Undefined) => Ok(Vec::new()),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                JsValue::String(text) => text.to_rust().ok_or(Unmodeled),
                _ => Err(Unmodeled),
            })
            .collect(),
        Some(_) => Err(Unmodeled),
    }
}

fn text_field(value: &JsValue, key: &str) -> Result<String, Unmodeled> {
    match member(value, key) {
        Some(JsValue::String(text)) => text.to_rust().ok_or(Unmodeled),
        _ => Err(Unmodeled),
    }
}

/// `config.preset`.
fn preset_id(config: &JsValue) -> Result<String, Unmodeled> {
    text_field(config, "preset")
}

/// `scanCorruptedSettings`: `.claude/settings.json` that exists but throws on read or parse (bad
/// JSON, a BOM, a directory, no permission).
fn scan_corrupted_settings(cwd: &Path) -> Result<Vec<CorruptedSettings>, Unmodeled> {
    let path = cwd.join(".claude/settings.json");
    if !path.exists() {
        return Ok(Vec::new());
    }
    Ok(match read_json_file(&path)? {
        JsonFile::Parsed(_) => Vec::new(),
        JsonFile::Broken(error) => vec![CorruptedSettings {
            path: ".claude/settings.json".to_owned(),
            error,
        }],
    })
}

/// `scanMissingInvariants(cwd, config)`: the root, then each existing workspace.
fn scan_missing_invariants(
    cwd: &Path,
    config: &Config,
    engines: &[String],
    plugins: &PluginsLoadResult,
) -> Result<Vec<MissingInvariant>, Unmodeled> {
    let mut missing = missing_invariants_at(cwd, &config.data, engines, plugins, "", false, "")?;
    // A trimmed workspace does not carry the root's skills, so an invariant that lives only in
    // one of them is found in the root's text (spec 0043 R10).
    let trimmed = is_trimmed_harness(&config.data);
    let workspaces = existing_workspaces(cwd, &config.data)?;
    let root_text = if trimmed && !workspaces.is_empty() {
        read_rendered_text(cwd, engines)?
    } else {
        String::new()
    };
    for workspace in enabled_workspaces(&config.data) {
        let Some((_, dir)) = workspaces.iter().find(|(path, _)| *path == workspace.path) else {
            continue;
        };
        let effective = effective_config_for_workspace(&config.data, &workspace);
        missing.extend(missing_invariants_at(
            dir,
            &effective,
            engines,
            plugins,
            &workspace.path,
            trimmed,
            &root_text,
        )?);
    }
    Ok(missing)
}

/// `missingInvariantsAt(scanCwd, config, pathPrefix, minimalHarness, rootText)`.
fn missing_invariants_at(
    cwd: &Path,
    config: &JsValue,
    engines: &[String],
    plugins: &PluginsLoadResult,
    prefix: &str,
    minimal_harness: bool,
    root_text: &str,
) -> Result<Vec<MissingInvariant>, Unmodeled> {
    let tag = |source: String| {
        if prefix.is_empty() {
            source
        } else {
            format!("{prefix} · {source}")
        }
    };
    let mut sources: Vec<(String, Vec<String>)> = Vec::new();
    let preset = preset_id(config)?;
    if let Some(loaded) = load_preset(&preset, cwd).map_err(|_| Unmodeled)? {
        let invariants = strings(&loaded.def, "invariants")?;
        if !invariants.is_empty() {
            sources.push((
                tag(format!("preset:{}", text_field(&loaded.def, "id")?)),
                invariants,
            ));
        }
    }
    if engines
        .iter()
        .any(|e| PLUGIN_BLOCK_ENGINES.contains(&e.as_str()))
    {
        for plugin in &plugins.loaded {
            let invariants = strings(&plugin.manifest, "invariants")?;
            if invariants.is_empty() {
                continue;
            }
            // A plugin whose only output is `injectInto` sub-blocks contributes nothing to a
            // trimmed workspace's own tree: its invariants live at the root.
            let inject_only = !plugin.skill_assets.is_empty()
                && plugin.skill_assets.iter().all(|s| s.inject_into.is_some());
            let no_managed = matches!(
                member(&plugin.manifest, "managed"),
                Some(JsValue::Array(items)) if items.is_empty()
            );
            if !prefix.is_empty() && minimal_harness && no_managed && inject_only {
                continue;
            }
            sources.push((tag(format!("plugin:{}", plugin.dir)), invariants));
        }
    }
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let own = read_rendered_text(cwd, engines)?;
    if js_trim(&own).is_empty() {
        return Ok(Vec::new());
    }
    let output = if root_text.is_empty() {
        own
    } else {
        format!("{own}\n{root_text}")
    };
    let mut missing = Vec::new();
    for (source, invariants) in sources {
        for invariant in invariants {
            if !output.contains(&invariant) {
                missing.push(MissingInvariant {
                    invariant,
                    source: source.clone(),
                });
            }
        }
    }
    Ok(missing)
}

/// `scanMissingPresetFiles`: extras of the preset whose source is absent.
fn scan_missing_preset_files(
    cwd: &Path,
    preset: &str,
) -> Result<Vec<MissingPresetFile>, Unmodeled> {
    if preset == "custom" {
        return Ok(Vec::new());
    }
    let Some(loaded) = load_preset(preset, cwd).map_err(|_| Unmodeled)? else {
        return Ok(Vec::new());
    };
    let extras = member(&loaded.def, "extras").ok_or(Unmodeled)?;
    let mut missing = Vec::new();
    for kind in ["managed", "agents", "skills", "hooks"] {
        let Some(JsValue::Array(entries)) = member(extras, kind) else {
            return Err(Unmodeled);
        };
        for entry in entries {
            let rel_path = text_field(entry, "relPath")?;
            // `relative(cwd, resolve(assetRoot, relPath))`: a local preset names its file from the
            // repo root. A bundled one is never missing (the assets are embedded), so its row
            // keeps the bare `relPath`.
            let (exists, path) = match &loaded.asset_root {
                AssetRoot::Local(dir) => {
                    let abs = crate::posix::resolve(dir.to_str().ok_or(Unmodeled)?, &rel_path);
                    let path = crate::posix::relative(cwd.to_str().ok_or(Unmodeled)?, &abs);
                    (Path::new(&abs).exists(), path)
                }
                AssetRoot::Bundled => (
                    assets::core(&format!("core-assets/{rel_path}")).is_some(),
                    rel_path,
                ),
            };
            if !exists {
                missing.push(MissingPresetFile {
                    id: text_field(entry, "id")?,
                    path,
                });
            }
        }
    }
    Ok(missing)
}

/// `computeHealthVerdict(cwd, config)`, with `plugins` the `loadEnabledPlugins` result and
/// `runner` and `env` what `scanNativeHooks` asks git through.
///
/// # Errors
/// Any branch the module docs list as delegated.
pub fn compute_health_verdict(
    cwd: &Path,
    config: &Config,
    plugins: &PluginsLoadResult,
    runner: &dyn ProcessRunner,
    env: &Env,
) -> Result<HealthVerdict, Unmodeled> {
    let engines = configured_engines(&config.data).ok_or(Unmodeled)?;
    let missing_plugins = collect_missing_plugins(plugins);
    let corrupted_settings = scan_corrupted_settings(cwd)?;
    let missing_invariants = scan_missing_invariants(cwd, config, &engines, plugins)?;
    let preset = preset_id(&config.data)?;
    let missing_preset = (preset != "custom"
        && resolve_preset(&preset, cwd)
            .map_err(|_| Unmodeled)?
            .is_none())
    .then(|| preset.clone());
    let missing_preset_files = scan_missing_preset_files(cwd, &preset)?;
    let codex_health = scan_codex_health(cwd, config, plugins, runner, env)?;
    let duplicate_markers = scan_duplicate_markers(cwd, config)?;
    let native_hooks =
        scan_native_hooks(cwd.to_str().ok_or(Unmodeled)?, config, plugins, runner, env)?;
    let ok = native_hooks
        .as_ref()
        .is_none_or(|report| report.errors == 0)
        && missing_plugins.is_empty()
        && corrupted_settings.is_empty()
        && missing_invariants.is_empty()
        && missing_preset.is_none()
        && missing_preset_files.is_empty()
        && duplicate_markers.is_empty()
        && codex_health
            .as_ref()
            .is_none_or(|health| !health.config_malformed && health.trust.project_trusted);
    Ok(HealthVerdict {
        ok,
        missing_plugins,
        corrupted_settings,
        missing_invariants,
        missing_preset,
        missing_preset_files,
        duplicate_markers,
        codex_health,
        native_hooks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json;
    use crate::process::RealRunner;

    fn config(text: &str) -> Result<Config, Unmodeled> {
        Ok(Config {
            data: js_json::parse(text).ok_or(Unmodeled)?,
            warnings: Vec::new(),
        })
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("navori-verdict-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    // Covers: R73
    #[test]
    fn a_local_preset_names_its_missing_file_from_the_repo_root() -> Result<(), Unmodeled> {
        let dir = temp("preset-path");
        let preset = dir.join(".navori/presets/loc");
        let _ = std::fs::create_dir_all(&preset);
        let manifest = r#"{"id":"loc","displayName":"Loc","extends":"core","extras":{"managed":[],"agents":[],"skills":[{"id":"sk","relPath":"skills/sk.md","destRelPath":".claude/skills/sk/SKILL.md"}],"hooks":[]}}"#;
        let _ = std::fs::write(preset.join("loc.json"), manifest);
        let missing = scan_missing_preset_files(&dir, "loc")?;
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].id, "sk");
        assert_eq!(missing[0].path, ".navori/presets/loc/skills/sk.md");
        let _ = std::fs::create_dir_all(preset.join("skills"));
        let _ = std::fs::write(preset.join("skills/sk.md"), "x");
        assert!(scan_missing_preset_files(&dir, "loc")?.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    // Covers: R73
    #[test]
    fn unknown_plugins_and_phantom_presets_fail_the_verdict() -> Result<(), Unmodeled> {
        let dir = temp("fail");
        let plugins = PluginsLoadResult {
            missing: vec!["nope".to_owned()],
            ..PluginsLoadResult::default()
        };
        let verdict = compute_health_verdict(
            &dir,
            &config(r#"{"engines":["claude"],"preset":"no-such-preset"}"#)?,
            &plugins,
            &RealRunner,
            &[],
        )?;
        assert!(!verdict.ok);
        assert_eq!(verdict.missing_plugins[0].id, "nope");
        assert_eq!(verdict.missing_preset.as_deref(), Some("no-such-preset"));
        let clean = compute_health_verdict(
            &dir,
            &config(r#"{"engines":["claude"],"preset":"custom"}"#)?,
            &PluginsLoadResult::default(),
            &RealRunner,
            &[],
        )?;
        assert!(clean.ok);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Every child process fails to start: no `codex`, no git.
    struct NoTools;

    impl crate::process::ProcessRunner for NoTools {
        fn run(
            &self,
            _request: &crate::process::Request<'_>,
        ) -> Result<crate::process::Output, crate::process::Failure> {
            Err(crate::process::Failure::Spawn(std::io::Error::other(
                "no tools",
            )))
        }
    }

    // Covers: R73
    #[test]
    fn native_hooks_count_and_codex_health_flips_the_verdict() -> Result<(), Unmodeled> {
        let dir = temp("delegate");
        let none = PluginsLoadResult::default();
        let gate = config(
            r#"{"engines":["claude"],"preset":"custom","qualityGate":{"nativeHooks":true}}"#,
        )?;
        // Declared native hooks are counted natively: outside git `pre-commit` is absent.
        let verdict = compute_health_verdict(&dir, &gate, &none, &RealRunner, &[])?;
        assert!(!verdict.ok);
        assert_eq!(verdict.native_hooks.map(|report| report.errors), Some(1));
        // Codex health is native: an untrusted project fails the verdict, a trusted one does not.
        let home = temp("delegate-home");
        let env = vec![(
            std::ffi::OsString::from("HOME"),
            home.clone().into_os_string(),
        )];
        let _ = std::fs::create_dir_all(dir.join(".codex"));
        let codex = config(r#"{"engines":["codex"],"preset":"custom"}"#)?;
        let untrusted = compute_health_verdict(&dir, &codex, &none, &NoTools, &env)?;
        assert!(!untrusted.ok);
        assert!(untrusted.codex_health.is_some());
        let _ = std::fs::create_dir_all(home.join(".codex"));
        let _ = std::fs::write(
            home.join(".codex/config.toml"),
            format!(
                "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
                dir.display()
            ),
        );
        assert!(compute_health_verdict(&dir, &codex, &none, &NoTools, &env)?.ok);
        let _ = std::fs::write(
            dir.join(".codex/config.toml"),
            "# navori:managed start id=\"x\"\n",
        );
        assert!(!compute_health_verdict(&dir, &codex, &none, &NoTools, &env)?.ok);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    // Covers: R73
    #[test]
    fn a_settings_file_that_does_not_read_or_parse_fails_the_verdict() -> Result<(), Unmodeled> {
        let dir = temp("settings");
        let none = PluginsLoadResult::default();
        let claude = config(r#"{"engines":["claude"],"preset":"custom"}"#)?;
        let verdict = |dir: &Path| compute_health_verdict(dir, &claude, &none, &RealRunner, &[]);
        let _ = std::fs::create_dir_all(dir.join(".claude"));
        // absent: healthy
        assert!(verdict(&dir)?.corrupted_settings.is_empty());
        let settings = dir.join(".claude/settings.json");
        let broken: [(&[u8], &str); 5] = [
            (b"{ not json", "bad JSON"),
            (b"", "empty"),
            (b"\xEF\xBB\xBF{}", "BOM"),
            (b"{\"a\":1,}", "trailing comma"),
            (b"{\"a\":\"x", "unterminated"),
        ];
        for (bytes, what) in broken {
            let _ = std::fs::write(&settings, bytes);
            let found = verdict(&dir)?;
            assert!(!found.ok, "{what}");
            assert_eq!(found.corrupted_settings.len(), 1, "{what}");
            assert_eq!(found.corrupted_settings[0].path, ".claude/settings.json");
        }
        // a directory in its place is a read error
        let _ = std::fs::remove_file(&settings);
        let _ = std::fs::create_dir_all(&settings);
        let found = verdict(&dir)?;
        assert!(!found.ok);
        assert!(found.corrupted_settings[0].error.starts_with("EISDIR"));
        let _ = std::fs::remove_dir_all(&settings);
        // valid JSON, also with bytes that are not UTF-8 inside a string (decoded lossily)
        for good in [&b"{}"[..], b"{\"a\":\"\xFF\"}", b" [1, 2] "] {
            let _ = std::fs::write(&settings, good);
            let found = verdict(&dir)?;
            assert!(found.corrupted_settings.is_empty());
            assert!(found.ok);
        }
        // JSON.parse accepts what serde cannot: stays delegated, never "corrupt"
        for unmodeled in [&b"{\"a\":\"\\ud800\"}"[..], b"{\"__proto__\":1}"] {
            let _ = std::fs::write(&settings, unmodeled);
            assert_eq!(verdict(&dir), Err(Unmodeled));
        }
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
