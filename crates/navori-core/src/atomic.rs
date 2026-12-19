//! `lib/primitives/atomic.ts` (`writeFileAtomic`) and the random values the ported primitives
//! draw from Node's `crypto`, read from the OS (`platform::rand`).

use crate::contain::{Kind, Scope};
use crate::fs_write;
use crate::platform::fsmeta::OpenOptionsModeExt as _;
use crate::platform::rand;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::Path;

/// `n` random bytes.
///
/// # Errors
/// The OS randomness source cannot be read.
pub fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    rand::fill(&mut bytes)?;
    Ok(bytes)
}

/// `randomUUID()`: a lowercase version 4 UUID.
///
/// # Errors
/// The OS randomness source cannot be read.
pub fn random_uuid() -> io::Result<String> {
    let mut bytes = random_bytes::<16>()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// `writeFileAtomic(dest, content)`: a `.<base>.navori.tmp.<12 hex>` sibling created exclusively
/// (it never follows a link nor reuses an entry) with mode `0o644` (before the umask), written,
/// fsynced and renamed over `dest`. The temporary is removed on any failure. `dest` is admitted
/// under `scope` before anything is created, so a refusal leaves nothing behind.
///
/// # Errors
/// A containment refusal, or any failure to write or rename; the TS throws there.
pub fn write_file_atomic(scope: &Scope, dest: &Path, content: &[u8]) -> io::Result<()> {
    let fs = fs_write::scoped(scope);
    fs.admit(dest, Kind::Write)?;
    let base = dest
        .file_name()
        .ok_or_else(|| io::Error::other("destination has no file name"))?
        .to_string_lossy()
        .into_owned();
    let suffix: String = random_bytes::<6>()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let temporary = dest.with_file_name(format!(".{base}.navori.tmp.{suffix}"));
    let written = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o644);
        let mut file = fs.open_write(&options, &temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs.rename(&temporary, dest)
    })();
    if written.is_err() {
        let _ = fs.remove_file(&temporary);
    }
    written
}

/// Native-only (#1990): replaces `dest` with `content` keeping its permission bits, only while it
/// still is the regular file (not a link) holding exactly `expected`. The temporary is created
/// with the original mode (set again after creation, so the umask cannot drop an exec bit); the
/// kind, identity (dev/ino) and bytes of `dest` are checked again right before the rename.
///
/// # Errors
/// A containment refusal, `InvalidData` when `dest` is not the file that was read (a link,
/// replaced or edited since), or any failure to write or rename. The temporary is removed.
pub fn replace_file_checked(
    scope: &Scope,
    dest: &Path,
    content: &[u8],
    expected: &[u8],
) -> io::Result<()> {
    use crate::platform::fsmeta;
    let fs = fs_write::scoped(scope);
    fs.admit(dest, Kind::Write)?;
    let changed = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the hook changed since it was read",
        )
    };
    let inspect = || -> io::Result<(Option<u32>, Option<fsmeta::FileIdentity>)> {
        let meta = std::fs::symlink_metadata(dest)?;
        if !meta.is_file() || meta.file_type().is_symlink() || std::fs::read(dest)? != expected {
            return Err(changed());
        }
        Ok((fsmeta::mode_bits(&meta), fsmeta::file_identity(&meta)))
    };
    let (mode, identity) = inspect()?;
    let base = dest
        .file_name()
        .ok_or_else(|| io::Error::other("destination has no file name"))?
        .to_string_lossy()
        .into_owned();
    let suffix: String = random_bytes::<6>()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let temporary = dest.with_file_name(format!(".{base}.navori.tmp.{suffix}"));
    let written = (|| {
        let mode = mode.unwrap_or(0o644);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(mode);
        let mut file = fs.open_write(&options, &temporary)?;
        fsmeta::set_mode_scoped(&fs, &temporary, mode)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        let (_, again) = inspect()?;
        if again != identity {
            return Err(changed());
        }
        fs.rename(&temporary, dest)
    })();
    if written.is_err() {
        let _ = fs.remove_file(&temporary);
    }
    written
}
