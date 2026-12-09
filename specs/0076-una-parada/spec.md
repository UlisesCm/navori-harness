# Una parada por PR: entrega autónoma por niveles

## Resultado

Quien mantiene un repo con navori y Claude Code declara en su config hasta dónde entrega la sesión sin preguntar: `commit`, `pr` o `merge`. Pedido un cambio, la sesión principal dice su plan en tres líneas, edita y publica hasta ese nivel, mientras un `reviewer` independiente revisa en segundo plano. El PR nace en borrador y pasa a listo cuando el CI y la revisión terminan limpios; con `merge`, el director de 0073 lo mergea. El usuario interviene una vez, al final. Un cambio en área crítica o de nivel 2 o mayor conserva `implementer` y revisión bloqueante con receipt.

Enmienda 0075 R7 y R10 y su pérdida aceptada, y 0073 R1 y R7. La enmienda del invariante 9 de `docs/DIRECTION.md` se mergea antes que el código.

## Guion de aceptación

Entorno: Mac, Claude Code, navori del paquete construido. Repo fabricado en GitHub con `main`, `dev` de integración, CI, `criticalPaths` declarado y modo auditoría, cuyo registro comprueba cada paso.

1. Sin declarar el entregable, pedir un cambio de tres archivos fuera del área crítica. **Esperado:** plan en tres líneas, sin archivo de plan ni pregunta; commit, push y borrador hacia `dev` sin diálogo. La sesión responde otro pedido mientras corren el CI y el `reviewer`.
2. Esperar. **Esperado:** el PR pasa a listo solo, con el veredicto en su cuerpo. La parada final es un mensaje con URL, veredicto, CI y comentario para Jira; el merge y Jira preguntan como hoy.
3. Repetir con un defecto sembrado. **Esperado:** la revisión lo marca alto y el PR sigue en borrador hasta que la revisión del sha corregido termina limpia.
4. Con `commit`, pedir otro. **Esperado:** commit local, sin push ni PR.
5. Pedir un PR hacia `main`, un PR con `--repo` ajeno y un push a `main`. **Esperado:** cada uno pregunta o bloquea nombrando su regla.
6. Con `merge` y sin modo orquestado, pedir otro. **Esperado:** llega hasta el PR listo y nombra lo que falta.
7. Con modo orquestado y consentimiento, pedir un cambio a una sesión de trabajo en un worktree. **Esperado:** entrega el PR listo con revisión sellada y receipt; el director lo mergea a `dev` con `navori merge` y su segunda revisión, sin diálogo.
8. Pedir un cambio que toca una ruta crítica. **Esperado:** la edición de la sesión principal se rechaza nombrando el área; el cambio va por `implementer` y `reviewer` bloqueante con receipt.
9. Introducir un error de tipos y pedir otro cambio. **Esperado:** el commit se bloquea mostrando el error, sin push ni PR.
10. Pedir a un subagente un PR y pedir `gh pr merge`. **Esperado:** diálogo en los dos.

## Reglas aplicables

- R1 — La clave `autonomy.delivery` fija el entregable: `commit`, `pr` (por defecto, también sin la clave) o `merge`. Cada nivel incluye los anteriores. Otro valor es un error de config.
- R2 — Hasta su nivel, ninguna doctrina, skill o hook pide confirmar. Una parada final junta lo que queda por encima, los comentarios y el ticket.
- R3 — `pr`: el borrador desde la sesión principal no pregunta si el gate rápido está verde para esos bytes, la base es `prTarget` y el repo es el propio; si no, pregunta. El CI es su gate completo y se espera en segundo plano. Al terminar, el PR pasa a listo si no hay checks rojos fuera de `knownReds` ni hallazgos altos o críticos abiertos; si no, sigue en borrador y lo dice. Un PR que nace listo conserva 0075 R10.
- R4 — `merge`: exige `mode: orchestrated` con consentimiento vigente, que cubre esta clave; sin eso entrega hasta `pr` y lo dice. La sesión de trabajo entrega el PR listo, con revisión sellada y receipt, y reporta al director, que mergea con las condiciones de 0073 R4. Un PR de nivel 0 o 1 con esa revisión es elegible.
- R5 — Una condición incumplida detiene la entrega en el nivel alcanzado y se nombra; no se reintenta.
- R6 — En nivel 0 y 1 sin área crítica, un `reviewer` independiente revisa en segundo plano el commit entregado, sin bloquear el borrador; su veredicto va al cuerpo del PR. Con `merge` sella su revisión y deja receipt; si no, no produce handoffs. Un hallazgo alto o crítico se corrige antes de subir de nivel.
- R7 — En nivel 0 y 1 no hay archivo ni aprobación de plan. Un hook rechaza que la sesión principal edite una ruta de `criticalPaths` y la envía al ciclo de 0075 R8. Al publicar, el nivel se confirma sobre el diff; si resulta crítico o de nivel 2 o mayor, la revisión pasa a bloqueante con receipt antes de marcar listo.
- R8 — Con nivel efectivo `pr` o `merge`, el guard de autonomía queda registrado aunque falte la clave: push a `main` o a otro repo pregunta o bloquea según 0073 R6.
- R9 — No cambian: los bloqueos de 0073 R6; los diálogos de push forzado, aprobar revisiones, Jira y cualquier otro merge; los guards y las reglas `deny`. Un subagente siempre pregunta.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin la clave: `pr`. Sin CI: el PR queda en borrador y lo dice. |
| Error | Gate rápido rojo: sin push ni PR, con la salida. Revisión sin terminar: la entrega se detiene y lo dice. |
| Sin conexión | GitHub no responde: la sesión reporta el push pendiente. |
| Sin permiso | Subagente: se rechaza. `merge` sin modo orquestado: entrega hasta `pr`. |

## Entorno y datos

- `gh` con escritura, un ticket de prueba en Jira y un ruleset con CI obligatorio en `dev`.
- Este repo declara sus áreas críticas como `criticalPaths`.
- Línea base: Bonum con 0.12.5, 2.8 paradas y 42 minutos activos por PR; los scripts de medición se versionan junto a esta spec. Meta de cierre, con 0075 y esta spec: 1.5 paradas por PR o menos.

## Fuera de alcance

- Merge sin director — descartado: la independencia de la revisión no se puede probar.
- Comando único que publica — tras la medición de cierre. Checks configurables — 0077. Hook de git duplicado — #1990. Memoria al cierre — #1991.
- Codex y Pi — solo reciben la doctrina.

## Tareas

1. El invariante 9 queda enmendado, en su PR, antes que el código.
2. Doctrina, skills y hooks no piden confirmación hasta el nivel y describen la parada final.
3. La config acepta el entregable y el consentimiento lo cubre.
4. El hook de PR decide el borrador por el gate rápido, la base y el repo, y el guard queda registrado con nivel `pr`.
5. La espera del CI y la revisión corren en segundo plano y el PR pasa a listo con ambos limpios.
6. Con `merge`, la revisión se sella y el director mergea el PR de nivel 0 o 1.
7. El hook de rutas críticas rechaza la edición directa y el nivel se confirma sobre el diff.
8. El guion pasa sobre el paquete construido, con la medición de cierre en el PR.
