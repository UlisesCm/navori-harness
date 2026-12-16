//! The message V8 (Node 22+) gives when `JSON.parse` throws, for the common malformed inputs.
//!
//! Callers that print `error.message` (the plan gate prints it inside a denial line) need V8's
//! text, not serde's. [`error_message`] reproduces it for ASCII text and the error classes below,
//! and answers `None` for anything else (non-ASCII, control characters, `\u` escapes, the
//! `undefined` special case): the caller then stops unmodeled instead of printing a wrong text.

/// The text of the `SyntaxError` `JSON.parse(text)` throws, or `None` when the text parses or the
/// error is outside the modelled classes.
#[must_use]
pub fn error_message(text: &str) -> Option<String> {
    if !text.is_ascii()
        || text
            .bytes()
            .any(|b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t'))
    {
        return None;
    }
    if text
        .trim_start_matches([' ', '\t', '\n', '\r'])
        .starts_with("undefined")
    {
        return None;
    }
    let mut parser = Parser {
        text: text.as_bytes(),
        at: 0,
    };
    match parser.document() {
        Ok(()) => None,
        Err(error) => error.render(text),
    }
}

/// What went wrong, before it is rendered with its position.
enum Failure {
    /// "Unexpected end of JSON input".
    End,
    /// "Unexpected token 'c', ... is not valid JSON" at `at`.
    Token(usize),
    /// A fixed message followed by " in JSON at position N (line L column C)".
    At(&'static str, usize),
    /// "Unexpected non-whitespace character after JSON at position N ...".
    Trailing(usize),
    /// A class this module does not model.
    Unmodeled,
}

impl Failure {
    fn render(&self, text: &str) -> Option<String> {
        let located = |message: &str, at: usize| {
            let before = &text[..at];
            let line = before.matches('\n').count() + 1;
            let column = at - before.rfind('\n').map_or(0, |i| i + 1) + 1;
            format!("{message} in JSON at position {at} (line {line} column {column})")
        };
        match self {
            Self::End => Some("Unexpected end of JSON input".to_owned()),
            Self::Unmodeled => None,
            Self::At(message, at) => Some(located(message, *at)),
            Self::Trailing(at) => Some(
                located("Unexpected non-whitespace character after JSON", *at).replacen(
                    " in JSON at",
                    " at",
                    1,
                ),
            ),
            Self::Token(at) => {
                let token = text.as_bytes().get(*at).copied().map(char::from)?;
                let snippet = if text.len() < 21 {
                    format!("\"{text}\"")
                } else {
                    let start = at.saturating_sub(10);
                    let end = (*at + 11).min(text.len());
                    let head = if start > 0 { "..." } else { "" };
                    let tail = if end < text.len() { "..." } else { "" };
                    format!("{head}\"{}\"{tail}", &text[start..end])
                };
                Some(format!(
                    "Unexpected token '{token}', {snippet} is not valid JSON"
                ))
            }
        }
    }
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

type R<T> = Result<T, Failure>;

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    fn skip(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn document(&mut self) -> R<()> {
        self.value()?;
        self.skip();
        if self.at < self.text.len() {
            return Err(Failure::Trailing(self.at));
        }
        Ok(())
    }

    fn value(&mut self) -> R<()> {
        self.skip();
        match self.peek() {
            None => Err(Failure::End),
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => self.string(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.literal(b"true"),
            Some(b'f') => self.literal(b"false"),
            Some(b'n') => self.literal(b"null"),
            Some(_) => Err(Failure::Token(self.at)),
        }
    }

    fn literal(&mut self, word: &[u8]) -> R<()> {
        for expected in word {
            match self.peek() {
                None => return Err(Failure::End),
                Some(c) if c == *expected => self.at += 1,
                Some(_) => return Err(Failure::Token(self.at)),
            }
        }
        Ok(())
    }

    fn number(&mut self) -> R<()> {
        if self.peek() == Some(b'-') {
            self.at += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Failure::At("No number after minus sign", self.at));
            }
        }
        if self.peek() == Some(b'0') {
            self.at += 1;
            if matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Failure::At("Unexpected number", self.at));
            }
        } else {
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Failure::At("Unterminated fractional number", self.at));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(Failure::At("Exponent part is missing a number", self.at));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.at += 1;
            }
        }
        Ok(())
    }

    fn string(&mut self) -> R<()> {
        self.at += 1;
        loop {
            match self.peek() {
                None => return Err(Failure::At("Unterminated string", self.at)),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.at += 1;
                    match self.peek() {
                        None => return Err(Failure::At("Unterminated string", self.at)),
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.at += 1;
                        }
                        Some(b'u') => return Err(Failure::Unmodeled),
                        Some(_) => return Err(Failure::At("Bad escaped character", self.at)),
                    }
                }
                Some(b'\n' | b'\r' | b'\t') => {
                    return Err(Failure::At(
                        "Bad control character in string literal",
                        self.at,
                    ));
                }
                Some(_) => self.at += 1,
            }
        }
    }

    fn object(&mut self) -> R<()> {
        self.at += 1;
        self.skip();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(());
        }
        if self.peek() != Some(b'"') {
            return Err(Failure::At("Expected property name or '}'", self.at));
        }
        loop {
            self.string()?;
            self.skip();
            if self.peek() != Some(b':') {
                return Err(Failure::At("Expected ':' after property name", self.at));
            }
            self.at += 1;
            self.value()?;
            self.skip();
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    self.skip();
                    if self.peek() != Some(b'"') {
                        return Err(Failure::At("Expected double-quoted property name", self.at));
                    }
                }
                Some(b'}') => {
                    self.at += 1;
                    return Ok(());
                }
                _ => {
                    return Err(Failure::At(
                        "Expected ',' or '}' after property value",
                        self.at,
                    ));
                }
            }
        }
    }

    fn array(&mut self) -> R<()> {
        self.at += 1;
        self.skip();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(());
        }
        loop {
            self.value()?;
            self.skip();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(());
                }
                _ => {
                    return Err(Failure::At(
                        "Expected ',' or ']' after array element",
                        self.at,
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::error_message;

    /// Messages captured from `node` v26 (`JSON.parse(text)`).
    #[test]
    fn the_messages_match_node() {
        let cases: &[(&str, &str)] = &[
            (
                "{",
                "Expected property name or '}' in JSON at position 1 (line 1 column 2)",
            ),
            ("[", "Unexpected end of JSON input"),
            (
                "{\"a\"",
                "Expected ':' after property name in JSON at position 4 (line 1 column 5)",
            ),
            ("{\"a\":", "Unexpected end of JSON input"),
            (
                "{\"a\":1",
                "Expected ',' or '}' after property value in JSON at position 6 (line 1 column 7)",
            ),
            (
                "{\"a\":1,",
                "Expected double-quoted property name in JSON at position 7 (line 1 column 8)",
            ),
            (
                "{a:1}",
                "Expected property name or '}' in JSON at position 1 (line 1 column 2)",
            ),
            ("[1,]", "Unexpected token ']', \"[1,]\" is not valid JSON"),
            (
                "[1 2]",
                "Expected ',' or ']' after array element in JSON at position 3 (line 1 column 4)",
            ),
            ("", "Unexpected end of JSON input"),
            ("nope", "Unexpected token 'o', \"nope\" is not valid JSON"),
            ("tru", "Unexpected end of JSON input"),
            (
                "\"abc",
                "Unterminated string in JSON at position 4 (line 1 column 5)",
            ),
            (
                "1 2",
                "Unexpected non-whitespace character after JSON at position 2 (line 1 column 3)",
            ),
            (
                "-",
                "No number after minus sign in JSON at position 1 (line 1 column 2)",
            ),
            (
                "1.",
                "Unterminated fractional number in JSON at position 2 (line 1 column 3)",
            ),
            (
                "1e",
                "Exponent part is missing a number in JSON at position 2 (line 1 column 3)",
            ),
            (
                "\"a\\x\"",
                "Bad escaped character in JSON at position 3 (line 1 column 4)",
            ),
            (
                "\"a\nb\"",
                "Bad control character in string literal in JSON at position 2 (line 1 column 3)",
            ),
            (
                "01",
                "Unexpected number in JSON at position 1 (line 1 column 2)",
            ),
            (
                "[1",
                "Expected ',' or ']' after array element in JSON at position 2 (line 1 column 3)",
            ),
            (
                "{\"a\":}",
                "Unexpected token '}', \"{\"a\":}\" is not valid JSON",
            ),
            (
                "[1,1,1,1,1,1,1,1,x]",
                "Unexpected token 'x', \"[1,1,1,1,1,1,1,1,x]\" is not valid JSON",
            ),
            (
                "[1,1,1,1,1,1,1,1,1,1,1,1,x]",
                "Unexpected token 'x', ...\"1,1,1,1,1,x]\" is not valid JSON",
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(error_message(text).as_deref(), Some(*expected), "{text:?}");
        }
    }

    #[test]
    fn valid_and_unmodeled_texts_have_no_message() {
        assert_eq!(error_message("{\"a\":[1,2,{}]}"), None);
        assert_eq!(error_message("\"\\u00e9\""), None);
        assert_eq!(error_message("caf\u{e9}"), None);
        assert_eq!(error_message("undefined"), None);
    }
}
