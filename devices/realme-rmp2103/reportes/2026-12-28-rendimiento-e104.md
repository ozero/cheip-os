# E104 - CPU en performance y prueba de GPU fija

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e104/logs/
- Montaje: boot E102 + cache work-e104/cache-e104.img (sha256
  7e114a1300136f463ed71e80dccf876cc28649f6a2566865742f1247c4661be8).
- Cambio funcional: en cheip-conn.sh poner scaling_governor=performance en
  policy0 y policy6, y probar la GPU al maximo.

## Resultado
- CPU A55 a 1.8 GHz y A75 a 2.0 GHz fijos.
- GPU: el governor simple_ondemand sigue; a los ~17 s sube a 950 MHz y se
  queda ahi. Aun asi no baja de 299 MHz al principio.
- Temperaturas 35-46 C. Sin errores.

## Siguiente
- E105: fijar min_freq=max_freq=950000000 y recortar el rootfs.
