//! `navori init` without `--yes`/`--recommended`/`--full` (spec 0068 M3): the interactive wizard
//! of the frozen TS (`commands/init.ts`), question by question.
//!
//! Like the auto path it works in two phases. [`gather`] reads everything read-only and decides
//! every delegation BEFORE the intro, so a run the port cannot reproduce reaches the TS untouched
//! (no output, no write, no backup). Then [`drive`] walks the questions in the TS order against an
//! [`Ask`] and prints through a [`Sink`]; from the first prompt on, nothing delegates.
//!
//! Safety of the `replace` adoption (it deletes the user's own harness): the originals are copied
//! to `~/.navori/migrations` when the user confirms, and removed ONLY after `navori.config.json`
//! was written. Any cancel or error in between leaves the repo as it was, backup in place.
//!
//! Known, registered divergences (`scripts/js/rust-oracle/divergences.json`): without a terminal
//! the wizard fails with the R4 error naming `--yes` instead of reading the pipe (`init-wizard-no-tty`);
//! a render the native subset cannot plan prints a notice and ends like a render that logged an
//! error, instead of delegating after the intro (`init-wizard-render-unmodeled`).

use crate::cause::CauseId;
use std::ffi::OsString;
use std::io::{self, IsTerminal as _, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use navori_core::backup::{BackupStore, backup_root, local_now};
use navori_core::config;
use navori_core::conflict_markers;
use navori_core::contain::RepoRoot;
use navori_core::diagnose::detect::{DetectedProject, QualityGate, detect_project};
use navori_core::diagnose::doctor_local::{is_placeholder_name, known_plugin_ids};
use navori_core::fs::{RealFs, write_file_atomic};
use navori_core::i18n::Init;
use navori_core::init::migrate::{self, Snapshot};
use navori_core::init::prompts::{
    self, Kind, LoadedPrompt, NUMBER_ERROR, Phase, SKIP_VALUE, core_prompts, list_answer,
    number_answer, number_is_valid, plugin_prompts, select_choices, string_answer,
};
use navori_core::init::wizard::{
    self, AdjustContext, AdoptionNeed, ENGINE_OPTIONS, PreviewState, WizardAnswers,
};
use navori_core::init::{
    ALWAYS_ON, HookTarget, Say, ScannedWorkspace, WorkspaceFact, format_detection_summary,
    format_infra_summary, format_workspace_summary, plan_hook, probe_says, render_summary,
    resolve_default_engines, workspace_entry,
};
use navori_core::js_json::{JsObject, JsValue};
use navori_core::posix::js_trim;
use navori_core::render::collect::DiskView;
use navori_core::render::command::plan_render;
use navori_core::render::context::Lang;
use navori_core::render::ignore_files::plan_prettierignore;
use navori_core::render::plugins::load_plugin;
use navori_core::render::report::Clack as Report;
use navori_core::workspace::registry;
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::clack::{Clack as NoteClack, paint, stdout_colors, terminal_columns};
use crate::init::{
    InitArgs, RENDER_ENGINES, hook_step, prettier_ignore_step, probe_machine, render_options,
    say_text, scanned, workspace_fact,
};
use crate::prompt::{
    Answer, Ask, Opt, PromptError, Terminal, TextSpec, ensure_interactive, failed_message,
    not_interactive_message,
};
use crate::render::{apply_render, configured_engines};
use crate::{Outcome, init::emit};

/// One plugin the picker offers.
#[derive(Debug, Clone)]
pub(crate) struct KnownPlugin {
    id: String,
    /// `manifest.name (id)`.
    label: String,
    /// `manifest.description`.
    hint: Option<String>,
}

/// Everything the wizard reads before its first output.
pub(crate) struct Gathered {
    args: InitArgs,
    cwd_text: String,
    home: PathBuf,
    env: Vec<(OsString, OsString)>,
    process_cwd: PathBuf,
    detected: DetectedProject,
    workspace: WorkspaceFact,
    plugins: Vec<KnownPlugin>,
    core: Vec<LoadedPrompt>,
    by_plugin: Vec<(String, Vec<LoadedPrompt>)>,
    suggested_tests: Option<&'static str>,
    /// The hook path when the repo has `.git`.
    hook: Option<(PathBuf, String)>,
    /// `scanMonorepoWorkspaces(cwd)` of a monorepo (empty otherwise and when it found none).
    found: Vec<ScannedWorkspace>,
    columns: usize,
}

/// What [`gather`] decided.
pub(crate) enum Prepared {
    /// The TS runs it; nothing was printed or written (but for the idempotent legacy migration).
    Delegate,
    /// The pre-commit hook path cannot be written: a refusal (exit 1) before anything is written.
    Refused(&'static str),
    /// Exit 1 after printing these.
    Stop(Vec<Say>),
    /// Walk the wizard.
    Ready(Box<Gathered>),
}

/// The text of a manifest field.
fn manifest_text(manifest: &JsValue, key: &str) -> Option<String> {
    match manifest {
        JsValue::Object(object) => match object.get(key) {
            Some(JsValue::String(s)) => s.to_rust(),
            _ => None,
        },
        _ => None,
    }
}

/// Reads every fact the wizard needs and decides every delegation (amendments F1/F8 of the
/// solution): the interactive path never delegates after its intro.
#[allow(
    clippy::too_many_lines,
    reason = "one function per phase of `init`, fact by fact in the TS order"
)]
pub(crate) fn gather(args: &InitArgs) -> Prepared {
    let Some(cwd_text) = args.cwd.to_str() else {
        return Prepared::Delegate;
    };
    if !Report::from_env().unicode {
        return Prepared::Delegate;
    }
    if let Some(says) = navori_core::init::early_stop(
        args.lang,
        cwd_text,
        args.cwd.exists(),
        args.cwd.join("navori.config.json").exists(),
    ) {
        return Prepared::Stop(says);
    }
    let env = crate::render::process_env();
    let Ok(home) = registry::home(&env) else {
        return Prepared::Delegate;
    };
    let Ok(process_cwd) = std::env::current_dir() else {
        return Prepared::Delegate;
    };
    let Some(process_cwd_text) = process_cwd.to_str() else {
        return Prepared::Delegate;
    };
    let Ok(detected) = detect_project(&args.cwd, &navori_core::process::RealRunner, &env) else {
        return Prepared::Delegate;
    };

    // The legacy workspace migration the TS runs at the same point; idempotent.
    let migrated = registry::store_fs(&env).and_then(|mut fs| match &args.workspace {
        Some(name) => registry::migrate_legacy(&mut fs, &env, name),
        None => registry::migrate_legacy_all(&mut fs, &env),
    });
    if migrated.is_err() {
        return Prepared::Delegate;
    }
    let Some(workspace) = workspace_fact(args, &env, process_cwd_text, cwd_text) else {
        return Prepared::Delegate;
    };
    // The TS asks the language and the adoption before it notices a missing workspace: a run that
    // would end there is the TS's, whole.
    if matches!(workspace, WorkspaceFact::ExplicitMissing(_)) {
        return Prepared::Delegate;
    }

    // A monorepo is scanned, and its workspaces asked about at the end of the questionnaire.
    let found = if detected.monorepo.is_some() {
        match scanned(cwd_text) {
            Some(found) => found,
            None => return Prepared::Delegate,
        }
    } else {
        Vec::new()
    };

    // `replace` backs up under `~/.navori/migrations/<stamp>/<label>`: only what the port copies
    // exactly (files, directories, links to them) is offered.
    if detected.claude_infra.foreign_harness && detected.claude_infra.present {
        let label = detected.name.as_deref().unwrap_or("unknown");
        if !migrate::snapshot_supported(&args.cwd, label) {
            return Prepared::Delegate;
        }
    }

    // The plugin picker: label and hint of every plugin that is not always on.
    let mut plugins = Vec::new();
    let mut by_plugin = Vec::new();
    let mut all_enabled = JsObject::new();
    for id in known_plugin_ids() {
        let mut on = JsObject::new();
        on.insert("enabled", JsValue::Bool(true));
        all_enabled.insert(id.as_str(), JsValue::Object(on));
        if ALWAYS_ON.contains(&id.as_str()) {
            continue;
        }
        let Ok(plugin) = load_plugin(&id) else {
            return Prepared::Delegate;
        };
        let Some(name) = manifest_text(&plugin.manifest, "name") else {
            return Prepared::Delegate;
        };
        let Ok(prompts) = plugin_prompts(&plugin.manifest) else {
            return Prepared::Delegate;
        };
        plugins.push(KnownPlugin {
            label: format!("{name} ({id})"),
            hint: manifest_text(&plugin.manifest, "description"),
            id: id.clone(),
        });
        by_plugin.push((id, prompts));
    }
    // Whatever the user picks is probed after the config write: a manifest only the TS loads
    // cannot be found out then.
    if probe_machine(&env, &process_cwd, &JsValue::Object(all_enabled)).is_err() {
        return Prepared::Delegate;
    }

    // What the render after the config could meet, over every engine the wizard offers.
    if args.render {
        let engines: Vec<String> = RENDER_ENGINES.iter().map(|e| (*e).to_owned()).collect();
        if !conflict_markers::scan(&args.cwd, &engines).is_empty() {
            return Prepared::Delegate;
        }
        let mut object = JsObject::new();
        object.insert(
            "engines",
            JsValue::Array(engines.iter().map(|e| JsValue::string(e)).collect()),
        );
        if plan_prettierignore(
            &DiskView(&args.cwd),
            &JsValue::Object(object),
            false,
            args.lang,
            None,
        )
        .is_err()
        {
            return Prepared::Delegate;
        }
        let defaults_engines = match &workspace {
            WorkspaceFact::Explicit { workspace, .. }
            | WorkspaceFact::Inferred { workspace, .. } => workspace.defaults.engines.clone(),
            _ => None,
        };
        let engines =
            resolve_default_engines(defaults_engines.as_deref(), &detected.existing_engines);
        if !engines.iter().all(|e| RENDER_ENGINES.contains(&e.as_str())) {
            return Prepared::Delegate;
        }
    }
    let hook = match plan_hook(&args.cwd) {
        HookTarget::NoGit => None,
        HookTarget::Delegate(reason) => return Prepared::Refused(reason),
        HookTarget::Path { path, rel } => Some((path, rel)),
    };
    // `registerRepoSafe`: a registry the TS would overwrite, or one the port cannot sort, is the
    // TS's. Probed with a placeholder name: only the paths are ordered.
    if RepoRegistry::new(&home, &env)
        .plan_register(cwd_text, "navori-init-probe")
        .is_err()
    {
        return Prepared::Delegate;
    }

    let suggested_tests =
        navori_core::init::suggest_tests_for_new_code(&args.cwd, detected.stack.test);
    Prepared::Ready(Box::new(Gathered {
        args: args.clone(),
        cwd_text: cwd_text.to_owned(),
        home,
        env,
        process_cwd,
        detected,
        workspace,
        plugins,
        core: core_prompts(),
        by_plugin,
        suggested_tests,
        hook,
        found,
        columns: terminal_columns(),
    }))
}

/// Where the wizard prints: the clack text of each [`Say`], painted when the terminal takes
/// colour, notes laid out for the terminal's width.
pub(crate) struct Sink<'a> {
    out: &'a mut dyn Write,
    clack: Report,
    colors: bool,
    columns: usize,
}

impl<'a> Sink<'a> {
    /// A sink over `out`.
    pub(crate) fn new(out: &'a mut dyn Write, colors: bool, columns: usize) -> Self {
        Self {
            out,
            clack: Report::from_env(),
            colors,
            columns,
        }
    }

    fn say(&mut self, say: &Say) {
        let text = match say {
            Say::Note { title, body } => {
                let mut note = NoteClack::default();
                note.note_wrapped(body, title, self.columns);
                note.out.stdout
            }
            other => say_text(self.clack, other).unwrap_or_default(),
        };
        let _ = self.out.write_all(paint(&text, self.colors).as_bytes());
        let _ = self.out.flush();
    }

    fn says(&mut self, says: &[Say]) {
        for say in says {
            self.say(say);
        }
    }
}

/// Why the wizard ended before its outro.
enum Halt {
    /// Esc or Ctrl-C (or end of input) at a question: `p.cancel("Cancelado")`, exit 0.
    Cancel(Lang),
    /// No terminal to ask on (R4): exit 1 naming `--yes`.
    NoTerminal,
    /// The terminal failed.
    Terminal(io::Error),
    /// An error the TS lets escape as an exception: this message on stderr, exit 1.
    Error(String),
}

type Flow<T> = Result<T, Halt>;

/// `None` when the question was cancelled.
fn answer<T>(result: Result<Answer<T>, PromptError>) -> Flow<Option<T>> {
    match result {
        Ok(Answer::Picked(value)) => Ok(Some(value)),
        Ok(Answer::Cancelled) => Ok(None),
        Err(PromptError::NotInteractive) => Err(Halt::NoTerminal),
        Err(PromptError::Io(error)) => Err(Halt::Terminal(error)),
    }
}

/// An answer the wizard cannot go on without: a cancel ends the run.
fn required<T>(result: Result<Answer<T>, PromptError>, lang: Lang) -> Flow<T> {
    answer(result)?.ok_or(Halt::Cancel(lang))
}

fn lang_code(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "es",
        Lang::En => "en",
    }
}

/// The "name" question (`projectNameKebab`): the raw input is judged as the default it becomes.
fn ask_name(ask: &mut dyn Ask, lang: Lang, base: &str) -> Flow<Option<String>> {
    let validate = |raw: &str| wizard::name_error(lang, raw, base);
    answer(ask.text(&TextSpec {
        message: Init(lang).project_name_kebab(),
        placeholder: base,
        default: base,
        validate: Some(&validate),
    }))
}

fn ask_language(ask: &mut dyn Ask, lang: Lang, current: &str) -> Flow<Option<String>> {
    let tr = Init(lang);
    let options = [
        ("es", tr.asset_es_label().to_owned()),
        ("en", tr.asset_en_label().to_owned()),
    ];
    let initial = usize::from(current == "en");
    Ok(answer(ask.select(
        tr.language_for_assets(),
        &options.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(),
        initial,
    ))?
    .map(|index| options.get(index).map_or("es", |(v, _)| v).to_owned()))
}

fn ask_engines(ask: &mut dyn Ask, lang: Lang, initial: &[String]) -> Flow<Option<Vec<String>>> {
    let options: Vec<Opt<'_>> = ENGINE_OPTIONS
        .iter()
        .map(|(value, label)| Opt {
            value,
            label,
            hint: None,
        })
        .collect();
    let initial: Vec<&str> = initial.iter().map(String::as_str).collect();
    answer(ask.multiselect(Init(lang).engines_to_target(), &options, &initial, true))
}

fn ask_plain_text(ask: &mut dyn Ask, message: &str, base: &str) -> Flow<Option<String>> {
    answer(ask.text(&TextSpec {
        message,
        placeholder: base,
        default: base,
        validate: None,
    }))
}

/// The two quality-gate questions. `Some(gate)` is the gate after the answers (the previous one
/// when a half is blank); `None` when either question was cancelled.
fn ask_gate(
    ask: &mut dyn Ask,
    lang: Lang,
    previous: Option<&QualityGate>,
    package_manager: Option<&str>,
) -> Flow<Option<Option<QualityGate>>> {
    let tr = Init(lang);
    let suggestion =
        wizard::fast_gate_suggestion(previous.map(|g| g.fast.as_str()), package_manager);
    let Some(fast) = answer(ask.text(&TextSpec {
        message: tr.quality_gate_fast(),
        placeholder: &suggestion,
        default: &suggestion,
        validate: None,
    }))?
    else {
        return Ok(None);
    };
    let base = previous.map_or(fast.as_str(), |g| g.full.as_str());
    let Some(full) = ask_plain_text(ask, tr.quality_gate_full(), base)? else {
        return Ok(None);
    };
    Ok(Some(wizard::apply_gate_answers(
        previous.cloned(),
        &fast,
        &full,
    )))
}

/// `pickPlugins`: the ids to enable, `None` on cancel.
fn pick_plugins(
    ask: &mut dyn Ask,
    out: &mut Sink<'_>,
    g: &Gathered,
    lang: Lang,
) -> Flow<Option<Vec<String>>> {
    let tr = Init(lang);
    out.say(&Say::Info(tr.plugins_always_on(&ALWAYS_ON.join(", "))));
    if g.plugins.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let options: Vec<Opt<'_>> = g
        .plugins
        .iter()
        .map(|p| Opt {
            value: &p.id,
            label: &p.label,
            hint: p.hint.as_deref(),
        })
        .collect();
    answer(ask.multiselect(tr.plugins_to_enable(), &options, &[], false))
}

/// `askProjectPrompt`: outer `None` is a cancel, inner `None` an answer left unset.
fn ask_project_prompt(
    ask: &mut dyn Ask,
    prompt: &LoadedPrompt,
    lang: Lang,
    preselected: Option<&str>,
) -> Flow<Option<Option<JsValue>>> {
    let tr = Init(lang);
    let question = prompt.question.get(lang);
    let message = if prompt.optional {
        format!("{question} {}", tr.project_prompts_optional())
    } else {
        question.to_owned()
    };
    let placeholder = prompt.placeholder.as_deref().unwrap_or("");
    match prompt.kind {
        Kind::String | Kind::StringList => {
            let Some(raw) = answer(ask.text(&TextSpec {
                message: &message,
                placeholder,
                default: "",
                validate: None,
            }))?
            else {
                return Ok(None);
            };
            Ok(Some(if prompt.kind == Kind::String {
                string_answer(&raw)
            } else {
                list_answer(&raw)
            }))
        }
        Kind::Select => {
            let Some(choices) = select_choices(prompt, lang, tr.project_prompt_skip_option())
            else {
                return Ok(Some(None));
            };
            let initial = preselected
                .and_then(|want| choices.iter().position(|(value, _)| value == want))
                .unwrap_or(0);
            let labels: Vec<&str> = choices.iter().map(|(_, l)| l.as_str()).collect();
            let Some(index) = answer(ask.select(question, &labels, initial))? else {
                return Ok(None);
            };
            Ok(Some(choices.get(index).and_then(|(value, _)| {
                (value != SKIP_VALUE).then(|| JsValue::string(value))
            })))
        }
        Kind::Boolean => {
            let Some(value) = answer(ask.confirm(&message, false))? else {
                return Ok(None);
            };
            Ok(Some(Some(JsValue::Bool(value))))
        }
        Kind::Number => {
            let validate = |raw: &str| (!number_is_valid(raw)).then(|| NUMBER_ERROR.to_owned());
            let Some(raw) = answer(ask.text(&TextSpec {
                message: &message,
                placeholder,
                default: "",
                validate: Some(&validate),
            }))?
            else {
                return Ok(None);
            };
            Ok(Some(number_answer(&raw)))
        }
    }
}

/// `runProjectPrompts`: `None` on a cancel, an empty object when the user skips.
fn run_project_prompts(
    ask: &mut dyn Ask,
    out: &mut Sink<'_>,
    g: &Gathered,
    loaded: &[LoadedPrompt],
    lang: Lang,
) -> Flow<Option<JsObject>> {
    let tr = Init(lang);
    out.say(&Say::Note {
        title: "project".to_owned(),
        body: tr.project_prompts_intro().to_owned(),
    });
    let options = [tr.project_prompts_run(), tr.project_prompts_skip()];
    let Some(choice) = answer(ask.select(tr.project_prompts_ask(), &options, 0))? else {
        return Ok(None);
    };
    if choice == 1 {
        out.say(&Say::Info(tr.project_prompts_skip_note().to_owned()));
        return Ok(Some(JsObject::new()));
    }
    let mut collected = JsObject::new();
    for (phase, group) in prompts::phase_groups(loaded) {
        if group.is_empty() {
            continue;
        }
        let header = match phase {
            Phase::General => tr.phase_general(),
            Phase::Specific => tr.phase_specific(),
        };
        out.say(&Say::Note {
            title: String::new(),
            body: header.to_owned(),
        });
        for prompt in group {
            let Some(sub_key) = prompt.sub_key() else {
                continue;
            };
            let preselected = (prompt.key == "project.testsForNewCode")
                .then_some(g.suggested_tests)
                .flatten();
            match ask_project_prompt(ask, prompt, lang, preselected)? {
                None => return Ok(None),
                Some(None) => {}
                Some(Some(value)) => collected.insert(sub_key, value),
            }
        }
    }
    Ok(Some(collected))
}

/// The interactive branch of `buildMonorepoBlock` (`init.ts:1362-1432`): the `monorepo` block the
/// config gets. A cancel (or a "no") ends the questions with the block as it stands, it does not
/// abort the wizard; cancelling a preset keeps the suggested one.
fn ask_monorepo(
    ask: &mut dyn Ask,
    out: &mut Sink<'_>,
    g: &Gathered,
    tool: &str,
    root_preset: &str,
    lang: Lang,
) -> Flow<JsValue> {
    let tr = Init(lang);
    let found = &g.found;
    if found.is_empty() {
        out.say(&Say::Info(tr.monorepo_no_workspaces().to_owned()));
        return Ok(wizard::empty_monorepo_block(tool));
    }
    out.say(&Say::Message(wizard::monorepo_overview(found, lang)));
    let add_all = answer(ask.confirm(&tr.monorepo_add_prompt(found.len()), true))?;
    if add_all != Some(true) {
        return Ok(wizard::empty_monorepo_block(tool));
    }
    let Some(use_suggested) = answer(ask.confirm(tr.monorepo_use_suggested(), true))? else {
        return Ok(wizard::empty_monorepo_block(tool));
    };
    let mut entries = Vec::new();
    for workspace in found {
        let mut preset = workspace.suggested_preset.clone();
        if !use_suggested {
            let message = tr.monorepo_preset_for(&workspace.path);
            let typed = ask_plain_text(ask, &message, &preset)?;
            if let Some(value) = typed.as_deref().map(js_trim).filter(|v| !v.is_empty()) {
                preset = value.to_owned();
            }
        }
        entries.push(workspace_entry(workspace, root_preset, &preset));
    }
    Ok(wizard::monorepo_block(tool, entries))
}

/// The mutable answers of the questionnaire.
struct State {
    name: Option<String>,
    engines: Vec<String>,
    branch_base: String,
    workspace: Option<String>,
    preset: String,
    quality_gate: Option<QualityGate>,
    language: String,
    plugins: Vec<String>,
}

/// Prints `render`'s outcome after the config write (`renderInline`, `writePrettierIgnoreInline`).
/// A render the native subset cannot plan prints the notice (divergence D2) and goes on.
fn render_now(
    g: &Gathered,
    out: &mut Sink<'_>,
    config_text: &str,
    state: &State,
    lang: Lang,
) -> Flow<()> {
    let tr = Init(lang);
    let cwd = &g.args.cwd;
    let Ok(config) = config::read(config_text.as_bytes()) else {
        out.say(&Say::Error(tr.render_needs_native_command().to_owned()));
        return Ok(());
    };
    let engines = configured_engines(&config.data);
    let plannable = !engines.is_empty()
        && engines.iter().all(|e| RENDER_ENGINES.contains(&e.as_str()))
        && plan_render(&DiskView(cwd), &config, cwd, &render_options()).is_ok();
    if !plannable {
        out.say(&Say::Error(tr.render_needs_native_command().to_owned()));
        return Ok(());
    }
    for warning in &config.warnings {
        let _ = writeln!(io::stderr(), "{warning}");
    }
    let mut backups = BackupStore::new(backup_root(), std::process::id());
    let applied = apply_render(cwd, &config, &render_options(), &mut backups)
        .map_err(crate::render::ApplyError::message);
    report_render(out, applied, &g.cwd_text);
    if let Some(say) = prettier_ignore_step(&mut backups, cwd, &state.engines, lang) {
        out.say(&say);
    }
    Ok(())
}

/// What `renderInline` prints: the summary, or `p.log.error(reason)` when the render failed. Either
/// way `init` goes on (prettierignore, hook offer, outro) and exits 0.
fn report_render(
    out: &mut Sink<'_>,
    applied: Result<(navori_core::render::command::RenderPlan, String), String>,
    cwd_text: &str,
) {
    match applied {
        Ok((plan, stderr)) => {
            let _ = io::stderr().write_all(stderr.as_bytes());
            out.says(&render_summary(&plan, cwd_text));
        }
        Err(message) => out.say(&Say::Error(message)),
    }
}

/// `offerPreCommitHook` after a render: asked only inside a git repo, unless forced.
fn offer_hook(ask: &mut dyn Ask, out: &mut Sink<'_>, g: &Gathered, lang: Lang) -> Flow<()> {
    let Some((path, rel)) = &g.hook else {
        return Ok(());
    };
    let mut wanted = g.args.pre_commit_hook;
    if !wanted {
        match answer(ask.confirm(Init(lang).pre_commit_hook_prompt(), false))? {
            Some(yes) => wanted = yes,
            None => return Ok(()),
        }
    }
    if !wanted {
        return Ok(());
    }
    match hook_step(&g.args.cwd, path, rel, lang) {
        Ok(say) => out.say(&say),
        Err(message) => return Err(Halt::Error(message)),
    }
    Ok(())
}

/// The questionnaire, from the language question to the outro.
#[allow(
    clippy::too_many_lines,
    reason = "one function per phase of `init`, question by question in the TS order"
)]
fn wizard(g: &Gathered, ask: &mut dyn Ask, out: &mut Sink<'_>) -> Flow<()> {
    let args = &g.args;
    let d = &g.detected;
    let bootstrap = args.lang;
    out.say(&Say::Intro);

    // Step 0: the language of the wizard.
    let lang = if args.lang_explicit {
        args.lang
    } else {
        let bt = Init(bootstrap);
        let labels = [bt.pick_language_es(), bt.pick_language_en()];
        match required(ask.select(bt.pick_language(), &labels, 0), bootstrap)? {
            1 => Lang::En,
            _ => Lang::Es,
        }
    };
    let tr = Init(lang);

    // Adoption of a harness that is already there.
    let mut coexist = false;
    let mut pending: Option<Snapshot> = None;
    match wizard::adoption_need(&d.claude_infra) {
        AdoptionNeed::Fresh => {}
        AdoptionNeed::Merge => out.say(&Say::Info(tr.existing_infra_merge().to_owned())),
        AdoptionNeed::Choose => {
            out.say(&Say::Warn(tr.existing_infra_detected().to_owned()));
            out.say(&Say::Note {
                title: tr.files_found_title().to_owned(),
                body: format_infra_summary(&d.claude_infra, lang),
            });
            let options = [
                Opt {
                    value: "coexist",
                    label: tr.coexist_label(),
                    hint: Some(tr.coexist_hint()),
                },
                Opt {
                    value: "replace",
                    label: tr.replace_label(),
                    hint: Some(tr.replace_hint()),
                },
            ];
            if required(ask.select_hinted(tr.how_to_adopt(), &options, 0), lang)? == 1 {
                if !required(ask.confirm(tr.replace_confirm(), false), lang)? {
                    return Err(Halt::Cancel(lang));
                }
                // Back up now; the originals go only after the config is written (#240).
                let label = d.name.as_deref().unwrap_or("unknown");
                let snapshot = migrate::create_snapshot(
                    &g.home,
                    &args.cwd,
                    label,
                    &migrate::stamp(&local_now()),
                )
                .map_err(|error| Halt::Error(error.to_string()))?;
                out.say(&Say::Success(tr.backed_up(
                    snapshot.moved.len(),
                    &snapshot.path.to_string_lossy(),
                )));
                pending = Some(snapshot);
            } else {
                coexist = true;
            }
        }
    }

    // Workspace defaults.
    let (defaults, inferred) = match &g.workspace {
        WorkspaceFact::Explicit { workspace, .. } => (Some(workspace), None),
        WorkspaceFact::Inferred { dir, workspace } => (Some(workspace), Some(dir.as_str())),
        WorkspaceFact::Ambiguous(names) => {
            out.say(&Say::Warn(tr.workspace_ambiguous(names)));
            (None, None)
        }
        WorkspaceFact::None | WorkspaceFact::ExplicitMissing(_) => (None, None),
    };
    if let Some(workspace) = defaults {
        out.say(&Say::Note {
            title: tr.workspace_defaults_title(&workspace.name),
            body: format_workspace_summary(workspace, lang),
        });
    }
    out.say(&Say::Note {
        title: tr.detected_title().to_owned(),
        body: format_detection_summary(d, lang, inferred),
    });
    if let Some(gap) = &d.suggested_preset_gap {
        out.say(&Say::Warn(tr.preset_gap_notice(gap)));
    }
    let detected_name = d.name.as_deref().filter(|n| !n.is_empty());
    if let Some(name) = detected_name
        && is_placeholder_name(name)
    {
        out.say(&Say::Warn(tr.placeholder_name_notice(name)));
    }

    let ws_defaults = defaults.map(|w| &w.defaults);
    let default_engines = resolve_default_engines(
        ws_defaults.and_then(|w| w.engines.as_deref()),
        &d.existing_engines,
    );
    let default_branch = ws_defaults
        .and_then(|w| w.branch_base.as_deref())
        .or(d.branch_base.as_deref())
        .unwrap_or("main")
        .to_owned();
    let pr_target = ws_defaults
        .and_then(|w| w.pr_target.as_deref())
        .filter(|v| !v.is_empty());
    let commits = ws_defaults
        .and_then(|w| w.commits.as_deref())
        .filter(|v| !v.is_empty());
    let default_language = defaults
        .and_then(|w| w.language.as_deref())
        .unwrap_or(lang_code(lang))
        .to_owned();

    // Confirm or adjust.
    let accept = required(
        ask.confirm(
            if detected_name.is_some() {
                tr.use_these_values()
            } else {
                tr.project_name_undetected_adjust()
            },
            detected_name.is_some(),
        ),
        lang,
    )?;
    let mut state = State {
        name: detected_name.map(str::to_owned),
        engines: default_engines.clone(),
        branch_base: default_branch.clone(),
        workspace: args
            .workspace
            .clone()
            .or_else(|| inferred.map(str::to_owned)),
        preset: d.suggested_preset.clone(),
        quality_gate: d.quality_gate.clone(),
        language: default_language.clone(),
        plugins: Vec::new(),
    };

    if !accept || detected_name.is_none() {
        let ctx = AdjustContext {
            detected_name,
            default_language: &default_language,
            inferred_workspace: inferred,
            default_engines: &default_engines,
            preset: &state.preset,
            default_branch_base: &default_branch,
            quality_gate: state.quality_gate.as_ref(),
        };
        let adjust_options = wizard::adjust_options(&ctx, lang);
        let options = opts_of(&adjust_options);
        let initial: &[&str] = if detected_name.is_none() {
            &["name"]
        } else {
            &[]
        };
        let adjustments = required(
            ask.multiselect(
                tr.what_to_change(),
                &options,
                initial,
                detected_name.is_none(),
            ),
            lang,
        )?;
        let wants = |key: &str| adjustments.iter().any(|a| a == key);

        if wants("name") || state.name.is_none() {
            let base = detected_name.unwrap_or("my-project");
            state.name = Some(ask_name(ask, lang, base)?.ok_or(Halt::Cancel(lang))?);
        }
        if wants("language") {
            state.language =
                ask_language(ask, lang, &default_language)?.ok_or(Halt::Cancel(lang))?;
        }
        if wants("workspace") {
            let base = inferred.unwrap_or("");
            let placeholder = inferred.unwrap_or(tr.leave_empty());
            let value = required(
                ask.text(&TextSpec {
                    message: tr.workspace_optional(),
                    placeholder,
                    default: base,
                    validate: None,
                }),
                lang,
            )?;
            let trimmed = navori_core::posix::js_trim(&value);
            state.workspace = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        }
        if wants("engines") {
            state.engines = ask_engines(ask, lang, &default_engines)?.ok_or(Halt::Cancel(lang))?;
        }
        if wants("preset") {
            let base = state.preset.clone();
            state.preset = ask_plain_text(ask, tr.stack_preset_free_text(), &base)?
                .ok_or(Halt::Cancel(lang))?;
        }
        if wants("branchBase") {
            state.branch_base = ask_plain_text(ask, tr.base_branch(), &default_branch)?
                .ok_or(Halt::Cancel(lang))?;
        }
        if wants("qualityGate") {
            let previous = state.quality_gate.clone();
            // Cancelling a gate question here is the same hard cancel as any other.
            state.quality_gate = ask_gate(ask, lang, previous.as_ref(), d.package_manager)?
                .ok_or(Halt::Cancel(lang))?;
        }
    }

    // Plugin selection.
    state.plugins = pick_plugins(ask, out, g, lang)?.ok_or(Halt::Cancel(lang))?;

    // Preview and edit loop: cancelling an edit returns to the preview.
    loop {
        let name = state.name.clone().unwrap_or_default();
        let preview = wizard::config_preview(
            &PreviewState {
                name: &name,
                workspace: state.workspace.as_deref(),
                engines: &state.engines,
                preset: &state.preset,
                language: &state.language,
                branch_base: &state.branch_base,
                quality_gate: state.quality_gate.as_ref(),
                plugins: &state.plugins,
            },
            lang,
        );
        out.say(&Say::Note {
            title: tr.preview_title().to_owned(),
            body: preview,
        });
        let labels = [
            tr.save_and_continue(),
            tr.adjust_something(),
            tr.cancel_and_exit(),
        ];
        match required(ask.select(tr.preview_action(), &labels, 0), lang)? {
            0 => break,
            1 => {}
            _ => return Err(Halt::Cancel(lang)),
        }
        let edit = wizard::edit_options(lang);
        let edit_labels: Vec<&str> = edit.iter().map(|(_, l)| l.as_str()).collect();
        let Some(choice) = answer(ask.select(tr.what_to_edit(), &edit_labels, 0))? else {
            continue;
        };
        match edit.get(choice).map(|(v, _)| *v) {
            Some("name") => {
                let base = state
                    .name
                    .clone()
                    .unwrap_or_else(|| "my-project".to_owned());
                if let Some(value) = ask_name(ask, lang, &base)? {
                    state.name = Some(value);
                }
            }
            Some("language") => {
                if let Some(value) = ask_language(ask, lang, &state.language)? {
                    state.language = value;
                }
            }
            Some("engines") => {
                if let Some(value) = ask_engines(ask, lang, &state.engines)? {
                    state.engines = value;
                }
            }
            Some("preset") => {
                let base = state.preset.clone();
                if let Some(value) = ask_plain_text(ask, tr.stack_preset_free_text(), &base)? {
                    state.preset = value;
                }
            }
            Some("branchBase") => {
                let base = state.branch_base.clone();
                if let Some(value) = ask_plain_text(ask, tr.base_branch(), &base)? {
                    state.branch_base = value;
                }
            }
            Some("qualityGate") => {
                let previous = state.quality_gate.clone();
                if let Some(gate) = ask_gate(ask, lang, previous.as_ref(), d.package_manager)? {
                    state.quality_gate = gate;
                }
            }
            Some("plugins") => {
                if let Some(picked) = pick_plugins(ask, out, g, lang)? {
                    state.plugins = picked;
                }
            }
            _ => {}
        }
    }

    if !state.engines.iter().any(|e| e == "claude") {
        out.say(&Say::Warn(tr.claude_engine_missing_warning().to_owned()));
    }

    // Project prompts.
    let loaded = prompts::load_prompts(&g.core, &g.by_plugin, &state.plugins);
    let mut project = JsObject::new();
    if !loaded.is_empty() {
        project = run_project_prompts(ask, out, g, &loaded, lang)?.ok_or(Halt::Cancel(lang))?;
    }

    let picked = wizard::plugins_config(&state.plugins);
    let workspace_plugins: &[(String, bool)] = ws_defaults.map_or(&[], |w| w.plugins.as_slice());
    let merged = wizard::merged_plugins(workspace_plugins, &picked);

    let monorepo = match &d.monorepo {
        Some(m) => Some(ask_monorepo(ask, out, g, m.tool, &state.preset, lang)?),
        None => None,
    };

    let name = state.name.clone().unwrap_or_default();
    let input = wizard::wizard_config(
        d,
        &WizardAnswers {
            name: &name,
            workspace: state.workspace.as_deref(),
            engines: &state.engines,
            preset: &state.preset,
            language: &state.language,
            branch_base: &state.branch_base,
            pr_target,
            commits,
            quality_gate: state.quality_gate.as_ref(),
            plugins: &merged,
            project: &project,
            monorepo,
        },
    );
    let Ok(config_text) = config::write_config(&input) else {
        return Err(Halt::Error(tr.config_does_not_validate().to_owned()));
    };
    let config_path = args.cwd.join("navori.config.json");
    let mut fs = RepoRoot::new(&args.cwd)
        .map(|repo| RealFs::repo(&repo))
        .map_err(|error| Halt::Error(format!("{}: {error}", args.cwd.display())))?;
    write_file_atomic(&mut fs, &config_path, &config_text)
        .map_err(|error| Halt::Error(error.message))?;
    out.say(&Say::Success(
        tr.wrote_config(&config_path.to_string_lossy()),
    ));

    // Replace: only now that the config is safely written do the originals go.
    if let Some(snapshot) = &pending {
        migrate::remove_originals(&args.cwd, &snapshot.moved)
            .map_err(|error| Halt::Error(error.to_string()))?;
        out.say(&Say::Info(tr.removed_originals(&g.cwd_text)));
    }
    // `registerRepoSafe`: best effort, silent.
    let _ = RepoRegistry::new(&g.home, &g.env).register(&g.cwd_text, &name);

    // `reportMissingBinaries` and `reportExternalToolCapabilityGaps`.
    if let Ok(probes) = probe_machine(&g.env, &g.process_cwd, &JsValue::Object(merged)) {
        out.says(&probe_says(&probes, false, lang));
    }

    if coexist {
        out.say(&Say::Outro(tr.done_existing_untouched().to_owned()));
        return Ok(());
    }
    if !args.render {
        out.say(&Say::Outro(tr.done_skipped_render().to_owned()));
        return Ok(());
    }
    if !answer(ask.confirm(tr.render_now(), true))?.unwrap_or(false) {
        out.say(&Say::Outro(tr.done_run_later().to_owned()));
        return Ok(());
    }
    render_now(g, out, &config_text, &state, lang)?;
    offer_hook(ask, out, g, lang)?;
    out.say(&Say::Outro(tr.harness_ready().to_owned()));
    Ok(())
}

fn opts_of<'a>(options: &'a [(&'static str, String)]) -> Vec<Opt<'a>> {
    options
        .iter()
        .map(|(value, label)| Opt {
            value,
            label,
            hint: None,
        })
        .collect()
}

/// Runs the wizard over `ask`, printing to `out`: the exit code of the command.
pub(crate) fn drive(g: &Gathered, ask: &mut dyn Ask, out: &mut Sink<'_>) -> ExitCode {
    match wizard(g, ask, out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Halt::Cancel(lang)) => {
            out.say(&Say::Cancel(Init(lang).cancelled().to_owned()));
            ExitCode::SUCCESS
        }
        Err(Halt::NoTerminal) => {
            out.say(&Say::Cancel(not_interactive_message("--yes")));
            ExitCode::FAILURE
        }
        Err(Halt::Terminal(error)) => {
            let _ = io::stderr().write_all(failed_message(&error).as_bytes());
            ExitCode::FAILURE
        }
        Err(Halt::Error(message)) => {
            let _ = writeln!(io::stderr(), "{message}");
            ExitCode::FAILURE
        }
    }
}

/// The interactive `init`.
pub(crate) fn run(args: &InitArgs) -> Outcome {
    match gather(args) {
        Prepared::Delegate => Outcome::Unmodeled(CauseId::InitWizard),
        Prepared::Refused(reason) => Outcome::Refused(crate::init::hook_refusal(reason)),
        Prepared::Stop(says) if emit(&says) => Outcome::Exit(ExitCode::FAILURE),
        Prepared::Stop(_) => Outcome::Unmodeled(CauseId::InitWizard),
        Prepared::Ready(g) => {
            // R4, before the intro: a pipe is never read (divergence `init-wizard-no-tty`).
            if ensure_interactive(io::stdin().is_terminal(), io::stdout().is_terminal()).is_err() {
                let mut stdout = io::stdout();
                let mut sink = Sink::new(&mut stdout, stdout_colors(), g.columns);
                sink.say(&Say::Cancel(not_interactive_message("--yes")));
                return Outcome::Exit(ExitCode::FAILURE);
            }
            let mut stdout = io::stdout();
            let mut sink = Sink::new(&mut stdout, stdout_colors(), g.columns);
            Outcome::Exit(drive(&g, &mut Terminal, &mut sink))
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, reason = "test assertions")]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    use navori_core::process::RealRunner;

    use super::*;
    use crate::prompt::Scripted;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    /// A repo and a home in a scratch directory.
    struct World {
        root: PathBuf,
        repo: PathBuf,
        home: PathBuf,
    }

    impl World {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("navori-wiz-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let home = root.join("home");
            fs::create_dir_all(&repo).expect("repo");
            fs::create_dir_all(&home).expect("home");
            let root = fs::canonicalize(root).expect("canonical");
            let world = Self {
                repo: root.join("repo"),
                home: root.join("home"),
                root,
            };
            world.put("package.json", "{\"name\":\"demo-app\"}\n");
            world
        }

        fn put(&self, rel: &str, text: &str) {
            let path = self.repo.join(rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            fs::write(path, text).expect("write");
        }

        fn args(&self, render: bool) -> InitArgs {
            InitArgs {
                yes: false,
                recommended: false,
                full: false,
                scan_monorepo: false,
                lang: Lang::Es,
                lang_explicit: true,
                render,
                pre_commit_hook: false,
                workspace: None,
                cwd: self.repo.clone(),
            }
        }

        fn gathered(&self, render: bool) -> Gathered {
            let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
            let detected =
                detect_project(&self.repo, &RealRunner, &env).expect("detects the scratch repo");
            Gathered {
                args: self.args(render),
                cwd_text: self.repo.to_string_lossy().into_owned(),
                home: self.home.clone(),
                env,
                process_cwd: self.repo.clone(),
                detected,
                workspace: WorkspaceFact::None,
                plugins: vec![KnownPlugin {
                    id: "gh".to_owned(),
                    label: "GitHub (gh)".to_owned(),
                    hint: Some("pull requests".to_owned()),
                }],
                core: core_prompts(),
                by_plugin: Vec::new(),
                suggested_tests: None,
                hook: None,
                found: Vec::new(),
                columns: 80,
            }
        }

        fn config(&self) -> String {
            fs::read_to_string(self.repo.join("navori.config.json")).expect("config")
        }

        fn has_config(&self) -> bool {
            self.repo.join("navori.config.json").exists()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn run(g: &Gathered, ask: &mut dyn Ask) -> (ExitCode, String) {
        let mut buffer: Vec<u8> = Vec::new();
        let code = {
            let mut sink = Sink::new(&mut buffer, false, 80);
            drive(g, ask, &mut sink)
        };
        (code, String::from_utf8(buffer).expect("utf-8"))
    }

    fn picked<T>(value: T) -> Result<Answer<T>, ()> {
        Ok(Answer::Picked(value))
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    // Covers: R1
    #[test]
    fn accepting_the_detected_values_writes_the_config_and_ends_without_rendering() {
        let w = World::new();
        let g = w.gathered(false);
        // accept; plugins none; preview ok; project prompts: skip.
        let mut ask = Scripted::new(vec![picked(true)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS);
        let config = w.config();
        assert!(config.contains("\"name\": \"demo-app\""), "{config}");
        assert!(config.contains("\"engram\""), "{config}");
        assert!(out.contains("Listo"), "the render was skipped: {out}");
        assert!(!w.repo.join("CLAUDE.md").exists(), "nothing was rendered");
        assert!(
            ask.asked.first().is_some_and(|m| m.contains("valores")),
            "{:?}",
            ask.asked
        );
        assert_eq!(ask.confirm_defaults.first(), Some(&true));
    }

    // Covers: R1
    #[test]
    fn adjusting_the_engines_keeps_the_order_they_were_selected_in() {
        let w = World::new();
        let g = w.gathered(false);
        let mut ask = Scripted::new(vec![picked(false)])
            .with_multis(vec![
                picked(strings(&["engines"])),
                picked(strings(&["codex", "claude"])),
                picked(Vec::new()),
            ])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, _) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS);
        let config = w.config();
        let codex = config.find("\"codex\"").expect("codex");
        let claude = config.find("\"claude\"").expect("claude");
        assert!(codex < claude, "{config}");
        // The adjustments are optional (a name was detected); the engines are required and start
        // on the detected default.
        assert_eq!(ask.multi_specs.first(), Some(&(Vec::new(), false)));
        assert_eq!(ask.multi_specs.get(1), Some(&(strings(&["claude"]), true)));
    }

    // Covers: R1
    #[test]
    fn the_preview_edit_loop_changes_a_field_and_a_cancel_returns_to_the_preview() {
        let w = World::new();
        let g = w.gathered(false);
        let mut ask = Scripted::new(vec![picked(true)])
            .with_multis(vec![picked(Vec::new())])
            // preview: edit -> name; cancel the field's text; preview: edit -> name again with a
            // value; preview: ok; project prompts: skip.
            .with_selects(vec![
                picked(1),
                picked(0),
                picked(1),
                picked(0),
                picked(0),
                picked(1),
            ])
            .with_texts(vec![Ok(Answer::Cancelled), picked("renamed".to_owned())]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(w.config().contains("\"name\": \"renamed\""));
        assert_eq!(
            out.matches("Resumen").count().max(1),
            out.matches("Resumen").count()
        );
    }

    // Covers: R3
    #[test]
    fn a_cancel_before_the_write_ends_with_exit_0_and_writes_nothing() {
        let cancels: Vec<(&str, Scripted)> = vec![
            ("accept", Scripted::new(vec![Ok(Answer::Cancelled)])),
            (
                "plugins",
                Scripted::new(vec![picked(true)]).with_multis(vec![Ok(Answer::Cancelled)]),
            ),
            (
                "preview",
                Scripted::new(vec![picked(true)])
                    .with_multis(vec![picked(Vec::new())])
                    .with_selects(vec![Ok(Answer::Cancelled)]),
            ),
            (
                "preview cancel and exit",
                Scripted::new(vec![picked(true)])
                    .with_multis(vec![picked(Vec::new())])
                    .with_selects(vec![picked(2)]),
            ),
            (
                "project gate",
                Scripted::new(vec![picked(true)])
                    .with_multis(vec![picked(Vec::new())])
                    .with_selects(vec![picked(0), Ok(Answer::Cancelled)]),
            ),
        ];
        for (what, mut ask) in cancels {
            let w = World::new();
            let g = w.gathered(false);
            let (code, out) = run(&g, &mut ask);
            assert_eq!(code, ExitCode::SUCCESS, "{what}");
            assert!(out.contains("Cancelado"), "{what}: {out}");
            assert!(!w.has_config(), "{what}");
        }
    }

    // Covers: R2
    #[test]
    fn the_render_question_is_asked_after_the_write_and_no_ends_with_the_run_later_outro() {
        let w = World::new();
        let g = w.gathered(true);
        let mut ask = Scripted::new(vec![picked(true), picked(false)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(w.has_config());
        assert_eq!(ask.confirm_defaults, [true, true], "render defaults to yes");
        assert!(out.contains("navori render --apply"), "{out}");
        assert!(!w.repo.join("CLAUDE.md").exists());
    }

    // Covers: R2
    // Divergence: init-wizard-render-unmodeled
    #[test]
    fn a_render_the_port_cannot_plan_prints_the_notice_and_ends_ok_with_the_config_written() {
        let w = World::new();
        let g = w.gathered(true);
        // A settings file that is not JSON appears after the gather: the TS reports it, and the
        // port cannot plan the render.
        w.put(".claude/settings.json", "{not json");
        // accept; plugins none; preview ok; project: skip; render: yes.
        let mut ask = Scripted::new(vec![picked(true), picked(true)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS, "{out}");
        assert!(w.has_config(), "the config was written before the render");
        assert!(out.contains("navori render --apply"), "the notice: {out}");
        assert!(!w.repo.join("CLAUDE.md").exists(), "nothing was rendered");
    }

    fn workspace(path: &str, framework: Option<&'static str>, preset: &str) -> ScannedWorkspace {
        ScannedWorkspace {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            path: path.to_owned(),
            suggested_preset: preset.to_owned(),
            framework,
            libraries: Vec::new(),
            migrations: Vec::new(),
        }
    }

    /// A monorepo with two scanned workspaces; the root preset is whatever detection suggests.
    fn monorepo(w: &World) -> Gathered {
        w.put(
            "package.json",
            "{\"name\":\"demo-app\",\"workspaces\":[\"apps/*\"]}\n",
        );
        let mut g = w.gathered(false);
        g.found = vec![
            workspace("apps/web", Some("next"), "nextjs-app"),
            workspace("apps/api", None, "node-api"),
        ];
        g
    }

    /// The `monorepo` block of the written config, as text.
    fn workspaces_of(w: &World) -> String {
        let config = w.config();
        let start = config.find("\"monorepo\"").expect("monorepo block");
        config[start..].to_owned()
    }

    // Covers: R1
    #[test]
    fn a_monorepo_offers_its_workspaces_and_takes_the_suggested_presets() {
        let w = World::new();
        let g = monorepo(&w);
        // accept; add all; use suggested; plugins none; preview ok; project prompts: skip.
        let mut ask = Scripted::new(vec![picked(true), picked(true), picked(true)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS, "{out}");
        for line in [
            "Workspaces detectados en el monorepo:",
            "  · apps/web [next] → nextjs-app",
            "  · apps/api → node-api",
        ] {
            assert!(out.contains(line), "{line}: {out}");
        }
        for question in [
            "¿Agregar 2 workspace(s) a monorepo.workspaces[]?",
            "¿Usar el preset sugerido en cada workspace?",
        ] {
            assert!(ask.asked.iter().any(|m| m == question), "{:?}", ask.asked);
        }
        assert_eq!(ask.confirm_defaults, [true, true, true]);
        let block = workspaces_of(&w);
        assert!(block.contains("\"path\": \"apps/web\""), "{block}");
        assert!(block.contains("\"preset\": \"nextjs-app\""), "{block}");
        assert!(block.contains("\"preset\": \"node-api\""), "{block}");
    }

    // Covers: R1
    #[test]
    fn declining_or_cancelling_the_monorepo_questions_keeps_the_block_empty_and_the_wizard_going() {
        type Confirms = Vec<Result<Answer<bool>, ()>>;
        let answers: Vec<(&str, Confirms)> = vec![
            ("no", vec![picked(true), picked(false)]),
            ("cancel add all", vec![picked(true), Ok(Answer::Cancelled)]),
            (
                "cancel use suggested",
                vec![picked(true), picked(true), Ok(Answer::Cancelled)],
            ),
        ];
        for (what, confirms) in answers {
            let w = World::new();
            let g = monorepo(&w);
            let mut ask = Scripted::new(confirms)
                .with_multis(vec![picked(Vec::new())])
                .with_selects(vec![picked(0), picked(1)]);
            let (code, out) = run(&g, &mut ask);
            assert_eq!(code, ExitCode::SUCCESS, "{what}: {out}");
            let block = workspaces_of(&w);
            assert!(block.contains("\"workspaces\": []"), "{what}: {block}");
        }
    }

    // Covers: R1
    #[test]
    fn a_preset_is_asked_per_workspace_and_a_cancel_or_blank_keeps_the_suggested_one() {
        let w = World::new();
        let g = monorepo(&w);
        let mut ask = Scripted::new(vec![picked(true), picked(true), picked(false)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)])
            .with_texts(vec![
                picked("  my-preset  ".to_owned()),
                Ok(Answer::Cancelled),
            ]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS, "{out}");
        assert!(
            ask.asked.contains(&"Preset para apps/web".to_owned()),
            "{:?}",
            ask.asked
        );
        let block = workspaces_of(&w);
        assert!(block.contains("\"preset\": \"my-preset\""), "{block}");
        assert!(block.contains("\"preset\": \"node-api\""), "{block}");
    }

    // Covers: R1
    #[test]
    fn a_monorepo_without_workspaces_says_so_and_asks_nothing() {
        let w = World::new();
        let mut g = monorepo(&w);
        g.found = Vec::new();
        let mut ask = Scripted::new(vec![picked(true)])
            .with_multis(vec![picked(Vec::new())])
            .with_selects(vec![picked(0), picked(1)]);
        let (code, out) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS, "{out}");
        assert!(out.contains("no se encontraron workspaces"), "{out}");
        assert_eq!(ask.confirm_defaults, [true]);
    }

    // Covers: R7
    #[test]
    fn a_render_that_fails_after_the_write_logs_the_error_and_the_run_goes_on() {
        let mut buffer: Vec<u8> = Vec::new();
        {
            let mut sink = Sink::new(&mut buffer, false, 80);
            report_render(&mut sink, Err("disk is full".to_owned()), "/repo");
        }
        let out = String::from_utf8(buffer).expect("utf-8");
        assert!(out.contains("disk is full"), "{out}");
        assert!(out.contains('■'), "an error line: {out}");
    }

    // Covers: R1
    // Divergence: init-wizard-no-tty
    #[test]
    fn without_a_terminal_the_wizard_fails_naming_yes() {
        let w = World::new();
        let g = w.gathered(false);
        let (code, out) = run(&g, &mut Scripted::new(Vec::new()));
        assert_eq!(code, ExitCode::FAILURE);
        assert!(out.contains("--yes"), "{out}");
        assert!(!w.has_config());
    }

    /// Answers every question with its default, replaces on the adoption question and cancels
    /// at the `cancel_at`-th question (`usize::MAX`: never).
    struct Auto {
        cancel_at: usize,
        calls: usize,
        asked: Vec<String>,
    }

    impl Auto {
        fn next<T>(&mut self, message: &str, value: T) -> Result<Answer<T>, PromptError> {
            self.asked.push(message.to_owned());
            self.calls += 1;
            if self.calls - 1 == self.cancel_at {
                Ok(Answer::Cancelled)
            } else {
                Ok(Answer::Picked(value))
            }
        }
    }

    impl Ask for Auto {
        fn confirm(&mut self, message: &str, default: bool) -> Result<Answer<bool>, PromptError> {
            let value = default || message.contains("migrations");
            self.next(message, value)
        }

        fn select(
            &mut self,
            message: &str,
            _labels: &[&str],
            default: usize,
        ) -> Result<Answer<usize>, PromptError> {
            self.next(message, default)
        }

        fn select_hinted(
            &mut self,
            message: &str,
            _options: &[Opt<'_>],
            _default: usize,
        ) -> Result<Answer<usize>, PromptError> {
            self.next(message, 1)
        }

        fn text(&mut self, spec: &TextSpec<'_>) -> Result<Answer<String>, PromptError> {
            self.next(spec.message, spec.default.to_owned())
        }

        fn multiselect(
            &mut self,
            message: &str,
            _options: &[Opt<'_>],
            initial: &[&str],
            _required: bool,
        ) -> Result<Answer<Vec<String>>, PromptError> {
            self.next(message, initial.iter().map(|v| (*v).to_owned()).collect())
        }
    }

    fn foreign_repo(w: &World) {
        w.put("CLAUDE.md", "# mine\n");
        w.put(".claude/agents/mine.md", "my agent\n");
        w.put("specs/one/spec.md", "spec\n");
    }

    fn snapshots(w: &World) -> Vec<PathBuf> {
        let root = w.home.join(".navori").join("migrations");
        let Ok(stamps) = fs::read_dir(&root) else {
            return Vec::new();
        };
        stamps
            .filter_map(Result::ok)
            .flat_map(|stamp| fs::read_dir(stamp.path()).into_iter().flatten())
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect()
    }

    // Covers: R7. The originals are the user's own harness: a cancel at ANY question after the
    // backup leaves them in place, with the backup beside them and no config.
    #[test]
    fn replace_removes_the_originals_only_after_the_config_is_written() {
        let mut cancelled_after_backup = 0;
        for cancel_at in 0.. {
            let w = World::new();
            foreign_repo(&w);
            let g = w.gathered(false);
            let mut ask = Auto {
                cancel_at,
                calls: 0,
                asked: Vec::new(),
            };
            let (code, _) = run(&g, &mut ask);
            assert_eq!(code, ExitCode::SUCCESS);
            if ask.calls <= cancel_at {
                // The run completed without reaching the cancel: the replace went through.
                assert!(w.has_config());
                assert!(
                    !w.repo.join("CLAUDE.md").exists(),
                    "the original was removed"
                );
                assert!(!w.repo.join(".claude").exists());
                assert!(!w.repo.join("specs").exists());
                let backups = snapshots(&w);
                assert_eq!(backups.len(), 1, "{backups:?}");
                assert!(backups[0].join("CLAUDE.md").is_file());
                assert!(backups[0].join(".claude/agents/mine.md").is_file());
                assert!(backups[0].join("specs/one/spec.md").is_file());
                assert!(backups[0].ends_with("demo-app"));
                break;
            }
            // Cancelled at question `cancel_at`.
            assert!(!w.has_config(), "cancel at {cancel_at}");
            assert!(w.repo.join("CLAUDE.md").is_file(), "cancel at {cancel_at}");
            assert!(
                w.repo.join(".claude/agents/mine.md").is_file(),
                "cancel at {cancel_at}"
            );
            assert!(w.repo.join("specs/one/spec.md").is_file());
            let replaced = ask.asked.iter().any(|m| m.contains("migrations")) && ask.calls > 2;
            if replaced {
                cancelled_after_backup += 1;
                assert_eq!(snapshots(&w).len(), 1, "cancel at {cancel_at}: backup kept");
            }
        }
        assert!(
            cancelled_after_backup >= 3,
            "the cancels after the backup were exercised: {cancelled_after_backup}"
        );
    }

    // Covers: R7. A link in the repo is unlinked, never followed: its target survives.
    #[cfg(unix)]
    #[test]
    fn replace_unlinks_a_symlink_and_leaves_its_target() {
        let w = World::new();
        foreign_repo(&w);
        let outside = w.root.join("outside");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("keep.md"), "keep\n").expect("keep");
        fs::remove_file(w.repo.join("CLAUDE.md")).expect("rm");
        std::os::unix::fs::symlink(&outside, w.repo.join("progress")).expect("link");
        let g = w.gathered(false);
        let mut ask = Auto {
            cancel_at: usize::MAX,
            calls: 0,
            asked: Vec::new(),
        };
        let (code, _) = run(&g, &mut ask);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!w.repo.join("progress").exists(), "the link is gone");
        assert!(outside.join("keep.md").is_file(), "its target is not");
        let backups = snapshots(&w);
        assert!(
            !backups[0].join("progress").exists(),
            "a link is skipped by the snapshot, never copied"
        );
    }

    // Covers: R2
    #[test]
    fn project_prompts_validate_numbers_and_map_each_type() {
        let mut ask = Scripted::new(vec![picked(true)]).with_texts(vec![
            picked("abc".to_owned()),
            picked(" 12 ".to_owned()),
            picked("  a, b ,, c ".to_owned()),
            picked("   ".to_owned()),
        ]);
        let prompt = |kind: Kind, optional: bool| LoadedPrompt {
            key: "project.x".to_owned(),
            phase: None,
            question: prompts::Bilingual {
                es: "pregunta".to_owned(),
                en: "question".to_owned(),
            },
            kind,
            options: Vec::new(),
            placeholder: Some("ph".to_owned()),
            optional,
        };
        let number = ask_project_prompt(&mut ask, &prompt(Kind::Number, false), Lang::Es, None)
            .ok()
            .flatten();
        assert_eq!(number, Some(Some(JsValue::Number(12.0))));
        assert_eq!(ask.rejected, [NUMBER_ERROR]);
        let list = ask_project_prompt(&mut ask, &prompt(Kind::StringList, true), Lang::Es, None)
            .ok()
            .flatten();
        assert_eq!(
            list,
            Some(Some(JsValue::Array(vec![
                JsValue::string("a"),
                JsValue::string("b"),
                JsValue::string("c")
            ])))
        );
        let blank = ask_project_prompt(&mut ask, &prompt(Kind::String, true), Lang::Es, None)
            .ok()
            .flatten();
        assert_eq!(blank, Some(None), "a blank answer leaves the key unset");
        assert_eq!(ask.text_specs[0], ("ph".to_owned(), String::new()));
        assert!(ask.asked[0].contains("pregunta"));
        assert!(
            ask.asked[1].contains("opcional"),
            "an optional prompt says so: {:?}",
            ask.asked
        );
    }
}
