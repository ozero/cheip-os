# E111 - Diagnostico pasivo del tactil en horizontal

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e111/logs/
- Montaje: boot E102 + cache work-e111/cache-e111.img (sha256
  6587cf972fa4b9fbb34352ab9e04a908179748511c688e7ca703e2cf585981c9).
- Base: cache E110.

## Cambio funcional
- Ninguno en la UI ni en el mapeo: E111 solo registra.
- /usr/local/bin/e111-touchlog (0755 root): lector raw de /dev/input/event1
  en C estatico aarch64, reloj CLOCK_MONOTONIC, tope 200000 eventos,
  escribe /var/log/e111-touch.raw.
- /usr/local/bin/e111-diag.sh (0755 root) y linea
  ::sysinit:/usr/local/bin/e111-diag.sh en /etc/inittab: al arrancar borra
  los logs E111, lanza touchlog y un monitor de 1 s (uptime, bytes de raw y
  traza, loadavg, dmesg filtrado cada 10 s y sync cada 10 s).
- /usr/lib/cheip-input-trace.so (0755 root): copia de la traza LD_PRELOAD
  de E97; start-cheip.sh exporta LD_PRELOAD con esa libreria. Escribe
  /var/log/e97-trace.log (/var/log se conserva en cache).
- Construccion con debugfs: el inodo 12 esta reservado por e2fsck (orphan
  file); se sube s_first_ino a 13 con checksum de superbloque recalculado,
  se escriben los archivos (inodos 1310, 1311, 1312, 615 y 123) y se
  restaura s_first_ino a 11. e2fsck -fy rc=0 y -fn rc=0, 7087 bloques
  libres. sha256 de los archivos copiados comprobado contra la fuente.

## Resultado
- Sesion de 200.77 s (t_mono_inicio 723830 ms). e111-touch.raw: 5317
  eventos, 85 down, 83 up, 65 trazos. Traza libinput: 85 TouchDown (500),
  83 TouchUp (501), 52 Motion (502), 6 teclas; 133 lineas xy.
- Raw frente a libinput: los 85 down y los 83 up llegan a libinput (85 y 83
  en la traza). Las 133 xy coinciden con un punto raw a +-1 px: 0 sin
  emparejar. Lag traza-raw: down p50 7.8 ms, p90 36.3 ms, max 45.5 ms;
  down+motion p50 4.8 ms, p90 35.9 ms, max 45.5 ms (min -19.8 ms, eventos
  crudos que coinciden por posicion con un toque anterior en el mismo sitio).
- Zona media superior en horizontal (tx 180..820, ty < 260): 8 down raw
  entre t=14.5 s y 34.9 s (ty 4..114) y 16 xy en la traza; libinput los
  recibe todos. Ningun toque se pierde entre kernel y libinput.
- Avisos de lag en cheip-shell.log: siguen los 5 avisos de 29, 40, 45, 46
  y 54 ms y "log rate limit exceeded", igual que E110 (21-46 ms). El log
  tambien muestra "rotate: screen at 90" / "screen at 0" y las capturas
  recientes de ajustes y camara (2000x1200, lit 100% y 69%).
- Causa probable del lag: el backend del shell dibuja y presenta de forma
  sincrona en el hilo del bucle de eventos; renderer/femtovg.rs llama a
  drmoutput.rs wait_for_page_flip(), que espera eventos DRM antes de volver
  a atender libinput. E111 no toca el shell; la traza LD_PRELOAD es pasiva
  y no explica una mejora.
- Dedos apoyados (t=192.8..200.8 s): 2-3 dedos en horizontal
  (tx,ty)=(108,412)/(96,412), (6,568) y al inicio (904,594). Son 41 down en
  ese tramo. Patron: un frame con TRACKING_ID -1 en los dos slots y
  BTN_TOUCH 0 y, 8 ms despues, down de nuevo con tracking id nuevo en el
  mismo punto (p.ej. 42/43 -> 44/45 -> 47/48), con ABS_MT_TOUCH_MAJOR
  creciendo (86..101). Igual en el primer bloque: 4 reaperturas en
  (tx,ty)=(928..984, 582) entre t=0 y 3.3 s.
  El driver himax llama input_mt_sync_frame() tambien cuando el evento
  trae 0 puntos (num_points 0x00 o 0xff, himax_event_get_num_points) y
  evdev emite el up de todos los slots. Con el dedo quieto o apoyado el
  toque se suelta y se vuelve a pulsar; en la UI un toque mantenido o un
  gesto con dos dedos se corta.
- dmesg: Exception event 0xED, reloading firmware una vez a t=1.575 s;
  sin "Wrong event checksum" ni "Failed to read event stack"; firmware y
  input1 cargados.
- Wi-Fi/BT: recents de ajustes y camara; el usuario abrio la Camara (sin
  driver mainline aun). No hay log de asociacion WPA ni emparejamiento.

## Confirmacion del usuario (E111)
- Usuario: "El tactil funciona mejor ahora, y las camaras tampoco
  funcionan".
- La mejora no se puede atribuir a E111: este experimento no cambia el
  tactil y los avisos de libinput siguen igual que en E110. Se anota como
  percepcion del usuario; sin perdida de toques en libinput en esta sesion.
- Camara: sigue en missing; no hay driver mainline de camara todavia.

## Siguiente (E112)
- Cambio unico candidato: en el driver himax, no soltar los contactos con
  un frame vacio aislado (diferir el release o ignorarlo si llega un frame
  con puntos en pocos ms) para quitar los up/down fantasma con dedos
  apoyados o en el borde.
- El lag de libinput (29-54 ms) queda para otro experimento en el shell
  (render/page flip asincrono); no se toca aqui.
