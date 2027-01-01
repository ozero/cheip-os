# E92 pantalla: reanudación con tiempos stock (0x11 -> 150 ms -> 0x29 -> 20 ms) + 2 ciclos deep sleep limpios

- Fecha: 2026-12-27
- @vicentolabs. Cambio único: en `hx83102_prepare` (solo `stock_sequence`/rmp2103)
  tras la tabla init: 0x11 -> 150 ms (antes 120) -> 0x29 -> 20 ms; en
  `hx83102_enable`, el `msleep(130)` solo para paneles no stock (rmp2103 ya
  espera los 20 ms stock tras 0x29, igual que la tabla
  lcm_initialization_setting de Android: 0x11, DELAY 150, 0x29, DELAY 20,
  luego BL_EN=1 + SGM).
- Incluye el apagado deep sleep de E91. Image 4875b6f4..., boot 9ec75fd7...,
  cache 0663bc08..., DTB 7641ab7f.
- Script con ciclos compactos (sleep 1) para que ambos terminen antes del poll
  de DRM (~11.9 s de uptime).

## Resultado (datos/2026-12-27-e92/)
- Ciclo 1: echo4 [2.16]->fin rc=0 [2.39] (disable deep sleep 2.183); gpios
  33/35/45/107 low; lectura apagada = 0 (cache); echo0 [4.19]->fin rc=0 [4.73]
  (0.54 s); gpios los 5 hi; DCS 0x52 a las 5.215 y actual=3840.
- Ciclo 2: echo4 [6.22]->fin rc=0 [6.46] (disable deep sleep 6.248); gpios low;
  lectura apagada = 0 (cache); echo0 [8.25]->fin rc=0 [8.79]; gpios los 5 hi;
  DCS 0x52 a las 9.279 y actual=3840.
- Cero timeouts/errores de panel. Usuario: "Parpadeó 2 veces y volvió".

## Conclusion
- Ambos ciclos limpios y antes del poll: apagado stock (deep sleep), gpios
  off/on, lectura de brillo con el panel apagado desde cache (sin DCS), y
  reencendido con los tiempos stock. Secuencia de pantalla alineada con el
  Android 11 original (apagado sin gesto + reanudación lcm_init).
- Android restaurado (boot_completed=1).