# E76 secuencia stock del panel: el SGM sigue sin responder como chip vivo

- Fecha: 2026-12-27
- @vicentolabs. Un cambio por experimento respecto a E75: solo la secuencia
  de prepare del panel hx83102, y solo para la desc rmp2103.
- No se afirma luz: el usuario no confirmo ver luz en pantalla con E76.

## Revision previa (solo lectura)

- Stock: lcm_init_power() pone GPIO107 (1V8) -> 10 ms -> GPIO33 ENP ->
  10 ms -> GPIO35 ENN -> 10 ms, y despues OCP 0x00=0x14 / 0x01=0x14.
  Es init_power, va ANTES de lcm_init(): reset GPIO45
  (1 -> 2 ms -> 0 -> 5 ms -> 1 -> 100 ms), tabla DSI, y al final
  GPIO34 alto + sgm 0x10=0x1f / 0x11=0x25.
- El probe stock del SGM (leds_sgm37604a.c) ya escribe 0x10=0x1f,
  0x11=0x25, 0x19=0xb3, 0x1a=0x02 sin HWEN, sin regulator y sin vin-supply.
  sgm37604a_hwen_pin_ctrl() existe pero nadie lo llama: HWEN lo manda
  el LCM, como ya se sabia desde E71.
- Mainline antes de E76: enable(45)=0 -> pp1800 -> avdd+avee pegados ->
  NOP -> reset 1-0-1 corto -> init DSI. La desc rmp2103 no tenia
  has_backlight; el backlight se adjunta en probe del panel.
- vbif28 (2.8 V, always-on en nuestro DTS) ya estaba enabled en Alpine.
  Sin fixed-regulator de placa en fabrica.dts. va09 descartado en E74.

## Cambio aplicado (arbol local ~/mt6768, sin commitear en repo)

- Archivo: drivers/gpu/drm/panel/panel-himax-hx83102.c
- Nuevo flag stock_sequence en hx83102_panel_desc, activado solo en
  realme_rmp2103_hx83_desc. Sin tocar otros paneles.
- En hx83102_prepare, solo si stock_sequence:
  - 10 ms entre regulator_enable(avdd) y regulator_enable(avee)
    (equivalente a ENP -> 10 ms -> ENN de lcm_bias_regulator_init).
  - Reset GPIO45 estilo stock: 1 -> 2 ms -> 0 -> 5 ms -> 1 -> 100 ms
    (antes era 1-0-1 con 1-2 ms y 6-10 ms finales).
- Sin cambios de voltaje en este paso: lcd-vpos/vneg siguen a 6.0 V
  por DTS (stock OCP 0x14 = 5.5 V). No mezclar en el mismo experimento.

## Build y boot

- Kernel #23 (mismo arbol E72-E74 + este cambio). Image-e76.gz sha256
  e0c994e39b6a3e7b349aa06d7a12d737bfcffb62b0c9a241ae0739a08b2ac269
- Boot work-e76/boot-rmp2103-e76.img sha256
  e3ab428d4b073d8a2b42c57003ca916e953f9e48f13d36653fae1c34eeddf978
  (ramdisk/cmdline E70, DTB E74 con va09 425c228a...).
- Cache: el limpio de E75 reutilizado tal cual (79e538f8...), para que
  la medicion sea comparable con E75 byte a byte en el script.
- Hashes en work-e76/hashes-e76.txt y hashes-e76-logs.txt.
- Respaldo boot-antes-e72 verificado por sha 287d56fd... antes de flashear.

## Flasheo y logs

- fastboot flash boot(E76)+cache(E75) OKAY. Alpine arranco.
- Usuario puso fastboot a mano; boot Magisk restaurado OKAY.
- Android verificado: boot_completed=1, RMP2103, Android 11, Magisk root ok.
- Logs en datos/2026-12-27-e76/: cheip-conn.log dd949455... (11K),
  dmesg.log 145e77f0... (31K). Kernel #23 confirmado en dmesg.

## Resultado E76 (arranque limpio, sin tocar brillo)

- Backlight tal cual: brightness=2047 max=2047 actual=2047 power=0.
  fb0 blank=4. Reguladores: va09 900000, lcd-1v8/vpos/vneg enabled,
  vio28 enabled. Igual que en E75.
- Scan nativo i2c7: ACK_count=112/109 (falso positivo mt65xx, no vale).
- Lectura SGM 0x36 por registro: 0x10/0x11/0x19/0x1a siguen en 0x00
  (no PORV 0x1f/0x65/0xff/0xff). 0x1b/0x1f en 0x00 (PORV 0x00).
  Identico a E66-E75, con sep/rdwr/smbus.
- Control OCP 0x3e: 0x01=0x14 OK (tras 1 reintento), 0x03=0x33 OK.
  El bus y el metodo funcionan; el otro chip responde bien.
- Sin linea "probe init ... failed" en dmesg.log (truncado; el exito
  tampoco imprime nada). No es prueba de ACK.
- Tactil: mismo patron en dmesg (sin FW en el primer probe, -2).

## Conclusion E76

- Aplicar la secuencia stock (retardos bias + reset stock) NO hace que
  el SGM responda. Descartado como causa unica, junto a valores (E72),
  HWEN en probe (E73), va09 (E74) y contaminacion del script (E75).
- Queda: (a) VIN/HWEN sin llegar al chip en fisico (riel/switch de
  placa no modelado, o nivel de HWEN distinto), (b) 0x36 no es el SGM
  esperado, o (c) una combinacion con el voltaje de bias (5.5 V stock
  vs 6.0 V mainline). Sin multimetro no se separan con logs.
- Nota honesta: el prepare del panel puede no llegar a correr antes de
  la medicion si nadie enciende el display en este rootfs minimo
  (fb0 blank=4). El cambio de secuencia puede ni haberse ejercido.
  Aun asi, el SGM no responde ni tras probe con HWEN (E73) ni en
  limpio (E75/E76): la hipotesis fuerte pasa a ser fisica (VIN/HWEN).

## Siguiente paso propuesto (E77, a decidir con @vicentolabs)

- Fisico primero: medir con multimetro VIN del SGM y nivel de GPIO34
  en Android vivo (brillo encendido) contra Alpine. Es lo que falta
  desde E64 y lo unico que separa (a) de (b).
- Si no hay multimetro de momento, experimento de voltaje (un cambio):
  lcd-vpos/vneg a 5.5 V en DTS (0x14 stock), sin tocar nada mas, y
  repetir lectura por registro en limpio.
- En paralelo (sin flashear): empaquetar FW_HX83102E_TXD.bin (131072 B)
  en pmOS y probar el tactil con dedos, que es el frente que si
  responde en Alpine.