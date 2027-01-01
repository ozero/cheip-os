# Autorotacion automatica - diagnostico

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: dump Android E72, /sys/firmware/devicetree de Android, logs E106.

## Que hay
- Android confirma acelerometro y giroscopio (vendor MTK) y luz ltr578_l.
- En Android existen /dev/gsensor, /dev/gyroscope, /dev/scp, /dev/sensorlist
  y las particiones scp1, scp2, sspm_1, sspm_2.
- El DT vivo de i2c1@11008000 no tiene nodos hijo de sensores.
- cheip-shell lee el acelerometro por IIO (/sys/bus/iio/devices/.../
  in_accel_x_raw) o iio-sensor-proxy; si no hay, imprime "rotate: no
  accelerometer" a los 30 s.

## Conclusion
- El sensor hub es el SCP de MediaTek con firmware propietario. En mainline
  no hay driver para ese stack, asi que la autorotacion automatica real no
  es viable ahora sin portar SCP/SSPM.

## Alternativas
- Rotacion manual desde la shell (ya existe) y/o dejar horizontal por
  defecto.
