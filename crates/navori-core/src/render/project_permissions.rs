//! `permissions.allow` / `permissions.ask` of `navori.config.json` (#2129): project rules that
//! render adds to `.claude/settings.json` (`ask` also reaches Codex and Pi).
//!
//! The keys are read raw, like `permissions.denySecretReads`: a schema failure would turn every
//! command into "unmodeled", so the shape is judged here, at render time.
//!
//! **This check is a seatbelt, not the boundary.** The doctrine is held by Claude Code's
//! precedence (deny, then ask, then allow, whatever the specificity), by the `autonomy-guard`
//! hook and by `navori merge`'s own checks. The check rejects a rule whose evident intent is to
//! bypass a guard, and is best effort: string-level, no shell parsing.

use crate::js_json::JsValue;
use crate::render::claude_settings::collect_core_rules;
use crate::render::context::Lang;
use crate::render::plugins::LoadedPlugin;

/// What is wrong with one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingKind {
    /// Error: not a list, not a string, bad shape or listed in both lists.
    Invalid(&'static str),
    /// Error: the rule would bypass `with` (a guarded rule).
    Clash {
        /// The guarded rule.
        with: String,
        /// Where the user should go instead.
        route: Option<&'static str>,
    },
    /// Warning: the rule is kept, but covers more than it should.
    Broad(&'static str),
}

/// One finding about one rule of `key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `permissions.allow` or `permissions.ask`.
    pub key: &'static str,
    /// The rule as written.
    pub rule: String,
    /// What is wrong.
    pub kind: FindingKind,
}

/// The verdict on the project rules: the rules that may be emitted and the findings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checked {
    /// Valid `allow` rules, in config order.
    pub allow: Vec<String>,
    /// Valid `ask` rules, in config order.
    pub ask: Vec<String>,
    /// Findings that refuse a render.
    pub errors: Vec<Finding>,
    /// Findings that only warn.
    pub warnings: Vec<Finding>,
}

const ALLOW_KEY: &str = "permissions.allow";
const ASK_KEY: &str = "permissions.ask";

/// Words after which a Bash rule can run an arbitrary command.
const LAUNCHERS: [&str; 22] = [
    "cd", "bash", "sh", "zsh", "env", "eval", "exec", "xargs", "sudo", "python", "python3", "node",
    "bun", "deno", "ruby", "perl", "npx", "bunx", "watch", "setsid", "ionice", "flock",
];

fn raw_list<'a>(config: &'a JsValue, name: &str) -> Option<&'a JsValue> {
    let JsValue::Object(root) = config else {
        return None;
    };
    let JsValue::Object(permissions) = root.get("permissions")? else {
        return None;
    };
    permissions
        .get(name)
        .filter(|v| !matches!(v, JsValue::Undefined | JsValue::Null))
}

/// The strings of `permissions.ask`, whatever else is wrong with the list.
#[must_use]
pub fn user_ask(config: &JsValue) -> Vec<String> {
    match raw_list(config, "ask") {
        Some(JsValue::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn rule_text(rule: &JsValue) -> Option<String> {
    match rule {
        JsValue::String(text) => text.to_rust(),
        _ => None,
    }
}

/// A parsed `Tool` or `Tool(spec)` rule.
struct Parsed<'a> {
    tool: &'a str,
    spec: Option<&'a str>,
}

fn parse_rule(rule: &str) -> Option<Parsed<'_>> {
    if rule.is_empty() || rule.trim() != rule {
        return None;
    }
    match rule.find('(') {
        None => (!rule.contains(')')).then_some(Parsed {
            tool: rule,
            spec: None,
        }),
        Some(0) => None,
        Some(at) => {
            let spec = rule[at + 1..].strip_suffix(')')?;
            Some(Parsed {
                tool: &rule[..at],
                spec: Some(spec),
            })
        }
    }
}

/// A Bash spec: the text before the trailing wildcard, and whether there was one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bash {
    prefix: String,
    wildcard: bool,
    /// A `:*` that is not at the end, which Claude Code reads as a literal colon.
    stray_colon: bool,
}

fn drop_wrappers(spec: &str) -> String {
    let mut words: Vec<&str> = spec.split_whitespace().collect();
    loop {
        let drop = match words.as_slice() {
            ["timeout", n, ..] if n.chars().next().is_some_and(|c| c.is_ascii_digit()) => 2,
            ["nice", "-n", _, ..] => 3,
            ["nice" | "time" | "nohup" | "builtin" | "noglob", ..] => 1,
            ["command", next, ..] if !next.starts_with('-') => 1,
            ["stdbuf", ..] => {
                1 + words[1..]
                    .iter()
                    .take_while(|w| w.starts_with('-') && w.len() > 1)
                    .count()
            }
            _ => 0,
        };
        if drop == 0 || drop >= words.len() {
            break;
        }
        words.drain(..drop);
    }
    words.join(" ")
}

fn parse_bash(spec: &str) -> Bash {
    let (body, wildcard) = if let Some(rest) = spec.strip_suffix(":*") {
        (rest, true)
    } else if let Some(rest) = spec.strip_suffix('*') {
        (rest, true)
    } else {
        (spec, false)
    };
    let stray_colon = body.contains(":*");
    Bash {
        prefix: drop_wrappers(body.trim_end()),
        wildcard,
        stray_colon,
    }
}

/// `*` matches any run of characters, anchored at both ends.
fn star_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    fn go(p: &[char], t: &[char]) -> bool {
        match p.split_first() {
            None => t.is_empty(),
            Some(('*', rest)) => (0..=t.len()).any(|skip| go(rest, &t[skip..])),
            Some((c, rest)) => t.first() == Some(c) && go(rest, &t[1..]),
        }
    }
    go(&p, &t)
}

/// gitignore-style: `**/` is zero or more directories, `**` anything, `*` one segment.
fn path_match(pattern: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        match p {
            [] => t.is_empty(),
            ['*', '*', '/', rest @ ..] => {
                (0..=t.len()).any(|skip| (skip == 0 || t[skip - 1] == '/') && go(rest, &t[skip..]))
            }
            ['*', '*', rest @ ..] => (0..=t.len()).any(|skip| go(rest, &t[skip..])),
            ['*', rest @ ..] => {
                let run = t.iter().position(|c| *c == '/').unwrap_or(t.len());
                (0..=run).any(|skip| go(rest, &t[skip..]))
            }
            [c, rest @ ..] => t.first() == Some(c) && go(rest, &t[1..]),
        }
    }
    let norm = |s: &str| s.strip_prefix('/').unwrap_or(s).chars().collect::<Vec<_>>();
    go(&norm(pattern), &norm(text))
}

/// Edit, Write and NotebookEdit guard the same files.
fn family(tool: &str) -> &str {
    match tool {
        "Edit" | "Write" | "NotebookEdit" => "Edit",
        other => other,
    }
}

fn route(guard: &str) -> Option<&'static str> {
    if guard.starts_with("Bash(gh pr merge") {
        Some("use navori merge")
    } else if guard.starts_with("Bash(navori autonomy consent")
        || guard.starts_with("Bash(navori director")
    {
        Some("the owner runs it in a terminal")
    } else {
        None
    }
}

/// How the rule `user` relates to the guarded rule `guard`.
#[derive(Debug, PartialEq, Eq)]
enum Relation {
    Clash,
    Covers(&'static str),
    Unrelated,
}

fn relate(user: &str, guard: &str) -> Relation {
    let (Some(u), Some(g)) = (parse_rule(user), parse_rule(guard)) else {
        return Relation::Unrelated;
    };
    if u.tool == "Bash" && g.tool == "Bash" {
        let (Some(us), Some(gs)) = (u.spec, g.spec) else {
            return Relation::Unrelated;
        };
        let (ub, gb) = (parse_bash(us), parse_bash(gs));
        if gb.prefix.is_empty() {
            return Relation::Unrelated;
        }
        let user_pattern = format!("{}{}", ub.prefix, if ub.wildcard { "*" } else { "" });
        let hit = if ub.prefix.contains('*') {
            star_match(&user_pattern, &gb.prefix)
        } else if gb.wildcard {
            ub.prefix.starts_with(&gb.prefix)
        } else {
            ub.prefix == gb.prefix
        };
        if hit {
            return Relation::Clash;
        }
        if ub.wildcard && !ub.prefix.is_empty() && gb.prefix.starts_with(&ub.prefix) {
            return Relation::Covers("covers a guarded rule");
        }
        return Relation::Unrelated;
    }
    if u.tool == "Bash" || g.tool == "Bash" || family(u.tool) != family(g.tool) {
        return Relation::Unrelated;
    }
    let (Some(us), Some(gs)) = (u.spec, g.spec) else {
        return Relation::Unrelated;
    };
    if gs.starts_with('!') {
        return Relation::Unrelated;
    }
    if us == gs {
        return Relation::Clash;
    }
    let sample = gs.replace("**", "x");
    if path_match(us, gs) || path_match(us, &sample) {
        return Relation::Covers("covers a guarded path");
    }
    Relation::Unrelated
}

/// Why a user `allow` rule is broad on its own, if it is.
fn broad_alone(parsed: &Parsed<'_>) -> Option<&'static str> {
    match (parsed.tool, parsed.spec) {
        ("Bash", None) => Some("allows every command"),
        ("Bash", Some(spec)) => {
            let bash = parse_bash(spec);
            if bash.stray_colon {
                return Some("`:*` only works at the end; this rule matches a literal colon");
            }
            if !bash.wildcard && !bash.prefix.contains('*') {
                return None;
            }
            if bash.prefix.is_empty() {
                return Some("allows every command");
            }
            if bash.wildcard
                && bash
                    .prefix
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| LAUNCHERS.contains(&w))
            {
                return Some("starts with a launcher that can run anything");
            }
            bash.prefix
                .contains('*')
                .then_some("a `*` inside the command is matched on a best-effort basis")
        }
        (_, None) => Some("allows every use of the tool"),
        (tool, Some(spec)) => {
            if matches!(spec, "*" | "**" | "/**") {
                Some("allows every path")
            } else if family(tool) == "Edit" && spec.starts_with(".claude/") && spec.ends_with("**")
            {
                Some("covers the managed settings and hooks")
            } else {
                None
            }
        }
    }
}

struct Guards {
    ask: Vec<String>,
    deny: Vec<String>,
}

/// The rules the project may not loosen: core + plugins + autonomy overlay, plus the doctrine
/// even when the project has no `autonomy` key.
fn guards(config: &JsValue, plugins: &[LoadedPlugin]) -> Option<Guards> {
    let rules = collect_core_rules(config, plugins).ok()?;
    let (mut allow, mut ask, mut deny) = (rules.allow, rules.ask, rules.deny);
    crate::autonomy::overlay::apply(config, &mut allow, &mut ask, &mut deny);
    let strings =
        |list: Vec<JsValue>| -> Vec<String> { list.iter().filter_map(rule_text).collect() };
    let (mut ask, mut deny) = (strings(ask), strings(deny));
    for rule in crate::autonomy::overlay::doctrine_ask() {
        if !ask.iter().any(|r| r == rule) {
            ask.push(rule.to_owned());
        }
    }
    for rule in crate::autonomy::overlay::doctrine_deny() {
        if !deny.iter().any(|r| r == rule) {
            deny.push(rule.to_owned());
        }
    }
    Some(Guards { ask, deny })
}

/// Shape of one list: its strings, plus an error per bad entry.
fn read_list(
    config: &JsValue,
    name: &str,
    key: &'static str,
    errors: &mut Vec<Finding>,
) -> Vec<String> {
    let invalid = |rule: String, why: &'static str| Finding {
        key,
        rule,
        kind: FindingKind::Invalid(why),
    };
    let mut out: Vec<String> = Vec::new();
    match raw_list(config, name) {
        None => {}
        Some(JsValue::Array(items)) => {
            for item in items {
                match rule_text(item) {
                    None => errors.push(invalid(String::from("(not a string)"), "not a string")),
                    Some(rule) if parse_rule(&rule).is_none() => {
                        errors.push(invalid(rule, "not a `Tool` or `Tool(spec)` rule"));
                    }
                    Some(rule) => {
                        if !out.contains(&rule) {
                            out.push(rule);
                        }
                    }
                }
            }
        }
        Some(_) => errors.push(invalid(String::from("(not a list)"), "not a list")),
    }
    out
}

/// Judges the project rules of `config`. Without the keys, or when the base cannot be read,
/// nothing is emitted and nothing is reported.
#[must_use]
pub fn check(config: &JsValue, plugins: &[LoadedPlugin]) -> Checked {
    let mut out = Checked::default();
    let allow = read_list(config, "allow", ALLOW_KEY, &mut out.errors);
    let ask = read_list(config, "ask", ASK_KEY, &mut out.errors);
    if allow.is_empty() && ask.is_empty() {
        return out;
    }
    let Some(guards) = guards(config, plugins) else {
        return out;
    };
    for rule in allow {
        if ask.contains(&rule) {
            out.errors.push(Finding {
                key: ALLOW_KEY,
                rule,
                kind: FindingKind::Invalid("listed in both allow and ask"),
            });
            continue;
        }
        let mut clash = None;
        let mut covers = None;
        for guard in guards.ask.iter().chain(&guards.deny) {
            match relate(&rule, guard) {
                Relation::Clash => {
                    clash = Some(guard.clone());
                    break;
                }
                Relation::Covers(why) => covers = covers.or(Some((why, guard.clone()))),
                Relation::Unrelated => {}
            }
        }
        if let Some(with) = clash {
            let route = route(&with);
            out.errors.push(Finding {
                key: ALLOW_KEY,
                rule,
                kind: FindingKind::Clash { with, route },
            });
            continue;
        }
        let alone = parse_rule(&rule).and_then(|p| broad_alone(&p));
        if let Some(why) = alone.or(covers.as_ref().map(|(why, _)| *why)) {
            out.warnings.push(Finding {
                key: ALLOW_KEY,
                rule: rule.clone(),
                kind: FindingKind::Broad(why),
            });
        }
        out.allow.push(rule);
    }
    for rule in ask {
        if let Some(with) = guards
            .deny
            .iter()
            .find(|guard| relate(&rule, guard) == Relation::Clash)
        {
            out.errors.push(Finding {
                key: ASK_KEY,
                rule,
                kind: FindingKind::Clash {
                    with: with.clone(),
                    route: None,
                },
            });
            continue;
        }
        out.ask.push(rule);
    }
    out
}

/// The user-facing line for one finding.
#[must_use]
pub fn message(finding: &Finding, lang: Lang) -> String {
    let (key, rule) = (finding.key, &finding.rule);
    let es = lang == Lang::Es;
    match &finding.kind {
        FindingKind::Invalid(why) => {
            if es {
                format!("{key}: `{rule}` no es válida ({why})")
            } else {
                format!("{key}: `{rule}` is not valid ({why})")
            }
        }
        FindingKind::Clash { with, route } => {
            let hint = route
                .map(|r| {
                    if es {
                        format!(": {}", r_es(r))
                    } else {
                        format!(": {r}")
                    }
                })
                .unwrap_or_default();
            if es {
                format!("{key}: `{rule}` choca con `{with}` (regla protegida){hint}")
            } else {
                format!("{key}: `{rule}` clashes with `{with}` (a guarded rule){hint}")
            }
        }
        FindingKind::Broad(why) => {
            if es {
                format!(
                    "{key}: `{rule}` es muy amplia ({why}); las reglas ask/deny protegidas siguen aplicando (deny > ask > allow)"
                )
            } else {
                format!(
                    "{key}: `{rule}` is broad ({why}); guarded ask/deny rules still apply (deny > ask > allow)"
                )
            }
        }
    }
}

fn r_es(route: &str) -> &str {
    match route {
        "use navori merge" => "usa navori merge",
        "the owner runs it in a terminal" => "lo ejecuta el dueño en una terminal",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js_json::parse;

    fn run(text: &str) -> Checked {
        check(&parse(text).unwrap_or(JsValue::Null), &[])
    }

    fn error_rules(c: &Checked) -> Vec<&str> {
        c.errors.iter().map(|f| f.rule.as_str()).collect()
    }

    fn warned(c: &Checked) -> Vec<&str> {
        c.warnings.iter().map(|f| f.rule.as_str()).collect()
    }

    #[test]
    fn allow_gh_pr_merge_is_a_doctrine_clash() {
        for rule in [
            "Bash(gh pr merge *)",
            "Bash(gh pr merge 5)",
            "Bash(command gh pr merge*)",
            "Bash(timeout 9 gh pr merge*)",
            "Bash(gh * merge*)",
            "Bash(* merge*)",
        ] {
            let c = run(&format!(r#"{{"permissions":{{"allow":["{rule}"]}}}}"#));
            assert_eq!(error_rules(&c), [rule], "{rule}");
            assert!(c.allow.is_empty(), "{rule}");
        }
        let c = run(r#"{"permissions":{"allow":["Bash(gh pr merge *)"]}}"#);
        assert!(matches!(
            &c.errors[0].kind,
            FindingKind::Clash {
                route: Some("use navori merge"),
                ..
            }
        ));
        assert!(message(&c.errors[0], Lang::En).contains("use navori merge"));
    }

    #[test]
    fn allow_inside_core_ask_is_a_clash() {
        let c = run(r#"{"permissions":{"allow":["Bash(git reset --hard HEAD)"]}}"#);
        assert_eq!(error_rules(&c), ["Bash(git reset --hard HEAD)"]);
    }

    #[test]
    fn allow_equal_to_core_deny_non_bash_is_a_clash() {
        let c = run(r#"{"permissions":{"allow":["Edit(~/.navori/autonomy/**)"]}}"#);
        assert_eq!(error_rules(&c), ["Edit(~/.navori/autonomy/**)"]);
    }

    #[test]
    fn ask_inside_deny_is_a_clash_and_other_asks_pass() {
        let c =
            run(r#"{"permissions":{"ask":["Write(~/.navori/autonomy/**)","Bash(git merge:*)"]}}"#);
        assert_eq!(error_rules(&c), ["Write(~/.navori/autonomy/**)"]);
        assert_eq!(c.ask, ["Bash(git merge:*)"]);
    }

    #[test]
    fn broad_wildcards_warn_and_are_kept() {
        let rules = [
            "Bash(*)",
            "Bash(cd *)",
            "Bash(python3 -c *)",
            "Bash(gh pr *)",
        ];
        let list = rules.map(|r| format!("\"{r}\"")).join(",");
        let c = run(&format!(r#"{{"permissions":{{"allow":[{list}]}}}}"#));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert_eq!(warned(&c), rules);
        assert_eq!(c.allow, rules);
    }

    #[test]
    fn mid_string_wildcards_stray_colons_and_covering_paths_warn() {
        let rules = [
            "Bash(git * push)",
            "Bash(git:* push)",
            "Edit(/.navori/**)",
            "Edit(.claude/**)",
            "Write(**)",
        ];
        let list = rules.map(|r| format!("\"{r}\"")).join(",");
        let c = run(&format!(r#"{{"permissions":{{"allow":[{list}]}}}}"#));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        assert_eq!(warned(&c), rules);
        let c = run(r#"{"permissions":{"allow":["Edit(/.navori/**)"]}}"#);
        assert!(matches!(&c.warnings[0].kind, FindingKind::Broad(why) if why.contains("path")));
    }

    #[test]
    fn narrow_rules_pass_silently() {
        let c = run(
            r#"{"permissions":{"allow":["Bash(gh pr view:*)","Bash(git worktree:*)"],"ask":["Bash(git merge:*)"]}}"#,
        );
        assert!(c.errors.is_empty() && c.warnings.is_empty());
        assert_eq!(c.allow.len(), 2);
        assert_eq!(c.ask.len(), 1);
    }

    #[test]
    fn rule_in_allow_and_ask_is_invalid() {
        let c = run(r#"{"permissions":{"allow":["Bash(ls:*)"],"ask":["Bash(ls:*)"]}}"#);
        assert_eq!(error_rules(&c), ["Bash(ls:*)"]);
        assert_eq!(c.ask, ["Bash(ls:*)"]);
    }

    #[test]
    fn non_array_or_non_string_is_invalid() {
        assert_eq!(
            run(r#"{"permissions":{"allow":"Bash(ls)"}}"#).errors.len(),
            1
        );
        assert_eq!(run(r#"{"permissions":{"ask":[1]}}"#).errors.len(), 1);
        assert_eq!(
            run(r#"{"permissions":{"allow":[" Bash(ls)"]}}"#)
                .errors
                .len(),
            1
        );
        assert_eq!(
            run(r#"{"permissions":{"allow":["Bash(ls"]}}"#).errors.len(),
            1
        );
        assert_eq!(run(r#"{"permissions":{"allow":[""]}}"#).errors.len(), 1);
    }

    #[test]
    fn absent_keys_report_nothing() {
        for text in [
            "{}",
            r#"{"permissions":{}}"#,
            r#"{"permissions":{"allow":[]}}"#,
        ] {
            assert_eq!(run(text), Checked::default(), "{text}");
        }
    }

    #[test]
    fn issue_create_is_not_guarded_under_orchestrated() {
        let allow = r#""allow":["Bash(gh issue create:*)"]"#;
        let c = run(&format!(
            r#"{{"autonomy":{{"mode":"orchestrated"}},"permissions":{{{allow}}}}}"#
        ));
        assert!(c.errors.is_empty(), "{:?}", c.errors);
        let c = run(&format!(r#"{{"permissions":{{{allow}}}}}"#));
        assert_eq!(c.errors.len(), 1);
    }

    #[test]
    fn user_ask_reads_only_strings() {
        let cfg = parse(r#"{"permissions":{"ask":["a",1,"b"]}}"#).unwrap_or(JsValue::Null);
        assert_eq!(user_ask(&cfg), ["a", "b"]);
        assert!(user_ask(&JsValue::Null).is_empty());
    }
}
