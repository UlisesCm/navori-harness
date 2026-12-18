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

/// `os.tmpdir()` over `env`.
///
/// Unix: `TMPDIR`, else `TMP`, else `TEMP` (empty counts as unset), else `/tmp`; one trailing `/`
/// is dropped when the path is longer than one character. Windows: `TEMP`, else `TMP`, else
/// `%SystemRoot%\temp` (`%windir%`), with one trailing separator dropped unless the path is a
/// drive root like `C:\`.
#[must_use]
pub fn temp_dir(env: &[(OsString, OsString)]) -> PathBuf {
    let var = |name: &str| get(env, name).filter(|value| !value.is_empty());
    if cfg!(windows) {
        let text = var("TEMP")
            .or_else(|| var("TMP"))
            .map(|value| value.to_string_lossy().into_owned())
            .or_else(|| {
                var("SystemRoot")
                    .or_else(|| var("windir"))
                    .map(|root| format!("{}\\temp", root.to_string_lossy()))
            })
            .unwrap_or_else(|| "C:\\Windows\\temp".to_owned());
        let drive_root = text.len() == 3 && text.ends_with(":\\");
        if text.len() > 1 && !drive_root && text.ends_with(['\\', '/']) {
            return PathBuf::from(&text[..text.len() - 1]);
        }
        return PathBuf::from(text);
    }
    let mut bytes = var("TMPDIR")
        .or_else(|| var("TMP"))
        .or_else(|| var("TEMP"))
        .unwrap_or_else(|| OsStr::new("/tmp"))
        .as_encoded_bytes()
        .to_vec();
    if bytes.len() > 1 && bytes.last() == Some(&b'/') {
        bytes.pop();
    }
    PathBuf::from(super::os_str::from_bytes(bytes))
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

    #[cfg(unix)]
    #[test]
    fn unix_temp_dir_falls_back_through_the_variables() {
        assert_eq!(temp_dir(&env(&[])), PathBuf::from("/tmp"));
        assert_eq!(
            temp_dir(&env(&[("TEMP", "/t"), ("TMP", "/m")])),
            PathBuf::from("/m")
        );
        assert_eq!(temp_dir(&env(&[("TMPDIR", "/x/")])), PathBuf::from("/x"));
        assert_eq!(temp_dir(&env(&[("TMPDIR", "/")])), PathBuf::from("/"));
        assert_eq!(
            temp_dir(&env(&[("TMPDIR", ""), ("TMP", "/m")])),
            PathBuf::from("/m")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_temp_dir_prefers_temp() {
        assert_eq!(
            temp_dir(&env(&[("TEMP", r"C:\t\"), ("TMP", r"C:\m")])),
            PathBuf::from(r"C:\t")
        );
        assert_eq!(temp_dir(&env(&[("TMP", r"C:\")])), PathBuf::from(r"C:\"));
        assert_eq!(
            temp_dir(&env(&[("SystemRoot", r"C:\Windows")])),
            PathBuf::from(r"C:\Windows\temp")
        );
    }
}
