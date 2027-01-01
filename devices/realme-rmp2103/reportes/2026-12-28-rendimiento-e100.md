# E100 - prueba limpia sin instrumentacion

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e100/logs/
- Montaje: boot E97/E99 + cache work-e100/cache-e100.img (sha256
  a6003041f0dc1d3e34315580a915450d8217784aad18f1d8424567e64e132c9c).
- Cambio funcional: ninguno; solo quitar la traza LD_PRELOAD y el lector raw
  de E99 para repetir la prueba limpia.

## Resultado
- El lag de E99 era la instrumentacion. Sin traza el sistema responde mejor,
  pero aun se nota lento con el render por software.
- Logs: cheip-shell arranca con linuxkms-software a 1200x2000, scale 2.
  loadavg 0.00, ~3.6 GB de RAM libre. Sin errores en dmesg.

## Siguiente
- E101: mirar por que la CPU no cambia de frecuencia (cpufreq).
