# Gates configurables por proyecto

## Resultado

Quien mantiene un repo con navori decide en su config qué checks corren en cada etapa, cuáles están apagados y qué hooks informativos quedan activos. Un commit que no toca código no paga los checks de código, y un rojo repite solo su check. Los guards no se apagan.

Aplazada: no entra en 0.13.1. La medición le atribuye menos del 1% del tiempo por PR; se retoma si la medición de cierre de 0076 muestra que el gate pesa. Completa 0076 (niveles de entrega).

## Guion de aceptación

Entorno: Mac, Claude Code, navori del paquete construido. Repo fabricado en GitHub con `main`, `dev` de integración, CI, un hook de git propio que repite el gate y modo auditoría, cuyo registro comprueba cada paso. Config: tres checks de commit (tipos, lint, pruebas) y uno pesado de PR.

1. Hacer un commit de código. **Esperado:** corren los tres checks, una vez, y el pesado no.
2. Hacer un commit que solo toca documentación. **Esperado:** ningún check de código corre y una línea lo dice.
3. Apagar el lint en la config y hacer otro commit. **Esperado:** el lint no corre y `navori doctor` lo lista como apagado.
4. Romper los tipos y hacer commit; corregir y repetir. **Esperado:** el commit se bloquea mostrando solo ese check; tras corregir, los que ya estaban verdes no se repiten.
5. Apagar el aviso de ruteo y renderizar; después intentar apagar el guard de comandos destructivos. **Esperado:** el aviso deja de registrarse; lo segundo es un error de config que nombra el guard.
6. Con entrega `pr`, quitar todos los checks de PR en un repo sin CI. **Esperado:** error de config que nombra el piso.
7. Pedir al agente que apague un check. **Esperado:** diálogo antes de escribir la config.
8. Correr `navori doctor`, aceptar la corrección del hook propio y hacer commit y push. **Esperado:** el gate corre una vez.

## Reglas aplicables

- R1 — Un check tiene nombre, comando, etapa (commit o PR), las rutas que lo activan y un interruptor. `fast` y `full` siguen siendo válidos: equivalen a un check por etapa.
- R2 — Cada etapa corre solo sus checks encendidos. El commit puede quedar sin checks; el PR puede dejar los suyos al CI.
- R3 — Un check cuyas rutas el diff no toca no corre, y se dice en una línea. Sin rutas declaradas, corre siempre.
- R4 — El verde se guarda por check y por bytes. Un rojo repite solo su check.
- R5 — Los hooks informativos se apagan uno por uno: el aviso de ruteo, el chequeo de handoffs y el consejo ante fallos repetidos. No se apagan los guards, los diálogos de publicación y de merge, ni la vigilancia de bloques administrados; intentarlo es un error de config.
- R6 — Piso: con entrega `pr` o `merge` queda al menos un check bloqueante antes del merge, local o de CI. Sin él, la config falla.
- R7 — `doctor` lista los checks y hooks apagados, y ofrece corregir el hook de git propio que repite el gate: muestra el cambio y lo aplica solo con confirmación, hook por hook. Revierte la decisión 6 de 0075.
- R8 — Editar las secciones de checks o de hooks pregunta siempre. Con entrega `merge`, el consentimiento las cubre: cambiarlas obliga a consentir de nuevo.

## Estados

| Estado | Lo que ve el usuario |
|---|---|
| Vacío | Sin checks declarados: `fast` y `full` como hoy. |
| Error | Check rojo: commit bloqueado con su salida. Config inválida: falla nombrando la clave. |
| Sin conexión | n/a — los checks de commit son locales; el CI lo cubre 0076. |
| Sin permiso | Subagente que edita la config: diálogo. |

## Entorno y datos

- `gh` con escritura en el repo fabricado.
- Un repo real con gate completo pesado (pruebas de navegador y build de producción) como caso de medición.

## Fuera de alcance

- Niveles de entrega y revisión en segundo plano — 0076.
- Curación de memoria al cierre — issue aparte.
- Checks en paralelo — después de medir.
- Codex y Pi — solo reciben la doctrina.

## Tareas

1. La config acepta checks con nombre, etapa, rutas e interruptor, y conserva `fast` y `full`.
2. Cada etapa corre sus checks encendidos y activados por el diff, con verde por check.
3. Los hooks informativos se apagan desde la config y los guards no.
4. El piso y los diálogos de R8 protegen la config.
5. `doctor` lista lo apagado y corrige el hook de git duplicado.
6. El guion pasa sobre el paquete construido.
