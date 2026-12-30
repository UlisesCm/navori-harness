//! Rule 6d's last word on a heredoc whose quoting the copy walk cannot read: the command passes
//! when it names no render-owned file or directory, no heredoc body holds a copy verb and the walk
//! over the text outside the bodies clears it. Twin of `_nv_6d_outside` in `guard-destructive.sh`.
//!
//! "Names" is a plain substring test on the raw command, bodies included, with `\`+newline joined,
//! quotes and backslashes dropped and ASCII lower-cased: the basename of any owned path, or an
//! owned path's ancestor directory of two or more components. `.claude` alone is left out on
//! purpose (worktree paths carry it); the walk still judges directory copies onto it. A glob or a
//! variable that hides the basename is not seen: the guard is a seatbelt.

use super::copy_dest::{self, CopyDest, Inputs};

/// Lower-cases ASCII and drops `\`+newline, quotes and backslashes.
fn plain(text: &str) -> String {
    let mut out = text.replace("\\\n", "").to_ascii_lowercase();
    out.retain(|c| !matches!(c, '\'' | '"' | '\\'));
    out
}

fn words(plain: &str) -> impl Iterator<Item = &str> {
    plain.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
}

/// Whether `text` holds a copy verb as a whole word.
fn has_copy_verb(text: &str) -> bool {
    words(&plain(text)).any(|w| matches!(w, "cp" | "mv" | "install" | "ln"))
}

/// Whether `plain` names an owned basename or an owned ancestor directory.
fn names_owned(plain: &str, owned: &str) -> bool {
    owned.to_ascii_lowercase().split('\n').any(|path| {
        let base = path.rsplit('/').next().unwrap_or(path);
        if !base.is_empty() && plain.contains(base) {
            return true;
        }
        let mut dir = path;
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if parent.contains('/') && plain.contains(parent) {
                return true;
            }
            dir = parent;
        }
        false
    })
}

/// Whether the shell joins the next line onto `line`: it ends in an odd run of backslashes.
fn continued(line: &str) -> bool {
    (line.len() - line.trim_end_matches('\\').len()) % 2 == 1
}

/// The one heredoc of an opener line as (`<<-`, delimiter), for the clear form only: `<<` or `<<-`,
/// optional blanks, an identifier bare or in one pair of quotes, then a blank, an operator or the
/// end of the line. A second `<<` or a `#` before it (a comment) is not the clear form.
fn opener(line: &str) -> Option<(bool, &str)> {
    let (head, tail) = line.split_once("<<")?;
    if head.contains('#') || tail.contains("<<") {
        return None;
    }
    let (tabs, tail) = tail.strip_prefix('-').map_or((false, tail), |t| (true, t));
    let tail = tail.trim_start_matches([' ', '\t']);
    let quote = tail.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let tail = &tail[usize::from(quote.is_some())..];
    let end = tail
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(tail.len());
    let (ident, rest) = tail.split_at(end);
    if ident.is_empty() || ident.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let rest = match quote {
        Some(q) => rest.strip_prefix(q)?,
        None => rest,
    };
    (rest.is_empty() || rest.starts_with([' ', '\t', ';', '|', '&', '<', '>']))
        .then_some((tabs, ident))
}

/// `cmd` without its heredoc bodies, every other line as written. `None` when an opener is not of
/// the clear form, a body is unterminated or a body holds a copy verb. A continued line only
/// delays where the body starts: it is not joined in the output, where a comment would swallow
/// the command under it.
fn outside_bodies(cmd: &str) -> Option<String> {
    let mut lines = cmd.split('\n');
    let mut kept = Vec::new();
    let mut logical = String::new();
    while let Some(line) = lines.next() {
        kept.push(line);
        if continued(line) {
            logical.push_str(&line[..line.len() - 1]);
            continue;
        }
        logical.push_str(line);
        if logical.contains("<<") {
            let (tabs, ident) = opener(&logical)?;
            let mut part = String::new();
            loop {
                let line = lines.next()?;
                let end = if tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if end == ident {
                    break;
                }
                part.push_str(line);
                if continued(&part) {
                    part.pop();
                } else if has_copy_verb(&part) {
                    return None;
                } else {
                    part.clear();
                }
            }
            if has_copy_verb(&part) {
                return None;
            }
        }
        logical.clear();
    }
    logical.is_empty().then(|| kept.join("\n"))
}

/// The verdict that replaces an `Unparsed` one for `cmd`; `Unparsed` again when it must stand.
///
/// `rsync` anywhere keeps it, since the walk never judges that verb. A command with no copy verb
/// at all is safe; otherwise the walk judges [`outside_bodies`].
pub(super) fn verdict(cmd: &str, inputs: &Inputs<'_>) -> CopyDest {
    if !cmd.contains("<<") {
        return CopyDest::Unparsed;
    }
    let text = plain(cmd);
    if names_owned(&text, inputs.owned) || words(&text).any(|w| w == "rsync") {
        return CopyDest::Unparsed;
    }
    if !has_copy_verb(cmd) {
        return CopyDest::Safe;
    }
    outside_bodies(cmd).map_or(CopyDest::Unparsed, |outside| {
        copy_dest::verdict(&outside, inputs)
    })
}
