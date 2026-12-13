> [English](README.md) | [Español](README.es.md) | [简体中文](README.zh-CN.md)

<div align="center">

# navori

**Multi-agent harness + SDD scaffolder for Claude Code (and other AI engines).**

[![npm](https://img.shields.io/npm/v/navori?color=8b5cf6)](https://www.npmjs.com/package/navori)
[![CI](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml/badge.svg)](https://github.com/UlisesCm/navori-harness/actions/workflows/ci.yml)
[![node](https://img.shields.io/node/v/navori)](https://nodejs.org)
[![license](https://img.shields.io/npm/l/navori?color=8b5cf6)](./LICENSE)

</div>

`navori` lleva tu setup de Claude Code —agentes, skills, hooks, `CLAUDE.md`, `AGENTS.md`— a cualquier repo con **un comando**, y lo mantiene al día sin pisar tu customización local ni sobrescribir lo que ya tenías.

```bash
npx navori init           # wizard con detección de stack
# o, sin preguntas — harness completo sin instalar nada externo:
npx navori init --recommended
# o, + proveedores externos (tgrep, acli) y política estricta:
npx navori init --full
```

`--recommended` deja el harness completo funcionando con software que ya tienes (engram
siempre activo, `+gh` si el repo tiene remote de GitHub) — nunca instala nada. `--full` suma
proveedores externos (requieren instalar binarios propios; codegraph se agrega por opt-in)
más una política estricta
(`posture`/`reviewRigor`/`testsForNewCode`), scan de monorepo y pre-commit hook forzados.

> 📦 npm: [`navori`](https://www.npmjs.com/package/navori) · 📖 Referencia completa del CLI: [`packages/cli/README.md`](./packages/cli/README.es.md)

---

## El problema

Cuando armas un buen harness para tu agente (agentes especializados, skills, hooks, quality gates, convenciones de SDD), ese conocimiento vive en `.claude/` y `CLAUDE.md` de **un** repo. Replicarlo a otros es copiar-pegar, y mantenerlos sincronizados cuando algo cambia es manual y se pudre con el tiempo.

`navori` convierte ese harness en algo **versionado y reproducible**: una `navori.config.json` checked-in describe el repo, y el CLI reconstruye todo desde ahí — con marcadores `<!-- navori:managed -->` que separan lo que el CLI mantiene de lo que es tuyo.

## Qué genera

A partir de `navori init`:

- **`navori.config.json`** — la fuente de verdad del repo (stack, preset, plugins, quality gate, librerías detectadas).
- **`CLAUDE.md`** con *managed blocks* versionados que el CLI sincroniza (y deja intacto lo que escribes fuera de ellos).
- **`.claude/`** con agentes, skills, hooks y `settings.json` — read-only por default, con guard contra comandos destructivos.

## Cómo funciona

**Cascada de 5 capas** — cada una refina la anterior, lo específico gana:

```
Core  →  Preset  →  Workspace  →  Project config  →  Engine adapters
```

- **Core** — baseline universal: agentes, skills, hooks, protocolo SDD.
- **Preset** — capa por stack, con bases neutras (`vite-react-ts`, `express`) y variantes especializadas encima (Next.js, NestJS, Express+Mongoose, Vite+Mantine, Astro, Medusa, background-worker…).
- **Library skills** — skills modulares **transversales a presets**, inyectadas por *detección de dependencia*: un repo recibe `socketio`, `mongoose`, `redux-toolkit`, `formik`, `zod`, etc. cuando trae esa dependencia, sin importar el preset.
- **Workspace** — defaults heredables cuando un cambio toca varios repos.
- **Project config** — tus overrides en `navori.config.json`.
- **Engine adapters** — Claude Code (`.claude/`) y Codex, congelado (`AGENTS.md`, `.agents/skills`, `.codex/agents`, hooks y MCP), además de `AGENTS.md` universal, Cursor y Copilot. Pi es opt-in (`.pi/` con extensión y agentes, skills en `.agents/skills`); versión mínima 1.1.0 y probada 1.4.0; Pi requiere Node >= 22.19. Matriz y límites en [docs/pi.md](./docs/pi.es.md).

Codex está **congelado**: el motor sigue en el CLI como opt-in, sin cambios ni funciones
nuevas, y su paridad de garantías ya no se mantiene. Para Claude junto a Codex y otras
herramientas usa `["claude", "agents-md"]`; no hace falta un `codexMode` adicional. El último
mapeo de paridad está en [`docs/native-overlap.md`](./docs/native-overlap.md).

- Tras `navori render --apply` con Codex, corre `navori codex trust` para aprobar los hooks. Repítelo cuando cambien (por ejemplo, al activar `masterPlan` o tgrep) y en cada worktree; `navori doctor` avisa por ruta.
- Requiere Codex ≥ 0.160.0; `doctor` avisa si la versión es menor.
- Los hooks llaman al binario global de npm: mantenlo actualizado. `doctor` avisa si es más viejo que el del repo.
- El guard de búsqueda de tgrep solo bloquea si existe un índice (`tgrep index`); sin índice deja pasar.

**Modelo de sincronización** — los managed blocks llevan `hash`, `version` y `source`. `sync` reporta updates disponibles y avisa antes de pisar un bloque que editaste a mano; hay backups automáticos antes de cada write.

**Perfil de modelos por agente** — cada agente se rendea con su `model` y `effort`: `orchestrator` (opus/xhigh) y `architect` (opus/xhigh) para el juicio y el diseño, `implementer`/`reviewer`/`scout`/`auditor` (sonnet/medium) para la síntesis, `scribe` (haiku/low) para lo mecánico — el trabajo mecánico no corre al precio del de juicio. Sumado a la disciplina de output y a los gates de calidad afinados por evento (solo lo que corresponde, en paralelo), el harness cuesta menos por sesión. Ver [`docs/recipes/model-tiering.md`](./docs/recipes/model-tiering.es.md).

## Planificación por niveles

`navori plan classify` mide la complejidad de una tarea (0–10) a partir de señales del repo
(`project.criticalPaths`, dependencia nueva, migración de esquema, dinero/credenciales/PII, etc.)
y la ubica en un nivel:

| Nivel | Qué implica |
|---|---|
| 0 | Trivial — sin workplan, exención directa del gate. |
| 1 | Estándar — workplan de `implementer`/`reviewer`, sin diseño previo. |
| 2 | Con diseño — pasa primero por `architect` (`opus`/`xhigh`), que entrega un `solution_<scope>.md` con ≥3 caminos y una recomendación. |
| 3 | Igual que el nivel 2, con alcance mayor (multi-repo, contrato compartido) — el mismo `architect` decide el diseño antes de que nadie escriba código. |

Con `harness.planTiers: true`, un hook `PreToolUse` (`navori plan gate`) niega el despacho de un
subagente sin workplan válido para su nivel; dos rechazos seguidos escalan la exigencia al nivel
siguiente (más artefactos, no solo más intentos). Si `navori` no está instalado o no tiene el
subcomando `plan`, el hook no tiene veredicto: en modos que muestran el prompt pide confirmación
en vez de bloquear sin salida. `navori plan classify --diff` corre el mismo
clasificador contra el diff real y avisa cuando el trabajo se salió del nivel declarado.

**Coexistencia** — ¿ya tienes tu propio harness (tu orquestación / SDD)? `blocks.exclude` deja que navori conviva sin pisar tus bloques: opta por no renderear `orquestacion` / `sdd` con `navori configure blocks`, y el resto del harness sigue igual.

## Comandos

| Comando | Qué hace |
|---|---|
| `init` | Bootstrap con detección de stack + wizard (o `--recommended` sin preguntas y sin instalar nada externo, o `--full` para sumar proveedores externos + política estricta) |
| `refresh` | Re-detecta el repo, refresca el config y corre el engine completo — *bring me up to date* |
| `update` | Actualiza navori desde npm y corre `refresh` con el binario nuevo (`--cli-only` se detiene tras el CLI) |
| `render` | Genera los archivos nativos de cada engine configurado (preview por default; `--apply` escribe). `--all` renderea **todos** los repos del registro global de una — el rollout tras un bump de navori en un comando |
| `sync` | Refresca todos los engines configurados con conflict resolution + backups |
| `add` / `remove` / `configure` | Activa un plugin / lo desactiva limpiando sus bloques y scripts / ajusta una sección del config sin re-init. `configure migrate` renombra las claves retiradas que dejan el config sin cargar (`--all` para todo el registro) |
| `doctor` / `status` | Audita config + drift y avisa de versiones de herramientas externas (informativo, no afecta `--strict`) / snapshot rápido |
| `sync` (por archivo) | Además de los bloques, ofrece reemplazo interactivo por archivo para los archivos sin marcador (`--accept-new-files` los acepta en bloque) |
| `spec <classify\|check>` | Clasifica una spec como una PR o una PR por entrega (`classify`) y valida su `tasks.md` (`check`): milestones, criterios, cobertura y entregas verticales |
| `plan <sub>` | Planificación por niveles (`classify`, `render`, `update`, `check`, `gate`); ver [Planificación por niveles](#planificación-por-niveles) |
| `gate <fast\|full>` | Corre el quality gate con la salida completa en un log (`.navori/state/gate/`) y solo un veredicto compacto en stdout |
| `handoff <check>` | Valida el handoff del implementer antes de despachar al siguiente agente |
| `codex trust` | Aprueba los hooks del proyecto en `~/.codex/config.toml` |
| `receipt <sign\|check\|gate\|review>` | Recibo del contenido revisado antes de publicar; `gate` decide si cada milestone necesita el gate acotado o el completo |
| `tools notice` | Emite los avisos de versiones de herramientas externas pendientes para el hook de arranque (`--ack` marca como entregados) |
| `master <sub>` | Plan maestro v2: un PLAN.md de slices que el usuario acepta (`init`, `status`, `check --incoming --base`, `accept`/`reject`, `migrate`). Los subcomandos v1 por etapas (`mode`, `ux`, `advance`, `part`, `close`, `delivery-*`, `template`) se retiraron; `master migrate` pasa una etapa v1 abierta al plan v2. El `by: "user"` de un veredicto es texto plano en la rama `navori/acceptance`, no una firma: la garantía es el hook de confirmación más la protección de esa rama en el servidor |
| `adopt` | Toma bajo gestión de navori un archivo del harness que escribiste a mano (envuelve, no reescribe) |
| `workspace` / `dominio` | Config cross-repo y la base de conocimiento durable del workspace |
| `preset` / `scan` / `backup` / `migrations` | Presets locales, monorepos, restore, migraciones |

→ Tabla completa, presets y plugins en [`packages/cli/README.md`](./packages/cli/README.es.md).

## Migrando a 0.13

- No hay nada que cambiar en tu repo. Después de `npm i -g navori@0.13`, `navori --version` debe responder `0.13.1`.
- Desde una instalación global 0.12.x, actualiza con `npm i -g navori@latest`, no con `navori update`: en macOS y Linux el `navori update` de 0.12.x no reconoce la instalación global, así que vuelve a renderizar el harness con la versión nueva y deja el CLI en 0.12.x. Si ya pasó, corre `npm i -g navori@latest` y luego `navori render --apply`. Desde 0.13.1, `navori update` actualiza una instalación global.
- El CLI ahora es un binario nativo para macOS (arm64, x64) y Linux (arm64, x64). npm lo instala con un paquete opcional por plataforma (`navori-<os>-<cpu>`). En otras plataformas, el paquete corre el CLI de TypeScript congelado que viaja dentro de él.
- Con npm 12 o posterior, el postinstall del paquete se omite salvo que `allow-scripts` incluya `navori` (npm 11 solo avisa y lo ejecuta). Los tres bins quedan como lanzadores de Node: navori funciona, pero cada hook paga unos 30 ms extra de arranque de Node, y `navori doctor` lo indica. Arreglo A: `npm config set allow-scripts=navori --location=user` y reinstala, o `npm i -g navori --allow-scripts=navori`. Arreglo B: corre `navori self-link` una vez. Copia el binario `navori-<os>-<cpu>` sobre los tres bins (todos o ninguno); ejecutarlo es la confirmación, no hay pregunta. Se niega, indicando el motivo, bajo pnpm, en un checkout de desarrollo, si `bin/` es de solo lectura, o si un bin es un enlace simbólico o pertenece a otro usuario. Los hooks nunca lo ejecutan. Un `npm i -g navori` posterior restaura los lanzadores, así que vuelve a correrlo. `npm rebuild navori` no ejecuta un postinstall bloqueado. Con `node_modules` compartido entre sistemas operativos, `self-link` enlaza el binario del sistema que lo ejecuta.
- Ningún comando corre en ese CLI de TypeScript congelado donde hay binario instalado; no necesitas instalar nada aparte. `NAVORI_TS_CLI` se ignora: si está definido, imprime un aviso de una línea. Un caso que el binario no modela se detiene con salida 69 y un mensaje que nombra el comando y su causa y dice `Nothing was written`; la salida 72 significa que pudo haber escrito algo.
- `navori doctor --json` es nativo y nunca delega en el TS. Los casos que no modela terminan en un cuerpo JSON y un código de salida: un config inválido se rechaza (`config-invalid`, salida 1), un `CODEX_HOME` relativo en un repo Codex cuyo registro está renderizado se rechaza (`codex-home-relative`, salida 1), y un repo con registro de master plan, un plugin que declara hooks o un scan que el port no tiene se detiene con salida 69 y `{"ok":false,"error":"unmodeled","cause":"<id>"}`. `provenance` describe el binario en ejecución y no trae `host.node` ni `host.bun`.
- Los hooks que `crates/ported.json` marca `active` deciden de forma nativa en Claude Code y Pi cuando está instalado el binario de la plataforma; si no, corre su cuerpo shell renderizado, con los mismos veredictos. Los demás hooks siguen corriendo su cuerpo shell. Un hook falla cerrado: un caso no modelado o un fallo del hook pregunta solo en Claude Code con los modos de permiso `default`, `acceptEdits` y `auto`; en `plan`, `bypassPermissions`, `dontAsk`, sin modo o en otro engine bloquea con salida 2 (salida 1 en hooks informativos).
- `render`, `sync` y `remove` se niegan a escribir si un archivo gestionado tiene marcadores de conflicto de git y nombran los archivos; `--force` no lo evita (#1660).
- `claudePlugins` en `navori.config.json` declara los plugins de Claude Code y `render` escribe `enabledPlugins` en `.claude/settings.json` (#1747).

## Migrando a 0.12

- Se retiraron el comando `global`, el colector launchd y `audit`. Si tu config conserva `audit` o `hooks.auditMode`, se ignoran. `doctor --json` ya no emite `globalScope`.
- Se retiraron los plugins `jscpd` y `semgrep`: `navori add jscpd|semgrep` responde que están retirados.
- El piso de Pi sube a 1.1.0: Pi 0.87.x pierde `navori_subagent`. Node mínimo: >= 22.12.
- `navori update` ahora actualiza el CLI (consulta npm, confirma, instala y luego corre `navori refresh`). El comportamiento anterior es ahora `navori refresh`, sin alias: los scripts que usaban `navori update` para re-sincronizar el harness deben cambiar a `navori refresh`.
- Migra con `navori render --apply` (poda los assets retirados que navori gestionaba) y luego `navori doctor` (reporta los restos).

## Extender navori en tu repo

navori instala un baseline; lo que lo vuelve valioso en **tu** repo es el conocimiento que sólo
tú tienes. Hay cuatro lugares donde ponerlo, ordenados de más barato a más caro — y el más barato
suele rendir más, porque deja tu regla justo donde el agente ya iba a mirar.

| Lo que tienes | Dónde va |
|---|---|
| Una regla de tu repo (un patrón propio, la convención de tu data layer) | la **user-section** de la skill que ya cubre el tema |
| Conocimiento que ninguna skill instalada cubre | **skill project-local** en `.claude/skills/<id>/SKILL.md` + `project.localSkills` |
| Conocimiento de un stack, reusable entre repos | **preset local** (`navori preset init <id>`) |
| Envoltura de un binario o servidor MCP | **plugin** (va a navori, no a tu repo) |

`navori doctor` acompaña lo que agregues y te señala las oportunidades abiertas: un id declarado
al que le falta su archivo, una skill que gana activación en cuanto su `description` diga cuándo
usarla, o una user-section lista para recibir las reglas de tu repo.

→ La guía completa —con las cuatro preguntas que hacen fuerte a una propuesta— está en
[`docs/EXTENDING.md`](./docs/EXTENDING.es.md). El contrato del archivo `SKILL.md` (frontmatter, tipos,
caps, triggers), en [`docs/recipes/skill-authoring.md`](./docs/recipes/skill-authoring.es.md).

## Estructura del monorepo

```
navori-harness/
├─ crates/
│  ├─ navori-cli/     # el binario `navori-rust` (publicado como `navori`)
│  ├─ navori-core/    # render, config, manifiesto y assets embebidos
│  ├─ navori-hooks/   # hooks nativos (fuente de su implementación firmada)
│  ├─ ported.json     # qué corre nativo y el modo de cada hook (shadow / active)
│  └─ ported-history.jsonl  # historial port/activate, de solo agregar
├─ packaging/
│  ├─ npm/            # bins JS, lanzador y postinstall del paquete `navori`
│  └─ legacy.json     # pin del TS congelado (`navori-legacy`)
├─ packages/
│  ├─ cli/            # el CLI de TypeScript congelado (plataformas sin binario)
│  ├─ core/           # @navori/core — managed assets (agentes, skills, presets, hooks)
│  └─ plugins/        # acli · codegraph · engram · gh · tgrep
├─ apps/
│  └─ website/        # landing + docs (Astro, deploy a GitHub Pages)
└─ package.json      # workspaces + trustedDependencies (bun)
```

`@navori/core` y los plugins se **empaquetan en el build** (no se publican por separado): un solo `npm i -g navori` trae todo.

## Desarrollo

El desarrollo local y el CI usan Node 26.13.0 (fijado en `.nvmrc`) y bun 1.4.4; el CLI publicado conserva su mínimo declarado de Node >= 22.12, que el CI prueba con un smoke test sobre el binario construido.

```bash
bun install
bun run build                 # build de todos los paquetes

bun check                     # quality gate completo (lo que corre el job checks de CI)
bun check:fast                # pasada rápida: deps, format, jscpd, ast-grep
bun hooks:install             # instala el pre-commit: check:fast (sin tests)

# probar el binario local sin publicar:
node packages/cli/dist/index.js init --cwd /ruta/a/un/repo

# CLI en Rust (toolchain fijado en rust-toolchain.toml)
cargo build --release -p navori-cli   # target/release/navori-rust
cargo test --workspace --locked
bun run rust:hooks-sync              # cabeceras firmadas de los hooks nativos + render
```

El toolchain de Rust está fijado en `rust-toolchain.toml` (1.99.1, con los cuatro targets del release). Después de cambiar `crates/navori-hooks`, corre `bun run rust:hooks-sync`: reescribe los hashes desactualizados de `crates/ported.json` y las cabeceras de los hooks nativos, vuelve a renderizar y corre `cargo install` (`--no-install` compila en vez de instalar). `bun run rust:hooks-sync --check` no escribe nada y falla si algo está desactualizado.

**Quality gate**: `bun check` desde la raíz. Es un alias de `qualityGate.full` en
`navori.config.json`, que es **el único lugar** donde vive el gate — de ahí salen los bloques
managed de `CLAUDE.md` y el gate de PR de la skill `publish`. No lo copies a otro archivo:
una segunda copia es una copia que se desincroniza.

→ Cómo contribuir, los disparadores del re-render del espejo y las reglas de PR:
[`CONTRIBUTING.md`](./CONTRIBUTING.es.md). Qué se acepta y qué no:
[`docs/DIRECTION.md`](./docs/DIRECTION.es.md) y [`docs/EXTENDING.md`](./docs/EXTENDING.es.md).

## Releases

Releases manuales, **en este orden**. El flujo es `dev` → `main`: los tickets mergean a `dev`, y
`main` solo recibe releases desde `dev`. Desde 0.8.2 el commit del paso 4 va **por PR**, no en push
directo: el README documentaba el release directo y en la misma línea advertía que así no hay PR
donde verlo antes — o sea, CI no valida el árbol del release hasta que ya aterrizó.

1. Escribe la entrada de versiones del minor (titular + 3–5 bullets, en español e inglés) en
   `apps/website/src/content/releases.ts`. Si el minor actual del CLI no tiene entrada, falla el
   bloque "release notes" de `landing-inventory.test.ts`.
2. Bump de la versión en `packages/cli/package.json` **y** en `[workspace.package]` de `Cargo.toml`, y después `cargo update --workspace` (con `--locked`, el build falla hasta actualizar el lock). El binario responde la versión de Cargo, y de ahí la toman los paquetes.
3. **Re-render obligatorio del espejo** (no es opcional ni un detalle):

```bash
   cargo build --release -p navori-cli && target/release/navori-rust render --apply
```
   El marcador de cada bloque managed estampa la versión del CLI, así que el bump del paso 2
   desfasa el espejo renderizado de este repo **entero**: medido en 0.6.0 → 0.6.1, **30 archivos**
   entre `.claude/` y `CLAUDE.md`. Saltarte este paso deja el tag puesto sobre un árbol
   inconsistente y pone en rojo el primer CI de `main` posterior al release (`bun run check:render`,
# 421). Yendo por PR eso se ve antes de aterrizar; era justo el punto ciego del push directo.
4. Commit `chore(release): navori vX.Y.Z` — incluye el bump **y** el re-render del paso 3. Va en
   `dev`, por PR a `dev` como cualquier ticket.
5. Antes del PR `dev` → `main`, revisa la punta de `dev` en un clon desechable bajo tu home:
   `render --apply` no reporta cambios, `navori gate full` sale en verde y semgrep corre con los
   argumentos del CI. El CI solo corre semgrep en PRs y pushes a `main`, así que los PRs a `dev`
   nunca ven sus hallazgos; en 0.12.4 aparecieron recién en el PR a `main` (#1612, arreglado en #1613).

```bash
   docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$PWD:/src" semgrep/semgrep \
     semgrep scan --config p/default --error --metrics=off \
     --baseline-commit "$(git merge-base HEAD origin/main)"
```

   Usa un clon, no tu árbol de trabajo: el modo baseline saca la base y restaura los archivos, lo
   que cambia su mtime (y, sin `--user`, los deja como de root). Docker instalado como snap no puede
   montar `/tmp`.
6. PR `dev` → `main` con **merge commit, no squash**: así `dev` queda como ancestro de `main` y el
   siguiente release no arrastra historia reescrita. Tras el merge, `dev` queda por detrás del merge
   commit: avánzalo a `main` (fast-forward) para que ambas ramas coincidan.
7. Tag `vX.Y.Z` — **automático desde 0.8.6**. `release-tag.yml` se dispara cuando
   `packages/cli/package.json` cambia en `main`, y crea y pushea el tag anotado sobre el HEAD de
   ese push (el merge commit del paso 6, que contiene el commit `chore(release)`) si no existe ya.
   Es idempotente, así que re-correrlo no hace nada.

   Está automatizado porque el paso se saltó en **0.8.4 y en 0.8.5**, y el segundo fue
   *después* de escribir aquí el comando exacto. El daño es diferido y silencioso:
   `check-asset-commands.mjs` compara contra el tag más nuevo, así que un release sin tag
   lo deja validando contra el anterior — sigue diciendo "existe en v0.8.3" para un parque
   que ya va en 0.8.4, y no falla nada.

   Si hace falta a mano: `git tag -a vX.Y.Z <HEAD de main tras el paso 6> && git push origin vX.Y.Z`.
   Los tags de releases anteriores al flujo `dev` → `main` apuntan al commit `chore(release)` directo,
   como `v0.8.2` → `285fa51` y `v0.8.3` → `6f32a00`.
8. En `main`, tras el merge, publica desde los artefactos del run de `rust-release.yml` del commit
   del release (`navori-<platform>`, `navori-legacy`, `npm-packages`), no desde `packages/cli`
   (antes `npm login`). Cada paquete sale con `--tag next`, así que `npm i -g navori` no recibe nada
   a medias; `latest` se mueve solo al final, en este orden:
   1. `node scripts/js/dist-assemble.mjs check-pin` imprime `packaging/legacy.json is complete`.
   2. `navori-legacy`: reconstrúyelo con
      `node scripts/js/dist-assemble.mjs legacy --from-pin --out <dir>` (falla si la integrity no es
      la del pin) y publícalo. `npm view navori-legacy@X.Y.Z dist.integrity` debe ser igual a la
      `integrity` del pin.
   3. Los cuatro paquetes de plataforma (`navori-darwin-arm64`, `navori-darwin-x64`,
      `navori-linux-arm64`, `navori-linux-x64`) desde `npm-packages/`.
   4. `npm view <paquete>@X.Y.Z version` para esos cinco. Si falta alguno, no se publica `navori`.
   5. `navori`: `dist-assemble.mjs --out <dir> --pack` con un `--binary <platform>=<path>` por
      plataforma baja `navori-legacy` de npm y lo verifica contra el pin; publica el tarball.
   6. Prueba de humo en un directorio temporal: `npm i navori@next`; `npx navori --version` imprime
      `X.Y.Z`, `npx navori doctor --json` responde con el binario nativo y
      `scripts/js/dist-legacy-smoke.mjs` pasa con el binario instalado y el tarball del legacy
      bajado del registro.
   7. `npm dist-tag add <paquete>@X.Y.Z latest` en el mismo orden (legacy, paquetes de plataforma,
      `navori` al final) y después `npm view navori version`.

   Nunca `npm unpublish`. Si algo falla antes del paso 7, se corrige y se publica el siguiente patch.
   Después del paso 7, `npm dist-tag add navori@<anterior> latest` devuelve a los usuarios a la
   versión anterior y `npm deprecate` marca la rota. npm no permite republicar una versión: `navori`
   fija la versión exacta de sus paquetes de plataforma y del legacy, así que uno roto obliga a
   publicar la siguiente versión de todo el conjunto.

   `packaging/legacy.json` fija el CLI de TypeScript congelado (`navori-legacy`) que el paquete corre
   en plataformas sin binario. Se construye con
   `dist-assemble.mjs legacy ... --write-pin` antes del corte y se publica primero en el paso 8; el
   ensamblado verifica su `integrity`. Se cambia solo con una decisión explícita.

El footer del website imprime la versión importando el `package.json` del CLI
(`apps/website/src/components/Footer.astro`), y `deploy-website.yml` vigila ese archivo en
su filtro de `paths`, así que el bump del paso 2 redespliega el sitio. **Si el sitio muestra
una versión vieja, ese filtro es el primer sospechoso**: hasta 0.8.4 no incluía el manifest
del CLI y el sitio se quedó dos releases atrás, mostrando `v0.8.2` con `0.8.4` ya en npm.

## Créditos e inspiración

navori no nació en el vacío. Estos son los proyectos de los que tomó ideas — el mérito de cada uno es de quien lo construyó:

| Proyecto | Qué aportó como referencia |
|---|---|
| [gentle-ai](https://github.com/Gentleman-Programming/gentle-ai) | El proyecto más cercano a navori: configurador de ecosistema con SDD, memoria persistente y routing orgánico por complejidad de tarea |
| [gstack](https://github.com/garrytan/gstack) | Skills encadenadas por rol que se alimentan entre sí; auto-detección de host con un config por host; cross-model review |
| [harness-sdd](https://github.com/betta-tech/harness-sdd) | Notación EARS, trazabilidad obligatoria requisito↔test y el filesystem como máquina de estados de la spec |
| [ejemplo-harness-subagentes](https://github.com/betta-tech/ejemplo-harness-subagentes) | El patrón Leader/Implementer/Reviewer y el anti-teléfono-descompuesto: estado en disco, por chat solo referencias |
| [superpowers](https://github.com/obra/superpowers) | Subagent-driven development: agente fresco por tarea y specs "para un junior entusiasta" |
| [ponytail](https://github.com/DietrichGebert/ponytail) | La escalera de decisión anti-over-engineering — "flojo en la solución, nunca en la lectura" |
| [codegraph](https://github.com/colbymchenry/codegraph) | Contexto quirúrgico vía grafo pre-indexado en vez de loops de grep/read. Disponible como opt-in con `navori add codegraph`; no se habilita por defecto con `init --full`. Plugin activo de navori; se retiró brevemente el 2026-09-15 y se reintrodujo el 2026-09-16 (#838) junto con `tgrep` — acta en [`docs/research/tgrep-como-funcionaba.md`](./docs/research/tgrep-como-funcionaba.md) |
| [graphify](https://github.com/Graphify-Labs/graphify) | Knowledge graph determinista (código + docs) commiteado al repo, como los managed assets |
| [caveman](https://github.com/JuliusBrussee/caveman) | Eficiencia de tokens como skill transversal: disciplina de brevedad sin perder exactitud técnica |
| [Goose](https://goose-docs.ai/) | Recipes portables en YAML para compartir workflows en equipo y CI/CD |
| [Pi](https://pi.dev/) | "Primitivas, no features": skills on-demand y extensibilidad sobre workflows horneados |

→ Notas por proyecto, con datos verificados y sus matices, en [`docs/inspiration.md`](./docs/inspiration.md).

## Licencia

[MIT](./LICENSE)
