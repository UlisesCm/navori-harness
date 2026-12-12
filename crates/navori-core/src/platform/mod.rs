//! The one place where the operating system shows through (spec: `solution_windows`, PR W0).
//!
//! Production code outside this module never writes `#[cfg(unix)]`, `cfg!(windows)`,
//! `target_os`, `target_family` or `std::os::{unix,windows}`: the ast-grep rule
//! `os-cfg-only-in-platform` enforces it, with an allowlist of the files that predate the module
//! (the list only shrinks). Each public function states its Unix and its Windows semantics.
//!
//! Not here yet, on purpose: `errno` and `signals`. Their tables live in `fs.rs` (errno text) and
//! `gate/run.rs` (signal names and the group relay); copying them now would duplicate them, so
//! they move into this module together with their call sites in PR W.

pub mod env;
pub mod eol;
pub mod fsmeta;
pub mod os_str;
pub mod paths;
pub mod proc;
