use crate::render::context::Lang;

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
