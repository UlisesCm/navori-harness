//! `navori plan classify|check|render|update|escalation-reset|acknowledge|resume`, native (spec
//! 0060 T11, R73/R74).
//!
//! The command layer of `commands/plan.ts` over `navori_core::plan`. Everything is read and
//! decided before the first byte of output or the first write, so whatever Rust does not
//! reproduce returns `None` and the invocation goes to the TS: an argv citty might read
//! differently (`--no-*`, a repeated or empty value), a state root the TS throws on uncaught, a
//! config `readConfig` rejects or Rust does not model, a JSON `JSON.parse` or zod rejects (their
//! messages are V8's and zod's), a `matches:` only a JS `RegExp` judges, a `source` projection,
//! and `classify --diff` (git, D42). `resume` (`plan::resume`) and `acknowledge`
//! (`plan::gate::acknowledge_front` and `plan::escalation`) delegate where their cores do; the
//! group delegates `gate`, which has its own manifest row.

use navori_core::fs_write::OpenWrite as _;
use navori_core::platform::fsmeta::OpenOptionsModeExt as _;
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::process::ExitCode;

use crate::cause::CauseId;
use navori_core::config::{self, Config};
use navori_core::fs::{Fs, RealFs};
use navori_core::js_json::{self, JsValue};
use navori_core::plan::acceptance_index;
use navori_core::plan::check::ProjectContext;
use navori_core::plan::classify::{
    Approver, ClassifyInput, ClassifyResult, classify, declared_flags_from_signals,
};
use navori_core::plan::draft::{DraftShape, parse_draft_shape, workplan_draft_signals};
use navori_core::plan::escalation;
use navori_core::plan::expected::{Expected, parse_expected};
use navori_core::plan::gate::{AckFront, Context, acknowledge_front};
use navori_core::plan::report::{self, Report};
use navori_core::plan::resume::{ConfigFacts, RESUME_BUDGET, ResumeInput, resume_plans};
use navori_core::plan::update::{self, Mutation};
use navori_core::posix::{js_trim, resolve};
use navori_core::process::RealRunner;
use navori_core::state_files::{self, Refusal, StateRoot, StateWrite};
use sha2::{Digest as _, Sha256};

use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::{Output, json_line, member, number, object, read_config, string};
use crate::{NativeCall, Outcome};

const FEATURE: ArgDef = ArgDef {
    name: "feature",
    kind: ArgKind::Positional,
    description: "Feature slug",
};
const DIR: ArgDef = ArgDef {
    name: "dir",
    kind: ArgKind::String,
    description: "Progress directory",
};
const CWD: ArgDef = ArgDef {
    name: "cwd",
    kind: ArgKind::String,
    description: "Repo root",
};
const JSON: ArgDef = ArgDef {
    name: "json",
    kind: ArgKind::Boolean,
    description: "Output as JSON",
};

/// The declared booleans of `classify`, in declaration order: `(camelCase name, kebab-case
/// alias, description)`.
const DECLARED: [(&str, &str, &str); 7] = [
    (
        "criticalArea",
        "critical-area",
        "Declared: touches a critical area",
    ),
    (
        "moneyCredentialsPii",
        "money-credentials-pii",
        "Declared: handles money, credentials or PII",
    ),
    (
        "multiRepo",
        "multi-repo",
        "Declared: spans two or more repos",
    ),
    (
        "newExternalDependency",
        "new-external-dependency",
        "Declared: adds a new external dependency",
    ),
    (
        "sharedContract",
        "shared-contract",
        "Declared: changes a shared contract",
    ),
    (
        "dataSchemaMigration",
        "data-schema-migration",
        "Declared: includes a data or schema migration",
    ),
    (
        "bugWithoutRootCause",
        "bug-without-root-cause",
        "Declared: bug worked without a confirmed root cause",
    ),
];

const fn boolean(name: &'static str, description: &'static str) -> ArgDef {
    ArgDef {
        name,
        kind: ArgKind::Boolean,
        description,
    }
}

const CLASSIFY: CommandDef = CommandDef {
    name: "classify",
    description: "Compute a task's complexity score and level",
    args: &[
        FEATURE,
        DIR,
        CWD,
        JSON,
        ArgDef {
            name: "files",
            kind: ArgKind::String,
            description: "Comma-separated repo-relative paths touched by the task",
        },
        ArgDef {
            name: "diff",
            kind: ArgKind::String,
            description: "Classify the work tree's changes (committed, uncommitted and untracked) against the feature's workplan instead of --files; value is the base ref (default origin/<prTarget>)",
        },
        boolean(DECLARED[0].0, DECLARED[0].2),
        boolean(DECLARED[1].0, DECLARED[1].2),
        boolean(DECLARED[2].0, DECLARED[2].2),
        boolean(DECLARED[3].0, DECLARED[3].2),
        boolean(DECLARED[4].0, DECLARED[4].2),
        boolean(DECLARED[5].0, DECLARED[5].2),
        boolean(DECLARED[6].0, DECLARED[6].2),
    ],
    sub_commands: &[],
};

const CHECK: CommandDef = CommandDef {
    name: "check",
    description: "Validate a workplan against its schema and R15's rules",
    args: &[FEATURE, DIR, CWD, JSON],
    sub_commands: &[],
};

const RENDER: CommandDef = CommandDef {
    name: "render",
    description: "Render workplan_<feature>.md from its JSON source",
    args: &[FEATURE, DIR, CWD, JSON],
    sub_commands: &[],
};

const UPDATE: CommandDef = CommandDef {
    name: "update",
    description: "Change an A<n>'s progress or append a decision, then re-render",
    args: &[
        FEATURE,
        DIR,
        CWD,
        JSON,
        ArgDef {
            name: "progress",
            kind: ArgKind::String,
            description: "A<n>=status (pendiente|cumplido|bloqueado)",
        },
        ArgDef {
            name: "decision",
            kind: ArgKind::String,
            description: "Decision text to append",
        },
        ArgDef {
            name: "date",
            kind: ArgKind::String,
            description: "Decision date (ISO), required with --decision",
        },
    ],
    sub_commands: &[],
};

const ESCALATION_RESET: CommandDef = CommandDef {
    name: "escalation-reset",
    description: "Restart the gate's rejection count for a level >= 2 feature (user approval)",
    args: &[
        FEATURE,
        DIR,
        CWD,
        JSON,
        ArgDef {
            name: "approved-by",
            kind: ArgKind::String,
            description: "Must be user",
        },
        ArgDef {
            name: "reason",
            kind: ArgKind::String,
            description: "Why another review round is authorized",
        },
    ],
    sub_commands: &[],
};

const ACKNOWLEDGE: CommandDef = CommandDef {
    name: "acknowledge",
    description: "Record one bound user workflow escalation decision; does not approve review or protected effects",
    args: &[
        FEATURE,
        CWD,
        JSON,
        ArgDef {
            name: "opening",
            kind: ArgKind::RequiredString,
            description: "Exact normal dispatch opening",
        },
        ArgDef {
            name: "decision",
            kind: ArgKind::String,
            description: "Explicit user workflow escalation decision retained by the orchestrator",
        },
        boolean(
            "inspect",
            "Read-only terminal grant and current snapshot inspection",
        ),
        ArgDef {
            name: "continue-after",
            kind: ArgKind::String,
            description: "Explicit consumed predecessor reference",
        },
        ArgDef {
            name: "authorization-id",
            kind: ArgKind::String,
            description: "Operator-assigned intent/idempotency identifier, not authentication",
        },
        ArgDef {
            name: "snapshot",
            kind: ArgKind::String,
            description: "Expected current snapshot SHA-256",
        },
    ],
    sub_commands: &[],
};

const RESUME: CommandDef = CommandDef {
    name: "resume",
    description: "Revalidate continuity without reviving stale guarantees",
    args: &[ArgDef {
        name: "json",
        kind: ArgKind::Boolean,
        description: "Output JSON",
    }],
    sub_commands: &[],
};

/// `plan gate`'s own help: citty prints it for `--help`; the hook itself has its own manifest row.
const GATE: CommandDef = CommandDef {
    name: "gate",
    description: "PreToolUse(Agent) gate for harness.planTiers (R16/R17/R19) — reads the hook payload from stdin",
    args: &[],
    sub_commands: &[],
};

const PLAN: CommandDef = CommandDef {
    name: "plan",
    description: "Classify, render, update and check a level-1/2 workplan",
    args: &[],
    sub_commands: &[
        (
            "resume",
            "Revalidate continuity without reviving stale guarantees",
        ),
        ("classify", CLASSIFY.description),
        ("render", RENDER.description),
        (
            "update",
            "Change an A<n>'s progress or append a decision, then re-render",
        ),
        ("check", CHECK.description),
        (
            "gate",
            "PreToolUse(Agent) gate for harness.planTiers (R16/R17/R19) — reads the hook payload from stdin",
        ),
        ("acknowledge", ACKNOWLEDGE.description),
        (
            "escalation-reset",
            "Restart the gate's rejection count for a level >= 2 feature (user approval)",
        ),
    ],
};

/// Names `name in subCommands` finds on `Object.prototype`: citty would run them as commands.
pub(crate) const PROTOTYPE_KEYS: &[&str] = &[
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

pub(crate) const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

const PLAN_PARENT: Parent<'static> = Parent {
    name: "plan",
    version: None,
};

const NEUTRAL_DIR: &str = ".navori/state/handoffs";
const LEGACY_DIRS: [&str; 2] = [".claude/progress", ".codex/progress"];

/// Which manifest entry selected the invocation: each row runs only its own subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Group,
    Classify,
    Check,
    Render,
    Update,
    EscalationReset,
    Acknowledge,
    Resume,
}

/// `plan` alone: usage, `--help` and unknown subcommands.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Group)
}

/// `plan classify`.
#[must_use]
pub fn run_classify(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Classify)
}

/// `plan check`.
#[must_use]
pub fn run_check(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Check)
}

/// `plan render`.
#[must_use]
pub fn run_render(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Render)
}

/// `plan update`.
#[must_use]
pub fn run_update(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Update)
}

/// `plan escalation-reset`.
#[must_use]
pub fn run_escalation_reset(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::EscalationReset)
}

/// `plan acknowledge`.
#[must_use]
pub fn run_acknowledge(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Acknowledge)
}

/// `plan resume`.
#[must_use]
pub fn run_resume(call: &NativeCall<'_>) -> Outcome {
    outcome(call.args, Row::Resume)
}

thread_local! {
    /// Set when `plan acknowledge` stops at its front matter, so the stop names that cause.
    static FRONT_UNMODELED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Row {
    /// The cause of a row that stops with `None`.
    const fn cause(self) -> CauseId {
        match self {
            Self::Group => CauseId::PlanGroup,
            Self::Classify => CauseId::PlanClassify,
            Self::Check => CauseId::PlanCheck,
            Self::Render => CauseId::PlanRender,
            Self::Update => CauseId::PlanUpdate,
            Self::EscalationReset => CauseId::PlanEscalationReset,
            Self::Acknowledge => CauseId::PlanAcknowledge,
            Self::Resume => CauseId::PlanResume,
        }
    }
}

/// Runs `row` and maps a `None` to its unmodeled stop.
fn outcome(args: &[OsString], row: Row) -> Outcome {
    run(args, row).map_or_else(
        || {
            Outcome::Unmodeled(if FRONT_UNMODELED.take() {
                CauseId::PlanAcknowledgeFront
            } else {
                row.cause()
            })
        },
        Outcome::Exit,
    )
}

fn run(args: &[OsString], row: Row) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (first, rest) = argv.split_first()?;
    if *first != "plan" || rest.contains(&"--") {
        return None;
    }
    let is_help = |a: &&str| *a == "--help" || *a == "-h";
    let help = rest.iter().any(is_help);
    let at = rest.iter().position(|a| !a.starts_with('-'));
    if rest[..at.unwrap_or(rest.len())].iter().any(|a| !is_help(a)) {
        return None;
    }
    let Some(at) = at else {
        if row != Row::Group {
            return None;
        }
        let error = (!help).then(|| "No command specified.".to_owned());
        return Some(Output::usage(&PLAN, ROOT, error).emit());
    };
    let (leaf, leaf_row) = match rest[at] {
        "classify" => (&CLASSIFY, Row::Classify),
        "check" => (&CHECK, Row::Check),
        "render" => (&RENDER, Row::Render),
        "update" => (&UPDATE, Row::Update),
        "escalation-reset" => (&ESCALATION_RESET, Row::EscalationReset),
        "acknowledge" => (&ACKNOWLEDGE, Row::Acknowledge),
        "resume" => (&RESUME, Row::Resume),
        "gate" if row == Row::Group && help && rest[at + 1..].iter().all(is_help) => {
            return Some(Output::usage(&GATE, PLAN_PARENT, None).emit());
        }
        // citty looks the name up on a plain object: these are found, and what it then does with
        // the function is the TS's (measured per key, silent or a crash).
        name if row == Row::Group && !help && PROTOTYPE_KEYS.contains(&name) => {
            let (stderr, code) = match name {
                "constructor" | "toString" | "__proto__" => ("", 0),
                "toLocaleString" => (
                    "TypeError: Object.prototype.toLocaleString called on null or undefined\n",
                    1,
                ),
                "isPrototypeOf" => {
                    return Some(
                        Output::usage(
                            &PLAN,
                            ROOT,
                            Some(format!(
                                "Unknown command {}",
                                Paint {
                                    color: !citty_no_color()
                                }
                                .cyan(name)
                            )),
                        )
                        .emit(),
                    );
                }
                _ => ("TypeError: Cannot convert undefined or null to object\n", 1),
            };
            return Some(
                Output {
                    stdout: String::new(),
                    stderr: stderr.to_owned(),
                    code,
                }
                .emit(),
            );
        }
        name if row != Row::Group
            || PROTOTYPE_KEYS.contains(&name)
            || PLAN.sub_commands.iter().any(|(sub, _)| *sub == name) =>
        {
            return None;
        }
        name => {
            let error = (!help).then(|| {
                let paint = Paint {
                    color: !citty_no_color(),
                };
                format!("Unknown command {}", paint.cyan(name))
            });
            return Some(Output::usage(&PLAN, ROOT, error).emit());
        }
    };
    if leaf_row != row {
        return None;
    }
    if help {
        return Some(Output::usage(leaf, PLAN_PARENT, None).emit());
    }
    if row == Row::Resume {
        return resume_command(&rest[at + 1..]).map(Output::emit);
    }
    let (strings, booleans): (&[&str], &[&str]) = if row == Row::Update {
        (&["dir", "cwd", "progress", "decision", "date"], &["json"])
    } else if row == Row::EscalationReset {
        (&["dir", "cwd", "approved-by", "reason"], &["json"])
    } else if row == Row::Acknowledge {
        (
            &[
                "cwd",
                "opening",
                "decision",
                "continue-after",
                "authorization-id",
                "snapshot",
            ],
            &["json", "inspect"],
        )
    } else if row == Row::Classify {
        (
            &["dir", "cwd", "files"],
            &[
                "json",
                "criticalArea",
                "critical-area",
                "moneyCredentialsPii",
                "money-credentials-pii",
                "multiRepo",
                "multi-repo",
                "newExternalDependency",
                "new-external-dependency",
                "sharedContract",
                "shared-contract",
                "dataSchemaMigration",
                "data-schema-migration",
                "bugWithoutRootCause",
                "bug-without-root-cause",
            ],
        )
    } else {
        (&["dir", "cwd"], &["json"])
    };
    let (tokens, diff) = if row == Row::Classify {
        extract_diff(&rest[at + 1..])?
    } else {
        (rest[at + 1..].to_vec(), None)
    };
    let last_wins = matches!(
        row,
        Row::Classify | Row::Check | Row::Render | Row::EscalationReset
    );
    let options = parse_leaf(&tokens, strings, booleans, last_wins)?;
    let Some(feature) = options.feature else {
        let error = "Missing required positional argument: FEATURE".to_owned();
        return Some(Output::usage(leaf, PLAN_PARENT, Some(error)).emit());
    };
    let process_cwd = std::env::current_dir().ok()?;
    let process_cwd = process_cwd.to_str()?;
    if row == Row::Acknowledge {
        // Its state root resolves inside the command's `try`: a throw is a denial.
        return acknowledge_command(feature, &options, process_cwd).map(Output::emit);
    }
    if row == Row::EscalationReset {
        // Its flags are checked before the state root, which may still throw after them.
        if let Some(out) = reset_usage(&options) {
            return Some(out.emit());
        }
    }
    // `resolveStateRoot` runs outside any `try`: its throw is an uncaught stack trace.
    let cwd = options.get("cwd").unwrap_or(process_cwd);
    let root = match state_files::resolve_state_root(cwd, process_cwd, feature, options.get("dir"))
    {
        Ok(root) => root,
        // The throw escapes: its message on stderr (the stack trace is the TS's), exit 1.
        Err(Refusal::Message(message)) => {
            return Some(
                Output {
                    stdout: String::new(),
                    stderr: format!("Error: {message}\n"),
                    code: 1,
                }
                .emit(),
            );
        }
        Err(Refusal::Unmodeled) => return None,
    };
    let out = match row {
        Row::Classify => match diff {
            Some(base) => classify_diff(feature, &options, &root, base)?,
            None => classify_command(feature, &options, &root)?,
        },
        Row::Check => check_command(feature, &options, &root)?,
        Row::Render => render_command(feature, &options, &root)?,
        Row::Update => update_command(feature, &options, &root)?,
        Row::EscalationReset => reset_command(feature, &options, &root)?,
        Row::Group | Row::Resume | Row::Acknowledge => return None,
    };
    Some(out.emit())
}

/// The args of a leaf as citty would read them.
#[derive(Debug, Default, PartialEq, Eq)]
struct LeafOptions<'a> {
    feature: Option<&'a str>,
    /// Every positional, the feature included (citty's `_`).
    positionals: usize,
    strings: Vec<(&'static str, &'a str)>,
    booleans: Vec<&'static str>,
    /// Declared booleans given as `--no-<name>`: explicitly false, which wins over a draft.
    negated: Vec<&'static str>,
    json: bool,
}

impl<'a> LeafOptions<'a> {
    fn get(&self, name: &str) -> Option<&'a str> {
        self.strings
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
    }

    /// A declared boolean given in either spelling.
    fn flag(&self, camel: &str, kebab: &str) -> bool {
        self.booleans.iter().any(|b| *b == camel || *b == kebab)
    }

    /// A declared boolean given as `--no-<name>` in either spelling (and not turned on after).
    fn negated(&self, camel: &str, kebab: &str) -> bool {
        self.negated.iter().any(|b| *b == camel || *b == kebab)
    }
}

/// `None` for any shape whose citty reading is not certain: unknown or short options, a `--no-*`
/// that is not a declared boolean's, a boolean with `=`, a repeated string option (unless
/// `last_wins`, where citty keeps the last value) or a value that is empty or looks like an option.
fn parse_leaf<'a>(
    tokens: &[&'a str],
    strings: &[&'static str],
    booleans: &[&'static str],
    last_wins: bool,
) -> Option<LeafOptions<'a>> {
    let mut options = LeafOptions::default();
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        let Some(body) = token.strip_prefix("--") else {
            if token.starts_with('-') {
                return None;
            }
            if options.feature.is_none() {
                options.feature = Some(token);
            }
            options.positionals += 1;
            continue;
        };
        if let Some(name) = booleans.iter().find(|b| **b == body) {
            if *name == "json" {
                options.json = true;
            } else {
                options.negated.retain(|n| n != name);
                options.booleans.push(name);
            }
            continue;
        }
        if let Some(name) = body
            .strip_prefix("no-")
            .and_then(|rest| booleans.iter().find(|b| **b == rest && **b != "json"))
        {
            options.booleans.retain(|b| b != name);
            options.negated.push(name);
            continue;
        }
        let (name, inline) = body
            .split_once('=')
            .map_or((body, None), |(n, v)| (n, Some(v)));
        let name = *strings.iter().find(|known| **known == name)?;
        // Only `--progress` repeats (`restoreRepeatedFlags`); elsewhere a repeat keeps the last
        // value where the leaf does not restore it, and is unmodeled where it does.
        if name != "progress" && options.get(name).is_some() {
            if !last_wins {
                return None;
            }
            options.strings.retain(|(key, _)| *key != name);
        }
        let value = if let Some(inline) = inline {
            inline
        } else {
            let next = *tokens.get(index)?;
            index += 1;
            next
        };
        if value.is_empty() || value.starts_with('-') {
            return None;
        }
        options.strings.push((name, value));
    }
    Some(options)
}

fn print_warnings(out: &mut Output, config: &Config) {
    for warning in &config.warnings {
        out.stderr.push_str(warning);
        out.stderr.push('\n');
    }
}

/// `z.array(z.string())`-like read of a config list: `None` when it is not one Rust carries.
fn string_list(value: Option<&JsValue>) -> Option<Option<Vec<String>>> {
    match value {
        None | Some(JsValue::Undefined) => Some(None),
        Some(JsValue::Array(items)) => items
            .iter()
            .map(|item| match item {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(Some),
        Some(_) => None,
    }
}

/// `projectClassifyContext(cwd)`, printing the warnings its `readConfig` writes.
fn project_context(out: &mut Output, cwd: &str) -> Option<ProjectContext> {
    let path = format!("{cwd}/navori.config.json");
    let config = if std::path::Path::new(&path).exists() {
        match config::read(&std::fs::read(&path).ok()?) {
            Ok(config) => Some(config),
            // Lossy decoding is Node's; every other `readConfig` throw is caught by the TS.
            Err(config::Delegate::NotUtf8) => return None,
            Err(_) => None,
        }
    } else {
        None
    };
    let Some(config) = config else {
        // `readConfig` throws on a missing or invalid file and the TS catches it.
        return Some(ProjectContext::default());
    };
    print_warnings(out, &config);
    let project = member(Some(&config.data), "project");
    Some(ProjectContext {
        critical_paths: string_list(member(project, "criticalPaths"))?,
        local_skill_ids: string_list(member(project, "localSkills"))?,
    })
}

/// Reads a state artifact as text: `Ok(None)` when absent, `None` when Rust cannot reproduce the
/// read (an error the TS would throw, or bytes that are not UTF-8).
fn read_artifact(path: &str) -> Option<Option<String>> {
    if std::fs::metadata(path).is_err() {
        return Some(None);
    }
    let bytes = std::fs::read(path).ok()?;
    String::from_utf8(bytes).ok().map(Some)
}

fn fail(out: &mut Output, message: &str) {
    out.stderr.push_str(message);
    out.stderr.push('\n');
    out.code = 1;
}

// ---------------------------------------------------------------------------------------------
// classify

/// A draft's `files[].path` and `classification.signals`.
type Draft = (Vec<String>, Vec<String>);

/// `readDraftClassifyContext(path)`: `Ok(None)` without a draft, `Err(message)` for a broken one.
fn read_draft(path: &str) -> Option<Result<Option<Draft>, String>> {
    let Some(text) = read_artifact(path)? else {
        return Some(Ok(None));
    };
    // `cannot read draft workplan …: <V8's message>` is the TS's.
    let raw = js_json::parse(&text)?;
    let shape = match &raw {
        JsValue::Object(record) => parse_draft_shape(record)?,
        // An array reads as an object without `files` or `classification`.
        JsValue::Array(_) => Ok(DraftShape::default()),
        _ => return Some(Err(format!("draft workplan {path} is not a JSON object"))),
    };
    Some(match shape {
        Ok(shape) => Ok(Some((shape.files, shape.signals))),
        Err(error) => Err(format!("draft workplan {path}: {}", error.message())),
    })
}

/// `splitList(value)`.
fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(|v| js_trim(v).to_owned())
        .filter(|v| !v.is_empty())
        .collect()
}

/// `--diff [<base>]` as `reparseBareValueFlags` reads it: a bare `--diff` (last, or before
/// another flag) is `""`. The other tokens go to [`parse_leaf`].
fn extract_diff<'a>(tokens: &[&'a str]) -> Option<(Vec<&'a str>, Option<&'a str>)> {
    let mut rest = Vec::new();
    let mut diff = None;
    let mut all_spaced = true;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        let (value, spaced) = if token == "--diff" {
            match tokens.get(index) {
                Some(next) if !next.starts_with('-') => {
                    index += 1;
                    (*next, true)
                }
                _ => ("", true),
            }
        } else if let Some(value) = token.strip_prefix("--diff=") {
            (value, false)
        } else {
            rest.push(token);
            continue;
        };
        // A repeated `--diff <base> --diff <base>` keeps the last one (measured on the pinned TS);
        // a bare or `=` form in a repeat is read in ways only the TS knows.
        if let Some(previous) = diff.replace(value)
            && (!spaced || !all_spaced || value.is_empty() || previous.is_empty())
        {
            return None;
        }
        all_spaced &= spaced;
    }
    Some((rest, diff))
}

/// `gitLines(cwd, args)`: the NUL-split stdout of a successful git; `None` where `execFileSync`
/// throws (its message carries git's stderr).
fn git_lines(cwd: &str, args: &[&str]) -> Option<Vec<String>> {
    let env = navori_core::plan::evidence::process_env();
    let mut full = vec!["-c", "core.fsmonitor=false", "--no-optional-locks"];
    full.extend_from_slice(args);
    let output = navori_core::process::ProcessRunner::run(
        &RealRunner,
        &navori_core::process::Request {
            program: "git",
            args: &full,
            cwd: std::path::Path::new(cwd),
            env: &env,
            input: None,
            timeout: std::time::Duration::from_secs(60 * 60),
        },
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some(
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

/// `classifyDiff(root, feature, base, json, project)` (`plan classify <feature> --diff`).
fn classify_diff(
    feature: &str,
    options: &LeafOptions<'_>,
    root: &StateRoot,
    base: &str,
) -> Option<Output> {
    let mut out = Output::default();
    let project = project_context(&mut out, &root.cwd)?;
    let base = if base.is_empty() {
        // `defaultDiffBase`: a second `readConfig` (its warnings print again), or `origin/main`.
        match read_config(&root.cwd)? {
            None => "origin/main".to_owned(),
            Some(config) => {
                for warning in &config.warnings {
                    out.stderr.push_str(warning);
                    out.stderr.push('\n');
                }
                let effective = navori_core::config::effective_config(&config.data);
                match (
                    member(Some(&effective), "prTarget"),
                    member(Some(&effective), "branchBase"),
                ) {
                    (Some(JsValue::String(t)), _)
                    | (None | Some(JsValue::Undefined), Some(JsValue::String(t))) => {
                        format!("origin/{}", t.to_rust()?)
                    }
                    _ => return None,
                }
            }
        }
    } else {
        base.to_owned()
    };
    let path = match state_files::artifact_path(root, &format!("workplan_{feature}.json")) {
        Ok(path) => path,
        Err(_) => return None,
    };
    // A `plan classify` draft counts as no workplan but keeps its declared signals (#1571).
    let (has_workplan, plan, draft_signals) = match read_artifact(&path)? {
        None => (false, None, None),
        Some(text) => {
            // `readDraftSignals` swallows a JSON error, then `readWorkplanOrExit` prints V8's
            // message: both go to the TS.
            let raw = js_json::parse(&text)?;
            match workplan_draft_signals(&raw)? {
                Some(signals) => (false, None, Some(signals)),
                None => (
                    true,
                    Some(navori_core::plan::check::workplan_level_signals(&raw)?),
                    None,
                ),
            }
        }
    };
    let declared_level = plan.as_ref().map_or(0, |(level, _)| *level);
    let merge_base = git_lines(&root.cwd, &["merge-base", "HEAD", &base])?
        .first()
        .map(|s| js_trim(s).to_owned())
        .unwrap_or_default();
    let since = if merge_base.is_empty() {
        base.as_str()
    } else {
        merge_base.as_str()
    };
    // `[...new Set([...tracked, ...untracked])].sort()`.
    let mut files = git_lines(&root.cwd, &["diff", "--name-only", "-z", since])?;
    files.extend(git_lines(
        &root.cwd,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?);
    files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    files.dedup();
    let declared = plan
        .as_ref()
        .map(|(_, signals)| signals)
        .or(draft_signals.as_ref())
        .map(|signals| declared_flags_from_signals(signals))
        .unwrap_or_default();
    let input = ClassifyInput {
        files: files.clone(),
        critical_area: declared.critical_area,
        money_credentials_pii: declared.money_credentials_pii,
        multi_repo: declared.multi_repo,
        new_external_dependency: declared.new_external_dependency,
        shared_contract: declared.shared_contract,
        data_schema_migration: declared.data_schema_migration,
        bug_without_root_cause: declared.bug_without_root_cause,
        critical_paths: project.critical_paths.clone().unwrap_or_default(),
        local_skill_ids: project.local_skill_ids.map(|ids| ids.into_iter().collect()),
    };
    let result = classify(&input)?;
    let exceeds = result.level > declared_level;
    // `reviewDepth(hasWorkplan, result, criticalPaths)`.
    let depth: (&str, Option<&str>) = if has_workplan {
        ("full", Some("workplan"))
    } else if result.level != 0 {
        ("full", Some("level"))
    } else if result.signals.iter().any(|s| s.starts_with("floor:")) {
        ("full", Some("floor"))
    } else if project.critical_paths.as_ref().is_none_or(Vec::is_empty) {
        ("full", Some("criticalPaths-undeclared"))
    } else if result
        .signals
        .iter()
        .any(|s| s.starts_with("critical-area:"))
    {
        ("full", Some("critical-path-matched"))
    } else {
        ("light", None)
    };
    if options.json {
        let mut fields = vec![
            ("score", JsValue::Number(f64::from(result.score))),
            ("level", JsValue::Number(f64::from(result.level))),
            (
                "signals",
                JsValue::Array(result.signals.iter().map(|s| string(s)).collect()),
            ),
            ("nonTrivialCeiling", number(result.non_trivial_ceiling)),
            ("base", string(&base)),
            (
                "files",
                JsValue::Array(files.iter().map(|f| string(f)).collect()),
            ),
            ("declaredLevel", JsValue::Number(f64::from(declared_level))),
            ("exceedsDeclared", JsValue::Bool(exceeds)),
            ("workplan", JsValue::Bool(has_workplan)),
            ("reviewDepth", string(depth.0)),
        ];
        if let Some(reason) = depth.1 {
            fields.push(("depthReason", string(reason)));
        }
        fields.extend(approval_fields(&result));
        json_line(&mut out, &object(fields));
    } else {
        let signals = if result.signals.is_empty() {
            "(none)".to_owned()
        } else {
            result.signals.join(", ")
        };
        out.stdout.push_str(&format!(
            "Diff vs {base}: Complexity: {}/10 · Level: {} (declared: {declared_level})\nSignals: {signals}\n{}",
            result.score,
            result.level,
            approval_line(&result)
        ));
        out.stdout.push_str(&if exceeds {
            format!(
                "Exceeds declared level: yes — the diff outgrew the workplan (level {} > {declared_level}).\n",
                result.level
            )
        } else {
            "Exceeds declared level: no.\n".to_owned()
        });
        out.stdout.push_str(&format!(
            "Review depth: {}{}\n",
            depth.0,
            depth.1.map_or_else(String::new, |r| format!(" ({r})"))
        ));
    }
    out.code = u8::from(exceeds);
    Some(out)
}

/// The `Approval:` line, printed only at level 2 (levels 0 and 1 keep their output).
fn approval_line(result: &ClassifyResult) -> String {
    if result.level != 2 {
        return String::new();
    }
    match result.approver {
        Approver::Coordinator => "Approval: coordinator (level 2 by score)\n".to_owned(),
        Approver::User => format!("Approval: user (floor: {})\n", result.floors.join(", ")),
    }
}

/// The `approval` and `floors` JSON fields, present on every result.
fn approval_fields(result: &ClassifyResult) -> Vec<(&'static str, JsValue)> {
    vec![
        ("approval", string(result.approver.as_str())),
        (
            "floors",
            JsValue::Array(result.floors.iter().map(|f| string(f)).collect()),
        ),
    ]
}

fn classify_command(feature: &str, options: &LeafOptions<'_>, root: &StateRoot) -> Option<Output> {
    let mut out = Output::default();
    let project = project_context(&mut out, &root.cwd)?;
    let files_arg = options.get("files");
    let mut draft = None;
    if files_arg.is_none() {
        let read = match state_files::artifact_path(root, &format!("workplan_{feature}.json")) {
            Ok(path) => read_draft(&path)?,
            Err(Refusal::Message(message)) => Err(message),
            Err(Refusal::Unmodeled) => return None,
        };
        match read {
            Ok(found) => draft = found,
            Err(message) => {
                fail(&mut out, &message);
                return Some(out);
            }
        }
    }
    if files_arg.is_none() && draft.as_ref().is_none_or(|(files, _)| files.is_empty()) {
        fail(
            &mut out,
            "classify needs --files, --diff or a workplan draft with files; refusing to report level 0 for an empty list",
        );
        return Some(out);
    }
    let declared = draft
        .as_ref()
        .map(|(_, signals)| declared_flags_from_signals(signals))
        .unwrap_or_default();
    let on = |index: usize, from_draft: bool| {
        let (camel, kebab, _) = DECLARED[index];
        if options.negated(camel, kebab) && !options.flag(camel, kebab) {
            return false;
        }
        options.flag(camel, kebab) || from_draft
    };
    let input = ClassifyInput {
        files: files_arg.map_or_else(
            || draft.map(|(files, _)| files).unwrap_or_default(),
            split_list,
        ),
        critical_area: on(0, declared.critical_area),
        money_credentials_pii: on(1, declared.money_credentials_pii),
        multi_repo: on(2, declared.multi_repo),
        new_external_dependency: on(3, declared.new_external_dependency),
        shared_contract: on(4, declared.shared_contract),
        data_schema_migration: on(5, declared.data_schema_migration),
        bug_without_root_cause: on(6, declared.bug_without_root_cause),
        critical_paths: project.critical_paths.unwrap_or_default(),
        local_skill_ids: project.local_skill_ids.map(|ids| ids.into_iter().collect()),
    };
    let result = classify(&input)?;
    if options.json {
        let signals = result.signals.iter().map(|s| string(s)).collect();
        let mut fields = vec![
            ("score", JsValue::Number(f64::from(result.score))),
            ("level", JsValue::Number(f64::from(result.level))),
            ("signals", JsValue::Array(signals)),
            ("nonTrivialCeiling", number(result.non_trivial_ceiling)),
        ];
        fields.extend(approval_fields(&result));
        json_line(&mut out, &object(fields));
    } else {
        let signals = if result.signals.is_empty() {
            "(none)".to_owned()
        } else {
            result.signals.join(", ")
        };
        out.stdout.push_str(&format!(
            "Complexity: {}/10 · Level: {}\nSignals: {signals}\n{}",
            result.score,
            result.level,
            approval_line(&result)
        ));
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// check

fn report_json(report: &Report) -> JsValue {
    let list = |items: &[report::Finding]| {
        JsValue::Array(
            items
                .iter()
                .map(|f| {
                    object(vec![
                        ("rule", string(f.rule)),
                        ("message", string(&f.message)),
                    ])
                })
                .collect(),
        )
    };
    object(vec![
        ("ok", JsValue::Bool(report.ok)),
        ("findings", list(&report.findings)),
        ("warnings", list(&report.warnings)),
    ])
}

/// The workplan JSON of `feature`: `Ok(raw)`, `Err(())` once "workplan not found" is in `out`,
/// `None` where the TS's answer is its own (an artifact path it throws on, an unreadable or
/// unparsable file).
fn read_workplan(out: &mut Output, root: &StateRoot, feature: &str) -> Option<Result<JsValue, ()>> {
    let path = state_files::artifact_path(root, &format!("workplan_{feature}.json")).ok()?;
    let Some(text) = read_artifact(&path)? else {
        fail(out, &format!("workplan not found: {path}"));
        return Some(Err(()));
    };
    Some(Ok(js_json::parse(&text)?))
}

/// `readWorkplanOrExit` for a workplan the schema rejects: `invalid workplan: <path>: <reason>`
/// per problem on stderr, exit 1. The reasons are this port's own wording, not zod's.
fn reject_invalid_workplan(out: &mut Output, raw: &JsValue) -> bool {
    let Some(issues) = navori_core::plan::check::schema_issues(raw) else {
        return false;
    };
    for (path, reason) in issues {
        out.stderr
            .push_str(&format!("invalid workplan: {path}: {reason}\n"));
    }
    out.code = 1;
    true
}

fn check_command(feature: &str, options: &LeafOptions<'_>, root: &StateRoot) -> Option<Output> {
    let mut out = Output::default();
    let raw = match read_workplan(&mut out, root, feature)? {
        Ok(raw) => raw,
        Err(()) => return Some(out),
    };
    let project = project_context(&mut out, &root.cwd)?;
    let report = report::check_report(&raw, feature, &project)?;
    if options.json {
        json_line(&mut out, &report_json(&report));
    } else {
        out.stdout.push_str(&report::format_report(&report));
        out.stdout.push('\n');
    }
    out.code = if report.ok { 0 } else { 2 };
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// render

/// `withPlanStateLock`: `<stateRoot>/.plan-update.lock`, created exclusively like
/// `openSync(…, "wx")` with the pid breadcrumb, and removed when dropped. The lock coordinates
/// writers; it is not output of the command, so it does not go through [`Fs`].
struct PlanStateLock {
    path: String,
}

impl PlanStateLock {
    fn acquire(path: String) -> Result<Self, String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open_write(&path)
            .map_err(|e| format!("cannot take {path}: {e}"))?;
        let _ = writeln!(file, "{}", std::process::id());
        Ok(Self { path })
    }
}

impl Drop for PlanStateLock {
    fn drop(&mut self) {
        let _ = navori_core::fs_write::remove_file(&self.path);
    }
}

/// A planned write; `None` where `writeStateFileAtomic` would throw or Rust does not model it.
fn plan_write(root: &StateRoot, name: &str) -> Option<StateWrite> {
    state_files::plan_state_write(root, name, std::process::id())
        .ok()?
        .ok()
}

/// What the writer produces once it holds the lock: the JSON (`plan update` only) and the
/// Markdown. `Err` is a refusal the command reports as a usage error, before any write.
type PlanContent = Result<(Option<String>, String), String>;

/// How [`write_plan`] ended.
enum Written {
    Done,
    /// The content was refused under the lock; nothing was written.
    Refused(String),
    /// A write failed after the planned checks (the TS throws uncaught there).
    Failed(String),
}

/// Writes a workplan's files under `withPlanStateLock` as `writeWorkplanAndRender` does: the
/// JSON (`plan update` only), the Markdown and the acceptance index. `content` runs holding the
/// lock, so what it reads is what no other writer can change before the write. Every throw is
/// planned before the first write: `None` is a case this port does not model.
fn write_plan(
    root: &StateRoot,
    feature: &str,
    with_json: bool,
    content: &dyn Fn() -> Option<PlanContent>,
) -> Option<Written> {
    // `writeAcceptanceIndex`: the neutral directory, both legacy ones and the root's own.
    let mut dirs: Vec<String> = std::iter::once(NEUTRAL_DIR)
        .chain(LEGACY_DIRS)
        .map(|dir| resolve(&root.cwd, dir))
        .collect();
    dirs.push(root.path.clone());
    let json_name = format!("workplan_{feature}.json");
    let json_path = state_files::artifact_path(root, &json_name).ok()?;
    let neutral = StateRoot {
        cwd: root.cwd.clone(),
        dir: NEUTRAL_DIR.to_owned(),
        path: resolve(&root.cwd, NEUTRAL_DIR),
    };
    if !state_files::plan_state_dirs(root).ok()?.is_empty() {
        return None;
    }
    let lock = state_files::artifact_path(root, ".plan-update.lock").ok()?;
    if std::fs::symlink_metadata(&lock).is_ok() {
        return None;
    }
    let json_write = if with_json {
        Some(plan_write(root, &json_name)?)
    } else {
        None
    };
    let md = plan_write(root, &format!("workplan_{feature}.md"))?;
    state_files::artifact_path(&neutral, "acceptance-index").ok()?;
    let expected = plan_write(&neutral, "acceptance-expected.jsonl")?;
    let index_write = plan_write(&neutral, "acceptance-index")?;
    let mut fs = match state_files::state_fs(root) {
        Ok(fs) => fs,
        Err(message) => return Some(Written::Failed(message)),
    };
    let _lock = PlanStateLock::acquire(lock).ok()?;
    let (json, markdown) = match content()? {
        Ok(content) => content,
        Err(message) => return Some(Written::Refused(message)),
    };
    let index = acceptance_index::build(
        &dirs,
        json.as_deref().map(|text| (json_path.as_str(), text)),
    )?;
    let fs: &mut dyn Fs = &mut fs;
    let written = match (&json_write, &json) {
        (Some(write), Some(text)) => state_files::write_state_file(fs, write, text),
        _ => Ok(()),
    }
    .and_then(|()| state_files::write_state_file(fs, &md, &markdown))
    .and_then(|()| state_files::write_state_file(fs, &expected, &index.expected))
    // `expected` created the neutral directory if it was missing.
    .and_then(|()| state_files::write_state_file(fs, &index_write, &index.index));
    Some(match written {
        Ok(()) => Written::Done,
        Err(message) => Written::Failed(message),
    })
}

fn render_command(feature: &str, options: &LeafOptions<'_>, root: &StateRoot) -> Option<Output> {
    let mut out = Output::default();
    let raw = match read_workplan(&mut out, root, feature)? {
        Ok(raw) => raw,
        Err(()) => return Some(out),
    };
    if reject_invalid_workplan(&mut out, &raw) {
        return Some(out);
    }
    let markdown = report::render_workplan(&raw)?;
    match write_plan(root, feature, false, &|| Some(Ok((None, markdown.clone()))))? {
        Written::Done => {}
        // The TS throws uncaught here, after the checks above: only stderr reports it.
        Written::Refused(message) | Written::Failed(message) => {
            fail(&mut out, &format!("navori-rust: {message}"));
            return Some(out);
        }
    }
    if options.json {
        json_line(&mut out, &object(vec![("rendered", JsValue::Bool(true))]));
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// update

/// `failUsage(message)`: one stderr line, exit 1.
fn usage_error(out: &mut Output, message: &str) {
    fail(out, &format!("ERROR: {message}"));
}

/// `evidenceRequired(cwd)`: whether an identified Claude child, Pi or Codex session must back a
/// `cumplido` with host-recorded evidence. `None` where Rust cannot reproduce the read.
fn evidence_required(out: &mut Output, cwd: &str) -> Option<bool> {
    let claude_child = std::env::var_os("CLAUDE_CODE_CHILD_SESSION").is_some_and(|v| v == "1");
    let pi_session = match std::env::var_os("PI_SESSION_ID") {
        None => false,
        Some(v) => {
            let v = v.to_str()?;
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }
    };
    let codex_session = std::env::var_os("CODEX_THREAD_ID").is_some_and(|v| !v.is_empty());
    if !claude_child && !pi_session && !codex_session {
        return Some(false);
    }
    let path = format!("{cwd}/navori.config.json");
    // An absent config means no navori setup (R12).
    if !std::path::Path::new(&path).exists() {
        return Some(false);
    }
    match config::read(&std::fs::read(&path).ok()?) {
        Ok(config) => {
            print_warnings(out, &config);
            let engine = if claude_child {
                "claude"
            } else if pi_session {
                "pi"
            } else {
                "codex"
            };
            let JsValue::Array(engines) = member(Some(&config.data), "engines")? else {
                return None;
            };
            Some(
                engines.iter().any(
                    |e| matches!(e, JsValue::String(s) if s.to_rust().as_deref() == Some(engine)),
                ),
            )
        }
        Err(config::Delegate::NotUtf8) => None,
        // Inside an identified session a config that exists but does not read fails closed.
        Err(_) => Some(true),
    }
}

/// `readImplWorktree`: the `worktree` of the feature's `impl_<feature>.json`, if readable.
fn impl_worktree(root: &StateRoot, feature: &str) -> Option<Option<String>> {
    let path = state_files::artifact_path(root, &format!("impl_{feature}.json")).ok()?;
    let Some(text) = read_artifact(&path)? else {
        return Some(None);
    };
    // An unparsable file is `undefined` in the TS (its catch).
    let Some(JsValue::Object(raw)) = js_json::parse(&text) else {
        return Some(None);
    };
    Some(match raw.get("worktree") {
        Some(JsValue::String(text)) => text.to_rust().filter(|t| !t.is_empty()),
        _ => None,
    })
}

/// `rejectCumplido`: ERROR / WHY / FIX, or the structured form with `--json`; exit 1.
/// The TS audit event (`appendCliEvent`) is not ported: audit is retired in Rust.
fn reject_cumplido(out: &mut Output, id: &str, command: &str, why: &str, fix: &str, json: bool) {
    let what = format!("{id} not marked cumplido — no valid evidence");
    if json {
        let error = object(vec![
            ("what", string(&what)),
            ("why", string(why)),
            ("fix", string(fix)),
            ("command", string(command)),
        ]);
        json_line(
            out,
            &object(vec![
                ("updated", JsValue::Bool(false)),
                ("id", string(id)),
                ("error", error),
            ]),
        );
    }
    out.stderr
        .push_str(&format!("ERROR: {what}\nWHY:   {why}\nFIX:   {fix}\n"));
    out.code = 1;
}

fn update_command(feature: &str, options: &LeafOptions<'_>, root: &StateRoot) -> Option<Output> {
    let mut out = Output::default();
    let raw = match read_workplan(&mut out, root, feature)? {
        Ok(raw) => raw,
        Err(()) => return Some(out),
    };
    if reject_invalid_workplan(&mut out, &raw) {
        return Some(out);
    }
    let criteria = report::criteria(&raw)?;
    let progress: Vec<&str> = options
        .strings
        .iter()
        .filter(|(key, _)| *key == "progress")
        .map(|(_, value)| *value)
        .collect();
    let decision = options.get("decision");
    let date = options.get("date");
    if !progress.is_empty() && decision.is_some() {
        usage_error(&mut out, "--progress and --decision are mutually exclusive");
        return Some(out);
    }
    if let Some(date) = date
        && !update::is_iso_date(date)
    {
        let quoted = JsValue::string(date).stringify(None)?;
        usage_error(
            &mut out,
            &format!("--date must be an ISO date (YYYY-MM-DD), got {quoted}"),
        );
        return Some(out);
    }
    let mut updates = Vec::new();
    if !progress.is_empty() {
        for entry in &progress {
            let Some((id, status)) = update::progress_entry(entry) else {
                usage_error(
                    &mut out,
                    &format!(
                        "--progress must look like A1=pendiente|cumplido|bloqueado, got \"{entry}\""
                    ),
                );
                return Some(out);
            };
            updates.push(Mutation::Progress { id, status });
        }
    } else if let Some(text) = decision {
        let Some(date) = date else {
            usage_error(&mut out, "--decision requires --date");
            return Some(out);
        };
        updates.push(Mutation::Decision {
            text: text.to_owned(),
            date: date.to_owned(),
        });
    } else {
        usage_error(&mut out, "plan update requires --progress or --decision");
        return Some(out);
    }
    // `applyWorkplanUpdate` over every update first: an unknown id throws.
    for update in &updates {
        if let Mutation::Progress { id, .. } = update
            && !criteria.iter().any(|(known, _, _)| known == id)
        {
            fail(&mut out, &format!("unknown acceptance id: {id}"));
            return Some(out);
        }
    }
    let required = evidence_required(&mut out, &root.cwd)?;
    let mut mutations = Vec::new();
    for update in updates {
        let Mutation::Progress { id, status } = &update else {
            mutations.push(update);
            continue;
        };
        let (id, status) = (id.clone(), status.clone());
        mutations.push(update);
        if status != "cumplido" {
            mutations.push(Mutation::Evidence { id, value: None });
            continue;
        }
        let Some((_, command, expected)) = criteria.iter().find(|(known, _, _)| *known == id)
        else {
            continue;
        };
        if required {
            let env = navori_core::plan::evidence::process_env();
            let git = navori_core::plan::evidence::Git {
                runner: &RealRunner,
                env: &env,
                deadline: None,
            };
            let worktree = impl_worktree(root, feature)?;
            let verdict = navori_core::plan::evidence::validate_evidence(
                &git,
                &navori_core::plan::evidence::ValidateInput {
                    root,
                    feature,
                    id: &id,
                    command,
                    expected,
                    impl_worktree: worktree.as_deref().map(std::path::Path::new),
                    delivery_binding: None,
                    current: None,
                },
            )?;
            match verdict {
                navori_core::plan::evidence::EvidenceVerdict::Ok(evidence) => {
                    mutations.push(Mutation::Evidence {
                        id,
                        value: Some(evidence),
                    });
                }
                navori_core::plan::evidence::EvidenceVerdict::Failed { why, fix } => {
                    reject_cumplido(&mut out, &id, command, &why, &fix, options.json);
                    return Some(out);
                }
            }
            continue;
        }
        if parse_expected(expected)? != Expected::Free {
            let why = "comparison not recorded for the current expected value";
            let fix = "Structured expectations require host-recorded evidence; an unsupported-engine acknowledgement cannot verify them.";
            reject_cumplido(&mut out, &id, command, why, fix, options.json);
            return Some(out);
        }
        mutations.push(Mutation::Evidence {
            id: id.clone(),
            value: Some(update::unevidenced()),
        });
        out.stderr.push_str(&format!(
            "WARNING: {id} marked cumplido without evidence — this engine/session exposes no verifiable Bash success signal\n"
        ));
    }
    // Phase 2 (R11): the JSON is read again under the state lock and the mutations go over that
    // copy, so a concurrent update stacks instead of being overwritten by what was read above.
    let path = state_files::artifact_path(root, &format!("workplan_{feature}.json")).ok()?;
    let content = || -> Option<PlanContent> {
        let reread = |why: &str| Some(Err(format!("cannot re-read {path}: {why}")));
        let Some(text) = read_artifact(&path)? else {
            return reread("no such file");
        };
        let Some(fresh) = js_json::parse(&text) else {
            return reread("it is not valid JSON");
        };
        let current = report::criteria(&fresh).unwrap_or_default();
        let same = |id: &str, known: Option<(&str, &str)>| {
            current.iter().any(|(now, command, expected)| {
                now == id && known.is_none_or(|k| k == (command.as_str(), expected.as_str()))
            })
        };
        // What was validated above must still be what the file says: the id for every status,
        // and the command and expected value a `cumplido` was judged against.
        let unchanged = mutations.iter().all(|mutation| match mutation {
            Mutation::Progress { id, status } if status == "cumplido" => criteria
                .iter()
                .find(|(known, _, _)| known == id)
                .is_some_and(|(_, command, expected)| same(id, Some((command, expected)))),
            Mutation::Progress { id, .. } => same(id, None),
            _ => true,
        });
        if !unchanged {
            return Some(Err("criterion changed concurrently; rerun".to_owned()));
        }
        let next = update::apply_mutations(&fresh, &mutations)?;
        if let Some(issues) = navori_core::plan::check::schema_issues(&next) {
            let reasons: Vec<String> = issues
                .into_iter()
                .map(|(at, reason)| format!("{at}: {reason}"))
                .collect();
            return Some(Err(format!(
                "update would write an invalid workplan: {}",
                reasons.join("; ")
            )));
        }
        let markdown = report::render_workplan(&next)?;
        let json = format!("{}\n", next.stringify(Some(2))?);
        Some(Ok((Some(json), markdown)))
    };
    match write_plan(root, feature, true, &content)? {
        Written::Done => {}
        Written::Refused(message) => {
            usage_error(&mut out, &message);
            return Some(out);
        }
        Written::Failed(message) => {
            fail(&mut out, &format!("navori-rust: {message}"));
            return Some(out);
        }
    }
    if options.json {
        json_line(&mut out, &object(vec![("updated", JsValue::Bool(true))]));
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// escalation-reset

/// The flag checks `escalation-reset` runs before the state root.
fn reset_usage(options: &LeafOptions<'_>) -> Option<Output> {
    let mut out = Output::default();
    let reason = js_trim(options.get("reason").unwrap_or_default());
    if options.get("approved-by") != Some("user") {
        usage_error(&mut out, "escalation-reset requires --approved-by user");
    } else if reason.is_empty() {
        usage_error(&mut out, "escalation-reset requires a non-empty --reason");
    } else if reason.encode_utf16().count() > 4096 {
        usage_error(&mut out, "escalation-reset reason exceeds 4096 characters");
    } else {
        return None;
    }
    Some(out)
}

/// `readPlanSnapshot(path, maximum)`: `Some(None)` when absent, `None` where the TS throws.
fn snapshot(path: &str, maximum: u64) -> Option<Option<String>> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        Err(_) => None,
        Ok(meta) if !meta.is_file() || meta.len() > maximum => None,
        Ok(_) => String::from_utf8(std::fs::read(path).ok()?).ok().map(Some),
    }
}

/// `reconcileHistory`: only an escalation directory without escalation records is modeled.
fn escalation_records_absent(root: &StateRoot, feature: &str) -> Option<()> {
    let neutral =
        state_files::resolve_state_root(&root.cwd, &root.cwd, feature, Some(NEUTRAL_DIR)).ok()?;
    let Ok(entries) = std::fs::read_dir(&neutral.path) else {
        return std::fs::metadata(&neutral.path).is_err().then_some(());
    };
    let mut count = 0;
    for entry in entries {
        let name = entry.ok()?.file_name().into_string().ok()?;
        count += 1;
        let private = name
            .strip_prefix("escalation_private_")
            .and_then(|rest| rest.strip_suffix(".tmp"))
            .is_some_and(|id| {
                id.len() == 36
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
            });
        if count > 8192 || (name.starts_with("escalation_") && !private) {
            return None;
        }
    }
    Some(())
}

fn reset_command(feature: &str, options: &LeafOptions<'_>, root: &StateRoot) -> Option<Output> {
    let mut out = Output::default();
    let path = state_files::artifact_path(root, &format!("workplan_{feature}.json")).ok()?;
    let Some(text) = read_artifact(&path)? else {
        usage_error(&mut out, &format!("workplan not found: {path}"));
        return Some(out);
    };
    let level = match js_json::parse(&text)? {
        JsValue::Object(o) => match o.get("level") {
            Some(JsValue::Number(n)) => Some(*n),
            _ => None,
        },
        _ => None,
    };
    if level.is_none_or(|l| l < 2.0) {
        usage_error(
            &mut out,
            "escalation-reset applies to level >= 2 workplans; at level 0/1 the way out is a new solution and its challenge",
        );
        return Some(out);
    }
    // `recordAndCountRejections`: read, reconcile, maybe record the current rejection.
    let log_name = format!("workplan_{feature}.gate.jsonl");
    let log_path = state_files::artifact_path(root, &log_name).ok()?;
    let review_path = state_files::artifact_path(root, &format!("review_{feature}.md")).ok()?;
    let log = snapshot(&log_path, 1024 * 1024)?.unwrap_or_default();
    let review = snapshot(&review_path, 4 * 1024 * 1024)?.unwrap_or_default();
    let mut history = update::read_history(&log)?;
    escalation_records_absent(root, feature)?;
    let mut appends = Vec::new();
    if update::rejects(&review)? {
        let hash: String = Sha256::digest(review.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !history.hashes.contains(&hash) {
            let ts = navori_core::handoff::review::iso_now();
            appends.push(format!("{}\n", update::rejection_line(&ts, &hash)));
            history.active.push(ts);
        }
    }
    let count = history.active.len();
    let reset = if count < 2 {
        None
    } else {
        let line = update::reset_line(
            &navori_core::handoff::review::iso_now(),
            js_trim(options.get("reason").unwrap_or_default()),
            count,
        )?;
        (line.len() <= 8192).then_some(line)
    };
    if let Some(line) = &reset {
        appends.push(format!("{line}\n"));
    }
    if !appends.is_empty() && !state_files::plan_state_dirs(root).ok()?.is_empty() {
        return None;
    }
    let mut fs = match state_files::state_fs(root) {
        Ok(fs) => fs,
        Err(message) => {
            fail(
                &mut out,
                &format!("navori-rust: cannot append {log_path}: {message}"),
            );
            return Some(out);
        }
    };
    for text in &appends {
        if let Err(error) = fs.append(std::path::Path::new(&log_path), text.as_bytes()) {
            fail(
                &mut out,
                &format!("navori-rust: cannot append {log_path}: {error}"),
            );
            return Some(out);
        }
    }
    if count < 2 {
        usage_error(
            &mut out,
            &format!("escalation-reset needs two recorded rejections (found {count})"),
        );
    } else if reset.is_none() {
        usage_error(&mut out, "escalation-reset record exceeds 8192 bytes");
    } else if options.json {
        json_line(
            &mut out,
            &object(vec![
                ("reset", JsValue::Bool(true)),
                ("rejectionsBefore", number(count)),
            ]),
        );
    }
    Some(out)
}

// acknowledge

/// The `catch` of `acknowledge`: the message on stdout (JSON with `--json`), exit 2.
fn acknowledge_denied(out: &mut Output, json: bool, error: &str) {
    if json {
        json_line(
            out,
            &object(vec![("status", string("denied")), ("error", string(error))]),
        );
    } else {
        out.stdout.push_str(error);
        out.stdout.push('\n');
    }
    out.code = 2;
}

/// `plan acknowledge <feature> --opening <line> ...`: the flag checks, then
/// `acknowledgePlanEscalation` decided over a view of the state and its writes run before the
/// output, as the TS does them.
fn acknowledge_command(
    feature: &str,
    options: &LeafOptions<'_>,
    process_cwd: &str,
) -> Option<Output> {
    // citty's own error for a missing `--opening`, and the TS's for a second positional.
    let opening = options.get("opening")?;
    if options.positionals != 1 {
        return None;
    }
    let mut out = Output::default();
    let json = options.json;
    let inspect = options.flag("inspect", "inspect");
    let decision = options.get("decision");
    let supplied = [
        options.get("continue-after"),
        options.get("authorization-id"),
        options.get("snapshot"),
    ];
    let continuing = supplied.iter().any(Option::is_some);
    if continuing && supplied.iter().any(Option::is_none) {
        acknowledge_denied(
            &mut out,
            json,
            "continue-after, authorization-id and snapshot are required together",
        );
        return Some(out);
    }
    let excluded = if inspect {
        decision.is_some() || continuing
    } else {
        decision.is_none_or(|d| js_trim(d).is_empty())
    };
    if excluded {
        acknowledge_denied(
            &mut out,
            json,
            "inspect excludes mutation inputs; mutations require decision",
        );
        return Some(out);
    }
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let ctx = Context {
        process_cwd: std::path::Path::new(process_cwd),
        env: &env,
        now_ms: now_ms as f64,
        pid: std::process::id(),
    };
    let cwd = options.get("cwd").unwrap_or(process_cwd);
    let scope = match acknowledge_front(cwd, feature, opening, &ctx) {
        AckFront::Delegate => {
            FRONT_UNMODELED.set(true);
            return None;
        }
        AckFront::Deny(error) => {
            acknowledge_denied(&mut out, json, &error);
            return Some(out);
        }
        AckFront::Scope(scope) => scope,
    };
    let now = navori_core::handoff::review::iso_now();
    let request = escalation::Request {
        feature,
        opening,
        decision: decision.unwrap_or_default(),
        inspect,
        continuation: match supplied {
            [Some(after), Some(id), Some(snapshot)] => Some((after, id, snapshot)),
            _ => None,
        },
        now: &now,
    };
    let outcome = escalation::acknowledge(&scope, &request).ok()?;
    let applied = RealFs::repo_at(std::path::Path::new(&scope.cwd))
        .map_err(|error| error.to_string())
        .and_then(|mut fs| escalation::apply(&mut fs, &outcome.writes));
    if let Err(error) = applied {
        acknowledge_denied(&mut out, json, &error);
        return Some(out);
    }
    match outcome.result {
        Err(error) => acknowledge_denied(&mut out, json, &error),
        Ok(result) => {
            let field = |name: &str| match member(Some(&result), name) {
                Some(JsValue::String(s)) => s.to_rust(),
                _ => None,
            };
            let status = field("status")?;
            if json || status == "inspected" {
                json_line(&mut out, &result);
            } else {
                let reference = field("reference")
                    .filter(|r| !r.is_empty())
                    .map(|r| format!(" {r}"))
                    .unwrap_or_default();
                out.stdout = format!("{}: {status}{reference}\n", field("feature")?);
            }
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// resume

/// `plan resume [--json]`: `resumePlans(process.cwd())`, compact with `--json` and indented
/// otherwise. Anything after `resume` other than `--json` is the TS's (citty would accept it).
fn resume_command(tokens: &[&str]) -> Option<Output> {
    // citty ignores the positionals a command does not declare.
    let json = parse_leaf(tokens, &[], &["json"], false)?.json;
    let process_cwd = std::env::current_dir().ok()?;
    let process_cwd = process_cwd.to_str()?;
    let warnings = std::cell::RefCell::new(Vec::new());
    let config = |root: &str| -> Option<ConfigFacts> {
        let Some(config) = read_config(root)? else {
            let path = format!("{root}/navori.config.json");
            return Some(ConfigFacts::Thrown(format!(
                "Cannot read {path}: ENOENT: no such file or directory, open '{path}'"
            )));
        };
        let target = match (
            member(Some(&config.data), "prTarget"),
            member(Some(&config.data), "branchBase"),
        ) {
            (Some(JsValue::String(t)), _) | (None, Some(JsValue::String(t))) => t.to_rust()?,
            _ => return None,
        };
        let gate = match member(member(Some(&config.data), "qualityGate"), "full") {
            None | Some(JsValue::Undefined | JsValue::Null) => String::new(),
            Some(JsValue::String(t)) => t.to_rust()?,
            Some(_) => return None,
        };
        warnings.borrow_mut().extend(config.warnings);
        Some(ConfigFacts::Values { target, gate })
    };
    let env = navori_core::plan::evidence::process_env();
    let result = resume_plans(&ResumeInput {
        cwd: process_cwd,
        runner: &RealRunner,
        env: &env,
        budget: RESUME_BUDGET,
        config: &config,
    })?;
    let mut out = Output::default();
    for warning in warnings.into_inner() {
        out.stderr.push_str(&warning);
        out.stderr.push('\n');
    }
    out.stdout = result.stringify((!json).then_some(2))?;
    out.stdout.push('\n');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_spaced_diff_keeps_the_last_base_and_other_repeats_stop() {
        assert_eq!(
            extract_diff(&["wp", "--diff", "HEAD", "--diff", "main"]),
            Some((vec!["wp"], Some("main")))
        );
        assert!(extract_diff(&["--diff", "main", "--diff"]).is_none());
        assert!(extract_diff(&["--diff=main", "--diff", "main"]).is_none());
    }

    // Covers: R73
    #[test]
    fn leaf_args_delegate_every_uncertain_shape() {
        let strings = &["dir", "cwd", "files"];
        let booleans = &["json", "criticalArea", "critical-area"];
        let ok = parse_leaf(
            &["x", "--critical-area", "--files=a,b", "--json"],
            strings,
            booleans,
            false,
        );
        assert_eq!(
            ok,
            Some(LeafOptions {
                feature: Some("x"),
                positionals: 1,
                strings: vec![("files", "a,b")],
                booleans: vec!["critical-area"],
                negated: Vec::new(),
                json: true,
            })
        );
        for argv in [
            &["x", "--no-json"][..],
            &["x", "--no-files"],
            &["x", "--critical-area=true"],
            &["x", "--files"],
            &["x", "--files="],
            &["x", "--diff"],
            &["x", "-j"],
        ] {
            assert_eq!(parse_leaf(argv, strings, booleans, false), None, "{argv:?}");
        }
        // A `--no-<declared>` is an explicit false that a later `--<declared>` turns back on.
        let off = parse_leaf(
            &["x", "--critical-area", "--no-critical-area"],
            strings,
            booleans,
            false,
        );
        assert_eq!(
            off.as_ref()
                .map(|o| o.negated("criticalArea", "critical-area")),
            Some(true)
        );
        assert_eq!(
            off.map(|o| o.flag("criticalArea", "critical-area")),
            Some(false)
        );
        let on = parse_leaf(
            &["x", "--no-critical-area", "--critical-area"],
            strings,
            booleans,
            false,
        );
        assert_eq!(
            on.map(|o| o.flag("criticalArea", "critical-area")),
            Some(true)
        );
        // A repeated string option keeps the last value only where the leaf does not restore it.
        let repeated = ["x", "--files", "a", "--files", "b"];
        assert_eq!(parse_leaf(&repeated, strings, booleans, false), None);
        assert_eq!(
            parse_leaf(&repeated, strings, booleans, true).and_then(|o| o.get("files")),
            Some("b")
        );
        assert_eq!(split_list(" a , ,b,"), ["a", "b"]);
    }
}
