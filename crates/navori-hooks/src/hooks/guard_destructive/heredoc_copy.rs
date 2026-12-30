//! Rule 6d's last word on a heredoc whose quoting the copy walk cannot read: the command passes
//! when it names no render-owned file or directory, no body holds a copy verb and the walk over
//! the text outside the bodies clears it. Twin of `_nv_6d_words` in `guard-destructive.sh`.
//!
//! "Names" is a plain substring test on the raw command, bodies included, with `\`+newline joined,
//! quotes and backslashes dropped and ASCII lower-cased: the basename of any owned path, or an
//! owned path's ancestor directory of two or more components. `.claude` alone is left out on
//! purpose (worktree paths carry it); the walk still judges directory copies onto it. A glob or a
//! variable that hides the basename is not seen: the guard is a seatbelt.

use std::sync::LazyLock;

use regex::Regex;

use super::copy_dest::{self, CopyDest, Inputs};
use crate::shell::inert::{self, Rules};

/// A dot between word characters: the script extension that makes the skeleton keep a body.
static DOT: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?-u)([A-Za-z0-9_])\.([A-Za-z0-9])"));

/// Lower-cases ASCII and drops `\`+newline, quotes and backslashes.
fn plain(text: &str) -> String {
    let mut out = text.replace("\\\n", "").to_ascii_lowercase();
    out.retain(|c| !matches!(c, '\'' | '"' | '\\'));
    out
}

fn words(plain: &str) -> impl Iterator<Item = &str> {
    plain.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
}

/// Copy verbs the walk judges, as whole words.
fn copy_verbs(plain: &str) -> usize {
    words(plain)
        .filter(|w| matches!(*w, "cp" | "mv" | "install" | "ln"))
        .count()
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

/// The verdict that replaces an `Unparsed` one for `cmd`; `Unparsed` again when it must stand.
///
/// `rsync` anywhere keeps it, since the walk never judges that verb. The bodies are elided from a
/// copy of `cmd` whose opener lines have their dots replaced, so a body written to a script file
/// is elided too; a verb count that differs after eliding means a body holds one.
///
/// # Errors
/// Returns the message of an invalid pattern (a build defect).
pub(super) fn verdict(cmd: &str, rules: &Rules, inputs: &Inputs<'_>) -> Result<CopyDest, String> {
    if !cmd.contains("<<") {
        return Ok(CopyDest::Unparsed);
    }
    let text = plain(cmd);
    if names_owned(&text, inputs.owned) || words(&text).any(|w| w == "rsync") {
        return Ok(CopyDest::Unparsed);
    }
    if copy_verbs(&text) == 0 {
        return Ok(CopyDest::Safe);
    }
    let dot = DOT
        .as_ref()
        .map_err(|e| format!("guard-destructive pattern: {e}"))?;
    let hidden = cmd
        .split('\n')
        .map(|line| {
            if line.contains("<<") {
                dot.replace_all(line, "${1}_${2}")
            } else {
                line.into()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // A skeleton ceiling leaves the block in place.
    let Ok(outside) = inert::skeleton(&hidden, rules)? else {
        return Ok(CopyDest::Unparsed);
    };
    if copy_verbs(&plain(&outside)) != copy_verbs(&plain(&hidden)) {
        return Ok(CopyDest::Unparsed);
    }
    Ok(copy_dest::verdict(&outside, inputs))
}
