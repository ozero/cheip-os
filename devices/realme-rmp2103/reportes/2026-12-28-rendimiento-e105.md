# E105 - GPU fija a 950 MHz y rootfs recortado

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e105/logs/
- Montaje: boot E102 + cache work-e105/cache-e105.img (sha256
  0a21074e338f344b1530c3c06bd9a310edc097a4da18b0ff24dd5dd9904c7b44).
- Cambio funcional: en cheip-conn.sh fijar min_freq=max_freq=950000000 en
  /sys/class/devfreq/13040000.gpu (si no hay governor performance) y quitar
  /lib/modules, /usr/share/X11 y weston del rootfs para liberar espacio.

## Resultado
- Estado: policy0 performance 1.8 GHz, policy6 performance 2.0 GHz,
  GPU fija a 950 MHz. 14336 bloques libres (56 MiB).
- Usuario: "muy fluida! genial". Confirmado.
- Efecto colateral: al quitar /usr/share/X11 se rompio xkbcommon
  (no encuentra rules/evdev). Se restaura en E106.
