# E89 pantalla: 2 ciclos blank=4 -> leer apagado -> blank=0; fix confirmado, commit no se cuelga

- Fecha: 2026-12-27
- @vicentolabs. Kernel = E88 (fix `prepared`/`last_brightness`) + instrumentación
  temporal `dev_info` (`disable: fin rc`, `unprepare: apagando gpios/reguladores`,
  `prepare: ok`). Image 58f65ca4..., boot 07270e72..., cache 17b53877..., DTB
  7641ab7f.
- Script con timestamps de /proc/uptime, subcada echo/lectura en background con
  log de su rc, espera final de 15 s y volcado de ps/stack/estado DRM.

## Resultado (datos/2026-12-27-e89/)
- Inicial [2.09]: blank=4, actual=3840, gpios 33/34/35/45/107 hi.
- Ciclo 1: echo4 [2.10]->fin rc=0 [2.36]; dmesg: disable stock 2.118, fin rc=0
  2.325, unprepare 2.326 (gpios 33/35/45/107 low). Lectura actual_brightness
  apagado = 0 (cache, sin DCS). echo0 [5.14]->fin rc=0 [5.76]; prepare: ok
  5.617; gpios los 5 hi; actual=3840 por DCS 0x52 (8.16).
- Ciclo 2: echo4 [10.16]->fin rc=0 [10.42]; dmesg: disable stock 10.191, fin
  rc=0 10.398, unprepare 10.398. A los 11.905 s aparece un `prepare: ok` que NO
  pidió el script (el script solo dormía 10.4-12.17). Por eso a las [12.17] los
  gpios están hi y la lectura "apagada" da 2048 (el panel ya estaba
  preparado/encendido por otro commit). echo0 [13.20]->fin rc=0 [13.25]
  (inmediato, ya estaba encendido). actual encendido = 3840.
- Cero timeouts/errores de panel en dmesg. Ningún echo ni lectura se quedó
  colgado (todos rc=0). ps final: solo init, feed-watchdog y el script (sin
  procesos atascados en D estado).
- Usuario (repetición tras reiniciar el mismo boot+cache): "si parpadeo, cargo
  tux con varios pinguinos y luego parpadeo cargando la consola 2 veces mas".
- Android restaurado (boot_completed=1).

## Conclusion
- El fix E88 funciona en ambos ciclos: `disable` termina rc=0, `unprepare`
  apaga gpios/reguladores en los dos, y la lectura de brillo con el panel
  apagado devuelve cache sin DCS.
- El "ciclo 2 anómalo" de E88 no es un commit colgado: algo re-prepara el panel
  ~1.5 s después del disable del ciclo 2. E90 identifica al culpable con pila.