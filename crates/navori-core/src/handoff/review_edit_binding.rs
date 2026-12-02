//! `lib/handoff/review-edit-binding.ts` (spec 0070 T3): the begin-only edit binding that ties a
//! native reviewer's outputs to its checkout, and the read-only `receipt review preflight` that
//! runs the hook's own reader before the reviewer spends the full gate.
//!
//! Where the TS throws a message of its own (`checkoutRoot`, "not a registered native source
//! worktree") this port answers with that message; where it depends on git failing or on a path
//! Rust cannot read exactly the answer is [`Unmodeled`] and the caller hands the call to the TS
//! before any write.

use std::path::Path;
use std::time::Duration;

use super::Unmodeled;
use super::native_actor::native_actor;
use super::ownership::NativeActor;
use crate::js_json::{JsObject, JsValue};
use crate::posix::{js_trim, resolve};
use crate::process::{Env, ProcessRunner, Request};
use crate::state_files::{Refusal, StateRoot, checkout_root, is_feature_slug};

/// The only state directory a binding accepts (`neutral`).
pub const NEUTRAL_DIR: &str = ".navori/state/handoffs";
const CAPABILITY: &str = "navori:review-edit-binding/v1";
const READER_PATH: &str = "core-assets/hooks/_partials/review-edit-binding.sh";
const READER_OPEN: &str = "<<'NV_REVIEW_EDIT_BINDING'\n";
const READER_CLOSE: &str = "\nNV_REVIEW_EDIT_BINDING";
const HOOK_CALL: &str = "nv_review_edit_binding \"$navori_root\" \"$(payload_field agent_id)\"";
const GIT_BUDGET: Duration = Duration::from_secs(2);
const NODE_BUDGET: Duration = Duration::from_secs(9);

/// `reviewEditIndexName(feature, thread)`.
#[must_use]
pub fn edit_index_name(feature: &str, thread: &str) -> String {
    format!("review_{feature}.{thread}.edit.json")
}

/// `ReviewEditBinding`, parsed: the stamp's `editBinding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditBinding {
    checkout: String,
    git_dir: String,
    common_dir: String,
    target: String,
}

impl EditBinding {
    /// The object the stamp carries, keys in the schema's order.
    #[must_use]
    pub fn to_js(&self) -> JsValue {
        let mut o = JsObject::new();
        o.insert("v", JsValue::Number(1.0));
        o.insert("checkout", JsValue::string(&self.checkout));
        o.insert("gitDir", JsValue::string(&self.git_dir));
        o.insert("commonDir", JsValue::string(&self.common_dir));
        o.insert("stateDir", JsValue::string(NEUTRAL_DIR));
        o.insert("target", JsValue::string(&self.target));
        JsValue::Object(o)
    }
}

/// What `createReviewEditBinding` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    /// `undefined`: not the actual checkout, or not the neutral state directory.
    Skipped,
    /// The binding.
    Binding(EditBinding),
    /// The TS throws this message.
    Thrown(String),
}

/// The inputs both entry points share.
#[derive(Clone, Copy)]
pub struct Host<'a> {
    /// `process.cwd()`.
    pub process_cwd: &'a str,
    /// `process.env`, handed to every child.
    pub env: &'a Env,
    /// Runs git and node.
    pub runner: &'a dyn ProcessRunner,
}

/// `git(cwd, ...args)` of the TS: trimmed stdout; `Err` for a failure the TS reports as
/// "review checkout unavailable" (this port hands those to the TS).
fn git(host: &Host<'_>, cwd: &str, args: &[&str]) -> Result<String, Unmodeled> {
    let mut full = vec!["-c", "core.fsmonitor=false"];
    full.extend_from_slice(args);
    let output = host
        .runner
        .run(&Request {
            program: "git",
            args: &full,
            cwd: Path::new(cwd),
            env: host.env,
            input: None,
            timeout: GIT_BUDGET,
        })
        .map_err(|_| Unmodeled)?;
    if !output.status.success() {
        return Err(Unmodeled);
    }
    let text = String::from_utf8(output.stdout).map_err(|_| Unmodeled)?;
    Ok(js_trim(&text).to_owned())
}

/// `realpathSync(path)` as UTF-8 text.
fn realpath(path: &str) -> Result<String, Unmodeled> {
    let real = std::fs::canonicalize(path).map_err(|_| Unmodeled)?;
    real.to_str().map(str::to_owned).ok_or(Unmodeled)
}

fn common_dir(host: &Host<'_>, cwd: &str) -> Result<String, Unmodeled> {
    realpath(&git(
        host,
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?)
}

/// `createReviewEditBinding(root, reviewer, target)`: a binding only in the actual checkout and
/// the registered native source repository.
///
/// # Errors
/// [`Unmodeled`] for a git failure or a path Rust does not read exactly.
pub fn create_review_edit_binding(
    host: &Host<'_>,
    root: &StateRoot,
    reviewer: &NativeActor,
    target: &str,
) -> Result<Created, Unmodeled> {
    if root.dir != NEUTRAL_DIR || realpath(host.process_cwd)? != root.cwd {
        return Ok(Created::Skipped);
    }
    let source = match checkout_root(&reviewer.source_cwd, host.process_cwd) {
        Ok(source) => source,
        Err(Refusal::Message(message)) => return Ok(Created::Thrown(message)),
        Err(Refusal::Unmodeled) => return Err(Unmodeled),
    };
    let common = common_dir(host, &root.cwd)?;
    let listed = git(host, &source, &["worktree", "list", "--porcelain", "-z"])?;
    let registered: Vec<&str> = listed.split('\0').collect();
    let known = |path: &str| registered.contains(&format!("worktree {path}").as_str());
    if !known(&source) || !known(&root.cwd) || common != common_dir(host, &source)? {
        return Ok(Created::Thrown(
            "review target is not a registered native source worktree".to_owned(),
        ));
    }
    let git_dir = realpath(&git(
        host,
        &root.cwd,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    )?)?;
    // `z.string().min(1)`: a zod error message is the TS's.
    if target.is_empty() || git_dir.is_empty() || common.is_empty() {
        return Err(Unmodeled);
    }
    Ok(Created::Binding(EditBinding {
        checkout: root.cwd.clone(),
        git_dir,
        common_dir: common,
        target: target.to_owned(),
    }))
}

/// Why a step stopped: the TS throws this message, or this port cannot answer like the TS.
enum Stop {
    Thrown(String),
    Delegate,
}

impl From<Unmodeled> for Stop {
    fn from(_: Unmodeled) -> Self {
        Self::Delegate
    }
}

/// `readerSource()`: the builtins-only reader inside the shared hook partial.
fn reader_source() -> Result<String, Stop> {
    let bytes = crate::render::assets::core(READER_PATH).ok_or(Stop::Delegate)?;
    let source = String::from_utf8_lossy(bytes);
    let reader = source
        .split(READER_OPEN)
        .nth(1)
        .and_then(|rest| rest.split(READER_CLOSE).next())
        .filter(|reader| !reader.is_empty());
    reader
        .map(str::to_owned)
        .ok_or_else(|| Stop::Thrown("review binding reader unavailable".to_owned()))
}

/// `{ status, reason }` of the preflight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preflight {
    /// `status === "ok"`.
    pub ok: bool,
    /// `reason`.
    pub reason: String,
}

fn verdict(ok: bool, reason: impl Into<String>) -> Preflight {
    Preflight {
        ok,
        reason: reason.into(),
    }
}

/// `checkReviewEditOutputs`: runs exactly the hook reader under `node -`, 9 s at most.
fn check_outputs(
    host: &Host<'_>,
    host_cwd: &str,
    thread: &str,
    outputs: &[String],
) -> Result<Preflight, Stop> {
    let reader = reader_source()?;
    let mut args = vec!["-", host_cwd, thread, "reviewer", NEUTRAL_DIR];
    args.extend(outputs.iter().map(String::as_str));
    let ran = host.runner.run(&Request {
        program: "node",
        args: &args,
        cwd: Path::new(host.process_cwd),
        env: host.env,
        input: Some(reader.as_bytes()),
        timeout: NODE_BUDGET,
    });
    Ok(match ran {
        Err(_) => verdict(false, "node-unavailable-or-timeout"),
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout);
            let reason = js_trim(&text);
            let ok = output.status.success();
            verdict(
                ok,
                if reason.is_empty() {
                    "reader-failed"
                } else {
                    reason
                },
            )
        }
    })
}

/// The hook of the host checkout, or the message `readFileSync` throws.
fn read_hook(host_checkout: &str) -> Result<Result<String, String>, Unmodeled> {
    let path = format!("{host_checkout}/.codex/hooks/role-guard.sh");
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Ok(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Err(format!(
            "ENOENT: no such file or directory, open '{path}'"
        ))),
        Err(_) => Err(Unmodeled),
    }
}

/// `preflightReviewEdits({ cwd, feature, hostCwd })`: detects unsupported hooks or bindings
/// before the reviewer spends the full gate.
///
/// # Errors
/// [`Unmodeled`] where the TS's answer depends on something this port does not reproduce.
pub fn preflight_review_edits(
    host: &Host<'_>,
    cwd: &str,
    feature: &str,
    host_cwd: &str,
) -> Result<Preflight, Unmodeled> {
    match preflight(host, cwd, feature, host_cwd) {
        Ok(result) => Ok(result),
        Err(Stop::Thrown(message)) => Ok(verdict(false, message)),
        Err(Stop::Delegate) => Err(Unmodeled),
    }
}

/// `checkoutRoot(path)`: `Stop::Thrown` carries the message the TS throws.
fn checkout(host: &Host<'_>, path: &str) -> Result<String, Stop> {
    match checkout_root(path, host.process_cwd) {
        Ok(root) => Ok(root),
        Err(Refusal::Message(message)) => Err(Stop::Thrown(message)),
        Err(Refusal::Unmodeled) => Err(Stop::Delegate),
    }
}

fn preflight(host: &Host<'_>, cwd: &str, feature: &str, host_cwd: &str) -> Result<Preflight, Stop> {
    if !is_feature_slug(feature) {
        let quoted = JsValue::string(feature)
            .stringify(None)
            .ok_or(Stop::Delegate)?;
        return Err(Stop::Thrown(format!("invalid feature slug: {quoted}")));
    }
    let host_checkout = checkout(host, host_cwd)?;
    let hook = read_hook(&host_checkout)?.map_err(Stop::Thrown)?;
    // Lazy on purpose: the reader is only read (and can only throw) once the capability matched.
    let supported =
        hook.contains(CAPABILITY) && hook.contains(&reader_source()?) && hook.contains(HOOK_CALL);
    if !supported {
        return Ok(verdict(
            false,
            "unsupported-host-hook: render the reviewed hook before live review",
        ));
    }
    let actual = realpath(host.process_cwd)?;
    if actual != checkout(host, cwd)? {
        return Ok(verdict(
            false,
            "preflight requires the actual target checkout",
        ));
    }
    let reviewer = native_actor(Path::new(cwd), host.env, host.runner)?
        .filter(|actor| actor.role == "reviewer");
    let Some(reviewer) = reviewer else {
        return Ok(verdict(false, "independent native reviewer unavailable"));
    };
    // `path.join(options.cwd, ...)`: an absolute `cwd` normalizes like `resolve`.
    if !cwd.starts_with('/') {
        return Err(Stop::Delegate);
    }
    let outputs: Vec<String> = ["md", "json"]
        .iter()
        .map(|ext| resolve(cwd, &format!("{NEUTRAL_DIR}/review_{feature}.{ext}")))
        .collect();
    check_outputs(host, &host_checkout, &reviewer.thread, &outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_is_the_hook_partial_between_its_markers() {
        let reader = reader_source().ok();
        assert!(reader.is_some_and(|r| !r.is_empty() && !r.contains("NV_REVIEW_EDIT_BINDING")));
    }

    #[test]
    fn the_index_is_named_by_feature_and_thread() {
        assert_eq!(edit_index_name("f", "t"), "review_f.t.edit.json");
    }

    #[test]
    fn the_binding_keeps_the_schema_order() {
        let binding = EditBinding {
            checkout: "/c".into(),
            git_dir: "/g".into(),
            common_dir: "/m".into(),
            target: "main".into(),
        };
        assert_eq!(
            binding.to_js().stringify(None).as_deref(),
            Some(
                r#"{"v":1,"checkout":"/c","gitDir":"/g","commonDir":"/m","stateDir":".navori/state/handoffs","target":"main"}"#
            )
        );
    }
}
