# Matriz de drivers RMP2103: stock (Android) vs mainline (Cheip OS)
- Fecha: 2026-12-27
- Fuente stock: inventario solo-lectura en Android vivo (adb 6XMVRSMBTSLN4DVK, kernel 4.14.186+, Android 11, boot_completed=1).
- Fuente mainline: cheip-os/devices/realme-rmp2103 (mt6768-realme-rmp2103.dts linea a linea, parches 0001-0007, config-realme-rmp2103.aarch64, experimentos E1-E70).
- Logs crudos: datos/2026-12-27-e72-android-raw/ (inventario-android.txt sha256 9081effca9adc9a6d3af22b04ce3c7a5bc2ddd87a5ff4c81088e26a13acb3bfa; dmesg-android.txt c364a3c272e5f8b569edd2c2e398c3e2ec43775b1e0f76f52c7a80e28aeaeb09; cmdline-interrupts.txt cb1f42274710254a701561d697ada81fa1c7e96a8756b01299da0c01d6ddaa21).
- Nota: "sin driver en stock" = nodo DT existe pero /sys/bus/i2c/devices/<n>-<addr>/driver ausente en Android vivo (variantes de placa/sin poblar).

| Bloque | Stock Android (driver / bus / dir) | Nuestro mainline | Estado | Siguiente paso (1 cambio) |
|---|---|---|---|---|
| SoC/PMIC | MT6768/MT8786, MT6358 (mt6358_gauge, mt6358_snd) | mt6768.dtsi + mt6358.dtsi, REGULATOR_MT6358=y, fuel gauge | OK base (E1-E27 consola/USB) | - |
| eMMC | msdc0 | mmc0 en DTS | OK (arranca) | - |
| USB gadget/red | usb0@11200000 (172.16.42.x en Alpine E68-E70) | USB_MTU3 + PHY_MTK_TPHY | OK (consola USB) | Verificar SSH/172.16.42.1 en build pmOS (@vicentolabs) |
| Panel DSI | hx,hx83102 en odm/panel@2, GPIO45 rst, 1200x2000, disp_* + dsi0@14014000 | realme,rmp2103-hx83 (0004), GPIO45, avdd/avee/pp1800 | PARCIAL: probe/init sin luz confirmada en Alpine (E57+) | E72: alinear bias (1v8->+->- 10ms) + no afirmar pantalla hasta verla |
| Backlight | mediatek,sgm_bl 7-0036 (sgm_bl), GPIO34, writes 0x10=1f 0x11=25, max2047 | sgmicro,sgm37604a sin probe-init, 0x11=05, max4095 (0005) | BLOQUEADO: no-ACK bit en Alpine E68-E70; en Android brillo 2047 OK | E72a solo DTS/driver: 0x11=25, max2047. E72b si sigue sin ACK: buscar VIN/riel (ver informe e71) |
| Bias panel +/- | mediatek,i2c_lcd_bias 7-003e (ocp2138), GPIO33/35, reg0/reg1=0x14 (5.5V) | orient-chip,ocp2138/ti,tps65132 0x3e, vin-supply=vio28, DTS pide 6.0V | PARCIAL: responde en Alpine (0x01=0x14) | Revisar 5.5V vs 6.0V en E72 (no mezclar con backlight en el mismo experimento) |
| LCD 1V8 | GPIO107 (odm panel gpio_lcd_1v8) | regulator-fixed lcd-1v8 GPIO107 | OK en Alpine E69 (enabled 1.8V) | - |
| Tactil | himax,hx83102e_nf spi2.0, reset GPIO23, irq GPIO2, 10MHz, 1200x2000, 30x48x10 | himax,hx83102e_nf (0006), mismo nodo, pad-select=0 | OK driver en E28 (id 83102e, FW 131072B, event1). Sin probar dedos | Empaquetar FW_HX83102E_TXD.bin en pmOS; probar eventos con dedos tras pantalla |
| Cargador principal | mediatek,sgm41510 5-006b (sgm41510) | sgmicro,sgm41510 disabled TODO sin driver | SIN driver mainline | Portar desde stock (kernel Realme sgm41510) o limtroff/reference; nodo ya en DTS |
| PD USB-C | mediatek,wt6670f_charger 7-0037 | weltrend,wt6670f disabled TODO | SIN driver mainline | Portar de stock; de momento no bloquea arranque |
| Type-C (rt1711) | usb_type_c 7-004e (rt1711_type_c_port0) | SIN nodo en nuestro DTS | SIN driver/nodo | Anadir nodo solo si hace falta para PD; no mezclar con carga |
| Ampli altavoz x4 | awinic,aw881xx_smartpa 6-0034..0037 (aw881xx_smartpa) | awinic,aw881xx disabled en 0x34 TODO map | SIN driver mainline confirmado | Buscar driver aw88xx mainline/out-of-tree; 4 dirs pobladas en stock |
| Ampli altavoz (variante) | awinic,aw883xx_smartpa 6-0038..0041 SIN driver en stock vivo | - | Variante sin poblar en esta unidad | Ignorar salvo que la unidad sea la otra variante |
| SAR sensor | awinic,aw9610x_sar_0 3-0012 (aw9610x_sar) | SIN nodo ni driver | SIN driver mainline | Input sar en stock (event5/6); bajo riesgo, postergar |
| Hall switch | hall-switch-input, IRQ GPIO7 | SIN nodo | SIN driver (es un GPIO IRQ simple) | Nodo gpio-keys/hall trivial cuando toque |
| Camara principal/sub | kd_camera_hw 2-001a, kd_camera_hw_bus2 4-002d, EEPROMs 2-0050/3-0050/4-0052, MAINAF 2-000c | SIN nodos cam en nuestro DTS (solo lo basico) | SIN driver mainline (ISP MediaTek) | Fuera de alcance inicial; documentar, no portar ahora |
| NFC | mediatek,nfc 3-0008 SIN driver en stock vivo | SIN nodo | Variante sin poblar | Ignorar |
| Cargadores variante | z350 7-0035, bq25890h 7-006a, sy6974 7-006b, slave 7-004b SIN driver (solo DT) | SIN nodos (solo WT6670F/SGM41510 comentados) | Variantes sin poblar | Ignorar; el cargador real es SGM41510 |
| Audio | mt6768-mt6358 (mt6358-snd), sound@11220000 | CONFIG_SOUND_SOC_MT6358 en config-additions | PARCIAL (sin probar altavoz/mic en Alpine) | Probar tras pantalla; depende de aw881xx |
| WiFi/BT | consys@18002000 + wifi@18000000 (MT6631), sin interfaces wlan en el momento de la foto (WiFi off) | btif + mt6768-consys + mediatek,wifi en DTS con TODOs | SIN driver mainline (firmware MediaTek) | No bloquear arranque; investigar despues de pantalla/red USB |
| Reguladores PMIC | 43 rieles MT6358 en sysfs; sin riel lcd dedicado | REGULATOR_MT6358=y; configuraciones por defecto del dtsi | OK base; vcn18 difiere stock/Alpine | En E72 comparar regulator_summary Alpine vs Android (fotos ya guardadas) |
| Sensores/hall/input extra | ACCDET, mtk-kpd, sar0_pad1/2 | PMIC keys (mtk-pmic-keys visto en E27) | PARCIAL | Hall/SAR postergados |

## Lo ya logrado (antes de 2026-12-27), verificado en archivos
- Parches locales 0001-0007 en kernel/: pstore, dvfsrc, panel hx83102 RMP2103 (0004), backlight sgm37604a (0005), tactil himax hx83102e (0006), DTS placa (0007).
- Config: DRM_PANEL_HIMAX_HX83102=y, BACKLIGHT_SGM37604A=y, TOUCHSCREEN_HIMAX_HX83102E=y, I2C/SPI MT65XX=y, MT6358=y.
- Ultimo experimento sano: E70 (2026-12-20) sin luz de fondo y con SGM sin ACK en Alpine; Android restaurado Magisk 31.1.
- Tactil E28 cargo en Alpine (driver+FW). Red USB/consola OK desde E27.
- Ojo: kernel/README y README de device aun dicen Goodix GT9886 (desactualizado, es Himax HX83102E SPI2). Corregir en docs (@vicentolabs/Docs).

## Sobre morluto/rea (revisado 2026-12-27)
- Repo publico "Reverse engineer anything" (HEAD 83fc6f40a2df018d1393c2c26f40068a86299f79, pushed 2026-12-27). Es una herramienta/agentes de RE generico (12242+ entradas, skills .agents/skills/*, tests Ghidra/BinaryNinja, fixtures devicetree).
- NO contiene drivers MT6768/RMP2103/backlight/tactil utilizables (busqueda por mt6768/mediatek/hx83102/sgm/realme/rmp solo salio README, tests y fixtures genericos).
- Utilidad para nosotros: metodologia de evidencia (skills reverse-engineer-anything: runtime-observation, evidence-workflows) y su fixture tests/fixtures/devicetree-reservations como idea de test. Ademas tiene perfil Ghidra ARM (src/ghidra). Si algun dia hay que desensamblar un .ko de stock (sgm41510/wt6670f), esa es la via; hoy no aporta codigo para el port.
- Enlace: https://github.com/morluto/rea

## Orden recomendado de experimentos (un cambio por arranque, con permiso para flashear)
1. E72-pantalla: driver SGM 0x11=0x25 + max2047 + probe-init como stock; probar ACK por bit-bang/nativo. Sin tocar bias de voltaje aun.
2. E73-pantalla: si hay ACK, secuencia bias 1v8->+->- con 10ms + OCP 5.5V (0x14). Confirmar luz con el usuario mirando la tablet (no afirmar sin ver).
3. E74-tactil: empaquetar FW_HX83102E_TXD.bin en la imagen pmOS (@vicentolabs) y probar eventos con dedos.
4. Despues: cargador SGM41510 (portar de stock), PD WT6670F, audio aw881xx, hall/SAR. WiFi/BT/camara al final.

## Reglas cumplidas en esta sesion
- Solo lectura en la tablet (adb shell/su-c). Ninguna escritura en particiones ni flasheo.
- Ningun blob de fabricante copiado al repo; los logs crudos van a datos/2026-12-27-e72-android-raw/ (en disco local, revisar antes de commitear: dmesg puede llevar rutas).
- Un cambio por experimento en adelante.