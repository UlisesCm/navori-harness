//! `navori add <plugin>` (`commands/add.ts`, spec 0069 M1): the pieces that need no terminal.
//!
//! The registration is `writeConfig(path, { ...JSON.parse(file), plugins: { ...config.plugins,
//! [id]: { enabled: true } } })`, so the text is the TS's byte for byte
//! ([`crate::config::write_config`]). The rest is the shell side of the install: the
//! manifest's `externalTool`, the platform key, the `PATH` lookup, the captured stderr and the
//! "installed but unreachable" hint, plus `printRenderSummary` over a native render plan.

use std::ffi::{OsStr, OsString};

use crate::config::{Config, Delegate, write_config};
use crate::i18n::Add;
use crate::js_json::{self, JsObject, JsValue};
use crate::process::has_binary;
use crate::render::command::RenderPlan;
use crate::render::report::{Clack, written};

/// `STDERR_MAX_CHARS`: the tail of the installer's stderr kept in the error.
pub const STDERR_MAX_CHARS: usize = 4000;

/// `INSTALL_TIMEOUT_MS / 1000`.
pub const INSTALL_TIMEOUT_SECS: u64 = 5 * 60;

/// `config.plugins?.[id]?.enabled === true`, over the validated config.
#[must_use]
pub fn is_enabled(config: &Config, id: &str) -> bool {
    let JsValue::Object(root) = &config.data else {
        return false;
    };
    let Some(JsValue::Object(plugins)) = root.get("plugins") else {
        return false;
    };
    match plugins.get(id) {
        Some(JsValue::Object(entry)) => entry.get("enabled") == Some(&JsValue::Bool(true)),
        _ => false,
    }
}

/// The config text `add` writes: the file's own JSON (`$schema` included, unlike `readRaw`) with
/// `plugins` rebuilt from the validated config and `id` set to `{ enabled: true }`.
///
/// # Errors
/// [`Delegate`] where `JSON.parse` or `writeConfig` throws (a BOM, a non-object, a schema the
/// parse rejects).
pub fn enable(text: &str, config: &Config, id: &str) -> Result<String, Delegate> {
    if text.starts_with('\u{feff}') {
        return Err(Delegate::Json);
    }
    let Some(JsValue::Object(mut raw)) = js_json::parse(text) else {
        return Err(Delegate::Json);
    };
    let mut plugins = match &config.data {
        JsValue::Object(root) => match root.get("plugins") {
            Some(JsValue::Object(plugins)) => plugins.clone(),
            _ => JsObject::new(),
        },
        _ => JsObject::new(),
    };
    let mut entry = JsObject::new();
    entry.insert("enabled", JsValue::Bool(true));
    plugins.insert(id, JsValue::Object(entry));
    raw.insert("plugins", JsValue::Object(plugins));
    write_config(&raw)
}

/// `trimStderr(raw)`: trimmed, `None` when empty, and the TAIL (the actionable line is last) when
/// it is longer than [`STDERR_MAX_CHARS`] UTF-16 units.
#[must_use]
pub fn trim_stderr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let units: Vec<u16> = trimmed.encode_utf16().collect();
    if units.len() > STDERR_MAX_CHARS {
        let tail = String::from_utf16_lossy(&units[units.len() - STDERR_MAX_CHARS..]);
        Some(format!("(start omitted) …\n{tail}"))
    } else {
        Some(trimmed.to_owned())
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `new RegExp("\\b" + words.join("\\s+") + "\\b").test(text)` for words that start and end with
/// a word character.
fn phrase(text: &str, words: &[&str]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return false;
    };
    text.match_indices(first).any(|(at, _)| {
        if text[..at].chars().next_back().is_some_and(is_word) {
            return false;
        }
        let mut tail = &text[at + first.len()..];
        for word in rest {
            let trimmed = tail.trim_start();
            if trimmed.len() == tail.len() {
                return false;
            }
            let Some(after) = trimmed.strip_prefix(word) else {
                return false;
            };
            tail = after;
        }
        !tail.chars().next().is_some_and(is_word)
    })
}

/// What `likelyPathCause` infers from the install command's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathCause {
    /// `pnpm add -g`.
    PnpmSetup,
    /// `npm install -g`.
    NpmGlobalBin,
    /// `brew install`.
    HomebrewPath,
    /// `$HOME/.local/bin`.
    LocalBin,
    /// Anything else.
    Unknown,
}

impl PathCause {
    /// The localized sentence.
    #[must_use]
    pub fn text(self, add: Add) -> &'static str {
        match self {
            Self::PnpmSetup => add.cause_pnpm_setup(),
            Self::NpmGlobalBin => add.cause_npm_global_bin(),
            Self::HomebrewPath => add.cause_homebrew_path(),
            Self::LocalBin => add.cause_local_bin(),
            Self::Unknown => add.cause_unknown_path(),
        }
    }
}

/// `likelyPathCause(cmd)`, in the TS's order.
#[must_use]
pub fn likely_path_cause(cmd: &str) -> PathCause {
    if phrase(cmd, &["pnpm", "add", "-g"]) {
        return PathCause::PnpmSetup;
    }
    if phrase(cmd, &["npm", "install", "-g"]) {
        return PathCause::NpmGlobalBin;
    }
    if phrase(cmd, &["brew", "install"]) {
        return PathCause::HomebrewPath;
    }
    let needle = "$HOME/.local/bin";
    if cmd
        .match_indices(needle)
        .any(|(at, _)| !cmd[at + needle.len()..].chars().next().is_some_and(is_word))
    {
        return PathCause::LocalBin;
    }
    PathCause::Unknown
}

/// `currentPlatform()`: the OS as a key of `externalTool.install`, `None` for any other.
#[must_use]
pub const fn current_platform() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("darwin")
    } else if cfg!(target_os = "linux") {
        Some("linux")
    } else if cfg!(windows) {
        Some("win32")
    } else {
        None
    }
}

/// `process.platform` for the hosts `currentPlatform` answers `null` on.
#[must_use]
pub fn process_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        "solaris" | "illumos" => "sunos",
        other => other,
    }
}

/// `hasBinary(name)` over `path`, a `PATH` value.
#[must_use]
pub fn on_path(path: &OsStr, name: &str) -> bool {
    let env = [(OsString::from("PATH"), path.to_owned())];
    let base = std::env::current_dir().unwrap_or_default();
    has_binary(&env, &base, name)
}

/// A plugin's `externalTool`, as `add` reads it. Empty strings count as absent, like the TS's
/// truthiness checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalTool {
    /// `name`.
    pub name: String,
    /// `checkBinary`.
    pub check_binary: Option<String>,
    /// `install`, `(platform, command)`.
    pub install: Vec<(String, String)>,
    /// `installDocs`.
    pub install_docs: Option<String>,
    /// `postInstall`.
    pub post_install: Option<String>,
}

impl ExternalTool {
    /// `tool.install?.[platform]`, falsy when empty.
    #[must_use]
    pub fn install_for(&self, platform: &str) -> Option<&str> {
        self.install
            .iter()
            .find(|(key, _)| key == platform)
            .map(|(_, command)| command.as_str())
            .filter(|command| !command.is_empty())
    }
}

fn text_of(value: &JsValue, key: &str) -> Option<String> {
    match value {
        JsValue::Object(object) => match object.get(key) {
            Some(JsValue::String(text)) => text.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// `manifest.externalTool`, `None` when the plugin declares none.
#[must_use]
pub fn external_tool(manifest: &JsValue) -> Option<ExternalTool> {
    let JsValue::Object(root) = manifest else {
        return None;
    };
    let tool @ JsValue::Object(_) = root.get("externalTool")? else {
        return None;
    };
    let present = |key: &str| text_of(tool, key).filter(|text| !text.is_empty());
    let mut install = Vec::new();
    if let JsValue::Object(tool) = tool
        && let Some(JsValue::Object(matrix)) = tool.get("install")
    {
        for platform in ["darwin", "linux", "win32"] {
            if let Some(JsValue::String(command)) = matrix.get(platform)
                && let Some(command) = command.to_rust()
            {
                install.push((platform.to_owned(), command));
            }
        }
    }
    Some(ExternalTool {
        name: text_of(tool, "name").unwrap_or_default(),
        check_binary: present("checkBinary"),
        install,
        install_docs: present("installDocs"),
        post_install: present("postInstall"),
    })
}

/// `printRenderSummary(result)` of a plugin-registration render, uncolored: the one-line verdict
/// over the `CLAUDE.md` blocks, then the engine files, skips and warnings of the Claude engine.
#[must_use]
pub fn render_summary(clack: Clack, cwd: &str, plan: &RenderPlan) -> String {
    let mut counts = [0_usize; 5];
    let slots = [
        "created",
        "updated",
        "user-modified-skipped",
        "removed-condition-false",
        "unchanged",
    ];
    if let Some(claude) = &plan.claude {
        for (_, status) in &claude.claude_md_entries {
            if let Some(slot) = slots.iter().position(|s| *s == status.as_str()) {
                counts[slot] += 1;
            }
        }
    }
    let labels = ["created", "updated", "conflict", "removed", "unchanged"];
    let parts: Vec<String> = counts
        .iter()
        .zip(labels)
        .filter(|(n, _)| **n > 0)
        .map(|(n, label)| format!("{n} {label}"))
        .collect();
    let summary = if parts.is_empty() {
        String::new()
    } else {
        format!(" \u{2014} {}", parts.join(", "))
    };
    let mut out = if plan.claude_changed() {
        clack.success(&format!("Rendered {cwd}/CLAUDE.md{summary}"))
    } else {
        clack.info(&format!("No render needed{summary}"))
    };
    if let Some(claude) = &plan.claude {
        let files: Vec<&str> = written(claude)
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| *path != "CLAUDE.md")
            .collect();
        if !files.is_empty() {
            let mut lines: Vec<String> =
                files.iter().take(12).map(|p| format!("  + {p}")).collect();
            if files.len() > 12 {
                lines.push(format!("  … +{} more", files.len() - 12));
            }
            out.push_str(&clack.message(&format!("Files written:\n{}", lines.join("\n"))));
        }
        for skip in &claude.skipped {
            out.push_str(&clack.warn(&format!("Skipped {}: {}", skip.rel_path, skip.reason)));
        }
        for warning in &claude.warnings {
            out.push_str(&clack.warn(warning));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "test assertions")]
    use super::*;
    use crate::render::context::Lang;

    #[test]
    fn the_path_cause_follows_the_install_command() {
        for (cmd, cause) in [
            ("pnpm add -g tool", PathCause::PnpmSetup),
            ("npm  install -g tool", PathCause::NpmGlobalBin),
            ("sudo brew install tgrep", PathCause::HomebrewPath),
            ("curl x | sh # $HOME/.local/bin", PathCause::LocalBin),
            ("xbrew install tgrep", PathCause::Unknown),
            ("pnpm add -gx tool", PathCause::Unknown),
            ("cargo install tool", PathCause::Unknown),
        ] {
            assert_eq!(likely_path_cause(cmd), cause, "{cmd}");
        }
    }

    #[test]
    fn stderr_is_trimmed_and_cut_from_the_front() {
        assert_eq!(trim_stderr("  \n "), None);
        assert_eq!(trim_stderr(" boom \n").as_deref(), Some("boom"));
        let long = format!("{}END", "x".repeat(5000));
        let cut = trim_stderr(&long).expect("cut");
        assert!(cut.starts_with("(start omitted) …\n"), "{cut}");
        assert!(cut.ends_with("xxEND"));
        assert_eq!(
            cut.encode_utf16().count(),
            "(start omitted) …\n".encode_utf16().count() + 4000
        );
    }

    #[test]
    fn enabling_keeps_the_rest_of_the_file_and_the_other_plugins() {
        let text = "{\n  \"$schema\": \"https://example.test/schema.json\",\n  \"name\": \"demo\",\n  \"engines\": [\"claude\"],\n  \"preset\": \"custom\",\n  \"language\": \"en\",\n  \"plugins\": { \"engram\": { \"enabled\": true }, \"tgrep\": { \"enabled\": false } }\n}\n";
        let config = crate::config::read(text.as_bytes()).expect("config");
        assert!(!is_enabled(&config, "tgrep"));
        let out = enable(text, &config, "tgrep").expect("enable");
        let again = crate::config::read(out.as_bytes()).expect("reads back");
        assert!(is_enabled(&again, "tgrep"));
        assert!(is_enabled(&again, "engram"));
        assert!(out.ends_with("}\n"));
        assert!(
            out.contains("\"$schema\": \"https://example.test/schema.json\""),
            "{out}"
        );
        assert!(enable(&format!("\u{feff}{text}"), &config, "tgrep").is_err());
    }

    #[test]
    fn the_manifest_reads_as_the_typescript_truthiness_does() {
        let plugin = crate::render::plugins::load_plugin("tgrep").expect("tgrep");
        let tool = external_tool(&plugin.manifest).expect("tool");
        assert_eq!(tool.name, "tgrep");
        assert_eq!(tool.check_binary.as_deref(), Some("tgrep"));
        assert_eq!(tool.install_for("linux"), Some("brew install tgrep"));
        assert_eq!(tool.install_for("win32"), None);
        assert_eq!(tool.post_install, None);
        assert!(tool.install_docs.is_some());
        assert!(Add(Lang::En).plugin_required().contains("--suggest"));
    }
}
