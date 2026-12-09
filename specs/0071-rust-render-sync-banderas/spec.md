# Banderas de `render` y render de Pi nativo (0.13.x, rebanada 5)

## Resultado

Quien mantiene uno o varios repos con navori corre `render` con `--all`, `--prune` o `--verbose`, y el binario `navori-rust` los resuelve sin Node. El render de Pi deja de delegar cuando hay `project.localSkills`, y valida su extensión sin Node. Lo que cada bandera escribe, borra y reporta es lo del TS. Los monorepos con workspaces siguen en el TS hasta la rebanada 0076.

## Guion de aceptación

Entorno: macOS y Linux, binario `navori-rust` de la rama, `PATH` sin `node` ni el CLI de TypeScript, `HOME` aislado y absoluto. Registro global con cinco repos de rutas ASCII: uno borrado del disco, uno sin `navori.config.json`, uno con el árbol sucio, uno con marcadores de conflicto de git, uno con marcadores de una versión más nueva y uno cuyo nombre en el registro difiere del de su config. Aparte: un monorepo con dos workspaces fuera del registro y un repo limpio con los engines `claude` y `pi` y `project.localSkills` no vacío.

1. `navori render --all` y `navori render --all --json`. **Esperado:** la vista previa del TS por repo; nada se escribe.
2. `navori render --all --apply`. **Esperado:** renderiza los repos válidos; en el de marcadores más nuevos conserva esos bloques y los informa como retrocesos evitados; corrige el nombre del repo desfasado en el registro; marca como error el borrado, el que no tiene config y el de marcadores de conflicto, y sale con 1; registro y árboles iguales al TS.
3. `navori render --all --prune`. **Esperado:** quita del registro, como el TS, la entrada sin `navori.config.json`, también sin `--apply`; el registro queda ordenado y con el formato del TS.
4. `navori render --all --verbose`. **Esperado:** cada bloque gestionado que cambiaría, por repo, como el TS.
5. En un repo con salidas huérfanas, un archivo mixto, un directorio huérfano enlazado simbólicamente, un `.gitignore` anidado y un script de plugin retirado, `navori render --prune --apply`. **Esperado:** el mismo recorte, respaldo, purga de respaldos viejos y borrado de directorios vacíos que el TS; el texto del usuario, `.gitignore`, los retirados conservados y el destino del enlace quedan intactos.
6. Registrar el monorepo y correr `navori render --all --apply`. **Esperado:** el error de delegación del binario antes de cualquier salida; ningún repo cambia y el registro queda igual.
7. `navori render --all --apply` con un registro vacío. **Esperado:** el aviso del TS y exit 0.
8. `navori render --apply` en el repo con Pi. **Esperado:** render de Pi nativo, igual al TS, sin delegar.
9. `navori render --json` con `progress/` en tres estados: ignorado, rastreado y sin ignorar. **Esperado:** en cada estado, la misma lista de archivos que el TS.

## Reglas aplicables

- R1 — Con la misma config y el mismo árbol, el plan, las escrituras, los borrados, el reporte y el código de salida son los del TS, salvo las desviaciones declaradas en R5d y R6.
- R2 — `--prune` tiene las dos semánticas del TS. Con `--all`, quita entradas sin config aun sin `--apply`, y no poda dentro de cada repo. En un solo repo con `--apply`, recorta y poda solo las salidas que navori posee, con el respaldo, las exclusiones y la purga del TS, sin seguir enlaces para borrar.
- R3 — `--all` sigue cuando un repo falla, lo informa por repo y sale con 1, como el TS.
- R4 — `--verbose` solo cambia la salida con `--all`.
- R5 — La protección contra retroceso de marcadores rige igual en cada repo de `--all`.
- R5b — Antes de cualquier salida o efecto, `--all` lee y planifica en vista previa cada repo del registro, y delega la corrida entera si alguno tiene workspaces habilitados, una config que el nativo no reproduce o un plan que delega. Los repos borrados o sin config son filas, no delegación.
- R5c — El registro global se escribe como el TS: con su bloqueo, ordenado y con su formato. Eso incluye la corrección del nombre de un repo durante `--apply`. Con una ruta que el nativo no ordena igual que el TS (no ASCII), delega antes de escribir.
- R5d — En `--all`, un repo con marcadores de conflicto de git es una fila de error, como ya lo rechaza el render nativo de un repo (#1660); el TS fijado lo renderizaba. Desviación deliberada.
- R6 — El render de Pi no delega por `project.localSkills`, y juzga como propia una extensión por el hash del contenido que navori genera, sin ejecutar Node (decisión de Ulises, 24 nov). Es una desviación deliberada de R1: un contenido con hash correcto cuyo TypeScript no parsea se escribe en el nativo y aborta en el TS. La CI parsea la extensión generada con sus entradas reales (plugins MCP, permisos y reglas de archivos), y el oráculo de propiedad de Pi registra la desviación.
- R7 — #1838 quedó resuelto en #1851; el paso 9 queda como prueba diferencial de regresión.
- R8 — Las banderas salen de la delegación transitoria, y `cutover:check` lo refleja.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Registro vacío con `--all`: el aviso del TS. |
| Error | Repo borrado, sin config o con un render que falla: su fila de error, y exit 1. Marcadores más nuevos: no es error; los bloques se conservan y se informan. |
| Sin conexión | n/a: estas banderas no usan la red. |
| Sin permiso | Repo sin escritura: su fila de error, y sigue con los demás. Salida gestionada que es un enlace simbólico: el trato del TS, sin seguirlo para borrar. |

## Entorno y datos

- Depende de 0067, ya cerrada.
- TS: `render.ts:2365-2425` (`--all`), `:1079-1146` (`--prune`), `lib/workspace/registry.ts:157` y `:201`. Nativo: `crates/navori-cli/src/render.rs:186` y `:404-408`, `crates/navori-core/src/render/pi_engine.rs:283-313`, `pi_owned.rs:106`. El paso 8 usa un repo limpio para no tocar las causas de Pi que siguen delegando. Ningún plugin empaquetado declara hooks, así que esa delegación queda, fijada por una prueba.
- Recorte y desafíos del 9 dic, aprobados por Ulises: monorepos y `--workspace` pasan a 0076.
- Área crítica: escrituras y borrados del render en el repo del usuario y en el registro global.

## Fuera de alcance

- El comando `registry`: sigue en TS (#1503).
- Monorepos con workspaces, `render --workspace` y `sync --workspace`: rebanada 0076.
- Plugins con hooks en Pi y las demás causas de delegación de Pi; rutas de registro no ASCII.

## Tareas

1. `render --all` hace la pasada previa de R5b y recorre el registro como el TS, con `--verbose`.
2. El registro se escribe como el TS: poda de `--all --prune` y corrección de nombres.
3. `render --prune --apply` en un repo recorta, respalda y poda como el TS.
4. El render de Pi no delega por `localSkills`.
5. La extensión de Pi se valida por hash sin Node; la CI la parsea y el oráculo registra la desviación.
6. La prueba diferencial de `progress/` cubre los tres estados del paso 9.
7. Las banderas salen de la delegación transitoria; el oráculo cubre cada una.
8. El guion pasa sobre el binario construido.
