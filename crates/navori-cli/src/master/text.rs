//! The texts of `navori master` that follow `config.language`: the `master` block of the pin's
//! `CMD_ES` / `CMD_EN` (`lib/i18n.ts`), kept here and not in `i18n.rs` (spec 0063). Everything
//! else the command prints is fixed Spanish, as in the pin.

use navori_core::render::context::Lang;

/// `verdict(id, accepted, date, commit, { evidence, notes })`.
pub(super) fn verdict(
    lang: Lang,
    id: &str,
    accepted: bool,
    date: &str,
    commit: &str,
    evidence: Option<&str>,
    notes: usize,
) -> String {
    let (word, with_evidence, with_notes) = match (lang, accepted) {
        (Lang::Es, true) => ("aceptado", "evidencia", "nota(s)"),
        (Lang::Es, false) => ("rechazado", "evidencia", "nota(s)"),
        (Lang::En, true) => ("accepted", "evidence", "note(s)"),
        (Lang::En, false) => ("rejected", "evidence", "note(s)"),
    };
    let tail = match evidence.filter(|e| !e.is_empty()) {
        Some(url) => format!(" · {with_evidence} {url}"),
        None if notes > 0 => format!(" · {notes} {with_notes}"),
        None => String::new(),
    };
    format!("{id} {word} {date} {commit}{tail}")
}

/// `published(branch)`.
pub(super) fn published(lang: Lang, branch: &str) -> String {
    match lang {
        Lang::Es => format!("publicado en origin/{branch}"),
        Lang::En => format!("published to origin/{branch}"),
    }
}

/// `unpublished(reason)`.
pub(super) fn unpublished(lang: Lang, reason: &str) -> String {
    match lang {
        Lang::Es => format!("sin publicar: {reason}"),
        Lang::En => format!("not published: {reason}"),
    }
}

/// `line(counts, tasks)`: the SessionStart line.
pub(super) fn line(lang: Lang, counts: &str, tasks: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Plan maestro — estado local, sin fetch: {counts}{tasks}. Detalle: navori master status."
        ),
        Lang::En => format!(
            "Master plan — local state, no fetch: {counts}{tasks}. Details: navori master status."
        ),
    }
}

/// `lineEmpty`.
pub(super) const fn line_empty(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Plan maestro — estado local, sin fetch: índice vacío. Llénalo y corre navori master check."
        }
        Lang::En => {
            "Master plan — local state, no fetch: empty index. Fill it and run navori master check."
        }
    }
}

/// `lineTasks(n, ids)`.
pub(super) fn line_tasks(lang: Lang, n: usize, ids: &str) -> String {
    match lang {
        Lang::Es => format!("; {n} tarea(s) abierta(s) de rechazo ({ids})"),
        Lang::En => format!("; {n} open rejection task(s) ({ids})"),
    }
}

/// `initCreated(path)`.
pub(super) fn init_created(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Creado {path}. Siguiente: llena el índice de slices con el agente y corre navori master check."
        ),
        Lang::En => format!(
            "Created {path}. Next: fill the slice index with the agent and run navori master check."
        ),
    }
}

/// `initKept(path)`.
pub(super) fn init_kept(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!("{path} ya existe: no se sobreescribe. Estado actual:"),
        Lang::En => format!("{path} already exists: not overwritten. Current state:"),
    }
}

/// `initNeedsSlug`.
pub(super) const fn init_needs_slug(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "navori master init requiere un slug para crear el plan",
        Lang::En => "navori master init needs a slug to create the plan",
    }
}

/// `initBadSlug(slug)`.
pub(super) fn init_bad_slug(lang: Lang, slug: &str) -> String {
    match lang {
        Lang::Es => format!("slug inválido \"{slug}\": usa kebab-case (a-z, 0-9 y guiones)"),
        Lang::En => format!("invalid slug \"{slug}\": use kebab-case (a-z, 0-9 and hyphens)"),
    }
}

/// `initNeedsSdd`.
pub(super) const fn init_needs_sdd(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "navori master init requiere sdd.enabled (navori.config.json): actívalo para usar el plan maestro"
        }
        Lang::En => {
            "navori master init requires sdd.enabled (navori.config.json): enable it to use the master plan"
        }
    }
}

/// `initNoConfig(path)`.
pub(super) fn init_no_config(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "no puedo leer {path}: corre 'navori init' o corrige el JSON, y vuelve a correr navori master init"
        ),
        Lang::En => format!(
            "cannot read {path}: run 'navori init' or fix the JSON, then re-run navori master init"
        ),
    }
}

/// `initFlagEdit(plan, path, edit, render)`.
pub(super) fn init_flag_edit(lang: Lang, plan: &str, path: &str) -> String {
    let edit = r#""harness": { "masterPlan": true }"#;
    let render = "navori render --apply";
    match lang {
        Lang::Es => format!(
            "{plan} ya está creado, pero no reformateo {path} (formato manual): agrega {edit} y corre {render}; luego repite navori master init"
        ),
        Lang::En => format!(
            "{plan} is in place, but not reformatting {path} (hand-formatted): add {edit} and run {render}; then re-run navori master init"
        ),
    }
}

/// `initRenderFailed(reason)`.
pub(super) fn init_render_failed(lang: Lang, reason: &str) -> String {
    match lang {
        Lang::Es => format!("falló el render: {reason}"),
        Lang::En => format!("render failed: {reason}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Fixed-language texts (the pin prints them in Spanish whatever `config.language` says).

/// No `PLAN.md`: `status` and `check` have nothing to read (D7).
pub(super) const NO_PLAN_INIT: &str =
    "no hay plan maestro (specs/_plan/PLAN.md): corre 'navori master init <slug>' para crearlo";

/// No `PLAN.md` but an active v1 stage: the way out is `migrate` (D7).
pub(super) const NO_PLAN_MIGRATE: &str = "no hay plan maestro (specs/_plan/PLAN.md) y hay una etapa v1 activa: corre 'navori master migrate' para pasarla al plan v2";

/// A v1 writing leaf: the v1 flow is read only.
pub(super) fn v1_read_only(name: &str) -> String {
    format!(
        "'navori master {name}' ya no escribe: la v1 del plan maestro es de solo lectura. Corre 'navori master migrate' para pasar la etapa al plan v2 (specs/_plan/PLAN.md)."
    )
}

/// A `PLAN.md` or its folder is a symlink: `migrate` / `init` do not write through it.
pub(super) fn symlink(path: &str) -> String {
    format!("{path} es un enlace simbólico: no escribo a través de él")
}

/// `--stage` is no stage number.
pub(super) fn bad_stage(received: &str) -> String {
    format!("--stage debe ser un número de etapa (recibí \"{received}\")")
}

/// The rerender cannot be planned natively (D8).
pub(super) const RENDER_NOT_PLANNABLE: &str =
    "el render nativo no puede planificar este repo: corre 'navori render --apply'";

/// The flag turned on and Codex is an engine of the repo (C6).
pub(super) const CODEX_TRUST: &str = "Codex: corre `navori codex trust`";

/// `accept` / `reject` without a plan.
pub(super) fn needs_plan(name: &str) -> String {
    format!("{name} requiere specs/_plan/PLAN.md (plan maestro v2)")
}

/// `accept` / `reject` while `harness.masterPlan` is off (B1(1)): the hook that asks for the
/// user's confirmation only exists with the flag.
pub(super) fn needs_flag(name: &str) -> String {
    format!(
        "{name} requiere harness.masterPlan: true en navori.config.json (el hook que pide tu confirmación solo existe con la bandera): corre 'navori master init' para encenderla"
    )
}

/// Tokens between `master` and `accept` / `reject` (B1(2), D6).
pub(super) fn interleaved(name: &str) -> String {
    format!(
        "{name} no admite banderas ni argumentos entre 'master' y '{name}': escribe 'navori master {name} …' (la confirmación del usuario depende de esa forma)"
    )
}

/// `--no-<flag>` on a flag that takes a value.
pub(super) fn flag_negated(flag: &str) -> String {
    format!("--no-{flag} no es válido: --{flag} lleva un valor")
}

/// The report's note when no fetch was made (C4).
pub(super) const NO_FETCH: &str = "sin fetch: refs locales";

/// `--incoming` without `--base`.
pub(super) const INCOMING_NEEDS_BASE: &str = "--incoming exige --base <rama destino del PR>";

/// The `[navori] ` prefix every error line carries.
pub(super) fn error_line(message: &str) -> String {
    format!("[navori] {message}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdict_lines_follow_the_language() {
        assert_eq!(
            verdict(
                Lang::Es,
                "S1",
                true,
                "2026-01-02",
                "abc1234",
                Some("https://e.test"),
                0
            ),
            "S1 aceptado 2026-01-02 abc1234 · evidencia https://e.test"
        );
        assert_eq!(
            verdict(Lang::En, "S2", false, "2026-01-02", "abc1234", None, 2),
            "S2 rejected 2026-01-02 abc1234 · 2 note(s)"
        );
        assert_eq!(
            verdict(Lang::Es, "D1", true, "d", "c", None, 0),
            "D1 aceptado d c"
        );
    }
}
