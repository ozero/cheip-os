# E118 - Sensores de camara identificados en Android vivo

- Fecha: 2026-12-30
- Autor: @vicentolabs
- Datos: devices/realme-rmp2103/datos/2026-12-30-e118-android-camaras/

## Objetivo

Identificar los sensores reales de la tablet y sus datos de hardware
(bus I2C, reloj, lineas MIPI, GPIO, reguladores) antes de tocar el
kernel mainline.

## Metodo

1. Desde fastboot se flasheo el boot de Android E72
   (backups/realme Pad RMP2103/respaldos-e72/boot-antes-e72.img) y se
   arranco Android 11.
2. Con adb y root se abrio la app de camara:
   am start -a android.media.action.STILL_IMAGE_CAMERA
3. Se leyo dmesg, /proc/driver/camera_info y /proc/interrupts.
4. Se pulso el conmutador de camara (tap 962 1806) para abrir la frontal.
5. Se extrajo el dtbo.img de Android y se decompilo para leer pinctrl,
   reguladores y nodos de camara.

## Resultados

- Trasera: hi846a_mipi_raw, sensor id 0x4608, i2c2, MIPI 4 lanes,
  MCLK 24 MHz, 3264x2448, formato Gb.
- Frontal: gc08a3b_mipi_raw, sensor id 0x8a3, i2c4, MIPI 4 lanes,
  MCLK 26 MHz, 3264x2448, formato R.
- /proc/driver/camera_info confirma ambos: seninf tipo 1 (MIPI),
  driving current 2 mA, sin PDAF y sin HDR.
- dtbo Android: cam0 MCLK GPIO99 (funcion 1, CMMCLK0) y reset GPIO97;
  cam1 MCLK GPIO100 (funcion 1, CMMCLK1) y reset GPIO102.
- Reguladores: cam0 vcama1, cam1 vcama2, ambos comparten vcamd y
  vcamio; vcamaf existe en ldo_vldo28.
- El dtbo declara hi846a/hi846b y sc800csa/sc800csb en
  cam0/cam1_enable_sensor, pero /vendor/lib64 solo trae los modulos
  hi846a/b y gc08a3a/b, no hay sc800.
- /proc/interrupts Android: cam2 251, cam3 252, camsv1..4 258/259/256/257,
  ccu 261; cam1 250 no aparece.

## Estado mainline

- El arbol ~/mt6768 ya tiene drivers media i2c mainline hi846 y gc08a3,
  pero en la config estan desactivados:
  CONFIG_VIDEO_HI846 y CONFIG_VIDEO_GC08A3 no set.
- No hay driver host MTK de camara mainline para MT6768 (seninf, CAMSV,
  PHY CSI-2); el rootfs de E116 no trae libcamera ni libcamerasrc.
- La app de Cheip usa libcamera via GStreamer (libcamerasrc).

## Que sigue

- E119: probar en mainline el probe de los dos sensores: habilitar
  drivers, anadir nodos DT en i2c2/i2c4, pinctrl MCLK/reset y
  reguladores PMIC. Un probe correcto confirma I2C, alimentacion, reset y
  reloj antes de portar PHY, seninf y CAMSV.
- La tablet se restauro a Cheip OS E116 (boot work-e116, SSH OK).
