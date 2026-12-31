//! `autonomy-guard.sh`: the named blocks and asks of spec 0073 R5 and R6 (Claude Code and Pi).
//!
//! The hook is registered only in projects that declare the `autonomy` key. It classifies the
//! segments of a Bash command through the autonomy-only normalization
//! ([`segments_of`]) and answers `deny` (exit 2, naming the rule and
//! saying not to retry) or `ask`. The shell form implements the same classification, so both
//! lanes agree on every corpus case. It is a seatbelt, not a sandbox: `npx`, `corepack`,
//! `node -e` and a script that publishes for the agent stay out of reach.
//!
//! Repository facts (the current branch, its upstream, `push.default`, the integration
//! branches of the project config and the `origin` repo) come through [`Host`], so the rules are
//! pure and the CLI adapter owns the `git` calls.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use crate::runner::{Engine, Evaluation, Failure, Verdict};
use crate::shell::Locale;
use crate::shell::capture;
use crate::shell::payload;

/// Eligibility planning, shared with every hook that extracts through `extract-cmd`.
pub mod prepare {
    pub use crate::shell::prepare::*;
}

/// Hosts that register this hook: Codex gets no hook and no rule from the key.
pub const ENGINES: &[Engine] = &[Engine::Claude, Engine::Pi];

/// The branch that is never pushed to.
const MAIN: &str = "main";

/// `nv_payload_fields` of autonomy-guard.sh.
const COMMAND_PATH: &str = "tool_input.command";
const FIELDS: [&str; 1] = [COMMAND_PATH];

/// The cheap gate: a payload mentioning none of these has nothing to classify.
const GATE: [&str; 16] = [
    "push",
    "tag",
    "publish",
    "merge",
    "release",
    "api",
    "flight-rules",
    "navori.config",
    "settings",
    "hooks",
    "autonomy",
    "director",
    "reclaim",
    "--repo",
    "-R",
    "repos/",
];

const GIT: &str = r"(^|[[:space:]])git([[:space:]]+(-C|-c|--git-dir|--work-tree|--namespace|--exec-path)[[:space:]]+[^[:space:]]+|[[:space:]]+-[^[:space:]]+)*[[:space:]]+";
const GH: &str = r"(^|[[:space:]])gh([[:space:]]+(-R|--repo)[[:space:]]+[^[:space:]]+|[[:space:]]+-[^[:space:]]+)*[[:space:]]+";
/// What may stand before `sh -c` or `eval`.
const START: &str = r"(^|[;&|(]|[[:space:]]|/)";
/// A shell and its `-c`, with any words between them (`bash -o pipefail -c`).
const SHELL_C: &str =
    r#"(sh|bash|zsh|dash|ksh)([[:space:]]+[^[:space:];&|<>"']+)*[[:space:]]+-[A-Za-z]*c[A-Za-z]*"#;
/// The words of a publish or a merge.
const DOUBT: &str = "(^|[^[:alnum:]_-])(publish|merge|push|release|tag)([^[:alnum:]_-]|$)|/releases|/git/refs|mergePullRequest|enablePullRequestAutoMerge";
/// A `gh` call that writes, and may write to another repo.
const DOUBT_GH: &str = r"(^|[^[:alnum:]_-])gh[[:space:]](.*[[:space:]])?(api[[:space:]].*(-[XfF]|--(method|field|raw-field|input))|(issue|pr|release|label|repo|secret|variable|workflow|run)[[:space:]]+(create|edit|comment|delete|close|set|run|rerun|cancel|review|upload)[[:space:]].*(-R|--repo))";
/// A redirect into a substitution or a protected path; `2>/dev/null` is neither.
const DOUBT_TARGET: &str = r#">[>|&[:space:]]*["']?(\$|[^[:space:];|&<>]*(flight-rules\.json|navori\.config\.json|\.claude/|\.navori/autonomy))"#;
/// A command substitution (three levels of parentheses) or a backtick span.
const SPAN: &str = r"\$\([^()]*(\([^()]*(\([^()]*\)[^()]*)*\)[^()]*)*\)|`[^`]*`";
/// A word with a separator, quoted or escaped: the segment split cuts the call there.
const CUT: &str =
    r#"("[^"[:space:]]*[;&|][^"[:space:]]*"|'[^'[:space:]]*[;&|][^'[:space:]]*'|\\[;&|])"#;
/// One word of a call, quoted text included.
const WORD: &str = r#"([^;&|[:space:]"'\\]|"(\\.|[^"\\])*"|'[^']*'|\\.)"#;
const GRAPHQL_MERGE: &str = r"mergePullRequest|enablePullRequestAutoMerge";
const PROTECTED: &str = r"(flight-rules\.json|navori\.config\.json|\.claude/settings[^[:space:]]*\.json|\.claude/hooks|\.navori/autonomy)";
const WRITE_VERB: &str = r"(^|[[:space:]])(tee|cp|mv|rm|ln|install|truncate|dd|chmod|chown|sponge)([[:space:]]|$)|(^|[[:space:]])(sed|perl)[[:space:]]+(-[^[:space:]]+[[:space:]]+)*-[^[:space:]]*i";
/// `find -delete` and a `git checkout` or `restore` of paths.
const OTHER_WRITE: &str = r"(^|[[:space:]])find[[:space:]](.*[[:space:]])?-delete([[:space:]]|$)|(^|[[:space:]])git[[:space:]](.*[[:space:]])?(checkout|restore)[[:space:]](.*[[:space:]])?--([[:space:]]|$)";
/// `gh` command groups whose [`GH_READ_VERBS`] are known to only read.
const GH_GROUPS: [&str; 12] = [
    "pr", "issue", "release", "run", "workflow", "repo", "label", "cache", "ruleset", "secret",
    "variable", "project",
];
const GH_READ_VERBS: [&str; 8] = [
    "view", "list", "diff", "checks", "status", "watch", "download", "search",
];
const API_PATH: &str =
    r"(^|/)pulls/[^/]*/merge([?/[:space:]]|$)|/git/refs|/releases([/?[:space:]]|$)";
const LITERAL_METHOD: &str = r"^(GET|HEAD)$";

/// What the rules need to know about the repository. Every answer is `None` when unknown.
pub trait Host {
    /// The current branch (`git symbolic-ref --quiet --short HEAD`).
    fn current_branch(&self) -> Option<String>;
    /// The upstream of the current branch (`git rev-parse --abbrev-ref --symbolic-full-name @{u}`).
    fn upstream(&self) -> Option<String>;
    /// `git config --get push.default`.
    fn push_default(&self) -> Option<String>;
    /// The first `git config --get-all remote.<name>.push` of the remote, `None` when none is set.
    fn remote_push(&self, remote: &str) -> Option<String>;
    /// [`Self::remote_push`] for a remote named by [`Self::upstream`] instead of by the command:
    /// a host whose answers are decoded may have to read that name again to find its key.
    fn upstream_remote_push(&self, remote: &str) -> Option<String> {
        self.remote_push(remote)
    }
    /// The text of the project's `navori.config.json`, from the top of the checkout.
    fn config_text(&self) -> Option<String>;
    /// `git remote get-url origin`.
    fn origin_url(&self) -> Option<String>;
}

/// One decision of the rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Nothing matched.
    Pass,
    /// `deny`: the rule and its message.
    Deny(&'static str, &'static str),
    /// `ask`: the rule and its message.
    Ask(&'static str, &'static str),
}

const OPAQUE_ASK: Decision =
    Decision::Ask("opaque", "this command runs code the guard cannot read");

const PROTECTED_WRITE: Decision = Decision::Ask(
    "protected-write",
    "a shell write to flight rules, project config, Claude settings, hooks or the consent store needs confirmation",
);

struct Rules {
    push: Regex,
    merge: Regex,
    publish: Regex,
    release: Regex,
    tag: Regex,
    tag_name: Regex,
    tag_list: Regex,
    push_tags: Regex,
    push_all: Regex,
    admin: Regex,
    navori_merge: Regex,
    navori_director: Regex,
    navori_director_inbox: Regex,
    navori_reclaim: Regex,
    home_merge: Regex,
    var_program: Regex,
    gh_api: Regex,
    gh_any: Regex,
    opaque: Regex,
    /// `git -C <dir>`: a directory, never the program.
    git_dir: Regex,
    span: Regex,
    script_start: Regex,
    script_expansion: Regex,
    group: Regex,
    named_path: Regex,
    still_nested: Regex,
    doubt: Regex,
    redirect_dup: Regex,
    redirect_to: Regex,
    redirection: Regex,
    blanks: Regex,
    substitution: Regex,
    not_path: Regex,
    grouping: Regex,
    name: Regex,
    assignment: Regex,
    outside: Regex,
    protected_place: Regex,
    dd: Regex,
    curl: Regex,
    git_word: Regex,
    editor: Regex,
    in_place: Regex,
    in_place_flag: Regex,
    fed_writer: Regex,
    verb_write: Regex,
    backticks: Regex,
    hidden_release: Regex,
    hidden_api_word: Regex,
    hidden_api_path: Regex,
    graphql: Regex,
    protected: Regex,
    write_verb: Regex,
    target_protected: Regex,
    target_unknown: Regex,
    api_path: Regex,
    literal_method: Regex,
    quote_cut: Regex,
    forced_redirect: Regex,
    escaped: Regex,
    origin: Regex,
}

fn rules(locale: Locale) -> Result<Rules, regex::Error> {
    let r = |text: &str| locale.ere(text);
    let gh_api = format!("{GH}api([[:space:]]|$)");
    let script = format!("{START}({SHELL_C}|eval)[[:space:]]+");
    Ok(Rules {
        push: r(&format!("{GIT}push([[:space:]]|$)"))?,
        merge: r(&format!("{GH}pr[[:space:]]+merge([[:space:]]|$)"))?,
        publish: r(
            r"(^|[[:space:]])(npm|pnpm|bun|yarn)([[:space:]]+-[^[:space:]]+)*[[:space:]]+publish([[:space:]]|$)",
        )?,
        release: r(&format!(
            "{GH}release[[:space:]]+(create|edit|upload|delete)([[:space:]]|$)"
        ))?,
        tag: r(&format!("{GIT}tag([[:space:]]|$)"))?,
        tag_name: r(&format!(
            "{GIT}tag([[:space:]]+-[^[:space:]]+)*[[:space:]]+[^-[:space:]]"
        ))?,
        tag_list: r(r"[[:space:]](-l|--list)([[:space:]]|$)")?,
        push_tags: r(r"[[:space:]]--(tags|follow-tags)([[:space:]]|$)")?,
        push_all: r(r"[[:space:]](--all|--mirror)([[:space:]]|$)")?,
        admin: r(r"[[:space:]]--admin([[:space:]]|$)")?,
        navori_merge: r(r"(^|[[:space:]]|/)navori(-rust)?[[:space:]]+merge([[:space:]]|$)")?,
        navori_director: r(r"(^|[[:space:]]|/)navori(-rust)?[[:space:]]+director([[:space:]]|$)")?,
        navori_director_inbox: r(
            r"(^|[[:space:]]|/)navori(-rust)?[[:space:]]+director[[:space:]]+inbox([[:space:]]|$)",
        )?,
        navori_reclaim: r(
            r"(^|[[:space:]]|/)navori(-rust)?[[:space:]]+worktree[[:space:]]+reclaim([[:space:]]|$)",
        )?,
        home_merge: r(
            r"(^|[[:space:]])HOME=[^[:space:]]*[[:space:]]+([^[:space:]]+[[:space:]]+)*([^[:space:]]*/)?navori(-rust)?[[:space:]]+merge([[:space:]]|$)",
        )?,
        var_program: r(
            r"(^|[[:space:]])\$([[:space:]]+[A-Za-z_][A-Za-z0-9_]*|[^[:space:]]*)[[:space:]]+(merge|director)([[:space:]]|$)",
        )?,
        gh_api: r(&gh_api)?,
        gh_any: r(r"(^|[[:space:]])gh([[:space:]]|$)")?,
        opaque: r(&format!(
            r"\$\(|`|{START}{SHELL_C}|{START}eval([[:space:]]|$)"
        ))?,
        git_dir: r(r"(^|[[:space:]])git[[:space:]]+-C[[:space:]]+[^[:space:]]+")?,
        span: r(SPAN)?,
        script_start: r(&script)?,
        script_expansion: r(&format!(r#"{script}"?(\$|`)"#))?,
        group: r(r"\([^()]*\)")?,
        named_path: r(&format!(
            r"\x01[^\x02]*({word}{PROTECTED}{word})[^\x02]*\x02",
            word = r#"[^'"();|&<>[:space:]]*"#
        ))?,
        still_nested: r(r"\$\([^()]*[()]")?,
        doubt: r(&format!("{DOUBT}|{DOUBT_GH}"))?,
        redirect_dup: r(r"[0-9]*>&[0-9-]")?,
        redirect_to: r(r">[>|]?[ \t]*([^ \t<>]+)")?,
        redirection: r(r"[0-9]*[<>]+[|]?[ \t]*[^ \t<>]*")?,
        blanks: r(r"[ \t]+")?,
        substitution: r(r"\$\(([^()]*)\)")?,
        not_path: r(r"[^A-Za-z0-9._/~-]+")?,
        grouping: r(r"[()]|\{[ \t]|[ \t]\}")?,
        name: r(r"\$\{?[A-Za-z_][A-Za-z0-9_]*\}?")?,
        assignment: r(r"^[A-Za-z_][A-Za-z0-9_]*=")?,
        outside: r(r"^([/~&-]|\$\{?TMP)")?,
        protected_place: r(r"\.claude|\.navori|navori\.config|flight-rules")?,
        dd: r(r"(^|[ \t])dd[ \t]")?,
        curl: r(r"(^|[ \t])curl[ \t]")?,
        git_word: r(r"(^|[ \t])git[ \t]")?,
        editor: r(r"sed|perl")?,
        in_place: r(r" -[^ ]*i")?,
        in_place_flag: r(r"^-[^ ]*i")?,
        fed_writer: r(r"^(rm|mv|cp|ln|truncate|chmod|chown|tee|sponge|checkout|restore)$")?,
        verb_write: r(&format!("{WRITE_VERB}|{OTHER_WRITE}|{DOUBT_TARGET}"))?,
        backticks: r("`[^`]*`")?,
        hidden_release: r(&format!(r"{GH}release[[:space:]]+(\$[[:space:]]|_Q_|`)"))?,
        hidden_api_word: r(&format!(
            r"{GH}api[[:space:]]+([^[:space:]]+[[:space:]]+)*(\$[[:space:]]|`)"
        ))?,
        hidden_api_path: r(&format!(
            r"{GH}api[[:space:]]+(.*[[:space:]])?[^[:space:]=]*\$([[:space:]]|$)|{GH}api[[:space:]]+((-X|--method)[[:space:]]+[A-Z]+[[:space:]]+)?_Q_"
        ))?,
        graphql: r(GRAPHQL_MERGE)?,
        protected: r(PROTECTED)?,
        write_verb: r(&format!(
            // The last: an `rsync` whose destination, its last word, is protected.
            r"{WRITE_VERB}|{OTHER_WRITE}|(^|[[:space:]])rsync[[:space:]].*{PROTECTED}[^[:space:]]*([[:space:]]+(-[^[:space:]]*|[0-9]*>[^[:space:]]*))*[[:space:]]*$"
        ))?,
        target_protected: r(&format!(">[>[:space:]]*[^[:space:];&|<>]*{PROTECTED}"))?,
        // A redirect target that is not the literal path: it asks when the text names one.
        target_unknown: r(r"(>[>[:space:]]*([^[:space:]<>]*(\$|`|_Q_|\\|\*|\?|\[)|$|<))")?,
        api_path: r(API_PATH)?,
        literal_method: r(LITERAL_METHOD)?,
        quote_cut: r(&format!(
            r#"(^|[^[:alnum:]_-])gh([[:space:]]+{WORD}+)*[[:space:]]+api([[:space:]]+{WORD}+)*[[:space:]]+{WORD}*{CUT}{WORD}*([[:space:]]+{WORD}+)*[[:space:]]+["']?[$`-]"#
        ))?,
        forced_redirect: r(r">&([^0-9\n-])")?,
        escaped: r(r#"\\(["\\$`])"#)?,
        origin: r(r"^.*[:/]([^/:]+/[^/]+)$")?,
    })
}

/// `owner/name` of a remote URL, as the shell's sed leaves it.
fn owner_name(url: &str, rules: &Rules) -> String {
    let short = rules
        .origin
        .captures(url)
        .and_then(|c| c.get(1))
        .map_or(url, |m| m.as_str());
    short.strip_suffix(".git").unwrap_or(short).to_owned()
}

/// The `integrationBranches` of the config text, read as the shell's sed and tr read it: the
/// last occurrence of the key that is followed by a closed array (sed backtracks past the other
/// mentions), on the text with its line breaks removed, quotes and blanks dropped.
fn integration_branches(config: &str) -> BTreeSet<String> {
    const KEY: &str = "\"integrationBranches\"";
    // `[[:space:]]` once the line breaks are gone.
    const BLANKS: [char; 4] = [' ', '\t', '\u{b}', '\u{c}'];
    let flat: String = config
        .chars()
        .filter(|c| !matches!(c, '\n' | '\r'))
        .collect();
    let array_after = |at: usize| {
        let rest = flat[at + KEY.len()..].trim_start_matches(BLANKS);
        let rest = rest.strip_prefix(':')?.trim_start_matches(BLANKS);
        let rest = rest.strip_prefix('[')?;
        rest.find(']').map(|end| &rest[..end])
    };
    let Some(array) = flat.rmatch_indices(KEY).find_map(|(at, _)| array_after(at)) else {
        return BTreeSet::new();
    };
    array
        .chars()
        .filter(|c| !matches!(c, '"' | ' ' | '\t'))
        .collect::<String>()
        .split(',')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn tokens(segment: &str) -> Vec<&str> {
    segment
        .split([' ', '\t'])
        .filter(|t| !t.is_empty())
        .collect()
}

/// The branches a `git push` writes: `None` where one cannot be told.
fn push_destinations(segment: &str, host: &dyn Host) -> Vec<Option<String>> {
    let all = tokens(segment);
    // The push rule matches any `[[:space:]]`, tokens split on space and tab, so a segment may
    // hold no `push` token. As in the shell, every token is then read for `-c`, none is a
    // positional and the destination is the implicit one.
    let at = all.iter().position(|t| *t == "push").unwrap_or(all.len());
    // A `-c push.*` or `-c remote.*` before the subcommand rewrites where the push goes.
    let mut unknown = false;
    let mut prev = "";
    for token in &all[..at] {
        let low = token.to_ascii_lowercase();
        let config = |key: &str| key.starts_with("push.") || key.starts_with("remote.");
        if (prev == "-c" && config(&low)) || low.strip_prefix("-c").is_some_and(config) {
            unknown = true;
        }
        prev = token;
    }
    let mut positional = Vec::new();
    let mut skip = false;
    for token in all.get(at + 1..).unwrap_or_default() {
        if skip {
            skip = false;
        } else if matches!(
            *token,
            "-o" | "--push-option" | "--repo" | "--receive-pack" | "--exec"
        ) {
            skip = true;
        } else if !token.starts_with('-') {
            // The shell would expand or unquote it: the real name is not on the page.
            if token.contains(['$', '\\', '\'', '"']) {
                unknown = true;
            }
            positional.push(*token);
        }
    }
    let current = || host.current_branch().filter(|b| !b.is_empty());
    let implicit = || {
        let refspec = match positional.first() {
            Some(typed) => host.remote_push(typed),
            None => match host
                .upstream()
                .and_then(|u| u.split_once('/').map(|(r, _)| r.to_owned()))
                .filter(|r| !r.is_empty())
            {
                Some(upstream) => host.upstream_remote_push(&upstream),
                None => host.remote_push("origin"),
            },
        };
        if refspec.is_some_and(|p| !p.is_empty()) {
            return None;
        }
        match host.push_default().as_deref() {
            Some("upstream" | "tracking") => host
                .upstream()
                .and_then(|u| u.split_once('/').map(|(_, branch)| branch.to_owned()))
                .filter(|b| !b.is_empty()),
            Some("simple" | "current") | None => current(),
            Some(_) => None,
        }
    };
    let refs = positional.get(1..).unwrap_or_default();
    let mut out = Vec::new();
    if unknown {
        out.push(None);
    }
    if refs.is_empty() {
        out.push(implicit());
        return out;
    }
    out.extend(refs.iter().map(|reference| {
        let reference = reference.strip_prefix('+').unwrap_or(reference);
        let dst = reference.split_once(':').map_or(reference, |(_, d)| d);
        let dst = dst.strip_prefix("refs/heads/").unwrap_or(dst);
        match dst {
            // `?` is the shell's marker for an unknown destination, so a literal one asks too.
            "" | "?" => None,
            "HEAD" | "@" => current(),
            other => Some(other.to_owned()),
        }
    }));
    out
}

/// The repos a `gh` segment names with `-R`/`--repo` or a `repos/<o>/<n>` API path.
fn named_repos(segment: &str) -> Vec<String> {
    let all = tokens(segment);
    let mut out = Vec::new();
    let mut iter = all.iter().copied();
    while let Some(token) = iter.next() {
        if token == "-R" || token == "--repo" {
            if let Some(value) = iter.next() {
                out.push(value.to_owned());
            }
        } else if let Some(value) = token.strip_prefix("--repo=") {
            out.push(value.to_owned());
        } else if let Some(path) = token
            .strip_prefix("/repos/")
            .or_else(|| token.strip_prefix("repos/"))
        {
            let mut parts = path.split('/');
            if let (Some(owner), Some(name)) = (parts.next(), parts.next()) {
                out.push(format!("{owner}/{name}"));
            }
        }
    }
    out
}

/// Whether a `gh api` segment may write: a method that is not a literal GET or HEAD (attached
/// and clustered flags count), data flags without a method (`gh` turns them into a POST), or a
/// word after `gh` that the shell expands and so may be either.
fn api_writes(segment: &str, rules: &Rules) -> bool {
    let (mut has_method, mut data, mut after_gh) = (false, false, false);
    let mut iter = tokens(segment).into_iter();
    while let Some(token) = iter.next() {
        if after_gh && token.starts_with(['$', '`']) {
            return true;
        }
        let mut method = None;
        if token == "gh" {
            after_gh = true;
        } else if token == "--method" {
            method = Some(iter.next().unwrap_or(""));
        } else if let Some(value) = token.strip_prefix("--method=") {
            method = Some(value);
        } else if token.starts_with("--") {
            data |= ["--field", "--raw-field", "--input"]
                .iter()
                .any(|flag| token.split('=').next() == Some(*flag));
        } else if let Some(cluster) = token.strip_prefix('-') {
            let end = cluster
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(cluster.len());
            let letters = &cluster[..end];
            if let Some(at) = letters.find('X') {
                let value = &cluster[at + 1..];
                method = Some(if value.is_empty() {
                    iter.next().unwrap_or("")
                } else {
                    value
                });
            } else {
                data |= letters.contains(['f', 'F']);
            }
        }
        if let Some(value) = method {
            has_method = true;
            if !rules.literal_method.is_match(value) {
                return true;
            }
        }
    }
    data && !has_method
}

/// Whether a `gh` segment is a call known to only read.
fn gh_reads(segment: &str, rules: &Rules) -> bool {
    let all = tokens(segment);
    if segment.contains('`') || all.iter().filter(|t| **t == "gh").count() != 1 {
        return false;
    }
    let mut rest = all.iter().copied().skip_while(|t| *t != "gh").skip(1);
    let mut word = || loop {
        match rest.next()? {
            "-R" | "--repo" => {
                rest.next();
            }
            token if token.starts_with("--repo=") => {}
            token => return Some(token),
        }
    };
    match word() {
        Some("api") => {
            // A quoted word with blanks may be a flag unless it is the value of one of these.
            let hidden_flag = all.iter().enumerate().any(|(at, token)| {
                *token == "_Q_"
                    && !matches!(
                        at.checked_sub(1).and_then(|p| all.get(p)).copied(),
                        Some(
                            "-H" | "--header"
                                | "-q"
                                | "--jq"
                                | "-t"
                                | "--template"
                                | "-p"
                                | "--preview"
                        )
                    )
            });
            !hidden_flag && !api_writes(segment, rules)
        }
        Some("search") => true,
        Some(group) if GH_GROUPS.contains(&group) => {
            word().is_some_and(|verb| GH_READ_VERBS.contains(&verb))
        }
        _ => false,
    }
}

/// Whether a segment writes a protected path: a redirect to it (or to a target that cannot be
/// told while the segment names one) or a write verb next to it.
fn writes_protected(segment: &str, rules: &Rules) -> bool {
    rules.target_protected.is_match(segment)
        || (rules.protected.is_match(segment)
            && (rules.target_unknown.is_match(segment) || rules.write_verb.is_match(segment)))
}

/// Whether a line leaves a `$(` or a backtick open, once every closed pair is gone.
fn left_open(line: &str, rules: &Rules) -> bool {
    let mut rest = line.to_owned();
    while rules.group.is_match(&rest) {
        rest = rules.group.replace_all(&rest, "").into_owned();
    }
    let rest = rules.backticks.replace_all(&rest, "");
    rest.contains("$(") || rest.contains('`')
}

/// How the quote reader yields what it reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Quotes {
    /// Each line alone, its comments kept.
    Line,
    /// Quotes may span lines, comments are dropped, heredoc bodies are read line by line.
    Whole,
    /// As `Whole`, but each outermost quoted string is replaced by its text, as the shell hands
    /// a script to `sh -c`; heredoc bodies stay as written.
    Peel,
}

/// THE QUOTE READER. Quotes pair once, left to right, a `$(...)` inside double quotes opening
/// code of its own. No quote or `#` pairs past a `\x05` line, which parts two readings of the
/// hidden code. Positions are those of the characters; reading past the end gives `\0`.
struct Reader(Vec<char>);

impl Reader {
    fn at(&self, j: usize) -> char {
        self.0.get(j).copied().unwrap_or('\0')
    }

    fn comment(&self, j: usize) -> bool {
        self.at(j) == '#'
            && (j == 0 || self.at(j - 1).is_ascii_whitespace() || ";&|(".contains(self.at(j - 1)))
    }

    /// The position of the line break at or after `j`, or `end`.
    fn eol(&self, mut j: usize, end: usize) -> usize {
        while j < end && self.at(j) != '\n' {
            j += 1;
        }
        j
    }

    fn heredoc(&self, j: usize) -> bool {
        self.at(j) == '<'
            && self.at(j + 1) == '<'
            && self.at(j + 2) != '<'
            && (j == 0 || self.at(j - 1) != '<')
    }

    /// The delimiter of the heredoc opened at `j`.
    fn delimiter(&self, mut j: usize, end: usize) -> String {
        j += 2;
        if self.at(j) == '-' {
            j += 1;
        }
        while matches!(self.at(j), ' ' | '\t') {
            j += 1;
        }
        let mut word = String::new();
        while j < end && !(self.at(j).is_ascii_whitespace() || ";&|<>()".contains(self.at(j))) {
            if !matches!(self.at(j), '\'' | '"' | '\\') {
                word.push(self.at(j));
            }
            j += 1;
        }
        word
    }

    /// The position that ends the heredoc body after the line break at `j`.
    fn body_end(&self, mut j: usize, end: usize, word: &str) -> usize {
        while j + 1 < end {
            let stop = self.eol(j + 1, end);
            let line: String = self.0[j + 1..stop].iter().collect();
            j = stop;
            if line.trim_start_matches('\t') == word {
                break;
            }
        }
        j
    }

    /// The `)` that closes the `(` at `j`.
    fn paren(&self, mut j: usize, end: usize) -> Option<usize> {
        let (mut depth, mut pending) = (0usize, String::new());
        while j < end && self.at(j) != '\u{5}' {
            match self.at(j) {
                '\\' => j += 1,
                '\'' | '"' => j = self.quote(j, end).unwrap_or(j),
                _ if self.comment(j) => j = self.eol(j, end) - 1,
                _ if self.heredoc(j) => pending = self.delimiter(j, end),
                '\n' if !pending.is_empty() => {
                    j = self.body_end(j, end, &pending) - 1;
                    pending.clear();
                }
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(j);
                    }
                }
                _ => {}
            }
            j += 1;
        }
        None
    }

    /// The position that closes the quote opened at `i`.
    fn quote(&self, i: usize, end: usize) -> Option<usize> {
        let open = self.at(i);
        let ansi = i > 0 && self.at(i - 1) == '$';
        let mut j = i + 1;
        while j < end && self.at(j) != '\u{5}' {
            let c = self.at(j);
            if c == open {
                return Some(j);
            }
            if open != '\'' || ansi {
                if c == '\\' {
                    j += 1;
                } else if open != '\'' && c == '$' && self.at(j + 1) == '(' {
                    j = self.paren(j + 1, end).unwrap_or(j);
                } else if open == '"' && c == '`' {
                    j = self.quote(j, end).unwrap_or(j);
                }
            }
            j += 1;
        }
        None
    }

    /// The quoted string from `i` to `k`. Read as data, one that names a protected place stays
    /// as one word, another with blanks becomes `_Q_`, and in the rest its separators turn
    /// into `_`.
    fn word(&self, i: usize, k: usize, mode: Quotes, out: &mut String) {
        let mut text = String::new();
        let mut j = i + 1;
        let mut code = i;
        while j < k {
            // The outer quote takes no backslash off what a substitution holds.
            if mode == Quotes::Peel && self.at(i) == '"' && j > code {
                if self.at(j) == '$' && self.at(j + 1) == '(' {
                    code = self.paren(j + 1, k).unwrap_or(code);
                } else if self.at(j) == '\\' && "\"\\$`".contains(self.at(j + 1)) {
                    j += 1;
                }
            }
            text.push(self.at(j));
            j += 1;
        }
        let neutral = |text: &str, blanks: bool| {
            text.replace(
                |c: char| ";&|<>#\"'".contains(c) || blanks && c.is_ascii_whitespace(),
                "_",
            )
        };
        if mode == Quotes::Peel {
            // On one line, a `#` in it is data; across lines it may open a comment of the
            // script.
            if !text.contains('\n') {
                text = text.replace('#', "_");
            }
            if self.at(i) == '"' {
                text = lone_quotes(&text);
            }
            out.push_str(&text);
        } else if [
            ".claude",
            ".navori",
            "navori.config.json",
            "flight-rules.json",
        ]
        .iter()
        .any(|name| text.contains(name))
        {
            out.push_str(&neutral(&text, true));
        } else if self.0[i + 1..k].iter().any(char::is_ascii_whitespace) {
            out.push_str("_Q_");
        } else {
            out.push_str(&neutral(&text, false));
        }
    }
}

/// A quote that pairs with none inside a double-quoted string is text: turned into one.
fn lone_quotes(text: &str) -> String {
    let mut reader = Reader(text.chars().collect());
    let end = reader.0.len();
    let mut j = 0;
    while j < end {
        match reader.at(j) {
            '\\' => j += 1,
            '\'' | '"' => match reader.quote(j, end) {
                Some(k) => j = k,
                None => reader.0[j] = '_',
            },
            _ => {}
        }
        j += 1;
    }
    reader.0.into_iter().collect()
}

/// The text as [`Quotes`] says, backslash-newline joined first.
fn read_quotes(text: &str, mode: Quotes) -> String {
    let reader = Reader(text.replace("\\\n", " ").chars().collect());
    let end = reader.0.len();
    let mut out = String::new();
    let (mut pending, mut body_word, mut line) = (String::new(), None::<String>, String::new());
    let (mut i, mut line_end) = (0, 0);
    while i < end {
        if i >= line_end {
            line_end = reader.eol(i, end) + 1;
        }
        let limit = if mode == Quotes::Line || body_word.is_some() {
            line_end - 1
        } else {
            end
        };
        let c = reader.at(i);
        if c == '\\' {
            if mode != Quotes::Peel || body_word.is_some() {
                out.push(c);
            }
            out.extend(reader.0.get(i + 1));
            i += 1;
        } else if matches!(c, '\'' | '"') && !(body_word.is_some() && mode == Quotes::Peel) {
            match reader.quote(i, limit) {
                Some(k) => {
                    reader.word(i, k, mode, &mut out);
                    i = k;
                }
                None if mode == Quotes::Peel => out.push(c),
                None => {}
            }
        } else if mode != Quotes::Line && body_word.is_none() && reader.comment(i) {
            i = reader.eol(i, end) - 1;
        } else {
            out.push(c);
            if body_word.is_none() && reader.heredoc(i) {
                pending = reader.delimiter(i, reader.eol(i, end));
            }
            if c == '\n' {
                if body_word.as_deref() == Some(line.as_str()) {
                    body_word = None;
                } else if body_word.is_none() && !pending.is_empty() {
                    body_word = Some(std::mem::take(&mut pending));
                }
                line.clear();
            } else if body_word.is_some() && c != '\t' {
                line.push(c);
            }
        }
        i += 1;
    }
    out
}

/// The segments the rules judge: each line read alone, then, when it differs, the text read
/// whole, so both readings are judged.
fn segments_of(text: &str, locale: Locale, rules: &Rules) -> Vec<String> {
    let cut = |read: &str| -> Vec<String> {
        read.split('\n')
            .flat_map(|line| {
                let line = rules.redirect_dup.replace_all(line, "");
                line.replace(['(', ')', '{', '}'], " ")
                    .split([';', '|', '&'])
                    .map(|segment| segment.trim_matches(|c| locale.whitespace(c)).to_owned())
                    .collect::<Vec<_>>()
            })
            .filter(|segment| !segment.is_empty())
            .collect()
    };
    let lines = read_quotes(text, Quotes::Line);
    let mut segments = cut(&lines);
    if text.contains(['\n', '#']) {
        let whole = read_quotes(text, Quotes::Whole);
        if whole != lines {
            segments.extend(cut(&whole));
        }
    }
    segments
}

/// THE WRITERS. A protected path reached through a name: a loop list, an assigned value, a `cd`,
/// `read` or `xargs` input. Names are expanded as the text binds them, and each writer's targets
/// are judged; a target is a write when it names a protected path or, after a `cd` into one, is
/// not an absolute or temporary path.
struct Writers<'r> {
    rules: &'r Rules,
    bound: BTreeMap<String, String>,
    /// The first protected path the text names: what `read` is fed.
    source: String,
    inside: bool,
    /// An earlier part of the pipeline names a protected path.
    fed: bool,
    found: bool,
}

impl Writers<'_> {
    fn bad(&self, target: &str) -> bool {
        self.rules.protected.is_match(target)
            || (self.inside && !target.is_empty() && !self.rules.outside.is_match(target))
    }

    fn expand(&self, text: &str) -> String {
        self.rules
            .name
            .replace_all(text, |found: &regex::Captures<'_>| {
                let name = found[0].replace(['$', '{', '}'], "");
                self.bound
                    .get(&name)
                    .cloned()
                    .unwrap_or_else(|| found[0].to_owned())
            })
            .into_owned()
    }

    fn segment(&mut self, segment: &str) {
        for target in self.rules.redirect_to.captures_iter(segment) {
            let target = self.expand(&target[1]);
            self.found |= self.bad(&target);
        }
        let segment = self.rules.redirection.replace_all(segment, " ");
        let words: Vec<String> = self
            .rules
            .blanks
            .split(&segment)
            .map(|word| self.expand(word))
            .collect();
        let word = |j: usize| words.get(j).map_or("", String::as_str);
        let has = |re: &Regex| re.is_match(&segment);
        let flag = |w: &str| w.starts_with('-');
        for i in 0..words.len() {
            let raw = word(i);
            let verb = raw.rsplit('/').next().unwrap_or(raw);
            let after = i + 1..words.len();
            if let Some(path) = raw.strip_prefix("of=").filter(|_| has(&self.rules.dd)) {
                self.found |= self.bad(path);
            } else if let Some((name, value)) = raw
                .split_once('=')
                .filter(|_| self.rules.assignment.is_match(raw))
            {
                self.bound.insert(name.to_owned(), value.to_owned());
            } else if verb == "for" && word(i + 2) == "in" {
                for j in i + 3..words.len() {
                    if !self.bound.contains_key(word(i + 1))
                        || self.rules.protected.is_match(word(j))
                    {
                        self.bound
                            .insert(word(i + 1).to_owned(), word(j).to_owned());
                    }
                }
                return;
            } else if verb == "read" {
                for j in after.filter(|j| !flag(word(*j))) {
                    self.bound.insert(word(j).to_owned(), self.source.clone());
                }
            } else if verb == "cd" || verb == "pushd" {
                let mut j = i + 1;
                while flag(word(j)) {
                    j += 1;
                }
                if self.rules.protected.is_match(word(j)) {
                    self.inside = true;
                } else if word(j).starts_with(['/', '~', '$']) {
                    self.inside = false;
                }
                return;
            } else if verb == "xargs" {
                let editor = has(&self.rules.editor);
                self.found |= self.fed
                    && after.clone().any(|j| {
                        self.rules.fed_writer.is_match(word(j))
                            || (editor && self.rules.in_place_flag.is_match(word(j)))
                    });
            } else if matches!(
                verb,
                "rm" | "mv" | "truncate" | "chmod" | "chown" | "sponge" | "tee"
            ) || (matches!(verb, "sed" | "perl") && has(&self.rules.in_place))
                || (matches!(verb, "checkout" | "restore") && has(&self.rules.git_word))
            {
                self.found |= after.clone().any(|j| !flag(word(j)) && self.bad(word(j)));
                return;
            } else if matches!(verb, "cp" | "ln" | "install" | "rsync") {
                let (mut last, mut into) = ("", "");
                for j in after {
                    if word(j) == "-t" {
                        into = word(j + 1);
                    }
                    if !word(j).is_empty() && !flag(word(j)) {
                        last = word(j);
                    }
                }
                self.found |= self.bad(if into.is_empty() { last } else { into });
                return;
            } else if (verb == "-o" || verb == "--output") && has(&self.rules.curl) {
                self.found |= self.bad(word(i + 1));
            } else if verb == "-delete" {
                self.found |= (0..i).any(|j| {
                    !flag(word(j))
                        && word(j) != "find"
                        && (self.rules.protected.is_match(word(j)) || self.inside)
                });
            }
        }
    }
}

/// Whether a text, already read by [`read_quotes`], writes a protected path through a name.
fn writers(read: &str, rules: &Rules) -> bool {
    let text = format!("{read}\n");
    let source = rules
        .protected
        .find(&text)
        .map(|m| m.as_str().to_owned())
        .unwrap_or_default();
    // Walked with each substitution as the value it stands for; what each one holds is walked
    // too.
    let mut values = text.clone();
    while let Some(found) = rules.substitution.captures(&values) {
        if walk(&found[1], &source, rules) {
            return true;
        }
        let value = format!("$_{}_", rules.not_path.replace_all(&found[1], "_"));
        let at = found.get_match().range();
        values.replace_range(at, &value);
    }
    walk(&values, &source, rules)
}

fn walk(text: &str, source: &str, rules: &Rules) -> bool {
    let text = text.replace(">|", "> ");
    let text = rules.redirect_dup.replace_all(&text, "").replace("||", ";");
    let text = rules.grouping.replace_all(&text, " ");
    let mut walk = Writers {
        rules,
        bound: BTreeMap::new(),
        source: source.to_owned(),
        inside: false,
        fed: false,
        found: false,
    };
    for statement in text.split([';', '&', '\n']).filter(|s| !s.is_empty()) {
        walk.fed = walk.inside;
        for part in statement.split('|') {
            walk.segment(part);
            walk.fed |= walk.inside || rules.protected.is_match(part);
        }
    }
    walk.found
}

/// Whether the command writes a protected path through a name. With a script or a substitution
/// in it, it is also read with one level of quoting off, and two.
fn writes_through(cmd: &str, gate: bool, rules: &Rules) -> bool {
    let once = gate.then(|| read_quotes(cmd, Quotes::Peel));
    let twice = once
        .as_deref()
        .map(|once| read_quotes(once, Quotes::Peel))
        .filter(|twice| Some(twice) != once.as_ref());
    [Some(cmd), once.as_deref(), twice.as_deref()]
        .into_iter()
        .flatten()
        .any(|text| writers(&read_quotes(text, Quotes::Whole), rules))
}

/// The text the segment rules may miss. Hidden code is read twice: without any quote, so every
/// separator in it cuts, and with its own quotes, so a quoted `|` or `;` does not. The hidden
/// code is every substitution closed on its line, and everything from the first line whose end
/// is not certain (a `$(` or backtick left open, a `sh -c` or an `eval`); the second reading
/// takes one level of quoting off that rest, as the shell does to a script. Then the command
/// with its quotes paired left to right across lines; and the command with each substitution
/// collapsed to `$`, or to the protected path it names, so what surrounds it keeps its shape.
/// A `\x05` line parts the readings, so no quote pairs from one into the next. `>|` and `>&` read as `>`.
fn hidden_code(joined: &str, rules: &Rules) -> String {
    let spans = |text: &str| -> Vec<String> {
        text.split('\n')
            .flat_map(|line| rules.span.find_iter(line))
            .map(|m| m.as_str().strip_prefix("$(").unwrap_or(m.as_str()))
            .map(|found| found.replace('`', ";"))
            .collect()
    };
    let open: Vec<&str> = joined
        .split('\n')
        .skip_while(|line| !(rules.script_start.is_match(line) || left_open(line, rules)))
        .collect();
    let open = open.join("\n");
    let one_line = |text: &str| text.replace('\n', "\u{3}");
    let restore = |text: &str| text.replace('\u{3}', "\n");
    let peeled = read_quotes(&open, Quotes::Peel);
    let code: Vec<String> = spans(joined)
        .into_iter()
        .chain([open.replace('`', ";")])
        .map(|found| found.replace(['\'', '"', '\\'], ""))
        .collect();
    let code = code.join("\n");
    let both = format!("{joined}\n{peeled}");
    // Line by line, and as one line for a substitution that spans several; then what each one
    // holds, for one nested in another.
    let whole = one_line(&both);
    let nested: Vec<String> = spans(&both).into_iter().chain(spans(&whole)).collect();
    let lines: Vec<&str> = both
        .split('\n')
        .chain([whole.as_str()])
        .chain(nested.iter().map(String::as_str))
        .collect();
    let apart = "\u{5}".to_owned();
    let mut out = vec![code.clone(), apart.clone(), peeled.clone(), apart.clone()];
    out.extend(spans(&both));
    out.push(apart.clone());
    // What a substitution that spans lines, or holds a quoted one, holds.
    let mut spanned = String::new();
    if joined.contains('\n') || joined.contains("\"$(") {
        spanned = spans(&whole)
            .iter()
            .filter(|span| span.contains('\u{3}') || span.contains("\"$("))
            .map(|span| format!("{}\n\u{5}\n", restore(span)))
            .collect();
    }
    let mut held = format!("{peeled}\n\u{5}\n{spanned}");
    out.extend([spanned, apart.clone()]);
    // A script inside a script: more levels of quoting off while they change it, three at most.
    for _ in 0..3 {
        let again = read_quotes(&held, Quotes::Peel);
        if again == held {
            break;
        }
        out.extend([again.clone(), apart.clone()]);
        held = again;
    }
    // `git -C $(pwd) push` with its quotes gone, and `push "$(a 'b(c)')"` with them.
    out.extend(
        lines
            .iter()
            .copied()
            .chain(code.split('\n'))
            .map(|line| restore(&rules.span.replace_all(line, "$$"))),
    );
    // `rm "$(ls <protected>)"` writes the path it names.
    out.extend(lines.iter().map(|line| {
        let marked = rules.span.replace_all(line, "\u{1}${0}\u{2}");
        let named = rules.named_path.replace_all(&marked, "${1}");
        restore(&named.replace(['\u{1}', '\u{2}'], ""))
    }));
    let out = out.join("\n").replace(">|", "> ");
    rules
        .forced_redirect
        .replace_all(&out, "> ${1}")
        .into_owned()
}

/// Whether a substitution nests deeper than [`SPAN`] reads: three rounds of dropping the
/// innermost parentheses still leave one inside a `$(`.
fn too_deep(text: &str, rules: &Rules) -> bool {
    let mut rest = text.to_owned();
    for _ in 0..3 {
        rest = rules.group.replace_all(&rest, "_").into_owned();
    }
    rules.still_nested.is_match(&rest)
}

/// What holds for the whole command while its segments are judged.
#[derive(Clone, Copy)]
struct Command {
    /// The payload carries an `agent_id`.
    agent: bool,
    /// It may hide code from the segment rules.
    gate: bool,
    /// A `gh api` call goes on after a cut: no `gh` segment is a known read.
    cut: bool,
}

fn segment_decision(
    segment: &str,
    command: Command,
    rules: &Rules,
    host: &dyn Host,
    integration: &BTreeSet<String>,
    origin: &str,
) -> (Option<Decision>, Vec<Decision>) {
    let m = |re: &Regex| re.is_match(segment);
    let deny = |rule, text| Some(Decision::Deny(rule, text));
    let mut asks = Vec::new();
    if m(&rules.publish) {
        return (deny("publish", "publishing a package is blocked"), asks);
    }
    if m(&rules.release) {
        return (
            deny(
                "release",
                "gh release create, edit, upload and delete are blocked",
            ),
            asks,
        );
    }
    if m(&rules.tag) && m(&rules.tag_name) && !m(&rules.tag_list) {
        return (
            deny("tag", "creating, moving or deleting a tag is blocked"),
            asks,
        );
    }
    let pushes = m(&rules.push);
    if pushes && m(&rules.push_tags) {
        return (deny("push-tags", "pushing tags is blocked"), asks);
    }
    let destinations = if pushes {
        push_destinations(segment, host)
    } else {
        Vec::new()
    };
    if pushes && (m(&rules.push_all) || destinations.iter().any(|d| d.as_deref() == Some(MAIN))) {
        return (deny("push-main", "pushing to main is blocked"), asks);
    }
    if m(&rules.merge) && m(&rules.admin) {
        return (deny("admin-merge", "gh pr merge --admin is blocked"), asks);
    }
    if command.agent && m(&rules.navori_merge) {
        return (
            deny(
                "merge-from-agent",
                "navori merge is for the director only; ask the director to merge",
            ),
            asks,
        );
    }
    if command.agent && m(&rules.navori_director) && !m(&rules.navori_director_inbox) {
        return (
            deny(
                "merge-from-agent",
                "navori director is for the director only (only inbox is read-only); ask the director",
            ),
            asks,
        );
    }
    if command.agent && m(&rules.navori_reclaim) {
        return (
            deny(
                "merge-from-agent",
                "navori worktree reclaim is for the director only; ask the director",
            ),
            asks,
        );
    }
    if m(&rules.merge) {
        asks.push(Decision::Ask(
            "pr-merge",
            "every gh pr merge needs confirmation",
        ));
    }
    if pushes {
        if destinations.iter().any(Option::is_none) {
            asks.push(Decision::Ask(
                "push-unknown-destination",
                "the destination of this push cannot be told",
            ));
        }
        if destinations
            .iter()
            .flatten()
            .any(|d| integration.contains(d))
        {
            asks.push(Decision::Ask(
                "push-integration",
                "a push to an integration branch is a merge",
            ));
        }
    }
    if m(&rules.gh_api) && m(&rules.api_path) && api_writes(segment, rules) {
        asks.push(Decision::Ask(
            "api-write",
            "a gh api write to merge, refs or releases needs confirmation",
        ));
    }
    if m(&rules.gh_any)
        && (command.cut || !gh_reads(segment, rules))
        && named_repos(segment)
            .iter()
            .any(|repo| origin.is_empty() || repo != origin)
    {
        asks.push(Decision::Ask(
            "other-repo",
            "this gh call names a repo other than origin",
        ));
    }
    if m(&rules.home_merge) {
        asks.push(Decision::Ask(
            "home-merge",
            "navori merge with HOME overridden needs confirmation",
        ));
    }
    if rules
        .var_program
        .is_match(&rules.git_dir.replace_all(segment, " git"))
    {
        asks.push(OPAQUE_ASK);
    }
    // A `gh release` or `gh api` with a part that cannot be told.
    if command.gate
        && (m(&rules.hidden_release)
            || m(&rules.hidden_api_word)
            || (m(&rules.hidden_api_path) && api_writes(segment, rules)))
    {
        asks.push(OPAQUE_ASK);
    }
    if writes_protected(segment, rules) {
        asks.push(PROTECTED_WRITE);
    }
    (None, asks)
}

/// Whether [`QUOTE_CUT`] shows in a line, as written or with one level of quoting undone, as a
/// `sh -c` or `eval` script carries it.
fn quote_cut(cmd: &str, rules: &Rules) -> bool {
    let joined = cmd.replace("\\\n", " ");
    let quoted = joined.replace("'\\''", "'");
    let unescaped = rules.escaped.replace_all(&quoted, "${1}").into_owned();
    [joined, unescaped]
        .iter()
        .any(|text| text.split('\n').any(|line| rules.quote_cut.is_match(line)))
}

/// The decision for one command. `agent` is whether the payload carries an `agent_id`.
///
/// # Errors
/// An invalid pattern (a build defect).
pub fn classify(
    cmd: &str,
    agent: bool,
    locale: Locale,
    host: &dyn Host,
) -> Result<Decision, Failure> {
    let rules = rules(locale).map_err(|e| Failure(format!("autonomy-guard pattern: {e}")))?;
    let segments = segments_of(cmd, locale, &rules);
    let integration = host
        .config_text()
        .map(|text| integration_branches(&text))
        .unwrap_or_default();
    let origin = host
        .origin_url()
        .map(|url| owner_name(&url, &rules))
        .unwrap_or_default();
    // The shell tests the joined text with its line breaks turned into blanks.
    let flat = cmd.replace("\\\n", " ").replace('\n', " ");
    let mut asks = Vec::new();
    if rules.graphql.is_match(&flat) && rules.gh_api.is_match(&flat) {
        asks.push(Decision::Ask(
            "graphql-merge",
            "a GraphQL merge mutation needs confirmation",
        ));
    }
    let gate = rules.opaque.is_match(&flat);
    let command = Command {
        agent,
        gate,
        cut: quote_cut(cmd, &rules),
    };
    let judge =
        |segment: &str| segment_decision(segment, command, &rules, host, &integration, &origin);
    for segment in &segments {
        let (deny, found) = judge(segment);
        if let Some(deny) = deny {
            return Ok(deny);
        }
        asks.extend(found);
    }
    // In the hidden code nothing denies: whatever the rules would stop there asks `opaque`.
    if gate && asks.is_empty() {
        let joined = cmd.replace("\\\n", " ");
        let code = hidden_code(&joined, &rules);
        let hidden = segments_of(&code, locale, &rules);
        let stops = hidden.iter().any(|segment| {
            let (deny, found) = judge(segment);
            deny.is_some() || !found.is_empty()
        });
        // A script that is an expansion, and a GraphQL merge behind a quote.
        let script_is_expansion = [&joined, &code].iter().any(|text| {
            text.split('\n')
                .any(|line| rules.script_expansion.is_match(line))
        });
        let graphql_merge = rules.graphql.is_match(&flat)
            && hidden.iter().any(|segment| rules.gh_api.is_match(segment));
        // Code nested past what is read is doubt when an action shows.
        let doubt = too_deep(&flat, &rules)
            && (rules.doubt.is_match(&flat)
                || (rules.protected.is_match(&flat)
                    && rules.verb_write.is_match(&flat.replace(['(', ')'], " "))));
        if stops || script_is_expansion || graphql_merge || doubt {
            asks.push(OPAQUE_ASK);
        }
    }
    // A protected path reached through a name. The gate is wide: a path may be put together.
    if rules.protected_place.is_match(&flat) && writes_through(cmd, gate, &rules) {
        asks.push(PROTECTED_WRITE);
    }
    // `>|` and `>&file` write too, but the segment split cuts them at the `|` or `&`.
    let forced = cmd.replace(">|", "> ");
    let forced = rules.forced_redirect.replace_all(&forced, "> ${1}");
    if forced != cmd
        && segments_of(&forced, locale, &rules)
            .iter()
            .any(|segment| writes_protected(segment, &rules))
    {
        asks.push(PROTECTED_WRITE);
    }
    Ok(asks.into_iter().next().unwrap_or(Decision::Pass))
}

fn evaluation(decision: &Decision) -> Evaluation {
    match decision {
        Decision::Pass => Evaluation {
            verdict: Verdict::Permit,
            stdout: Vec::new(),
            stderr: Vec::new(),
        },
        Decision::Deny(rule, text) => Evaluation {
            verdict: Verdict::Block,
            stdout: Vec::new(),
            stderr: format!(
                "[navori] BLOCKED by autonomy-guard (rule {rule}): {text}. Do not retry: this is a block, not a timeout.\n"
            )
            .into_bytes(),
        },
        Decision::Ask(rule, text) => Evaluation {
            verdict: Verdict::Permit,
            stdout: format!(
                "{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"ask\",\"permissionDecisionReason\":\"[navori] autonomy-guard (rule {rule}): {text}. Confirm before it runs.\"}}}}\n"
            )
            .into_bytes(),
            stderr: Vec::new(),
        },
    }
}

/// Evaluate one payload with a preparation's accredited profile and capture context.
///
/// # Errors
/// An extraction failure, a command that is not valid UTF-8 or an invalid pattern.
pub fn evaluate_prepared(
    prepared: &prepare::Prepared<'_>,
    payload: &[u8],
    host: &dyn Host,
) -> Result<Evaluation, Failure> {
    let captured = payload::capture(payload);
    let mentions = |token: &str| {
        captured
            .windows(token.len())
            .any(|window| window == token.as_bytes())
    };
    if !GATE.iter().any(|token| mentions(token)) {
        return Ok(Evaluation {
            verdict: Verdict::Permit,
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    }
    let profile = prepared.profile();
    let fields = payload::extract(&captured, &FIELDS, profile)?;
    let [cmd] = fields.values.as_slice() else {
        return Err(Failure("payload extraction lost a field".to_owned()));
    };
    if !fields.utf8(0) {
        return Err(Failure("command is not valid UTF-8".to_owned()));
    }
    // An unreadable command string fails safe instead of passing as "no command" (#1895).
    if cmd.is_empty() && payload::unreadable(&captured, COMMAND_PATH) {
        return payload::unreadable_evaluation(
            &captured,
            profile,
            prepared.engine(),
            "autonomy-guard",
            COMMAND_PATH,
        );
    }
    let mut out = if cmd.is_empty() {
        Evaluation {
            ..evaluation(&Decision::Pass)
        }
    } else {
        evaluation(&classify(
            cmd,
            mentions("\"agent_id\""),
            profile.locale,
            host,
        )?)
    };
    out.stderr = capture::prepend(prepared.capture(), payload.contains(&0), out.stderr);
    Ok(out)
}
