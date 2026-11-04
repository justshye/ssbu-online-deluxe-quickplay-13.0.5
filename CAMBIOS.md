# Cambios 1.4.3 (sobre el fork quickplay 13.0.5)

Todo lo de abajo está comprobado contra los binarios reales: el `main` de SSBU
13.0.5 (update v2031616, DisplayVersion 13.0.5) y el `libssbusync.nro`,
`libssbu_pia_manager.nro` y `libnx_over.nro` que van en la carpeta SD.

## Lo que se ha verificado

### Hooks de entrada online (13.0.5)
Los tres hooks están dentro de las funciones del juego que crean cada escena,
justo donde guardan el vtable de la escena:

| Offset      | Escena del juego            | Qué es                              |
|-------------|-----------------------------|-------------------------------------|
| `0x22d9d10` | `OnlineMeleeAnyScene`       | Quickplay y Élite Smash             |
| `0x22d9c40` | `OnlineMeleeParallelScene`  | Matchmaking en segundo plano        |
| `0x22d9b50` | `OnlineMeleeRoomTopScene`   | Arenas                              |

Son los de upstream 1.4.3, y `libssbusync` engancha los mismos sitios 4 bytes
después. Los antiguos `+0x450` caían en otras escenas:
`0x22da090` y `0x22da160` = `StageSelectScene` (selección de escenario) y
`0x22d9fa0` = final de `CharaMakeSelectDataScene`. Por eso quickplay (que no
tiene selección de escenario) no se detectaba y en cambio una partida offline
contaba como quickplay.

Élite Smash no tiene escena propia: usa `OnlineMeleeAnyScene`, así que entra por
el mismo hook que quickplay.

### Cómo restringe ssbusync (y por qué tu truco de "arena" funciona)
- ssbusync guarda un byte: bit 1 = conectado, bit 2 = online local, bit 4 = arena.
  Lo pone a 0 en el menú principal, en el matchmaking en segundo plano y desde un
  hook del gestor de escenas que salta muchas veces por segundo.
- Solo rechaza cambios de render cuando ese byte vale **exactamente 1**
  (conectado sin modo marcado), o sea quickplay/Élite.
- `ssbusync_restrict_mark_arena_mode` solo hace `byte |= 4`: quickplay pasa por
  arena y los perfiles se aceptan. Ahora el mod lo marca **cada frame** mientras
  está online (es una sola operación atómica, no escribe log), así que no queda
  ninguna ventana en la que ssbusync pueda rechazar el perfil.
- En tu `libssbusync` el "forzar Vanilla al conectar" está anulado (NOP), así que
  la única restricción es la de arriba.
- La API de ssbusync es la v2 (la que espera el mod) y la de `pia_manager` también.

### Delay "Auto"
El juego calcula su propio Auto en `0x16cc940`:
`base (1-4 frames según ping/conexión) + round(RTT / 2 × 1,1 × 60 / 1000)`, con
tope 25. El hook (`0x16ccab8`) está justo después de que el juego guarda ese
valor. El "Auto inteligente" anterior daba menos frames que el juego y eso
provoca **cámara lenta** (el juego espera inputs que todavía no han llegado).
Ahora Auto usa el valor del juego, que es justo el que se calcula con el ping
real. Lo que veías como "Auto aplica el frame anterior" era el texto de la CSS,
que enseñaba el valor de la partida anterior: ahora se borra al acabar la partida
(en la CSS pone "Auto" y en partida "Auto (Nf)" con el valor real). A los
rivales se les envía el número real de frames.

### Overclock
`ssbusync_set_overclock_profile` solo actúa si ssbusync se instaló con el flag
`OVERCLOCKER`, y el mod lo activa cuando encuentra `nx_over_configure_nstuff_oc`
en `libnx_over.nro` (está). Ese flag nunca se toca al cambiar de perfil.
Perfiles: menús = `Rest`; Vanilla/LessLag = `Singles`; LLUltra/LLDoubles = `Ffa`.

### Modo sigilo
La firma que parchea (`mov w8,#0x45` + `sturb w8,[xN,#-0x54]`) aparece una sola
vez en tu `libssbu_pia_manager.nro`. Corregida la llamada al kernel
(`svcQueryMemory`): el registro `x1` lo devuelve el kernel y antes se declaraba
como entrada.

## Revisión completa del código
- `config.toml` con un perfil `Custom` cerraba el juego (`panic!`): ahora cae a Vanilla.
- Lectura del perfil guardado sin `unwrap()`.
- Lista de rivales: si `libssbu_pia_manager` avisaba dos veces de la misma
  conexión se duplicaba la entrada; ahora hay una por rival. El bloqueo ya no
  puede cerrar el juego si queda "envenenado".
- Sin `println!` por cada paquete de un rival que mande datos raros.
- Puntero de la cabecera de Élite comprobado (alineado y en el rango de memoria
  de usuario) antes de leerlo.

### Segunda revisión
- Imagen en la esquina con LLUltra: la corrección automática del recorte ahora
  entra a los 10 fotogramas (antes 20) y, si los 3 primeros intentos no
  bastan, sigue probando cada ~2 segundos (hasta 8 intentos) en vez de rendirse.
- `events.log` ya no escribe en la SD durante la partida: las líneas se guardan
  en memoria con su hora y se escriben al terminar, así el log no puede causar
  un tirón (antes podían escribirse en mitad del combate la corrección del
  recorte o el reajuste de flags).
- Overlay: orden correcto de cierre de ventana/fuente de imgui cuando la ventana
  está plegada.

## Ping del rival en Online Tourney
El ping lo da `libssbu_pia_manager` (plugin cerrado de project-ultelier): detecta
al rival espiando los paquetes de conexión de PIA y empareja cada respuesta con
su petición. Si no ve la petición, no registra al rival y no hay ping ("UNABLE TO
FIND CORRESPONDING STATION REQUEST" en su código). Eso es lo que parece pasar en
el primer combate del torneo. El valor que usa el juego para el delay no sirve de
sustituto: en estos modos el juego lo recorta con parámetros del servidor (por eso
`base=4` y 0 frames por ping en tu log). Ahora el log apunta cada rival que el
manager registra o suelta (`pia station connected/disconnected …`) y al empezar
cada partida cuántos ve y si tiene ping (`match start: pia manager sees …`).

## Novedades (última tanda)
- **Banner en Élite Smash**: al activar Élite el juego oculta el título normal
  (anima `title_off`) y enseña su barra negra (`black_base_vip`, en `css+0x1a0`;
  el interruptor es `css+0x16a`, sacado de la función `0x1a1c9f0` del juego).
  Ahora el mod escribe "You: perfil | delay" directamente en el texto de esa
  barra (`css+0x1a0` -> entrada -> handle `+0x10` -> panel raíz `+0x10`, el
  mismo esquema que el título normal en `css+0xe58`). Si no lo encuentra, sale
  el panel pequeño de reserva. La primera vez
  apunta el árbol de esa barra en `events.log` (`elite header layout …`).
- **Online Tourney** (todas sus variantes): hook nuevo en `0x22d7078`, dentro de la
  función que crea `OnlineTournamentEntranceScene` (vtable `0x50b94b8`), igual que
  el de quickplay. Se trata como quickplay: slider, perfiles y marca de arena.
  Sale como `online tourney init` en el log.
- **Picos de ping**: durante cada partida online el mod guarda en memoria el ping,
  la estabilidad y el tiempo de cada frame, y al acabar escribe un resumen
  (`match stats: … ping min/avg/max …, dropped frames …`) más cada salto de ping
  de 30 ms o más con el frametime de ese momento. Si los saltos coinciden con
  frames lentos es tu consola; si no, es la conexión del rival. No escribe en la
  SD durante la partida, para no causar tirones.
- **Sigilo**: al arrancar el log dice si está activo (`stealth: pia manager beacon
  suppressed …`) o apagado.
- **DESCARGAR LOGS.bat** (en la carpeta Actualizar-Switch): baja `events.log` y los
  logs de ssbusync de la SD a una carpeta `logs_<fecha>`.

## Arreglos de esta versión
- **LLUltra: imagen pequeña en la esquina (y parpadeo)**. LLUltra en consola
  renderiza a 1024x576 (así le da tiempo con índice inmediato y sin vsync) y
  ssbusync "estira" la imagen recortando la ventana a 1024x576 para que la tele
  la escale. Ese recorte solo se aplica cuando un contador de frames vale
  *exactamente* el número de buffers en uso; como LLUltra pasa de triple a doble
  buffer a la vez, si el cambio cae en el frame malo el contador se pasa y el
  recorte no llega (es igual en la 1.3.0 y en la 1.3.2 de saad). Ahora el mod
  comprueba cada frame que la resolución aparente (la del recorte) coincide con
  la pedida; si a los 20 frames de terminar el cambio de buffer no coincide,
  vuelve a pedir la misma resolución para que ssbusync recorte con el número de
  buffers ya estable (máximo 3 intentos por resolución, queda en `events.log`
  como `display crop stuck …`).
- **Sobre la ssbusync 1.3.2 de saad (la de su release 1.4.3)**: trae arreglos de
  render, pero su `ssbusync_restrict_mark_arena_mode` comprueba con la pila de
  llamadas que lo llame el código de arenas del propio juego (`main+0x3725828`),
  así que con ella quickplay vuelve a Vanilla forzado. Por eso se sigue usando tu
  1.3.0.
- **Juego lento / slider que no salía**: el hook de "Élite" que puse en
  `0x22deb80` estaba en el gestor de escenas y saltaba ~10 veces por segundo,
  incluso en la pantalla de título: reiniciaba el estado, bloqueaba la CSS y
  escribía en la SD cada vez (5700 líneas en tu events.log). Quitado.
- Quitado el periodo de gracia de 300 frames: con los hooks buenos no hace falta
  y retrasaba el banner 5 s (upstream no lo tiene).
- `events.log` ya no puede volver a pasar: junta líneas repetidas y deja de
  escribir a las 400 líneas.
- Auto = valor del juego (ver arriba).
- Hook de escenario con HDR: `0x25d9320` leyendo `x24` (en el binario se ve que
  `x24` es el objeto del escenario).
- LLUltra/LLDoubles en partida usan overclock `Ffa`.
- Drift check: solo flags de render, una vez por segundo, nunca durante un swap,
  máximo 3 intentos por partida, y marca arena antes de reaplicar.
- Offline siempre Vanilla y sin opciones de delay/perfil.
- Élite: si no está el banner de quickplay sale un panel arriba a la izquierda
  (`Delay: X [Izq/Der]`, `Profile: Y [Arriba/Abajo]`).
- El mod no se cierra si falta `libssbusync` o su API no es la v2.
- Limpieza: sin `println!` por frame, sin código muerto.

## Qué mirar en `events.log` al probar
- Al entrar en quickplay/Élite: `quickplay init: connection=OnlineQuickPlay`.
- Al empezar partida: `match init: online, profile …` y
  `set online latency: game=… (base=… extra=… mode=…) selected=… applied=…`.
- Si algo no cuadra con Élite, el log trae el árbol de panes de su CSS.

## Lo que no se puede comprobar sin consola
- El comportamiento en partida real (rendimiento, si el servidor elige otra
  política de delay). El log apunta todo lo necesario para verlo.
