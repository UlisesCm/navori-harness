//! subagent-no-background.sh's two shell-lane rules over the shared inert transforms.

use std::sync::LazyLock;

use regex::Regex;

use crate::runner::Failure;
use crate::shell::Locale;
use crate::shell::inert::{self, Rules};

pub(super) use crate::shell::inert::CMD_MAX;

struct Policy {
    background: Regex,
    detached: Regex,
}

impl Policy {
    fn new(locale: Locale) -> Result<Self, regex::Error> {
        Ok(Self {
            background: locale.ere(r"(^|[^&>|<\\])&([^&>]|$)")?,
            detached: locale.ere(
                r"^[[:space:]]*(((sudo|env|time|command|exec)[[:space:]]+)+)?(nohup|setsid|disown)([[:space:]]|$)",
            )?,
        })
    }
}

static UTF8: LazyLock<Result<Policy, regex::Error>> = LazyLock::new(|| Policy::new(Locale::Utf8));
static GNU_UTF8: LazyLock<Result<Policy, regex::Error>> =
    LazyLock::new(|| Policy::new(Locale::GnuUtf8));
static C: LazyLock<Result<Policy, regex::Error>> = LazyLock::new(|| Policy::new(Locale::C));

/// Apply the shared skeleton/live/segment transforms and this hook's two block rules.
pub(super) fn reason(cmd: &str, rules: &Rules) -> Result<Option<String>, Failure> {
    let policy = match rules.locale {
        Locale::Utf8 => &UTF8,
        Locale::GnuUtf8 => &GNU_UTF8,
        Locale::C => &C,
    }
    .as_ref()
    .map_err(|e| Failure(format!("inert policy pattern: {e}")))?;
    let skeleton = match inert::skeleton(cmd, rules).map_err(Failure)? {
        Ok(skeleton) => skeleton,
        Err(reason) => return Ok(Some(reason)),
    };
    let live = inert::live(cmd, &skeleton, rules).map_err(Failure)?;
    let flat = rules
        .remove_quotes(&live.replace('\n', " "))
        .map_err(Failure)?;
    // The `&` rule alone may read a body-free skeleton (0081): a heredoc body fed to an
    // interpreter is data. The detached rule below keeps reading the whole `live`.
    let background = policy.background.is_match(&flat)
        && match inert::body_free(cmd, &skeleton, rules).map_err(Failure)? {
            Some(elided) => policy.background.is_match(
                &rules
                    .remove_quotes(&elided.replace('\n', " "))
                    .map_err(Failure)?,
            ),
            None => true,
        };
    if background {
        return Ok(Some(
            "operador de shell & (segundo plano) dentro de un subagente".to_owned(),
        ));
    }
    let scan = inert::scan(&live, rules).map_err(Failure)?;
    if inert::segments(&scan, rules)
        .map_err(Failure)?
        .iter()
        .any(|segment| policy.detached.is_match(segment))
    {
        return Ok(Some(
            "nohup/setsid/disown dentro de un subagente".to_owned(),
        ));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Policy patterns compile on first use, so nothing at runtime proves they are all valid.
    #[test]
    fn every_policy_pattern_compiles() {
        for locale in [Locale::Utf8, Locale::GnuUtf8, Locale::C] {
            assert!(Policy::new(locale).is_ok(), "{locale:?}");
        }
    }

    /// A broken inert pattern is a failure (fail closed), never "no reason to block".
    #[test]
    fn broken_inert_rules_fail_closed() {
        for locale in [Locale::Utf8, Locale::GnuUtf8, Locale::C] {
            let rules = Rules::broken(locale);
            let reason = reason("sleep 1 &", &rules);
            assert!(reason.is_err(), "{locale:?}: {reason:?}");
        }
    }
}
