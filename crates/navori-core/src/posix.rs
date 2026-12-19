//! Node's `path.posix` string functions the ported primitives depend on, kept lexical (no
//! filesystem access), plus the JS `String.prototype.trim` they pair with.

use crate::integrity::is_js_whitespace;

/// `String.prototype.trimEnd`: JS whitespace and line terminators at the end.
pub use crate::integrity::js_trim_end;

/// `String.prototype.trim`: JS whitespace and line terminators at both ends.
#[must_use]
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// `path.posix.normalize`: collapses `//`, `.` and `..` (kept above a relative root), keeps a
/// trailing `/`, and turns an empty result into `.` (or `./`, `/`).
#[must_use]
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut out = segments(path, !absolute).join("/");
    if out.is_empty() {
        return match (absolute, trailing) {
            (true, _) => "/".to_owned(),
            (false, true) => "./".to_owned(),
            (false, false) => ".".to_owned(),
        };
    }
    if trailing {
        out.push('/');
    }
    if absolute { format!("/{out}") } else { out }
}

/// `path.posix.basename(path)` (no extension): the last non-slash segment, `""` for `""` or only
/// slashes.
#[must_use]
pub fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// `path.posix.dirname`: everything before the last segment; `.` for none, `/` for the root, and
/// Node's `//` when the path starts with `//` and has no other segment (`//a`).
#[must_use]
pub fn dirname(path: &str) -> &str {
    if path.is_empty() {
        return ".";
    }
    let has_root = path.starts_with('/');
    let bytes = path.as_bytes();
    let mut matched_slash = true;
    let mut end = None;
    for i in (1..bytes.len()).rev() {
        if bytes[i] == b'/' {
            if !matched_slash {
                end = Some(i);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        None if has_root => "/",
        None => ".",
        Some(1) if has_root => "//",
        Some(end) => &path[..end],
    }
}

/// `path.posix.join`: the non-empty parts joined by `/`, then [`normalize`]d.
#[must_use]
pub fn join(parts: &[&str]) -> String {
    let joined: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if joined.is_empty() {
        return ".".to_owned();
    }
    normalize(&joined.join("/"))
}

/// A Windows path in its `/` form (`C:\x` and `\\?\C:\x` become `C:/x`); every other host's text is
/// returned as it is.
fn windows_form(text: &str) -> String {
    if crate::platform::host::is_windows() {
        crate::platform::paths::windows_key(text)
    } else {
        text.to_owned()
    }
}

/// Whether `text` starts with a drive (`C:/`), which only a Windows host reads as absolute.
fn drive_rooted(text: &str) -> bool {
    crate::platform::host::is_windows()
        && text.as_bytes().get(1) == Some(&b':')
        && text.as_bytes().get(2) == Some(&b'/')
        && text.as_bytes()[0].is_ascii_alphabetic()
}

/// Whether `text` is an absolute path on this host: rooted at `/`, or (Windows) at a drive, in
/// either separator.
#[must_use]
pub fn is_absolute(text: &str) -> bool {
    text.starts_with('/') || drive_rooted(&windows_form(text))
}

/// `path.posix.resolve(base, path)` for an absolute `base`: no trailing `/`, `/` at most. On
/// Windows a drive path stays rooted at its drive (`C:/a/b`) instead of gaining a leading `/`.
#[must_use]
pub fn resolve(base: &str, path: &str) -> String {
    let (base, path) = (windows_form(base), windows_form(path));
    let joined = if path.starts_with('/') || drive_rooted(&path) {
        path
    } else {
        format!("{base}/{path}")
    };
    let joined_segments = segments(&joined, false).join("/");
    if drive_rooted(&joined) {
        if joined_segments.contains('/') {
            joined_segments
        } else {
            format!("{joined_segments}/")
        }
    } else {
        format!("/{joined_segments}")
    }
}

/// `path.posix.relative(from, to)` for two [`resolve`]d paths.
#[must_use]
pub fn relative(from: &str, to: &str) -> String {
    let (from, to) = (windows_form(from), windows_form(to));
    let from: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|s| !s.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let ups = std::iter::repeat_n("..", from.len() - common);
    ups.chain(to[common..].iter().copied())
        .collect::<Vec<_>>()
        .join("/")
}

/// Node's `normalizeString`: the segment stack of `path`, `..` kept only above a relative root.
fn segments(path: &str, allow_above_root: bool) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else if allow_above_root {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{basename, dirname, join, normalize, relative, resolve};

    #[cfg(windows)]
    #[test]
    fn windows_drive_paths_stay_rooted_at_their_drive() {
        assert_eq!(resolve(r"C:\base", r"D:\x\..\y"), "D:/y");
        assert_eq!(resolve(r"C:\base", "sub/f"), "C:/base/sub/f");
        assert_eq!(resolve("C:/base", r"\\?\C:\a\b"), "C:/a/b");
        assert_eq!(resolve("C:/base", "/"), "/");
        assert_eq!(relative(r"C:\a", r"C:\a\b\c"), "b/c");
    }

    #[cfg(unix)]
    #[test]
    fn a_unix_host_never_reads_a_drive_prefix() {
        assert_eq!(resolve("/base", "C:/x"), "/base/C:/x");
    }

    #[test]
    fn basename_and_dirname_match_node_posix() {
        // Expected values from `node -p` on `path.posix.basename` / `dirname`.
        assert_eq!(dirname("/.git"), "/");
        assert_eq!(basename("/.git"), ".git");
        assert_eq!(dirname("/a/b/"), "/a");
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("a/b//c"), "a/b/");
        assert_eq!(dirname("a"), ".");
        assert_eq!(basename("a"), "a");
        assert_eq!(dirname("/"), "/");
        assert_eq!(basename("/"), "");
        assert_eq!(dirname("//"), "/");
        assert_eq!(dirname("//a"), "//");
        assert_eq!(dirname(""), ".");
        assert_eq!(basename(""), "");
        assert_eq!(dirname("a/"), ".");
    }

    #[test]
    fn matches_node_posix() {
        assert_eq!(normalize(""), ".");
        assert_eq!(normalize("./"), "./");
        assert_eq!(normalize("a/../.."), "..");
        assert_eq!(normalize("../a/../../b/"), "../../b/");
        assert_eq!(normalize("/../a//b/."), "/a/b");
        assert_eq!(join(&[".", "/abs"]), "abs");
        assert_eq!(join(&["..", "x"]), "../x");
        assert_eq!(resolve("/r", "../x/./y/"), "/x/y");
        assert_eq!(resolve("/r", "/"), "/");
        assert_eq!(relative("/r", "/r"), "");
        assert_eq!(relative("/r", "/r/..x/l"), "..x/l");
        assert_eq!(relative("/r/a", "/r/b"), "../b");
    }
}
