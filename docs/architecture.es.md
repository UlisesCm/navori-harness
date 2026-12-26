> [English](architecture.md) | [Español](architecture.es.md) | [简体中文](architecture.zh-CN.md)

# Arquitectura de navori — cómo funciona (v0.13.0)

> Diagramas navegables: en GitHub, **haz clic en los nodos** para saltar al
> archivo fuente. navori reconstruye los recursos del engine seleccionado de forma
> idempotente desde una única fuente de verdad (`navori.config.json`), sin
> pisar tu trabajo manual.

## Ejecución del CLI (0.13): binario de Rust y TypeScript congelado

- **El CLI es `navori-rust`** ([crates/navori-cli](../crates/navori-cli)), publicado como el
  paquete `navori` de npm. Su postinstall pone el binario de la plataforma (`navori-<os>-<cpu>`; en Windows, `@buleex/navori-win32-<cpu>`) en
  lugar de los bins `navori`, `navori-native-hook` y `navori-rust` cuando responde `--version` con la
  versión del paquete ([packaging/npm/lib/install.js](../packaging/npm/lib/install.js)); si no, se
  quedan los bins JS y lo lanzan con Node.
- **El CLI de TypeScript congelado** (su commit fijado en
  [packaging/legacy.json](../packaging/legacy.json)) ya no se publica: es la referencia del oráculo
  y sostiene las suites de artefacto. Ningún comando se le delega: `PERMANENT_DELEGATION`
  y `TRANSITIONAL_DELEGATION` de [scripts/js/rust-areas.mjs](../scripts/js/rust-areas.mjs) están
  vacíos. Los comandos retirados por el port los responde
  [crates/navori-cli/src/retired.rs](../crates/navori-cli/src/retired.rs), y sus casos de oráculo están en
  `retiredOracleCases` de [scripts/js/test-preservation.config.json](../scripts/js/test-preservation.config.json).
  `NAVORI_TS_CLI` se ignora sin aviso.
- **Los casos no modelados se detienen.** Un caso que el binario no modela sale con 69 y un mensaje que nombra
  el comando y su causa, y dice `Nothing was written`. Sale con 72 cuando pudo haber escrito algo. `WROTE` lo
  activa solo `navori_core::fs_write`, y únicamente cuando se escribe algo duradero: un directorio que ya existe
  o el lock transitorio del registro no cuentan. Las divergencias declaradas que salen con 69 y un mensaje
  específico son: los hooks de plugin de codex; un script de plugin de codex que navori no posee; un
  `~/.codex/config.toml` inválido en `doctor`/`status`; y una clave `__proto__` en `navori.config.json`. El orden
  de título y workspace usa una aproximación ICU-root (divergencia `scan-locale-collation`).
- **`doctor --json` es nativo.** Nunca delega en el CLI de TypeScript. Su informe conserva las 70 claves de primer nivel del `doctor` del TS, en el mismo orden, y la ejecución se decide antes del primer byte, así que nunca imprime un documento parcial. Una negativa imprime un cuerpo JSON y sale con 1: un config inválido (`config-invalid`, sin el arreglo `issues` del TS) y un `CODEX_HOME` relativo en un repo Codex cuyo registro está renderizado (`codex-home-relative`). Un caso que el port no modela sale con 69 y `{"ok":false,"error":"unmodeled","cause":"<id>"}`, donde `<id>` es uno de los `CauseId` en kebab-case de [crates/navori-cli/src/cause.rs](../crates/navori-cli/src/cause.rs) (por ejemplo, un plugin que declara hooks). `masterPlan` siempre es un arreglo vacío: los registros v1 ya no se escanean y una etapa v1 abierta solo recibe la pista de `navori master migrate`. En otro caso el código de salida es 0, 1 (`--strict` con drift) o 2 (no saludable). `provenance` describe el binario en ejecución: `invokedCli`, `resolvedCli` y `entrypointSha256` describen el archivo que respondió, y `host` no trae `node` ni `bun`.
- **Hooks nativos.** Un hook renderizado para una implementación nativa empieza con una cabecera
  firmada, `# navori:native-hook v=1 file=sha256:<script renderizado> impl=sha256:<implementación>`,
  donde `impl` es el hash de las fuentes del hook en
  [crates/navori-hooks/src](../crates/navori-hooks/src). El bloque `navori:native-runtime` que sigue
  corre `navori-rust hook --via-script "$0"` cuando el binario está en el `PATH` y
  `NAVORI_HOOK_IMPL` no es `shell`:
  - la salida 0, 1 o 2 es el veredicto nativo;
  - 3, 126 o 127 (diferido, o sin binario) deja seguir al cuerpo shell de abajo, salvo con
    `NAVORI_HOOK_IMPL=rust`, que falla;
  - cualquier otra salida da el veredicto seguro del hook, así que un hook con compuerta nunca
    permite ante un fallo.

  - **Falla cerrado.** Un caso no modelado o un fallo del hook pregunta solo en Claude Code con los modos de
    permiso `default`, `acceptEdits` y `auto`. En otro caso (`plan`, `bypassPermissions`, `dontAsk`, sin modo o
    en otro engine) bloquea con salida 2; los hooks informativos salen con 1.
  - **Lo que no se puede medir recibe el veredicto del shell.** `guard-destructive` no puede medir su vía de
    datos personales en macOS con locale UTF-8. Una llamada así (por ejemplo, con una URL) corre una vez el
    cuerpo shell con el payload ya leído. Solo cuentan sus salidas 0 y 2, agotar el tiempo bloquea, y
    `NAVORI_HOOK_IMPL=rust` nunca inicia el shell.
  - **Idioma.** Un bash que traduce sus mensajes es elegible. Los diagnósticos nativos siempre salen en inglés.
    Ese equipo recibe también los demás fallos seguros de la forma nativa, que pueden ser más estrictos que el shell.

  Hoy ningún hook está en `shadow`, el modo en que la llamada lleva `--shadow`: decide el cuerpo shell
  y no se registra nada. Por eso un hook sale de `shadow` con evidencia, no con tráfico: casos del corpus
  para los datos del repositorio y una gramática de fuzz propia, idénticos en las dos vías. El journal de sombra en `.navori/state/rust-shadow/` y `tools rust-shadow` ya no
  existen. `crates/ported.json` guarda el modo de cada hook;
  `rust-manifest-check.mjs` valida cada cambio de `shadow` a `active` contra una línea `activate` en
  `crates/ported-history.jsonl`, que es de solo agregar. Las cabeceras y los hashes se regeneran con
  `bun run rust:hooks-sync`.

## 1. Modelo de capas — de dónde sale el contenido

Las 5 capas en cascada (decisión de diseño del proyecto): cada una compone
sobre la anterior. `navori.config.json` es la fuente de verdad checked-in y
materializa la **capa 4 (Project config)**: declara qué preset usar, de qué
workspace heredar y qué **plugins** habilitar. Los plugins son addons opt-in
*dentro* del Project config — no una capa aparte. La capa 5 (Engine adapters)
renderiza los recursos del engine seleccionado. La CLI incluye adapters para Claude Code, Codex, Pi, AGENTS.md, Cursor y Copilot; cada uno tiene sus propios outputs y controles compatibles, así que esta guía de arquitectura no implica paridad funcional. (En monorepos, `monorepo.workspaces[]` aplica un override por app dentro de la capa Project.)

```mermaid
flowchart TD
    CORE["Capa 1 · Core<br/>baseline: agents, skills, managed blocks"]
    PRESET["Capa 2 · Preset (por stack)<br/>nextjs / nestjs / medusa / astro / mantine"]
    WS["Capa 3 · Workspace<br/>defaults compartidos por la org ('workspace init')"]
    PROJ["Capa 4 · Project config<br/>navori.config.json del repo + plugins opt-in"]
    ENGINE["Capa 5 · Engine adapters<br/>Claude Code · Codex · Pi · AGENTS.md · Cursor · Copilot"]
    OUT["Recursos del engine seleccionado"]

    CORE --> PRESET --> WS --> PROJ --> ENGINE --> OUT

    click CORE "../packages/core/core-assets" "Core assets"
    click PRESET "../packages/core/core-assets/presets" "Presets"
    click WS "../crates/navori-cli/src/workspace.rs" "Workspace defaults"
    click PROJ "../crates/navori-core/src/config.rs" "Config schema (serde)"
    click ENGINE "../crates/navori-core/src/render" "Engine adapters"
```

> Los **plugins** (engram / gh / acli / tgrep / codegraph / cognitive) se declaran
> en la capa Project config y el render los aplica junto a core + preset — ver
> el pipeline abajo. [packages/plugins/](../packages/plugins)

### Harness de workspaces en monorepos (`monorepo.workspaceHarness`)

`monorepo.workspaceHarness` (`lib/config/schema.ts`) decide cuánto harness escribe
navori en cada workspace. Es un único valor para todo el monorepo:

| Valor | Qué recibe el workspace |
|---|---|
| `minimal` (default) | Su archivo de contexto más las skills que la raíz no tiene ya. Una skill del workspace idéntica a la de la raíz (comparación normalizada, sin deriva de frontmatter) no se duplica. |
| `full` | Todo, como antes de recortar. Vuelve al comportamiento previo byte a byte. |
| `root` | Solo su archivo de contexto (`CLAUDE.md`, y `AGENTS.md` bajo Codex). La raíz escribe además las skills de librería y de preset que declaran los workspaces. |

`root` es para equipos que siempre abren la sesión en la raíz del repo. La decisión
(`engines/shared/workspace-engine-decision.ts`) se toma una sola vez antes de escribir y
la comparten `render`, `sync` y `doctor`, así que preview, apply y diagnóstico parten del
mismo plan. En Claude, `sync` no borra (`prune: false`): solo `render` poda. El destino raíz de Codex en `sync` conserva la poda de huérfanos por marcador que Codex ya tenía. Lo que el recorte borra queda
respaldado (`navori backup`).

`navori doctor` y el diagnóstico de harness obsoleto (`crates/navori-core/src/diagnose/doctor_assets.rs`)
tratan `minimal` y `root` como harness recortado: no reportan como faltante lo que el
modo omite y sí reportan restos generados por navori que el modo ya no escribe. Bajo
`full`, `doctor` agrega una nota informativa: hooks, agentes, settings y `.mcp.json` del
workspace no se usan si la sesión arranca en la raíz; no cambia el veredicto de salud.

Advertencias operativas al usar `root`:

- **Actualizá navori antes de ponerlo.** Un navori anterior rechaza `"root"` y con él todo
  el config (el enum es estricto a propósito: un fallback silencioso a `minimal` recrearía
  skills en cada workspace). Actualizá a todo el equipo, a CI y al CLI global que usan los
  agentes antes de editar el config.
- **Directorios `<slug>-<id>` huérfanos en la raíz.** Si renombrás o quitás un workspace,
  los directorios `<slug>-<id>` que la raíz escribió para él no se detectan ni se borran:
  la poda parte del config actual y no escanea directorios. Borralos a mano.

## 2. Pipeline de render — `navori render [--apply]`

`render` es **preview por default** (no toca disco); `--apply` escribe. La
escritura es atómica y con backup previo. `NAVORI_BENCH=1` instrumenta los
tiempos por step.

```mermaid
flowchart TD
    CMD["navori render"]
    READ["readConfig + serde validate<br/>(single-pass)"]
    ENG["renderClaudeEngine()"]
    P1["computeRenderPlan()<br/>CLAUDE.md (core+preset+plugins)"]
    P2["planSettings()<br/>.claude/settings.json"]
    P3["planManagedFile()<br/>agents · skills · quality-gate hook"]
    P4["plugin scripts + sub-block injects<br/>.claude/scripts/, engram→orchestrator.md"]
    GATE{"--apply?"}
    PREVIEW["PREVIEW<br/>muestra el plan, no escribe"]
    WRITE["backup → writeFileAtomic (fsync)<br/>por output pendiente"]

    CMD --> READ --> ENG
    ENG --> P1
    ENG --> P2
    ENG --> P3
    ENG --> P4
    P1 --> GATE
    P2 --> GATE
    P3 --> GATE
    P4 --> GATE
    GATE -- "default" --> PREVIEW
    GATE -- "--apply" --> WRITE

    click CMD "../crates/navori-core/src/render/command.rs" "render command"
    click READ "../crates/navori-core/src/config.rs" "readConfig"
    click ENG "../crates/navori-core/src/render/claude.rs" "Claude engine"
    click P1 "../crates/navori-core/src/render/plan.rs" "computeRenderPlan"
    click P2 "../crates/navori-core/src/render/claude_settings.rs" "buildClaudeSettings"
    click P3 "../crates/navori-core/src/render/managed_file.rs" "renderManagedFile"
    click WRITE "../crates/navori-core/src/atomic.rs" "writeFileAtomic"
```

## 3. Lifecycle de comandos — cómo lo usás

```mermaid
flowchart LR
    INIT["navori init<br/>detecta stack/preset/plugins"]
    EDIT["editás config<br/>add / configure / scan"]
    RENDER["navori render --apply<br/>escribe outputs"]
    WORK["trabajás en el repo"]
    SYNC["navori sync --interactive<br/>resuelve drift por bloque"]
    INSPECT["doctor · status<br/>inspección"]

    INIT --> EDIT --> RENDER --> WORK
    WORK -- "bundle avanza /<br/>editaste a mano = drift" --> SYNC
    SYNC --> WORK
    WORK -.-> INSPECT
    INSPECT -.-> EDIT

    click INIT "../crates/navori-cli/src/init.rs" "init"
    click EDIT "../crates/navori-cli/src/add.rs" "add / configure"
    click RENDER "../crates/navori-core/src/render/command.rs" "render"
    click SYNC "../crates/navori-core/src/sync.rs" "sync"
    click INSPECT "../crates/navori-cli/src/status.rs" "status / doctor"
```

## 4. Plan maestro — un PLAN.md de slices (v2)

El plan maestro (v2) es una página, `specs/_plan/PLAN.md`: una tabla de slices S<n> (actor -> resultado) más decisiones D<n>. `navori master init` la crea y enciende `harness.masterPlan`; el plan es prosa Markdown, validada por estructura.

Un slice se construye en una rama `slice/S<n>-…` o se marca `[S<n>]` en el título del PR. `navori master check --incoming <ref> --base <rama>` es el gate de WIP de los slices que trae un PR: lee `origin/<base>` (`--base` es obligatorio) y falla cerrado sin fetch o en un clon superficial (en CI, haz checkout con `fetch-depth: 0`). `navori master status` (`--qa`, `--line`, `--json`) deriva el estado del plan y de git, solo lectura.

La aceptación es del usuario: `navori master accept|reject S<n>|D<n> --approved-by user` registra el veredicto en la rama `navori/acceptance` (`reject` exige `--notes`, una tarea abierta). El hook `master-accept-confirm` pide confirmación humana y cubre las escrituras directas a esa rama; un agente no puede aprobarse a sí mismo. El `by: "user"` de un veredicto es texto plano en esa rama, no una firma: la garantía es el hook de confirmación más la protección de `navori/acceptance` en el servidor.

**La v1 se retiró.** `navori master` es nativo y solo v2. Los subcomandos por etapas (`mode`, `ux`, `advance`, `part`, `close`, `delivery-*`, `template`) salen con 1 y apuntan a `navori master migrate`, que imprime el plan v2 desde una etapa v1 abierta (dry-run) o lo escribe con `--write`; los archivos v1 quedan intactos en disco.

### 4.1 Specs en entregas — `navori spec classify` y `check`

`navori spec classify <feature>` decide si una spec sale en una PR o en una PR por entrega, comparando
tareas y LOC estimadas contra `sdd.deliveries` (`splitMinTasks`, `splitMinLoc`, `maxPrsPerSpec`;
defaults 12, 1500 y 4). `navori spec check` valida el `tasks.md`: milestones `M<n>`, criterios,
cobertura de `R<n>` por tareas `T<n>` y entregas verticales `E<n>`. El gate completo corre una vez
por PR; el gate por milestone lo decide `navori receipt gate`.

## 5. El corazón: bloques managed

Todo el modelo gira alrededor de marcadores en los archivos generados. La
regeneración es idempotente y nunca pisa lo que está fuera de los markers.

```text
<!-- navori:managed id="idioma-rol" hash="a1b2c3" version="0.0.1" source="@navori/core" -->
## Idioma y rol
- Código inglés. Chat español neutro.        <- zona MANAGED (navori la regenera)
<!-- /navori:managed id="idioma-rol" -->

## Mis notas del proyecto                      <- zona USUARIO (navori nunca toca)
- lo que escribas acá sobrevive a todo render
```

- **`hash`** → detecta edición manual del bloque (content drift). `sync` lo
  respeta o lo resuelve interactivo (keep-mine / accept-new).
- **`version`** → versión de navori que cambió por última vez el contenido del bloque (o su
  frontmatter), no la que lo renderizó por última vez. Re-renderizar con un CLI más nuevo sobre
  contenido igual deja el archivo byte-idéntico; los bloques sin versión sí se estampan. El hash no
  cambia (sha1 del cuerpo). `$navori.version` en `.claude/settings.json` y `.mcp.json` sigue la
  misma regla.
- **`harnessVersion`** (clave opcional de primer nivel en `navori.config.json`) → última versión de
  navori que aplicó un cambio real. Solo la escribe un `--apply` de `render`/`sync`/`adopt` que
  escribió o borró algo; nunca baja, y se omite con un aviso si el archivo no está en el JSON
  canónico que navori escribe.
- **Anti-rollback (#79)** → piso por bloque = max(`version` del marker, `harnessVersion`). Un CLI
  más viejo omite (`downgrade-skipped`) los bloques y JSON que degradaría; `render --force` solo
  lo anula en `settings.json`/`.mcp.json`. No se rechaza el apply completo. Brecha aceptada: un
  asset que va A→B→A solo queda protegido si el CLI nuevo aplicó algún otro cambio real.
- **Fuera de los markers** → tuyo, intocable. Ese es el moat: regeneración
  idempotente sin destruir tu trabajo. Ver [markers.rs](../crates/navori-core/src/markers.rs).

### Resolución de archivos completos en `sync`

Un archivo managed completo (agente, skill, hook, script de plugin, `AGENTS.md`…) editado a mano
es resoluble solo si conserva el marcador navori de su id. El engine adjunta entonces
`SkippedFile.resolution` (`absPath`, `basis`, `content`, `chmodExec?`), calculado únicamente tras
`user-modified-skipped` —después del anti-rollback, así que un `downgrade-skipped` nunca la lleva—
y solo para un destino regular que no sea symlink. No se adjunta a archivos sin marcador, skips de
sub-bloque o settings, ni en Pi; tampoco cuando el render forzado iguala al archivo o falla. La
presencia del campo es el único criterio de «resoluble» y ningún JSON de salida incluye el
contenido.

- **`sync --interactive`** (o la opción «resolver uno por uno», ofrecida si hay conflictos de
  bloque o de archivo resoluble) muestra el diff por archivo y pregunta keep/accept. Todas las
  respuestas se recogen antes de escribir; cancelar no escribe nada.
- **Escritura**: los aceptados se escriben con `commitWrites` y backup `<target>:sync` antes del
  apply normal. Justo antes de cada escritura se re-verifica que el archivo siga siendo regular e
  igual al `basis` mostrado (TOCTOU); si no, se descarta con aviso y los demás continúan. Si una
  escritura falla, los anteriores quedan escritos (con sus backups impresos), los posteriores no se
  intentan, sale con exit 1 y repetir el comando es idempotente.
- **`--accept-new-files`** acepta todo archivo resoluble sin preguntar. Solo escribe con `--apply`
  o `--yes` (si no, preview); combina con `--accept-new`, y se rechaza con `--keep-mine`
  (`bulk-flags-conflict`) e `--interactive` (`bulk-flags-interactive`). `--yes` sigue saliendo con
  1 si quedan conflictos de bloque de CLAUDE.md sin responder; `--accept-new` solo nunca toca
  archivos completos (semántica CI intacta, #523).
- **`sync --json`** añade `acceptNewFiles` y, por conflicto, `resolvable` (`bulk` | `none`), nunca
  `basis` ni contenido. Reporta el estado posterior a resolver: los archivos resueltos salen de
  `conflicts[]` y `targets[].skipped`, y entran en `written`/`backups`.
- **`resolution`** y **`markerlessResolution`**: un archivo que conserva su marcador completo lleva
  `resolution` (resoluble en bulk). Uno sin ningún texto `navori:managed` (scripts de plugin que
  #1242 no adopta, assets `foreign`) lleva `markerlessResolution`: reemplazo de archivo completo,
  solo en `--interactive`, con render fresco (`existingContent` null, #637), aviso neutral, default
  «conservar» y backup en `~/.navori/backups` (30 días; `navori backup restore`). Los flags bulk
  (`--accept-new-files`, `--yes`, `--json`, `--dry-run`) nunca lo leen: `resolvable` sigue en `none`
  y la forma del JSON no cambia; sin respuesta interactiva se avisa con
  `sync.markerlessFilesInteractiveOnly`. Un marcador parcial o una mención de `navori:managed` en un
  comentario no lleva ninguna de las dos: salida manual, mover aparte y `navori render --apply`.

Ver [sync.rs](../crates/navori-core/src/sync.rs) y
[commit.rs](../crates/navori-core/src/commit.rs).

## 6. Modos de permiso de Claude Code — tabla de referencia

Referencia de lookup (no una orden always-on): el bloque managed
`operaciones-seguras` solo enlaza aquí. El modo lo fija el host, no el agente.
Doc oficial: https://code.claude.com/docs/en/permission-modes

| Mode | Runs without asking | What it changes for you |
|---|---|---|
| `default` | reads only | every edit and every command prompts: batch them and explain before asking |
| `acceptEdits` | reads, edits, common FS commands | edit freely; the shell still prompts outside the read-only set |
| `plan` | reads, plus classifier-approved commands | **you do not write**: the architectural pass, `auditor` and an SDD spec ARE this mode's work; leave the mode to execute |
| `auto` | everything, classifier-reviewed | every shell command pays a classifier round-trip; reads, in-workspace edits and `allow`-covered MCP calls don't, so `cmd1 && cmd2` in one call beats two |
| `dontAsk` | only what is pre-approved | `Edit`/`Write` are NOT in navori's `allow` and the mode denies `AskUserQuestion` outright: the implement/review cycle cannot run. The one mode navori does not support today — use `default`, `acceptEdits`, `plan` or `auto` |
| `bypassPermissions` | everything | prompts are skipped and `allow` rules stop having any effect — but `deny` rules still block, in this mode as in every other, and so does the hook (`exit 2` blocks in any mode). Isolated environments only |

### 6.1 Bloqueos de hooks — clasificación hard / ask / advisory

Cada script managed con `exit 2` declara su clasificación en el header
`# Blocking classification (#1117):` (lo exige `hook-claims-vs-scripts.test.ts`).

| Clase | Significa | Hooks |
|---|---|---|
| `hard` | hay veredicto o una contención: no hay nada que aprobar | `guard-destructive` (límites, `--no-verify`, force-push a base, `rm` sobre root/home/sistema, reescritura de archivos managed, descarte de árbol completo con trabajo sin commitear: `git reset --hard`, `git checkout -f` / `git checkout .`, `git restore` de rutas sin `--staged`, `git clean -f`, el carril de egreso de PII: una petición Bash a un host externo que lleva el email de git o una entrada de `NAVORI_PERSONAL_IDS`), `plan-gate` con plan denegado, `quality-gate-pre-commit` con cwd inválido o gate en rojo, `role-guard`, `implementer-no-markdown`, `subagent-no-background`, `engram-write-guard`, `pii-egress-guard` (WebFetch/WebSearch, solo Claude) |
| `ask` | no hay veredicto (falta la herramienta): decide el humano en la UI | `plan-gate` con `navori` ausente o sin subcomando `plan`; `quality-gate-pre-commit` con runner ausente |
| `advisory` | `PostToolUse`: el `exit 2` solo llega al modelo | `managed-drift-watch` |

Los mensajes de bloqueo son accionables: cuando existe una salida segura, la línea `route:` la nombra
(por ejemplo, un directorio literal con `git -C <dir>` o partir el comando). Los bloqueos sin salida
(`rm` sobre root o home, fork bomb, dispositivos de bloque) no la dan.

`ask` solo se emite si `navori_can_ask` ([gate-ask.sh](../packages/core/core-assets/hooks/_partials/gate-ask.sh))
lo permite: script no-Codex, `jq`, payload `PreToolUse` y `permission_mode` en
`default`, `acceptEdits` o `auto`. `plan` queda fuera (puede correr con prompts
desactivados); vacío, ausente o desconocido también. Fuera de la allowlist el gate
bloquea con `exit 2`, así que un `ask` nunca se vuelve un allow silencioso. Codex ignora
`permissionDecision`: ahí es siempre `exit 2`. Los hooks de confirmación (`master-accept`,
`comment-draft`, etc.) conservan su `ask` en todo modo: su respaldo es permitir.

Contrato del host para un `ask` de hook (docs de Claude Code):

| Modo | `ask` de hook | `exit 2` | Regla `ask` de settings |
|---|---|---|---|
| `default`, `acceptEdits`, `plan` | pregunta | bloquea | pregunta |
| `auto` | fuerza el prompt | bloquea | pregunta |
| `dontAsk` | se niega solo | bloquea | se niega |
| `bypassPermissions` | no documentado | bloquea | pregunta |
| `-p` | se niega | bloquea | se niega salvo host de permisos |

`guard-destructive` no pregunta. Para `rm` sobre una variable bloquea y su mensaje
indica la forma literal `rm -rf <ruta absoluta>`, que la regla `ask` de
`settings-base.json` convierte en confirmación nativa. Residual: esa regla solo
casa las grafías literales; cualquier otra forma sigue bloqueada.

Egreso de PII (#1445). La regla "nunca enviar datos personales del usuario a un servicio externo" tiene dos sedes, porque la spec 0039 R28 prohíbe un segundo hook en la ruta de Bash: un carril dentro de `guard-destructive` para Bash (todos los motores) y `pii-egress-guard` para WebFetch/WebSearch (solo Claude; Codex no tiene hook sobre su búsqueda web alojada y Pi no tiene esa herramienta). Los identificadores son el `user.email` de git y `NAVORI_PERSONAL_IDS`, separado por comas (las entradas de menos de 4 caracteres se ignoran); si no se resuelve ningún identificador, no hace nada. `NAVORI_PERSONAL_IDS`: lista separada por comas de identificadores personales adicionales (un nombre completo, un handle) que la regla de egreso de PII debe mantener fuera de las solicitudes a hosts externos, además del `user.email` de git, que siempre se lee. Las entradas de menos de 4 caracteres se ignoran. Defínela en la shell que inicia el agente. Claude Code no pasa el email de la sesión a los hooks, así que el usuario debe definir `NAVORI_PERSONAL_IDS` para cubrirlo; el `user.email` de git se lee automáticamente. Una "solicitud de red a un host externo" es un segmento de shell activo que ejecuta curl, wget, http/https/xh/xhs o un fetch en línea de node/bun/deno/python hacia un host que no es localhost, loopback ni un rango privado (10/8, 172.16/12, 192.168/16). La coincidencia es un literal sin distinguir mayúsculas más las formas codificadas en URL. El deny nunca muestra el comando ni el identificador: nombra la regla y la fuente y sugiere `navori-agent/1.0`. Contrato de fallo: antes de que el filtro barato coincida, cualquier error permite; después de que coincida, cualquier error deniega ("no se pudo verificar"), y el carril corre en un subshell para que nunca pueda desactivar las demás reglas del guard. Falsos negativos documentados: git (push, commit --author), gh, ssh, scp, rsync, herramientas MCP, sh -c, eval, un valor que el hook no puede ver expandido (`$EMAIL`, `--data @file`, `-K cfg`), archivos de script. Una solicitud que legítimamente necesita un email de contacto real la ejecuta el usuario.

### 6.2 Notas de Codex

- **`AGENTS.md` más delgado**: Codex omite el índice de skills (lo lista nativamente), el roster de
  agentes se reduce a una cláusula y `qualityGate.full` aparece una sola vez, en `orquestacion.md`.
- **Sin degradación de modelo con catálogo viejo**: un catálogo escrito por un cliente de Codex
  anterior no baja el modelo ya renderizado. Una `previous` de la misma familia con versión mayor
  que la del catálogo se conserva.
- **Guardia de escrituras de engram en subagentes**: el hook `engram-write-guard` aplica una política
  por rol. `auditor` lee y guarda (`mem_save`); `implementer`, `reviewer` y `scout` solo leen;
  `architect` y `scribe` no acceden; el resto, solo lectura. Un acceso denegado sale con
  `exit 2`. Sin `jq` ni `node` el hook también bloquea, y en repos sin engram es inerte.

### 6.3 Windows (win32)

- **Opt-in y versión mínima.** `win32` debe aparecer en `project.platforms`. `render --apply`, `init` y `sync --apply` salen con 69 antes de escribir nada cuando un host Windows no lo lista, o cuando lo lista y Claude Code falta o es anterior a 2.1.295.
- **Carril de shell.** Los hooks de comando corren con Git Bash (`"shell": "bash"`) y `"onFailure": "block"`, así que un hook que no logra ejecutarse bloquea la llamada.
- **El hook nativo cede (D6).** En Windows la sonda de hechos está apagada, así que el hook nativo cede y decide la guardia de shell `guard-destructive.sh`. El gemelo Rust se prueba en paridad con el shell.
- **Escrituras de rutas con letra de unidad.** `C:\`, `C:/`, `/c/` y `\\?\C:\` se pliegan a una sola forma en el chequeo de destino de copia (en hosts Windows) y en la regla 6b, redirección o `tee` sobre rutas managed (cuando la raíz del proyecto es una ruta con unidad), tanto en shell como en Rust. La regla 6b también reconoce escrituras entrecomilladas con una sola barra invertida.
- **PowerShell y cmd.** La herramienta PowerShell recibe una regla `ask`. `cmd`, `pwsh` y `powershell` invocados desde Bash se preguntan, y se niegan donde un `allow` los correría sin preguntar.
- **Bloque de `.gitattributes`.** Se renderiza solo con win32; las líneas del usuario se conservan. Quitar el bloque cuando se retira win32 aún no está implementado.
- **Límites declarados.**
  - La regla `rm_drive` también bloquea en Unix destinos de `rm` como `a:` o `C:\Windows`, porque el patrón es compartido.
  - Las reglas `rm_root` y `rm_home` no cubren raíces de unidad como `C:/`. Ampliarlas exige cambiar juntas las reglas de shell y de Rust.
  - La rama Rust de la regla 6b no tiene un test de extremo a extremo propio. Su pliegue se prueba contra la línea `sed` viva del hook; el test de extremo a extremo es solo de Unix y necesita `jq`.

## 7. Retiro de plugins

Un plugin retirado (`RETIRED_PLUGINS`, en [render/plugins.rs](../crates/navori-core/src/render/plugins.rs)) ya no tiene manifiesto, así que nada puede re-renderizar sus scripts para comparar bytes. El veredicto sale del archivo mismo y de quién todavía puede llamarlo. La política vive en [render/retirements.rs](../crates/navori-core/src/render/retirements.rs) y la comparten tres sitios de borrado: el barrido de Claude, el de `.codex/scripts` y `render --prune`. Una ruta se borra solo si `retiredAssetKeepReason` devuelve `null`; si no, se conserva, el render avisa con la razón y `doctor` la reporta.

**Propiedad.** Se evalúa archivo por archivo (un directorio se recorre entero; un symlink en cualquier punto lo conserva). Un archivo es de navori si cumple una de tres:

- marcador managed íntegro (hash verificado, no sellado por un navori más nuevo) y nada fuera del bloque managed;
- sin marcador, pero contenido byte a byte igual al render previo a #637 (huella legacy, en [render/plugin_scripts.rs](../crates/navori-core/src/render/plugin_scripts.rs));
- sin marcador, y la entrada del registro declara `deleteForeign` (restos anteriores a los marcadores de script, que no están en la tabla de huellas).

Un marcador íntegro con contenido fuera del bloque se conserva como `modified`.

**Referencias.** Un archivo de navori aún se conserva si algo puede llamarlo:

- `native-hook-declared`: `plugins.<id>.nativeHook: true`; el usuario lo cableó a mano, posiblemente por una ruta que ningún escaneo sigue.
- `settings-referenced`: un config con hooks que este render no reescribió (`settings.json` o `config.toml` omitido, o `.claude/settings.local.json`) nombra el script.
- `hook-referenced`: una fuente de hooks nombra el script.

El resto de razones de conservación (`foreign`, `newer`, `modified`, `ephemeral`, `symlink`) está en `KeepReason` de [render/removable.rs](../crates/navori-core/src/render/removable.rs). La mención se busca por subcadena del nombre base: es conservadora, así que un comentario que nombra el script también lo conserva.

**Fuentes de hooks leídas.** `read_hook_sources`, en [render/hook_sources.rs](../crates/navori-core/src/render/hook_sources.rs), se ejecuta de forma perezosa y una vez por render:

- el directorio de hooks que git resuelve (respeta `core.hooksPath`, sin archivos `.sample`) y `.husky/**`;
- configs de lefthook (`lefthook*` y `.lefthook/`, en la raíz y en `.config/`), `.pre-commit-config.yaml`, `.overcommit.yml`, `package.json`, `Makefile` y `.github/workflows/*.yml|yaml`;
- un salto de delegación: una ruta relativa al repo que nombra una entrada de hook también se lee.

**No se detecta:** dos o más saltos de delegación, rutas construidas en runtime, llamadores fuera del repo (tareas de IDE, otros CI) y `extends` o `remotes` de lefthook.

**Bloques retirados.** Los bloques y sub-bloques managed de plugins retirados se quitan de `CLAUDE.md` y de los archivos de skills, con guarda (#1273): un bloque editado a mano queda con estado `retired-kept`, y uno sellado por un navori más nuevo queda con `downgrade-skipped`. Ninguno cuenta como conflicto.

**`doctor`.** `scanRetiredPluginLeftovers`, en [diagnose/health.rs](../crates/navori-core/src/diagnose/health.rs), reporta los ids retirados que el config aún declara, los scripts retirados en disco con su razón de conservación (o sin razón si el próximo `render --apply` los borra), los bloques retirados presentes y las referencias en fuentes de hooks, marcando `scriptMissing` cuando el script ya no existe. Son solo avisos: no entran en `computeHealthVerdict`, así que no cambian `ok`, el exit 2 ni `--strict`.

## Archivos clave

| Pieza | Archivo |
|---|---|
| Config + schema (serde) | [config.rs](../crates/navori-core/src/config.rs) |
| Plan de render (CLAUDE.md) | [render/plan.rs](../crates/navori-core/src/render/plan.rs) |
| Markers managed (inject/diff/hash) | [markers.rs](../crates/navori-core/src/markers.rs) |
| Engine Claude | [render/claude.rs](../crates/navori-core/src/render/claude.rs) |
| Settings deep-merge | [render/claude_settings.rs](../crates/navori-core/src/render/claude_settings.rs) |
| Render de agents/skills/hooks | [render/managed_file.rs](../crates/navori-core/src/render/managed_file.rs) |
| Presets / Plugins | [render/presets.rs](../crates/navori-core/src/render/presets.rs) · [render/plugins.rs](../crates/navori-core/src/render/plugins.rs) |
| Health-check (doctor/status) | [diagnose/health.rs](../crates/navori-core/src/diagnose/health.rs) |
| Detección de stack | [diagnose/detect.rs](../crates/navori-core/src/diagnose/detect.rs) |
| Comandos | [navori-cli/src/](../crates/navori-cli/src) |
| Assets bundleados | [core-assets/](../packages/core/core-assets) · [plugins/](../packages/plugins) |

> El plan de release que produjo v0.2 está en
> [specs/0003-v0.2-quality-velocity-tokens/design.md](../specs/0003-v0.2-quality-velocity-tokens/design.md).
