//! The pure half of `navori codex trust` (`lib/codex/trust.ts`: `planTrustEdit`, `isValidToml`,
//! `projectCodexHooksMatch`): the text edit of `~/.codex/config.toml` and the check that a project's
//! `.codex/config.toml` still holds exactly the hooks navori would render. Nothing here touches the
//! user's global file: the hooks come in as arguments and the result is text.
//!
//! The edit changes only the `trust_level` / `trusted_hash` line of each table and never
//! reserializes. [`plan_trust_edit`] then re-parses the result and requires it to be exactly the
//! pre-edit parse plus the intended trust keys: every target hook `Trusted` and no other key moved
//! (a header-looking line inside a multiline string, an inline or dotted table, a duplicate: all
//! come out invalid and nothing is written).
//!
//! Declared differences from the pinned TS: the global file must be UTF-8 (the TS decodes with
//! U+FFFD and would rewrite the user's bytes); the result is verified semantically, not only
//! syntactically (C2); the project check ignores the order *between* events (`toml::Table` keeps
//! none; key and hash are per event, so a hook never matches another's row); the TOML parser is the
//! `toml` crate, TOML 1.1 as Codex reads it, not `smol-toml`.

use std::path::Path;

use crate::integrity::is_js_whitespace;
use crate::render::codex_hooks::{ResolvedCodexHook, codex_hook_command};
use crate::render::codex_trust::{CodexTrustState, TrustStatus};

/// One project's trust to grant: its root (the `[projects."<root>"]` key) and its read state.
#[derive(Debug, Clone, Copy)]
pub struct TrustTarget<'a> {
    /// `state.projectRoot`.
    pub project_root: &'a str,
    /// The trust state of the project's hooks against the global file.
    pub state: &'a CodexTrustState,
}

/// What an edit produced (`TrustEditPlan`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustEditPlan {
    /// The full new content.
    pub text: String,
    /// False when nothing needed approving: the caller must not back up or write.
    pub changed: bool,
}

/// Why an edit is refused. The caller reports all of them as `invalidResult` and writes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// The global file is not UTF-8 (D1).
    NotUtf8,
    /// The global file does not parse before the edit.
    UnparseableInput,
    /// The edited text is not valid TOML.
    UnparseableResult,
    /// The edited text parses, but not to the pre-edit file plus the intended trust keys.
    UnexpectedResult,
}

/// `isValidToml(text)`.
#[must_use]
pub fn is_valid_toml(text: &str) -> bool {
    text.parse::<toml::Table>().is_ok()
}

/// `tomlQuote(value)`: `JSON.stringify` of a string, a valid TOML basic string.
fn quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn trim_js(line: &str) -> &str {
    line.trim_matches(is_js_whitespace)
}

/// `isFieldAssignment(line, field)`: `  field = ...`.
fn is_field_assignment(line: &str, field: &str) -> bool {
    line.trim_start_matches(is_js_whitespace)
        .strip_prefix(field)
        .is_some_and(|rest| rest.trim_start_matches(is_js_whitespace).starts_with('='))
}

/// `setTableField(text, header, field, value)`: edits ONE `field = value` line inside `[header]`,
/// or appends the table when it does not exist.
fn set_table_field(text: &str, header: &str, field: &str, value: &str) -> (String, bool) {
    let header_line = format!("[{header}]");
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    let field_line = format!("{field} = {}", quote(value));
    let Some(header_idx) = lines.iter().position(|l| trim_js(l) == header_line) else {
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.push(String::new());
        lines.push(header_line);
        lines.push(field_line);
        return (format!("{}\n", lines.join("\n")), true);
    };
    let end = lines
        .iter()
        .enumerate()
        .skip(header_idx + 1)
        .find(|(_, l)| l.trim_start_matches(is_js_whitespace).starts_with('['))
        .map_or(lines.len(), |(i, _)| i);
    let field_idx = (header_idx + 1..end).find(|&i| is_field_assignment(&lines[i], field));
    match field_idx {
        Some(i) if lines[i] == field_line => return (text.to_owned(), false),
        Some(i) => lines[i] = field_line,
        None => lines.insert(header_idx + 1, field_line),
    }
    (lines.join("\n"), true)
}

/// `planTrustEdit(rawText, state)`: the text after approving the project (if needed) and every
/// hook not already `Trusted`. Pure text edit: validate the result before writing it.
#[must_use]
pub fn edit_text(raw: &str, target: &TrustTarget<'_>) -> TrustEditPlan {
    let mut text = raw.to_owned();
    let mut changed = false;
    if !target.state.project_trusted {
        let header = format!("projects.{}", quote(target.project_root));
        let (next, did) = set_table_field(&text, &header, "trust_level", "trusted");
        text = next;
        changed = changed || did;
    }
    for hook in &target.state.hooks {
        if hook.status == TrustStatus::Trusted {
            continue;
        }
        let header = format!("hooks.state.{}", quote(&hook.key));
        let (next, did) = set_table_field(&text, &header, "trusted_hash", &hook.expected_hash);
        text = next;
        changed = changed || did;
    }
    TrustEditPlan { text, changed }
}

/// `Object.is`-like equality of two parsed values: floats by bits, so a `nan` the user wrote
/// compares equal to itself.
fn same(a: &toml::Value, b: &toml::Value) -> bool {
    use toml::Value::{Array, Float, Table};
    match (a, b) {
        (Table(x), Table(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        (Array(x), Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(v, w)| same(v, w)),
        (Float(x), Float(y)) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
}

/// Sets `path[0].path[1]...  = value` creating tables; `None` where a non-table is in the way.
fn set_path(table: &mut toml::Table, path: &[&str], value: &str) -> Option<()> {
    let (last, parents) = path.split_last()?;
    let mut current = table;
    for key in parents {
        current = match current
            .entry((*key).to_owned())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
        {
            toml::Value::Table(inner) => inner,
            _ => return None,
        };
    }
    current.insert((*last).to_owned(), toml::Value::String(value.to_owned()));
    Some(())
}

fn child<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Table> {
    match table.get(key)? {
        toml::Value::Table(inner) => Some(inner),
        _ => None,
    }
}

/// The status the shared reader (`read_codex_trust_state`) would give a hook in `parsed`.
fn status_in(parsed: &toml::Table, key: &str, expected_hash: &str) -> TrustStatus {
    match child(parsed, "hooks")
        .and_then(|hooks| child(hooks, "state"))
        .and_then(|state| child(state, key))
        .and_then(|entry| entry.get("trusted_hash"))
    {
        None => TrustStatus::Untrusted,
        Some(toml::Value::String(stored)) if stored == expected_hash => TrustStatus::Trusted,
        Some(_) => TrustStatus::Modified,
    }
}

fn project_trusted_in(parsed: &toml::Table, root: &str) -> bool {
    child(parsed, "projects")
        .and_then(|projects| child(projects, root))
        .and_then(|project| project.get("trust_level"))
        .and_then(toml::Value::as_str)
        == Some("trusted")
}

/// The full new content of `~/.codex/config.toml` after approving every `targets` project and
/// hook, or why it must not be written. `raw` is the file as read (empty when absent).
///
/// # Errors
/// [`Invalid`] when the file is not UTF-8 or does not parse, or the edit does not parse to the
/// pre-edit file plus exactly the intended trust keys with every target hook `Trusted`.
pub fn plan_trust_edit(raw: &[u8], targets: &[TrustTarget<'_>]) -> Result<TrustEditPlan, Invalid> {
    let original = std::str::from_utf8(raw).map_err(|_| Invalid::NotUtf8)?;
    let before: toml::Table = original.parse().map_err(|_| Invalid::UnparseableInput)?;
    let mut text = original.to_owned();
    let mut changed = false;
    for target in targets {
        let edit = edit_text(&text, target);
        text = edit.text;
        changed = changed || edit.changed;
    }
    if !changed {
        return Ok(TrustEditPlan {
            text: original.to_owned(),
            changed: false,
        });
    }
    let after: toml::Table = text.parse().map_err(|_| Invalid::UnparseableResult)?;
    let mut expected = before;
    for target in targets {
        if !target.state.project_trusted {
            set_path(
                &mut expected,
                &["projects", target.project_root, "trust_level"],
                "trusted",
            )
            .ok_or(Invalid::UnexpectedResult)?;
        }
        for hook in &target.state.hooks {
            if hook.status != TrustStatus::Trusted {
                set_path(
                    &mut expected,
                    &["hooks", "state", &hook.key, "trusted_hash"],
                    &hook.expected_hash,
                )
                .ok_or(Invalid::UnexpectedResult)?;
            }
        }
    }
    let trusted = targets.iter().all(|target| {
        project_trusted_in(&after, target.project_root)
            && target.state.hooks.iter().all(|hook| {
                status_in(&after, &hook.key, &hook.expected_hash) == TrustStatus::Trusted
            })
    });
    if !trusted || !same(&toml::Value::Table(after), &toml::Value::Table(expected)) {
        return Err(Invalid::UnexpectedResult);
    }
    Ok(TrustEditPlan {
        text,
        changed: true,
    })
}

/// One handler as `projectCodexHooksMatch` compares it.
#[derive(Debug, PartialEq)]
struct Handler {
    matcher: Option<String>,
    command: String,
    timeout: f64,
    status_message: Option<String>,
}

fn handler_of(entry: &toml::Value) -> Option<Handler> {
    let entry = entry.as_table()?;
    let [handler] = entry.get("hooks")?.as_array()?.as_slice() else {
        return None;
    };
    let handler = handler.as_table()?;
    let timeout = match handler.get("timeout")? {
        toml::Value::Integer(n) if n.unsigned_abs() <= 9_007_199_254_740_991 => *n as f64,
        toml::Value::Float(n) => *n,
        _ => return None,
    };
    if handler.get("type")?.as_str()? != "command" {
        return None;
    }
    Some(Handler {
        matcher: entry
            .get("matcher")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
        command: handler.get("command")?.as_str()?.to_owned(),
        timeout,
        status_message: handler
            .get("statusMessage")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
    })
}

/// `projectCodexHooksMatch(configTomlPath, hooks, wsSubpath)`: the project's `.codex/config.toml`
/// holds exactly `hooks` (one command handler per group, same matcher, command, timeout and
/// status message, same order within each event). Fails closed: anything unreadable or unexpected
/// is `false`.
#[must_use]
pub fn project_codex_hooks_match(
    config_toml_path: &Path,
    hooks: &[ResolvedCodexHook],
    ws_subpath: &str,
) -> bool {
    let Ok(bytes) = std::fs::read(config_toml_path) else {
        return false;
    };
    let Ok(parsed) = String::from_utf8_lossy(&bytes).parse::<toml::Table>() else {
        return false;
    };
    let mut actual: Vec<(String, Vec<Handler>)> = Vec::new();
    match parsed.get("hooks") {
        Some(toml::Value::Table(groups)) => {
            for (event, entries) in groups {
                let Some(entries) = entries.as_array() else {
                    return false;
                };
                let mut handlers = Vec::with_capacity(entries.len());
                for entry in entries {
                    let Some(handler) = handler_of(entry) else {
                        return false;
                    };
                    handlers.push(handler);
                }
                actual.push((event.clone(), handlers));
            }
        }
        Some(toml::Value::Array(items)) if items.is_empty() => {}
        _ => return false,
    }
    let mut expected: Vec<(&str, Vec<Handler>)> = Vec::new();
    for hook in hooks {
        let handler = Handler {
            matcher: hook.matcher.clone(),
            command: codex_hook_command(hook, ws_subpath),
            timeout: f64::from(hook.timeout),
            status_message: hook.status_message.clone(),
        };
        match expected.iter_mut().find(|(event, _)| *event == hook.event) {
            Some((_, handlers)) => handlers.push(handler),
            None => expected.push((hook.event.as_str(), vec![handler])),
        }
    }
    actual.len() == expected.len()
        && expected.iter().all(|(event, handlers)| {
            actual
                .iter()
                .find(|(name, _)| name == event)
                .is_some_and(|(_, found)| found == handlers)
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]

    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::render::codex_trust::HookTrust;

    const ROOT: &str = "/work/repo";
    const KEY: &str = "/work/repo/.codex/config.toml:pre_tool_use:0:0";
    const HASH: &str = "sha256:abc";

    fn state(project_trusted: bool, statuses: &[(&str, &str, TrustStatus)]) -> CodexTrustState {
        CodexTrustState {
            project_trusted,
            hooks: statuses
                .iter()
                .map(|(key, hash, status)| HookTrust {
                    script: "s".to_owned(),
                    event: "PreToolUse".to_owned(),
                    matcher: None,
                    key: (*key).to_owned(),
                    expected_hash: (*hash).to_owned(),
                    status: *status,
                })
                .collect(),
        }
    }

    fn plan(raw: &str, state: &CodexTrustState) -> Result<TrustEditPlan, Invalid> {
        plan_trust_edit(
            raw.as_bytes(),
            &[TrustTarget {
                project_root: ROOT,
                state,
            }],
        )
    }

    fn untrusted() -> CodexTrustState {
        state(false, &[(KEY, HASH, TrustStatus::Untrusted)])
    }

    fn parsed(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn an_empty_file_gets_both_tables_appended() {
        let edit = plan("", &untrusted()).unwrap();
        assert!(edit.changed);
        assert_eq!(
            edit.text,
            format!(
                "\n[projects.\"{ROOT}\"]\ntrust_level = \"trusted\"\n\n[hooks.state.\"{KEY}\"]\ntrusted_hash = \"{HASH}\"\n"
            )
        );
    }

    #[test]
    fn only_the_trust_lines_change_and_every_other_byte_survives() {
        let raw = format!(
            "# my notes\nmodel = \"gpt\"  # keep\n\n[projects.\"{ROOT}\"]\n# why\ntrust_level = \"untrusted\"\nother = 1\n\n[hooks.state.\"{KEY}\"]\ntrusted_hash = \"sha256:old\"\n\n[tail]\nx = \"\"\"\nmulti\n\"\"\"\n"
        );
        let edit = plan(&raw, &state(false, &[(KEY, HASH, TrustStatus::Modified)])).unwrap();
        let expected = raw
            .replace("trust_level = \"untrusted\"", "trust_level = \"trusted\"")
            .replace("sha256:old", HASH);
        assert_eq!(edit.text, expected);
    }

    #[test]
    fn a_missing_field_is_inserted_right_after_its_header() {
        let raw = format!("[projects.\"{ROOT}\"]\nnote = 1\n");
        let edit = plan(&raw, &state(false, &[])).unwrap();
        assert_eq!(
            edit.text,
            format!("[projects.\"{ROOT}\"]\ntrust_level = \"trusted\"\nnote = 1\n")
        );
    }

    #[test]
    fn nothing_to_approve_changes_nothing() {
        let raw = "x = 1\n";
        let trusted = state(true, &[(KEY, HASH, TrustStatus::Trusted)]);
        let edit = plan(raw, &trusted).unwrap();
        assert_eq!(
            edit,
            TrustEditPlan {
                text: raw.to_owned(),
                changed: false
            }
        );
    }

    #[test]
    fn a_second_run_over_its_own_result_changes_nothing() {
        let first = plan("a = 1\n", &untrusted()).unwrap();
        let again = plan(
            &first.text,
            &state(true, &[(KEY, HASH, TrustStatus::Trusted)]),
        )
        .unwrap();
        assert!(!again.changed);
        assert_eq!(again.text, first.text);
    }

    #[test]
    fn crlf_files_stay_valid_and_keep_their_other_lines() {
        let raw =
            format!("a = 1\r\n[projects.\"{ROOT}\"]\r\ntrust_level = \"untrusted\"\r\nb = 2\r\n");
        let edit = plan(&raw, &state(false, &[])).unwrap();
        assert!(edit.text.starts_with("a = 1\r\n[projects"));
        assert!(edit.text.ends_with("b = 2\r\n"));
        let table = parsed(&edit.text);
        assert_eq!(table["projects"][ROOT]["b"].as_integer(), Some(2));
        assert_eq!(
            table["projects"][ROOT]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn a_header_looking_line_inside_a_multiline_string_is_refused() {
        let raw = format!("note = \"\"\"\n[projects.\"{ROOT}\"]\ntrust_level = \"x\"\n\"\"\"\n");
        assert_eq!(
            plan(&raw, &state(false, &[])),
            Err(Invalid::UnexpectedResult)
        );
        let literal = format!("note = '''\n[hooks.state.\"{KEY}\"]\n'''\n");
        assert_eq!(plan(&literal, &untrusted()), Err(Invalid::UnexpectedResult));
    }

    #[test]
    fn inline_dotted_and_duplicate_tables_are_refused() {
        for raw in [
            format!("projects = {{ \"{ROOT}\" = {{ trust_level = \"untrusted\" }} }}\n"),
            format!("[projects]\n\"{ROOT}\".trust_level = \"untrusted\"\n"),
            format!("[projects.\"{ROOT}\"]\ntrust_level = \"x\"\n[projects.\"{ROOT}\"]\n"),
            "projects = 1\n".to_owned(),
        ] {
            let result = plan(&raw, &state(false, &[]));
            assert!(
                matches!(
                    result,
                    Err(Invalid::UnparseableResult
                        | Invalid::UnexpectedResult
                        | Invalid::UnparseableInput)
                ),
                "{raw}: {result:?}"
            );
        }
    }

    #[test]
    fn an_unparseable_or_non_utf8_file_is_refused() {
        assert_eq!(
            plan("= broken", &untrusted()),
            Err(Invalid::UnparseableInput)
        );
        let target = untrusted();
        assert_eq!(
            plan_trust_edit(
                b"a = \"\xff\"\n",
                &[TrustTarget {
                    project_root: ROOT,
                    state: &target
                }]
            ),
            Err(Invalid::NotUtf8)
        );
    }

    #[test]
    fn a_forged_key_cannot_trust_another_project_or_hook() {
        // The reader says the hook is Untrusted; the file already holds a different project's
        // trust and an unrelated hook. They stay; only the target's keys are added.
        let raw = "[projects.\"/other\"]\ntrust_level = \"trusted\"\n\n[hooks.state.\"/other/.codex/config.toml:stop:0:0\"]\ntrusted_hash = \"sha256:zzz\"\n";
        let edit = plan(raw, &untrusted()).unwrap();
        let table = parsed(&edit.text);
        assert_eq!(
            table["projects"]["/other"]["trust_level"].as_str(),
            Some("trusted")
        );
        assert_eq!(
            table["hooks"]["state"]["/other/.codex/config.toml:stop:0:0"]["trusted_hash"].as_str(),
            Some("sha256:zzz")
        );
        assert_eq!(
            table["hooks"]["state"][KEY]["trusted_hash"].as_str(),
            Some(HASH)
        );
        assert_eq!(
            table["projects"][ROOT]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn keys_with_quotes_and_backslashes_are_quoted_like_json() {
        let root = "/w/a \"b\"\\c";
        let key = "/w/a \"b\"\\c/.codex/config.toml:stop:0:0";
        let target = state(false, &[(key, HASH, TrustStatus::Untrusted)]);
        let edit = plan_trust_edit(
            b"",
            &[TrustTarget {
                project_root: root,
                state: &target,
            }],
        )
        .unwrap();
        let table = parsed(&edit.text);
        assert_eq!(
            table["projects"][root]["trust_level"].as_str(),
            Some("trusted")
        );
        assert_eq!(
            table["hooks"]["state"][key]["trusted_hash"].as_str(),
            Some(HASH)
        );
    }

    #[test]
    fn several_targets_are_edited_in_turn() {
        let other_key = "/work/repo/apps/web/.codex/config.toml:stop:0:0";
        let first = untrusted();
        let second = state(false, &[(other_key, "sha256:def", TrustStatus::Untrusted)]);
        let edit = plan_trust_edit(
            b"keep = true\n",
            &[
                TrustTarget {
                    project_root: ROOT,
                    state: &first,
                },
                TrustTarget {
                    project_root: "/work/repo/apps/web",
                    state: &second,
                },
            ],
        )
        .unwrap();
        let table = parsed(&edit.text);
        assert_eq!(table["keep"].as_bool(), Some(true));
        assert_eq!(
            table["hooks"]["state"][KEY]["trusted_hash"].as_str(),
            Some(HASH)
        );
        assert_eq!(
            table["hooks"]["state"][other_key]["trusted_hash"].as_str(),
            Some("sha256:def")
        );
        assert_eq!(
            table["projects"]["/work/repo/apps/web"]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn a_float_the_user_wrote_does_not_block_the_edit() {
        let edit = plan("x = nan\ny = inf\n", &untrusted()).unwrap();
        assert!(edit.text.starts_with("x = nan\ny = inf\n"));
    }

    #[test]
    fn is_valid_toml_matches_parse() {
        assert!(is_valid_toml(""));
        assert!(is_valid_toml("a = 1\n[b]\nc = 'd'\n"));
        assert!(!is_valid_toml("a = \n"));
        assert!(!is_valid_toml("[a]\n[a]\n"));
    }

    fn dir() -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "navori-trust-edit-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hook(event: &str, script: &str, matcher: Option<&str>) -> ResolvedCodexHook {
        ResolvedCodexHook {
            script: script.to_owned(),
            event: event.to_owned(),
            matcher: matcher.map(str::to_owned),
            timeout: 10,
            status_message: Some("Working".to_owned()),
            args: None,
        }
    }

    fn render(hooks: &[ResolvedCodexHook], ws: &str) -> String {
        let mut out = String::new();
        for hook in hooks {
            out.push_str(&format!("[[hooks.{}]]\n", hook.event));
            if let Some(m) = &hook.matcher {
                out.push_str(&format!("matcher = {}\n", quote(m)));
            }
            out.push_str(&format!(
                "[[hooks.{}.hooks]]\ntype = \"command\"\ncommand = {}\ntimeout = {}\nstatusMessage = {}\n\n",
                hook.event,
                quote(&codex_hook_command(hook, ws)),
                hook.timeout,
                quote(hook.status_message.as_deref().unwrap_or("")),
            ));
        }
        out
    }

    fn matches(text: &str, hooks: &[ResolvedCodexHook], ws: &str) -> bool {
        let dir = dir();
        let path = dir.join("config.toml");
        fs::write(&path, text).unwrap();
        let result = project_codex_hooks_match(&path, hooks, ws);
        let _ = fs::remove_dir_all(&dir);
        result
    }

    #[test]
    fn the_project_check_accepts_exactly_the_rendered_hooks() {
        let hooks = [
            hook("SessionStart", "a", None),
            hook("PreToolUse", "b", Some("Bash")),
            hook("PreToolUse", "c", Some("Edit")),
        ];
        let good = render(&hooks, "apps/web");
        assert!(matches(&good, &hooks, "apps/web"));
        assert!(!matches(&good, &hooks, ""), "another workspace subpath");
        assert!(!matches(&good, &hooks[..2], "apps/web"), "an extra row");
        assert!(
            !matches(&render(&hooks[..2], "apps/web"), &hooks, "apps/web"),
            "a missing row"
        );
        assert!(!matches(
            &good.replace("timeout = 10", "timeout = 11"),
            &hooks,
            "apps/web"
        ));
        assert!(!matches(
            &good.replace("matcher = \"Edit\"", "matcher = \"Write\""),
            &hooks,
            "apps/web"
        ));
        assert!(!matches(
            &good.replace("Working", "Other"),
            &hooks,
            "apps/web"
        ));
        assert!(!matches(
            &good.replace("type = \"command\"", "type = \"http\""),
            &hooks,
            "apps/web"
        ));
        assert!(!matches("", &hooks, "apps/web"));
        assert!(!matches("= broken", &hooks, "apps/web"));
        assert!(!matches("hooks = 1\n", &hooks, "apps/web"));
        assert!(!matches(
            &format!("{good}[hooks.state.x]\ny = 1\n"),
            &hooks,
            "apps/web"
        ));
        assert!(!project_codex_hooks_match(
            Path::new("/nonexistent/x.toml"),
            &hooks,
            ""
        ));
    }

    #[test]
    fn the_project_check_ignores_the_order_between_events_but_not_within_one() {
        let hooks = [
            hook("SessionStart", "a", None),
            hook("PreToolUse", "b", None),
            hook("PreToolUse", "c", None),
        ];
        let swapped = [hooks[1].clone(), hooks[2].clone(), hooks[0].clone()];
        assert!(matches(&render(&swapped, ""), &hooks, ""));
        let reordered = [hooks[0].clone(), hooks[2].clone(), hooks[1].clone()];
        assert!(!matches(&render(&reordered, ""), &hooks, ""));
    }

    #[test]
    fn the_project_check_accepts_a_float_timeout_and_refuses_two_handlers_in_a_group() {
        let hooks = [hook("Stop", "a", None)];
        let good = render(&hooks, "");
        assert!(matches(
            &good.replace("timeout = 10", "timeout = 1e1"),
            &hooks,
            ""
        ));
        let two = format!(
            "{good}[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"x\"\ntimeout = 1\n"
        );
        assert!(!matches(&two, &hooks, ""));
    }
}
