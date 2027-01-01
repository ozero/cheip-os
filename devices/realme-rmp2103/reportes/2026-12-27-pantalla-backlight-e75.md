# E75 arranque limpio: sin tocar brillo, el SGM sigue sin responder como chip vivo

- Fecha: 2026-12-27
- @vicentolabs. Un cambio por experimento respecto a E74: solo el script de arranque.
  Sin cambio de kernel ni de DTS en este paso.
- No se afirma luz: el usuario no confirmo ver luz en pantalla con E75.

## Hipotesis aislada

En E72-E74 la medicion final (bit-bang 0x36 NOACK) iba precedida por el
script E70, que pone brillo a 0 y luego a 2047 varias veces (bloques E66/E69)
antes del escaneo final. Por tanto el NOACK medido no era justo tras el probe.
E75 elimina ese factor: arranque limpio, sin tocar brillo/HWEN en absoluto.

## Cambio aplicado (solo rootfs/cache)

- Nuevo /etc/cheip-conn.sh minimo (2558 B aprox., sh -n OK), copiado en
  work-e75/cheip-conn-e75.sh e inyectado con debugfs en una copia del
  rootfs E70 (work-e70/rootfs.img) -> work-e75/cache-e75.img.
  Inyeccion verificada por read-back cmp + e2fsck -fy limpio.
- El script: vuelca backlight/gpio/reguladores/DRM tal cual tras el probe,
  dmesg a /var/log/dmesg.log, y escanea i2c7 una sola vez con penny-i2c-test
  (scan limpio_e75, wscan 7 limpio_e75, read limpio_e75, ocp limpio_e75).
  No escribe brightness, no toca HWEN. Al final duerme 3600 s para no
  entrar en bucle inittab.
- Boot reutilizado de E74 tal cual (kernel #22 + DTB con va09):
  work-e74/boot-rmp2103-e74.img sha256 19aba0c3b92c3a7c7c73b13f10bf1b4cda69b568c94c2237cf882f210a9ae467
- Cache E75 sha256 79e538f8326e63869787aa58f7b8f3c0a5d33bae6bb0eddc6e579513626f8d25
  (tras e2fsck). Hashes en work-e75/hashes-e75.txt.
- Respaldo boot-antes-e72 verificado por sha 287d56fd... antes de flashear.

## Flasheo y logs

- fastboot flash boot(E74)+cache(E75) OKAY. Alpine arranco.
- Usuario puso fastboot a mano; boot Magisk restaurado OKAY.
- Android verificado: boot_completed=1, RMP2103, Android 11, Magisk root ok.
- Logs en datos/2026-12-27-e75/: cheip-conn.log b7119cdb... (12K),
  dmesg.log c3b58eae... (31K). Sin cheip-shell.log (el script limpio no lo genera).

## Resultado E75 (logs, arranque limpio)

- Backlight tal cual tras probe: brightness=2047 max=2047 actual=2047 power=0
  (el probe-init E72/E73 ya dejo 2047; nadie toco el brillo en E75).
- fb0 blank=4, virtual_size=1200,2000. Reguladores: va09 900000 uV,
  lcd-1v8 enabled 1800000, lcd-vpos/lcd-vneg enabled 6000000, vio28 enabled.
  (lcd-vpos/vneg a 6.0 V por DTS mainline; stock OCP escribe 0x14 = 5.5 V.)
- Scan nativo i2c7 (read-byte y write+read): ACK_count=112 y 109,
  noack=0 en todo el rango 0x08..0x77. OJO: este ACK masivo es falso
  positivo conocido del adaptador mt65xx (ya documentado en E64/pruebas
  previas): el quick/read-byte devuelve 0x00 en direcciones sin chip.
  No es prueba de presencia. La prueba valida es la lectura por registro:
- Lectura SGM 0x36 por registro (sep/rdwr/smbus): 0x10, 0x11, 0x19, 0x1a
  leen 0x00 (esperado PORV 0x1f/0x65/0xff/0xff). 0x1b y 0x1f leen 0x00
  (PORV 0x00, no distinguen). Identico a E66-E74.
- Control OCP 0x3e: reg 0x01 = 0x14 OK (tras 1 reintento), reg 0x03 = 0x33 OK.
  El bus i2c7 y el metodo de lectura funcionan; el otro chip responde bien.
- Tactil: mismo patron en dmesg (probe inicial sin FW -2, sin cambio).
- Bit-bang en E75: NO se ejecuto (el script limpio solo uso el adaptador
  nativo). El NOACK por bit-bang de E72-E74 queda sin repetir en limpio,
  pero la lectura por registro en limpio ya basta para el veredicto.

## Conclusion E75

- Quitar la secuencia E66/E69 NO cambia nada: el SGM sigue leyendo 0x00
  (no PORV) nada mas arrancar, sin que nadie toque brillo ni HWEN.
- Descartado como causa unica: la contaminacion del script de diagnostico.
- El fallo NO es el orden del script. Quedan las hipotesis de siempre,
  ahora mas limpias: (a) secuencia completa del panel distinta a stock
  (bias 1V8->ENP->ENN con 10 ms + OCP 0x14 ANTES del reset/HWEN+SGM;
  nuestro panel sube-baja GPIO45 al inicio y no espera entre avdd/avee),
  (b) VIN/HWEN sin llegar al chip (riel no-PMIC o switch de placa aun
  no modelado), (c) el chip 0x36 no es el SGM esperado. Sin multimetro
  no se puede separar (a)/(b)/(c) solo con logs.
- Nota de metodo (repetir en futuros reportes): el scan nativo con
  ACK_count alto NO vale como deteccion en mt65xx. Valen: lectura por
  registro comparada con PORV, control OCP, y bit-bang (0x36 NOACK).

## Siguiente experimento propuesto (E76, un cambio, a decidir con @vicentolabs)

- Replicar la secuencia stock en el panel mainline, sin tocar brillo en
  el script: GPIO107 (1V8) -> 10 ms -> GPIO33 ENP -> 10 ms -> GPIO35 ENN
  -> 10 ms, OCP reg0x00=0x14 y reg0x01=0x14, y reset GPIO45 al estilo stock
  (1 -> 2 ms -> 0 -> 5 ms -> 1 -> 100 ms), dejando HWEN+SGM al final como
  hace lcm_init. Un solo cambio (orden/retardos del panel), sin mezclar
  el voltaje 5.5 V vs 6.0 V del DTS en el mismo paso.
- Medicion tras el cambio: lectura SGM por registro (PORV) en arranque
  limpio, mas bit-bang 0x36. Si PORV aparece: era la secuencia del panel.
  Si sigue 0x00: medir VIN y HWEN con multimetro, y revisar fixed-regulators
  de placa en fabrica.dts que alimenten al SGM.
- Secundario en paralelo (solo lectura, sin flashear): empaquetar
  FW_HX83102E_TXD.bin (131072 B) en pmOS y probar el tactil con dedos.