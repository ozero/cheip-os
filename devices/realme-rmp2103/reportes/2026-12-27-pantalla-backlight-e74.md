# E74 pantalla/backlight: va09 boot-on presente, sigue sin ACK
- Fecha: 2026-12-27
- @vicentolabs. Un cambio por experimento respecto a E73: solo el riel va09 en DTS.
- No se afirma luz: el usuario no confirmo ver luz en pantalla con E74.

## Cambio aplicado (arbol local ~/mt6768, sin commitear en repo)
- Archivo: arch/arm64/boot/dts/mediatek/mt6768-realme-rmp2103.dts
- Nuevo nodo regulator-va09: compatible regulator-fixed, regulator-name "va09",
  900000-900000 uV, enable-ramp-delay 264, regulator-boot-on.
  Replica el valor del stock (mt6358.dtsi de fabrica: ldo_va09 fijo 0.9V boot-on).
- Nadie consume va09 por -supply todavia. Sin cambios en drivers, panel ni bias.

## Build y boot
- DTB regenerado con make ... mediatek/mt6768-realme-rmp2103.dtb (string "va09" presente).
  DTB e74 sha256 425c228a90617432e235432f051a0097929a0aab27cc22c3b8c1a016f6c83c32
  (distinto del DTB e70 457c909d...).
- Kernel: el mismo Image de E73 (#22) reutilizado tal cual (Image-e73.gz 954f3ebdf23de477892194a1f94b269c13b3437c910fa3abf89970a05b723776).
- Boot: work-e74/boot-rmp2103-e74.img sha256 19aba0c3b92c3a7c7c73b13f10bf1b4cda69b568c94c2237cf882f210a9ae467.
  Ramdisk/cmdline de E70, cache/rootfs de E70. Hashes en work-e74/hashes-e74.txt.
- Respaldo boot-antes-e72 verificado por sha antes de flashear.

## Flasheo y logs (con permisos del usuario)
- fastboot flash boot+cache OKAY. Alpine arranco. Usuario puso fastboot a mano; boot Magisk restaurado OKAY.
- Android verificado: boot_completed=1, RMP2103, Android 11, Magisk root ok.
- Logs en datos/2026-12-27-e74/: cheip-conn.log 506e8a7e... (743K), dmesg.log ad9e30eb... (53K),
  cheip-shell.log 320fcd59... (148K), regulator-android-vivo.txt a8d024d5...

## Resultado E74 (logs)
- va09 presente en Alpine: regulator_summary "va09 1 0 0 unknown 900mV" y sysfs uV=900000.
- Backlight max=2047 igual. Sin linea "probe init ... failed" en logs (dmesg truncado; exito tampoco imprime).
- Bit-bang 0x36: NOACK en i2c7/i2c5/i2c6/i2c3 (quick rc=-1 errno=6). Igual que E72/E73.
- Tactil: mismo patron (FW 131072 B OK en input1 tras montar rootfs). Sin cambio.

## Comparacion de rieles Android vivo vs Alpine E74
- Android (43 rieles) vs Alpine (47, incluye lcd-1v8/vpos/vneg y dvfsrc): nombres casi identicos.
- Solo Android: vcn33_bt / vcn33_wifi (en Alpine colapsan en vcn33). Solo Alpine: lcd-1v8, lcd-vpos, lcd-vneg, dvfsrc-vcore/vscp, vcn33.
- Estados que difieren: va09 (enabled Android, fijo sin estado en Alpine por ser regulator-fixed boot-on),
  vcn18 (disabled Android / enabled Alpine por consys), vgpu (disabled Android / enabled Alpine).
  Ningun otro riel PMIC enabled en Android falta en Alpine.

## Conclusion E74
- Activar va09 NO hace que el SGM conteste. Descartado como causa unica (junto a valores E72 y HWEN E73).
- Quedan: (a) secuencia completa de encendido del panel distinta a stock (bias 1v8/+/- con retardos,
  reset GPIO45, OCP 5.5V), (b) un riel no-PMIC/fijo de placa aun no modelado, (c) combinacion.
- OjO: el diagnostico actual fuerza brillo 0->2047 varias veces antes del bb-scan final.
  El NOACK final sigue siendo tras esa secuencia, no justo tras probe.

## Siguiente experimento propuesto (E75, un cambio, a decidir con @vicentolabs)
- Arranque limpio sin tocar brillo: escanear 0x36 nada mas arrancar (script de arranque nuevo),
  para aislar probe de los bloques E66/E69 que apagan y encienden HWEN.
- Si el escaneo limpio da ACK: el problema era la secuencia del script/panel, no el chip.
  Si sigue NOACK: replicar secuencia stock en el panel (GPIO107 -> GPIO33 -> GPIO35 10ms, OCP 0x14, reset GPIO45)
  en un solo cambio, sin tocar voltajes del DTS en el mismo paso.
- Secundario en paralelo (solo lectura): buscar en fabrica.dts un fixed-regulator/gpio de placa
  que alimente al SGM y que no este en el DTS mainline (revisar nodos regulator-fixed de fabrica).