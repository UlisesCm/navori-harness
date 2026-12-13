//! Port of `lib/plan/expected.ts` (`parseExpected`).
//!
//! `matches: /pattern/flags` is validated by compiling a JS `RegExp`, whose syntax Rust cannot
//! reproduce; a well-shaped `matches:` is [`Expected::NeedsJs`] and the caller delegates to the TS.

use std::sync::LazyLock;

use regex::Regex;

/// A parsed `<expected>` clause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Free,
    Exit(u8),
    Contains(String),
    /// A `matches:` with the right shape and distinct flags; only JS can tell if it compiles.
    NeedsJs,
    Invalid(&'static str),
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
const MATCHES_FORM: &str = "matches: requires a valid /pattern/ with only i, m, s and u flags";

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
        let flags = MATCHES.as_ref()?.captures(text).and_then(|c| c.get(2));
        let distinct = flags.is_some_and(|f| {
            let f = f.as_str();
            f.char_indices().all(|(i, c)| !f[..i].contains(c))
        });
        return Some(if distinct {
            Expected::NeedsJs
        } else {
            Expected::Invalid(MATCHES_FORM)
        });
    }
    Some(Expected::Free)
}

/// Whether `new RegExp(source, flags)` certainly compiles, for a `matches: /source/flags` clause.
///
/// Only a conservative subset is judged (plain ASCII, the escapes `\d \D \w \W \s \S \b \B` and
/// escaped punctuation, bounded `{n,m}` repeats, no `(?` groups): there JS and Rust accept and
/// reject the same sources, so a pattern Rust compiles compiles in JS. Anything else is `None`
/// (the caller stops unmodeled), as is a subset pattern Rust rejects.
#[must_use]
pub fn matches_compiles(expected: &str) -> Option<bool> {
    let rest = expected.strip_prefix("matches: /")?;
    let end = rest.rfind('/')?;
    let (source, flags) = (&rest[..end], &rest[end + 1..]);
    if source.is_empty() || !flags.chars().all(|f| matches!(f, 'i' | 'm' | 's' | 'u')) {
        return None;
    }
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\\' => {
                let next = *bytes.get(i + 1)?;
                if !matches!(
                    next,
                    b'd' | b'D'
                        | b'w'
                        | b'W'
                        | b's'
                        | b'S'
                        | b'b'
                        | b'B'
                        | b'.'
                        | b'/'
                        | b'\\'
                        | b'('
                        | b')'
                        | b'['
                        | b']'
                        | b'{'
                        | b'}'
                        | b'|'
                        | b'*'
                        | b'+'
                        | b'?'
                        | b'^'
                        | b'$'
                        | b'-'
                ) {
                    return None;
                }
                i += 2;
                continue;
            }
            b'(' if bytes.get(i + 1) == Some(&b'?') => return None,
            b'{' => {
                let close = source[i..].find('}')? + i;
                let body = &source[i + 1..close];
                let mut parts = body.splitn(2, ',');
                let low = parts.next()?;
                let high = parts.next();
                let digits = |s: &str| !s.is_empty() && s.bytes().all(|d| d.is_ascii_digit());
                if !digits(low) || high.is_some_and(|h| !h.is_empty() && !digits(h)) {
                    return None;
                }
                i = close + 1;
                continue;
            }
            b'}' => return None,
            0x20..=0x7e => {}
            _ => return None,
        }
        i += 1;
    }
    let mut builder = regex::RegexBuilder::new(source);
    builder
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'));
    builder.build().ok().map(|_| true)
}

#[cfg(test)]
mod matches_tests {
    use super::matches_compiles;

    #[test]
    fn only_the_certain_subset_is_judged() {
        assert_eq!(matches_compiles("matches: /a+/"), Some(true));
        assert_eq!(matches_compiles("matches: /^ok \\d{2,3}$/i"), Some(true));
        assert_eq!(matches_compiles("matches: /(?<n>a)/"), None);
        assert_eq!(matches_compiles("matches: /(a/"), None);
        assert_eq!(matches_compiles("matches: /a{/"), None);
        assert_eq!(matches_compiles("matches: /caf\u{e9}/"), None);
    }
}
