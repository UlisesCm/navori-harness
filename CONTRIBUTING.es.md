> [English](CONTRIBUTING.md) | [Español](CONTRIBUTING.es.md) | [简体中文](CONTRIBUTING.zh-CN.md)

# Cómo contribuir a navori

**Lee primero [`docs/DIRECTION.md`](./docs/DIRECTION.es.md)** — es la fuente de verdad del objetivo,
metas, no-metas e invariantes de navori. Aplica a humanos **y** agentes de IA: si tu idea
contradice un invariante o reabre una no-meta, abre/edita una spec en `specs/` antes de tocar
código; no la metas en un PR suelto.

## Antes de codear

1. Lee `docs/DIRECTION.md`, luego `docs/architecture.md` (cómo funciona el render y las 5 capas)
   y la(s) spec(s) del área que vas a tocar (`specs/000X-*.md`). Respeta el `Status` de cada
   spec (`proposed` / `planning only — NO implementar` / `EJECUTADA`), y **confírmalo contra el
   código**, que es la fuente más fresca: varias specs se escribieron antes de aterrizar y su
   header quedó en la intención original —0001 y 0002 dicen `proposed` con su contenido ya en
   producción—, y once todavía no declaran uno. Un vistazo al código y a `git log` te da el estado
   real en un minuto; y lo que sigue pendiente de decidir lo dice sin ambigüedad
   (`planning only — NO implementar hasta aprobación`).
2. **Ubica en qué capa rinde más tu cambio antes de escribirlo** —
   [`docs/EXTENDING.md`](./docs/EXTENDING.es.md). Hay ocho destinos ordenados de más barato a más
   caro, y el más barato suele ser el más efectivo: si el tema ya lo cubre una skill, sumar ahí
   (user-section o `injectInto`) llega más rápido y con la autoridad ya establecida. Ese doc trae
   además las cuatro preguntas que hacen fuerte a una propuesta — respóndelas y tu PR entra con
   muy poca fricción.
3. Pregúntate: ¿es lo más simple? ¿legible en 6 meses? ¿mantiene el patrón existente?
   Simplicidad > cleverness.

## Instalar dependencias

`bun install` desde la raíz. El `package.json` raíz declara
`"trustedDependencies": ["esbuild", "sharp"]` — sin eso bun ignora sus scripts de postinstall (y
ahí es donde antes, con pnpm, saltaba un error en vez de un warning). Ambos necesitan el suyo:
esbuild descarga su binario nativo (del que depende vitest) y sharp compila contra libvips
para el sitio Astro. Se listan explícitamente y se comitean para que un clon fresco instale sin que
nadie tenga que aprobar nada a mano.

## Quality gate (obligatorio antes de cerrar cambios en `packages/cli`)

Hay dos niveles:

- **Rápido** — el pre-commit versionado (`bun hooks:install`) corre `bun check:fast` (sincronía de
  dependencias, format, jscpd, ast-grep), sin tests. `qualityGate.fast` es `bun run check:fast`, así que
  el hook de commit de los agentes (`quality-gate-pre-commit.sh`, PreToolUse sobre `git commit`)
  corre la misma cadena que el pre-commit versionado. CI corre format, jscpd y ast-grep
  dentro del job requerido `checks`.
- **Completo** — `bun check`, abajo. Desde el corte de 0.13 (spec 0062 T10) empieza con
  `check:post-cutover` (cargo fmt, clippy y test del workspace, el oráculo de hooks y las suites de
  artefacto) y termina con `test:assets` (las suites de assets, docs, hooks shell y tooling de
  `scripts/js/asset-suites.mjs`); en CI el job requerido `checks` corre
  `check:post-cutover` y los checks baratos, y el job aparte `asset-suites` corre las suites de assets. La suite
  del TS congelado (`test:coverage`) ya no es parte del gate: lo que sigue sobre ella aplica solo si
  la corres a mano:

1. **`bun check` desde la raíz del monorepo.** Es un alias de `qualityGate.full` en
   `navori.config.json`, que es **el único lugar** donde vive el gate: de ahí salen los bloques
   managed de `CLAUDE.md` y el gate de PR de la skill `publish`. No lo transcribas aquí ni
   en ningún otro archivo — una segunda copia es una copia que se desincroniza, y ya pasó
   (`repo-config-gate.test.ts` existe por eso; ver el detalle al final de esta sección).

   Dos trampas dentro de ese comando:
   - **`bun run test:coverage`, no `bun test`.** Corre la misma suite más
     `check-coverage-floor.mjs`, que además del umbral caza una entrada obsoleta en `KNOWN_ZERO`
     (los módulos que navori envía sin tests). Correr sólo `bun test` lo deja pasar, y ya costó
     un CI rojo con el gate verde.
   - **`bun run format:check` (oxfmt) NO está bajo `packages/cli`**: corre en la raíz, y es el paso
     que más se olvida. Se arregla con `bun run format`.
   - **`blame.ignoreRevsFile`**: configúralo (`git config blame.ignoreRevsFile .git-blame-ignore-revs`)
     para que `git blame` salte los commits de reformateo masivo (p. ej. la migración a oxfmt,
     #889) listados en `.git-blame-ignore-revs` en la raíz. Un commit entra ahí **solo después de
     aterrizar en `main`** (vía el PR `dev` → `main`, que mergea con merge commit), nunca en el mismo PR
     de ticket que se mergea por squash a `dev` — el squash reescribe el SHA y la entrada deja de ser
     ancestro de `main` (#986, #1004). `bun run check:blame-ignore`
     (parte del gate) exige ambas cosas por entrada: que sea ancestro de `origin/main` y que su diff
     sea mecánico.
   - **Dos gates corriendo el mismo `test:coverage` sobre el mismo árbol de trabajo** (dos agentes
     en la misma sesión local, no en worktrees distintos) chocan escribiendo al mismo
     `packages/cli/coverage/` (#909). Para aislar una corrida, exporta
     `NAVORI_COVERAGE_DIR=coverage-<algo único>` antes del comando — `vitest.config.ts` y
     `check-coverage-floor.mjs` leen la misma variable, con fallback a `coverage` (el default, sin
     tocarlo, es lo que sigue corriendo en CI y en el gate normal).

   - **Los temporales de tests se limpian por archivo.** Cada spec recibe un directorio aislado
     antes de importarse, con su `HOME` y backups; al terminar sus hooks locales, se elimina. Esto
     también corre en cada ciclo de watch y en configs que cargan solo `setupFiles`. Los valores
     de entorno se restauran al finalizar. El hook reserva 30 s para completar borrados lentos y
     mantiene la espera de 1 s por hijos directos; un disco lleno aún puede agotar ese margen. El
     directorio del lock de `dist` usa
     `NAVORI_TEST_COORDINATION_BASE`, heredado por los procesos hijos y estable mientras cambia
     `TMPDIR`/`TMP`/`TEMP` para los fixtures.
   - Para conservar fixtures y reportes generados durante una investigación, ejecuta con
     `NAVORI_KEEP_TEST_ARTIFACTS=1`. Sin esa opción, los reportes generados por `test:coverage` se
     borran también si fallan Vitest o el floor; si pasas `NAVORI_COVERAGE_DIR`, ese directorio
     siempre es tuyo y se conserva. Cuando una limpieza retiene evidencia —por diagnóstico, un
     hijo directo aún activo o interrupción— la salida indica la ruta exacta. La prueba del guard
     de `HOME` conserva el directorio de ese archivo.

     La cobertura de ciclo de vida aplica a los workers estándar de Vitest y a hijos Node/Bun que
     heredan el entorno. El seguimiento de procesos usa un canal experimental de Node para hijos
     directos: no garantiza nietos desacoplados, procesos que eliminan el entorno, ni configs
     personalizadas que omiten tanto `setupFiles` como `globalSetup`. Asignaciones temporales hechas
     al importar la config o sus propios setup files ocurren antes del aislamiento. `SIGKILL` o un
     reinicio no permiten ejecutar la limpieza ni reportar rutas; tampoco hay barrido histórico ni
     garantía de cuota o tamaño máximo en disco.

   **Precheck local: oxlint + jscpd 5.4.0 + ast-grep 0.45.3**, los dos últimos como devDependencies
   raíz con versión exacta. `check:dup` escanea todo el repo contra `.jscpd-baseline.json`
   (versionado): silencioso si pasa, y si falla re-corre en verbose marcando `[NEW]`.
   `check:dup:baseline` es `jscpd --update-baseline`. `check:ast` es
   `ast-grep test --skip-snapshot-tests && ast-grep scan` (reglas en `ast-grep/rules`, tests en
   `ast-grep/rule-tests`, config `sgconfig.yml`). Una herramienta ausente es rojo, nunca se omite: los scripts llaman a
   `./node_modules/.bin/jscpd` y `./node_modules/.bin/ast-grep` explícitamente, así que sin
   `bun install` quedan en rojo aunque haya binarios globales. `report/` (salida del reporter JSON
   de jscpd) está en `.gitignore`.
   Orden de `qualityGate.full` (`bun check`): check:post-cutover, check:deps, format:check,
   check:dup, check:ast, check:links, check:render, check:assets, check:doc-budgets,
   check:blame-ignore, check:tests-preserved, test:assets. `check:scoped` son los checks estáticos
   sin check:post-cutover, check:tests-preserved ni test:assets; `check:fast` (pre-commit) es
   check:deps, format:check, check:dup, check:ast.

   **Baseline de duplicación.** Tiene 22 fingerprints y un test lo topa con
   `DUP_BASELINE_CEILING = 22`. Regénéralo (`bun run check:dup:baseline`) solo cuando un cambio de
   formato o un bump de jscpd mueva un clon existente, justificándolo en el PR. Al eliminar un clon,
   regenera y baja el techo (ratchet). Los tests también se escanean.

   **Supresiones.** Solo `// ast-grep-ignore: <rule-id>` (un ignore sin id falla
   `no-bare-ast-grep-ignore`) y `// any justified: <razón>` justo encima de la sentencia, que
   silencia únicamente `no-unjustified-double-cast` (`as unknown as`); **no** silencia
   `no-explicit-any` de oxlint. Cuando una línea se suprime para ambas herramientas (hoy
   `crates/navori-core/src/gate/run.rs`), lleva
   `// ast-grep-ignore: no-shell-exec` encima de la llamada y
   `// nosemgrep: javascript.lang.security.audit.spawn-shell-true.spawn-shell-true` al final de su
   primera línea, más `// prettier-ignore` para que oxfmt no mueva ese comentario. Conserva ambos
   comentarios: el job `semgrep` de `main` sigue leyendo `nosemgrep`. Reglas ast-grep: no-shell-exec, no-unjustified-double-cast,
   no-explicit-any (en dirs que oxlint no lintea: `apps/website/src`, `scripts`, `packages/core`,
   `packages/plugins`, `.pi/extensions`), no-bare-ast-grep-ignore, no-bash-eval.
   Huecos conocidos: `.astro`, `.mjs`, `.py` y casi todo `.sh` (salvo no-bash-eval) no están
   cubiertos por ast-grep; semgrep los cubre solo en `main`.

   **CI y semgrep.** `quality` (main) y `fast` (dev) corren `check:dup` y `check:ast`. El job
   `semgrep` corre solo en `main` (pushes y PRs hacia `main`): imagen Docker oficial fijada por
   digest, `p/default`, diff-scan con `--baseline-commit` + `--error` (solo bloquean hallazgos
   nuevos) y SARIF subido a code scanning. Todas las actions de los workflows van fijadas a SHA (un
   test lo exige). Este repo ya no usa los plugins jscpd/semgrep de navori; el producto sigue
   distribuyéndolos.
2. **Si tocaste cualquier cosa que alimente el render**: `bun run check:render` desde la raíz. Este
   repo se auto-hospeda —`.claude/` y `CLAUDE.md` son salida de `navori render`—, así que el PR
   debe incluir el re-render del espejo (`bun run render:apply` desde la raíz, que es exactamente
   `cargo build -p navori-cli --locked && target/debug/navori-rust render --apply`) o el
   job `quality` queda en rojo (#421). **El build de esa cadena NO es opcional**: sin él el
   render compara contra los assets del último build, no contra tu árbol de trabajo — te dice
   `unchanged` y un `--apply` llega a *revertir* el espejo. Por eso existe el alias: para que no
   se copie a medias. Disparadores; cualquiera de los cuatro obliga al re-render:
   - **assets del core**: `packages/core/core-assets/**`.
   - **assets de un plugin**: `packages/plugins/*/{managed,scripts,skills,hooks}/**` y el
     `plugin.json` que los declara. El build los empaqueta igual que los del core
     (`packages/cli/scripts/copy-assets.mjs`) y renderizan bloques dentro de `CLAUDE.md` y
     archivos bajo `.claude/`. **Por aquí se coló #429**: tocó un asset de plugin, no del core, y
     el espejo quedó desfasado un día.
   - **el bump de versión de `packages/cli/package.json`**: el marcador de cada bloque managed
     estampa `readCliVersion()`, así que subir la versión desfasa el espejo **entero** — medido en
     0.6.0 → 0.6.1: **30 archivos** `updated`, 16 bloques de `CLAUDE.md`. Un commit
     `chore(release)` NO es una excepción; ver "Releases" en el `README.md`.
   - **el `navori.config.json`** de este repo, que define qué se renderiza.

   Render lee los assets del core y de los plugins embebidos en el binario de Rust: `crates/navori-core/build.rs`
   embebe `packages/core/core-assets/` y `packages/plugins/*/`. Un binario viejo renderiza los assets anteriores
   y puede pasar en silencio, así que recompílalo antes (`bun run render:apply` compila y renderiza).

   Dos reglas que solo se descubren cuando ya te mordieron (#435):

   - **El re-render caduca cuando la base se mueve.** Tras cualquier rebase o merge de `dev`,
     vuelve a correr `bun run render:apply`: tu espejo se generó contra los assets de antes, y si
     entre medias entró otro PR de assets, el tuyo ya está viejo. Pasó tres veces seguidas
     mientras se construía #421.
   - **Nunca resuelvas a mano un conflicto dentro de un bloque managed.** Toma la versión de la
     base y regenera con `bun run render:apply`. El motivo importa: cada bloque lleva el `hash` de su
     propio contenido, así que editarlo a mano lo marca como *modificado por el usuario* y
     `render --apply` **deja de pisarlo** — pasa a `user-modified-skipped`, la clase de drift
     que ya solo arregla `navori sync`. Es la trampa fácil: ante un conflicto de git el reflejo
     es editar, y aquí ese reflejo convierte un problema de un comando en uno que exige entender
     el modelo de marcadores.
3. **Si el paso 2 aplicó, el golden snapshot del árbol renderizado también se mueve**:
   regenéralo con `cd packages/cli && bun run test:golden` (~1 s) y **lee el diff** antes de
   commitearlo. Son ocho fixtures en
   `packages/cli/src/engines/__tests__/__golden__/` (`agents-md`, `claude-agents-md`, `claude-pi-agents-md`, `claude`, `codex`, `copilot`, `cursor`, `pi`; cada uno `<name>.snap`); existen porque los ~11 tests de
   wiring apuntan a tokens sueltos y nadie ve el output completo (#394). Un cambio que no sepas
   explicar en ese diff es el hallazgo, no ruido a aplanar con `-u`.

   Un disparador del paso 2 que **no** aplica aquí: el bump de versión. El snapshot normaliza el
   `version=` y el `hash=` del marcador, así que subir la versión mueve 30 archivos del espejo y
   **cero** líneas del golden. Es a propósito: sin esa normalización se invalidaría en cada
   release y dejaría de tener señal.

`repo-config-gate.test.ts` sostiene el gate contra `ci.yml` en las **dos** direcciones: si el
workflow gana un paso que el gate no declara, o el gate gana uno que CI no corre, la suite falla y
dice cuál. Las excepciones viven en dos mapas, `EXEMPT_FROM_LOCAL_GATE` y `EXEMPT_FROM_CI`, con
razón obligatoria por entrada y anti-staleness en ambos sentidos. Hoy están exentos:

- **`check:assets:ci`** (de `EXEMPT_FROM_LOCAL_GATE`): es la misma verificación que `check:assets`
  con `--strict`, y lo estricto depende de tags que CI trae a propósito y un clon fresco no tiene —
  en el gate local fallaría por una causa ambiental, no por el fondo.
- **`check:assets`** (de `EXEMPT_FROM_CI`): CI corre el superset estricto, `check:assets:ci`.

Cambios **doc-only** (.md): basta `bun run format:check` + `bun run check:links`; no necesitas el
gate completo.
**"Doc-only" son los docs del repo, no los assets**: un `.md` bajo `packages/core/core-assets/`
o `packages/plugins/*/` es la fuente del harness renderizado, así que dispara los pasos 2 y 3
(espejo y golden) aunque su extensión diga lo contrario.

## Ciclo de desarrollo local

- **`bun run test:affected`** corre solo las pruebas que alcanza el cambio frente al merge-base con
  `dev`, incluidos los cambios sin commit y los borrados. Es un atajo para iterar, no un sello de
  cierre: `bun check` y CI corren la suite completa. Si cambia la config de Vitest, `tsconfig*`,
  `package.json`, el lockfile o `bunfig.toml`, o falta el merge-base, corre todo.
- **`bun run bench:tests`** y **`bun run bench:hooks`** escriben en `.navori/state/bench/` la duración
  por archivo y el costo de cada hook (mediana de `--runs`, 3 por default), y registran `loadavg`.
  Una medición bajo carga no sirve para comparar.
- **Presupuesto por archivo:** `packages/cli/test-budget.json` fija `defaultMs` (20 s) para cada
  prueba; `exceptions[]` lo sube para un archivo concreto y cada excepción requiere `reason`.
  `check-test-budget.mjs --report` falla si un archivo excede su presupuesto. CI lo aplica en el job
  `quality` con `NAVORI_TEST_BUDGET_FACTOR=2`.
- **`navori gate probe`** responde 0 si hay un verde cacheado para exactamente estos bytes y 1 si no.
  Nunca corre el gate. El pre-commit lo usa (`navori gate probe --clean`) para omitir
  `qualityGate.fast` ante un acierto; un acierto nunca reemplaza un veredicto.
- **`NAVORI_TEST_WORKERS`** (entero positivo) fija los workers de Vitest. Sin él, el número es
  `min(CPUs - 1, 4, presupuesto de file descriptors)`.

## CLI en Rust (0.13)

- **Build y pruebas con cargo, además de bun:** `cargo fmt --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace --locked`.
  El toolchain está fijado en `rust-toolchain.toml`.
- **El target de cargo se queda en el worktree:** no exportes `CARGO_TARGET_DIR` a una ruta fuera
  del checkout (como `~/.cache/...`). `worktree-reclaim` borra un worktree mergeado junto con su
  `target/`, pero nada reclama uno externo, y esas carpetas llenaron el disco (#1917). Un target
  por worktree además mantiene al oráculo en el binario correcto: lee
  `$CARGO_TARGET_DIR/debug/navori-rust`, así que un target compartido por dos ramas sirve el
  equivocado.
- **Hooks:** `crates/navori-hooks` es la fuente de un hook nativo. Sus copias renderizadas en
  `.claude/hooks` y `.pi/navori/hooks`, su cabecera firmada `navori:native-hook` y los hashes de
  `crates/ported.json` se regeneran con `bun run rust:hooks-sync`, nunca a mano. Después de un merge
  o de un conflicto en esos archivos, sigue la skill `rebase-rerender`.
- **`packages/cli/src` está congelado:** ya no se publica como `navori-legacy`. Queda como fuente de referencia del oráculo (`packaging/legacy.json`) y para las suites de artefacto; las plataformas sin binario reciben un error del lanzador. El borrado de sus fuentes, salvo las suites de artefacto, queda para un PR posterior (spec 0062 T10, opción C).
- **Historial:** `crates/ported-history.jsonl` es de solo agregar (`rust-manifest-check.mjs`): una
  línea equivocada no se edita; la corrección queda en una línea posterior o en la spec.

## Windows (win32)

- **Job de CI bloqueante `windows`** (`.github/workflows/rust.yml`, `windows-latest`): `cargo check`, `cargo clippy -D warnings` y `cargo nextest` sobre el workspace sin `navori-oracle-tests`, con `core.autocrlf=false`. `scripts/js/check-eol.mjs` revisa el estado de EOL del índice y del árbol de trabajo.
- **Lista de fallos conocidos.** `.config/windows-known-failing.txt` (47 entradas) nombra los tests cuyos fixtures asumen Unix. `scripts/js/windows-skip-filter.mjs` los deja fuera de la corrida bloqueante; un paso informativo corre solo esos. La lista solo se reduce: quita una entrada cuando su test pase en Windows.
- **Piso de tests.** `.config/windows-test-floor` guarda el mínimo de tests (1247). `scripts/js/check-windows-test-floor.mjs` falla si el conteo queda por debajo o falta un test obligatorio (`platform::`, `deny_parity`, `pid_alive`, las comprobaciones de clave y CR). Sube el piso en el commit que desbloquea tests; nunca lo bajes.
- **Trinquete de plataforma.** La regla de ast-grep `os-cfg-only-in-platform` prohíbe `cfg` específicos de un SO fuera de `crates/*/src/platform/`; su lista `ignores` solo contiene `platform/**` y los archivos de test, y así debe quedarse. La regla `no-lossy-path-key` prohíbe `to_string_lossy()` sobre resultados de `strip_prefix` o `join` que se vuelven claves; usa `platform::paths::to_key`.
- En Windows los hooks corren con Git Bash.

## Probar un paquete construido localmente

Empaqueta con `node scripts/js/dist-assemble.mjs ... --pack` y luego instala los paquetes en un directorio vacío:

```sh
node scripts/js/dist-install-local.mjs --packs <pack output dir> --binary target/release/navori-rust --into <empty dir>
```

`--main` y `--platform` reciben los dos tarballs directamente. El script instala ambos tarballs en un solo
`npm install` y luego falla, nombrando cada ruta, salvo que el binario del paquete de plataforma y las tres copias en
`node_modules/navori/bin` (`navori`, `navori-rust`, `navori-native-hook`) sean idénticas byte a byte a `--binary`.
Los bins que pnpm deja como lanzadores JS se omiten. El destino no debe tener `node_modules`, lockfile ni
dependencias declaradas.

Dos trampas (#1950):

- Instalar solo el tarball principal trae el paquete de plataforma del registro cuando esa versión ya está publicada, así que el binario local nunca entra.
- Reinstalar sobre un `node_modules` existente deja las copias obsoletas: el postinstall de `navori` copia el binario una sola vez, npm no reinstala un tarball sin cambios y `navori --version` no lo detecta, porque un binario del registro de la misma versión pasa.

## Rama de migración a Rust (`navori-rust` local)

Estas notas vienen de la convivencia en `migration/rust` ([spec 0057](specs/0057-migracion-rust/requirements.md)).
Desde el corte (spec 0062 T10) `dev` trae el workspace de Rust y no hay una rama de migración
aparte; lo que dicen sobre comandos nativos y hooks describe el binario, y ningún comando delega ya en el CLI TS.

- **Instalar desde el checkout:** `cargo install --path crates/navori-cli --locked` instala
  `navori-rust`, el binario que busca el prólogo de los hooks; `navori-rust --version` reporta la
  versión del workspace de `Cargo.toml`.
- **Delegación:** ninguna donde hay binario instalado. Un caso que el binario no modela se detiene con
  salida 69 y un mensaje que nombra el comando y su causa (`Nothing was written`), o con salida 72 si pudo
  haber escrito algo. `NAVORI_TS_CLI` se ignora sin aviso.
- **Comandos nativos:** `render` corre nativo en una raíz sin workspaces cuyos `engines` son un
  subconjunto no vacío de `claude`, `codex`, `agents-md`, `cursor`, `copilot` y `pi`, con
  `--cwd`, `--dry-run`, `--json`, `--apply` y `--force`, y solo sin color (stdout que no es TTY, sin
  `FORCE_COLOR` y `CI` solo con `NO_COLOR`); lo demás se detiene con salida 69 antes de imprimir. Con Codex o Pi
  también salen con 69 `project.localSkills`, un plugin que declara `hooks` y un script de plugin en
  disco que navori no posee intacto. Un apply
  también sale con 69 cuando `~/.navori/registry.json` lista el repo con otro nombre. Su línea de
  procedencia dice `core: (embedded)` y los comandos nativos omiten el aviso de actualización
  hasta la spec 0060.
- **`adopt`** es nativo con `--apply` y `--cwd` (una ruta posicional, config válida o ninguna,
  raíz de backups usable y sin color).
- **`sync`** es nativo solo cuando no puede preguntar: con uno de `--apply`, `--yes`, `--dry-run`,
  `--json`, `--accept-new`, `--keep-mine` o `--accept-new-files` (el `requires` de la entrada).
  `--interactive` y `--workspace` salen con 69, y también `--accept-new-files --apply` cuando acepta
  un archivo de un engine de prosa (el TS lanza ahí). **`remove <plugin>`** es nativo solo con
  `--yes`. Los dos cubren los mismos engines que `render`.
- **Hooks nativos:** un hook de `ported.json` corre nativo solo donde `navori-rust` está en `PATH`;
  si no, corre el shell renderizado. `NAVORI_HOOK_IMPL=shell` fuerza el shell y
  `NAVORI_HOOK_IMPL=rust` fuerza la evaluación nativa, que falla en vez de diferir. El
  journal de sombra ya no existe: `tools rust-shadow` y `.navori/state/rust-shadow/` se eliminaron. Solo
  `autonomy-guard` sigue en `shadow`, donde decide el cuerpo shell y no se registra nada. Los hooks fallan
  cerrados: un caso no modelado o un fallo del hook pregunta solo en Claude Code con los modos `default`,
  `acceptEdits` y `auto`, y en otro caso bloquea con salida 2 (salida 1 en hooks informativos).
- **Fuente de la extensión Pi:** `navori-rust` escribe `.pi/extensions/navori.ts` desde
  `crates/navori-core/assets/pi/extension.ts.in`, que se edita a mano; no hay generador. Su sintaxis la comprueba
  `rendered_pi_extension_parses_as_typescript` en `crates/navori-oracle-tests/tests/pi_engine_parity.rs`.
- **Checks:** `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `bun run oracle:rust` y `node scripts/js/rust-manifest-check.mjs`.
- **Guardas de release:** `node scripts/js/dist-assemble.mjs check-release` corre en el job `manifest` de
  `.github/workflows/rust.yml` y en `.github/workflows/rust-release.yml`.
- **`retired[]` en `scripts/js/test-preservation.config.json`:** cada entrada nombra un test `rust`, que
  `rustTestExists` en `scripts/js/check-test-preservation.mjs` verifica que exista, o marca `noRust` cuando no
  aplica un reemplazo en Rust. `crates/navori-core/examples/hook_assets.rs` respalda `scripts/js/hook-assets.mjs`;
  se ejecuta con `cargo run -p navori-core --example hook_assets` o apuntando `NAVORI_HOOK_ASSETS_BIN` a un binario compilado.

## Sesiones en paralelo

Una sesión, un worktree, desde el inicio, igual en Claude Code que en Pi. Los subagentes, hooks,
`.navori/state/` (workplans, handoffs, recibos) y gates de una sesión se resuelven en el checkout donde
arrancó, así que dos sesiones en un mismo checkout comparten su rama y su estado, y un cambio de rama en una
mueve a la otra (#1543).

```sh
git worktree add -b <branch> .claude/worktrees/<name> origin/dev
cd .claude/worktrees/<name> && bun install && claude   # o: pi
```

- El checkout principal es para revisar y mergear, no para una sesión de trabajo.
- Renderiza desde un worktree con el CLI compilado de ese mismo worktree, nunca con el `navori` global: el
  global renderiza los assets del checkout principal encima de los de la rama. `bun run render:apply` en la
  raíz del worktree compila el binario de Rust de ese worktree y renderiza con él; después de ese build, corre
  cualquier otro comando como `target/debug/navori-rust <comando>`.
- `worktree-reclaim` borra un worktree cuando está limpio, empujado y con su PR mergeada; la siguiente tarea
  empieza en uno nuevo. Lo propio de Pi: [docs/pi.es.md](docs/pi.es.md#sesiones-en-paralelo).

## Presupuesto de prosa: qué se capea y qué solo se reporta

Toda la prosa que navori envía vive en el contexto residente de cada sesión, así que crece por
acumulación: cada sesión que aprende algo agrega, ninguna poda. Hay **dos superficies de arranque**
y se tratan distinto a propósito.

| Superficie | Quién la escribe | ¿Techo? | Quién lo vigila |
|---|---|---|---|
| Assets managed (`core-assets/managed/`, `presets/*/managed/`, `plugins/*/managed/`) | navori | **Sí**, por archivo | `bun run check:doc-budgets` en el gate |
| Bloques computados (`contexto-proyecto`, `agentes-disponibles`) | navori, desde la config del consumidor | **Sí**, fórmula `base + k · filas` | `navori doctor` (reporta) |
| Prosa propia del consumidor, fuera de los marcadores | el dueño del repo | **No, nunca** | se reporta y ya |
| `.claude/context/*.md` | navori | **No todavía** (#919) | `navori doctor` (reporta) |
| `AGENTS.md` (engines prosa) | navori | **Consumidores: No**, se reporta contra el cap del host. **El `AGENTS.md` raíz de este repo: sí**, un techo de palabras por archivo completo | `bun run check:doc-budgets` para el archivo raíz; `navori doctor` (aviso amarillo desde el 80 %) para consumidores |

Los techos viven en un solo lugar: `packages/cli/src/lib/assets/doc-budgets.ts`. Está bajo `src/lib/` y no
en un JSON bajo `scripts/` porque npm publica `["dist", "README.md"]`: `doctor` tiene que leer esos
mismos números dentro del repo de un consumidor, y solo puede si van en el bundle. Política: cada
techo carga **≥5 % de margen** sobre lo medido, y la subida se justifica en el cambio que la pide —
poner el número exacto que pasa es cómo `CLAUDE.md` llegó a 2548/2550.

Tres decisiones que no son obvias:

- **La prosa del consumidor no se capea.** navori no tiene standing para ponerle techo al
  `CLAUDE.md` de otro repo; este mismo repo tiene 536 palabras propias contra 1771 managed. Se
  reporta separada ("X tuyas, Y de navori") y punto.
- **Los bloques computados no pueden tener constante.** `contexto-proyecto` mide 54 palabras aquí y
  335 en `bonum-dashboard` — 6.2x — solo porque ese repo declara más entradas en `project.*`, que es
  usar la herramienta como debe usarse. La `k` está calibrada **generosa** a propósito: el bloque
  cobra lo que cuesta cada entrada de config, no castiga tenerlas.
- **El reporte de `doctor` no mueve `ok` ni falla `--strict`.** Hay 30 repos en el registry global;
  engancharlo al veredicto los pone en rojo el día del bump por prosa legítima. `render` tampoco
  imprime una línea informativa fija: solo avisa cuando el techo **se cruza en esa ejecución**.

Un detalle de la métrica que vale la pena conocer antes de leer un número: **los bloques sin
techo no entran en la comparación**. Un bloque que navori no budgetea (típicamente uno retirado
que sigue en un archivo viejo) suma palabras al total pero aporta 0 al techo, así que contarlo en
el cociente reporta un exceso que inventó la métrica. Medido en el `CLAUDE.md` real de
`bonum-webapp`: `engram-protocol` (497) + `codegraph-protocol` (255) eran **752 de 1207** del
exceso reportado, el 62 %. Se cuentan aparte y se nombran en su propia línea, no se esconden.

La superficie prosa (`AGENTS.md`, que comparten `codex`, `agents-md`, `cursor` y `copilot`) se
mide en **bytes**, no en palabras, y por una razón: el único límite que existe ahí es del host.
Codex concatena de la raíz hacia abajo y **deja de agregar archivos** al llegar a
`project_doc_max_bytes` (32 KiB por defecto), sin avisar — truncamiento silencioso, que ningún
techo de palabras detecta. navori reporta su parte y nada más: la cadena suma el
`~/.codex/AGENTS.md` del usuario y los `AGENTS.md` anidados, así que lo medido es una **cota
inferior**. Tampoco se mide bloque a bloque: `AGENTS.md` renderiza como un solo bloque
`navori-agents`, y un reporte por bloque ahí daría `ceiling 0, overBy 0` — una línea que no puede
fallar nunca. Darle diagnóstico por bloque cambiaría la topología de markers de un archivo ya
desplegado (área crítica): eso es una spec aparte.

La excepción a "sin tope" es el `AGENTS.md` raíz de este repo: es un archivo completo con techo de palabras (`"AGENTS.md"` en `DOC_BUDGETS`), que verifica la gate, porque es archivo de navori y no de un consumidor.

**Dónde cae cada capa.** El motor `agents-md` escribe la doctrina compartida más la capa del orquestador, salvo que Pi esté en `engines`: entonces la capa del orquestador va a `.pi/navori/orchestrator.md` (solo para el padre, ver [docs/pi.es.md](docs/pi.es.md)). La doctrina exclusiva de Claude vive en el bloque `claude-apendice` de `CLAUDE.md`, que el motor de Claude siempre renderiza, con o sin `agents-md`. Los techos de estos archivos viven en `packages/cli/src/lib/assets/doc-budgets.ts`; este documento no repite sus números.

Y la distinción que decide qué hacer con el aviso: **"tu archivo está gordo" no es lo mismo que "tu
archivo es viejo"**. Un `CLAUDE.md` rendereado por una versión anterior arrastra bloques que ya
adelgazaron — en `bonum-webapp` un `navori render --apply` recorta 1175 palabras (−37 %) sin que su
dueño decida nada. `doctor` reporta primero la staleness por eso: es la única palanca que no pide
ninguna decisión.

Un último número que el reporte nombra y conviene tener presente al escribir prosa managed: **cada
subagente recarga `CLAUDE.md` + las project rules desde cero** en su propio contexto (Claude Code,
"What loads at startup"; solo `omitClaudeMd` lo evita). No hay multiplicador fijo —el ticket decide
cuántos agentes corren— pero un ciclo implementer→reviewer paga ese archivo una vez por
agente, además de la sesión principal. **Es un hecho de Claude, no portable**: un subagente de
Codex se lanza desde su propio archivo de agente con `developer_instructions` obligatorias, así que
el reporte omite esa línea cuando `engines` no incluye `claude`.

## Parciales de hook y su test de comportamiento

Los parciales de `core-assets/hooks/_partials/` se incluyen en los hooks con `# navori:include <nombre>`. Un parcial solo vale su lugar si un hook **core** lo incluye, y solo es confiable mientras un test que ejecuta ese hook lo nombra. [hook-includes.test.ts](packages/cli/src/lib/render/__tests__/hook-includes.test.ts) verifica ambas mitades de forma mecánica:

- Un parcial nuevo necesita un consumidor core o una entrada en `PLUGIN_ONLY_PENDING_REMOVAL`. Esa lista es solo para parciales cuyo único consumidor es un plugin, y la entrada se borra junto con el plugin.
- Cada parcial que no está en esa lista necesita una fila en `PARTIAL_BEHAVIOUR_TESTS`, con `{ hook, file, title }`: `hook` es el hook core que lo incluye, `file` el test que ejercita su comportamiento y `title` el nombre exacto de ese test, que debe aparecer literal en `file`. El archivo también debe nombrar el hook.
- Una fila sin parcial correspondiente (obsoleta) también falla.

Así, un parcial nuevo sin test de comportamiento hace fallar la suite; no pasa en silencio.

## Commits y PRs

- Commits: Conventional, español neutro, atómicos (`feat|fix|chore|docs(scope): mensaje`).
- Cada ticket en branch nueva, creada desde `dev`, con PR hacia `dev` (en CI corre el job requerido
  `checks`, con el gate de Rust y los checks baratos, más el job `asset-suites`). `dev` entra a `main` por PR con merge commit, no squash, y ese PR debe pasar el gate completo.
- No commitees el harness local (`CLAUDE.md`, `.claude/`) de un repo `/bonum`.
