use super::common_config_invalid;
use crate::render::context::Lang;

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
