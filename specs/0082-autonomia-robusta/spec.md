# Autonomía robusta (0.13.3)

## Resultado

Quien deja un proyecto en autonomía orquestada con navori 0.13.3 da el consentimiento una vez por versión y trabaja desde worktrees sin perderlo. En Claude Code, el director entrega y mergea con `navori merge` sin caer en `gh pr merge`, y una entrega (PR, revisión, segunda revisión, merge y limpieza del worktree) no pide permiso al dueño salvo ante una decisión de clase (c).

Evidencia: auditoría del 18 dic 2026 sobre 325 transcripciones de Claude Code del 12 al 18 dic (0.13.2) y el código de `dev`.

- El consentimiento se borró desde worktrees, que no tienen `.navori/flight-rules.json` (#2144). La corrección de #2143 está en `dev`, no en el binario publicado.
- `navori merge` se intentó 24 veces y mergeó 4. Rechazos: consentimiento 7, recibo 3 (#2145: un recibo `gate=ci` siempre sale vencido), lease 1, segunda revisión 1, worktree 1. El director cayó en `gh pr merge` 109 veces, que siempre pregunta.
- `navori director log`, `report` y `queue add` están en `ask`: la segunda revisión y el reporte de cada entrega preguntan.
- 57 publicaciones empezaron con `cd <worktree> &&`; el hook de publicación no acepta ese prefijo y pregunta.
- Los worktrees se limpiaron a mano con `rm -rf` (57) y `git branch -D` (24), ambos en `ask`. La limpieza automática solo corre al cerrar la sesión.
- Sin medir: las transcripciones no registran los permisos aprobados, solo los rechazados.

## Guion de aceptación

Entorno: Mac, Claude Code en modo `auto` y navori del paquete construido desde la rama. Repo fabricado en GitHub con `dev` de integración, CI, `autonomy` en `orchestrated` con `delivery: merge`, flight rules en el checkout principal y un consentimiento dado con el binario 0.13.2 publicado.

1. Correr `navori autonomy status` en el checkout principal. **Esperado:** el consentimiento sale como de otra versión, con el comando para renovarlo; el archivo sigue ahí.
2. Renovar el consentimiento y crear dos worktrees: uno en una rama nueva y otro en una rama anterior a la clave `autonomy`. Correr `status`, `doctor` y `render` en cada uno. **Esperado:** `valid` en el nuevo y «no aplicado aquí» con motivo en el viejo; en el principal sigue `valid`.
3. Desde el checkout principal, con el gate completo verde en el worktree nuevo: `cd <worktree> && gh pr create --draft --base dev …` y luego `gh pr ready`. **Esperado:** no pregunta. Con `cd` a un enlace simbólico o a otro repo, pregunta.
4. Firmar el recibo con `--gate-ran ci` y esperar el CI verde del head. **Esperado:** `navori merge` acepta el recibo. Con un PR que además cambia el workflow de CI, se niega y pide el gate local.
5. El director registra la segunda revisión y reporta. **Esperado:** ninguno pregunta.
6. El director corre `navori merge`. **Esperado:** mergea sin preguntar. Con el CI del head en rojo, se niega y nombra el job.
7. Un subagente intenta `navori director log --rule second-review …`. **Esperado:** se rechaza.
8. El director corre la limpieza de worktrees. **Esperado:** quita los de PRs mergeados y su rama local sin preguntar; conserva y nombra uno con cambios sin commit y otro con un commit posterior al merge.
9. Abrir una sesión en el worktree viejo. **Esperado:** avisa que la rama no tiene la clave `autonomy` del checkout principal y cómo actualizarla.
10. Correr `navori autonomy status --log`. **Esperado:** lista los cambios de estado del consentimiento con fecha y componente.

## Reglas aplicables

- R1 — Lo que falta en un worktree enlazado no amplía nada ni borra el consentimiento; desde ahí solo borran el remoto y el directorio común. El checkout y el archivo ilegible solo borran desde el checkout principal, con la identidad resuelta sin degradar; un error de lectura distinto de «no existe» no concede nada y no borra.
- R2 — Un consentimiento de otra versión no concede nada y se conserva; `status` dice cuál es y cómo renovarlo.
- R3 — Un recibo `gate=ci` es vigente para `navori merge` solo si pasa la misma evaluación que `navori receipt ci`: sin rutas no confiables en el diff, `qualityGate` sin cambios y el run del workflow declarado verde en el head del PR. `merge` reutiliza esa evaluación. Los recibos con gate local conservan su regla.
- R4 — En Claude Code, `director log`, `report` y `queue add` no preguntan; el hook de autonomía sigue rechazándolos desde un subagente. Es una protección contra errores de un subagente, no contra uno que evada el hook a propósito, y la documentación lo dice. Pi y Codex conservan `ask`; `release` y `queue resolve` siguen preguntando. `doctor` avisa cuando el `claude` del PATH es anterior a 2.1.69, la versión que manda `agent_id` a los hooks; un host que deje de mandarlo no se detecta (#2167, decisión del dueño del 20 dic 2026).
- R5 — El hook de publicación acepta `cd <ruta> &&` solo si la ruta es absoluta y literal, y su forma canónica es un worktree del mismo repo. El gate se evalúa en ese worktree. Cualquier otra forma pregunta. Las implementaciones nativa y de shell coinciden.
- R6 — La limpieza de `worktree-reclaim` se puede invocar como comando. Quita un worktree solo si está limpio, sin commits sin subir, y si su PR está mergeado con el mismo head; luego borra la rama local. Corre solo desde el checkout principal en la sesión del director, nunca sobre el cwd. Sin `gh`, no actúa.
- R7 — El inicio de sesión y `doctor` avisan cuando el checkout está en una rama sin la clave `autonomy` del checkout principal.
- R8 — Los caminos que ya escriben el consentimiento (consentir, revocar, borrar) registran su cambio de estado fuera del repo, una vez por cambio y sin rutas absolutas. El registro es informativo, no es evidencia ante manipulación.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin clave `autonomy` o sin consentimiento: lo de hoy, y `status` dice cómo darlo. Sin worktrees mergeados: la limpieza lo dice. |
| Error | Consentimiento ilegible: se borra y se dice. CI rojo: `merge` nombra el job. |
| Sin conexión | GitHub no responde: `navori merge` y la limpieza no actúan. |
| Sin permiso | Un subagente registra una segunda revisión o corre `navori merge`: se rechaza. |

## Entorno y datos

- `gh` con escritura sobre el repo fabricado; un PR con CI verde, otro rojo y otro que cambia el workflow.
- Binario 0.13.2 publicado, para el consentimiento previo.

## Fuera de alcance

- Bloqueos de los guards posteriores a 0.13.2: auditoría propia.
- Relajar permisos en Pi y Codex.
- `routing-watch` intermitente: #2148.

## Tareas

Entregas: E1 (1, 7), E2 (2), E3 (3, 4), E4 (5, 6). Cada una es un PR.

1. El consentimiento sobrevive a worktrees, versiones y fallos de lectura (R1, R2; cierra #2144).
2. `navori merge` acepta recibos `gate=ci` con la evaluación de `receipt ci` (R3; cierra #2145).
3. El director registra, reporta y encola sin preguntar en Claude Code (R4).
4. El hook de publicación acepta `cd` a un worktree del mismo repo (R5).
5. Comando de limpieza de worktrees mergeados (R6).
6. Aviso de rama sin la clave `autonomy` (R7).
7. Registro de cambios de estado del consentimiento (R8).
8. El guion pasa sobre el paquete construido.
