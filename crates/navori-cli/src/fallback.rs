//! What a natively implemented command answers when the manifest does not select its argv (legacy
//! cut, P9): a flag its entry does not list, `--help`, a missing argument, another spelling of a
//! flag. The TS never answers these any more.
//!
//! - The commands in [`crate::native_surface`] are answered as citty does ([`crate::citty_args`]):
//!   usage for `--help` (exit 0) and for a CLI error (exit 1, message on stderr), unknown flags
//!   ignored, `--yes=true` and `--no-render` normalized. What citty resolves goes back through the
//!   manifest as a canonical argv; when that is already what was typed, the flag is one the native
//!   command does not implement and the stop is an unmodeled one with the command's cause.
//! - Any other native command stops unmodeled with its cause ([`unselected_cause`]).
//! - `render` and `sync` stop with their own cause, and an argv no native command takes (a root
//!   flag, an unknown command) with [`CauseId::NativeArgv`]: nothing is handed to the TS.

use std::ffi::OsString;

use crate::cause::CauseId;
use crate::citty_args::{self, Kind, Resolved, Value};
use crate::native_io::Output;
use crate::native_surface::ROOT;
use crate::{Dispatched, NATIVE, cause, help};

/// The answer for an argv the manifest did not select: always a stop or citty's usage.
pub(crate) fn answer(args: &[OsString]) -> Dispatched {
    // A non-UTF-8 argument is judged by what it can still tell: the command word.
    let raw: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let Some(first) = raw.first() else {
        return stopped("(none)".to_owned(), CauseId::NativeArgv);
    };
    if args.iter().any(|a| a.to_str().is_none()) && is_native(&raw) {
        return stopped(first.clone(), unselected_cause(&raw));
    }
    let command = raw.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
    if ROOT.subs.iter().any(|sub| sub.name == first) {
        // [`pre`] already normalized it, and the manifest still does not select the canonical
        // argv: the command does not implement something this argv asks for.
        return stopped(command, command_cause(first));
    }
    if matches!(first.as_str(), "render" | "sync")
        && raw.iter().any(|a| a == "--help" || a == "-h")
        && !raw.iter().any(|a| a == "--")
    {
        let cmd = if first == "render" {
            &crate::native_surface::RENDER
        } else {
            &crate::native_surface::SYNC
        };
        let target = citty_args::Target {
            cmd,
            parent: Some(&ROOT),
        };
        return Dispatched::Done(usage_output(target, None).emit());
    }
    match first.as_str() {
        "render" => stopped(command, CauseId::Render),
        "sync" => stopped(command, CauseId::Sync),
        _ if is_native(&raw) => stopped(command, unselected_cause(&raw)),
        _ => stopped(command, CauseId::NativeArgv),
    }
}

/// `tools notice|session-context` and `gate foreign|probe` typed with long flags they do not declare: citty ignores them,
/// so the argv goes back through the manifest without them. `None` when nothing was dropped.
pub(crate) fn without_undeclared(args: &[OsString]) -> Option<Vec<OsString>> {
    let raw: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let [first, sub, rest @ ..] = raw.as_slice() else {
        return None;
    };
    if (*first, *sub) == ("dominio", "inject") {
        // No declared flag: citty reads only a help request, and ignores every other token (long
        // and short flags, `--no-*`, `--`, positionals).
        if rest.is_empty() || rest == ["--help"] {
            return None;
        }
        // After `--` a help flag is a positional.
        let help = rest
            .iter()
            .take_while(|t| **t != "--")
            .any(|t| *t == "--help" || *t == "-h");
        let mut canonical = vec![OsString::from("dominio"), OsString::from("inject")];
        if help {
            canonical.push(OsString::from("--help"));
        }
        return Some(canonical);
    }
    let declared: &[&str] = match (*first, *sub) {
        ("tools", "notice") => &["ack", "help"],
        ("tools", "session-context") => &["notice-reserve", "help"],
        ("gate", "foreign") => &["cwd", "help"],
        ("gate", "probe") => &["index", "clean", "full", "cwd", "help"],
        _ => return None,
    };
    if rest.iter().any(|t| t.starts_with("--no-") || *t == "--") {
        return None;
    }
    let kept = crate::tools::without_undeclared(rest, declared);
    (kept.len() != rest.len()).then(|| {
        [*first, *sub]
            .into_iter()
            .chain(kept)
            .map(OsString::from)
            .collect()
    })
}

/// An unmodeled stop of `command` with `cause`.
fn stopped(command: String, cause: CauseId) -> Dispatched {
    Dispatched::Stopped {
        command,
        stop: cause::Stop::Unmodeled(cause),
    }
}

/// Whether a native command implements the path `raw` starts with.
fn is_native(raw: &[String]) -> bool {
    NATIVE.iter().any(|native| {
        !native.path.is_empty()
            && !native.path[0].starts_with("--")
            && raw.len() >= native.path.len()
            && native.path.iter().zip(raw).all(|(a, b)| a == b)
    })
}

/// Usage on stdout, the CLI error (if any) on stderr: `showUsage` then `consola.error`.
fn usage_output(target: citty_args::Target<'_>, error: Option<String>) -> Output {
    let color = !help::citty_no_color();
    let mut out = Output {
        stdout: format!("{}\n\n", citty_args::render_usage(target, color)),
        ..Output::default()
    };
    if let Some(message) = error {
        out.stderr = format!("{message}\n");
        out.code = 1;
    }
    out
}

/// citty's reading of an argv for a command of [`crate::native_surface`], before the manifest sees
/// it: usage for `--help` and for a CLI error, and the canonical argv when what was typed is
/// another spelling (an unknown flag dropped, `--yes=true`, `--no-yes`). `None` when the argv is
/// already canonical (or not one of these commands): the manifest decides.
pub(crate) fn pre(args: &[OsString]) -> Option<Dispatched> {
    let raw: Vec<String> = args
        .iter()
        .map(|a| a.to_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    let first = raw.first()?;
    if !ROOT.subs.iter().any(|sub| sub.name == first) {
        return None;
    }
    citty(&raw)
}

fn citty(raw: &[String]) -> Option<Dispatched> {
    let color = !help::citty_no_color();
    Some(match citty_args::run_main(&ROOT, raw, color) {
        Resolved::Help(target) => Dispatched::Done(usage_output(target, None).emit()),
        Resolved::Fail { target, message } => {
            Dispatched::Done(usage_output(target, Some(message)).emit())
        }
        Resolved::Run { cmd, parent, args } => {
            // The canonical argv: path, declared positionals, then declared flags in table order.
            let mut canonical: Vec<String> = parent
                .iter()
                .filter(|p| p.name != ROOT.name)
                .map(|p| p.name.to_owned())
                .chain(std::iter::once(cmd.name.to_owned()))
                .collect();
            for arg in cmd.args {
                match (arg.kind, args.get(arg.name)) {
                    (Kind::Positional, Some(Value::Str(text))) => canonical.push(text.clone()),
                    (Kind::String, Some(Value::Str(text))) => {
                        canonical.push(format!("--{}", arg.name));
                        canonical.push(text.clone());
                    }
                    (Kind::Boolean, Some(Value::Bool(true))) if arg.default != Some(true) => {
                        canonical.push(format!("--{}", arg.name));
                    }
                    (Kind::Boolean, Some(Value::Bool(false))) if arg.default == Some(true) => {
                        canonical.push(format!("--no-{}", arg.name));
                    }
                    _ => {}
                }
            }
            if canonical == raw {
                return None;
            }
            let normalized: Vec<OsString> = canonical.iter().map(OsString::from).collect();
            crate::dispatch_native(&normalized)
        }
    })
}

/// The cause of a stop in a command of [`crate::native_surface`].
fn command_cause(name: &str) -> CauseId {
    match name {
        "init" => CauseId::Init,
        "add" => CauseId::Add,
        "remove" => CauseId::Remove,
        "adopt" => CauseId::Adopt,
        "update" => CauseId::Update,
        "refresh" => CauseId::Refresh,
        "scan" => CauseId::Scan,
        "status" => CauseId::Status,
        "doctor" => CauseId::DoctorTextArgs,
        _ => CauseId::Configure,
    }
}

/// The cause of a native command (outside [`crate::native_surface`]) invoked with an argv its
/// manifest entry does not admit: the command's own id where it has one.
fn unselected_cause(raw: &[String]) -> CauseId {
    let sub = raw.get(1).map_or("", String::as_str);
    match (raw[0].as_str(), sub) {
        ("gate", _) => CauseId::GateRouting,
        ("plan", "classify") => CauseId::PlanClassify,
        ("plan", "check") => CauseId::PlanCheck,
        ("plan", "render") => CauseId::PlanRender,
        ("plan", "update") => CauseId::PlanUpdate,
        ("plan", "escalation-reset") => CauseId::PlanEscalationReset,
        ("plan", "acknowledge") => CauseId::PlanAcknowledge,
        ("plan", "resume") => CauseId::PlanResume,
        ("plan", _) => CauseId::PlanGroup,
        ("handoff", "check") => CauseId::HandoffCheck,
        ("handoff", "render") => CauseId::HandoffRender,
        ("handoff", "log-review") => CauseId::HandoffLogReview,
        ("handoff", "attest") => CauseId::HandoffAttest,
        ("handoff", "prepare-parallel") => CauseId::HandoffPrepareParallel,
        ("handoff", "begin-parallel") => CauseId::HandoffBeginParallel,
        ("handoff", "complete-parallel") => CauseId::HandoffCompleteParallel,
        ("handoff", "finalize-parallel") => CauseId::HandoffFinalizeParallel,
        ("handoff", _) => CauseId::HandoffGroup,
        ("receipt", "sign" | "check") => CauseId::ReceiptSign,
        ("receipt", "ci") => CauseId::ReceiptCi,
        ("receipt", "gate") => CauseId::ReceiptGate,
        ("receipt", "review") => CauseId::ReceiptReview,
        ("receipt", _) => CauseId::ReceiptUsage,
        ("dominio", "init") => CauseId::DominioInit,
        ("dominio", "list") => CauseId::DominioList,
        ("dominio", "show") => CauseId::DominioShow,
        ("dominio", "reindex") => CauseId::DominioReindex,
        ("dominio", "doctor") => CauseId::DominioDoctor,
        ("dominio", "inject") => CauseId::DominioInject,
        ("dominio", _) => CauseId::DominioGroup,
        ("spec", "classify") => CauseId::SpecClassify,
        ("spec", "check") => CauseId::SpecCheck,
        ("spec", _) => CauseId::SpecGroup,
        ("backup", "list") => CauseId::BackupList,
        ("backup", "restore") => CauseId::BackupRestore,
        ("backup", "prune") => CauseId::BackupPrune,
        ("backup", _) => CauseId::BackupGroup,
        ("migrations", "list") => CauseId::MigrationsList,
        ("migrations", "restore") => CauseId::MigrationsRestore,
        ("migrations", _) => CauseId::MigrationsGroup,
        ("preset", "init") => CauseId::PresetInit,
        ("preset", _) => CauseId::PresetGroup,
        ("autonomy", _) => CauseId::AutonomyGroup,
        ("director", _) => CauseId::DirectorGroup,
        ("tools", "notice") => CauseId::ToolsNotice,
        ("tools", "session-context") => CauseId::ToolsSessionContext,
        ("tools", _) => CauseId::ToolsGroup,
        _ => CauseId::NativeArgv,
    }
}
