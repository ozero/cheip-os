# E98 - touchscreen-inverted-y: la pantalla se ve tras sincronizar el DTS y el tactil va a medias

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e98/logs/ (primer E98, pantalla negra) y work-e98/logs-b/ (E98b)
- Montaje: kernel mainline 7.4.0-rc6 (Image sha256 4875b6f4...) + initramfs
  pmOS con FW_HX83102E_TXD.bin + rootfs Cheip/Alpine en cache.
  - E98: boot work-e98/boot-rmp2103-e98.img (DTB del repo con
    `touchscreen-inverted-y`) + cache work-e98/cache-e98.img (sha256
    1fb6b40ef2bf1b5bfd684461aa9a091c6a6cbb1cce55037071a2fa677eb00417).
  - E98b: boot work-e98/boot-rmp2103-e98b.img (sha256
    08112693a0bead3690d4f5247bc0ba36ce6792c7d31a36b31bdfe678abce8b12), mismo cache.
- Cambio funcional: `touchscreen-inverted-y;` en el nodo tactil del DTS y del
  patch 0007 (E98b anade ademas la sincronizacion del DTS, ver abajo).

## Recuperacion de los logs de E97

- Se restauro solo el boot de Android E72 (el cache no se toca), Android
  arranco (`sys.boot_completed=1`), se monto cache en ro y se saco /var/log.
- E97: 224 eventos libinput, 215 xy, w=600 h=1000, x 16.5..595.0,
  y 0.0..978.5; raw 48000 B, X 81..1190, Y 27..1952, sin ABS_MT_SLOT;
  la traza evolucionaba como raw/2 (identidad, sin inversion); drm=0; no
  aparece el hilo haptic.
- Conclusion: el rango completo llegaba a Slint, la inversion no estaba en la
  traza sino en la orientacion fisica.

## E98: pantalla negra por DTS desincronizado

- Primer arranque de E98: pantalla negra. El usuario no veia Cheip OS.
- Causa: el DTS del repo se habia quedado atras respecto al arbol de kernel
  probado en E84/E92. Tenia `backlight = <&sgm_backlight>;` en `panel@0`
  (el SGM nunca da ACK) y le faltaba el nodo `regulator-va09` (900 mV,
  ramp-delay 264, boot-on).
- Arreglo: se sincronizo DTS y patch 0007 con el estado probado (se quita la
  propiedad backlight del panel y se anade `regulator-va09`) y se mantuvo
  `touchscreen-inverted-y`. El DTB E98b difiere del DTB E92 solo en esa
  propiedad (diff sin phandles: 1 linea).

## E98b: resultado

- Pantalla: el usuario confirma que se ve Cheip OS.
- Tactil: el usuario responde "funciona algo el tactil, pero no del todo,
  funciona muy mal, falsos positivos, y le das a un lugar y se abre algo que
  no corresponde".
- Logs (work-e98/logs-b): traza con 68 eventos libinput y 40 xy; raw 65536 B,
  35 toques, X 17..1165, Y 158..1979, sin ABS_MT_SLOT. Hay gestos con
  recorrido (x 17..881 en la zona y 1837..1954, y otros en y 1400..1505).
- La pantalla se apago sola un rato despues; el usuario aclaro que fue
  suspension y se ignora.

## Conclusion
- Con `inverted-y` el eje vertical empieza a cuadrar y los toques llegan a
  toda la pantalla, pero los destinos siguen sin coincidir: se sospecha que el
  eje X tambien esta invertido (rotacion de 180 grados).
- Hallazgo durable: `compile-dts.sh` copia el DTS del repo sobre el arbol de
  kernel; si el repo no esta sincronizado con el arbol probado, el DTB sale
  distinto y la pantalla puede quedar negra. El DTS del repo debe ser la
  fuente de verdad y compararse con el DTB probado antes de flashear.

## Siguiente (E99)
- Anadir `touchscreen-inverted-x;` al nodo tactil manteniendo `inverted-y`.
