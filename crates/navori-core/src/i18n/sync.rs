use crate::render::context::Lang;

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
