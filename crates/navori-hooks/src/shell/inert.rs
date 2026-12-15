//! Literal transforms of `_partials/inert-skeleton.sh`: skeleton, live text, scan and segments.
//!
//! These are the partial's conservative text rules, not a shell parser. Quote matching and
//! separator splitting preserve the partial's documented limitations. sed and grep read one
//! line at a time, so every pattern here is applied per line.

use std::sync::{LazyLock, OnceLock};

use regex::Regex;

use super::Locale;

/// Total bytes the partial inspects (`CMD_MAX`).
pub const CMD_MAX: usize = 131_072;
const LINE_MAX: usize = 4096;
const HEREDOC_PROBE_MAX: usize = 64;

/// One lazily compiled pattern: built on first use, the outcome kept for the process.
type Lazy = OnceLock<Result<Regex, String>>;

/// Compile-on-demand cells, one per pattern of the partial.
#[derive(Default)]
struct Cells {
    single: Lazy,
    double: Lazy,
    quoted_single_delimiter: Lazy,
    quoted_double_delimiter: Lazy,
    escaped_delimiter: Lazy,
    opener: Lazy,
    script: Lazy,
    flags: Lazy,
    command: Lazy,
    backslash: Lazy,
    wrappers: Lazy,
    unquote_single: Lazy,
    unquote_double: Lazy,
    execution: Lazy,
    execution_shell: Lazy,
    assignment: Lazy,
}

/// The execution tell for a given runner alternation (`|`-joined words).
macro_rules! execution {
    ($runners:literal) => {
        concat!(
            r"(?m)(^|[;&|])[[:space:]]*((!|if|while|until|then|do|else|elif)[[:space:]]+)*",
            r"([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*",
            r"((sudo|doas|env|command|nohup|timeout|time|nice|ionice|stdbuf|setsid)",
            r"([[:space:]]+(-[^[:space:]]+([[:space:]]+[^-[:space:]][^[:space:]]*)?|[A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*|[0-9][^[:space:]]*))*[[:space:]]+)*",
            r"((",
            $runners,
            r")([[:space:]]|$)|\.[[:space:]]|[.~]?/|\$[A-Za-z_])"
        )
    };
}

const EXECUTION: &str = execution!(
    "bash|sh|zsh|ksh|dash|ash|fish|tcsh|csh|source|eval|exec|xargs|python[0-9.]*|node|deno|bun|perl|ruby|osascript|__navori_subst__"
);

/// [`EXECUTION`] limited to what runs TEXT as shell: [`body_free`] trusts a body no shell reads.
const EXECUTION_SHELL: &str =
    execution!("bash|sh|zsh|ksh|dash|ash|fish|tcsh|csh|source|eval|exec|xargs|__navori_subst__");

/// Kept-text ceiling of the [`body_free`] scanner (bytes), same as the partial's.
const BODY_FREE_SCAN_MAX: usize = 8192;

/// Words that, anywhere in the command, make [`body_free`] refuse: a shell or a shell loader.
/// Process-spawning API names count too: an interpreter that runs a file an inert body wrote.
const SHELL_WORDS: [&str; 22] = [
    "sh",
    "bash",
    "zsh",
    "ksh",
    "dash",
    "ash",
    "fish",
    "csh",
    "tcsh",
    "eval",
    "source",
    "exec",
    "xargs",
    "system",
    "popen",
    "Popen",
    "execSync",
    "spawnSync",
    "spawn",
    "execFileSync",
    "child_process",
    "subprocess",
];

/// Words that, in an inert body, make [`body_free_guard`] refuse: a copy verb (or `git`); the
/// shell set is checked too. Pure wrappers are left out: they copy nothing without a verb or a
/// `$` indirection, and prose words like "command" or "time" would only add false refusals.
const BODY_WORDS: [&str; 8] = ["cp", "mv", "install", "ln", "rsync", "dd", "tee", "git"];

/// The partial's patterns for one locale, each compiled on first use: a short command that
/// never reaches a rule (no `<<`, cut by the fast path) pays for none of them. They are static,
/// so the only error is an invalid pattern, a build defect `every_inert_pattern_compiles` rules
/// out, never an input-dependent failure.
pub struct Rules {
    cells: Cells,
    /// Locale whose space class these patterns use.
    pub locale: Locale,
}

impl Rules {
    /// Rules for `locale`, one per process; nothing is compiled until a pattern is used.
    #[must_use]
    pub fn get(locale: Locale) -> &'static Self {
        static UTF8: LazyLock<Rules> = LazyLock::new(|| Rules::new(Locale::Utf8));
        static GNU_UTF8: LazyLock<Rules> = LazyLock::new(|| Rules::new(Locale::GnuUtf8));
        static C: LazyLock<Rules> = LazyLock::new(|| Rules::new(Locale::C));
        match locale {
            Locale::Utf8 => &UTF8,
            Locale::GnuUtf8 => &GNU_UTF8,
            Locale::C => &C,
        }
    }

    fn new(locale: Locale) -> Self {
        Self {
            cells: Cells::default(),
            locale,
        }
    }

    /// Rules whose every pattern failed to compile: the build defect
    /// `every_inert_pattern_compiles` rules out, for the callers' fail-closed branches.
    #[cfg(test)]
    pub(crate) fn broken(locale: Locale) -> Self {
        let rules = Self::new(locale);
        let c = &rules.cells;
        for cell in [
            &c.single,
            &c.double,
            &c.quoted_single_delimiter,
            &c.quoted_double_delimiter,
            &c.escaped_delimiter,
            &c.opener,
            &c.script,
            &c.flags,
            &c.command,
            &c.backslash,
            &c.wrappers,
            &c.unquote_single,
            &c.unquote_double,
            &c.execution,
            &c.execution_shell,
            &c.assignment,
        ] {
            let _ = cell.set(Err("inert policy pattern: broken for a test".to_owned()));
        }
        rules
    }

    /// Literal ERE equivalent of `pattern`, compiled once; newline exclusions model sed's
    /// line-by-line input.
    fn re<'a>(&self, cell: &'a Lazy, pattern: &str) -> Result<&'a Regex, String> {
        cell.get_or_init(|| {
            self.locale
                .ere(pattern)
                .map_err(|e| format!("inert policy pattern: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn single(&self) -> Result<&Regex, String> {
        self.re(&self.cells.single, r"'[^'\n]*'")
    }

    fn double(&self) -> Result<&Regex, String> {
        self.re(&self.cells.double, r#""[^"\n]*""#)
    }

    fn quoted_single_delimiter(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.quoted_single_delimiter,
            r"<<(-?)[[:space:]]*'([A-Za-z_][A-Za-z0-9_]*)'",
        )
    }

    fn quoted_double_delimiter(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.quoted_double_delimiter,
            r#"<<(-?)[[:space:]]*"([A-Za-z_][A-Za-z0-9_]*)""#,
        )
    }

    fn escaped_delimiter(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.escaped_delimiter,
            r"<<(-?)[[:space:]]*\\([A-Za-z_][A-Za-z0-9_]*)",
        )
    }

    fn opener(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.opener,
            r"^[^<]*<<-?[[:space:]]*(@navoriQ@)?([A-Za-z_][A-Za-z0-9_]*)",
        )
    }

    fn script(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.script,
            r#"(?i)\.(sh|bash|zsh|ksh|fish|py|rb|pl|js|jsx|mjs|cjs|ts|tsx|command|bat|ps1|scpt)([[:space:]]|["'`]|$)"#,
        )
    }

    fn flags(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.flags,
            r#"(?m)(^|[[:space:]])(-m|--message|--body|--title|--description|--notes)([[:space:]]+|=)('[^'\n]*'|"[^"\n]*")"#,
        )
    }

    fn command(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.command,
            r"(?m)(^|[;&|]|[[:space:]])command[[:space:]]+",
        )
    }

    fn backslash(&self) -> Result<&Regex, String> {
        self.re(&self.cells.backslash, r"\\([A-Za-z])")
    }

    fn wrappers(&self) -> Result<&Regex, String> {
        self.re(&self.cells.wrappers, r"[(){}]")
    }

    fn unquote_single(&self) -> Result<&Regex, String> {
        self.re(&self.cells.unquote_single, r"'([^'\n]*)'")
    }

    fn unquote_double(&self) -> Result<&Regex, String> {
        self.re(&self.cells.unquote_double, r#""([^"\n]*)""#)
    }

    fn execution(&self) -> Result<&Regex, String> {
        self.re(&self.cells.execution, EXECUTION)
    }

    fn execution_shell(&self) -> Result<&Regex, String> {
        self.re(&self.cells.execution_shell, EXECUTION_SHELL)
    }

    fn assignment(&self) -> Result<&Regex, String> {
        self.re(
            &self.cells.assignment,
            r"^[A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*([[:space:]]+|$)",
        )
    }

    /// Drop single- then double-quoted spans, as `sed -E "s/'[^']*'//g" -e 's/"[^"]*"//g'`.
    ///
    /// # Errors
    /// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
    pub fn remove_quotes(&self, text: &str) -> Result<String, String> {
        let single = self.single()?;
        Ok(self
            .double()?
            .replace_all(&single.replace_all(text, ""), "")
            .into_owned())
    }
}

/// sed processes independent lines; an ERE whitespace class cannot consume the next line.
#[must_use]
pub fn sed(re: &Regex, text: &str, replacement: &str) -> String {
    text.split('\n')
        .map(|line| re.replace_all(line, replacement))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `navori_inert_skeleton`: keep only live heredoc lines, with the partial's bounded-work
/// ceilings. The inner `Err` carries the `block` message of a ceiling (audit reason
/// `oversize`); the outer one an invalid pattern (a build defect, see [`Rules`]).
///
/// # Errors
/// Returns the message of an invalid pattern.
pub fn skeleton(cmd: &str, rules: &Rules) -> Result<Result<String, String>, String> {
    if !cmd.contains("<<") {
        return Ok(Ok(format!("{cmd}\n")));
    }
    let mut kept = Vec::new();
    let mut delimiter = String::new();
    let mut inert = false;
    let mut expand = false;
    let mut probes = 0;
    // A here-string appends a newline; split includes the final empty line if cmd already ended
    // in one, just as read does. No extra final empty line is added for a non-newline suffix.
    for (index, line) in cmd.split('\n').enumerate() {
        if index >= LINE_MAX {
            return Ok(Err(format!(
                "too many lines to inspect (> {LINE_MAX}) — nothing in it was evaluated"
            )));
        }
        if !delimiter.is_empty() {
            if line.trim_matches(|c| rules.locale.whitespace(c)) == delimiter {
                delimiter.clear();
            } else if !inert || (expand && (line.contains("$(") || line.contains('`'))) {
                kept.push(line);
            }
            continue;
        }
        kept.push(line);
        if !line.contains("<<") {
            continue;
        }
        probes += 1;
        if probes > HEREDOC_PROBE_MAX {
            return Ok(Err(format!(
                "too many heredoc openers to inspect (> {HEREDOC_PROBE_MAX}) — nothing in it was evaluated"
            )));
        }
        let probe = rules
            .quoted_single_delimiter()?
            .replace_all(line, "<<${1}@navoriQ@${2}");
        let probe = rules
            .quoted_double_delimiter()?
            .replace_all(&probe, "<<${1}@navoriQ@${2}");
        let probe = rules
            .escaped_delimiter()?
            .replace_all(&probe, "<<${1}@navoriQ@${2}");
        let probe = rules.remove_quotes(&probe)?.replace("<<<", " ");
        if probe.contains(['\'', '"']) {
            continue;
        }
        if let Some(caps) = rules.opener()?.captures(&probe) {
            delimiter = caps.get(2).map_or("", |m| m.as_str()).to_owned();
            inert = !rules.script()?.is_match(line);
            expand = caps.get(1).is_none();
        }
    }
    Ok(Ok(format!("{}\n", kept.join("\n").trim_end_matches('\n'))))
}

fn has_expansion(text: &str, rules: &Rules) -> Result<bool, String> {
    let unquoted = rules.single()?.replace_all(text, "");
    Ok(unquoted.contains("$(")
        || unquoted.contains('`')
        || rules
            .double()?
            .find_iter(text)
            .any(|m| m.as_str().contains("$(") || m.as_str().contains('`')))
}

/// `navori_inert_live`: the elided skeleton, or the whole command when anything in it can run
/// what was written (a substitution, or a segment starting with an interpreter or a path).
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn live(cmd: &str, skeleton: &str, rules: &Rules) -> Result<String, String> {
    let whole = has_expansion(skeleton, rules)?;
    let elided = sed(rules.flags()?, skeleton, "${1}${2} ''");
    Ok(if whole || tell(&elided, rules, false)? {
        cmd.to_owned()
    } else {
        elided
    })
}

/// The execution tell of [`live`] alone, on the skeleton with flag values elided: whether a
/// segment starts with an interpreter, a path, a variable or a substitution, i.e. runs what a
/// heredoc body or a script wrote. Rule 6d retries on the skeleton only when this is false
/// (#2009): a body fed to `bash` must stay visible to it.
///
/// A substitution where the command goes runs whatever it prints, so `$(`, `${` and a backtick
/// become a marker word plus a space, and the marker is an interpreter of [`EXECUTION`]: same
/// prefix coverage as a literal `bash`. One in argument position (`cat >> "$(pwd)/f"`) matches
/// nothing. Known over-reads, which only fall back to the whole command: `echo "a; $(date)"`
/// and a leading `v=$(node -v)`.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn executes(skeleton: &str, rules: &Rules) -> Result<bool, String> {
    tell(&sed(rules.flags()?, skeleton, "${1}${2} ''"), rules, false)
}

/// Quote state of [`heredoc_extent`].
#[derive(Clone, Copy, PartialEq)]
enum Quote {
    Top,
    Single,
    Double,
    Ansi,
}

/// A heredoc opener read by [`heredoc_extent`]: delimiter and `<<-` flag, or `None` to bail.
fn read_opener(line: &[u8], at: usize) -> Option<(String, bool, usize)> {
    let mut j = at + 2;
    if line.get(j) == Some(&b'<') {
        return None;
    }
    let dash = line.get(j) == Some(&b'-');
    if dash {
        j += 1;
    }
    while matches!(line.get(j), Some(b' ' | b'\t')) {
        j += 1;
    }
    let quote = *line.get(j)?;
    if !matches!(quote, b'\'' | b'"' | b'\\') {
        return None;
    }
    j += 1;
    let start = j;
    if !line
        .get(j)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    while line
        .get(j)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        j += 1;
    }
    let word = String::from_utf8_lossy(&line[start..j]).into_owned();
    if quote != b'\\' {
        if line.get(j) != Some(&quote) {
            return None;
        }
        j += 1;
    }
    match line.get(j) {
        None | Some(b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>') => {
            Some((word, dash, j))
        }
        Some(_) => None,
    }
}

/// What [`heredoc_extent`] found: the text outside every heredoc body and the bodies' lines.
struct Extent {
    /// Kept lines plus the bodies the skeleton keeps (an opener line naming a script file).
    kept_skel: String,
    /// Kept lines only: every body elided.
    kept_all: String,
    bodies: String,
}

/// An independent left-to-right read of the raw command: every top-level heredoc opener must
/// have a QUOTED delimiter, its body ends at the exact delimiter line (`<<-` strips leading
/// tabs). Bails (`None`) on anything it does not model: a backtick, `$(`, `${`, `$[`, a `<<<`,
/// two openers on one line, an opener inside a quote, a quote or
/// continuation open across an opener line, an unterminated quote, or too much kept text.
fn heredoc_extent(cmd: &str, rules: &Rules) -> Result<Option<Extent>, String> {
    let mut mode = Quote::Top;
    let mut body: Option<(String, bool)> = None;
    let mut kept: Vec<&str> = Vec::new();
    let mut kept_skel: Vec<&str> = Vec::new();
    let mut keep_body = false;
    let mut bodies = String::new();
    let (mut openers, mut total) = (0, 0);
    for line in cmd.split('\n') {
        if let Some((delimiter, dash)) = &body {
            let candidate = if *dash {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                body = None;
            } else {
                bodies.push_str(line);
                bodies.push('\n');
                if keep_body {
                    kept_skel.push(line);
                }
            }
            continue;
        }
        total += line.len() + 1;
        if total > BODY_FREE_SCAN_MAX
            || line.contains(['`'])
            || line.contains("$(")
            || line.contains("${")
            || line.contains("$[")
        {
            return Ok(None);
        }
        kept.push(line);
        kept_skel.push(line);
        let b = line.as_bytes();
        let mut pending: Option<(String, bool)> = None;
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            let next = b.get(i + 1).copied();
            match mode {
                Quote::Single | Quote::Double | Quote::Ansi => {
                    if c == b'<' && next == Some(b'<') {
                        return Ok(None);
                    }
                    if c == b'\\' && mode != Quote::Single {
                        i += 2;
                        continue;
                    }
                    let closer = if mode == Quote::Double { b'"' } else { b'\'' };
                    if c == closer {
                        mode = Quote::Top;
                    }
                }
                Quote::Top => match c {
                    b'\\' => {
                        if i + 1 >= b.len() && pending.is_some() {
                            return Ok(None);
                        }
                        i += 2;
                        continue;
                    }
                    b'\'' => mode = Quote::Single,
                    b'"' => mode = Quote::Double,
                    b'$' if next == Some(b'\'') => {
                        mode = Quote::Ansi;
                        i += 1;
                    }
                    b'#' if i == 0
                        || matches!(b[i - 1], b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b')') =>
                    {
                        break;
                    }
                    b'<' if next == Some(b'<') => {
                        if pending.is_some() {
                            return Ok(None);
                        }
                        let Some((word, dash, end)) = read_opener(b, i) else {
                            return Ok(None);
                        };
                        pending = Some((word, dash));
                        openers += 1;
                        i = end;
                        continue;
                    }
                    _ => {}
                },
            }
            i += 1;
        }
        if pending.is_some() {
            if mode != Quote::Top {
                return Ok(None);
            }
            keep_body = rules.script()?.is_match(line);
            body = pending;
        }
    }
    if mode != Quote::Top || openers == 0 {
        return Ok(None);
    }
    let norm = |lines: &[&str]| format!("{}\n", lines.join("\n").trim_end_matches('\n'));
    Ok(Some(Extent {
        kept_skel: norm(&kept_skel),
        kept_all: norm(&kept),
        bodies,
    }))
}

/// Words of `text` once quotes and backslashes are dropped, split on non-word bytes: a shell
/// named through quoting (`s"h"`) is still caught.
fn names_shell(cmd: &str) -> bool {
    let bare: String = cmd
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect();
    bare.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| SHELL_WORDS.contains(&word))
}

/// Whether the heredoc bodies hold nothing that copies: no copy verb (or `git`) word
/// and no `$` that builds one (variable, `${`, `$(`, `$'`, `$"`).
fn bodies_inert(bodies: &str) -> bool {
    let joined = bodies.replace("\\\n", "");
    let expands = joined
        .as_bytes()
        .windows(2)
        .any(|w| w[0] == b'$' && (w[1].is_ascii_alphabetic() || b"_{('\"".contains(&w[1])));
    if expands {
        return false;
    }
    let bare: String = joined
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect();
    !bare
        .split(|c: char| c.is_ascii_whitespace() || ";&|()<>`=/".contains(c))
        .any(|word| BODY_WORDS.contains(&word) || SHELL_WORDS.contains(&word))
}

fn body_free_parts(
    cmd: &str,
    skeleton: &str,
    rules: &Rules,
) -> Result<Option<(String, String)>, String> {
    if !cmd.contains("<<") {
        return Ok(None);
    }
    let Some(extent) = heredoc_extent(cmd, rules)? else {
        return Ok(None);
    };
    if extent.kept_skel != skeleton || names_shell(cmd) {
        return Ok(None);
    }
    let elided = sed(rules.flags()?, &extent.kept_all, "${1}${2} ''");
    if tell(&elided, rules, true)? {
        return Ok(None);
    }
    Ok(Some((extent.kept_all, extent.bodies)))
}

/// The elided skeleton when NO shell can read what the heredoc bodies hold, else `None` (read
/// the caller's `live` as before). Narrower than the #2009 tell: an interpreter heredoc
/// (`python3 - <<'EOF'`) qualifies, but only when an independent read of the command agrees on
/// where every body starts and ends, and nothing in the command names a shell.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn body_free(cmd: &str, skeleton: &str, rules: &Rules) -> Result<Option<String>, String> {
    match body_free_parts(cmd, skeleton, rules)? {
        Some((kept_all, _)) => Ok(Some(sed(rules.flags()?, &kept_all, "${1}${2} ''"))),
        None => Ok(None),
    }
}

/// [`body_free`] for rule 6d, which also needs the bodies themselves to carry no copy verb
/// or `$` indirection (the retry on the skeleton would never read them).
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn body_free_guard(cmd: &str, skeleton: &str, rules: &Rules) -> Result<Option<String>, String> {
    Ok(body_free_parts(cmd, skeleton, rules)?
        .filter(|(_, bodies)| bodies_inert(bodies))
        .map(|(kept_all, _)| kept_all))
}

/// The tell of [`executes`]; `shell_only` limits the runners to what reads TEXT as shell.
fn tell(elided: &str, rules: &Rules, shell_only: bool) -> Result<bool, String> {
    let marked = elided
        .replace("$(", "__navori_subst__ ")
        .replace("${", "__navori_subst__ ")
        .replace('`', "__navori_subst__ ");
    let tell = sed(rules.command()?, &marked, "$1");
    let tell = sed(rules.backslash()?, &tell, " $1");
    let tell = sed(rules.wrappers()?, &tell, " ");
    let tell = sed(rules.unquote_single()?, &tell, "$1");
    let tell = sed(rules.unquote_double()?, &tell, "$1");
    let execution = if shell_only {
        rules.execution_shell()?
    } else {
        rules.execution()?
    };
    Ok(tell.split('\n').any(|line| execution.is_match(line)))
}

/// `scan` of `navori_inert_segments`: continuations joined, `command `, `\x` and `(` neutralized.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn scan(live: &str, rules: &Rules) -> Result<String, String> {
    let scan = live.replace("\\\n", " ");
    let scan = sed(rules.command()?, &scan, "$1");
    let scan = sed(rules.backslash()?, &scan, " $1");
    Ok(scan.replace('(', " "))
}

/// `_split` of `navori_inert_segments`: one segment per separator, nothing peeled.
#[must_use]
pub fn split(scan: &str) -> Vec<String> {
    scan.replace("&&", "\n")
        .replace("||", "\n")
        .replace([';', '|'], "\n")
        .split('\n')
        .map(str::to_owned)
        .collect()
}

/// `segments` of `navori_inert_segments`: one per separator, leading blanks and `VAR=value`
/// prefixes peeled so each starts with its command word.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect, see [`Rules`]).
pub fn segments(scan: &str, rules: &Rules) -> Result<Vec<String>, String> {
    let assignment = rules.assignment()?;
    Ok(split(scan)
        .into_iter()
        .map(|segment| {
            let mut segment = segment
                .trim_start_matches(|c| rules.locale.whitespace(c))
                .to_owned();
            while assignment.is_match(&segment) {
                segment = assignment.replace(&segment, "").into_owned();
            }
            segment
        })
        .collect())
}

/// The wider normalization of `autonomy-guard` (spec 0073 R6), kept apart from [`segments`] so
/// the verdicts of `guard-destructive` do not move. It peels what hides a command word and
/// leaves the rest to patterns that look for a command anywhere in a segment, which also covers
/// the wrappers (`env`, `sudo`, `nohup`, `time`, `timeout`, `xargs`, `exec`, `command`) without
/// listing them: line continuations joined, `N>&M` dropped, quoted spans without blanks
/// unquoted (`"main"` becomes `main`), the other quoted spans replaced by `_Q_` (data, never a
/// command), stray quotes dropped, then one segment per separator (`; | &`) with parentheses
/// and braces blanked. `autonomy-guard.sh` runs the same steps with sed and tr.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect).
pub fn guard_segments(cmd: &str, locale: Locale) -> Result<Vec<String>, String> {
    let pattern = |text: &str| {
        locale
            .ere(text)
            .map_err(|e| format!("autonomy-guard pattern: {e}"))
    };
    let redirect = pattern(r"[0-9]*>&[0-9-]")?;
    let single_word = pattern(r"'([^' [:space:]]*)'")?;
    let double_word = pattern(r#""([^" [:space:]]*)""#)?;
    let single_span = pattern(r"'[^']*'")?;
    let double_span = pattern(r#""[^"]*""#)?;
    let stray = pattern(r#"['"]"#)?;
    let joined = cmd.replace("\\\n", " ");
    let cleaned: Vec<String> = joined
        .split('\n')
        .map(|line| {
            let line = redirect.replace_all(line, "");
            let line = single_word.replace_all(&line, "$1");
            let line = double_word.replace_all(&line, "$1");
            let line = single_span.replace_all(&line, "_Q_");
            let line = double_span.replace_all(&line, "_Q_");
            stray.replace_all(&line, "").into_owned()
        })
        .collect();
    let split: String = cleaned
        .join("\n")
        .chars()
        .map(|c| match c {
            ';' | '|' | '&' => '\n',
            '(' | ')' | '{' | '}' => ' ',
            other => other,
        })
        .collect();
    Ok(split
        .split('\n')
        .map(|segment| segment.trim_matches(|c| locale.whitespace(c)).to_owned())
        .filter(|segment| !segment.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_segments_unquote_blank_spans_and_split() {
        let got = guard_segments(
            "env git push origin \"main\" 2>&1 && echo 'a b' ; git -C \"my dir\" push",
            Locale::C,
        );
        assert_eq!(
            got,
            Ok(vec![
                "env git push origin main".to_owned(),
                "echo _Q_".to_owned(),
                "git -C _Q_ push".to_owned()
            ])
        );
    }

    /// Lazy compilation moves an invalid pattern from `Rules::get` to its first use; this keeps
    /// it a build defect by compiling every pattern of every locale.
    #[test]
    fn every_inert_pattern_compiles() {
        for locale in [Locale::Utf8, Locale::GnuUtf8, Locale::C] {
            let r = Rules::get(locale);
            let regexes = [
                r.single(),
                r.double(),
                r.quoted_single_delimiter(),
                r.quoted_double_delimiter(),
                r.escaped_delimiter(),
                r.opener(),
                r.script(),
                r.flags(),
                r.command(),
                r.backslash(),
                r.wrappers(),
                r.unquote_single(),
                r.unquote_double(),
                r.execution(),
                r.execution_shell(),
                r.assignment(),
            ];
            for (i, regex) in regexes.iter().enumerate() {
                assert!(
                    regex.is_ok(),
                    "{locale:?} inert regex #{i}: {:?}",
                    regex.as_ref().err()
                );
            }
        }
    }

    /// A command without `<<` builds its skeleton without compiling a single pattern.
    #[test]
    fn a_skeleton_without_heredoc_compiles_nothing() {
        let rules = Rules::new(Locale::C);
        assert_eq!(skeleton("ls -la", &rules), Ok(Ok("ls -la\n".to_owned())));
        assert!(rules.cells.single.get().is_none());
        assert!(rules.cells.opener.get().is_none());
    }
}
