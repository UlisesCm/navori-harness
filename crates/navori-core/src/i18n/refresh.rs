use crate::render::context::Lang;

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
