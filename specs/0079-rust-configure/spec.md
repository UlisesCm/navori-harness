# `configure` nativo en Rust (0.13.x, rebanada 4)

## Resultado

Quien ya usa navori cambia su config después de `init` con `navori configure <sección>` (`plugins`, `quality-gate`, `language`, `branch-base`, `pr-target`, `engines`, `workspace`, `blocks` y `migrate`) y el binario `navori-rust` lo hace sin el CLI de TypeScript: pregunta lo mismo, escribe la misma config, repara las claves retiradas con respaldo y recorre el registro global con `migrate --all`. La config, los mensajes y los códigos de salida son los del TS.

## Guion de aceptación

Entorno: macOS y Linux, binario `navori-rust` construido desde la rama, un `HOME` de prueba y tres repos de prueba ya inicializados y registrados en el registro global: A con config limpia, B con claves retiradas sin conflicto y C con el choque `researcher`/`explorer` que pide decidir `models.scout`. Cada paso empieza en una copia nueva de los repos y compara la config resultante con la que deja el TS con las mismas respuestas.

1. En A, `navori configure plugins`, desmarcar `engram` y marcar `tgrep`. **Esperado:** la lista del TS con los habilitados marcados; `tgrep` habilitado, `engram` sigue habilitado con el aviso del TS, los desmarcados quedan con `enabled: false` y no se renderiza nada.
2. En A, `navori configure quality-gate --fast "bun run check:fast" --full "bun check"` y, en otra copia, sin flags aceptando los valores propuestos; después sin flags y cancelar con Esc. **Esperado:** `qualityGate` escrito en los dos primeros; al cancelar, el aviso del TS y la config intacta.
3. En A, `navori configure language en` y `navori configure language fr`. **Esperado:** el idioma cambia con el aviso de re-render del TS; con `fr`, el error del TS sin escribir.
4. En A, `navori configure branch-base develop`, `navori configure pr-target develop` y `navori configure pr-target` dejando el texto vacío. **Esperado:** las dos ramas escritas, la nota del TS cuando `prTarget` iguala a `branchBase`, y con el texto vacío el aviso de rama requerida sin escribir.
5. En A, `navori configure engines` eligiendo `claude` y `codex`; `navori configure blocks` excluyendo `sdd` con un id desconocido ya excluido en la config, y después sin marcar ninguno. **Esperado:** `engines` escrito; `blocks.exclude` con `sdd` y el id desconocido conservado; sin marcas y sin ids desconocidos, la clave `blocks` desaparece.
6. En A, `navori configure workspace bonum`, `navori configure workspace` confirmando, y `navori configure workspace --yes` sin workspace asociado. **Esperado:** la asociación escrita y luego borrada con los mensajes del TS; sin asociación, el aviso del TS.
7. En B, `navori configure migrate --dry-run` y `navori configure migrate` confirmando; en C, `navori configure migrate --yes`, luego `navori configure migrate` eligiendo un valor y, en otra copia, `navori configure migrate --scout <valor> --yes`. **Esperado:** el plan del TS sin escribir con `--dry-run`; el respaldo en `.navori/backups` antes de reescribir y la config que vuelve a cargar; en C con `--yes`, la decisión pendiente del TS y exit 1 sin escribir; con la elección o `--scout`, migrado.
8. `navori configure migrate --all` y `navori configure migrate --all --apply`. **Esperado:** una línea por repo como el TS; en vista previa nada se escribe; con `--apply` se migra B, A queda al día y C queda pendiente, con exit 1 y el resumen del TS.

## Reglas aplicables

- R1 — Con las mismas respuestas, la config escrita es igual byte a byte a la del TS: se quita `$schema`, se valida y se vuelve a anteponer, en el orden de claves del TS.
- R2 — Las preguntas usan la base de la rebanada 0067, con el texto, el orden, las opciones y los valores iniciales del TS. `configure` tiene doce: tres de selección múltiple, cinco de texto, dos de selección y dos de confirmación. Si 0068 ya trae las de texto y de selección múltiple, se reusan; si no, se agregan a esa base.
- R3 — `configure` nunca renderiza ni registra repos, como el TS: solo escribe la config y termina con la sugerencia del TS de correr `render` o `sync`.
- R4 — `plugins` nunca deshabilita `engram`, y un plugin desmarcado queda con `enabled: false`, no se borra. `blocks` conserva los ids excluidos que no ofrece y borra la clave cuando queda vacía.
- R5 — `migrate` lee la config sin la validación que la rechaza, respalda antes de escribir y nunca escribe con una decisión pendiente. `--all` nunca pregunta, sigue con el resto si un repo falla y sale con 1 si queda alguno pendiente o con error. `--apply` solo escribe con `--all` y `--dry-run` gana sobre `--apply`.
- R6 — Sin terminal, una pregunta que el TS haría termina con exit 1 y nombra el flag o el valor que la evita, la convención de 0067 que ya siguen `remove` y `add`. Queda como divergencia conocida en el oráculo.
- R7 — La entrada de `configure` sale de la delegación transitoria, y `cutover:check` lo refleja.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | `workspace` sin asociación; `migrate` sin claves retiradas; `migrate --all` con el registro vacío: el aviso del TS. |
| Error | Directorio o config inexistentes: `navori: <mensaje>` en stderr y exit 1. Config inválida, idioma inválido, JSON ilegible en `migrate`: el error y el código del TS. |
| Cancelado | Esc en cualquier pregunta: el aviso del TS y la config intacta. |
| Sin permiso | Sin terminal y sin el valor o el flag: exit 1 que lo nombra (R6). |
| Pendiente | `migrate` con un choque sin decidir: la decisión del TS y exit 1. |
| Offline | n/a — `configure` no usa la red. |

## Entorno y datos

- Depende de las rebanadas 0067 (preguntas) y 0068, que puede traer las preguntas de texto y de selección múltiple.
- Inventario en H (`d00099738`): `configure` es una entrada de subárbol en `TRANSITIONAL_DELEGATION` (`scripts/js/rust-areas.mjs:182`). Tamaño TS: `commands/configure.ts` 775 líneas. Puntos del TS: `persist` (`:73-78`), `plugins` y `engram` (`:80-159`), `quality-gate` con `fastGatePromptOptions` (`:161-212`), `language` (`:214-257`), `branch-base` y `pr-target` (`:259-345`), `engines` (`:347-378`), `workspace` (`:380-429`), `blocks` (`:431-478`), `migrateRepoConfig` con respaldo (`:510-557`), `--all` (`:605-670`) y `migrate` (`:672-757`); `migrateRetiredConfigKeys` y `RETIRED_CONFIG_KEYS` en `lib/config/config.ts:69` y `:190`.
- Rust ya tiene `EXCLUDABLE_BLOCK_IDS` (`crates/navori-core/src/render/plan.rs:130`), el respaldo (`backup.rs:114`) y la lectura del registro. La lectura de config delega con claves retiradas (`config.rs:73`), así que `migrate` porta `migrateRetiredConfigKeys`. La base de preguntas solo tiene confirmación y selección (`crates/navori-cli/src/prompt.rs:53-56`).
- Área crítica: `migrate` reescribe la config del usuario, en uno o en todos los repos del registro.

## Fuera de alcance

- `init` y `refresh`: rebanada 0068.
- Renderizar después de `configure`: el TS no lo hace.
- La publicación de 0.13.x en npm: la decide Ulises.

## Tareas

1. La base de preguntas tiene texto y selección múltiple con el comportamiento del TS.
2. `plugins`, `engines` y `blocks` escriben la config del TS.
3. `quality-gate`, `language`, `branch-base` y `pr-target` escriben la config del TS.
4. `workspace` asocia y quita la asociación como el TS.
5. `migrate` repara un repo con respaldo, decisiones, `--yes` y `--dry-run`.
6. `migrate --all` recorre el registro en vista previa y con `--apply`.
7. El oráculo compara config, mensajes y códigos con el TS, y `configure` sale de la delegación transitoria.
8. El guion pasa sobre el binario construido.
