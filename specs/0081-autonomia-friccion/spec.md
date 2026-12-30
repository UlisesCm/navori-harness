# Autonomía sin fricción (0.13.2)

## Resultado

Quien deja un proyecto en autonomía orquestada con navori 0.13.2 lo ve avanzar sin volver a pedirle permiso entre pasos ya cubiertos, y el director mergea con `navori merge` aunque el repo tenga checks de apps externas en rojo declarados en `knownReds`. Los subagentes ya no pierden turnos porque un guard lee como shell un heredoc que ningún shell ejecuta.

Evidencia: auditoría del 15 dic 2026 sobre las transcripciones de Claude Code del 11 al 15 dic (0.13.1), reproducida con `dev`.

- `guard-destructive` bloqueó 260 comandos por «could not parse the quoting» y con `dev` siguen 215: heredocs con delimitador entre comillas cuyo cuerpo es Python, TypeScript o Markdown con un apóstrofo.
- `subagent-no-background` bloqueó 69 por `&`; en la mayoría el `&` estaba en el cuerpo de un heredoc (`&str` de Rust, `$&` de Perl). Con `dev` siguen los 69.
- En leovidal-Galerias, `navori merge` rechazó cada PR por «Workers Builds», un check de la app de Cloudflare sin workflow que `knownReds` no puede declarar. El director pasó a `gh pr merge`, que pregunta cada vez.
- Ese director cerraba sus turnos con «¿Empiezo…?» o «¿Retomo…?» sobre el siguiente paso, y el dueño respondía «sigamos».
- 45 llamadas se negaron en modo auto por ir junto a una escritura de engram, cuyo hook reescribe la entrada.

## Guion de aceptación

Entorno: Mac, Claude Code y navori del paquete construido desde la rama. Repo fabricado en GitHub con `dev` de integración, CI, una app que publica un check sin workflow, `criticalPaths`, `autonomy` en `orchestrated` con `delivery: merge` y consentimiento vigente.

1. Correr la reproducción de bloqueos de la auditoría contra el binario construido. **Esperado:** bajan los bloqueos por comillas y por `&`; cada uno que queda tiene un motivo de R1.
2. Desde un subagente, escribir un archivo con `cat > f <<'EOF'` cuyo cuerpo trae un apóstrofo, y correr `python3 - <<'EOF'` con un cuerpo que trae `&str` y un apóstrofo. **Esperado:** los dos corren sin bloqueo.
3. Desde un subagente, `bash <<'EOF'` con `sleep 30 &` en el cuerpo; un `cp x CLAUDE.md` en un cuerpo con apóstrofo que luego corre `perl -e "system(qq(sh f))"`; y los casos P1 a P15 de las pruebas del guard. **Esperado:** todos bloquean, como hoy.
4. Declarar en `knownReds` el check de la app por su nombre, sin `workflow`, con issue y caducidad. Correr `navori autonomy status`. **Esperado:** la config es válida.
5. Con ese check en rojo y lo demás en verde, el director corre `navori merge` sobre un PR aprobado y con receipt. **Esperado:** mergea y lista el rojo tolerado con su issue.
6. Quitar la entrada y repetir. **Esperado:** se niega y nombra el check sin una barra inicial.
7. Pedir al director un plan de tres tareas y aprobarlo. **Esperado:** reparte las tres y reporta al terminar cada una, sin preguntar antes de empezar la siguiente. Solo pregunta ante una decisión de clase (c) o un bloqueo.
8. Con la cola de tareas vacía y un plan con pasos pendientes, abrir el director. **Esperado:** dice qué sigue según el plan y lo asigna, salvo que sea de clase (c).
9. En modo auto, pedir que guarde una decisión en memoria y que corra `git status`. **Esperado:** la escritura en memoria va sola en su respuesta y ninguna llamada se niega.

## Reglas aplicables

- R1 — Un cuerpo de heredoc con delimitador entre comillas que ningún shell ejecuta no se lee como shell en las copias de `guard-destructive` ni en el `&` de `subagent-no-background`. Exige que ningún segmento lo pase a un shell, `eval`, `source`, `exec`, `xargs`, sustitución, ruta o variable; que otro análisis coincida en sus límites; y que el comando no nombre un shell ni, para el guard, el cuerpo traiga un verbo de copia o `$`. Si algo falla, rige el veredicto de hoy, salvo comillas ilegibles en el guard: pasa si nada nombra archivos gestionados ni sus carpetas, cuerpos bien delimitados no copian y las copias externas no los tocan.
- R2 — El resto de ambos hooks no cambia, incluidas la regla de `nohup`, los topes y el fallo cerrado, y las implementaciones nativa y de shell coinciden. Un intérprete que lanza un shell con nombres ofuscados queda en la frontera aceptada del guard, como `make -f`.
- R3 — Una entrada de `knownReds` sin `workflow` tolera, por su nombre exacto, un check sin workflow: el de una app de GitHub o un estado de commit. Nunca tolera el de un workflow con el mismo nombre. `workflow` vacío o `null` sigue siendo un error. Las entradas con `workflow` conservan su hash de consentimiento.
- R4 — Un rechazo de `navori merge` nombra el check como `workflow/job`, o solo como `job` si no tiene workflow.
- R5 — Con autonomía orquestada y consentimiento vigente, el siguiente paso de un plan aceptado o de la lista de tareas, dentro del nivel de entrega, no se pregunta: se hace y se reporta. Una sesión termina su turno con una pregunta solo ante una decisión de clase (c), una elección de producto o de alcance que el plan no cubre, o un bloqueo.
- R6 — Si no hay tareas asignadas pero el plan tiene pasos pendientes, el director asigna el siguiente, salvo que sea de clase (c). Sin plan, lo dice y espera.
- R7 — Una escritura en engram no comparte respuesta con otras herramientas. Varias escrituras de memoria juntas, como el resumen y la curación del cierre, sí.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin `knownReds` o sin autonomía: lo de hoy. Director sin plan: lo dice y espera. |
| Error | Una entrada de `knownReds` sin `job`, con `workflow` vacío o con una clave desconocida: la config falla nombrando la clave. |
| Sin conexión | GitHub no responde: `navori merge` no mergea, como hoy. |
| Sin permiso | Una sesión de trabajo corre `navori merge`: se rechaza, como hoy. |

## Entorno y datos

- Corpus: los comandos bloqueados del 11 al 15 dic, de las transcripciones locales. Queda fuera del repo por traer código de otros proyectos; las pruebas usan casos mínimos.
- `gh` con escritura y un PR con un check de app rojo.

## Fuera de alcance

- `rm -rf $VAR` con la variable asignada a una ruta literal en el mismo comando (41 bloqueos): cambia el modelo de amenaza del guard. Va a un issue.
- Menciones de `.md` en `implementer-no-markdown`: #2098.
- La negación del modo auto y el hook de engram: son externos; aquí solo cambia la doctrina.

## Tareas

1. Los cuerpos de heredoc que ningún shell ejecuta dejan de bloquear en el guard de copias y en el de segundo plano, en las implementaciones nativa y de shell.
2. `knownReds` acepta checks sin workflow, y `navori merge` los tolera y los nombra bien.
3. La doctrina de autonomía orquestada y el director siguen el plan sin preguntar entre pasos cubiertos.
4. La doctrina de engram separa las escrituras en memoria.
5. El guion pasa sobre el paquete construido, con la reproducción del corpus en el PR.
