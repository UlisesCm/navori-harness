//! Environment lookups over an explicit `(key, value)` list, the shape of `process::Env`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// The value of `key`; the last entry wins, as the child's environment would resolve it.
///
/// Unix: exact, case-sensitive match. Windows: ASCII case-insensitive (`Path`, `PATH` and `path`
/// are one variable).
#[must_use]
pub fn get<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsStr> {
    env.iter()
        .rev()
        .find(|(name, _)| keys_equal(name, key))
        .map(|(_, value)| value.as_os_str())
}

fn keys_equal(name: &OsStr, key: &str) -> bool {
    if cfg!(windows) {
        name.to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(key))
    } else {
        name == key
    }
}

/// The user's home directory from `env`, or `None` when it is unset or empty.
///
/// Unix: `HOME`. Windows: `HOME` first (set by Git Bash, in MSYS form `/c/Users/me`, converted to
/// `C:/Users/me`), else `USERPROFILE`.
#[must_use]
pub fn home(env: &[(OsString, OsString)]) -> Option<PathBuf> {
    let non_empty = |key: &str| get(env, key).filter(|value| !value.is_empty());
    if cfg!(windows) {
        if let Some(value) = non_empty("HOME") {
            let text = value.to_string_lossy();
            return Some(PathBuf::from(
                super::paths::from_msys(&text).unwrap_or_else(|| text.into_owned()),
            ));
        }
        return non_empty("USERPROFILE").map(PathBuf::from);
    }
    non_empty("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn last_entry_wins() {
        let e = env(&[("A", "1"), ("A", "2")]);
        assert_eq!(get(&e, "A"), Some(OsStr::new("2")));
        assert_eq!(get(&e, "B"), None);
    }

    #[test]
    fn empty_home_is_none() {
        assert_eq!(home(&env(&[("HOME", "")])), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_is_case_sensitive_and_uses_home_only() {
        let e = env(&[("Path", "x"), ("HOME", "/home/me"), ("USERPROFILE", "/u")]);
        assert_eq!(get(&e, "PATH"), None);
        assert_eq!(home(&e), Some(PathBuf::from("/home/me")));
        assert_eq!(home(&env(&[("USERPROFILE", "/u")])), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_is_case_insensitive_with_userprofile_fallback() {
        let e = env(&[("Path", "x")]);
        assert_eq!(get(&e, "PATH"), Some(OsStr::new("x")));
        assert_eq!(
            home(&env(&[("USERPROFILE", r"C:\Users\me")])),
            Some(PathBuf::from(r"C:\Users\me"))
        );
        assert_eq!(
            home(&env(&[("HOME", "/c/Users/me"), ("USERPROFILE", "x")])),
            Some(PathBuf::from("C:/Users/me"))
        );
    }
}
