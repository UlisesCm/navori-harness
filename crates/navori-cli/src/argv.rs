//! How the command of an argv is found, the way the frozen TS CLI (citty) finds it.

use std::ffi::{OsStr, OsString};

/// The command an argv selects: the first token that does not start with `-`.
///
/// This is citty's `findSubCommandIndex` for a root command with no value flags (`navori` declares
/// none): every `-`-prefixed token before the command is skipped, `--cwd=/x` and `-y` included,
/// and a bare `--` ends the search with no command at all. A token that is not valid UTF-8 is
/// matched on its raw bytes, so it never panics and never counts as a flag unless it starts with
/// `-`.
///
/// A caller that must catch a command wherever the TS would run it (so it cannot be reached by
/// putting a flag first) compares this, never `args.first()`.
#[must_use]
pub(crate) fn first_command(args: &[OsString]) -> Option<&OsStr> {
    split_command(args).map(|(command, _)| command)
}

/// The command an argv selects and the arguments after it (see [`first_command`] for the rule).
/// Applied again to those arguments it finds the subcommand of a group, which declares no value
/// flags either.
#[must_use]
pub(crate) fn split_command(args: &[OsString]) -> Option<(&OsStr, &[OsString])> {
    for (index, arg) in args.iter().enumerate() {
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            return None;
        }
        if !bytes.starts_with(b"-") {
            return Some((arg.as_os_str(), &args[index + 1..]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    #[test]
    fn skips_leading_flags_and_stops_at_double_dash() {
        let found = |parts: &[&str]| first_command(&argv(parts)).map(OsStr::to_owned);
        assert_eq!(found(&["audit"]), Some("audit".into()));
        assert_eq!(found(&["--yes", "audit"]), Some("audit".into()));
        assert_eq!(found(&["-y", "audit", "--start"]), Some("audit".into()));
        assert_eq!(found(&["--cwd=/x", "audit"]), Some("audit".into()));
        assert_eq!(found(&["--yes", "render", "audit"]), Some("render".into()));
        // citty sees no command after `--`, and a value-less flag is just skipped.
        assert_eq!(found(&["--", "audit"]), None);
        assert_eq!(found(&["--yes"]), None);
        assert_eq!(found(&[]), None);
    }

    #[test]
    fn split_command_returns_what_follows_the_command() -> Result<(), &'static str> {
        let args = argv(&["--yes", "workspace", "--x", "ls"]);
        let (command, rest) = split_command(&args).ok_or("no command")?;
        assert_eq!(command, "workspace");
        assert_eq!(rest, argv(&["--x", "ls"]).as_slice());
        let (sub, tail) = split_command(rest).ok_or("no subcommand")?;
        assert_eq!(sub, "ls");
        assert!(tail.is_empty());
        assert!(split_command(&argv(&["--", "ls"])).is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_token_that_is_not_utf8_never_panics() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        let args = vec![OsString::from("-y"), bad.clone(), OsString::from("audit")];
        assert_eq!(first_command(&args), Some(bad.as_os_str()));
        let flag = OsString::from_vec(vec![b'-', 0xff]);
        let args = vec![flag, OsString::from("audit")];
        assert_eq!(first_command(&args), Some(OsStr::new("audit")));
    }
}
