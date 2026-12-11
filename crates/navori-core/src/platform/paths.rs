//! Host paths to portable text keys, and the system paths that differ by OS.

use std::path::Path;

/// The key of a host path: the text stored in manifests, prune lists and owned-path sets.
///
/// Unix: the lossy UTF-8 text, unchanged (a backslash is an ordinary file-name character).
/// Windows: forward slashes, with the verbatim prefix `\\?\` removed (`\\?\UNC\h\s` becomes
/// `//h/s`), so `canonicalize` output and git's `C:/...` output compare equal.
#[must_use]
pub fn to_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        windows_key(&text)
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

/// The Windows rule of [`to_key`] as a pure function, so every OS can test it.
#[must_use]
pub fn windows_key(text: &str) -> String {
    let unified = text.replace('\\', "/");
    if let Some(rest) = unified.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    match unified.strip_prefix("//?/") {
        Some(rest) => rest.to_owned(),
        None => unified,
    }
}

/// Converts an MSYS/Git Bash drive path (`/c/Users/me`) to the Windows form (`C:/Users/me`).
///
/// Pure text, the same on every OS; `None` when `text` is not a drive path (`/c` alone or
/// `/c/...` is one, `/cache` is not).
#[must_use]
pub fn from_msys(text: &str) -> Option<String> {
    let rest = text.strip_prefix('/')?;
    let mut chars = rest.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if !(tail.is_empty() || tail.starts_with('/')) {
        return None;
    }
    let tail = if tail.is_empty() { "/" } else { tail };
    Some(format!("{}:{tail}", drive.to_ascii_uppercase()))
}

/// The null device as a path string.
///
/// Unix: `/dev/null`. Windows: `NUL`, which `File::open`/`create` accept; as a git config value
/// (`core.hooksPath`) Git for Windows also understands `/dev/null` (unverified, to test in W).
#[must_use]
pub fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_key_strips_verbatim_and_flips_slashes() {
        assert_eq!(windows_key(r"\\?\C:\repo\a.md"), "C:/repo/a.md");
        assert_eq!(windows_key(r"\\?\UNC\host\share\a"), "//host/share/a");
        assert_eq!(windows_key("C:/repo/a"), "C:/repo/a");
    }

    #[test]
    fn msys_drive_paths_convert() {
        assert_eq!(from_msys("/c/Users/me").as_deref(), Some("C:/Users/me"));
        assert_eq!(from_msys("/d").as_deref(), Some("D:/"));
        assert_eq!(from_msys("/cache/x"), None);
        assert_eq!(from_msys("C:/x"), None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_key_is_the_text() {
        assert_eq!(to_key(Path::new("/a/b\\c")), "/a/b\\c");
        assert_eq!(null_device(), "/dev/null");
    }

    #[cfg(windows)]
    #[test]
    fn windows_key_of_a_host_path() {
        assert_eq!(to_key(Path::new(r"C:\repo\a.md")), "C:/repo/a.md");
        assert_eq!(null_device(), "NUL");
    }
}
