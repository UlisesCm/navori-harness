//! `navori dominio init|list|show|reindex|doctor`, native (spec 0060 T15, R73).
//!
//! The command layer of `commands/dominio.ts` over `navori_core::workspace`. The TS prints with
//! `@clack/prompts` and picocolors; Rust reproduces that output only where it has no color and no
//! terminal width to adapt to: stdout is not a TTY, no `FORCE_COLOR`, no `CI` without `NO_COLOR`,
//! and clack's Unicode symbols (`TERM` is not `linux`). A note whose text could wrap or whose width
//! Rust does not measure like `fast-string-width` delegates too. Everything else that only the TS
//! answers returns `None` before any output or write: a workspace name it rejects or a missing
//! workspace for `init`/`reindex` (both throw uncaught), a registry or entry Rust does not model.
//! `dominio inject` has its own row (spec 0059).

use crate::cause::CauseId;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use navori_core::fs::write_file_atomic;
use navori_core::process::Env;
use navori_core::render::context::Lang;
use navori_core::workspace::dominio::{self, Entry, Status};
use navori_core::workspace::dominio_store::{self, INDEX_NAME};
use navori_core::workspace::registry::{self, Stop};

use crate::clack::{sgr, terminal_columns};
use crate::help::{ArgDef, ArgKind, CommandDef, Paint, Parent, citty_no_color};
use crate::native_io::Output;
use crate::{NativeCall, Outcome};

const WORKSPACE: ArgDef = ArgDef {
    name: "workspace",
    kind: ArgKind::String,
    description: "Workspace name (default: from cwd)",
};

const fn leaf(name: &'static str, description: &'static str) -> CommandDef {
    CommandDef {
        name,
        description,
        args: &[WORKSPACE],
        sub_commands: &[],
    }
}

const INIT: CommandDef = leaf("init", "Create the Dominio store for a workspace");
const LIST: CommandDef = leaf("list", "List the Dominio entries of a workspace");
const REINDEX: CommandDef = leaf("reindex", "Rebuild DOMINIO.md from the entry files");
const DOCTOR: CommandDef = leaf("doctor", "Validate a workspace's Dominio (warnings only)");
pub(crate) const INJECT: CommandDef = CommandDef {
    name: "inject",
    description: "Emit the workspace Dominio index for the SessionStart hook",
    args: &[],
    sub_commands: &[],
};
const SHOW: CommandDef = CommandDef {
    name: "show",
    description: "Print a Dominio entry",
    args: &[
        ArgDef {
            name: "id",
            kind: ArgKind::Positional,
            description: "Entry id",
        },
        WORKSPACE,
    ],
    sub_commands: &[],
};

const DOMINIO: CommandDef = CommandDef {
    name: "dominio",
    description: "Manage the workspace knowledge base (canonical cross-repo facts)",
    args: &[],
    sub_commands: &[
        ("init", INIT.description),
        ("list", LIST.description),
        ("show", SHOW.description),
        ("reindex", REINDEX.description),
        (
            "inject",
            "Emit the workspace Dominio index for the SessionStart hook",
        ),
        ("doctor", DOCTOR.description),
    ],
};

/// Names `name in subCommands` finds on `Object.prototype`: citty would run them as commands.
const PROTOTYPE_KEYS: &[&str] = &[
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

const ROOT: Parent<'static> = Parent {
    name: "navori",
    version: Some(navori_core::VERSION),
};

pub(crate) const DOMINIO_PARENT: Parent<'static> = Parent {
    name: "dominio",
    version: None,
};

/// Which manifest entry selected the invocation: each row runs only its own subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Group,
    Init,
    List,
    Show,
    Reindex,
    Doctor,
}

/// `dominio` alone: usage, `--help` and unknown subcommands.
#[must_use]
pub fn run_group(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::Group), CauseId::DominioGroup)
}

/// `dominio init`.
#[must_use]
pub fn run_init(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::Init), CauseId::DominioInit)
}

/// `dominio list`.
#[must_use]
pub fn run_list(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::List), CauseId::DominioList)
}

/// `dominio show`.
#[must_use]
pub fn run_show(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::Show), CauseId::DominioShow)
}

/// `dominio reindex`.
#[must_use]
pub fn run_reindex(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::Reindex), CauseId::DominioReindex)
}

/// `dominio doctor`.
#[must_use]
pub fn run_doctor(call: &NativeCall<'_>) -> Outcome {
    outcome(run(call.args, Row::Doctor), CauseId::DominioDoctor)
}

fn outcome(code: Option<ExitCode>, id: CauseId) -> Outcome {
    code.map_or(Outcome::Unmodeled(id), Outcome::Exit)
}

fn run(args: &[OsString], row: Row) -> Option<ExitCode> {
    let argv: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (first, rest) = argv.split_first()?;
    if *first != "dominio" || rest.contains(&"--") {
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
        return Some(Output::usage(&DOMINIO, ROOT, error).emit());
    };
    let (def, leaf_row) = match rest[at] {
        "init" => (&INIT, Row::Init),
        "list" => (&LIST, Row::List),
        "show" => (&SHOW, Row::Show),
        "reindex" => (&REINDEX, Row::Reindex),
        "doctor" => (&DOCTOR, Row::Doctor),
        // citty looks the name up on a plain object: `valueOf` and friends are found and crash.
        name if row == Row::Group && PROTOTYPE_KEYS.contains(&name) => {
            return Some(
                Output {
                    stdout: String::new(),
                    stderr: "TypeError: Cannot convert undefined or null to object\n".to_owned(),
                    code: 1,
                }
                .emit(),
            );
        }
        // `inject` has its own manifest entry; its help reaches the group node when that entry
        // does not admit `--help`.
        "inject" if row == Row::Group && help => {
            return Some(Output::usage(&INJECT, DOMINIO_PARENT, None).emit());
        }
        name if row != Row::Group || DOMINIO.sub_commands.iter().any(|(sub, _)| *sub == name) => {
            return None;
        }
        name => {
            let error = (!help).then(|| {
                let paint = Paint {
                    color: !citty_no_color(),
                };
                format!("Unknown command {}", paint.cyan(name))
            });
            return Some(Output::usage(&DOMINIO, ROOT, error).emit());
        }
    };
    if leaf_row != row {
        return None;
    }
    if help {
        return Some(Output::usage(def, DOMINIO_PARENT, None).emit());
    }
    let (positional, workspace) = parse_leaf(&rest[at + 1..])?;
    if row == Row::Show && positional.is_none() {
        let error = "Missing required positional argument: ID".to_owned();
        return Some(Output::usage(def, DOMINIO_PARENT, Some(error)).emit());
    }
    // An odd `FORCE_COLOR` is the TS's; every other colour and glyph decision is modeled.
    let colors = Colors::from_env()?;
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut ui = Ui::new(colors);
    let result = command(row, &env, workspace, positional, &mut ui);
    let mut out = ui.out;
    match result {
        Ok(()) => {}
        // An uncaught throw of the TS: what it printed so far stays, its message goes to stderr.
        Err(Stop::Throw) => {
            out.stderr = match workspace {
                Some(name) if !kebab(name) => format!("Error: Invalid workspace name: {name}\n"),
                Some(name) => format!("Error: Workspace '{name}' not found\n"),
                None => "Error: the workspace could not be loaded\n".to_owned(),
            };
            out.code = 1;
        }
        Err(Stop::Delegate(_)) => return None,
    }
    Some(out.emit())
}

/// The colour and glyph decisions of the TS, which differ. `clack` draws its guides, glyphs, the
/// cancel text and the title reset through Node's `styleText` (`glyphs`): `FORCE_COLOR` decides when
/// set, else a terminal without `NO_COLOR` and `TERM=dumb`. The command's own styles use
/// picocolors (`styles`): off with `NO_COLOR`, on with `FORCE_COLOR`, `CI` or a terminal that is
/// not `dumb` (an empty value is off, as `!!env.X`). `unicode` is `isUnicodeSupported()`: off only
/// for `TERM=linux`, where clack falls back to ASCII guides. `None` for a `FORCE_COLOR` value Node
/// reads in a way not modeled.
#[derive(Clone, Copy)]
struct Colors {
    glyphs: bool,
    styles: bool,
    unicode: bool,
}

impl Colors {
    fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var_os(name).and_then(|v| v.into_string().ok());
        let truthy = |name: &str| var(name).is_some_and(|v| !v.is_empty());
        let tty = crate::clack::stdout_colors();
        let glyphs = match var("FORCE_COLOR").as_deref() {
            Some("" | "1" | "2" | "3" | "true") => true,
            Some("0" | "false") => false,
            Some(_) => return None,
            None => tty && !truthy("NO_COLOR"),
        };
        let styles = !truthy("NO_COLOR") && (truthy("FORCE_COLOR") || truthy("CI") || tty);
        let unicode = std::env::var_os("TERM").is_none_or(|t| t != "linux");
        Some(Self {
            glyphs,
            styles,
            unicode,
        })
    }
}

/// What the command prints through `@clack/prompts`, with the colours and glyph set of [`Colors`].
struct Ui {
    out: Output,
    colors: Colors,
    columns: usize,
}

impl Ui {
    fn new(colors: Colors) -> Self {
        Self {
            out: Output::default(),
            colors,
            columns: terminal_columns(),
        }
    }

    /// A clack guide glyph, grey when the glyph colours are on.
    fn guide(&self, unicode: &str, ascii: &str) -> String {
        let glyph = if self.colors.unicode { unicode } else { ascii };
        sgr(self.colors.glyphs, "90", "39", glyph)
    }

    fn style(&self, (open, close): (&str, &str), text: &str) -> String {
        sgr(self.colors.styles, open, close, text)
    }

    fn dim(&self, text: &str) -> String {
        self.style(("2", "22"), text)
    }

    /// `p.intro(brand(suffix))`.
    fn intro(&mut self, suffix: &str) {
        let line = format!(
            "{}  {}\n",
            self.guide("┌", "T"),
            crate::clack::brand(self.colors.styles, suffix)
        );
        self.out.stdout.push_str(&line);
    }

    /// `p.outro(styled)`: the message arrives already styled by the command.
    fn outro(&mut self, styled: &str) {
        let text = format!(
            "{}\n{}  {styled}\n\n",
            self.guide("│", "|"),
            self.guide("└", "—")
        );
        self.out.stdout.push_str(&text);
    }

    /// `p.cancel(message)` then `process.exit(1)`: the message in red.
    fn cancel(&mut self, message: &str) {
        let text = format!(
            "{}  {}\n\n",
            self.guide("└", "—"),
            sgr(self.colors.glyphs, "31", "39", message)
        );
        self.out.stdout.push_str(&text);
        self.out.code = 1;
    }

    /// `p.note(message, title)` on a terminal of `self.columns`: the styled rows wrap at
    /// `columns - 6` and the box grows to its widest row.
    fn note(&mut self, rows: &[String], title: &str) {
        let mut lines = vec![String::new()];
        lines.extend(crate::clack::wrap_ansi(
            &rows.join("\n"),
            self.columns.saturating_sub(6),
        ));
        lines.push(String::new());
        let widths: Vec<usize> = lines
            .iter()
            .map(|line| crate::clack::visible_width(line))
            .collect();
        let n = crate::clack::visible_width(title);
        let t = widths.iter().copied().max().unwrap_or(0).max(n) + 2;
        let (bar, h) = (
            self.guide("│", "|"),
            if self.colors.unicode { "─" } else { "-" },
        );
        let corner = |unicode: &'static str| if self.colors.unicode { unicode } else { "+" };
        let mut text = format!(
            "{bar}\n{}  {} {}\n",
            sgr(
                self.colors.glyphs,
                "32",
                "39",
                if self.colors.unicode { "◇" } else { "o" }
            ),
            sgr(self.colors.glyphs, "0", "0", title),
            sgr(
                self.colors.glyphs,
                "90",
                "39",
                &format!(
                    "{}{}",
                    h.repeat(t.saturating_sub(n + 1).max(1)),
                    corner("╮")
                )
            )
        );
        for (line, w) in lines.iter().zip(widths) {
            text.push_str(&format!("{bar}  {line}{}{bar}\n", " ".repeat(t - w)));
        }
        text.push_str(&sgr(
            self.colors.glyphs,
            "90",
            "39",
            &format!("{}{}{}", corner("├"), h.repeat(t + 2), corner("╯")),
        ));
        text.push('\n');
        self.out.stdout.push_str(&text);
    }
}

/// `/^[a-z0-9]+(-[a-z0-9]+)*$/`, the shape of a workspace name.
fn kebab(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// The first positional and `--workspace`; `None` for any shape citty could read differently.
fn parse_leaf<'a>(tokens: &[&'a str]) -> Option<(Option<&'a str>, Option<&'a str>)> {
    let mut positional = None;
    let mut workspace = None;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index];
        index += 1;
        if let Some(body) = token.strip_prefix("--") {
            let (name, inline) = body
                .split_once('=')
                .map_or((body, None), |(n, v)| (n, Some(v)));
            if name != "workspace" || workspace.is_some() {
                return None;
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
            workspace = Some(value);
        } else if token.starts_with('-') {
            return None;
        } else if positional.is_none() {
            positional = Some(token);
        }
    }
    Some((positional, workspace))
}

// ---------------------------------------------------------------------------------------------
// messages (`tc(lang).dominio`)

fn no_workspace(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Este directorio no pertenece a ningún workspace. Pasa --workspace <nombre> o corre desde un repo registrado."
        }
        Lang::En => {
            "This directory isn't part of any workspace. Pass --workspace <name> or run from a registered repo."
        }
    }
}

fn ambiguous(lang: Lang, names: &str) -> String {
    match lang {
        Lang::Es => format!(
            "El directorio pertenece a varios workspaces ({names}). Especifica --workspace <nombre>."
        ),
        Lang::En => format!(
            "This directory belongs to several workspaces ({names}). Specify --workspace <name>."
        ),
    }
}

/// `entr${count === 1 ? "y" : "ies"}`.
fn entries_en(count: usize) -> &'static str {
    if count == 1 { "entry" } else { "entries" }
}

// ---------------------------------------------------------------------------------------------
// the subcommands

/// `resolveTarget(explicit)`: `Err(out)` once the cancel is in `out`.
fn resolve_target(env: &Env, explicit: Option<&str>, ui: &mut Ui) -> Result<Option<String>, Stop> {
    if let Some(name) = explicit {
        return Ok(Some(name.to_owned()));
    }
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|d| d.into_os_string().into_string().ok())
        .ok_or(Stop::Delegate("working directory is not UTF-8"))?;
    let matches = registry::for_cwd(env, &cwd)?;
    // `tc(resolveLang(undefined))`: the default language.
    let lang = Lang::resolve(None);
    match matches.as_slice() {
        [one] => Ok(Some(one.clone())),
        [] => {
            ui.cancel(no_workspace(lang));
            Ok(None)
        }
        many => {
            ui.cancel(&ambiguous(lang, &many.join(", ")));
            Ok(None)
        }
    }
}

fn utf8(path: &Path) -> Result<String, Stop> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(Stop::Delegate("path is not UTF-8"))
}

/// `loadWorkspace(ws)` must find it: `ensureDominio` and `reindex` throw uncaught otherwise.
fn require_workspace(env: &Env, workspace: &str) -> Result<(), Stop> {
    match registry::load(env, workspace)? {
        Some(_) => Ok(()),
        None => Err(Stop::Throw),
    }
}

/// The directories `mkdirSync(dir, { recursive: true })` creates and the index write.
fn write_index(env: &Env, dir: &Path, index: &Path, content: &str) -> Result<(), Stop> {
    let mut fs = registry::store_fs(env)?;
    navori_core::fs::Fs::mkdir_all(&mut fs, dir).map_err(|_| Stop::Delegate("mkdir failed"))?;
    write_file_atomic(&mut fs, index, content).map_err(|_| Stop::Delegate("index write failed"))
}

/// `entryRow`: a cyan bullet, a yellow status tag, dim scope and summary.
fn entry_row(e: &Entry, ui: &Ui) -> String {
    let scope = match &e.applies_to {
        None => "all".to_owned(),
        Some(list) if list.is_empty() => "—".to_owned(),
        Some(list) => list.join(", "),
    };
    let tag = match e.status {
        Status::Canonical => String::new(),
        Status::Deprecated => format!(" {}", ui.style(("33", "39"), "(deprecated)")),
        Status::Superseded => format!(" {}", ui.style(("33", "39"), "(superseded)")),
    };
    let summary = if e.summary.is_empty() {
        String::new()
    } else {
        format!(" {}", ui.dim(&format!("— {}", e.summary)))
    };
    format!(
        "  {} {}{tag} {}{summary}",
        ui.style(("36", "39"), "·"),
        e.title,
        ui.dim(&format!("[{} · {scope}]", e.id))
    )
}

fn command(
    row: Row,
    env: &Env,
    explicit: Option<&str>,
    id: Option<&str>,
    ui: &mut Ui,
) -> Result<(), Stop> {
    let name = match row {
        Row::Init => "init",
        Row::List => "list",
        Row::Reindex => "reindex",
        Row::Doctor => "doctor",
        Row::Show | Row::Group => "",
    };
    if !name.is_empty() {
        ui.intro(&format!("dominio {name}"));
    }
    let Some(ws) = resolve_target(env, explicit, ui)? else {
        return Ok(());
    };
    let lang = dominio::workspace_lang(env, &ws)?;
    let es = lang == Lang::Es;
    match row {
        Row::Init => {
            require_workspace(env, &ws)?;
            let dir = dominio_store::dominio_dir(env, &ws)?;
            let index = dir.join(INDEX_NAME);
            let created = !index.exists();
            let content = if created {
                let entries = dominio::list_entries(env, &ws)?;
                Some(dominio_store::build_index(&ws, &entries, lang))
            } else {
                None
            };
            let shown = utf8(&dir)?;
            match &content {
                Some(text) => write_index(env, &dir, &index, text)?,
                None => {
                    let mut fs = registry::store_fs(env)?;
                    navori_core::fs::Fs::mkdir_all(&mut fs, &dir)
                        .map_err(|_| Stop::Delegate("mkdir failed"))?;
                }
            }
            let message = match (created, es) {
                (true, true) => format!("Dominio creado en {shown}."),
                (true, false) => format!("Dominio created at {shown}."),
                (false, true) => format!("El Dominio ya existe en {shown}."),
                (false, false) => format!("Dominio already exists at {shown}."),
            };
            let styled = ui.style(("32", "39"), &message);
            ui.outro(&styled);
        }
        Row::List => {
            let entries = dominio::list_entries(env, &ws)?;
            if entries.is_empty() {
                let message = if es {
                    format!("El Dominio de '{ws}' no tiene entradas todavía.")
                } else {
                    format!("The Dominio for '{ws}' has no entries yet.")
                };
                let styled = ui.dim(&message);
                ui.outro(&styled);
                return Ok(());
            }
            let count = entries.len();
            let title = if es {
                format!("Dominio de '{ws}' — {count} entrada(s)")
            } else {
                format!("Dominio for '{ws}' — {count} {}", entries_en(count))
            };
            let hint = if es {
                "Lee una entrada completa con 'navori dominio show <id>'."
            } else {
                "Read a full entry with 'navori dominio show <id>'."
            };
            let rows: Vec<String> = entries.iter().map(|e| entry_row(e, ui)).collect();
            ui.note(&rows, &title);
            let styled = ui.dim(hint);
            ui.outro(&styled);
        }
        Row::Show => {
            let id = id.unwrap_or_default();
            let found = dominio::list_entries(env, &ws)?
                .into_iter()
                .any(|e| e.id == id);
            let path = dominio_store::dominio_dir(env, &ws)?.join(format!("{id}.md"));
            match found.then(|| std::fs::read(&path)) {
                Some(Ok(bytes)) => {
                    ui.out.stdout = String::from_utf8(bytes)
                        .map_err(|_| Stop::Delegate("entry is not UTF-8"))?;
                }
                _ => ui.cancel(&if es {
                    format!("No existe la entrada '{id}' en el Dominio.")
                } else {
                    format!("No entry '{id}' in the Dominio.")
                }),
            }
        }
        Row::Reindex => {
            require_workspace(env, &ws)?;
            let entries = dominio::list_entries(env, &ws)?;
            let dir = dominio_store::dominio_dir(env, &ws)?;
            let index = dir.join(INDEX_NAME);
            let shown = utf8(&index)?;
            write_index(
                env,
                &dir,
                &index,
                &dominio_store::build_index(&ws, &entries, lang),
            )?;
            let count = entries.len();
            let message = if es {
                format!("Índice reconstruido ({count} entrada(s)): {shown}")
            } else {
                format!("Index rebuilt ({count} {}): {shown}", entries_en(count))
            };
            let styled = ui.style(("32", "39"), &message);
            ui.outro(&styled);
        }
        Row::Doctor => {
            let findings = dominio_store::validate(env, &ws, lang)?;
            let title = if es {
                format!("Dominio de '{ws}'")
            } else {
                format!("Dominio for '{ws}'")
            };
            if findings.is_empty() {
                let clean = if es {
                    "Dominio consistente."
                } else {
                    "Dominio is consistent."
                };
                let row = format!("  {} {clean}", ui.style(("32", "39"), "✓"));
                ui.note(&[row], &title);
                let styled = ui.style(("32", "39"), "OK");
                ui.outro(&styled);
            } else {
                let lines: Vec<String> = findings
                    .iter()
                    .map(|f| {
                        format!(
                            "  {} {} {}",
                            ui.style(("33", "39"), "⇡"),
                            ui.dim(&format!("[{}]", f.id)),
                            f.message
                        )
                    })
                    .collect();
                ui.note(&lines, &title);
                let count = findings.len();
                let message = if es {
                    format!("{count} aviso(s) — revisa lo anterior")
                } else {
                    format!("{count} warning(s) — check the above")
                };
                let styled = ui.style(("33", "39"), &message);
                ui.outro(&styled);
            }
        }
        Row::Group => return Err(Stop::Delegate("group")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R73
    #[test]
    fn leaf_args_delegate_every_uncertain_shape() {
        assert_eq!(
            parse_leaf(&["x", "--workspace=acme", "y"]),
            Some((Some("x"), Some("acme")))
        );
        for argv in [
            &["--workspace"][..],
            &["--workspace="],
            &["--workspace", "a", "--workspace", "b"],
            &["--json"],
            &["-w", "a"],
        ] {
            assert_eq!(parse_leaf(argv), None, "{argv:?}");
        }
    }

    /// The index of a workspace whose directory is a link leaving the store is refused: nothing
    /// is created behind it.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        clippy::expect_used,
        reason = "test fixtures mutate the filesystem directly"
    )]
    #[cfg(unix)]
    fn containment_index_write_never_follows_a_linked_workspace_dir() {
        let base = std::env::temp_dir().join(format!("navori-dom-contain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        let outside = base.join("outside");
        let store = home.join(".navori/workspaces");
        std::fs::create_dir_all(&store).expect("store");
        std::fs::create_dir_all(&outside).expect("outside");
        let home = std::fs::canonicalize(&home).expect("canonical");
        let store = home.join(".navori/workspaces");
        std::os::unix::fs::symlink(&outside, store.join("acme")).expect("link");
        let env = vec![("HOME".into(), home.clone().into_os_string())];
        let dir = store.join("acme/dominio");
        let result = write_index(&env, &dir, &dir.join("index.json"), "{}");
        assert!(result.is_err());
        assert!(
            std::fs::read_dir(&outside)
                .expect("outside")
                .next()
                .is_none(),
            "nothing landed outside"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
