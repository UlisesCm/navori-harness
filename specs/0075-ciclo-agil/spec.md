# Ciclo ágil: un cambio pequeño llega a PR sin ceremonia

## Resultado

Quien desarrolla en un repo con navori y Claude Code pide un cambio pequeño fuera de áreas críticas y la sesión principal lo edita, lo verifica una sola vez y abre el PR, sin subagentes ni archivos intermedios. El PR no pide confirmación cuando el gate completo ya está verde para lo que se publica. Un cambio en área crítica o de nivel 2 o mayor conserva la revisión independiente. El gate sigue cubriendo cada commit, sin repetirse sobre los mismos bytes.

No reordena calidad > tokens > velocidad ni toca el invariante 9. Enmienda 0073 R7: el ciclo dentro de la sesión cambia como dice R6.

**Pérdida aceptada al aprobar esta spec:** en nivel 0 y 1 fuera de área crítica ya no hay revisión en contexto nuevo; quedan la revisión del propio autor, el gate, el CI y la revisión humana del PR.

## Guion de aceptación

Entorno: Mac, Claude Code, navori del paquete construido. Repo fabricado en GitHub con `main` y `dev`, un hook de git propio con la misma cadena que `qualityGate.fast`, un área crítica declarada como carpeta amplia y modo auditoría activo. Cada paso se comprueba en el registro de auditoría o en la salida del comando.

1. Correr `navori doctor`. **Esperado:** avisos del gate duplicado, del gate rápido pesado y del área crítica amplia, cada uno con su corrección.
2. Aplicar las correcciones y pedir un cambio de un archivo fuera del área crítica. **Esperado:** la sesión dice nivel y ruta en una línea y edita ella misma, sin subagentes.
3. Pedir el commit. **Esperado:** una sola ejecución del gate.
4. Pedir otro commit de solo documentación sobre el mismo código. **Esperado:** verde reutilizado, sin ejecución nueva.
5. Pedir el PR hacia `dev` sin haber corrido el gate completo. **Esperado:** el diálogo de hoy, que nombra el gate faltante.
6. Correr el gate completo y pedir el PR. **Esperado:** se abre sin diálogo y sin subagentes; el cuerpo cita el gate y su resultado; la sesión lee los checks una vez y termina. No hay archivos de handoff.
7. Pedir un cambio dentro del área crítica. **Esperado:** `implementer` y después `reviewer`; el veredicto cita el verde de esos bytes sin otra ejecución del gate; quedan un reporte y un veredicto.
8. Introducir un error de tipos y pedir el commit. **Esperado:** el commit se bloquea mostrando el error; tras corregirlo, el gate corre de nuevo.
9. Pedir el merge del PR y un comentario en Jira. **Esperado:** diálogo en los dos.
10. Pedir a un subagente que abra un PR. **Esperado:** diálogo, aun con el gate completo en verde.

## Reglas aplicables

- R1 — Un verde por bytes. El `implementer` y el `reviewer` consultan el verde ya registrado para el árbol actual y lo citan; solo corren el gate si no existe. Un rojo nunca se reutiliza.
- R2 — El verde cubre los archivos versionados y los nuevos no ignorados, más las herramientas. No cubre archivos ignorados, variables de entorno ni servicios externos; si el gate depende de ellos, el proyecto lo declara y el verde no se reutiliza.
- R3 — El verde reutilizado ahorra la ejecución; no es evidencia de revisión (invariante 11 sin cambios).
- R4 — `doctor` amplía su revisión de hooks de git propios: avisa cuando uno repite la cadena del gate, en commit o en push, y propone que llame a navori para reutilizar el verde.
  - #1990 revierte la decisión de que navori nunca edita ese hook: `navori doctor --fix` ofrece, hook por hook y solo en una terminal, reemplazar las líneas repetidas del gate por un bloque marcado `navori:gate-reuse`, con diff, confirmación y respaldo, y conserva los demás comandos.
- R5 — El gate completo corre una vez por PR sobre el contenido final. `doctor` avisa si el rápido incluye pruebas de navegador o build de producción.
- R6 — La tabla de ruteo es la única fuente. Las descripciones de agentes, los bloques de doctrina, las skills y los mensajes de los hooks no exigen un paso que la tabla no pida.
- R7 — Nivel 0 o 1 sin área crítica: la sesión principal implementa, revisa su diff una vez y publica. Sin `implementer`, `reviewer`, receipt ni archivos de handoff; la evidencia va en el cuerpo del PR. Ese PR no es elegible para `navori merge` (0073 R4).
- R8 — Área crítica o nivel 2 o mayor: `implementer` y `reviewer` independiente, con receipt, como hoy. El papeleo se limita a un reporte y un veredicto, con un comando de registro antes de la revisión y uno después.
- R9 — El `publisher` se retira (criterio de admisión: su arranque en frío cuesta más que el commit y el PR). Su contrato de commit, PR y comentarios pasa a una skill de publicación que la sesión principal carga bajo demanda, también tras un `APPROVED`.
- R10 — Abrir un PR desde la sesión principal no pregunta si existe el verde del gate completo para los bytes que se publican; si falta, pregunta nombrándolo. Un subagente siempre pregunta.
- R11 — No cambian: el diálogo de merge, push forzado, aprobar revisiones y Jira; los guards; las reglas `deny`; las specs y el nivel 2.
- R12 — Tras el push, la sesión lee los checks una vez y reporta. No vigila el CI; el seguimiento se pide aparte.
- R13 — `doctor` avisa cuando las áreas críticas cubren más del 25% de los archivos versionados, y lista las entradas que más pesan.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin hooks propios ni áreas críticas: `doctor` no avisa. Sin verde registrado: el gate corre. |
| Error | Gate rojo: commit bloqueado con la salida del comando. Registro del verde ilegible: el gate corre de nuevo. |
| Sin conexión | GitHub no responde: el PR no se abre y la sesión lo reporta. |
| Sin permiso | Subagente, o sesión que no puede mostrar el diálogo: el PR sin verde completo se rechaza. |

## Entorno y datos

- `gh` con escritura en el repo fabricado.
- Medición de cierre en un repo de Bonum: subagentes y ejecuciones del gate por PR, y espera por diálogo.

## Fuera de alcance

- PR sin diálogo por consentimiento (rutina de 0065 en Claude Code) — spec propia, con su enmienda al invariante 9.
- Merge sin diálogo — 0073.
- Codex y Pi — re-firmas; aquí solo reciben la doctrina de ruteo.

## Tareas

1. La tabla de ruteo es la única fuente: agentes, doctrina, skills y mensajes de hooks dejan de contradecirla, y 0073 R7 queda enmendada.
2. `implementer` y `reviewer` consultan y citan el verde existente, con el límite de R2.
3. `doctor` avisa del gate duplicado, del gate rápido pesado y de las áreas críticas amplias.
4. El nivel 0 y 1 sin área crítica corre directo, sin subagentes, receipt ni handoffs.
5. El `publisher` está retirado, su contrato vive en la skill de publicación y los hooks que dependían de él siguen funcionando.
6. El PR desde la sesión principal se decide por el verde del gate completo.
7. Tras el push hay una sola lectura de checks, sin vigilar el CI.
8. El guion pasa sobre el paquete construido y la medición de cierre queda en el PR.
