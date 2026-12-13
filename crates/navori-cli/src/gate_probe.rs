//! `navori gate probe [--index|--clean] [--cwd <dir>]`, native (spec 0059 D33, R56).
//!
//! Exit 0 on a cached green `fast` (or covering `full`) for these bytes, 1 otherwise; it never
//! runs the chain and writes nothing. The only output is the advisory config warnings
//! `readConfig` prints on stderr. Whatever Rust cannot reproduce exactly — an argv citty might
//! read differently, a config or record [`js_json`](navori_core::js_json) does not model —
//! returns `None` before any output, and the invocation goes to the TS.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use lexopt::Arg;
use navori_core::config;
use navori_core::gate::cache::{self, Commands, Context, GATE_DIR, Probe, ProbeMode};
use navori_core::js_json::JsValue;
use navori_core::process::Env;
use navori_core::state_root::{checkout_root, contained_dir};

/// What the TS command reads from the flags.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    index: bool,
    clean: bool,
    /// `--full` (spec 0075): a green `full` for the clean tree; Rust-only.
    full: bool,
    cwd: Option<OsString>,
}

impl Options {
    fn mode(&self) -> ProbeMode {
        if self.clean {
            ProbeMode::Clean
        } else if self.index {
            ProbeMode::Index
        } else {
            ProbeMode::Working
        }
    }
}

/// Flags after `gate probe`; `None` for any shape whose citty reading is not certain.
fn parse(rest: &[OsString]) -> Option<Options> {
    let mut options = Options::default();
    let mut parser = lexopt::Parser::from_args(rest.iter().cloned());
    while let Some(arg) = parser.next().ok()? {
        let name = match arg {
            Arg::Long(name) => name.to_owned(),
            // citty declares no positionals here: they are ignored.
            Arg::Value(_) => continue,
            Arg::Short(_) => return None,
        };
        match name.as_str() {
            "index" | "clean" | "full" => {
                if parser.optional_value().is_some() {
                    return None;
                }
                match name.as_str() {
                    "index" => options.index = true,
                    "clean" => options.clean = true,
                    _ => options.full = true,
                }
            }
            "cwd" if options.cwd.is_none() => {
                let value = parser.value().ok()?;
                let text = value.as_encoded_bytes();
                if text.is_empty() || text.starts_with(b"-") {
                    return None;
                }
                options.cwd = Some(value);
            }
            _ if ignorable_long(&name)
                && !matches!(name.as_str(), "index" | "clean" | "full" | "cwd") =>
            {
                let _ = parser.optional_value();
            }
            _ => return None,
        }
    }
    Some(options)
}

/// A long flag the command does not declare, which citty ignores (not a help request or a
/// `--no-<flag>` negation, whose reading is the TS's).
pub(crate) fn ignorable_long(name: &str) -> bool {
    name != "help" && !name.starts_with("no-")
}

/// `qualityGate.<kind>` of the parsed config; `Err` for a string Rust would re-encode.
fn command(data: &JsValue, kind: &str) -> Result<Option<String>, ()> {
    let JsValue::Object(root) = data else {
        return Ok(None);
    };
    let Some(JsValue::Object(gate)) = root.get("qualityGate") else {
        return Ok(None);
    };
    match gate.get(kind) {
        Some(JsValue::String(text)) => text.to_rust().map(Some).ok_or(()),
        _ => Ok(None),
    }
}

/// What `gate probe` answers: exit code, stdout line (only `--full` prints one) and stderr lines.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub code: u8,
    pub stdout: Option<String>,
    pub warnings: Vec<String>,
}

/// The one stdout line of `gate probe --full` on a miss.
const FULL_MISS: &str = "navori gate probe --full: no green full gate for the current tree";

/// Exit code and stderr lines, or `None` to delegate.
pub(crate) fn probe(
    cwd: &Path,
    process_cwd: &Path,
    env: &Env,
    mode: ProbeMode,
) -> Option<(u8, Vec<String>)> {
    let answer = answer(cwd, process_cwd, env, mode, false)?;
    Some((answer.code, answer.warnings))
}

/// [`probe`] for any mode, `full` being spec 0075's `--full`. `qualityGate.reuseGreen: false`
/// answers a miss everywhere.
pub(crate) fn answer(
    cwd: &Path,
    process_cwd: &Path,
    env: &Env,
    mode: ProbeMode,
    full: bool,
) -> Option<Answer> {
    let miss = |warnings: Vec<String>| Answer {
        code: 1,
        stdout: full.then(|| FULL_MISS.to_owned()),
        warnings,
    };
    let Ok(repo) = checkout_root(cwd, process_cwd, env) else {
        return Some(miss(Vec::new()));
    };
    if contained_dir(&repo, GATE_DIR).is_err() {
        return Some(miss(Vec::new()));
    }
    let Ok(bytes) = fs::read(repo.join("navori.config.json")) else {
        return Some(miss(Vec::new()));
    };
    let config = config::read(&bytes).ok()?;
    if !config::reuse_green(&config.data) {
        return Some(miss(config.warnings));
    }
    if full {
        return Some(match cache::probe_full_clean(cwd, process_cwd, env) {
            Some(hit) => Answer {
                code: 0,
                stdout: Some(format!(
                    "navori gate probe --full: hit (cached {} · log {})",
                    hit.ts, hit.log
                )),
                warnings: config.warnings,
            },
            None => miss(config.warnings),
        });
    }
    let commands = Commands {
        fast: command(&config.data, "fast").ok()?,
        full: command(&config.data, "full").ok()?,
    };
    let ctx = Context {
        repo: &repo,
        process_cwd,
        env,
    };
    let code = match cache::probe_green(mode, &commands, &ctx) {
        Probe::Hit => 0,
        Probe::Miss => 1,
        Probe::Delegate => return None,
    };
    Some(Answer {
        code,
        stdout: None,
        warnings: config.warnings,
    })
}

/// Runs `args` (`gate probe …`); an argv it does not read is an unmodeled stop.
pub fn run(call: &crate::NativeCall<'_>) -> crate::Outcome {
    crate::outcome_or(run_args(call.args), crate::cause::CauseId::GateProbe)
}

/// The argv-level implementation of [`run`].
fn run_args(args: &[OsString]) -> Option<ExitCode> {
    let options = parse(args.get(2..)?)?;
    let process_cwd = std::env::current_dir().ok()?;
    let env = cache::probe_env(std::env::vars_os());
    let cwd = options
        .cwd
        .as_ref()
        .map_or_else(|| process_cwd.clone(), PathBuf::from);
    let answer = answer(&cwd, &process_cwd, &env, options.mode(), options.full)?;
    for line in answer.warnings {
        eprintln!("{line}");
    }
    if let Some(line) = answer.stdout {
        println!("{line}");
    }
    Some(ExitCode::from(answer.code))
}

#[cfg(test)]
mod tests {
    use super::{Options, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    // Covers: R56
    #[test]
    fn reads_only_the_flags_citty_reads_the_same_way() {
        assert_eq!(parse(&argv(&[])), Some(Options::default()));
        let both = parse(&argv(&["--index", "--clean", "--cwd", "x"]));
        assert_eq!(
            both,
            Some(Options {
                index: true,
                clean: true,
                full: false,
                cwd: Some("x".into()),
            })
        );
        assert_eq!(
            parse(&argv(&["--cwd=y"])).and_then(|o| o.cwd),
            Some("y".into())
        );
        assert_eq!(parse(&argv(&["--full"])).map(|o| o.full), Some(true));
        for delegated in [
            &["--full=x"][..],
            &["--clean=false"],
            &["--no-clean"],
            &["--cwd"],
            &["--cwd", "--clean"],
            &["--cwd="],
            &["--cwd", "a", "--cwd", "b"],
            &["-c"],
            &["--help"],
        ] {
            assert_eq!(parse(&argv(delegated)), None, "{delegated:?}");
        }
        // Undeclared long flags and positionals are ignored, as citty does.
        assert!(parse(&argv(&["--force", "extra", "--full"])).is_some_and(|o| o.full));
    }
}
