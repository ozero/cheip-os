# E77 (solo lectura, sin flashear): el bias a 5.5 V NO es el cambio correcto

- Fecha: 2026-12-27
- @vicentolabs. Este experimento se detuvo antes de compilar/flashear,
  al comprobar el mapeo tension-selector. Sin cambio de imagen.

## Comprobacion

- Driver mainline tps65132-regulator.c: VMIN=4000000 uV,
  STEP=100000 uV, n_voltages=0x15, vsel=(V-VMIN)/STEP.
  - 6000000 uV -> sel 20 = 0x14
  - 5500000 uV -> sel 15 = 0x0f
- Stock (lcm_bias.c / hx83...txd.c): escribe OCP reg0x00=0x14,
  reg0x01=0x14, con comentario "5.5V / +/-5.5V".
- Nuestro DTS pide 6000000 uV para lcd-vpos/lcd-vneg.
  Con el mapeo mainline eso ya escribe sel 0x14, igual que stock.
- En Alpine la OCP lee reg0x01=0x14 (E75/E76): coherente con 6.0 V.

## Conclusion

- La nota "stock 0x14 = 5.5 V frente a nuestro 6.0 V" de reportes
  anteriores era incorrecta bajo el mapeo del driver que usamos:
  o el comentario stock miente, o el OCP2138 mapea distinto que el
  TPS65132 (no comprobable sin medir el riel en fisico).
- Bajar el DTS a 5500000 uV escribiria sel 0x0f, distinto de stock.
  Alejarse de stock sin evidencia. Por eso NO se aplico ni flasheo.
- El voltaje de bias queda descartado como siguiente palanca: ya
  estamos en el selector stock (0x14), sea 5.5 V o 6.0 V en fisico.

## Estado tras E72-E76 (todo descartado como causa unica)

valores E72, HWEN en probe E73, va09 E74, script contaminante E75,
secuencia del panel E76, y ahora voltaje de bias (este E77).

## Siguiente paso real (multimetro, sin codigo)

- Medir en Android vivo con la pantalla encendida, y comparar en Alpine:
  VIN del SGM37604A (pin de alimentacion) y nivel de GPIO34 (HWEN).
  Es la unica medida que separa "chip sin alimentacion" de
  "0x36 no es el SGM".
- En Android vivo ya confirmado: backlight sgm_bl brightness=2047,
  max=2047. vbif28 enabled 2800000 uV, va09 enabled 900000 uV.
  Sin /dev/i2c-7 userspace util en stock para leer registros del SGM.
- En paralelo sin hardware: probar el tactil Himax con dedos en
  pmOS empaquetando FW_HX83102E_TXD.bin (131072 B). Ese frente si
  responde en Alpine y no depende de esta medida.