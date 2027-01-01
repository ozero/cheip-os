# E95 - traza libinput en cheip-shell: libinput SI entrega los toques (tipos 500/501/502/504)

- Fecha: 2026-12-27
- Autor: @vicentolabs
- Datos: `cheip-os/devices/realme-rmp2103/datos/2026-12-27-e95/`
- Montaje: boot E93 (`eb80d1b8...`) + cache E95 (`09f534c7...` = cache-e75 limpio +
  `/etc/cheip-conn.sh` E95 + `/usr/lib/cheip-input-trace.so` + `start-cheip.sh` con `LD_PRELOAD`).
  Un solo cambio funcional: instrumentacion (LD_PRELOAD); scale sigue 3.33333. Android restaurado.

## Traza (`e95-libinput.log`, 36 KB, 858 eventos)
- Un solo contexto libinput: `ctx=0xff87ff21afd0`, `assign_seat seat0 rc=0`, `get_fd fd=21`.
- `libinput_dispatch` se llama continuamente (rc=0; 480 llamadas muestreadas hasta el final de la traza).
- `libinput_get_event` devuelve eventos; histograma de `libinput_event_get_type`:
  - 2 x type=1 (DEVICE_ADDED: event0 teclas y event1 tactil)
  - 57 x 500 TOUCH_DOWN
  - 55 x 501 TOUCH_UP
  - 323 x 502 TOUCH_MOTION
  - 421 x 504 TOUCH_FRAME
  - 0 cancelaciones (503).
- Secuencia normal: 1,1,500,504,502,504,502,...,501,504 (down, frames con motion, up, frame).
- OJO: en E95 la .so filtraba "TOUCH" como 400..404 (esos son eventos de pointer); los toques
  reales son 500..504 (TOUCH_DOWN=500, UP=501, MOTION=502, CANCEL=503, FRAME=504).

## Toques (tactil.raw, 94208 B, 3925 eventos, 888 frames)
- Del 3 al 36 s tras lanzar cheip-shell (16:08:38-16:09:11, reloj del equipo en 2084):
  59 frames BTN_TOUCH=1, 58 BTN_TOUCH=0, 69 TRACKING_ID asignados, 68 liberados; MT_X 22..1190,
  MT_Y 12..1985; siempre slot 0.
- El usuario toco durante ~33 s con cheip-shell corriendo: el kernel y libinput entregan todo.

## Por que falta el final del script
- `estado-e95.log` termina en t=27.89 ("t20 trace=21788 B tactil=51624 B"): el usuario paso a
  fastboot ~45 s tras el arranque (t45 = uptime ~53 s no llego). `e95-fds.txt` quedo a 0 B
  (sin sync); por eso E96 hara sync tras cada escritura y terminara antes (t12/t30/t40).

## Conclusion
- libinput -> crate input de Rust SI funciona: dispatch + get_event con eventos Touch 500..504.
- El fallo esta despues: en el `InternalEvent::Touch` hacia la ventana Slint (mapeo de coordenadas
  x_transformed/y_transformed, escala, o hit-test), en la UI (pantalla de bloqueo vs inicio) o en
  el repintado. Usuario: "el menu de inicio de CheipOS en grande" (no reloj de bloqueo).
- El binario del rootfs es 0.6.42 (commit 41e5227, 2026-12-11); el fuente local es 0.6.46.
  En 0.6.42 el backend ya despacha `InternalEvent::Touch` a la ventana con
  `screen_size = window.size().to_logical(window.scale_factor())` (360x600 con scale 3.33333).

## Siguiente (E96)
- cache-e96 = cache-e75 + `cheip-input-trace.so` v2 (anade `libinput_event_touch_get_x_transformed`
  y `_y_transformed`: registra ancho/alto pedidos y x/y devueltos, con el tipo de evento) +
  `SLINT_SCALE_FACTOR=2` en `start-cheip.sh` (peticion del usuario: 1200x2000 -> 600x1000 logicos;
  antes 1200/360=3.33333) + sync tras cada log.
- Pedir al usuario: tocar un icono grande del menu, deslizar hacia arriba, deslizar desde arriba,
  y pulsar Volumen/Power para ver si aparece el HUD/menu de apagado (prueba de repintado sin tactil).
