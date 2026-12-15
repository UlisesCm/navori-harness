//! `navori scan`, native (spec 0060 T23, R73).
//!
//! Re-detects a monorepo's workspaces and adds the new ones to `navori.config.json`, as
//! `commands/scan.ts` does, with the clack output of [`crate::clack`], painted as
//! [`crate::clack::paint_native`] decides (a terminal, `TERM=linux`). The native subset is every
//! path: no config, no `monorepo`, no workspace patterns, the summary with its new and orphan
//! lists, a current config, `--yes` writing the new workspaces, and the questions of a terminal
//! ([`crate::prompt`]). A config Rust does not model, a terminal on stdin with a piped stdout, and
//! any workspace input [`detect_scan`] or the patterns port do not model, are handed to the
//! TS before any output or effect. The one exception is the `--yes` config write: it is the only
//! boundary after an attempted effect, and a failed write (atomic rename, config untouched) also
//! delegates, since the output is buffered and nothing has been emitted.

use crate::cause::CauseId;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::Path;
use std::process::ExitCode;

use navori_core::collate::{compare_approximate, compare_ascii, default_locale_modeled};
use navori_core::config::{Config, write_config};
use navori_core::diagnose::detect::detect_scan;
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::js_json::{JsObject, JsValue};
use navori_core::process::RealRunner;
use navori_core::render::context::Lang;
use navori_core::render::library_skills::ActiveMigration;
use navori_core::workspace::patterns::{collect_workspace_patterns, expand_pattern};

use crate::backup::parse_leaf;
use crate::clack::{Clack, Symbol, paint_native};
use crate::native_io::{Output, member, read_config};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal, TextSpec};
use crate::{NativeCall, Outcome};

/// `navori scan`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    run_args(call.args).map_or(Outcome::Unmodeled(CauseId::Scan), Outcome::Exit)
}

fn run_args(args: &[OsString]) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (first, rest) = argv.split_first()?;
    if *first != "scan" || rest.contains(&"--") {
        return None;
    }
    let options = parse_leaf(rest, &["cwd"], &["yes"])?;
    if !options.positionals.is_empty() {
        return None;
    }
    let process_cwd = std::env::current_dir().ok()?;
    let cwd = navori_core::posix::resolve(process_cwd.to_str()?, options.get("cwd").unwrap_or(""));
    let mut out = scan(
        &cwd,
        options.flag("yes"),
        &mut Terminal,
        (
            std::io::stdin().is_terminal(),
            std::io::stdout().is_terminal(),
        ),
    )?;
    out.stdout = paint_native(&out.stdout);
    Some(out.emit())
}

/// Prints what the run holds so far, painted, so a question comes after its preamble.
fn flush_painted(out: &mut Output) {
    out.stdout = paint_native(&out.stdout);
    let _ = std::io::stderr().write_all(out.stderr.as_bytes());
    out.stderr.clear();
    prompt::flush(out);
}

/// `tc(lang).scan`, the strings the native paths print.
struct Text {
    lang: Lang,
}

impl Text {
    const fn es(&self) -> bool {
        matches!(self.lang, Lang::Es)
    }

    fn no_config(&self, path: &str) -> String {
        if self.es() {
            format!("No encontré navori.config.json en {path}. Corre 'navori init' primero.")
        } else {
            format!("No navori.config.json found at {path}. Run 'navori init' first.")
        }
    }

    fn not_monorepo(&self, path: &str) -> String {
        if self.es() {
            format!(
                "{path} no declara 'monorepo'. Edita el config para agregar {{ monorepo: {{ enabled: true, tool: '...' }} }} y vuelve a correr scan."
            )
        } else {
            format!(
                "{path} does not declare 'monorepo'. Add {{ monorepo: {{ enabled: true, tool: '...' }} }} to the config and run scan again."
            )
        }
    }

    const fn no_patterns(&self) -> &'static str {
        if self.es() {
            "No encontré patrones de workspace en pnpm-workspace.yaml ni en package.json#workspaces."
        } else {
            "No workspace patterns found in pnpm-workspace.yaml or package.json#workspaces."
        }
    }

    const fn nothing_to_scan(&self) -> &'static str {
        if self.es() {
            "Nada que escanear"
        } else {
            "Nothing to scan"
        }
    }

    fn orphaned(&self, count: usize) -> String {
        if self.es() {
            format!(
                "{count} workspace(s) en config ya no existen en disco. Edita navori.config.json para removerlos."
            )
        } else {
            format!(
                "{count} workspace(s) in config no longer exist on disk. Edit navori.config.json to remove them."
            )
        }
    }

    const fn config_current(&self) -> &'static str {
        if self.es() {
            "Config al día"
        } else {
            "Config is up to date"
        }
    }

    fn add_workspaces(&self, count: usize) -> String {
        if self.es() {
            format!("¿Agregar {count} workspace(s) a navori.config.json?")
        } else {
            format!("Add {count} workspace(s) to navori.config.json?")
        }
    }

    fn added(&self, count: usize, path: &str) -> String {
        if self.es() {
            format!("Agregué {count} workspace(s) a {path}")
        } else {
            format!("Added {count} workspace(s) to {path}")
        }
    }

    const fn cancelled(&self) -> &'static str {
        if self.es() { "Cancelado" } else { "Cancelled" }
    }

    const fn use_suggested_presets(&self) -> &'static str {
        if self.es() {
            "¿Usar el preset sugerido en cada workspace nuevo?"
        } else {
            "Use the suggested preset for every new workspace?"
        }
    }

    fn preset_for(&self, path: &str) -> String {
        if self.es() {
            format!("Preset para {path}")
        } else {
            format!("Preset for {path}")
        }
    }

    const fn inherit_root(&self) -> &'static str {
        if self.es() {
            "(heredar del root)"
        } else {
            "(inherit from root)"
        }
    }

    const fn render_hint(&self) -> &'static str {
        if self.es() {
            "Corre 'navori render --apply' para generar los archivos de los engines por workspace"
        } else {
            "Run 'navori render --apply' to generate engine files for each workspace"
        }
    }

    const fn summary_title(&self) -> &'static str {
        if self.es() { "resumen" } else { "summary" }
    }

    const fn new_workspaces_title(&self) -> &'static str {
        if self.es() {
            "Workspaces nuevos:"
        } else {
            "New workspaces:"
        }
    }

    const fn orphaned_title(&self) -> &'static str {
        if self.es() {
            "Huérfanos (en config, no existen en disco):"
        } else {
            "Orphans (in config, missing on disk):"
        }
    }
}

/// `DetectedWorkspace`.
pub(crate) struct Detected {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) suggested_preset: String,
    pub(crate) framework: Option<&'static str>,
    pub(crate) libraries: Vec<String>,
    pub(crate) migrations: Vec<ActiveMigration>,
}

/// `scanMonorepoWorkspaces(cwd)`: deduped, sorted by `localeCompare` of the path. `None` for any
/// input the ports do not model, or a sort outside the modelled collation.
pub(crate) fn scan_workspaces(cwd: &str) -> Option<Vec<Detected>> {
    let root = Path::new(cwd);
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    for pattern in collect_workspace_patterns(root).ok()? {
        for rel in expand_pattern(root, &pattern).ok()? {
            if !seen.insert(rel.clone()) {
                continue;
            }
            let abs = root.join(&rel);
            if !abs.join("package.json").exists() {
                continue;
            }
            let project = detect_scan(&abs, &RealRunner, &env).ok()?;
            let name = match project.name {
                Some(name) => name,
                None => rel.rsplit('/').next().unwrap_or_default().to_owned(),
            };
            results.push(Detected {
                name,
                path: rel,
                suggested_preset: project.suggested_preset,
                framework: project.framework,
                libraries: project.libraries,
                migrations: project.migrations,
            });
        }
    }
    if results.len() > 1 {
        // `localeCompare` of the paths: exact for ASCII under a root-like locale, otherwise
        // the Unicode approximation of ICU root (locale tailorings are not reproduced; the
        // oracle declares the cases where that differs).
        let exact = default_locale_modeled(&env);
        results.sort_by(|a, b| {
            if exact && let Some(order) = compare_ascii(&a.path, &b.path) {
                return order;
            }
            compare_approximate(&a.path, &b.path)
        });
    }
    Some(results)
}

/// `config.monorepo.workspaces[].path`, as Rust text.
fn configured_paths(workspaces: &[JsValue]) -> Option<Vec<String>> {
    workspaces
        .iter()
        .map(|w| match member(Some(w), "path") {
            Some(JsValue::String(text)) => text.to_rust(),
            _ => None,
        })
        .collect()
}

/// The `preset` `buildMonorepoWorkspace` writes for `preset`: none when it is empty or the root's.
fn entry_preset<'a>(preset: &'a str, root_preset: Option<&JsValue>) -> Option<&'a str> {
    (!preset.is_empty() && root_preset != Some(&JsValue::string(preset))).then_some(preset)
}

/// `buildMonorepoWorkspace(detected, overrides[path] ?? detected.suggestedPreset, config)`.
fn workspace_entry(
    detected: &Detected,
    root_preset: Option<&JsValue>,
    overrides: &HashMap<String, String>,
) -> JsValue {
    let mut entry = JsObject::new();
    entry.insert("name", JsValue::string(&detected.name));
    entry.insert("path", JsValue::string(&detected.path));
    let preset = overrides
        .get(&detected.path)
        .unwrap_or(&detected.suggested_preset);
    if let Some(preset) = entry_preset(preset, root_preset) {
        entry.insert("preset", JsValue::string(preset));
    }
    if !detected.libraries.is_empty() {
        let libraries = detected.libraries.iter().map(|l| JsValue::string(l));
        entry.insert("libraries", JsValue::Array(libraries.collect()));
    }
    if !detected.migrations.is_empty() {
        let migrations = detected.migrations.iter().map(|m| {
            let mut object = JsObject::new();
            object.insert("legacy", JsValue::string(&m.legacy));
            object.insert("preferred", JsValue::string(&m.preferred));
            object.insert("domain", JsValue::string(m.domain));
            JsValue::Object(object)
        });
        entry.insert("libraryMigrations", JsValue::Array(migrations.collect()));
    }
    JsValue::Object(entry)
}

/// `collectPresetOverrides`: one question for every suggestion; on no, a preset per new workspace
/// (empty keeps the suggestion). A cancel ends the loop with what was typed so far.
fn collect_overrides(
    added: &[&Detected],
    root_preset: Option<&JsValue>,
    text: &Text,
    ask: &mut dyn Ask,
) -> Result<HashMap<String, String>, std::io::Error> {
    let mut overrides = HashMap::new();
    let accept = |error: PromptError| match error {
        PromptError::Io(error) => error,
        PromptError::NotInteractive => std::io::Error::other("not interactive"),
    };
    match ask
        .confirm(text.use_suggested_presets(), true)
        .map_err(accept)?
    {
        Answer::Picked(false) => {}
        _ => return Ok(overrides),
    }
    for workspace in added {
        let message = text.preset_for(&workspace.path);
        // `ws.preset`: the suggestion, unless it is the root's.
        let suggested = entry_preset(&workspace.suggested_preset, root_preset).unwrap_or("");
        let spec = TextSpec {
            message: &message,
            placeholder: if suggested.is_empty() {
                text.inherit_root()
            } else {
                suggested
            },
            default: suggested,
            validate: None,
        };
        let Answer::Picked(value) = ask.text(&spec).map_err(accept)? else {
            return Ok(overrides);
        };
        let value = value.trim();
        if !value.is_empty() {
            overrides.insert(workspace.path.clone(), value.to_owned());
        }
    }
    Ok(overrides)
}

fn push_warnings(out: &mut Output, config: &Config, times: usize) {
    for _ in 0..times {
        for warning in &config.warnings {
            out.stderr.push_str(&format!("{warning}\n"));
        }
    }
}

/// `scanCommand.run` for `cwd`; `None` delegates.
#[allow(
    clippy::too_many_lines,
    reason = "one function per `scanCommand.run`, branch for branch"
)]
fn scan(cwd: &str, yes: bool, ask: &mut dyn Ask, tty: (bool, bool)) -> Option<Output> {
    let config_path = navori_core::posix::resolve(cwd, "navori.config.json");
    let mut clack = Clack::default();
    clack.intro("navori scan");
    let Some(config) = read_config(cwd)? else {
        let text = Text {
            lang: Lang::resolve(None),
        };
        clack.cancel(&text.no_config(&config_path));
        return Some(clack.out);
    };
    let text = Text {
        lang: config.lang(),
    };
    let monorepo = match member(Some(&config.data), "monorepo") {
        None | Some(JsValue::Undefined) => {
            // `runScan` and the language read each print the config warnings.
            push_warnings(&mut clack.out, &config, 2);
            clack.cancel(&text.not_monorepo(&config_path));
            return Some(clack.out);
        }
        Some(JsValue::Object(monorepo)) => monorepo,
        Some(_) => return None,
    };
    let detected = scan_workspaces(cwd)?;
    if detected.is_empty() {
        push_warnings(&mut clack.out, &config, 2);
        clack.log(Symbol::Info, text.no_patterns());
        clack.outro(text.nothing_to_scan());
        return Some(clack.out);
    }
    let configured = match monorepo.get("workspaces") {
        Some(JsValue::Array(items)) => items.clone(),
        _ => return None,
    };
    let configured_paths = configured_paths(&configured)?;
    let detected_paths: HashSet<&str> = detected.iter().map(|d| d.path.as_str()).collect();
    let configured_set: HashSet<&str> = configured_paths.iter().map(String::as_str).collect();
    let added: Vec<&Detected> = detected
        .iter()
        .filter(|d| !configured_set.contains(d.path.as_str()))
        .collect();
    let existing = configured_paths
        .iter()
        .filter(|p| detected_paths.contains(p.as_str()))
        .count();
    let orphan: Vec<&String> = configured_paths
        .iter()
        .filter(|p| !detected_paths.contains(p.as_str()))
        .collect();
    let mut rows: Vec<(&str, String)> = vec![
        ("detected", (added.len() + existing).to_string()),
        ("new", added.len().to_string()),
        ("existing", existing.to_string()),
    ];
    if !orphan.is_empty() {
        rows.push(("orphan", orphan.len().to_string()));
    }
    let width = rows.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
    let kv: Vec<String> = rows
        .iter()
        .map(|(k, v)| format!("  {k:<width$} : {v}"))
        .collect();
    clack.note(&kv.join("\n"), text.summary_title())?;
    if !added.is_empty() {
        let lines: Vec<String> = added
            .iter()
            .map(|w| {
                let fw = w.framework.map(|f| format!(" [{f}]")).unwrap_or_default();
                format!("  + {}{fw}  → {}", w.path, w.suggested_preset)
            })
            .collect();
        clack.log(
            Symbol::Bar,
            &format!("{}\n{}", text.new_workspaces_title(), lines.join("\n")),
        );
    }
    if !orphan.is_empty() {
        let lines: Vec<String> = orphan.iter().map(|p| format!("  ? {p}")).collect();
        clack.log(
            Symbol::Bar,
            &format!("{}\n{}", text.orphaned_title(), lines.join("\n")),
        );
    }

    let mut overrides: HashMap<String, String> = HashMap::new();
    let mut asked = false;
    if !added.is_empty() && !yes {
        // The TS asks `p.confirm` here. On a terminal the native prompt asks it; stdin a terminal
        // with stdout piped, or bytes that answer, are not native. Without a terminal and with
        // nothing on stdin, clack draws the question and the input ends: it cancels, with exit 0
        // and no further output.
        if tty.0 {
            if !tty.1 {
                return None;
            }
            push_warnings(&mut clack.out, &config, 2);
            flush_painted(&mut clack.out);
            match ask.confirm(&text.add_workspaces(added.len()), true) {
                Ok(Answer::Picked(true)) => {}
                Ok(_) => {
                    clack.abort(text.cancelled());
                    return Some(clack.out);
                }
                Err(PromptError::NotInteractive) => return None,
                Err(PromptError::Io(error)) => {
                    clack.out.stderr = prompt::failed_message(&error);
                    clack.out.code = 1;
                    return Some(clack.out);
                }
            }
            asked = true;
            overrides =
                match collect_overrides(&added, member(Some(&config.data), "preset"), &text, ask) {
                    Ok(overrides) => overrides,
                    Err(error) => {
                        clack.out.stderr = prompt::failed_message(&error);
                        clack.out.code = 1;
                        return Some(clack.out);
                    }
                };
        } else {
            let mut input = Vec::new();
            std::io::stdin().read_to_end(&mut input).ok()?;
            if !input.is_empty() {
                return None;
            }
            push_warnings(&mut clack.out, &config, 2);
            clack.out.stdout.push_str(&format!(
                "\x1b[?25l│\n◆  {}\n│  ● Yes / ○ No\n└\n",
                text.add_workspaces(added.len())
            ));
            return Some(clack.out);
        }
    }

    if added.is_empty() {
        push_warnings(&mut clack.out, &config, 2);
        if !orphan.is_empty() {
            clack.log(Symbol::Warn, &text.orphaned(orphan.len()));
        }
        clack.outro(text.config_current());
        return Some(clack.out);
    }

    // `--yes`: the second `runScan` reads the config again and writes it.
    let JsValue::Object(mut data) = config.data.clone() else {
        return None;
    };
    let root_preset = data.get("preset").cloned();
    let mut workspaces = configured;
    workspaces.extend(
        added
            .iter()
            .map(|d| workspace_entry(d, root_preset.as_ref(), &overrides)),
    );
    let mut next_monorepo = monorepo.clone();
    next_monorepo.insert("workspaces", JsValue::Array(workspaces));
    data.insert("monorepo", JsValue::Object(next_monorepo));
    let written = write_config(&data).ok()?;
    // Asked: the 2 of the first read were printed before the question, the final read adds 1.
    push_warnings(&mut clack.out, &config, if asked { 1 } else { 3 });
    let mut fs = RealFs::default();
    // The only boundary after an attempted effect: the write is an atomic rename, so a failure
    // leaves the config intact. The TS has already printed the summary and then dies with the
    // error (a stack trace on stderr, exit 1): the summary stays and stderr carries the message.
    if let Err(error) = write_file_atomic(&mut fs, Path::new(&config_path), &written) {
        clack
            .out
            .stderr
            .push_str(&format!("Error: {}\n", error.message));
        clack.out.code = 1;
        return Some(clack.out);
    }
    clack.log(Symbol::Success, &text.added(added.len(), &config_path));
    clack.outro(text.render_hint());
    Some(clack.out)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::expect_used,
        clippy::disallowed_methods,
        reason = "test fixtures mutate the filesystem directly"
    )]
    use super::*;
    use crate::prompt::Scripted;

    const CONFIG: &str = "{\"name\":\"mono\",\"engines\":[\"claude\"],\"preset\":\"minimal\",\"language\":\"en\",\"monorepo\":{\"enabled\":true,\"tool\":\"pnpm\",\"workspaces\":[]}}\n";

    /// A pnpm monorepo with the new workspaces `apps/a` and `apps/b` and an empty config.
    fn repo(name: &str) -> (String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("navori-scan-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for app in ["a", "b"] {
            std::fs::create_dir_all(dir.join("apps").join(app)).expect("dirs");
            std::fs::write(
                dir.join("apps").join(app).join("package.json"),
                format!("{{\"name\":\"{app}\"}}\n"),
            )
            .expect("package");
        }
        std::fs::write(dir.join("pnpm-workspace.yaml"), "packages:\n  - 'apps/*'\n").expect("yaml");
        let config = dir.join("navori.config.json");
        std::fs::write(&config, CONFIG).expect("config");
        (dir.to_str().expect("utf-8").to_owned(), config)
    }

    fn yes(answer: bool) -> Result<Answer<bool>, ()> {
        Ok(Answer::Picked(answer))
    }

    fn typed(text: &str) -> Result<Answer<String>, ()> {
        Ok(Answer::Picked(text.to_owned()))
    }

    /// Byte offsets of `needle` in the written config, for ordering checks.
    fn at(config: &str, needle: &str) -> usize {
        config.find(needle).expect(needle)
    }

    // Covers: R73
    #[test]
    fn a_terminal_yes_with_one_preset_typed_writes_the_override() {
        let (cwd, config_path) = repo("overrides");
        // Every suggestion refused, then a preset for `apps/a` and an empty one for `apps/b`.
        let mut ask =
            Scripted::new(vec![yes(true), yes(false)]).with_texts(vec![typed("mine"), typed("  ")]);
        let out = scan(&cwd, false, &mut ask, (true, true)).expect("native");
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert!(
            out.stdout.ends_with(
                "Run 'navori render --apply' to generate engine files for each workspace\n\n"
            ),
            "{}",
            out.stdout
        );
        assert_eq!(ask.confirm_defaults, [true, true]);
        assert_eq!(ask.asked[0], "Add 2 workspace(s) to navori.config.json?");
        assert_eq!(
            ask.asked[1],
            "Use the suggested preset for every new workspace?"
        );
        assert_eq!(ask.asked[2], "Preset for apps/a");
        let written = std::fs::read_to_string(config_path).expect("config");
        assert_eq!(written.matches("\"mine\"").count(), 1, "{written}");
        let mine = at(&written, "\"mine\"");
        assert!(
            at(&written, "apps/a") < mine && mine < at(&written, "apps/b"),
            "{written}"
        );
    }

    // Covers: R73
    #[test]
    fn a_terminal_yes_to_the_suggestions_asks_no_preset() {
        let (cwd, config_path) = repo("accept");
        let mut ask = Scripted::new(vec![yes(true), yes(true)]);
        let out = scan(&cwd, false, &mut ask, (true, true)).expect("native");
        assert_eq!(out.code, 0);
        assert_eq!(ask.asked.len(), 2, "{:?}", ask.asked);
        let written = std::fs::read_to_string(config_path).expect("config");
        assert!(
            written.contains("apps/a") && written.contains("apps/b"),
            "{written}"
        );
        assert!(!written.contains("mine"), "{written}");
    }

    // Covers: R73
    #[test]
    fn a_terminal_no_cancels_without_writing() {
        let (cwd, config_path) = repo("no");
        let mut ask = Scripted::new(vec![yes(false)]);
        let out = scan(&cwd, false, &mut ask, (true, true)).expect("native");
        assert_eq!(out.code, 0);
        assert!(out.stdout.ends_with("└  Cancelled\n\n"), "{}", out.stdout);
        assert_eq!(
            std::fs::read_to_string(config_path).expect("config"),
            CONFIG
        );
        // Esc is the same: the question is cancelled, nothing is written.
        let (cwd, config_path) = repo("esc");
        let mut ask = Scripted::new(vec![Ok(Answer::Cancelled)]);
        let out = scan(&cwd, false, &mut ask, (true, true)).expect("native");
        assert_eq!(out.code, 0);
        assert!(out.stdout.ends_with("└  Cancelled\n\n"), "{}", out.stdout);
        assert_eq!(
            std::fs::read_to_string(config_path).expect("config"),
            CONFIG
        );
    }

    // Covers: R73
    #[test]
    fn a_cancel_in_the_preset_loop_keeps_what_was_typed() {
        let (cwd, config_path) = repo("partial");
        let mut ask = Scripted::new(vec![yes(true), yes(false)])
            .with_texts(vec![typed("mine"), Ok(Answer::Cancelled)]);
        let out = scan(&cwd, false, &mut ask, (true, true)).expect("native");
        assert_eq!(out.code, 0, "{}", out.stderr);
        let written = std::fs::read_to_string(config_path).expect("config");
        assert_eq!(written.matches("\"mine\"").count(), 1, "{written}");
        assert!(
            at(&written, "apps/a") < at(&written, "\"mine\""),
            "{written}"
        );
    }

    // Covers: R73
    #[test]
    fn a_terminal_stdin_with_a_piped_stdout_is_not_native() {
        let (cwd, config_path) = repo("piped");
        let mut ask = Scripted::new(vec![]);
        assert!(scan(&cwd, false, &mut ask, (true, false)).is_none());
        assert!(ask.asked.is_empty());
        assert_eq!(
            std::fs::read_to_string(config_path).expect("config"),
            CONFIG
        );
    }
}
