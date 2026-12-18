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
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptionsExt::mode(&mut options, 0o600);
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
        use std::os::unix::fs::DirBuilderExt;
        DirBuilderExt::mode(&mut builder, 0o700);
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

/// Asks for creation mode `mode` on `options`, before the umask.
///
/// Unix: `OpenOptionsExt::mode`. Windows: nothing (divergence D1); privacy rests on the ACL
/// inherited from the parent directory.
pub fn set_create_mode(options: &mut OpenOptions, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptionsExt::mode(options, mode);
    }
    #[cfg(windows)]
    {
        let _ = (options, mode);
    }
}

/// Asks for creation mode `mode` on every directory `builder` creates, before the umask.
///
/// Unix: `DirBuilderExt::mode`. Windows: nothing (divergence D1).
pub fn set_dir_mode(builder: &mut std::fs::DirBuilder, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        DirBuilderExt::mode(builder, mode);
    }
    #[cfg(windows)]
    {
        let _ = (builder, mode);
    }
}

/// `OpenOptions::mode` for every host: the creation mode on Unix, nothing on Windows. It keeps
/// builder chains as they read today: `OpenOptions::new().write(true).mode(0o600)`.
pub trait OpenOptionsModeExt {
    /// See [`set_create_mode`].
    fn mode(&mut self, mode: u32) -> &mut Self;
}

impl OpenOptionsModeExt for OpenOptions {
    fn mode(&mut self, mode: u32) -> &mut Self {
        set_create_mode(self, mode);
        self
    }
}

/// `DirBuilder::mode` for every host: the creation mode on Unix, nothing on Windows.
pub trait DirBuilderModeExt {
    /// See [`set_dir_mode`].
    fn mode(&mut self, mode: u32) -> &mut Self;
}

impl DirBuilderModeExt for std::fs::DirBuilder {
    fn mode(&mut self, mode: u32) -> &mut Self {
        set_dir_mode(self, mode);
        self
    }
}

/// The permission bits of `meta` (`mode & 0o7777`), `None` where the OS has no POSIX modes.
///
/// Unix: `Some(Permissions::mode() & 0o7777)`. Windows: `None` (divergence D1); callers show
/// "not applicable" or skip the check there.
#[must_use]
pub fn mode_bits(meta: &Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(meta.permissions().mode() & 0o7777)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        None
    }
}

/// Sets the permission bits of `path` to `mode`.
///
/// Unix: `chmod` through [`crate::fs_write::set_permissions`], so the write is recorded. Windows:
/// `Ok(())` without touching anything (divergence D1).
///
/// # Errors
///
/// Any error of `set_permissions`.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        crate::fs_write::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let _ = (path, mode);
        Ok(())
    }
}

/// [`set_mode`] behind a containment scope: `path` is admitted for writing first, so a refusal
/// leaves the file untouched on every platform.
///
/// # Errors
///
/// A containment refusal, or any error of `set_permissions`.
pub fn set_mode_scoped(
    fs: &crate::fs_write::Scoped<'_>,
    path: &Path,
    mode: u32,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs.set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(windows)]
    {
        let _ = mode;
        fs.admit(path, crate::contain::Kind::Write)
    }
}

/// The user id that owns `meta`, `None` where files have no numeric owner.
///
/// Unix: `Some(uid)`. Windows: `None`; the owner is a SID and reading it needs FFI, so callers
/// do not filter by owner there (divergence D7).
#[must_use]
pub fn owner_uid(meta: &Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(meta.uid())
    }
    #[cfg(windows)]
    {
        let _ = meta;
        None
    }
}

/// `stat.mtimeMs`: the modification time in milliseconds since the epoch with its
/// sub-millisecond fraction, `None` if the platform cannot report it.
///
/// Unix: seconds and nanoseconds from `MetadataExt`, exactly as before. Windows: `Metadata::modified`
/// (100 ns ticks), converted the same way.
#[must_use]
pub fn mtime_ms_precise(meta: &Metadata) -> Option<f64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        #[allow(
            clippy::cast_precision_loss,
            reason = "`mtimeMs` is a JS number built from the same seconds and nanoseconds"
        )]
        Some(meta.mtime() as f64 * 1000.0 + meta.mtime_nsec() as f64 / 1e6)
    }
    #[cfg(windows)]
    {
        let modified = meta.modified().ok()?;
        Some(match modified.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_secs_f64() * 1000.0,
            Err(before) => -before.duration().as_secs_f64() * 1000.0,
        })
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

/// A text stamp that changes whenever the file at `meta` is replaced or rewritten: device, inode,
/// size and the modification and change times with nanoseconds.
///
/// Unix: `Some`. Windows: `None`, there is no file identity (divergence D6), so a cache keyed by
/// the stamp is off.
#[must_use]
pub fn stamp(meta: &Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(format!(
            "{}:{}:{}:{}.{}:{}.{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        None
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

    #[test]
    fn mode_helpers_follow_the_host() {
        let dir = scratch("modes");
        let file = dir.join("a");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        set_create_mode(&mut options, 0o640);
        options.open_write(&file).unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        assert!(mtime_ms_precise(&meta).unwrap() > 1_600_000_000_000.0);
        set_mode(&file, 0o600).unwrap();
        let meta = std::fs::metadata(&file).unwrap();
        if cfg!(unix) {
            assert_eq!(mode_bits(&meta), Some(0o600));
            assert!(owner_uid(&meta).is_some());
        } else {
            assert_eq!(mode_bits(&meta), None);
            assert_eq!(owner_uid(&meta), None);
        }
        let mut builder = std::fs::DirBuilder::new();
        set_dir_mode(&mut builder, 0o700);
        builder.create(dir.join("d")).unwrap();
        assert!(dir.join("d").is_dir());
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
