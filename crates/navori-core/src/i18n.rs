//! Strings of `packages/cli/src/lib/i18n.ts` emitted by native code, per locale. Only the entries
//! the ported commands print live here; each one is checked against the TS by the parity tests.

use crate::render::context::Lang;

/// `common.unknownConfigValues`.
#[must_use]
pub fn unknown_config_values(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "navori: valores de config desconocidos ignorados (¿config de un navori más nuevo? actualiza el CLI): {list}"
        ),
        Lang::En => format!(
            "navori: unknown config values ignored (config from a newer navori? update the CLI): {list}"
        ),
    }
}

/// `common.unknownConfigKeys`.
#[must_use]
pub fn unknown_config_keys(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "navori: claves de config desconocidas (no se rechazan para mantener compatibilidad futura): {list}"
        ),
        Lang::En => format!(
            "navori: unknown config keys (not rejected to preserve forward compatibility): {list}"
        ),
    }
}

/// `common.deadProgressKeys`.
#[must_use]
pub fn dead_progress_keys(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "navori: claves obsoletas ignoradas en \"progress\" (puedes borrarlas del navori.config.json): {list}"
        ),
        Lang::En => format!(
            "navori: obsolete keys ignored in \"progress\" (you can delete them from navori.config.json): {list}"
        ),
    }
}

/// `common.deprecatedConfigKeys`.
#[must_use]
pub fn deprecated_config_keys(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "navori: perillas obsoletas sin efecto completo en runtime (puedes borrarlas del navori.config.json): {list}"
        ),
        Lang::En => format!(
            "navori: deprecated knobs without a complete runtime effect (you can delete them from navori.config.json): {list}"
        ),
    }
}

/// `engine.managedBlockEditedByHand`.
#[must_use]
pub const fn managed_block_edited_by_hand(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "bloque managed editado por el usuario; en bloques de CLAUDE.md/AGENTS.md resuelve con 'navori sync'; en archivos completos ajusta el destino a mano o muévelo aparte y corre 'navori render --apply'"
        }
        Lang::En => {
            "managed block edited by hand; for CLAUDE.md/AGENTS.md blocks resolve with 'navori sync'; for whole files adjust the destination manually or move it aside and run 'navori render --apply'"
        }
    }
}

/// `engine.managedFileEditedResolvable`.
#[must_use]
pub const fn managed_file_edited_resolvable(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "bloque managed editado por el usuario; resuélvelo con 'navori sync --interactive' (o 'navori sync --accept-new-files --apply' para aceptar la versión renderizada)"
        }
        Lang::En => {
            "managed block edited by hand; resolve it with 'navori sync --interactive' (or 'navori sync --accept-new-files --apply' to accept the rendered version)"
        }
    }
}

/// `engine.markerlessFileEditedResolvable`.
#[must_use]
pub const fn markerless_file_edited_resolvable(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "archivo sin marcador de navori (editado por el usuario o ajeno); solo 'navori sync --interactive' puede reemplazarlo completo (con backup); ningún flag masivo lo toca. Si solo conserva parte del marcador o lo menciona en un comentario, muévelo aparte y corre 'navori render --apply'"
        }
        Lang::En => {
            "file without a navori marker (edited by hand or not navori's); only 'navori sync --interactive' can replace it whole (with a backup); no bulk flag touches it. If it keeps only part of the marker or mentions it in a comment, move it aside and run 'navori render --apply'"
        }
    }
}

/// `engine.subBlockEditedByHand`.
#[must_use]
pub fn sub_block_edited_by_hand(lang: Lang, id: &str, plugin: &str) -> String {
    match lang {
        Lang::Es => format!(
            "sub-bloque '{id}' (de @navori/plugin-{plugin}) editado por el usuario; ajusta el destino a mano"
        ),
        Lang::En => format!(
            "sub-block '{id}' (from @navori/plugin-{plugin}) edited by hand; adjust the destination manually"
        ),
    }
}

/// `engine.subBlockFromNewerNavori`.
#[must_use]
pub fn sub_block_from_newer_navori(lang: Lang, id: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or("?");
    match lang {
        Lang::Es => format!(
            "sub-bloque '{id}' escrito por una navori m\u{e1}s nueva ({version}); no lo toqu\u{e9}. Actualiza tu CLI"
        ),
        Lang::En => format!(
            "sub-block '{id}' written by a newer navori ({version}); left untouched. Update your CLI"
        ),
    }
}

/// `engine.pluginSkillNotInjected`.
#[must_use]
pub fn plugin_skill_not_injected(lang: Lang, id: &str, plugin: &str, target: &str) -> String {
    match lang {
        Lang::Es => format!(
            "skill '{id}' (de @navori/plugin-{plugin}) no inyectado: target {target} ausente (\u{bf}agente disabled en config.harness?)"
        ),
        Lang::En => format!(
            "skill '{id}' (from @navori/plugin-{plugin}) not injected: target {target} missing (agent disabled in config.harness?)"
        ),
    }
}

/// `engine.claudeResidualPluginHook`.
#[must_use]
pub fn claude_residual_plugin_hook(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "ALERTA: {path} puede seguir registrado en .claude/settings.json, que no se pudo actualizar; el hook puede seguir activo y no es confiable. Revisa ambos archivos manualmente."
        ),
        Lang::En => format!(
            "WARNING: {path} may remain registered in .claude/settings.json, which could not be updated; the hook may remain active and is untrusted. Review both files manually."
        ),
    }
}

/// `render.gitignoreHeader`.
#[must_use]
pub const fn gitignore_header(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "# .gitignore gestionado por navori. El bloque de abajo se regenera con 'navori render';\n# edita fuera de \u{e9}l con libertad.\n"
        }
        Lang::En => {
            "# .gitignore managed by navori. The block below is regenerated by 'navori render';\n# edit freely outside it.\n"
        }
    }
}

/// `render.prettierIgnoreHeader`.
#[must_use]
pub const fn prettier_ignore_header(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "# .prettierignore gestionado por navori. El bloque de abajo evita que el formateador\n# reescriba los archivos del harness e invalide el hash de sus bloques managed.\n# Edita fuera del bloque con libertad.\n"
        }
        Lang::En => {
            "# .prettierignore managed by navori. The block below keeps the formatter from\n# rewriting the harness files and invalidating their managed blocks' hashes.\n# Edit freely outside the block.\n"
        }
    }
}

/// `engine.settingsNotObject`.
#[must_use]
pub const fn settings_not_object(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "settings.json no es un objeto JSON \u{2014} no se puede fusionar. Corre 'navori render --force --apply' para regenerar."
        }
        Lang::En => {
            "settings.json is not a JSON object \u{2014} can't merge. Run 'navori render --force --apply' to regenerate."
        }
    }
}

/// `render.wouldWrite`.
#[must_use]
pub const fn render_would_write(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "\u{2192} preview (se escribir\u{ed}a)",
        Lang::En => "\u{2192} preview (would write)",
    }
}

/// `render.noChangePreview`.
#[must_use]
pub const fn render_no_change_preview(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "\u{2192} sin cambios",
        Lang::En => "\u{2192} no changes",
    }
}

/// `render.written`.
pub const RENDER_WRITTEN: &str = "\u{2192} written";

/// `render.noChanges`.
pub const RENDER_NO_CHANGES: &str = "\u{2192} no changes";

/// `render.engineFilesTitle`.
pub const RENDER_ENGINE_FILES_TITLE: &str = "Engine files:";

/// `render.previewWord`, the same in both languages.
pub const RENDER_PREVIEW_WORD: &str = "Preview";

/// `render.doneWord`, the same in both languages.
pub const RENDER_DONE_WORD: &str = "Done";

/// `common.backupLabel`, the same in both languages.
pub const BACKUP_LABEL: &str = "Backup:";

/// `render.docBudgetCrossed(file, managed, ceiling)`.
#[must_use]
pub fn render_doc_budget_crossed(lang: Lang, file: &str, managed: usize, ceiling: usize) -> String {
    match lang {
        Lang::Es => format!(
            "Este render cruz\u{f3} el presupuesto de arranque: '{file}' queda con {managed} palabras de bloques con techo contra un techo derivado de {ceiling}. Corre 'navori doctor' para ver qu\u{e9} bloque lo cruz\u{f3} y con qu\u{e9} palanca se recorta."
        ),
        Lang::En => format!(
            "This render crossed the startup budget: '{file}' now carries {managed} words of budgeted blocks against a derived ceiling of {ceiling}. Run 'navori doctor' to see which block crossed it and which lever trims it."
        ),
    }
}

/// The stderr line of `recordHarnessVersionIfWritten` when the config is left untouched.
#[must_use]
pub fn harness_version_not_recorded(outcome: &str) -> String {
    format!(
        "navori: harnessVersion not recorded in navori.config.json ({outcome}); the file is left untouched."
    )
}

/// `sync.planTitle(label)`, the same in both languages.
#[must_use]
pub fn sync_plan_title(label: &str) -> String {
    format!("Plan [{label}]:")
}

/// `sync.updatesAvailableTitle`, the same in both languages.
pub const SYNC_UPDATES_AVAILABLE_TITLE: &str = "Updates available:";

/// `sync.writtenToken(n)` and `sync.conflictKeptToken(n)`, the same in both languages.
#[must_use]
pub fn sync_tokens(written: usize, kept: usize) -> (String, String) {
    (
        format!("{written} written"),
        format!("{kept} conflict kept"),
    )
}

/// `sync.upToDate`.
#[must_use]
pub const fn sync_up_to_date(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Al d\u{ed}a \u{2014} sin cambios",
        Lang::En => "Up to date \u{2014} no changes",
    }
}

/// `sync.dryRunComplete(summary)`.
#[must_use]
pub fn sync_dry_run_complete(lang: Lang, summary: &str) -> String {
    let tail = if summary.is_empty() {
        String::new()
    } else {
        format!(" \u{2014} {summary}")
    };
    match lang {
        Lang::Es => format!("Dry-run completo{tail}"),
        Lang::En => format!("Dry-run complete{tail}"),
    }
}

/// `sync.conflictsWithYes(count, lines)`.
#[must_use]
pub fn sync_conflicts_with_yes(lang: Lang, count: usize, lines: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Se detectaron {count} conflict(s) con --yes. Resu\u{e9}lvelos a mano o corre 'sync --apply' sin --yes para el flujo interactivo.\n{lines}"
        ),
        Lang::En => format!(
            "{count} conflict(s) detected with --yes. Resolve them by hand or run 'sync --apply' without --yes for the interactive flow.\n{lines}"
        ),
    }
}

/// `sync.bulkPreview(mode, count)`.
#[must_use]
pub fn sync_bulk_preview(lang: Lang, mode: &str, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{mode} resolver\u{ed}a {count} conflicto(s) de bloques en CLAUDE.md. No escrib\u{ed} nada: vuelve a correrlo con --apply (o --yes) para aplicarlo."
        ),
        Lang::En => format!(
            "{mode} would resolve {count} CLAUDE.md block conflict(s). Nothing was written: re-run it with --apply (or --yes) to apply it."
        ),
    }
}

/// `sync.bulkApplied(mode, count)`.
#[must_use]
pub fn sync_bulk_applied(lang: Lang, mode: &str, count: usize) -> String {
    match lang {
        Lang::Es => format!("{mode}: resolv\u{ed} {count} conflicto(s) de bloques en CLAUDE.md"),
        Lang::En => format!("{mode}: resolved {count} CLAUDE.md block conflict(s)"),
    }
}

/// `sync.fileConflictsRemain(count)`.
#[must_use]
pub fn sync_file_conflicts_remain(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{count} conflicto(s) en archivos completos se mantienen \u{2014} sync no los resuelve; aj\u{fa}stalos a mano o mueve el archivo aparte y corre 'navori render --apply' (lo regenera con el marcador)."
        ),
        Lang::En => format!(
            "{count} whole-file conflict(s) remain \u{2014} sync does not resolve them; edit by hand or move the file aside and run 'navori render --apply' (it regenerates the file with the marker)."
        ),
    }
}

/// `sync.markerlessFilesInteractiveOnly(count)`.
#[must_use]
pub fn sync_markerless_files_interactive_only(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{count} archivo(s) sin marcador de navori quedan intactos: solo 'navori sync --interactive' puede reemplazarlos, ning\u{fa}n flag masivo los toca."
        ),
        Lang::En => format!(
            "{count} file(s) without a navori marker stay untouched: only 'navori sync --interactive' can replace them, no bulk flag touches them."
        ),
    }
}

/// `sync.fileConflictsKept(count)`.
#[must_use]
pub fn sync_file_conflicts_kept(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{count} archivo(s) con tu edici\u{f3}n se mantienen. Corre 'navori sync --interactive' para resolverlos."
        ),
        Lang::En => format!(
            "{count} file(s) with your edit stay as they are. Run 'navori sync --interactive' to resolve them."
        ),
    }
}

/// `sync.acceptNewFilesPreview(count)`.
#[must_use]
pub fn sync_accept_new_files_preview(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "--accept-new-files sobrescribir\u{ed}a {count} archivo(s) completo(s) con tu edici\u{f3}n. No escrib\u{ed} nada: vuelve a correrlo con --apply (o --yes) para aplicarlo."
        ),
        Lang::En => format!(
            "--accept-new-files would overwrite {count} whole file(s) carrying your edit. Nothing was written: re-run it with --apply (or --yes) to apply it."
        ),
    }
}

/// `sync.acceptNewFilesApplied(count)`.
#[must_use]
pub fn sync_accept_new_files_applied(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "--accept-new-files: acept\u{e9} la versi\u{f3}n renderizada en {count} archivo(s) completo(s)"
        ),
        Lang::En => {
            format!("--accept-new-files: accepted the rendered version in {count} whole file(s)")
        }
    }
}

/// `sync.fileChangedSinceDiff(path)`.
#[must_use]
pub fn sync_file_changed_since_diff(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "{path} cambi\u{f3} en disco desde que se mostr\u{f3} el diff \u{2014} lo dej\u{e9} intacto. Vuelve a correr sync."
        ),
        Lang::En => format!(
            "{path} changed on disk since the diff was shown \u{2014} left untouched. Run sync again."
        ),
    }
}

/// `sync.wroteFiles(n)`.
#[must_use]
pub fn sync_wrote_files(lang: Lang, n: usize) -> String {
    match lang {
        Lang::Es => format!("Escrib\u{ed} {n} archivo(s)"),
        Lang::En => format!("Wrote {n} file(s)"),
    }
}

/// `sync.conflictDiffSummary(changed, shown)`.
#[must_use]
pub fn sync_conflict_diff_summary(lang: Lang, changed: usize, shown: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{changed} l\u{ed}nea(s) de diff (mostrando {shown}; - tu versi\u{f3}n, + la renderizada)"
        ),
        Lang::En => format!("{changed} diff line(s) (showing {shown}; - yours, + rendered)"),
    }
}

/// `sync.conflictDiffTruncated(hidden)`.
#[must_use]
pub fn sync_conflict_diff_truncated(lang: Lang, hidden: usize) -> String {
    match lang {
        Lang::Es => format!(
            "\u{2026} +{hidden} l\u{ed}nea(s) de diff sin mostrar \u{2014} 'navori sync --interactive' trae el diff completo"
        ),
        Lang::En => format!(
            "\u{2026} +{hidden} diff line(s) not shown \u{2014} 'navori sync --interactive' has the full diff"
        ),
    }
}

/// `sync.conflictDiffFileLevel`.
#[must_use]
pub const fn sync_conflict_diff_file_level(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "(conflicto de archivo completo: el preview no trae diff \u{2014} resu\u{e9}lvelo a mano o mueve el archivo aparte y corre 'navori render --apply')"
        }
        Lang::En => {
            "(whole-file conflict: the preview carries no diff \u{2014} resolve it by hand or move the file aside and run 'navori render --apply')"
        }
    }
}

/// `sync.conflictPrompt(count)`.
#[must_use]
pub fn sync_conflict_prompt(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!("Encontr\u{e9} {count} conflict(s). \u{bf}Qu\u{e9} hago?"),
        Lang::En => format!("Found {count} conflict(s). What do you want to do?"),
    }
}

/// `sync.optSkipConflicts`.
#[must_use]
pub const fn sync_opt_skip_conflicts(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Aplicar los cambios sin conflict, dejar mis ediciones intactas",
        Lang::En => "Apply the non-conflicting changes, keep my edits intact",
    }
}

/// `sync.optInteractive`.
#[must_use]
pub const fn sync_opt_interactive(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Resolver uno por uno (ver diff, keep/accept)",
        Lang::En => "Resolve one by one (see diff, keep/accept)",
    }
}

/// `sync.optAbort`.
#[must_use]
pub const fn sync_opt_abort(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Abortar \u{2014} no escribir nada",
        Lang::En => "Abort \u{2014} write nothing",
    }
}

/// `sync.applyChanges`.
#[must_use]
pub const fn sync_apply_changes(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Aplicar cambios?",
        Lang::En => "Apply changes?",
    }
}

/// `sync.conflictHeader(label, id)`.
#[must_use]
pub fn sync_conflict_header(label: &str, id: &str) -> String {
    format!("Conflict [{label}] CLAUDE.md:{id}")
}

/// `sync.conflictDiffLegend`.
#[must_use]
pub const fn sync_conflict_diff_legend(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "(- tu edici\u{f3}n, + renderizado)",
        Lang::En => "(- your edit, + rendered)",
    }
}

/// `sync.conflictChoice(id)`.
#[must_use]
pub fn sync_conflict_choice(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => {
            format!("{id}: \u{bf}mantener tu edici\u{f3}n o aceptar la nueva versi\u{f3}n?")
        }
        Lang::En => format!("{id}: keep your edit or accept the new version?"),
    }
}

/// `sync.optKeepMine`.
#[must_use]
pub const fn sync_opt_keep_mine(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Mantener la m\u{ed}a \u{2014} se salta, tu edici\u{f3}n queda",
        Lang::En => "Keep mine \u{2014} skip, your edit stays",
    }
}

/// `sync.optAcceptNew`.
#[must_use]
pub const fn sync_opt_accept_new(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Aceptar la nueva \u{2014} sobrescribe con la versi\u{f3}n renderizada",
        Lang::En => "Accept new \u{2014} overwrite with the rendered version",
    }
}

/// `sync.fileConflictHeader(label, path)`.
#[must_use]
pub fn sync_file_conflict_header(lang: Lang, label: &str, path: &str) -> String {
    match lang {
        Lang::Es => format!("Conflicto de archivo [{label}] {path}"),
        Lang::En => format!("File conflict [{label}] {path}"),
    }
}

/// `sync.markerlessFileWarning(path)`.
#[must_use]
pub fn sync_markerless_file_warning(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "{path} no tiene marcador de navori. Aceptar reemplaza TODO su contenido por la versi\u{f3}n renderizada; si es un archivo tuyo en una ruta que navori usa, tambi\u{e9}n se pierde. Se guarda un backup en ~/.navori/backups."
        ),
        Lang::En => format!(
            "{path} has no navori marker. Accepting replaces ALL of its content with the rendered version; if it is your own file at a path navori uses, that is lost too. A backup goes to ~/.navori/backups."
        ),
    }
}

/// `sync.optReplaceWholeFile`.
#[must_use]
pub const fn sync_opt_replace_whole_file(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Reemplazar el archivo completo \u{2014} tu versi\u{f3}n queda solo en el backup (se conserva 30 d\u{ed}as)"
        }
        Lang::En => {
            "Replace the whole file \u{2014} your version survives only in the backup (kept 30 days)"
        }
    }
}

/// `sync.markerlessBackupHint`.
#[must_use]
pub const fn sync_markerless_backup_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Tu versi\u{f3}n anterior est\u{e1} en el backup; rec\u{fa}perala con 'navori backup restore'."
        }
        Lang::En => {
            "Your previous version is in the backup; restore it with 'navori backup restore'."
        }
    }
}

/// `remove.engramAlwaysOn`.
#[must_use]
pub const fn remove_engram_always_on(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "engram es always-on con navori; no se puede quitar.",
        Lang::En => "engram is always-on with navori; it can't be removed.",
    }
}

/// `remove.notDeclared(id)`.
#[must_use]
pub fn remove_not_declared(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => {
            format!("El plugin '{id}' no est\u{e1} en el config de este repo; nada que quitar.")
        }
        Lang::En => format!("Plugin '{id}' is not in this repo's config; nothing to remove."),
    }
}

/// `remove.done`.
#[must_use]
pub const fn remove_done(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Listo",
        Lang::En => "Done",
    }
}

/// `remove.removed(id)`.
#[must_use]
pub fn remove_removed(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => format!("'{id}' quitado y limpiado."),
        Lang::En => format!("'{id}' removed and cleaned up."),
    }
}

/// `remove.renderCrashed`.
#[must_use]
pub const fn remove_render_crashed(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "La limpieza fall\u{f3} durante el render \u{2014} el plugin qued\u{f3} como enabled:false. Corre 'navori render --apply'."
        }
        Lang::En => {
            "Cleanup failed during render \u{2014} the plugin was left as enabled:false. Run 'navori render --apply'."
        }
    }
}

/// `adopt.refused[reason](path)`.
#[must_use]
pub fn adopt_refused(lang: Lang, reason: crate::adopt::AdoptRefusal, path: &str) -> String {
    use crate::adopt::AdoptRefusal as R;
    match (lang, reason) {
        (Lang::Es, R::OutsideRepo) => format!(
            "'{path}' est\u{e1} fuera del repo. navori solo escribe dentro del repositorio: lo de afuera se resuelve a mano, o se asume."
        ),
        (Lang::En, R::OutsideRepo) => format!(
            "'{path}' is outside the repo. navori only writes inside the repository: what lives out there you resolve yourself, or live with."
        ),
        (Lang::Es, R::Missing) => format!("'{path}' no existe."),
        (Lang::En, R::Missing) => format!("'{path}' does not exist."),
        (Lang::Es, R::NotAFile) => format!("'{path}' no es un archivo."),
        (Lang::En, R::NotAFile) => format!("'{path}' is not a file."),
        (Lang::Es, R::NotAdoptablePath) => format!(
            "'{path}' no es un asset del harness. Adoptar solo aplica a archivos .md bajo .claude/ \u{2014} escribir un marcador en cualquier otro archivo es un riesgo sin beneficio."
        ),
        (Lang::En, R::NotAdoptablePath) => format!(
            "'{path}' is not a harness asset. Adoption only applies to .md files under .claude/ \u{2014} writing a marker into any other file is risk with no upside."
        ),
        (Lang::Es, R::AlreadyManaged) => format!(
            "'{path}' ya lleva un bloque managed, as\u{ed} que no es un archivo hecho a mano. Si el bloque es de otra herramienta, resu\u{e9}lvelo t\u{fa} antes."
        ),
        (Lang::En, R::AlreadyManaged) => format!(
            "'{path}' already carries a managed block, so it is not a hand-made file. If the block belongs to another tool, resolve that first."
        ),
    }
}

/// `adopt.alreadyAdopted(path)`.
#[must_use]
pub fn adopt_already_adopted(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!("'{path}' ya estaba adoptado \u{2014} sin cambios."),
        Lang::En => format!("'{path}' was already adopted \u{2014} no changes."),
    }
}

/// `adopt.preview(path, id)`.
#[must_use]
pub fn adopt_preview(lang: Lang, path: &str, id: &str) -> String {
    match lang {
        Lang::Es => format!(
            "envolver\u{ed}a '{path}' en un bloque managed id=\"{id}\", dejando su contenido intacto"
        ),
        Lang::En => format!(
            "would wrap '{path}' in a managed block id=\"{id}\", leaving its content untouched"
        ),
    }
}

/// `adopt.previewHint`.
#[must_use]
pub const fn adopt_preview_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Preview: no se escribi\u{f3} nada. Vuelve a correrlo con --apply.",
        Lang::En => "Preview: nothing was written. Run it again with --apply.",
    }
}

/// `adopt.adopted(path, id)`.
#[must_use]
pub fn adopt_adopted(lang: Lang, path: &str, id: &str) -> String {
    match lang {
        Lang::Es => format!("'{path}' adoptado (bloque managed id=\"{id}\")."),
        Lang::En => format!("'{path}' adopted (managed block id=\"{id}\")."),
    }
}

/// `adopt.backupAt(path)`.
#[must_use]
pub fn adopt_backup_at(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!("Backup en {path}"),
        Lang::En => format!("Backup at {path}"),
    }
}

/// `render.gitignoreTitle`.
#[must_use]
pub const fn render_gitignore_title(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => ".gitignore del harness:",
        Lang::En => "Harness .gitignore:",
    }
}

/// `render.prettierIgnoreTitle`.
#[must_use]
pub const fn render_prettier_ignore_title(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => ".prettierignore del harness:",
        Lang::En => "Harness .prettierignore:",
    }
}

/// `prettierIgnoreAlreadyCovered`.
#[must_use]
pub const fn prettier_ignore_already_covered(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Prettier detectado: tu .prettierignore ya cubre los archivos del harness \u{2014} no toqu\u{e9} nada."
        }
        Lang::En => {
            "Prettier detected: your .prettierignore already covers the harness files \u{2014} left untouched."
        }
    }
}

/// `render.orphanedEngineOutputs(count, list)`.
#[must_use]
pub fn render_orphaned_engine_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Outputs hu\u{e9}rfanos de engines desactivados ({count}) \u{2014} quedaron de un engine que ya no est\u{e1} en config.engines; render no los toca. Corre 'navori render --prune --apply' para borrarlos:\n{list}"
        ),
        Lang::En => format!(
            "Orphaned outputs from disabled engines ({count}) \u{2014} left over from an engine no longer in config.engines; render never touches them. Run 'navori render --prune --apply' to delete them:\n{list}"
        ),
    }
}

/// `render.prunedEngineOutputs(count, list)`.
#[must_use]
pub fn render_pruned_engine_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Borr\u{e9} archivos hu\u{e9}rfanos de engines desactivados ({count}) \u{2014} solo los que escribi\u{f3} navori (llevan su marcador), respaldados antes de borrar:
{list}"
        ),
        Lang::En => format!(
            "Deleted orphaned files from disabled engines ({count}) \u{2014} only the ones navori wrote (they carry its marker), backed up before deletion:
{list}"
        ),
    }
}

/// `render.prunedStrippedOutputs(count, list)`.
#[must_use]
pub fn render_pruned_stripped_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Quit\u{e9} los bloques de navori de {count} archivo(s) de engines desactivados y conserv\u{e9} tu texto \u{2014} el archivo sigue ah\u{ed}, respaldado antes de reescribirlo:
{list}"
        ),
        Lang::En => format!(
            "Removed navori's blocks from {count} file(s) of disabled engines and kept your text \u{2014} the file stays, backed up before it was rewritten:
{list}"
        ),
    }
}

/// `render.prunePreviewStrippedOutputs(count, list)`.
#[must_use]
pub fn render_prune_preview_stripped_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Con --apply quitar\u{ed}a los bloques de navori de {count} archivo(s) de engines desactivados y conservar\u{ed}a tu texto, con respaldo previo. Este preview no toc\u{f3} nada:
{list}"
        ),
        Lang::En => format!(
            "With --apply this would remove navori's blocks from {count} file(s) of disabled engines and keep your text, backed up first. This preview touched nothing:
{list}"
        ),
    }
}

/// `render.prunePreviewEngineOutputs(count, list)`.
#[must_use]
pub fn render_prune_preview_engine_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Con --apply borrar\u{ed}a {count} archivo(s) hu\u{e9}rfanos de engines desactivados \u{2014} solo los que escribi\u{f3} navori (llevan su marcador), y los respalda antes de borrar. Este preview no toc\u{f3} nada:
{list}"
        ),
        Lang::En => format!(
            "With --apply this would delete {count} orphaned file(s) from disabled engines \u{2014} only the ones navori wrote (they carry its marker), backed up before deletion. This preview touched nothing:
{list}"
        ),
    }
}

/// `render.keptEngineOutputs(count, list)`.
#[must_use]
pub fn render_kept_engine_outputs(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Dej\u{e9} intacto lo que no me tocaba borrar ({count}) \u{2014} el prune borra archivo por archivo, nunca el directorio completo. La raz\u{f3}n va junto a cada uno; b\u{f3}rralos t\u{fa} si ya no los quieres:
{list}"
        ),
        Lang::En => format!(
            "Left in place what was not mine to delete ({count}) \u{2014} the prune deletes file by file, never the whole directory. Each one carries its reason; delete them yourself if you no longer want them:
{list}"
        ),
    }
}

/// `render.keptEngineOutputsPreview(count, list)`.
#[must_use]
pub fn render_kept_engine_outputs_preview(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Conservar\u{ed}a lo que no me toca borrar ({count}) \u{2014} el prune borra archivo por archivo, nunca el directorio completo. La raz\u{f3}n va junto a cada uno; b\u{f3}rralos t\u{fa} si ya no los quieres:
{list}"
        ),
        Lang::En => format!(
            "Would keep what is not mine to delete ({count}) \u{2014} the prune deletes file by file, never the whole directory. Each one carries its reason; delete them yourself if you no longer want them:
{list}"
        ),
    }
}

/// `keptEngineOutputReason(reason)`.
#[must_use]
pub const fn kept_engine_output_reason(
    lang: Lang,
    reason: crate::render::removable::KeepReason,
) -> &'static str {
    use crate::render::removable::KeepReason as K;
    match (reason, lang) {
        (K::Ephemeral, Lang::Es) => "estado local ef\u{ed}mero; navori nunca lo versiona",
        (K::Ephemeral, Lang::En) => "ephemeral local state; navori never versions it",
        (K::Symlink, Lang::Es) => {
            "es un enlace simb\u{f3}lico: no lo seguimos ni lo desenlazamos; b\u{f3}rralo t\u{fa} si ya no lo quieres"
        }
        (K::Symlink, Lang::En) => {
            "it is a symlink: we neither follow nor unlink it; delete it yourself if you no longer want it"
        }
        (K::Newer, Lang::Es) => {
            "lo escribi\u{f3} una navori m\u{e1}s nueva que tu CLI: no lo degradamos; actualiza con 'npm i -g navori@latest'"
        }
        (K::Newer, Lang::En) => {
            "written by a navori newer than your CLI: we do not roll it back; update with 'npm i -g navori@latest'"
        }
        (K::Modified, Lang::Es) => {
            "archivo managed editado: se conserva para no perder cambios del usuario"
        }
        (K::Modified, Lang::En) => "user-edited managed file: kept to avoid losing changes",
        (K::HookReferenced, Lang::Es) => {
            "un hook de git, un script de package.json/Makefile o un workflow a\u{fa}n lo invoca; se conserva"
        }
        (K::HookReferenced, Lang::En) => {
            "a git hook, a package.json/Makefile script or a workflow still invokes it; kept"
        }
        (K::SettingsReferenced, Lang::Es) => {
            "un settings.json o config.toml que este render no reescribi\u{f3} a\u{fa}n lo registra; se conserva"
        }
        (K::SettingsReferenced, Lang::En) => {
            "a settings.json or config.toml this render did not rewrite still registers it; kept"
        }
        (K::NativeHookDeclared, Lang::Es) => {
            "el plugin declara nativeHook: true en navori.config.json; se conserva por si tu hook nativo lo llama"
        }
        (K::NativeHookDeclared, Lang::En) => {
            "the plugin declares nativeHook: true in navori.config.json; kept in case your native hook calls it"
        }
        (K::Foreign, Lang::Es) => {
            "sin marcador de navori: no puedo confirmar que sea nuestro, as\u{ed} que no lo toco"
        }
        (K::Foreign, Lang::En) => {
            "no navori marker: we cannot confirm it is ours, so we leave it alone"
        }
    }
}

/// `render.previewHint`.
#[must_use]
pub const fn render_preview_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "corre 'navori render --apply' para escribir",
        Lang::En => "run 'navori render --apply' to write",
    }
}

/// `render.upToDate`.
#[must_use]
pub const fn render_up_to_date(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Al d\u{ed}a",
        Lang::En => "Up to date",
    }
}

/// `render.upToDateHint`.
#[must_use]
pub const fn render_up_to_date_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "nada que aplicar",
        Lang::En => "nothing to apply",
    }
}

/// `render.skippedWord`.
#[must_use]
pub const fn render_skipped_word(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Con omisiones",
        Lang::En => "Files skipped",
    }
}

/// `render.skippedOutro(count)`.
#[must_use]
pub fn render_skipped_outro(lang: Lang, count: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{count} archivo(s) que render se neg\u{f3} a sobrescribir \u{2014} el espejo NO est\u{e1} al d\u{ed}a; aj\u{fa}stalos a mano o mu\u{e9}velos aparte y corre 'navori render --apply'"
        ),
        Lang::En => format!(
            "{count} file(s) render refused to overwrite \u{2014} the mirror is NOT up to date; adjust them by hand or move them aside and run 'navori render --apply'"
        ),
    }
}

/// Rust-only (#1660): `command` (`render`/`sync`/`remove`) refused because managed files hold
/// unresolved git conflict markers.
#[must_use]
pub fn conflict_markers_refusal(lang: Lang, command: &str) -> String {
    match lang {
        Lang::Es => format!(
            "{command} se neg\u{f3}: hay marcadores de conflicto de git sin resolver en archivos gestionados. Resu\u{e9}lvelos con git y vuelve a correr 'navori {command}' (con tus mismos flags); --force no lo omite"
        ),
        Lang::En => format!(
            "{command} refused: unresolved git conflict markers in managed files. Resolve them with git and run 'navori {command}' again with the same flags; --force does not bypass it"
        ),
    }
}

/// `render.langFallback(list)`.
#[must_use]
pub fn render_lang_fallback(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Fallback a espa\u{f1}ol para: {list} (versi\u{f3}n en ingl\u{e9}s a\u{fa}n no disponible)"
        ),
        Lang::En => {
            format!("Language fallback to Spanish for: {list} (English version not available yet)")
        }
    }
}

/// `render.rootLabel`: the same word in both languages.
pub const RENDER_ROOT_LABEL: &str = "root";

/// `render.workspaceLabel`: the same word in both languages.
pub const RENDER_WORKSPACE_LABEL: &str = "workspace";

/// `render.langFallbackWs(ws, list)`.
#[must_use]
pub fn render_lang_fallback_ws(lang: Lang, workspace: &str, list: &str) -> String {
    format!("[{workspace}] {}", render_lang_fallback(lang, list))
}

/// `sync.workspaceRequiresMonorepo`.
#[must_use]
pub const fn workspace_requires_monorepo(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "--workspace requiere un monorepo con workspaces declarados; este config no tiene. Corre 'navori scan' primero."
        }
        Lang::En => {
            "--workspace requires a monorepo with declared workspaces; this config has none. Run 'navori scan' first."
        }
    }
}

/// `sync.workspaceNotFound(name, known)`.
#[must_use]
pub fn workspace_not_found(lang: Lang, name: &str, known: &str) -> String {
    match lang {
        Lang::Es => format!("Workspace '{name}' no encontrado. Conocidos: {known}"),
        Lang::En => format!("Workspace '{name}' not found. Known: {known}"),
    }
}

/// `render.orphanedWorkspaces(count, list)`.
#[must_use]
pub fn render_orphaned_workspaces(lang: Lang, count: usize, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Workspaces declarados en config pero ausentes en disco ({count}) \u{2014} no se renderizaron (evita resucitar dirs borrados). Corre 'navori scan' o quita del config:\n{list}"
        ),
        Lang::En => format!(
            "Workspaces declared in config but missing on disk ({count}) \u{2014} not rendered (avoids resurrecting deleted dirs). Run 'navori scan' or remove them from config:\n{list}"
        ),
    }
}

/// `render.downgradeWarning({ count, newest, ids })`.
#[must_use]
pub fn render_downgrade_warning(lang: Lang, count: usize, newest: &str, ids: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Tu CLI est\u{e1} detr\u{e1}s del repo: {count} bloque(s) los escribi\u{f3} una navori m\u{e1}s nueva (hasta {newest}). Los preserv\u{e9} sin tocar para no degradarlos. Actualiza tu CLI para volver a gestionarlos: npm i -g navori@latest\n  {ids}"
        ),
        Lang::En => format!(
            "Your CLI is behind the repo: {count} block(s) were written by a newer navori (up to {newest}). They were preserved untouched to avoid downgrading them. Update your CLI to manage them again: npm i -g navori@latest\n  {ids}"
        ),
    }
}

/// `engine.qualityGateHookSkipped`.
#[must_use]
pub const fn quality_gate_hook_skipped(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "quality-gate hook omitido: config.qualityGate.fast no est\u{e1} definido",
        Lang::En => "quality-gate hook skipped: config.qualityGate.fast is not set",
    }
}

/// `engine.libraryRemovedFromRegistry`.
#[must_use]
pub fn library_removed_from_registry(lang: Lang, id: &str, successors: &[&str]) -> String {
    let now = successors.join(", ");
    match (lang, successors.is_empty()) {
        (Lang::Es, false) => format!(
            "project.libraries/extraLibraries: '{id}' fue retirada del registro (ahora: {now}) y su skill se elimina de disco. Corre 'navori refresh' para re-detectar las sucesoras."
        ),
        (Lang::Es, true) => format!(
            "project.libraries/extraLibraries: '{id}' fue retirada del registro y su skill se elimina de disco. Corre 'navori refresh' para limpiar la selecci\u{f3}n."
        ),
        (Lang::En, false) => format!(
            "project.libraries/extraLibraries: '{id}' was retired from the registry (now: {now}) and its skill is removed from disk. Run 'navori refresh' to re-detect the successors."
        ),
        (Lang::En, true) => format!(
            "project.libraries/extraLibraries: '{id}' was retired from the registry and its skill is removed from disk. Run 'navori refresh' to clean the selection."
        ),
    }
}

/// `engine.libraryUnknownInRegistry`.
#[must_use]
pub fn library_unknown_in_registry(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => format!(
            "project.libraries/extraLibraries: '{id}' no existe en el registro de esta versi\u{f3}n del CLI; se omite. Corre 'navori refresh' para re-detectar librer\u{ed}as."
        ),
        Lang::En => format!(
            "project.libraries/extraLibraries: '{id}' is unknown to this CLI version's registry; skipped. Run 'navori refresh' to re-detect libraries."
        ),
    }
}

/// `engine.markerlessCollision(path, keys, backup)`.
#[must_use]
pub fn markerless_collision(
    lang: Lang,
    path: &str,
    keys: &[String],
    backup: Option<&str>,
) -> String {
    let list = keys.join(", ");
    match lang {
        Lang::Es => format!(
            "{path} ya exist\u{ed}a sin marcador de navori: navori lo adopta por nombre. {}Tu cuerpo y las keys ajenas se conservan.{}",
            if keys.is_empty() {
                "No sobrescribe keys de frontmatter existentes. ".to_owned()
            } else {
                format!("Sobrescribe las keys de frontmatter: {list}. ")
            },
            backup.map_or_else(String::new, |b| format!(" Respaldo del original: {b}")),
        ),
        Lang::En => format!(
            "{path} already existed without a navori marker: navori adopts it by name. {}Your body and unrelated keys are preserved.{}",
            if keys.is_empty() {
                "It overwrites no existing frontmatter keys. ".to_owned()
            } else {
                format!("It overwrites the frontmatter keys: {list}. ")
            },
            backup.map_or_else(String::new, |b| format!(" Original backed up at: {b}")),
        ),
    }
}

/// `engine.localSkillMissing`.
#[must_use]
pub fn local_skill_missing(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Skill project-local '{id}' declarada en project.localSkills, pero ausente de .claude/skills/{id}/SKILL.md."
        ),
        Lang::En => format!(
            "Project-local skill '{id}' declared in project.localSkills, but absent from .claude/skills/{id}/SKILL.md."
        ),
    }
}

/// `engine.mcpJsonNotObject`.
#[must_use]
pub const fn mcp_json_not_object(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            ".mcp.json no es un objeto JSON \u{2014} no se puede fusionar. Se dejó intacto; corre 'navori render --force --apply' para regenerar."
        }
        Lang::En => {
            ".mcp.json is not a JSON object \u{2014} cannot merge. Left untouched; run 'navori render --force --apply' to regenerate."
        }
    }
}

/// `engine.blockFromNewerNavori`.
#[must_use]
pub fn block_from_newer_navori(lang: Lang, version: Option<&str>) -> String {
    let version = version.unwrap_or("?");
    match lang {
        Lang::Es => format!(
            "bloque escrito por una navori más nueva ({version}); no lo toqué. Actualiza tu CLI: npm i -g navori@latest"
        ),
        Lang::En => format!(
            "block written by a newer navori ({version}); left untouched. Update your CLI: npm i -g navori@latest"
        ),
    }
}

/// `engine.proseNoClaudeInfra`.
#[must_use]
pub const fn prose_no_claude_infra(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "No replica la infraestructura específica de Claude Code: orquestación de subagentes (Agent tool), hooks (quality-gate/guard-destructive) y reglas de permisos. Configúralos en tu herramienta si las necesitas."
        }
        Lang::En => {
            "Does not replicate Claude Code-specific infrastructure: subagent orchestration (Agent tool), hooks (quality-gate/guard-destructive) and permission rules. Configure them in your tool if you need them."
        }
    }
}

/// `engine.prosePluginBlocksOmitted(list)`.
#[must_use]
pub fn prose_plugin_blocks_omitted(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Bloques de plugins omitidos por asumir infraestructura de Claude Code: {list}."
        ),
        Lang::En => {
            format!("Plugin blocks omitted because they assume Claude Code infrastructure: {list}.")
        }
    }
}

/// `engine.proseModelAssignmentOmitted`.
#[must_use]
pub const fn prose_model_assignment_omitted(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "La asignación de modelo por agente (config.models) no aplica fuera de Claude Code; se omitió."
        }
        Lang::En => {
            "Per-agent model assignment (config.models) doesn't apply outside Claude Code; omitted."
        }
    }
}

/// `engine.renderFailedWriting(label, path, detail)`.
#[must_use]
pub fn render_failed_writing(lang: Lang, label: Option<&str>, path: &str, detail: &str) -> String {
    match (lang, label) {
        (Lang::Es, Some(label)) => {
            format!("El render {label} fall\u{f3} escribiendo {path}: {detail}")
        }
        (Lang::Es, None) => format!("El render fall\u{f3} escribiendo {path}: {detail}"),
        (Lang::En, Some(label)) => format!("The {label} render failed writing {path}: {detail}"),
        (Lang::En, None) => format!("The render failed writing {path}: {detail}"),
    }
}

/// One refused path of the containment rule (`removal`: the verb is "remove", else "write").
#[must_use]
pub fn containment_refused(
    lang: Lang,
    removal: bool,
    rel: &str,
    reason: crate::contain::Reason,
) -> String {
    use crate::contain::Reason;
    match lang {
        Lang::En => {
            let verb = if removal { "remove" } else { "write" };
            let why = match reason {
                Reason::Outside => "the path resolves outside the repository",
                Reason::Link => "the destination is a symbolic link",
                Reason::GitDir => "the path is inside the git directory",
                Reason::Unresolved => "the path could not be resolved",
            };
            format!("Refused to {verb} {rel}: {why}.")
        }
        Lang::Es => {
            let verb = if removal { "borrar" } else { "escribir" };
            let why = match reason {
                Reason::Outside => "la ruta resuelve fuera del repositorio",
                Reason::Link => "el destino es un enlace simb\u{f3}lico",
                Reason::GitDir => "la ruta est\u{e1} dentro del directorio git",
                Reason::Unresolved => "no se pudo resolver la ruta",
            };
            format!("Se rechaz\u{f3} {verb} {rel}: {why}.")
        }
    }
}

/// The single hint after the refused paths of the containment rule.
#[must_use]
pub const fn containment_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Replace the link with a regular file or directory inside the repository (a linked .git/hooks directory is refused too) and run the command again."
        }
        Lang::Es => {
            "Reemplaza el enlace por un archivo o directorio regular dentro del repositorio (un directorio .git/hooks enlazado tambi\u{e9}n se rechaza) y vuelve a ejecutar el comando."
        }
    }
}

/// `engine.backupAvailableAt(path)`.
#[must_use]
pub fn backup_available_at(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(" Backup pre-escritura disponible en: {path}"),
        Lang::En => format!(" Backup available (pre-write) at: {path}"),
    }
}

/// `engine.managedBlocksOutOfOrder`.
#[must_use]
pub const fn managed_blocks_out_of_order(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "CLAUDE.md: los bloques managed están fuera del orden canónico, pero hay texto tuyo intercalado entre bloques, así que no los reordené. Mueve ese texto arriba del primer bloque managed o abajo del último para que navori pueda ordenarlos."
        }
        Lang::En => {
            "CLAUDE.md: the managed blocks are out of canonical order, but there's text of yours interleaved between blocks, so I didn't reorder them. Move that text above the first managed block or below the last one so navori can order them."
        }
    }
}

/// `blocks.agentsIndex`: `(heading, intro)`.
#[must_use]
pub const fn agents_index(lang: Lang) -> (&'static str, &'static str) {
    match lang {
        Lang::Es => (
            "## Agentes disponibles",
            "Subagentes que puedes lanzar con la herramienta `Agent` (tú eres el orquestador; ve \"## Role: orchestrator\"). La investigación y la revisión son de solo lectura → paraleliza sin miedo.",
        ),
        Lang::En => (
            "## Available agents",
            "Subagents you can spawn via the `Agent` tool (you are the orchestrator; see \"## Role: orchestrator\"). Research and review are read-only → parallelize them freely.",
        ),
    }
}

/// `blocks.agentsIndex.when[id]`.
#[must_use]
pub fn agent_when(lang: Lang, id: &str) -> Option<&'static str> {
    let es = lang == Lang::Es;
    Some(match id {
        "implementer" if es => {
            "Escribe código y tests para UNA tarea bien acotada. Úsalo proactivamente cuando el cambio toque 4+ archivos o 2+ no triviales."
        }
        "implementer" => {
            "Writes code and tests for ONE well-scoped task. Use proactively when a change touches 4+ files or 2+ non-trivial ones."
        }
        "reviewer" if es => {
            "Valida un diff (APPROVED / CHANGES_REQUESTED). Úsalo en áreas críticas o nivel 2+, tras el implementer."
        }
        "reviewer" => {
            "Validates a diff (APPROVED / CHANGES_REQUESTED). Use for critical areas or level 2+, after the implementer."
        }
        "scout" if es => {
            "Reconocimiento de solo lectura: mapea un área o responde una pregunta acotada, con evidencia citada. Úsalo cuando una sub-pregunta convenga correr en paralelo, o una lectura convenga aislar del contexto de quien coordina."
        }
        "scout" => {
            "Read-only reconnaissance: maps an area or answers a scoped question, with cited evidence. Use when a sub-question is worth running in parallel, or a read is worth isolating from the coordinator context."
        }
        "auditor" if es => {
            "Auditoría de solo lectura con veredicto: área (seguridad, rendimiento, SOLID), ticket complejo o challenge de una propuesta, sin veredicto en el challenge. Úsalo cuando toque auditar un área o un ticket crítico, o antes de refactorizar sin ticket."
        }
        "auditor" => {
            "Read-only audit with a verdict: an area (security, performance, SOLID), a complex ticket, or a challenge of a proposed solution, no verdict on a challenge. Use when auditing an area or a critical ticket, or before refactoring one with no ticket."
        }
        "scribe" if es => {
            "Serializa evidencia estructurada en artefactos Markdown de handoff. Úsalo después de que un productor termine y antes de que su consumidor lea el artefacto."
        }
        "scribe" => {
            "Serializes structured evidence into Markdown handoff artifacts. Use after a producer completes and before its consumer reads the artifact."
        }
        "architect" if es => {
            "Propone qué construir y por qué, aplicando `solution-design`; no emite veredicto ni descompone. Úsalo cuando se dispare la fila arquitectónica, antes de descomponer en tareas."
        }
        "architect" => {
            "Proposes what to build and why, applying `solution-design`; issues no verdict and doesn't decompose. Use when the architectural row fires, before decomposing into tasks."
        }
        _ => return None,
    })
}

/// `tc(lang).blocks.projectContext`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectContext(pub Lang);

impl ProjectContext {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    /// `heading`.
    #[must_use]
    pub fn heading(self) -> &'static str {
        if self.es() {
            "## Contexto del proyecto"
        } else {
            "## Project context"
        }
    }

    /// `intro`.
    #[must_use]
    pub fn intro(self) -> &'static str {
        if self.es() {
            "Reglas activas derivadas de tu config (`project.*`). Aplican a todos los agentes."
        } else {
            "Active rules derived from your config (`project.*`). They apply to all agents."
        }
    }

    /// `stageGreenfield`, `stageProduction` or `stageMigration`.
    #[must_use]
    pub fn stage(self, posture: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match posture {
            "greenfield" if es => {
                "- **Etapa:** greenfield — favorece velocidad y menos ceremonia, pero el quality gate igual debe pasar."
            }
            "greenfield" => {
                "- **Stage:** greenfield — favor speed and less ceremony, but the quality gate must still pass."
            }
            "production" if es => {
                "- **Etapa:** en producción — favorece NO romper con regresiones. Los cambios de alto radio de impacto necesitan validación humana antes de mergear."
            }
            "production" => {
                "- **Stage:** in production — favor NOT breaking regressions. High-blast-radius changes need human validation before merging."
            }
            "migration" if es => {
                "- **Etapa:** migración legacy — cuida la compatibilidad legacy↔nuevo. El reviewer marca CRITICAL cuando un cambio lee de un lado y escribe en el otro."
            }
            "migration" => {
                "- **Stage:** legacy migration — watch legacy↔new compatibility. The reviewer flags CRITICAL when a change reads from one side and writes to the other."
            }
            _ => return None,
        })
    }

    /// `migrationRow`.
    #[must_use]
    pub fn migration_row(self, domain: &str, preferred: &str, legacy: &str) -> String {
        if self.es() {
            format!(
                "- **{domain} (migración):** en código nuevo usa `{preferred}`. `{legacy}` es legacy — no lo agregues; si tocas un módulo que lo usa, migra ese módulo completo (no mezcles ambos en el mismo archivo). El reviewer marca HIGH cualquier uso nuevo de `{legacy}`."
            )
        } else {
            format!(
                "- **{domain} (migration):** in new code use `{preferred}`. `{legacy}` is legacy — don't add it; if you touch a module that uses it, migrate that whole module (don't mix both in the same file). The reviewer flags HIGH any new use of `{legacy}`."
            )
        }
    }

    /// `rigorStrict` or `rigorPragmatic`.
    #[must_use]
    pub fn rigor(self, rigor: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match rigor {
            "strict" if es => {
                "- **Rigor de revisión:** estricto — el reviewer bloquea APPROVED también con issues de confianza 65-79, no solo ≥80."
            }
            "strict" => {
                "- **Review rigor:** strict — the reviewer blocks APPROVED on confidence 65-79 issues too, not only ≥80."
            }
            "pragmatic" if es => {
                "- **Rigor de revisión:** pragmático — el reviewer bloquea solo issues ≥80; el resto queda como nota informativa."
            }
            "pragmatic" => {
                "- **Review rigor:** pragmatic — the reviewer blocks only ≥80 issues; the rest stays as an informative note."
            }
            _ => return None,
        })
    }

    /// `architecture`.
    #[must_use]
    pub fn architecture(self, rule: &str) -> String {
        if self.es() {
            format!(
                "- **Arquitectura:** el código nuevo DEBE seguir `{rule}`. El reviewer marca las desviaciones como HIGH."
            )
        } else {
            format!(
                "- **Architecture:** new code MUST follow `{rule}`. The reviewer flags deviations as HIGH."
            )
        }
    }

    /// `criticalAreas`.
    #[must_use]
    pub fn critical_areas(self, list: &str) -> String {
        if self.es() {
            format!("- **Áreas críticas** (revisión extra, severidad +1): {list}.")
        } else {
            format!("- **Critical areas** (extra review, severity +1): {list}.")
        }
    }

    /// `testsAlways`, `testsWhenApplicable` or `testsNone`.
    #[must_use]
    pub fn tests(self, policy: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match policy {
            "always" if es => {
                "- **Tests:** el código nuevo DEBE incluir tests. El reviewer bloquea APPROVED si faltan."
            }
            "always" => {
                "- **Tests:** new code MUST ship with tests. The reviewer blocks APPROVED if they're missing."
            }
            "when-applicable" if es => {
                "- **Tests:** exige tests para lógica no trivial; opcionales para código simple."
            }
            "when-applicable" => {
                "- **Tests:** require tests for non-trivial logic; optional for simple code."
            }
            "none" if es => "- **Tests:** el repo no exige tests para código nuevo.",
            "none" => "- **Tests:** the repo doesn't require tests for new code.",
            _ => return None,
        })
    }

    /// `testsExclude`.
    #[must_use]
    pub fn tests_exclude(self, list: &str) -> String {
        if self.es() {
            format!(
                "- **Suites fuera de esa regla:** {list}. Se mantienen a mano — un cambio de código no exige actualizarlas, y el reviewer no bloquea por ellas."
            )
        } else {
            format!(
                "- **Suites outside that rule:** {list}. They are maintained by hand — a code change does not require updating them, and the reviewer does not block on them."
            )
        }
    }
}

/// `engine.pluginLoadFailedCodex(id, reason)`.
#[must_use]
pub fn plugin_load_failed_codex(lang: Lang, id: &str, reason: &str) -> String {
    match lang {
        Lang::Es => format!("Plugin '{id}' no pudo cargarse para Codex: {reason}."),
        Lang::En => format!("Plugin '{id}' couldn't be loaded for Codex: {reason}."),
    }
}

/// `engine.presetNotFoundCodex(preset)`.
#[must_use]
pub fn preset_not_found_codex(lang: Lang, preset: &str) -> String {
    match lang {
        Lang::Es => format!("Preset '{preset}' no encontrado; Codex usar\u{e1} solo el core."),
        Lang::En => format!("Preset '{preset}' not found; Codex will use the core only."),
    }
}

/// `engine.keptOrphanCodex(path, reason)` for the reasons an orphan scan gives.
#[must_use]
pub fn kept_orphan_codex(lang: Lang, path: &str, reason: &str) -> String {
    let (prefix, why) = match lang {
        Lang::Es => (
            "conservado",
            match reason {
                "newer" => {
                    "lo escribi\u{f3} una versi\u{f3}n de navori m\u{e1}s nueva que este CLI; no se revierte"
                }
                "modified" => "archivo managed editado; se conserva para no perder cambios",
                "hook-referenced" => {
                    "un hook de git, un script o un workflow a\u{fa}n lo invoca; se conserva"
                }
                "settings-referenced" => {
                    "un config.toml/settings.json que este render no reescribi\u{f3} a\u{fa}n lo registra; se conserva"
                }
                "native-hook-declared" => {
                    "el plugin declara nativeHook: true; se conserva por si tu hook nativo lo llama"
                }
                _ => {
                    "no lleva marcador de navori (ajeno); nunca se borra sin probar que navori lo escribi\u{f3}"
                }
            },
        ),
        Lang::En => (
            "kept",
            match reason {
                "newer" => "written by a navori newer than this CLI; not rolled back",
                "modified" => "user-edited managed file; kept to avoid losing changes",
                "hook-referenced" => "a git hook, a script or a workflow still invokes it; kept",
                "settings-referenced" => {
                    "a config.toml/settings.json this render did not rewrite still registers it; kept"
                }
                "native-hook-declared" => {
                    "the plugin declares nativeHook: true; kept in case your native hook calls it"
                }
                _ => {
                    "carries no navori marker (foreign); never deleted without proof navori wrote it"
                }
            },
        ),
    };
    format!("{prefix} {path} \u{2014} {why}")
}

/// `engine.codexResidualPluginHook(path)`.
#[must_use]
pub fn codex_residual_plugin_hook(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "ALERTA: {path} conserva un registro de plugin deshabilitado en .codex/config.toml; el hook puede seguir activo y no es confiable. Revisa el archivo y el script manualmente."
        ),
        Lang::En => format!(
            "WARNING: {path} retains a disabled plugin registration in .codex/config.toml; the hook may remain active and is untrusted. Review the config and script manually."
        ),
    }
}

/// `engine.codexPluginScriptChanged(path)`.
#[must_use]
pub fn codex_plugin_script_changed(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "REVISAR TRUST: cambi\u{f3} el contenido de {path}; el hash del registro Codex no cubre el script. Revisa el script antes de ejecutar o aprobar el hook."
        ),
        Lang::En => format!(
            "TRUST REVIEW: {path} content changed; the Codex registration hash does not cover script bytes. Review the script before running or approving the hook."
        ),
    }
}

/// `engine.codexTrustCommandHint(minVersion)`.
#[must_use]
pub fn codex_trust_command_hint(lang: Lang, min_version: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Requiere Codex CLI >= {min_version}. Corre 'navori codex trust' para revisar y aprobar los hooks."
        ),
        Lang::En => format!(
            "Requires Codex CLI >= {min_version}. Run 'navori codex trust' to review and approve the hooks."
        ),
    }
}

/// `engine.codexRulesSummary(notBash, innerWildcard, narrowed)`.
#[must_use]
pub fn codex_rules_summary(
    lang: Lang,
    not_bash: usize,
    inner_wildcard: usize,
    narrowed: usize,
) -> String {
    let dropped = not_bash + inner_wildcard;
    match lang {
        Lang::Es => format!(
            ".codex/rules/navori.rules: {dropped} regla(s) omitida(s) ({not_bash} no-Bash, {inner_wildcard} con comod\u{ed}n interno) y {narrowed} acotada(s) en prompt/forbidden (comod\u{ed}n pegado al \u{fa}ltimo token) \u{2014} lista completa en 'navori render --json'."
        ),
        Lang::En => format!(
            ".codex/rules/navori.rules: {dropped} rule(s) dropped ({not_bash} non-Bash, {inner_wildcard} with an inner wildcard) and {narrowed} narrowed on prompt/forbidden (wildcard glued to the last token) \u{2014} full list in 'navori render --json'."
        ),
    }
}

/// `engine.agentsMdRedundantWithCodex`.
#[must_use]
pub const fn agents_md_redundant_with_codex(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "El engine 'agents-md' es redundante junto a 'codex'; Codex ser\u{e1} el \u{fa}nico due\u{f1}o de AGENTS.md."
        }
        Lang::En => {
            "The 'agents-md' engine is redundant alongside 'codex'; Codex will be the sole owner of AGENTS.md."
        }
    }
}

/// `common.noConfig(path)`.
#[must_use]
pub fn common_no_config(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!("No hay navori.config.json en {path}. Corre 'navori init' primero."),
        Lang::En => format!("No navori.config.json at {path}. Run 'navori init' first."),
    }
}

/// The config at `path` is not one the native reader accepts. New in the port: the pin prints the
/// zod message.
#[must_use]
pub fn common_config_invalid(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!("{path} no es una configuraci\u{f3}n v\u{e1}lida de navori."),
        Lang::En => format!("{path} is not a valid navori configuration."),
    }
}

/// `tc(lang).status`: the strings `status` (and `doctor`'s footer) print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status(pub Lang);

impl Status {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.es() { es } else { en }
    }

    /// `nextRender`.
    #[must_use]
    pub fn next_render(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' para generar los archivos de los engines configurados.",
            "Run 'navori render --apply' to generate files for the configured engines.",
        )
    }

    /// `nextMissingPlugins(count)`.
    #[must_use]
    pub fn next_missing_plugins(self, count: usize) -> String {
        if self.es() {
            format!("Resuelve {count} plugin(s) faltante(s): instálalos o quítalos del config.")
        } else {
            format!(
                "Resolve {count} missing plugin(s): install them or remove them from the config."
            )
        }
    }

    /// `nextContentDrift`.
    #[must_use]
    pub fn next_content_drift(self) -> &'static str {
        self.pick(
            "Corre 'navori sync --interactive' para resolver bloques editados a mano.",
            "Run 'navori sync --interactive' to resolve manually edited blocks.",
        )
    }

    /// `nextDowngradeDrift`.
    #[must_use]
    pub fn next_downgrade_drift(self) -> &'static str {
        self.pick(
            "Tu CLI navori está desactualizado (los bloques en disco son más nuevos): actualízalo con 'npm i -g navori@latest'. Render no los retrocede.",
            "Your navori CLI is out of date (on-disk blocks are newer): update it with 'npm i -g navori@latest'. Render won't roll them back.",
        )
    }

    /// `nextReorder`.
    #[must_use]
    pub fn next_reorder(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' para reordenar los bloques de CLAUDE.md al orden canónico.",
            "Run 'navori render --apply' to reorder CLAUDE.md blocks into canonical order.",
        )
    }

    /// `nextInterleaved(lead)`.
    #[must_use]
    pub fn next_interleaved(self, lead: &str) -> String {
        if self.es() {
            format!(
                "Mueve el texto que tienes entre bloques managed de CLAUDE.md arriba del primer bloque o abajo del último{lead}; luego corre 'navori render --apply' para reordenarlos."
            )
        } else {
            format!(
                "Move your text between managed CLAUDE.md blocks above the first block or below the last{lead}; then run 'navori render --apply' to reorder them."
            )
        }
    }

    /// `nextInterleavedLead(id, pos, total)`.
    #[must_use]
    pub fn next_interleaved_lead(self, id: &str, pos: usize, total: usize) -> String {
        if self.es() {
            format!(" (p.ej. '{id}' está en posición {pos} de {total} y debería ir 1º)")
        } else {
            format!(" (e.g. '{id}' is at position {pos} of {total} and should be 1st)")
        }
    }

    /// `nextLegacyAgents(count, names)`.
    #[must_use]
    pub fn next_legacy_agents(self, count: usize, names: &str) -> String {
        if self.es() {
            format!(
                "Archiva o borra {count} agente(s) legacy ({names}); navori ya provee sus equivalentes canónicos."
            )
        } else {
            format!(
                "Archive or delete {count} legacy agent(s) ({names}); navori already provides their canonical replacements."
            )
        }
    }

    /// `nextRenderPending(count)`.
    #[must_use]
    pub fn next_render_pending(self, count: usize) -> String {
        if self.es() {
            format!(
                "Un render cambiaría {count} archivo(s)/bloque(s): corre 'navori render' para previsualizar y 'navori render --apply' para aplicar."
            )
        } else {
            format!(
                "A render would change {count} file(s)/block(s): run 'navori render' to preview and 'navori render --apply' to apply."
            )
        }
    }

    /// `renderPendingRow(count)`.
    #[must_use]
    pub fn render_pending_row(self, count: usize) -> String {
        if self.es() {
            format!("{count} por escribir/borrar (ver 'navori render')")
        } else {
            format!("{count} to write/remove (see 'navori render')")
        }
    }

    /// `allCurrent`.
    #[must_use]
    pub fn all_current(self) -> &'static str {
        self.pick(
            "Todo al día — sin acciones pendientes.",
            "Everything is up to date — no pending actions.",
        )
    }

    /// `none`.
    #[must_use]
    pub fn none(self) -> &'static str {
        self.pick("(ninguno)", "(none)")
    }

    /// `present`.
    #[must_use]
    pub fn present(self) -> &'static str {
        self.pick("presente", "present")
    }

    /// `missing`.
    #[must_use]
    pub fn missing(self) -> &'static str {
        self.pick("faltante", "missing")
    }

    /// `statusTitle(cwd)`.
    #[must_use]
    pub fn status_title(self, cwd: &str) -> String {
        if self.es() {
            format!("Estado · {cwd}")
        } else {
            format!("Status · {cwd}")
        }
    }

    /// `nextStepsTitle`.
    #[must_use]
    pub fn next_steps_title(self) -> &'static str {
        self.pick("Próximos pasos", "Next steps")
    }

    /// `issuesFound`.
    #[must_use]
    pub fn issues_found(self) -> &'static str {
        self.pick("Se encontraron problemas", "Issues found")
    }

    /// `ok`.
    #[must_use]
    pub const fn ok(self) -> &'static str {
        "OK"
    }

    /// `distributionRow(parts)`.
    #[must_use]
    pub fn distribution_row(self, parts: &str) -> String {
        if self.es() {
            format!("{parts} — detalle en 'navori doctor'")
        } else {
            format!("{parts} — details in 'navori doctor'")
        }
    }

    /// `distributionRowUncommitted(files)`.
    #[must_use]
    pub fn distribution_row_uncommitted(self, files: usize) -> String {
        if self.es() {
            format!("{files} sin commitear")
        } else {
            format!("{files} uncommitted")
        }
    }

    /// `distributionRowUnpushed(commits)`.
    #[must_use]
    pub fn distribution_row_unpushed(self, commits: u64) -> String {
        if self.es() {
            format!("{commits} sin pushear")
        } else {
            format!("{commits} unpushed")
        }
    }

    /// `distributionRowVsBase(files, ref)`.
    #[must_use]
    pub fn distribution_row_vs_base(self, files: usize, base: &str) -> String {
        if self.es() {
            format!("{files} difieren vs {base}")
        } else {
            format!("{files} differ vs {base}")
        }
    }

    /// `distributionRowBehind(commits, ref)`.
    #[must_use]
    pub fn distribution_row_behind(self, commits: u64, base: &str) -> String {
        if self.es() {
            format!("{commits} commit(s) detrás de {base}")
        } else {
            format!("{commits} commit(s) behind {base}")
        }
    }
}

/// A JS-truthy string: `Some` and not empty.
fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

/// `tc(lang).doctor` (and the one `tc(lang).engine` string `doctor` prints): only the keys the
/// native `doctor` sections use, copied from `lib/i18n.ts` by a generator so both languages stay
/// byte-identical to the TS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Doctor(pub Lang);

impl Doctor {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.es() { es } else { en }
    }

    /// `doctor.noConfigRunInit`.
    #[must_use]
    pub fn no_config_run_init(self, a: &str) -> String {
        if self.es() {
            format!("No hay navori.config.json en {a}. Corre 'navori init' primero.")
        } else {
            format!("No navori.config.json at {a}. Run 'navori init' first.")
        }
    }

    /// `doctor.configNoteTitle`.
    #[must_use]
    pub fn config_note_title(self, a: &str) -> String {
        let _ = self;
        format!("Config · {a}")
    }

    /// `doctor.fsChecksTitle`.
    #[must_use]
    pub fn fs_checks_title(self) -> &'static str {
        self.pick("Filesystem checks", "Filesystem checks")
    }

    /// `doctor.managedBlocksTitle`.
    #[must_use]
    pub fn managed_blocks_title(self, a: &str) -> String {
        if self.es() {
            format!("Bloques managed en CLAUDE.md · {a}")
        } else {
            format!("Managed blocks in CLAUDE.md · {a}")
        }
    }

    /// `doctor.noVersion`.
    #[must_use]
    pub fn no_version(self) -> &'static str {
        self.pick("(sin versión)", "(no version)")
    }

    /// `doctor.unknownSource`.
    #[must_use]
    pub fn unknown_source(self) -> &'static str {
        self.pick("(fuente desconocida)", "(unknown source)")
    }

    /// `doctor.missingPlugins`.
    #[must_use]
    pub fn missing_plugins(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("Plugins declarados en config pero no cargables ({a}):\n{b}")
        } else {
            format!("Plugins declared in config but not loadable ({a}):\n{b}")
        }
    }

    /// `doctor.missingPreset`.
    #[must_use]
    pub fn missing_preset(self, a: &str) -> String {
        if self.es() {
            format!(
                "Preset '{a}' declarado en config pero no existe (ni local en .navori/presets/{a}/ ni bundled) — el render cae al baseline (sin los extras del preset). Corre 'navori preset init {a}', 'navori configure', o usa un preset válido / 'custom'."
            )
        } else {
            format!(
                "Preset '{a}' declared in config but does not exist (neither local in .navori/presets/{a}/ nor bundled) — render falls back to the baseline (without the preset extras). Run 'navori preset init {a}', 'navori configure', or use a valid preset / 'custom'."
            )
        }
    }

    /// `doctor.presetOverride`.
    #[must_use]
    pub fn preset_override(self, a: &str) -> String {
        if self.es() {
            format!(
                "Preset local '{a}' (.navori/presets/{a}/) sombrea el preset oficial del mismo nombre — se usa el local. Renómbralo si el override no es intencional."
            )
        } else {
            format!(
                "Local preset '{a}' (.navori/presets/{a}/) shadows the official preset of the same name — the local one is used. Rename it if the override is unintentional."
            )
        }
    }

    /// `doctor.placeholderName`.
    #[must_use]
    pub fn placeholder_name(self, a: &str) -> String {
        if self.es() {
            format!(
                "El name '{a}' parece un placeholder de scaffold (probablemente heredado del package.json sin renombrar). Edita \"name\" en navori.config.json si no es el nombre real del repo."
            )
        } else {
            format!(
                "The name '{a}' looks like a scaffold placeholder (probably carried over from an un-renamed package.json). Edit \"name\" in navori.config.json if it isn't the repo's real name."
            )
        }
    }

    /// `doctor.nameMismatch`.
    #[must_use]
    pub fn name_mismatch(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "El name '{a}' en navori.config.json no coincide con el directorio del repo ('{b}') — probablemente un harness copiado de otro repo sin actualizar el nombre. Edita \"name\" a '{c}' (la forma kebab-case del directorio, la única que acepta el esquema) si no es intencional."
            )
        } else {
            format!(
                "The name '{a}' in navori.config.json doesn't match the repo directory ('{b}') — likely a harness copied from another repo without updating the name. Edit \"name\" to '{c}' (the directory's kebab-case form, the only shape the schema accepts) if it isn't intentional."
            )
        }
    }

    /// `doctor.orphanedEngineOutputsTitle`.
    #[must_use]
    pub fn orphaned_engine_outputs_title(self, a: &str) -> String {
        if self.es() {
            format!(
                "Outputs huérfanos de engines desactivados · {a} ('navori render --prune --apply' borra de ahí solo los archivos que escribió navori)"
            )
        } else {
            format!(
                "Orphaned outputs from disabled engines · {a} ('navori render --prune --apply' deletes only the files navori wrote in there)"
            )
        }
    }

    /// `doctor.orphanedEngineOutputRow`.
    #[must_use]
    pub fn orphaned_engine_output_row(self, a: &str) -> String {
        if self.es() {
            format!(
                "— del engine '{a}' (no está en engines); el prune solo borra lo que lleve marcador de navori"
            )
        } else {
            format!(
                "— from disabled engine '{a}' (not in engines); the prune only deletes what carries navori's marker"
            )
        }
    }

    /// `doctor.retiredAssetsTitle`.
    #[must_use]
    pub fn retired_assets_title(self, a: &str) -> String {
        if self.es() {
            format!(
                "Archivos de ids retirados en disco · {a} ('navori render --apply' borra los que sean de navori; los ajenos, editados o de una versión más nueva se conservan)"
            )
        } else {
            format!(
                "Retired-id files still on disk · {a} ('navori render --apply' deletes the ones navori wrote; foreign, modified or newer-version ones are kept)"
            )
        }
    }

    /// `doctor.retiredPluginsTitle`.
    #[must_use]
    pub fn retired_plugins_title(self, a: &str) -> String {
        if self.es() {
            format!("Restos de plugins retirados · {a} (avisos; no afectan el veredicto de doctor)")
        } else {
            format!(
                "Retired plugin leftovers · {a} (warnings; they do not affect the doctor verdict)"
            )
        }
    }

    /// `doctor.retiredPluginDeclaredRow`.
    #[must_use]
    pub fn retired_plugin_declared_row(self, id: &str, removed_in: &str) -> String {
        if self.es() {
            format!("{id}: plugin retirado de navori ({removed_in}); quítalo de navori.config.json")
        } else {
            format!(
                "{id}: plugin retired from navori ({removed_in}); remove it from navori.config.json"
            )
        }
    }

    /// `doctor.retiredPluginAssetRow`: `reason` is why render keeps it, `None` when it removes it.
    #[must_use]
    pub fn retired_plugin_asset_row(self, reason: Option<&str>) -> String {
        match (reason, self.es()) {
            (None, true) => {
                "— script de un plugin retirado (se borra en el próximo 'render --apply')"
                    .to_owned()
            }
            (None, false) => {
                "— retired plugin script (removed on the next 'render --apply')".to_owned()
            }
            (Some(reason), true) => {
                format!("— script de un plugin retirado, se conserva: {reason}")
            }
            (Some(reason), false) => format!("— retired plugin script, kept: {reason}"),
        }
    }

    /// `doctor.retiredPluginReferenceRow`.
    #[must_use]
    pub fn retired_plugin_reference_row(self, script: &str, script_missing: bool) -> String {
        match (script_missing, self.es()) {
            (true, true) => format!(
                "— llama a {script}, que ya no existe: este hook va a fallar; quita la llamada"
            ),
            (true, false) => format!(
                "— calls {script}, which no longer exists: this hook will fail; remove the call"
            ),
            (false, true) => format!(
                "— llama a {script} (plugin retirado); por eso se conserva el script; apunta el hook a tu propio comando"
            ),
            (false, false) => format!(
                "— calls {script} (retired plugin); that is why the script is kept; point the hook at your own command"
            ),
        }
    }

    /// `doctor.retiredPluginBlockRow`.
    #[must_use]
    pub fn retired_plugin_block_row(self, a: &str) -> String {
        if self.es() {
            format!(
                "— bloque '{a}' de un plugin retirado; 'render --apply' lo quita si no lo editaste"
            )
        } else {
            format!(
                "— block '{a}' from a retired plugin; 'render --apply' removes it if you did not edit it"
            )
        }
    }

    /// `doctor.retiredAssetRow`.
    #[must_use]
    pub fn retired_asset_row_delete(self, a: &str) -> String {
        if self.es() {
            format!("— sucesor: {a} (se borra en el próximo 'render --apply')")
        } else {
            format!("— successor: {a} (removed on the next 'render --apply')")
        }
    }

    /// `doctor.retiredAssetRow`.
    #[must_use]
    pub fn retired_asset_row_newer(self, a: &str) -> String {
        if self.es() {
            format!("— sucesor: {a} (se conserva: escrito por una versión más nueva)")
        } else {
            format!("— successor: {a} (kept: written by a newer version)")
        }
    }

    /// `doctor.retiredAssetRow`.
    #[must_use]
    pub fn retired_asset_row_modified(self, a: &str) -> String {
        if self.es() {
            format!("— sucesor: {a} (se conserva: archivo managed editado)")
        } else {
            format!("— successor: {a} (kept: user-edited managed file)")
        }
    }

    /// `doctor.retiredAssetRow`.
    #[must_use]
    pub fn retired_asset_row_foreign(self, a: &str) -> String {
        if self.es() {
            format!("— sucesor: {a} (se conserva: ajeno, sin marcador de navori)")
        } else {
            format!("— successor: {a} (kept: foreign, no navori marker)")
        }
    }

    /// `doctor.missingPresetFiles`.
    #[must_use]
    pub fn missing_preset_files(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "Extras del preset '{a}' sin archivo ({b}) — el render fallará al leerlos; créalos o quítalos del manifest:\n{c}"
            )
        } else {
            format!(
                "Extras of preset '{a}' with no file ({b}) — render will fail reading them; create or remove them from the manifest:\n{c}"
            )
        }
    }

    /// `doctor.missingPresetFileRow`.
    #[must_use]
    pub fn missing_preset_file_row(self, a: &str) -> String {
        if self.es() {
            format!("— falta {a}")
        } else {
            format!("— missing {a}")
        }
    }

    /// `doctor.missingLocalSkills`.
    #[must_use]
    pub fn missing_local_skills(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Skills project-local declarados sin archivo ({a}) — crea el .md (o <id>/SKILL.md) o quita el id de project.localSkills:\n{b}"
            )
        } else {
            format!(
                "Project-local skills declared with no file ({a}) — create the .md (or <id>/SKILL.md) or remove the id from project.localSkills:\n{b}"
            )
        }
    }

    /// `doctor.missingLocalSkillRow`.
    #[must_use]
    pub fn missing_local_skill_row(self, a: &str) -> String {
        if self.es() {
            format!(
                "— falta .claude/skills/{a}/SKILL.md (el directorio no es opcional: un .md suelto no carga)"
            )
        } else {
            format!(
                "— missing .claude/skills/{a}/SKILL.md (the directory is not optional: a loose .md never loads)"
            )
        }
    }

    /// `doctor.unknownLibraries`.
    #[must_use]
    pub fn unknown_libraries(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Ids en project.libraries que el registro no conoce ({a}) — su guía no se renderiza y el render borra su skill de disco. Corre 'navori refresh' para re-detectar:\n{b}"
            )
        } else {
            format!(
                "Ids in project.libraries the registry doesn't know ({a}) — their guidance is not rendered and render deletes their skill from disk. Run 'navori refresh' to re-detect:\n{b}"
            )
        }
    }

    /// `doctor.unknownLibraryRemovedRow`.
    #[must_use]
    pub fn unknown_library_removed_row(self, a: &str) -> String {
        if self.es() {
            format!("— retirada del registro; sucesoras: {a}")
        } else {
            format!("— retired from the registry; successors: {a}")
        }
    }

    /// `doctor.unknownLibraryRemovedRow`.
    #[must_use]
    pub fn unknown_library_removed_row_bare(self) -> &'static str {
        self.pick("— retirada del registro", "— retired from the registry")
    }

    /// `doctor.unknownLibraryUnknownRow`.
    #[must_use]
    pub fn unknown_library_unknown_row(self) -> &'static str {
        self.pick(
            "— desconocida para esta versión del CLI",
            "— unknown to this CLI version",
        )
    }

    /// `doctor.excludedBlocksTitle`.
    #[must_use]
    pub fn excluded_blocks_title(self, a: &str) -> String {
        if self.es() {
            format!("Bloques core excluidos · {a} (blocks.exclude)")
        } else {
            format!("Excluded core blocks · {a} (blocks.exclude)")
        }
    }

    /// `doctor.excludedBlockRow`.
    #[must_use]
    pub fn excluded_block_row(self) -> &'static str {
        self.pick(
            "— no se renderiza; si existía, se quita en el próximo render",
            "— not rendered; removed on next render if it was present",
        )
    }

    /// `doctor.nonExcludableBlocks`.
    #[must_use]
    pub fn non_excludable_blocks(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Ids en blocks.exclude que NO son excluibles ({a}) — solo 'orquestacion' y 'sdd' pueden excluirse; estos bloques se siguen renderizando. Quítalos de blocks.exclude:\n{b}"
            )
        } else {
            format!(
                "Ids in blocks.exclude that are NOT excludable ({a}) — only 'orquestacion' and 'sdd' can be excluded; these blocks still render. Drop them from blocks.exclude:\n{b}"
            )
        }
    }

    /// `doctor.nonExcludableBlockRow`.
    #[must_use]
    pub fn non_excludable_block_row(self, a: &str) -> String {
        if self.es() {
            format!("— '{a}' no es excluible; el bloque permanece")
        } else {
            format!("— '{a}' is not excludable; the block stays")
        }
    }

    /// `doctor.unknownExcludedBlocks`.
    #[must_use]
    pub fn unknown_excluded_blocks(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Ids en blocks.exclude que no son bloques core conocidos ({a}) — probablemente un typo; no excluyen nada. Corrígelos o quítalos de blocks.exclude:\n{b}"
            )
        } else {
            format!(
                "Ids in blocks.exclude that are not known core blocks ({a}) — likely a typo; they exclude nothing. Fix or drop them from blocks.exclude:\n{b}"
            )
        }
    }

    /// `doctor.unknownExcludedBlockRow`.
    #[must_use]
    pub fn unknown_excluded_block_row(self, a: &str) -> String {
        if self.es() {
            format!("— '{a}' no coincide con ningún bloque core")
        } else {
            format!("— '{a}' matches no core block")
        }
    }

    /// `doctor.driftContentRow`.
    #[must_use]
    pub fn drift_content_row(self, a: &str) -> String {
        let _ = self;
        format!("({a}, content edited)")
    }

    /// `doctor.driftHarnessRow`.
    #[must_use]
    pub fn drift_harness_row(self) -> &'static str {
        self.pick(
            "(harnessVersion en navori.config.json, adelantado)",
            "(harnessVersion in navori.config.json, ahead)",
        )
    }

    /// `doctor.drift`.
    #[must_use]
    pub fn drift(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!("Drift detectado ({a}) — {b}:\n{c}")
        } else {
            format!("Drift detected ({a}) — {b}:\n{c}")
        }
    }

    /// `doctor.driftHintContent`.
    #[must_use]
    pub fn drift_hint_content(self) -> &'static str {
        self.pick(
            "corre 'navori sync' para resolver conflicts; 'navori render --apply' para restaurar los bloques editados o distintos del asset incluido",
            "run 'navori sync' to resolve conflicts; 'navori render --apply' to restore blocks that were edited or differ from the bundled asset",
        )
    }

    /// `doctor.driftDowngradeRow`.
    #[must_use]
    pub fn drift_downgrade_row(self, a: &str) -> String {
        if self.es() {
            format!("({a}, disco adelantado)")
        } else {
            format!("({a}, disk ahead)")
        }
    }

    /// `doctor.driftHintDowngrade`.
    #[must_use]
    pub fn drift_hint_downgrade(self) -> &'static str {
        self.pick(
            "el bloque en disco es más nuevo que tu CLI; render lo preserva (anti-retroceso), así que actualiza navori (p.ej. 'npm i -g navori@latest')",
            "the on-disk block is newer than your CLI; render preserves it (anti-rollback), so update navori instead (e.g. 'npm i -g navori@latest')",
        )
    }

    /// `doctor.corruptedSettings`.
    #[must_use]
    pub fn corrupted_settings(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Settings.json corrupto ({a}) — corre 'navori render --force --apply' para regenerar desde el bundle (el archivo actual se respalda):\n{b}"
            )
        } else {
            format!(
                "Corrupted settings.json ({a}) — run 'navori render --force --apply' to regenerate from the bundle (the current file is backed up):\n{b}"
            )
        }
    }

    /// `doctor.corruptedSettingsRow`.
    #[must_use]
    pub fn corrupted_settings_row(self, a: &str) -> String {
        if self.es() {
            format!("— JSON inválido: {a}")
        } else {
            format!("— invalid JSON: {a}")
        }
    }

    /// `doctor.missingInvariants`.
    #[must_use]
    pub fn missing_invariants(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Invariantes ausentes en el output ({a}) — una regla load-bearing desapareció; corre 'navori render --apply' o revisa el template:\n{b}"
            )
        } else {
            format!(
                "Invariants missing from the output ({a}) — a load-bearing rule disappeared; run 'navori render --apply' or check the template:\n{b}"
            )
        }
    }

    /// `doctor.missingInvariantRow`.
    #[must_use]
    pub fn missing_invariant_row(self, a: &str) -> String {
        if self.es() {
            format!("— declarado por {a}")
        } else {
            format!("— declared by {a}")
        }
    }

    /// `doctor.malformedMarkers`.
    #[must_use]
    pub fn malformed_markers(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Markers managed malformados ({a}) — navori ya no reconoce esta(s) línea(s) como marcador; el próximo render appendearía un bloque duplicado y dejaría la línea rota. Arréglalas a mano (o bórralas):\n{b}"
            )
        } else {
            format!(
                "Malformed managed markers ({a}) — navori no longer recognizes these line(s) as a marker; the next render would append a duplicate block and leave the line broken. Fix them (or delete them) by hand:\n{b}"
            )
        }
    }

    /// `doctor.malformedMarkerRowUnterminated`.
    #[must_use]
    pub fn malformed_marker_row_unterminated(self) -> &'static str {
        self.pick("— falta el cierre '-->'", "— missing the closing '-->'")
    }

    /// `doctor.malformedMarkerRowMissingId`.
    #[must_use]
    pub fn malformed_marker_row_missing_id(self) -> &'static str {
        self.pick(
            "— sin id=\"…\" justo tras el nombre del marcador",
            "— no id=\"…\" right after the marker name",
        )
    }

    /// `doctor.duplicateMarkers`.
    #[must_use]
    pub fn duplicate_markers(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Bloques managed duplicados ({a}) — un mismo id aparece más de una vez en el archivo; navori solo ve la PRIMERA copia, así que la sobrante queda invisible a render/sync/doctor con contenido posiblemente stale. Elimina la copia sobrante a mano:\n{b}"
            )
        } else {
            format!(
                "Duplicate managed blocks ({a}) — the same id appears more than once in the file; navori only sees the FIRST copy, so the extra one is invisible to render/sync/doctor with possibly stale content. Remove the extra copy by hand:\n{b}"
            )
        }
    }

    /// `doctor.duplicateMarkerRow`.
    #[must_use]
    pub fn duplicate_marker_row(self, a: &str) -> String {
        if self.es() {
            format!("— aparece {a} veces")
        } else {
            format!("— appears {a} times")
        }
    }

    /// `doctor.claudeHookScriptsMissing`.
    #[must_use]
    pub fn claude_hook_scripts_missing(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Scripts de hooks ausentes ({a}) — un hook activo de .claude/settings.json referencia un archivo que no existe, así que el hook truena o no hace nada en cada Bash; corre 'navori render --apply' para regenerarlos:\n{b}"
            )
        } else {
            format!(
                "Missing hook scripts ({a}) — an active hook in .claude/settings.json references a file that doesn't exist, so the hook breaks or no-ops on every Bash; run 'navori render --apply' to regenerate them:\n{b}"
            )
        }
    }

    /// `doctor.claudeHookScriptMissingRow`.
    #[must_use]
    pub fn claude_hook_script_missing_row(self) -> &'static str {
        self.pick(
            "— referenciado por un hook activo pero no existe en disco",
            "— referenced by an active hook but missing on disk",
        )
    }

    /// `doctor.claudeHookScriptsNotExecutable`.
    #[must_use]
    pub fn claude_hook_scripts_not_executable(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Scripts de hooks sin permiso de ejecución ({a}) — Claude no dispara un hook cuyo script no es ejecutable; corre 'navori render --apply' para restaurar el bit +x:\n{b}"
            )
        } else {
            format!(
                "Non-executable hook scripts ({a}) — Claude won't fire a hook whose script lacks the exec bit; run 'navori render --apply' to restore the +x bit:\n{b}"
            )
        }
    }

    /// `doctor.claudeHookScriptNotExecutableRow`.
    #[must_use]
    pub fn claude_hook_script_not_executable_row(self) -> &'static str {
        self.pick(
            "— sin bit de ejecución (+x)",
            "— missing the executable (+x) bit",
        )
    }

    /// `doctor.externalTools`.
    #[must_use]
    pub fn external_tools(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Plugins habilitados con herramienta externa no instalada ({a}) — su protocolo/scan referencia algo que no está disponible en esta máquina:\n{b}"
            )
        } else {
            format!(
                "Enabled plugins with an uninstalled external tool ({a}) — their protocol/scan references something not available on this machine:\n{b}"
            )
        }
    }

    /// `doctor.externalToolRow`.
    #[must_use]
    pub fn external_tool_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("— falta '{a}' en PATH; {b}")
        } else {
            format!("— missing '{a}' in PATH; {b}")
        }
    }

    /// `doctor.externalToolFallbackHow`.
    #[must_use]
    pub fn external_tool_fallback_how(self) -> &'static str {
        self.pick(
            "instala la herramienta y reinicia Claude Code",
            "install the tool and restart Claude Code",
        )
    }

    /// `doctor.externalToolDocsHow`.
    #[must_use]
    pub fn external_tool_docs_how(self, a: &str) -> String {
        if self.es() {
            format!("instálala siguiendo {a}")
        } else {
            format!("install it following {a}")
        }
    }

    /// `doctor.pinnedVersionDrift`.
    #[must_use]
    pub fn pinned_version_drift(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Binarios con versión distinta a la fijada en el manifest ({a}) — la config (env/MCP) está calibrada contra esa versión exacta:\n{b}"
            )
        } else {
            format!(
                "Binaries whose version differs from the manifest's pin ({a}) — its config (env/MCP) is calibrated against that exact version:\n{b}"
            )
        }
    }

    /// `doctor.pinnedVersionDriftRow`.
    #[must_use]
    pub fn pinned_version_drift_row(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!("— instalado {a}, el manifest fija {b}; {c}")
        } else {
            format!("— installed {a}, manifest pins {b}; {c}")
        }
    }

    /// `doctor.versionAdvisories`.
    #[must_use]
    pub fn version_advisories(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Herramientas en una versión con un problema conocido ({a}) — curado en el manifest del plugin; informativo:\n{b}"
            )
        } else {
            format!(
                "Tools on a version with a known problem ({a}) — curated in the plugin manifest; informational:\n{b}"
            )
        }
    }

    /// `doctor.versionAdvisoryRow`.
    #[must_use]
    pub fn version_advisory_row(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!("— instalado {a} < {b}: {c}")
        } else {
            format!("— installed {a} < {b}: {c}")
        }
    }

    /// `doctor.toolUpdates`.
    #[must_use]
    pub fn tool_updates(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Herramientas con una versión estable más nueva ({a}) — según la última consulta en caché; informativo:\n{b}"
            )
        } else {
            format!(
                "Tools with a newer stable release ({a}) — from the last cached lookup; informational:\n{b}"
            )
        }
    }

    /// `doctor.toolUpdateRow`.
    #[must_use]
    pub fn tool_update_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("— instalado {a}, disponible {b}")
        } else {
            format!("— installed {a}, available {b}")
        }
    }

    /// `doctor.toolReleaseUnparseable`.
    #[must_use]
    pub fn tool_release_unparseable(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "No se pudo interpretar la última versión publicada ({a}) — por eso no habrá aviso de actualización para estas herramientas:\n{b}"
            )
        } else {
            format!(
                "Could not read the latest published version ({a}) — so no update notice can fire for these tools:\n{b}"
            )
        }
    }

    /// `doctor.toolReleaseUnparseableRow`.
    #[must_use]
    pub fn tool_release_unparseable_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("— fuente {a}:{b}")
        } else {
            format!("— source {a}:{b}")
        }
    }

    /// `doctor.externalToolCapabilityGaps`.
    #[must_use]
    pub fn external_tool_capability_gaps(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Binarios sin una capacidad que el manifest requiere ({a}) — la versión instalada no soporta lo que su hook/script necesita; '--version' no es confiable, así que el manifest declara la capacidad, no una versión a comparar:\n{b}"
            )
        } else {
            format!(
                "Binaries missing a capability the manifest requires ({a}) — the installed version doesn't support what its hook/script needs; '--version' isn't reliable, so the manifest declares the capability instead of a version to compare:\n{b}"
            )
        }
    }

    /// `doctor.externalToolCapabilityGapRow`.
    #[must_use]
    pub fn external_tool_capability_gap_row(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!("— '{a}' no soporta {b} (necesita >= {c}); {d}")
        } else {
            format!("— '{a}' doesn't support {b} (needs >= {c}); {d}")
        }
    }

    /// `doctor.mcpCoherence`.
    #[must_use]
    pub fn mcp_coherence(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                ".mcp.json incoherente con el manifest del plugin ({a}) — este checkout quedó desalineado; corre 'navori render --apply' para regenerarlo:\n{b}"
            )
        } else {
            format!(
                ".mcp.json incoherent with the plugin's manifest ({a}) — this checkout drifted; run 'navori render --apply' to regenerate it:\n{b}"
            )
        }
    }

    /// `doctor.tgrepIndexStale`.
    #[must_use]
    pub fn tgrep_index_stale(self, age: &str, root_path: &str) -> String {
        if self.es() {
            format!(
                "El índice de tgrep se actualizó hace {age} y no hay servidor corriendo: las búsquedas responden desde ese snapshot congelado, no desde el árbol actual. Corre 'tgrep serve {root_path}' para mantenerlo al día."
            )
        } else {
            format!(
                "The tgrep index was last updated {age} ago and no server is running: searches are answering from that frozen snapshot, not the current tree. Run 'tgrep serve {root_path}' to keep it fresh."
            )
        }
    }

    /// `doctor.codegraphIndexDrift`.
    #[must_use]
    pub fn codegraph_index_drift(self, built: &str, current: &str) -> String {
        if self.es() {
            format!(
                "El índice de codegraph fue construido con el motor {built}, pero el binario instalado es {current}. Corre 'codegraph index' para reconstruirlo con el motor actual."
            )
        } else {
            format!(
                "The codegraph index was built with engine {built}, but the installed binary is {current}. Run 'codegraph index' to rebuild it with the current engine."
            )
        }
    }

    /// `doctor.codegraphWiring`.
    #[must_use]
    pub fn codegraph_wiring(self, n: &str, lines: &str) -> String {
        if self.es() {
            format!(
                "Cableado de codegraph incompleto ({n}) — mídelo solo cuando esté completo:\n{lines}"
            )
        } else {
            format!(
                "Codegraph wiring incomplete ({n}) — measure it only once it is complete:\n{lines}"
            )
        }
    }

    /// `doctor.codegraphDefaultPolicy`.
    #[must_use]
    pub fn codegraph_default_policy(self, evidence: &str) -> String {
        if self.es() {
            format!(
                "Codegraph ya no se activa en instalaciones nuevas con --full tras T31. Tu configuración actual no cambió; es opt-in. Evidencia: {evidence}"
            )
        } else {
            format!(
                "Codegraph is no longer enabled by new --full installs after T31. Your current configuration is unchanged; it is opt-in. Evidence: {evidence}"
            )
        }
    }

    /// `doctor.codegraphIndexRow`.
    #[must_use]
    pub fn codegraph_index_row(self, state: &str) -> String {
        if self.es() {
            format!("— índice: {state}; corre 'codegraph init' o 'codegraph sync' tú mismo")
        } else {
            format!("— index: {state}; run 'codegraph init' or 'codegraph sync' yourself")
        }
    }

    /// `doctor.codegraphNoGrantRow`.
    #[must_use]
    pub fn codegraph_no_grant_row(self) -> &'static str {
        self.pick(
            "— ningún agente tiene mcp__codegraph__codegraph_explore en sus tools",
            "— no agent carries mcp__codegraph__codegraph_explore in its tools",
        )
    }

    /// `doctor.codegraphUngrantedRow`.
    #[must_use]
    pub fn codegraph_ungranted_row(self, agents: &str) -> String {
        if self.es() {
            format!("— sin permiso para llamar a codegraph: {agents}")
        } else {
            format!("— no permission to call codegraph: {agents}")
        }
    }

    /// `doctor.codegraphProjectPathRuleRow`.
    #[must_use]
    pub fn codegraph_project_path_rule_row(self) -> &'static str {
        self.pick(
            "— el bloque de enrutamiento inyectado no menciona la regla de projectPath",
            "— the injected routing block does not state the projectPath rule",
        )
    }

    /// `doctor.mcpCoherenceUnparseable`.
    #[must_use]
    pub fn mcp_coherence_unparseable(self, a: &str) -> String {
        if self.es() {
            format!("— .mcp.json no parsea: {a}")
        } else {
            format!("— .mcp.json doesn't parse: {a}")
        }
    }

    /// `doctor.mcpCoherenceMissingEntry`.
    #[must_use]
    pub fn mcp_coherence_missing_entry(self) -> &'static str {
        self.pick(
            "— falta la entrada del plugin en .mcp.json",
            "— plugin entry missing from .mcp.json",
        )
    }

    /// `doctor.mcpCoherenceCommandMismatch`.
    #[must_use]
    pub fn mcp_coherence_command_mismatch(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("— command no coincide (esperado '{a}', encontrado '{b}')")
        } else {
            format!("— command mismatch (expected '{a}', found '{b}')")
        }
    }

    /// `doctor.optionalTools`.
    #[must_use]
    pub fn optional_tools(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Herramientas opcionales no instaladas ({a}) — el harness funciona con fallback, pero pierde precisión en estos flujos:\n{b}"
            )
        } else {
            format!(
                "Optional tools not installed ({a}) — the harness keeps working with a fallback, but loses precision in these flows:\n{b}"
            )
        }
    }

    /// `doctor.optionalToolRow`.
    #[must_use]
    pub fn optional_tool_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("— falta {a} en PATH; {b}. Mientras tanto, locate-code cae a Grep")
        } else {
            format!("— missing {a} in PATH; {b}. Until then, locate-code falls back to Grep")
        }
    }

    /// `doctor.auditRootOpen`.
    #[must_use]
    pub fn audit_root_open(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "El audit root tiene directorios abiertos a otros usuarios:\n{a}\nVerifica la ruta y repáralo con: {b}"
            )
        } else {
            format!(
                "The audit root has directories open to other users:\n{a}\nVerify the path, then repair with: {b}"
            )
        }
    }

    /// `doctor.gateNotRunnable`.
    #[must_use]
    pub fn gate_not_runnable(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Quality gate declarado pero no ejecutable ({a}) — el gate es lo que sostiene el cierre de cada tarea; si no corre, las fases que dependen de él quedan sin red:\n{b}"
            )
        } else {
            format!(
                "Quality gate declared but not runnable ({a}) — the gate is what closes every task; if it can't run, the phases that lean on it have no net:\n{b}"
            )
        }
    }

    /// `doctor.gateMissingBinaryRow`.
    #[must_use]
    pub fn gate_missing_binary_row(self, a: &str) -> String {
        if self.es() {
            format!("— falta '{a}' en PATH")
        } else {
            format!("— missing '{a}' in PATH")
        }
    }

    /// `doctor.gateMissingScriptRow`.
    #[must_use]
    pub fn gate_missing_script_row(self, a: &str) -> String {
        if self.es() {
            format!("— el script '{a}' no existe en el package.json de ese directorio")
        } else {
            format!("— script '{a}' is not in that directory's package.json")
        }
    }

    /// `doctor.gateMissingDepsRow`.
    #[must_use]
    pub fn gate_missing_deps_row(self, a: &str) -> String {
        if self.es() {
            format!(
                "— sin node_modules en '{a}'; instala dependencias antes de apoyarte en el gate"
            )
        } else {
            format!("— no node_modules in '{a}'; install dependencies before relying on the gate")
        }
    }

    /// `doctor.emptyUserSections`.
    #[must_use]
    pub fn empty_user_sections(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Skills instaladas con su user-section sin llenar ({a}) — cuestan una lectura y solo cubren la capa universal; lo específico de tu stack va en esa sección:\n{b}"
            )
        } else {
            format!(
                "Installed skills with an unfilled user-section ({a}) — they cost a read and only cover the universal layer; your stack's rules belong in that section:\n{b}"
            )
        }
    }

    /// `doctor.emptyUserSectionRow`.
    #[must_use]
    pub fn empty_user_section_row(self, a: &str) -> String {
        if self.es() {
            format!("— plantilla sin tocar en {a}")
        } else {
            format!("— untouched template in {a}")
        }
    }

    /// `doctor.triggerlessSkills`.
    #[must_use]
    pub fn triggerless_skills(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Skills project-local sin condición de disparo en su 'description' ({a}) — el host decide si carga una skill leyendo esa línea, y una que solo dice qué hace no le da con qué comparar: queda instalada pero casi nunca se activa. Agrégale un \"Usar cuando…\" (o \"Use when…\") al inicio. navori no toca el contenido de tus skills, solo te lo señala:\n{b}"
            )
        } else {
            format!(
                "Project-local skills with no activation trigger in their 'description' ({a}) — the host decides whether to load a skill by reading that line, and one that only says what the skill does gives it nothing to match on: the skill is installed but hardly ever fires. Lead the description with \"Use when…\" (or \"Usar cuando…\"). navori never edits your skills' content, it only points this out:\n{b}"
            )
        }
    }

    /// `doctor.triggerlessSkillRow`.
    #[must_use]
    pub fn triggerless_skill_row(self, a: &str) -> String {
        if self.es() {
            format!("— sin \"Usar cuando…\" en {a}")
        } else {
            format!("— no \"Use when…\" in {a}")
        }
    }

    /// `doctor.interpolationArtifacts`.
    #[must_use]
    pub fn interpolation_artifacts(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Restos de interpolación en el árbol renderizado ({a}) — 'render' reescribe solo la zona managed, así que lo que cayó en la zona de usuario se queda ahí aunque arregles el interpolador. Edita esas líneas a mano; borrar el archivo también lo regenera limpio, pero pierdes todo lo que hayas escrito en su zona de usuario:\n{b}"
            )
        } else {
            format!(
                "Interpolation leftovers in the rendered tree ({a}) — 'render' only rewrites the managed zone, so whatever landed in the user zone stays there even after the interpolator is fixed. Edit those lines by hand; deleting the file also regenerates it clean, but you lose everything you wrote in its user zone:\n{b}"
            )
        }
    }

    /// `doctor.interpolationArtifactUnresolvedRow` (`DERIVED_INTERPOLATION_TOKENS` is empty).
    #[must_use]
    pub fn interpolation_artifact_unresolved_row(self, a: &str) -> String {
        if self.es() {
            format!("— '{a}' publicado en la prosa; declara ese campo en navori.config.json")
        } else {
            format!("— '{a}' published in the prose; declare that field in navori.config.json")
        }
    }

    /// `doctor.interpolationArtifactGateRow`.
    #[must_use]
    pub fn interpolation_artifact_gate_row(self) -> &'static str {
        self.pick(
            "— prosa de 'quality gate sin configurar'; corre 'navori configure quality-gate' y vuelve a renderizar",
            "— 'quality gate not configured' prose; run 'navori configure quality-gate' and render again",
        )
    }

    /// `doctor.interpolationArtifactsMore`.
    #[must_use]
    pub fn interpolation_artifacts_more(self, a: &str) -> String {
        if self.es() {
            format!("  … y {a} más")
        } else {
            format!("  … and {a} more")
        }
    }

    /// `doctor.diskUsage`.
    #[must_use]
    pub fn disk_usage(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Uso de disco por encima del umbral ({a}) — nada acota estos directorios en automático; límpialos tú:\n{b}"
            )
        } else {
            format!(
                "Disk usage over threshold ({a}) — nothing bounds these directories automatically; clean them yourself:\n{b}"
            )
        }
    }

    /// `doctor.diskBackupsRow`.
    #[must_use]
    pub fn disk_backups_row(self, a: &str) -> String {
        if self.es() {
            format!("— {a} en backups; corre 'navori backup prune' para podarlos")
        } else {
            format!("— {a} in backups; run 'navori backup prune' to trim them")
        }
    }

    /// `doctor.diskWorktreesRow`.
    #[must_use]
    pub fn disk_worktrees_row(self, a: &str) -> String {
        if self.es() {
            format!(
                "— {a} en worktrees de agente; revisa 'git worktree list' y quita los que sobren con 'git worktree remove <ruta>' (pueden tener trabajo sin commitear; navori nunca los borra solo)"
            )
        } else {
            format!(
                "— {a} in agent worktrees; review 'git worktree list' and drop stale ones with 'git worktree remove <path>' (they may hold uncommitted work; navori never deletes them itself)"
            )
        }
    }

    /// `doctor.progressSize`.
    #[must_use]
    pub fn progress_size(self, a: &str) -> String {
        if self.es() {
            format!(
                "El estado de sesión es demasiado grande — se cae del contexto de arranque:\n{a}"
            )
        } else {
            format!("Session state is too large — it falls out of startup context:\n{a}")
        }
    }

    /// `doctor.progressSizeRow`.
    #[must_use]
    pub fn progress_size_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "— {a} bytes (tope {b}); mueve los checkpoints a progress/history.md y deja solo el estado actual y el siguiente paso"
            )
        } else {
            format!(
                "— {a} bytes (cap {b}); move checkpoints to progress/history.md and keep only the current state and next step"
            )
        }
    }

    /// `doctor.globalClaudeMd`.
    #[must_use]
    pub fn global_claude_md(self, a: &str) -> String {
        if self.es() {
            format!(
                "Tu CLAUDE.md global es demasiado grande — se carga en cada sesión y le quita espacio al contexto del repo:\n{a}"
            )
        } else {
            format!(
                "Your global CLAUDE.md is too large — it loads in every session and crowds out the repo's context:\n{a}"
            )
        }
    }

    /// `doctor.globalClaudeMdRow`.
    #[must_use]
    pub fn global_claude_md_row(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "— {a} caracteres (tope {b}); mueve lo específico de un workspace a su Dominio y quita lo que el repo ya declara (navori nunca edita este archivo)"
            )
        } else {
            format!(
                "— {a} characters (cap {b}); move workspace-specific content to its Dominio and drop what the repo already declares (navori never edits this file)"
            )
        }
    }

    /// `doctor.renderPending`.
    #[must_use]
    pub fn render_pending(self, a: &str) -> String {
        if self.es() {
            format!(
                "Render pendiente: {a} archivo(s) o bloque(s) cambiarían (hooks o doctrina de una versión anterior de navori) — corre 'navori render --apply'"
            )
        } else {
            format!(
                "Render pending: {a} file(s) or block(s) would change (hooks or doctrine from an older navori version) — run 'navori render --apply'"
            )
        }
    }

    /// `doctor.nestedWorktrees`.
    #[must_use]
    pub fn nested_worktrees(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "Worktrees anidados con node_modules propio y eslint en el repo ({a}) — eslint resuelve su configuración subiendo por el árbol, así que una corrida dentro del worktree carga también '{b}' del repo padre y falla con \"couldn't determine the plugin uniquely\". Si eslint corre en un hook de pre-commit, ningún agente puede commitear desde ahí: su rama nunca se publica y lo único que se ve es un worktree abandonado. Cierra el ciclo desde el árbol principal y quita el worktree con 'git worktree remove <ruta>' al terminar:\n{c}"
            )
        } else {
            format!(
                "Nested worktrees with their own node_modules while the repo runs eslint ({a}) — eslint resolves its config by walking up the tree, so a run started inside the worktree also loads the parent repo's '{b}' and fails with \"couldn't determine the plugin uniquely\". With eslint in a pre-commit hook no agent can commit from there: its branch is never pushed and all you see is an abandoned worktree. Close the cycle from the main tree and drop the worktree with 'git worktree remove <path>' when it's done:\n{c}"
            )
        }
    }

    /// `doctor.nestedWorktreeRow`.
    #[must_use]
    pub fn nested_worktree_row(self) -> &'static str {
        self.pick(
            "— checkout anidado con node_modules propio",
            "— nested checkout with its own node_modules",
        )
    }

    /// `doctor.monorepoDisabled`.
    #[must_use]
    pub fn monorepo_disabled(self) -> &'static str {
        self.pick(
            "monorepo.enabled está en false: navori no renderiza ni inspecciona workspaces.",
            "monorepo.enabled is false: navori does not render or inspect workspaces.",
        )
    }

    /// `doctor.monorepoEmptyDeclared`.
    #[must_use]
    pub fn monorepo_empty_declared(self) -> &'static str {
        self.pick(
            "monorepo declarado pero workspaces[] vacío — corre 'navori scan' para poblarlo",
            "monorepo declared but workspaces[] empty — run 'navori scan' to populate it",
        )
    }

    /// `doctor.monorepoAddedRow`.
    #[must_use]
    pub fn monorepo_added_row(self) -> &'static str {
        self.pick(
            "— en disco, falta en config (corre 'navori scan')",
            "— on disk, missing in config (run 'navori scan')",
        )
    }

    /// `doctor.monorepoOrphanRow`.
    #[must_use]
    pub fn monorepo_orphan_row(self) -> &'static str {
        self.pick(
            "— en config, ausente en disco (quítalo del config)",
            "— in config, missing on disk (remove it from config)",
        )
    }

    /// `doctor.monorepoDrift`.
    #[must_use]
    pub fn monorepo_drift(self, a: &str, b: &str) -> String {
        if self.es() {
            format!("Monorepo desincronizado con el disco ({a}):\n{b}")
        } else {
            format!("Monorepo out of sync with disk ({a}):\n{b}")
        }
    }

    /// `doctor.wsLinkMissing`.
    #[must_use]
    pub fn ws_link_missing(self, a: &str) -> String {
        if self.es() {
            format!(
                "Workspace '{a}' referenciado en config pero no existe en ~/.navori/workspaces/ — el registro de workspaces es local por máquina y no viaja con el repo. Corre 'navori workspace link' para crearlo y registrar este repo."
            )
        } else {
            format!(
                "Workspace '{a}' referenced in config but does not exist in ~/.navori/workspaces/ — the workspace registry is machine-local and does not travel with the repo. Run 'navori workspace link' to create it and register this repo."
            )
        }
    }

    /// `doctor.wsLinkNotRegistered`.
    #[must_use]
    pub fn ws_link_not_registered(self, a: &str) -> String {
        if self.es() {
            format!(
                "Este repo no está registrado en el workspace '{a}' — corre 'navori workspace link' para registrarlo."
            )
        } else {
            format!(
                "This repo is not registered in workspace '{a}' — run 'navori workspace link' to register it."
            )
        }
    }

    /// `doctor.wsLinkPathMismatch`.
    #[must_use]
    pub fn ws_link_path_mismatch(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "El repo '{a}' está registrado en el workspace '{b}' con otra ruta ({c}) — probablemente de otra máquina o una ruta vieja. Corre 'navori workspace link' para actualizarla."
            )
        } else {
            format!(
                "Repo '{a}' is registered in workspace '{b}' with a different path ({c}) — probably from another machine or a stale path. Run 'navori workspace link' to update it."
            )
        }
    }

    /// `doctor.wsLinkUndeclaredMismatch`.
    #[must_use]
    pub fn ws_link_undeclared_mismatch(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "El repo '{a}' está registrado en el workspace '{b}' con una ruta que ya no es esta ({c}), y navori.config.json no declara 'workspace' — 'dominio inject' no lo encontrará. Corre 'navori workspace link --name {b}' desde esta ruta para actualizarla."
            )
        } else {
            format!(
                "Repo '{a}' is registered in workspace '{b}' with a path that is no longer this one ({c}), and navori.config.json declares no 'workspace' — 'dominio inject' will not find it. Run 'navori workspace link --name {b}' from this path to update it."
            )
        }
    }

    /// `doctor.wsDeadRepos`.
    #[must_use]
    pub fn ws_dead_repos(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Workspace '{a}': repos registrados con una ruta que no existe en disco:\n{b}\nCorre 'navori workspace link' desde la ubicación nueva de cada repo para actualizarla."
            )
        } else {
            format!(
                "Workspace '{a}': repos registered with a path that does not exist on disk:\n{b}\nRun 'navori workspace link' from each repo's new location to update it."
            )
        }
    }

    /// `doctor.legacyAgents`.
    #[must_use]
    pub fn legacy_agents(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Agentes legacy ({a}) — de un harness previo; navori ya provee sus equivalentes canónicos. No los toco (son tuyos), pero conviene archivarlos o borrarlos para no quedar con dos rosters en paralelo:\n{b}"
            )
        } else {
            format!(
                "Legacy agents ({a}) — from a previous harness; navori already provides their canonical equivalents. It doesn't touch them (they're yours), but archiving or deleting them avoids running two parallel rosters:\n{b}"
            )
        }
    }

    /// `doctor.legacyAgentRow`.
    #[must_use]
    pub fn legacy_agent_row(self, a: &str) -> String {
        if self.es() {
            format!("→ superado por '{a}'")
        } else {
            format!("→ superseded by '{a}'")
        }
    }

    /// `doctor.availableExternalProviders`.
    #[must_use]
    pub fn available_external_providers(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Proveedores externos disponibles, no habilitados ({a}) — existen pero nadie los pidió:\n{b}"
            )
        } else {
            format!(
                "Available external providers, not enabled ({a}) — they exist but nobody asked for them:\n{b}"
            )
        }
    }

    /// `doctor.availableProviderRow`.
    #[must_use]
    pub fn available_provider_row(self, a: &str) -> String {
        if self.es() {
            format!("— habilítalo con 'navori add {a}'")
        } else {
            format!("— enable it with 'navori add {a}'")
        }
    }

    /// `doctor.externalProviderSetupHint`.
    #[must_use]
    pub fn external_provider_setup_hint(self, a: &str) -> String {
        if self.es() {
            format!("Guía de setup de codegraph/tgrep (índice + aprobación del MCP): {a}")
        } else {
            format!("codegraph/tgrep setup recipe (index + MCP approval): {a}")
        }
    }

    /// `doctor.missingModelProfile`.
    #[must_use]
    pub fn missing_model_profile(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Agentes sin perfil de modelo/effort ({a}) — la clave no está en navori.config.json, así que el render omite la línea en silencio y el agente hereda el modelo/effort de la sesión. Válido como default, pero si buscabas el perfil de costo, declara 'models.<agente>' / 'effort.<agente>' (ver RECOMMENDED_MODELS/RECOMMENDED_EFFORT):\n{b}"
            )
        } else {
            format!(
                "Agents with no model/effort profile ({a}) — the key is absent from navori.config.json, so render silently drops the line and the agent inherits the session's model/effort. That's a valid default, but if you meant to set the cost profile, declare 'models.<agent>' / 'effort.<agent>' (see RECOMMENDED_MODELS/RECOMMENDED_EFFORT):\n{b}"
            )
        }
    }

    /// `doctor.missingModelProfileRow`.
    #[must_use]
    pub fn missing_model_profile_row(self, a: &str) -> String {
        if self.es() {
            format!("— falta: {a}")
        } else {
            format!("— missing: {a}")
        }
    }

    /// `doctor.controlGaps`.
    #[must_use]
    pub fn control_gaps(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Controles del harness no enforced ({a}) — cada engine configurado declara su estado en un único registro (engine-capabilities.ts); esto lista los que no bloquean:\n{b}"
            )
        } else {
            format!(
                "Harness controls not enforced ({a}) — each configured engine declares its state in one registry (engine-capabilities.ts); these are the ones that don't block:\n{b}"
            )
        }
    }

    /// `doctor.controlGapsWarn`.
    #[must_use]
    pub fn control_gaps_warn(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "Controles con su flag activo pero no enforced ({a}) — activaste la condición y este engine no la aplica:\n{b}"
            )
        } else {
            format!(
                "Controls with their flag on but not enforced ({a}) — you turned the condition on and this engine doesn't apply it:\n{b}"
            )
        }
    }

    /// `doctor.orderInterleaved`.
    #[must_use]
    pub fn order_interleaved(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "Bloques managed de CLAUDE.md fuera del orden canónico — NO se pueden reordenar automáticamente porque hay texto tuyo entre bloques. Mueve ese texto arriba del primer bloque managed o abajo del último; luego corre 'navori render --apply'.\n  orden actual:   {a}\n  orden canónico: {b}{c}"
            )
        } else {
            format!(
                "CLAUDE.md managed blocks out of canonical order — they can NOT be reordered automatically because there is text of yours between blocks. Move that text above the first managed block or below the last; then run 'navori render --apply'.\n  current order:   {a}\n  canonical order: {b}{c}"
            )
        }
    }

    /// `doctor.orderReorderable`.
    #[must_use]
    pub fn order_reorderable(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "Bloques managed de CLAUDE.md fuera del orden canónico — corre 'navori render --apply' o 'navori sync' para reordenarlos (el primer bloque marca el centro de gravedad del harness).\n  orden actual:   {a}\n  orden canónico: {b}{c}"
            )
        } else {
            format!(
                "CLAUDE.md managed blocks out of canonical order — run 'navori render --apply' or 'navori sync' to reorder them (the first block marks the harness's center of gravity).\n  current order:   {a}\n  canonical order: {b}{c}"
            )
        }
    }

    /// `doctor.orderSpotlight`.
    #[must_use]
    pub fn order_spotlight(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!("\n  → '{a}' (centro de gravedad) está en posición {b} de {c}, debería ir 1º.")
        } else {
            format!("\n  → '{a}' (center of gravity) is at position {b} of {c}, should be 1st.")
        }
    }

    /// `doctor.nextStepsTitle`.
    #[must_use]
    pub fn next_steps_title(self) -> &'static str {
        self.pick("Próximos pasos", "Next steps")
    }

    /// `doctor.outroIssues`.
    #[must_use]
    pub fn outro_issues(self) -> &'static str {
        self.pick("Issues found", "Issues found")
    }

    /// `doctor.outroDriftStrict`.
    #[must_use]
    pub fn outro_drift_strict(self) -> &'static str {
        self.pick("Drift detected (--strict)", "Drift detected (--strict)")
    }

    /// `doctor.outroOk`.
    #[must_use]
    pub fn outro_ok(self) -> &'static str {
        self.pick("OK", "OK")
    }

    /// `engine.localSkillForeignPointer`.
    #[must_use]
    pub fn local_skill_foreign_pointer(self, a: &str) -> String {
        if self.es() {
            format!(
                "'{a}' no lo escribió navori; se conserva intacto. Bórralo para recibir el puntero generado hacia .claude/skills/<id>/SKILL.md."
            )
        } else {
            format!(
                "'{a}' wasn't written by navori; kept intact. Delete it to receive the generated pointer to .claude/skills/<id>/SKILL.md."
            )
        }
    }

    /// `doctor.nativeHooksTitle`.
    #[must_use]
    pub fn native_hooks_title(self) -> &'static str {
        self.pick("Hooks nativos de git", "Native git hooks")
    }

    /// `doctor.nativeHooksPluginOnlyGuarantee`.
    #[must_use]
    pub fn native_hooks_plugin_only_guarantee(self, a: &str) -> String {
        if self.es() {
            format!(
                "plugins.{a}.nativeHook: el hook nativo es la única garantía de ese chequeo si no está en qualityGate.full"
            )
        } else {
            format!(
                "plugins.{a}.nativeHook: the native hook is the only guarantee of that check unless it is in qualityGate.full"
            )
        }
    }

    /// `doctor.nativeHooksWorktreeMissing`.
    #[must_use]
    pub fn native_hooks_worktree_missing(self, a: &str) -> String {
        if self.es() {
            format!(
                "el worktree {a} no tiene un pre-commit nativo activo; ahí el commit no corre el gate"
            )
        } else {
            format!(
                "worktree {a} has no active native pre-commit; commits there do not run the gate"
            )
        }
    }

    /// `doctor.docBudgetTitle`.
    #[must_use]
    pub fn doc_budget_title(self) -> &'static str {
        self.pick(
            "Presupuesto de arranque (lo que cada sesión paga antes del primer prompt)",
            "Startup budget (what every session pays before its first prompt)",
        )
    }

    /// `doctor.docBudgetSummary`.
    #[must_use]
    pub fn doc_budget_summary(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!(
                "CLAUDE.md: {a} palabras — {b} managed contra un techo derivado de {c}, {d} de prosa tuya (se reporta, no se capea)"
            )
        } else {
            format!(
                "CLAUDE.md: {a} words — {b} managed against a derived ceiling of {c}, {d} of your own prose (reported, not capped)"
            )
        }
    }

    /// `doctor.docBudgetSubagents`.
    #[must_use]
    pub fn doc_budget_subagents(self, a: &str) -> String {
        if self.es() {
            format!(
                "en Claude, cada subagente recarga CLAUDE.md entero ({a} palabras): un ciclo implementer→reviewer lo paga una vez por agente, además de la sesión principal (no hay multiplicador fijo: los agentes los pone el ticket). No aplica a Codex, cuyos subagentes llevan sus propias 'developer_instructions'"
            )
        } else {
            format!(
                "on Claude, every subagent reloads the whole CLAUDE.md ({a} words): an implementer→reviewer cycle pays it once per agent, on top of the main session (no fixed multiplier: the ticket decides how many agents run). Not true of Codex, whose subagents carry their own 'developer_instructions'"
            )
        }
    }

    /// `doctor.docBudgetUnbudgeted`.
    #[must_use]
    pub fn doc_budget_unbudgeted(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "{a} palabras en bloques sin techo ({b}): se cuentan en el total pero quedan FUERA de la comparación — navori no envía techo para ellos, y casi siempre son bloques retirados que un 'navori render --apply' quita solo"
            )
        } else {
            format!(
                "{a} words in blocks with no ceiling ({b}): counted in the total but kept OUT of the comparison — navori ships no ceiling for them, and they are almost always retired blocks a 'navori render --apply' removes on its own"
            )
        }
    }

    /// `doctor.docBudgetMcpServers`.
    #[must_use]
    pub fn doc_budget_mcp_servers(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "{a} servidor(es) MCP activos ({b}): cada uno puede inyectar sus propias instrucciones desde el arranque — costo real, APARTE de las cifras de arriba, y no medible desde aquí sin levantar el servidor (navori no lo hace)"
            )
        } else {
            format!(
                "{a} active MCP server(s) ({b}): each can inject its own instructions from startup — a real cost, ON TOP of the figures above, and not measurable from here without starting the server (navori never does)"
            )
        }
    }

    /// `doctor.docBudgetMcpAlwaysLoad`.
    #[must_use]
    pub fn doc_budget_mcp_always_load(self, a: &str) -> String {
        if self.es() {
            format!(
                "'alwaysLoad' en {a}: fuerza carga eager de los ESQUEMAS de sus tools en vez de diferirlos vía Tool Search — no determina el costo de instrucciones de la línea anterior"
            )
        } else {
            format!(
                "'alwaysLoad' on {a}: forces eager load of their tool SCHEMAS instead of deferring via Tool Search — it does not determine the instructions cost the line above just named"
            )
        }
    }

    /// `doctor.docBudgetAgentsMd`.
    #[must_use]
    pub fn doc_budget_agents_md(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!(
                "AGENTS.md: {a} palabras ({b} bytes, {c}% del cap de {d} que Codex concatena) — se reporta, no se capea: navori ve su parte, no la cadena completa"
            )
        } else {
            format!(
                "AGENTS.md: {a} words ({b} bytes, {c}% of the {d} cap Codex concatenates against) — reported, not capped: navori sees its share, not the whole chain"
            )
        }
    }

    /// `doctor.docBudgetAgentsMdNear`.
    #[must_use]
    pub fn doc_budget_agents_md_near(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!(
                "AGENTS.md: {a} palabras ({b} bytes, {c}% del cap de {d} de Codex). Al llegar al tope Codex DEJA DE AGREGAR archivos sin avisar, y la cadena suma además tu ~/.codex/AGENTS.md y los AGENTS.md anidados — sube 'project_doc_max_bytes' o parte las instrucciones en directorios anidados"
            )
        } else {
            format!(
                "AGENTS.md: {a} words ({b} bytes, {c}% of Codex's {d} cap). At the limit Codex STOPS ADDING files with no warning, and the chain also carries your ~/.codex/AGENTS.md and any nested AGENTS.md — raise 'project_doc_max_bytes' or split the instructions across nested directories"
            )
        }
    }

    /// `doctor.docBudgetAgentsMdOverCeiling`.
    #[must_use]
    pub fn doc_budget_agents_md_over_ceiling(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "AGENTS.md ('navori-agents'): {a} palabras contra un techo de {b} ({c} de más) — se reporta, no se capea: navori no tiene standing sobre el AGENTS.md de otro repo"
            )
        } else {
            format!(
                "AGENTS.md ('navori-agents'): {a} words against a {b} ceiling ({c} over) — reported, not capped: navori has no standing over another repo's AGENTS.md"
            )
        }
    }

    /// `doctor.docBudgetCursorRules`.
    #[must_use]
    pub fn doc_budget_cursor_rules(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                ".cursor/rules/navori.mdc: {a} palabras ({b} bytes) — Cursor no publica un cap equivalente al 'project_doc_max_bytes' de Codex, así que solo se reporta el peso"
            )
        } else {
            format!(
                ".cursor/rules/navori.mdc: {a} words ({b} bytes) — Cursor publishes no equivalent of Codex's 'project_doc_max_bytes', so only the weight is reported"
            )
        }
    }

    /// `doctor.docBudgetCopilotInstructions`.
    #[must_use]
    pub fn doc_budget_copilot_instructions(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                ".github/copilot-instructions.md: {a} palabras ({b} bytes) — Copilot no publica un cap equivalente al 'project_doc_max_bytes' de Codex, así que solo se reporta el peso"
            )
        } else {
            format!(
                ".github/copilot-instructions.md: {a} words ({b} bytes) — Copilot publishes no equivalent of Codex's 'project_doc_max_bytes', so only the weight is reported"
            )
        }
    }

    /// `doctor.docBudgetContext`.
    #[must_use]
    pub fn doc_budget_context(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!(
                ".claude/context/: {a} archivo(s), {b} palabras ({c} caracteres) que entrega el hook SessionStart — se reporta, no se capea; su límite real es de ENTREGA ({d} caracteres), pasado el cual el hook manda un puntero en vez del cuerpo"
            )
        } else {
            format!(
                ".claude/context/: {a} file(s), {b} words ({c} chars) delivered by the SessionStart hook — reported, not capped; its real limit is DELIVERY ({d} chars), past which the hook sends a pointer instead of the body"
            )
        }
    }

    /// `doctor.docBudgetContextPointer`.
    #[must_use]
    pub fn doc_budget_context_pointer(self, a: &str, b: &str, c: &str) -> String {
        if self.es() {
            format!(
                "{a}: llega como PUNTERO, no inline — los archivos anteriores en el orden de entrega ya sumaban {b}/{c} caracteres. El culpable casi nunca es este archivo: es el que creció ANTES en el orden de '.claude/context/'"
            )
        } else {
            format!(
                "{a}: arrives as a POINTER, not inline — files ahead of it in delivery order already used {b}/{c} chars. The culprit is almost never this file: it's whichever one grew EARLIER in '.claude/context/'s order"
            )
        }
    }

    /// `doctor.docBudgetOverBlock`.
    #[must_use]
    pub fn doc_budget_over_block(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!("'{a}': {b} palabras contra un techo de {c} — {d}")
        } else {
            format!("'{a}': {b} words against a {c} ceiling — {d}")
        }
    }

    /// `doctor.distributionTitle`.
    #[must_use]
    pub fn distribution_title(self) -> &'static str {
        self.pick(
            "Distribución (lo que git comparte vs lo que hay en disco)",
            "Distribution (what git shares vs what is on disk)",
        )
    }

    /// `doctor.distributionUncommitted`.
    #[must_use]
    pub fn distribution_uncommitted(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "{a} archivo(s) del harness con cambios sin commitear ({b}) — el render existe solo en esta máquina: quien clone, y el CI, reciben el harness anterior"
            )
        } else {
            format!(
                "{a} harness file(s) with uncommitted changes ({b}) — the render exists only on this machine: whoever clones, and CI, get the previous harness"
            )
        }
    }

    /// `doctor.distributionUnpushed`.
    #[must_use]
    pub fn distribution_unpushed(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "{a} commit(s) del harness sin pushear a '{b}' — están commiteados pero nadie más los tiene"
            )
        } else {
            format!(
                "{a} harness commit(s) not pushed to '{b}' — they are committed, but nobody else has them"
            )
        }
    }

    /// `doctor.distributionVsBase`.
    #[must_use]
    pub fn distribution_vs_base(self, a: &str, b: &str, c: &str, d: &str) -> String {
        if self.es() {
            format!(
                "la rama base '{a}' comparte un harness distinto del que tienes en disco: {b} archivo(s) difieren, versión {c} aquí contra {d} allá — revísalo con 'git diff --stat {a} -- .claude CLAUDE.md navori.config.json'"
            )
        } else {
            format!(
                "the base branch '{a}' shares a different harness than the one on disk: {b} file(s) differ, version {c} here against {d} there — inspect it with 'git diff --stat {a} -- .claude CLAUDE.md navori.config.json'"
            )
        }
    }

    /// `doctor.distributionBehindBase`.
    #[must_use]
    pub fn distribution_behind_base(self, a: &str, b: &str) -> String {
        if self.es() {
            format!(
                "'{a}' tiene {b} commit(s) sobre archivos del harness que este checkout no tiene — la sesión está corriendo con un harness más viejo que el de la base; actualiza con 'git merge --ff-only {a}' (o el pull que uses)"
            )
        } else {
            format!(
                "'{a}' has {b} commit(s) on harness files this checkout does not have — the session is running an older harness than the base ships; catch up with 'git merge --ff-only {a}' (or your usual pull)"
            )
        }
    }

    /// `doctor.distributionHint`.
    #[must_use]
    pub fn distribution_hint(self) -> &'static str {
        self.pick(
            "Informativo: navori no commitea, pushea ni mergea por ti, y una rama de trabajo con cambios de harness que la base aún no tiene es un estado normal. Se reporta porque ninguna otra verificación mira git, y medir una sesión sobre un harness que solo existe en esta máquina es el error que esta sección existe para evitar.",
            "Informational: navori does not commit, push or merge for you, and a working branch carrying harness changes the base has not merged yet is a normal state. It is reported because no other check looks at git, and measuring a session against a harness that exists only on this machine is the mistake this section exists to prevent.",
        )
    }

    /// `doctor.globalCliStale`.
    #[must_use]
    pub fn global_cli_stale(self, global: &str, current: &str) -> String {
        if self.es() {
            format!(
                "el 'navori' global del PATH es {global}, más viejo que este CLI ({current}) y los hooks renderizados lo ejecutan: correrían lógica vieja sin avisar — actualiza con 'npm i -g navori@{current}'"
            )
        } else {
            format!(
                "the global 'navori' on PATH is {global}, older than this CLI ({current}) and the rendered hooks run it: they would silently run old logic — update with 'npm i -g navori@{current}'"
            )
        }
    }

    /// Native-only note: `navori`/`navori-rust` on `PATH` is the package's Node launcher.
    #[must_use]
    pub fn js_launcher_on_path(self, bins: &str, package: &str) -> String {
        if self.es() {
            format!(
                "'{bins}' en el PATH es el lanzador de Node del paquete, no el binario: cada hook paga ~30 ms de más por llamada (medido: 31,8 ms frente a 1,4 ms de '--version'). Arreglo — npm (bloquea por defecto el script de instalación del paquete): 'npm config set allow-scripts=navori --location=user' y reinstala, o 'npm i -g navori --allow-scripts=navori'; o corre 'navori self-link' una vez para enlazar el binario de '{package}' sin reinstalar; bun: agrega 'navori' a 'trustedDependencies' y reinstala; pnpm: sus atajos siempre ejecutan 'node <bin>', así que 'pnpm approve-builds' no basta: instala con npm, o crea en el PATH un enlace simbólico por cada nombre ('{bins}') hacia el binario de '{package}' (su 'bin/navori'): los hooks buscan 'navori-rust'"
            )
        } else {
            format!(
                "'{bins}' on PATH is the package's Node launcher, not the binary: every hook pays ~30 ms extra per call (measured: 31.8 ms vs 1.4 ms for '--version'). Fix — npm (blocks the package's install script by default): 'npm config set allow-scripts=navori --location=user' and reinstall, or 'npm i -g navori --allow-scripts=navori'; or run 'navori self-link' once to link the binary from '{package}' without reinstalling; bun: add 'navori' to 'trustedDependencies' and reinstall; pnpm: its shims always run 'node <bin>', so 'pnpm approve-builds' is not enough: install with npm, or create a symlink on PATH for each name ('{bins}') to the '{package}' binary (its 'bin/navori'): the hooks look up 'navori-rust'"
            )
        }
    }

    /// Native-only note: the test-only probe-deadline variable is set in the environment.
    #[must_use]
    pub fn probe_extension_set(self, value: &str) -> String {
        if self.es() {
            format!(
                "NAVORI_TEST_HOOK_PROBE_EXTRA_MS={value} está definida: es una variable solo de pruebas que amplía el plazo del probe de hechos de los hooks; no debe definirse en una sesión real — quítala del entorno"
            )
        } else {
            format!(
                "NAVORI_TEST_HOOK_PROBE_EXTRA_MS={value} is set: it is a test-only variable that widens the hook fact-probe deadline and should not be set in a real session — unset it"
            )
        }
    }

    /// `doctor.piVersionUnverified`.
    #[must_use]
    pub fn pi_version_unverified(self, found: &str, min: &str) -> String {
        if self.es() {
            format!(
                "pi {found} no está verificado (se requiere una versión estable {min} o posterior): la extensión bloquea bash, edit, write y powershell — corre 'pi --version' y actualiza Pi"
            )
        } else {
            format!(
                "pi {found} is not verified (needs a stable {min} or later): the extension blocks bash, edit, write and powershell — run 'pi --version' and upgrade Pi"
            )
        }
    }

    /// `doctor.piPowershellDefault`.
    #[must_use]
    pub fn pi_powershell_default(self) -> &'static str {
        self.pick(
            "defaultTools de Pi incluye powershell: Navori lo desactiva al iniciar y lo bloquea — instala Git for Windows y usa bash, o quítalo de defaultTools",
            "Pi defaultTools includes powershell: Navori deactivates it at startup and blocks it — install Git for Windows and use bash, or remove it from defaultTools",
        )
    }

    /// `doctor.codexConfigMalformed`.
    #[must_use]
    pub fn codex_config_malformed(self) -> &'static str {
        self.pick(
            ".codex/config.toml: bloque managed desbalanceado (corre 'navori render --apply')",
            ".codex/config.toml: unbalanced managed block (run 'navori render --apply')",
        )
    }

    /// `doctor.codexHookNotExecutable`.
    #[must_use]
    pub fn codex_hook_not_executable(self, hook: &str) -> String {
        if self.es() {
            format!("{hook} sin bit ejecutable — Codex no lo dispara (chmod +x)")
        } else {
            format!("{hook} missing executable bit — Codex won't fire it (chmod +x)")
        }
    }

    /// `doctor.codexVersionWarning`.
    #[must_use]
    pub fn codex_version_warning(self, found: &str, min: &str) -> String {
        if self.es() {
            format!("codex {found} < {min} requerido")
        } else {
            format!("codex {found} < {min} required")
        }
    }

    /// `doctor.codexVersionUnverified`.
    #[must_use]
    pub fn codex_version_unverified(self, found: &str, verified: &str) -> String {
        if self.es() {
            format!(
                "codex {found} > {verified} (última versión verificada) — re-verifica los guards antes de confiar en ellos"
            )
        } else {
            format!(
                "codex {found} > {verified} (last verified version) — re-verify the guards before relying on them"
            )
        }
    }

    /// `doctor.codexWorktreeHookUnapproved`.
    #[must_use]
    pub fn codex_worktree_hook_unapproved(self, hook: &str, path: &str) -> String {
        if self.es() {
            format!(
                "hook '{hook}' sin aprobar en el worktree {path} — corre 'cd {path} && navori codex trust'"
            )
        } else {
            format!(
                "hook '{hook}' unapproved in worktree {path} — run 'cd {path} && navori codex trust'"
            )
        }
    }

    /// `doctor.codexProjectUntrusted`.
    #[must_use]
    pub fn codex_project_untrusted(self) -> &'static str {
        self.pick(
            "Este proyecto no es de confianza para Codex: no carga nada del repo, ni siquiera AGENTS.md — corre 'navori codex trust'",
            "This project isn't trusted for Codex: it loads nothing from the repo, not even AGENTS.md — run 'navori codex trust'",
        )
    }

    /// `doctor.codexHooksUnapproved`.
    #[must_use]
    pub fn codex_hooks_unapproved(self, n: usize) -> String {
        if self.es() {
            format!("{n} hook(s) de Codex sin aprobar — corre 'navori codex trust'")
        } else {
            format!("{n} Codex hook(s) unapproved — run 'navori codex trust'")
        }
    }

    /// `doctor.codexGuardNotVersioned`.
    #[must_use]
    pub fn codex_guard_not_versioned(self, guards: &str) -> String {
        if self.es() {
            format!(
                "{guards} sin versionar en git — en una sesión Codex abierta dentro de un git worktree el guard no corre; versiona '.codex/hooks/' (o '.codex/')"
            )
        } else {
            format!(
                "{guards} not versioned in git — in a Codex session opened inside a git worktree the guard won't run; version '.codex/hooks/' (or '.codex/')"
            )
        }
    }

    /// `doctor.codexModelStale`.
    #[must_use]
    pub fn codex_model_stale(self, agent: &str, rendered: &str, current: &str) -> String {
        if self.es() {
            format!(
                "el agente '{agent}' renderiza el modelo {rendered}, pero su familia ya resuelve a {current} — corre 'navori render --apply'"
            )
        } else {
            format!(
                "agent '{agent}' renders model {rendered}, but its family now resolves to {current} — run 'navori render --apply'"
            )
        }
    }

    /// `doctor.piMapMigration`.
    #[must_use]
    pub fn pi_map_migration(self) -> &'static str {
        self.pick(
            "los roles de Pi ya no toman su modelo de models.codexMap: ahora heredan el modelo del Pi padre — define models.piMap (opus/sonnet/haiku como provider/id) para fijarlo, o {} para seguir heredando y silenciar este aviso",
            "Pi roles no longer take their model from models.codexMap: they now inherit the parent Pi model — set models.piMap (opus/sonnet/haiku as provider/id) to pin them, or {} to keep inheriting and silence this warning",
        )
    }

    /// `doctor.piForeignExtensions`.
    #[must_use]
    pub fn pi_foreign_extensions(self, names: &str) -> String {
        if self.es() {
            format!(
                "extensiones de proyecto de Pi ajenas a Navori ({names}): pueden modificar una llamada después de las guardas de Navori — revísalas o quítalas"
            )
        } else {
            format!(
                "Pi project extensions that are not Navori's ({names}): they can mutate a tool call after Navori's guards — review or remove them"
            )
        }
    }

    /// Native-only note: why navori's hooks would run their shell scripts instead of the native
    /// binary (`causes`, joined) and which ones (`hooks`, joined).
    #[must_use]
    pub fn hooks_run_in_shell(self, causes: &str, hooks: &str) -> String {
        if self.es() {
            format!(
                "los hooks de navori correrían en shell, no en el binario nativo ({causes}). Hooks afectados: {hooks}. Con el binario en el PATH cada hook ahorra ~30 ms por llamada"
            )
        } else {
            format!(
                "navori's hooks would run their shell scripts, not the native binary ({causes}). Affected hooks: {hooks}. With the binary on PATH each hook saves ~30 ms per call"
            )
        }
    }

    /// Cause of [`Self::hooks_run_in_shell`]: `NAVORI_HOOK_IMPL=shell`.
    #[must_use]
    pub fn hooks_cause_forced_shell(self) -> &'static str {
        self.pick(
            "NAVORI_HOOK_IMPL=shell fuerza el shell",
            "NAVORI_HOOK_IMPL=shell forces the shell",
        )
    }

    /// Cause of [`Self::hooks_run_in_shell`]: no `navori-rust` on `PATH`.
    #[must_use]
    pub fn hooks_cause_no_binary(self) -> &'static str {
        self.pick(
            "'navori-rust' no está en el PATH",
            "'navori-rust' is not on PATH",
        )
    }

    /// Native-only note: no `jq` on `PATH`, which the shell scripts of some hooks need.
    #[must_use]
    pub fn hooks_no_jq(self) -> &'static str {
        self.pick(
            "'jq' no está en el PATH: los hooks de navori que corren en shell (el respaldo del binario nativo) y lo usan no pueden leer la llamada",
            "'jq' is not on PATH: navori's hooks that run in shell (the native binary's fallback) and use it cannot read the call",
        )
    }

    /// `doctor.gitignoreTitle`.
    #[must_use]
    pub fn gitignore_title(self) -> &'static str {
        ".gitignore"
    }

    /// `doctor.gitignoreMissing`.
    #[must_use]
    pub fn gitignore_missing(self) -> &'static str {
        self.pick(
            "falta el bloque managed del '.gitignore' (gitignoreHarness ≠ off) — corre 'navori render --apply'",
            "'.gitignore' managed block is missing (gitignoreHarness ≠ off) — run 'navori render --apply'",
        )
    }

    /// `doctor.gitignoreDrift`.
    #[must_use]
    pub fn gitignore_drift(self) -> &'static str {
        self.pick(
            "el bloque managed del '.gitignore' difiere de la config actual — corre 'navori render --apply'",
            "'.gitignore' managed block differs from the current config — run 'navori render --apply'",
        )
    }

    /// `doctor.prettierIgnoreTitle`.
    #[must_use]
    pub fn prettier_ignore_title(self) -> &'static str {
        ".prettierignore"
    }

    /// `doctor.prettierIgnoreMissing`.
    #[must_use]
    pub fn prettier_ignore_missing(self) -> &'static str {
        self.pick(
            "este repo corre prettier y nada protege los archivos del harness: un 'prettier --write .' reescribe CLAUDE.md, invalida el hash de sus bloques managed y navori deja de actualizarlos — corre 'navori render --apply'",
            "this repo runs prettier and nothing protects the harness files from it: a 'prettier --write .' rewrites CLAUDE.md, invalidates the hash of its managed blocks and navori stops updating them — run 'navori render --apply'",
        )
    }

    /// `doctor.prettierIgnoreDrift`.
    #[must_use]
    pub fn prettier_ignore_drift(self) -> &'static str {
        self.pick(
            "el bloque managed del '.prettierignore' difiere de la config actual — corre 'navori render --apply'",
            "'.prettierignore' managed block differs from the current config — run 'navori render --apply'",
        )
    }

    /// `doctor.gitHygieneTitle`.
    #[must_use]
    pub fn git_hygiene_title(self) -> &'static str {
        self.pick("Higiene de git", "Git hygiene")
    }

    /// `doctor.gitHygieneSpecsIgnored`.
    #[must_use]
    pub fn git_hygiene_specs_ignored(self, dir: &str) -> String {
        if self.es() {
            format!(
                "'{dir}/' está en .gitignore pero el bloque 'sdd' está activo — las specs se pierden al cambiar de rama y la traza R<n>↔test nunca llega al PR; quítalo del .gitignore o desactiva el SDD (\"sdd\": {{ \"enabled\": false }})"
            )
        } else {
            format!(
                "'{dir}/' is in .gitignore but the 'sdd' block is active — specs are lost on a branch switch and the R<n>↔test trace never reaches the PR; remove it from .gitignore or turn SDD off (\"sdd\": {{ \"enabled\": false }})"
            )
        }
    }

    /// `doctor.gitHygieneEphemeralNotIgnored`.
    #[must_use]
    pub fn git_hygiene_ephemeral_not_ignored(self, path: &str) -> String {
        if self.es() {
            format!(
                "'{path}' no está ignorado — son artefactos efímeros de agentes; agrégalo al .gitignore (o usa gitignoreHarness)"
            )
        } else {
            format!(
                "'{path}' is not ignored — these are ephemeral agent artifacts; add it to .gitignore (or use gitignoreHarness)"
            )
        }
    }

    /// `doctor.gitHygieneEphemeralTracked`.
    #[must_use]
    pub fn git_hygiene_ephemeral_tracked(self, path: &str) -> String {
        if self.es() {
            format!(
                "'{path}' sigue trackeado por git — el .gitignore no destrackea lo que el índice ya tenía, así que el árbol queda sucio en cada sesión y el archivo se cuela en commits ajenos; destráckealo con 'git rm --cached' (agrega '-r' si es un directorio) y commitea"
            )
        } else {
            format!(
                "'{path}' is still tracked by git — .gitignore never untracks what the index already held, so the tree is dirty every session and the file rides into unrelated commits; untrack it with 'git rm --cached' (add '-r' for a directory) and commit"
            )
        }
    }

    /// `doctor.gitHygienePresetsIgnored`.
    #[must_use]
    pub fn git_hygiene_presets_ignored(self) -> &'static str {
        self.pick(
            "'.navori/presets/' está ignorado — una regla amplia de .navori/ oculta presets versionables; acota esa regla a '.navori/state/'",
            "'.navori/presets/' is ignored — a broad .navori/ rule hides versionable presets; narrow that rule to '.navori/state/'",
        )
    }

    /// `doctor.gitHygieneNestedStateUnprotected`.
    #[must_use]
    pub fn git_hygiene_nested_state_unprotected(self) -> &'static str {
        self.pick(
            "el bloque managed de '.navori/.gitignore' ya no protege 'state/' — revisa el bloque o corre 'navori render --apply --force'",
            "the managed block in '.navori/.gitignore' no longer protects 'state/' — inspect the block or run 'navori render --apply --force'",
        )
    }

    /// `doctor.workspaceDriftTitle`.
    #[must_use]
    pub fn workspace_drift_title(self, workspace: &str, siblings: usize) -> String {
        if self.es() {
            let extra = if siblings > 0 {
                format!(" ({siblings} repos hermanos)")
            } else {
                String::new()
            };
            format!("Drift respecto al workspace '{workspace}'{extra}:")
        } else {
            let extra = if siblings > 0 {
                format!(" ({siblings} sibling repos)")
            } else {
                String::new()
            };
            format!("Drift from workspace '{workspace}'{extra}:")
        }
    }

    /// `doctor.workspaceDriftDefaultRow`.
    #[must_use]
    pub fn workspace_drift_default_row(self, key: &str, local: &str, expected: &str) -> String {
        if self.es() {
            format!("{key}: {local} (el workspace declara {expected})")
        } else {
            format!("{key}: {local} (the workspace declares {expected})")
        }
    }

    /// `doctor.workspaceDriftSiblingRow`.
    #[must_use]
    pub fn workspace_drift_sibling_row(
        self,
        key: &str,
        local: &str,
        expected: &str,
        agree: usize,
        total: usize,
    ) -> String {
        if self.es() {
            format!("{key}: {local} ({agree}/{total} repos usan {expected})")
        } else {
            format!("{key}: {local} ({agree}/{total} repos use {expected})")
        }
    }

    /// `doctor.workspaceDriftHint`.
    #[must_use]
    pub fn workspace_drift_hint(self) -> &'static str {
        self.pick(
            "Informativo: navori nunca lo aplica solo. Adóptalo con 'navori configure', o cámbialo en `defaults` del workspace.json de su workspace.",
            "Informational: navori never applies it for you. Adopt it with 'navori configure', or change it in `defaults` of its workspace.json.",
        )
    }

    /// `doctor.staleHarnessTitle`.
    #[must_use]
    pub fn stale_harness_title(self) -> &'static str {
        self.pick(
            "Harness congelado (ningún render lo alcanza):",
            "Frozen harness (no render reaches it):",
        )
    }

    /// `doctor.staleHarnessRow`.
    #[must_use]
    pub fn stale_harness_row(self, path: &str, files: usize, frozen_at: Option<&str>) -> String {
        if self.es() {
            let frozen = frozen_at.map_or_else(String::new, |v| format!(", congelados en {v}"));
            format!("{path} — {files} archivo(s){frozen}")
        } else {
            let frozen = frozen_at.map_or_else(String::new, |v| format!(", frozen at {v}"));
            format!("{path} — {files} file(s){frozen}")
        }
    }

    /// `doctor.staleHarnessUndeclared`.
    #[must_use]
    pub fn stale_harness_undeclared(self) -> &'static str {
        self.pick(
            "Vive en un subdirectorio que el config no declara como workspace, así que el render nunca entra ahí. Decláralo en 'monorepo.workspaces' o bórralo.",
            "It lives in a subdirectory the config does not declare as a workspace, so the render never goes there. Declare it in 'monorepo.workspaces' or delete it.",
        )
    }

    /// `staleHarnessExplanation(h, td)`.
    #[must_use]
    pub fn stale_harness_explanation(
        self,
        reason: crate::diagnose::doctor_assets::StaleReason,
        path: &str,
    ) -> &'static str {
        use crate::diagnose::doctor_assets::StaleReason;
        if reason == StaleReason::UndeclaredWorkspace {
            return self.stale_harness_undeclared();
        }
        if path.ends_with("/.claude/scripts") {
            self.pick(
                "Sobró del recorte por workspace. navori no lo borra porque un script de plugin no lleva marca de autoría y navori nunca borra lo que no puede probar que escribió: bórralo tú una vez, no vuelve a aparecer.",
                "Left over from the per-workspace trim. navori does not delete it because a plugin script carries no authorship mark, and navori never deletes what it cannot prove it wrote: remove it once and it will not come back.",
            )
        } else {
            self.pick(
                "Este workspace corre bajo `workspaceHarness: \"root\"`: desde la raíz nada de esto se lee. `navori render --apply` quita lo que navori escribió sin cambios; lo demás es tuyo — muévelo a la raíz o bórralo.",
                "This workspace runs under `workspaceHarness: \"root\"`: nothing here is read from the root. `navori render --apply` removes what navori wrote untouched; the rest is yours — move it to the root or delete it.",
            )
        }
    }

    /// `doctor.workspaceFullTitle`.
    #[must_use]
    pub fn workspace_full_title(self) -> &'static str {
        self.pick(
            "Workspaces con harness completo:",
            "Workspaces with the full harness:",
        )
    }

    /// `doctor.workspaceFullNote`.
    #[must_use]
    pub fn workspace_full_note(self) -> &'static str {
        self.pick(
            "Bajo `workspaceHarness: \"full\"` cada workspace lleva hooks, agentes, settings y `.mcp.json` propios, y Claude Code no los usa si la sesión arranca en la raíz. Si arrancas siempre desde la raíz, `\"root\"` (o el default `\"minimal\"`) los quita. Es informativo: no cambia el veredicto.",
            "Under `workspaceHarness: \"full\"` each workspace carries its own hooks, agents, settings and `.mcp.json`, and Claude Code does not use them when the session starts at the root. If you always start from the root, `\"root\"` (or the default `\"minimal\"`) removes them. Informational: it does not change the verdict.",
        )
    }

    /// `doctor.flatSkillsTitle`.
    #[must_use]
    pub fn flat_skills_title(self) -> &'static str {
        self.pick(
            "Skills que no cargan (formato inválido):",
            "Skills that never load (invalid shape):",
        )
    }

    /// `doctor.flatSkillsRow`.
    #[must_use]
    pub fn flat_skills_row(self, path: &str, suggested: &str) -> String {
        if self.es() {
            format!("{path} — muévela a {suggested}")
        } else {
            format!("{path} — move it to {suggested}")
        }
    }

    /// `doctor.flatSkillsHint`.
    #[must_use]
    pub fn flat_skills_hint(self) -> &'static str {
        self.pick(
            "Claude Code descubre skills SOLO como '<nombre>/SKILL.md'. Un .md suelto no falla: simplemente no existe, sin aviso ninguno.",
            "Claude Code discovers skills ONLY as '<name>/SKILL.md'. A loose .md doesn't fail: it simply never exists, with no warning at all.",
        )
    }

    /// `doctor.foreignSkillIndexTitle`.
    #[must_use]
    pub fn foreign_skill_index_title(self) -> &'static str {
        self.pick(
            "Índice de skills de otro harness, obsoleto:",
            "Stale skill index from another harness:",
        )
    }

    /// `doctor.foreignSkillIndexRow`.
    #[must_use]
    pub fn foreign_skill_index_row(self, path: &str, indexed: usize, producer: &str) -> String {
        if self.es() {
            format!(
                "{path} indexa {indexed} skills y ninguna de esas rutas existe aquí — lo generó {producer}"
            )
        } else {
            format!(
                "{path} indexes {indexed} skills and not one of those paths exists here — written by {producer}"
            )
        }
    }

    /// `doctor.foreignSkillIndexFrozen`.
    #[must_use]
    pub fn foreign_skill_index_frozen(self, date: &str) -> String {
        if self.es() {
            format!("congelado el {date}")
        } else {
            format!("frozen on {date}")
        }
    }

    /// `doctor.foreignSkillIndexHint`.
    #[must_use]
    pub fn foreign_skill_index_hint(self) -> &'static str {
        self.pick(
            "Se presenta como autoritativo, así que un agente que busque skills en el repo se lleva rutas muertas. navori no lo toca: bórralo o agrégalo al .gitignore.",
            "It presents itself as authoritative, so an agent looking for skills in this repo walks away with dead paths. navori won't touch it: delete it or add it to .gitignore.",
        )
    }

    /// `doctor.permissionModeTitle`.
    #[must_use]
    pub fn permission_mode_title(self) -> &'static str {
        self.pick("Modo de permisos", "Permission mode")
    }

    /// `doctor.permissionModeUnsupported`.
    #[must_use]
    pub fn permission_mode_unsupported(self, mode: &str, path: &str, missing: &str) -> String {
        if self.es() {
            format!(
                "'{path}' fija defaultMode '{mode}', y en ese modo se auto-deniega todo lo que normalmente preguntaría: sin {missing} en 'permissions.allow', el implementer no puede escribir código ni el reviewer su reporte. navori soporta default, acceptEdits, plan y auto; para este modo agrega tú las reglas que tu CI necesite."
            )
        } else {
            format!(
                "'{path}' sets defaultMode '{mode}', and that mode auto-denies everything that would otherwise prompt: without {missing} in 'permissions.allow', the implementer cannot write code and the reviewer cannot write its report. navori supports default, acceptEdits, plan and auto; for this mode add the rules your CI needs yourself."
            )
        }
    }

    /// `doctor.foreignHarnessTitle`.
    #[must_use]
    pub fn foreign_harness_title(self) -> &'static str {
        self.pick("Harness ajeno", "Foreign harness")
    }

    /// `doctor.foreignHarnessAgentWord`.
    #[must_use]
    pub fn foreign_harness_agent_word(self) -> &'static str {
        self.pick("el agente", "agent")
    }

    /// `doctor.foreignHarnessSkillWord`.
    #[must_use]
    pub fn foreign_harness_skill_word(self) -> &'static str {
        self.pick("la skill", "skill")
    }

    /// `doctor.foreignHarnessConflict`.
    #[must_use]
    pub fn foreign_harness_conflict(
        self,
        what: &str,
        name: &str,
        winner_path: &str,
        loser_path: &str,
    ) -> String {
        if self.es() {
            format!("{what} '{name}': gana '{winner_path}' y '{loser_path}' queda inerte")
        } else {
            format!("{what} '{name}': '{winner_path}' wins and '{loser_path}' stays inert")
        }
    }

    /// `doctor.foreignHarnessUndecided`.
    #[must_use]
    pub fn foreign_harness_undecided(
        self,
        what: &str,
        name: &str,
        a_path: &str,
        b_path: &str,
    ) -> String {
        if self.es() {
            format!(
                "{what} '{name}' está declarado dos veces en el repo ('{a_path}' y '{b_path}') y la precedencia entre los dos layouts no está documentada — deja uno solo"
            )
        } else {
            format!(
                "{what} '{name}' is declared twice in the repo ('{a_path}' and '{b_path}') and the precedence between the two layouts is undocumented — keep one"
            )
        }
    }

    /// `doctor.foreignHarnessGitignored`.
    #[must_use]
    pub fn foreign_harness_gitignored(self) -> &'static str {
        self.pick(
            "y está fuera de control de versiones, así que el resto del equipo corre otro harness",
            "and it is outside version control, so the rest of the team runs a different harness",
        )
    }

    /// `doctor.foreignHarnessAdoptHint`.
    #[must_use]
    pub fn foreign_harness_adopt_hint(self, path: &str) -> String {
        if self.es() {
            format!(
                "adóptalo con 'navori adopt {path}' (envuelve tu contenido en un bloque managed, con backup), o asúmelo"
            )
        } else {
            format!(
                "adopt it with 'navori adopt {path}' (wraps your content in a managed block, with a backup), or live with it"
            )
        }
    }

    /// `doctor.foreignHarnessAckHint`.
    #[must_use]
    pub fn foreign_harness_ack_hint(self, id: &str) -> String {
        if self.es() {
            format!(
                "vive fuera del repo, así que navori no lo toca: resuélvelo tú, o asúmelo agregando '{id}' a project.foreignHarness.acknowledged"
            )
        } else {
            format!(
                "it lives outside the repo, so navori does not touch it: resolve it yourself, or live with it by adding '{id}' to project.foreignHarness.acknowledged"
            )
        }
    }

    /// `doctor.foreignHarnessPermission`.
    #[must_use]
    pub fn foreign_harness_permission(self, rule: &str, path: &str) -> String {
        if self.es() {
            format!(
                "'{rule}' está en 'deny' del settings de navori y en 'allow' de '{path}' — el guard queda sin efecto donde ese archivo aplica; quítala de uno de los dos"
            )
        } else {
            format!(
                "'{rule}' is in navori's settings 'deny' and in '{path}' 'allow' — the guard has no effect where that file applies; drop it from one of the two"
            )
        }
    }

    /// `doctor.foreignHarnessStaleAck`.
    #[must_use]
    pub fn foreign_harness_stale_ack(self, id: &str) -> String {
        if self.es() {
            format!(
                "'{id}' está en project.foreignHarness.acknowledged pero ya no corresponde a ningún conflicto — quítalo"
            )
        } else {
            format!(
                "'{id}' is in project.foreignHarness.acknowledged but matches no conflict any more — remove it"
            )
        }
    }

    /// `doctor.globalLayerLeftovers`.
    #[must_use]
    pub fn global_layer_leftovers(self, lines: &[String]) -> String {
        let lines = lines.join("\n");
        if self.es() {
            format!(
                "quedan restos de la capa global retirada de navori. Pasos para limpiarlos, en este orden:\n{lines}"
            )
        } else {
            format!(
                "leftovers of navori's retired global layer remain. Steps to clean them up, in this order:\n{lines}"
            )
        }
    }

    /// `doctor.globalLayerLeftoverRow`.
    #[must_use]
    pub fn global_layer_leftover_row(self, kind: &str, path: &str) -> String {
        format!("  - {kind}: {path}")
    }

    /// `doctor.globalLayerStepLaunchAgent`.
    #[must_use]
    pub fn global_layer_step_launch_agent(self, plist: &str) -> String {
        if self.es() {
            format!("  1. launchctl bootout gui/$(id -u)/com.navori.audit-collect y borra {plist}")
        } else {
            format!(
                "  1. launchctl bootout gui/$(id -u)/com.navori.audit-collect, then delete {plist}"
            )
        }
    }

    /// `doctor.globalLayerStepAuditAlways`.
    #[must_use]
    pub fn global_layer_step_audit_always(self) -> &'static str {
        self.pick(
            "     (si usas audit.mode: always, el bootout detiene su receptor)",
            "     (if you use audit.mode: always, the bootout stops its receiver)",
        )
    }

    /// `doctor.globalLayerStepSettings`.
    #[must_use]
    pub fn global_layer_step_settings(
        self,
        settings: &str,
        hook: &str,
        manifest: Option<&str>,
    ) -> String {
        // A `''` manifest is falsy in the TS too; the scan never yields one.
        let manifest = manifest.filter(|m| !m.is_empty());
        if self.es() {
            let rules = manifest.map_or_else(String::new, |m| {
                format!(" y las reglas listadas en ownedPermissions de {m}")
            });
            format!(
                "  2. en {settings}, quita las entradas SessionStart que apuntan a {hook}{rules} (antes de borrar el manifiesto)"
            )
        } else {
            let rules = manifest.map_or_else(String::new, |m| {
                format!(" and the rules listed in ownedPermissions of {m}")
            });
            format!(
                "  2. in {settings}, remove the SessionStart entries pointing to {hook}{rules} (before deleting the manifest)"
            )
        }
    }

    /// `doctor.globalLayerStepFiles`.
    #[must_use]
    pub fn global_layer_step_files(self, paths: &[&str]) -> String {
        if self.es() {
            format!("  3. borra {}", paths.join(" y "))
        } else {
            format!("  3. delete {}", paths.join(" and "))
        }
    }

    /// `doctor.globalLayerStepManifest`.
    #[must_use]
    pub fn global_layer_step_manifest(self, manifest: &str) -> String {
        if self.es() {
            format!("  4. borra {manifest}")
        } else {
            format!("  4. delete {manifest}")
        }
    }

    /// `doctor.docBudgetLever`.
    #[must_use]
    pub fn doc_budget_lever_project_context(self) -> &'static str {
        self.pick(
            "recorta 'project.criticalAreas' / 'legacyPaths' / 'libraryMigrations' en navori.config.json",
            "trim 'project.criticalAreas' / 'legacyPaths' / 'libraryMigrations' in navori.config.json",
        )
    }

    /// `doctor.docBudgetLever`.
    #[must_use]
    pub fn doc_budget_lever_preset(self) -> &'static str {
        self.pick(
            "cambia o quita el preset ('preset' en navori.config.json)",
            "change or drop the preset ('preset' in navori.config.json)",
        )
    }

    /// `doctor.docBudgetLever`.
    #[must_use]
    pub fn doc_budget_lever_plugins(self) -> &'static str {
        self.pick(
            "deshabilita los plugins que no uses ('plugins' en navori.config.json)",
            "disable the plugins you don't use ('plugins' in navori.config.json)",
        )
    }

    /// `doctor.docBudgetLever`.
    #[must_use]
    pub fn doc_budget_lever_core(self) -> &'static str {
        self.pick(
            "es un bloque core de navori: repórtalo como issue, no es tuyo de recortar",
            "this is a navori core block: report it as an issue, it isn't yours to trim",
        )
    }

    /// `doctor.nativeHooksFound(event, manager, path, absence)`.
    #[must_use]
    pub fn native_hooks_found(
        self,
        event: &str,
        manager: Option<&str>,
        path: Option<&str>,
        absence: Option<&str>,
    ) -> String {
        if let Some(manager) = non_empty(manager) {
            return if self.es() {
                format!("{event}: activo ({manager}) en {}", path.unwrap_or("null"))
            } else {
                format!("{event}: active ({manager}) at {}", path.unwrap_or("null"))
            };
        }
        let word = self.pick("ausente", "absent");
        let absence = non_empty(absence).map_or_else(String::new, |a| format!(" ({a})"));
        let path = non_empty(path).map_or_else(String::new, |p| format!(" \u{2014} {p}"));
        format!("{event}: {word}{absence}{path}")
    }

    /// `doctor.nativeHooksGateMissing(manager, absence, gitVersion)`.
    #[must_use]
    pub fn native_hooks_gate_missing(
        self,
        manager: Option<&str>,
        absence: Option<&str>,
        git_version: Option<&str>,
    ) -> String {
        let manager = non_empty(manager).map_or_else(String::new, |m| {
            if self.es() {
                format!(" (gestor: {m})")
            } else {
                format!(" (manager: {m})")
            }
        });
        let absence = non_empty(absence).map_or_else(String::new, |a| {
            if self.es() {
                format!(" \u{2014} cuenta como ausente: {a}")
            } else {
                format!(" \u{2014} counts as absent: {a}")
            }
        });
        let version = non_empty(git_version).map_or_else(String::new, |v| format!(" [{v}]"));
        if self.es() {
            format!(
                "qualityGate.nativeHooks est\u{e1} declarado pero no hay un pre-commit nativo activo en este clone o worktree{manager}{absence}{version}; navori ya no corre el gate en el commit, instala el hook (p. ej. 'bun run hooks:install') o quita la declaraci\u{f3}n"
            )
        } else {
            format!(
                "qualityGate.nativeHooks is declared but no native pre-commit is active in this clone or worktree{manager}{absence}{version}; navori no longer runs the gate on commit, install the hook (e.g. 'bun run hooks:install') or drop the declaration"
            )
        }
    }

    /// `doctor.nativeHooksPluginMissing(plugin, gitVersion)`.
    #[must_use]
    pub fn native_hooks_plugin_missing(self, plugin: &str, git_version: Option<&str>) -> String {
        let version = git_version
            .filter(|v| !v.is_empty())
            .map_or_else(String::new, |v| format!(" [{v}]"));
        if self.es() {
            format!(
                "plugins.{plugin}.nativeHook est\u{e1} declarado pero no hay pre-commit ni pre-push nativo activo en este clone o worktree{version}; el chequeo de '{plugin}' ya no corre en ning\u{fa}n lado"
            )
        } else {
            format!(
                "plugins.{plugin}.nativeHook is declared but no native pre-commit or pre-push is active in this clone or worktree{version}; the '{plugin}' check now runs nowhere"
            )
        }
    }

    /// `doctor.nativeHooksDuplicate(manager, path)`.
    #[must_use]
    pub fn native_hooks_duplicate(self, manager: Option<&str>, path: Option<&str>) -> String {
        let manager = non_empty(manager).map_or_else(String::new, |m| format!(" ({m})"));
        let path = non_empty(path).map_or_else(String::new, |p| {
            if self.es() {
                format!(" en {p}")
            } else {
                format!(" at {p}")
            }
        });
        if self.es() {
            format!(
                "hay un pre-commit nativo activo{manager}{path} y qualityGate.nativeHooks no est\u{e1} declarado: los checks mec\u{e1}nicos corren duplicados; declara \"qualityGate\": {{ \"nativeHooks\": true }} si el hook corre qualityGate.fast"
            )
        } else {
            format!(
                "a native pre-commit is active{manager}{path} and qualityGate.nativeHooks is not declared: mechanical checks run twice; declare \"qualityGate\": {{ \"nativeHooks\": true }} if the hook runs qualityGate.fast"
            )
        }
    }

    /// Native-only (spec 0075 R4): a repo hook repeats the quality gate chain. `commit` is true
    /// for `pre-commit`, the only event `qualityGate.nativeHooks` stands in for.
    #[must_use]
    pub fn native_hooks_gate_repeated(
        self,
        event: &str,
        path: Option<&str>,
        commit: bool,
    ) -> String {
        let path = non_empty(path).map_or_else(String::new, |p| {
            if self.es() {
                format!(" en {p}")
            } else {
                format!(" at {p}")
            }
        });
        match (self.es(), commit) {
            (true, true) => format!(
                "el hook {event}{path} repite la cadena de qualityGate y el gate corre dos veces; deja una sola ejecuci\u{f3}n: declara \"qualityGate\": {{ \"nativeHooks\": true }} o haz que el hook llame al gate una vez (navori nunca edita el hook)"
            ),
            (true, false) => format!(
                "el hook {event}{path} repite la cadena de qualityGate y el gate corre dos veces; deja una sola ejecuci\u{f3}n haciendo que el hook llame al gate una vez (navori nunca edita el hook)"
            ),
            (false, true) => format!(
                "the {event} hook{path} repeats the qualityGate chain, so the gate runs twice; keep one execution: declare \"qualityGate\": {{ \"nativeHooks\": true }} or have the hook call the gate once (navori never edits the hook)"
            ),
            (false, false) => format!(
                "the {event} hook{path} repeats the qualityGate chain, so the gate runs twice; keep one execution by having the hook call the gate once (navori never edits the hook)"
            ),
        }
    }

    /// Native-only (spec 0075 R5): `qualityGate.fast` runs browser tests or a production build.
    #[must_use]
    pub fn gate_fast_heavy(self, segment: &str) -> String {
        if self.es() {
            format!(
                "qualityGate.fast corre '{segment}' (pruebas de navegador o build de producci\u{f3}n), que frena cada commit; m\u{fa}evelo a qualityGate.full o a CI"
            )
        } else {
            format!(
                "qualityGate.fast runs '{segment}' (browser tests or a production build), which slows every commit; move it to qualityGate.full or CI"
            )
        }
    }

    /// Native-only (spec 0075 R9): the `publisher` config keys no longer do anything.
    #[must_use]
    pub fn obsolete_publisher_keys(self, keys: &str) -> String {
        if self.es() {
            format!(
                "claves obsoletas sin efecto en navori.config.json: {keys} (el rol publisher se retir\u{f3}; publicar es la skill publish); b\u{f3}rralas"
            )
        } else {
            format!(
                "obsolete keys with no effect in navori.config.json: {keys} (the publisher role was retired; publishing is the publish skill); remove them"
            )
        }
    }

    /// Native-only (spec 0075 R13): critical paths cover too much of the tracked files.
    #[must_use]
    pub fn critical_coverage(self, percent: &str, top: &str) -> String {
        if self.es() {
            format!(
                "las \u{e1}reas cr\u{ed}ticas cubren el {percent}% de los archivos versionados (m\u{e1}s del 25%), sobre todo {top}; acota project.criticalPaths para que la revisi\u{f3}n extra conserve sentido"
            )
        } else {
            format!(
                "critical areas cover {percent}% of tracked files (more than 25%), mostly {top}; narrow project.criticalPaths so the extra review keeps its meaning"
            )
        }
    }
}

/// `remove.confirm(id)`.
#[must_use]
pub fn remove_confirm(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => {
            format!(
                "\u{bf}Quitar '{id}'? Se desactiva y se limpian sus bloques, sub-bloques y scripts."
            )
        }
        Lang::En => format!(
            "Remove '{id}'? It's disabled and its blocks, sub-blocks and scripts are cleaned up."
        ),
    }
}

/// `common.aborted` of the commands that ask before they write.
#[must_use]
pub const fn common_aborted(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "Abortado",
        Lang::En => "Aborted",
    }
}

/// The error of R4 (spec 0067): no terminal to ask on, naming the flag that answers the question.
#[must_use]
pub fn prompt_not_interactive(lang: Lang, flag: &str) -> String {
    match lang {
        Lang::Es => format!(
            "No hay una terminal interactiva para preguntar: usa {flag} para continuar sin preguntar"
        ),
        Lang::En => format!(
            "There is no interactive terminal to ask on: use {flag} to continue without asking"
        ),
    }
}

/// The strings of `init`'s non-interactive path (`commands/init.ts`, `commands/init-format.ts`),
/// each one byte-identical to its `lib/i18n.ts` twin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Init(pub Lang);

impl Init {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.es() { es } else { en }
    }

    /// `dirNotFound`.
    #[must_use]
    pub fn dir_not_found(self, dir: &str) -> String {
        if self.es() {
            format!("Directorio no encontrado: {dir}")
        } else {
            format!("Directory not found: {dir}")
        }
    }

    /// `configExists`.
    #[must_use]
    pub fn config_exists(self, path: &str) -> String {
        if self.es() {
            format!(
                "navori.config.json ya existe en {path}. Para ponerte al día corre 'navori refresh'; para ajustar la config 'navori configure'; para re-renderizar 'navori render --apply'; para revisar el estado 'navori doctor'."
            )
        } else {
            format!(
                "navori.config.json already exists at {path}. Run 'navori refresh' to catch up; 'navori configure' to tweak config; 'navori render --apply' to re-render; 'navori doctor' to inspect state."
            )
        }
    }

    /// `workspaceNotFoundInit`.
    #[must_use]
    pub fn workspace_not_found_init(self, name: &str) -> String {
        if self.es() {
            format!(
                "El workspace '{name}' no existe en esta máquina. Créalo con 'navori workspace init {name}', o corre el init sin --workspace y después 'navori workspace link {name}' para crearlo y registrar este repo."
            )
        } else {
            format!(
                "Workspace '{name}' does not exist on this machine. Create it with 'navori workspace init {name}', or run init without --workspace and then 'navori workspace link {name}' to create it and register this repo."
            )
        }
    }

    /// `workspaceAmbiguous`.
    #[must_use]
    pub fn workspace_ambiguous(self, names: &[String]) -> String {
        let list = names.join(", ");
        if self.es() {
            format!(
                "Este repo ya está registrado en más de un workspace ({list}) — no puedo elegir por ti. Pasa uno explícito con --workspace <name>."
            )
        } else {
            format!(
                "This repo is already registered in more than one workspace ({list}) — can't pick one for you. Pass one explicitly with --workspace <name>."
            )
        }
    }

    /// `workspaceDefaultsTitle`.
    #[must_use]
    pub fn workspace_defaults_title(self, name: &str) -> String {
        if self.es() {
            format!("Defaults del workspace · {name}")
        } else {
            format!("Workspace defaults · {name}")
        }
    }

    /// `detectedTitle`.
    #[must_use]
    pub fn detected_title(self) -> &'static str {
        self.pick("Detectado en este repo", "Detected from this repo")
    }

    /// `filesFoundTitle`.
    #[must_use]
    pub fn files_found_title(self) -> &'static str {
        self.pick("Archivos encontrados", "Files found")
    }

    /// `presetGapNotice`.
    #[must_use]
    pub fn preset_gap_notice(self, stack: &str) -> String {
        if self.es() {
            format!(
                "Detecté un proyecto '{stack}', pero todavía no hay un preset oficial para ese stack. Se instala el harness completo (agentes, gates, protocolo, SDD) y funciona desde ya; lo único que falta son skills específicas de '{stack}'. Quedas con el baseline (preset: custom). Para cubrir el hueco: crea tu preset local con 'navori preset init {stack}', o agrega skills sueltas en project.localSkills."
            )
        } else {
            format!(
                "Detected a '{stack}' project, but there's no official preset for that stack yet. The full harness installs (agents, gates, protocol, SDD) and works right away; the only thing missing are '{stack}'-specific skills. You stay on the baseline (preset: custom). To cover the gap: scaffold your local preset with 'navori preset init {stack}', or add individual skills via project.localSkills."
            )
        }
    }

    /// `placeholderNameNotice`.
    #[must_use]
    pub fn placeholder_name_notice(self, name: &str) -> String {
        if self.es() {
            format!(
                "El name '{name}' parece un placeholder de scaffold (heredado del package.json sin renombrar). Renómbralo en package.json o edita \"name\" en navori.config.json si no es el nombre real del repo."
            )
        } else {
            format!(
                "The name '{name}' looks like a scaffold placeholder (carried over from an un-renamed package.json). Rename it in package.json or edit \"name\" in navori.config.json if it isn't the repo's real name."
            )
        }
    }

    /// `detectionFailedYes`.
    #[must_use]
    pub fn detection_failed_yes(self) -> &'static str {
        self.pick(
            "No detecté el nombre del proyecto. Corre sin --yes/--recommended para darlo.",
            "Could not detect project name. Run without --yes/--recommended to provide one.",
        )
    }

    /// `pluginsAlwaysOn`.
    #[must_use]
    pub fn plugins_always_on(self, list: &str) -> String {
        if self.es() {
            format!("Incluidos siempre con navori: {list} (no hace falta elegirlos)")
        } else {
            format!("Always included with navori: {list} (no need to pick them)")
        }
    }

    /// `fullModeEnabled`.
    #[must_use]
    pub fn full_mode_enabled(self) -> &'static str {
        self.pick(
            "Modo full: plugins por defecto (codegraph es opt-in) + pre-commit hook + scan-monorepo + project block estricto (posture/reviewRigor/testsForNewCode).",
            "Full mode: default plugins (codegraph is opt-in) + pre-commit hook + monorepo scan + strict project block (posture/reviewRigor/testsForNewCode).",
        )
    }

    /// `recPluginsEnabled`.
    #[must_use]
    pub fn rec_plugins_enabled(self, list: &str) -> String {
        if self.es() {
            format!("Plugins recomendados activados: {list}")
        } else {
            format!("Recommended plugins enabled: {list}")
        }
    }

    /// `monorepoDetectedYes`.
    #[must_use]
    pub fn monorepo_detected_yes(self, count: usize, list: &str) -> String {
        if self.es() {
            format!("Detectados {count} workspace(s) en monorepo: {list}")
        } else {
            format!("Detected {count} workspace(s) in monorepo: {list}")
        }
    }

    /// `monorepoDetectedTitle`.
    #[must_use]
    pub fn monorepo_detected_title(self) -> &'static str {
        self.pick(
            "Workspaces detectados en el monorepo:",
            "Workspaces detected in the monorepo:",
        )
    }

    /// `monorepoAddPrompt`.
    #[must_use]
    pub fn monorepo_add_prompt(self, count: usize) -> String {
        if self.es() {
            format!("¿Agregar {count} workspace(s) a monorepo.workspaces[]?")
        } else {
            format!("Add {count} workspace(s) to monorepo.workspaces[]?")
        }
    }

    /// `monorepoUseSuggested`.
    #[must_use]
    pub fn monorepo_use_suggested(self) -> &'static str {
        self.pick(
            "¿Usar el preset sugerido en cada workspace?",
            "Use the suggested preset for every workspace?",
        )
    }

    /// `monorepoPresetFor`.
    #[must_use]
    pub fn monorepo_preset_for(self, path: &str) -> String {
        if self.es() {
            format!("Preset para {path}")
        } else {
            format!("Preset for {path}")
        }
    }

    /// `claudeEngineMissingWarning`.
    #[must_use]
    pub fn claude_engine_missing_warning(self) -> &'static str {
        self.pick(
            "Los engines elegidos no incluyen 'claude' — el harness no va a cargar en sesiones de Claude Code (CLAUDE.md/.claude/ no se generan). Agrega 'claude' a los engines si vas a usar Claude Code.",
            "Selected engines don't include 'claude' — the harness will not load in Claude Code sessions (CLAUDE.md/.claude/ won't be generated). Add 'claude' to engines if you plan to use Claude Code.",
        )
    }

    /// `wroteConfig`.
    #[must_use]
    pub fn wrote_config(self, path: &str) -> String {
        if self.es() {
            format!("Escribí {path}")
        } else {
            format!("Wrote {path}")
        }
    }

    /// `qualityGateFallbackApplied`.
    #[must_use]
    pub fn quality_gate_fallback_applied(self, command: &str) -> String {
        if self.es() {
            format!("Quality gate fallback aplicado: {command}")
        } else {
            format!("Quality gate fallback applied: {command}")
        }
    }

    /// `qualityGateNotDetected`.
    #[must_use]
    pub fn quality_gate_not_detected(self) -> &'static str {
        self.pick(
            "No detecté quality gate en package.json. El harness va a mostrar 'quality gate sin configurar' donde iría el comando y el hook pre-commit no se va a generar. Corre 'navori configure quality-gate' o agrega scripts (`typecheck`, `lint`, `test`) en package.json y re-renderea.",
            "No quality gate detected in package.json. The harness will show 'quality gate sin configurar' where the command would go and the pre-commit hook will not be generated. Run 'navori configure quality-gate' or add scripts (`typecheck`, `lint`, `test`) to package.json and re-render.",
        )
    }

    /// `existingInfraMerge`.
    #[must_use]
    pub fn existing_infra_merge(self) -> &'static str {
        self.pick(
            "Detecté CLAUDE.md, AGENTS.md o settings propios — navori los va a fusionar y tu contenido se conserva",
            "Found your own CLAUDE.md, AGENTS.md or settings — navori will merge into them and your content is preserved",
        )
    }

    /// `existingInfraYesMode`.
    #[must_use]
    pub fn existing_infra_yes_mode(self) -> &'static str {
        self.pick(
            "Detecté infraestructura Claude — uso modo 'coexist' (seguro)",
            "Existing Claude infrastructure detected — using 'coexist' mode (safe)",
        )
    }

    /// `doneExistingUntouched`.
    #[must_use]
    pub fn done_existing_untouched(self) -> &'static str {
        self.pick(
            "Listo — archivos existentes intactos. Corre 'navori render --apply' cuando quieras.",
            "Done — existing files not touched. Run 'navori render --apply' when ready.",
        )
    }

    /// `done`.
    #[must_use]
    pub fn done(self) -> &'static str {
        self.pick("Listo", "Done")
    }

    /// `fullBinariesToInstall`.
    #[must_use]
    pub fn full_binaries_to_install(self, list: &str) -> String {
        if self.es() {
            format!(
                "Faltan binarios de plugins activados (los hooks de esos plugins no corren hasta instalarlos; 'navori doctor' los reporta como advertencia): {list}"
            )
        } else {
            format!(
                "Enabled plugins are missing their binaries (their hooks won't run until installed; 'navori doctor' reports them as a warning): {list}"
            )
        }
    }

    /// `externalProviderSetupHint`.
    #[must_use]
    pub fn external_provider_setup_hint(self, url: &str) -> String {
        if self.es() {
            format!(
                "codegraph/tgrep necesitan un paso extra después de instalar el binario (índice + aprobación del MCP): {url}"
            )
        } else {
            format!(
                "codegraph/tgrep need an extra step after the binary lands (index + MCP approval): {url}"
            )
        }
    }

    /// `binariesToInstall`.
    #[must_use]
    pub fn binaries_to_install(self, list: &str) -> String {
        if self.es() {
            format!(
                "Faltan binarios de plugins habilitados (sus hooks/MCP no van a funcionar hasta instalarlos; 'navori doctor' los reporta como advertencia): {list}"
            )
        } else {
            format!(
                "Enabled plugins are missing their binaries (their hooks/MCP won't work until installed; 'navori doctor' reports them as a warning): {list}"
            )
        }
    }

    /// `binariesMultilineInstallHint`.
    #[must_use]
    pub fn binaries_multiline_install_hint(self) -> &'static str {
        self.pick(
            "el comando de instalación tiene varios pasos — corre 'navori doctor' para verlo completo",
            "the install command has several steps — run 'navori doctor' to see it in full",
        )
    }

    /// `prettierIgnoreWritten`.
    #[must_use]
    pub fn prettier_ignore_written(self, entries: &str) -> String {
        if self.es() {
            format!(
                "Prettier detectado: agregué {entries} a .prettierignore. Si el formateador reescribe esos archivos invalida el hash de cada bloque managed y el harness se congela (#523)."
            )
        } else {
            format!(
                "Prettier detected: added {entries} to .prettierignore. If the formatter rewrites those files it invalidates every managed block's hash and freezes the harness (#523)."
            )
        }
    }

    /// `prettierIgnoreSkipped`.
    #[must_use]
    pub fn prettier_ignore_skipped(self) -> &'static str {
        self.pick(
            "El bloque managed de .prettierignore está editado a mano: lo conservé. Verifica que siga ignorando los archivos del harness o el formateador puede congelarlo (#523).",
            "The managed block in .prettierignore was hand-edited: it was preserved. Check that it still ignores the harness files or the formatter can freeze it (#523).",
        )
    }

    /// `preCommitHookWritten`.
    #[must_use]
    pub fn pre_commit_hook_written(self, path: &str) -> String {
        if self.es() {
            format!("Pre-commit hook escrito en {path} — sáltalo con 'git commit --no-verify'")
        } else {
            format!("Pre-commit hook written to {path} — bypass with 'git commit --no-verify'")
        }
    }

    /// `preCommitHookExists`.
    #[must_use]
    pub fn pre_commit_hook_exists(self, path: &str) -> String {
        if self.es() {
            format!("Ya existe un pre-commit hook en {path} — no lo piso")
        } else {
            format!("A pre-commit hook already exists at {path} — leaving it alone")
        }
    }

    /// `notDetectedAsk`.
    #[must_use]
    pub fn not_detected_ask(self) -> &'static str {
        self.pick(
            "(no detectado — voy a preguntar)",
            "(not detected — will ask)",
        )
    }

    /// `defaultNoGit`.
    #[must_use]
    pub fn default_no_git(self) -> &'static str {
        self.pick("(default — no detecté git)", "(default — no git detected)")
    }

    /// `foundInRepo`.
    #[must_use]
    pub fn found_in_repo(self) -> &'static str {
        self.pick("(encontrado en el repo)", "(found in repo)")
    }

    /// `defaultNothing`.
    #[must_use]
    pub fn default_nothing(self) -> &'static str {
        self.pick(
            "(default — no detecté nada)",
            "(default — nothing detected)",
        )
    }

    /// `suggested`.
    #[must_use]
    pub fn suggested(self) -> &'static str {
        self.pick("(sugerido)", "(suggested)")
    }

    /// `assetDefaultEs`.
    #[must_use]
    pub fn asset_default_es(self) -> &'static str {
        self.pick(
            "(default — cámbialo en el wizard si necesitas 'en')",
            "(default — change in wizard if you need 'en' fallback)",
        )
    }

    /// `fromScripts`.
    #[must_use]
    pub fn from_scripts(self) -> &'static str {
        self.pick(
            "(de scripts en package.json)",
            "(from package.json scripts)",
        )
    }

    /// `from`.
    #[must_use]
    pub fn from(self, source: &str) -> String {
        if self.es() {
            format!("(de {source})")
        } else {
            format!("(from {source})")
        }
    }

    /// `present`.
    #[must_use]
    pub fn present(self) -> &'static str {
        self.pick("presente", "present")
    }

    /// `presentGitignored`.
    #[must_use]
    pub fn present_gitignored(self) -> &'static str {
        self.pick("presente (gitignored)", "present (gitignored)")
    }

    /// `filesCount`.
    #[must_use]
    pub fn files_count(self, count: usize) -> String {
        if self.es() {
            format!("{count} archivo(s)")
        } else {
            format!("{count} file(s)")
        }
    }

    /// `featuresCount`.
    #[must_use]
    pub fn features_count(self, count: usize) -> String {
        format!("{count} feature(s)")
    }

    /// `wsNoDefaults`.
    #[must_use]
    pub fn ws_no_defaults(self) -> &'static str {
        self.pick(
            "(el workspace no tiene defaults configurados)",
            "(workspace has no defaults configured)",
        )
    }

    /// `noneEnabled`.
    #[must_use]
    pub fn none_enabled(self) -> &'static str {
        self.pick("(ninguno activado)", "(none enabled)")
    }
}

/// The strings of `init`'s interactive wizard (`commands/init.ts`, spec 0068 M3), each one
/// byte-identical to its `lib/i18n.ts` twin.
impl Init {
    /// `pickLanguage`.
    #[must_use]
    pub fn pick_language(self) -> &'static str {
        self.pick(
            "¿En qué idioma quieres el wizard?",
            "Which language do you want the wizard in?",
        )
    }

    /// `pickLanguageEs`.
    #[must_use]
    pub fn pick_language_es(self) -> &'static str {
        self.pick("Español (default)", "Español")
    }

    /// `pickLanguageEn`.
    #[must_use]
    pub fn pick_language_en(self) -> &'static str {
        self.pick("English", "English (default)")
    }

    /// `useTheseValues`.
    #[must_use]
    pub fn use_these_values(self) -> &'static str {
        self.pick("¿Usar estos valores?", "Use these values?")
    }

    /// `projectNameUndetectedAdjust`.
    #[must_use]
    pub fn project_name_undetected_adjust(self) -> &'static str {
        self.pick(
            "No detecté el nombre del proyecto. ¿Ajustar?",
            "Project name could not be detected. Adjust?",
        )
    }

    /// `whatToChange`.
    #[must_use]
    pub fn what_to_change(self) -> &'static str {
        self.pick("¿Qué quieres cambiar?", "What do you want to change?")
    }

    /// `labelProjectName`.
    #[must_use]
    pub fn label_project_name(self) -> &'static str {
        self.pick("Nombre del proyecto", "Project name")
    }

    /// `labelLanguage`.
    #[must_use]
    pub fn label_language(self) -> &'static str {
        self.pick("Idioma", "Language")
    }

    /// `labelWorkspace`.
    #[must_use]
    pub fn label_workspace(self) -> &'static str {
        "Workspace"
    }

    /// `labelEngines`.
    #[must_use]
    pub fn label_engines(self) -> &'static str {
        "Engines"
    }

    /// `labelPreset`.
    #[must_use]
    pub fn label_preset(self) -> &'static str {
        "Preset"
    }

    /// `labelBranchBase`.
    #[must_use]
    pub fn label_branch_base(self) -> &'static str {
        self.pick("Branch base", "Base branch")
    }

    /// `labelQualityGate`.
    #[must_use]
    pub fn label_quality_gate(self) -> &'static str {
        "Quality gate"
    }

    /// `notDetectedParen`.
    #[must_use]
    pub fn not_detected_paren(self) -> &'static str {
        self.pick("(no detectado)", "(not detected)")
    }

    /// `defaultParen`.
    #[must_use]
    pub fn default_paren(self) -> &'static str {
        "default"
    }

    /// `projectNameKebab`.
    #[must_use]
    pub fn project_name_kebab(self) -> &'static str {
        self.pick(
            "Nombre del proyecto (kebab-case)",
            "Project name (kebab-case)",
        )
    }

    /// `mustBeKebab`.
    #[must_use]
    pub fn must_be_kebab(self) -> &'static str {
        self.pick(
            "Debe ser kebab-case (minúsculas y guiones)",
            "Must be kebab-case (lowercase, hyphens)",
        )
    }

    /// `languageForAssets`.
    #[must_use]
    pub fn language_for_assets(self) -> &'static str {
        self.pick(
            "Idioma de los managed assets del core",
            "Language for managed Core assets",
        )
    }

    /// `assetEsLabel`.
    #[must_use]
    pub fn asset_es_label(self) -> &'static str {
        self.pick(
            "Español (default — cobertura completa)",
            "Español (full coverage)",
        )
    }

    /// `assetEnLabel`.
    #[must_use]
    pub fn asset_en_label(self) -> &'static str {
        self.pick(
            "English (limitado — cae a español si el asset no está localizado)",
            "English (limited — falls back to es if asset not localized)",
        )
    }

    /// `workspaceOptional`.
    #[must_use]
    pub fn workspace_optional(self) -> &'static str {
        self.pick(
            "Workspace (opcional, ej: bonum, navori)",
            "Workspace (optional, e.g. bonum, navori)",
        )
    }

    /// `leaveEmpty`.
    #[must_use]
    pub fn leave_empty(self) -> &'static str {
        self.pick("vacío = ninguno", "leave empty for none")
    }

    /// `enginesToTarget`.
    #[must_use]
    pub fn engines_to_target(self) -> &'static str {
        self.pick("Engines a generar", "Engines to target")
    }

    /// `stackPresetFreeText`.
    #[must_use]
    pub fn stack_preset_free_text(self) -> &'static str {
        self.pick(
            "Preset del stack (texto libre por ahora)",
            "Stack preset (free text for v1)",
        )
    }

    /// `baseBranch`.
    #[must_use]
    pub fn base_branch(self) -> &'static str {
        self.pick("Branch base", "Base branch")
    }

    /// `qualityGateFast`.
    #[must_use]
    pub fn quality_gate_fast(self) -> &'static str {
        self.pick(
            "Quality gate (fast — corre en Stop hook)",
            "Quality gate (fast — runs on Stop hook)",
        )
    }

    /// `qualityGateFull`.
    #[must_use]
    pub fn quality_gate_full(self) -> &'static str {
        self.pick(
            "Quality gate (full — corre antes de cerrar sesión)",
            "Quality gate (full — runs before close session)",
        )
    }

    /// `pluginsToEnable`.
    #[must_use]
    pub fn plugins_to_enable(self) -> &'static str {
        self.pick("Plugins a activar", "Plugins to enable")
    }

    /// `renderNow`.
    #[must_use]
    pub fn render_now(self) -> &'static str {
        self.pick("¿Renderizar CLAUDE.md ahora?", "Render CLAUDE.md now?")
    }

    /// `previewTitle`.
    #[must_use]
    pub fn preview_title(self) -> &'static str {
        self.pick("Resumen del config", "Config summary")
    }

    /// `previewAction`.
    #[must_use]
    pub fn preview_action(self) -> &'static str {
        self.pick("¿Está bien?", "Does this look right?")
    }

    /// `saveAndContinue`.
    #[must_use]
    pub fn save_and_continue(self) -> &'static str {
        self.pick("Sí, continuar", "Yes, continue")
    }

    /// `adjustSomething`.
    #[must_use]
    pub fn adjust_something(self) -> &'static str {
        self.pick("Ajustar algo", "Adjust something")
    }

    /// `whatToEdit`.
    #[must_use]
    pub fn what_to_edit(self) -> &'static str {
        self.pick("¿Qué quieres ajustar?", "What do you want to adjust?")
    }

    /// `backToPreview`.
    #[must_use]
    pub fn back_to_preview(self) -> &'static str {
        self.pick("← volver al resumen", "← back to summary")
    }

    /// `cancelAndExit`.
    #[must_use]
    pub fn cancel_and_exit(self) -> &'static str {
        self.pick("Cancelar y salir", "Cancel and exit")
    }

    /// `editField`.
    #[must_use]
    pub fn edit_field(self, label: &str) -> String {
        if self.es() {
            format!("Editar {label}")
        } else {
            format!("Edit {label}")
        }
    }

    /// `pluginsNone`.
    #[must_use]
    pub fn plugins_none(self) -> &'static str {
        self.pick("(ninguno)", "(none)")
    }

    /// `projectPromptsIntro`.
    #[must_use]
    pub fn project_prompts_intro(self) -> &'static str {
        self.pick(
            "Ahora unas preguntas para afinar el harness a tu repo (lo que navori no puede detectar). Las respuestas se vuelven reglas activas que los agentes siguen.",
            "A few questions to tune the harness to your repo (what navori can't detect). Answers become active rules the agents follow.",
        )
    }

    /// `projectPromptsAsk`.
    #[must_use]
    pub fn project_prompts_ask(self) -> &'static str {
        self.pick("¿Quieres contestarlas ahora?", "Answer them now?")
    }

    /// `projectPromptsSkip`.
    #[must_use]
    pub fn project_prompts_skip(self) -> &'static str {
        self.pick(
            "Saltear (después con 'navori configure')",
            "Skip (run 'navori configure' later)",
        )
    }

    /// `projectPromptsRun`.
    #[must_use]
    pub fn project_prompts_run(self) -> &'static str {
        self.pick("Contestar", "Answer")
    }

    /// `projectPromptsOptional`.
    #[must_use]
    pub fn project_prompts_optional(self) -> &'static str {
        self.pick(
            "(opcional — deja vacío para omitir)",
            "(optional — leave empty to skip)",
        )
    }

    /// `projectPromptsSkipNote`.
    #[must_use]
    pub fn project_prompts_skip_note(self) -> &'static str {
        self.pick(
            "Omití las preguntas de proyecto. Corre 'navori configure' cuando quieras llenarlas.",
            "Skipped project prompts. Run 'navori configure' when you want to fill them.",
        )
    }

    /// `phaseGeneral`.
    #[must_use]
    pub fn phase_general(self) -> &'static str {
        self.pick(
            "Fase 1 · general — postura del repo",
            "Phase 1 · general — repo posture",
        )
    }

    /// `phaseSpecific`.
    #[must_use]
    pub fn phase_specific(self) -> &'static str {
        self.pick(
            "Fase 2 · específica — reglas concretas",
            "Phase 2 · specific — concrete rules",
        )
    }

    /// `projectPromptSkipOption`.
    #[must_use]
    pub fn project_prompt_skip_option(self) -> &'static str {
        self.pick("— sin preferencia / saltar —", "— no preference / skip —")
    }

    /// `existingInfraDetected`.
    #[must_use]
    pub fn existing_infra_detected(self) -> &'static str {
        self.pick(
            "Detecté infraestructura Claude:",
            "Existing Claude infrastructure detected:",
        )
    }

    /// `howToAdopt`.
    #[must_use]
    pub fn how_to_adopt(self) -> &'static str {
        self.pick(
            "¿Cómo quieres adoptar navori?",
            "How do you want to adopt navori?",
        )
    }

    /// `coexistLabel`.
    #[must_use]
    pub fn coexist_label(self) -> &'static str {
        self.pick("Coexistir (recomendado)", "Coexist (recommended)")
    }

    /// `coexistHint`.
    #[must_use]
    pub fn coexist_hint(self) -> &'static str {
        self.pick(
            "agrega lo que falta, no modifica lo existente",
            "add what's missing, never modify existing files",
        )
    }

    /// `replaceLabel`.
    #[must_use]
    pub fn replace_label(self) -> &'static str {
        self.pick("Reemplazar", "Replace")
    }

    /// `replaceHint`.
    #[must_use]
    pub fn replace_hint(self) -> &'static str {
        self.pick(
            "respalda todo a ~/.navori/migrations/<ts>/ y arranca limpio",
            "backup everything to ~/.navori/migrations/<ts>/ and start fresh",
        )
    }

    /// `replaceConfirm`.
    #[must_use]
    pub fn replace_confirm(self) -> &'static str {
        self.pick(
            "Esto moverá .claude/, CLAUDE.md, AGENTS.md, CHECKPOINTS.md, feature_list.json, progress/, specs/ a ~/.navori/migrations/. ¿Continuar?",
            "This will move .claude/, CLAUDE.md, AGENTS.md, CHECKPOINTS.md, feature_list.json, progress/, specs/ to ~/.navori/migrations/. Continue?",
        )
    }

    /// `backedUp`.
    #[must_use]
    pub fn backed_up(self, count: usize, path: &str) -> String {
        if self.es() {
            format!("Respaldé {count} elemento(s) en {path}")
        } else {
            format!("Backed up {count} item(s) to {path}")
        }
    }

    /// `removedOriginals`.
    #[must_use]
    pub fn removed_originals(self, cwd: &str) -> String {
        if self.es() {
            format!("Borré los originales de {cwd}")
        } else {
            format!("Removed originals from {cwd}")
        }
    }

    /// `doneSkippedRender`.
    #[must_use]
    pub fn done_skipped_render(self) -> &'static str {
        self.pick("Listo (omití el render)", "Done (skipped render)")
    }

    /// `doneRunLater`.
    #[must_use]
    pub fn done_run_later(self) -> &'static str {
        self.pick(
            "Listo (corre 'navori render --apply' cuando quieras)",
            "Done (run 'navori render --apply' when ready)",
        )
    }

    /// `harnessReady`.
    #[must_use]
    pub fn harness_ready(self) -> &'static str {
        self.pick("Tu harness está listo", "Your harness is ready")
    }

    /// `preCommitHookPrompt`.
    #[must_use]
    pub fn pre_commit_hook_prompt(self) -> &'static str {
        self.pick(
            "¿Scaffoldear un pre-commit hook que corra 'navori doctor --strict'? (opt-in)",
            "Scaffold a pre-commit hook that runs 'navori doctor --strict'? (opt-in)",
        )
    }

    /// `cancelled`.
    #[must_use]
    pub fn cancelled(self) -> &'static str {
        self.pick("Cancelado", "Cancelled")
    }

    /// `monorepoNoWorkspaces`.
    #[must_use]
    pub fn monorepo_no_workspaces(self) -> &'static str {
        self.pick(
            "Monorepo detectado pero no se encontraron workspaces en pnpm-workspace.yaml/package.json#workspaces.",
            "Monorepo detected but no workspaces found in pnpm-workspace.yaml/package.json#workspaces.",
        )
    }

    /// The message of the native render step when the render it would run is one only the TS
    /// reproduces (spec 0068 D2): the config is already written, so it asks for `navori render`.
    /// New in the port: the TS renders in process.
    #[must_use]
    pub fn render_needs_native_command(self) -> &'static str {
        self.pick(
            "No pude renderizar con esta configuración desde 'init'. La config ya está escrita: corre 'navori render --apply' para renderizar el harness.",
            "Could not render with this configuration from 'init'. The config is already written: run 'navori render --apply' to render the harness.",
        )
    }

    /// The error of a config that does not validate after the last answer (the TS lets the zod
    /// error escape). Nothing was written.
    #[must_use]
    pub fn config_does_not_validate(self) -> &'static str {
        self.pick(
            "navori.config.json no valida el schema; no se escribió nada.",
            "navori.config.json does not match the schema; nothing was written.",
        )
    }
}

/// `common.dirNotFound(dir)`.
#[must_use]
pub fn common_dir_not_found(lang: Lang, dir: &str) -> String {
    match lang {
        Lang::Es => format!("Directorio no encontrado: {dir}"),
        Lang::En => format!("Directory not found: {dir}"),
    }
}

/// `tc(lang).cliUpdate`: the strings `navori update` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliUpdate(pub Lang);

impl CliUpdate {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    /// `upToDate(version)`.
    #[must_use]
    pub fn up_to_date(self, version: &str) -> String {
        if self.es() {
            format!("navori {version} está al día")
        } else {
            format!("navori {version} is up to date")
        }
    }

    /// `offline`.
    #[must_use]
    pub fn offline(self) -> &'static str {
        if self.es() {
            "No pude consultar la última versión de navori; sigo con refresh."
        } else {
            "Could not check the latest navori version; continuing with refresh."
        }
    }

    /// `available(current, latest)`.
    #[must_use]
    pub fn available(self, current: &str, latest: &str) -> String {
        if self.es() {
            format!("navori {latest} disponible (actual: {current})")
        } else {
            format!("navori {latest} available (current: {current})")
        }
    }

    /// `willRun(command)`.
    #[must_use]
    pub fn will_run(self, command: &str) -> String {
        if self.es() {
            format!("Se ejecutará: {command}")
        } else {
            format!("Will run: {command}")
        }
    }

    /// `confirm(latest)`.
    #[must_use]
    pub fn confirm(self, latest: &str) -> String {
        if self.es() {
            format!("¿Actualizar navori a {latest}?")
        } else {
            format!("Update navori to {latest}?")
        }
    }

    /// `declined(command)`.
    #[must_use]
    pub fn declined(self, command: &str) -> String {
        if self.es() {
            format!("No actualicé la CLI. Cuando quieras: {command}")
        } else {
            format!("CLI not updated. When ready: {command}")
        }
    }

    /// `nonInteractive(command)`.
    #[must_use]
    pub fn non_interactive(self, command: &str) -> String {
        if self.es() {
            format!("Sin terminal interactiva no instalo nada. Corre tú: {command} (o usa --yes)")
        } else {
            format!(
                "No interactive terminal, so nothing is installed. Run it yourself: {command} (or pass --yes)"
            )
        }
    }

    /// `installFailed(command)`.
    #[must_use]
    pub fn install_failed(self, command: &str) -> String {
        if self.es() {
            format!("Falló la instalación. Corre a mano: {command}")
        } else {
            format!("Install failed. Run it manually: {command}")
        }
    }

    /// `manualRefresh(command)`.
    #[must_use]
    pub fn manual_refresh(self, command: &str) -> String {
        if self.es() {
            format!(
                "CLI actualizada. No pude ubicar el binario global con certeza; corre a mano: {command}"
            )
        } else {
            format!(
                "CLI updated. Could not locate the global binary with certainty; run it manually: {command}"
            )
        }
    }

    /// `reexecFailed`.
    #[must_use]
    pub fn reexec_failed(self) -> &'static str {
        if self.es() {
            "Falló 'navori refresh' con la versión nueva."
        } else {
            "'navori refresh' failed with the new version."
        }
    }

    /// `cliOnlyDone`.
    #[must_use]
    pub fn cli_only_done(self) -> &'static str {
        if self.es() {
            "CLI actualizada (--cli-only: omito refresh)"
        } else {
            "CLI updated (--cli-only: skipping refresh)"
        }
    }
}

/// `tc(lang).add`: the strings `navori add` prints, `--suggest` included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Add(pub Lang);

impl Add {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.es() { es } else { en }
    }

    /// `pluginRequired`.
    #[must_use]
    pub fn plugin_required(self) -> &'static str {
        self.pick(
            "Pasa un plugin id (ej. 'navori add engram') o usa --suggest para ver recomendaciones.",
            "Pass a plugin id (e.g. 'navori add engram') or use --suggest to see recommendations.",
        )
    }

    /// `none`.
    #[must_use]
    pub fn none(self) -> &'static str {
        self.pick("(ninguno)", "(none)")
    }

    /// `suggestedPreset(stack, preset, current)`.
    #[must_use]
    pub fn suggested_preset(self, stack: &str, preset: &str, current: &str) -> String {
        if self.es() {
            format!(
                "Preset: detecté {stack} → sugerido {preset} (actual: {current}) — cámbialo con 'navori configure' o edita navori.config.json."
            )
        } else {
            format!(
                "Preset: detected {stack} → suggested {preset} (current: {current}) — change it with 'navori configure' or edit navori.config.json."
            )
        }
    }

    /// `suggestedEngram`.
    #[must_use]
    pub fn suggested_engram(self) -> &'static str {
        self.pick(
            "Plugin engram: memoria persistente entre sesiones — 'navori add engram'.",
            "Plugin engram: persistent memory across sessions — 'navori add engram'.",
        )
    }

    /// `suggestedProvider(id)`.
    #[must_use]
    pub fn suggested_provider(self, id: &str) -> String {
        if self.es() {
            format!("Proveedor externo disponible: '{id}' — 'navori add {id}'.")
        } else {
            format!("Available external provider: '{id}' — 'navori add {id}'.")
        }
    }

    /// `nothingToSuggest`.
    #[must_use]
    pub fn nothing_to_suggest(self) -> &'static str {
        self.pick(
            "Nada que sugerir — el preset coincide con el stack, engram ya está habilitado y no hay proveedores externos disponibles sin habilitar.",
            "Nothing to suggest — the preset matches the stack, engram is already enabled, and there's no available external provider left to enable.",
        )
    }

    /// `suggestionsTitle`.
    #[must_use]
    pub fn suggestions_title(self) -> &'static str {
        self.pick("Sugerencias", "Suggestions")
    }

    /// `suggestionsOutro`.
    #[must_use]
    pub fn suggestions_outro(self) -> &'static str {
        self.pick(
            "Sugerencias, no aplicadas — corre 'navori add <id>' o 'navori configure'.",
            "Suggestions only, not applied — run 'navori add <id>' or 'navori configure'.",
        )
    }

    /// `unknownPlugin(id, known)`.
    #[must_use]
    pub fn unknown_plugin(self, id: &str, known: &str) -> String {
        if self.es() {
            format!("Plugin desconocido '{id}'. Conocidos: {known}")
        } else {
            format!("Unknown plugin '{id}'. Known: {known}")
        }
    }

    /// `retiredPlugin(id, removedIn)`.
    #[must_use]
    pub fn retired_plugin(self, id: &str, removed_in: &str) -> String {
        if self.es() {
            format!(
                "'{id}' se retiró de navori ({removed_in}); corre la herramienta en local desde tus propios scripts."
            )
        } else {
            format!(
                "'{id}' was retired from navori ({removed_in}); run the tool locally from your own scripts."
            )
        }
    }

    /// `alreadyEnabled(id)`.
    #[must_use]
    pub fn already_enabled(self, id: &str) -> String {
        if self.es() {
            format!("'{id}' ya está habilitado en este config")
        } else {
            format!("'{id}' is already enabled in this config")
        }
    }

    /// `added(id, path)`.
    #[must_use]
    pub fn added(self, id: &str, path: &str) -> String {
        if self.es() {
            format!("Agregué '{id}' a {path}")
        } else {
            format!("Added '{id}' to {path}")
        }
    }

    /// `renderCrashed`.
    #[must_use]
    pub fn render_crashed(self) -> &'static str {
        self.pick(
            "El render falló tras registrar el plugin — quedó habilitado en el config. Corre 'navori render --apply'.",
            "Render failed after registering the plugin — it was left enabled in the config. Run 'navori render --apply'.",
        )
    }

    /// `renderFailedConfig`.
    #[must_use]
    pub fn render_failed_config(self) -> &'static str {
        self.pick(
            "El plugin quedó habilitado en el config pero el render falló.",
            "The plugin was left enabled in the config but the render failed.",
        )
    }

    /// `externalAlreadyInstalled(name)`.
    #[must_use]
    pub fn external_already_installed(self, name: &str) -> String {
        if self.es() {
            format!("La herramienta externa '{name}' ya está instalada")
        } else {
            format!("External tool '{name}' is already installed")
        }
    }

    /// `externalSkipped(name)`.
    #[must_use]
    pub fn external_skipped(self, name: &str) -> String {
        if self.es() {
            format!("La herramienta externa '{name}' no está instalada. Se pidió --skip-install.")
        } else {
            format!("External tool '{name}' is not installed. --skip-install was requested.")
        }
    }

    /// `doneInstallLater`.
    #[must_use]
    pub fn done_install_later(self) -> &'static str {
        self.pick(
            "Listo — instálala manualmente después.",
            "Done — install it manually later.",
        )
    }

    /// `noInstallCommand(platform, name)`.
    #[must_use]
    pub fn no_install_command(self, platform: &str, name: &str) -> String {
        if self.es() {
            format!(
                "No hay comando de instalación para '{platform}'. Instala '{name}' manualmente."
            )
        } else {
            format!("No install command for platform '{platform}'. Install '{name}' manually.")
        }
    }

    /// `installDocsHint(url)`.
    #[must_use]
    pub fn install_docs_hint(self, url: &str) -> String {
        if self.es() {
            format!("Instalación oficial: {url}")
        } else {
            format!("Official installation: {url}")
        }
    }

    /// `externalProviderSetupHint(url)`.
    #[must_use]
    pub fn external_provider_setup_hint(self, url: &str) -> String {
        if self.es() {
            format!(
                "Después de instalarlo, sigue la guía de setup (índice + aprobación del MCP): {url}"
            )
        } else {
            format!("Once installed, follow the setup recipe (index + MCP approval): {url}")
        }
    }

    /// `doneNoInstall(name)`.
    #[must_use]
    pub fn done_no_install(self, name: &str) -> String {
        if self.es() {
            format!(
                "El plugin quedó registrado, pero '{name}' NO se instaló. Instálala manualmente."
            )
        } else {
            format!(
                "The plugin was registered, but '{name}' was NOT installed. Install it manually."
            )
        }
    }

    /// `done`.
    #[must_use]
    pub fn done(self) -> &'static str {
        self.pick("Listo", "Done")
    }

    /// `installPrompt(name, command)`.
    #[must_use]
    pub fn install_prompt(self, name: &str, command: &str) -> String {
        if self.es() {
            format!("¿Instalar '{name}'? Se ejecutará: {command}")
        } else {
            format!("Install '{name}'? This will run: {command}")
        }
    }

    /// `postInstallPrompt(name, command)`.
    #[must_use]
    pub fn post_install_prompt(self, name: &str, command: &str) -> String {
        if self.es() {
            format!(
                "'{name}' ya está instalado. ¿Correr su post-instalación? Se ejecutará: {command}"
            )
        } else {
            format!(
                "'{name}' is already installed. Run its post-install step? This will run: {command}"
            )
        }
    }

    /// `postInstallNoTty(command)`.
    #[must_use]
    pub fn post_install_no_tty(self, command: &str) -> String {
        if self.es() {
            format!(
                "La post-instalación requiere una terminal interactiva y no hay una disponible. No se ejecutó. Córrela manualmente: {command}"
            )
        } else {
            format!(
                "Post-install requires an interactive terminal and none is available. It was not run. Run it manually: {command}"
            )
        }
    }

    /// `externalNotInstalled(name)`.
    #[must_use]
    pub fn external_not_installed(self, name: &str) -> String {
        if self.es() {
            format!(
                "La herramienta externa '{name}' no se instaló. Los hooks la omitirán sin ruido."
            )
        } else {
            format!("External tool '{name}' was not installed. Hooks will skip it silently.")
        }
    }

    /// `installing(name, command)`.
    #[must_use]
    pub fn installing(self, name: &str, command: &str) -> String {
        if self.es() {
            format!("Instalando {name} — {command}")
        } else {
            format!("Installing {name} — {command}")
        }
    }

    /// `postInstall(command)`.
    #[must_use]
    pub fn post_install(self, command: &str) -> String {
        if self.es() {
            format!("Post-instalación — {command}")
        } else {
            format!("Post-install — {command}")
        }
    }

    /// `installed(name)`.
    #[must_use]
    pub fn installed(self, name: &str) -> String {
        if self.es() {
            format!("Instalado {name}")
        } else {
            format!("Installed {name}")
        }
    }

    /// `installFailed(message)`.
    #[must_use]
    pub fn install_failed(self, message: &str) -> String {
        if self.es() {
            format!("Falló la instalación: {message}")
        } else {
            format!("Install failed: {message}")
        }
    }

    /// `registeredInstallFailed`.
    #[must_use]
    pub fn registered_install_failed(self) -> &'static str {
        self.pick(
            "El plugin quedó registrado, pero falló la instalación de la herramienta externa. Instálala manualmente.",
            "The plugin was registered, but the external tool installation failed. Install it manually.",
        )
    }

    /// `installTimeout(seconds)`.
    #[must_use]
    pub fn install_timeout(self, seconds: u64) -> String {
        if self.es() {
            format!(
                "El comando de instalación agotó el tiempo después de {seconds}s. Puede estar esperando entrada interactiva (ejecútalo en una TTY) o haberse colgado. Instala la herramienta manualmente y vuelve a correr navori con --skip-install."
            )
        } else {
            format!(
                "Install command timed out after {seconds}s. It may be waiting for interactive input (run it from a TTY) or be hung. Install the tool manually and re-run navori with --skip-install."
            )
        }
    }

    /// `commandKilled(signal)`.
    #[must_use]
    pub fn command_killed(self, signal: &str) -> String {
        if self.es() {
            format!("El comando terminó por la señal {signal}")
        } else {
            format!("Command killed by signal {signal}")
        }
    }

    /// `commandExited(status)`.
    #[must_use]
    pub fn command_exited(self, status: i32) -> String {
        if self.es() {
            format!("El comando terminó con status {status}")
        } else {
            format!("Command exited with status {status}")
        }
    }

    /// `commandExitedWithStderr(status, stderr)`.
    #[must_use]
    pub fn command_exited_with_stderr(self, status: i32, stderr: &str) -> String {
        if self.es() {
            format!("El comando terminó con status {status}:\n{stderr}")
        } else {
            format!("Command exited with status {status}:\n{stderr}")
        }
    }

    /// `installedButUnreachable(name, cause)`.
    #[must_use]
    pub fn installed_but_unreachable(self, name: &str, cause: &str) -> String {
        if self.es() {
            format!("'{name}' se instaló (exit 0) pero el binario no quedó en el PATH — {cause}")
        } else {
            format!("'{name}' installed (exit 0) but the binary isn't on PATH — {cause}")
        }
    }

    /// `causePnpmSetup`.
    #[must_use]
    pub fn cause_pnpm_setup(self) -> &'static str {
        self.pick(
            "el bin dir global de pnpm no está en tu PATH todavía. Corre 'pnpm setup' y reabre la terminal.",
            "pnpm's global bin dir isn't on your PATH yet. Run 'pnpm setup' and reopen your terminal.",
        )
    }

    /// `causeNpmGlobalBin`.
    #[must_use]
    pub fn cause_npm_global_bin(self) -> &'static str {
        self.pick(
            "el bin dir global de npm no está en tu PATH. Revisa 'npm config get prefix' y agrega su carpeta 'bin' al PATH.",
            "npm's global bin dir isn't on your PATH. Check 'npm config get prefix' and add its 'bin' folder to PATH.",
        )
    }

    /// `causeHomebrewPath`.
    #[must_use]
    pub fn cause_homebrew_path(self) -> &'static str {
        self.pick(
            "el PATH no incluye el bin de Homebrew que se usó (Apple Silicon: /opt/homebrew/bin, Intel: /usr/local/bin) — revisa tu shell profile.",
            "PATH doesn't include the Homebrew bin that was used (Apple Silicon: /opt/homebrew/bin, Intel: /usr/local/bin) — check your shell profile.",
        )
    }

    /// `causeLocalBin`.
    #[must_use]
    pub fn cause_local_bin(self) -> &'static str {
        self.pick(
            "$HOME/.local/bin no está en tu PATH — agrégalo a tu shell profile.",
            "$HOME/.local/bin isn't on your PATH — add it to your shell profile.",
        )
    }

    /// `causeUnknownPath`.
    #[must_use]
    pub fn cause_unknown_path(self) -> &'static str {
        self.pick(
            "revisa que el directorio de instalación esté en tu PATH.",
            "check that the install directory is on your PATH.",
        )
    }
}

/// `blocks.monorepo.rootHeading` and `rootIntro(tool)` and `workspacesLead`.
#[must_use]
pub fn monorepo_root_block(lang: Lang, tool: &str) -> (&'static str, String, &'static str) {
    match lang {
        Lang::Es => (
            "## Monorepo \u{2014} root",
            format!(
                "Este repo es un monorepo `{tool}`. El código real vive en los workspaces, cada uno con su propio harness (`CLAUDE.md` + `.claude/`). Al orquestar, **enruta cada tarea al workspace dueño** y trabaja desde su `CLAUDE.md`, no desde aquí."
            ),
            "Workspaces:",
        ),
        Lang::En => (
            "## Monorepo \u{2014} root",
            format!(
                "This repo is a `{tool}` monorepo. The real code lives in the workspaces, each with its own harness (`CLAUDE.md` + `.claude/`). When orchestrating, **route each task to the owning workspace** and work from its `CLAUDE.md`, not from here."
            ),
            "Workspaces:",
        ),
    }
}

/// `blocks.monorepo` of a workspace under `workspaceHarness: "full"`: the heading, the intro, the
/// siblings' lead, the "only workspace" line and the scoped-task hint.
#[must_use]
pub fn monorepo_workspace_block(
    lang: Lang,
    name: &str,
    path: &str,
    tool: &str,
) -> (String, String, &'static str, &'static str, String) {
    let heading = format!("## Monorepo \u{2014} workspace `{name}`");
    match lang {
        Lang::Es => (
            heading,
            format!(
                "Eres el workspace **`{name}`** (`{path}`) de un monorepo `{tool}`. Tienes tu propio harness (este `CLAUDE.md` + `.claude/`); la config raíz y los archivos transversales (`turbo.json`, `pnpm-workspace.yaml`, tsconfig/eslint base) viven en la raíz del repo."
            ),
            "Workspaces hermanos \u{2014} no los edites desde aquí; el trabajo en un hermano se hace desde su propio harness:",
            "Por ahora es el único workspace declarado.",
            format!(
                "Corre tareas acotadas con `--filter={name}`. No importes el código de un hermano por ruta relativa; consúmelo como paquete (`workspace:*`)."
            ),
        ),
        Lang::En => (
            heading,
            format!(
                "You are the **`{name}`** workspace (`{path}`) of a `{tool}` monorepo. You have your own harness (this `CLAUDE.md` + `.claude/`); the root config and cross-cutting files (`turbo.json`, `pnpm-workspace.yaml`, base tsconfig/eslint) live at the repo root."
            ),
            "Sibling workspaces \u{2014} don't edit them from here; work on a sibling happens from its own harness:",
            "For now it's the only declared workspace.",
            format!(
                "Run scoped tasks with `--filter={name}`. Don't import a sibling's code by relative path; consume it as a package (`workspace:*`)."
            ),
        ),
    }
}

/// `workspaceTrimmed`: files a `minimal` render removed from a workspace.
#[must_use]
pub fn workspace_trimmed(lang: Lang, workspace: &str, removed: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{workspace}: {removed} archivo(s) retirados \u{2014} el workspace hereda agentes, hooks y settings de la ra\u{ed}z"
        ),
        Lang::En => format!(
            "{workspace}: {removed} file(s) removed \u{2014} the workspace inherits agents, hooks and settings from the root"
        ),
    }
}

/// `workspaceTrimmedKept`: files in a trimmed path that navori did not write.
#[must_use]
pub fn workspace_trimmed_kept(lang: Lang, workspace: &str, kept: usize) -> String {
    match lang {
        Lang::Es => format!(
            "{workspace}: {kept} archivo(s) conservados por no ser de navori \u{2014} rev\u{ed}salos, son tuyos"
        ),
        Lang::En => format!(
            "{workspace}: {kept} file(s) kept because navori did not write them \u{2014} review them, they are yours"
        ),
    }
}

/// `workspaceSkillsTrimmed`: skill copies a workspace no longer writes.
#[must_use]
pub fn workspace_skills_trimmed(
    lang: Lang,
    workspace: &str,
    removed: usize,
    kept: usize,
) -> String {
    match lang {
        Lang::Es => format!(
            "{workspace}: {removed} skill(s) duplicadas de la ra\u{ed}z quitadas, {kept} conservadas"
        ),
        Lang::En => {
            format!("{workspace}: {removed} skill(s) duplicated from the root removed, {kept} kept")
        }
    }
}

/// `render.hoistBlocked`: a workspace skill the root refused to hoist because the root path is not
/// untouched navori output (`reason` is `foreign`, `modified` or `newer`).
#[must_use]
pub fn hoist_blocked(lang: Lang, name: &str, reason: &str) -> String {
    match lang {
        Lang::Es => format!(
            "no se sube a la ra\u{ed}z como `.claude/skills/{name}`: ya existe ah\u{ed} y no es de navori sin cambios ({reason}). El workspace conserva su copia; ren\u{f3}mbrala o mu\u{e9}vela y vuelve a renderizar."
        ),
        Lang::En => format!(
            "not hoisted to the root as `.claude/skills/{name}`: it already exists there and is not untouched navori output ({reason}). The workspace keeps its copy; rename or move that one and render again."
        ),
    }
}

/// `blocks.monorepo.livesAtRoot`: the line a `root` workspace's `CLAUDE.md` carries.
#[must_use]
pub const fn monorepo_lives_at_root(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Este workspace solo tiene su archivo de contexto: **las skills, los agentes, los hooks y la configuraci\u{f3}n viven en la ra\u{ed}z del repo** y se cargan desde ah\u{ed}, no falta nada. Arranca Claude Code desde la ra\u{ed}z. No los copies de vuelta."
        }
        Lang::En => {
            "This workspace holds only its context file: **the skills, agents, hooks and configuration live at the repo root** and load from there, nothing is missing. Start Claude Code from the root. Don't copy them back."
        }
    }
}

/// `blocks.monorepo.ownGate`: the workspace's own gate commands, named when they differ.
#[must_use]
pub fn monorepo_own_gate(lang: Lang, fast: Option<&str>, full: Option<&str>) -> String {
    let (lead, fast_word, full_word) = match lang {
        Lang::Es => (
            "El gate de calidad de este workspace difiere del de la ra\u{ed}z, y las skills de la ra\u{ed}z mencionan el de la ra\u{ed}z. Para este workspace usa: ",
            "r\u{e1}pido",
            "completo",
        ),
        Lang::En => (
            "This workspace's quality gate differs from the root's, and the root's skills mention the root's. For this workspace use: ",
            "fast",
            "full",
        ),
    };
    let parts: Vec<String> = [(fast_word, fast), (full_word, full)]
        .into_iter()
        .filter_map(|(word, cmd)| {
            cmd.filter(|c| !c.is_empty())
                .map(|c| format!("{word} `{c}`"))
        })
        .collect();
    format!("{lead}{}.", parts.join(", "))
}

/// `blocks.monorepo.inheritsFromRoot`: the line a `minimal` workspace's `CLAUDE.md` carries.
#[must_use]
pub const fn monorepo_inherits_from_root(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Este workspace tiene su `CLAUDE.md` y sus skills; **los agentes, los hooks y los permisos son los de la ra\u{ed}z del repo**, no falta nada. Es deliberado: el motor los descubre hacia arriba desde donde arranca la sesi\u{f3}n, as\u{ed} que una copia aqu\u{ed} nunca se leer\u{ed}a. No los copies de vuelta."
        }
        Lang::En => {
            "This workspace has its `CLAUDE.md` and its skills; **the agents, hooks and permissions are the repo root's**, nothing is missing. It is deliberate: the engine discovers them by walking up from where the session started, so a copy here would never be read. Don't copy them back."
        }
    }
}

/// The strings of `configure`'s setters (`commands/configure.ts`, `tc(lang).configure`), each one
/// byte-identical to its `lib/i18n.ts` twin. `lang` is the config's language *before* the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Configure(pub Lang);

impl Configure {
    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.0 == Lang::Es { es } else { en }
    }

    /// `cancelled`.
    #[must_use]
    pub fn cancelled(self) -> &'static str {
        self.pick("Cancelado", "Cancelled")
    }

    /// `done`.
    #[must_use]
    pub fn done(self) -> &'static str {
        self.pick("Listo", "Done")
    }

    /// `aborted`.
    #[must_use]
    pub fn aborted(self) -> &'static str {
        self.pick("Abortado", "Aborted")
    }

    /// `fastGatePrompt`.
    #[must_use]
    pub fn fast_gate_prompt(self) -> &'static str {
        self.pick(
            "Comando del gate rápido (corre en el hook Stop)",
            "Fast gate command (runs on the Stop hook)",
        )
    }

    /// `fullGatePrompt`.
    #[must_use]
    pub fn full_gate_prompt(self) -> &'static str {
        self.pick(
            "Comando del gate completo (corre antes de cerrar la sesión)",
            "Full gate command (runs before closing the session)",
        )
    }

    /// `bothGatesRequired`.
    #[must_use]
    pub fn both_gates_required(self) -> &'static str {
        self.pick(
            "Se requieren los comandos fast y full",
            "Both fast and full commands are required",
        )
    }

    /// `qualityGateUpdated`.
    #[must_use]
    pub fn quality_gate_updated(self) -> &'static str {
        self.pick("qualityGate actualizado", "qualityGate updated")
    }

    /// `languagePrompt`.
    #[must_use]
    pub fn language_prompt(self) -> &'static str {
        self.pick(
            "Idioma de los assets Core administrados",
            "Language for managed Core assets",
        )
    }

    /// `languageEs`.
    #[must_use]
    pub fn language_es(self) -> &'static str {
        self.pick(
            "Español (predeterminado — cobertura completa)",
            "Spanish (default — full coverage)",
        )
    }

    /// `languageEn`.
    #[must_use]
    pub fn language_en(self) -> &'static str {
        self.pick(
            "Inglés (limitado — usa español como fallback)",
            "English (limited — falls back to Spanish)",
        )
    }

    /// `invalidLanguage(value)`.
    #[must_use]
    pub fn invalid_language(self, value: &str) -> String {
        match self.0 {
            Lang::Es => format!("Idioma inválido '{value}'. Debe ser 'es' o 'en'."),
            Lang::En => format!("Invalid language '{value}'. Must be 'es' or 'en'."),
        }
    }

    /// `languageUpdated(value)`.
    #[must_use]
    pub fn language_updated(self, value: &str) -> String {
        format!("language → {value}")
    }

    /// `languageRenderHint`.
    #[must_use]
    pub fn language_render_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' para volver a renderizar los bloques managed en el nuevo idioma.",
            "Run 'navori render --apply' to re-render managed blocks in the new language.",
        )
    }

    /// `branchBasePrompt`.
    #[must_use]
    pub fn branch_base_prompt(self) -> &'static str {
        self.pick(
            "Rama base contra la que comparan los gates",
            "Base branch that gates diff against",
        )
    }

    /// `branchRequired`.
    #[must_use]
    pub fn branch_required(self) -> &'static str {
        self.pick(
            "El nombre de la rama no puede estar vacío",
            "Branch name cannot be empty",
        )
    }

    /// `branchBaseUpdated(value)`.
    #[must_use]
    pub fn branch_base_updated(self, value: &str) -> String {
        format!("branchBase → {value}")
    }

    /// `branchBaseRenderHint`.
    #[must_use]
    pub fn branch_base_render_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' para actualizar los scripts de gates.",
            "Run 'navori render --apply' to update the gate scripts.",
        )
    }

    /// `prTargetPrompt`.
    #[must_use]
    pub fn pr_target_prompt(self) -> &'static str {
        self.pick(
            "Rama destino de los PR (gh pr create --base)",
            "Branch PRs open against (gh pr create --base)",
        )
    }

    /// `prTargetUpdated(value)`.
    #[must_use]
    pub fn pr_target_updated(self, value: &str) -> String {
        format!("prTarget → {value}")
    }

    /// `prTargetSame(value)`.
    #[must_use]
    pub fn pr_target_same(self, value: &str) -> String {
        match self.0 {
            Lang::Es => format!("Igual que branchBase — los PR siguen apuntando a {value}."),
            Lang::En => format!("Same as branchBase — PRs still target {value}."),
        }
    }

    /// `prTargetRenderHint`.
    #[must_use]
    pub fn pr_target_render_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' para actualizar las skills de PR.",
            "Run 'navori render --apply' to update the PR skills.",
        )
    }

    /// `noWorkspace`.
    #[must_use]
    pub fn no_workspace(self) -> &'static str {
        self.pick(
            "No hay workspace asociado. Nada que quitar.",
            "No workspace associated. Nothing to remove.",
        )
    }

    /// `removeWorkspacePrompt(name)`.
    #[must_use]
    pub fn remove_workspace_prompt(self, name: &str) -> String {
        match self.0 {
            Lang::Es => format!(
                "¿Quitar la asociación con el workspace '{name}'? Esto solo desconecta el repo de los comandos de workspace ('navori workspace render'); no afecta los archivos renderizados."
            ),
            Lang::En => format!(
                "Remove workspace association '{name}'? This only detaches the repo from workspace commands ('navori workspace render'); rendered files are not affected."
            ),
        }
    }

    /// `workspaceRemoved`.
    #[must_use]
    pub fn workspace_removed(self) -> &'static str {
        self.pick(
            "Asociación con workspace eliminada",
            "Workspace association removed",
        )
    }

    /// `workspaceRemovedDone`.
    #[must_use]
    pub fn workspace_removed_done(self) -> &'static str {
        self.pick(
            "Listo. Los archivos renderizados no cambiaron.",
            "Done. Rendered files are unaffected.",
        )
    }

    /// `workspaceUpdated(value)`.
    #[must_use]
    pub fn workspace_updated(self, value: &str) -> String {
        format!("workspace → {value}")
    }

    /// `workspaceLinkHint`.
    #[must_use]
    pub fn workspace_link_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori workspace link' para registrar este repo en el registro local del workspace.",
            "Run 'navori workspace link' to register this repo in the workspace's local registry.",
        )
    }

    /// `pluginsPrompt`.
    #[must_use]
    pub fn plugins_prompt(self) -> &'static str {
        self.pick(
            "Plugins habilitados en este repo",
            "Plugins enabled in this repo",
        )
    }

    /// `enabled(ids)`.
    #[must_use]
    pub fn enabled(self, ids: &str) -> String {
        match self.0 {
            Lang::Es => format!("Habilitados: {ids}"),
            Lang::En => format!("Enabled: {ids}"),
        }
    }

    /// `disabled(ids)`.
    #[must_use]
    pub fn disabled(self, ids: &str) -> String {
        match self.0 {
            Lang::Es => format!("Deshabilitados: {ids}"),
            Lang::En => format!("Disabled: {ids}"),
        }
    }

    /// `engramAlwaysOn`.
    #[must_use]
    pub fn engram_always_on(self) -> &'static str {
        self.pick(
            "engram siempre está activo con navori — se mantuvo habilitado.",
            "engram is always on with navori — kept enabled.",
        )
    }

    /// `noChanges`.
    #[must_use]
    pub fn no_changes(self) -> &'static str {
        self.pick("Sin cambios", "No changes")
    }

    /// `renderOrSyncHint`.
    #[must_use]
    pub fn render_or_sync_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' o 'navori sync' para aplicar.",
            "Run 'navori render --apply' or 'navori sync' to apply.",
        )
    }

    /// `enginesPrompt`.
    #[must_use]
    pub fn engines_prompt(self) -> &'static str {
        self.pick("Engines objetivo", "Target engines")
    }

    /// `enginesUpdated(values)`.
    #[must_use]
    pub fn engines_updated(self, values: &str) -> String {
        format!("engines → {values}")
    }

    /// `blocksPrompt`.
    #[must_use]
    pub fn blocks_prompt(self) -> &'static str {
        self.pick(
            "Bloques Core managed a EXCLUIR (marcado = fuera de CLAUDE.md)",
            "Core managed blocks to EXCLUDE (checked = omitted from CLAUDE.md)",
        )
    }

    /// `blocksUpdated(values)`.
    #[must_use]
    pub fn blocks_updated(self, values: &str) -> String {
        format!("blocks.exclude → {values}")
    }

    /// `blocksCleared`.
    #[must_use]
    pub fn blocks_cleared(self) -> &'static str {
        self.pick(
            "blocks.exclude limpio — se renderizan todos los bloques Core",
            "blocks.exclude cleared — all Core blocks render",
        )
    }

    /// `blocksRenderHint`.
    #[must_use]
    pub fn blocks_render_hint(self) -> &'static str {
        self.pick(
            "Corre 'navori render --apply' o 'navori sync' para aplicar (los bloques excluidos se eliminan).",
            "Run 'navori render --apply' or 'navori sync' to apply (excluded blocks are removed).",
        )
    }

    /// `migrateNothingToDo`.
    #[must_use]
    pub fn migrate_nothing_to_do(self) -> &'static str {
        self.pick(
            "No hay claves retiradas: el navori.config.json ya está al día.",
            "No retired keys: navori.config.json is already up to date.",
        )
    }

    /// `migratePlanHeader`.
    #[must_use]
    pub fn migrate_plan_header(self) -> &'static str {
        self.pick(
            "Cambios a aplicar en navori.config.json:",
            "Changes to apply to navori.config.json:",
        )
    }

    /// `migrateRenamedLine(from, to)`.
    #[must_use]
    pub fn migrate_renamed_line(self, from: &str, to: &str) -> String {
        format!("{from} → {to}")
    }

    /// `migrateDroppedLine(from, to)`.
    #[must_use]
    pub fn migrate_dropped_line(self, from: &str, to: &str) -> String {
        match self.0 {
            Lang::Es => format!("{from} se descarta ({to} ya está puesta)"),
            Lang::En => format!("{from} dropped ({to} is already set)"),
        }
    }

    /// `migrateRemovedLine(path)`.
    #[must_use]
    pub fn migrate_removed_line(self, path: &str) -> String {
        match self.0 {
            Lang::Es => format!("{path} se elimina (ya no tiene efecto)"),
            Lang::En => format!("{path} removed (no longer has effect)"),
        }
    }

    /// `migrateScoutPrompt(target)`.
    #[must_use]
    pub fn migrate_scout_prompt(self, target: &str) -> String {
        match self.0 {
            Lang::Es => format!("Dos claves retiradas mapean a {target}. ¿Cuál valor gana?"),
            Lang::En => format!("Two retired keys map to {target}. Which value wins?"),
        }
    }

    /// `migrateDecisionPending(targets)`.
    #[must_use]
    pub fn migrate_decision_pending(self, targets: &str) -> String {
        match self.0 {
            Lang::Es => format!(
                "Falta decidir el valor de: {targets}. No se infiere (R40), así que no se escribió nada."
            ),
            Lang::En => format!(
                "Still undecided: {targets}. It is not inferred (R40), so nothing was written."
            ),
        }
    }

    /// `migrateDecisionHint`.
    #[must_use]
    pub fn migrate_decision_hint(self) -> &'static str {
        self.pick(
            "Pásalo con --scout=<modelo> y --scout-effort=<nivel>, o corre el comando sin --yes para elegir.",
            "Pass it with --scout=<model> and --scout-effort=<level>, or run the command without --yes to choose.",
        )
    }

    /// `migrateConfirm(count)`.
    #[must_use]
    pub fn migrate_confirm(self, count: usize) -> String {
        match self.0 {
            Lang::Es => format!("¿Reescribir navori.config.json con {count} cambio(s)?"),
            Lang::En => format!("Rewrite navori.config.json with {count} change(s)?"),
        }
    }

    /// `migrateDryRun`.
    #[must_use]
    pub fn migrate_dry_run(self) -> &'static str {
        self.pick(
            "Dry-run: no se escribió nada.",
            "Dry-run: nothing was written.",
        )
    }

    /// `migrateApplied(count)`.
    #[must_use]
    pub fn migrate_applied(self, count: usize) -> String {
        match self.0 {
            Lang::Es => format!("navori.config.json migrado ({count} cambio(s))."),
            Lang::En => format!("navori.config.json migrated ({count} change(s))."),
        }
    }

    /// `migrateRenderHint`.
    #[must_use]
    pub fn migrate_render_hint(self) -> &'static str {
        self.pick(
            "Ahora corre 'navori render --apply' o 'navori sync'.",
            "Now run 'navori render --apply' or 'navori sync'.",
        )
    }

    /// `migrateAllHeader(count, path)`.
    #[must_use]
    pub fn migrate_all_header(self, count: usize, path: &str) -> String {
        match self.0 {
            Lang::Es => format!("{count} repo(s) del registry ({path})"),
            Lang::En => format!("{count} repo(s) from the registry ({path})"),
        }
    }

    /// `migrateAllPreviewHint`.
    #[must_use]
    pub fn migrate_all_preview_hint(self) -> &'static str {
        self.pick(
            "Preview (no se toca ningún archivo) — usa --apply para escribir.",
            "Preview (no file touched) — use --apply to write.",
        )
    }

    /// `migrateAllSummary(migrated, clean, pending, failed)`.
    #[must_use]
    pub fn migrate_all_summary(
        self,
        migrated: usize,
        clean: usize,
        pending: usize,
        failed: usize,
    ) -> String {
        match self.0 {
            Lang::Es => format!(
                "{migrated} migrado(s) · {clean} al día · {pending} sin decidir · {failed} con error"
            ),
            Lang::En => format!(
                "{migrated} migrated · {clean} up to date · {pending} undecided · {failed} failed"
            ),
        }
    }
}

/// The R4 error of `configure migrate` when a decision has no flag that answers it (`harness.scout`
/// exists only as a question) or a flag cannot cover every pending one. New in the port.
#[must_use]
pub fn migrate_needs_terminal(lang: Lang, targets: &str) -> String {
    match lang {
        Lang::Es => format!(
            "No hay una terminal interactiva para preguntar: 'configure migrate' necesita una terminal para decidir {targets} (ningún flag lo responde)"
        ),
        Lang::En => format!(
            "There is no interactive terminal to ask on: 'configure migrate' needs a terminal to decide {targets} (no flag answers it)"
        ),
    }
}

/// The R4 error of a `configure` subcommand with no flag that answers its question (`plugins`,
/// `engines`, `blocks`): no terminal to ask on. New in the port: the TS reads the closed input.
#[must_use]
pub fn configure_needs_terminal(lang: Lang, sub: &str) -> String {
    match lang {
        Lang::Es => format!(
            "No hay una terminal interactiva para preguntar: 'configure {sub}' necesita una terminal (no tiene un flag que responda)"
        ),
        Lang::En => format!(
            "There is no interactive terminal to ask on: 'configure {sub}' needs a terminal (it has no flag that answers)"
        ),
    }
}

/// The strings of `refresh` (`tc(lang).update` in `lib/i18n.ts`), each one byte-identical to its
/// twin. `renderFailed` and `doneRenderFailed` are not here: they belong to the `ok: false` path,
/// which cannot happen natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshText(pub Lang);

impl RefreshText {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.es() { es } else { en }
    }

    /// `detectedMigrationSuggestion`.
    #[must_use]
    pub fn detected_migration_suggestion(self, legacy: &str, preferred: &str) -> String {
        if self.es() {
            format!("(detección sugiere {legacy}→{preferred})")
        } else {
            format!("(detection suggests {legacy}→{preferred})")
        }
    }

    /// `manualMigrationOverride`.
    #[must_use]
    pub fn manual_migration_override(self, detail: &str) -> String {
        if self.es() {
            format!(
                "project.libraryMigrations: respeto tu override manual — {detail}. No lo sobrescribo; edítalo a mano si quieres adoptar la sugerencia."
            )
        } else {
            format!(
                "project.libraryMigrations: keeping your manual override — {detail}. It will not be overwritten; edit it manually to adopt the detected suggestion."
            )
        }
    }

    /// `unconfiguredEngines`.
    #[must_use]
    pub fn unconfigured_engines(self, list: &str) -> String {
        if self.es() {
            format!(
                "engines: hay salida de {list} en disco, pero el config no los declara, así que navori no la mantiene. No lo decido yo: si quieres ese engine, agrégalo a 'engines'; si son restos de uno que quitaste, 'navori render --apply --prune' te dice cuáles puede borrar."
            )
        } else {
            format!(
                "engines: there is {list} output on disk, but the config does not declare them, so navori is not maintaining it. This is not mine to decide: to get that engine, add it to 'engines'; if these are leftovers of one you dropped, 'navori render --apply --prune' reports which it can delete."
            )
        }
    }

    /// `qualityGateKept`.
    #[must_use]
    pub fn quality_gate_kept(self, fields: &str) -> String {
        if self.es() {
            format!(
                "{fields}: respeto tu valor — la detección propone otro comando y el tuyo no se queda corto. No lo sobrescribo; edítalo a mano si quieres el detectado."
            )
        } else {
            format!(
                "{fields}: keeping your value — detection proposes a different command and yours is not weaker. It will not be overwritten; edit it manually to take the detected one."
            )
        }
    }

    /// `upToDate`.
    #[must_use]
    pub fn up_to_date(self) -> &'static str {
        self.pick(
            "Al día — nada que actualizar",
            "Up to date — nothing to update",
        )
    }

    /// `configDrift`.
    #[must_use]
    pub fn config_drift(self, count: usize, lines: &str) -> String {
        if self.es() {
            format!("Drift de config detectado ({count}):\n{lines}")
        } else {
            format!("Config drift detected ({count}):\n{lines}")
        }
    }

    /// `configInSync`.
    #[must_use]
    pub fn config_in_sync(self) -> &'static str {
        self.pick(
            "El config está sincronizado con el repo",
            "Config is in sync with the repo",
        )
    }

    /// `rehomedLibraries`.
    #[must_use]
    pub fn rehomed_libraries(self) -> &'static str {
        self.pick(
            "Moví las library skills por workspace a monorepo.workspaces[] (migración de scope)",
            "Re-homed per-workspace library skills onto monorepo.workspaces[] (scoping migration)",
        )
    }

    /// `deadProgressKeys`.
    #[must_use]
    pub fn dead_progress_keys(self, keys: &str) -> String {
        if self.es() {
            format!("Claves obsoletas en \"progress\" que se limpiarán: {keys}")
        } else {
            format!("Obsolete \"progress\" keys to remove: {keys}")
        }
    }

    /// `filesToUpdate`.
    #[must_use]
    pub fn files_to_update(self, count: usize, lines: &str, more: &str) -> String {
        if self.es() {
            format!("Archivos que se actualizarían ({count}):\n{lines}{more}")
        } else {
            format!("Files that would be updated ({count}):\n{lines}{more}")
        }
    }

    /// `moreFiles`.
    #[must_use]
    pub fn more_files(self, count: usize) -> String {
        if self.es() {
            format!("… +{count} más")
        } else {
            format!("… +{count} more")
        }
    }

    /// `managedUpdates`.
    #[must_use]
    pub fn managed_updates(self, count: usize, lines: &str) -> String {
        if self.es() {
            format!("Actualizaciones de bloques managed disponibles ({count}):\n{lines}")
        } else {
            format!("Managed block updates available ({count}):\n{lines}")
        }
    }

    /// `conflicts`.
    #[must_use]
    pub fn conflicts(self, count: usize) -> String {
        if self.es() {
            format!(
                "{count} archivo(s) con ediciones tuyas — los bloques de CLAUDE.md se resuelven con 'navori sync'; los archivos completos, a mano o con 'navori render --apply' tras moverlos aparte"
            )
        } else {
            format!(
                "{count} file(s) have your edits — CLAUDE.md blocks are resolved with 'navori sync'; whole files by hand, or with 'navori render --apply' after moving them aside"
            )
        }
    }

    /// `libraryPreviewNote`.
    #[must_use]
    pub fn library_preview_note(self) -> &'static str {
        self.pick(
            "Nota: aplicar el diff de project.libraries materializa las library skills (el preview de arriba refleja el config actual).",
            "Note: applying the project.libraries diff materializes library skills (the preview above reflects the current config).",
        )
    }

    /// `dryRunComplete`.
    #[must_use]
    pub fn dry_run_complete(self) -> &'static str {
        self.pick(
            "Dry-run completo (no se escribió ningún archivo)",
            "Dry-run complete (no files written)",
        )
    }

    /// `applyChanges`.
    #[must_use]
    pub fn apply_changes(self) -> &'static str {
        self.pick(
            "¿Aplicar cambios de config y volver a renderizar?",
            "Apply config changes and re-render?",
        )
    }

    /// `configUpdated`.
    #[must_use]
    pub fn config_updated(self, path: &str) -> String {
        if self.es() {
            format!("Config actualizado: {path}")
        } else {
            format!("Updated {path}")
        }
    }

    /// `configOnlyDone`.
    #[must_use]
    pub fn config_only_done(self) -> &'static str {
        self.pick(
            "Config actualizado. Corre 'navori sync' para refrescar los archivos de los engines configurados.",
            "Config updated. Run 'navori sync' to refresh files for the configured engines.",
        )
    }

    /// `renderAfterConfigFailed`.
    #[must_use]
    pub fn render_after_config_failed(self) -> &'static str {
        self.pick(
            "El render falló tras actualizar el config — revisa el backup y corre 'navori render --apply'",
            "Render failed after updating the config — inspect the backup and run 'navori render --apply'",
        )
    }

    /// `conflictsKept`.
    #[must_use]
    pub fn conflicts_kept(self, count: usize) -> String {
        if self.es() {
            format!(
                "{count} archivo(s) con ediciones tuyas no se tocaron — resuelve los bloques de CLAUDE.md con 'navori sync'; los archivos completos, a mano o con 'navori render --apply' tras moverlos aparte"
            )
        } else {
            format!(
                "{count} file(s) with your edits were left untouched — resolve CLAUDE.md blocks with 'navori sync'; whole files by hand, or with 'navori render --apply' after moving them aside"
            )
        }
    }

    /// `rerendered`.
    #[must_use]
    pub fn rerendered(self, count: usize) -> String {
        if self.es() {
            format!(
                "Volví a renderizar {count} archivo(s) de los engines configurados, incluidos workspaces"
            )
        } else {
            format!("Re-rendered {count} configured-engine file(s), including workspaces")
        }
    }

    /// `noRenderNeeded`.
    #[must_use]
    pub fn no_render_needed(self) -> &'static str {
        self.pick(
            "No fue necesario volver a renderizar",
            "No re-render needed",
        )
    }

    /// `done`.
    #[must_use]
    pub fn done(self) -> &'static str {
        self.pick("Listo", "Done")
    }

    /// The cancel when the apply render, planned again after the answer and before the config
    /// write, no longer holds: the tree changed during the question, nothing was written. New in
    /// the port; the TS has no such seam.
    #[must_use]
    pub fn tree_changed(self) -> &'static str {
        self.pick(
            "El repo cambió mientras esperaba tu respuesta; no escribí nada. Vuelve a correr 'navori refresh'.",
            "The repo changed while waiting for your answer; nothing was written. Run 'navori refresh' again.",
        )
    }
}

/// The strings of `navori codex trust` (`tc(lang).codex` in `lib/i18n.ts`), each one
/// byte-identical to its twin, plus the ones the port adds for the aborts the TS never had
/// (`config_unreadable`, `backup_failed`, `write_failed`, `plugin_hooks`, `config_invalid`,
/// `plugins_failed`, `state_unreadable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexTrust(pub Lang);

impl CodexTrust {
    fn pick(self, es: &'static str, en: &'static str) -> &'static str {
        if self.0 == Lang::Es { es } else { en }
    }

    /// `noCodexEngine`.
    #[must_use]
    pub fn no_codex_engine(self) -> &'static str {
        self.pick(
            "Ningún engine 'codex' configurado en la raíz ni en un workspace.",
            "No 'codex' engine configured at the root or in any workspace.",
        )
    }

    /// `tableTitle(projectRoot)`.
    #[must_use]
    pub fn table_title(self, project_root: &str) -> String {
        if self.0 == Lang::Es {
            format!("Hooks de Codex \u{2014} {project_root}")
        } else {
            format!("Codex hooks \u{2014} {project_root}")
        }
    }

    /// `alreadyApproved(approved, total)`.
    #[must_use]
    pub fn already_approved(self, approved: usize, total: usize) -> String {
        if self.0 == Lang::Es {
            format!("{approved}/{total} hook(s) ya aprobado(s).")
        } else {
            format!("{approved}/{total} hook(s) already approved.")
        }
    }

    /// `nothingToDo`.
    #[must_use]
    pub fn nothing_to_do(self) -> &'static str {
        self.pick(
            "Todo ya est\u{e1} aprobado \u{2014} nada que escribir.",
            "Everything is already approved \u{2014} nothing to write.",
        )
    }

    /// `confirmPrompt`.
    #[must_use]
    pub fn confirm_prompt(self) -> &'static str {
        self.pick(
            "\u{bf}Aprobar estos hooks en ~/.codex/config.toml?",
            "Approve these hooks in ~/.codex/config.toml?",
        )
    }

    /// `nonInteractive`.
    #[must_use]
    pub fn non_interactive(self) -> &'static str {
        self.pick(
            "Sin TTY y sin --yes: no se escribe nada. Corre con --yes en modo no interactivo.",
            "No TTY and no --yes: nothing was written. Run with --yes in non-interactive mode.",
        )
    }

    /// `aborted`.
    #[must_use]
    pub fn aborted(self) -> &'static str {
        self.pick(
            "Abortado \u{2014} no se escribi\u{f3} nada.",
            "Aborted \u{2014} nothing was written.",
        )
    }

    /// `invalidResult`.
    #[must_use]
    pub fn invalid_result(self) -> &'static str {
        self.pick(
            "El resultado no valida como TOML \u{2014} se abort\u{f3} sin escribir.",
            "The result doesn't validate as TOML \u{2014} aborted without writing.",
        )
    }

    /// `changedMeanwhile`.
    #[must_use]
    pub fn changed_meanwhile(self) -> &'static str {
        self.pick(
            "~/.codex/config.toml cambi\u{f3} desde la confirmaci\u{f3}n \u{2014} se abort\u{f3} sin escribir.",
            "~/.codex/config.toml changed since the confirmation \u{2014} aborted without writing.",
        )
    }

    /// `written(backupPath)`.
    #[must_use]
    pub fn written(self, backup_path: &str) -> String {
        if self.0 == Lang::Es {
            format!("Escrito. Backup previo: {backup_path}")
        } else {
            format!("Written. Previous backup: {backup_path}")
        }
    }

    /// `done`.
    #[must_use]
    pub fn done(self) -> &'static str {
        self.pick(
            "navori codex trust \u{2014} listo",
            "navori codex trust \u{2014} done",
        )
    }

    /// `verificationSkipped`.
    #[must_use]
    pub fn verification_skipped(self) -> &'static str {
        self.pick(
            "Verificaci\u{f3}n con 'codex app-server' omitida (binario ausente o sin respuesta).",
            "Verification with 'codex app-server' skipped (binary missing or no response).",
        )
    }

    /// `verificationOk`.
    #[must_use]
    pub fn verification_ok(self) -> &'static str {
        self.pick(
            "Codex confirma que todos los hooks de navori quedaron aprobados.",
            "Codex confirms every navori hook is now approved.",
        )
    }

    /// `verificationFoundUntrusted(n)`.
    #[must_use]
    pub fn verification_found_untrusted(self, n: usize) -> String {
        if self.0 == Lang::Es {
            format!("Codex reporta {n} hook(s) de navori a\u{fa}n sin aprobar tras la escritura.")
        } else {
            format!("Codex reports {n} navori hook(s) still unapproved after the write.")
        }
    }

    /// The fixed Spanish abort of the pin when a project's hooks differ from the render
    /// (the pin does not translate it).
    #[must_use]
    pub fn hooks_differ(config_path: &str) -> String {
        format!(
            "Los hooks de {config_path} difieren del render propuesto; ejecuta navori render antes de aprobar trust."
        )
    }

    /// The fixed Spanish abort of the pin when they change during the confirmation.
    #[must_use]
    pub fn hooks_changed(config_path: &str) -> String {
        format!(
            "Los hooks de {config_path} cambiaron durante la confirmaci\u{f3}n; ejecuta navori render antes de aprobar trust."
        )
    }

    /// `No navori.config.json at <path>` (the pin does not translate it).
    #[must_use]
    pub fn no_config(path: &str) -> String {
        format!("No navori.config.json at {path}")
    }

    /// The config is not one the native reader accepts. New in the port: the pin prints the zod
    /// message, the port never hands this command to the TS.
    #[must_use]
    pub fn config_invalid(self, path: &str) -> String {
        common_config_invalid(self.0, path)
    }

    /// An enabled plugin could not be loaded. New in the port.
    #[must_use]
    pub fn plugins_failed(self) -> &'static str {
        self.pick(
            "No se pudieron cargar los plugins habilitados \u{2014} se abort\u{f3} sin escribir.",
            "The enabled plugins could not be loaded \u{2014} aborted without writing.",
        )
    }

    /// Plugin-provided Codex hooks the native `trust` cannot plan (D6). New in the port.
    #[must_use]
    pub fn plugin_hooks(self) -> &'static str {
        self.pick(
            "Un plugin habilitado declara hooks de Codex y 'navori codex trust' nativo no sabe aprobarlos \u{2014} se abort\u{f3} sin escribir. Apru\u{e9}balos con /hooks dentro de Codex.",
            "An enabled plugin declares Codex hooks and the native 'navori codex trust' cannot approve them \u{2014} aborted without writing. Approve them with /hooks inside Codex.",
        )
    }

    /// The hooks cannot be hashed (an event Codex has no key for). New in the port.
    #[must_use]
    pub fn state_unreadable(self) -> &'static str {
        self.pick(
            "No se pudo calcular el estado de confianza de los hooks \u{2014} se abort\u{f3} sin escribir.",
            "The trust state of the hooks could not be computed \u{2014} aborted without writing.",
        )
    }

    /// `CODEX_HOME` is relative (`HomeError`).
    #[must_use]
    pub fn codex_home_relative(value: &str) -> String {
        format!("CODEX_HOME must be an absolute path (got '{value}').")
    }

    /// No usable home directory (`HomeError` of `safeHomedir`).
    #[must_use]
    pub fn home_unknown() -> &'static str {
        "Could not determine home directory: HOME env var is empty or not absolute. Set HOME explicitly (e.g. 'HOME=/home/runner') before running navori."
    }

    /// `~/.codex/config.toml` cannot be read as a regular file. New in the port (D5).
    #[must_use]
    pub fn config_unreadable(self, path: &str, reason: &str) -> String {
        if self.0 == Lang::Es {
            format!("No se puede leer {path} ({reason}) \u{2014} se abort\u{f3} sin escribir.")
        } else {
            format!("Cannot read {path} ({reason}) \u{2014} aborted without writing.")
        }
    }

    /// The backup could not be made, so nothing is written. New in the port.
    #[must_use]
    pub fn backup_failed(self, reason: &str) -> String {
        if self.0 == Lang::Es {
            format!("No se pudo crear el backup ({reason}) \u{2014} se abort\u{f3} sin escribir.")
        } else {
            format!("The backup could not be made ({reason}) \u{2014} aborted without writing.")
        }
    }

    /// The write failed and was undone. New in the port.
    #[must_use]
    pub fn write_failed(self, reason: &str) -> String {
        if self.0 == Lang::Es {
            format!(
                "No se pudo escribir ~/.codex/config.toml ({reason}); el archivo original sigue intacto."
            )
        } else {
            format!(
                "Could not write ~/.codex/config.toml ({reason}); the original file is untouched."
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::config;
    use crate::js_json::JsValue;
    use crate::render::context::Lang;
    use crate::render::interpolate::placeholder_fallback;

    /// Rust twin of the three `placeholderFallback("project.criticalAreas", DEFAULT_LANG)` cases
    /// of `repo-config-gate.test.ts` (#508.2): an undeclared `project.criticalAreas` renders the
    /// generic placeholder (the same identifiers in every locale), this repo's own config
    /// declares real areas instead, and those are not the placeholder's list restated.
    #[allow(clippy::expect_used, reason = "test assertions")]
    #[test]
    fn placeholder_fallback_fills_missing_keys_from_english() {
        const PLACEHOLDER: &str = "auth, permissions, payments, data integrity";
        // Anti-false-green: the comparison below only means something while this is the fallback.
        for lang in [Lang::Es, Lang::En] {
            assert_eq!(
                placeholder_fallback("project.criticalAreas", lang),
                PLACEHOLDER
            );
        }

        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../navori.config.json");
        let bytes = std::fs::read(path).expect("this repo's navori.config.json");
        let parsed = config::read(&bytes).expect("this repo's config reads");
        let JsValue::Object(root) = &parsed.data else {
            panic!("config data is not an object");
        };
        let Some(JsValue::Object(project)) = root.get("project") else {
            panic!("this repo's config has no `project`");
        };
        let Some(JsValue::Array(areas)) = project.get("criticalAreas") else {
            panic!("this repo's config has no `project.criticalAreas`");
        };
        let declared: Vec<String> = areas
            .iter()
            .filter_map(|area| match area {
                JsValue::String(text) => text.to_rust(),
                _ => None,
            })
            .collect();

        // Declared, so no asset renders the placeholder.
        assert!(
            !declared.is_empty(),
            "project.criticalAreas must be declared"
        );
        // Not the placeholder list restated.
        assert_ne!(declared.join(", "), PLACEHOLDER);
        let generic: Vec<&str> = PLACEHOLDER.split(", ").collect();
        let restated: Vec<&String> = declared
            .iter()
            .filter(|area| generic.contains(&area.trim().to_lowercase().as_str()))
            .collect();
        assert!(
            restated.is_empty(),
            "these are the generic placeholder's areas, not this repo's: {restated:?}"
        );
    }
}
