//! `navori director ...`, native only (spec 0073, E3 and E4): the director session of an
//! orchestrated project.
//!
//! `status` and `verify` are the director's eyes: read-only on git and GitHub (they write only the
//! lease, and `verify --merged` one remote-tracking ref). `log` and `queue add` need the role, as
//! `navori merge` does: the director checkout and a live lease of this session. `queue resolve`
//! and `release` need a terminal, checked by the command itself. `report` and `inbox` are the Pi
//! channel: files under the director checkout's state, pulled by the reader.
//!
//! These commands have no counterpart in the frozen TS, so nothing here delegates: every shape
//! ends in an exit code.

use std::ffi::OsString;
use std::io::IsTerminal as _;
use std::path::PathBuf;

use navori_core::autonomy::decisions::{self, Entry};
use navori_core::autonomy::director::{
    self, Claim, LeaseError, NewItem, PrLine, QueueItem, Reachable, Snapshot, WorktreeLine,
};
use navori_core::autonomy::director::{Session, validate_log};
use navori_core::autonomy::flight_rules;
use navori_core::autonomy::github::Gh;
use navori_core::autonomy::live::Live;
use navori_core::autonomy::merge::{Facts as _, Role, Worktree, check_role};
use navori_core::autonomy::{self, Mode, now_rfc3339};
use navori_core::plan::evidence::process_env;
use navori_core::process::RealRunner;
use navori_core::state_files::is_feature_slug;

use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::prompt::{self, Decision, Terminal};
use crate::{NativeCall, Outcome};

const CWD: ArgDef = ArgDef {
    name: "cwd",
    kind: ArgKind::String,
    description: "Project directory (default: current)",
};

const STATUS: CommandDef = CommandDef {
    name: "status",
    description: "What git, GitHub, the task lists and the queue say (takes or renews the director lease)",
    args: &[CWD],
    sub_commands: &[],
};

const VERIFY: CommandDef = CommandDef {
    name: "verify",
    description: "Check a session's report about a PR against GitHub and git",
    args: &[
        ArgDef {
            name: "pr",
            kind: ArgKind::RequiredString,
            description: "PR number",
        },
        ArgDef {
            name: "merged",
            kind: ArgKind::Boolean,
            description: "The report says the PR is merged (default: the report says it is ready)",
        },
        ArgDef {
            name: "feature",
            kind: ArgKind::String,
            description: "Feature slug: also check the sealed review and the receipt of the worktree",
        },
        ArgDef {
            name: "issue",
            kind: ArgKind::String,
            description: "Issue the PR body must close, and that must still be open for a ready claim (repeat the flag for several)",
        },
        CWD,
    ],
    sub_commands: &[],
};

const LOG: CommandDef = CommandDef {
    name: "log",
    description: "Log a class (a) decision with its evidence (director checkout and live lease only)",
    args: &[
        ArgDef {
            name: "rule",
            kind: ArgKind::RequiredString,
            description: "Flight rule id, or second-review",
        },
        ArgDef {
            name: "decision",
            kind: ArgKind::RequiredString,
            description: "What was decided",
        },
        ArgDef {
            name: "evidence",
            kind: ArgKind::String,
            description: "Url, path or hash that backs it (repeat the flag for several)",
        },
        ArgDef {
            name: "pr",
            kind: ArgKind::String,
            description: "PR number (second-review)",
        },
        ArgDef {
            name: "sha",
            kind: ArgKind::String,
            description: "Head sha the decision covers (second-review)",
        },
        CWD,
    ],
    sub_commands: &[],
};

const QUEUE: CommandDef = CommandDef {
    name: "queue",
    description: "List the class (c) decisions waiting for the owner (add and resolve below)",
    args: &[CWD],
    sub_commands: &[
        ("add", "Queue a class (c) decision for the owner"),
        (
            "resolve",
            "Resolve a queued decision (owner only, needs a terminal)",
        ),
    ],
};

const QUEUE_ADD: CommandDef = CommandDef {
    name: "add",
    description: "Queue a class (c) decision for the owner (director checkout and live lease only)",
    args: &[
        ArgDef {
            name: "rule",
            kind: ArgKind::RequiredString,
            description: "The class (c) flight rule id",
        },
        ArgDef {
            name: "title",
            kind: ArgKind::RequiredString,
            description: "What has to be decided",
        },
        ArgDef {
            name: "option",
            kind: ArgKind::String,
            description: "An option (repeat the flag, at least two)",
        },
        ArgDef {
            name: "recommend",
            kind: ArgKind::RequiredString,
            description: "The recommended option",
        },
        ArgDef {
            name: "why",
            kind: ArgKind::RequiredString,
            description: "Why that one",
        },
        CWD,
    ],
    sub_commands: &[],
};

const QUEUE_RESOLVE: CommandDef = CommandDef {
    name: "resolve",
    description: "Resolve a queued decision (owner only: needs a terminal on stdin and stdout)",
    args: &[
        ArgDef {
            name: "id",
            kind: ArgKind::Positional,
            description: "Queue id (q0001)",
        },
        ArgDef {
            name: "choice",
            kind: ArgKind::RequiredString,
            description: "The option chosen",
        },
        CWD,
    ],
    sub_commands: &[],
};

const REPORT: CommandDef = CommandDef {
    name: "report",
    description: "Leave a message for the director (Pi channel: files, pulled by the reader)",
    args: &[
        ArgDef {
            name: "to",
            kind: ArgKind::RequiredString,
            description: "`director`, or the name of a work session",
        },
        ArgDef {
            name: "body-file",
            kind: ArgKind::RequiredString,
            description: "File with the text of the message",
        },
        CWD,
    ],
    sub_commands: &[],
};

const INBOX: CommandDef = CommandDef {
    name: "inbox",
    description: "Read and clear the messages waiting for the director (or for --for <name>)",
    args: &[
        ArgDef {
            name: "for",
            kind: ArgKind::String,
            description: "A work session's name (default: the director)",
        },
        CWD,
    ],
    sub_commands: &[],
};

const RELEASE: CommandDef = CommandDef {
    name: "release",
    description: "Release the director lease (owner only: needs a terminal on stdin and stdout)",
    args: &[CWD],
    sub_commands: &[],
};

const DIRECTOR: CommandDef = CommandDef {
    name: "director",
    description: "The director session of an orchestrated project",
    args: &[],
    sub_commands: &[
        ("status", STATUS.description),
        ("verify", VERIFY.description),
        ("log", LOG.description),
        ("queue", QUEUE.description),
        ("report", REPORT.description),
        ("inbox", INBOX.description),
        ("release", RELEASE.description),
    ],
};

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const DIRECTOR_PARENT: Parent<'static> = Parent {
    name: "director",
    version: None,
};

const QUEUE_PARENT: Parent<'static> = Parent {
    name: "director queue",
    version: None,
};

/// The usage line's parent: `queue add` and `queue resolve` sit one level below the others.
fn parent_of(def: &CommandDef) -> Parent<'static> {
    if def.name == QUEUE_ADD.name || def.name == QUEUE_RESOLVE.name {
        QUEUE_PARENT
    } else {
        DIRECTOR_PARENT
    }
}

/// `director` alone. A subcommand reaches the group only when its own manifest entry is missing,
/// so it is handed on like any unlisted implementation.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    let sub = call.args.get(1).and_then(|arg| arg.to_str());
    if DIRECTOR
        .sub_commands
        .iter()
        .any(|(name, _)| Some(*name) == sub)
    {
        return Outcome::Unmodeled(crate::cause::CauseId::DirectorGroup);
    }
    Outcome::Exit(group(call.args).emit())
}

/// `director status`.
#[must_use]
pub fn run_status(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(status(call.args).emit())
}

/// `director verify`.
#[must_use]
pub fn run_verify(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(verify(call.args).emit())
}

/// `director log`.
#[must_use]
pub fn run_log(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(log(call.args).emit())
}

/// `director queue` (the list). Like [`run_group`], `add` or `resolve` reaches it only when
/// their own manifest entry is missing, so they are handed on.
#[must_use]
pub fn run_queue(call: &NativeCall<'_>) -> Outcome {
    let sub = call.args.get(2).and_then(|arg| arg.to_str());
    if QUEUE
        .sub_commands
        .iter()
        .any(|(name, _)| Some(*name) == sub)
    {
        return Outcome::Unmodeled(crate::cause::CauseId::DirectorQueue);
    }
    Outcome::Exit(queue_list(call.args).emit())
}

/// `director queue add`.
#[must_use]
pub fn run_queue_add(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(queue_add(call.args).emit())
}

/// `director queue resolve`.
#[must_use]
pub fn run_queue_resolve(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(queue_resolve(call.args).emit())
}

/// `director report`.
#[must_use]
pub fn run_report(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(report(call.args).emit())
}

/// `director inbox`.
#[must_use]
pub fn run_inbox(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(inbox(call.args).emit())
}

/// `director release`.
#[must_use]
pub fn run_release(call: &NativeCall<'_>) -> Outcome {
    Outcome::Exit(release(call.args).emit())
}

fn fail(stderr: String) -> Output {
    Output {
        stderr,
        code: 1,
        ..Output::default()
    }
}

fn said(stdout: String) -> Output {
    Output {
        stdout,
        ..Output::default()
    }
}

fn group(args: &[OsString]) -> Output {
    let argv = strings(args);
    let rest: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let help = rest.iter().any(|a| *a == "--help" || *a == "-h");
    let error = match rest.iter().find(|a| !a.starts_with('-')) {
        None => (!help).then(|| "No command specified.".to_owned()),
        Some(name) => {
            let paint = Paint {
                color: !citty_no_color(),
            };
            (!help).then(|| format!("Unknown command {}", paint.cyan(name)))
        }
    };
    Output::usage(&DIRECTOR, ROOT, error)
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// The flags of one command: `singles` once, `repeats` any number of times, `booleans` bare.
#[derive(Default)]
struct Flags {
    singles: Vec<(&'static str, String)>,
    repeats: Vec<(&'static str, String)>,
    booleans: Vec<&'static str>,
    positionals: Vec<String>,
}

impl Flags {
    fn get(&self, name: &str) -> Option<&str> {
        self.singles
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    fn all(&self, name: &str) -> Vec<String> {
        self.repeats
            .iter()
            .filter(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
            .collect()
    }

    fn flag(&self, name: &str) -> bool {
        self.booleans.contains(&name)
    }
}

/// `None` for anything that is not one of the known flags (or a repeated single, a flag without a
/// value, a positional where none is expected).
fn parse_flags(
    tokens: &[&str],
    singles: &[&'static str],
    repeats: &[&'static str],
    booleans: &[&'static str],
    positionals: usize,
) -> Option<Flags> {
    let mut out = Flags::default();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        let Some(body) = token.strip_prefix("--") else {
            if token.starts_with('-') || out.positionals.len() >= positionals {
                return None;
            }
            out.positionals.push(token.to_owned());
            continue;
        };
        if let Some(name) = booleans.iter().find(|b| **b == body) {
            out.booleans.push(name);
            continue;
        }
        let (name, inline) = body
            .split_once('=')
            .map_or((body, None), |(n, v)| (n, Some(v)));
        let value = match inline {
            Some(value) => value,
            None => {
                let next = *tokens.get(index)?;
                index += 1;
                if next.starts_with("--") {
                    return None;
                }
                next
            }
        };
        if value.is_empty() {
            return None;
        }
        if let Some(key) = repeats.iter().find(|r| **r == name) {
            out.repeats.push((key, value.to_owned()));
        } else {
            let key = *singles.iter().find(|s| **s == name)?;
            if out.get(key).is_some() {
                return None;
            }
            out.singles.push((key, value.to_owned()));
        }
    }
    Some(out)
}

/// The process facts a command reads: kept together so each command builds its [`Live`] the same
/// way.
struct Ctx {
    cwd: PathBuf,
    home: Option<PathBuf>,
    exe: Option<PathBuf>,
    env: Vec<(OsString, OsString)>,
    session: Option<Session>,
}

impl Ctx {
    fn new(cwd: Option<&str>, command: &str) -> Result<Self, Output> {
        let cwd = match cwd {
            Some(dir) => PathBuf::from(dir),
            None => std::env::current_dir().map_err(|_| {
                fail(format!(
                    "navori director {command}: cannot read the current directory\n"
                ))
            })?,
        };
        Ok(Self {
            cwd,
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute()),
            exe: std::env::current_exe().ok(),
            env: process_env(),
            session: Session::from_env(|name| std::env::var(name).ok()),
        })
    }

    fn live(&self) -> Live<'_> {
        Live {
            checkout: &self.cwd,
            home: self.home.as_deref(),
            exe: self.exe.as_deref(),
            env: &self.env,
            runner: &RealRunner,
            session: self.session.clone(),
        }
    }
}

/// Parses the arguments after `director <sub>` (and `queue <sub>` when `skip` is 3).
fn parse(
    args: &[OsString],
    skip: usize,
    def: &CommandDef,
    spec: (&[&'static str], &[&'static str], &[&'static str], usize),
) -> Result<Flags, Output> {
    let argv = strings(args);
    let rest: Vec<&str> = argv.iter().skip(skip).map(String::as_str).collect();
    if rest.iter().any(|a| *a == "--help" || *a == "-h") {
        return Err(Output::usage(def, parent_of(def), None));
    }
    parse_flags(&rest, spec.0, spec.1, spec.2, spec.3)
        .ok_or_else(|| Output::usage(def, parent_of(def), Some("Invalid arguments.".to_owned())))
}

fn usage(def: &CommandDef, message: &str) -> Output {
    Output::usage(def, parent_of(def), Some(message.to_owned()))
}

/// The role every writing command needs (director checkout and a live lease of this session),
/// then the renewal of the lease. A refusal says which condition failed.
fn require_director(live: &Live<'_>, command: &str) -> Result<(), Output> {
    let denied =
        |refusal: &dyn std::fmt::Display| fail(format!("navori director {command}: {refusal}\n"));
    let role = live.role_checked(false).map_err(|r| denied(&r))?;
    check_role(&role).map_err(|r| denied(&r))?;
    live.renew_lease().map_err(|r| denied(&r))
}

/// Takes the lease when the role allows it and nobody holds it, or renews it when it is this
/// session's. Returns the line `status` prints and, when another session holds it, the warning.
fn take_or_renew(
    live: &Live<'_>,
    role: &Role,
    session: Option<&Session>,
) -> (String, Option<String>) {
    let eligible = role.state == autonomy::consent::State::Valid
        && role.level >= Mode::Orchestrated
        && role.at_director_checkout;
    if !eligible {
        let why = check_role(role).err().map_or_else(
            || "this session is not eligible".to_owned(),
            |refusal| refusal.to_string(),
        );
        return (format!("not taken ({why})"), None);
    }
    let Some(session) = session else {
        return (
            "not taken (this session has no id: CLAUDE_CODE_SESSION_ID or PI_SESSION_ID)"
                .to_owned(),
            None,
        );
    };
    let Ok(dir) = live.store() else {
        return (
            "not taken (the autonomy store is not available)".to_owned(),
            None,
        );
    };
    let ignored = director::read_future_dated(&dir)
        .map(|old| {
            format!(
                "; lease with a future date, ignored (session {})",
                old.session
            )
        })
        .unwrap_or_default();
    match director::take(&dir, session, &role.director_checkout) {
        Ok(lease) => (
            format!(
                "held by this session ({} {}), renewed {}; expires after {} minutes without a director command{ignored}",
                lease.engine,
                lease.session,
                lease.renewed_at,
                director::LEASE_TTL_SECS / 60
            ),
            None,
        ),
        Err(LeaseError::Foreign(lease)) => (
            format!("held by another session ({})", lease.session),
            Some(format!(
                "there is already a director (session {}); this session is not the director",
                lease.session
            )),
        ),
        Err(LeaseError::Store(why)) => (format!("not taken ({why})"), None),
    }
}

fn status(args: &[OsString]) -> Output {
    let flags = match parse(args, 2, &STATUS, (&["cwd"], &[], &[], 0)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let ctx = match Ctx::new(flags.get("cwd"), "status") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let live = ctx.live();
    let identity = match autonomy::identity(&ctx.cwd) {
        Ok(identity) => identity,
        Err(_) => {
            return fail(
                "navori director status: this is not a git repository with an origin remote\n"
                    .to_owned(),
            );
        }
    };
    let configured = match autonomy::read(&ctx.cwd) {
        Ok(Some(configured)) => configured,
        Ok(None) => {
            return fail(
                "navori director status: navori.config.json has no autonomy key\n".to_owned(),
            );
        }
        Err(error) => return fail(format!("navori director status: {error}\n")),
    };
    let mut warnings = Vec::new();
    let lease = match live.role_checked(false) {
        Ok(role) => {
            let (line, warning) = take_or_renew(&live, &role, ctx.session.as_ref());
            warnings.extend(warning);
            line
        }
        Err(refusal) => format!("not taken ({refusal})"),
    };
    let integration = configured
        .integration_branches
        .iter()
        .map(|branch| (branch.clone(), director::origin_head(&ctx.cwd, branch)))
        .collect();
    let worktrees = live.worktrees().map_err(|refusal| refusal.to_string());
    let files: Vec<director::WorktreeFiles> = worktrees
        .as_ref()
        .map(|list| {
            list.iter()
                .map(|w| director::worktree_files(&w.path))
                .collect()
        })
        .unwrap_or_default();
    let prs = Gh {
        runner: &RealRunner,
        env: &ctx.env,
        cwd: &ctx.cwd,
    }
    .pr_list_open()
    .map(|open| {
        open.into_iter()
            .map(|pr| pr_line(pr, worktrees.as_ref().ok(), &files))
            .collect::<Vec<PrLine>>()
    })
    .map_err(|error| error.to_string());
    let (specs, spec_warnings) = director::active_specs(&identity.main_checkout);
    warnings.extend(spec_warnings);
    let queue = live
        .store()
        .map_err(|refusal| refusal.to_string())
        .and_then(|dir| director::queue_list(&dir).map_err(|error| error.to_string()))
        .map(|items| items.into_iter().filter(QueueItem::is_pending).collect());
    let worktrees = worktrees.map(|list| {
        list.into_iter()
            .zip(files)
            .map(|(worktree, files)| WorktreeLine {
                worktree,
                workplans: files.workplans,
            })
            .collect()
    });
    said(director::render_status(&Snapshot {
        lease,
        integration,
        worktrees,
        prs,
        specs,
        queue,
        warnings,
    }))
}

fn pr_line(
    pr: navori_core::autonomy::github::PrSummary,
    worktrees: Option<&Vec<Worktree>>,
    files: &[director::WorktreeFiles],
) -> PrLine {
    let found = worktrees.and_then(|list| {
        list.iter()
            .enumerate()
            .find(|(_, w)| w.branch.as_deref() == Some(pr.head_ref.as_str()))
    });
    match found {
        Some((index, worktree)) => PrLine {
            worktree: Some((
                worktree.path.to_string_lossy().into_owned(),
                worktree.head == pr.head_oid,
                worktree.clean,
            )),
            reviews: files
                .get(index)
                .map(|f| f.reviews.clone())
                .unwrap_or_default(),
            receipt: files.get(index).is_some_and(|f| f.receipt),
            pr,
        },
        None => PrLine {
            worktree: None,
            reviews: Vec::new(),
            receipt: false,
            pr,
        },
    }
}

fn verify(args: &[OsString]) -> Output {
    let flags = match parse(
        args,
        2,
        &VERIFY,
        (&["pr", "feature", "cwd"], &["issue"], &["merged"], 0),
    ) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let Some(number) = flags.get("pr") else {
        return usage(&VERIFY, "Missing required argument: --pr");
    };
    let Ok(number) = number.parse::<u64>() else {
        return usage(&VERIFY, "--pr must be a number");
    };
    let feature = flags.get("feature");
    if feature.is_some_and(|slug| !is_feature_slug(slug)) {
        return usage(&VERIFY, "--feature is not a valid feature slug");
    }
    let mut issues: Vec<u64> = Vec::new();
    for raw in flags.all("issue") {
        let Ok(issue) = raw.parse::<u64>() else {
            return usage(&VERIFY, "--issue must be a number");
        };
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    }
    let ctx = match Ctx::new(flags.get("cwd"), "verify") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let live = ctx.live();
    let mut out = String::new();
    if let Ok(role) = live.role_checked(false) {
        let (_, warning) = take_or_renew(&live, &role, ctx.session.as_ref());
        if let Some(warning) = warning {
            out.push_str(&format!("warning: {warning}\n"));
        }
    }
    let unverified = |out: String, what: String| {
        let mut result = said(format!("{out}{}\n", director::verdict_line(&[what])));
        result.code = 1;
        result
    };
    let state = match (Gh {
        runner: &RealRunner,
        env: &ctx.env,
        cwd: &ctx.cwd,
    })
    .pr_state(number)
    {
        Ok(state) => state,
        Err(error) => {
            return unverified(
                out,
                format!("GitHub did not answer for PR #{number} ({error})"),
            );
        }
    };
    let claim = if flags.flag("merged") {
        Claim::Merged
    } else {
        Claim::Ready
    };
    let mut mismatches = Vec::new();
    let reachable = match (&state.merge_commit, claim) {
        (Some(commit), Claim::Merged) if state.state == "MERGED" => {
            director::reachable_from_origin(&ctx.cwd, commit, &state.base)
        }
        _ => Reachable::Unknown("not checked".to_owned()),
    };
    let mut worktrees = Vec::new();
    let mut evidence = Vec::new();
    if claim == Claim::Ready {
        match live.worktrees() {
            Ok(list) => worktrees = list,
            Err(refusal) => mismatches.push(format!("the worktrees cannot be listed ({refusal})")),
        }
        let at_head: Vec<&Worktree> = worktrees
            .iter()
            .filter(|w| w.linked && w.head == state.head_oid)
            .collect();
        if let [worktree] = at_head.as_slice() {
            let files = director::worktree_files(&worktree.path);
            if files.reviews.is_empty() {
                evidence.push("no review_*.json in the worktree".to_owned());
            }
            if !files.receipt {
                evidence.push("no receipt in the worktree".to_owned());
            }
            if let Some(feature) = feature {
                match live.review(worktree, feature, &state.base) {
                    Ok(review) => evidence.extend(director::review_problem(&review)),
                    Err(refusal) => evidence.push(format!("the review cannot be read ({refusal})")),
                }
                match live.receipt_for_pr(worktree, feature, &state.base, number) {
                    Ok(receipt) => evidence.extend(director::receipt_problem(&receipt)),
                    Err(refusal) => {
                        evidence.push(format!("the receipt cannot be read ({refusal})"));
                    }
                }
            }
        }
    }
    mismatches.extend(director::verify(
        claim, &state, &worktrees, &reachable, &evidence,
    ));
    if let Some(line) = director::closes_line(&state.body) {
        out.push_str(&line);
        out.push('\n');
    }
    let gh = Gh {
        runner: &RealRunner,
        env: &ctx.env,
        cwd: &ctx.cwd,
    };
    mismatches.extend(director::issue_mismatches(
        claim,
        &state.body,
        &issues,
        &|issue| gh.issue_is_open(issue).map_err(|error| error.to_string()),
    ));
    out.push_str(&director::verdict_line(&mismatches));
    out.push('\n');
    let mut result = said(out);
    result.code = u8::from(!mismatches.is_empty());
    result
}

fn log(args: &[OsString]) -> Output {
    let flags = match parse(
        args,
        2,
        &LOG,
        (
            &["rule", "decision", "pr", "sha", "cwd"],
            &["evidence"],
            &[],
            0,
        ),
    ) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let (Some(rule), Some(decision)) = (flags.get("rule"), flags.get("decision")) else {
        return usage(&LOG, "Missing required argument: --rule and --decision");
    };
    let pr = match flags.get("pr").map(str::parse::<u64>) {
        None => None,
        Some(Ok(pr)) => Some(pr),
        Some(Err(_)) => return usage(&LOG, "--pr must be a number"),
    };
    let ctx = match Ctx::new(flags.get("cwd"), "log") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let live = ctx.live();
    if let Err(output) = require_director(&live, "log") {
        return output;
    }
    let rules = match flight_rules::read(&ctx.cwd) {
        Ok(rules) => rules,
        Err(error) => return fail(format!("navori director log: {error}\n")),
    };
    let evidence = flags.all("evidence");
    if let Err(error) = validate_log(&rules, rule, decision, &evidence, pr, flags.get("sha")) {
        return fail(format!("navori director log: {error}\n"));
    }
    let dir = match live.store() {
        Ok(dir) => dir,
        Err(refusal) => return fail(format!("navori director log: {refusal}\n")),
    };
    let entry = Entry {
        at: now_rfc3339(),
        rule: rule.to_owned(),
        decision: decision.to_owned(),
        signer: live.signer(),
        evidence,
        pr,
        sha: flags.get("sha").map(str::to_owned),
    };
    match decisions::append(&dir, &entry) {
        Ok(()) => said(format!("Logged {rule}: {decision}\n")),
        Err(error) => fail(format!("navori director log: {error}\n")),
    }
}

fn queue_add(args: &[OsString]) -> Output {
    let flags = match parse(
        args,
        3,
        &QUEUE_ADD,
        (
            &["rule", "title", "recommend", "why", "cwd"],
            &["option"],
            &[],
            0,
        ),
    ) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let (Some(rule), Some(title), Some(recommend), Some(why)) = (
        flags.get("rule"),
        flags.get("title"),
        flags.get("recommend"),
        flags.get("why"),
    ) else {
        return usage(
            &QUEUE_ADD,
            "Missing required argument: --rule, --title, --recommend and --why",
        );
    };
    let options = flags.all("option");
    let ctx = match Ctx::new(flags.get("cwd"), "queue add") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let live = ctx.live();
    if let Err(output) = require_director(&live, "queue add") {
        return output;
    }
    let rules = match flight_rules::read(&ctx.cwd) {
        Ok(rules) => rules,
        Err(error) => return fail(format!("navori director queue add: {error}\n")),
    };
    let dir = match live.store() {
        Ok(dir) => dir,
        Err(refusal) => return fail(format!("navori director queue add: {refusal}\n")),
    };
    let new = NewItem {
        rule,
        title,
        options: &options,
        recommend,
        why,
    };
    match director::queue_add(&dir, &rules, &new, &live.signer(), &now_rfc3339()) {
        Ok(item) => said(format!(
            "Queued {}: {} (recommended: {}). The owner resolves it with `navori director queue resolve {} --choice <option>`; assign other work meanwhile.\n",
            item.id, item.title, item.recommend, item.id
        )),
        Err(error) => fail(format!("navori director queue add: {error}\n")),
    }
}

fn queue_list(args: &[OsString]) -> Output {
    let flags = match parse(args, 2, &QUEUE, (&["cwd"], &[], &[], 0)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let ctx = match Ctx::new(flags.get("cwd"), "queue") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let dir = match ctx.live().store() {
        Ok(dir) => dir,
        Err(refusal) => return fail(format!("navori director queue: {refusal}\n")),
    };
    match director::queue_list(&dir) {
        Ok(items) => {
            let pending: Vec<QueueItem> = items.into_iter().filter(QueueItem::is_pending).collect();
            if pending.is_empty() {
                said("No pending decisions.\n".to_owned())
            } else {
                said(format!(
                    "Pending decisions:\n{}",
                    director::render_queue(&pending)
                ))
            }
        }
        Err(error) => fail(format!("navori director queue: {error}\n")),
    }
}

/// Fails unless stdin and stdout are terminals: an agent's Bash has neither.
fn require_terminal(command: &str) -> Result<(), Output> {
    prompt::ensure_interactive(
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
    )
    .map_err(|_| {
        fail(format!(
            "navori director {command} needs an interactive terminal (stdin and stdout must be a TTY): the owner runs it\n"
        ))
    })
}

fn queue_resolve(args: &[OsString]) -> Output {
    let flags = match parse(args, 3, &QUEUE_RESOLVE, (&["choice", "cwd"], &[], &[], 1)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let (Some(id), Some(choice)) = (flags.positionals.first(), flags.get("choice")) else {
        return usage(
            &QUEUE_RESOLVE,
            "Missing required argument: the queue id and --choice",
        );
    };
    if let Err(output) = require_terminal("queue resolve") {
        return output;
    }
    let ctx = match Ctx::new(flags.get("cwd"), "queue resolve") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let dir = match ctx.live().store() {
        Ok(dir) => dir,
        Err(refusal) => return fail(format!("navori director queue resolve: {refusal}\n")),
    };
    let item = match director::queue_list(&dir) {
        Ok(items) => items.into_iter().find(|item| &item.id == id),
        Err(error) => return fail(format!("navori director queue resolve: {error}\n")),
    };
    let Some(item) = item else {
        return fail(format!(
            "navori director queue resolve: {}\n",
            director::QueueError::NotFound(id.clone())
        ));
    };
    if !item.is_pending() || !item.options.iter().any(|option| option == choice) {
        let error = if item.is_pending() {
            director::QueueError::Choice(id.clone(), choice.to_owned())
        } else {
            director::QueueError::Resolved(id.clone())
        };
        return fail(format!("navori director queue resolve: {error}\n"));
    }
    let mut out = said(format!(
        "{}\n  rule: {}\n  options: {}\n  recommended: {} ({})\n",
        item.title,
        item.rule,
        item.options.join(" | "),
        item.recommend,
        item.why
    ));
    prompt::flush(&mut out);
    match prompt::decide(&mut Terminal, &format!("Resolve {id} with {choice}?")) {
        Decision::Go => {}
        Decision::Stop => {
            out.stdout = "Aborted: nothing was written.\n".to_owned();
            return out;
        }
        Decision::NoTerminal => return fail(prompt::not_interactive_message("queue resolve")),
        Decision::Failed(error) => return fail(prompt::failed_message(&error)),
    }
    match director::queue_resolve(&dir, id, choice, &now_rfc3339()) {
        Ok(done) => said(format!("Resolved {} with {choice}.\n", done.id)),
        Err(error) => fail(format!("navori director queue resolve: {error}\n")),
    }
}

fn release(args: &[OsString]) -> Output {
    let flags = match parse(args, 2, &RELEASE, (&["cwd"], &[], &[], 0)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    if let Err(output) = require_terminal("release") {
        return output;
    }
    let ctx = match Ctx::new(flags.get("cwd"), "release") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let dir = match ctx.live().store() {
        Ok(dir) => dir,
        Err(refusal) => return fail(format!("navori director release: {refusal}\n")),
    };
    let mut out = said(match director::read(&dir) {
        Some(lease) => format!(
            "Director lease: session {} ({}), renewed {}\n",
            lease.session, lease.engine, lease.renewed_at
        ),
        None => "Director lease: none, or one that cannot be read\n".to_owned(),
    });
    prompt::flush(&mut out);
    match prompt::decide(&mut Terminal, "Release the director lease?") {
        Decision::Go => {}
        Decision::Stop => {
            out.stdout = "Aborted: nothing was removed.\n".to_owned();
            return out;
        }
        Decision::NoTerminal => return fail(prompt::not_interactive_message("release")),
        Decision::Failed(error) => return fail(prompt::failed_message(&error)),
    }
    match director::release(&dir) {
        Ok(true) => said("Released the director lease.\n".to_owned()),
        Ok(false) => said("There was no director lease.\n".to_owned()),
        Err(error) => fail(format!("navori director release: {error}\n")),
    }
}

/// The main checkout of the repo `cwd` belongs to: where the channel lives.
fn director_checkout(ctx: &Ctx, command: &str) -> Result<PathBuf, Output> {
    autonomy::identity(&ctx.cwd)
        .map(|identity| identity.main_checkout)
        .map_err(|_| {
            fail(format!(
                "navori director {command}: this is not a git repository with an origin remote\n"
            ))
        })
}

fn report(args: &[OsString]) -> Output {
    let flags = match parse(args, 2, &REPORT, (&["to", "body-file", "cwd"], &[], &[], 0)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let (Some(to), Some(file)) = (flags.get("to"), flags.get("body-file")) else {
        return usage(&REPORT, "Missing required argument: --to and --body-file");
    };
    let ctx = match Ctx::new(flags.get("cwd"), "report") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let checkout = match director_checkout(&ctx, "report") {
        Ok(checkout) => checkout,
        Err(output) => return output,
    };
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return fail(format!(
                "navori director report: cannot read {file}: {error}\n"
            ));
        }
    };
    let Ok(body) = String::from_utf8(bytes) else {
        return fail(format!(
            "navori director report: {file} is not UTF-8 text\n"
        ));
    };
    match director::report_now(&checkout, to, &ctx.live().signer(), &body) {
        Ok(path) => said(format!("Reported to {to}: {}\n", path.display())),
        Err(error) => fail(format!("navori director report: {error}\n")),
    }
}

fn inbox(args: &[OsString]) -> Output {
    let flags = match parse(args, 2, &INBOX, (&["for", "cwd"], &[], &[], 0)) {
        Ok(flags) => flags,
        Err(output) => return output,
    };
    let ctx = match Ctx::new(flags.get("cwd"), "inbox") {
        Ok(ctx) => ctx,
        Err(output) => return output,
    };
    let checkout = match director_checkout(&ctx, "inbox") {
        Ok(checkout) => checkout,
        Err(output) => return output,
    };
    let name = flags.get("for").unwrap_or(director::DIRECTOR);
    let store = match ctx.live().store() {
        Ok(store) => store,
        Err(refusal) => return fail(format!("navori director inbox: {refusal}\n")),
    };
    match director::take_inbox(&store, &checkout, name) {
        Ok(messages) if messages.is_empty() => said("No messages.\n".to_owned()),
        Ok(messages) => {
            let mut out = String::new();
            for message in messages {
                out.push_str(&format!(
                    "[{}] from {} {}:\n{}\n\n",
                    message.at,
                    message.from.engine,
                    message.from.session,
                    message.body.trim_end()
                ));
            }
            said(out)
        }
        Err(error) => fail(format!("navori director inbox: {error}\n")),
    }
}
