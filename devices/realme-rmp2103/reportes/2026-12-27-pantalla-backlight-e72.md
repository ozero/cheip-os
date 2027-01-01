# E72 pantalla/backlight: alineado con stock, sin ACK todavia
- Fecha: 2026-12-27
- @vicentolabs. Un cambio por experimento: solo valores del driver SGM37604A.
- No se afirma luz: el usuario no confirmo ver luz en pantalla con E72.

## Cambio aplicado (arbol local ~/mt6768, sin commitear en repo)
- Archivo: drivers/video/backlight/sgm37604a.c
- SGM37604A_CTRL_I2C_ONLY 0x05 -> 0x25 (stock LCM escribe 0x11=0x25).
- MAX_BRIGHTNESS 4095 -> 2047; DEFAULT_BRIGHTNESS 2048 -> 2047.
- Probe-init incondicional como stock (0x10=0x1f, 0x11=0x25, 0x19=0xb3, 0x1a=0x02),
  sin tocar HWEN en probe (en stock lo sube el LCM al final de lcm_init).
  Si falla, dev_warn "probe init (stock values) failed".
- Sin cambios en DTS, panel ni bias en este experimento.

## Build (toolchain local, sin sudo)
- Faltaban flex/bison/bc/m4/libssl-dev en el host. Extraidos .deb en /tmp/opencode/toolchain.
- Claves: PATH=/tmp/opencode/toolchain/usr/bin:$PATH, M4=/tmp/opencode/toolchain/usr/bin/m4,
  BISON_PKGDATADIR=/tmp/opencode/toolchain/usr/share/bison,
  HOSTCFLAGS="-I/tmp/opencode/toolchain/usr/include -I/tmp/opencode/toolchain/usr/include/x86_64-linux-gnu",
  HOSTLDFLAGS="-L/tmp/opencode/toolchain/usr/lib/x86_64-linux-gnu".
- make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=$HOME/build -j4 Image -> OK (14:13).
- UTS_RELEASE 7.4.0-rc6-next-20261211-g3691632d783d-dirty, #21. String "probe init (stock values) failed" presente en Image.
- Boot: work-e72/boot-rmp2103-e72.img sha256 3c706c95e15f23932ed8b6ac4d80e36e0895bcb4b95151e7a154798d7e20763b.
  Reusa ramdisk/cmdline/DTB de E70 (extraidos del boot E70, hashes en work-e72/hashes-e72.txt).
  Kernel gz (ksz 16291540), pagina 2048, header v2, base 0x40000000.
  Image sha256 713cf81e1f0eee93ed7847edb6175a1f0d822b7bccbff2184d5af436af9adfb4.

## Flasheo y prueba (con permisos del usuario)
- Respaldo previo releido de la tablet: backups/.../respaldos-e72/boot-antes-e72.img
  sha256 287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a (identico a E70, Magisk 31.1).
- fastboot flash boot+cache (cache = rootfs E70/Image-e72) OKAY. Alpine arranco (gadget USB serie 0525:a4a7 presente).
- En Linux no se pudo abrir /dev/ttyACM0 sin root (grupo dialout). Logs recuperados del cache tras restaurar boot:
  datos/2026-12-27-e72/cheip-conn.log, dmesg.log, cheip-shell.log (hashes en el diario).
- Usuario puso la tablet en fastboot a mano; boot Magisk restaurado por fastboot OKAY.
- Android verificado: boot_completed=1, RMP2103, Android 11, Magisk root ok.

## Resultado E72 (logs)
- Kernel nuevo corre: backlight max=2047, brightness=2047 (antes 4095).
- GPIO34 (HWEN) sale LOW en probe (GPIOD_OUT_LOW) y el bloque E66 del script lo deja en 0
  antes de escanear: "E66 HWEN brightness=0". Con HWEN bajo, el scan nativo ve ACK falso en todo (0x00).
- Probe-init trata de escribir con HWEN bajo: coherente con no-ACK; el dev_warn puede quedar
  fuera del dmesg.log truncado (671 lineas). No es prueba de ACK.
- Bit-bang E70 (con HWEN forzado alto por script): 0x36 NOACK en i2c7/i2c5/i2c6/i2c3 (quick/read/write/rdwr rc=-1 errno=6).
  Igual que E57-E70. Controles OK: 0x37/0x3e/0x4e en i2c7, 0x6b en i2c5, 0x12 en i2c3.
- Tactil en este arranque: probe inicial sin FW (-2), tras montar rootfs carga FW 131072 B OK (input1). Sin cambio.
- Sin confirmacion visual de luz por el usuario en esta sesion: NO afirmar pantalla encendida.

## Conclusion
- Alinear valores (0x25/2047) NO resuelve el no-ACK. Queda descartada la hipotesis "solo valores".
- Sospecha principal sigue: el chip no esta alimentado/activo en Alpine en el momento del probe
  (HWEN bajo en probe + secuencia de encendido distinta a stock: bias GPIO107->33->35, OCP, reset GPIO45).
  En stock el LCM sube GPIO34 DESPUES de init del panel y escribe 0x10/0x11.
- Nota de diseno: nuestro probe deja HWEN LOW y luego escribe por I2C sin subir HWEN.
  En el siguiente experimento, subir HWEN antes del probe-init (o dejar que update_status lo suba
  ANTES de la primera escritura) es parte del cambio, no mezclar con bias/voltaje.

## Siguiente experimento propuesto (E73, un cambio)
- Driver: en probe, poner HWEN alto (usleep 50ms como update_status) ANTES de 0x10/0x11/0x19/0x1a.
  Nada mas. Si hay ACK, recien entonces E74 bias 10ms/OCP 5.5V.
- Si sigue sin ACK con HWEN alto en probe: comparar regulator_summary Alpine vs Android
  (ya guardados) buscando el riel/VIN del SGM (ni stock ni mainline definen *-supply para el SGM).

## Archivos
- work-e72/hashes-e72.txt, work-e72/boot-rmp2103-e72.img, work-e72/Image-e72(.gz)
- datos/2026-12-27-e72/{cheip-conn,dmesg,cheip-shell}.log