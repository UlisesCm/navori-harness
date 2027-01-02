//! `autonomy-guard.sh`: the named blocks and asks of spec 0073 R5 and R6 (Claude Code and Pi).
//!
//! The hook is registered only in projects that declare the `autonomy` key. It classifies the
//! segments of a Bash command through the autonomy-only normalization
//! ([`crate::shell::inert::guard_segments`]) and answers `deny` (exit 2, naming the rule and
//! saying not to retry) or `ask`. When no rule fires, a NET reads the whole text with its quotes
//! deleted, without parsing it, and asks: a protected path next to a write verb, code to run next
//! to an action, or a script that is an expansion. The shell form implements the same classification, so both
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
const SHELL_C: &str =
    r"(sh|bash|zsh|dash|ksh)([[:space:]]+[^[:space:];&|<>]+)*[[:space:]]+-[A-Za-z]*c[A-Za-z]*";
const GRAPHQL_MERGE: &str = r"mergePullRequest|enablePullRequestAutoMerge";
const PROTECTED: &str = r"(flight-rules\.json|navori\.config\.json|\.claude/settings[^[:space:]]*\.json|\.claude/hooks|\.navori/autonomy)";
const WRITE_VERB: &str = r"(^|[[:space:]])(tee|cp|mv|rm|ln|install|truncate|dd|chmod|chown)([[:space:]]|$)|(^|[[:space:]])(sed|perl)[[:space:]]+(-[^[:space:]]+[[:space:]]+)*-[^[:space:]]*i";
const API_PATH: &str =
    r"(^|/)pulls/[^/]*/merge([?/[:space:]]|$)|/git/refs|/releases([/?[:space:]]|$)";
const LITERAL_METHOD: &str = r"^(GET|HEAD)$";
const TARGET_UNKNOWN: &str = r"(>[>[:space:]]*([^[:space:]<>]*(\$|`|_Q_|\\|\*|\?|\[)|$|<))";

// The net. Verbs that write, wherever they stand.
const NET_WRITE: &str = r"(^|[[:space:];|&(`/])(tee|cp|mv|rm|ln|install|truncate|dd|chmod|chown|sponge|rsync|patch|touch|unzip|scp|ditto|unlink)([[:space:];)]|$)|(sed|perl)[[:space:]]+(-[^[:space:]]+[[:space:]]+)*-[^[:space:]]*i|-delete([[:space:];)]|$)|git[[:space:]][^;|&]*(checkout|restore|apply)([[:space:]]|$)|(curl|wget)[[:space:]](.*[[:space:]])?(-[A-Za-z]*[oO]|--output)|tar[[:space:]]+(-?[A-Za-z]*x|--extract)|yq[[:space:]]([^;|&]*[[:space:]])?(-i|--inplace)|(^|[^[:alnum:]_-])gh[[:space:]]([^;|&]*[[:space:]])?download([[:space:];)]|$)";
const NET_RELATIVE: &str = r">[>[:space:]]*(\.\.?/|\$\(?)?[A-Za-z0-9_{]";
const NET_GH: &str = r"(^|[^[:alnum:]_-])gh[[:space:]]([^;|&]*[[:space:]])?";
/// A push in the code itself: in a substitution, or after `sh -c` or `eval`. Read per line.
const NET_PUSH_HIDDEN: &str = r"(\$\([^)]*|`[^`]*|(sh[[:space:]]+-[a-z]*c|eval)[[:space:]].*)git[[:space:]]([^;|&)]*[[:space:]])?push([[:space:]);`]|$)";
/// A `gh api` call with a flag or an expansion after a quoted or escaped separator.
const NET_CUT: &str = r#"api[[:space:]][^;&|]*(["'][^"']*[;&|][^"']*["']|\\[;&|])[^;&|]*[[:space:]]\\?(-[XfF]|--(method|field|raw-field|input)|\$)"#;
const NET_INTO_VAR: &str = r">[>[:space:]]*\$[A-Za-z_{]";
/// A redirect whose whole target is one variable.
const NET_INTO_BARE: &str =
    r">[>[:space:]]*\$(\{[^}]*\}|[A-Za-z_][A-Za-z0-9_]*)([[:space:];&|)<>]|$)";
/// The `read` builtin, also as the first word.
const NET_READ: &str = r"(^|[[:space:];&|(])read[[:space:]]";
/// Longer than this the command asks instead of being read whole.
const NV_LIMIT: usize = 1_048_576;
const GH_GROUPS: [&str; 12] = [
    "pr", "issue", "release", "run", "workflow", "repo", "label", "cache", "ruleset", "secret",
    "variable", "project",
];
const GH_READ_VERBS: [&str; 8] = [
    "view", "list", "diff", "checks", "status", "watch", "download", "search",
];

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
    graphql: Regex,
    protected: Regex,
    api_path: Regex,
    literal_method: Regex,
    origin: Regex,
    write_verb: Regex,
    target_protected: Regex,
    target_quoted: Regex,
    target_unknown: Regex,
    redirect_dup: Regex,
    git_dir: Regex,
    script: Regex,
    net_write: Regex,
    net_protected: Regex,
    net_cd: Regex,
    net_relative: Regex,
    net_action: Regex,
    net_other: Regex,
    repo_flag: Regex,
    net_push_hidden: Regex,
    net_cut: Regex,
    net_api: Regex,
    net_assigned: Regex,
    net_into_var: Regex,
    net_looped: Regex,
    net_into_bare: Regex,
    branch_name: Regex,
}

fn rules(locale: Locale) -> Result<Rules, regex::Error> {
    let r = |text: &str| locale.ere(text);
    // What a `cd` enters or a variable takes: `.claude/` counts as the directory.
    let inside = format!(r"{PROTECTED}|\.claude/?([[:space:];&|)]|$)");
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
        gh_api: r(&format!("{GH}api([[:space:]]|$)"))?,
        gh_any: r(r"(^|[[:space:]])gh([[:space:]]|$)")?,
        opaque: r(&format!(
            r"\$\(|`|{START}{SHELL_C}|{START}eval([[:space:]]|$)"
        ))?,
        graphql: r(GRAPHQL_MERGE)?,
        protected: r(PROTECTED)?,
        api_path: r(API_PATH)?,
        literal_method: r(LITERAL_METHOD)?,
        origin: r(r"^.*[:/]([^/:]+/[^/]+)$")?,
        write_verb: r(WRITE_VERB)?,
        target_protected: r(&format!(">[>[:space:]]*[^[:space:];&|<>]*{PROTECTED}"))?,
        target_quoted: r(&format!(r#">[>|&]*[[:space:]]*("[^"]*|'[^']*){PROTECTED}"#))?,
        target_unknown: r(TARGET_UNKNOWN)?,
        redirect_dup: r(r"[0-9]*>&[0-9-]")?,
        git_dir: r(r"(^|[[:space:]])git[[:space:]]+-C[[:space:]]+[^[:space:]]+")?,
        script: r(&format!(r"{START}({SHELL_C}|eval)[[:space:]]+(\$|`)"))?,
        net_write: r(NET_WRITE)?,
        net_protected: r(&format!(r"{PROTECTED}|\.claude([[:space:];&|)]|$)"))?,
        net_cd: r(&format!(
            r"(^|[[:space:];&|(])(cd|pushd)[[:space:]]+(--[[:space:]]+)?[^;&|]*({inside})"
        ))?,
        net_relative: r(NET_RELATIVE)?,
        net_action: r(&[
            format!(r"{NET_GH}(pr[[:space:]]+merge|release[[:space:]]+(create|edit|upload|delete)|secret[[:space:]]+(set|delete))"),
            r"(^|[^[:alnum:]_-])(npm|pnpm|bun|yarn|cargo)[[:space:]]([^;|&]*[[:space:]])?publish([^[:alnum:]_-]|$)".to_owned(),
            r"git[[:space:]]([^;|&]*[[:space:]])?tag[[:space:]]+(-[asfdm]|v?[0-9])".to_owned(),
        ]
        .join("|"))?,
        net_other: r(&format!(
            r"{NET_GH}(issue|pr|release|label|repo|secret|variable|workflow|run)[[:space:]]+(create|edit|comment|delete|close|set|run|rerun|cancel|review|upload)([[:space:]]|$)"
        ))?,
        repo_flag: r(r"[[:space:]](-R|--repo)")?,
        net_push_hidden: r(NET_PUSH_HIDDEN)?,
        net_cut: r(NET_CUT)?,
        net_api: r(&format!(
            r"{NET_GH}api[[:space:]][^;&]*([[:space:]](-[XfF]|--(method|field|raw-field|input))|/pulls/[^/[:space:]]*/merge|/git/refs|/releases|{GRAPHQL_MERGE})"
        ))?,
        net_assigned: r(&format!("=[^;&|]*({inside})"))?,
        net_into_var: r(NET_INTO_VAR)?,
        net_looped: r(&format!(
            r"[[:space:]]in[[:space:]][^;&|]*({inside})|{PROTECTED}[^;&]*\|[^;&]*{NET_READ}|{NET_READ}.*<[^;&|]*{PROTECTED}"
        ))?,
        net_into_bare: r(NET_INTO_BARE)?,
        branch_name: r(r"^[A-Za-z0-9._/-]+$")?,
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
fn gh_reads(segment: &str, cut: bool, rules: &Rules) -> bool {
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
            !cut && !hidden_flag && !api_writes(segment, rules)
        }
        Some("search") => true,
        Some(group) if GH_GROUPS.contains(&group) => {
            word().is_some_and(|verb| GH_READ_VERBS.contains(&verb))
        }
        _ => false,
    }
}

/// Whether a text writes a protected path: a redirect to it (or to a target that cannot be told
/// while the text names one) or a write verb next to it.
fn writes_protected(text: &str, rules: &Rules) -> bool {
    rules.target_protected.is_match(text)
        || (rules.protected.is_match(text)
            && (rules.target_unknown.is_match(text) || rules.write_verb.is_match(text)))
}

fn segment_decision(
    segment: &str,
    agent: bool,
    rules: &Rules,
    host: &dyn Host,
    integration: &BTreeSet<String>,
    origin: &str,
    cut: bool,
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
    if agent && m(&rules.navori_merge) {
        return (
            deny(
                "merge-from-agent",
                "navori merge is for the director only; ask the director to merge",
            ),
            asks,
        );
    }
    if agent && m(&rules.navori_director) && !m(&rules.navori_director_inbox) {
        return (
            deny(
                "merge-from-agent",
                "navori director is for the director only (only inbox is read-only); ask the director",
            ),
            asks,
        );
    }
    if agent && m(&rules.navori_reclaim) {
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
        && !gh_reads(segment, cut, rules)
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
    // The value of `git -C` is a directory, never the program.
    if rules
        .var_program
        .is_match(&rules.git_dir.replace_all(segment, " git"))
    {
        asks.push(Decision::Ask(
            "opaque",
            "this command runs code the guard cannot read",
        ));
    }
    if writes_protected(segment, rules) {
        asks.push(Decision::Ask(
            "protected-write",
            "a shell write to flight rules, project config, Claude settings, hooks or the consent store needs confirmation",
        ));
    }
    (None, asks)
}

const OPAQUE_ASK: Decision =
    Decision::Ask("opaque", "this command runs code the guard cannot read");
const PROTECTED_ASK: Decision = Decision::Ask(
    "protected-write",
    "a shell write to flight rules, project config, Claude settings, hooks or the consent store needs confirmation",
);

/// The segments of a text: `>|` and `>&file` write as `>`, then [`guard_segments`].
fn segments_of(text: &str, locale: Locale, rules: &Rules) -> Result<Vec<String>, Failure> {
    guard_segments(&segments_text(text, rules), locale).map_err(Failure)
}

/// What the rules are judged against, fixed for one command.
struct Judge<'a> {
    agent: bool,
    cut: bool,
    rules: &'a Rules,
    host: &'a dyn Host,
    integration: BTreeSet<String>,
    origin: String,
}

impl Judge<'_> {
    /// The first deny over the segments, or every ask.
    fn run(&self, segments: &[String]) -> Result<Vec<Decision>, Decision> {
        let mut asks = Vec::new();
        for segment in segments {
            let (deny, found) = segment_decision(
                segment,
                self.agent,
                self.rules,
                self.host,
                &self.integration,
                &self.origin,
                self.cut,
            );
            if let Some(deny) = deny {
                return Err(deny);
            }
            asks.extend(found);
        }
        Ok(asks)
    }
}

/// Whether the segment split may be wrong: a line that holds both quote characters, or an odd
/// number of one (a quoted text that spans lines).
fn quotes_in_doubt(text: &str) -> bool {
    text.split('\n').any(|line| {
        let single = line.matches('\'').count();
        let double = line.matches('"').count();
        (single > 0 && double > 0) || single % 2 == 1 || double % 2 == 1
    })
}

const BLANK: [char; 3] = [' ', '\t', '\r'];

/// The tag of the data heredoc a line opens, and whether it is `<<-`: a quoted or escaped tag
/// (the shell runs `$(...)` and backticks in the other bodies) on `cat` or a known data consumer,
/// with nothing chained after it. Mirrors `nv_strip_data` of the shell form.
fn data_heredoc(line: &str) -> Option<(&str, bool)> {
    let (before, rest) = line.split_once("<<")?;
    let dash = rest.starts_with('-');
    let rest = rest
        .strip_prefix('-')
        .unwrap_or(rest)
        .trim_start_matches(BLANK);
    let mut chars = rest.chars();
    let (tag, after) = match chars.next()? {
        quote @ ('\'' | '"') => chars.as_str().split_once(quote)?,
        '\\' => {
            let word = chars.as_str();
            let end = word.find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)));
            word.split_at(end.unwrap_or(word.len()))
        }
        _ => return None,
    };
    if tag.is_empty() || after.contains(['|', ';', '&']) || after.contains("<<") {
        return None;
    }
    let (pre, seg) = before
        .rsplit_once("$(")
        .or_else(|| before.rsplit_once('`'))
        .unwrap_or(("", before));
    if !pre.is_empty() {
        let last = pre.rsplit("&&").next()?.rsplit([';', '|']).next()?;
        let first = last.trim_start_matches(BLANK).split(BLANK).next()?;
        if !matches!(first, "gh" | "git" | "echo" | "printf") {
            return None;
        }
    }
    let seg = seg.trim_start_matches(BLANK);
    let cat = seg.strip_prefix("cat")?;
    let data = !seg.contains(['|', ';', '&']) && (cat.is_empty() || cat.starts_with(BLANK));
    data.then_some((tag, dash))
}

/// `text` without the bodies of data heredocs, in one pass; all of it when one is unterminated.
fn strip_data_heredocs(text: &str) -> String {
    let mut kept = String::new();
    let mut body: Option<(&str, bool)> = None;
    for line in text.split('\n') {
        if let Some((tag, dash)) = body {
            let end = if dash {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if end == tag {
                body = None;
            }
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
        body = data_heredoc(line);
    }
    if body.is_some() {
        text.to_owned()
    } else {
        kept
    }
}

/// THE NET: nothing is parsed. `text` is the joined command without data heredocs, quotes or
/// backslashes; `one` is the same on one line.
fn net(
    text: &str,
    one: &str,
    joined: &str,
    body: &str,
    locale: Locale,
    judge: &Judge<'_>,
) -> Result<Option<Decision>, Failure> {
    let rules = judge.rules;
    if rules.opaque.is_match(one) || quotes_in_doubt(joined) {
        // The segment rules once more, a backtick also separating. Nothing denies here.
        let segments = segments_of(&text.replace('`', ";"), locale, rules)?;
        if judge.run(&segments).map_or(true, |asks| !asks.is_empty()) {
            return Ok(Some(OPAQUE_ASK));
        }
        let branches: String = std::iter::once(MAIN)
            .chain(judge.integration.iter().map(String::as_str))
            .filter(|name| rules.branch_name.is_match(name))
            .map(|name| format!("{name}|"))
            .collect();
        let named = locale
            .ere(&format!(
                r"git[[:space:]]([^;|&]*[[:space:]])?push[[:space:]]([^;|&]*[[:space:]:/+])?({branches}--tags|--follow-tags|--all|--mirror)([[:space:]);`]|$)"
            ))
            .map_err(|e| Failure(format!("autonomy-guard pattern: {e}")))?;
        if [&rules.net_action, &named, &rules.script, &rules.net_api]
            .iter()
            .any(|re| re.is_match(one))
            || text
                .split('\n')
                .any(|line| rules.net_push_hidden.is_match(line))
            || (rules.net_other.is_match(one) && rules.repo_flag.is_match(one))
        {
            return Ok(Some(OPAQUE_ASK));
        }
    }
    let writes = rules.target_protected.is_match(one)
        || (rules.net_protected.is_match(one) && rules.net_write.is_match(one))
        || (rules.net_assigned.is_match(one) && rules.net_into_var.is_match(one))
        || (rules.net_looped.is_match(one) && rules.net_into_bare.is_match(one))
        || (text.split('\n').any(|line| rules.net_cd.is_match(line))
            && rules.net_relative.is_match(one))
        || (rules.opaque.is_match(&joined.replace('\n', " "))
            && body
                .split('\n')
                .any(|line| rules.target_quoted.is_match(line)));
    Ok(writes.then_some(PROTECTED_ASK))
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
    let joined = cmd.replace("\\\n", " ");
    let judge = Judge {
        agent,
        cut: joined.split('\n').any(|line| rules.net_cut.is_match(line)),
        rules: &rules,
        host,
        integration: host
            .config_text()
            .map(|text| integration_branches(&text))
            .unwrap_or_default(),
        origin: host
            .origin_url()
            .map(|url| owner_name(&url, &rules))
            .unwrap_or_default(),
    };
    let flat = joined.replace('\n', " ");
    let mut asks = Vec::new();
    if rules.graphql.is_match(&flat) && rules.gh_api.is_match(&flat) {
        asks.push(Decision::Ask(
            "graphql-merge",
            "a GraphQL merge mutation needs confirmation",
        ));
    }
    match judge.run(&segments_of(&joined, locale, &rules)?) {
        Ok(found) => asks.extend(found),
        Err(deny) => return Ok(deny),
    }
    if asks.is_empty() && cmd.chars().count() > NV_LIMIT {
        asks.push(Decision::Ask(
            "opaque",
            "this command is too long to read in time",
        ));
    }
    if asks.is_empty() {
        let body = strip_data_heredocs(&joined);
        let text = segments_text(&body.replace(['\'', '"', '\\'], ""), &rules);
        let one = text.replace('\n', " ");
        asks.extend(net(&text, &one, &joined, &body, locale, &judge)?);
    }
    Ok(asks.into_iter().next().unwrap_or(Decision::Pass))
}

/// The redirect spellings of [`segments_of`], for the text the net reads.
fn segments_text(text: &str, rules: &Rules) -> String {
    let text = text.replace(">|", "> ");
    rules
        .redirect_dup
        .replace_all(&text, "")
        .replace(">&", "> ")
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
