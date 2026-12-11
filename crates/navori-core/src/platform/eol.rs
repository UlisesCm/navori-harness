//! Line-ending handling for the read side of managed files.

use std::borrow::Cow;

/// Normalizes CRLF to LF, as git does for a checkout with `core.autocrlf`; a lone `\r` is kept.
///
/// Unix and Windows: identical. Writes stay LF everywhere; this exists so a CRLF checkout of a
/// managed block or an owned file is not read as drift. Borrows when there is nothing to change.
#[must_use]
pub fn normalize(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_becomes_lf_and_lone_cr_stays() {
        assert_eq!(normalize("a\r\nb\r\n"), "a\nb\n");
        assert_eq!(normalize("a\rb\r\r\n"), "a\rb\r\n");
    }

    #[test]
    fn clean_text_is_borrowed() {
        assert!(matches!(normalize("a\nb"), Cow::Borrowed(_)));
    }
}
