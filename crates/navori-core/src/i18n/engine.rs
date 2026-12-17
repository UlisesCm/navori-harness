use crate::render::context::Lang;

/// `engine.managedBlockEditedByHand`.
#[must_use]
pub const fn managed_block_edited_by_hand(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "bloque managed editado por el usuario; en bloques de CLAUDE.md/AGENTS.md resuelve con 'navori sync'; en archivos completos ajusta el destino a mano o muévelo aparte y corre 'navori render --apply'"
        }
        Lang::En => {
            "managed block edited by hand; for CLAUDE.md/AGENTS.md blocks resolve with 'navori sync'; for whole files adjust the destination manually or move it aside and run 'navori render --apply'"
        }
    }
}

/// `engine.managedFileEditedResolvable`.
#[must_use]
pub const fn managed_file_edited_resolvable(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "bloque managed editado por el usuario; resuélvelo con 'navori sync --interactive' (o 'navori sync --accept-new-files --apply' para aceptar la versión renderizada)"
        }
        Lang::En => {
            "managed block edited by hand; resolve it with 'navori sync --interactive' (or 'navori sync --accept-new-files --apply' to accept the rendered version)"
        }
    }
}

/// `engine.markerlessFileEditedResolvable`.
#[must_use]
pub const fn markerless_file_edited_resolvable(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "archivo sin marcador de navori (editado por el usuario o ajeno); solo 'navori sync --interactive' puede reemplazarlo completo (con backup); ningún flag masivo lo toca. Si solo conserva parte del marcador o lo menciona en un comentario, muévelo aparte y corre 'navori render --apply'"
        }
        Lang::En => {
            "file without a navori marker (edited by hand or not navori's); only 'navori sync --interactive' can replace it whole (with a backup); no bulk flag touches it. If it keeps only part of the marker or mentions it in a comment, move it aside and run 'navori render --apply'"
        }
    }
}

/// `engine.subBlockEditedByHand`.
#[must_use]
pub fn sub_block_edited_by_hand(lang: Lang, id: &str, plugin: &str) -> String {
    match lang {
        Lang::Es => format!(
            "sub-bloque '{id}' (de @navori/plugin-{plugin}) editado por el usuario; ajusta el destino a mano"
        ),
        Lang::En => format!(
            "sub-block '{id}' (from @navori/plugin-{plugin}) edited by hand; adjust the destination manually"
        ),
    }
}

/// `engine.subBlockFromNewerNavori`.
#[must_use]
pub fn sub_block_from_newer_navori(lang: Lang, id: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or("?");
    match lang {
        Lang::Es => format!(
            "sub-bloque '{id}' escrito por una navori m\u{e1}s nueva ({version}); no lo toqu\u{e9}. Actualiza tu CLI"
        ),
        Lang::En => format!(
            "sub-block '{id}' written by a newer navori ({version}); left untouched. Update your CLI"
        ),
    }
}

/// `engine.pluginSkillNotInjected`.
#[must_use]
pub fn plugin_skill_not_injected(lang: Lang, id: &str, plugin: &str, target: &str) -> String {
    match lang {
        Lang::Es => format!(
            "skill '{id}' (de @navori/plugin-{plugin}) no inyectado: target {target} ausente (\u{bf}agente disabled en config.harness?)"
        ),
        Lang::En => format!(
            "skill '{id}' (from @navori/plugin-{plugin}) not injected: target {target} missing (agent disabled in config.harness?)"
        ),
    }
}

/// `engine.claudeResidualPluginHook`.
#[must_use]
pub fn claude_residual_plugin_hook(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "ALERTA: {path} puede seguir registrado en .claude/settings.json, que no se pudo actualizar; el hook puede seguir activo y no es confiable. Revisa ambos archivos manualmente."
        ),
        Lang::En => format!(
            "WARNING: {path} may remain registered in .claude/settings.json, which could not be updated; the hook may remain active and is untrusted. Review both files manually."
        ),
    }
}

/// `engine.settingsNotObject`.
#[must_use]
pub const fn settings_not_object(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "settings.json no es un objeto JSON \u{2014} no se puede fusionar. Corre 'navori render --force --apply' para regenerar."
        }
        Lang::En => {
            "settings.json is not a JSON object \u{2014} can't merge. Run 'navori render --force --apply' to regenerate."
        }
    }
}

/// `engine.qualityGateHookSkipped`.
#[must_use]
pub const fn quality_gate_hook_skipped(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => "quality-gate hook omitido: config.qualityGate.fast no est\u{e1} definido",
        Lang::En => "quality-gate hook skipped: config.qualityGate.fast is not set",
    }
}

/// `engine.libraryRemovedFromRegistry`.
#[must_use]
pub fn library_removed_from_registry(lang: Lang, id: &str, successors: &[&str]) -> String {
    let now = successors.join(", ");
    match (lang, successors.is_empty()) {
        (Lang::Es, false) => format!(
            "project.libraries/extraLibraries: '{id}' fue retirada del registro (ahora: {now}) y su skill se elimina de disco. Corre 'navori refresh' para re-detectar las sucesoras."
        ),
        (Lang::Es, true) => format!(
            "project.libraries/extraLibraries: '{id}' fue retirada del registro y su skill se elimina de disco. Corre 'navori refresh' para limpiar la selecci\u{f3}n."
        ),
        (Lang::En, false) => format!(
            "project.libraries/extraLibraries: '{id}' was retired from the registry (now: {now}) and its skill is removed from disk. Run 'navori refresh' to re-detect the successors."
        ),
        (Lang::En, true) => format!(
            "project.libraries/extraLibraries: '{id}' was retired from the registry and its skill is removed from disk. Run 'navori refresh' to clean the selection."
        ),
    }
}

/// `engine.libraryUnknownInRegistry`.
#[must_use]
pub fn library_unknown_in_registry(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => format!(
            "project.libraries/extraLibraries: '{id}' no existe en el registro de esta versi\u{f3}n del CLI; se omite. Corre 'navori refresh' para re-detectar librer\u{ed}as."
        ),
        Lang::En => format!(
            "project.libraries/extraLibraries: '{id}' is unknown to this CLI version's registry; skipped. Run 'navori refresh' to re-detect libraries."
        ),
    }
}

/// `engine.markerlessCollision(path, keys, backup)`.
#[must_use]
pub fn markerless_collision(
    lang: Lang,
    path: &str,
    keys: &[String],
    backup: Option<&str>,
) -> String {
    let list = keys.join(", ");
    match lang {
        Lang::Es => format!(
            "{path} ya exist\u{ed}a sin marcador de navori: navori lo adopta por nombre. {}Tu cuerpo y las keys ajenas se conservan.{}",
            if keys.is_empty() {
                "No sobrescribe keys de frontmatter existentes. ".to_owned()
            } else {
                format!("Sobrescribe las keys de frontmatter: {list}. ")
            },
            backup.map_or_else(String::new, |b| format!(" Respaldo del original: {b}")),
        ),
        Lang::En => format!(
            "{path} already existed without a navori marker: navori adopts it by name. {}Your body and unrelated keys are preserved.{}",
            if keys.is_empty() {
                "It overwrites no existing frontmatter keys. ".to_owned()
            } else {
                format!("It overwrites the frontmatter keys: {list}. ")
            },
            backup.map_or_else(String::new, |b| format!(" Original backed up at: {b}")),
        ),
    }
}

/// `engine.localSkillMissing`.
#[must_use]
pub fn local_skill_missing(lang: Lang, id: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Skill project-local '{id}' declarada en project.localSkills, pero ausente de .claude/skills/{id}/SKILL.md."
        ),
        Lang::En => format!(
            "Project-local skill '{id}' declared in project.localSkills, but absent from .claude/skills/{id}/SKILL.md."
        ),
    }
}

/// `engine.mcpJsonNotObject`.
#[must_use]
pub const fn mcp_json_not_object(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            ".mcp.json no es un objeto JSON \u{2014} no se puede fusionar. Se dejó intacto; corre 'navori render --force --apply' para regenerar."
        }
        Lang::En => {
            ".mcp.json is not a JSON object \u{2014} cannot merge. Left untouched; run 'navori render --force --apply' to regenerate."
        }
    }
}

/// `engine.blockFromNewerNavori`.
#[must_use]
pub fn block_from_newer_navori(lang: Lang, version: Option<&str>) -> String {
    let version = version.unwrap_or("?");
    match lang {
        Lang::Es => format!(
            "bloque escrito por una navori más nueva ({version}); no lo toqué. Actualiza tu CLI: npm i -g navori@latest"
        ),
        Lang::En => format!(
            "block written by a newer navori ({version}); left untouched. Update your CLI: npm i -g navori@latest"
        ),
    }
}

/// `engine.proseNoClaudeInfra`.
#[must_use]
pub const fn prose_no_claude_infra(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "No replica la infraestructura específica de Claude Code: orquestación de subagentes (Agent tool), hooks (quality-gate/guard-destructive) y reglas de permisos. Configúralos en tu herramienta si las necesitas."
        }
        Lang::En => {
            "Does not replicate Claude Code-specific infrastructure: subagent orchestration (Agent tool), hooks (quality-gate/guard-destructive) and permission rules. Configure them in your tool if you need them."
        }
    }
}

/// `engine.prosePluginBlocksOmitted(list)`.
#[must_use]
pub fn prose_plugin_blocks_omitted(lang: Lang, list: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Bloques de plugins omitidos por asumir infraestructura de Claude Code: {list}."
        ),
        Lang::En => {
            format!("Plugin blocks omitted because they assume Claude Code infrastructure: {list}.")
        }
    }
}

/// `engine.proseModelAssignmentOmitted`.
#[must_use]
pub const fn prose_model_assignment_omitted(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "La asignación de modelo por agente (config.models) no aplica fuera de Claude Code; se omitió."
        }
        Lang::En => {
            "Per-agent model assignment (config.models) doesn't apply outside Claude Code; omitted."
        }
    }
}

/// `engine.renderFailedWriting(label, path, detail)`.
#[must_use]
pub fn render_failed_writing(lang: Lang, label: Option<&str>, path: &str, detail: &str) -> String {
    match (lang, label) {
        (Lang::Es, Some(label)) => {
            format!("El render {label} fall\u{f3} escribiendo {path}: {detail}")
        }
        (Lang::Es, None) => format!("El render fall\u{f3} escribiendo {path}: {detail}"),
        (Lang::En, Some(label)) => format!("The {label} render failed writing {path}: {detail}"),
        (Lang::En, None) => format!("The render failed writing {path}: {detail}"),
    }
}

/// One refused path of the containment rule (`removal`: the verb is "remove", else "write").
#[must_use]
pub fn containment_refused(
    lang: Lang,
    removal: bool,
    rel: &str,
    reason: crate::contain::Reason,
) -> String {
    use crate::contain::Reason;
    match lang {
        Lang::En => {
            let verb = if removal { "remove" } else { "write" };
            let why = match reason {
                Reason::Outside => "the path resolves outside the repository",
                Reason::Link => "the destination is a symbolic link",
                Reason::GitDir => "the path is inside the git directory",
                Reason::Unresolved => "the path could not be resolved",
            };
            format!("Refused to {verb} {rel}: {why}.")
        }
        Lang::Es => {
            let verb = if removal { "borrar" } else { "escribir" };
            let why = match reason {
                Reason::Outside => "la ruta resuelve fuera del repositorio",
                Reason::Link => "el destino es un enlace simb\u{f3}lico",
                Reason::GitDir => "la ruta est\u{e1} dentro del directorio git",
                Reason::Unresolved => "no se pudo resolver la ruta",
            };
            format!("Se rechaz\u{f3} {verb} {rel}: {why}.")
        }
    }
}

/// The single hint after the refused paths of the containment rule.
#[must_use]
pub const fn containment_hint(lang: Lang) -> &'static str {
    match lang {
        Lang::En => {
            "Replace the link with a regular file or directory inside the repository (a linked .git/hooks directory is refused too) and run the command again."
        }
        Lang::Es => {
            "Reemplaza el enlace por un archivo o directorio regular dentro del repositorio (un directorio .git/hooks enlazado tambi\u{e9}n se rechaza) y vuelve a ejecutar el comando."
        }
    }
}

/// `engine.backupAvailableAt(path)`.
#[must_use]
pub fn backup_available_at(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(" Backup pre-escritura disponible en: {path}"),
        Lang::En => format!(" Backup available (pre-write) at: {path}"),
    }
}

/// `engine.managedBlocksOutOfOrder`.
#[must_use]
pub const fn managed_blocks_out_of_order(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "CLAUDE.md: los bloques managed están fuera del orden canónico, pero hay texto tuyo intercalado entre bloques, así que no los reordené. Mueve ese texto arriba del primer bloque managed o abajo del último para que navori pueda ordenarlos."
        }
        Lang::En => {
            "CLAUDE.md: the managed blocks are out of canonical order, but there's text of yours interleaved between blocks, so I didn't reorder them. Move that text above the first managed block or below the last one so navori can order them."
        }
    }
}

/// `engine.pluginLoadFailedCodex(id, reason)`.
#[must_use]
pub fn plugin_load_failed_codex(lang: Lang, id: &str, reason: &str) -> String {
    match lang {
        Lang::Es => format!("Plugin '{id}' no pudo cargarse para Codex: {reason}."),
        Lang::En => format!("Plugin '{id}' couldn't be loaded for Codex: {reason}."),
    }
}

/// Rust-only (#2081): the model catalog is valid JSON this CLI cannot model, so no slug was read.
#[must_use]
pub const fn codex_catalog_not_modelable(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "El cat\u{e1}logo de modelos de Codex (models_cache.json) usa JSON que esta CLI no puede leer; se ignora y los modelos usan el \u{fa}ltimo valor conocido."
        }
        Lang::En => {
            "The Codex model catalog (models_cache.json) uses JSON this CLI cannot read; it is ignored and models use the last known value."
        }
    }
}

/// `engine.presetNotFoundCodex(preset)`.
#[must_use]
pub fn preset_not_found_codex(lang: Lang, preset: &str) -> String {
    match lang {
        Lang::Es => format!("Preset '{preset}' no encontrado; Codex usar\u{e1} solo el core."),
        Lang::En => format!("Preset '{preset}' not found; Codex will use the core only."),
    }
}

/// `engine.keptOrphanCodex(path, reason)` for the reasons an orphan scan gives.
#[must_use]
pub fn kept_orphan_codex(lang: Lang, path: &str, reason: &str) -> String {
    let (prefix, why) = match lang {
        Lang::Es => (
            "conservado",
            match reason {
                "newer" => {
                    "lo escribi\u{f3} una versi\u{f3}n de navori m\u{e1}s nueva que este CLI; no se revierte"
                }
                "modified" => "archivo managed editado; se conserva para no perder cambios",
                "hook-referenced" => {
                    "un hook de git, un script o un workflow a\u{fa}n lo invoca; se conserva"
                }
                "settings-referenced" => {
                    "un config.toml/settings.json que este render no reescribi\u{f3} a\u{fa}n lo registra; se conserva"
                }
                "native-hook-declared" => {
                    "el plugin declara nativeHook: true; se conserva por si tu hook nativo lo llama"
                }
                _ => {
                    "no lleva marcador de navori (ajeno); nunca se borra sin probar que navori lo escribi\u{f3}"
                }
            },
        ),
        Lang::En => (
            "kept",
            match reason {
                "newer" => "written by a navori newer than this CLI; not rolled back",
                "modified" => "user-edited managed file; kept to avoid losing changes",
                "hook-referenced" => "a git hook, a script or a workflow still invokes it; kept",
                "settings-referenced" => {
                    "a config.toml/settings.json this render did not rewrite still registers it; kept"
                }
                "native-hook-declared" => {
                    "the plugin declares nativeHook: true; kept in case your native hook calls it"
                }
                _ => {
                    "carries no navori marker (foreign); never deleted without proof navori wrote it"
                }
            },
        ),
    };
    format!("{prefix} {path} \u{2014} {why}")
}

/// `engine.codexResidualPluginHook(path)`.
#[must_use]
pub fn codex_residual_plugin_hook(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "ALERTA: {path} conserva un registro de plugin deshabilitado en .codex/config.toml; el hook puede seguir activo y no es confiable. Revisa el archivo y el script manualmente."
        ),
        Lang::En => format!(
            "WARNING: {path} retains a disabled plugin registration in .codex/config.toml; the hook may remain active and is untrusted. Review the config and script manually."
        ),
    }
}

/// `engine.codexPluginScriptChanged(path)`.
#[must_use]
pub fn codex_plugin_script_changed(lang: Lang, path: &str) -> String {
    match lang {
        Lang::Es => format!(
            "REVISAR TRUST: cambi\u{f3} el contenido de {path}; el hash del registro Codex no cubre el script. Revisa el script antes de ejecutar o aprobar el hook."
        ),
        Lang::En => format!(
            "TRUST REVIEW: {path} content changed; the Codex registration hash does not cover script bytes. Review the script before running or approving the hook."
        ),
    }
}

/// `engine.codexTrustCommandHint(minVersion)`.
#[must_use]
pub fn codex_trust_command_hint(lang: Lang, min_version: &str) -> String {
    match lang {
        Lang::Es => format!(
            "Requiere Codex CLI >= {min_version}. Corre 'navori codex trust' para revisar y aprobar los hooks."
        ),
        Lang::En => format!(
            "Requires Codex CLI >= {min_version}. Run 'navori codex trust' to review and approve the hooks."
        ),
    }
}

/// `engine.codexRulesSummary(notBash, innerWildcard, narrowed)`.
#[must_use]
pub fn codex_rules_summary(
    lang: Lang,
    not_bash: usize,
    inner_wildcard: usize,
    narrowed: usize,
) -> String {
    let dropped = not_bash + inner_wildcard;
    match lang {
        Lang::Es => format!(
            ".codex/rules/navori.rules: {dropped} regla(s) omitida(s) ({not_bash} no-Bash, {inner_wildcard} con comod\u{ed}n interno) y {narrowed} acotada(s) en prompt/forbidden (comod\u{ed}n pegado al \u{fa}ltimo token) \u{2014} lista completa en 'navori render --json'."
        ),
        Lang::En => format!(
            ".codex/rules/navori.rules: {dropped} rule(s) dropped ({not_bash} non-Bash, {inner_wildcard} with an inner wildcard) and {narrowed} narrowed on prompt/forbidden (wildcard glued to the last token) \u{2014} full list in 'navori render --json'."
        ),
    }
}

/// `engine.agentsMdRedundantWithCodex`.
#[must_use]
pub const fn agents_md_redundant_with_codex(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "El engine 'agents-md' es redundante junto a 'codex'; Codex ser\u{e1} el \u{fa}nico due\u{f1}o de AGENTS.md."
        }
        Lang::En => {
            "The 'agents-md' engine is redundant alongside 'codex'; Codex will be the sole owner of AGENTS.md."
        }
    }
}
