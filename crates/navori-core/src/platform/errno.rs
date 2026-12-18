//! The errno numbers Node names its filesystem errors by, and how an `io::Error` maps onto them.
//!
//! The values are those of Linux, except `ENAMETOOLONG`, `ELOOP` and `ENOTEMPTY`, which take
//! macOS's numbers on every other host (Windows included): the messages depend on the name, not
//! on the number, so Windows only needs the numbers to be distinct.

use std::io;

pub const EPERM: i32 = 1;
pub const ENOENT: i32 = 2;
pub const EIO: i32 = 5;
pub const EBADF: i32 = 9;
pub const EACCES: i32 = 13;
pub const EBUSY: i32 = 16;
pub const EEXIST: i32 = 17;
pub const EXDEV: i32 = 18;
pub const ENOTDIR: i32 = 20;
pub const EISDIR: i32 = 21;
pub const EINVAL: i32 = 22;
pub const ENFILE: i32 = 23;
pub const EMFILE: i32 = 24;
pub const ETXTBSY: i32 = 26;
pub const ENOSPC: i32 = 28;
pub const EROFS: i32 = 30;
#[cfg(target_os = "linux")]
pub const ENAMETOOLONG: i32 = 36;
#[cfg(not(target_os = "linux"))]
pub const ENAMETOOLONG: i32 = 63;
#[cfg(target_os = "linux")]
pub const ELOOP: i32 = 40;
#[cfg(not(target_os = "linux"))]
pub const ELOOP: i32 = 62;
#[cfg(target_os = "linux")]
pub const ENOTEMPTY: i32 = 39;
#[cfg(not(target_os = "linux"))]
pub const ENOTEMPTY: i32 = 66;

/// The errno of `error`, or `None` when it carries no OS code.
///
/// Unix: `raw_os_error`. Windows: the Win32 code translated the way libuv does for the codes
/// navori distinguishes (`ERROR_FILE_NOT_FOUND` is `ENOENT`, `ERROR_ACCESS_DENIED` is `EACCES`,
/// and so on); a Win32 code outside the table has no errno.
#[must_use]
pub fn raw(error: &io::Error) -> Option<i32> {
    let code = error.raw_os_error()?;
    if cfg!(windows) {
        from_win32(code)
    } else {
        Some(code)
    }
}

/// An `io::Error` that [`raw`] reads back as `errno`.
///
/// Unix: `from_raw_os_error`. Windows: the matching Win32 code, or a private code above
/// `0x2000_0000` for an errno with none, so every value round-trips.
#[must_use]
pub fn error(errno: i32) -> io::Error {
    if cfg!(windows) {
        io::Error::from_raw_os_error(to_win32(errno))
    } else {
        io::Error::from_raw_os_error(errno)
    }
}

/// Win32 error code and errno pairs (libuv's `uv_translate_sys_error` for these names).
const WIN32: &[(i32, i32)] = &[
    (2, ENOENT),         // ERROR_FILE_NOT_FOUND
    (3, ENOENT),         // ERROR_PATH_NOT_FOUND
    (5, EACCES),         // ERROR_ACCESS_DENIED
    (6, EBADF),          // ERROR_INVALID_HANDLE
    (4, EMFILE),         // ERROR_TOO_MANY_OPEN_FILES
    (17, EXDEV),         // ERROR_NOT_SAME_DEVICE
    (19, EROFS),         // ERROR_WRITE_PROTECT
    (32, EBUSY),         // ERROR_SHARING_VIOLATION
    (33, EBUSY),         // ERROR_LOCK_VIOLATION
    (80, EEXIST),        // ERROR_FILE_EXISTS
    (87, EINVAL),        // ERROR_INVALID_PARAMETER
    (112, ENOSPC),       // ERROR_DISK_FULL
    (145, ENOTEMPTY),    // ERROR_DIR_NOT_EMPTY
    (183, EEXIST),       // ERROR_ALREADY_EXISTS
    (206, ENAMETOOLONG), // ERROR_FILENAME_EXCED_RANGE
    (267, ENOTDIR),      // ERROR_DIRECTORY
    (1117, EIO),         // ERROR_IO_DEVICE
    (1314, EPERM),       // ERROR_PRIVILEGE_NOT_HELD
    (1921, ELOOP),       // ERROR_CANT_RESOLVE_FILENAME
];

/// Marks the private codes [`to_win32`] invents.
const PRIVATE: i32 = 0x2000_0000;

/// The errno of a Win32 code, as a pure function so every OS can test the table.
#[must_use]
pub fn from_win32(code: i32) -> Option<i32> {
    if let Some(errno) = code
        .checked_sub(PRIVATE)
        .filter(|errno| *errno > 0 && *errno < 256)
    {
        return Some(errno);
    }
    WIN32
        .iter()
        .find(|(win, _)| *win == code)
        .map(|(_, errno)| *errno)
}

/// The Win32 code [`from_win32`] turns back into `errno`.
#[must_use]
pub fn to_win32(errno: i32) -> i32 {
    WIN32
        .iter()
        .find(|(_, number)| *number == errno)
        .map_or(PRIVATE + errno, |(win, _)| *win)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_codes_translate_and_round_trip() {
        assert_eq!(from_win32(2), Some(ENOENT));
        assert_eq!(from_win32(3), Some(ENOENT));
        assert_eq!(from_win32(5), Some(EACCES));
        assert_eq!(from_win32(145), Some(ENOTEMPTY));
        assert_eq!(from_win32(999_999), None);
        for errno in [ENOENT, EACCES, EEXIST, EISDIR, ETXTBSY, ENFILE, EBADF, EIO] {
            assert_eq!(from_win32(to_win32(errno)), Some(errno));
        }
    }

    #[test]
    fn error_reads_back_through_raw() {
        for errno in [ENOENT, EACCES, EISDIR, ENOSPC, ENAMETOOLONG] {
            assert_eq!(raw(&error(errno)), Some(errno));
        }
        assert_eq!(raw(&io::Error::other("no code")), None);
    }
}
