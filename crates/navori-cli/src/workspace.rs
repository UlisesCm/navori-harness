//! `navori workspace init | ls | add-repo | link` (and the group around them), ported from
//! `commands/workspace.ts` of the pinned TS. `render` is a named missing arm
//! ([`render_arm_missing`]) that the phase wiring `workspace render` fills.
//!
//! The group answers every argv itself, as citty does ([`citty_args`]): an unknown or missing
//! subcommand prints the group's usage and exits 1, `-h` and `--help` anywhere print the usage of
//! the command they follow and exit 0, undeclared flags are ignored. Texts live here, not in
//! `i18n.rs`; the commands of the machine-local registry speak the default language (Spanish)
//! and only `link` follows the repo's `config.language`, as the TS does.
//!
//! Declared differences from the pinned TS (each one is a line in the divergences registry when
//! the group is wired):
//! - a stack trace becomes one line (`D1`): corrupt manifest, expired lock, invalid name;
//! - names are validated before any directory is created (`D2`);
//! - `init` without a terminal and without `--yes` exits 1 naming `--yes` (`D3`);
//! - `init` does not recommend `workspace show` nor prints the tickets directory (`D7`);
//! - no `HOME`: a native error (`D9`);
//! - `init` refuses a name whose old-format `<name>.json` exists, instead of hiding it;
//! - unknown keys of `workspace.json` are kept ([`navori_core::workspace::manifest`]);
//! - `init` and `add-repo` take the lock `link` takes (`.<name>.lock`), compatible on disk;
//! - `link` with a BOM config that must be rewritten fails before writing anything;
//! - every `Stop::Delegate` of the registry readers is a native error.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use navori_core::backup::{BackupStore, backup_root};
use navori_core::config;
use navori_core::fs::{Fs, RealFs, write_file_atomic};
use navori_core::js_json::{self, JsObject, JsValue};
use navori_core::lockfile::{LockError, LockOptions, with_file_lock};
use navori_core::manifest::{Command as ManifestCommand, Manifest as NativeManifest};
use navori_core::posix::js_trim;
use navori_core::render::context::Lang;
use navori_core::workspace::manifest::{self, Manifest, Repo};
use navori_core::workspace::registry::{self, Stop, kebab};
use navori_core::workspace::repo_registry::RepoRegistry;

use crate::cause::CauseId;
use crate::citty_args::{self, Arg, Command, Parsed, Resolved, Target, Value};
use crate::clack::{self, Clack, Symbol, brand, paint, sgr};
use crate::help::citty_no_color;
use crate::native_io::{Output, member};
use crate::prompt::{self, Answer, Ask, PromptError, Terminal, TextSpec};
use crate::render_all::{self, Batch, Level, RepoTarget, RowStyle};
use crate::{NativeCall, Outcome};

// ---------------------------------------------------------------------------------------------
// The command tree, as `commands/workspace.ts` declares it (without the retired leaves).

const INIT_ARGS: &[Arg] = &[
    Arg::positional("name", "Workspace name (kebab-case)"),
    Arg::string("description", "Workspace description"),
    Arg::boolean("yes", "Accept defaults without prompting"),
];
const LS_ARGS: &[Arg] = &[Arg::boolean("json", "Output as JSON")];
const LINK_ARGS: &[Arg] = &[
    Arg::positional(
        "name",
        "Workspace name (default: 'workspace' from navori.config.json)",
    )
    .optional(),
    Arg::string("cwd", "Directory (default: cwd)"),
];
const ADD_REPO_ARGS: &[Arg] = &[
    Arg::positional("workspace", "Workspace name"),
    Arg::string("name", "Repo name (kebab-case)").required(),
    Arg::string("path", "Absolute path to the repo").required(),
    Arg::string("stack", "Stack tag (optional)"),
    Arg::string("description", "Repo description (optional)"),
];
const RENDER_ARGS: &[Arg] = &[
    Arg::positional("name", "Workspace name"),
    Arg::boolean(
        "apply",
        "Write changes to disk. Without it, every repo is previewed (no files touched).",
    ),
    Arg::boolean(
        "force",
        "Regenerate settings.json even if corrupted or missing the $navori marker.",
    ),
    Arg::boolean(
        "verbose",
        "List each changed managed block per repo, not just the counts.",
    ),
];

const fn leaf(name: &'static str, description: &'static str, args: &'static [Arg]) -> Command {
    Command {
        name,
        description,
        version: None,
        args,
        subs: &[],
    }
}

/// The `workspace` group.
pub const GROUP: Command = Command {
    name: "workspace",
    description: "Manage navori workspaces (cross-repo config)",
    version: None,
    args: &[],
    subs: &[
        leaf(
            "init",
            "Create a new workspace at ~/.navori/workspaces/<name>.json",
            INIT_ARGS,
        ),
        leaf("ls", "List all known workspaces", LS_ARGS),
        leaf(
            "link",
            "Register the current repo in a workspace's machine-local registry (creates the workspace if missing)",
            LINK_ARGS,
        ),
        leaf(
            "add-repo",
            "Register a repo inside a workspace",
            ADD_REPO_ARGS,
        ),
        leaf(
            "render",
            "Render every repo registered in a workspace",
            RENDER_ARGS,
        ),
    ],
};

/// The root the group hangs from: it supplies `navori` and the version of the group's usage.
const ROOT: Command = Command {
    name: "navori",
    description: "Multi-agent harness + SDD scaffolder",
    version: Some(navori_core::VERSION),
    args: &[],
    subs: &[GROUP],
};

// ---------------------------------------------------------------------------------------------
// Texts.

/// The commands of the machine-local registry speak the default language.
mod text {
    use super::Lang;

    pub fn invalid_name(name: &str) -> String {
        format!("El nombre del workspace debe estar en kebab-case: {name}")
    }
    pub fn invalid_repo_name(name: &str) -> String {
        format!("El nombre del repo debe estar en kebab-case: {name}")
    }
    pub fn already_exists_at(name: &str, path: &str) -> String {
        format!("El workspace '{name}' ya existe en {path}")
    }
    pub fn legacy_exists(name: &str, legacy: &str) -> String {
        format!(
            "El workspace '{name}' ya existe en el formato anterior ({legacy}). Corre 'navori workspace ls' para migrarlo."
        )
    }
    pub const DESCRIPTION_PROMPT: &str = "Descripción del workspace (opcional)";
    pub const DESCRIPTION_PLACEHOLDER: &str = "ej. Plataforma Bonum — multi-repo";
    pub const CANCELLED: &str = "Cancelado";
    pub fn wrote(path: &str) -> String {
        format!("Escribí {path}")
    }
    pub fn init_hint(name: &str) -> String {
        format!("Agrégalo a un repo con 'navori init --workspace {name}'.")
    }
    pub const NONE_FOUND: &str =
        "No encontré workspaces. Crea uno con 'navori workspace init <name>'.";
    pub const DONE: &str = "Listo";
    pub fn repo_count(count: usize) -> String {
        format!("{count} repo{}", if count == 1 { "" } else { "s" })
    }
    pub const INVALID_MANIFEST: &str = "(manifest inválido)";
    pub fn workspace_count(count: usize) -> String {
        format!("{count} workspace{}", if count == 1 { "" } else { "s" })
    }
    pub fn not_found(name: &str) -> String {
        format!("Workspace '{name}' no encontrado")
    }
    pub fn repo_already_registered(repo: &str, workspace: &str) -> String {
        format!("El repo '{repo}' ya está registrado en el workspace '{workspace}'")
    }
    pub fn existing_directory_hint(message: &str) -> String {
        format!("{message}. Pasa un directorio existente (absoluto o relativo al cwd).")
    }
    pub fn registered_repo(repo: &str, path: &str) -> String {
        format!("Registré '{repo}' ({path})")
    }
    pub fn bad_manifest(name: &str, path: &str, why: &str) -> String {
        format!(
            "El manifest del workspace '{name}' no es válido ({path}): {why}. Corrígelo a mano o muévelo fuera de ~/.navori/workspaces/."
        )
    }
    pub fn lock_busy(path: &str) -> String {
        format!(
            "No pude tomar el candado {path}: otro navori lo tiene. Si no corre ninguno, bórralo y reintenta."
        )
    }
    pub fn lock_failed(path: &str, why: &str) -> String {
        format!("No pude crear el candado {path}: {why}")
    }
    pub fn registry_unavailable(why: &str) -> String {
        format!("No puedo leer los workspaces de esta máquina: {why}")
    }
    pub fn io_failed(what: &str, why: &str) -> String {
        format!("{what}: {why}")
    }
    pub fn flag_negated(flag: &str) -> String {
        format!("--{flag} necesita un valor; --no-{flag} no es válido")
    }
    pub fn no_config(path: &str) -> String {
        format!("No hay navori.config.json en {path}. Corre 'navori init' primero.")
    }
    pub const NO_REPOS: &str =
        "No hay repos registrados. Agrega uno con 'navori workspace add-repo'.";
    pub const DONE_WITH_ERRORS: &str = "Listo con errores";
    pub const PREVIEW: &str = "Preview";

    /// `link` texts: the repo's `config.language`.
    pub struct Link(pub Lang);

    impl Link {
        fn es(&self) -> bool {
            self.0 == Lang::Es
        }
        pub fn invalid_name(&self, name: &str) -> String {
            if self.es() {
                format!("El nombre del workspace debe estar en kebab-case: {name}")
            } else {
                format!("Workspace name must be kebab-case: {name}")
            }
        }
        pub fn no_name(&self) -> &'static str {
            if self.es() {
                "Este repo no tiene 'workspace' en navori.config.json. Pasa el nombre: 'navori workspace link <name>'."
            } else {
                "This repo has no 'workspace' in navori.config.json. Pass the name: 'navori workspace link <name>'."
            }
        }
        pub fn created(&self, name: &str) -> String {
            if self.es() {
                format!(
                    "El workspace '{name}' no existía en esta máquina — lo creé en ~/.navori/workspaces/{name}/."
                )
            } else {
                format!(
                    "Workspace '{name}' did not exist on this machine — created it at ~/.navori/workspaces/{name}/."
                )
            }
        }
        pub fn added(&self, repo: &str, ws: &str) -> String {
            if self.es() {
                format!("Registré '{repo}' en el workspace '{ws}'.")
            } else {
                format!("Registered '{repo}' in workspace '{ws}'.")
            }
        }
        pub fn updated_path(&self, repo: &str, from: &str, to: &str) -> String {
            if self.es() {
                format!(
                    "Actualicé la ruta de '{repo}': {from} → {to} (la anterior era de otra máquina o quedó vieja)."
                )
            } else {
                format!(
                    "Updated path for '{repo}': {from} → {to} (the previous one belonged to another machine or went stale)."
                )
            }
        }
        pub fn unchanged(&self, repo: &str, ws: &str) -> String {
            if self.es() {
                format!("'{repo}' ya estaba registrado en '{ws}' con esta ruta — nada que hacer.")
            } else {
                format!("'{repo}' was already registered in '{ws}' with this path — nothing to do.")
            }
        }
        pub fn config_set(&self, name: &str) -> String {
            if self.es() {
                format!("workspace → '{name}' guardado en navori.config.json")
            } else {
                format!("workspace → '{name}' saved to navori.config.json")
            }
        }
        pub fn config_mismatch(&self, config_ws: &str, name: &str) -> String {
            if self.es() {
                format!(
                    "El config apunta al workspace '{config_ws}' pero vinculaste '{name}'. Si el cambio es permanente corre 'navori configure workspace {name}'."
                )
            } else {
                format!(
                    "The config points at workspace '{config_ws}' but you linked '{name}'. If the change is permanent, run 'navori configure workspace {name}'."
                )
            }
        }
        pub fn config_unwritable(&self, path: &str, why: &str) -> String {
            if self.es() {
                format!(
                    "No puedo guardar 'workspace' en {path} ({why}). No registré nada; quita el BOM o arregla el archivo y reintenta."
                )
            } else {
                format!(
                    "Cannot save 'workspace' in {path} ({why}). Nothing was registered; remove the BOM or fix the file and retry."
                )
            }
        }
        pub fn config_invalid(&self, path: &str, why: &str) -> String {
            if self.es() {
                format!(
                    "{path} no es válido ({why}). Corre 'navori doctor' en este repo para el detalle."
                )
            } else {
                format!(
                    "{path} is not valid ({why}). Run 'navori doctor' in this repo for the detail."
                )
            }
        }
        pub fn done(&self) -> &'static str {
            if self.es() { "Listo" } else { "Done" }
        }
        pub fn lock_busy(&self, path: &str) -> String {
            if self.es() {
                lock_busy(path)
            } else {
                format!(
                    "Could not take the lock {path}: another navori holds it. If none is running, delete it and retry."
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Context and entry points.

/// What a run reads from the machine, injected so a test runs against a temporary `HOME`.
pub(crate) struct Ctx<'a> {
    /// `$HOME` as the process has it; `None` when unset.
    pub(crate) home: Option<OsString>,
    /// `process.cwd()`.
    pub(crate) cwd: String,
    /// Whether stdout takes color.
    pub(crate) color: bool,
    /// Whether citty paints its usage.
    pub(crate) usage_color: bool,
    /// Wait and stale budget of the registry lock.
    pub(crate) lock: LockOptions,
    /// Prints what the run holds before a question is drawn.
    pub(crate) flush: fn(&mut Output),
    /// The questions.
    pub(crate) ask: &'a mut dyn Ask,
    /// The writes.
    pub(crate) fs: &'a mut dyn Fs,
    /// The process environment: the locale the machine registry sorts by when `render` refreshes
    /// a repo name.
    pub(crate) env: Vec<(OsString, OsString)>,
    /// Where `render --apply` snapshots a repo before writing it (`backup_root()`).
    pub(crate) backups: Result<PathBuf, String>,
    /// The manifest entry of `render`: its `when.engines` bound what `workspace render` plans.
    pub(crate) render: &'a ManifestCommand,
}

/// The manifest rows of the group (`workspace` and its five leaves) exist for the inventory
/// (`cutover:check`, the oracle), not for dispatch: the whole group is answered before the
/// manifest by [`answer`], so nothing under `workspace` can reach the TS. A row that were ever
/// selected stops as unmodeled before any output.
#[must_use]
pub fn run_listed(_call: &NativeCall<'_>) -> Outcome {
    Outcome::Unmodeled(CauseId::WorkspaceGroup)
}

/// `navori workspace …`: every argv of the group, answered natively. The retired subcommands are
/// caught earlier ([`crate::retired`]).
#[must_use]
pub fn answer(args: &[OsString]) -> ExitCode {
    let argv: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let home = std::env::var_os("HOME");
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok());
    let Some(cwd) = cwd else {
        return fail_output("No puedo leer el directorio actual.").emit();
    };
    let Ok(shipped) = NativeManifest::embedded() else {
        return fail_output("No puedo leer el manifest de comandos nativos de navori.").emit();
    };
    let Some(render) = shipped.select(&["render".to_owned()], &BTreeSet::new()) else {
        return fail_output("El manifest de comandos nativos no declara 'render'.").emit();
    };
    let mut ask = Terminal;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    // Everything `ctx.fs` writes lives under the workspace registry: a store of its own.
    let Ok(mut fs) = registry::store_fs(&env) else {
        return fail_output("No puedo preparar el registro de workspaces.").emit();
    };
    let mut ctx = Ctx {
        env,
        backups: backup_root(),
        render,
        home,
        cwd,
        color: clack::stdout_colors(),
        usage_color: !citty_no_color(),
        lock: LockOptions::default(),
        flush: prompt::flush,
        ask: &mut ask,
        fs: &mut fs,
    };
    run_argv(&mut ctx, &argv).emit()
}

fn fail_output(message: &str) -> Output {
    Output {
        stderr: format!("{message}\n"),
        code: 1,
        ..Output::default()
    }
}

pub(crate) fn usage_output(target: Target<'_>, color: bool, error: Option<String>) -> Output {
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

/// Runs the argv (everything after the program name) through the tree and the command it selects.
pub(crate) fn run_argv(ctx: &mut Ctx<'_>, argv: &[String]) -> Output {
    match citty_args::run_main(&ROOT, argv, ctx.usage_color) {
        Resolved::Help(target) => usage_output(target, ctx.usage_color, None),
        Resolved::Fail { target, message } => usage_output(target, ctx.usage_color, Some(message)),
        Resolved::Run { cmd, args, .. } => {
            let mut clack = Clack::default();
            let result = match cmd.name {
                "init" => init(ctx, &args, &mut clack),
                "ls" => ls(ctx, &args, &mut clack),
                "add-repo" => add_repo(ctx, &args, &mut clack),
                "link" => link(ctx, &args, &mut clack),
                _ => render(ctx, &args, &mut clack),
            };
            finish(ctx, clack, result)
        }
    }
}

fn finish(ctx: &Ctx<'_>, clack: Clack, result: Result<(), String>) -> Output {
    let mut out = clack.out;
    out.stdout = paint(&out.stdout, ctx.color);
    if let Err(message) = result {
        out.stderr.push_str(&message);
        out.stderr.push('\n');
        out.code = 1;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Shared pieces.

fn accent(ctx: &Ctx<'_>, text: &str) -> String {
    sgr(ctx.color, "36", "39", text)
}

fn dim(ctx: &Ctx<'_>, text: &str) -> String {
    sgr(ctx.color, "2", "22", text)
}

fn env_of(ctx: &Ctx<'_>) -> Vec<(OsString, OsString)> {
    ctx.home
        .iter()
        .map(|home| (OsString::from("HOME"), home.clone()))
        .collect()
}

fn stop_message(stop: Stop) -> String {
    match stop {
        Stop::Throw => {
            text::registry_unavailable("la operación falló o HOME no es una ruta absoluta")
        }
        Stop::Delegate(reason) => text::registry_unavailable(reason),
    }
}

/// `workspacesRoot()`.
fn workspaces_root(ctx: &Ctx<'_>) -> Result<PathBuf, String> {
    registry::root(&env_of(ctx)).map_err(stop_message)
}

fn path_text(path: &Path) -> String {
    navori_core::platform::paths::to_key(path)
}

/// What a string flag holds: `--no-x` makes it a boolean the pin crashes on.
fn string_flag(args: &Parsed, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(Value::Bool(_)) => Err(text::flag_negated(key)),
        None => Ok(None),
    }
}

/// `existsSync` + `realpathSync`: `resolveRepoPath(input)`.
fn resolve_repo_path(cwd: &str, input: &str) -> Result<String, String> {
    let absolute = registry::resolve(cwd, input);
    if !Path::new(&absolute).exists() {
        return Err(text::existing_directory_hint(&format!(
            "Repo path does not exist: {absolute}"
        )));
    }
    registry::canonical(cwd, &absolute).map_err(stop_message)
}

enum Locked<T> {
    Done(T),
    Busy(String),
    Failed(String, String),
}

/// Runs `body` under `<root>/.<name>.lock`, creating the root first.
fn with_registry_lock<T>(
    ctx: &mut Ctx<'_>,
    root: &Path,
    name: &str,
    body: impl FnOnce(&mut dyn Fs) -> T,
) -> Result<Locked<T>, String> {
    ctx.fs
        .mkdir_all(root)
        .map_err(|e| text::io_failed(&path_text(root), &e.to_string()))?;
    let lock_path = root.join(format!(".{name}.lock"));
    let options = ctx.lock;
    let fs = &mut *ctx.fs;
    Ok(match with_file_lock(&lock_path, options, || body(fs)) {
        Ok(value) => Locked::Done(value),
        Err(LockError::Timeout) => Locked::Busy(path_text(&lock_path)),
        Err(LockError::Io(e)) => Locked::Failed(path_text(&lock_path), e.to_string()),
    })
}

fn lock_error<T>(locked: Locked<T>, busy: impl Fn(&str) -> String) -> Result<T, String> {
    match locked {
        Locked::Done(value) => Ok(value),
        Locked::Busy(path) => Err(busy(&path)),
        Locked::Failed(path, why) => Err(text::lock_failed(&path, &why)),
    }
}

fn write_manifest(fs: &mut dyn Fs, root: &Path, manifest: &Manifest) -> Result<PathBuf, String> {
    manifest::write(fs, root, manifest).map_err(|e| {
        text::io_failed(
            &path_text(&root.join(&manifest.name).join(manifest::MANIFEST_NAME)),
            &e.to_string(),
        )
    })
}

// ---------------------------------------------------------------------------------------------
// init

fn init(ctx: &mut Ctx<'_>, args: &Parsed, clack: &mut Clack) -> Result<(), String> {
    let name = args.text("name").unwrap_or_default().to_owned();
    if !kebab(&name) {
        return Err(text::invalid_name(&name));
    }
    let root = workspaces_root(ctx)?;
    let path = root.join(&name).join(manifest::MANIFEST_NAME);
    if path.exists() {
        return Err(text::already_exists_at(&name, &path_text(&path)));
    }
    let legacy = root.join(format!("{name}.json"));
    if legacy.exists() {
        return Err(text::legacy_exists(&name, &path_text(&legacy)));
    }

    clack.intro(&brand(
        ctx.color,
        &format!("workspace init {}", accent(ctx, &name)),
    ));

    let mut description = args.text("description").unwrap_or_default().to_owned();
    if !args.flag("yes") && description.is_empty() {
        (ctx.flush)(&mut clack.out);
        let spec = TextSpec {
            message: text::DESCRIPTION_PROMPT,
            placeholder: text::DESCRIPTION_PLACEHOLDER,
            default: "",
            validate: None,
        };
        match ctx.ask.text(&spec) {
            Ok(Answer::Picked(value)) => description = js_trim(&value).to_owned(),
            Ok(Answer::Cancelled) => {
                clack.abort(text::CANCELLED);
                return Ok(());
            }
            Err(PromptError::NotInteractive) => {
                clack.cancel(&prompt::not_interactive_message("--yes"));
                return Ok(());
            }
            Err(PromptError::Io(error)) => {
                clack.out.stderr = prompt::failed_message(&error);
                clack.out.code = 1;
                return Ok(());
            }
        }
    }

    let mut workspace = Manifest::new(&name);
    if !description.is_empty() {
        workspace.description = Some(description);
    }
    // The prompt may have taken minutes: look again under the lock, then write.
    let locked = with_registry_lock(ctx, &root, &name, |fs| {
        if path.exists() {
            return Err(text::already_exists_at(&name, &path_text(&path)));
        }
        if legacy.exists() {
            return Err(text::legacy_exists(&name, &path_text(&legacy)));
        }
        write_manifest(fs, &root, &workspace)
    })?;
    let written = lock_error(locked, text::lock_busy)??;

    clack.log(Symbol::Success, &text::wrote(&path_text(&written)));
    clack.outro(&text::init_hint(&name));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// ls

fn ls(ctx: &mut Ctx<'_>, args: &Parsed, clack: &mut Clack) -> Result<(), String> {
    let env = env_of(ctx);
    registry::migrate_legacy_all(ctx.fs, &env).map_err(stop_message)?;
    let names = registry::list(&env).map_err(stop_message)?;
    if args.flag("json") {
        let list = JsValue::Array(names.iter().map(|n| JsValue::string(n)).collect());
        let mut text = list.stringify(Some(2)).unwrap_or_default();
        text.push('\n');
        clack.out.stdout.push_str(&text);
        return Ok(());
    }
    clack.intro(&brand(ctx.color, "workspace ls"));
    if names.is_empty() {
        clack.log(Symbol::Info, text::NONE_FOUND);
        clack.outro(&dim(ctx, text::DONE));
        return Ok(());
    }
    let root = workspaces_root(ctx)?;
    let mut lines = Vec::new();
    for name in &names {
        let path = root.join(name).join(manifest::MANIFEST_NAME);
        match manifest::read(&path) {
            Ok(ws) => {
                let description = ws
                    .description
                    .filter(|d| !d.is_empty())
                    .map_or(String::new(), |d| dim(ctx, &format!(" — {d}")));
                let repos = dim(ctx, &format!("({})", text::repo_count(ws.repos.len())));
                lines.push(format!(
                    "  {} {}{description}  {repos}",
                    sgr(ctx.color, "36", "39", "·"),
                    accent(ctx, name)
                ));
            }
            Err(_) => lines.push(format!(
                "  {} {name}  {}",
                sgr(ctx.color, "31", "39", "✗"),
                dim(ctx, text::INVALID_MANIFEST)
            )),
        }
    }
    clack.log(Symbol::Bar, &lines.join("\n"));
    clack.outro(&dim(ctx, &text::workspace_count(names.len())));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// add-repo

fn add_repo(ctx: &mut Ctx<'_>, args: &Parsed, clack: &mut Clack) -> Result<(), String> {
    let workspace = args.text("workspace").unwrap_or_default().to_owned();
    if !kebab(&workspace) {
        return Err(text::invalid_name(&workspace));
    }
    let repo_name = string_flag(args, "name")?.unwrap_or_default();
    let repo_path = string_flag(args, "path")?.unwrap_or_default();
    let stack = args
        .text("stack")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let description = args
        .text("description")
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let root = workspaces_root(ctx)?;
    if !root.exists() {
        return Err(text::not_found(&workspace));
    }
    let cwd = ctx.cwd.clone();
    let env = env_of(ctx);
    let locked = with_registry_lock(ctx, &root, &workspace, |fs| -> Result<PathBuf, String> {
        registry::migrate_legacy(fs, &env, &workspace).map_err(stop_message)?;
        let path = root.join(&workspace).join(manifest::MANIFEST_NAME);
        if !path.exists() {
            return Err(text::not_found(&workspace));
        }
        let mut ws = manifest::read(&path)
            .map_err(|e| text::bad_manifest(&workspace, &path_text(&path), &e.to_string()))?;
        if ws.repos.iter().any(|r| r.name == repo_name) {
            return Err(text::repo_already_registered(&repo_name, &ws.name));
        }
        let resolved = resolve_repo_path(&cwd, &repo_path)?;
        if !kebab(&repo_name) {
            return Err(text::invalid_repo_name(&repo_name));
        }
        let mut repo = Repo::new(&repo_name, &resolved);
        repo.stack = stack.clone();
        repo.description = description.clone();
        ws.repos.push(repo);
        write_manifest(fs, &root, &ws)
    })?;
    let written = lock_error(locked, text::lock_busy)??;

    clack.intro(&brand(
        ctx.color,
        &format!("workspace add-repo {}", accent(ctx, &workspace)),
    ));
    clack.log(
        Symbol::Success,
        &text::registered_repo(&accent(ctx, &repo_name), &dim(ctx, &path_text(&written))),
    );
    clack.outro(&dim(ctx, text::DONE));
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// render

/// `workspace render <name> [--apply] [--force] [--verbose]`: the repo loop of `render --all` over
/// the repos of one manifest. Only those three flags are read; `--dry-run`, `--json`, `--all`,
/// `--prune`, `--workspace` and `--cwd` do nothing here, as in the pin (`--apply --dry-run`
/// applies). Every repo is planned before the first write; a repo the native render cannot plan
/// is an error row, never a delegation. A missing path or an error row ends the run with exit 1.
fn render(ctx: &mut Ctx<'_>, args: &Parsed, clack: &mut Clack) -> Result<(), String> {
    let name = args.text("name").unwrap_or_default().to_owned();
    if !kebab(&name) {
        return Err(text::invalid_name(&name));
    }
    let preview = !args.flag("apply");
    let force = args.flag("force");
    let verbose = args.flag("verbose");

    let root = workspaces_root(ctx)?;
    let env = env_of(ctx);
    registry::migrate_legacy(ctx.fs, &env, &name).map_err(stop_message)?;
    let path = root.join(&name).join(manifest::MANIFEST_NAME);
    if !path.exists() {
        return Err(text::not_found(&name));
    }
    let ws = manifest::read(&path)
        .map_err(|e| text::bad_manifest(&name, &path_text(&path), &e.to_string()))?;

    clack.intro(&brand(
        ctx.color,
        &format!("workspace render {}", accent(ctx, &ws.name)),
    ));
    if ws.repos.is_empty() {
        clack.log(Symbol::Info, text::NO_REPOS);
        clack.outro(&dim(ctx, text::DONE));
        return Ok(());
    }

    let targets: Vec<RepoTarget> = ws
        .repos
        .iter()
        .map(|repo| RepoTarget {
            name: repo.name.clone(),
            path: repo.path.clone(),
        })
        .collect();
    let prepared = render_all::plan_all(&targets, ctx.render, force);
    let home = PathBuf::from(ctx.home.clone().unwrap_or_default());
    let batch = Batch {
        manifest_entry: ctx.render,
        preview,
        force,
        style: RowStyle::Workspace,
        registry: Some(RepoRegistry::new(&home, &ctx.env)),
    };
    // ONE store for the batch (#82).
    let mut backups = BackupStore::new(ctx.backups.clone(), std::process::id());
    let rows = render_all::render_rows(targets.iter().zip(&prepared), &batch, &mut backups);

    let report = render_all::report(&rows, preview, verbose);
    for (level, line) in &report.lines {
        let symbol = match level {
            Level::Message => Symbol::Bar,
            Level::Warn => Symbol::Warn,
        };
        clack.log(symbol, line);
    }
    let summary = dim(ctx, &report.summary);
    if report.sum.failed > 0 {
        clack.outro(&format!(
            "{} {summary}",
            sgr(ctx.color, "33", "39", text::DONE_WITH_ERRORS)
        ));
        clack.out.code = 1;
    } else if preview {
        clack.outro(&format!(
            "{} {summary}",
            sgr(ctx.color, "33", "39", text::PREVIEW)
        ));
    } else {
        clack.outro(&format!(
            "{} {summary}",
            sgr(ctx.color, "32", "39", text::DONE)
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// link

#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkAction {
    Added,
    UpdatedPath,
    Unchanged,
}

struct Linked {
    created: bool,
    action: LinkAction,
    previous: Option<String>,
}

fn link(ctx: &mut Ctx<'_>, args: &Parsed, clack: &mut Clack) -> Result<(), String> {
    let cwd_arg = string_flag(args, "cwd")?;
    let cwd = registry::resolve(&ctx.cwd, cwd_arg.as_deref().unwrap_or(&ctx.cwd));
    let config_path = Path::new(&cwd).join("navori.config.json");
    if !config_path.exists() {
        return Err(text::no_config(&path_text(&config_path)));
    }
    let bytes = std::fs::read(&config_path)
        .map_err(|e| text::io_failed(&path_text(&config_path), &e.to_string()))?;
    let config = config::read(&bytes).map_err(|why| {
        let reason = match why {
            config::Delegate::NotUtf8 => "no es UTF-8",
            config::Delegate::Json => "JSON inválido",
            config::Delegate::RetiredKeys => "usa claves retiradas",
            config::Delegate::Schema => "no cumple el esquema",
        };
        text::Link(Lang::Es).config_invalid(&path_text(&config_path), reason)
    })?;
    let tl = text::Link(config.lang());
    for warning in &config.warnings {
        clack.out.stderr.push_str(warning);
        clack.out.stderr.push('\n');
    }

    let non_empty = |key: &str| -> Option<String> {
        match member(Some(&config.data), key) {
            Some(JsValue::String(s)) => s.to_rust().filter(|s| !s.is_empty()),
            _ => None,
        }
    };
    let config_name = non_empty("name").unwrap_or_default();
    let config_workspace = non_empty("workspace");
    let explicit = args
        .text("name")
        .map(|n| js_trim(n).to_owned())
        .filter(|n| !n.is_empty());
    let Some(name) = explicit.clone().or_else(|| config_workspace.clone()) else {
        return Err(tl.no_name().to_owned());
    };
    if !kebab(&name) {
        return Err(tl.invalid_name(&name));
    }

    // The config is rewritten after the manifest: build its text first, so a config that cannot
    // be rewritten (a BOM the raw `JSON.parse` refuses, a schema failure) stops the run before
    // anything is registered.
    let config_text = if explicit.is_some() && config_workspace.is_none() {
        Some(config_with_workspace(&tl, &bytes, &config_path, &name)?)
    } else {
        None
    };

    clack.intro(&brand(
        ctx.color,
        &format!("workspace link {}", accent(ctx, &name)),
    ));

    let repo_path = resolve_repo_path(&cwd, &cwd)?;
    let root = workspaces_root(ctx)?;
    let env = env_of(ctx);
    let process_cwd = ctx.cwd.clone();
    let locked = with_registry_lock(ctx, &root, &name, |fs| -> Result<Linked, String> {
        registry::migrate_legacy(fs, &env, &name).map_err(stop_message)?;
        let path = root.join(&name).join(manifest::MANIFEST_NAME);
        let existing = if path.exists() {
            Some(
                manifest::read(&path)
                    .map_err(|e| text::bad_manifest(&name, &path_text(&path), &e.to_string()))?,
            )
        } else {
            None
        };
        let created = existing.is_none();
        let mut ws = existing.unwrap_or_else(|| Manifest::new(&name));
        let mut previous = None;
        let action = match ws.repos.iter().position(|r| r.name == config_name) {
            None => {
                ws.repos.push(Repo::new(&config_name, &repo_path));
                LinkAction::Added
            }
            Some(i) => {
                let known =
                    registry::canonical(&process_cwd, &ws.repos[i].path).map_err(stop_message)?;
                let ours = registry::canonical(&process_cwd, &repo_path).map_err(stop_message)?;
                if known == ours {
                    LinkAction::Unchanged
                } else {
                    previous = Some(std::mem::replace(&mut ws.repos[i].path, repo_path.clone()));
                    LinkAction::UpdatedPath
                }
            }
        };
        if created || action != LinkAction::Unchanged {
            write_manifest(fs, &root, &ws)?;
        }
        Ok(Linked {
            created,
            action,
            previous,
        })
    })?;
    let linked = lock_error(locked, |p| tl.lock_busy(p))??;

    if linked.created {
        clack.log(Symbol::Info, &tl.created(&name));
    }
    match linked.action {
        LinkAction::Added => clack.log(Symbol::Success, &tl.added(&config_name, &name)),
        LinkAction::UpdatedPath => clack.log(
            Symbol::Success,
            &tl.updated_path(
                &config_name,
                linked.previous.as_deref().unwrap_or("?"),
                &repo_path,
            ),
        ),
        LinkAction::Unchanged => clack.log(Symbol::Info, &tl.unchanged(&config_name, &name)),
    }

    if let Some(config_text) = config_text {
        // The repository's own config: a repository write, not a registry one.
        let mut repo_fs = RealFs::repo_at(Path::new(&cwd))
            .map_err(|e| text::io_failed(&path_text(&config_path), &e.to_string()))?;
        write_file_atomic(&mut repo_fs, &config_path, &config_text)
            .map_err(|e| text::io_failed(&path_text(&config_path), &e.message))?;
        clack.log(Symbol::Success, &tl.config_set(&name));
    } else if let (Some(_), Some(declared)) = (&explicit, &config_workspace)
        && declared != &name
    {
        clack.log(Symbol::Warn, &tl.config_mismatch(declared, &name));
    }
    clack.outro(&dim(ctx, tl.done()));
    Ok(())
}

/// The text `writeConfig` would produce for the raw config with `workspace` set and `$schema`
/// dropped: `JSON.parse` of the file as it is (a BOM fails here, as in the pin), then the schema.
fn config_with_workspace(
    tl: &text::Link,
    bytes: &[u8],
    path: &Path,
    name: &str,
) -> Result<String, String> {
    let shown = path_text(path);
    let raw =
        std::str::from_utf8(bytes).map_err(|e| tl.config_unwritable(&shown, &e.to_string()))?;
    let value =
        js_json::parse_checked(raw).map_err(|_| tl.config_unwritable(&shown, "JSON.parse"))?;
    let JsValue::Object(mut object) = value else {
        return Err(tl.config_unwritable(&shown, "not an object"));
    };
    object.insert("workspace", JsValue::string(name));
    let object: JsObject = {
        let mut kept = JsObject::new();
        for (key, value) in object.entries() {
            if !key.is("$schema") {
                kept.insert(key.clone(), value.clone());
            }
        }
        kept
    };
    config::write_config(&object).map_err(|_| tl.config_unwritable(&shown, "schema"))
}

#[cfg(test)]
mod tests;
