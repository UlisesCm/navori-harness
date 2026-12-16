use crate::render::context::Lang;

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
