# E116 - Pantalla negra resuelta: faltaba el brillo DCS en el kernel

- Fecha: 2026-12-29
- Autor: @vicentolabs
- Datos: work-e115/logs1/, work-e116/
- Montaje E116: boot work-e116/boot-rmp2103-e116.img (sha256
  537974a15f7e3d43730d5d0e6bde21e836fa476ecc36a321abf969868e9510d9) + cache
  E115 (work-e115/cache-e115.img, sha256 f9b83532..., con data.json modificado
  en runtime: screen_timeout=5).
- Kernel E116: Image sha256
  c3822a66de97e72dc0edbe76213733ab5dd22b88ec27613de136572ffc79791e,
  kernel.gz sha256
  5fd4f450a012a377a7f937906e62f74e402e7c056f08e40b51c3351b16eb7d1a.
  DTB y ramdisk de E112.

## Antecedentes

- E113, E113d, E113e, E113f, E114 y E115 se vieron con pantalla negra.
- E114 uso la cache E112 exacta y el boot E112 exacto (sha256
  72016db026811f77cfba37ce07a56bdbbc359874a14a5ce8a7feca0810224a8c).
- E115 anadio SSH (authorized_keys) e IPv4 192.168.7.2 en usb-net.sh.
  En vivo: shell activo, DSI enabled/connected, crtc-0 active=1, plane-0
  con fb del shell, clocks DSI activos, reguladores lcd-1v8/vpos/vneg
  encendidos y gpio 33/35/45/107 en alto.
- Android E72 se ve en la misma tablet: panel y hardware bien.
- El backlight SGM37604A no responde en I2C (E83 lo comprobo con bit-bang
  real: NOACK en 0x36). Su driver deja GPIO34 en bajo al registrar el
  dispositivo porque no llama a update_status en probe. Forzar bl_power=0,
  brightness=2048/4095 y GPIO34 en alto no da luz. Tampoco da luz escribir
  la secuencia stock 0x10=0x1f, 0x11=0x25, 0x19=0xff, 0x1a=0x0f.

## Causa

- El parche 0004 del repo solo tenia la secuencia init y el desc basico del
  panel. Le faltaban los cambios ya probados en E76-E92:
  stock_sequence (reset y bias stock, deep sleep stock y tiempos de
  encendido), has_backlight (brillo DCS 0x51/0x52), la LUT exponencial
  stock (E85) y prepared/last_brightness (E88).
- El arbol ~/mt6768 si tenia todo eso, pero el patch 0004 no lo reflejaba.
  El kernel E112 se recompilo desde un arbol limpio con los parches del
  repo, y por eso no registro /sys/class/backlight/14014000.dsi.0.
- El kernel en marcha (E112/E115) solo tenia sgm37604a. El panel no
  recibia la orden DCS 0x51 de brillo y la pantalla quedaba negra aunque
  DSI, CRTC y el shell estuvieran activos. No era necesario tocar el shell
  ni el page flip asincrono de E113.

## Arreglo y resultado E116

- Kernel compilado desde ~/mt6768 (panel con secuencia stock, has_backlight
  y LUT) con el driver tactil de E112 (parche 0006):
  Image c3822a66..., kernel.gz 5fd4f450... y boot 537974a1....
- En vivo: /sys/class/backlight/14014000.dsi.0 existe con max=4095,
  brightness=4095, actual_brightness=3840 y bl_power=0; sgm37604a sigue
  presente con 2047. gpio 33/34/35/45/107 en alto. cheip-shell.log normal
  (linuxkms-femtovg, 1200x2000, 90 grados, fps fixed 60).
- El usuario confirma: "Si, se ve la interfaz".

## Repo

- kernel/0004 actualizado al parche acumulado del panel (436 lineas,
  sha512 75fb6de76579f73a70fe82f31d8fb265223cc4c94406ceef7743d44e0cdc0169aa384cc8613ca1837a8d94f98661b695b2d4f2fee497181a8c991be9010afbd6).
- Verificado: base + nuevo 0004 es identico al driver de ~/mt6768 que uso
  E116.
- APKBUILD actualizado con el sha512 nuevo.

## Pendiente

- E113 (page flip asincrono) sigue sin confirmar. Repetirlo sobre E116 sin
  sonda ni LD_PRELOAD y medir el lag de libinput.
- El SGM37604A no se usa; el brillo va por DCS 0x51 como en Android.
