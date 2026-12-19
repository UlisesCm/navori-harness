//! The one place where the operating system shows through (spec: `solution_windows`, PR W0).
//!
//! Production code outside this module never writes `#[cfg(unix)]`, `cfg!(windows)`,
//! `target_os`, `target_family` or `std::os::{unix,windows}`: the ast-grep rule
//! `os-cfg-only-in-platform` enforces it, with an allowlist of the files that predate the module
//! (the list only shrinks). Each public function states its Unix and its Windows semantics.

pub mod env;
pub mod eol;
pub mod errno;
pub mod fsmeta;
pub mod host;
pub mod os_str;
pub mod paths;
pub mod proc;
pub mod rand;
pub mod signals;
