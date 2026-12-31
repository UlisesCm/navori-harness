//! `autonomy-guard.sh`: the named blocks and asks of spec 0073 R5 and R6 (Claude Code and Pi).
//!
//! The hook is registered only in projects that declare the `autonomy` key. It classifies the
//! segments of a Bash command through the autonomy-only normalization
//! ([`crate::shell::inert::guard_segments`]) and answers `deny` (exit 2, naming the rule and
//! saying not to retry) or `ask`. The shell form implements the same classification, so both
//! lanes agree on every corpus case. It is a seatbelt, not a sandbox: `npx`, `corepack`,
//! `node -e` and a script that publishes for the agent stay out of reach.
//!
//! Repository facts (the current branch, its upstream, `push.default`, the integration
//! branches of the project config and the `origin` repo) come through [`Host`], so the rules are
//! pure and the CLI adapter owns the `git` calls.

use std::collections::BTreeSet;

use regex::Regex;

use crate::runner::{Engine, Evaluation, Failure, Verdict};
use crate::shell::Locale;
use crate::shell::capture;
use crate::shell::inert::guard_segments;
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
/// A quoted string, as the shell would pair it.
const TEXT: &str = r#"("(\\.|[^"\\])*"|'[^']*')"#;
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
/// What may stand before a word of a command.
const BEFORE: &str = r"(^|[;&|(]|[[:space:]])";
/// Verbs that write any of their arguments, and those that write their last one.
const ANY_ARG: &str = r"(rm|mv|truncate|chmod|chown|sponge|(sed|perl)[[:space:]]+([^;&|]*[[:space:]])?-[^[:space:]]*i[^[:space:]]*)";
const LAST_ARG: &str = r"(cp|ln|install|tee|rsync)";
const LAST_END: &str = r"[[:space:]]*($|[;&|)]|[0-9]?>)";
/// A writer fed by `xargs`, its targets on the input.
const BY_XARGS: &str = r"xargs[[:space:]]([^;&|]*[[:space:]])?((rm|mv|cp|ln|truncate|chmod|chown|tee|sponge)([[:space:]]|$)|(sed|perl)[[:space:]]+([^;&|]*[[:space:]])?-[^[:space:]]*i)";

/// A protected path reached indirectly: named by a loop list, a `cd`, an assigned value or the
/// input of `xargs`, then written through a name the text does not spell. It reads the whole
/// command with its quoted separators masked and its quotes gone, lines joined with `;`.
fn indirect_pattern() -> String {
    let b = BEFORE;
    let for_list = format!(
        r"{b}for[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]+in[[:space:]][^;]*{PROTECTED}"
    );
    let assigned = format!(
        r"{b}[A-Za-z_][A-Za-z0-9_]*=(\$\([^)]*\)|[^;&|[:space:]])*(\$\([^;)]*)?{PROTECTED}"
    );
    let entered = format!(r"{b}(cd|pushd)[[:space:]]+(\$\([^)]*\)|[^;&|[:space:]])*{PROTECTED}");
    // Through an expansion or `{}`.
    let by_expansion = format!(
        r"{b}{ANY_ARG}[[:space:]]+([^;&|]*[[:space:]])?[^;&|[:space:]]*(\$|\{{\}})|{b}{LAST_ARG}[[:space:]]+([^;&|]*[[:space:]])?[^;&|[:space:]]*(\$|\{{\}})[^;&|[:space:]]*{LAST_END}|>[>|]?[[:space:]]*(\$|\{{\}})"
    );
    // Through a relative path, which a `cd` turns into the protected one.
    let by_relative = format!(
        r"{b}{ANY_ARG}[[:space:]]+([^;&|]*[[:space:]])?[^-/~;&|<>[:space:]][^;&|<>[:space:]]*|{b}{LAST_ARG}[[:space:]]+([^;&|]*[[:space:]])?[^-/~;&|<>[:space:]][^;&|<>[:space:]]*{LAST_END}|>[>|]?[[:space:]]*[^/~&;|>[:space:]]"
    );
    format!(
        r"({for_list}|{assigned}).*({by_expansion}|{BY_XARGS})|{entered}.*({by_expansion}|{by_relative}|{BY_XARGS})|{PROTECTED}[^;]*[|_][[:space:]]*{BY_XARGS}"
    )
}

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
    text: Regex,
    unquote: Regex,
    blanked: Regex,
    group: Regex,
    outer_quote: Regex,
    named_path: Regex,
    still_nested: Regex,
    doubt: Regex,
    indirect: Regex,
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
        text: r(TEXT)?,
        unquote: r(r"\x01.([^\x02\x03[:space:]]*).\x02")?,
        blanked: r(r"\x01[^\x02]*\x02")?,
        group: r(r"\([^()]*\)")?,
        outer_quote: r("\u{1}[\"']|[\"']\u{2}")?,
        named_path: r(&format!(
            r"\x01[^\x02]*({word}{PROTECTED}{word})[^\x02]*\x02",
            word = r#"[^'"();|&<>[:space:]]*"#
        ))?,
        still_nested: r(r"\$\([^()]*[()]")?,
        doubt: r(&format!("{DOUBT}|{DOUBT_GH}"))?,
        indirect: r(&indirect_pattern())?,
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

/// `;`, `&` and `|` inside a quoted word without blanks, turned into data. Quotes pair left to
/// right on each line; a quoted text with blanks becomes `_Q_` whole, so it needs none.
fn mask_quoted_separators(text: &str) -> String {
    let mask = |line: &str| {
        let mut chars: Vec<char> = line.chars().collect();
        let (mut quote, mut start, mut blank) = (None, 0, false);
        let mut at = 0;
        while at < chars.len() {
            let c = chars[at];
            if c == '\\' && quote != Some('\'') {
                blank |= chars.get(at + 1).is_some_and(|next| next.is_whitespace());
                at += 2;
                continue;
            }
            match quote {
                None if c == '"' || c == '\'' => (quote, start, blank) = (Some(c), at, false),
                Some(open) if c == open => {
                    if !blank {
                        for inner in &mut chars[start..at] {
                            if matches!(*inner, ';' | '&' | '|') {
                                *inner = '_';
                            }
                        }
                    }
                    quote = None;
                }
                Some(_) => blank |= c.is_whitespace(),
                None => {}
            }
            at += 1;
        }
        chars.into_iter().collect::<String>()
    };
    text.split('\n').map(mask).collect::<Vec<_>>().join("\n")
}

/// The text with each closed quoted string on one line: a line break inside quotes is data, so
/// what follows it belongs to the same command. A comment pairs no quote, and neither does what
/// stands past a `\x05` line, which parts two readings of the hidden code. With `all`, `;`, `&`
/// and `|` inside quotes turn into data too.
fn fold_quoted_lines(text: &str, all: bool) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    let (mut quote, mut start) = (None, 0);
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '\u{5}' {
            quote = None;
        } else if quote.is_none()
            && c == '#'
            && (at == 0 || chars[at - 1].is_ascii_whitespace() || ";&|(".contains(chars[at - 1]))
        {
            while at + 1 < chars.len() && chars[at] != '\n' {
                at += 1;
            }
        } else if c == '\\' && quote != Some('\'') {
            at += 1;
        } else {
            match quote {
                None if c == '"' || c == '\'' => (quote, start) = (Some(c), at),
                Some(open) if c == open => {
                    for inner in &mut chars[start..at] {
                        if *inner == '\n' {
                            *inner = ' ';
                        } else if all && matches!(*inner, ';' | '&' | '|') {
                            *inner = '_';
                        }
                    }
                    quote = None;
                }
                _ => {}
            }
        }
        at += 1;
    }
    chars.into_iter().collect()
}

/// The segments the rules judge: those of the text and, when a quoted string spans lines, those
/// of the text with it folded, so both readings are judged.
fn segments_of(text: &str, locale: Locale) -> Result<Vec<String>, Failure> {
    let split = |text: &str| {
        guard_segments(&mask_quoted_separators(&text.replace("\\\n", " ")), locale).map_err(Failure)
    };
    let mut segments = split(text)?;
    let folded = fold_quoted_lines(text, false);
    if folded != text {
        segments.extend(split(&folded)?);
    }
    Ok(segments)
}

/// One level of quoting taken off, as the shell does to a script.
fn peel(text: &str, rules: &Rules) -> String {
    let script = text.replace('\n', "\u{3}").replace("'\\''", "\u{4}");
    let marked = rules.text.replace_all(&script, "\u{1}${0}\u{2}");
    let stripped = rules.outer_quote.replace_all(&marked, "");
    rules
        .escaped
        .replace_all(&stripped, "${1}")
        .replace('\u{4}', "'")
        .replace('\u{3}', "\n")
}

/// The text the segment rules may miss. Hidden code is read twice: without any quote, so every
/// separator in it cuts, and with its own quotes, so a quoted `|` or `;` does not. The hidden
/// code is every substitution closed on its line, and everything from the first line whose end
/// is not certain (a `$(` or backtick left open, a `sh -c` or an `eval`); the second reading
/// takes one level of quoting off that rest, as the shell does to a script. Then the command
/// with its quotes paired left to right across lines; and the command with each substitution
/// collapsed to `$`, or to the protected path it names, so what surrounds it keeps its shape.
/// `>|` and `>&` read as `>`.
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
    let peeled = peel(&open, rules);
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
    // Folded apart from the other readings: an odd quote in one must not pair into the next.
    let apart = "\u{5}".to_owned();
    let mut out = vec![
        fold_quoted_lines(&peeled, false),
        apart.clone(),
        code.clone(),
        peeled.clone(),
    ];
    out.extend(spans(&both));
    out.push(apart.clone());
    // What a substitution that spans lines holds, its quoted strings folded; then one more level
    // of quoting off, for a script inside a script.
    if joined.contains('\n') {
        let spanned: String = spans(&whole)
            .iter()
            .filter(|span| span.contains('\u{3}'))
            .map(|span| format!("{}\n\u{5}\n", restore(span)))
            .collect();
        let again = peel(&format!("{peeled}\n\u{5}\n{spanned}"), rules);
        out.push(fold_quoted_lines(&spanned, false));
        out.push(apart.clone());
        out.push(fold_quoted_lines(&again, false));
        out.push(apart);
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
    let paired = one_line(joined);
    let marked = rules.text.replace_all(&paired, "\u{1}${0}\u{2}");
    let unquoted = rules.unquote.replace_all(&marked, "${1}");
    out.push(restore(&rules.blanked.replace_all(&unquoted, "_Q_")));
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
    let segments = segments_of(cmd, locale)?;
    let integration = host
        .config_text()
        .map(|text| integration_branches(&text))
        .unwrap_or_default();
    let origin = host
        .origin_url()
        .map(|url| owner_name(&url, &rules))
        .unwrap_or_default();
    // The shell tests the raw text with its line breaks turned into blanks.
    let flat = cmd.replace('\n', " ");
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
        let hidden = segments_of(&code, locale)?;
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
    // A protected path reached through a loop, a `cd`, a variable or `xargs`.
    if rules.protected.is_match(&flat) {
        let reach = fold_quoted_lines(&cmd.replace("\\\n", " "), true)
            .replace(['\'', '"', '\\'], "")
            .replace('\n', ";");
        if rules.indirect.is_match(&reach) {
            asks.push(PROTECTED_WRITE);
        }
    }
    // `>|` and `>&file` write too, but the segment split cuts them at the `|` or `&`.
    let forced = cmd.replace(">|", "> ");
    let forced = rules.forced_redirect.replace_all(&forced, "> ${1}");
    if forced != cmd
        && segments_of(&forced, locale)?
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
