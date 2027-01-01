# E99 - touchscreen-inverted-x + inverted-y: el tactil funciona bien

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e99/logs/
- Montaje: boot work-e99/boot-rmp2103-e99.img (sha256
  ac4e20cd7de770a312c3a3eb1e92ade0205568a561453ef34ce7a303661e2fa6) +
  cache work-e99/cache-e99.img (sha256
  3e215f03543d51d1d1e13fba98eb3e0542490469bf7fea2b3ef182237c73fea5,
  cache-e98 + `cheip-conn-e99.sh`: bucle 110 s, dd count=8000, traza en
  /var/log/e97-trace.log porque la libreria LD_PRELOAD escribe siempre ahi).
- Cambio funcional: `touchscreen-inverted-x;` en el nodo tactil del DTS y del
  patch 0007, encima de `touchscreen-inverted-y`. El DTB E99 difiere del E98b
  solo en esa linea.
- Sin tocar hardware ni el resto del montaje; se mantiene SLINT_SCALE_FACTOR=2.

## Resultado (usuario)
- "el tactil ahora mejoro bastante diria que ya funciona muy bien, lo que si
  noto es el sistema muy lageado, wifi no va, bluethooth tampoco".
- La pantalla se apago sola tras un rato; era suspension.

## Logs (work-e99/logs)
- estado-e99.log: kernel 7.4.0-rc6, shell detectado a t=8.12 (pid 643),
  traza limpia a t=4.22, fin a t=121.12.
- Traza: 137 eventos libinput y 82 xy, drm=0.
- Raw: 98304 B, 53 toques, X 67..1180, Y 13..1989, sin ABS_MT_SLOT.
  Gestos coherentes: desliz vertical cerca del borde izquierdo (x 464..600,
  y 1585..1934), desliz horizontal a media pantalla (x 114..615, y 1155..1182;
  x 126..667, y 1157..1214; x 305..851, y 1007..1069), toques cerca del borde
  inferior y laterales.
- Hilo haptic en /proc a partir de ~t=65.8 s.
- 137 eventos en 110 s indican pocos toques en la ventana; el dd de raw y la
  traza LD_PRELOAD escriben en cache cada evento, lo que explica parte del
  lag observado.

## Conclusion
- El tactil queda funcional con `touchscreen-inverted-y` +
  `touchscreen-inverted-x`. Pasa de missing a works en device.json.
- Lag: probablemente instrumentacion (LD_PRELOAD por evento + dd raw + sync);
  falta una prueba limpia sin instrumentacion (E100).
- Wi-Fi y Bluetooth siguen sin driver mainline (MT6631).

## Cierre
- Android restaurado: boot E72 flasheado OKAY, boot_completed=1 a los 31 s.
  El cache conserva el rootfs E99.
