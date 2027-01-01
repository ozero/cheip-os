# E82 pantalla/backlight: debugfs montado. HWEN (GPIO34) es salida alta real; panel preparado; SGM no ACK

- Fecha: 2026-12-27
- @vicentolabs. Frente pantalla/backlight. Solo lectura (no se toco brillo ni HWEN manual).
- No se afirma luz de pantalla.

## Cambio respecto a E75/E76
- Mismo boot E76 (kernel #23 con panel stock_sequence, DTB E74 sha 425c228a...).
- Cache limpio E75 + script E82: montar debugfs (CONFIG_DEBUG_FS=y, mount rc=0) y volcar
  /sys/kernel/debug/gpio, pinctrl (pinmux-pins/pinconf-pins), dri/0/state, fb0, reguladores,
  backlight tal cual, penny-i2c-test read/ocp. Sin unblank, sin tocar brillo.
- work-e82/cache-e82.img sha256 a9c33955ea9acd0b1430d2a8b480f571ddcab156a1f115d10bdc6a1bff6afd88.

## Resultado (datos/2026-12-27-e82/)
- gpio debugfs: gpio-33/34/35/45 salida alta; gpio-107 out hi (regulator-lcd-1v8).
  gpio-34 (enable) out hi -> HWEN del SGM solicitado y en alto por el driver.
  gpio-45 (enable) out hi (reset del panel: el panel si se preparo) y bias 6.0 V activos.
- pin 34 (GPIO34): pinctrl_paris:546 function func0 group GPIO34, bias disabled,
  drive 4 mA, input enabled, pin output (1 level). Sin conflicto de pinmux.
- Reguladores: va09 900 mV, lcd-1v8 1800 mV enabled, lcd-vpos/lcd-vneg 6000 mV enabled, vio28 2.8 V.
- fb0 blank=4; dri/0/state: plane-0 activo con fb 1200x2000 (fbcon), crtc-0 enlazado.
- dmesg: sin linea "probe init ... failed" del SGM (el driver solo imprime si falla).
- penny-i2c-test read (nativo): 0x36 regs 0x10/0x11/0x19/0x1a/0x1b/0x1f = 0x00.
  OJO: lectura nativa con falso ACK del mt65xx (no es prueba de NACK; ver E83).
  OCP 0x3e reg 0x01=0x14, 0x03=0x33 OK.

## Hallazgos stock (solo lectura)
- leds_sgm37604a.c probe NO valida ID (read_chipid comentado) y registra backlight siempre:
  que 7-0036 este enlazado en Android no prueba que el chip ACKee.
- En Android la luminosidad va por DSI 0x51 (tabla bl_level del LCM); el LCM solo escribe al SGM
  en lcm_init: sgm_write_i2c(0x10,0x1f) y (0x11,0x25).
- Android: 7-0036 name=sgm_bl driver=sgm_bl; 7-003e name=i2c_lcd_bias driver=ocp2138;
  sin /dev/i2c-* (sin I2C_CHARDEV) y sin debugfs.

## Conclusion
- No es problema de pinmux ni de que el GPIO34 no se pida/suba: a nivel de SoC esta en salida alta.
- Queda E83: repetir el bit-bang real (i2c-gpio sobre GPIO175/176) en este estado ya preparado.