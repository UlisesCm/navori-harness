# Render de monorepos nativo en Rust (0.13.2)

## Resultado

Quien mantiene un monorepo con `monorepo.workspaces` corre `navori render`, `navori sync` y sus formas con `--workspace <nombre>`, y el binario `navori-rust` renderiza la raíz y cada workspace sin Node, con cualquier `monorepo.workspaceHarness` (`minimal`, `full` o `root`), con la config efectiva de cada workspace y los engines de la raíz. Lo que se escribe, se poda y se reporta es lo del TS. `render --all` deja de delegar por tener monorepos en el registro.

Dos entregas: E1 cubre `minimal` (el valor por omisión) y `full`, `render --workspace`, los errores y `render --all` (pasos 1, 2, 4, 6, 7 y 8); E2 cubre `root`, con su recorte y los hoists de Codex, el cambio de `minimal` a `root` y `sync --workspace` (pasos 3 y 5, y el 2 para `root`).

## Guion de aceptación

Entorno: macOS y Linux, binario `navori-rust` de la rama, `PATH` sin `node` ni el CLI de TypeScript, `HOME` aislado y absoluto, idioma `es`. Tres copias de un monorepo con los workspaces `api` y `web`, raíz con los engines `claude`, `codex` y `pi`, `api` con `preset` y `libraries` propios, y `workspaceHarness` en `full`, `minimal` y `root`, una por copia. En el registro: las tres copias, un repo sin workspaces y una cuarta copia borrada del disco. "Igual al TS" se comprueba con el oráculo: stdout byte a byte y hash por archivo del árbol, sin los respaldos con fecha.

1. `navori render` en cada copia. **Esperado:** la vista previa del TS, con la raíz, `api` y `web`; nada se escribe.
2. `navori render --apply` en cada copia. **Esperado:** raíz y workspaces iguales al TS, cada workspace con los engines de la raíz; `api` con su preset y sus skills de librerías; con `minimal`, sin las skills que la raíz ya tiene; con `root`, esas skills en la raíz.
3. Cambiar `minimal` a `root` en una copia renderizada y repetir el paso 2. **Esperado:** el recorte del TS en cada workspace, `.claude/settings.json` incluido, con los archivos del usuario intactos.
4. Con la raíz sin skills hoisted, `navori render --workspace api --apply`; luego renderizar la raíz y repetir. **Esperado:** solo `api` cambia, con la poda del TS según lo que la raíz tenga en disco en cada vuelta.
5. `navori sync --workspace web --apply` con un archivo gestionado editado a mano en `web`. **Esperado:** el conflicto del TS, y las skills que `render` habría podado siguen en disco.
6. `navori render --workspace api` en el repo sin workspaces, y `--workspace nada` en una copia. **Esperado:** los errores del TS en español (requiere monorepo; workspace inexistente con la lista de los declarados), exit 1 y nada escrito.
7. Borrar el directorio de `web` y correr `navori render --apply`, `navori sync --apply` y `navori render --workspace web --apply`. **Esperado:** los dos primeros informan `web` como faltante y renderizan el resto; el tercero hace lo que hace el TS con ese directorio.
8. `navori render --all --apply`. **Esperado:** sin delegar; cada copia como en el paso 2, la borrada como fila de error y exit 1.

## Reglas aplicables

- R1 — Con la misma config y el mismo árbol, el plan, las escrituras, los borrados, el reporte y el código de salida son los del TS, en la raíz y en cada workspace.
- R2 — `render --workspace` renderiza solo ese workspace y poda como el TS; `sync --workspace` no poda las skills del workspace. Ninguno renderiza la raíz.
- R3 — Sin render de la raíz, la decisión de skills por workspace sale solo de lo que la raíz tiene en disco.
- R4 — El recorte por `workspaceHarness` reutiliza la poda de salidas propias de 0071 y nunca borra un archivo del usuario.
- R5 — La protección contra retroceso de marcadores rige en la raíz y en cada workspace.
- R6 — Cada workspace se renderiza con su config efectiva (`preset`, `qualityGate`, `libraries`, `extraLibraries`, `libraryMigrations`) y con los engines de la raíz: el esquema no admite `engines` ni `enabled` por workspace. Pi se renderiza por workspace como en el TS, que solo le indica la raíz del repo y si es un workspace; los engines sin adaptador de workspace no se renderizan en él.
- R7 — Con `monorepo.enabled: false`, el repo se renderiza como uno normal y `--workspace` da el error de "requiere monorepo".
- R8 — La delegación por monorepo de `render`, `sync` y `render --all` desaparece y `--workspace` sale de la delegación transitoria; `cutover:check` lo refleja.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | `monorepo.enabled: false` o sin workspaces: el render de un repo normal. |
| Error | `--workspace` sin monorepo o con un nombre inexistente: el error del TS y exit 1. |
| Sin conexión | n/a: el render no usa la red. |
| Sin permiso | Un workspace sin escritura: el error del sistema de archivos, como en el TS. |

## Entorno y datos

- Depende de 0071 (pasada previa de `--all` y poda de salidas propias).
- Hoy el nativo delega todo monorepo con workspaces: `crates/navori-cli/src/render.rs:186`, `crates/navori-cli/src/sync.rs:124` y `crates/navori-core/src/render/pi_engine.rs:7`, sin entrada en `TRANSITIONAL_DELEGATION`.
- Puntos del TS: el filtro en `packages/cli/src/commands/render.ts:804-850` y `sync.ts:537-640`; la config efectiva en `render.ts:841` y `:968`; el recorte en `render.ts:154-260`; las decisiones de skills en `engines/shared/workspace-skills.ts`, `workspace-engine-decision.ts` y `engines/*/workspace-decision.ts`; Pi en `engines/pi/index.ts:341` y `:401`; faltantes en `render.ts` (#70) y `sync.ts` (#230).
- Base nativa a reutilizar: `crates/navori-core/src/workspace/`, `render/owned_paths.rs`, `removable.rs`, `retirements.rs` y `codex_orphans.rs`.
- Desafío del auditor (9 dic) incorporado.
- Área crítica: escrituras y borrados del render en el repo del usuario.

## Fuera de alcance

- Detectar o declarar workspaces: `init` y `refresh` (0068).
- Los comandos `workspace` y `dominio inject` por workspace y los worktrees anidados: siguen como hoy.
- Corregir divergencias del TS (como el paso 7 con `--workspace`): se replican.

## Tareas

1. E1: la raíz y los workspaces con `minimal` y `full` se renderizan y recortan como el TS, con la config efectiva de cada uno.
2. E1: `render --workspace`, sus errores y los workspaces faltantes se comportan como el TS.
3. E1: `render --all` deja de delegar por monorepos.
4. E2: `root` recorta y hace hoist como el TS, con los de Codex.
5. E2: `sync --workspace` y `sync` con faltantes se comportan como el TS.
6. Cada entrega saca de la delegación lo que porta; el oráculo cubre sus valores de `workspaceHarness`.
7. El guion pasa sobre el binario construido.
