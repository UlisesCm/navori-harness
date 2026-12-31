//! The `gh pr create` confirmation (spec 0060 T14, R70, R72).
//!
//! `pr-publisher-confirm.sh` routes a `gh pr create|ready|edit` under Claude (spec 0075 R10, 0076
//! R3/R9, 0082 R5): a main session passes a readable command into the PR target that a green gate
//! covers, asks the person on any doubt about where it publishes, and gets a command of a proved
//! destination and unreadable form back (exit 2) to repeat it alone (see [`decide`]); a subagent
//! always asks. A draft-bound `ask`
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
    /// `git symbolic-ref -q --short HEAD` in `dir` (the hook's directory when `None`); `None`
    /// when detached or unreadable.
    fn current_branch(&self, dir: Option<&str>) -> Option<String>;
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
/// a short cluster ending in `H`). Deliberately loose: a false positive only asks. No green covers
/// such a command.
fn names_head(cmd: &str) -> bool {
    static HEAD: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"(^|[ \t\n])(--head([= \t\n]|$)|-[A-Za-z]*H)"));
    HEAD.as_ref().map_or(true, |re| re.is_match(cmd))
}

const UNSET_DELIVERY: &str = "<not configured: autonomy.delivery>";

/// A leading `cd <path>` (spec 0082 R5): the path and the rest of the command, or `Err` for any
/// other leading `cd`, which asks. The path must be absolute and literal (`A-Za-z0-9._/@+=,-`, plus
/// blanks inside one pair of quotes, no `..`) and be followed by `&&`, `;` or a newline; the caller
/// still checks that it is a worktree of the same repository. Same as the script's
/// `navori_pr_split_cd`.
fn lead_cd(cmd: &str) -> Result<Option<(&str, &str)>, ()> {
    static LEADS: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"^[[:space:]]*cd[[:space:]]"));
    static ACCEPTED: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r#"^[[:space:]]*cd[ \t]+(?:(/[A-Za-z0-9._/@+=,-]+)|"(/[A-Za-z0-9._/@+=, -]+)"|'(/[A-Za-z0-9._/@+=, -]+)')[ \t]*(?:&&|;|\n)"#,
        )
    });
    let (Ok(leads), Ok(accepted)) = (LEADS.as_ref(), ACCEPTED.as_ref()) else {
        return Err(());
    };
    if !leads.is_match(cmd) {
        return Ok(None);
    }
    let found = accepted.captures(cmd).ok_or(())?;
    let path = (1..=3).find_map(|group| found.get(group)).ok_or(())?;
    let rest = &cmd[found.get(0).ok_or(())?.end()..];
    let path = path.as_str();
    (!path.contains(".."))
        .then_some(Some((path, rest)))
        .ok_or(())
}

/// Whether a segment other than the `gh pr ...` ones is an allowed companion: empty, `git add ...`,
/// `git commit ...`, exactly `git push -u origin HEAD`, `git status ...`, or an output filter
/// (`tail`, `head`, `cat`), or a read-only `gh pr view` ([`view_ok`]). Anything else (`cd`,
/// `builtin cd`, `declare -x`, `if ...`) is not, so the command is not readable. An allowlist: a new
/// way to change the cwd or the repo is denied by default. Same as the script's
/// `navori_pr_companion_ok`.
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

/// Drop the body of `cat > file <<'TAG'` (quoted tag, last on its line): text written to a file.
/// The second value says whether any line was dropped. Same as the script's `navori_pr_drop_bodies`.
fn drop_bodies(text: &str) -> (String, bool) {
    static OPENER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r"(^|[;&])[ \t]*cat[ \t]+>>?[ \t]*[^ \t;&|<>]+[ \t]*<<[ \t]*'([A-Za-z0-9_]+)'[ \t]*$",
        )
    });
    let Ok(opener) = OPENER.as_ref() else {
        return (text.to_owned(), false);
    };
    let mut kept = Vec::new();
    let mut tag: Option<&str> = None;
    for line in text.split('\n') {
        if let Some(end) = tag {
            if line == end {
                tag = None;
            }
            continue;
        }
        kept.push(line);
        tag = opener
            .captures(line)
            .and_then(|c| c.get(2))
            .map(|m| m.as_str());
    }
    let kept = kept.join("\n");
    let dropped = kept.trim_end_matches('\n') != text.trim_end_matches('\n');
    (kept, dropped)
}

/// What the script's `navori_pr_read` leaves about a command.
#[derive(Default)]
struct Reading {
    /// `gh pr create|ready|edit` segments that start their segment.
    segments: usize,
    /// One that does not start it.
    hidden: bool,
    /// Doubt about where a segment goes.
    doubt: bool,
    /// A `create` with no `--base` where one is required.
    no_base: bool,
    /// Nothing but allowed companions and one segment without `--head`, with nothing unreadable.
    readable: bool,
    /// No quote or backslash left over once quoted spans and comments are blanked.
    trusted: bool,
    /// The segment says `--draft`.
    draft: bool,
    /// A comment or a heredoc body was left out of the reading.
    dropped: bool,
    /// A double-quoted span holds `$(`, `${` or a backtick.
    substitution: bool,
}

/// The facts a segment is judged against.
struct Facts<'a> {
    /// The PR target; empty when the rendered one is unusable.
    target: &'a str,
    /// Delivery `pr` or `merge`.
    deliver: bool,
    /// The leading `cd` worktree.
    dir: Option<&'a str>,
    host: &'a dyn Host,
}

impl Facts<'_> {
    fn base_ok(&self, value: &str) -> bool {
        self.target.is_empty() || value == self.target
    }

    fn head_ok(&self, value: &str) -> bool {
        value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
            && self.host.current_branch(self.dir).as_deref() == Some(value)
    }
}

/// Read the arguments of one `gh pr create|ready|edit` segment (quotes already blanked) into `read`.
/// `false` on any doubt about where it goes: only listed flags are known. `head` is set when the
/// segment names one. Same as the script's `navori_pr_args`.
fn args_ok(segment: &str, facts: &Facts<'_>, read: &mut Reading, head: &mut bool) -> bool {
    enum Want {
        Nothing,
        Any,
        Base,
        Head,
    }
    // What bash still expands or re-reads hides where the call goes: a quote, backslash or backtick
    // left over, or a brace expansion.
    let brace = segment
        .match_indices('{')
        .any(|(at, _)| !segment[..at].ends_with('$'));
    // A non-ASCII or control character outside quotes: what counts as a blank or a comment there is
    // not certain.
    let odd = segment
        .chars()
        .any(|c| c != '\t' && !(' '..='~').contains(&c));
    if odd || brace || segment.contains(['"', '\'', '`', '\\']) {
        return false;
    }
    let mut tokens = segment.split([' ', '\t']).filter(|t| !t.is_empty()).skip(2);
    let verb = tokens.next().unwrap_or_default();
    let create = verb == "create";
    let (mut based, mut positionals, mut want) = (false, 0, Want::Nothing);
    let mut skip = false;
    for token in tokens {
        let angled = token.contains(['<', '>']);
        if std::mem::take(&mut skip) {
            if angled {
                return false;
            }
            continue;
        }
        // A redirection is not an argument: the shell removes it BEFORE a flag takes its value. A
        // token with `<` or `>` that is not exactly one whole output redirection is doubt: bash
        // splits it, and a trailing `>` takes the next word as its file.
        if angled {
            let operator = token.strip_prefix(['1', '2']).unwrap_or(token);
            match operator
                .strip_prefix(">>")
                .or_else(|| operator.strip_prefix('>'))
            {
                Some(file) if !file.contains(['<', '>', '&']) => skip = file.is_empty(),
                _ => return false,
            }
            continue;
        }
        // A value that looks like a flag is doubt.
        if !matches!(want, Want::Nothing) && token.starts_with('-') {
            return false;
        }
        match std::mem::replace(&mut want, Want::Nothing) {
            Want::Any => continue,
            Want::Base if facts.base_ok(token) => continue,
            Want::Head if facts.head_ok(token) => continue,
            Want::Base | Want::Head => return false,
            Want::Nothing => {}
        }
        let (name, value) = token
            .split_once('=')
            .map_or((token, None), |(n, v)| (n, Some(v)));
        match (create, verb, name, value) {
            (true, _, "--draft", None | Some("true")) | (true, _, "-d", None) => read.draft = true,
            (
                true,
                _,
                "--fill" | "--fill-first" | "--fill-verbose" | "-f" | "--no-maintainer-edit",
                None,
            ) => {}
            (true, _, "--base" | "-B", None) => (based, want) = (true, Want::Base),
            (true, _, "--base" | "-B", Some(value)) if facts.base_ok(value) => based = true,
            (true, ..)
                if token
                    .strip_prefix("-B")
                    .is_some_and(|value| facts.base_ok(value)) =>
            {
                based = true;
            }
            (true, _, "--head" | "-H", None) => (*head, want) = (true, Want::Head),
            (true, _, "--head", Some(value)) if facts.head_ok(value) => *head = true,
            (
                true,
                _,
                "--title" | "-t" | "--body" | "-b" | "--body-file" | "-F" | "--label" | "-l"
                | "--assignee" | "-a" | "--reviewer" | "-r" | "--milestone" | "-m" | "--project"
                | "-p",
                None,
            )
            | (_, "edit", "--title" | "-t" | "--body-file" | "-F", None) => want = Want::Any,
            (
                true,
                _,
                "--title" | "--body" | "--body-file" | "--label" | "--assignee" | "--reviewer"
                | "--milestone" | "--project",
                Some(_),
            )
            | (_, "edit", "--title" | "--body-file", Some(_)) => {}
            // `ready|edit` take one plain number or branch.
            (false, ..)
                if !token.starts_with('-')
                    && !token.contains("_Q_")
                    && token.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-')
                    }) =>
            {
                positionals += 1;
                if positionals > 1 {
                    return false;
                }
            }
            _ => return false,
        }
    }
    if skip || !matches!(want, Want::Nothing) {
        return false;
    }
    read.no_base |= create && !based && facts.deliver && !facts.target.is_empty();
    true
}

/// Read a command (after its leading `cd`): drop file heredoc bodies, join continuations, blank
/// quoted spans and comments, split into segments. Also returns the text read and the joined text
/// before anything was dropped. Same as the script's `navori_pr_read`.
fn read_command(body: &str, facts: &Facts<'_>) -> (Reading, String, String) {
    static SPAN: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#));
    static VALUE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r#"(^|[[:space:]])(--base|-B|--head|-H)[[:space:]=]+(?:"([A-Za-z0-9._/-]+)"|'([A-Za-z0-9._/-]+)')"#,
        )
    });
    static BLANK: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new("(\"[^\"]*\"|'[^']*')|(^|[[:space:];&|(\u{1}])(#)[^\u{1}]*"));
    static COMMENT: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new("(^|[[:space:];&|(\u{1}])#_Q_"));
    static ANY: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"gh[[:space:]]+pr[[:space:]]+(create|ready|edit)"));
    static AT_START: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(r"^[[:space:]]*gh[[:space:]]+pr[[:space:]]+(create|ready|edit)([[:space:]]|$)")
    });
    let mut read = Reading {
        doubt: true,
        ..Reading::default()
    };
    static MERGE: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new("(^|[[:space:]\u{1}])2>&1"));
    let (Ok(span), Ok(value), Ok(blank), Ok(comment), Ok(any), Ok(at_start), Ok(merge)) = (
        SPAN.as_ref(),
        VALUE.as_ref(),
        BLANK.as_ref(),
        COMMENT.as_ref(),
        ANY.as_ref(),
        AT_START.as_ref(),
        MERGE.as_ref(),
    ) else {
        return (read, body.to_owned(), body.to_owned());
    };
    read.doubt = false;
    // Heredoc bodies go first: a backslash at the end of a quoted body line is literal.
    let (mut text, dropped) = if body.contains("<<") {
        drop_bodies(body)
    } else {
        (body.to_owned(), false)
    };
    // A backslash-newline is joined as bash does, unless a `#` outside quotes may make the
    // backslash part of a comment: then the command is unreadable.
    let continued = body.contains("\\\n");
    let commented = continued && span.replace_all(&text, "").contains('#');
    let mut raw = body.to_owned();
    if continued && !commented {
        text = text.replace("\\\n", "");
        raw = raw.replace("\\\n", "");
    }
    let flat = text.replace('\n', "\u{1}");
    // A substitution inside double quotes opens its own quoting, so the pairing below cannot be
    // trusted, and it may publish by itself: such a command never passes.
    read.substitution = blank.captures_iter(&flat).any(|found| {
        found.get(1).is_some_and(|span| {
            let span = span.as_str();
            span.starts_with('"') && ["$(", "${", "`"].iter().any(|open| span.contains(open))
        })
    });
    let flat = value.replace_all(&flat, "${1}${2} ${3}${4}");
    let flat = blank.replace_all(&flat, "${2}${3}_Q_");
    read.dropped = dropped || comment.is_match(&flat);
    read.trusted = !flat.contains(['"', '\'', '`', '\\']);
    let mut readable =
        !commented && !flat.contains(['"', '\'', '`', '\\', '$', '(', ')']) && !flat.contains("<<");
    // A stderr merge is no companion segment.
    let flat = merge.replace_all(&flat, "${1} ");
    let mut head = false;
    for segment in flat.split([';', '&', '|', '\u{1}']) {
        if !any.is_match(segment) {
            readable &= companion_ok(segment);
        } else if at_start.is_match(segment) {
            read.segments += 1;
            read.doubt |= !args_ok(segment, facts, &mut read, &mut head);
        } else {
            read.hidden = true;
        }
    }
    // An escaped quote makes the quote pairing above unreliable: it may have swallowed a flag.
    read.doubt |= text.contains("\\\"") || text.contains("\\'");
    read.readable = readable && !read.substitution && read.segments == 1 && !head;
    (read, text, raw)
}

/// Whether `raw` (dropped bodies and comments included, quotes removed) may name another
/// destination: another directory, repo or base. Same as the script's `navori_pr_marker`.
fn marker(raw: &str, target: &str) -> bool {
    static WORD: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r"(^|[^A-Za-z0-9_./-])(cd|chdir|pushd|popd|eval|source|GH_REPO|GH_HOST|GIT_DIR|GIT_WORK_TREE)([^A-Za-z0-9_./-]|$)",
        )
    });
    static REPO: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(r"(^|[^A-Za-z0-9_])(-R|--repo)|(^|[;&|(]|[[:space:]])[.][[:space:]]")
    });
    static BASE: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"--base|(^|[^A-Za-z0-9_-])-B"));
    let (Ok(word), Ok(repo), Ok(base)) = (WORD.as_ref(), REPO.as_ref(), BASE.as_ref()) else {
        return true;
    };
    let text = raw.replace(['"', '\''], "");
    if word.is_match(&text) || repo.is_match(&text) {
        return true;
    }
    if target.is_empty() {
        return false;
    }
    // Every `--base`/`-B` naming exactly the target is removed; any other one is a marker.
    let own = format!(
        r"(?m)(--base[ =]|-B[ =]?){}($|[^A-Za-z0-9._/-])",
        regex::escape(target)
    );
    Regex::new(&own).map_or(true, |own| base.is_match(&own.replace_all(&text, "${2}")))
}

/// Whether `raw` (dropped text included, quotes and backslashes removed) holds a `git`/`gh` call
/// outside the harmless list: it may change the remote, repo, branch or base, and that change stays
/// after the call, so running it alone first would hide it. A list, so anything new asks. `git push`
/// only to `origin`, `git fetch` only with plain names. `-c credential.helper=<value>` before them
/// changes only how git signs in, so it is removed first, while the quotes still tell a key from its
/// value. The prefix counts only at a segment start and with no separator in the value, so it cannot
/// span another step. Same as the script's `navori_pr_unlisted`.
///
/// Known limits, returned rather than asked: a program named through a variable, a zsh autocd,
/// `c\d`, `hub`, `echo remote add x y | xargs git`, `git diff --output=.git/config`, and `git` split
/// by a backslash-newline in a command whose comment keeps the lines from being joined.
fn unlisted(raw: &str) -> bool {
    // Redirections may follow, but no further argument: the shell removes them.
    const END: &str = r"(?:[ \t]*[0-9]*(?:>>|>|<<|<)(?:&[0-9-]|[ \t]*[^ \t;&|<>()]+))*[ \t]*(?:&&|&(?:[^>]|$)|[;|)#`]|$)";
    static CREDENTIAL: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r#"(^|[;&|(])[ \t]*git(?:[ \t]+-c[ \t]+(?i:credential\.helper)=(?:'[^';&|]*'|"[^"$`\\;&|]*"|[A-Za-z0-9_./!=-])*)+[ \t]+(push|fetch)($|[^A-Za-z0-9_-])"#,
        )
    });
    const NAME: &str = r"[A-Za-z0-9_][A-Za-z0-9_./-]*";
    static CALL: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9_.-])(git|gh)[ \t]+"));
    static GIT: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^(?:(?:add|commit|status|diff|log|show|rev-parse|rev-list|ls-files)(?:[^A-Za-z0-9_-]|$)|push(?:[ \t]+(?:-u|-q|--quiet|--set-upstream))*(?:[ \t]+origin(?:[ \t]+{NAME})?)?{END}|fetch(?:[ \t]+(?:-q|--quiet|-p|--prune|--tags|{NAME}))*{END}|branch[ \t]+--show-current{END})"
        ))
    });
    static GH: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
        Regex::new(
            r"^(?:pr[ \t]+(?:create|ready|edit|view|list|checks|diff)|run[ \t]+(?:view|list|watch)|issue[ \t]+(?:view|list))(?:[^A-Za-z0-9_-]|$)",
        )
    });
    let (Ok(call), Ok(git), Ok(gh), Ok(credential)) = (
        CALL.as_ref(),
        GIT.as_ref(),
        GH.as_ref(),
        CREDENTIAL.as_ref(),
    ) else {
        return true;
    };
    raw.split('\n').any(|line| {
        let line = credential.replace_all(line, "${1} git ${2}${3}");
        let line = line.replace(['"', '\'', '\\'], "");
        call.captures_iter(&line).any(|found| {
            let (Some(all), Some(program)) = (found.get(0), found.get(1)) else {
                return true;
            };
            let harmless = if program.as_str() == "git" { git } else { gh };
            !harmless.is_match(&line[all.end()..])
        })
    })
}

/// What the Claude arm does with a `gh pr` command.
enum Decision {
    /// Silent allow.
    Pass,
    /// The person decides.
    Ask(String),
    /// Nothing runs: the agent repeats the command in a form the hook can read.
    Return(String),
}

const SUBAGENT_REASON: &str = "[navori] a subagent does not publish a PR without confirmation.";
const GATE_REASON: &str = "[navori] no green gate covers this PR. A draft needs `navori gate fast` (delivery pr or merge); any other PR needs `navori gate full`, on a clean tree. Run it and repeat, or confirm to open it without that green.";
const TEXT_REASON: &str = "[navori] this command mentions `gh pr` in its text and the hook cannot rule out that it publishes. Confirm to run it.";
const COMMIT_REASON: &str = "[navori] delivery `commit` stops before the PR. Confirm to run it.";

fn destination_reason(target: &str) -> String {
    let place = if target.is_empty() {
        "outside this repo".to_owned()
    } else {
        format!("outside `{target}` of this repo")
    };
    format!(
        "[navori] this call may publish {place} (another repo, base, head or directory, or a flag the hook does not know). Confirm to run it."
    )
}

fn return_reason(target: &str, no_base: bool) -> String {
    if no_base {
        return "[navori] Nothing ran; this is not a refusal. This `gh pr create` names no base, so it would open against the default branch. Run the same `gh pr create` alone, on one line, with literal values and without --head, adding --base with the branch you intend; keep its leading cd if it has one. Do not put it in a script.".to_owned();
    }
    format!(
        "[navori] Nothing ran; this is not a refusal. Other steps, variables or quoting hide what this call publishes. Run the other steps in their own calls (push first), then the same `gh pr` command alone, on one line, with literal values and without --head; keep its leading cd if it has one. Example: `gh pr create --draft --base {target} --title \"...\" --body-file <file>`. A draft needs only the fast gate. Do not put it in a script."
    )
}

/// The main-session decision (spec 0075 R10, 0076 R3/R9, 0082 R5): doubt about the destination asks
/// the person, a proved destination in a form that cannot be read goes back to the agent, and
/// nothing left out of the reading passes silently.
fn decide(cmd: &str, creates: bool, rendered: &Rendered, host: &dyn Host) -> Decision {
    let target = rendered.target.as_str();
    let target = if target.starts_with("<not configured")
        || !target
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    {
        ""
    } else {
        target
    };
    let deliver = matches!(rendered.delivery.as_str(), "pr" | "merge" | UNSET_DELIVERY);
    let stray = || Decision::Ask(destination_reason(target));
    // A literal 0x01 or 0x02 byte would read as a line break in the script.
    if cmd.contains(['\u{1}', '\u{2}']) {
        return stray();
    }
    let (dir, body) = match lead_cd(cmd) {
        Ok(None) => (None, cmd),
        Ok(Some((path, rest))) => match host.worktree_dir(path) {
            Some(dir) => (Some(dir), rest),
            None => return stray(),
        },
        Err(()) => return stray(),
    };
    let dir = dir.as_deref();
    let facts = Facts {
        target,
        deliver,
        dir,
        host,
    };
    let (read, text, raw) = read_command(body, &facts);
    // Whether the full green of the hook's directory may still cover the call.
    let coverable = creates && dir.is_none() && !names_head(cmd);
    if read.segments == 0 && !read.hidden {
        // The text only mentions the command: as before, a full green passes.
        return if coverable
            && !read.substitution
            && (read.trusted || !marker(&text, target))
            && host.full_green(None)
        {
            Decision::Pass
        } else {
            Decision::Ask(TEXT_REASON.to_owned())
        };
    }
    if read.hidden || read.doubt {
        return Decision::Ask(destination_reason(target));
    }
    if read.readable && !read.dropped && !read.no_base {
        if !creates {
            return if deliver {
                Decision::Pass
            } else {
                Decision::Ask(COMMIT_REASON.to_owned())
            };
        }
        // No green covers a command that names `--head`, a title included.
        let green = !names_head(cmd)
            && (host.full_green(dir)
                || (deliver && read.draft && !target.is_empty() && host.fast_green(dir)));
        return if green {
            Decision::Pass
        } else {
            Decision::Ask(GATE_REASON.to_owned())
        };
    }
    if marker(&raw, target) {
        return Decision::Ask(destination_reason(target));
    }
    if deliver && !target.is_empty() {
        if unlisted(&raw) {
            return stray();
        }
        return Decision::Return(return_reason(target, read.no_base));
    }
    // Delivery `commit` or no target: never returns.
    let covered = coverable && !read.dropped && !read.substitution;
    if covered && host.full_green(None) {
        return Decision::Pass;
    }
    Decision::Ask(if covered {
        GATE_REASON.to_owned()
    } else if deliver {
        destination_reason(target)
    } else {
        COMMIT_REASON.to_owned()
    })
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
            // A subagent asks first, before any reading.
            let decision = if subagent {
                Decision::Ask(SUBAGENT_REASON.to_owned())
            } else {
                let creates = scan(cmd, &CREATE_TOKENS, trigger(locale, true)?, false, locale)
                    .map_err(Failure)?;
                decide(cmd, creates, &context.rendered, host)
            };
            let block = |reason: String| Evaluation {
                verdict: Verdict::Block,
                stdout: Vec::new(),
                stderr: [stderr.clone(), format!("{reason}\n").into_bytes()].concat(),
            };
            let reason = match decision {
                Decision::Pass => return Ok(done(Vec::new())),
                Decision::Return(reason) => return Ok(block(reason)),
                Decision::Ask(reason) => reason,
            };
            let mode = payload::extract(&captured, &["permission_mode"], context.profile)?
                .values
                .into_iter()
                .next()
                .unwrap_or_default();
            // Where the host shows no hook prompt a missing green must not pass silently.
            if !matches!(mode.as_str(), "default" | "acceptEdits" | "auto") {
                return Ok(block(reason));
            }
            // The reason is one plain line, so the output is the same with or without jq/node.
            Ok(done(decision_json("ask", &reason, None, true).into_bytes()))
        }
    }
}
