# E96 - traza x/y_transformed + escala 2: coordenadas correctas y UI bien ajustada, tactil sigue sin responder

- Fecha: 2026-12-27
- Autor: @vicentolabs
- Datos: cheip-os/devices/realme-rmp2103/datos/2026-12-27-e96/
- Montaje: boot E93 (eb80d1b8...) + cache E96 (de8810a4... = cache-e75 limpio +
  /etc/cheip-conn.sh E96 + /usr/lib/cheip-input-trace.so v2 + start-cheip.sh con
  LD_PRELOAD y **SLINT_SCALE_FACTOR=2**). Android restaurado tras la prueba.
- Cambio funcional: escala 2 (1200x2000 -> 600x1000 logicos; antes 1200/360 = 3.33333).
  Instrumentacion LD_PRELOAD pasiva anadida (x/y_transformed + eventos con tipo).

## Resultado visual (usuario)
- "ahora el menu de cheip os se ve bien ajustado, la interfaz se ve bein" -> la escala 2
  arregla el tamano gigante; se mantiene en los experimentos siguientes.
- "tactil sigue sin ir".
- Pendiente de confirmar: si al pulsar Volume +/-, Power salio el HUD de volumen / menu de
  apagado, y si al tocar un icono / deslizar cambio algo en pantalla.

## cheip-shell.log
- cheip-start: backend=linuxkms-software scale=2 modes=1200x2000;
- Rendering at 1200x2000, Using Software renderer, cheip-shell: backend linuxkms-software, renderer CPU
- wayland: apps connect to wayland-1, fps: fixed 60 (panel 60 Hz), cheip-shell: 0 MB of LLVM unlocked
- No hay errores ni panic en consola.

## Traza libinput (e96-libinput.log -> t.txt, 131 lineas / 5990 B)
- ctx=0xff4c05a95fd0 udev=0xff4c05ac0140, assign_seat seat0 rc=0, get_fd=21.
- dispatch rc=0 continuo (muestras n=1,2,3,300).
- Muestreo de eventos (event): 2 x type=1 (DEVICE_ADDED), 6 x type=300 (KEYBOARD_KEY de
  event0: botones fisicos, n=760,761,772,773,1069,1070), 1 x 500, 3 x 502, 9 x 504.
- Llamadas libinput_event_touch_get_x_transformed / _y_transformed: 103 muestreadas
  (60 DOWN type=500, 43 MOTION type=502; UP usa posicion guardada y no llama a x/y, normal).
  - **Siempre piden w=600 h=1000** (logicos, coinciden con la ventana a escala 2).
  - x devuelta en milesimas: 184.5 .. 587.5 (dentro de 0..600).
  - y devuelta: 11.0 .. 996.0 (dentro de 0..1000).
  - Coordenadas coherentes con los toques reales; no hay saturacion ni valores basura.
- Los botones fisicos (tecla 300) tambien llegan a libinput.

## Tiempos / script
- init [2.36], shell detectado [8.04] (cheip-shell lanzado 16:27:35, reloj equipo 2084),
  t10 [18.09], t28 [36.12], t40 [48.15], fin [48.17].
- tactil.raw 96000 B = 4000 eventos exactos (dd count=4000, rc=0; tactil.ddlog 130 B).
- Bug conocido: e96-fds.txt inservible porque en cheip-conn.sh el ${p#/proc/} quedo literal
  (pid="${p#/proc/}"); corregir en E97 (no escapar el $ en el archivo final).
- Los resumenes t28/t40 (2872 B / 47 xy) subestiman porque el usuario siguio tocando despues de
  t40; el log final tiene 131 lineas / 5990 B.

## dmesg
- himax_hx83102e spi2.0: Product id: 83102e, Firmware loaded: 131072 bytes,
  FW reload OK, Firmware upload complete, sensing enabled, input Himax HX83102E Touchscreen.
- Un "Exception event 0xED, reloading firmware" en [1.572924] (como E94/E95), sin mas errores.
- Aviso OF "could not get #gpio-cells for /mtk-lk-sink/pio" (2 veces al inicio, inofensivo).

## Conclusion
- La cadena libinput -> coordenadas transformadas esta bien: 600x1000 logicos, x/y dentro de
  rango, DOWN y MOTION llegan con valores validos; teclas 300 tambien llegan.
- La UI se dibuja a 1200x2000 fisicos con escala 2 y el usuario ve el menu de inicio ajustado.
- El fallo persiste: o InternalEvent::Touch no llega a la ventana Slint / se descarta en el
  hit-test, o el estado cambia pero la pantalla no se repinta. La prueba de las teclas
  (HUD de volumen / menu de apagado) lo distingue: si la UI reacciona a teclas, el repintado
  funciona y el problema es el camino tactil; si no reacciona a nada, el hilo principal/repintado
  esta bloqueado o los eventos no se despachan.

## Siguiente (E97)
- Segun respuesta sobre HUD/menu:
  - Si si aparecen con teclas: interponer en LD_PRELOAD mas funciones de libinput
    (p.ej. libinput_event_touch_get_slot, libinput_event_touch_get_time_usec,
    libinput_event_get_device, libinput_event_get_type) o revisar si el binario 0.6.42
    del rootfs despacha Touch a Slint como el fuente local.
  - Si no aparece nada ni con teclas: investigar repintado/presentacion DRM-KMS del renderer
    software, o el bucle de eventos del hilo principal (hook LD_PRELOAD sobre ioctl/poll/write
    del DRM, o ver si el proceso consume CPU / dibuja frames).
- Corregir pid en cheip-conn-e97.sh y seguir con sync tras cada log; mantener
  SLINT_SCALE_FACTOR=2.
