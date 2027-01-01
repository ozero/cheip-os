# E73 pantalla/backlight: HWEN alto antes de probe-init, sigue sin ACK por bit-bang
- Fecha: 2026-12-27
- @vicentolabs. Un cambio por experimento respecto a E72: solo HWEN en probe.
- No se afirma luz: el usuario no confirmo ver luz en pantalla con E73 en esta sesion.

## Cambio aplicado (arbol local ~/mt6768, sin commitear en repo)
- Archivo: drivers/video/backlight/sgm37604a.c (sobre E72: 0x11=0x25, max/default 2047).
- En probe, antes de la primera escritura I2C: gpiod_set_value_cansleep(enable_gpio, 1) + usleep 50-60ms.
- Si probe-init falla: dev_warn "probe init (stock values, HWEN high) failed" y HWEN a 0.
  Si va bien: sgm->enabled = true.
- Sin cambios en DTS, panel ni bias/OCP en este experimento.

## Build y boot
- make ... O=$HOME/build -j4 Image -> OK. UTS_VERSION #22 (14:31).
- work-e73/boot-rmp2103-e73.img sha256 3df85f707c1d65b96c824220b95b4acb897ff2fc3a142f49424d325d59b09e7a.
- Reusa ramdisk/cmdline/DTB de E70 y cache/rootfs de E70. Hashes en work-e73/hashes-e73.txt.
- Respaldo boot-antes-e72 verificado por sha antes de flashear (identico a E70).

## Flasheo y logs (con permisos del usuario)
- fastboot flash boot+cache OKAY. Alpine arranco (gadget serie presente).
- Usuario puso la tablet en fastboot a mano; boot Magisk restaurado OKAY.
- Android verificado: boot_completed=1, RMP2103, Android 11, Magisk root ok.
- Logs en datos/2026-12-27-e73/: cheip-conn.log 4a504feb... (756K), dmesg.log a84fc4de... (54K), cheip-shell.log c1e298b0... (240K).

## Resultado E73 (logs)
- Kernel #22 corre. Backlight: brightness=2047 max=2047 (sin cambio respecto a E72).
- GPIO34 sale ALTO ya en el diagnostico inicial (en E72 salia LOW): el cambio HWEN en probe funciona a nivel GPIO.
  gpio-34 out hi, pinconf pin output (1 level).
- Sin linea "probe init ... failed" en los logs guardados (dmesg.log truncado a 671 lineas; tampoco hay certeza de exito,
  porque el exito no imprime nada). No es prueba de ACK.
- Bit-bang posterior (E70 blocks, HWEN forzado alto por script): 0x36 NOACK en i2c7/i2c5/i2c6/i2c3,
  quick/read/write/rdwr rc=-1 errno=6. Idem E72/E70.
- Controles bb: ACK 0x37/0x3e/0x4e en el bus i2c7 nativo; OCP 0x3e reg0x01=0x14 OK.
- Tactil: mismo patron que siempre (probe -2 sin FW en ramdisk, luego FW 131072 B OK en input1 tras montar rootfs). Sin cambio.
- Regulatorios en el volcado: vio28, va12, vcn18 enabled (sin un riel apagado evidente en la foto).

## Conclusion E73
- Subir HWEN antes del probe-init NO basta para que el SGM responda por bit-bang despues.
- Descartadas como causa unica: valores de registro (E72) y HWEN bajo en probe (E73).
- Sospecha principal pasa a: secuencia completa de encendido del panel (bias 1v8/+/- con retardos,
  reset GPIO45, OCP 5.5V) frente a lo que hace el panel mainline, o un riel/VIN del SGM que
  ni stock ni mainline modelan y que en Alpine queda apagado.
- Ojo: en E73 el script de diagnostico pone brillo a 0 y luego a 2047 varias veces (bloques E66/E69),
  lo que apaga/vuelve a encender HWEN; el NOACK final por bit-bang es tras esa secuencia, no justo tras probe.
  Para aislar probe, un futuro arranque deberia escanear SIN tocar brillo antes.

## Siguiente experimento propuesto (E74, un cambio, a decidir con @vicentolabs)
- Opcion A (secuencia): en el panel (no en el backlight), replicar orden stock:
  GPIO107 (1v8) -> GPIO33 (+) -> GPIO35 (-) con 10ms entre bias, OCP reg0/reg1=0x14 (5.5V),
  reset GPIO45, y solo al final HWEN alto + escrituras SGM. Sin tocar voltajes del DTS en el mismo paso.
- Opcion B (riel): comparar regulator_summary completo Alpine vs Android (ambos guardados)
  buscando un riel enabled en Android y disabled/ausente en Alpine que alimente al SGM.
- Recomendado: primero B (solo lectura, sin flashear) y despues A con un solo cambio de secuencia.
- Ademas, arranque limpio para E74: escanear 0x36 justo tras probe, sin forzar brillo a 0 antes.

## Archivos
- work-e73/boot-rmp2103-e73.img, work-e73/Image-e73(.gz), work-e73/hashes-e73.txt
- datos/2026-12-27-e73/{cheip-conn,dmesg,cheip-shell}.log