//! Rule bodies, transcribed from guard-destructive.sh. grep reads one segment per line, so each
//! check runs per line and `$` means the end of that segment.

use std::sync::{LazyLock, OnceLock};

use regex::Regex;

use super::copy_dest::{self, CopyDest, Inputs};
use super::discard;
use super::heredoc_copy;
use super::pi;
use super::pii_bash::{self, Lane, Probe};
use super::{Outcome, Project, Rendered, length};
use crate::runner::Engine;
use crate::shell::Locale;
use crate::shell::hook_input::Host;
use crate::shell::inert::{self, CMD_MAX, Rules};
use crate::shell::landing::Facts;
use crate::shell::ratchet;
use crate::shell::repo::Repo;

const FAST_MAX: usize = 4096;
const SPLIT_ROUTE: &str = "split it into smaller commands the guard can inspect.";
const GIT_OPTS: &str =
    r"([[:space:]]+-[a-zA-Z-]+(=[^[:space:]]+)?([[:space:]]+[^-][^[:space:]]*)?)*";
const RM_ARG: &str = r"[^<>&[:space:]]+[[:space:]]+";
const RM_QUOTE: &str = r#"["']?"#;
const MANAGED_DIR: &str =
    r"\.claude/(agents|skills|hooks)|\.agents/skills|\.codex/(agents|hooks)|\.cursor/rules";
const MANAGED_PI: &str = r"|\.pi/extensions/navori\.ts|\.pi/navori\.json|\.pi/navori/[^[:space:];&|]+|\.pi/agents/(scout|implementer|reviewer|scribe|auditor|architect|publisher)\.md";
/// What may follow a managed target: a blank, end of input, or an operator glued to it (#2064).
const MANAGED_END: &str = r"([[:space:];&|)<>`]|$)";
const MANAGED_REWRITE: &str = "shell rewrite of a navori-managed file \u{2014} edit the source asset and run 'navori render --apply' (or 'navori sync'); a direct write invalidates the block hash and freezes it. If the target is outside this project (e.g. a scratchpad), write it with '>' or 'tee' and an absolute path instead";

const UNPARSED_QUOTING: &str = "could not parse the quoting of this command, so it cannot rule out a write to a navori-managed file. To write a file (handoff, notes) use the Write/Edit tool; for a managed file, edit its source asset and run navori render --apply";
const UNPARSED_ROUTE: &str =
    "Write/Edit tool (or edit the asset + navori render --apply if it is a managed file)";

/// `git -C dir symbolic-ref --short -q HEAD`: the branch checked out in `dir`, `None` when git
/// fails or HEAD is detached. Read directly (not through `Repo`) so the hook keeps its own
/// implementation hash; one short local `git`, like the shell's `$(…)`.
fn current_branch(dir: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["-C", dir, "symbolic-ref", "--short", "-q", "HEAD"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8(out.stdout).ok()?;
    Some(name.trim_end_matches('\n').to_owned())
}

/// `managed_path` for one engine: Pi adds the exact names Navori writes under `.pi/`.
fn managed_path(pi: bool) -> String {
    let extra = if pi { MANAGED_PI } else { "" };
    format!(
        r"(CLAUDE\.md|AGENTS\.md|\.claude/settings\.json|\.codex/config\.toml|({MANAGED_DIR})/[^[:space:];&|]+{extra})"
    )
}

/// The bare (rule 6) redirect target: `managed`, `./managed`, or either inside balanced quotes.
fn bare_target(managed: &str) -> String {
    format!(r#"((\./)?{managed}|"(\./)?{managed}"|'(\./)?{managed}')"#)
}

/// Rule 6: `>`/`>|` redirects over `scan`, `sed -i` and `tee` over segments, case-insensitive.
/// Each pattern compiles on its own first use: a command that cannot match one never pays for it.
struct Managed {
    locale: Locale,
    path: String,
    /// The bare redirect target, also inside balanced quotes (never an unbalanced one).
    bare: String,
    redirect: Lazy<Regex>,
    sed: Lazy<Regex>,
    tee: Lazy<Regex>,
    /// A redirect-target word, captured without the operator.
    target: Lazy<Regex>,
    /// A target word equal to a managed path once its balanced quotes are removed.
    unquoted: Lazy<Regex>,
}

impl Managed {
    fn new(locale: Locale, pi: bool) -> Self {
        Self {
            locale,
            path: managed_path(pi),
            bare: bare_target(&managed_path(pi)),
            redirect: OnceLock::new(),
            sed: OnceLock::new(),
            tee: OnceLock::new(),
            target: OnceLock::new(),
            unquoted: OnceLock::new(),
        }
    }

    /// A quote SPLICED into the redirect target (`>"CLAUDE".md`, `>CLA"UDE.md"`): the same file once
    /// the shell drops the quotes. Each target word is read alone and compared without its quotes
    /// only when they are balanced, so `grep -rn "> CLAUDE.md" docs` stays permitted.
    fn spliced(&self, scan: &str) -> Result<bool, String> {
        let target = lazy(&self.target, || {
            self.locale
                .ere(r"(^|[^>])>(\||&)?[[:space:]]*([^[:space:];&|)<>`]+)")
        })?;
        let unquoted = lazy(&self.unquoted, || {
            self.locale.ere(&format!(r"(?i)^(\./)?{}$", self.path))
        })?;
        Ok(scan.split('\n').any(|line| {
            target.captures_iter(line).any(|caps| {
                let word = &caps[3];
                let (dq, sq) = (word.matches('"').count(), word.matches('\'').count());
                dq + sq > 0
                    && dq % 2 == 0
                    && sq % 2 == 0
                    && unquoted.is_match(&word.replace(['"', '\''], ""))
            })
        }))
    }

    fn redirect(&self) -> Result<&Regex, String> {
        lazy(&self.redirect, || {
            self.locale.ere(&format!(
                r"(?i)(^|[^>])>(\||&)?[[:space:]]*{}{MANAGED_END}",
                self.bare
            ))
        })
    }

    fn sed(&self) -> Result<&Regex, String> {
        lazy(&self.sed, || {
            self.locale.ere(&format!(
                r"(?i)(^|[[:space:]])sed[[:space:]]+(-[a-zA-Z]*i[a-zA-Z]*[^[:space:]]*|--in-place)([[:space:]]|=).*{}",
                self.path
            ))
        })
    }

    fn tee(&self) -> Result<&Regex, String> {
        lazy(&self.tee, || {
            self.locale.ere(&format!(
                r"(?i)(^|[[:space:]])tee[[:space:]]+([^-][^[:space:]]*[[:space:]]+)*(--[[:space:]]+)?(\./)?{}{MANAGED_END}",
                self.path
            ))
        })
    }
}

/// One lazily compiled pattern: built on first use, the outcome kept for the process.
pub(super) type Lazy<T> = OnceLock<Result<T, String>>;

/// Compile-on-demand cells. Each regex is built only when a rule evaluates it, so a command
/// never pays for patterns its engine or state cannot reach.
#[derive(Default)]
struct Cells {
    no_verify: Lazy<Regex>,
    no_verify_short: Lazy<Regex>,
    commit: Lazy<Regex>,
    push_segment: Lazy<Regex>,
    push_force: Lazy<Regex>,
    recursive: Lazy<Regex>,
    force: Lazy<Regex>,
    dir: Lazy<Regex>,
    git_rm_cached: Lazy<Regex>,
    rm_root: Lazy<Regex>,
    rm_var: Lazy<Regex>,
    rm_var_post: Lazy<Regex>,
    no_preserve_root: Lazy<Regex>,
    fork_bomb: Lazy<Regex>,
    block_device: Lazy<Regex>,
    discard: Lazy<Regex>,
    trigger: Lazy<Regex>,
}

/// The rule patterns of one locale, compiled on first use (statics, so an invalid pattern is
/// a build defect that `every_pattern_compiles` catches, not an input-dependent failure).
struct Patterns {
    locale: Locale,
    cells: Cells,
    managed: Managed,
    managed_pi: Managed,
    pi: pi::Patterns,
}

/// Fill `cell` once with `build`; an invalid pattern keeps the `guard-destructive pattern` error.
pub(super) fn lazy<T>(
    cell: &Lazy<T>,
    build: impl FnOnce() -> Result<T, regex::Error>,
) -> Result<&T, String> {
    cell.get_or_init(|| build().map_err(|e| format!("guard-destructive pattern: {e}")))
        .as_ref()
        .map_err(Clone::clone)
}

fn git_cp() -> String {
    format!(r"(^|[[:space:]]|[;&|])git{GIT_OPTS}[[:space:]]+")
}

const RM_KILL: &str = r"-[a-zA-Z]*[rRf][a-zA-Z]*[[:space:]]+";
const RM_REC: &str = r"-[a-zA-Z]*[rR][a-zA-Z]*[[:space:]]+";

fn rm_run() -> String {
    format!(r"(^|[[:space:]`])rm[[:space:]]+({RM_ARG})*{RM_KILL}({RM_ARG})*")
}

fn rm_run_rec() -> String {
    format!(r"(^|[[:space:]])rm[[:space:]]+({RM_ARG})*{RM_REC}({RM_ARG})*")
}

impl Patterns {
    fn new(locale: Locale) -> Self {
        Self {
            locale,
            cells: Cells::default(),
            managed: Managed::new(locale, false),
            managed_pi: Managed::new(locale, true),
            pi: pi::Patterns::new(locale),
        }
    }

    fn get(locale: Locale) -> &'static Self {
        static UTF8: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(Locale::Utf8));
        static GNU_UTF8: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(Locale::GnuUtf8));
        static C: LazyLock<Patterns> = LazyLock::new(|| Patterns::new(Locale::C));
        match locale {
            Locale::Utf8 => &UTF8,
            Locale::GnuUtf8 => &GNU_UTF8,
            Locale::C => &C,
        }
    }

    fn re<'a>(
        &self,
        cell: &'a Lazy<Regex>,
        pattern: impl FnOnce() -> String,
    ) -> Result<&'a Regex, String> {
        lazy(cell, || self.locale.ere(&pattern()))
    }

    fn no_verify(&self) -> Result<&Regex, String> {
        self.re(&self.cells.no_verify, || {
            format!(r"{}(commit|push).*--no-verify", git_cp())
        })
    }

    fn no_verify_short(&self) -> Result<&Regex, String> {
        self.re(&self.cells.no_verify_short, || {
            format!(
                r"{}(commit|push).*[[:space:]]-[a-zA-Z]*n[a-zA-Z]*([[:space:]]|$)",
                git_cp()
            )
        })
    }

    fn commit(&self) -> Result<&Regex, String> {
        self.re(&self.cells.commit, || {
            format!(r"{}commit([[:space:]]|$)", git_cp())
        })
    }

    fn push_segment(&self) -> Result<&Regex, String> {
        self.re(&self.cells.push_segment, || {
            format!(r"^git{GIT_OPTS}[[:space:]]+push([[:space:]]|$)")
        })
    }

    fn push_force(&self) -> Result<&Regex, String> {
        self.re(&self.cells.push_force, || {
            r"(--force([[:space:])&]|$)|[[:space:]]-f([[:space:])&]|$)|[[:space:]]\+[^[:space:]])"
                .to_owned()
        })
    }

    fn recursive(&self) -> Result<&Regex, String> {
        self.re(&self.cells.recursive, || {
            r"(^|[[:space:]])--recursive([[:space:]]|$)".to_owned()
        })
    }

    fn force(&self) -> Result<&Regex, String> {
        self.re(&self.cells.force, || {
            r"(^|[[:space:]])--force([[:space:]]|$)".to_owned()
        })
    }

    fn dir(&self) -> Result<&Regex, String> {
        self.re(&self.cells.dir, || {
            r"(^|[[:space:]])--dir([[:space:]]|$)".to_owned()
        })
    }

    fn git_rm_cached(&self) -> Result<&Regex, String> {
        self.re(&self.cells.git_rm_cached, || {
            let git_opt = r"-[^[:space:]]+[[:space:]]+([^-][^[:space:]]*[[:space:]]+)?";
            format!(r"(^|[[:space:]])git([[:space:]]+({git_opt})*)rm([[:space:]])")
        })
    }

    fn rm_root(&self) -> Result<&Regex, String> {
        self.re(&self.cells.rm_root, || {
            let rm_home = r"~(/[^[:space:]/]*)?|/(Users|home)(/[^[:space:]/]+(/[^[:space:]/]*)?)?";
            let rm_root = r"/\*?|/(Applications|Library|System|Volumes|bin|boot|dev|etc|lib|lib64|mnt|opt|root|sbin|srv|sys|usr|var)(/[^[:space:]/]*)?";
            let rm_drive = r"[a-zA-Z]:[/\\]?\*?|/[a-zA-Z]/?\*?|([a-zA-Z]:|/[a-zA-Z])[/\\](Windows|Users|ProgramData)([/\\][^[:space:]/\\]*)?";
            let rm_tmp = r"/private(/tmp)?|/tmp";
            let rm_end = format!(r"/?{RM_QUOTE}([[:space:])&`]|$)");
            format!(
                r"{}{RM_QUOTE}(({rm_home}|{rm_root}|{rm_drive}|{rm_tmp}){rm_end})",
                rm_run()
            )
        })
    }

    fn rm_var(&self) -> Result<&Regex, String> {
        self.re(&self.cells.rm_var, || {
            format!(r"{}{RM_QUOTE}\$", rm_run_rec())
        })
    }

    fn rm_var_post(&self) -> Result<&Regex, String> {
        self.re(&self.cells.rm_var_post, || {
            format!(
                r"(^|[[:space:]])rm[[:space:]]+({RM_ARG})*{RM_QUOTE}\$[^<>&[:space:]]*[[:space:]]+({RM_ARG})*-[a-zA-Z]*[rR][a-zA-Z]*([[:space:]]|$)"
            )
        })
    }

    fn no_preserve_root(&self) -> Result<&Regex, String> {
        self.re(&self.cells.no_preserve_root, || {
            format!(
                r"(^|[[:space:]])rm[[:space:]](.*[[:space:]])?{RM_QUOTE}--no-preserve-root{RM_QUOTE}([[:space:]]|$)"
            )
        })
    }

    fn fork_bomb(&self) -> Result<&Regex, String> {
        self.re(&self.cells.fork_bomb, || {
            r":\(\)[[:space:]]*\{[[:space:]]*:\|:".to_owned()
        })
    }

    fn block_device(&self) -> Result<&Regex, String> {
        self.re(&self.cells.block_device, || {
            r"(of=/dev/(sd|nvme|disk|hd)|>[[:space:]]*/dev/(sd|nvme|disk|hd))".to_owned()
        })
    }

    fn managed(&self, engine: Engine) -> &Managed {
        if engine == Engine::Pi {
            &self.managed_pi
        } else {
            &self.managed
        }
    }

    fn discard(&self) -> Result<&Regex, String> {
        self.re(&self.cells.discard, || {
            r"^git[[:space:]]+(.*[[:space:]])?(reset|checkout|restore|clean)([[:space:]]|$)"
                .to_owned()
        })
    }

    fn trigger(&self) -> Result<&Regex, String> {
        self.re(&self.cells.trigger, || {
            format!(r"^git{GIT_OPTS}[[:space:]]+commit([[:space:]]|$)")
        })
    }
}

fn any(lines: &[String], re: &Regex) -> bool {
    lines.iter().any(|line| re.is_match(line))
}

/// Whether any line of `text` matches `re`.
fn any_line(text: &str, re: &Regex) -> bool {
    text.split('\n').any(|line| re.is_match(line))
}

/// Whether any of `lines` contains `literal`, byte for byte.
pub(super) fn any_contains(lines: &[String], literal: &str) -> bool {
    lines.iter().any(|line| line.contains(literal))
}

fn any_contains_any(lines: &[String], chars: &[char]) -> bool {
    lines.iter().any(|line| line.contains(chars))
}

/// Whether `text` may contain `literal` under a `(?i)` pattern. `literal` is lowercase ASCII.
/// Unicode simple case folding adds exactly two non-ASCII matches for ASCII letters, U+017F for
/// `s` and U+212A for `k` (`every_folded_letter_is_found` checks the letters used here against
/// the regex engine), so those are read as their ASCII letter before an ASCII search.
pub(super) fn may_contain_ci(text: &str, literal: &str) -> bool {
    fn search(hay: &[u8], needle: &[u8]) -> bool {
        let first = needle[0];
        hay.iter().enumerate().any(|(at, &byte)| {
            byte.to_ascii_lowercase() == first
                && hay
                    .get(at..at + needle.len())
                    .is_some_and(|window| window.eq_ignore_ascii_case(needle))
        })
    }
    if text.is_ascii() {
        return search(text.as_bytes(), literal.as_bytes());
    }
    let folded: String = text
        .chars()
        .map(|c| match c {
            '\u{17f}' => 's',
            '\u{212a}' => 'k',
            c => c,
        })
        .collect();
    search(folded.as_bytes(), literal.as_bytes())
}

/// [`may_contain_ci`] over several lines.
fn any_contains_ci(lines: &[String], literal: &str) -> bool {
    lines.iter().any(|line| may_contain_ci(line, literal))
}

/// Rule 6d can only answer other than `Safe` when `live` holds a copy verb (`cp`, `mv`,
/// `install`, `ln`, also behind `git`), a wrapper that reports on its own (`env -u`, `sudo -u`
/// at the end of a segment), or text that can leave a quote open (`qbad`). The walk joins
/// quoted pieces into one word (`c'p'` reads as `cp`), so the words are looked for with `'` and
/// `"` dropped. It reads quotes only as toggles unless the text has `\`, `$` (`"$(` frames),
/// `<` or `>` (heredocs, redirect operands) or `#` (a comment skips the rest of its line):
/// without those, and with every `'` and `"` closed, it can set neither `bad` nor `qbad`.
/// It also re-reads the literal of a shell's `-c`, which can hold a verb or an open quote; `sh`
/// is a substring of every shell name it queues, so it makes the rule possible.
fn copy_dest_possible(live: &str) -> bool {
    if live.contains(['\\', '$', '<', '>', '#']) {
        return true;
    }
    let joined: String = live.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
    if ["cp", "mv", "install", "ln", "env", "sudo", "git", "sh"]
        .iter()
        .any(|word| joined.contains(word))
    {
        return true;
    }
    let mut open = None;
    for c in live.chars() {
        match (open, c) {
            (None, '\'' | '"') => open = Some(c),
            (Some(q), _) if q == c => open = None,
            _ => {}
        }
    }
    open.is_some()
}

/// Rule 7 needs `reset`, `checkout`, `restore` or `clean` in a segment once `'`, `"` and `)`
/// are removed, as its walk does.
fn discard_possible(scan: &str) -> bool {
    let words = ["reset", "checkout", "restore", "clean"];
    if words.iter().any(|word| scan.contains(word)) {
        return true;
    }
    // A word split by quotes or `)` only shows once they are dropped.
    scan.contains(['\'', '"', ')']) && {
        let dropped: String = scan
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | ')'))
            .collect();
        words.iter().any(|word| dropped.contains(word))
    }
}

fn block(message: impl Into<String>, reason: &'static str, route: Option<&'static str>) -> Outcome {
    Outcome::Block {
        message: message.into(),
        reason,
        route,
    }
}

/// Lowercase as `tr '[:upper:]' '[:lower:]'` does in the shell's locale.
fn lowercase(text: &str, locale: Locale) -> String {
    match locale {
        Locale::C => text.to_ascii_lowercase(),
        Locale::Utf8 | Locale::GnuUtf8 => text.chars().flat_map(char::to_lowercase).collect(),
    }
}

/// `nv_pi_candidate`: a Pi copy keeps the full analysis for control-plane paths, the `pi` word
/// and the first token of every shared permission rule.
fn pi_candidate(fast: &str, rendered: &Rendered, engine: Engine, locale: Locale) -> bool {
    if engine != Engine::Pi {
        return false;
    }
    let lc = lowercase(fast, locale);
    if lc.contains(".pi") || lc.contains("extensions") || lc.contains("pi ") || lc.ends_with("pi") {
        return true;
    }
    if rendered.pi_rules == "-" {
        return false;
    }
    // `read -r` over a here-string: every line, the last one without its newline.
    rendered.pi_rules.split('\n').any(|rule| {
        let token = rule.strip_prefix("deny ").unwrap_or(rule);
        let token = token.strip_prefix("ask ").unwrap_or(token);
        let token = token.split(' ').next().unwrap_or("");
        !token.is_empty() && lc.contains(token)
    })
}

/// `*cp[[:space:]]*` and friends: the verb followed by a space-class character.
fn verb_then_space(text: &str, verb: &str, locale: Locale) -> bool {
    text.match_indices(verb).any(|(at, _)| {
        text[at + verb.len()..]
            .chars()
            .next()
            .is_some_and(|c| locale.whitespace(c))
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the script's inputs, one per fact"
)]
pub(super) fn evaluate(
    cmd: &str,
    rendered: &Rendered,
    engine: Engine,
    host: &Host,
    project: &Project<'_>,
    repo: &dyn Repo,
    rules: &Rules,
    probe: &dyn Probe,
) -> Result<Outcome, String> {
    if cmd.is_empty() {
        return Ok(Outcome::Skip {
            reason: "sin comando que inspeccionar",
        });
    }
    // Nothing compiles here: each inert pattern is built on first use (see `Rules`).
    let locale = rules.locale;
    let size = length(cmd, locale);
    if size > CMD_MAX {
        return Ok(block(
            format!(
                "command too large to inspect ({size} chars > {CMD_MAX}) — nothing in it was evaluated"
            ),
            "oversize",
            Some(SPLIT_ROUTE),
        ));
    }
    let skeleton = match inert::skeleton(cmd, rules)? {
        Ok(skeleton) => skeleton,
        Err(message) => return Ok(block(message, "oversize", Some(SPLIT_ROUTE))),
    };
    // The PII-egress lane runs before the fast path, as in the script.
    match pii_bash::lane(cmd, &skeleton, rules, locale, probe) {
        Some(Lane::Pass) => {}
        Some(Lane::Deny(code)) => return Ok(Outcome::PiiEgress { code }),
        None => return Err(pii_bash::UNMEASURED.to_owned()),
    }
    let mut copy_only = false;
    if size <= FAST_MAX {
        let fast: String = cmd
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | '\\' | '\n'))
            .collect();
        let tokens = [
            "commit", "push", "rm", "sed", "tee", "/dev/", ">", ":(", "reset", "clean", "restore",
            "checkout",
        ];
        let searched = fast.contains("grep") || fast.contains("rg ") || fast.ends_with("rg");
        if !tokens.iter().any(|token| fast.contains(token)) && !searched {
            let copies = ["cp", "mv", "install", "ln"]
                .iter()
                .any(|verb| verb_then_space(&fast, verb, locale));
            if !pi_candidate(&fast, rendered, engine, locale) {
                if copies {
                    copy_only = true;
                } else {
                    return Ok(Outcome::Skip {
                        reason: "no rule token in the command",
                    });
                }
            }
        }
    }
    // Each pattern compiles on first use, past the fast path and only when a rule reads it:
    // building them is most of a short command's cost. They are static, so the only error is an
    // invalid pattern, which no input can trigger and `every_pattern_compiles` rules out.
    let patterns = Patterns::get(locale);
    let live = inert::live(cmd, &skeleton, rules)?;
    let scan = inert::scan(&live, rules)?;
    let segments = inert::segments(&scan, rules)?;
    let unquoted = segments
        .iter()
        .map(|s| rules.remove_quotes(s))
        .collect::<Result<Vec<String>, String>>()?;
    // Literal prefilters. Each one below names the literal EVERY pattern of its rule needs in the
    // very text that rule reads, so a text without it cannot match and the rule is skipped with
    // the answer the full evaluation gives (no match). Patterns are case-sensitive unless the
    // helper is `*_ci`; there a non-ASCII text is never skipped (Unicode folds such as U+017F
    // for `s`).
    let scan_has_redirect = scan.contains('>');

    // 1. Skipping hooks/gates. `--no-verify` is literal in `no_verify`; `no_verify_short` needs
    // `commit` or `push` after `git`.
    if (any_contains(&segments, "--no-verify") && any(&segments, patterns.no_verify()?))
        || ((any_contains(&unquoted, "commit") || any_contains(&unquoted, "push"))
            && any(&unquoted, patterns.no_verify_short()?))
    {
        return Ok(block(
            "git commit/push with --no-verify (skipping hooks/gates)",
            "no-verify",
            Some("commit without --no-verify and fix what the hook reports."),
        ));
    }
    // 1b. The progress ratchet on a commit that does not provably land in another repository,
    // measured from the tree being committed. `commit` is literal in the pattern.
    if rendered.progress_lane == "1"
        && any_contains(&segments, "commit")
        && any(&segments, patterns.commit()?)
    {
        let facts = Facts::new(host, repo, locale, patterns.trigger()?);
        if !facts.foreign(cmd)? {
            let root = facts.worktree(cmd);
            let dir = match (root.as_str(), project.get()) {
                ("", "") => ".",
                ("", project) => project,
                (root, _) => root,
            };
            if !repo.is_dir(dir) {
                return Err(format!("progress lane cannot enter {dir}"));
            }
            let cap = rendered
                .progress_cap
                .as_deref()
                .ok_or("progress lane enabled without the progress-ratchet partial")?;
            if let Some(stderr) = ratchet::lane(dir, cap, repo)? {
                return Ok(Outcome::Ratchet { stderr });
            }
        }
    }
    // 2. Force-push to the base branch; the three checks read the push segments as one text.
    // `push` is literal in `push_segment`.
    let pushes: Vec<String> = if any_contains(&segments, "push") {
        let push_segment = patterns.push_segment()?;
        segments
            .iter()
            .filter(|s| push_segment.is_match(s))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    if !pushes.is_empty()
        && any(&pushes, patterns.push_force()?)
        && !pushes.iter().any(|s| s.contains("force-with-lease"))
    {
        // `${base}` is spliced into the ERE. A base that is not a valid ERE makes grep fail,
        // which the `&&` chain reads as no match (BSD grep; the corpus was captured there).
        if let Ok(base) = locale.ere(&format!(
            r"(^|[[:space:]+/]){}([[:space:])&]|$)",
            rendered.base
        )) && any(&pushes, &base)
        {
            return Ok(block(
                format!("force-push to the base branch '{}'", rendered.base),
                "force-push-base",
                Some("push a feature branch, or use --force-with-lease on it."),
            ));
        }
    }
    // 2b. A plain push landing on `main`, or on the base from it, as rule 2b of the shell: a refspec
    // destination `main`, or no refspec / `HEAD` while the current branch is `main` or the base.
    // An explicit refspec to the base from another branch, force-with-lease, `-o` values and
    // push.default=upstream are not covered and fall to the permission prompt.
    if !pushes.is_empty() {
        let push_segment = patterns.push_segment()?;
        for seg in pushes.iter().filter(|s| !s.contains("force-with-lease")) {
            let start = push_segment.find(seg).map_or(0, |m| m.end());
            let rest: String = seg[start..]
                .chars()
                .filter(|c| *c != '"' && *c != '\'')
                .collect();
            let (mut pos, mut refs, mut head, mut hit) = (0usize, 0usize, false, false);
            for word in rest.split_whitespace().filter(|w| !w.starts_with('-')) {
                pos += 1;
                if pos < 2 {
                    continue;
                }
                refs += 1;
                let dst = word.strip_prefix('+').unwrap_or(word);
                let dst = dst.rsplit(':').next().unwrap_or(dst);
                let dst = dst.strip_prefix("refs/heads/").unwrap_or(dst);
                if dst == "HEAD" {
                    head = true;
                } else if dst == "main" {
                    hit = true;
                }
            }
            if !hit && (refs == 0 || head) {
                let facts = Facts::new(host, repo, locale, patterns.trigger()?);
                let root = facts.worktree(cmd);
                hit = !root.is_empty()
                    && current_branch(&root).is_some_and(|b| b == rendered.base || b == "main");
            }
            if hit {
                return Ok(block(
                    format!("push to the base branch '{}'", rendered.base),
                    "push-base",
                    Some("push the work branch; the base only receives merges."),
                ));
            }
        }
    }
    // 3. Recursive rm, flags normalized and `git rm --cached` exempted. Every rm pattern (rules
    // 3, 3b) needs the literal `rm` in its segment, and none of the rewrites can add one to a
    // segment that lacks it (`--recursive`, `--force` and `--dir` become `-r`, `-f`, `-d`; the
    // `git rm` rewrite already needs `rm`), so segments without `rm` are never read.
    let rm_segments: Vec<String> = segments
        .iter()
        .filter(|segment| segment.contains("rm"))
        .map(|segment| {
            let mut s = segment.clone();
            if s.contains("--recursive") {
                s = patterns
                    .recursive()?
                    .replace_all(&s, "${1}-r${2}")
                    .into_owned();
            }
            if s.contains("--force") {
                s = patterns.force()?.replace_all(&s, "${1}-f${2}").into_owned();
            }
            if s.contains("--dir") {
                s = patterns.dir()?.replace_all(&s, "${1}-d${2}").into_owned();
            }
            if s.contains("--cached") {
                s = patterns
                    .git_rm_cached()?
                    .replace_all(&s, "${1}git${2}git-rm${4}")
                    .into_owned();
            }
            Ok(s)
        })
        .collect::<Result<_, String>>()?;
    // `rm_root` needs `/`, `~` or a drive colon (every alternative holds one); `rm_var` and
    // `rm_var_post` need `$`.
    if any_contains_any(&rm_segments, &['/', '~', ':']) && any(&rm_segments, patterns.rm_root()?) {
        return Ok(block(
            "recursive rm over root / home / system / scratch root",
            "rm-root",
            None,
        ));
    }
    if any_contains(&rm_segments, "$")
        && (any(&rm_segments, patterns.rm_var()?) || any(&rm_segments, patterns.rm_var_post()?))
    {
        return Ok(block(
            "recursive rm over a variable",
            "rm-var",
            Some(
                "the variable cannot be inspected; resolve it first and re-issue the delete as 'rm -rf <absolute path>' with the literal absolute path — the host then asks the user to confirm that exact command.",
            ),
        ));
    }
    // 3b. `--no-preserve-root` in an rm segment: the literal is in the pattern, and `rm` too.
    if any_contains(&segments, "--no-preserve-root") && any(&segments, patterns.no_preserve_root()?)
    {
        return Ok(block(
            "rm --no-preserve-root (disarms rm's own root protection)",
            "no-preserve-root",
            None,
        ));
    }
    // 4-5. Fork bomb and raw block-device writes read `live`. The fork bomb needs `:()` whole
    // (the whitespace classes sit after it); both block-device forms end in `/dev/`.
    if live.contains(":()") && any_line(&live, patterns.fork_bomb()?) {
        return Ok(block("fork bomb", "fork-bomb", None));
    }
    if live.contains("/dev/") && any_line(&live, patterns.block_device()?) {
        return Ok(block(
            "direct write to a block device",
            "block-device",
            None,
        ));
    }
    // 6. Shell rewrites of a bare or `./`-relative managed path. `scan` keeps `>|` whole.
    // The redirect needs `>`; the sed and tee patterns start with their (case-insensitive) word.
    let managed = patterns.managed(engine);
    let has_sed = any_contains_ci(&segments, "sed");
    let has_tee = any_contains_ci(&segments, "tee");
    if (scan_has_redirect && any_line(&scan, managed.redirect()?))
        || (has_sed && any(&segments, managed.sed()?))
        || (has_tee && any(&segments, managed.tee()?))
    {
        return Ok(block(MANAGED_REWRITE, "managed-rewrite", None));
    }
    // 6a. A quote spliced into the redirect target.
    if scan_has_redirect && managed.spliced(&scan)? {
        return Ok(block(MANAGED_REWRITE, "managed-rewrite", None));
    }
    // 6b. The same targets spelled with this project's absolute prefix, literal or unresolved:
    // the same `>` and `tee` literals, so the project directory is read only when one is there.
    if (scan_has_redirect || has_tee) && !project.get().is_empty() {
        let project = project.get();
        let project = project.strip_suffix('/').unwrap_or(project);
        let unresolved = if engine == Engine::Codex {
            r"\$\(git rev-parse --show-toplevel\)"
        } else {
            // `$PWD`, `${PWD}` and `$(pwd)` (`scan` has turned its `(` into a blank).
            r"\$\{?(CLAUDE_PROJECT_DIR|PWD)\}?|\$(\(|[[:space:]])pwd\)"
        };
        let absolute = format!(
            r#"["']?({}|{unresolved})["']?/{}["']?"#,
            project_spellings(project)
                .iter()
                .map(|form| regex::escape(form))
                .collect::<Vec<_>>()
                .join("|"),
            managed_path(engine == Engine::Pi)
        );
        let compile = |pattern: String| {
            locale
                .ere(&pattern)
                .map_err(|e| format!("guard-destructive pattern: {e}"))
        };
        // A Windows project: fold its path spellings in the ORIGINAL text and rebuild the scan and
        // the segments from it, as the shell does (`live_6b`). A Unix project is matched as it is.
        let windows_project = project_spellings(project).len() > 1;
        let folded_scan;
        let folded_segments;
        let (scan_6b, segments_6b): (&str, &[String]) = if windows_project {
            folded_scan = inert::scan(&fold_windows_spellings(&live), rules)?;
            folded_segments = inert::segments(&folded_scan, rules)?;
            (&folded_scan, &folded_segments)
        } else {
            (&scan, &segments)
        };
        if scan_has_redirect {
            let redirect = compile(format!(
                r"(?i)(^|[^>])>(\||&)?[[:space:]]*{absolute}{MANAGED_END}"
            ))?;
            if any_line(scan_6b, &redirect) {
                return Ok(block(MANAGED_REWRITE, "managed-rewrite", None));
            }
        }
        if has_tee {
            let tee = compile(format!(
                r"(?i)(^|[[:space:]])tee[[:space:]]+([^-][^[:space:]]*[[:space:]]+)*(--[[:space:]]+)?{absolute}{MANAGED_END}"
            ))?;
            if any(segments_6b, &tee) {
                return Ok(block(MANAGED_REWRITE, "managed-rewrite", None));
            }
        }
    }
    // 6d. Copy/move/install/link onto exact render-owned paths. The walk reads `live`. Only when
    // it cannot parse the quoting (an apostrophe in an inert heredoc body that `live` holds
    // because of a `$(`) and nothing runs (the tell: no body is what an interpreter executes) does
    // it retry once on the skeleton, bodies elided; that verdict replaces the first (#2009). The
    // retry also runs when an interpreter heredoc qualifies as body-free (0081): the extents of
    // its bodies are confirmed by a second read and no shell, copy verb or `$` is in play.
    // What is left unreadable and has a heredoc goes to `heredoc_copy`: it passes when it names no
    // owned path and no body holds a copy verb.
    if rendered.owned_paths != "-" && copy_dest_possible(&live) {
        let inputs = Inputs {
            root: project.get(),
            cwd: &host.cwd,
            pwd: &host.pwd,
            owned: &rendered.owned_paths,
            windows_host: navori_core::platform::host::is_windows(),
        };
        let mut verdict = copy_dest::verdict(&live, &inputs);
        if verdict == CopyDest::Unparsed && live != skeleton {
            let retry = if inert::executes(&skeleton, rules)? {
                inert::body_free_guard(cmd, &skeleton, rules)?
            } else {
                Some(skeleton.clone())
            };
            if let Some(text) = retry {
                verdict = copy_dest::verdict(&text, &inputs);
            }
        }
        // Still unreadable: a heredoc that names nothing owned and copies nothing is data.
        if verdict == CopyDest::Unparsed {
            verdict = heredoc_copy::verdict(cmd, rules, &inputs)?;
        }
        match verdict {
            CopyDest::Safe => {}
            // Same verdict and reason, honest message and route: the quoting was unreadable.
            CopyDest::Unparsed => {
                return Ok(block(
                    UNPARSED_QUOTING,
                    "managed-rewrite",
                    Some(UNPARSED_ROUTE),
                ));
            }
            CopyDest::ManagedRewrite => {
                return Ok(block(
                    MANAGED_REWRITE,
                    "managed-rewrite",
                    Some("navori render --apply"),
                ));
            }
        }
    }
    // 6c. The Pi arm.
    let mut ask = None;
    if engine == Engine::Pi {
        match pi::evaluate(&segments, &scan, &rendered.pi_rules, &patterns.pi)? {
            pi::Verdict::Block {
                message,
                reason,
                route,
            } => return Ok(block(message, reason, route)),
            pi::Verdict::Pass(found) => ask = found,
        }
    }
    // 7. Whole-tree discards, decided by the target repository's state. A candidate matches
    // `reset|checkout|restore|clean` in a segment once quotes and `)` are dropped (the walk only
    // peels or trims that text), so without one of the words no segment is a candidate.
    if discard_possible(&scan) {
        let split = inert::split(&scan);
        if let Some(found) = discard::evaluate(&split, patterns.discard()?, host, repo, locale) {
            return Ok(block(found.message, found.reason, Some(found.route)));
        }
    }
    Ok(Outcome::Allow { copy_only, ask })
}

/// The text of a Windows project's rule 6b with its path spellings folded: a run of backslashes
/// before another character becomes `/`, the `//?/` verbatim prefix is dropped, runs of `/` collapse
/// and `/./` is removed (the sed of `live_6b`). A trailing backslash (a line continuation) stays.
fn fold_windows_spellings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let mut run = 1;
            while chars.peek() == Some(&'\\') {
                chars.next();
                run += 1;
            }
            // A run before another character is a separator; at the end of a line (sed works
            // line by line) it stays as it is.
            match chars.peek() {
                Some(next) if *next != '\n' => out.push('/'),
                _ => out.push_str(&"\\".repeat(run)),
            }
        } else {
            out.push(c);
        }
    }
    let out = out.replace("//?/", "");
    let mut out = out;
    loop {
        let mut next = String::with_capacity(out.len());
        let mut previous_slash = false;
        for c in out.chars() {
            if c == '/' && previous_slash {
                continue;
            }
            previous_slash = c == '/';
            next.push(c);
        }
        let next = next.replace("/./", "/");
        if next == out {
            return out;
        }
        out = next;
    }
}

/// The ways a shell can spell the project directory (A10). A Unix path has one. A Windows drive
/// path also reads `C:/x` and, under Git Bash, `/c/x`; every spelling must be caught alike, so the
/// guard decides the same whichever one a command uses.
fn project_spellings(project: &str) -> Vec<String> {
    use navori_core::platform::paths::{from_msys, windows_key};
    let slashed = windows_key(project);
    let drive = if let Some(drive) = from_msys(project) {
        Some(drive)
    } else if slashed.as_bytes().get(1) == Some(&b':') && slashed.as_bytes().get(2) == Some(&b'/') {
        Some(slashed.clone())
    } else {
        None
    };
    let Some(drive) = drive else {
        return vec![project.to_owned()];
    };
    let letter = drive[..1].to_ascii_lowercase();
    let msys = format!("/{letter}{}", &drive[2..]);
    let mut forms = vec![project.to_owned()];
    for form in [drive, slashed, msys] {
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_parity_the_project_has_one_spelling_on_unix_and_three_on_a_drive() {
        assert_eq!(project_spellings("/proj"), ["/proj"]);
        for root in [r"C:\proj", "C:/proj", "/c/proj"] {
            let forms = project_spellings(root);
            for expected in ["C:/proj", "/c/proj"] {
                assert!(forms.iter().any(|f| f == expected), "{root}: {forms:?}");
            }
            assert_eq!(forms[0], root);
        }
    }

    /// A10 (rule 6b): the shell computes the same set of project spellings as `project_spellings`,
    /// by running the real lines of the hook that build `cpd_literal`.
    #[cfg(unix)]
    #[test]
    fn deny_parity_6b_spellings_match_the_shell_for_every_path_form() {
        let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/guard-destructive.sh");
        let source = std::fs::read_to_string(asset).unwrap_or_default();
        let lines: Vec<&str> = source.lines().collect();
        let Some(start) = lines
            .iter()
            .position(|l| l.trim_start().starts_with("cpd_base="))
        else {
            panic!("cpd_base= not found in the hook");
        };
        let Some(end) = lines
            .iter()
            .position(|l| l.trim_start().starts_with("cpd_literal="))
        else {
            panic!("cpd_literal= not found in the hook");
        };
        let snippet = lines[start..=end].join("\n");
        for root in [
            "/proj",
            "/proj/",
            r"C:\proj",
            "C:/proj",
            "/c/proj",
            "/c",
            r"\\?\C:\proj",
            "/home/me/app",
        ] {
            let script = format!("{snippet}\nprintf '%s' \"$cpd_literal\"");
            let output = std::process::Command::new("bash")
                .args(["-c", &script, "bash"])
                .env("nv_project_dir", root)
                .output();
            let Ok(output) = output else {
                panic!("bash runs");
            };
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            // `\X` escapes the shell added: drop them to compare the spellings themselves.
            let mut shell: Vec<String> = text
                .split('|')
                .map(|form| {
                    let mut plain = String::new();
                    let mut chars = form.chars();
                    while let Some(c) = chars.next() {
                        if c == '\\' {
                            if let Some(next) = chars.next() {
                                plain.push(next);
                            }
                        } else {
                            plain.push(c);
                        }
                    }
                    plain
                })
                .collect();
            let mut rust = project_spellings(root.strip_suffix('/').unwrap_or(root));
            shell.sort();
            rust.sort();
            assert_eq!(shell, rust, "{root}");
        }
    }

    /// A10 (rule 6b): the sed that folds Windows spellings in the shell gives the same text as
    /// `fold_windows_spellings`, by running the real `scan_6b=` line of the hook.
    #[cfg(unix)]
    #[test]
    fn deny_parity_6b_fold_matches_the_shell_sed() {
        let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/guard-destructive.sh");
        let source = std::fs::read_to_string(asset).unwrap_or_default();
        let Some(line) = source
            .lines()
            .find(|l| l.trim_start().starts_with("live_6b=$(printf"))
        else {
            panic!("live_6b line not found in the hook");
        };
        let script = format!(
            "live=\"$NV_IN\"\n{}\nprintf '%s' \"$live_6b\"",
            line.trim_start()
        );
        for input in [
            r"echo x > 'C:\proj\CLAUDE.md'",
            r"echo x > C:\\proj\\CLAUDE.md",
            "echo x \\\necho y > C:/proj/CLAUDE.md",
            "echo x \\\\\ngrep a b",
            "echo x > //?/C:/proj/CLAUDE.md",
            "echo x > /c/proj//CLAUDE.md",
            "echo x > /c/proj/./CLAUDE.md",
            "echo x > /c/proj/././a//b/./CLAUDE.md",
            "echo x > /plain/path/CLAUDE.md",
        ] {
            let Ok(output) = std::process::Command::new("bash")
                .args(["-c", &script])
                .env("NV_IN", input)
                .output()
            else {
                panic!("bash runs");
            };
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                fold_windows_spellings(input),
                "{input}"
            );
        }
    }

    /// A10: the `rm` root pattern of the shell hook and its Rust twin decide alike on drive roots
    /// (`C:`, `C:/`, `C:\\`, `/c`, `/c/Windows`), on Unix roots and on harmless targets.
    #[cfg(unix)]
    #[test]
    fn deny_parity_rm_root_matches_the_shell_pattern_on_drive_forms() {
        let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/core/core-assets/hooks/guard-destructive.sh");
        let source = std::fs::read_to_string(asset).unwrap_or_default();
        let assignments: Vec<&str> = source
            .lines()
            .filter(|l| {
                [
                    "rm_arg=",
                    "rm_kill=",
                    "rm_run=",
                    "rm_quote=",
                    "rm_home=",
                    "rm_root=",
                    "rm_drive=",
                    "rm_tmp=",
                    "rm_end=",
                ]
                .iter()
                .any(|name| l.starts_with(name))
            })
            .collect();
        assert_eq!(assignments.len(), 9, "{assignments:?}");
        let cases = [
            ("rm -rf /", true),
            ("rm -rf /usr", true),
            ("rm -rf C:", true),
            ("rm -rf C:/", true),
            ("rm -rf 'C:\\'", true),
            ("rm -rf /c", true),
            ("rm -rf /c/", true),
            ("rm -rf /c/*", true),
            ("rm -rf C:/Windows", true),
            ("rm -rf /c/Windows/System32", true),
            ("rm -rf /d/Users/me", true),
            ("rm -rf C:/proj/build", false),
            ("rm -rf /c/proj/build", false),
            ("rm -rf node_modules", false),
            ("rm -rf ./dist", false),
            ("rm -f C:/proj/a.txt", false),
        ];
        let patterns = Patterns::get(Locale::Utf8);
        let Ok(rust) = patterns.rm_root() else {
            panic!("rm_root compiles");
        };
        for (command, expected) in cases {
            let script = format!(
                "{}\nprintf '%s' \"$1\" | grep -qE \"${{rm_run}}${{rm_quote}}((${{rm_home}}|${{rm_root}}|${{rm_drive}}|${{rm_tmp}})${{rm_end}})\"",
                assignments.join("\n")
            );
            let shell = std::process::Command::new("bash")
                .args(["-c", &script, "bash", command])
                .status()
                .is_ok_and(|s| s.success());
            let ours = any(&[command.to_owned()], rust);
            assert_eq!(shell, expected, "shell: {command}");
            assert_eq!(ours, expected, "rust: {command}");
        }
    }

    /// Patterns compile on first use, so nothing at runtime proves they are all valid: this does.
    #[test]
    fn every_pattern_compiles() {
        for locale in [Locale::Utf8, Locale::GnuUtf8, Locale::C] {
            let p = Patterns::get(locale);
            let regexes = [
                p.no_verify(),
                p.no_verify_short(),
                p.commit(),
                p.push_segment(),
                p.push_force(),
                p.recursive(),
                p.force(),
                p.dir(),
                p.git_rm_cached(),
                p.rm_root(),
                p.rm_var(),
                p.rm_var_post(),
                p.no_preserve_root(),
                p.fork_bomb(),
                p.block_device(),
                p.discard(),
                p.trigger(),
            ];
            for (i, regex) in regexes.iter().enumerate() {
                assert!(
                    regex.is_ok(),
                    "{locale:?} regex #{i}: {:?}",
                    regex.as_ref().err()
                );
            }
            for managed in [&p.managed, &p.managed_pi] {
                for regex in [managed.redirect(), managed.sed(), managed.tee()] {
                    assert!(regex.is_ok(), "{locale:?} managed: {:?}", regex.err());
                }
            }
            assert_eq!(p.pi.compile_all(), Ok(()), "{locale:?} pi");
        }
    }

    /// The case-insensitive prefilter finds every character the engine folds onto a letter of its
    /// literals: no character of Unicode may match `(?i)` letter yet be missed by the search.
    #[test]
    fn every_folded_letter_is_found() -> Result<(), regex::Error> {
        for letter in ['s', 'e', 'd', 't', 'p', 'i', 'k'] {
            let re = Regex::new(&format!("(?i)^{letter}$"))?;
            for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
                let text = c.to_string();
                if re.is_match(&text) {
                    assert!(
                        may_contain_ci(&text, &letter.to_string()),
                        "U+{:04X} folds onto {letter}",
                        u32::from(c)
                    );
                }
            }
        }
        Ok(())
    }

    /// A broken inert pattern must block, never allow: the seam carries the broken rules in.
    #[test]
    fn broken_inert_rules_fail_closed() {
        let rendered = Rendered {
            base: "main".to_owned(),
            pi_rules: "-".to_owned(),
            owned_paths: "-".to_owned(),
            progress_lane: "0".to_owned(),
            progress_cap: None,
            search_lane: false,
        };
        for locale in [Locale::Utf8, Locale::GnuUtf8, Locale::C] {
            let rules = Rules::broken(locale);
            // A non-empty command: an empty one returns before the rules are touched.
            let outcome = evaluate(
                "git push --force origin main",
                &rendered,
                Engine::Claude,
                &Host::default(),
                &Project::fixed(""),
                &crate::shell::repo::System,
                &rules,
                &crate::shell::pii_egress::NullProbe,
            );
            assert!(outcome.is_err(), "{locale:?}: {outcome:?}");
        }
    }
}
