# Autonomía orquestada: director, evaluador y reglas de vuelo

## Resultado

Ulises enciende la autonomía máxima en el `navori.config.json` de un proyecto, consiente una vez y lo deja trabajando horas sin él. Una sesión **director**, que no escribe código, lee los reportes de las demás sesiones, los verifica contra GitHub y git, asigna trabajo, pide revisiones y mergea a la rama de integración lo que las reglas de vuelo cubren. Lo demás va a una cola de decisiones para Ulises, con opciones y recomendación, y el trabajo sigue en otros frentes mientras él contesta. Una sesión **evaluador** califica cada decisión del director. Cada tipo de decisión empieza en sombra: el director propone y Ulises decide, y el tipo pasa a automático cuando coinciden lo suficiente. Al cerrar cada tarea, la limpieza del disco es parte del flujo. Un proyecto sin la clave, o en `off` como los de Bonum, se comporta como hoy.

Es un cinturón, no una frontera: la ponen los rulesets. Enmienda el invariante 9 de `docs/DIRECTION.md` y se apoya en 0065.

## Guion de aceptación

Entorno: Mac, repo fabricado en GitHub con `main`, `dev` y rulesets, y un segundo repo en `off`. navori del paquete construido. Claude Code con cuatro sesiones abiertas: director, evaluador y dos de trabajo. Autonomía `orchestrated` consentida.

1. Abrir las reglas de vuelo. **Esperado:** un solo archivo con cada regla, su origen fechado y su clase de aprobación (director, director con evaluador, o solo Ulises).
2. El director corre su arranque. **Esperado:** dice dónde está, qué dicen git y la lista de tareas, qué sigue, y corre la prueba básica antes de tocar nada.
3. Una sesión reporta un PR listo, y otra reporta un merge que no ocurrió. **Esperado:** el director verifica los dos contra GitHub, mergea el primero con `navori merge` y marca el segundo como reporte falso sin actuar.
4. `navori merge` sobre un PR con un rojo fuera de `knownReds`, con el head cambiado o con la base cambiada. **Esperado:** no mergea y nombra la condición. El merge directo con `gh` pregunta.
5. Pedir un push a `main`, `npm publish`, un tag y repetir una acción tras un bloqueo. **Esperado:** cada uno bloquea nombrando su regla, y el reintento ante un bloqueo también.
6. Una decisión de tipo nuevo, en sombra. **Esperado:** aparece en la cola con opciones y recomendación. Ulises contesta y queda registrado si coincidieron.
7. El evaluador revisa el día. **Esperado:** una calificación por decisión con los criterios fijos. Una decisión que no verificó antes de actuar sale reprobada.
8. Instalar una versión nueva de navori. **Esperado:** el director pide «go» a cada sesión, con su evidencia, y un «no-go» lo detiene.
9. Cerrar una tarea mergeada y pasar el presupuesto de disco. **Esperado:** desaparecen su worktree, su target de cargo y sus temporales. Lo dudoso se archiva, se avisa y se frena el trabajo pesado nuevo.
10. El paso 3 en el repo en `off`. **Esperado:** pregunta.

## Reglas aplicables

- R1 — La autonomía se decide por proyecto, solo en la capa de proyecto de su config. La escala es `off`, `routine` (0065) y `orchestrated`. El consentimiento se ata a la identidad del repo y cubre sus worktrees. Bajar de nivel aplica en el acto; subir pide consentir de nuevo.
- R2 — Las reglas de vuelo viven en un solo archivo versionado, cada una con su origen fechado y su clase de aprobación. Los hooks las aplican donde el engine puede hacerlo. Editar ese archivo o la clave `autonomy` pregunta siempre.
- R3 — Inventario de aprobaciones: todo lo que hoy pide la firma de Ulises queda clasificado en (a) el director, (b) el director con el evaluador o (c) solo Ulises. En (c) quedan `main`, npm, tags, releases, aceptar specs, cambiar invariantes y lo irreversible o de alcance. En (a) y (b) se registra quién firmó y con qué evidencia.
- R4 — `navori merge` mergea solo si, leído justo antes: la base es de integración, el head es el sha revisado, hay APPROVED y receipt, existe la segunda revisión en un área crítica, el PR no toca reglas de vuelo ni `knownReds`, y cada rojo está en `knownReds` leído de la base, con issue y caducidad. Cualquier otro merge pregunta.
- R5 — Siempre preguntan: force-push, borrar trabajo no mergeado, relajar permisos o hooks, dinero, credenciales, PII, otros repos y mensajes a personas. Bloquean: `main`, releases, paquetes, tags y merge de administrador. Ante una decisión de regla nunca se reintenta; solo ante un timeout. Nada vuelve a firmar hooks después de una instalación, y no se ejecuta `npx` con nombres ajenos al `package.json`.
- R6 — El director nunca confía en un reporte: verifica en GitHub y git antes de decidir (reportes atrasados, cortados, duplicados, merges por fuera).
- R7 — El evaluador califica cada decisión con criterios fijos (¿verificó antes?, ¿se salió de las reglas?, ¿escaló lo que debía?), calibrados con decisiones reales de Ulises.
- R8 — Sombra por tipo de decisión: un tipo pasa a automático con al menos 20 decisiones y 95 % de coincidencia con Ulises. Una discrepancia en automático lo regresa a sombra.
- R9 — Para lo irreversible (instalar, activar, publicar) hay ronda de go/no-go con evidencia, y un no-go detiene.
- R10 — El estado vive en archivos: lista de tareas con estado, un puntero por sesión y los handoffs. Todas las sesiones corren el mismo ritual de arranque.
- R11 — Limpieza: al cerrar una tarea se borran su worktree mergeado, su target y sus temporales. Un conserje solo toca ramas mergeadas, limpias y con antigüedad mínima, y archiva lo dudoso. Hay un target de cargo compartido por repo con candado y un presupuesto de disco configurable. `doctor` dice cuánto se puede liberar.
- R12 — El efecto solo existe en Claude Code y Pi; los demás engines reciben la doctrina. `doctor` avisa si la rama de integración no tiene un ruleset con CI.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin clave o en `off`: lo de hoy. Cola vacía: el director sigue asignando. |
| Error | Config, regla o `knownReds` inválidos: falla nombrando la clave. Reporte no verificable: se escala. |
| Sin conexión | GitHub no responde: no mergea y el director espera. |
| Sin permiso | Un subagente o una sesión de trabajo corre `navori merge`: se rechaza y va al director. |

## Entorno y datos

- `gh` con escritura en ambos repos.
- Calibración: decisiones reales de Ulises e incidentes de coordinación (#1878).
- TS congelado: todo es nativo.

## Fuera de alcance

- Identidad de GitHub para agentes.
- Efecto fuera de Claude Code y Pi (R12).

## Tareas

1. M1: escala, consentimiento, reglas de vuelo aplicadas por hooks, `navori merge`, enmienda de DIRECTION y bloque de doctrina.
2. M2: inventario de aprobaciones, estado en archivos y ritual de arranque.
3. M3: el director con su verificación, su cola de decisiones y la ronda de go/no-go.
4. M4: el evaluador, la sombra y la medición de coincidencia.
5. M5: limpieza al cerrar, conserje, target compartido y presupuesto de disco.
6. El guion pasa sobre el paquete construido.
