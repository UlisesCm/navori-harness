//! Port of `lib/plan/expected.ts` (`parseExpected`).
//!
//! `matches: /pattern/flags` is validated by compiling a JS `RegExp`, which Rust cannot do. The
//! port judges the syntax itself with a narrow validator of the ECMAScript pattern grammar
//! ([`matches_verdict`]) and fails closed: only [`MatchesVerdict::Valid`] is accepted, and it is
//! given only to a pattern built from constructs the validator models exactly. A pattern JS
//! rejects for a reason the validator recognises is [`MatchesVerdict::Invalid`]; every other
//! pattern (lookarounds, named groups, back-references, `\p{..}`, `\c`, ...) is
//! [`MatchesVerdict::Uncertain`]; `parse_expected` turns it into an [`Expected::Invalid`] with its
//! own reason ([`MATCHES_UNCERTAIN`]), so every caller denies it.
//! `Valid` implies `new RegExp(source, flags)` compiles: it is pinned against a corpus recorded
//! with node (`tests/fixtures/plan_gate/matches_node_corpus.json`).

use std::sync::LazyLock;

use regex::Regex;

/// A parsed `<expected>` clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Free,
    Exit(u8),
    Contains(String),
    /// A `matches:` whose pattern the validator proved to compile; running it needs JS.
    NeedsJs,
    Invalid(&'static str),
}

/// What the validator decides about a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchesVerdict {
    /// Certainly compiles in JS.
    Valid,
    /// JS rejects it, for a reason the validator models.
    Invalid,
    /// Outside the modelled grammar: JS may or may not accept it.
    Uncertain,
}

/// JS `.` (no `s` flag): anything but a line terminator.
const DOT: &str = r"[^\n\r\u{2028}\u{2029}]";

static EXIT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^exit (0|[1-9][0-9]{0,2})$").ok());
static EXIT_LIKE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^exit [-+]?[0-9]+$").ok());
static CONTAINS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!("^contains: ({DOT}+)$")).ok());
static MATCHES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!("^matches: /({DOT}+)/([imsu]*)$")).ok());

const EXIT_RANGE: &str = "exit code must be an integer from 0 to 255 without leading zeros";
const CONTAINS_LINE: &str = "contains: requires one nonempty literal line";
/// The TS's reason for a `matches:` JS rejects.
pub const MATCHES_FORM: &str = "matches: requires a valid /pattern/ with only i, m, s and u flags";
/// The reason for a `matches:` the validator cannot prove valid (a declared divergence: the TS
/// would compile it).
pub const MATCHES_UNCERTAIN: &str = "matches: this pattern uses regex syntax the native gate cannot prove valid; use plain syntax (literals, classes, groups, quantifiers, \\d \\w \\s \\b)";

/// `parseExpected`. `None` only if a pattern failed to compile, which the tests rule out.
#[must_use]
pub fn parse_expected(text: &str) -> Option<Expected> {
    let exit = EXIT.as_ref()?.captures(text).and_then(|c| c.get(1));
    if let Some(Ok(code)) = exit.map(|c| c.as_str().parse::<u8>()) {
        return Some(Expected::Exit(code));
    }
    if EXIT_LIKE.as_ref()?.is_match(text) {
        return Some(Expected::Invalid(EXIT_RANGE));
    }
    if let Some(literal) = CONTAINS.as_ref()?.captures(text).and_then(|c| c.get(1)) {
        return Some(Expected::Contains(literal.as_str().to_owned()));
    }
    if text.starts_with("contains:") {
        return Some(Expected::Invalid(CONTAINS_LINE));
    }
    if text.starts_with("matches:") {
        let captures = MATCHES.as_ref()?.captures(text);
        let source = captures.as_ref().and_then(|c| c.get(1));
        let flags = captures.as_ref().and_then(|c| c.get(2));
        let (Some(source), Some(flags)) = (source, flags) else {
            return Some(Expected::Invalid(MATCHES_FORM));
        };
        let (source, flags) = (source.as_str(), flags.as_str());
        let distinct = flags.char_indices().all(|(i, c)| !flags[..i].contains(c));
        if !distinct {
            return Some(Expected::Invalid(MATCHES_FORM));
        }
        return Some(match matches_verdict(source, flags) {
            MatchesVerdict::Valid => Expected::NeedsJs,
            MatchesVerdict::Invalid => Expected::Invalid(MATCHES_FORM),
            MatchesVerdict::Uncertain => Expected::Invalid(MATCHES_UNCERTAIN),
        });
    }
    Some(Expected::Free)
}

/// Why the validator stopped.
#[derive(Debug, Clone, Copy)]
enum Stop {
    Invalid,
    Uncertain,
}

type Step<T> = Result<T, Stop>;

/// How deep groups may nest before the validator gives up (keeps the recursion bounded).
const MAX_DEPTH: usize = 32;

/// A character class member: a single code point, or a set (`\d`, `\w`, `\s` and negations).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Atom {
    Char(u32),
    Set,
}

/// What an escape outside a class stands for.
enum Escape {
    Char,
    Set,
    Assertion,
}

struct Validator<'a> {
    src: &'a [u8],
    at: usize,
    unicode: bool,
}

/// The verdict of `new RegExp(source, flags)` for flags drawn from `i`, `m`, `s` and `u`, each at
/// most once. Only a pattern of printable ASCII built from literals, `.`, `^`, `$`, `\b`, `\B`,
/// the escapes `\d \D \w \W \s \S \t \n \r \f \v \0 \xHH \uHHHH`, escaped punctuation, classes
/// (with ranges), `(...)`, `(?:...)`, `|` and the quantifiers `* + ? {n} {n,} {n,m}` (lazy or
/// not) is judged; the `u` rules are applied when the flag is present.
#[must_use]
pub fn matches_verdict(source: &str, flags: &str) -> MatchesVerdict {
    let mut v = Validator {
        src: source.as_bytes(),
        at: 0,
        unicode: flags.contains('u'),
    };
    match v.pattern() {
        Ok(()) => MatchesVerdict::Valid,
        Err(Stop::Invalid) => MatchesVerdict::Invalid,
        Err(Stop::Uncertain) => MatchesVerdict::Uncertain,
    }
}

impl Validator<'_> {
    fn peek(&self) -> Option<u8> {
        self.src.get(self.at).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.get(self.at + offset).copied()
    }

    fn pattern(&mut self) -> Step<()> {
        if self.src.is_empty() {
            return Err(Stop::Uncertain);
        }
        self.disjunction(0)?;
        // Only an unmatched `)` can stop the top level before the end.
        if self.at < self.src.len() {
            return Err(Stop::Invalid);
        }
        Ok(())
    }

    fn disjunction(&mut self, depth: usize) -> Step<()> {
        if depth > MAX_DEPTH {
            return Err(Stop::Uncertain);
        }
        loop {
            while let Some(c) = self.peek() {
                if c == b'|' || c == b')' {
                    break;
                }
                self.term(depth)?;
            }
            if self.peek() == Some(b'|') {
                self.at += 1;
            } else {
                return Ok(());
            }
        }
    }

    fn term(&mut self, depth: usize) -> Step<()> {
        let Some(c) = self.peek() else {
            return Ok(());
        };
        let quantifiable = match c {
            b'^' | b'$' => {
                self.at += 1;
                false
            }
            b'*' | b'+' | b'?' => return Err(Stop::Invalid),
            b'{' => {
                // `{n}`, `{n,}` and `{n,m}` have nothing to repeat; any other `{` is a literal
                // outside `u` mode and a lone bracket inside it.
                if self.braced().is_some() || self.unicode {
                    return Err(Stop::Invalid);
                }
                self.at += 1;
                true
            }
            b'}' | b']' => {
                if self.unicode {
                    return Err(Stop::Invalid);
                }
                self.at += 1;
                true
            }
            b'.' => {
                self.at += 1;
                true
            }
            b'(' => {
                self.group(depth)?;
                true
            }
            b'[' => {
                self.class()?;
                true
            }
            b'\\' => !matches!(self.escape(false)?, Escape::Assertion),
            0x20..=0x7e => {
                self.at += 1;
                true
            }
            _ => return Err(Stop::Uncertain),
        };
        self.quantifier(quantifiable)
    }

    /// A braced quantifier at the cursor: its length and whether `n <= m`.
    fn braced(&self) -> Option<(usize, bool)> {
        let rest = self.src.get(self.at..)?;
        if rest.first() != Some(&b'{') {
            return None;
        }
        let digits = |from: usize| {
            rest[from..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count()
        };
        let low = digits(1);
        if low == 0 {
            return None;
        }
        let mut end = 1 + low;
        let mut ordered = true;
        if rest.get(end) == Some(&b',') {
            let high = digits(end + 1);
            if high > 0 {
                ordered = !number_greater(&rest[1..=low], &rest[end + 1..end + 1 + high]);
            }
            end += 1 + high;
        }
        (rest.get(end) == Some(&b'}')).then_some((end + 1, ordered))
    }

    fn quantifier(&mut self, quantifiable: bool) -> Step<()> {
        let length = match self.peek() {
            Some(b'*' | b'+' | b'?') => 1,
            Some(b'{') => match self.braced() {
                Some((length, ordered)) => {
                    if !ordered {
                        return Err(Stop::Invalid);
                    }
                    length
                }
                None => return Ok(()),
            },
            _ => return Ok(()),
        };
        if !quantifiable {
            return Err(Stop::Invalid);
        }
        self.at += length;
        if self.peek() == Some(b'?') {
            self.at += 1;
        }
        // A quantifier cannot repeat a quantifier.
        match self.peek() {
            Some(b'*' | b'+' | b'?') => Err(Stop::Invalid),
            Some(b'{') if self.braced().is_some() => Err(Stop::Invalid),
            _ => Ok(()),
        }
    }

    fn group(&mut self, depth: usize) -> Step<()> {
        self.at += 1;
        if self.peek() == Some(b'?') {
            match self.peek_at(1) {
                Some(b':') => self.at += 2,
                // Lookarounds and named groups are not modelled.
                Some(b'=' | b'!' | b'<') => return Err(Stop::Uncertain),
                _ => return Err(Stop::Invalid),
            }
        }
        self.disjunction(depth + 1)?;
        if self.peek() == Some(b')') {
            self.at += 1;
            Ok(())
        } else {
            Err(Stop::Invalid)
        }
    }

    fn hex(&self, from: usize, digits: usize) -> Option<u32> {
        let text = self.src.get(from..from + digits)?;
        if !text.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u32::from_str_radix(std::str::from_utf8(text).ok()?, 16).ok()
    }

    /// The escape at the cursor (a `\`): consumes it and says what it stands for.
    fn escape_atom(&mut self, in_class: bool) -> Step<(Escape, u32)> {
        let Some(c) = self.peek_at(1) else {
            return Err(Stop::Invalid);
        };
        let simple = |at: &mut usize, escape: Escape, value: u32| {
            *at += 2;
            Ok((escape, value))
        };
        match c {
            b'd' | b'D' | b'w' | b'W' | b's' | b'S' => simple(&mut self.at, Escape::Set, 0),
            b'b' if in_class => simple(&mut self.at, Escape::Char, 8),
            b'b' | b'B' if !in_class => simple(&mut self.at, Escape::Assertion, 0),
            b't' => simple(&mut self.at, Escape::Char, 9),
            b'n' => simple(&mut self.at, Escape::Char, 10),
            b'v' => simple(&mut self.at, Escape::Char, 11),
            b'f' => simple(&mut self.at, Escape::Char, 12),
            b'r' => simple(&mut self.at, Escape::Char, 13),
            b'0' if !self.peek_at(2).is_some_and(|d| d.is_ascii_digit()) => {
                simple(&mut self.at, Escape::Char, 0)
            }
            b'x' => {
                let value = self.hex(self.at + 2, 2).ok_or(Stop::Uncertain)?;
                self.at += 4;
                Ok((Escape::Char, value))
            }
            b'u' => {
                let value = self.hex(self.at + 2, 4).ok_or(Stop::Uncertain)?;
                // Under `u` a class reads a surrogate pair as one character.
                if in_class && self.unicode && (0xd800..=0xdfff).contains(&value) {
                    return Err(Stop::Uncertain);
                }
                self.at += 6;
                Ok((Escape::Char, value))
            }
            b'-' if in_class => simple(&mut self.at, Escape::Char, u32::from(c)),
            // `\0` before a digit, back-references, `\c`, `\k`, `\p`, `\P`, `\B` in a class.
            b'0'..=b'9' | b'c' | b'k' | b'p' | b'P' | b'B' => Err(Stop::Uncertain),
            b'^' | b'$' | b'\\' | b'.' | b'*' | b'+' | b'?' | b'(' | b')' | b'[' | b']' | b'{'
            | b'}' | b'|' | b'/' => simple(&mut self.at, Escape::Char, u32::from(c)),
            0x20..=0x7e => {
                // Any other identity escape (`\-` outside a class, `\a`, ...) is `u`-mode syntax
                // error and an Annex B literal otherwise.
                if self.unicode {
                    Err(Stop::Invalid)
                } else {
                    simple(&mut self.at, Escape::Char, u32::from(c))
                }
            }
            _ => Err(Stop::Uncertain),
        }
    }

    fn escape(&mut self, in_class: bool) -> Step<Escape> {
        self.escape_atom(in_class).map(|(escape, _)| escape)
    }

    fn class_atom(&mut self) -> Step<Atom> {
        match self.peek() {
            Some(b'\\') => match self.escape_atom(true)? {
                (Escape::Set, _) => Ok(Atom::Set),
                (_, value) => Ok(Atom::Char(value)),
            },
            Some(c @ 0x20..=0x7e) => {
                self.at += 1;
                Ok(Atom::Char(u32::from(c)))
            }
            Some(_) => Err(Stop::Uncertain),
            None => Err(Stop::Invalid),
        }
    }

    fn class(&mut self) -> Step<()> {
        self.at += 1;
        if self.peek() == Some(b'^') {
            self.at += 1;
        }
        loop {
            match self.peek() {
                None => return Err(Stop::Invalid),
                Some(b']') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(_) => {}
            }
            let first = self.class_atom()?;
            if self.peek() == Some(b'-') && self.peek_at(1).is_some_and(|c| c != b']') {
                self.at += 1;
                let last = self.class_atom()?;
                match (first, last) {
                    (Atom::Char(low), Atom::Char(high)) if low > high => {
                        return Err(Stop::Invalid);
                    }
                    (Atom::Char(_), Atom::Char(_)) => {}
                    // `[\d-x]` is a syntax error under `u`, and an Annex B literal dash otherwise.
                    _ if self.unicode => return Err(Stop::Invalid),
                    _ => return Err(Stop::Uncertain),
                }
            }
        }
    }
}

/// `left > right` for two non-empty digit strings, without overflow.
fn number_greater(left: &[u8], right: &[u8]) -> bool {
    let trim = |s: &'_ [u8]| -> Vec<u8> {
        let start = s.iter().position(|b| *b != b'0').unwrap_or(s.len());
        s[start..].to_vec()
    };
    let (l, r) = (trim(left), trim(right));
    l.len() > r.len() || (l.len() == r.len() && l > r)
}

#[cfg(test)]
mod matches_tests {
    use super::{Expected, MatchesVerdict, matches_verdict, parse_expected};
    use serde_json::Value;

    fn verdict(source: &str, flags: &str) -> MatchesVerdict {
        matches_verdict(source, flags)
    }

    #[test]
    fn plain_patterns_are_valid() {
        for (source, flags) in [
            ("a+", ""),
            ("^ok \\d{2,3}$", "i"),
            ("ok", "im"),
            ("x", "su"),
            ("(a|b)+c?", ""),
            ("(?:ab)*?", "u"),
            ("[a-z0-9_-]+", ""),
            ("[\\w-]", "u"),
            ("a{2,}", "u"),
            ("a{", ""),
            ("}", ""),
            ("]", ""),
            ("a\\/b\\.c", "u"),
            ("\\x41\\u0042\\t\\0", "u"),
            ("\\-", ""),
            ("[]", ""),
            ("a||b", ""),
        ] {
            assert_eq!(
                verdict(source, flags),
                MatchesVerdict::Valid,
                "/{source}/{flags}"
            );
        }
    }

    #[test]
    fn every_fail_open_pattern_is_denied() {
        // JS rejects each of these; the old Rust-regex judge accepted them.
        for (source, flags) in [
            ("a**", ""),
            ("]", "u"),
            ("\\-", "u"),
            ("^*", ""),
            ("$+", ""),
            ("\\b*", ""),
            ("\\B+", ""),
            ("^{2}", ""),
            ("a+*", ""),
            ("a{2}{3}", ""),
            ("a*??", ""),
            ("[a--b]", ""),
            ("[a--b]", "u"),
            ("[]a]", "u"),
            ("[^]a]", "u"),
            ("[[:alpha:]]", "u"),
        ] {
            assert_ne!(
                verdict(source, flags),
                MatchesVerdict::Valid,
                "/{source}/{flags}"
            );
        }
    }

    #[test]
    fn invalid_is_what_the_validator_can_prove() {
        for (source, flags) in [
            ("(", ""),
            (")", ""),
            ("[", ""),
            ("a{2,1}", ""),
            ("a**", ""),
            ("}", "u"),
            ("{", "u"),
            ("\\-", "u"),
            ("(?i)a", ""),
            ("*a", ""),
        ] {
            assert_eq!(
                verdict(source, flags),
                MatchesVerdict::Invalid,
                "/{source}/{flags}"
            );
        }
        for (source, flags) in [
            ("(?=a)b", ""),
            ("(?<n>a)\\k<n>", ""),
            ("(a)\\1", ""),
            ("\\p{L}", "u"),
            ("\\cA", ""),
            ("\\u{1F600}", "u"),
            ("caf\u{e9}", ""),
        ] {
            assert_eq!(
                verdict(source, flags),
                MatchesVerdict::Uncertain,
                "/{source}/{flags}"
            );
        }
    }

    // Divergence: plan-gate-matches-uncertain
    #[test]
    fn parse_expected_routes_the_verdict() {
        assert_eq!(parse_expected("matches: /a+/"), Some(Expected::NeedsJs));
        assert_eq!(
            parse_expected("matches: /(?=a)b/"),
            Some(Expected::Invalid(super::MATCHES_UNCERTAIN))
        );
        assert!(matches!(
            parse_expected("matches: /a**/"),
            Some(Expected::Invalid(_))
        ));
        assert!(matches!(
            parse_expected("matches: /a/ii"),
            Some(Expected::Invalid(_))
        ));
    }

    /// `Valid` implies JS compiles, and `Invalid` implies it does not, over the patterns recorded
    /// with `new RegExp` in node (`matches_node_corpus.json`).
    #[test]
    fn the_verdict_agrees_with_node_on_the_recorded_corpus() {
        let text = include_str!("../../tests/fixtures/plan_gate/matches_node_corpus.json");
        let corpus: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let rows = corpus["rows"].as_array().map_or(&[][..], Vec::as_slice);
        assert!(
            rows.len() > 5000,
            "the corpus is missing: {} rows",
            rows.len()
        );
        let (mut valid, mut invalid, mut js_valid) = (0usize, 0usize, 0usize);
        let mut bad = Vec::new();
        for row in rows {
            let source = row[0].as_str().unwrap_or_default();
            let flags = row[1].as_str().unwrap_or_default();
            let node_ok = row[2].as_bool().unwrap_or(false);
            js_valid += usize::from(node_ok);
            match matches_verdict(source, flags) {
                MatchesVerdict::Valid => {
                    valid += 1;
                    if !node_ok {
                        bad.push(format!("Valid but node rejects: /{source}/{flags}"));
                    }
                }
                MatchesVerdict::Invalid => {
                    invalid += 1;
                    if node_ok {
                        bad.push(format!("Invalid but node accepts: /{source}/{flags}"));
                    }
                }
                MatchesVerdict::Uncertain => {}
            }
        }
        assert!(
            bad.is_empty(),
            "{} disagreements:\n{}",
            bad.len(),
            bad.join("\n")
        );
        // The corpus exercises both sides, so a validator that says nothing cannot pass.
        assert!(
            valid > 500 && invalid > 500 && js_valid > valid,
            "{valid} {invalid} {js_valid}"
        );
    }
}
