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
const OPAQUE: &str = r"\$\(|`|(^|[;&|(]|[[:space:]])(sh|bash|zsh|dash|ksh)[[:space:]]+-[a-z]*c|(^|[;&|(]|[[:space:]])eval([[:space:]]|$)";
const RAW_TRIGGER: &str = r"git[[:space:]]+(push|tag)|gh[[:space:]]+(pr[[:space:]]+merge|api|release)|(npm|pnpm|yarn|bun)[[:space:]]+publish|navori(-rust)?[[:space:]]+(merge|director|worktree[[:space:]]+reclaim)|flight-rules|navori\.config|\.claude/settings|\.claude/hooks|\.navori/autonomy";
const GRAPHQL_MERGE: &str = r"mergePullRequest|enablePullRequestAutoMerge";
const PROTECTED: &str = r"(flight-rules\.json|navori\.config\.json|\.claude/settings[^[:space:]]*\.json|\.claude/hooks|\.navori/autonomy)";
const WRITE: &str = r"(>|(^|[[:space:]])(tee|cp|mv|rm|ln|install|truncate|dd|chmod|chown)([[:space:]]|$)|(^|[[:space:]])(sed|perl)[[:space:]]+(-[^[:space:]]+[[:space:]]+)*-[^[:space:]]*i)";
const API_PATH: &str =
    r"(^|/)pulls/[0-9]+/merge([?/[:space:]]|$)|/git/refs|/releases([/?[:space:]]|$)";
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
    raw_trigger: Regex,
    graphql: Regex,
    protected: Regex,
    write: Regex,
    api_path: Regex,
    literal_method: Regex,
    origin: Regex,
}

fn rules(locale: Locale) -> Result<Rules, regex::Error> {
    let r = |text: &str| locale.ere(text);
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
        opaque: r(OPAQUE)?,
        raw_trigger: r(RAW_TRIGGER)?,
        graphql: r(GRAPHQL_MERGE)?,
        protected: r(PROTECTED)?,
        write: r(WRITE)?,
        api_path: r(API_PATH)?,
        literal_method: r(LITERAL_METHOD)?,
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

/// Whether a `gh api` segment writes: a method that is not a literal GET or HEAD, or data flags
/// without a method (which `gh` turns into a POST).
fn api_writes(segment: &str, rules: &Rules) -> bool {
    let all = tokens(segment);
    let mut method: Option<&str> = None;
    let mut data = false;
    let mut iter = all.iter().copied();
    while let Some(token) = iter.next() {
        if token == "-X" || token == "--method" {
            method = Some(iter.next().unwrap_or(""));
        } else if let Some(value) = token.strip_prefix("--method=") {
            method = Some(value);
        } else if let Some(value) = token.strip_prefix("-X") {
            method = Some(value);
        } else if matches!(token, "-f" | "-F" | "--raw-field" | "--field" | "--input")
            || ["--raw-field=", "--field=", "--input="]
                .iter()
                .any(|p| token.starts_with(p))
        {
            data = true;
        }
    }
    match method {
        Some(value) => !rules.literal_method.is_match(value),
        None => data,
    }
}

fn segment_decision(
    segment: &str,
    agent: bool,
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
    if m(&rules.var_program) {
        asks.push(Decision::Ask(
            "opaque",
            "this command runs code the guard cannot read",
        ));
    }
    if m(&rules.protected) && m(&rules.write) {
        asks.push(Decision::Ask(
            "protected-write",
            "a shell write to flight rules, project config, Claude settings, hooks or the consent store needs confirmation",
        ));
    }
    (None, asks)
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
    let segments = guard_segments(cmd, locale).map_err(Failure)?;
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
    if rules.opaque.is_match(&flat) && rules.raw_trigger.is_match(&flat) {
        asks.push(Decision::Ask(
            "opaque",
            "this command runs code the guard cannot read",
        ));
    }
    if rules.graphql.is_match(&flat) && rules.gh_api.is_match(&flat) {
        asks.push(Decision::Ask(
            "graphql-merge",
            "a GraphQL merge mutation needs confirmation",
        ));
    }
    for segment in &segments {
        let (deny, found) = segment_decision(segment, agent, &rules, host, &integration, &origin);
        if let Some(deny) = deny {
            return Ok(deny);
        }
        asks.extend(found);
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
