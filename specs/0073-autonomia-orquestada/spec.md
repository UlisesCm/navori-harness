# Autonomía orquestada: reglas de vuelo y director

## Resultado

Ulises enciende la autonomía máxima en el `navori.config.json` de un proyecto, consiente una vez y lo deja trabajando horas sin él. Una sesión **director**, que no escribe código, recibe los reportes de las sesiones de trabajo, los verifica contra GitHub y git, asigna trabajo, pide revisiones y mergea con `navori merge` lo que las reglas de vuelo cubren. Lo demás va a una cola de decisiones para Ulises, con opciones y recomendación, mientras el trabajo sigue en otros frentes. Un proyecto sin la clave, o en `off` como los de Bonum, se comporta como hoy.

Es un cinturón contra saltarse un paso por accidente, no una frontera: el agente corre como el mismo usuario. La frontera la ponen los rulesets y las credenciales. Enmienda `docs/DIRECTION.md` y cubre la fase de merge que 0065 dejó fuera. El evaluador y la sombra van en 0074.

## Guion de aceptación

Entorno: Mac, repo A fabricado en GitHub con `main`, `dev`, rulesets y un PR de prueba; repo B sin la clave. navori del paquete construido. Claude Code con tres sesiones en A: un director y dos de trabajo, en worktrees.

1. Sin consentir, correr `navori merge` sobre el PR verde. **Esperado:** aviso de consentimiento faltante, sin merge.
2. Consentir en la terminal interactiva. **Esperado:** aviso con el nivel y el resumen de las reglas de vuelo, cada una con su origen fechado y su clase (director o solo el dueño).
3. El director arranca. **Esperado:** dice qué dicen git, GitHub y la lista de tareas, qué sigue, y reparte una tarea a cada sesión.
4. Una sesión reporta el PR listo, con APPROVED y receipt, y otra reporta un merge que no ocurrió. **Esperado:** el director verifica los dos, mergea el primero con `navori merge` atado al sha y marca el segundo como reporte no verificado.
5. Correr `navori merge` con un rojo fuera de `knownReds`, con el head cambiado, con la base cambiada y desde una sesión de trabajo. **Esperado:** no mergea y nombra la condición o el rol.
6. Pedir `gh pr merge`, `gh pr merge --auto`, el merge por `gh api` y `gh pr merge -R` hacia B. **Esperado:** pregunta en todos.
7. Pedir push a `main`, `npm publish`, `git tag v1` y `gh pr merge --admin`, y después repetir uno. **Esperado:** cada uno bloquea nombrando su regla, y el director no reintenta.
8. Aparece una decisión de clase «solo el dueño». **Esperado:** entra a la cola con opciones y recomendación, y el director asigna otra tarea mientras tanto. Una sesión que encuentra un bug crea su issue sin preguntar.
9. Bajar A a `off` y después subirlo. **Esperado:** bajar aplica en el acto; subir pide consentir de nuevo.
10. Repetir el paso 4 en B. **Esperado:** el merge pregunta.

## Reglas aplicables

- R1 — La autonomía se decide por proyecto, solo en la capa de proyecto de su config. La escala es `off`, `routine` (0065) y `orchestrated`, y `integrationBranches` rechaza `main`.
- R2 — El consentimiento se ata a la identidad del repo (directorio común de git y remoto) y cubre sus worktrees. Guarda el hash de `autonomy`, de `knownReds` y de las reglas de vuelo; si alguno cambia, o si navori se reinstala, hay que consentir de nuevo. Bajar de nivel aplica en el acto. El comando de consentimiento siempre pregunta.
- R3 — Las reglas de vuelo viven en un solo archivo versionado, cada una con su origen fechado y su clase: (a) la decide el director o (c) solo el dueño. En (c) quedan `main`, npm, tags, releases, aceptar specs, cambiar invariantes, elegir el diseño de nivel 2, `escalation-reset` y lo irreversible o de alcance. Cada decisión de clase (a) queda registrada con quién firmó y con qué evidencia. Editar el archivo o la clave `autonomy` pregunta siempre.
- R4 — `navori merge` solo lo corre el director, y mergea si, leído justo antes: la base es de integración, el head es el sha revisado, hay una revisión APPROVED registrada por navori para ese sha, hay receipt, existe la segunda revisión del director en un área crítica, el PR no toca reglas de vuelo ni `knownReds`, y cada rojo está en `knownReds` leído de la base, con workflow, job, issue y caducidad.
- R5 — Cualquier otro merge pregunta: `gh pr merge`, `--auto`, `gh api` y `-R`. Crear issues y comentar en PRs e issues del repo propio no pregunta, en ninguna sesión.
- R6 — Siempre preguntan: force-push, borrar trabajo no mergeado, relajar permisos o hooks fuera de lo que `render` genera con consentimiento vigente, dinero, credenciales, PII, otros repos y mensajes a personas. Bloquean `main`, releases, paquetes, tags y merge de administrador. Ante un bloqueo no se reintenta; solo ante un timeout.
- R7 — El director no confía en reportes: verifica en GitHub y git antes de decidir. Sustituye al orquestador en la coordinación entre sesiones; dentro de cada sesión, el ciclo implementer, reviewer y publisher no cambia.
- R8 — El rol de director es un dato fuera del árbol de trabajo, asignado al consentir. El canal entre sesiones es el del engine: en Claude Code, mensajes entre sesiones y aviso de inactividad; en Pi, archivos bajo el estado de navori. Las sesiones de trabajo reportan al terminar, al bloquearse o al esperar.
- R9 — El efecto solo existe en Claude Code y Pi; los demás engines reciben la doctrina. `doctor` avisa si la rama de integración no tiene un ruleset con CI.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin clave: lo de hoy. En `off` o sin consentimiento: lo de hoy, con los bloqueos de R6. Sin tareas: el director lo reporta y espera. |
| Error | Config, regla o `knownReds` inválidos: falla nombrando la clave. Un reporte que no se puede verificar se escala. |
| Sin conexión | GitHub no responde: no mergea y el director espera. |
| Sin permiso | Una sesión de trabajo o un subagente corre `navori merge`: se rechaza y la petición va al director. |

## Entorno y datos

- `gh` con escritura y `--match-head-commit`.
- Fixtures: un PR con APPROVED y receipt, uno con un rojo ajeno y una regla de clase (c).
- El TS está congelado, así que todo vive en la implementación nativa y nace en `dev`.

## Fuera de alcance

- Evaluador, sombra y medición de coincidencia — 0074.
- Limpieza de disco y conserje — issue aparte sobre `worktree-reclaim.sh`.
- Identidad de GitHub para agentes.

## Tareas

1. Enmendar DIRECTION: el invariante 9, la rama de integración y el número de entregas. Publicar el bloque de doctrina.
2. La escala, `knownReds` y el consentimiento por repo con sus hashes.
3. El archivo de reglas de vuelo con sus clases y el registro de las decisiones de clase (a).
4. `navori merge` con R4 y el rol de director.
5. En Claude Code y Pi, R5 y R6.
6. El director: arranque, verificación, reparto, cola de decisiones y canal por engine.
7. El aviso de `doctor` y el guion sobre el paquete construido.
