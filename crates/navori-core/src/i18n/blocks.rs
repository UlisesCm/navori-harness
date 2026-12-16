use crate::render::context::Lang;

/// `blocks.agentsIndex`: `(heading, intro)`.
#[must_use]
pub const fn agents_index(lang: Lang) -> (&'static str, &'static str) {
    match lang {
        Lang::Es => (
            "## Agentes disponibles",
            "Subagentes que puedes lanzar con la herramienta `Agent` (tú eres el orquestador; ve \"## Role: orchestrator\"). La investigación y la revisión son de solo lectura → paraleliza sin miedo.",
        ),
        Lang::En => (
            "## Available agents",
            "Subagents you can spawn via the `Agent` tool (you are the orchestrator; see \"## Role: orchestrator\"). Research and review are read-only → parallelize them freely.",
        ),
    }
}

/// `blocks.agentsIndex.when[id]`.
#[must_use]
pub fn agent_when(lang: Lang, id: &str) -> Option<&'static str> {
    let es = lang == Lang::Es;
    Some(match id {
        "implementer" if es => {
            "Escribe código y tests para UNA tarea bien acotada. Úsalo proactivamente cuando el cambio toque 4+ archivos o 2+ no triviales."
        }
        "implementer" => {
            "Writes code and tests for ONE well-scoped task. Use proactively when a change touches 4+ files or 2+ non-trivial ones."
        }
        "reviewer" if es => {
            "Valida un diff (APPROVED / CHANGES_REQUESTED). Úsalo en áreas críticas o nivel 2+, tras el implementer."
        }
        "reviewer" => {
            "Validates a diff (APPROVED / CHANGES_REQUESTED). Use for critical areas or level 2+, after the implementer."
        }
        "scout" if es => {
            "Reconocimiento de solo lectura: mapea un área o responde una pregunta acotada, con evidencia citada. Úsalo cuando una sub-pregunta convenga correr en paralelo, o una lectura convenga aislar del contexto de quien coordina."
        }
        "scout" => {
            "Read-only reconnaissance: maps an area or answers a scoped question, with cited evidence. Use when a sub-question is worth running in parallel, or a read is worth isolating from the coordinator context."
        }
        "auditor" if es => {
            "Auditoría de solo lectura con veredicto: área (seguridad, rendimiento, SOLID), ticket complejo o challenge de una propuesta, sin veredicto en el challenge. Úsalo cuando toque auditar un área o un ticket crítico, o antes de refactorizar sin ticket."
        }
        "auditor" => {
            "Read-only audit with a verdict: an area (security, performance, SOLID), a complex ticket, or a challenge of a proposed solution, no verdict on a challenge. Use when auditing an area or a critical ticket, or before refactoring one with no ticket."
        }
        "scribe" if es => {
            "Serializa evidencia estructurada en artefactos Markdown de handoff. Úsalo después de que un productor termine y antes de que su consumidor lea el artefacto."
        }
        "scribe" => {
            "Serializes structured evidence into Markdown handoff artifacts. Use after a producer completes and before its consumer reads the artifact."
        }
        "architect" if es => {
            "Propone qué construir y por qué, aplicando `solution-design`; no emite veredicto ni descompone. Úsalo cuando se dispare la fila arquitectónica, antes de descomponer en tareas."
        }
        "architect" => {
            "Proposes what to build and why, applying `solution-design`; issues no verdict and doesn't decompose. Use when the architectural row fires, before decomposing into tasks."
        }
        _ => return None,
    })
}

/// `tc(lang).blocks.projectContext`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectContext(pub Lang);

impl ProjectContext {
    fn es(self) -> bool {
        self.0 == Lang::Es
    }

    /// `heading`.
    #[must_use]
    pub fn heading(self) -> &'static str {
        if self.es() {
            "## Contexto del proyecto"
        } else {
            "## Project context"
        }
    }

    /// `intro`.
    #[must_use]
    pub fn intro(self) -> &'static str {
        if self.es() {
            "Reglas activas derivadas de tu config (`project.*`). Aplican a todos los agentes."
        } else {
            "Active rules derived from your config (`project.*`). They apply to all agents."
        }
    }

    /// `stageGreenfield`, `stageProduction` or `stageMigration`.
    #[must_use]
    pub fn stage(self, posture: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match posture {
            "greenfield" if es => {
                "- **Etapa:** greenfield — favorece velocidad y menos ceremonia, pero el quality gate igual debe pasar."
            }
            "greenfield" => {
                "- **Stage:** greenfield — favor speed and less ceremony, but the quality gate must still pass."
            }
            "production" if es => {
                "- **Etapa:** en producción — favorece NO romper con regresiones. Los cambios de alto radio de impacto necesitan validación humana antes de mergear."
            }
            "production" => {
                "- **Stage:** in production — favor NOT breaking regressions. High-blast-radius changes need human validation before merging."
            }
            "migration" if es => {
                "- **Etapa:** migración legacy — cuida la compatibilidad legacy↔nuevo. El reviewer marca CRITICAL cuando un cambio lee de un lado y escribe en el otro."
            }
            "migration" => {
                "- **Stage:** legacy migration — watch legacy↔new compatibility. The reviewer flags CRITICAL when a change reads from one side and writes to the other."
            }
            _ => return None,
        })
    }

    /// `migrationRow`.
    #[must_use]
    pub fn migration_row(self, domain: &str, preferred: &str, legacy: &str) -> String {
        if self.es() {
            format!(
                "- **{domain} (migración):** en código nuevo usa `{preferred}`. `{legacy}` es legacy — no lo agregues; si tocas un módulo que lo usa, migra ese módulo completo (no mezcles ambos en el mismo archivo). El reviewer marca HIGH cualquier uso nuevo de `{legacy}`."
            )
        } else {
            format!(
                "- **{domain} (migration):** in new code use `{preferred}`. `{legacy}` is legacy — don't add it; if you touch a module that uses it, migrate that whole module (don't mix both in the same file). The reviewer flags HIGH any new use of `{legacy}`."
            )
        }
    }

    /// `rigorStrict` or `rigorPragmatic`.
    #[must_use]
    pub fn rigor(self, rigor: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match rigor {
            "strict" if es => {
                "- **Rigor de revisión:** estricto — el reviewer bloquea APPROVED también con issues de confianza 65-79, no solo ≥80."
            }
            "strict" => {
                "- **Review rigor:** strict — the reviewer blocks APPROVED on confidence 65-79 issues too, not only ≥80."
            }
            "pragmatic" if es => {
                "- **Rigor de revisión:** pragmático — el reviewer bloquea solo issues ≥80; el resto queda como nota informativa."
            }
            "pragmatic" => {
                "- **Review rigor:** pragmatic — the reviewer blocks only ≥80 issues; the rest stays as an informative note."
            }
            _ => return None,
        })
    }

    /// `architecture`.
    #[must_use]
    pub fn architecture(self, rule: &str) -> String {
        if self.es() {
            format!(
                "- **Arquitectura:** el código nuevo DEBE seguir `{rule}`. El reviewer marca las desviaciones como HIGH."
            )
        } else {
            format!(
                "- **Architecture:** new code MUST follow `{rule}`. The reviewer flags deviations as HIGH."
            )
        }
    }

    /// `criticalAreas`.
    #[must_use]
    pub fn critical_areas(self, list: &str) -> String {
        if self.es() {
            format!("- **Áreas críticas** (revisión extra, severidad +1): {list}.")
        } else {
            format!("- **Critical areas** (extra review, severity +1): {list}.")
        }
    }

    /// `testsAlways`, `testsWhenApplicable` or `testsNone`.
    #[must_use]
    pub fn tests(self, policy: &str) -> Option<&'static str> {
        let es = self.es();
        Some(match policy {
            "always" if es => {
                "- **Tests:** el código nuevo DEBE incluir tests. El reviewer bloquea APPROVED si faltan."
            }
            "always" => {
                "- **Tests:** new code MUST ship with tests. The reviewer blocks APPROVED if they're missing."
            }
            "when-applicable" if es => {
                "- **Tests:** exige tests para lógica no trivial; opcionales para código simple."
            }
            "when-applicable" => {
                "- **Tests:** require tests for non-trivial logic; optional for simple code."
            }
            "none" if es => "- **Tests:** el repo no exige tests para código nuevo.",
            "none" => "- **Tests:** the repo doesn't require tests for new code.",
            _ => return None,
        })
    }

    /// `testsExclude`.
    #[must_use]
    pub fn tests_exclude(self, list: &str) -> String {
        if self.es() {
            format!(
                "- **Suites fuera de esa regla:** {list}. Se mantienen a mano — un cambio de código no exige actualizarlas, y el reviewer no bloquea por ellas."
            )
        } else {
            format!(
                "- **Suites outside that rule:** {list}. They are maintained by hand — a code change does not require updating them, and the reviewer does not block on them."
            )
        }
    }
}

/// `blocks.monorepo.rootHeading` and `rootIntro(tool)` and `workspacesLead`.
#[must_use]
pub fn monorepo_root_block(lang: Lang, tool: &str) -> (&'static str, String, &'static str) {
    match lang {
        Lang::Es => (
            "## Monorepo \u{2014} root",
            format!(
                "Este repo es un monorepo `{tool}`. El código real vive en los workspaces, cada uno con su propio harness (`CLAUDE.md` + `.claude/`). Al orquestar, **enruta cada tarea al workspace dueño** y trabaja desde su `CLAUDE.md`, no desde aquí."
            ),
            "Workspaces:",
        ),
        Lang::En => (
            "## Monorepo \u{2014} root",
            format!(
                "This repo is a `{tool}` monorepo. The real code lives in the workspaces, each with its own harness (`CLAUDE.md` + `.claude/`). When orchestrating, **route each task to the owning workspace** and work from its `CLAUDE.md`, not from here."
            ),
            "Workspaces:",
        ),
    }
}

/// `blocks.monorepo` of a workspace under `workspaceHarness: "full"`: the heading, the intro, the
/// siblings' lead, the "only workspace" line and the scoped-task hint.
#[must_use]
pub fn monorepo_workspace_block(
    lang: Lang,
    name: &str,
    path: &str,
    tool: &str,
) -> (String, String, &'static str, &'static str, String) {
    let heading = format!("## Monorepo \u{2014} workspace `{name}`");
    match lang {
        Lang::Es => (
            heading,
            format!(
                "Eres el workspace **`{name}`** (`{path}`) de un monorepo `{tool}`. Tienes tu propio harness (este `CLAUDE.md` + `.claude/`); la config raíz y los archivos transversales (`turbo.json`, `pnpm-workspace.yaml`, tsconfig/eslint base) viven en la raíz del repo."
            ),
            "Workspaces hermanos \u{2014} no los edites desde aquí; el trabajo en un hermano se hace desde su propio harness:",
            "Por ahora es el único workspace declarado.",
            format!(
                "Corre tareas acotadas con `--filter={name}`. No importes el código de un hermano por ruta relativa; consúmelo como paquete (`workspace:*`)."
            ),
        ),
        Lang::En => (
            heading,
            format!(
                "You are the **`{name}`** workspace (`{path}`) of a `{tool}` monorepo. You have your own harness (this `CLAUDE.md` + `.claude/`); the root config and cross-cutting files (`turbo.json`, `pnpm-workspace.yaml`, base tsconfig/eslint) live at the repo root."
            ),
            "Sibling workspaces \u{2014} don't edit them from here; work on a sibling happens from its own harness:",
            "For now it's the only declared workspace.",
            format!(
                "Run scoped tasks with `--filter={name}`. Don't import a sibling's code by relative path; consume it as a package (`workspace:*`)."
            ),
        ),
    }
}

/// `blocks.monorepo.livesAtRoot`: the line a `root` workspace's `CLAUDE.md` carries.
#[must_use]
pub const fn monorepo_lives_at_root(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Este workspace solo tiene su archivo de contexto: **las skills, los agentes, los hooks y la configuraci\u{f3}n viven en la ra\u{ed}z del repo** y se cargan desde ah\u{ed}, no falta nada. Arranca Claude Code desde la ra\u{ed}z. No los copies de vuelta."
        }
        Lang::En => {
            "This workspace holds only its context file: **the skills, agents, hooks and configuration live at the repo root** and load from there, nothing is missing. Start Claude Code from the root. Don't copy them back."
        }
    }
}

/// `blocks.monorepo.ownGate`: the workspace's own gate commands, named when they differ.
#[must_use]
pub fn monorepo_own_gate(lang: Lang, fast: Option<&str>, full: Option<&str>) -> String {
    let (lead, fast_word, full_word) = match lang {
        Lang::Es => (
            "El gate de calidad de este workspace difiere del de la ra\u{ed}z, y las skills de la ra\u{ed}z mencionan el de la ra\u{ed}z. Para este workspace usa: ",
            "r\u{e1}pido",
            "completo",
        ),
        Lang::En => (
            "This workspace's quality gate differs from the root's, and the root's skills mention the root's. For this workspace use: ",
            "fast",
            "full",
        ),
    };
    let parts: Vec<String> = [(fast_word, fast), (full_word, full)]
        .into_iter()
        .filter_map(|(word, cmd)| {
            cmd.filter(|c| !c.is_empty())
                .map(|c| format!("{word} `{c}`"))
        })
        .collect();
    format!("{lead}{}.", parts.join(", "))
}

/// `blocks.monorepo.inheritsFromRoot`: the line a `minimal` workspace's `CLAUDE.md` carries.
#[must_use]
pub const fn monorepo_inherits_from_root(lang: Lang) -> &'static str {
    match lang {
        Lang::Es => {
            "Este workspace tiene su `CLAUDE.md` y sus skills; **los agentes, los hooks y los permisos son los de la ra\u{ed}z del repo**, no falta nada. Es deliberado: el motor los descubre hacia arriba desde donde arranca la sesi\u{f3}n, as\u{ed} que una copia aqu\u{ed} nunca se leer\u{ed}a. No los copies de vuelta."
        }
        Lang::En => {
            "This workspace has its `CLAUDE.md` and its skills; **the agents, hooks and permissions are the repo root's**, nothing is missing. It is deliberate: the engine discovers them by walking up from where the session started, so a copy here would never be read. Don't copy them back."
        }
    }
}
