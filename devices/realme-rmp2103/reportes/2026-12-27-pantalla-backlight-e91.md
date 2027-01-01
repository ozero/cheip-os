# E91 pantalla: apagado stock deep sleep (sin gesto) 0x28/40ms/0x10/70ms/0xB9/0xB1/10ms

- Fecha: 2026-12-27
- @vicentolabs. Cambio único en `hx83102_disable` (solo `stock_sequence`/rmp2103):
  sustituye sleep_mode_in (0x28/50/0x10/120) por la secuencia deep sleep stock
  sin gesto: 0x28 -> 40 ms -> 0x10 -> 70 ms -> 0xB9 {0x83,0x10,0x2E} ->
  0xB1 {0x11} -> 10 ms. El resto de paneles sigue 0x28+0x10 -> 150 ms.
- Image bc0ef267..., boot 4b68cef9..., cache 48d0969e..., DTB 7641ab7f.
- Script: 2 ciclos blank=4 -> leer actual_brightness apagado -> blank=0, con
  gpios y dmesg por paso.

## Resultado (datos/2026-12-27-e91/)
- Ciclo 1: echo4 [3.18]->fin rc=0 [3.41]; dmesg `disable: stock deep sleep
  0x28/40ms/0x10/70ms/0xB9/0xB1/10ms` 3.204; gpios 33/35/45/107 low (34 hi);
  lectura apagada = 0 (cache, sin DCS); echo0 [6.21]->fin rc=0 [6.83]; gpios los
  5 hi; `dsi get 1 byte data from the panel address(0x52)` 8.245 y actual=3840.
- Ciclo 2: echo4 [10.24]->fin rc=0 [10.47] con el mismo disable deep sleep
  10.260; a las [12.25] gpios hi y lectura apagada=3328: de nuevo el poll de DRM
  (`output_poll_execute`, ~11.9 s de uptime, ver E90) re-preparó el panel antes
  de la lectura. echo0 [13.28]->fin rc=0 [13.32]; actual=3840 a las 15.30.
- Cero timeouts/errores de panel en dmesg. Usuario: "Se ve la consola al final".

## Conclusion
- La secuencia deep sleep stock se ejecuta en ambos apagados y el panel
  reacciona bien (el poll de fbdev lo re-inicializa y responde al DCS 0x52).
- El ciclo 1 valida el ciclo completo deep sleep -> cache -> reencendido ->
  actual=3840; el ciclo 2 vuelve a coincidir con el poll a 11.9 s.
- Siguiente E92: tiempos de reanudación stock (0x11 -> 150 ms -> 0x29 -> 20 ms,
  sin el msleep(130) extra en enable para rmp2103) con ciclos compactos antes
  del poll.