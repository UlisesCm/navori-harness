//! `navori configure migrate` and `migrate --all` (spec 0079 M4): repairs the retired keys of one
//! repo's `navori.config.json`, or of every repo in the global registry.
//!
//! The TS reads the raw JSON (`readConfig` aborts on exactly these configs), so this never calls
//! `config::read`. It writes only after a backup (one [`BackupStore`] per run) and never with a
//! decision pending. Everything the port cannot reproduce is handed to the TS before any output,
//! question or effect: unreadable or non-UTF-8 text, JSON `js_json::parse` does not model, a top
//! level that is not an object (the TS crashes on `null` and calls an array "up to date"), a
//! migrated config `writeConfig` would reject (computed before the backup, and before the confirm
//! question; under `--all --apply` for every repo that would change, as `render --all` does), a
//! backup root that does not resolve while the run may write, and a registry it cannot model.
//! Preview and `--dry-run` never validate: the TS prints the plan without touching the schema.
//!
//! Declared divergences: the plan is read once and applied as computed (the TS reads the file a
//! second time to apply and then reports success whatever that read found), and the file is
//! compared with the plan after the backup (a change in between is an error row, nothing is
//! written). Under `--all --apply`, a repo whose file changed between the validation pre-pass
//! and its write gets an error row the TS never prints ("could not be read back" or the
//! validation message) and is not written. Without a terminal a question exits 1 naming the flag that avoids it, `--yes`
//! included for the confirmation, as 0067 R4; `harness.scout` has no flag and says so.

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use navori_core::backup::{BackupStore, backup_root, local_now, repo_and_store_fs};
use navori_core::config::write_config;
use navori_core::config_migrate::{Decision, Migration, migrate_retired_config_keys};
use navori_core::fs::write_file_atomic;
use navori_core::i18n::{self, BACKUP_LABEL, Configure};
use navori_core::js_json::{self, JsObject, JsValue};
use navori_core::manifest::Command;
use navori_core::render::context::Lang;
use navori_core::render::report::Clack;
use navori_core::workspace::repo_registry::{Entry, RepoRegistry};

use super::{ConfigureArgs, Sub, parse_args};
use crate::clack::{brand, paint, sgr};
use crate::native_io::Output;
use crate::prompt::{self, Answer, Ask, PromptError, Terminal};
use crate::render::{home, resolve};
use crate::{NativeCall, Outcome};

/// What the host decides for a run, apart from `execute` so a test states each case.
pub(super) struct Host {
    /// `$HOME`, when absolute (`safeHomedir`).
    pub(super) home: Option<PathBuf>,
    /// The backup root, or why it does not resolve.
    pub(super) root: Result<PathBuf, String>,
}

impl Host {
    fn from_env() -> Self {
        Self {
            home: home(),
            root: backup_root(),
        }
    }
}

/// The native `configure migrate`.
#[must_use]
pub fn run(call: &NativeCall<'_>) -> Outcome {
    let Ok(base) = std::env::current_dir() else {
        return Outcome::Unmodeled(CauseId::Configure);
    };
    let colors = crate::clack::stdout_colors();
    match execute(
        call.args,
        call.entry,
        &base,
        colors,
        &mut Terminal,
        &Host::from_env(),
    ) {
        Ok(mut out) => {
            out.stdout = paint(&out.stdout, colors);
            Outcome::Exit(out.emit())
        }
        Err(outcome) => outcome,
    }
}

/// A condition only the TS reproduces.
struct ToTs;

/// `migrateRepoConfig`'s verdict for one repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Migrated,
    WouldMigrate,
    Clean,
    NeedsDecision,
    Error,
}

/// One config read and migrated, not yet written.
struct Plan {
    config_path: PathBuf,
    /// The bytes the plan was computed from.
    bytes: Vec<u8>,
    /// The raw top-level object (`$schema` included), to migrate again under other choices.
    raw: JsObject,
    /// `raw.name` when a string, else the basename of the path as given.
    name: String,
    migration: Migration,
}

impl Plan {
    fn status(&self) -> Status {
        if !self.migration.decisions.is_empty() {
            Status::NeedsDecision
        } else if self.migration.changes() == 0 {
            Status::Clean
        } else {
            Status::WouldMigrate
        }
    }
}

/// The result of reading one repo: a plan, or the native error row `migrateRepoConfig` returns.
enum Loaded {
    Plan(Box<Plan>),
    Error(String),
}

/// `basename(path)` for a POSIX path as given (trailing separators ignored).
fn js_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or_default().to_owned()
}

/// The first half of `migrateRepoConfig`: `existsSync`, the raw read (BOM stripped) and the
/// migration. `root` is the repo as resolved against the working directory; `as_given` is the
/// path the name falls back to.
fn load(root: &Path, as_given: &str, choices: &[(String, JsValue)]) -> Result<Loaded, ToTs> {
    let config_path = root.join("navori.config.json");
    if !config_path.exists() {
        return Ok(Loaded::Error(format!(
            "No navori.config.json at {}",
            config_path.display()
        )));
    }
    let bytes = std::fs::read(&config_path).map_err(|_| ToTs)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| ToTs)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let raw = match js_json::parse(text) {
        Some(JsValue::Object(raw)) => raw,
        // An array, string, number or boolean: `raw.name` is `undefined` and
        // `migrateRetiredConfigKeys` finds no record, so the plan is clean and nothing is written.
        Some(JsValue::Array(_) | JsValue::String(_) | JsValue::Number(_) | JsValue::Bool(_)) => {
            JsObject::new()
        }
        _ => return Err(ToTs),
    };
    let name = match raw.get("name") {
        Some(JsValue::String(name)) => name.to_rust().ok_or(ToTs)?,
        _ => js_basename(as_given),
    };
    let migration = migrate_retired_config_keys(&raw, choices);
    Ok(Loaded::Plan(Box::new(Plan {
        config_path,
        bytes,
        raw,
        name,
        migration,
    })))
}

/// `persist` over the migrated object: `delete next.$schema`, then `writeConfig`.
fn config_text(migration: &Migration) -> Result<String, ToTs> {
    let mut object = migration.config.clone();
    object.remove("$schema");
    write_config(&object).map_err(|_| ToTs)
}

/// The write of `migrateRepoConfig`: backup FIRST, then the atomic rewrite. `Err` is the row text
/// `<configPath>: <message>`.
fn write_plan(
    plan: &Plan,
    root: &Path,
    text: &str,
    store: &mut BackupStore,
) -> Result<PathBuf, String> {
    let at = plan.config_path.display();
    let (mut fs, mut store_fs) =
        repo_and_store_fs(root, store).map_err(|error| format!("{at}: {}", error.message))?;
    let backup = store
        .create(
            &mut store_fs,
            root,
            &["navori.config.json".to_owned()],
            &[],
            &local_now(),
        )
        .map_err(|error| format!("{at}: {}", error.message))?;
    // The plan was read before the question; a file that changed since is not ours to overwrite.
    if std::fs::read(&plan.config_path).ok().as_deref() != Some(plan.bytes.as_slice()) {
        return Err(format!(
            "{at}: the file changed while migrating; nothing was written"
        ));
    }
    write_file_atomic(&mut fs, &plan.config_path, text)
        .map_err(|error| format!("{at}: {}", error.message))?;
    Ok(backup.path)
}

/// `choicesFromFlags`: a flag is a plain string, an empty one is ignored.
fn choices_from_flags(args: &ConfigureArgs) -> Vec<(String, JsValue)> {
    let mut choices = Vec::new();
    for (target, flag) in [
        ("models.scout", &args.scout),
        ("effort.scout", &args.scout_effort),
    ] {
        if let Some(value) = flag.as_deref().filter(|v| !v.is_empty()) {
            choices.push((target.to_owned(), JsValue::string(value)));
        }
    }
    choices
}

/// Whether the config at `cwd` parses in JS but not here because of a `__proto__` key.
fn has_proto_key(cwd: &Path) -> bool {
    let Ok(bytes) = std::fs::read(cwd.join("navori.config.json")) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    text.contains("__proto__")
        && js_json::parse_checked(text) == Err(js_json::ParseFailure::Unmodeled)
}

/// Whether any repo of the registry has a config with a `__proto__` key (the `--all` sweep reads
/// them all, and must stop before it writes the first).
fn any_registered_proto_key(base: &Path, host: &Host) -> bool {
    let Some(home) = host.home.as_deref() else {
        return false;
    };
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let Ok(entries) = RepoRegistry::new(home, &env).read() else {
        return false;
    };
    entries
        .iter()
        .any(|entry| has_proto_key(&resolve(base, Path::new(&entry.path))))
}

/// `rawConfigLang(cwd)`: `JSON.parse` of the file with no BOM strip, `resolveLang` of `language`;
/// anything unreadable is the default. `Err` when the TS might read a language this does not.
fn raw_lang(cwd: &Path) -> Result<Lang, ToTs> {
    let Ok(bytes) = std::fs::read(cwd.join("navori.config.json")) else {
        return Ok(Lang::resolve(None));
    };
    let text = String::from_utf8_lossy(&bytes);
    if text.starts_with('\u{feff}') {
        // `JSON.parse` throws on a BOM: the default locale.
        return Ok(Lang::resolve(None));
    }
    match js_json::parse(&text) {
        Some(JsValue::Object(raw)) => Ok(Lang::resolve(
            match raw.get("language") {
                Some(JsValue::String(language)) => language.to_rust().as_deref().map(str::to_owned),
                _ => None,
            }
            .as_deref(),
        )),
        Some(_) => Ok(Lang::resolve(None)),
        // Invalid JSON is the default locale, but so is nothing the port declines to model.
        None => Err(ToTs),
    }
}

/// `planLines`.
fn plan_lines(migration: &Migration, tr: Configure) -> Vec<String> {
    let mut lines = Vec::new();
    lines.extend(
        migration
            .renamed
            .iter()
            .map(|r| tr.migrate_renamed_line(&r.from, &r.to)),
    );
    lines.extend(
        migration
            .dropped
            .iter()
            .map(|r| tr.migrate_dropped_line(&r.from, &r.to)),
    );
    lines.extend(
        migration
            .removed
            .iter()
            .map(|path| tr.migrate_removed_line(path)),
    );
    lines
}

fn targets(migration: &Migration) -> String {
    migration
        .decisions
        .iter()
        .map(|d| d.target.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `execute` for one `migrate`. `Err` is a delegation, always before any output, effect or
/// question.
pub(super) fn execute(
    argv: &[OsString],
    entry: &Command,
    base: &Path,
    colors: bool,
    ask: &mut dyn Ask,
    host: &Host,
) -> Result<Output, Outcome> {
    let delegate = || Err(Outcome::Unmodeled(CauseId::Configure));
    let Some(args) = parse_args(argv, entry, base) else {
        return delegate();
    };
    if args.sub != Sub::Migrate {
        return delegate();
    }
    let Some(cwd) = args.cwd.to_str() else {
        return delegate();
    };
    if !args.cwd.exists() {
        return Ok(Output {
            stderr: format!("navori: Directory not found: {cwd}\n"),
            code: 1,
            ..Output::default()
        });
    }
    // Before any output or write: this repo's config, or (with `--all`) any registered repo's.
    if has_proto_key(&args.cwd) || (args.all && any_registered_proto_key(base, host)) {
        return Err(Outcome::Unmodeled(CauseId::ConfigureProtoKey));
    }
    let Ok(lang) = raw_lang(&args.cwd) else {
        return delegate();
    };
    let ctx = Ctx {
        tr: Configure(lang),
        clack: Clack::from_env(),
        colors,
    };
    let result = if args.all {
        sweep(&args, base, &ctx, host)
    } else {
        single(&args, &ctx, ask, host)
    };
    result.map_err(|ToTs| Outcome::Unmodeled(CauseId::Configure))
}

struct Ctx {
    tr: Configure,
    clack: Clack,
    colors: bool,
}

impl Ctx {
    fn lang(&self) -> Lang {
        self.tr.0
    }

    fn dim(&self, text: &str) -> String {
        sgr(self.colors, "2", "22", text)
    }
}

/// Where a question stopped the run.
enum Halt {
    Cancel,
    NoTerminal,
    Terminal(io::Error),
}

fn answer<T>(result: Result<Answer<T>, PromptError>) -> Result<T, Halt> {
    match result {
        Ok(Answer::Picked(value)) => Ok(value),
        Ok(Answer::Cancelled) => Err(Halt::Cancel),
        Err(PromptError::NotInteractive) => Err(Halt::NoTerminal),
        Err(PromptError::Io(error)) => Err(Halt::Terminal(error)),
    }
}

/// Prints what the run holds so a question comes after its preamble.
fn flush(ctx: &Ctx, out: &mut Output) {
    out.stdout = paint(&out.stdout, ctx.colors);
    let _ = io::stderr().write_all(out.stderr.as_bytes());
    out.stderr.clear();
    prompt::flush(out);
}

/// The message of a decision no terminal can ask: the flags that answer every pending target, or
/// the terminal when one has no flag (`harness.scout`).
fn no_terminal_message(lang: Lang, decisions: &[Decision]) -> String {
    let mut flags = Vec::new();
    let mut unflaggable = Vec::new();
    for decision in decisions {
        match decision.target.as_str() {
            "models.scout" => flags.push("--scout <value>"),
            "effort.scout" => flags.push("--scout-effort <value>"),
            other => unflaggable.push(other),
        }
    }
    if unflaggable.is_empty() {
        i18n::prompt_not_interactive(lang, &flags.join(" "))
    } else {
        let all: Vec<&str> = decisions.iter().map(|d| d.target.as_str()).collect();
        i18n::migrate_needs_terminal(lang, &all.join(", "))
    }
}

/// `askForDecisions`: one select per target; each answer goes through `JSON.stringify` and
/// `JSON.parse`, so it keeps its JSON type.
fn ask_decisions(
    ask: &mut dyn Ask,
    tr: Configure,
    decisions: &[Decision],
) -> Result<Vec<(String, JsValue)>, Halt> {
    let mut chosen = Vec::new();
    for decision in decisions {
        let labels: Vec<String> = decision
            .candidates
            .iter()
            .map(|c| {
                format!(
                    "{} ({})",
                    c.value.stringify(None).unwrap_or_default(),
                    c.path
                )
            })
            .collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let index = answer(ask.select(&tr.migrate_scout_prompt(&decision.target), &refs, 0))?;
        let picked = &decision.candidates[index.min(decision.candidates.len() - 1)].value;
        let value = picked
            .stringify(None)
            .and_then(|text| js_json::parse(&text))
            .unwrap_or_else(|| picked.clone());
        chosen.push((decision.target.clone(), value));
    }
    Ok(chosen)
}

/// Every way the pending decisions could be answered, as the choices each would add.
fn answer_space(decisions: &[Decision]) -> Option<Vec<Vec<(String, JsValue)>>> {
    let mut space: Vec<Vec<(String, JsValue)>> = vec![Vec::new()];
    for decision in decisions {
        let mut next = Vec::new();
        for partial in &space {
            for candidate in &decision.candidates {
                let mut choice = partial.clone();
                choice.push((decision.target.clone(), candidate.value.clone()));
                next.push(choice);
            }
        }
        if next.len() > 64 {
            return None;
        }
        space = next;
    }
    Some(space)
}

fn single(args: &ConfigureArgs, ctx: &Ctx, ask: &mut dyn Ask, host: &Host) -> Result<Output, ToTs> {
    let tr = ctx.tr;
    let clack = ctx.clack;
    let cwd = args.cwd.to_str().ok_or(ToTs)?;
    let mut choices = choices_from_flags(args);
    let loaded = load(&args.cwd, &js_basename(cwd), &choices)?;
    let mut out = Output {
        stdout: clack.intro(&brand(ctx.colors, "configure migrate")),
        ..Output::default()
    };
    let mut plan = match loaded {
        Loaded::Error(message) => {
            out.stderr = format!("navori: {message}\n");
            out.code = 1;
            return Ok(out);
        }
        Loaded::Plan(plan) => plan,
    };

    // Whatever may write is validated before the first question or line of output: a migrated
    // config `writeConfig` rejects, and a backup root that does not resolve, are the TS's.
    let may_write = !args.dry_run
        && match plan.status() {
            Status::Clean | Status::Error | Status::Migrated => false,
            Status::WouldMigrate => true,
            Status::NeedsDecision => !args.yes,
        };
    if may_write {
        if host.root.is_err() {
            return Err(ToTs);
        }
        match plan.status() {
            Status::WouldMigrate => {
                config_text(&plan.migration)?;
            }
            _ => {
                for answers in answer_space(&plan.migration.decisions).ok_or(ToTs)? {
                    let mut all = choices.clone();
                    all.extend(answers);
                    config_text(&migrate_retired_config_keys(&plan.raw, &all))?;
                }
            }
        }
    }

    if plan.status() == Status::NeedsDecision && !args.yes {
        flush(ctx, &mut out);
        match ask_decisions(ask, tr, &plan.migration.decisions) {
            Ok(answers) => choices.extend(answers),
            Err(Halt::Cancel) => {
                out.stdout.push_str(&clack.cancel(tr.cancelled()));
                return Ok(out);
            }
            Err(Halt::NoTerminal) => {
                let message = no_terminal_message(ctx.lang(), &plan.migration.decisions);
                out.stdout.push_str(&clack.cancel(&message));
                out.code = 1;
                return Ok(out);
            }
            Err(Halt::Terminal(error)) => {
                out.stderr = prompt::failed_message(&error);
                out.code = 1;
                return Ok(out);
            }
        }
        plan.migration = migrate_retired_config_keys(&plan.raw, &choices);
    }

    if plan.status() == Status::Clean {
        out.stdout.push_str(&clack.info(tr.migrate_nothing_to_do()));
        out.stdout.push_str(&clack.outro(tr.done()));
        return Ok(out);
    }
    let lines = plan_lines(&plan.migration, tr);
    if !lines.is_empty() {
        out.stdout.push_str(&clack.message(&format!(
            "{}\n{}",
            tr.migrate_plan_header(),
            lines.join("\n")
        )));
    }
    if plan.status() == Status::NeedsDecision {
        out.stdout
            .push_str(&clack.cancel(&tr.migrate_decision_pending(&targets(&plan.migration))));
        out.stdout.push_str(&clack.info(tr.migrate_decision_hint()));
        out.code = 1;
        return Ok(out);
    }
    if args.dry_run {
        out.stdout.push_str(&clack.outro(tr.migrate_dry_run()));
        return Ok(out);
    }
    if !args.yes {
        flush(ctx, &mut out);
        match answer(ask.confirm(&tr.migrate_confirm(lines.len()), true)) {
            Ok(true) => {}
            Ok(false) | Err(Halt::Cancel) => {
                out.stdout.push_str(&clack.cancel(tr.aborted()));
                return Ok(out);
            }
            Err(Halt::NoTerminal) => {
                out.stdout
                    .push_str(&clack.cancel(&i18n::prompt_not_interactive(ctx.lang(), "--yes")));
                out.code = 1;
                return Ok(out);
            }
            Err(Halt::Terminal(error)) => {
                out.stderr = prompt::failed_message(&error);
                out.code = 1;
                return Ok(out);
            }
        }
    }

    let fail = |mut out: Output, message: &str| {
        out.stderr = format!("navori: {message}\n");
        out.code = 1;
        out
    };
    let Ok(text) = config_text(&plan.migration) else {
        let message = i18n::Init(ctx.lang()).config_does_not_validate();
        return Ok(fail(out, message));
    };
    let mut store = BackupStore::new(host.root.clone(), std::process::id());
    match write_plan(&plan, &args.cwd, &text, &mut store) {
        Err(message) => return Ok(fail(out, &message)),
        Ok(backup) => {
            out.stdout.push_str(
                &clack.message(&ctx.dim(&format!("{BACKUP_LABEL} {}", backup.display()))),
            );
        }
    }
    out.stdout
        .push_str(&clack.success(&tr.migrate_applied(plan.migration.changes())));
    out.stdout.push_str(&clack.outro(tr.migrate_render_hint()));
    Ok(out)
}

/// One row of the sweep.
struct Row {
    name: String,
    status: Status,
    changes: usize,
    targets: String,
    error: Option<String>,
}

impl Row {
    fn line(&self) -> String {
        let name = &self.name;
        match self.status {
            Status::Clean => format!("{name}: up-to-date"),
            Status::Migrated => format!("{name}: {} migrated", self.changes),
            Status::WouldMigrate => format!("{name}: {} would migrate", self.changes),
            Status::NeedsDecision => format!("{name}: undecided → {}", self.targets),
            Status::Error => format!("{name}: {}", self.error.as_deref().unwrap_or("error")),
        }
    }
}

/// The row name: the registry's cached name when it is not empty.
fn row_name(entry: &Entry, fallback: &str) -> String {
    match entry.name.as_deref() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => fallback.to_owned(),
    }
}

fn sweep(args: &ConfigureArgs, base: &Path, ctx: &Ctx, host: &Host) -> Result<Output, ToTs> {
    let tr = ctx.tr;
    let clack = ctx.clack;
    let home = host.home.as_deref().ok_or(ToTs)?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let entries = RepoRegistry::new(home, &env).read().map_err(|_| ToTs)?;
    let apply = args.apply && !args.dry_run;
    let choices = choices_from_flags(args);

    // Silent pre-pass: every condition that hands the run to the TS, before any output or write.
    let mut loaded = Vec::with_capacity(entries.len());
    let mut will_write = false;
    for entry in &entries {
        let root = resolve(base, Path::new(&entry.path));
        let read = load(&root, &entry.path, &choices)?;
        if let (true, Loaded::Plan(plan)) = (apply, &read)
            && plan.status() == Status::WouldMigrate
        {
            config_text(&plan.migration)?;
            will_write = true;
        }
        loaded.push((root, read));
    }
    if will_write && host.root.is_err() {
        return Err(ToTs);
    }

    let mut store = BackupStore::new(host.root.clone(), std::process::id());
    let mut rows = Vec::with_capacity(entries.len());
    for (entry, (root, read)) in entries.iter().zip(loaded) {
        // Applying re-reads each repo: a repo listed twice finds the first one's output.
        let read = if apply {
            load(&root, &entry.path, &choices).unwrap_or_else(|ToTs| {
                Loaded::Error(format!(
                    "{}: could not be read back",
                    root.join("navori.config.json").display()
                ))
            })
        } else {
            read
        };
        rows.push(match read {
            Loaded::Error(message) => Row {
                name: row_name(entry, &js_basename(&entry.path)),
                status: Status::Error,
                changes: 0,
                targets: String::new(),
                error: Some(message),
            },
            Loaded::Plan(plan) => {
                let mut row = Row {
                    name: row_name(entry, &plan.name),
                    status: plan.status(),
                    changes: plan.migration.changes(),
                    targets: targets(&plan.migration),
                    error: None,
                };
                if apply && row.status == Status::WouldMigrate {
                    let written = config_text(&plan.migration)
                        .map_err(|ToTs| {
                            i18n::Init(ctx.lang()).config_does_not_validate().to_owned()
                        })
                        .and_then(|text| write_plan(&plan, &root, &text, &mut store));
                    match written {
                        Ok(_) => row.status = Status::Migrated,
                        Err(message) => {
                            row.name = row_name(entry, &js_basename(&entry.path));
                            row.status = Status::Error;
                            row.error = Some(message);
                        }
                    }
                }
                row
            }
        });
    }

    let mut out = Output {
        stdout: clack.intro(&brand(
            ctx.colors,
            &format!("configure migrate {}", sgr(ctx.colors, "36", "39", "--all")),
        )),
        ..Output::default()
    };
    let registry = home.join(".navori/registry.json");
    out.stdout.push_str(
        &clack.info(&tr.migrate_all_header(entries.len(), &registry.display().to_string())),
    );
    if !apply {
        out.stdout
            .push_str(&clack.info(tr.migrate_all_preview_hint()));
    }
    if !rows.is_empty() {
        let joined: Vec<String> = rows.iter().map(Row::line).collect();
        out.stdout.push_str(&clack.message(&joined.join("\n")));
    }
    let count = |status: Status| rows.iter().filter(|r| r.status == status).count();
    let changed = count(if apply {
        Status::Migrated
    } else {
        Status::WouldMigrate
    });
    let (pending, failed) = (count(Status::NeedsDecision), count(Status::Error));
    let summary = tr.migrate_all_summary(changed, count(Status::Clean), pending, failed);
    if pending > 0 {
        out.stdout.push_str(&clack.info(tr.migrate_decision_hint()));
    }
    if pending > 0 || failed > 0 {
        out.stdout.push_str(&clack.outro(&summary));
        out.code = 1;
    } else if apply {
        out.stdout.push_str(&clack.outro(&summary));
    } else {
        out.stdout
            .push_str(&clack.outro(&format!("{summary} · {}", tr.migrate_dry_run())));
    }
    Ok(out)
}
