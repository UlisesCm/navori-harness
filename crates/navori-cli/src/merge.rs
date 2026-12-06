//! `navori merge <pr> --feature <slug>`, native only (spec 0073, E3): the only autonomous merge.
//!
//! The decision lives in [`navori_core::autonomy::merge`]; this file is argv, the environment and
//! the output. There is no `--force` and no retry: a refusal names the first condition that fails
//! and nothing was merged. Without the TS twin, every shape ends in an exit code.

use std::ffi::OsString;
use std::path::PathBuf;

use navori_core::autonomy::director::Session;
use navori_core::autonomy::live::Live;
use navori_core::autonomy::merge::{Request, run};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;

use crate::backup::parse_leaf;
use crate::help::{ArgDef, ArgKind, CommandDef, Parent};
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

const MERGE: CommandDef = CommandDef {
    name: "merge",
    description: "Merge a PR into an integration branch when every R4 condition holds (director only)",
    args: &[
        ArgDef {
            name: "pr",
            kind: ArgKind::Positional,
            description: "PR number",
        },
        ArgDef {
            name: "feature",
            kind: ArgKind::RequiredString,
            description: "Feature slug the review and the receipt are named by",
        },
        ArgDef {
            name: "cwd",
            kind: ArgKind::String,
            description: "Director checkout (default: current)",
        },
    ],
    sub_commands: &[],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

/// `merge`.
#[must_use]
pub fn run_merge(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(execute(call.args).emit())
}

fn fail(stderr: String) -> Output {
    Output {
        stderr,
        code: 1,
        ..Output::default()
    }
}

fn usage(message: &str) -> Output {
    Output::usage(&MERGE, ROOT, Some(message.to_owned()))
}

fn execute(args: &[OsString]) -> Output {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let rest: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    if rest.iter().any(|a| *a == "--help" || *a == "-h") {
        return Output::usage(&MERGE, ROOT, None);
    }
    let Some(options) = parse_leaf(&rest, &["feature", "cwd"], &[]) else {
        return usage("Invalid arguments.");
    };
    let Some(number) = options.positional else {
        return usage("Missing required positional argument: PR");
    };
    let Ok(pr) = number.parse::<u64>() else {
        return usage(&format!("PR must be a number, got {number}"));
    };
    let Some(feature) = options.get("feature") else {
        return usage("Missing required argument: --feature");
    };
    let cwd = match options.get("cwd") {
        Some(dir) => PathBuf::from(dir),
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(_) => return fail("navori merge: cannot read the current directory\n".to_owned()),
        },
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute());
    let exe = std::env::current_exe().ok();
    let env = process_env();
    let live = Live {
        checkout: &cwd,
        home: home.as_deref(),
        exe: exe.as_deref(),
        env: &env,
        runner: &RealRunner,
        session: Session::from_env(|name| std::env::var(name).ok()),
    };
    match run(&live, &Request { pr, feature }) {
        Ok(done) => {
            let mut stdout = format!(
                "Merged PR #{} at {} into {} ({}).\n",
                done.pr,
                done.sha,
                done.base,
                done.method.as_str()
            );
            for red in &done.tolerated {
                stdout.push_str(&format!("  tolerated known red: {red}\n"));
            }
            Output {
                stdout,
                ..Output::default()
            }
        }
        Err(refusal) => fail(format!("navori merge: {refusal}\n")),
    }
}
