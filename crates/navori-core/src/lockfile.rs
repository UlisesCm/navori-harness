//! Port of `withFileLock` (`lib/primitives/lockfile.ts`): the advisory lock file the TS and Rust
//! share, so a TS-held lock blocks Rust and the reverse (spec 0070 R2).
//!
//! The lock is a file created with `O_EXCL` whose content is the holder's pid. A lock older than
//! the stale threshold is taken over by renaming it to a unique name (atomic: one racer wins) and
//! deleting that; a contended lock is polled every 50 ms until the wait timeout.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// `DEFAULT_TIMEOUT_MS`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(5_000);
/// `DEFAULT_STALE_MS`.
pub const DEFAULT_STALE: Duration = Duration::from_millis(30_000);
const POLL: Duration = Duration::from_millis(50);

/// Wait budget and stale threshold of one acquisition (`LockOptions`).
#[derive(Debug, Clone, Copy)]
pub struct LockOptions {
    /// How long to wait on a held lock before giving up.
    pub timeout: Duration,
    /// Age after which a held lock is taken over.
    pub stale: Duration,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            stale: DEFAULT_STALE,
        }
    }
}

/// Why [`with_file_lock`] did not run its closure.
#[derive(Debug)]
pub enum LockError {
    /// `LockTimeoutError`: the lock stayed held past the timeout.
    Timeout,
    /// Any other failure creating the lock file.
    Io(io::Error),
}

/// Releases the lock on drop: closes the descriptor, then removes the file (best effort; a
/// leftover lock is reclaimed by the stale check).
struct Held {
    path: PathBuf,
    file: Option<File>,
}

impl Drop for Held {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = crate::fs_write::remove_transient(&self.path);
    }
}

/// Whether the lock at `path` is older than `stale`; a vanished lock or a clock in the past is not.
fn is_stale(path: &Path, stale: Duration) -> io::Result<bool> {
    let modified = fs::metadata(path)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > stale))
}

/// Steals a stale lock: rename to a unique name first, so of two racers exactly one wins.
fn steal(path: &Path) -> io::Result<()> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut stolen = path.as_os_str().to_owned();
    stolen.push(format!(".{}.{millis}.stale", std::process::id()));
    let stolen = PathBuf::from(stolen);
    crate::fs_write::rename_transient(path, &stolen)?;
    let _ = crate::fs_write::remove_transient(&stolen);
    Ok(())
}

/// Acquires the lock at `lock_path`, runs `f`, releases it (also when `f` panics).
///
/// # Errors
/// [`LockError::Timeout`] after `options.timeout` of contention; [`LockError::Io`] for a lock file
/// that cannot be created for another reason than it already existing.
pub fn with_file_lock<T>(
    lock_path: &Path,
    options: LockOptions,
    f: impl FnOnce() -> T,
) -> Result<T, LockError> {
    let start = Instant::now();
    let file = loop {
        match crate::fs_write::create_new_transient(lock_path) {
            Ok(mut file) => {
                // Breadcrumb for stuck locks; the file's existence is what matters.
                let _ = file.write_all(format!("{}\n", std::process::id()).as_bytes());
                break file;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            // Windows answers "access denied" while the holder's lock file is being deleted: that
            // is contention too, so wait and retry until the timeout.
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && crate::platform::host::is_windows() => {}
            Err(error) => return Err(LockError::Io(error)),
        }
        match is_stale(lock_path, options.stale) {
            // Stolen or vanished: retry at once. A steal that lost the race (the source is gone)
            // retries too; any other failure waits, so it ends at the timeout instead of
            // spinning (the TS spins; the lock is never wrongly granted either way).
            Ok(true) => match steal(lock_path) {
                Ok(()) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {}
            },
            Err(_) => continue,
            Ok(false) => {}
        }
        if start.elapsed() > options.timeout {
            return Err(LockError::Timeout);
        }
        thread::sleep(POLL);
    };
    let _held = Held {
        path: lock_path.to_owned(),
        file: Some(file),
    };
    Ok(f())
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use super::{LockError, LockOptions, with_file_lock};
    use std::fs::{self, File};
    use std::time::{Duration, SystemTime};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("navori-lock-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn runs_and_releases() {
        let dir = scratch("free");
        let lock = dir.join("x.lock");
        let ran = with_file_lock(&lock, LockOptions::default(), || {
            assert_eq!(
                fs::read_to_string(&lock).expect("lock exists"),
                format!("{}\n", std::process::id())
            );
            7
        });
        assert!(matches!(ran, Ok(7)));
        assert!(!lock.exists());
    }

    #[test]
    fn a_fresh_lock_times_out_and_is_left_alone() {
        let dir = scratch("held");
        let lock = dir.join("x.lock");
        fs::write(&lock, "1\n").expect("seed");
        let options = LockOptions {
            timeout: Duration::from_millis(120),
            stale: Duration::from_secs(30),
        };
        let ran = with_file_lock(&lock, options, || ());
        assert!(matches!(ran, Err(LockError::Timeout)));
        assert!(lock.exists());
    }

    #[test]
    fn a_stale_lock_is_taken_over() {
        let dir = scratch("stale");
        let lock = dir.join("x.lock");
        let file = File::create(&lock).expect("seed");
        file.set_modified(SystemTime::now() - Duration::from_secs(60))
            .expect("age the lock");
        let ran = with_file_lock(&lock, LockOptions::default(), || "ok");
        assert!(matches!(ran, Ok("ok")));
        assert!(!lock.exists());
        let leftovers: Vec<_> = fs::read_dir(&dir).expect("dir").collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn releases_when_the_closure_panics() {
        let dir = scratch("panic");
        let lock = dir.join("x.lock");
        let caught = std::panic::catch_unwind(|| {
            let _ = with_file_lock(&lock, LockOptions::default(), || panic!("boom"));
        });
        assert!(caught.is_err());
        assert!(!lock.exists());
    }
}
