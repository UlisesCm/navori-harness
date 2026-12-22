//! Helpers shared by the hook test targets that compare against the live shell.

#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::error::Error;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use navori_hooks::shell::capture::ShellDialect;

/// Identify the actual oracle binary; unsupported diagnostic dialects fail instead of guessing.
///
/// The probe runs `/bin/bash --version` under `LC_ALL=C` without `LANGUAGE`, so a translated
/// banner ("GNU bash, versión …") cannot hide the binary. Only this probe pins the locale: the
/// shell under test keeps the environment each case gives it.
pub fn bash_dialect() -> Result<ShellDialect, Box<dyn Error>> {
    static DIALECT: OnceLock<Result<ShellDialect, String>> = OnceLock::new();
    let result = DIALECT.get_or_init(|| {
        let output = Command::new("/bin/bash")
            .arg("--version")
            .env("LC_ALL", "C")
            .env_remove("LANGUAGE")
            .output()
            .map_err(|error| error.to_string())?;
        let version = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && version.starts_with("GNU bash, version 3.") {
            Ok(ShellDialect::Bash3)
        } else if output.status.success() && version.starts_with("GNU bash, version 5.") {
            Ok(ShellDialect::Bash5)
        } else {
            Err(format!("unsupported oracle Bash dialect: {version}"))
        }
    });
    result
        .as_ref()
        .copied()
        .map_err(|error| error.clone().into())
}

#[cfg(unix)]
/// Install `body` at `path` as an executable that this process never held open for writing.
/// Tests run on parallel threads that fork: a write descriptor open here at that moment lives
/// on in the forked child until its exec, and running `path` in that window fails with ETXTBSY
/// ("Text file busy"). `/bin/cp` writes the file in its own process, which never forks.
pub fn install_executable(path: &Path, body: &str, mode: u32) -> Result<(), Box<dyn Error>> {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".staged");
    let staged = PathBuf::from(staged);
    fs::write(&staged, body)?;
    let status = Command::new("/bin/cp").arg(&staged).arg(path).status()?;
    fs::remove_file(&staged)?;
    if !status.success() {
        return Err(format!("cp exited with {status}").into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}
