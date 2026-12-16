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

/// `common.backupLabel`, the same in both languages.
pub const BACKUP_LABEL: &str = "Backup:";

/// The stderr line of `recordHarnessVersionIfWritten` when the config is left untouched.
#[must_use]
pub fn harness_version_not_recorded(outcome: &str) -> String {
    format!(
        "navori: harnessVersion not recorded in navori.config.json ({outcome}); the file is left untouched."
    )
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

/// `common.dirNotFound(dir)`.
#[must_use]
pub fn common_dir_not_found(lang: Lang, dir: &str) -> String {
    match lang {
        Lang::Es => format!("Directorio no encontrado: {dir}"),
        Lang::En => format!("Directory not found: {dir}"),
    }
}
