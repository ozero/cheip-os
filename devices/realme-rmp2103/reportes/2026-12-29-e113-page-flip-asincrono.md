# E113 - Shell: page flip asincrono (no confirmado)

- Fecha: 2026-12-29
- Autor: @vicentolabs
- Datos: work-e113/logs/, work-e113/logs2/, work-e113/logs3/,
  work-e113e/logs1/ y work-e113f/logs1/.
- Montaje: boot work-e113/boot-rmp2103-e112.img (sha256
  72016db026811f77cfba37ce07a56bdbbc359874a14a5ce8a7feca0810224a8c) en
  todas las pruebas. Caches: work-e113/cache-e113.img (sha256
  02143c7ee837f7a05d5a419a313e5cde3717d08c292e2d2a06a70cb65d56d8bb),
  work-e113e/cache-e113e.img (sha256
  0e872ea33f563db63a04ed38a37f66aea21247fa9a2df6e95b9dc229f0b7f5fe),
  work-e113f/cache-e113f.img (sha256
  dd5f7d69c85226de21dff55230c59ba62f70625eb817d1ed1289ea67c0a23e0e).
- Binarios: cheip-shell E113 work-e113/cheip-shell-aarch64 (sha256
  ca0fd2c5291f692e62c0f03d45db2b9ee907a309822afe7549966efc4c211eb1,
  63405160 B); control E112 work-e113f/cheip-shell-e112 (sha256
  6f8ae74d828c21892928bed4c632ef1e3f52d70b3f8376195f24f161f48847c0,
  62339176 B).
- Base: rootfs E112.

## Cambio funcional
- Cuatro archivos de shell/vendor/i-slint-backend-linuxkms-1.19.1:
  calloop_backend.rs, drmoutput.rs, fullscreenwindowadapter.rs y
  renderer/femtovg.rs. Parche guardado en
  work-e113/e113-page-flip-async.patch (354 lineas, sha256
  40c9c61b7586b3b49ef7052336cd7029371189e5b532a702a341867d0cf688e8).
- DisplayEventSource en el bucle calloop sobre el fd DRM;
  page_flip_pending/process_page_flip en DrmOutput; swap_buffers ya no
  llama wait_for_page_flip; render_if_needed no dibuja mientras el flip
  anterior sigue pendiente y el evento de display lo procesa el bucle.
- E113d anade a femtovg.rs una sonda pasiva glReadPixels en los 12
  primeros frames: lee 5 filas (y=100, 500, 1000, 1500 y 1900), cuenta
  pixeles no negros (r, g o b > 8), suma, maximo y glGetError.
- Los cambios vendor se revirtieron despues de guardar el parche: no se
  commitean porque la PR solo toca devices/realme-rmp2103/.

## Pruebas

### E113 (logs/ y logs2/)
- logs/: cheip-shell arranca con linuxkms-femtovg, GPU, 1200x2000,
  escala 2 y rotacion 90 sin errores en el log.
- logs2/: shell E113 con trazas; display source register fd=27; 12 post,
  12 draw Success (degree 0 y 90), 12 process_page_flip con flipped=true
  (events=1 pageflips=1) y 6 saltos por flip pendiente.
- Usuario: pantalla negra. La mejora del lag no se confirma.

### E113d (logs3/)
- Diagnostico pasivo: IPv4 192.168.7.2/24 en usb0, volcado de
  backlight, DSI, preferencias, cheip-shell y /sys/kernel/debug/dri/0/state,
  y sonda glReadPixels.
- 12 frames: las 5 filas dan nonblack=1200, sum y max variables (max
  hasta 229) y err=0: el contenido GL no es negro.
- plane-0 activo con fb 77/78, crtc-0, 1200x2000, rotation=1; DSI
  enabled y connected.
- bl_power pasa de 0 a 4 entre t=14.95 y t=55.02 (timeout de 30 s).
- Usuario: pantalla negra.

### E113e (work-e113e/logs1/)
- Mismo diagnostico con screen_timeout=5 (nunca apagar). 38 muestras
  hasta t=759.78 s.
- bl_power=0 hasta t=216.21; pasa a 4 y vuelve a 0 en t=578.59 (dos
  pulsaciones de Power del usuario). El resto del tiempo la pantalla
  estuvo encendida a nivel de backlight.
- DSI enabled y connected en todas las muestras; plane-0 con fb 76, 77
  y 78 rotando; 12 frames con flip flipped=true y GL no negro.
- Usuario: "Sigue negra"; probo Power dos veces y siguio negra. El
  timeout de 30 s no explica la pantalla negra.

### E113f (work-e113f/logs1/) - control con shell E112
- Cache E112 con el binario shell E112 (6f8ae74d...), el mismo
  start-cheip de E113e (LD_PRELOAD de la traza de E111, screen_timeout=5
  y diag) y una clave SSH de prueba para leer en vivo.
- SSH root a 192.168.7.2 OK: shell PID 407 activo, bl_power=0,
  brightness=2048, actual=2048, DSI enabled/connected, plane-0 fb=79.
- diag: 7 muestras de t=14.94 a t=135.72 s; bl_power=0 todo el tiempo.
- Usuario: "sigue en negra y por hoy acabamos".

## Conclusion
- E113 no se confirma: no hay mejora medida del lag y la pantalla se
  vio negra en E113 y en el control.
- El control E112 tambien se vio negro, asi que la pantalla negra no
  esta demostrada como causada por el page flip asincrono de E113.
- El control no era una cache E112 limpia: usaba el start-cheip de E113e
  con LD_PRELOAD de la traza de E111, screen_timeout=5 y diag. La traza
  LD_PRELOAD, el estado del panel/backlight o la configuracion quedan
  como causas posibles sin aislar.
- Se guarda el parche en work-e113/e113-page-flip-async.patch y se
  revierten los cuatro archivos vendor a HEAD. Las pruebas se paran aqui.
- Android restaurado (boot E72, boot_completed=1, adb
  6XMVRSMBTSLN4DVK, ro.product.device RE54C1L1); la particion cache
  conserva la imagen de control E113f.

## Siguiente (E114)
- Antes de repetir el page flip asincrono, aislar la pantalla negra con
  una cache E112 limpia (sin LD_PRELOAD, sin diag y sin sonda GL) y
  confirmar que la pantalla se ve.
- Repetir E113 sin instrumentacion pasiva y medir el lag de libinput
  (avisos "event processing lagging behind" y traza) para confirmar o
  descartar la mejora.
