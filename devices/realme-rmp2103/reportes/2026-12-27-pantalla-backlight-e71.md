# E71 (investigacion, sin flashear) - pantalla/backlight: secuencia stock vs mainline
- Fecha: 2026-12-27
- Autor: @vicentolabs (pantalla/backlight, tactil)
- Cambio: ninguno en el repo ni en la tablet. Solo lectura y clon sparse del kernel Android.
- Tablet: NO detectada hoy (adb devices vacio). No se toco nada.

## Evidencia (archivos y hashes)
- Nuestro driver: kernel/0005-backlight-add-sgm37604a-driver.patch sha256 ca97c1529c3de6fb5ef224fd6c3eef807cc1e445009b284bfeffc8b2614fb6d2
- Panel mainline: kernel/0004-drm-panel-himax-hx83102-add-realme-rmp2103-hx83.patch sha256 56358b9b49e3b8b7cd274309ba4185fea3327892a355951504f0421a75aa8d99
- DTS: mt6768-realme-rmp2103.dts sha256 024b2e01328d54e6f0fa0ab1c2d50d47144335cacb8516e25046af8dbb3bf1e5 ; copia en 0007 sha256 f5c5af879981e2f2ff2c65ee9877acf37534db54bddabbda77cd5f9e76f52a58
- Panel en ~/mt6768 drivers/gpu/drm/panel/panel-himax-hx83102.c sha256 796cddb153147cf1f13c328d7decce819ce928f2c63697e295725ffd6e30914e
- Kernel Android clonado sparse (rama arrow-13.1, HEAD 64480dba741e430f98d30559ff2e2b0174e14b46):
  - drivers/video/backlight/leds_sgm37604a.c sha256 4aa29d7cebfecdd38c7813a3c06ee903c634753bbde3c6fa20f7b56a1c3e9beb
  - drivers/misc/mediatek/lcm/hx83_hdp_dsi_vdo_txd/hx83_hdp_dsi_vdo_txd.c sha256 6a1b4e1caf8ba6982ac6af5d7c39b153e5916fd4612d12919885f974ac043b7c
- DTS de fabrica local: tablets cheip OS/realme Pad RMP2103/dts/fabrica.dts (fragment@2 panel@2, fragment@6/28 sgm_bl@36)

## Secuencia stock (Android 11, kernel Realme)
1. lcm_init_power(): lcm_bias_enable() = GPIO107 (lcd_1v8) alto 10ms, GPIO33 (bias+) alto 10ms, GPIO35 (bias-) alto 10ms; OCP2138 0x3e: reg0=0x14, reg1=0x14 (comentario stock: +/-5.5V).
2. lcm_init(): reset panel GPIO45 1(2ms) 0(5ms) 1, espera 100ms; reset tactil y carga FW; tabla init DSI.
3. Fin de lcm_init(): GPIO34 (gpio_lcd_bl_en) alto; sgm_write_i2c(0x10,0x1f); sgm_write_i2c(0x11,0x25). lcm_suspend() pone GPIO34 bajo.
   - sgm37604a_hwen_pin_ctrl() existe en el driver stock pero NO se llama en ningun sitio (grep en drivers/: solo la definicion).
4. Probe stock (leds_sgm37604a.c): registra LED+backlight, init SIN HWEN: 0x10=0x1f, 0x11=0x25, 0x19=0xb3, 0x1a=0x02, set_brightness(2047). MAX=2047 (using-lsb). Brillo: 0x19=brt>>4, 0x1a=brt&0x0f. El dimming de pantalla va por DSI al panel, no al SGM.
5. DTS stock SGM (fragment@6): compatible mediatek,sgm_bl, reg 0x36, hwen-gpio=GPIO34, bl-map=3, using-lsb, ovp=2, ocp=1, switch-freq=1, auto-freq-high=0x10, auto-freq-low=5, bl-fscal-led=0x10, bl-channel=4, ramp-on=9, ramp-off=9, i2c-trans-dim=7, map-type=1, efuse-config 52B. Sin *-supply ni regulador VIN tampoco en stock. i2c7 stock: 400kHz open-drain.

## Nuestro camino mainline (0005 + panel-himax-hx83102.c)
- Probe SGM: solo registra backlight (max 4095, default 2048), GPIO34 bajo. No escribe nada en probe.
- update_status brillo>0: GPIO34 alto, 50ms, 0x10=0x1f, 0x11=0x05, luego 0x19/0x1a.
- Panel prepare: reset GPIO45 pulsos; pp1800(GPIO107) 3-5ms avdd(GPIO33) avee(GPIO35) 10-11ms init DSI sleep-out 120ms display-on. Sin relacion con el SGM.

## Diferencias clave
- 0x11: stock 0x25 vs nuestro 0x05 (bit 0x20).
- Init en probe: stock si incondicional sin HWEN; nuestro no, solo con brillo>0.
- Max brillo: stock 2047 vs nuestro 4095.
- Quien sube GPIO34: stock el LCM/panel; nuestro el driver SGM.
- Bias: stock 1v8->bias+->bias- con 10ms por paso y OCP 0x14 (5.5V); nuestro pp1800->avdd->avee sin esas esperas y DTS pide 6.0V.
- i2c7: stock 400kHz open-drain explicito; nuestro DTS sin clock-frequency.

## Resultado / interpretacion
- E57-E70 ya descarta: forzar brillo (E58), pinmux GPIO34 (E62/E63), reguladores visibles (E64/E69), adaptador mt65xx (E66), SDA/SCL en alto con pull-up (E67), bit-bang sin ACK 0x36 en i2c7/i2c5/i2c6/i2c3 (E68-E70), HWEN forzado tras unbind (E69). Usuario confirma: en Android la pantalla enciende sin problema. No afirmo haber visto la pantalla en Alpine: no se vio.
- Ningun valor de registro explica un no-ACK a nivel de bit: un chip alimentado contesta su direccion aunque se escriba otro valor. Si no hay ACK, el chip esta sin VIN/apagado antes de esos registros.
- Hipotesis E71: el VIN del SGM no esta modelado (ni stock ni mainline). Opciones: (a) riel que LK deja encendido y mainline apaga por falta de consumidor/boot-on; (b) VIN ligado a un rail del arranque stock que en mainline queda apagado; (c) el chip llega apagado desde LK en Alpine y Android lo despierta antes. En E69 salian enabled lcd-1v8/vio18/vio28/vcn33/vcn18/vemc/vusb/vs1/vs2/lcd-vpos/lcd-vneg tras el prepare del panel; falta la foto en Android vivo y si algun riel tiene consumidor sgm.
- Secundario, cuando haya ACK: 0x11=0x25 como stock, max 2047 (using-lsb), revisar 6.0V vs 5.5V del OCP. Ojo: probe stock 0x19=0xb3/0x1a=0x02 = codigo 0xb32; nuestro 4095>>4 escribiria 0xff.

## Frente tactil (E24-E28), solo lectura de 0006
- kernel/0006-input-touchscreen-himax-hx83102e.patch sha256 b580cc3af83450f964f5465ebeebff7e7948f6354de99edbdea6090e3e180432
- E28 ya cargo: pad-select en spi2, Product id 83102e, Firmware loaded 131072 bytes, input registrado. Driver y nodo SPI2 correctos.
- Falta: (1) FW_HX83102E_TXD.bin solo lo copia build-boot.sh; en pmOS debe ir en paquete kernel/device sin blob en git. (2) config aun tiene CONFIG_TOUCHSCREEN_GOODIX=y (sobra; README kernel aun dice Goodix). (3) Avisos Wrong event checksum 33d8 en E28: vigilar. (4) Sin probar con dedos en Alpine; no se ha visto pantalla, tactil solo probado a nivel driver/sysfs.

## Siguiente paso (una cosa por experimento)
- E71 solo-lectura en Android vivo (cuando este conectada): regulator_summary, /sys/bus/i2c/devices/7-0036, lectura 0x10/0x11/0x19/0x1a/0x1f con i2cget, estado GPIO34, /proc/interrupts. Comparar con E69 Alpine. Sin escribir en la tablet.
- Si aparece un riel sin consumidor: propuesta para @vicentolabs = vin-supply en backlight@36 (o boot-on/always-on), 0x11=0x25 y max 2047 en 0005. No edito el repo.