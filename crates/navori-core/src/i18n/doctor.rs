use crate::render::context::Lang;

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

    /// Native-only note for Windows: npm's shims always run the bins through Node there and the
    /// installer keeps them (`packaging/npm/lib/install.js`), so there is no fix to offer.
    #[must_use]
    pub fn js_launcher_on_windows(self, bins: &str) -> String {
        if self.es() {
            format!(
                "'{bins}' en el PATH es el lanzador de Node del paquete: en Windows es lo esperado, porque los atajos de npm siempre ejecutan los comandos con Node. Cada hook paga un arranque de Node por llamada; no hay nada que corregir"
            )
        } else {
            format!(
                "'{bins}' on PATH is the package's Node launcher: this is expected on Windows, where npm's shims always run the commands through Node. Every hook pays one Node start per call; there is nothing to fix"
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

    /// Title of the note for `codex` together with `win32` (born after the TS).
    #[must_use]
    pub fn codex_win32_title(self) -> &'static str {
        self.pick("Codex en Windows", "Codex on Windows")
    }

    /// The warning for `codex` among the engines while `project.platforms` lists `win32`.
    #[must_use]
    pub fn codex_win32_warning(self) -> &'static str {
        self.pick(
            "project.platforms incluye win32 y el engine codex esta activo: navori renderiza el harness de Claude Code para Windows, pero los hooks y reglas de Codex no se adaptaron a Windows. Usa Codex bajo WSL2 o quita codex de engines.",
            "project.platforms lists win32 and the codex engine is on: navori renders the Claude Code harness for Windows, but Codex hooks and rules are not adapted to Windows. Run Codex under WSL2 or remove codex from engines.",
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

    /// Native-only (spec 0075 R4, #1990): a repo hook repeats the quality gate chain. `commit` is
    /// true for `pre-commit`, the only event `qualityGate.nativeHooks` stands in for. `fix` is
    /// `Ok` when `navori doctor --fix` can rewrite the hook, else the reason it cannot.
    #[must_use]
    pub fn native_hooks_gate_repeated(
        self,
        event: &str,
        path: Option<&str>,
        commit: bool,
        fix: Result<(), &str>,
    ) -> String {
        let at = non_empty(path).map_or_else(String::new, |p| {
            if self.es() {
                format!(" en {p}")
            } else {
                format!(" at {p}")
            }
        });
        let how = match (self.es(), fix) {
            (true, Ok(())) => {
                "ejecuta `navori doctor --fix` para dejar una sola ejecuci\u{f3}n (muestra el cambio y pide confirmaci\u{f3}n)".to_owned()
            }
            (false, Ok(())) => {
                "run `navori doctor --fix` to keep one execution (it shows the change and asks first)".to_owned()
            }
            (true, Err(reason)) => format!(
                "`navori doctor --fix` no puede reescribirlo ({}); haz que el hook llame al gate una vez",
                self.gate_unfixable_reason(reason)
            ),
            (false, Err(reason)) => format!(
                "`navori doctor --fix` cannot rewrite it ({}); have the hook call the gate once",
                self.gate_unfixable_reason(reason)
            ),
        };
        let declare = match (self.es(), commit) {
            (true, true) => {
                " o declara \"qualityGate\": { \"nativeHooks\": true } si el hook corre qualityGate.fast"
            }
            (false, true) => {
                " or declare \"qualityGate\": { \"nativeHooks\": true } if the hook runs qualityGate.fast"
            }
            _ => "",
        };
        if self.es() {
            format!(
                "el hook {event}{at} repite la cadena de qualityGate y el gate corre dos veces; {how}{declare}"
            )
        } else {
            format!(
                "the {event} hook{at} repeats the qualityGate chain, so the gate runs twice; {how}{declare}"
            )
        }
    }

    /// Native-only (#1990): why `doctor --fix` leaves a hook alone, by `Unfixable::as_str`.
    #[must_use]
    pub fn gate_unfixable_reason(self, reason: &str) -> &'static str {
        match (reason, self.es()) {
            ("encoding", true) => "no es UTF-8 o mezcla finales de l\u{ed}nea",
            ("encoding", false) => "it is not UTF-8 or mixes line endings",
            ("not-contiguous", true) => {
                "los comandos repetidos no est\u{e1}n en l\u{ed}neas contiguas propias"
            }
            ("not-contiguous", false) => {
                "the repeated commands are not on contiguous lines of their own"
            }
            ("construct", true) => {
                "est\u{e1}n dentro de una construcci\u{f3}n de shell o tras exec/exit/trap/return"
            }
            ("construct", false) => {
                "they sit inside a shell construct or after exec/exit/trap/return"
            }
            ("unsafe-operator", true) => {
                "una l\u{ed}nea usa ||, ;, |, & o contin\u{fa}a en la siguiente"
            }
            ("unsafe-operator", false) => "a line uses ||, ;, |, & or continues on the next one",
            ("local-vars", true) => "una l\u{ed}nea usa variables o sustituciones propias del hook",
            ("local-vars", false) => "a line uses variables or substitutions of the hook",
            ("marker", true) => "ya hay un marcador navori:gate-reuse que no es el bloque generado",
            ("marker", false) => {
                "a navori:gate-reuse marker is already there and is not the generated block"
            }
            ("symlink", true) => "no es un archivo regular (enlace simb\u{f3}lico)",
            ("symlink", false) => "it is not a regular file (symbolic link)",
            (_, true) => "fuera del repositorio",
            (_, false) => "outside the repository",
        }
    }

    /// Native-only (#1990): what the shown diff changes besides the lines.
    #[must_use]
    pub fn gate_fix_note(self, gate: &str) -> String {
        if self.es() {
            format!(
                "Las l\u{ed}neas repetidas pasan a correr con `navori gate {gate}` cuando navori est\u{e1} disponible: el gate usa su propio entorno, su log privado y un resumen en lugar de la salida en l\u{ed}nea; sin navori (o si no puede correr el gate) corren las l\u{ed}neas originales. Los dem\u{e1}s comandos del hook no cambian."
            )
        } else {
            format!(
                "The repeated lines now run through `navori gate {gate}` when navori is available: the gate uses its own environment, a private log and a summary instead of inline output; without navori (or if it cannot run the gate) the original lines run. Every other command of the hook is unchanged."
            )
        }
    }

    /// Native-only (#1990): the confirmation question for one hook.
    #[must_use]
    pub fn gate_fix_confirm(self, path: &str) -> String {
        if self.es() {
            format!("\u{bf}Reescribir {path} con este cambio?")
        } else {
            format!("Rewrite {path} with this change?")
        }
    }

    /// Native-only (#1990): after the write.
    #[must_use]
    pub fn gate_fix_done(self, path: &str, backup: &str, husky: bool) -> String {
        let commit_it = match (self.es(), husky) {
            (true, true) => " Es un archivo versionado: haz commit.",
            (false, true) => " It is a versioned file: commit it.",
            _ => "",
        };
        if self.es() {
            format!(
                "actualizado {path} \u{b7} copia en {backup} (dentro de ~/.navori/backups) \u{b7} para revertir: restaura la copia o reemplaza el bloque por su rama else.{commit_it}"
            )
        } else {
            format!(
                "updated {path} \u{b7} backup in {backup} (under ~/.navori/backups) \u{b7} to revert: restore the backup or replace the block with its else branch.{commit_it}"
            )
        }
    }

    /// Native-only (#1990): `--fix` without a terminal; the diff to apply by hand follows.
    #[must_use]
    pub fn gate_fix_no_tty(self, path: &str) -> String {
        if self.es() {
            format!(
                "`doctor --fix` pide confirmaci\u{f3}n en una terminal y no escribe nada aqu\u{ed}; aplica este cambio a mano en {path}:"
            )
        } else {
            format!(
                "`doctor --fix` asks for confirmation on a terminal and writes nothing here; apply this change by hand in {path}:"
            )
        }
    }

    /// Native-only (#1990): `--fix` with `--json`.
    #[must_use]
    pub fn gate_fix_json_refused(self) -> &'static str {
        self.pick(
            "`doctor --fix` no se combina con --json: el cambio se confirma en una terminal",
            "`doctor --fix` cannot be combined with --json: the change is confirmed on a terminal",
        )
    }

    /// Native-only (#1990): the hook changed after the diff was shown.
    #[must_use]
    pub fn gate_fix_changed(self, path: &str) -> String {
        if self.es() {
            format!("{path} cambi\u{f3} despu\u{e9}s de mostrar el diff; no se escribi\u{f3} nada")
        } else {
            format!("{path} changed after the diff was shown; nothing was written")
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
