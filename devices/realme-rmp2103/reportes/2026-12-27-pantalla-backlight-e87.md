# E87 pantalla: blank=4 -> 0 OK sin leer actual_brightness con el panel apagado (causa confirmada)

- Fecha: 2026-12-27
- @vicentolabs. Mismo kernel que E86 (boot 2ab2bb19), solo cambia el script: no
  se lee `actual_brightness` con el panel apagado; los `echo` de blank van en
  background y se vuelca dmesg a cache en cada paso.

## Resultado (datos/2026-12-27-e87/)
- Inicial: blank=4, actual=3840 (lectura DCS 0x52 OK), gpios 33/34/35/45/107 hi.
- Ciclo 1: blank=4 -> `disable: secuencia stock 0x28/50ms/0x10/120ms` (2.268 s);
  gpios 33/35/45/107 lo, 34 hi; blank leido=1. blank=0 -> blank=0; gpios
  33/34/35/45/107 hi; `actual` leido tras reencender = 3840; dmesg:
  `dsi get 1 byte data from the panel address(0x52)` (7.312 s).
- Ciclo 2: identico (disable 9.327 s; reencendido OK; actual=3840; lectura
  0x52 a 14.352 s).
- Cero timeouts DSI, cero errores de panel en dmesg (solo el disable stock x2
  y las lecturas 0x52).
- Usuario: "ahora esta en negro y lineas de comando de linux" (consola Linux
  visible al final: pantalla encendida tras los dos ciclos).
- Cache E87 sha 90f99e8d56babef14248fcc32dad63a05c4c62faac918bbdb8a2f76c17bff434.
  Android restaurado (boot_completed=1).

## Conclusion
- Confirmado el diagnostico de E86: el fallo del reencendido no es del retardo
  stock de apagado, sino de leer el brillo por DCS con el panel apagado. Esa
  lectura deja `lanes_ready=true` en `mtk_dsi` con el PHY apagado y, al
  reencender, no se reprograma el PHY -> DCS NOP sin CMD_DONE (-62).
- El apagado stock 0x28/50 ms/0x10/120 ms y el reencendido (prepare stock)
  funcionan en el port.
- Siguiente E88: arreglar `hx83102_bl_get_brightness`/`update_status` para no
  mandar DCS con el panel no preparado (flag `prepared` + cache de brillo) y
  repetir el escenario E86 (lectura con panel apagado + blank=4 -> 0).