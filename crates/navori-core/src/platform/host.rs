//! Facts about the host operating system that callers need as values, not as `cfg`.

/// Whether navori runs on Windows.
#[must_use]
pub const fn is_windows() -> bool {
    cfg!(windows)
}

/// `process.platform` for the hosts the `externalTool.install` matrices name, `None` for any
/// other.
#[must_use]
pub const fn os_key() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("darwin")
    } else if cfg!(target_os = "linux") {
        Some("linux")
    } else if cfg!(windows) {
        Some("win32")
    } else {
        None
    }
}

/// Whether `find -mmin` compares the age exactly (GNU find, Linux) instead of rounding it up to
/// the next full minute (BSD find, macOS).
///
/// Windows has no `find -mmin`; it answers like Linux, the exact comparison.
#[must_use]
pub const fn find_mmin_is_exact() -> bool {
    cfg!(any(target_os = "linux", windows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_matches_its_key() {
        assert_eq!(is_windows(), os_key() == Some("win32"));
        assert_eq!(find_mmin_is_exact(), os_key() != Some("darwin"));
    }
}
