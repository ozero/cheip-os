# E84 pantalla/backlight: DCS 0x51 del panel (como Android) -> imagen y control de brillo OK

- Fecha: 2026-12-27
- @vicentolabs. Frente pantalla/backlight. Un solo cambio logico respecto a E76/E82/E83:
  activar la backlight DCS del panel (ruta stock) y desligar el panel del SGM.

## Cambio (REA Android -> port)
- `drivers/gpu/drm/panel/panel-himax-hx83102.c`: `.has_backlight = true` en
  `realme_rmp2103_hx83_desc` (activa `hx83102_create_dcs_backlight`, max 4095,
  DCS 0x51 set / 0x52 get, ya presente en el driver mainline).
- `arch/arm64/boot/dts/mediatek/mt6768-realme-rmp2103.dts`: quitado
  `backlight = <&sgm_backlight>;` de `panel@0` (nodo y driver SGM intactos).
- Base stock: Android manda la luminosidad normal por DCS 0x51 (`bl_level`
  {0x51,0x02,{0x0F,0xFF}}), no por el SGM; solo `lcm_init` escribe 0x10/0x11 al SGM.
- Kernel recompilado (Image sha 785cdc4a..., DTB sha 7641ab7f...) y boot E84
  sha 51cfa589... empaquetado con ramdisk/cmdline E72. Cache E84 (base E75)
  sha d3d2e633... con script que solo lee/escribe la backlight DCS (sin tocar SGM/HWEN).

## Resultado (datos/2026-12-27-e84/)
- `/sys/class/backlight/14014000.dsi.0` registrada: max=4095, type=raw.
  `sgm37604a` sigue presente (2047/2047) pero el panel ya no la usa.
- Escrituras por sysfs a la DCS: 4095 -> rc=0 actual=3840; 100 -> rc=0 actual=0;
  0 -> rc=0 actual=0; 4095 -> rc=0 actual=3840. Sin errores en dmesg.
- Lectura de vuelta por DCS 0x52: dmesg `dsi get 1 byte data from the panel address(0x52)`.
  (El panel devuelve 3840 para 4095; a 100 devuelve 0. Revisar en E85 con LUT stock.)
- gpio-33/34/35/45 out hi, gpio-107 out hi (regulator-lcd-1v8); fb0 blank=4.
  Sin warnings de probe hx83102/panel.
- CONFIRMACION VISUAL DEL USUARIO: "veo pinguinos de linux, como 8 tux, y varias
  lineas de codigo, como iniciando linux server". Es decir: el panel muestra imagen
  (fbcon del kernel) y la backlight DCS enciende/regula.

## Conclusion
- Camino stock de pantalla portado: panel HX83102 inicializado (secuencia stock E76)
  + luminosidad por DCS 0x51. Pantalla con imagen y control de brillo desde Alpine.
- Anotacion: fb0 blank=4 en sysfs pero la imagen se ve; revisar si es solo estado
  del fb helper o afecta unblank en pmOS.
- Siguiente (E85): fidelidad stock de la LUT exponencial (max normal 3604/1023,
  map_exp) en `hx83102_bl_update_status`, y probar pantalla+brillo+tactil en el
  rootfs postmarketOS real (sin cache Alpine).
- Evidencia visual de E84: datos/2026-12-27-e84/evidencia-visual-e84.webp (foto de la consola con tux); confirmado por el usuario como primera vez que se ve.
