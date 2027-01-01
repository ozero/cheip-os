# E85 pantalla/backlight: LUT exponencial stock (max normal 3604) verificada

- Fecha: 2026-12-27
- @vicentolabs. Un solo cambio respecto a E84: aplicar en la backlight DCS la misma
  LUT exponencial que Android para niveles por debajo del max normal (3604).

## REA Android en caliente (2026-12-27, solo lectura)
- `/sys/class/leds/lcd-backlight`: max=4095, brightness=1114 (brillo real).
  Nodo DTS stock: led@6 compatible "mediatek,lcd-backlight", led_mode=5.
  -> Android mueve el brillo normal por `lcm_setbacklight_cmdq` -> DCS 0x51.
- `/sys/class/backlight/sgm_bl`: max=2047, brightness=2047 (actual=2047);
  `/sys/class/leds/sgm_bl`: brightness=0. El SGM no se usa para brillo.
- LUT stock: `init_global_exp_backlight` (lut_index[41]/lut_value1[41] escalados
  3604/1023); `lcm_setbacklight_cmdq`: clamp 4095; si 0<level<3604 -> map_exp[level].

## Cambio aplicado (~/mt6768, sin commit)
- `panel-himax-hx83102.c`:
  - `HX83102_MAX_NORMAL_BRIGHTNESS 3604`; campo `bl_lut[3605]`/`bl_lut_ready` en
    `struct hx83102`; flag `stock_brightness` en desc (solo realme_rmp2103_hx83_desc).
  - `hx83102_build_exp_lut()` replica exacta de map_exp (misma aritmetica entera).
  - `hx83102_bl_update_status()`: si hay LUT y 0<level<3604, envia bl_lut[level].
  - backlight register data pasa de dsi a ctx (para leer desc/LUT).
- Image sha 544c9e04d9ce74ab1a9a33d3ce714a748f0cfdfe00caa3e4d028c873ebb5f021
- DTB sin cambios (7641ab7f...). Boot E85 sha 3edbe19189dd46324952686920e77bc8cea2252fd3cc1904d973be8f770eba9d.
  Cache E85 base E75 sha b5a1e07f01d1a393ccaecd81346660e66215c7d126c6665c98fa599cec0b440b.

## Resultado (datos/2026-12-27-e85/)
- writes (level -> LUT -> actual leido por DCS 0x52):
  4095 -> 4095 -> 3840; 3604 -> 3604 -> 3584; 3603 -> 3602 -> 3584;
  2047 -> 1040 -> 1024; 1114 -> 273 -> 256; 500 -> 48 -> 0; 100 -> 16 -> 0;
  0 -> 0 -> 0; final 1114 -> 273 -> 256. Todos rc=0, sin errores dmesg.
- Lectura 0x52 devuelve solo el byte alto del valor (actual = floor(valor/256)*256);
  por eso 3604 y 3603 dan 3584, pero 2047 (1040 vs 1792 sin LUT) y 1114 (273 vs 1114)
  confirman que la LUT se aplica.
- CONFIRMACION VISUAL DEL USUARIO: "avanzo bastante mas lineas, y la secuencia de
  brillo de pantalla perfecta, veia como alumbraba mucho quitaba de alumbrarse y asi".
- Foto de E84 guardada en datos/2026-12-27-e84/evidencia-visual-e84.webp.

## Conclusion
- Brillo del port = camino stock: DCS 0x51 con LUT exponencial (max normal 3604) y
  directo por encima (hasta 4095). Pantalla con imagen y regulacion visible.
- Pendiente: probar en rootfs postmarketOS real (no hay imagen local; solo initramfs
  pmOS + cache Alpine), y detalles menores stock (50 ms entre 0x28 y 0x10 al apagar).