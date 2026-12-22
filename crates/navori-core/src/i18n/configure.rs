use crate::render::context::Lang;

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
