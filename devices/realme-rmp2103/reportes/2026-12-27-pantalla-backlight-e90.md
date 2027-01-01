# E90 pantalla: el `prepare` espontáneo es el poll de conectores DRM (output_poll_execute) a los ~11.9 s de arranque

- Fecha: 2026-12-27
- @vicentolabs. Kernel = E88 + `dump_stack()` temporal en `hx83102_prepare`.
  Image dda6111b..., boot 032823b0..., cache 494a8bf8..., DTB 7641ab7f.
- Script: ciclo 1 blank=4 y espera de 10 s vigilando gpios/blank cada segundo
  + dmesg a los 2/5/8/10 s; después lectura apagada, blank=0, lectura; luego
  ciclo 2 corto (blank=4, lectura apagada, 3 s, blank=0, lectura).

## Resultado (datos/2026-12-27-e90/)
- Ciclo 1: echo4 3.25 (uptime) -> disable stock 3.275, fin rc=0 3.481,
  unprepare 3.481 (gpios 33/35/45/107 low). Gpios siguen low en t=2..8
  (5.26..11.33). En t=9 (12.35) gpios ya hi: algo reencendió el panel.
  dmesg: `prepare: ok` a las 11.905 s con pila:
  output_poll_execute -> drm_client_dev_hotplug -> drm_fbdev_client_hotplug ->
  drm_fb_helper_hotplug_event -> drm_fb_helper_set_par ->
  __drm_fb_helper_restore_fbdev_mode_unlocked -> commit atomic -> pre_enable ->
  hx83102_prepare (kworker/2:5, workqueue events).
  Lectura "apagada" a las 13.38 da 3840 (el poll restauró el modo fbdev,
  re-habilitó backlight y dejó blank=1 en fbcon).
- Ciclo 2: echo4 18.42 -> disable 18.452, fin rc=0 18.658, unprepare 18.658;
  gpios low a 20.43, 21.45 y 23.45; lectura apagada = 0 (cache); echo0 23.47 ->
  prepare 23.893 con pila `sh -> store_blank -> fb_blank_from_user ->
  drm_fb_helper_blank -> ... -> hx83102_prepare`; gpios hi; actual=3840.
- Cero timeouts/errores de panel. Usuario: "Volvió sola y se ve la consola" y
  "esta vez la consola tiene muchas lineas" (las pilas de dump_stack).

## Conclusion
- El prepare espontáneo de E88/E89 (y de E90 ciclo 1) es el sondeo de
  conectores de DRM (`output_poll_execute`) que se dispara una vez a los ~11.9 s
  de uptime: trata el poll como hotplug, fbdev restaura el modo y el panel se
  re-prepara/enciende aunque `blank=1`. Es comportamiento genérico de DRM/fbdev
  con este conector (polled), no del driver del panel ni un commit colgado.
- En E88/E89 el ciclo 2 (disable ~10.2 s) coincidía con ese poll a 11.905 s;
  por eso los gpios seguían altos y la lectura apagada daba 2048.
- El fix E88 `prepared`/`last_brightness` queda validado. Se retiró toda la
  instrumentación temporal (dev_info y dump_stack); fuente limpia recompilada
  (Image 42e8a0b6..., mismo fix que el boot E88 02f1e6c0 ya probado).
- Android restaurado (boot_completed=1).