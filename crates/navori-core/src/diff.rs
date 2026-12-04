//! `formatLineDiff` (`lib/primitives/diff.ts`): the positional line-against-line diff that
//! `navori sync` shows before it asks which side of a conflict wins. Not Myers: line `i` of one
//! side against line `i` of the other. Plain text; the TS colors it, the native CLI paints only
//! the clack glyphs.

/// `formatLineDiff(current, proposed)`: an equal line as three spaces and the line, a differing
/// one as `- <current>` (while `current` has the line) then `+ <proposed>` (while `proposed` has
/// it), joined by a line feed. `None` is the empty text, as `null` is for the TS.
#[must_use]
pub fn format_line_diff(current: Option<&str>, proposed: Option<&str>) -> String {
    let a: Vec<&str> = current.unwrap_or_default().split('\n').collect();
    let b: Vec<&str> = proposed.unwrap_or_default().split('\n').collect();
    let mut lines: Vec<String> = Vec::new();
    for i in 0..a.len().max(b.len()) {
        let ai = a.get(i).copied().unwrap_or_default();
        let bi = b.get(i).copied().unwrap_or_default();
        if ai == bi {
            lines.push(format!("   {ai}"));
        } else {
            if i < a.len() {
                lines.push(format!("- {ai}"));
            }
            if i < b.len() {
                lines.push(format!("+ {bi}"));
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::format_line_diff;

    #[test]
    fn identical_content_has_no_markers() {
        assert_eq!(format_line_diff(Some("a\nb"), Some("a\nb")), "   a\n   b");
    }

    #[test]
    fn marks_removed_and_added_lines() {
        assert_eq!(format_line_diff(Some("old"), Some("new")), "- old\n+ new");
    }

    #[test]
    fn null_is_the_empty_text() {
        assert_eq!(format_line_diff(None, None), "   ");
        assert_eq!(format_line_diff(None, Some("x")), "- \n+ x");
        assert_eq!(format_line_diff(Some("y"), None), "- y\n+ ");
    }

    #[test]
    fn the_longer_side_keeps_its_extra_lines() {
        assert_eq!(
            format_line_diff(Some("a\nb\nc"), Some("a")),
            "   a\n- b\n- c"
        );
        assert_eq!(format_line_diff(Some("a"), Some("a\nb")), "   a\n+ b");
    }
}
