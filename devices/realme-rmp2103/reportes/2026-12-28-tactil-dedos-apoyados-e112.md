# E112 - Tactil himax: diferir el suelte con frames vacios

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e112/logs/
- Montaje: boot work-e112/boot-rmp2103-e112.img (sha256
  72016db026811f77cfba37ce07a56bdbbc359874a14a5ce8a7feca0810224a8c) + cache
  work-e112/cache-e112.img (sha256
  f24f3dd0b40d3d04598ab3b1d609f6560997e5b8e4af322541bcc46a878d64bb).
- Base: cache E111.

## Cambio funcional
- Patch 0006 (con cabecera nueva): el driver himax anade spinlock,
  delayed_work release_work, bool touch_active y HIMAX_RELEASE_DELAY_MS 20.
- En himax_process_event, un frame con 0 puntos (num_points 0x00 o 0xff,
  himax_event_get_num_points) y con toque activo ya no suelta: programa
  release_work a 20 ms y vuelve sin input_sync. Un frame con puntos cancela
  release_work, marca touch_active y reporta como antes. El trabajo solo
  suelta (input_mt_sync_frame + input_sync) si touch_active sigue activo.
  El lock protege touch_active y el reporte de slots. En probe se inicializan
  lock y work; himax_remove llama cancel_delayed_work_sync y se registra en
  el spi_driver.
- Kernel: compilado con toolchain local extraido en /tmp/opencode/toolchain
  (flex, bison, m4, bc, libssl-dev; libcrypto.so.3 del host enlazado) en
  /tmp/opencode/e112/build. Image 46828032 B (sha256
  4d86cbdc74b9f03c0fe0f246ac8c492cae3d6bf743a9a1faacec8fa27d1bcb43),
  kernel.gz 16289833 B, boot-rmp2103-e112.img 17686528 B. Ramdisk y DTB de
  E102 (mt6768-realme-rmp2103-e112.dtb copiado de E102).
- Rootfs E112: cache E111 sin /usr/lib/cheip-input-trace.so y con
  start-cheip.sh de E110 (sin la linea LD_PRELOAD); se conservan
  e111-touchlog y e111-diag.sh (nombres de archivos y logs e111). debugfs con
  s_first_ino 13 -> escribir -> 11; e2fsck -fy rc=0 y -fn rc=0, 7091 bloques
  libres (27.7 MiB). start-cheip.sh en la imagen coincide por sha256 con la
  fuente sin LD_PRELOAD.

## Resultado
- Uptime de la sesion: 317 s. El touchlog registro 4.92 s (t_mono inicio
  309.744 s), 1168 eventos, 218 frames SYN. La tablet estuvo inactiva hasta
  el final; la prueba fue corta pero incluyo mantener dedos y 3 a la vez.
- 4 down y 4 up; tracking ids 0, 1, 2, 3 sin huecos ni reaperturas en el
  mismo slot; BTN_TOUCH 1 al inicio y 0 al final; maximo 3 dedos simultaneos
  en t=3.755 s.
- Trazos en horizontal (tx, ty): tid0 t=0.000-3.130 s (dur 3130 ms,
  tx 564..644, ty 485..534); tid1 t=2.922-3.863 s (941 ms, tx 888..933,
  ty 62..100); tid2 t=3.713-4.762 s (1049 ms, tx 279..284, ty 86..100, slot 0
  reutilizado tras soltar tid0); tid3 t=3.755-4.924 s (1169 ms, tx 21..42,
  ty 55..80).
- 0 pares up/down fantasma en el mismo punto a <=50 ms y 0 reaperturas de
  tracking id en el mismo slot. Cada up es real (TRACKING_ID -1 y el slot no
  vuelve a pulsarse en el mismo sitio). En E111 la misma prueba dejo 41 down
  en 8 s y pares up/down a 8 ms.
- cheip-shell.log: sin avisos "event processing lagging behind" en esta
  sesion corta; no hay e97-trace.log (sin LD_PRELOAD). El shell no se toca:
  el lag del bucle de eventos sigue pendiente de una prueba especifica (E113).
- dmesg: Product id 83102e, Firmware loaded 131072 bytes, FW reload OK,
  sensing enabled, input1; 0xED una vez a t=0.797 s (recarga de firmware);
  sin "Wrong event checksum" ni "Failed to read event stack".
- Android restaurado (boot E72, boot_completed=1 a los 18 s); cache con
  rootfs E112.

## Confirmacion del usuario (E112)
- Tras la prueba el usuario dijo "Probado, en fastboot"; despues confirmo:
  "mucho mejor, seguimos". La prueba con dedos apoyados quita los up/down
  fantasma de E111.

## Siguiente (E113)
- Lag de libinput en el shell (29-54 ms en E110/E111): el backend renderiza
  y espera el page flip (drmoutput.rs wait_for_page_flip) en el hilo del
  bucle de eventos. Sacar render/page flip del hilo o hacerlo asincrono para
  que libinput.dispatch no espere.