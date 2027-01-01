# E83 pantalla/backlight: bit-bang real en estado preparado -> 0x36 NOACK con HWEN alto

- Fecha: 2026-12-27
- @vicentolabs. Frente pantalla/backlight. No se toco brillo ni HWEN. No se afirma luz.

## Cambio respecto a E82
- Mismo boot E76 (kernel #23, DTB E74) + cache E83 (base E75). Un solo cambio: en vez de la
  lectura nativa de penny (falso ACK mt65xx), bit-bang real con i2c-gpio sobre GPIO175(SDA? no: SCL) /
  GPIO176(SDA), como en E70/E73.
- work-e83/cache-e83.img sha256 0871e9449fe53c716dbe3ac87fa6ea23fd54545679c54ef1c96dcaae2dd601b9.
- Monta debugfs, registra estado, mueve pinmux 175/176 a func0, insmod i2c-algo-bit+i2c-gpio+
  penny-i2c-gpio-init sda=176 scl=175, espera /dev/i2c-0, ejecuta penny-bb-test 0 y penny-bb-scan 0.

## Resultado (datos/2026-12-27-e83/)
- Estado inicial: gpio-33/34/35/45 out hi; pin 34 func0 GPIO34 output (1 level) drive 4 mA bias disabled;
  pin 175/176 i2c7 pull-up; fb0 blank=4; backlight 2047/2047.
  ("pinmux-select 175/176 func0 rc=1" pero i2c-gpio.0 uso lines 688/687 y funciono: OCP ACK.)
- i2c-gpio.0 (GPIO175/176 = i2c7) a 2.18 s:
  ACK 0x37 (WT6670F val 0x02), 0x3e (OCP2138 val 0x14), 0x4e (val 0xcf); ACK_count=3, noack=109.
  0x36 (SGM): NOACK en quick/read/write/rdwr; lecturas de regs 0x10/0x11/0x19/0x1a/0x1b/0x1f NOACK.
  OCP 0x3e reg 0x01=0x14 rdwr OK, reg 0x03=0x33 OK.
- Tras el bit-bang: gpio-34 sigue out hi, pin 34 output (1 level).
- dmesg: sin lineas del probe SGM (no fallo porque el i2c nativo no detecta NACK); i2c-gpio.0 OK.

## Conclusion
- Con panel ya preparado (GPIO45 reset out hi, bias 6.0 V, 1v8), HWEN=GPIO34 en salida alta real
  a nivel de SoC, bus i2c7 verificado (bit-bang: OCP y otros ACK), el SGM37604A no responde en 0x36.
- Descartado como causa: pinmux/GPIO34, secuencia de panel, valores de registro, bus i2c, velocidad.
- Queda solo explicacion electrica/fisica: VIN del SGM ausente o HWEN no llega al chip (o el chip
  no es un SGM37604A en 0x36, aunque el DTS stock dice eso). Se necesita medida con multimetro
  (VIN del SGM, tension en pin HWEN del chip, y GPIO34 fisico) en Android vs Alpine. Sin multimetro
  no se puede separar.
- Nota stock: el probe sgm_bl no valida chip (read_chipid comentado); la luminosidad Android va por
  DSI 0x51 y solo lcm_init escribe 0x10=0x1f/0x11=0x25 al SGM por i2c.