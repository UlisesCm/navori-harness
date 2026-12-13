//! File creation modes, executable bit, timestamps, identity and links.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::fs_write::OpenWrite as _;

/// Creates (or truncates) `path` for writing, readable only by its owner where the OS allows it.
///
/// Unix: mode `0o600` on creation (an existing file keeps its mode). Windows: no POSIX modes, so a
/// plain create; privacy rests on the ACL inherited from the parent directory (divergence D1).
///
/// It truncates an existing file: a site that must refuse an existing file (`create_new`) keeps its
/// own options and only borrows the mode from here.
///
/// # Errors
///
/// Any error of `OpenOptions::open`.
pub fn create_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open_write(path)
}

/// Creates `path` and its missing parents, the new directories private to the owner where the OS
/// allows it.
///
/// Unix: mode `0o700` for each directory created. Windows: a plain `create_dir_all`; privacy rests
/// on the inherited ACL (divergence D1).
///
/// # Errors
///
/// Any error of `DirBuilder::create`.
pub fn dir_private(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Whether `meta` describes a file with an execute bit; `None` where the OS has no such bit.
///
/// Unix: `Some(mode & 0o111 != 0)`. Windows: `None`, so the caller chooses its own answer (git's
/// index mode, or "not applicable" for doctor); never guess `true` or `false` there.
#[must_use]
pub fn is_executable(meta: &Metadata) -> Option<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        None
    }
}

/// Last modification time as milliseconds since the Unix epoch (negative before it).
///
/// Unix and Windows: `Metadata::modified`, so no `MetadataExt`; `None` if the platform cannot
/// report it. Sub-millisecond precision is dropped on both.
#[must_use]
pub fn mtime_ms(meta: &Metadata) -> Option<i64> {
    let modified = meta.modified().ok()?;
    match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).ok(),
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()
            .map(|ms| -ms),
    }
}

/// A file's identity on its volume: two paths with the same identity are the same file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    /// Device number.
    pub dev: u64,
    /// Inode number.
    pub ino: u64,
}

/// The device and inode of `meta`.
///
/// Unix: `Some`. Windows: `None`, std has no stable file index, so a cache keyed by identity must
/// treat it as a miss (the facts cache is off there, divergence D6).
#[must_use]
pub fn file_identity(meta: &Metadata) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(FileIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(windows)]
    {
        let _ = meta;
        None
    }
}

/// Whether `path` itself (not its target) is a symbolic link or a directory junction.
///
/// Unix: `symlink_metadata().is_symlink()`. Windows: the same call; std marks every reparse point
/// that carries the name-surrogate bit as a link, which includes junctions. A missing path is
/// `Ok(false)`.
///
/// # Errors
///
/// Any `symlink_metadata` error other than `NotFound`.
pub fn is_link(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_symlink()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]
    use super::*;
    use std::io::Write as _;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-fsmeta-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn create_private_writes_and_truncates() {
        let dir = scratch("create");
        let file = dir.join("a");
        create_private(&file).unwrap().write_all(b"long").unwrap();
        create_private(&file).unwrap().write_all(b"x").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
        dir_private(&dir.join("p/q")).unwrap();
        assert!(dir.join("p/q").is_dir());
        dir_private(&dir.join("p/q")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mtime_is_recent_and_missing_link_is_false() {
        let dir = scratch("mtime");
        let file = dir.join("a");
        std::fs::write(&file, b"").unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        assert!(mtime_ms(&meta).unwrap() > 1_600_000_000_000);
        assert!(!is_link(&file).unwrap());
        assert!(!is_link(&dir.join("absent")).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unix_modes_identity_and_symlinks() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = scratch("unix");
        let file = dir.join("a");
        create_private(&file).unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(is_executable(&meta), Some(false));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            is_executable(&std::fs::metadata(&file).unwrap()),
            Some(true)
        );
        assert!(file_identity(&meta).is_some());
        dir_private(&dir.join("d")).unwrap();
        let mode = std::fs::metadata(dir.join("d"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        symlink(&file, dir.join("l")).unwrap();
        assert!(is_link(&dir.join("l")).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_has_no_exec_bit_or_identity() {
        let dir = scratch("windows");
        let file = dir.join("a");
        std::fs::write(&file, b"").unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(is_executable(&meta), None);
        assert_eq!(file_identity(&meta), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
