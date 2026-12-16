use crate::render::context::Lang;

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
