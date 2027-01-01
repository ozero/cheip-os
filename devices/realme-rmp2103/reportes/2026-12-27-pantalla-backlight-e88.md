# E88 pantalla: fix `prepared`/cache de brillo en el driver (ciclo 1 OK; ciclo 2 anómalo)

- Fecha: 2026-12-27
- @vicentolabs. Kernel con fix E88: Image e50cf3fd1442e13e..., boot
  02f1e6c0dca0bee4..., cache e429eb308c4916a5..., DTB 7641ab7f... (mismo
  que E84).
- Cambio (panel-himax-hx83102.c): campos `bool prepared` y `u16 last_brightness`;
  `prepared=false` al inicio de `hx83102_unprepare`, `prepared=true` al final OK
  de `hx83102_prepare`; `hx83102_bl_update_status` retorna 0 sin DCS si
  `!prepared` (y cachea el brillo tras DCS OK); `hx83102_bl_get_brightness`
  devuelve `last_brightness` sin DCS si `!prepared`.
- Escenario: igual que E86 (blank=4 -> leer actual_brightness con panel apagado
  -> blank=0), dos ciclos, pero ahora los echo van en background y se vuelca
  dmesg a cache en cada paso. El script volcó dmesg ~6 s después del disable
  del ciclo 2 (no capturó posibles warnings posteriores).

## Resultado (datos/2026-12-27-e88/)
- Inicial: blank=4, actual=3840, gpios 33/34/35/45/107 hi.
- Ciclo 1 OK: blank=4 -> disable stock (2.132 s), gpios 33/35/45/107 low
  (34 hi); lectura de actual_brightness con panel apagado devuelve 0 (cache,
  SIN DCS 0x52, sin timeouts); blank=0 -> gpios los 5 hi, blank=0,
  actual=3840 por DCS 0x52 (8.172 s). Cero timeouts/errores de panel.
- Ciclo 2 anómalo: disable stock a 10.187 s pero los gpios siguen HIGH; la
  lectura apagada devuelve 2048 con log "dsi get 1 byte data from the panel
  address(0x52)" a 12.189 s (panel/DSI siguen activos: `prepared` aún true,
  solo se ejecutó `disable`, no `unprepare`/poweroff). Luego actual=3840
  (16.219 s). No hay ningún aviso "Skipping prepare of already prepared
  panel" en dmesg: `unprepare` sí debió ejecutarse más tarde.
- Usuario: "ahora esta viendose el final de la consola" (pantalla encendida
  al final).
- Android restaurado (boot_completed=1), cache leída en
  work-e88/cache-e88-leido.img.

## Conclusion
- El fix `prepared`/cache funciona en el ciclo 1: la lectura de brillo con el
  panel apagado ya no manda DCS ni rompe el reencendido.
- Queda una anomalía en el ciclo 2: el commit del blank=4 se queda entre
  `disable` y `post_disable`/`unprepare` (gpios sin bajar ~2 s), y el script
  volcó dmesg demasiado pronto para ver si luego hubo warnings (flip_done /
  vblank). No reproducido en E87 (sin lectura apagada).
- Siguiente E89: instrumentación temporal en el driver (`disable: fin rc`,
  `unprepare: apagando gpios/reguladores`, `prepare: ok`), timestamps de
  /proc/uptime en el script, rc de cada echo y espera final de 15 s con
  warnings, stack de procesos y estado DRM.
## Actualizacion (E89/E90)
- La anomalia del ciclo 2 no era un commit colgado: el poll de conectores de
  DRM (output_poll_execute) dispara un hotplug de fbdev a los ~11.9 s de
  uptime y re-prepara/enciende el panel aunque blank=1. Coincidia con el disable
  del ciclo 2 de E88/E89. Ver reportes E89 y E90.
