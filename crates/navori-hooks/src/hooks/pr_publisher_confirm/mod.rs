//! The `gh pr create` confirmation (spec 0060 T14, R70, R72).
//!
//! `pr-publisher-confirm.sh` routes a `gh pr create` to the user: under Claude (spec 0075 R10) a
//! main session passes when a green `full` gate exists for the clean tree, and asks (or, where the
//! host cannot show a prompt, refuses) otherwise; a subagent always asks. Spec 0076 R3: at delivery
//! `pr` or `merge` a main-session DRAFT into the PR target also passes on a green `fast` gate (see
//! [`draft_form`]). A draft-bound `ask`
//! under Pi, and under Codex the deny-as-confirmation that `navori codex approval request`
//! builds, or a fixed one. That request records an approval, so a shadow call answers "unobserved" there;
//! every other branch only reads.

use std::sync::LazyLock;

use regex::Regex;

use crate::runner::{Engine, Evaluation, Failure, Verdict};
use crate::shell::Locale;
use crate::shell::capture::{self, CaptureContext};
use crate::shell::draft_body::{self, DraftHost, Kind, NodePrograms, decision_json};
use crate::shell::gate_trigger::scan;
use crate::shell::payload::{self, Extractor, Profile};

/// Hosts that register this hook.
pub const ENGINES: &[Engine] = &[Engine::Claude, Engine::Codex, Engine::Pi];

const FIELDS: [&str; 3] = ["agent_id", "subagent_id", "tool_input.command"];
const AGENT_ID: usize = 0;
const SUBAGENT_ID: usize = 1;
const COMMAND: usize = 2;
const TOKENS: [&str; 3] = ["create", "ready", "edit"];
/// Codex and Pi keep the `gh pr create` scope: `ready`/`edit` are not triggered there.
const CREATE_TOKENS: [&str; 1] = ["create"];
const BLOCK_END: &str = "# navori:managed end id=\"pr-publisher-confirm-base\"";

const CODEX_DENY: &str = "{\"hookSpecificOutput\":{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":\"[navori] this `gh pr create` opens a PR and Codex hooks cannot prompt. Show the user the title and body, and let them confirm and run the command themselves.\"}}\n";
const PI_FALLBACK: &str = "[navori] this call opens a GitHub pull request and its draft could not be read or rendered (no readable body, or no jq/node on PATH to parse it). Review the exact command above before confirming.";
const EDIT_REASON: &str = "[navori] this `gh pr ready`/`gh pr edit` is outside what passes without asking (a subagent, another repo or directory, a base, reviewers or labels, or delivery `commit`). Confirm to run it.";
const CLAUDE_REASON: &str = "[navori] this `gh pr create` has no green full gate for these bytes. Run `navori gate full` on a clean tree, then open the PR; or confirm to open it without that green.";

/// What the script carries besides its rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// `draft-body`'s ADF and GraphQL-body programs (the Pi arm).
    pub node: NodePrograms,
    /// The Codex arm's `node -e` program that runs `navori codex approval request`.
    pub approval: String,
    /// `navori_pr_delivery`: the render-time `autonomy.delivery`, shell-unquoted. An absent key
    /// renders `pr`; `<not configured: autonomy.delivery>` now comes only from older renders (or an
    /// empty declared value); unrendered, the placeholder itself.
    pub delivery: String,
    /// `navori_pr_target`: the render-time PR target, shell-unquoted.
    pub target: String,
}

/// The value of `name='…'` in the script: the text between the single quotes, or the raw rest of
/// the line when it is not one plain quoted word (such a value never matches anything).
fn assigned(source: &str, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    let raw = source.lines().find_map(|line| line.strip_prefix(&prefix))?;
    Some(
        raw.strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
            .filter(|inner| !inner.contains('\''))
            .unwrap_or(raw)
            .to_owned(),
    )
}

impl Rendered {
    /// Read the programs; only comments may follow the managed block.
    ///
    /// # Errors
    /// The reason the script is not one the native hook reproduces.
    pub fn from_script(source: &str) -> Result<Self, String> {
        if let Some(end) = source.find(BLOCK_END)
            && source[end + BLOCK_END.len()..].lines().any(|line| {
                let line = line.trim_start_matches([' ', '\t']);
                !line.is_empty() && !line.starts_with('#')
            })
        {
            return Err("the user section holds commands".to_owned());
        }
        let mut approvals = source
            .split("node -e '")
            .skip(1)
            .filter_map(|rest| rest.split_once('\'').map(|(program, _)| program))
            .filter(|program| program.contains("spawn(\"navori\""));
        let approval = approvals.next().ok_or("the approval program is missing")?;
        if approvals.next().is_some() {
            return Err("the approval program is ambiguous".to_owned());
        }
        Ok(Self {
            node: NodePrograms::from_script(source)?,
            approval: approval.to_owned(),
            delivery: assigned(source, "navori_pr_delivery")
                .ok_or("the delivery assignment is missing")?,
            target: assigned(source, "navori_pr_target")
                .ok_or("the PR target assignment is missing")?,
        })
    }
}

/// What the hook reads or runs besides the draft.
pub trait Host: DraftHost {
    /// `command -v name`.
    fn on_path(&self, name: &str) -> bool;
    /// The canonical form of `path` when it is a worktree of the repository the hook runs in
    /// (an entry of `git worktree list --porcelain` from the hook's directory, both sides
    /// canonicalized); `None` for anything else, failures included.
    fn worktree_dir(&self, path: &str) -> Option<String>;
    /// `navori gate probe --full`: a green `full` gate is recorded for the clean tree of `dir`
    /// (the hook's directory when `None`). Read only; any failure to compute it is `false`.
    fn full_green(&self, dir: Option<&str>) -> bool;
    /// `navori gate probe --clean` and an index equal to `HEAD`: a green `fast` gate for the
    /// clean tree a PR publishes (spec 0076 R3), in `dir` (the hook's directory when `None`). Read
    /// only; any failure is `false`.
    fn fast_green(&self, dir: Option<&str>) -> bool;
    /// `printf '%s' "$payload" | node -e "$program" 2>/dev/null`: stdout when it exits 0,
    /// `None` otherwise.
    ///
    /// # Errors
    /// [`crate::runner::unobserved`] in shadow (the call records an approval), or a run the port
    /// cannot reproduce.
    fn request_approval(&self, program: &str, payload: &[u8]) -> Result<Option<Vec<u8>>, Failure>;
}

/// The invocation facts collected before stdin.
#[derive(Debug, Clone)]
pub struct Context<'a> {
    /// The engine whose copy runs (`$0`).
    pub engine: Engine,
    /// Accredited extraction and locale profile; the extractor also says which of jq and node
    /// `command -v` finds.
    pub profile: Profile,
    /// Script identity and the source lines of the Bash 5 NUL warnings.
    pub capture: CaptureContext<'a>,
    /// The programs the script carries.
    pub rendered: Rendered,
}

fn trigger(locale: Locale, create_only: bool) -> Result<&'static Regex, Failure> {
    const LOCALES: [Locale; 3] = [Locale::Utf8, Locale::GnuUtf8, Locale::C];
    static ALL: LazyLock<Vec<Result<Regex, regex::Error>>> = LazyLock::new(|| {
        LOCALES
            .map(|locale| {
                locale.ere(r"^gh[[:space:]]+pr[[:space:]]+(create|ready|edit)([[:space:]]|$)")
            })
            .into()
    });
    static CREATE: LazyLock<Vec<Result<Regex, regex::Error>>> = LazyLock::new(|| {
        LOCALES
            .map(|locale| locale.ere(r"^gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$)"))
            .into()
    });
    let compiled = if create_only { &CREATE } else { &ALL };
    let column = LOCALES.iter().position(|l| *l == locale).unwrap_or(0);
    compiled
        .get(column)
        .ok_or_else(|| Failure("trigger pattern missing".to_owned()))?
        .as_ref()
        .map_err(|error| Failure(format!("trigger pattern: {error}")))
}

/// Whether the command carries a `--head`/`-H` flag in any spelling (`--head x`, `--head=x`, `-Hx`,
/// a short cluster ending in `H`). Deliberately loose: a false positive only asks.
fn names_head(cmd: &str) -> bool {
    static HEAD: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"(^|[ \t\n])(--head([= \t\n]|$)|-[A-Za-z]*H)"));
    HEAD.as_ref().map_or(true, |re| re.is_match(cmd))
}

const UNSET_DELIVERY: &str = "<not configured: autonomy.delivery>";

/// A leading `cd <path> &&` (spec 0082 R5): the path and the rest of the command. The path must be
/// absolute and literal (only `A-Za-z0-9._/@+=,-`, no `..`); the caller still checks that it is a
/// worktree of the same repository. Same reading as the script's `navori_pr_split_cd`.
fn lead_cd(cmd: &str) -> Option<(&str, &str)> {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r');
    let rest = cmd.trim_start_matches(blank).strip_prefix("cd")?;
    let rest = rest.strip_prefix(blank)?.trim_start_matches(blank);
    let end = rest
        .find(|c: char| {
            !(c.is_ascii_alphanumeric()
                || matches!(c, '.' | '_' | '/' | '@' | '+' | '=' | ',' | '-'))
        })
        .unwrap_or(rest.len());
    let (path, after) = rest.split_at(end);
    let after = after.trim_start_matches(blank).strip_prefix("&&")?;
    (path.starts_with('/') && !path.contains("..")).then_some((path, after))
}

/// Whether the command's first word is `cd`. Same as the script's `navori_pr_stray_cd` test.
fn starts_with_cd(cmd: &str) -> bool {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r');
    cmd.trim_start_matches(blank)
        .strip_prefix("cd")
        .is_some_and(|rest| rest.starts_with(blank))
}

/// Whether a segment other than the one `gh pr ...` is an allowed companion: empty, `git add ...`,
/// `git commit ...`, exactly `git push -u origin HEAD`, `git status ...`, or an output filter
/// (`tail`, `head`, `cat`), or a read-only `gh pr view` ([`view_ok`]). Anything else (`cd`, `builtin cd`, `declare -x`, `if ...`) is not, so the
/// branch asks. An allowlist: a new way to change the cwd or the repo is denied by default. Same as
/// the script's `navori_pr_companion_ok`.
fn companion_ok(segment: &str) -> bool {
    let words: Vec<&str> = segment
        .split([' ', '\t'])
        .filter(|t| !t.is_empty())
        .collect();
    matches!(
        words.as_slice(),
        [] | ["git", "add" | "commit" | "status", ..]
            | ["git", "push", "-u", "origin", "HEAD"]
            | ["tail" | "head" | "cat", ..]
    ) || matches!(words.as_slice(), ["gh", "pr", "view", rest @ ..] if view_ok(rest))
}

/// Whether the arguments of a `gh pr view` are read-only and stay in this repo: no browser
/// (`--web`, `-w`), no other repo (`-R`, `--repo`, `--repo=`, a URL), also inside a short-flag
/// cluster. Same as the script's `navori_pr_companion_ok` view arm.
fn view_ok(args: &[&str]) -> bool {
    args.iter().all(|a| {
        if a.starts_with("--") {
            !(a.starts_with("--web") || a.starts_with("--repo"))
        } else if a.starts_with('-') {
            !a.contains(['w', 'R'])
        } else {
            !a.contains("://")
        }
    })
}

/// Whether `body` is ONE `gh pr create` segment at a segment start plus allowed companions only,
/// with no quote, `$`, backtick, backslash or parenthesis left after quoted spans are blanked: the
/// chain cannot change the repo or cwd. Same reading as the script's `navori_pr_create_chain`.
fn lone_create_chain(body: &str) -> bool {
    static ANY: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"gh[[:space:]]+pr[[:space:]]+create"));
    static AT_START: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(r"^[[:space:]]*gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$)")
    });
    static QUOTED: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#));
    let (Ok(any), Ok(at_start), Ok(quoted)) = (ANY.as_ref(), AT_START.as_ref(), QUOTED.as_ref())
    else {
        return false;
    };
    let flat = quoted
        .replace_all(&body.replace('\n', "\u{1}"), "_Q_")
        .into_owned();
    if flat.contains(['"', '\'', '`', '\\', '$', '(', ')']) {
        return false;
    }
    let flat = flat.replace("2>&1", " ");
    let mut found = false;
    for segment in flat.split([';', '&', '|', '\u{1}']) {
        if any.is_match(segment) {
            if !at_start.is_match(segment) || found {
                return false;
            }
            found = true;
        } else if !companion_ok(segment) {
            return false;
        }
    }
    found
}

/// Whether the one `gh pr ready`/`gh pr edit` in `cmd` passes without asking (spec 0076 R3 ready
/// condition, R9): delivery `pr` or `merge` (or unset), no repo flag or URL, no segment that changes
/// the repo or cwd, and for `edit` only `--body-file`/`-F` and `--title`/`-t`. Same quote reading as
/// [`draft_form`]; every doubt is `false`. Same as the script's `navori_pr_edit_form`.
fn edit_form(cmd: &str, rendered: &Rendered) -> bool {
    static HIT: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"gh[[:space:]]+pr[[:space:]]+(create|ready|edit)"));
    static AT_START: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(r"^[[:space:]]*gh[[:space:]]+pr[[:space:]]+(ready|edit)([[:space:]]|$)")
    });
    static QUOTED: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#));
    let (Ok(hit), Ok(at_start), Ok(quoted)) = (HIT.as_ref(), AT_START.as_ref(), QUOTED.as_ref())
    else {
        return false;
    };
    if !matches!(rendered.delivery.as_str(), "pr" | "merge" | UNSET_DELIVERY) {
        return false;
    }
    let flat = quoted
        .replace_all(&cmd.replace('\n', "\u{1}"), "_Q_")
        .into_owned();
    if flat.contains(['"', '\'', '`', '\\', '$', '(', ')']) {
        return false;
    }
    // A stderr merge is no companion segment: keep `2>&1` from splitting at its `&`.
    let flat = flat.replace("2>&1", " ");
    let mut found: Option<&str> = None;
    for segment in flat.split([';', '&', '|', '\u{1}']) {
        if hit.is_match(segment) {
            if !at_start.is_match(segment) || found.is_some() {
                return false;
            }
            found = Some(segment);
        } else if !companion_ok(segment) {
            return false;
        }
    }
    let Some(segment) = found else {
        return false;
    };
    let mut tokens = segment.split([' ', '\t']).filter(|t| !t.is_empty()).skip(2);
    let edit = tokens.next() == Some("edit");
    let mut value = false;
    for token in tokens {
        if value {
            value = false;
            continue;
        }
        if token.contains(':') || token.starts_with("--repo") || token.starts_with("-R") {
            return false;
        }
        if !token.starts_with('-') {
            continue;
        }
        match token {
            "--body-file" | "-F" | "--title" | "-t" if edit => value = true,
            _ if edit && (token.starts_with("--body-file=") || token.starts_with("--title=")) => {}
            _ => return false,
        }
    }
    !value
}

/// Whether the one `gh pr create` in `cmd` is a draft the 0076 arm may let through: delivery `pr` or
/// `merge` (or unset, which is `pr`), `--draft`/`--draft=true`/`-d`, no repo or head flag, and an
/// EXPLICIT `--base`/`-B` equal to `rendered.target` (no base would open against the repo default
/// branch), with no other segment changing the repo or cwd. Quoted spans are `_Q_` (a `--draft` inside a
/// title is no flag); a base spelled `"dev"` is unquoted first; anything the parse cannot read (a
/// leftover quote, `$`, backtick, backslash, parenthesis, another `gh pr create`, a short cluster
/// holding `d`, `R`, `H` or `B`) is not a draft. Every doubt is `false`, which asks: a false positive
/// would skip a prompt. Same reading as the script's `navori_pr_draft_form`.
fn draft_form(cmd: &str, rendered: &Rendered) -> bool {
    static BASE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r#"(^|[[:space:]])(--base|-B)[[:space:]=]+("([A-Za-z0-9._/-]+)"|'([A-Za-z0-9._/-]+)')"#,
        )
    });
    static QUOTED: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#));
    static GH_PR_CREATE: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"gh[[:space:]]+pr[[:space:]]+create"));
    static AT_START: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(r"^[[:space:]]*gh[[:space:]]+pr[[:space:]]+create([[:space:]]|$)")
    });
    let (Ok(base), Ok(quoted), Ok(anywhere), Ok(at_start)) = (
        BASE.as_ref(),
        QUOTED.as_ref(),
        GH_PR_CREATE.as_ref(),
        AT_START.as_ref(),
    ) else {
        return false;
    };
    if !matches!(rendered.delivery.as_str(), "pr" | "merge" | UNSET_DELIVERY) {
        return false;
    }
    let target = rendered.target.as_str();
    let target = if target.is_empty()
        || target.starts_with("<not configured")
        || !target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    {
        ""
    } else {
        target
    };
    let flat = cmd.replace('\n', "\u{1}");
    let flat = base.replace_all(&flat, "${1}${2}=${4}${5}");
    let flat = quoted.replace_all(&flat, "_Q_");
    if flat.contains(['"', '\'', '`', '\\', '$', '(', ')']) {
        return false;
    }
    // A stderr merge is no companion segment: keep `2>&1` from splitting at its `&`.
    let flat = flat.replace("2>&1", " ");
    let mut hit: Option<&str> = None;
    for segment in flat.split([';', '&', '|', '\u{1}']) {
        if anywhere.is_match(segment) {
            if !at_start.is_match(segment) || hit.is_some() {
                return false;
            }
            hit = Some(segment);
        } else if !companion_ok(segment) {
            return false;
        }
    }
    let Some(segment) = hit else {
        return false;
    };
    let is_target = |value: &str| !target.is_empty() && value == target;
    let (mut draft, mut want, mut based) = (false, false, false);
    for token in segment.split([' ', '\t']).filter(|t| !t.is_empty()) {
        if want {
            want = false;
            if !is_target(token) {
                return false;
            }
            continue;
        }
        match token {
            "--draft" | "--draft=true" | "-d" => draft = true,
            "--base" | "-B" => (want, based) = (true, true),
            "--repo" | "-R" | "--head" | "-H" => return false,
            _ if token.starts_with("--draft=")
                || token.starts_with("--repo=")
                || token.starts_with("--head=")
                || token.starts_with("-R")
                || token.starts_with("-H") =>
            {
                return false;
            }
            _ if token.starts_with("--base=") || token.starts_with("-B=") => {
                based = true;
                if !is_target(token.split_once('=').map_or("", |(_, v)| v)) {
                    return false;
                }
            }
            _ if token.starts_with("-B") => {
                based = true;
                if !is_target(token.strip_prefix("-B").unwrap_or(token)) {
                    return false;
                }
            }
            _ if token.len() > 2
                && token.starts_with('-')
                && !token.starts_with("--")
                && token.chars().skip(1).all(|c| c.is_ascii_alphabetic())
                && token.contains(['d', 'R', 'H', 'B']) =>
            {
                return false;
            }
            _ => {}
        }
    }
    !want && draft && based
}

/// Evaluate one call.
///
/// # Errors
/// An extraction failure, text that is not valid UTF-8, a draft the port does not reproduce,
/// or [`crate::runner::unobserved`] for the Codex approval request in shadow.
pub fn evaluate(
    payload: &[u8],
    context: &Context<'_>,
    host: &dyn Host,
) -> Result<Evaluation, Failure> {
    let captured = payload::capture(payload);
    let mentions = |token: &str| captured.windows(token.len()).any(|w| w == token.as_bytes());
    if !TOKENS.iter().any(|token| mentions(token)) {
        return Ok(Evaluation {
            verdict: Verdict::Permit,
            stdout: Vec::new(),
            stderr: Vec::new(),
        });
    }
    let fields = payload::extract(&captured, &FIELDS, context.profile)?;
    if (0..fields.values.len()).any(|index| !fields.utf8(index)) {
        return Err(Failure("a payload field is not valid UTF-8".to_owned()));
    }
    let stderr = capture::prepend(context.capture, payload.contains(&0), Vec::new());
    let done = |stdout: Vec<u8>| Evaluation {
        verdict: Verdict::Permit,
        stdout,
        stderr: stderr.clone(),
    };
    let cmd = fields.values[COMMAND].as_str();
    let locale = context.profile.locale;
    // An empty command stays quiet unless the payload carries a command string the sed lane could
    // not read: that fails safe, as the script's `nv_fail_safe` does (#1895).
    if cmd.is_empty() && payload::unreadable(&captured, "tool_input.command") {
        let mut refused = payload::unreadable_evaluation(
            &captured,
            context.profile,
            context.engine,
            "pr-publisher-confirm",
            "tool_input.command",
        )?;
        refused.stderr = capture::prepend(context.capture, payload.contains(&0), refused.stderr);
        return Ok(refused);
    }
    if cmd.is_empty()
        || !scan(cmd, &TOKENS, trigger(locale, false)?, false, locale).map_err(Failure)?
    {
        return Ok(done(Vec::new()));
    }
    if context.engine != Engine::Claude
        && !scan(cmd, &CREATE_TOKENS, trigger(locale, true)?, false, locale).map_err(Failure)?
    {
        return Ok(done(Vec::new()));
    }
    let (have_jq, have_node) = match context.profile.extractor {
        Extractor::JqAndNode => (true, true),
        Extractor::JqOnly => (true, false),
        Extractor::Node => (false, true),
        Extractor::Sed => (false, false),
    };
    match context.engine {
        Engine::Codex => {
            if have_node
                && host.on_path("navori")
                && let Some(out) = host.request_approval(&context.rendered.approval, &captured)?
            {
                return Ok(done(out));
            }
            Ok(done(CODEX_DENY.as_bytes().to_vec()))
        }
        Engine::Pi => {
            if !have_jq && !have_node {
                return Ok(done(format!(
                        "{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"ask\",\"permissionDecisionReason\":\"{PI_FALLBACK}\"}}}}\n"
                    )
                    .into_bytes()));
            }
            let draft = draft_body::draft(
                &draft_body::Request {
                    cmd,
                    kind: Kind::GhPrOpen,
                    label: "a GitHub pull request",
                    fallback: PI_FALLBACK,
                    have_jq,
                    node: &context.rendered.node,
                    locale,
                },
                host,
            )?;
            let files = (!draft.bound_file.is_empty()).then_some(draft.bound_file.as_str());
            Ok(done(
                decision_json("ask", &draft.reason, files, have_jq).into_bytes(),
            ))
        }
        _ => {
            let subagent =
                !fields.values[AGENT_ID].is_empty() || !fields.values[SUBAGENT_ID].is_empty();
            let creates = scan(cmd, &CREATE_TOKENS, trigger(locale, true)?, false, locale)
                .map_err(Failure)?;
            let reason_line = if creates { CLAUDE_REASON } else { EDIT_REASON };
            // `gh pr ready`/`gh pr edit` (spec 0076 R9): main session, own repo, no retarget.
            // Spec 0082 R5: a first segment `cd <abs path> &&` is accepted only for a worktree of
            // this repository; the forms read the rest and the gates are probed in that directory.
            // Any other `cd` stays in `body`, where `companion_ok` refuses it.
            let (dir, body) = lead_cd(cmd)
                .and_then(|(path, rest)| host.worktree_dir(path).map(|dir| (Some(dir), rest)))
                .unwrap_or((None, cmd));
            let dir = dir.as_deref();
            if !creates && !subagent && edit_form(body, &context.rendered) {
                return Ok(done(Vec::new()));
            }
            // `--head`/`-H` may name a branch whose bytes are not the local tree: never covered.
            // After a `cd` into a worktree the green covers that directory only if nothing else in
            // the chain can move the command elsewhere (`lone_create_chain`); a leading `cd` that
            // is not such a worktree is not covered by the green of the hook's directory.
            let stray_cd = dir.is_none() && starts_with_cd(cmd);
            if creates
                && !subagent
                && !names_head(cmd)
                && !stray_cd
                && (dir.is_none() || lone_create_chain(body))
                && host.full_green(dir)
            {
                return Ok(done(Vec::new()));
            }
            // Spec 0076 R3: a draft into the PR target passes on the fast green.
            if creates
                && !subagent
                && !names_head(cmd)
                && draft_form(body, &context.rendered)
                && host.fast_green(dir)
            {
                return Ok(done(Vec::new()));
            }
            let mode = payload::extract(&captured, &["permission_mode"], context.profile)?
                .values
                .into_iter()
                .next()
                .unwrap_or_default();
            // Where the host shows no hook prompt a missing green must not pass silently.
            if !matches!(mode.as_str(), "default" | "acceptEdits" | "auto") {
                return Ok(Evaluation {
                    verdict: Verdict::Block,
                    stdout: Vec::new(),
                    stderr: [stderr, format!("{reason_line}\n").into_bytes()].concat(),
                });
            }
            // The reason is one plain line, so the output is the same with or without jq/node.
            Ok(done(
                decision_json("ask", reason_line, None, true).into_bytes(),
            ))
        }
    }
}
