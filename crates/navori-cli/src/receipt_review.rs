//! `navori receipt review begin|seal|preflight <feature>`, native (spec 0070 T3): the producer
//! evidence for `review_<feature>.json`. The decision lives in
//! [`navori_core::handoff::review_produce`] and
//! [`navori_core::handoff::review_edit_binding`]; this file is argv, config, environment and
//! output. Anything citty might read differently or that Rust does not model returns `None`
//! before any output or write, and the invocation goes to the TS.

use std::ffi::OsString;
use std::process::ExitCode;

use navori_core::handoff::review_edit_binding::{Host, preflight_review_edits};
use navori_core::handoff::review_produce::{
    Rendered, Request, begin_review, render_begin, render_preflight, render_resolve_error,
    render_seal, seal_review,
};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use navori_core::state_files::{Refusal, resolve_state_root};

use crate::handoff::{LeafOptions, parse_leaf, print_warnings, receipt_target_gate};
use crate::native_io::{Output, read_config};
use crate::{NativeCall, Outcome};

/// The leaf being run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Leaf {
    Begin,
    Seal,
    Preflight,
}

impl Leaf {
    fn name(self) -> &'static str {
        match self {
            Self::Begin => "begin",
            Self::Seal => "seal",
            Self::Preflight => "preflight",
        }
    }

    /// The string options the leaf declares.
    fn strings(self) -> &'static [&'static str] {
        match self {
            Self::Begin => &["target", "dir", "cwd"],
            Self::Seal => &["target", "dir", "cwd", "nonce"],
            Self::Preflight => &["cwd", "host-cwd"],
        }
    }
}

/// `receipt review begin`.
#[must_use]
pub fn run_begin(call: &NativeCall<'_>) -> Outcome {
    crate::outcome(run(call.args, Leaf::Begin))
}

/// `receipt review seal`.
#[must_use]
pub fn run_seal(call: &NativeCall<'_>) -> Outcome {
    crate::outcome(run(call.args, Leaf::Seal))
}

/// `receipt review preflight`.
#[must_use]
pub fn run_preflight(call: &NativeCall<'_>) -> Outcome {
    crate::outcome(run(call.args, Leaf::Preflight))
}

fn run(args: &[OsString], leaf: Leaf) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let process_cwd = std::env::current_dir().ok()?;
    let out = execute(&argv, leaf, process_cwd.to_str()?)?;
    Some(out.emit())
}

/// The buffered result of one invocation; `None` hands it to the TS.
fn execute(argv: &[&str], leaf: Leaf, process_cwd: &str) -> Option<Output> {
    let [receipt, review, name, rest @ ..] = argv else {
        return None;
    };
    if (*receipt, *review, *name) != ("receipt", "review", leaf.name()) || rest.contains(&"--") {
        return None;
    }
    let options = parse_leaf(rest, leaf.strings())?;
    // citty's missing required argument is its usage error: the TS's.
    let feature = options.feature?;
    let env = process_env();
    let host = Host {
        process_cwd,
        env: &env,
        runner: &RealRunner,
    };
    if leaf == Leaf::Preflight {
        let cwd = options.get("cwd").unwrap_or(process_cwd);
        let result = preflight_review_edits(&host, cwd, feature, options.get("host-cwd")?).ok()?;
        return Some(output(
            Output::default(),
            render_preflight(&result, options.json),
        ));
    }
    produce(leaf, feature, &options, &host)
}

/// `begin` and `seal`: `resolveReceiptOptions(args)` and the producer call.
fn produce(
    leaf: Leaf,
    feature: &str,
    options: &LeafOptions<'_>,
    host: &Host<'_>,
) -> Option<Output> {
    let json = options.json;
    // citty's missing required `--nonce` is its usage error: the TS's.
    let nonce = if leaf == Leaf::Seal {
        Some(options.get("nonce")?)
    } else {
        None
    };
    let cwd = options.get("cwd").unwrap_or(host.process_cwd);
    let root = match resolve_state_root(cwd, host.process_cwd, feature, options.get("dir")) {
        Ok(root) => root,
        // The command catches what `resolveReceiptOptions` throws and prints it.
        Err(Refusal::Message(message)) => {
            return Some(output(
                Output::default(),
                render_resolve_error(&message, json),
            ));
        }
        Err(Refusal::Unmodeled) => return None,
    };
    let config = read_config(&root.cwd)??;
    let (target, gate) = receipt_target_gate(&config, options.get("target"))?;
    let request = Request {
        host: *host,
        cwd: &root.cwd,
        feature,
        dir: &root.dir,
        target: &target,
        gate: &gate,
    };
    let rendered = match leaf {
        Leaf::Seal => render_seal(&seal_review(&request, nonce?).ok()?, json),
        _ => render_begin(&begin_review(&request).ok()?, json),
    };
    let mut out = Output::default();
    print_warnings(&mut out, &config);
    Some(output(out, rendered))
}

fn output(mut out: Output, rendered: Rendered) -> Output {
    out.stdout = rendered.stdout;
    out.code = rendered.code;
    out
}

#[cfg(test)]
mod tests {
    use super::{Leaf, execute};

    #[test]
    fn only_the_certain_shapes_run_here() {
        let cwd = "/";
        for delegated in [
            &["receipt", "review", "begin"][..],
            &["receipt", "review", "begin", "f", "--help"],
            &["receipt", "review", "begin", "f", "--target"],
            &["receipt", "review", "begin", "f", "--", "x"],
            &["receipt", "review", "begin", "f", "--nonce", "n"],
            &["receipt", "review", "seal", "f"],
            &["receipt", "review", "seal", "f", "--target=a", "--target=b"],
            &["receipt", "review", "preflight", "f"],
            &["receipt", "review", "preflight", "f", "--host-cwd", "-x"],
            &["receipt", "review", "begin", "f", "--no-json"],
        ] {
            let leaf = match delegated.get(2) {
                Some(&"seal") => Leaf::Seal,
                Some(&"preflight") => Leaf::Preflight,
                _ => Leaf::Begin,
            };
            assert!(execute(delegated, leaf, cwd).is_none(), "{delegated:?}");
        }
        // The leaf name must be the one the manifest entry selected.
        assert!(execute(&["receipt", "review", "seal", "f"], Leaf::Begin, cwd).is_none());
    }
}
