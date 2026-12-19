//! The one place that mutates the filesystem (legacy-cut, design A2).
//!
//! Every wrapper is 1:1 with its `std::fs` mutator (same signature, same errors) and raises the
//! process flag [`wrote`] BEFORE the first mutating call. The CLI's exit function reads it: an
//! unmodeled stop with the flag down proves "nothing was written" (exit 69); with it up the run
//! may have written (exit 72). `clippy.toml` (`disallowed_methods`) forbids the `std::fs` mutators
//! everywhere else, so the proof cannot be bypassed by a new call site.
//!
//! The flag is raised even when the call then fails: a failed `write` may still have truncated.

#![allow(
    clippy::disallowed_methods,
    reason = "the one module that wraps the std::fs mutators"
)]

use crate::contain::{self, Kind, Scope};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static WROTE: AtomicBool = AtomicBool::new(false);

/// Whether any mutation was attempted in this process.
#[must_use]
pub fn wrote() -> bool {
    WROTE.load(Ordering::SeqCst)
}

fn mark() {
    WROTE.store(true, Ordering::SeqCst);
}

/// `std::fs::write`.
///
/// # Errors
/// As `std::fs::write`.
pub fn write<P: AsRef<Path>, C: AsRef<[u8]>>(path: P, contents: C) -> io::Result<()> {
    mark();
    std::fs::write(path, contents)
}

/// `std::fs::rename`.
///
/// # Errors
/// As `std::fs::rename`.
pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<()> {
    mark();
    std::fs::rename(from, to)
}

/// `std::fs::remove_file`.
///
/// # Errors
/// As `std::fs::remove_file`.
pub fn remove_file<P: AsRef<Path>>(path: P) -> io::Result<()> {
    mark();
    std::fs::remove_file(path)
}

/// `std::fs::remove_dir`.
///
/// # Errors
/// As `std::fs::remove_dir`.
pub fn remove_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
    mark();
    std::fs::remove_dir(path)
}

/// `std::fs::remove_dir_all`.
///
/// # Errors
/// As `std::fs::remove_dir_all`.
pub fn remove_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    mark();
    std::fs::remove_dir_all(path)
}

/// `std::fs::create_dir`.
///
/// # Errors
/// As `std::fs::create_dir`.
pub fn create_dir<P: AsRef<Path>>(path: P) -> io::Result<()> {
    // An existing directory is an `AlreadyExists` error and changes nothing.
    if !path.as_ref().exists() {
        mark();
    }
    std::fs::create_dir(path)
}

/// `std::fs::create_dir_all`.
///
/// # Errors
/// As `std::fs::create_dir_all`.
pub fn create_dir_all<P: AsRef<Path>>(path: P) -> io::Result<()> {
    // Only a directory that is missing is a mutation: refreshing under an existing one is not.
    if !path.as_ref().is_dir() {
        mark();
    }
    std::fs::create_dir_all(path)
}

/// `std::fs::copy`.
///
/// # Errors
/// As `std::fs::copy`.
pub fn copy<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<u64> {
    mark();
    std::fs::copy(from, to)
}

/// `std::fs::set_permissions`.
///
/// # Errors
/// As `std::fs::set_permissions`.
pub fn set_permissions<P: AsRef<Path>>(path: P, perm: std::fs::Permissions) -> io::Result<()> {
    mark();
    std::fs::set_permissions(path, perm)
}

/// `std::fs::hard_link`.
///
/// # Errors
/// As `std::fs::hard_link`.
pub fn hard_link<P: AsRef<Path>, Q: AsRef<Path>>(original: P, link: Q) -> io::Result<()> {
    mark();
    std::fs::hard_link(original, link)
}

/// `File::create`.
///
/// # Errors
/// As `File::create`.
pub fn create<P: AsRef<Path>>(path: P) -> io::Result<File> {
    mark();
    File::create(path)
}

/// `File::create_new`.
///
/// # Errors
/// As `File::create_new`.
pub fn create_new<P: AsRef<Path>>(path: P) -> io::Result<File> {
    mark();
    File::create_new(path)
}

/// `OpenOptions::open` for a builder that may write: `options.open_write(path)` raises the flag
/// whatever the builder sets. Read-only opens go through `File::open`.
pub trait OpenWrite {
    /// `OpenOptions::open`, marking the process as having written.
    ///
    /// # Errors
    /// As `OpenOptions::open`.
    fn open_write<P: AsRef<Path>>(&self, path: P) -> io::Result<File>;
}

impl OpenWrite for OpenOptions {
    fn open_write<P: AsRef<Path>>(&self, path: P) -> io::Result<File> {
        mark();
        self.open(path)
    }
}

/// The mutators of [`crate::fs_write`] behind a [`Scope`]: each admits its operands with
/// [`contain::admit`] immediately before the raw call, in the same function, and raises no flag
/// when it refuses (no syscall runs).
///
/// Every use of the raw free functions outside [`Scope::Unscoped`] allowlisted files is a failure
/// of `tests/containment_guard.rs`.
#[derive(Debug, Clone, Copy)]
pub struct Scoped<'a> {
    scope: &'a Scope,
}

/// The mutators of this module, bound to `scope`.
#[must_use]
pub const fn scoped(scope: &Scope) -> Scoped<'_> {
    Scoped { scope }
}

impl Scoped<'_> {
    /// Whether `path` may be touched as `kind` (see [`contain::admit`]).
    ///
    /// # Errors
    /// A `PermissionDenied` error carrying the [`contain::Refusal`].
    pub fn admit(&self, path: &Path, kind: Kind) -> io::Result<()> {
        contain::admit(self.scope, path, kind).map_err(io::Error::from)
    }

    /// [`write`] to a destination that is admitted.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::write`.
    pub fn write<P: AsRef<Path>, C: AsRef<[u8]>>(&self, path: P, contents: C) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Write)?;
        write(path, contents)
    }

    /// [`rename`] of an admitted source onto an admitted destination.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::rename`.
    pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(&self, from: P, to: Q) -> io::Result<()> {
        self.admit(from.as_ref(), Kind::Source)?;
        self.admit(to.as_ref(), Kind::Write)?;
        rename(from, to)
    }

    /// [`remove_file`] of an admitted path (a link is unlinked, never followed).
    ///
    /// # Errors
    /// A refusal, or as `std::fs::remove_file`.
    pub fn remove_file<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Remove)?;
        remove_file(path)
    }

    /// [`remove_dir`] of an admitted path.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::remove_dir`.
    pub fn remove_dir<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Remove)?;
        remove_dir(path)
    }

    /// [`remove_dir_all`] of an admitted path (std does not follow links on the pinned toolchain).
    ///
    /// # Errors
    /// A refusal, or as `std::fs::remove_dir_all`.
    pub fn remove_dir_all<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Remove)?;
        remove_dir_all(path)
    }

    /// [`create_dir`] of an admitted directory; an existing one is an `AlreadyExists` error.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::create_dir`.
    pub fn create_dir<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Dir)?;
        create_dir(path)
    }

    /// [`create_dir_all`] of an admitted directory.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::create_dir_all`.
    pub fn create_dir_all<P: AsRef<Path>>(&self, path: P) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Dir)?;
        create_dir_all(path)
    }

    /// [`copy`] onto an admitted destination (the source is only read).
    ///
    /// # Errors
    /// A refusal, or as `std::fs::copy`.
    pub fn copy<P: AsRef<Path>, Q: AsRef<Path>>(&self, from: P, to: Q) -> io::Result<u64> {
        self.admit(to.as_ref(), Kind::Write)?;
        copy(from, to)
    }

    /// [`set_permissions`] of an admitted path.
    ///
    /// # Errors
    /// A refusal, or as `std::fs::set_permissions`.
    pub fn set_permissions<P: AsRef<Path>>(
        &self,
        path: P,
        perm: std::fs::Permissions,
    ) -> io::Result<()> {
        self.admit(path.as_ref(), Kind::Write)?;
        set_permissions(path, perm)
    }

    /// [`create`] at an admitted destination.
    ///
    /// # Errors
    /// A refusal, or as `File::create`.
    pub fn create<P: AsRef<Path>>(&self, path: P) -> io::Result<File> {
        self.admit(path.as_ref(), Kind::Write)?;
        create(path)
    }

    /// [`create_new`] at an admitted destination.
    ///
    /// # Errors
    /// A refusal, or as `File::create_new`.
    pub fn create_new<P: AsRef<Path>>(&self, path: P) -> io::Result<File> {
        self.admit(path.as_ref(), Kind::Write)?;
        create_new(path)
    }

    /// `options.open_write(path)` at an admitted destination.
    ///
    /// # Errors
    /// A refusal, or as `OpenOptions::open`.
    pub fn open_write<P: AsRef<Path>>(&self, options: &OpenOptions, path: P) -> io::Result<File> {
        self.admit(path.as_ref(), Kind::Write)?;
        options.open_write(path)
    }
}

/// Creates the advisory lock file at `path` exclusively WITHOUT marking: a lock file exists only
/// while its holder runs and is always removed on release, so it is never what an unmodeled stop
/// has to account for (the write it protects marks itself).
///
/// # Errors
/// As `OpenOptions::open` with `create_new`.
pub(crate) fn create_new_transient<P: AsRef<Path>>(path: P) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// `remove_file` for a transient lock file (see [`create_new_transient`]); does not mark.
///
/// # Errors
/// As `std::fs::remove_file`.
pub(crate) fn remove_transient<P: AsRef<Path>>(path: P) -> io::Result<()> {
    std::fs::remove_file(path)
}

/// `rename` for taking over a stale lock file (see [`create_new_transient`]); does not mark.
///
/// # Errors
/// As `std::fs::rename`.
pub(crate) fn rename_transient<P: AsRef<Path>, Q: AsRef<Path>>(from: P, to: Q) -> io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mutation_raises_the_flag_even_when_it_fails() {
        // The flag is process-wide and monotonic; this only checks it is up after a failing call.
        let missing = std::env::temp_dir().join("navori-fs-write-missing/none/file");
        assert!(write(&missing, b"x").is_err());
        assert!(wrote());
    }
}
