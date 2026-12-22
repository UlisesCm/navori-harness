> [English](EXTENDING.md) | [Español](EXTENDING.es.md) | [简体中文](EXTENDING.zh-CN.md)

# EXTENDING — dónde va lo que quieres agregar

> navori está diseñado para que lo extiendas. El harness que instala es un piso, no un techo: lo
> que lo hace valioso en **tu** repo es el conocimiento que sólo tú tienes. Este doc es el mapa
> para colocarlo donde rinda más.
>
> Lee [`DIRECTION.md`](./DIRECTION.es.md) para el norte del proyecto; aquí resolvemos la pregunta
> práctica: *tengo algo nuevo —una regla, una skill, una herramienta, un bloque de doctrina—
> ¿dónde lo pongo para que funcione y siga funcionando en seis meses?*
>
> Sirve igual a las dos audiencias que llegan: **(a)** quien extiende navori dentro de su repo y
> **(b)** quien contribuye a navori. La mayoría llega por (a), y (a) es donde está el mejor
> retorno por minuto invertido.

## La buena noticia: casi siempre ya tienes dónde ponerlo

Hay ocho destinos, ordenados de más barato a más caro. "Barato" significa menos archivos, menos
revisión y menos tokens por sesión — y el más barato suele ser además el más efectivo, porque deja
tu conocimiento justo donde el agente ya iba a mirar.

Empieza arriba y baja sólo cuando el escalón anterior se te quede corto.

| Lo que tienes | Su lugar | Quién lo versiona |
|---|---|---|
| Una regla de **tu repo** (patrón propio, convención de tu data layer, área crítica) | la **user-section** de la skill que ya cubre el tema | tu repo |
| Conocimiento que ninguna skill instalada cubre todavía | **skill project-local** — `.claude/skills/<id>/SKILL.md` | tu repo |
| Conocimiento de un **stack**, reusable en varios repos tuyos | **preset local** — `.navori/presets/<id>/` | tu repo |
| La envoltura de una **herramienta externa** (binario o servidor MCP) | **plugin** | navori |
| Doctrina **universal**: cierta en cualquier repo, stack y engine | **core** | navori |

Cada escalón está pensado para que el de abajo casi nunca haga falta. Si dudas entre dos, el de
arriba gana: siempre puedes promoverlo después, y promover es más fácil que retirar.

## Migración del estado efímero

El runtime guarda handoffs en `.navori/state/handoffs/` y estado de hooks en
`.navori/state/hooks/`, ambos locales al checkout y no versionables. Durante **una versión**,
los handoffs existentes en `.claude/progress/` y `.codex/progress/` siguen siendo legibles; una
continuación explícita con `--dir` conserva esa ubicación. Al terminar la ventana, navori no hará
limpieza automática: sin copiar, mover ni borrar estado antiguo o nuevo. Para rollback, usa la versión
anterior del CLI y selecciona explícitamente el directorio con `--dir` cuando sea necesario.

Los stamps anteriores en `<git-common-dir>/navori/` también quedan intactos. Cada checkout inicia
un baseline de detector propio, así que una notificación puede **rearmarse** una vez después de la
actualización. Esto no es una limpieza ni una migración de esos stamps. El directorio versionado
`progress/` —incluidos `progress/current.md` y `progress/history.md`— y los presets en
`.navori/presets/` conservan su semántica y pueden versionarse; no forman parte del estado efímero.

La validación de rutas protege contra traversal y symlinks observables, bajo el supuesto de un
**escritor local confiable**. No es una contención race-proof: **cambios concurrentes** maliciosos
en directorios del checkout pueden redirigir lecturas o escrituras **fuera del checkout** entre
validación y uso. Las comprobaciones estáticas reducen la ventana, pero **no garantizan** evitar
esa **carrera**. El CLI no limpia ni repara esos paths.

---

## 1. user-section — el default, y casi siempre la mejor jugada

Cada skill que navori renderiza trae un sentinel `<!-- navori:user-section -->`. Todo lo que
escribas debajo es tuyo: `render` y `sync` lo respetan íntegro, y sobrevive a cualquier bump del
CLI. Las plantillas ya te sugieren qué poner —mira el final de
`.claude/skills/review-diff/SKILL.md`.

Lo que ganas: **cero archivos nuevos, cero config, cero revisión**, y la regla queda dentro de la
skill que el agente ya carga para ese tema. Es la forma más rápida que existe de convertir
conocimiento tuyo en comportamiento del agente.

`navori doctor` te señala las user-sections que siguen con la plantilla: son oportunidades
abiertas —skills genéricas corriendo en un repo que tiene reglas propias listas para declarar.

## 2. Skill project-local

Cuando el tema merece su propio archivo, este escalón es tuyo por completo.

1. Crea `.claude/skills/<id>/SKILL.md`. La **forma directorio** es la que el host descubre, así
   que con esa estructura tu skill queda cargable desde el primer momento
   (`crates/navori-core/src/diagnose/doctor_local.rs`, `resolve_local_skill_path`).
2. Escribe el frontmatter con una `description` que declare **cuándo** usarla. Ese trigger es lo
   que hace que el host la cargue sola en el momento justo. El contrato completo —campos, tipos,
   caps— está en [`recipes/skill-authoring.md`](./recipes/skill-authoring.es.md).
3. Declara el id en `project.localSkills` de `navori.config.json`. Con eso `doctor` lo vigila (avisa si falta
   `<id>/SKILL.md`) y los engines de prosa lo listan en su índice de skills etiquetada `project-local`; en Claude
   el host lo descubre solo por su `description` (`CLAUDE.md` ya no lleva índice de skills, #1273).

**navori nunca escribe dentro de ese archivo.** No lleva bloque managed ni user-section: es tuyo
entero, y ningún render futuro lo va a tocar. Lo que navori aporta es indexarlo y cuidarlo:

| `doctor` te avisa | Para que puedas |
|---|---|
| `missingLocalSkills` | conectar el id declarado con su archivo, y recuperar la skill en el índice |
| `triggerlessSkills` | darle a una skill ya escrita la línea que le falta para activarse sola |

Ese segundo aviso es el de mayor retorno del set: una skill con buen contenido y sin trigger ya
hizo el trabajo difícil. Añadir un *"Usar cuando…"* la pone a funcionar.

## 3. Preset local

`navori preset init <id>` te deja `.navori/presets/<id>/` andando (manifest + `managed/stack.md` +
`skills/`) y cableado al config. La resolución es **local → bundled**, así que un preset local con
el id de uno oficial gana: es la vía limpia para adaptar un preset incluido a como trabaja tu
equipo, sin tocar el paquete.

El JSON del preset puede declarar `libraries: [<id de lib-skill>]`: las lib-skills que siempre implica, unidas con `project.libraries` al renderizar. Los ids que el registro del CLI no conoce se descartan con una advertencia, y el `id` del manifest debe coincidir con el nombre del archivo o el preset no carga.

Si solo quieres sumar lib-skills a *este* repo, sin preset, declara `project.extraLibraries: [<id de lib-skill>]` (y `extraLibraries` dentro de un workspace para ese workspace). Son ids tuyos: `update` nunca los toca, y se unen con los detectados y los del preset al renderizar. El valor de la raíz **no** se filtra a los workspaces: cada uno declara los suyos. Un id que el registro no conoce avisa en `render` y en `doctor`. Quitar una lib detectada o de preset por esta vía no está soportado.

Es el escalón indicado cuando el conocimiento es del **stack** y lo vas a querer igual en el
siguiente repo que lo use. Escríbelo una vez, cóbralo en todos.

## 4. Plugin — la envoltura de una herramienta externa

Aquí es donde navori conecta el harness con el mundo: un plugin envuelve un binario o un servidor
MCP y lo deja instalado, permisado, enganchado y documentado de una sola pieza. Los que
existen —`engram`, `acli`, `gh`, `tgrep`, `codegraph`— comparten esa forma: todos declaran
`externalTool.checkBinary`. Ése es el patrón a seguir, y es lo que hace que
`navori add <plugin>` pueda ofrecerte la instalación y que `doctor` sepa verificarla.

> **`codegraph` y `tgrep` son el sexto y el séptimo.** Se retiraron el 2026-09-15 y #838 los
> reintrodujo el 2026-09-16 con una integración nueva (routing de *Code discovery* entre
> discovery estructural y textual). La anatomía del diseño anterior —binario externo, servidor
> MCP, guard, hook de sesión y cinco inyecciones de doctrina— sigue documentada pieza por pieza
> en [`docs/research/tgrep-como-funcionaba.md`](research/tgrep-como-funcionaba.md).

Si lo que traes no tiene herramienta que instalar, tienes buenas noticias: es una skill o un bloque
managed, y esos escalones son bastante más rápidos de aterrizar.

Un `plugin.json` te da hasta seis piezas, y usas sólo las que necesites:

| Pieza | Qué te da |
|---|---|
| `externalTool` | binario a verificar + comando de instalación por plataforma (`darwin`/`linux`/`win32`; una clave fuera de esas tres falla al cargar) y `installDocs`, la URL oficial de instalación para la plataforma que no tenga comando. Opcional: `capabilityProbe` (`{args, mustContain, minVersion}`) declara que el binario debe soportar una flag que `--version` no reporta con fiabilidad (p. ej. una herramienta cuyo `--version` imprime un minor distinto al del paquete); `doctor`/`init` corren `args` y avisan si `mustContain` no aparece en la salida. A diferencia de `pinnedVersion` (exige igualdad exacta contra `--version`), `minVersion` es solo informativo — aparece en el mensaje pero nunca se compara contra la versión instalada. Opcional: `versionAdvisory` (`[{below, reason: {es, en}, ref?}]`) es un piso curado de versiones con problema conocido: si la instalada es `< below` (exclusivo; `below` es la primera versión corregida, `x.y.z` exacto), `doctor` avisa, sin red. Es solo informativo: nunca afecta el veredicto de salud ni `--strict`. Las tres son distintas: `pinnedVersion` exige igualdad exacta (avisa tanto por más nueva como por más vieja), `capabilityProbe.minVersion` solo se muestra y `versionAdvisory.below` es el piso de versiones con problema conocido. Convención: agrega una entrada solo con un `ref` upstream (issue/release); `reason` exige `es` y `en`; si actualizar no basta para limpiar el estado, pon el remedio en `reason` (engram: volver a correr `engram setup codex`). Se reportan todas las entradas que coincidan; un prerelease de la versión corregida cuenta como corregido. Opcional: `latestRelease` (`{source, id, notify?}`) opt-in al aviso "hay versión más nueva en el release upstream" (#1244). Incompatible con `pinnedVersion` — si ambos están presentes, el load falla. La consulta ocurre en un worker detached, una vez por día por herramienta, contra `api.github.com/repos/<id>/releases/latest` (si `source: github`) o `registry.npmjs.org/<id>/latest` (si `source: npm`), sin token; solo se guardan versiones estables en formato `x.y.z` (v prefijo permitido, cualquier otra cosa se marca como "unparseable" en `doctor` y nunca notifica). El aviso aparece en la sesión de arranque si cabe en el presupuesto, o como un puntero a `navori doctor` si no. `notify` es el nivel mínimo de cambio que dispara el aviso: `major` (default `minor`), `minor` o `patch`. Host tools (Claude Code, Codex, pi) no se vigilan porque auto-notifican. Cuando agregues el campo, bumpeá la versión del manifest (`version` en `plugin.json`) |
| `managed[]` | bloque(s) inyectados en `CLAUDE.md` |
| `settingsFragment` | los permisos que tu herramienta necesita, ya puestos |
| `scripts[]` | archivos copiados a `.claude/scripts/` |
| `hooks[]` | hooks registrados por evento (`SessionStart`, `PreToolUse`, …) |
| `skills[]` | assets propios **o** extensiones vía `injectInto` |

**`injectInto` es la pieza más elegante del formato.** Si tu plugin tiene doctrina para un agente
que ya existe, la inyecta dentro de ese archivo: el agente aprende tu herramienta sin que nadie
tenga que mantener una copia paralela. `engram` llega a cuatro destinos (`orchestrator`,
`implementer`, `reviewer`, `auditor`) sin aportar un solo asset nuevo —
cuatro agentes mejores por el precio de dos archivos de extensión.

Vale la pena medirlo: el archivo **compuesto** es lo que la sesión carga, y tiene su propio techo
(`maxWordsComposed`). Inyectar sale mucho más barato que duplicar, y ese techo está para que siga
siéndolo.

## 5. Core — lo que le sirve a todo el mundo

El listón es alto y por buena razón: lo que entra aquí se le renderiza a cada repo que instaló
navori. Un buen candidato es **cierto en cualquier repo, cualquier stack y cualquier engine**. Si
la frase necesita un *"si usas X"*, tienes un preset excelente; si necesita un *"en nuestro
equipo"*, tienes una user-section perfecta. Las tres son contribuciones reales — sólo viven en
capas distintas.

Cuando sí es universal, el camino está abierto: relee los invariantes y las no-metas de
`DIRECTION.md`, y si tu idea toca alguno, ábrela como spec en `specs/`. Una spec es precisamente
el lugar donde una idea grande consigue que la discutan en serio.

---

## Plataformas

- `navori.config.json` lista en `project.platforms` las plataformas para las que se renderiza el harness. `win32` es opt-in: un host Windows sin esa entrada rechaza el render con exit 69 y sin escribir nada.
- Windows nativo necesita Claude Code 2.1.295 o posterior, porque los hooks de comando corren con Git Bash. Una versión anterior o ausente se rechaza igual.
- El comando de instalación `externalTool` de un plugin se indexa por `darwin`, `linux` o `win32`. Los campos de hook y las reglas de Windows se describen en [architecture.md](architecture.es.md), sección 6.3.

## Las cuatro preguntas que hacen fuerte a una propuesta

Respóndelas antes de escribir y tu cambio entra con muy poca fricción. Son las mismas cuatro que
usa quien revisa.

## 1. ¿Dónde vive hoy este tema?

Abre el listado de skills que el host muestra en tu sesión (`CLAUDE.md` ya no lleva un bloque "Skills disponibles", #1273): ahí están los triggers de las skills core,
las de workflow, las de librería auto-detectadas y las del preset. Es el mejor minuto que vas a
invertir, porque muy seguido descubres que el tema ya tiene casa — y entonces tu aporte va a la
**user-section de esa skill** o a un `injectInto`, que es más rápido de escribir y llega con la
autoridad ya establecida.

Concentrar el conocimiento de un tema en un solo lugar es lo que hace que el agente responda igual
siempre. Cada vez que sumas a lo que ya existe, en vez de al lado, esa consistencia se refuerza.

## 2. ¿Cómo se relaciona con la dirección del proyecto?

`DIRECTION.md` declara diez invariantes y una lista de no-metas — el acuerdo que mantiene a navori
coherente entre versiones y entre repos. Alinearse con ellos es el atajo: una propuesta que se
apoya en un invariante se revisa en minutos.

Y si tu idea sí necesita mover uno, eso también tiene vía: se abre una spec. El proyecto cambia de
rumbo por specs, y esa puerta está abierta para quien traiga el argumento.

## 3. ¿Qué presupuesto ocupa y qué aporta?

Aquí hay números concretos, y saberlos te deja escribir con puntería:

- El contexto de arranque tiene **8000 bytes** (`NAVORI_CTX_BUDGET`, en
  `packages/core/core-assets/hooks/session-start-context.sh`). Lo que entra ahí lo lee el agente en
  cada sesión: es el espacio más valioso del harness. Lo que no cabe se degrada a un puntero
  *"léelo con `Read`"*, que sigue sirviendo, pero rinde menos.
- Cada skill tiene su cap de palabras por tipo, y `maxWords` te deja subirlo cuando la longitud
  está justificada — el override es explícito para que la razón quede escrita junto al número.
- Un bloque managed de `CLAUDE.md` se cobra en cada sesión de cada repo que lo tenga.

La pregunta que afina cualquier texto: *¿esto rinde más que lo que ocupa?* Un párrafo preciso suele
ganarle a una página, y el harness entero se beneficia.

## 4. ¿Es una implementación o una decisión?

Las dos son bienvenidas, y llegan mejor por separado. Si tu cambio mueve **cómo se decide** algo
—qué se delega, qué se renderiza always-on, qué escribe navori en el repo del usuario, qué permisos
trae el harness—, esa parte luce mucho más en una spec, donde se discute por su propio mérito. La
implementación después entra sola, porque la decisión ya está acordada.

---

## Checklist antes de mandar

Para (a), extender tu repo:

- [ ] Revisé el listado de skills de mi sesión y ya sé si el tema tiene casa o estrena una.
- [ ] Está en el escalón más barato que le sirve (user-section antes que skill; skill antes que preset).
- [ ] La `description` dice **cuándo** usarlo, no sólo qué hace.
- [ ] `.claude/skills/<id>/SKILL.md` en forma directorio, y el id declarado en `project.localSkills`.
- [ ] `navori doctor` en verde.

Para (b), contribuir a navori — lo anterior más:

- [ ] Leí `DIRECTION.md` y sé con qué invariante se alinea mi cambio (o qué spec lo propone).
- [ ] Si extiende un asset existente, usa `injectInto` y suma a lo que ya hay.
- [ ] Respeta el cap de su tipo, o declara `maxWords` con la razón escrita al lado.
- [ ] El quality gate (`pnpm check`) queda verde, y el re-render del espejo va en el mismo PR —
      los disparadores exactos están en [`../CONTRIBUTING.md`](../CONTRIBUTING.es.md).

## Si te toca revisar una propuesta

Cuatro preguntas, en orden, y en tono de conversación: casi siempre hay una versión de la idea que
sí entra, y encontrarla es el trabajo.

1. **¿Cuál es su capa natural?** (tabla de arriba)
2. **¿El tema ya tiene casa?** Si la tiene → user-section o `injectInto`, y llega más rápido.
3. **¿Con qué parte de la dirección se alinea?** Si propone moverla → una spec le hace justicia.
4. **¿Qué ocupa y qué devuelve?** Si entra al always-on, vale decir qué gana el lector a cambio.

## Referencias

- [`DIRECTION.md`](./DIRECTION.es.md) — objetivo, metas, no-metas e invariantes.
- [`recipes/skill-authoring.md`](./recipes/skill-authoring.es.md) — el contrato de un `SKILL.md`:
  frontmatter, tipos, caps y triggers.
- [`architecture.md`](./architecture.es.md) — cómo funciona el render, las 5 capas y los bloques managed.
- [`../crates/navori-core/src/render/mod.rs`](../crates/navori-core/src/render/mod.rs) — el sexto
  destino, y el más ambicioso: **agregar un engine**. Trae el contrato `EngineAdapter` y el
  checklist de spike, pensado justo para que un proveedor nuevo cueste una tabla declarativa.
- [`../CONTRIBUTING.md`](../CONTRIBUTING.es.md) — quality gate, re-render del espejo, commits y PRs.
