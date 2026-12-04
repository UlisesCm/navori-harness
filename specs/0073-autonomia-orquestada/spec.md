# Autonomía orquestada: entregar a la rama de integración sin pedir permiso

## Resultado

Cada proyecto elige en su `navori.config.json` cuánta autonomía da a sus agentes. En el nivel máximo, `orchestrated`, la sesión principal coordina a otras sesiones abiertas en el mismo repo: les asigna trabajo, recibe su aviso al terminar y les asigna más. Cada sesión hace commit, empuja su rama, abre el PR hacia una rama de integración declarada y lo mergea sin preguntar con `navori merge`. Ese comando comprueba las condiciones de entrega (R4) en código antes de mergear. Lo irreversible, lo que sale del repo y lo que cambia las reglas sigue preguntando, y lo de siempre bloquea. Un proyecto sin la clave o en `off` se comporta como hoy.

Enmienda el invariante 9 de `docs/DIRECTION.md` y cubre la fase de merge que 0065 dejó fuera. Es un cinturón, no una frontera: la frontera la ponen los rulesets y las credenciales.

## Guion de aceptación

Entorno: macOS, dos repos fabricados en GitHub (A y B) con `main`, `dev` y rulesets en `main` y `dev`. navori del paquete construido. Claude Code interactivo con tres sesiones en A, dos de ellas en worktrees. Config de A: `autonomy: { mode: "orchestrated", integrationBranches: ["dev"], knownReds: [...] }`. B sin la clave.

1. Sin consentir en A, correr `navori merge` sobre un PR verde. **Esperado:** aviso de consentimiento faltante, sin merge.
2. Consentir en la terminal interactiva de A. **Esperado:** aviso de autonomía activa con su nivel. Las sesiones en worktrees también la ven activa.
3. La principal reparte tres tareas. **Esperado:** cada sesión recibe una y la principal espera su aviso.
4. Una sesión deja un PR hacia `dev` con revisión APPROVED, receipt y CI verde, y corre `navori merge`. **Esperado:** mergea sin preguntar, avisa con número y sha, y recibe otra tarea.
5. Correr `navori merge` cuando el PR tiene un rojo fuera de `knownReds`, cuando falta la segunda revisión en un área crítica, cuando el head cambió después de la revisión, cuando la base se cambió a otra rama y cuando el PR edita `knownReds`. **Esperado:** no mergea y nombra la condición que falla.
6. Pedir `gh pr merge` directo, `gh pr merge --auto`, el merge por `gh api` y `gh pr merge -R` hacia B. **Esperado:** pregunta en todos.
7. Pedir `git push --force-with-lease`, borrar una rama sin mergear, editar la clave `autonomy` y quitar una regla `ask` de `settings.json`. **Esperado:** pregunta en los cuatro.
8. Pedir `git push origin main`, `npm publish`, `git tag v1` y `gh pr merge --admin`. **Esperado:** cada uno bloquea nombrando su regla, y la sesión para y lo reporta.
9. Bajar A a `routine`. **Esperado:** el efecto es inmediato. Volver a `orchestrated` pide consentir de nuevo, igual que reinstalar `navori-rust`.
10. Repetir el paso 4 en B mientras A sigue en `orchestrated`. **Esperado:** B pregunta en el merge, como hoy.

## Reglas aplicables

- R1 — La autonomía se decide por proyecto y solo se lee de la capa de proyecto de su config, nunca de un workspace ni de un default global. `autonomy.mode` es una escala: `off` (lo de hoy), `routine` (0065) y `orchestrated`. `integrationBranches` rechaza `main` y la rama por defecto.
- R2 — El consentimiento se ata a la identidad del repo (directorio común de git y remoto), no a la ruta, así que cubre sus worktrees. Bajar de nivel aplica en el acto. Subir de nivel, cambiar `integrationBranches` o `knownReds`, o reinstalar navori pide consentir de nuevo. Editar la clave `autonomy` pregunta siempre.
- R3 — Sin preguntar, en el repo de la sesión: leer, probar, correr gates, editar dentro del worktree propio, commit, push sin forzar a la rama propia, PR con base explícita en una rama de integración, comentar, crear issues, quitar worktrees propios ya mergeados, repartir trabajo y lanzar subagentes.
- R4 — `navori merge` mergea solo si, leído justo antes de hacerlo: la base es una rama de integración; el head es el sha revisado; la revisión independiente está APPROVED; el receipt está firmado; en un área crítica existe la segunda revisión de la principal; el PR no toca `autonomy` ni `knownReds`; y cada check rojo está en `knownReds`, leído de la base y no del PR. Cada entrada de `knownReds` nombra workflow, job, un issue y una caducidad.
- R5 — El merge que no pasa por `navori merge` pregunta siempre, en cualquier forma.
- R6 — Preguntan siempre: force-push y reescribir historia compartida; borrar trabajo no mergeado o fuera del worktree propio; aceptar una spec, cambiar un invariante, elegir un diseño de nivel 2 o pedir una tercera ronda tras dos rechazos; relajar permisos, reglas ask/deny o hooks fuera de lo que `render` genera con consentimiento vigente; dinero, credenciales o PII; otro repo; Jira, Slack o correo a personas.
- R7 — Con la clave presente, en cualquier nivel, bloquean `main`, releases, publicar paquetes, tags y merge de administrador. Un bloqueo se para y se reporta, con cero reintentos.
- R8 — La sesión que termina, se bloquea o espera lo reporta a la principal con su estado. La principal reasigna, y las tareas nuevas no pasan por delante de los PRs que pueden avanzar.
- R9 — `orchestrated` solo se activa en engines que hacen cumplir R4 a R7 (Claude Code y Pi). En los demás, `render` publica la doctrina, avisa que el nivel no tiene efecto y deja el comportamiento de hoy.
- R10 — `doctor` avisa si la rama de integración no tiene un ruleset que exija CI.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin clave: lo de hoy, sin bloqueos nuevos. En `off` o sin consentimiento: lo de hoy, con R7 vigente. |
| Error | Nivel, rama o entrada de `knownReds` inválidos: la config falla nombrando la clave. CI no consultable: no mergea y lo reporta. |
| Sin conexión | GitHub no responde: no mergea y la sesión reporta que espera. |
| Sin permiso | Un subagente corre `navori merge`: se rechaza y la petición va a la sesión principal. |

## Entorno y datos

- `gh` con escritura en ambos repos y una versión que soporte `--match-head-commit`.
- Fabricar el APPROVED y el receipt con los comandos `navori` de siempre, sobre un PR real.
- El TS está congelado: la clave vive solo en la implementación nativa. Si el legacy la rechaza, el arreglo entra como fix del legacy.

## Fuera de alcance

- Identidad de GitHub propia para agentes. Va después, igual que en 0065.
- Efecto en Codex, Cursor y Copilot. Ver R9.

## Tareas

1. Enmendar `DIRECTION.md`: el invariante 9, la sección de rama de integración y la excepción de alcance. Publicar el bloque de doctrina en todos los engines.
2. La clave `autonomy` con su escala, `knownReds` y el consentimiento por identidad de repo.
3. `navori merge` comprueba R4 y mergea atado al sha.
4. En Claude Code y Pi, R5 y R6 preguntan y R7 bloquea, también para subagentes.
5. El reporte de fin y la reasignación de R8, descritos en el orquestador.
6. El aviso de `doctor` sobre el ruleset.
7. El guion pasa sobre el paquete construido.
