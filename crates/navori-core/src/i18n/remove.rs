use crate::render::context::Lang;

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
