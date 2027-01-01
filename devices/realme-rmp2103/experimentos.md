# Experimentos: realme Pad RMP2103

Una fila por prueba. "Nota" es el primer paso que funciona, segun
`program.md`: 0 no lee la cabecera, 1 lee la cabecera pero no arranca el
kernel, 2 arranca el kernel, 3 aparece adb o red.

| # | Fecha | Cambio | Nota | Resultado | Se queda |
|---|---|---|---|---|---|
| E1 | 15-dic | `boot-rmp2103-pmos.img` (v1) | 0 | `panic hdr_loaded` a los 5021 ms | no |
| E2 | 15-dic | v2, cabecera retocada | 0 | igual | no |
| E3 | 15-dic | v3, ramdisk nuevo | 0 | igual | no |
| E4 | 15-dic | control: fabrica remontada | 3 | Android a los 45 s | si (es la base) |
| E5 | 15-dic | nuestro `dtb` con cabecera MTK | 0 | mismo `panic` | no |
| E6 | 15-dic | nuestro kernel con ramdisk de fabrica | 0 | no arranca | no |
| E7 | 15-dic | `vbmeta` de la comunidad | - | quita `Magic is incorrect`, `lk` lee 32 MB | si |
| E8 | 15-dic | imagen en `recovery` con `fastboot` | - | `fastboot` dice OKAY pero no escribe | no (metodo malo) |
| E9 | 15-dic | imagen en `recovery` con `dd`, entrada por el menu | **1** | `lk` lee la imagen (5689 ms), descomprime nuestro kernel (516 ms) y muere en `mt_boot.c:1166`. Antes fallaba en `hdr_loaded` | si (es el metodo) |
| E10 | 15-dic | `adb reboot recovery` | - | no llega al cargador (`misc` = `bootonce-bootloader`) | no (metodo malo) |
| E11 | 15-dic | `kernel` nuestro + `dtb` de fabrica (110.575 B) en `boot`, cabecera igual | **2?** | `lk` lee la imagen (6356 ms), `kernel real kernel_sz=0x00f76b7f`, descomprime y **no hay `panic` ni `ufdt_apply_overlay() failed`**. El `panic` de `mt_boot.c:1166` desaparece con el `dtb` de fabrica | el `dtb` era el culpable |
| E12 | 15-dic | `kernel` nuestro + `dtb` propio (fabrica decompilada, modelo/cabecera cambiados, `__symbols__` conservado) en `boot` | **2?** | Recompilado con `dtc` 1.7.2 (110.551 B). `lk` lee la imagen, `kernel real kernel_sz=0x00f76b7f`, 0 panic, 0 `ufdt`, 0 `mt_boot.c`. El `dtb` propio pasa por `lk` igual que el de fabrica |
| E13 | 15-dic | `boot-mainline-symbols.img`: DTB mainline compilado con `-@` (68833 B, tiene `__symbols__`) + kernel gadget en `boot` | **2?** | Leido hoy en `datos/2026-12-15-expdb`: el overlay pasa de "No node `__symbols__`" a "Couldn't find 'reserved_memory' symbol in main dtb"; `ufdt_apply_overlay() failed`, pero `lk` sigue, descomprime el kernel, `PASS memory DTS node` y **panica en `mt_boot.c:1667`**. Faltan 44 simbolos que exige el `dtbo` | no |
| E14 | 15-dic | `boot-rmp2103-e13.img`: DTB mainline + `mt6768-realme-rmp2103-lk-compat.dtsi` (44 simbolos, `/chosen/bootargs`, `/reserved-memory`, `mediatek,scp`), kernel con `USB_MUSB_MEDIATEK=y` y `PSTORE_BLK=y`, initramfs con gadget ACM (`ttyGS0`) y `pstore_blk` a expdb | **1** | Flasheada y probada: el overlay se aplica (sin `ufdt`) y el kernel se descomprime, pero **panica en `mt_boot.c:1166`**: faltaba el nodo `mediatek,scp` (el dtbo no trae esa etiqueta y el generador no lo puso) | no |

| E15 | 15-dic | nodo `scp@10500000` (`mediatek,scp`, `disabled`) en el DTS | **1** | `lk` pasa el SCP (`[SCP] set core status=disabled`), pero muere en `reserved_memory_conflict_check fatal`: el nodo `ramoops@4d010000` choca con la reserva `pstore` que hace el propio `lk` | no |
| E16 | 15-dic | DTS sin `ramoops` (el `lk` ya anade `ramoops.mem_address=0x4d010000 ...` a la cmdline) | **2** | `lk` salta al kernel: **arranca Linux 7.4.0-rc6-next** hasta `Run /init`. El log del kernel se recupera de `expdb`. Oops en `mt6358_platform_driver_probe`: al PMIC le faltaba la IRQ (GPIO 144) y el codec reventaba con NULL -> panic | no |
| E17 | 15-dic | `&pmic { interrupts-extended = <&pio 144 IRQ_TYPE_LEVEL_HIGH>; }` (como el DTB de fabrica y la realme C3) y `&mt6358codec { status = "disabled"; }` | **2** | PMIC, teclas y RTC prueban; el kernel llega a `/init` y sigue vivo (sondas diferidas a los 11 s). Sin salida visible: MUSB falla (`DMA controller not set`) | no |
| E18 | 15-dic | kernel con `CONFIG_MUSB_PIO_ONLY=y` (MUSB sin DMA) | **2** | Aparece un COM nuevo (COM9, VID 0525 = `g_serial`): el UDC USB funciona. El watchdog reinicia a los ~31 s y el init aun no habia abierto `ttyGS0` | si (MUSB en PIO) |
| E19 | 15-dic | init espera hasta 40 s a `/dev/ttyGS0` y repite el informe cada 5 s | **2** | Por COM9 llega el informe: Linux 7.4.0-rc6-next, `udc: musb-hdrc.3.auto`, `MemTotal: 4003580 kB`, `/dev/ttyGS0` presente. El comando enviado se ecoa pero la shell (con `setsid cttyhack`) no responde | no |
| E20 | 15-dic | init lanza `/bin/sh` directo sobre `ttyGS0` (sin `cttyhack`) y quita el intento de latido del watchdog | **2** | **La shell responde por COM9**: se reciben `HOLA-CHEIP`, `uptime` y `dmesg` en vivo (guardado en `datos/2026-12-15-e20/shell-ttyGS0.txt`). El watchdog sigue reiniciando a los ~31 s | **si** (consola y shell por USB) |
| E21 | 15-dic | DTS con los pines `mmc0_default_pins`/`mmc0_uhs_pins` y `pinctrl-*` en `&mmc0`; kernel con `MTK_DVFSRC`, `REGULATOR_MTK_DVFSRC` e `INTERCONNECT_MTK*` | **2** | Aparece el eMMC: `mmc0:0001 MMC64G`, HS400, `mmcblk0` 58.2 GiB y `p1..p48` (visto en la consola del init y en el log de expdb). `pstore_blk` sigue fallando: `failed to open '/dev/pstore-blk': -6` (ENXIO) a los 0.72 s, antes de que el eMMC esté listo (0.87 s). `power-domain@2` sigue diferido: `mtk-dvfsrc` falla con `DVFSRC init failed: -1` (el ATF devuelve -1 al SMC de DVFSRC) | si (mmc0 y pines) |
| E22 | 15-dic | DTS: `&mmsys` sin `vcore-supply` (y `MTK_DVFSRC`/`INTERCONNECT_MTK*` apagados); kernel: `CONFIG_PSTORE_RAM` apagado y parche `fs/pstore/blk.c` que reintenta abrir el bloque hasta 5 s | **2** | `pstore_blk` queda atado: `pstore_zone: registered pstore_blk as backend for kmsg(Oops) pmsg console`, `printk: legacy console [pstore_blk-1] enabled`, `pstore: Registered pstore_blk as persistent store backend` y `pstore_blk: attached 179:8 (20971520)`. `10006000.clock-controller:power-controller` queda con driver `mtk-power-controller` y **ya no aparece en diferido**; a los 11 s solo quedan `mt6358-gauge` (canal IIO) y los dos `ovl` (esperan el interconnect `emi` del nodo `10012000`). Efecto nuevo: `mtk-iommu 10205000.iommu` da muchos `fault type=0x5` desde 0.996 s | si (pstore_blk y power-controller) |
| E23 | 15-dic | initramfs monta `pstore` y escribe una linea en `/dev/kmsg`; kernel: parche `fs/pstore/zone.c` que vuelca las zonas sucias al terminar `psz_recovery` | **2** | **pstore_blk escribe el log completo en `expdb`**: cabecera `FBGC` en el offset 0x10000 y texto desde `[    0.000000] Booting Linux` y `Linux version ... #8` (todo el arranque, no solo lo posterior a montar `pstore`), ademas de `pstore_blk: attached 179:8` y la linea `cheip-pstore-prueba` (captura en `datos/2026-12-15-e23/consola.txt`) | si (log completo en expdb) |
| E24 | 15-dic | DTS: `&mipi_tx0 { status = "okay"; }`; kernel #9: `PHY_MTK_MIPI_DSI=y`, `MTK_DVFSRC=y`, `REGULATOR_MTK_DVFSRC=y`, `INTERCONNECT_MTK*` (MT6768) `=y`, parche 0003 de `mtk-dvfsrc` (sigue si el SMC INIT devuelve -1) | **2** | Display enlazado: `mediatek-mipi-tx 11c80000.dsi-phy` prueba; `mtk-dsi` queda atado a `14014000.dsi` (sin "Failed to get hs clock"); `mediatek-disp-ovl` ata `1400b000.ovl` y `1400c000.ovl`; `emi-icc-mt6768` ata `10012000.system-controller:interconnect`; `mediatek-drm` ata `mediatek-drm.3.auto`. En `devices_deferred` solo queda `mt6358-gauge` (espera `mt6359-auxadc`). Siguen los 10 fallos `mtk-iommu fault type=0x5` de larb0 en 1.008 s (pantalla residual de lk; no hay CRTC encendido porque el panel sigue disabled). Capturas: `datos/2026-12-15-e24/consola.txt` y `consola3.txt` | si (mtk-dsi y ovl prueban) |
| E25 | 15-dic | **Preparada, sin flashear.** Entrada HX83 real en `panel-himax-hx83102.c` (init de `hx83_hdp_dsi_vdo_txd`, 1200x2000, htotal 1240, vtotal 2090, 155496 kHz, BURST, 135x226 mm); driver backlight SGM37604A (i2c7 0x36, HWEN GPIO34, I2C only); DTS: panel `okay` (reset GPIO45, 1V8 GPIO107, bias OCP2138 i2c7 0x3e con GPIO33/35, backlight); parches 0004 y 0005; `CONFIG_BACKLIGHT_SGM37604A=y`, `CONFIG_REGULATOR_TPS65132=y`. Imagen `boot-rmp2103-e25.img` (17.385.472 B) | **2** | Flasheada y arrancada: `mediatek-drm` registra `fb0: mediatekdrmfb`, el panel HX83 prueba y el backlight `sgm37604a` queda en 2048/4095 (sin errores de panel/I2C/DSI en la consola). Aviso: `[drm] HFP + HBP less than d-phy, FPS will under 60Hz` (corregido despues en el codigo: modo a 169039 kHz con HFP/HBP 69/69, 60 Hz y sin aviso; falta probarlo en la tablet). Captura: `datos/2026-12-15-e25/consola.txt`. Falta confirmar si la pantalla se ve encendida y recuperar Android | - |
| E26 | 15-dic | Arreglo de 60 Hz en el modo del panel: `169039 kHz`, HFP/HBP `69/69`, hsync `10` (htotal 1348); DTB y limpieza de driver/DTS; `boot-rmp2103-e26.img` (17.385.472 B) | **2** | Flasheada y arrancada: la consola dice `AVISO_NO` (ya no aparece `HFP + HBP less than d-phy`), `mediatek-drm` registra `fb0: mediatekdrmfb`, panel HX83 atado y backlight `sgm37604a` en 2048/4095; siguen los 10 fallos `mtk-iommu fault type=0x5`. Captura: `datos/2026-12-15-e26/consola.txt`. Android/Magisk recuperado despues por fastboot | - |
| E27 | 15-dic | Driver nuevo `himax_hx83102e` para SPI2 (carga `FW_HX83102E_TXD.bin` en SRAM, maximo 10 dedos, sin panel follower/watchdog/idle); revisado contra el stock: `reload_disable` con `0x00009AA9` y comprobacion, CRC de config con reintentos, overlay de borde y `mode_switch` a cero, esperas de `sense_off`/`sense_on`/firmware, eventos de 56 bytes sin tocar burst y comprobacion de coordenadas; quitadas lecturas de version, segundo `sense_on`, `drop_first_irq` y PM parcial. Parche `0006`; DTS: `spi2` y `touch@0` en `okay` (reset GPIO23, IRQ GPIO2, `firmware-name`, 1200x2000; sin `irq-gpios` ni compatible Novatek de reserva); `CONFIG_TOUCHSCREEN_HIMAX_HX83102E=y`; imagen `boot-rmp2103-e27.img` (17.432.576 B) con el firmware en `/lib/firmware` del initramfs | **2** | Flasheada y arrancada: la consola USB y `dmesg` funcionan; el touch no carga porque `mtk-spi 11012000.spi` falla con `error -EINVAL: No 'mediatek,pad-select' property` y no crea el dispositivo SPI hijo. Sin entradas salvo `mtk-pmic-keys`. Captura: `datos/2026-12-15-e27/consola2.txt` | no (falta `mediatek,pad-select`) |
| E28 | 15-dic | DTS: `mediatek,pad-select = <0>` en `&spi2` (como el SPI1 de fabrica) para que `mtk-spi` pruebe el controlador y cree `spi2.0`; mismo kernel y firmware que E27; imagen `boot-rmp2103-e28.img` | **2** | Flasheada y arrancada: `mtk-spi 11012000.spi` crea `spi2.0`; `himax_hx83102e spi2.0: Product id: 83102e`, `Firmware loaded: 131072 bytes`, `FW reload OK`, `Firmware upload complete, sensing enabled`; registra `input: Himax HX83102E Touchscreen` y `/dev/input/event1`, atado a `himax_hx83102e`. Dos avisos `Wrong event checksum: 33d8` a 1.33 s y 2.65 s (sin tocar la pantalla). Captura: `datos/2026-12-15-e28/consola.txt`. Android con Magisk 31.1 recuperado por fastboot | si (driver carga; falta probar toques reales) |
| E29 | 15-dic | Volcado de depuracion de los 56 bytes del evento (`himax evt: ...`) cuando falla el checksum; imagen `boot-rmp2103-e29.img` | **2** | Flasheada: el aviso `Wrong event checksum: 33d8` se repite cada ~1.31 s y el volcado muestra que los 56 bytes son `0xED`. Es un evento de excepcion del firmware, no un fallo de lectura. Captura: `datos/2026-12-15-e29-dep/consola.txt` | no (solo diagnostico) |
| E30 | 15-dic | Detectar el evento todo `0xED` y pedir recarga a activo con `himax_reload_to_active` (escribe `0xec` y comprueba la respuesta); sin volcado de depuracion; imagen `boot-rmp2103-e30.img` | **2** | Flasheada: `Exception event 0xED, reloading firmware` una vez a ~1.35 s y desaparece el `33d8`. Con toques reales (`datos/2026-12-15-e30-toques-2/captura-1.txt`) llegan eventos a `event1` (X 0-1073, Y 0-1978), pero siguen `Wrong event checksum` (18 avisos) al leer eventos | no (quedan errores de checksum) |
| E31 | 15-dic | Volver a volcar los bytes de los eventos con checksum erroneo distinto de `0xED` para ver su contenido; imagen `boot-rmp2103-e31.img` | **2** | Flasheada y con toques (`datos/2026-12-15-e31/consola.txt`): llegan eventos validos a `event1` (26.478 eventos, 2.152 SYN, X 0-1194, Y 3-1999), pero 35 lecturas fallan el checksum y el volcado muestra datos de toque corruptos o desplazados. Motivo: la lectura del evento con burst activo no es fiable | no |
| E32 | 15-dic | Leer el evento con burst desactivado y reintentar el checksum (2 intentos con pausa de 200-300 us); se mantienen la deteccion de `0xED` y la recarga a activo; sin volcado de depuracion; imagen `boot-rmp2103-e32.img` | **2** | Flasheada y probada: `Exception event 0xED` una vez a 1.33 s y ningun `Wrong event checksum`. Captura `datos/2026-12-15-e32-toques-1/consola.txt`: 82 eventos en `event1`, 22 SYN, 4 pulsaciones, X 356-665 e Y 1699-1700 (la captura se corto al reiniciar el watchdog). Captura `datos/2026-12-15-e32-toques-3/consola.txt`: 15 s con `dmesg` sin avisos de checksum. Parche `0006` regenerado con este driver. Android con Magisk 31.1 recuperado por fastboot | **si (tactil operativo)** |
| E33 | 15-dic | `feed-watchdog` escribe cada 2 s en `/dev/watchdog` (fd 3 abierto); init lo lanza tras devtmpfs; imagen `boot-rmp2103-e33.img` (17.704.960 B) | **2** | Flasheada: `feed-watchdog` corre como PID 123/124 con fd 3 -> `/dev/watchdog` y las escrituras no dan error; dmesg dice `mtk-wdt 10007000.watchdog: Watchdog enabled (timeout=31 sec, nowayout=0)`. Aun asi la tablet reinicia a los ~31 s (capturas `datos/2026-12-15-e33/consola.txt` y `-diag`/`-diag2`/`-diag3`). `expdb` leido con Android root (`datos/2026-12-15-e33-expdb/`): `[pmic_check_rst] AP Watchdog`, `RAM_CONSOLE wdt status (0x400)=0x400`, `kedump: last is full pmic reset!`; el reset lo produce el watchdog del SoC, no el cargador. Android con Magisk 31.1 recuperado por fastboot | no |
| E34 | 15-dic | `feed-watchdog` pide `WDIOC_SETOPTIONS` con `WDIOS_DISABLECARD` al abrir `/dev/watchdog` (nowayout=0) y deja el fd abierto; escribe el resultado en `/dev/kmsg`; `build-boot.sh` registra `WDT_MODE`/`WDT_LENGTH` con `devmem`; imagen `boot-rmp2103-e34.img` | **2** | Flasheada: `WDIOS_DISABLECARD=0 errno=0`, `WDT_MODE=0x14` y `WDT_LENGTH=0xF800`, pero seguia reiniciando a los ~31 s. En vivo se probo quitar bits de `MTK_WDT_REQ_MODE` (0x10007030): con `REQ=0x3E0032` (bit 16 `SSPM_RST` borrado, clave `0x33`) la tablet llego a **uptime 54,30 s** sin reiniciar (`datos/2026-12-15-e34/uptime-tras-quitar-sspm16.txt`). El PreLoader activa `mtk_wdt_request_en_set(MTK_WDT_STATUS_SSPM_RST, WD_REQ_EN)` y el SSPM pide reset a los ~40 s si no se atiende | **si (causa encontrada)** |
| E35 | 15-dic | El init borra el bit 16 de `MTK_WDT_REQ_MODE` con `devmem` al arrancar (`0x003F0032` -> `0x003E0032`) y mantiene `WDIOS_DISABLECARD`; imagen `boot-rmp2103-e35.img` (17.704.960 B) | **2** | Flasheada y probada: `cheip-wdt: WDIOS_DISABLECARD=0 errno=0`, `REQ_MODE 0x003F0032 -> 0x003E0032`; la tablet llego a **82,95 s** sin reiniciar (uptime 82,95, captura `datos/2026-12-15-e35/check1.txt`). Causa confirmada y resuelta: el SSPM pide reset a los ~31 s; al quitar su bit de peticion deja de hacerlo. Android con Magisk restaurado por fastboot: adb responde (6XMVRSMBTSLN4DVK), Android 11, sys.boot_completed=1, Magisk 31.1:MAGISK:R | **si (reinicio resuelto)** |
| E36 | 15-dic | Arranque persistente: el init monta la particion cache (`mmcblk0p45`, ext4, etiqueta `cheip-root`, 400 MB con Alpine 3.25.0 aarch64) y hace `switch_root` a `/sbin/init`; pstore se monta antes del cambio de raiz; si falla, sigue con el initramfs de prueba. Imagen `boot-rmp2103-e36.img` (17.704.960 B) | **3** | Flasheada y probada: COM9 aparece y se mantiene estable; `cheip-rootfs: mount OK` y `switching root` en kmsg; Alpine arranca y muestra `cheip login:`. El montaje solo (sin switch_root) tambien funciono. Android con Magisk restaurado por fastboot tras la prueba | **si (rootfs persistente funciona)** |

E20 verificada: el kernel mainline arranca y se puede leer el log del kernel
(y ejecutar comandos) por la consola serie USB (`/dev/ttyGS0`, COM nuevo con
VID 0525). El watchdog reinicia a los ~31 s; la tablet NO vuelve sola a
fastboot: el usuario la pone en fastboot a mano para recuperar Android con
Magisk.
E22 verificada (`datos/2026-12-15-e22/dmesg.txt` y `dmesg2.txt`):

- `pstore_blk` queda atado a `179:8` (expdb): `attached 179:8 (20971520)`,
  backend registrado para kmsg/pmsg/console. No se pudo leer la particion
  para comprobar los datos guardados: la tablet salio de mainline antes.
- `power-domain@2` ya no falla y `10006000.clock-controller:power-controller`
  tiene driver `mtk-power-controller`. A los 11 s solo quedan en diferido
  `mt6358-gauge` y los dos `ovl` (interconnect `emi` del nodo `10012000`,
  que necesita el driver DVFSRC que el ATF de esta tablet no deja probar).
- Efecto nuevo a revisar: `mtk-iommu 10205000.iommu` da fallos
  `fault type=0x5` continuos desde 0.996 s.

Android con Magisk recuperado por fastboot (arranca y adb responde).

Volcado de `expdb` tras E22 (`datos/2026-12-15-e22-expdb/`): **pstore_blk no
guardó nada**. No hay cabeceras de pstore (`FBGC`, `CBGC`) ni el texto del
log; solo los bloques `DBGC` de MediaTek. Motivo en `fs/pstore/zone.c`:
`psz_recovery()` solo se llama al leer pstore (`psz_pstore_read`), y mientras
`recovered` siga a 0, `psz_zone_write()` y `psz_flush_dirty_zone()` no
escriben en el bloque (solo en RAM). Con `best_effort=y` tampoco hay
`panic_write`.

Fallos de `mtk-iommu 10205000.iommu`: `type=0x5` = translation fault
(bit 0) + invalid PA (bit 2). `larb=0 port=0` es el larb de display
(`14003000.memory-controller`, relojes `CLK_MM_SMI_LARB0`). Solo salen 10
(limite de `dev_err_ratelimited`) entre 0.993 y 0.996 s, en la ventana entre
que el IOMMU enlaza larb0 (0.991 s) y `clk: Disabling unused clocks`
(1.008 s); a los 16 s no hay nuevos. Es el motor de pantalla que dejó lk
encendido leyendo su framebuffer (~0x7c...), que no esta mapeado en las
tablas del IOMMU nuevo. Se calla al apagar relojes; desaparecera cuando el
driver de display resetee `mmsys`/DSI (ahora `mtk-dsi` falla con "Failed to
get hs clock" y `ovl` espera el interconnect `emi`).

**E23 verificada** (`datos/2026-12-15-e23/consola.txt`): el volcado de
`expdb` en marcha muestra `FBGC` en 0x10000 y el log completo desde
`[    0.000000] Booting Linux` (kernel #8), incluido `pstore_blk: attached
179:8` y `cheip-pstore-prueba`. Parche nuevo:
`kernel/0002-fs-pstore-zone-flush-buffered-log-after-recovery.patch`
(vuelca las zonas sucias al terminar la recuperacion, para que no se pierda
lo acumulado en RAM antes de montar `pstore`).

Pendiente:

- Devolver Android con Magisk cuando el usuario ponga la tablet en fastboot
  (tras E23 no aparece por USB).
- Display: causas encontradas para las dos fallas. (1) `mtk-dsi` pide el reloj
  `hs`, que lo registra la PHY MIPI-TX `mipi_tx0` (`dsi-phy@11c80000`): en
  `mt6768.dtsi` esta `disabled` y `CONFIG_PHY_MTK_MIPI_DSI=m` (no se carga en el
  initramfs), por eso `devm_clk_get(dev, "hs")` da -ENOENT. Arreglo: `&mipi_tx0
  { status = "okay"; };` en la placa y `CONFIG_PHY_MTK_MIPI_DSI=y`. (2) `ovl0` y
  `ovl_2l0` tienen `interconnects = <&emi_icc ...>`; `emi_icc` es hijo del nodo
  `system-controller@10012000` y solo se crea si `mtk-dvfsrc` prueba y llama a
  `devm_of_platform_populate`. Su probe abortaba porque el SMC INIT devuelve -1.
  El parche 0003 deja que `mtk-dvfsrc` siga (sin SMC START y con `dram_type=0`)
  y cree `emi_icc` y los reguladores dvfsrc; el interconnect EMI vota por
  registros MMIO (no usa el SMC). Opciones: `CONFIG_MTK_DVFSRC=y`,
  `CONFIG_REGULATOR_MTK_DVFSRC=y`, `CONFIG_INTERCONNECT_MTK=y`,
  `CONFIG_INTERCONNECT_MTK_DVFSRC_EMI=y`, `CONFIG_INTERCONNECT_MTK_MT6768=y`.
  `mmsys` sigue sin `vcore-supply`.
- E24 verificada: mtk-dsi y los dos ovl prueban, y mediatek-drm queda atado.
  Falta panel (entrada nueva en `panel-himax-hx83102.c` para hx83_hdp_dsi_vdo_txd)
  y backlight para encender la pantalla de verdad. Tras la prueba la tablet
  quedo apagada/sin USB; hay que ponerla en fastboot y flashear
  `boot-magisk-31.1.img` para recuperar Android.
- E25 probada: panel HX83 + backlight SGM37604A + bias OCP2138 + 1V8 por
  GPIO107. Consola en `datos/2026-12-15-e25/consola.txt`: `mediatek-drm`
  registra `fb0: mediatekdrmfb`, panel HX83 atado y backlight `sgm37604a` en
  2048/4095; sin errores de panel/I2C/DSI. Aviso: `[drm] HFP + HBP less than
  d-phy, FPS will under 60Hz`. Corregido en el codigo: el modo usa HFP/HBP
  69/69 y 169039 kHz (60 Hz, enlace ~1014 Mbps como el PLL de fabrica); falta
  probarlo en la tablet y confirmar visualmente la pantalla.
- Android con Magisk recuperado tras E25 por fastboot (`fastboot flash boot
  boot-magisk-31.1.img`): adb responde (`6XMVRSMBTSLN4DVK`), Android 11,
  modelo RMP2103 y `sys.boot_completed=1` a los 35 s.
- E26 verificada: el aviso de menos de 60 Hz ya no sale (`AVISO_NO`), `fb0`
  registrado y backlight en 2048/4095. Queda pendiente recuperar Android con
  Magisk (la tablet no entro en fastboot sola; el BROM se corto).
- Android con Magisk recuperado tras E26 por fastboot: adb responde
  (`6XMVRSMBTSLN4DVK`), Android 11, modelo RMP2103, `sys.boot_completed=1`
  a los 50 s y root Magisk 31.1 (`uid=0`, contexto `u:r:magisk:s0`).
- MUSB va en modo PIO (`CONFIG_MUSB_PIO_ONLY=y`); con DMA fallaba en
  `musb_core.c: DMA controller not set`.
- La consola sale por `ttyGS0` porque `g_serial` (integrado) se queda el UDC;
  el gadget configfs ya no se usa en el init.
- Touch (solo lectura con Android de fabrica, sin flashear): **no es Goodix
  GT9886**. El DTS de fabrica `nt36523_hx83102-spi.dtsi` y el DT vivo
  (`/proc/device-tree/spi2@11012000/touch@0`) confirman SPI2 en `11012000`,
  `touch@0` con compatible `"himax,hx83102e_nf", "novatek,nf_nt36523"`,
  reset GPIO23, IRQ GPIO2 (activa baja; `/proc/interrupts`: `mt-eint 2 Edge
  touchpanel`), pines SPI 25/26/27/28 (CSB/MO/CLK/MI), 1200x2000, 30x48 y
  10 MHz. En Android, `spi2.0` esta atado al driver `himax,hx83102e_nf`.
  `/sys/bus/i2c/devices` no tiene cliente en 0x5d ni driver Goodix enlazado;
  los `gt9886_*` de `/vendor/firmware` son restos del BSP.
  Mainline no soporta este touch: `goodix.c` no tiene `gt9886`,
  `himax_hx83112b.c` solo `hx83100a`/`hx83112b` y `novatek-nvt-ts-spi.c`
  solo `nt36672a`. DTS corregido: se quito el nodo Goodix de i2c0 y se dejo
  el nodo real de SPI2 `touch@0`.
- E27 probada: el kernel y la consola USB funcionan, pero `mtk-spi` falla con `No 'mediatek,pad-select' property` y el touch no llega a probar; solo aparece `mtk-pmic-keys`. E28 anade `mediatek,pad-select = <0>` a `&spi2`; falta flashearla y probar. Detalle del driver: driver propio `himax_hx83102e` en
  `kernel/0006-input-touchscreen-himax-hx83102e.patch`, basado en el stock
  `hx83102e_noflash.c`. Carga el firmware noflash `FW_HX83102E_TXD.bin`
  (principal en `0x20000000`, config en `0x10007000` de `0x2858` bytes con
  CRC32C `0x9c560bab`, overlay de borde en `0x2000cc00`), escribe
  `0x00009AA9` en `0x10007f00` y lo comprueba, hace `sense_off`/`sense_on`
  y lee eventos de 56 bytes por IRQ GPIO2. Revision contra el stock: el
  valor de `reload_disable` era 0 (mal), faltaba su comprobacion, el modo
  switch se escribia desde el firmware en vez de solo limpiarlo, las
  esperas de CRC/firmware tragaban errores de SPI y el evento tocaba el
  burst demas. Quitado lo que sobraba: lecturas de version, segundo
  `sense_on`, `drop_first_irq` y PM parcial. DTS sin `irq-gpios` ni
  compatible Novatek de reserva. `build-boot.sh` copia el firmware al
  initramfs si se pasa `TOUCH_FW=...` (el binario no va en git). Imagen
  `boot-rmp2103-e27.img` (17.432.576 B) lista en `/home/cheip/work/`. Al
  probar: mirar en la consola USB `himax`/SPI2, `/proc/bus/input/devices`
  y probar toques; el watchdog sigue reiniciando a los ~31 s.
- E28-E32 probadas: E29 mostro que los eventos rechazados eran todo `0xED`;
  E30 anadio la recarga a activo y quito el `0xED` inicial; E31 volco los
  eventos con checksum erroneo y mostro lecturas corruptas; E32 lee con burst
  desactivado y reintenta el checksum. Con E32 llegan toques reales a
  `event1` (4 pulsaciones, X 356-665, Y 1699-1700) y `dmesg` no muestra
  avisos de checksum (`datos/2026-12-15-e32-toques-1` y `-3`). Parche `0006`
  regenerado. Android con Magisk 31.1 recuperado por fastboot.
- Revisar `datos/2026-12-15-e20/shell-ttyGS0.txt` y volcar con la shell datos
  utiles (dmesg completo, /proc/iomem, etc.).
- E33 no evita el reinicio: `expdb` (`datos/2026-12-15-e33-expdb/`) muestra
  `[pmic_check_rst] AP Watchdog` y `wdt_status (0x400)=0x400`. E34 mostro que
  el reinicio no es de `mtk_wdt` (se apaga con `WDIOS_DISABLECARD`): el
  PreLoader activa la peticion de reset del SSPM (`MTK_WDT_REQ_MODE` bit 16,
  clave `0x33`). Al borrar ese bit en vivo (`REQ=0x3E0032`) la tablet llego a
  54,30 s sin reiniciar. E35 (imagen `boot-rmp2103-e35.img`) hace ese borrado
  en el init y se verifico: la tablet llego a 82,95 s sin reiniciar
  (`datos/2026-12-15-e35/check1.txt`). **Causa del reinicio a los 31 s
  resuelta**: el SSPM pide reset y al quitar su bit de peticion deja de hacerlo.
  Android con Magisk restaurado por fastboot tras E35: adb responde (6XMVRSMBTSLN4DVK), Android 11, sys.boot_completed=1, Magisk 31.1:MAGISK:R.
- E37 probada (imagen `boot-rmp2103-e37.img`, rootfs en cache): cargan
  `rfkill`, `cfg80211`, `pennyos_shim`, `btif`, `wmt_drv`, `bt_drv` y
  `wmt_chrdev_wifi`; `/dev/stpbt`, `/dev/wmtWifi` y `/dev/wmtdetect` creados;
  `btif` ata `1100c000.btif`. `wlan_drv_gen4m` falla al cargar (`wiphy_new_nm`
  y policy NULL) por modulos compilados con objetos obsoletos: `mtk_cfg_ops`
  medía 1104 B en vez de 1120 B (faltaba `CONFIG_NL80211_TESTMODE`). Build
  limpio corregido: `mtk_cfg_ops` 1120 B y `remain_on_channel` en su offset.
  `18002000.consys` y `18000000.wifi` siguen sin driver: `WMT_init` no se
  llamó; falta abrir `/dev/wmtdetect` e invocar GET_SOC_CHIP_ID, SET_CHIP_ID
  y DO_MODULE_INIT. E38 preparada (rootfs nuevo en cache +
  `penny-wmtd-init` aarch64 estático; mismo `boot` E37).
- E38 probada (rootfs corregido en cache, sha `4c266be8...59f8`, con
  `/sbin/init` restaurado y log en `/var/log/cheip-conn.log`): cargan
  `rfkill`, `cfg80211`, `pennyos_shim`, `btif`, `wmt_drv`; `penny-wmtd-init`
  lee chip `0x6768`, `SET_CHIP_ID` ret=0, `DO_MODULE_INIT` ret=0 (Success);
  luego cargan `bt_drv`, `wmt_chrdev_wifi` y `wlan_drv_gen4m` OK. Log en
  `datos/2026-12-17-e38/cheip-conn.log`. La consola serie COM9 sigue sin
  datos. Android con Magisk 31.1 restaurado por fastboot.
- E39 probada (rootfs sha `6d548b9b...18d6`, mismo boot E37; solo anade
  comprobacion de redes/BT y dmesg al log): **no aparecen `wlan0` ni
  dispositivo Bluetooth** (`/sys/class/net` solo `lo`; `/sys/class/bluetooth`
  vacio). `/dev/stpbt`, `/dev/wmtWifi`, `/dev/wmtdetect` si existen.
  dmesg: `WMT_init:driver(major 190) installed`, pero
  `wmt_allocate_connsys_emi:no memory-region`, `gConEmiPhyBase invalid`,
  `cannot find consys pinctrl`, `get pmic_node fail`,
  `wlan 18000000.wifi: probe with driver wlan failed with error -22` y
  `wmt_conf_parse` falla en `coex_wmt_antsel_invert_support`,
  `coex_wmt_epa_elna` y `wifi_config`. Log en
  `datos/2026-12-17-e39/cheip-conn.log`. Android con Magisk 31.1 restaurado
  por fastboot.
- E40 probada (boot con kernel E37 + DTB corregido, sha `e0ca917c...46ce`;
  rootfs sha `e4a6de8c...a3c` con configs `wifi.cfg`, `txpowerctrl.cfg`,
  `fm_cust.cfg` y `mt6631_fm_v1_coeff.bin` en `/lib/firmware`). DTS: `ranges;`
  en `/reserved-memory` (el kernel exigia `ranges` y sin el ignoraba todo el
  bloque; causa real de `no memory-region` y del probe `-22`),
  `pmic = <&pmic>;` y pinctrl default + gpslna en GPIO91 (como el DTS de
  fabrica). Revision de `wmt_conf`: los 3 campos que fallan
  (`coex_wmt_antsel_invert_support`, `coex_wmt_epa_elna`, `wifi_config`) son
  opcionales y el driver comprueba NULL; no se tocaron. Resultado: consys
  reserva `0xbf000000..0xbf3fffff` (4 MiB) y wifi `0xbe000000` (3 MiB);
  desaparecen `no memory-region`, `gConEmiPhyBase invalid`,
  `cannot find consys pinctrl`, `get pmic_node fail` y `wifi probe -22`;
  dmesg: `wlan 18000000.wifi: assigned reserved memory node
  wifi-reserve-memory` y `mtk_wcn_wmt_wlan_reg: wmt wlan cb register`;
  existe `/sys/class/ieee80211/phy0`. **Aun no aparecen `wlan0` ni dispositivo
  Bluetooth** (`/sys/class/net` solo `lo`; `/sys/class/bluetooth` vacio);
  `bt_drv` carga (`major 192`) y `wlan_drv_gen4m` OK. Aviso menor: pinctrl
  `there are no valid maps for state default` (grupo default vacio igual que
  el DTS de fabrica; no impide la carga). Logs en `datos/2026-12-17-e40/`.
  Android con Magisk 31.1 restaurado por fastboot. Siguiente paso: encender
  Wi-Fi y BT desde espacio de usuario (/dev/wmtWifi y /dev/stpbt).
- E41 probada (rootfs sha `58711f40...ae41`, mismo boot E40): `cheip-conn.sh`
  hace `echo 1 > /dev/wmtWifi` (con timeout 60) y abre `/dev/stpbt` con `dd`;
  registra `/sys/class/net`, `/sys/class/bluetooth`, `/sys/class/ieee80211`,
  `/proc/net/dev` y dmesg completo. **No aparecen `wlan0` ni `hci0`**: el
  write a `/dev/wmtWifi` devuelve `I/O error`; dmesg muestra
  `polling_consys_chipid(761):Read CONSYS version id(0x00000000)` repetido y
  `mtk_wcn_consys_hw_pwr_on(883):CONSYS-HW-PWR-ON, failed!(-6)` → `WMT turn
  on WIFI fail!` y `BT_open: WMT turn on BT fail!`. Los accesos al PMIC por
  `pennyos_shim` devuelven ret 0 y vcn28 se enciende, pero el consys no
  responde al leer el chip id. Nota: `bt_drv` no registra `hci0` (solo crea
  `/dev/stpbt`; no importa `hci_register_dev`). Logs en
  `datos/2026-12-17-e41/`.   Android con Magisk 31.1 restaurado por fastboot.
  Siguiente paso: revisar por qué el consys no responde (reloj `conn` que
  falta: `[CCF] no conn clock (-2), using power domain`, reset o
  secuencia de encendido).
- E42 probada (rootfs sha `8a5023f5...9997`, mismo boot E40; `wmt_drv.ko`
  recompilado). Investigación: el reloj `conn` de fábrica era el dominio de
  energía SYS_CONN (`clocks = <&scpsys SCP_SYS_CONN>`), no un reloj normal;
  en mainline es el genpd `MT6768_POWER_DOMAIN_CONN`. El genpd apaga los
  dominios sin uso al arrancar (`PM: genpd: Disabling unused power domains`)
  y el driver solo llamaba a `pm_runtime_enable` en su probe (nunca lo
  encendía). Cambio: probe con `pm_runtime_enable` siempre; en
  `consys_hw_power_ctrl` si no hay reloj `conn`, encender con
  `pm_runtime_resume_and_get(&g_pdev->dev)` y apagar con
  `pm_runtime_put_sync`. Resultado: `pm_genpd_summary` muestra
  `conn on` y `18002000.consys active`; dmesg
  `CONSYS-HW consys_hw_power_ctrl:CONN power domain on via runtime PM
  (ret=0)`. **El chip id sigue leyendo 0x00000000** y WiFi/BT fallan igual
  (`echo 1 > /dev/wmtWifi` → I/O error; BT_open: WMT turn on BT fail!);
  no aparecen `wlan0` ni `hci0`. Conclusión: el dominio CONN no era la
  causa. Logs en `datos/2026-12-17-e42/`. Android con Magisk 31.1
  restaurado por fastboot. Siguiente paso: revisar el clock buffer XO_WCN
  (`KERNEL_clk_buf_ctrl` es un stub en `pennyos_shim`), los LDO
  VCN18/VCN33, y el bit de reset `ap_sw_rst_b` (bit 9 de 0x10007018) o la
  secuencia manual de SPM (`PWRON_CONFG_EN`, `SPRSRC`, `DDR_EN`).
- E43 probada (rootfs sha `181510a5...748b`, mismo boot E40; `wmt_drv.ko` y
  `pennyos_shim.ko` recompilados): `clk_buf_ctrl(CLK_BUF_CONN)` real en el shim
  (limpia modo EXTBUF2 y pone EN en `CW00` 0x788; pone bit0 de
  `TOP_SPI_CON1` 0x44e) y diagnosticos en `mt6768.c` de LDOs, `RGU[0x18]` y
  `SPM_CTL/STA`. Resultado: `CW00` 0x4e1d -> 0x4e25, `TOP_SPI_CON1=1`, VCN18,
  VCN28 y VCN33_BT habilitados a 1.8/2.8/3.3 V, `RGU[0x18]` 0x8000 -> 0x9000
  al pedir reset; **chip id sigue 0x00000000**. Logs en
  `datos/2026-12-17-e43/`. Android con Magisk restaurado.
- E44 probada (rootfs sha `4c76309b...96bd`, mismo boot E40; `wmt_drv.ko`
  recompilado): se fuerza la secuencia manual de SPM (`CONSYS_PWR_ON_OFF_API_AVAILABLE
  = 0`) con bucles de ACK acotados. Resultado: los ACK primary/secondary
  responden (`ack=0x2`, `ack_s=0x2`), pero el bit 30 de `0x180/0x184` nunca se
  pone (`tries=1000`) y la proteccion AXI no se libera; `SPM_CTL=0x10d`,
  `RGU=0x9000`, **chip id sigue 0**. La secuencia manual no cuelga y no
  arregla el problema. Logs en `datos/2026-12-17-e44/`. Android con Magisk
  restaurado.
- E45 probada (boot sha `f0c3cc1f...ca63d` con DTB nuevo; rootfs sha
  `1fca4d22...da4f`; `wmt_drv.ko` vuelve a API=1 y el shim loguea
  `PWRAP_DCXO` y espera 500 us). Causa raiz encontrada en el port
  `mt6768-mainline/connsys`: al dominio `power-domain@MT6768_POWER_DOMAIN_CONN`
  le faltaban sus 3 relojes. Se anaden en el DTS `CLK_TOP_MD2_32K`,
  `CLK_TOP_MD2_26M` (topckgen) y `CLK_INFRA_PMIC_CONN` (infracfg_ao) con
  `clock-names = "conn", "conn1", "pmic"`. Resultado: `clk_summary` muestra
  `md2_26m`, `md2_32k` e `infra_pmic_conn` con `enable=1 prepare=1` bajo
  `power-domain@1`; `conn on`, `18002000.consys active`. `clk_buf_ctrl` deja
  `CW00=0x4e25` (PWRAP_DCXO=0x3, bit1 DCXO_CONN activo) y **el chip id pasa a
  leerse `0x10020501`** (el primer sondeo lee 0 y el polling siguiente ya da
  0x10020501). Con los relojes activos, el XO_WCN y los LDO no eran el
  bloqueo. Nuevo fallo: el envio del ROM patch por HIF-SDIO falla
  (`wmt_ctrl_ul_cmd` timeout -2, `cmd buf is occupied by (srh_rom_patch)`);
  ademas `hif_sdio_init: sdio_register_driver() fail, ret=-16`
  (`mtk_sdio_client` ya registrado, presente desde E40). No aparecen `wlan0`
  ni `hci0`. Logs en `datos/2026-12-17-e45/`. Android con Magisk 31.1
  restaurado (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso:
  revisar el fallo de registro SDIO (`mtk_sdio_client`) y la descarga del ROM
  patch.
- E46 probada (boot sha `f0c3cc1f...ca63d` igual a E45; rootfs sha
  `8bc3c6a2...3ac8f`; `wmt_drv.ko` 3839784 B y `penny-wmtd-init` 597920 B).
  Cambios: `penny-wmtd-init` llama `COMBO_IOCTL_MODULE_CLEANUP` antes de
  `DO_MODULE_INIT` y configura `WMT_IOCTL_SET_STP_MODE=0x23`; se porta
  `mainline_firmware.c` dentro de `wmt_drv.ko` con hooks en `wmt_ctrl.c`
  (search, patch_num, patch_info, rom_info, update_patch_version, get_patch) y
  `wmt_lib.c` (deinit). Resultado: `module_cleanup ret=0`, `do_module_init
  ret=0`, `set_stp_mode ret=0`; `hif_sdio_init` registra sin `-16` y
  `opfunc_hif_conf: WMT HIF info added`. El ROM patch se carga desde
  `/lib/firmware` (`soc1_0_ram_bt/wifi/mcu`), se descarga (`There is no need
  to download (1/2) type patch`, ROM patch OK) y el MCU patch se descarga
  (`patch dwn:0 frag(26, 728) ok`), seguido de `UTC_SYNC_CMD command OK!`.
  Nuevo fallo al encender Wi-Fi: `opfunc_wlan_probe(3461): not implemented yet
  hifType: 0x2, unspecified wifi_hif`, luego WARNING `proc_register` por
  entrada `/proc/efuse` duplicada en `procCreateFsEntry`/`wlanProbe`, y
  `WIFI_write: WMT turn on WIFI fail!` (`wlan0`/`wlan1` y `phy0` aparecen en
  sysfs, pero `operstate=down` y el write a `/dev/wmtWifi` da EIO). BT sigue
  sin `hci0`. Logs en `datos/2026-12-17-e46/`. Android con Magisk 31.1
  restaurado (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso:
  revisar `wifi_hif` en `opfunc_wlan_probe` (parece faltar seleccionar HIF
  AXI para Wi-Fi) y la creacion duplicada de `/proc/efuse`.
- E47 probada (boot sha `f0c3cc1f...ca63d` igual a E45; rootfs sha
  `28f32e90...9fa6f`; `wmt_drv.ko` 3840072 B y `wlan_drv_gen4m.ko` 8446744 B).
  Causa hallada: el kernel 7.4 usa la API nueva de procfs
  (`proc_read_buf`/`proc_write_buf`/`proc_seq_ops`); el driver Wi-Fi registraba
  `struct file_operations` antiguas con `proc_create`, y `efusedump_ops`
  activaba el WARN de `proc_register` y hacia fallar `wlanProbe`. Cambios: las
  12 entradas de `/proc/net/wlan` en `gl_proc.c` pasan a `struct proc_ops`
  (efusedump con `proc_seq_ops`, callbacks sobre buffer de kernel) y
  `opfunc_wlan_probe` acepta `WMT_HIF_BTIF` (control por BTIF, datos Wi-Fi por
  AXI). Resultado: `penny-wmtd-init rc=0`, `echo 1 > /dev/wmtWifi` devuelve
  rc=0 y dmesg muestra `wmt call wlan probe ok`; sin mensaje
  `unspecified wifi_hif` y sin WARNING de `proc_register`/`Unable to create
  /proc entry efuse`. El ROM patch, MCU patch y `mtk_wcn_soc_do_calibration`
  terminan OK; aparecen `wlan0`, `wlan1`, `p2p0`, `ap0` y `phy0` en sysfs
  (`operstate=down`, sin asociar). BT: `/dev/stpbt` abierto OK, `WMT turn on
  BT OK!`, `Now it's in MTK Bluetooth Mode` y `STP is ready!`, pero sigue sin
  aparecer `hci0` en `/sys/class/bluetooth`. Logs en
  `datos/2026-12-17-e47/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso: registrar
  el dispositivo Bluetooth HCI (`hci0`) y probar asociacion/escaneo Wi-Fi.
- E48 probada (boot sha `f0c3cc1f...ca63d` igual a E45; rootfs sha
  `a21ef7ac...8b6e33`; `mtk_stp_hci.ko` 107488 B). Causa de la ausencia de
  `hci0`: `bt_drv.ko` legacy solo registra el char device `/dev/stpbt` y no
  usa el core HCI. Cambios: se anade `bluetooth/mtk_stp_hci.c` y su `Kbuild`
  (modulo `mtk_stp_hci`, basado en el port de referencia, que registra un
  `hci_dev` y usa WMT/STP); se anaden a rootfs `ecc.ko`, `kpp.ko`,
  `ecdh_generic.ko`, `bluetooth.ko`, `rfkill.ko`, `mtk_stp_hci.ko` y
  `/etc/penny-hci-up` (helper estatico que hace `HCIDEVUP` sobre `hci0`);
  `cheip-conn.sh` carga crypto+bluetooth+`mtk_stp_hci` (ya no carga `bt_drv`)
  y prueba `hci0` antes de encender Wi-Fi. Resultado: `penny-wmtd-init rc=0`,
  cargan `rfkill`, `cfg80211`, `pennyos_shim`, `btif`, `wmt_drv`, `ecc`,
  `kpp`, `ecdh_generic`, `bluetooth`, `mtk_stp_hci`, `wmt_chrdev_wifi` y
  `wlan_drv_gen4m` OK; `/sys/class/bluetooth/hci0 ->
  ../../devices/virtual/bluetooth/hci0` aparece y persiste tras encender
  Wi-Fi; `wlan0/wlan1/p2p0/ap0/phy0` y `echo 1 > /dev/wmtWifi` rc=0 sin
  regresion. HCI no completa el init: `penny-hci-up: HCIDEVUP hci0 ret=-1
  errno=56 (Invalid request code)` y dmesg
  `Bluetooth: hci0: Opcode 0x0c77 failed: -56` (dos intentos): el
  controlador responde status 0x01 (Unknown Command) a
  `HCI_OP_READ_SYNC_TRAIN_PARAMS` (`0x0c77`) y `bt_to_errno` lo convierte en
  `EBADRQC=56`; por eso `hci0` no queda `UP` aunque este registrado. Logs en
  `datos/2026-12-17-e48/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso: corregir
  el init HCI para `0x0c77` (quitar `LMP_SYNC_TRAIN` de features o ignorar
  Unknown Command en `mtk_stp_hci`) y verificar `HCIDEVUP` rc=0.
- E49 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `e0a1c94c...890740`; `mtk_stp_hci.ko` 107696 B). Causa de `0x0c77`:
  el controlador anuncia `LMP_SYNC_TRAIN` (features pagina 2, bit 0x04) pero
  rechaza `HCI_OP_READ_SYNC_TRAIN_PARAMS` con Unknown Command. Cambio:
  `mtk_stp_hci_recv_event` limpia `LMP_SYNC_TRAIN` en la respuesta a
  `HCI_OP_READ_LOCAL_EXT_FEATURES` de la pagina 2 (ademas del parche previo
  de `commands[18] &= ~BIT(2)`). Resultado: cargan todos los modulos OK y
  el init HCI termina sin errores (no hay `Opcode 0x0c77 failed` en dmesg);
  `hci0` sube solo al registrarse (trabajo `hci_power_on` con `HCI_SETUP`),
  por eso `penny-hci-up` recibe `HCIDEVUP hci0 ret=-1 errno=114 (Operation
  already in progress)` y devuelve rc=2 (el ioctl falla porque el dispositivo
  ya esta `UP`). WiFi sigue OK (`wifi write rc=0`, `wlan0` tras 0s). Logs en
  `datos/2026-12-17-e49/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso: helper
  E50 que si `HCIDEVUP` devuelve `EALREADY` hace `HCIDEVDOWN` y repite
  `HCIDEVUP` para verificar rc=0.
- E50 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `d81e5c40...79beee6`; helper `penny-hci-up` estatico 597920 B). Cambio:
  `penny-hci-up` hace `HCIDEVUP`; si devuelve `EALREADY` (errno 114),
  ejecuta `HCIDEVDOWN` y repite `HCIDEVUP`. Resultado: cargan todos los
  modulos OK, `penny-hci-up: HCIDEVUP hci0 ret=-1 errno=114 (Operation
  already in progress)`, `HCIDEVDOWN hci0 ret=0 errno=0 (Success)`,
  `HCIDEVUP hci0 ret=0 errno=0 (Success)` y `penny-hci-up rc=0`;
  `hci0` sigue registrado y persistente tras encender Wi-Fi; dmesg sin
  `Opcode` ni errores de `hci0`; Wi-Fi OK (`wifi write rc=0`, `wlan0` tras
  0s). Logs en `datos/2026-12-17-e50/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E51 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `845f9ad9...a8af5`; `penny-bt-test` 597920 B). Cambio: helper HCI que lee
  BD_ADDR y version local, lanza Inquiry BR/EDR y escaneo LE pasivo tras
  `penny-hci-up`. Resultado: `penny-hci-up rc=0` se mantiene; el helper
  falla con `timeout esperando opcode 0x1009` (Read BD_ADDR) y rc=1. Causa:
  el socket HCI crudo tiene el filtro de eventos a cero, por lo que el kernel
  descarta todas las respuestas. Logs en `datos/2026-12-17-e51/`. Android
  con Magisk 31.1 restaurado (`sys.boot_completed=1`,
  `magisk=31.1:MAGISK:R`). Siguiente paso: E52 con `setsockopt(SOL_HCI,
  HCI_FILTER)` activando todos los eventos antes de enviar comandos.
- E52 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `7db9257f...15bacc`). Cambio: `penny-bt-test` activa `HCI_FILTER` con todos
  los tipos y eventos. Resultado: el helper HCI funciona y devuelve rc=0:
  `Read BD_ADDR status=0x00` (`bdaddr 00:00:46:76:63:01`), `Read Local
  Version status=0x00` (`hci_ver=0x0b lmp_ver=0x0b manufacturer=0x0046`),
  `Inquiry status=0x00` y `Inquiry Complete status=0x00 found=0`,
  `LE Set Scan Params status=0x00`, `LE Set Scan Enable status=0x00`,
  `LE Scan Disable status=0x00 found=0`; sin dispositivos cercanos
  detectados en la prueba. `penny-hci-up rc=0`, Wi-Fi OK (`wifi write rc=0`,
  `wlan0` tras 0s) y dmesg sin errores de `hci0`. Logs en
  `datos/2026-12-17-e52/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso: probar
  escaneo Wi-Fi real con `iw` en E53.
- E53 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `0d40dc64...78dbf9`). Cambio: se anaden a rootfs `iw` 6.17-r0 (Alpine
  aarch64) y `libnl3` 3.12.0-r0 (`libnl-3.so.200`,
  `libnl-genl-3.so.200`); `cheip-conn.sh` ejecuta `ip link set wlan0 up`,
  `iw dev wlan0 info` y `iw dev wlan0 scan` tras encender Wi-Fi. Resultado:
  `ip link set wlan0 up rc=0`, `iw dev wlan0 info rc=0`, `iw dev wlan0 scan
  rc=0` con 22 BSS encontrados (2.4/5 GHz); Bluetooth y `hci0` siguen OK
  (`penny-bt-test rc=0`, `penny-hci-up rc=0`); dmesg sin errores nuevos de
  Wi-Fi (solo avisos previos de `regulatory.db` y `WMT_STEP.cfg`). Logs en
  `datos/2026-12-17-e53/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`). Siguiente paso: probar
  asociacion Wi-Fi con `wpa_supplicant` (requiere credenciales de una red de
  prueba) o DHCP.
- E54 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `85502e5c...2e91c8`). Cambio: `/lib/firmware/FW_HX83102E_TXD.bin`
  (131072 B, sha256 `6e28b184...3a452e`) en el rootfs y log ampliado.
  Resultado: DRM OK (`card0-DSI-1` status connected y enabled, `fb0`
  virtual_size 1200,2000); el tactil NO carga: dmesg mantiene
  `himax_hx83102e spi2.0: Direct firmware load for FW_HX83102E_TXD.bin
  failed with error -2` a los 0.72 s. Causa: el driver es built-in y prueba
  antes de montar el rootfs; entre los dispositivos de entrada solo hay
  `event0` (teclas PMIC), no `event1`. Logs en `datos/2026-12-17-e54/`.
  Android con Magisk 31.1 restaurado (`sys.boot_completed=1`,
  `magisk=31.1:MAGISK:R`). Siguiente paso: E55 con `bind` manual de
  `spi2.0` al driver `himax_hx83102e` tras montar el rootfs.
- E55 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `f399307b...7360d8`). Cambio: `cheip-conn.sh` escribe `spi2.0` en
  `/sys/bus/spi/drivers/himax_hx83102e/bind` tras montar el rootfs.
  Resultado: `bind himax_hx83102e spi2.0 rc=0`; a los 22.0 s dmesg muestra
  `Product id: 83102e`, `Firmware loaded: 131072 bytes`, `FW reload OK`,
  `Firmware upload complete, sensing enabled` y `input: Himax HX83102E
  Touchscreen`; aparece `/dev/input/event1` (input1, `Handlers=event1`)
  ademas de `event0` de teclas PMIC. DRM sigue OK (`card0-DSI-1` connected
  y enabled, `fb0` 1200x2000). Logs en `datos/2026-12-17-e55/`. Android con
  Magisk 31.1 restaurado (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E56 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `570c12d7...abbe29`). Cambio: `cheip-conn.sh` registra backlight y `fb0`,
  fuerza brillo maximo si era 0 y ejecuta `penny-fb-test` (barras de colores
  en `/dev/fb0`). Resultado: backlight `sgm37604a` con
  `brightness=2048`, `max_brightness=4095`, `bl_power=0`; `fb0` estaba en
  `blank=4` y el script lo pone en `blank=0 rc=0`; `bpp=32`, `stride=4800`,
  `virtual_size=1200,2000`; `penny-fb-test: barras dibujadas rc=0`. Tactil
  sigue OK (`event1`). No hay confirmacion visual de que las barras se vean
  en el panel. Logs en `datos/2026-12-17-e56/`. Android con Magisk 31.1
  restaurado (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E57 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `5a3c8756...c741d83`). Cambio: se instala Cheip OS shell 0.6.42 aarch64
  (`cheip-shell-0.6.42-r0.apk`, 62.3 MB) en `/usr/bin/cheip-shell` con
  `gstreamer` 1.28.9-r1, `gst-plugins-base` 1.28.9-r0 y `orc` 0.4.42-r1;
  se borra `libLLVM.so.23.1` (169.5 MB); `/etc/inittab` lanza
  `start-cheip.sh` en lugar de Weston. Resultado: el shell arranca:
  `cheip-shell.log` muestra `backend=linuxkms-software scale=3.33333
  modes=1200x2000`, `Using Software renderer`, `Rendering at 1200x2000`,
  `cheip-shell: backend linuxkms-software, renderer CPU`, `fps: fixed 60
  (panel 60 Hz)`. `/dev/dri` solo tiene `card0` (sin renderD128). El usuario
  ve la pantalla negra o gris. Causa probable: el driver `sgm37604a` crea el
  backlight con brillo 2048 pero `backlight_device_register()` no llama a
  `update_status`; el script vio 2048 y no escribio el brillo, y `bl_power=0`
  no cambio nada, asi que HWEN (GPIO34) sigue bajo. Logs en
  `datos/2026-12-17-e57/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E58 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `1e794cf2...f29a035`). Cambio: `cheip-conn.sh` escribe el brillo actual
  (o `max_brightness` si es 0) en `/sys/class/backlight/*/brightness` para
  forzar `sgm37604a_update_status`. Resultado: `forzar update_status
  brightness=2048 rc=0`, `brightness tras forzar=2048 actual=2048`; el shell
  arranca igual que E57. El usuario confirma que la pantalla esta **negra sin
  luz de fondo** y que nunca se vieron las barras de color. Causa siguiente:
  el backlight no ilumina aunque el driver acepte el brillo; hay que revisar
  GPIO34/pinmux, reguladores, I2C real del SGM37604A/OCP2138 y estado DRM.
  Logs en `datos/2026-12-17-e58/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E59 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `5f7c60cf...d11b80`). Cambio: diagnostico de GPIO/pinmux/reguladores/DRM y
  `/etc/penny-i2c-test`. Resultado: GPIO33, 34, 35, 45 y 107 en `out hi`;
  `lcd-1v8` 1800 mV, `lcd-vpos` y `lcd-vneg` 6000 mV, enabled; pinctrl con los
  pines en funcion GPIO; CRTC activo, `plane-0` con fbcon 1200x2000 XR24 y
  DSI-1 conectado; el shell arranca. El usuario sigue viendo la pantalla negra
  sin luz. El helper I2C fallo con `Device or resource busy` porque usaba
  `I2C_SLAVE` y el driver ya tenia las direcciones 0x36/0x3e. Logs en
  `datos/2026-12-17-e59/`. Android con Magisk 31.1 restaurado
  (`sys.boot_completed=1`, `magisk=31.1:MAGISK:R`).
- E60 probada (boot sha `f0c3cc1f...ca63d`; rootfs sha
  `d7e083d9...bb11d9`). Cambio: `/etc/penny-i2c-test` con
  `I2C_SLAVE_FORCE` lee los registros del SGM37604A/OCP2138 y escribe
  `0x10=0x1f`, `0x11=0x05` (I2C-only), `0x1b=0x00`, `0x19=0xff`,
  `0x1a=0x0f` tras el arranque. Resultado: el tactil enlaza (`event1`),
  GPIO33/34/35/45/107 en `out hi`, `lcd-1v8` 1800 mV y `lcd-vpos/vneg`
  6000 mV, CRTC activo con `plane-0` fbcon 1200x2000 XR24 y DSI-1
  conectado; el shell arranca. El SGM37604A lee `0x00` en `0x10`, `0x11`,
  `0x19`, `0x1a`, `0x1b` y `0x1f` antes y despues de las escrituras, sin
  error de lectura ni de escritura. El OCP2138 responde (`0x01=0x14`,
  `0x03=0x33`; el puntero `0x00` da timeout). El usuario sigue viendo la
  pantalla negra sin luz de fondo. Como `0x10`/`0x11`/`0x19`/`0x1a` tienen
  PORV distinto de cero, esos ceros no parecen valores reales del chip.
  Causa siguiente: el driver espera solo 5 ms tras HWEN y el datasheet pide
  `tSTART-UP` de 10 ms; ademas conviene comprobar si la lectura por
  write+read, por `I2C_RDWR` con repeated-start o por `I2C_SMBUS` falla o
  devuelve un cero real.   Logs en `datos/2026-12-17-e60/`. Android con
  Magisk 31.1 restaurado (`sys.boot_completed=1`,
  `magisk=31.1:MAGISK:R`).
- E61 probada (boot sha `41afee19...69a1`; rootfs sha `9f2007b1...59b0e0`).
  Backup previo en `backups/realme Pad RMP2103/respaldos-e61/`
  (`boot-antes-e61.img` sha `287d56fd...9f6a`, igual a Magisk 31.1;
  `cache-antes-e61.img` sha `78a2a65c...a413`). Cambio: el driver
  `sgm37604a` espera 50 ms tras subir HWEN (el datasheet pide `tSTART-UP`
  de 10 ms; antes esperaba 5 ms). `/etc/penny-i2c-test` lee cada registro
  del SGM por write+read, por `I2C_RDWR` con repeated-start y por
  `I2C_SMBUS`, e imprime `OK value=0x..` o `FAIL errno=..`; compara con el
  PORV (`0x10=0x1f`, `0x11=0x65`, `0x19=0xff`, `0x1a=0xff`) antes y despues
  de escribir `0x10=0x1f`, `0x11=0x05`, `0x1b=0x00`, `0x19=0xff`,
  `0x1a=0x0f`. Resultado: los tres metodos de lectura del SGM37604A
  **no fallan**: devuelven `0x00` con `OK` en `0x10`, `0x11`, `0x19`,
  `0x1a`, `0x1b` y `0x1f`, antes y despues de las escrituras; las
  escrituras tambien dan `OK`. Esos ceros no coinciden con el PORV de
  `0x10`, `0x11`, `0x19` y `0x1a`. El OCP2138 sigue respondiendo
  (`0x01=0x14`, `0x03=0x33`; `0x00` da timeout). El shell arranca y el
  tactil enlaza (`event1`). Logs en `datos/2026-12-17-e61/`. Android con
  Magisk 31.1 restaurado (`sys.boot_completed=1`,
  `magisk=31.1:MAGISK:R`).
- E62 plan (sin flashear). Objetivo: explicar por que el SGM37604A hace ACK
  pero devuelve `0x00` en vez del PORV. Antes de flashear, el helper
  `/home/cheip/rootfs-prep/src/penny-i2c-test` ya esta corregido y
  recompilado: las lineas de registro usan el tag (`antes`/`despues`), ya no
  hay lineas duplicadas de `errno`, tiene modos `read <tag>` y `stock`, y ya
  esta inyectado en el rootfs de E62.
  Datos de fabrica ya localizados:
  - `stock/hx83.c` (`lcm_init`): primero hace reset del panel (alto 2 ms,
    bajo 5 ms, alto 100 ms), carga la tabla de init del panel (incluye
    `0x11` sleep-out + 150 ms y `0x29` display-on + 20 ms), y al final pone
    `GPIO_LCD_BL_EN` (GPIO34) a 1 y escribe de inmediato `sgm_write_i2c(0x10,
    0x1f)` y `sgm_write_i2c(0x11, 0x25)`. `lcm_suspend` pone GPIO34 a 0 antes
    del sleep. El cuerpo de `sgm_write_i2c` no esta en los ficheros stock
    descargados; hay que buscarlo en el codigo vendor si el protocolo importa.
    El datasheet pide HWEN alto para habilitar el chip y permitir
    escrituras I2C; VIN 3-24 V; `tSTART-UP` 10 ms; VIH minimo 1.4 V.
  - El valor stock `0x11=0x25` es PWM-only, ramp off, reservado `0101`; nuestro
    driver usa `0x05` (I2C-only). El DT stock usa
    `sgm37604a,hwen-gpio = <&pio 34 0>`, `sgm,efuse-config` de 13 bytes, y no
    declara ningun pinctrl para GPIO34 ni ningun regulador para VIN.
  - En E60/E61 el pin 34 sale `out hi`, pero el debugfs de pinctrl lo marca
    `MUX UNCLAIMED`; eso solo prueba el valor del controlador GPIO, no que el
    pad llegue al chip. La unica secuencia I2C actual es la nuestra: HWEN se
    sube cuando usuariospace escribe brillo, mucho despues del init del panel.
  Chequeos de E62 (solo diagnostico; no cambia la logica del driver):
  1. HWEN: guardar `/sys/kernel/debug/gpio` y `pinmux-pins`/`pinconf-pins` del
     pin 34. Leer los registros SGM con brillo 0 (el driver baja HWEN), esperar
     100 ms, luego pedir brillo maximo (el driver sube HWEN, espera 50 ms y
     escribe) y volver a leer. Si con HWEN bajo tambien hay ACK y `0x00`, el
     problema no es solo el nivel de HWEN (revisar mux/pad o que el chip no
     este realmente en ese pin). Si con HWEN bajo no hay ACK y con HWEN alto
     sigue `0x00`, HWEN llega al chip y hay que mirar VIN/init/lectura.
  2. Alimentacion: listar estado y microvoltios de todos los reguladores,
     voltaje de bateria/VSYS y railes de 3 V o mas (`vcn33`, `vemc`, `vusb`,
     etc.). Comprobar que VIN del SGM esta encendido y entre 3 V y 24 V; el DT
     stock no dice que riel lo alimenta, asi que hay que identificarlo en la
     placa o en el codigo vendor. Si VIN falta o esta por debajo de 3 V, el
     siguiente experimento anade el `vin-supply` o enable correcto.
  3. Secuencia stock: con HWEN alto, escribir `0x10=0x1f` y `0x11=0x25` y leer
     todos los registros con el helper corregido. Comparar con `0x11=0x05`;
     decidir si el chip necesita la secuencia stock (incluido el orden despues
     del init del panel) o si sigue devolviendo `0x00`.
  Siguientes pasos segun E62: si falla HWEN/pinmux, E63 anade pinctrl correcto
  para GPIO34 y lo sube antes del init del panel; si falla VIN, E63 enciende
  el riel correcto; si HWEN y VIN estan bien y la secuencia stock sigue dando
  `0x00`, E64 prueba reset por software (`0x01=1`), velocidad/lectura I2C y el
  rango de registros legibles.
  Estado E62 (probada): boot `boot-rmp2103-e62.img`
  (sha `41afee1920d643b5942dc97afe6702ad4f49a97535dd7775854a381c683069a1`,
  copia del boot E61 con espera de 50 ms); rootfs
  `/home/cheip/rootfs-prep/rootfs.img` sha
  `449dd9e4ff25e8c30c82c77de6fdcf6f6e8c7618864bbd9bd26593c75ac952ac`, con
  `/etc/penny-i2c-test` nuevo (sha
  `ffab01345dd2b6cc6c179d9bb3fa6f3b0cc2255840a6fbc9942a76cd48e95c7e`, BuildID
  `a3ed05f8b2b1bcccb35e3c1699339efefbcb2a5c`; las lecturas SGM/OCP solo se
  ejecutan tras abrir `/dev/i2c-7` y el fd se cierra en una sola salida).
  Backup previo en `backups/realme Pad RMP2103/respaldos-e62/`:
  `boot-antes-e62.img` sha
  `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a` (igual
  a Magisk 31.1) y `cache-antes-e62.img` sha
  `3ce32d0341afd04cbd43e6c016fb6526718442680531f3650f036094c85ee6e2`.
  Resultado (logs en `datos/2026-12-17-e62/`):
  - HWEN: con brillo 0 el pin 34 pasa a `out lo` (`pinconf` nivel 0) y con
    brillo maximo vuelve a `out hi` (nivel 1). El SGM37604A responde ACK y
    devuelve `0x00` en `0x10`, `0x11`, `0x19`, `0x1a`, `0x1b` y `0x1f` con
    los tres metodos **tanto con HWEN bajo como con HWEN alto**. El OCP2138
    (`0x01=0x14`, `0x03=0x33`; `0x00` timeout) responde igual en los dos
    estados. Con HWEN bajo el SGM deberia no responder: el pin 34 no parece
    llegar al chip (mux/pad o el chip no esta en esa linea), o el chip no
    tiene alimentacion. El debugfs de pinctrl sigue marcando el pin 34 como
    `MUX UNCLAIMED` aunque el pinconf muestra salida y nivel.
  - Alimentacion: `regulator_summary` y el estado sysfs muestran
    `lcd-1v8=1800mV`, `lcd-vpos=6000mV`, `lcd-vneg=6000mV`, `vio28=2800mV`,
    `vemc=3300mV`, `vcn33=3300mV`, `vcn18=1800mV`, `vbif28=2800mV`,
    `vs1=2000mV`, `vusb=3070mV`, `vxo22=2200mV`, `vaux18=1800mV`, `vs2=1350mV`
    enabled; `vibr`, `vmch` y `vmc` disabled. No hay un riel de 3-24 V
    dedicado identificado para VIN del SGM. `power_supply` no muestra nada
    (el gauge `mt6358-gauge` sigue en prueba diferida). dmesg solo da
    `OF: /mtk-lk-sink/i2c7/sgm_bl@36: could not get #gpio-cells for
    /mtk-lk-sink/pio` (DT de lk, no del driver nuevo).
  - Secuencia stock (`0x10=0x1f`, `0x11=0x25`): escrituras OK y lecturas
    iguales, todo `0x00` en los tres metodos. La comparacion I2C-only
    (`0x11=0x05`) da lo mismo. La secuencia stock no cambia la lectura.
  - El shell arranca y dibuja barras (`cheip-shell.log` con
    `backend linuxkms-software`, `fb0` 1200x2000 XR24, `penny-fb-test rc=0`),
    pero no hay confirmacion visual de la pantalla.
  - Android con Magisk 31.1 restaurado tras E62 por fastboot: adb responde,
    Android 11, RMP2103, `sys.boot_completed=1`, `magisk=31.1:MAGISK:R`
    (31100) y `uid=0` contexto `u:r:magisk:s0`.
  Siguiente paso: comprobar por que el GPIO34 no llega al SGM (pinctrl/
  pad propio para el pin 34, o donde esta conectado de verdad) y buscar el
  riel VIN del SGM; si no, probar reset por software (`0x01=1`) y un barrido
  de direcciones/registros I2C.
- E63 preparada (sin flashear; falta permiso del usuario). Objetivo: averiguar
  por que el pin 34 no llega al SGM37604A y buscar el riel VIN del SGM.
  Hallazgos antes de disenar E63:
  - Nuestro DTS (`cheip-os/devices/realme-rmp2103/mt6768-realme-rmp2103.dts`):
    `sgm_backlight: backlight@36` solo tiene
    `enable-gpios = <&pio 34 GPIO_ACTIVE_HIGH>`; no hay `pinctrl-names` ni
    grupo de pines para GPIO33/34/35. En mainline `pinctrl-paris.c` el
    gpiochip usa `gpiochip_generic_request`, y `mtk_pinmux_gpio_request_enable`
    pone el modo a `gpio_m` al pedir el GPIO. `MUX UNCLAIMED` en
    `pinmux-pins` solo dice que ningun mapa pinctrl reclama el pin; no prueba
    el modo real del pad. En E62 `pinconf-pins` del pin 34 dio bias pull down
    (1), input enabled, drive 2 mA y nivel 0/1 segun brillo.
  - DTS stock (`realme Pad RMP2103/dts/fabrica.dts`, fragment@6 y
    `dtb-rmp2103.dts`): `sgm_bl@36` con `mediatek,sgm_bl`,
    `sgm37604a,hwen-gpio = <&pio 34 0>` y sin `pinctrl` ni `vin-supply` ni
    regulador. Los nodos `panel@1`/`panel@2` usan
    `gpio_lcd_bl_en = <&pio 34 0>` (activo alto). `stock/dts/oppo8786_21697.dts`
    y `cust.dtsi`: `sgm_bl` igual, sin pinctrl ni supply; en
    `cust.dtsi` la tabla `gpio_init_default` tiene `<34 0 0 0 1 0 0>` (modo 0 =
    GPIO, sin pull, input enable, salida baja por defecto). `stock/hx83.c`
    (`lcm_init`) pone `GPIO_LCD_BL_EN` (34) a 1 al final, despues del init del
    panel, y escribe de inmediato `0x10=0x1f`, `0x11=0x25`; no toca ningun
    regulador para el SGM. `lcm_bias_regulator_init` solo enciende GPIO107
    (1v8), GPIO33 (bias ENP) y GPIO35 (bias ENN).
  - Fuentes stock para el riel VIN: el arbol stock no trae driver `sgm_bl`
    (solo `sgm41510` de carga en `tree.json`); no hay `vin-supply` en DTS ni
    codigo que encienda un riel del SGM. Lectura de solo lectura en Android
    stock ahora mismo (sin flashear): `sgm_bl` enlaza en
    `/i2c7@11004000/sgm_bl@36`, `actual_brightness=2047`, `max_brightness=2047`,
    o sea que en stock el panel y el SGM funcionan. Reguladores enabled en
    Android: `va09`, `va12`, `vaud28`, `vaux18`, `vbif28=2800mV`, `vcore`,
    `vdram1`, `vdram2`, `vemc=3000000`, `vio18`, `vio28=2800mV`, `vmodem`,
    `vproc11/12`, `vs1=2000000`, `vs2`, `vsram_*`, `vusb=3000000`, `vxo22`.
    No hay riel dedicado de retroiluminacion; son los mismos railes que en E62
    (vcn18/vcn33/lcd-1v8 salen extra por el panel en E62). El VIN del SGM debe
    ser un riel siempre activo (VBAT/VSYS o riel compartido) y no un regulador
    que falte encender en nuestro kernel. No se puede saber cual es solo con
    las fuentes; hace falta medir en la placa o ver la esquema si existe.
  - Conclusion: como Android stock enciende la retroiluminacion con el mismo
    pin 34 y los mismos railes, el hardware del pin 34 y el VIN funcionan en
    stock; la diferencia esta en como nuestro kernel configura el pad/pinctrl
    del pin 34 o en la secuencia I2C. No anadir riel aun sin fuente o medida.
  Cambio unico de E63 (cuando el usuario de permiso):
  1. Anadir al DTS un estado pinctrl para GPIO34, por ejemplo
     `sgm_hwen_pins: sgm-hwen-pins { pins { pinmux =
     <PINMUX_GPIO34__FUNC_GPIO34>; bias-disable; drive-strength = <4>; } }`,
     y en `sgm_backlight` `pinctrl-names = "default"; pinctrl-0 =
     <&sgm_hwen_pins>;`. No fijar nivel en el pinctrl; el driver sigue
     controlando el nivel con `enable-gpios`. No cambiar el driver ni la
     secuencia de init. Con esto el pinctrl reclama el pin 34, fuerza modo
     GPIO, quita el pull-down y sube drive a 4 mA.
  2. Diagnostico (solo logs, mismo rootfs con helper): guardar
     `pinmux-pins` y `pinconf-pins` del pin 34 al arrancar, con brillo 0 y con
     brillo maximo; comprobar que `pinmux-pins` ya no dice `MUX UNCLAIMED` y
     que el pad queda en nivel 0/1; leer SGM/OCP con HWEN bajo y alto y
     registrar la lista de reguladores enabled. Si el pin 34 no aparece
     reclamado por `sgm-hwen-pins`, el pinctrl no se aplico.
  3. Resultado esperado: si el fallo era mux/pull del pin 34, con HWEN bajo
     el SGM debe dejar de hacer ACK y con HWEN alto debe dar PORV o aceptar
     escrituras/lecturas (`0x10`, `0x11`, etc.). Si sigue ACK+`0x00` con HWEN
     bajo y alto, el pinctrl no era la causa: E64 miraria protocolo/lectura
     I2C del SGM, reset por software, otro pin o medida de voltaje en pin 34.
     Si con HWEN alto tampoco hay ACK, revisar que el cambio de pinctrl no
     rompio el pad.
  4. Antes de flashear: backup de `boot` y `cache`, verificar hashes de boot y
     rootfs, y despues restaurar Android con Magisk y verificar
     `sys.boot_completed=1` y `magisk=31.1:MAGISK:R`.
  Estado E63 (probada):
  - DTS `mt6768-realme-rmp2103.dts`: anadido `sgm_hwen_pins: sgm-hwen-pins`
    en `&pio` con `PINMUX_GPIO34__FUNC_GPIO34`, `bias-disable`,
    `drive-strength = <4>`, y en `sgm_backlight` `pinctrl-names =
    "default"`, `pinctrl-0 = <&sgm_hwen_pins>`. `compile-dts.sh`: TODO BIEN,
    sin avisos. DTB `~/work/dtb-e63.dtb` 62128 B, sha
    `457c909dc43ff1c4bea3ee663267c190a064222cb79393b96f1dcd81dc59258b`;
    contiene `sgm-hwen-pins` y `backlight@36` con `pinctrl-names=default`.
  - Boot `~/work/boot-rmp2103-e63.img` 17682432 B, sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`;
    reempaquetado con el mismo kernel de E61 (`kernel-e61.gz` sha
    `aba347ef...94249`, Image sha `fd221332...38fb8`), mismo ramdisk
    (`ramdisk.cpio.gz` sha `db9ee568...460d`) y DTB nuevo; cabecera v2, mismo
    cmdline, `dtb` dentro coincide con `dtb-e63.dtb`.
  - Rootfs `~/rootfs-prep/rootfs.img` sha
    `6e05b55a4c50badb46ed5c650813a656b87b3e927da2722c2ed22f635b0b192f`
    (backup del rootfs E62 en `rootfs.img.bak-e62`). `cheip-conn.sh` nuevo
    sha `43c7799dc07962ff1934ff5515c96b321d338693e8af114b208054875baccb5c`,
    inyectado y verificado leyendolo del rootfs: diagnostico E63 con pinmux y
    pinconf de pin 34 con brillo 0/max, gpio 33/34/35/45/107, lecturas SGM/OCP
    con HWEN bajo/alto, comparacion I2C-only, secuencia stock, resumen de
    reguladores enabled, regulator_summary y power_supply. El helper
    `/etc/penny-i2c-test` no cambia respecto a E62.
  - Backup Android antes de E63 en `backups/realme Pad RMP2103/respaldos-e63/`:
    `boot-antes-e63.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (igual a Magisk 31.1) y `cache-antes-e63.img` sha
    `c0c3993d03074f0edf75269fe3c704cd59bc3e027a3d93ca7f726f90b2bc2105`;
    hashes en `hashes-backup-e63.txt`.
  - Flasheada con permiso del usuario tras confirmar backups y hashes; boot y
    rootfs verificados por sha256 leidos de la tablet antes de reiniciar.
  - Resultado E63 (`datos/2026-12-17-e63/cheip-conn.log`, `dmesg.log`,
    `cheip-shell.log`):
    - Pin 34 reclamado por el pinctrl del SGM: `pin 34 (GPIO34): 7-0036
      pinctrl_paris:546 function func0 group GPIO34` (antes `MUX UNCLAIMED`).
      `pinconf` con brillo 0: `input bias disabled, output drive strength
      (4 mA), input enabled, pin output (0 level)`; con brillo 4095: mismo
      pinconf salvo `pin output (1 level)`. GPIO34 sale `out lo`/`out hi`.
    - SGM37604A sigue ACK en 0x36 y devuelve `0x00` en todos los registros
      (`0x10`, `0x11`, `0x19`, `0x1a`, `0x1b`, `0x1f`) con HWEN bajo y alto,
      con la secuencia I2C-only (`0x11=0x05`) y con la stock (`0x10=0x1f`,
      `0x11=0x25`). El pin 34 sale bajo pero el SGM sigue respondiendo igual.
    - OCP2138 responde normal: `0x01=0x14`, `0x03=0x33`; `0x00` da timeout
      (igual que E62).
    - Reguladores enabled: `lcd-1v8=1800000`, `lcd-vpos/lcd-vneg=6000000`,
      `vio28=2800000`, `vbif28=2800000`, `vs1=2000000`, `vemc=3300000`,
      `vcn33=3300000`, etc.; mismos railes compartidos que en stock y E62.
    - `dmesg` mantiene el aviso `OF: /mtk-lk-sink/i2c7/sgm_bl@36: could not
      get #gpio-cells for /mtk-lk-sink/pio`, pero el pin 34 si queda atado al
      pinctrl del SGM.
    - Conclusion: el pinctrl del pin 34 ya no es la causa. El pad cambia de
      nivel y el SGM lo ignora (ACK + `0x00` aun con HWEN bajo). E64 debe
      mirar alimentacion/VIN del SGM, reset por software, medir pin 34 y VIN,
      o comprobar si 0x36 es otro dispositivo / problema de protocolo I2C.
  - Android y Magisk restaurados por fastboot tras E63: Android 11, modelo
    RMP2103, `sys.boot_completed=1`, `magisk=31.1:MAGISK:R`, `uid=0` con
    contexto `u:r:magisk:s0`. Logs E63 copiados a `datos/2026-12-17-e63/`.

- E64 preparada (sin flashear; falta permiso del usuario).
  Objetivo: explicar por que el SGM37604A hace ACK en `0x36` y devuelve
  `0x00` en todos los registros, incluso con HWEN bajo. Sin cambio funcional
  de driver ni DTS: mismo kernel/DTB de E63 (boot sin cambios) y solo un
  rootfs de diagnostico nuevo en cache. Un solo cambio por arranque.
  1. **VIN y rieles (solo lectura en software):** volcar todos los
     reguladores (`state`, `microvolts`, uso), `power_supply` y estado del PMIC;
     comparar con la lista stock (incluido `va09`, que no aparece con ese
     nombre en mainline). Confirmar que todos los candidatos compartidos
     (`vio18`, `vio28`, `vs1`, `vs2`, `vemc`, `vcn33`, `vusb`, `lcd-1v8` y
     `lcd-vpos/vneg`) estan activos. El DT no tiene `vin-supply` para el SGM y
     el kernel no puede medir voltaje en el pin VIN. Si el usuario puede
     medir con multimetro: VIN del SGM a GND debe dar 3-24 V, y HWEN pin 34
     debe dar 0 V con brillo 0 y mas de 1.4 V con brillo maximo. Sin esa
     medida, E64 solo puede descartar un riel faltante en el software.
  2. **Reset por software y secuencia HWEN:** con brillo maximo (HWEN alto),
     esperar 100 ms y leer primero sin escribir: los valores PORV esperados
     son `0x10=0x1f`, `0x11=0x65`, `0x19=0xff`, `0x1a=0xff`, `0x1b=0x00`,
     `0x1f=0x00`. Escribir `0x01=0x01` (SOFT_RST), esperar 20 ms, leer `0x01`
     (debe volver a `0x00`) y los PORV. Despues escribir `0x10=0x1f`,
     `0x11=0x05`, `0x1b=0x00`, `0x19=0xff`, `0x1a=0x0f`, esperar 200 ms y
     leer de vuelta: deben aparecer los valores escritos. Repetir con un pulso
     HWEN bajo (brillo 0, 100 ms) y alto (brillo 4095, 100 ms) leyendo PORV
     antes de escribir. El datasheet dice que con HWEN bajo el SGM no atiende
     I2C; por eso el reset se prueba solo con HWEN alto.
  3. **Direccion I2C y protocolo:** ampliar `penny-i2c-test` con modos `scan`,
     `reset` y `protocol`. Escanear i2c7 con SMBus quick (sin escribir datos)
     de `0x08` a `0x77` con HWEN bajo y alto; registrar que direcciones hacen
     ACK (esperados: `0x36` SGM, `0x37` WT6670F, `0x3e` OCP). Si `0x36` sigue
     haciendo ACK con HWEN bajo, o hay otro dispositivo en `0x36`, la
     direccion/ACK no prueba que sea el SGM. Probar `0x36` con escritura+lectura
     separada, lectura combinada con repeated start, SMBus y quick; usar OCP
     `0x3e` como control del bus. Registrar tambien la frecuencia de i2c7, el
     binding del driver y que `/dev/i2c-7` sea `11004000.i2c`.
  4. **Lectura del resultado:**
     - Si aparecen PORV, el soft reset restaura PORV y las escrituras se leen
       de vuelta: el chip vive y el problema esta en la secuencia de encendido
       o en el panel; E65 corregiria el driver.
     - Si las escrituras dicen OK pero todo sigue `0x00` y no hay PORV: algo
       impide que el chip funcione (VIN, reset o pin HWEN); pasar a medida
       electrica de VIN y pin 34.
     - Si no hay ACK con HWEN alto: revisar bus, VIN y que HWEN llegue al pin.
     - Si `0x36` hace ACK con HWEN bajo y alto y siempre da `0x00`: buscar otro
       dispositivo en `0x36`, o medir VIN/HWEN y el bus con osciloscopio.
  5. **Cierre:** tras el arranque de E64, restaurar Android con Magisk por
     fastboot, verificar `sys.boot_completed=1` y `magisk=31.1:MAGISK:R`, y
     copiar logs de cache a `datos/2026-12-19-e64/`. Antes de flashear: backup
     nuevo de `boot` y `cache` y hashes; el boot de E64 debe ser identico al de
     E63. No flashear hasta que el usuario de permiso.
  Estado E64 (preparada, sin flashear):
  - Backup Android en `backups/realme Pad RMP2103/respaldos-e64/`:
    `boot-antes-e64.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (igual a Magisk 31.1), `cache-antes-e64.img` sha
    `5afb222891bd561a48f1b669159dea0ab20b7773367d8b39eb24a502e1b3146a`;
    hashes en `hashes-backup-e64.txt`.
  - Helper `penny-i2c-test` nuevo (sha
    `32375363870213d3fd94bebf50bea42c1ce6118928d0139c7326227c75801233`,
    aarch64 estatico, 597920 B): modos `scan` (SMBus quick de 0x08 a 0x77),
    `protocol` (quick write/read, sep, rdwr, smbus y control OCP 0x3e) y
    `reset` (SOFT_RST 0x01=0x01, lectura de 0x01 y PORV, escritura completa y
    lectura de vuelta).
  - `cheip-conn.sh` nuevo (sha
    `81d4202aaa13937312ac0e850a788be2debb028795c636952146181acd6ddc84`,
    13418 B): ademas de los reguladores, power_supply, gpio y pinctrl ya
    existentes, registra info de i2c7, scan/protocolo/lectura con HWEN bajo y
    alto, reset por software con HWEN alto y dmesg final. Ambos inyectados en
    rootfs con debugfs, modo 0755, y verificados leyendolos de vuelta (sha
    igual). `e2fsck -fy`: sin errores.
  - Rootfs `rootfs.img` sha
    `4a907ad472dfd49a5f5a09beef4c42607d4e771f6f429c393f98abf415a453ec`
    (backup del rootfs E63 en `rootfs.img.bak-e63` sha
    `6e05b55a4c50badb46ed5c650813a656b87b3e927da2722c2ed22f635b0b192f`).
  - Boot `work-e64/boot-rmp2103-e64.img` 17682432 B, sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot de E63: mismo kernel, ramdisk y DTB, sin cambio
    funcional en boot. Imagenes y hashes en `work-e64/hashes-e64.txt`.
    - Flasheada con permiso del usuario; boot y rootfs verificados por sha256
    leidos de la tablet. Logs en `datos/2026-12-19-e64/cheip-conn.log`,
    `dmesg.log` y `cheip-shell.log`.
  - Resultado E64:
    - **VIN/reguladores:** mismos railes activos que E62/E63 y stock:
      `lcd-1v8=1800000`, `vio18=1800000`, `vio28=2800000`, `vs1=2000000`,
      `vs2=1350000`, `vemc=3300000`, `vcn33=3300000`, `vusb=3070000`,
      `lcd-vpos/lcd-vneg=6000000`, `vaux18`, `vxo22`, `vcn18`, `va12`.
      Siguen discapacitados los railes de camara, microSD, SIM, etc. El DT
      del SGM no tiene `vin-supply` y el kernel no puede medir el voltaje del
      pin VIN. `power_supply` aparece vacio en mainline. Stock tenia `va09`
      activo y mainline no lo muestra con ese nombre (`vcamd` esta desactivado
      a 1.2 V); ese riel no cumple el minimo de 3 V de VIN. Falta medir VIN y
      pin 34 con multimetro para confirmar alimentacion y nivel de HWEN.
    - **Reset por software:** `0x01=0x01` se escribe OK; `0x01` se lee
      `0x00`; los PORV de `0x10`, `0x11`, `0x19`, `0x1a` siguen en `0x00`
      (no aparece `0x1f`, `0x65`, `0xff`). Despues de la escritura completa
      (`0x10=0x1f`, `0x11=0x05`, `0x1b=0x00`, `0x19=0xff`, `0x1a=0x0f`) las
      lecturas siguen todas en `0x00` con sep, rdwr y smbus. El chip no
      restaura PORV ni guarda lo escrito.
    - **I2C direccion/protocolo:** el scan no sirve: el adaptador mt65xx
      rechaza SMBus quick con `errno=95` (Operation not supported), por eso
      `ACK_count=0` no significa que no haya dispositivos. `quick_read` de
      `0x36` si responde `0x00`; despues de el, la lectura de control OCP
      `0x3e` reg 0x01 da timeout, pero las lecturas siguientes de OCP vuelven
      a dar `0x01=0x14` y `0x03=0x33`. El binding es correcto: `7-0036` es
      `sgm37604a` en `11004000.i2c` (`i2c-7`).
    - Con HWEN bajo y alto el SGM sigue ACK y todo `0x00`; no hay evidencia de
      que el pin 34 o el binding del driver sean el problema.
    - Conclusion: el SGM no responde como chip vivo. Las causas probables son
      VIN ausente/pin HWEN sin llegar al chip, o que `0x36` no sea el SGM.
      E65 debe: (1) escanear i2c7 con `I2C_SMBUS_BYTE`/read-byte (no quick),
      con reintento de control OCP antes/despues; (2) medir con multimetro VIN
      y pin 34 en HWEN bajo/alto; (3) si no hay VIN, buscar el riel o switch
      que lo alimenta.
  - Android y Magisk restaurados por fastboot tras E64: Android 11, modelo
    RMP2103, `sys.boot_completed=1` (tardo 186 s), `magisk=31.1:MAGISK:R`,
    `uid=0` con contexto `u:r:magisk:s0`.

### E65 (plan): scan I2C con read-byte y reintentos de OCP
- Objetivo unico: arreglar el diagnostico del scan de i2c7 y del control OCP.
  No cambia el boot (mismo boot E63/E64), no agrega escrituras al SGM y no
  cambia el driver.
- Helper `work-e65/penny-i2c-test.c`:
  1. Sustituir `smbus_quick` en `do_scan` por `I2C_SMBUS_READ` de
     `I2C_SMBUS_BYTE` (`smbus_recv_byte`) de 0x08 a 0x77. Contar ACK cuando
     `rc==0`; imprimir el errno de los fallos (ENXIO/EREMOTEIO = sin ACK,
     ETIMEDOUT = timeout, EOPNOTSUPP = metodo no soportado) y el valor leido.
     No usar quick write/read en el scan.
  2. Agregar `read_sep_retry(addr, reg, val, tries=3)`: hasta 3 intentos con
     pausa de 20 ms, e imprimir cada intento con rc y errno. Usarlo para
     leer OCP `0x3e` reg `0x01` antes del scan, despues del scan, antes y
     despues de las lecturas SGM y al final. Si el scan deja el bus colgado,
     los reintentos deben mostrar si OCP se recupera.
  3. Quitar `quick_write` y `quick_read` de `protocol`; dejar solo sep, rdwr y
     smbus, y usar el mismo helper con reintentos.
  4. Mantener el reset fuera de E65 (E64 ya demostro que no hay PORV); E65 es
     de solo lectura del SGM. El script `cheip-conn.sh` conserva HWEN bajo
     (brillo 0) y alto (4095), scan, protocolo y lecturas con etiquetas
     nuevas; si el scan tarda demasiado, usar 10 ms entre direcciones y
     timeout de 60 s para el bloque completo.
- Medidas electricas con multimetro (DC, rango 20 V; punta negra a GND en
  una parte metalica o el contacto de masa del conector):
  1. **VIN:** punta roja en el pin VIN del SGM37604A o en el capacitor de
     desacople mas cercano, en el lado que no es GND. Medir con pantalla y
     brillo minimo y luego con brillo maximo. Esperado: 3.0 a 5.0 V estable
     en ambas medidas (el minimo del chip es 3.0 V; el riel de la tablet no
     debe superar el maximo del chip, 24 V). Si da 0 V o menos de 3.0 V, VIN
     no llega al chip. Si da 3.0 a 5.0 V, la alimentacion esta bien.
  2. **GPIO34 (HWEN):** punta roja en el pin 34 o en su pad de prueba en la
     placa; punta negra a GND. Medir con brillo 0 y luego con brillo 4095.
     Esperado: 0.0 a 0.4 V con brillo 0 y 1.6 a 2.0 V con brillo 4095 (nivel
     alto de 1.8 V). Si no cambia, el pin no llega al chip. Si se puede, con
     la tablet apagada medir continuidad entre el pad del GPIO34 y el pin
     HWEN del chip; debe haber continuidad (menos de 1 ohm).
  3. **OCP 0x3e:** si el multimetro no alcanza el chip, no forzar puntas en
     pines finos; medir en un componente accesible (capacitor o resistencia)
     y confirmar contra el esquema.
- Lectura del resultado:
  - Scan con read-byte debe listar 0x36, 0x37 (WT6670F) y 0x3e (OCP) si los
    tres responden. Si 0x36 sigue ACK con HWEN bajo, comparar con la lista; si
    solo responde 0x3e, el SGM no vive (VIN/HWEN/muerto).
  - OCP 0x01 debe leerse en cada punto con 3 intentos; si un intento da
    timeout pero el siguiente da 0x14, el timeout es del bus y no del OCP.
  - Si VIN < 3.0 V, buscar el switch o riel que alimenta VIN.
  - Si VIN >= 3.0 V y GPIO34 cambia 0 -> 1.8 V, pero SGM sigue en 0x00 sin
    PORV, revisar si hay otro dispositivo en 0x36 o si el SGM esta dañado.
- Cierre: backup de boot/cache antes de flashear, flash de rootfs a cache y
  boot a boot solo con permiso, restaurar Android con Magisk, verificar
  `sys.boot_completed=1` y `magisk=31.1:MAGISK:R`, y copiar logs a
  `datos/2026-12-19-e65/`.
  Estado E65 (preparada, sin flashear):
  - Backup Android nuevo en `backups/realme Pad RMP2103/respaldos-e65/`:
    `boot-antes-e65.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (igual a Magisk 31.1), `cache-antes-e65.img` sha
    `460892463bb1e37a45eac773c994f8cb110992ea04ab9352326b691131cdc89a`;
    hashes en `hashes-backup-e65.txt`.
  - Helper `work-e65/penny-i2c-test.c` compilado estatico aarch64:
    `4ecbe9d8f444a23aaa0d0b9e975b46dfdbd7d26710d2e084468f20508cb63ffb`.
    `scan` usa `I2C_SMBUS_READ` de `I2C_SMBUS_BYTE` de 0x08 a 0x77, sin
    quick, con contadores de ACK, no ACK, timeout, no soportado y otro.
    `ocp` lee `0x3e` reg 0x01 con 3 intentos y pausa de 20 ms; `protocol`
    usa solo sep, rdwr y smbus; `read` lee los registros del SGM. No tiene
    reset ni escrituras al SGM.
  - Script `work-e65/cheip-conn-e65.sh` sha
    `0cb86101e475aa0bfc58976f69495a10318143f0dabe60b3e83a5eca1475ca59`,
    313 lineas, `sh -n` OK. Prueba HWEN bajo y alto con OCP antes del scan,
    despues del scan, despues de las lecturas SGM, despues del protocolo y al
    final; scan con limite de 60 s. Sin bloqueo de reset.
  - Inyectados en rootfs con debugfs, modo 0755, verificados por read-back
    (`cmp` y sha256 iguales); `e2fsck -fy` rc=0 sin errores. Registros en
    `rootfs-prep/e65-debugfs.cmds`, `e65-debugfs.log`, `e65-e2fsck.log`.
  - Rootfs `work-e65/rootfs.img` sha
    `51ee258167754174de9d467e8d554ddd89bee315ae7b1a1db3129ad7d5886e53`
    (backup del rootfs E64 en `rootfs.img.bak-e64` sha
    `4a907ad472dfd49a5f5a09beef4c42607d4e771f6f429c393f98abf415a453ec`).
  - Boot `work-e65/boot-rmp2103-e65.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E64/E63: sin cambio funcional en boot.
    Hashes en `work-e65/hashes-e65.txt`.
  - Flasheada con permiso del usuario por fastboot: boot y cache dieron
    `OKAY`. Logs E65 en `datos/2026-12-19-e65/cheip-conn.log`,
    `dmesg.log` y `cheip-shell.log` (extraidos de `work-e65/cache-e65.img`
    con debugfs). El log tiene dos arranques seguidos de E65: el primer
    intento de restaurar Android fallo por una ruta erronea del boot de
    Magisk y la tablet volvio a arrancar en Alpine; el segundo intento si
    restauro Android.
  - Resultado E65:
    - **Scan con read-byte no sirve en este adaptador:** `I2C_SMBUS_READ`
      de `I2C_SMBUS_BYTE` de 0x08 a 0x77 da `ACK` y valor `0x00` en
      **todas** las 112 direcciones (112 ACK, 0 no-ACK, 0 timeout, 0 no
      soportado) con HWEN bajo y alto, y en los dos arranques. No es un
      scan valido: todas las direcciones no pueden existir en el bus. O el
      adaptador mt65xx devuelve exito sin comprobar ACK en recv-byte, o la
      linea SDA esta retenida en bajo. Por eso el ACK de `0x36` de E60-E64
      tampoco prueba que haya un chip en esa direccion.
    - **OCP 0x3e como control con reintentos:** antes de cualquier acceso a
      0x36, OCP responde al primer intento (`0x01=0x14`, `0x03=0x33`).
      Despues del scan, de las lecturas SGM o del protocolo, el primer
      intento de OCP da `errno=110` (timeout) y el segundo intento (20 ms
      despues) vuelve a dar `0x01=0x14` y `0x03=0x33`. Pasa igual con HWEN
      bajo y alto y en los dos arranques. El bus se recupera solo, pero
      cada acceso a 0x36 deja una lectura de OCP en timeout.
    - **SGM 0x36:** las lecturas siguen `0x00` en `0x10`, `0x11`, `0x19`,
      `0x1a`, `0x1b` y `0x1f` con sep, rdwr y smbus, sin PORV, con HWEN
      bajo y alto. E65 no escribe nada al SGM.
    - **HWEN en software:** `gpio-34` sale `out lo` con brillo 0 y `out hi`
      con brillo 4095; `pinconf` nivel 0 y 1; el pin 34 sigue reclamado por
      `7-0036 pinctrl_paris`. El shell y `penny-fb-test` dan rc=0, pero no
      hay confirmacion visual de la pantalla.
    - **dmesg:** sin errores nuevos de i2c7; siguen los avisos conocidos
      (`could not get #gpio-cells for /mtk-lk-sink/pio`, fallos IOMMU de
      larb0, firmware del tactil no encontrado).
    - Conclusion: el diagnostico I2C por SMBus de este adaptador no
      distingue ACK de no-ACK (quick no soportado, read-byte ACK en todo), y
      todo acceso a 0x36 deja timeout en OCP que se cura al reintentar. Falta
      la medida fisica: VIN del SGM y pin 34 con multimetro, y si se puede
      el nivel de SDA/SCL en reposo (esperado ~1.8 V) para ver si el bus
      esta retenido en bajo. Siguiente experimento (E66): (1) probar el
      mismo scan read-byte en otro bus i2c con dispositivos conocidos
      (p. ej. i2c6 o i2c3) para confirmar si el adaptador ACKea todo; (2)
      un scan por write+read (I2C_RDWR) que si devuelva ENXIO/EREMOTEIO para
      direcciones ausentes; (3) medir VIN y GPIO34; si el bus esta en bajo,
      buscar quien retiene SDA (SGM, OCP o un corto).
  - Android y Magisk restaurados por fastboot tras E65: Android 11,
    modelo RMP2103, `sys.boot_completed=1` (44 s), `magisk=31.1:MAGISK:R`,
    `uid=0` con contexto `u:r:magisk:s0`. Hash de boot leido en Android =
    `287d56fd...9f6a` (Magisk 31.1). Hash del cache leido en Android =
    `8245c901...a4d1` (difiere del rootfs E65 por los logs escritos al
    arrancar).

### E66 (plan): scan multi-bus y lineas SDA/SCL
- Objetivo unico: saber si el scan read-byte ACKea todo por el adaptador
  mt65xx o porque i2c7 esta retenido en bajo, y conseguir un scan que
  distinga direcciones presentes de ausentes. No cambia el boot (mismo boot
  E64/E65), no agrega escrituras de registros al SGM y no cambia el driver.
- Diagnosticos E66 (solo rootfs nuevo en cache):
  1. **Read-byte en otro bus con dispositivo conocido:** ejecutar el mismo
     scan SMBus read-byte (0x08..0x77) en `i2c5`, que tiene el cargador
     SGM41510 en `0x6b` (siempre alimentado por la bateria). Antes listar
     `/dev/i2c-*`, el nombre y la ruta de cada adaptador. Si i2c5 tambien da
     ACK en las 112 direcciones, el fallo es del adaptador/driver con
     read-byte y no del bus i2c7; si i2c5 solo ACKea `0x6b`, i2c7 esta
     retenido en bajo o tiene un problema propio.
  2. **Scan write+read (I2C_RDWR):** leer `0x08..0x77` con una transferencia
     combinada de puntero de registro `0x00` (1 byte escrito, sin dato) y
     lectura de 1 byte. No escribe ningun registro. Debe dar `ENXIO` o
     `EREMOTEIO` (no ACK) en las direcciones ausentes, y contar ACK,
     no ACK, timeout y otros. Se ejecuta en i2c7 y en i2c5, con HWEN bajo y
     alto. El helper imprime cada direccion ACK y cada NOACK con su errno.
  3. **Estado de lineas SDA/SCL:** el kernel no puede leer el nivel del pad
     mientras el pin esta en funcion i2c (solo se lee en modo GPIO y
     cambiarlo no es seguro en este experimento). E66 registra:
     - `pinmux-pins` y `pinconf-pins` de los pines de i2c7 (pin 175 SCL y
       pin 176 SDA, `scl-gpio-id=0xaf`, `sda-gpio-id=0xb0` del DT stock) y de
       i2c5 (pin 48/49), para ver funcion, bias y pull-up.
     - Comportamiento de OCP `0x3e` antes y despues de cada scan en i2c7 y
       i2c5 (con los 3 reintentos de E65): si tras i2c7 siempre hay timeout
       y tras i2c5 no, el bus i2c7 queda retenido.
     - dmesg final con errores de i2c.
  4. **Medida electrica con multimetro (DC, rango 20 V; punta negra a GND):**
     - i2c7 SDA (pin 176) y SCL (pin 175) en reposo: esperado ~1.8 V
       (pull-up a VIO18). Si miden ~0 V, una linea esta retenida en bajo
       (SDA/SCL cortada o un chip la retiene). Medir tambien i2c5 SDA/SCL
       (pin 49/48) como comparacion: esperado ~1.8 V.
     - Siguen pendientes de E65: VIN del SGM (3.0 a 5.0 V, esperado) y GPIO34
       (0.0 a 0.4 V con brillo 0; 1.6 a 2.0 V con brillo 4095).
- Lectura del resultado:
  - i2c5 read-byte ACK en todo y i2c5 write+read normal: read-byte no sirve
    en este kernel; usar write+read como scan valido.
  - i2c5 read-byte normal (solo 0x6b): el adaptador funciona; si i2c7 ACKea
    todo en ambos metodos, SDA de i2c7 esta en bajo; confirmar con multimetro.
  - i2c7 write+read: si solo responden `0x36`, `0x37` y `0x3e` (o solo
    `0x36` y `0x3e`) y el resto da no-ACK, hay dispositivos reales en esas
    direcciones; si `0x36` sigue en `0x00` sin PORV, revisar VIN/HWEN y si
    hay otro chip en `0x36`.
  - Si i2c7 write+read da timeout o ACK en todo y SDA/SCL miden ~0 V, hay
    una linea retenida: buscar el chip o corto que retiene SDA (SGM, OCP,
    WT6670F o soldadura) antes de tocar el driver.
- Cierre: backup de boot/cache antes de flashear, flash de rootfs a cache y
  boot a boot solo con permiso del usuario, restaurar Android con Magisk,
  verificar `sys.boot_completed=1` y `magisk=31.1:MAGISK:R`, y copiar logs a
  `datos/2026-12-19-e66/`.
- Estado E66 (preparada, sin flashear):
  - Helper `work-e66/penny-i2c-test.c` sha
    `1ced085a7d07b9d81ed2c3368185d94c6da1ec101e7e115a997ee283cb96b1d7`,
    compilado estatico aarch64 sha
    `2b94d38da665df41162851665fcc1ca8409acc0a92e32838ace2ba8f249df7dd`
    (597920 B). Modos nuevos: `scanbus <bus> <tag>` (read-byte) y
    `wscan <bus> <tag>` (write+read con I2C_RDWR, puntero 0x00, sin escribir
    registro) en cualquier `/dev/i2c-N`; `scan`, `read`, `ocp` y `protocol`
    de E65 siguen en i2c7. El kernel tiene `CONFIG_I2C_CHARDEV=y` y
    `CONFIG_I2C_MT65XX=y`, asi que /dev/i2c-5 e i2c-6 deben existir.
  - Script `work-e66/cheip-conn-e66.sh` sha
    `fddcf733e2597d8193c02bf61e879b080ae5eb9468a0da00d0b8be0cdd07808b`,
    361 lineas, `sh -n` OK. Conserva la parte de E63 y cambia el bloque E65
    por E66: lista /dev/i2c-*, pinmux/pinconf de pines 175/176 y 48/49,
    y con HWEN bajo y alto ejecuta en i2c7 read-byte, write+read, lecturas
    SGM y OCP con reintentos antes/despues; en i2c5 read-byte, write+read y
    OCP antes/despues. Cada scan con limite de 90 s. Sin escrituras al SGM.
  - Inyectados en rootfs con debugfs, modo 0755, verificados por read-back
    (`cmp` OK y sha iguales); `e2fsck -fy` rc=0 sin errores. Registros en
    `rootfs-prep/e66-debugfs.cmds`, `e66-debugfs.log`, `e66-e2fsck.log`.
  - Rootfs `work-e66/rootfs.img` sha
    `41441c86a2c6b78750623c37224aac9b68d2acfb4746400910c6f5b846bdeb9f`
    (backup del rootfs E65 en `rootfs.img.bak-e65` sha
    `51ee258167754174de9d467e8d554ddd89bee315ae7b1a1db3129ad7d5886e53`).
  - Boot `work-e66/boot-rmp2103-e66.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E64/E65: sin cambio funcional en boot.
    Hashes en `work-e66/hashes-e66.txt`.
  - Backup Android nuevo en `backups/realme Pad RMP2103/respaldos-e66/`:
    `boot-antes-e66.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (igual a Magisk 31.1), `cache-antes-e66.img` sha
    `4432028cc6b862e1cc5e2c3a37b62fe53cca383ea42116daac7b6134a6ae51ce`
    (cache actual con los logs de E65); hashes en `hashes-backup-e66.txt`.
  - Flasheada con permiso del usuario por fastboot: boot y cache dieron
    `OKAY`. Logs E66 en `datos/2026-12-19-e66/cheip-conn.log`,
    `dmesg.log` y `cheip-shell.log` (extraidos de `work-e66/cache-e66.img`
    con debugfs). Un solo arranque de E66.
  - Resultado E66:
    - **Buses:** existen `/dev/i2c-5` (`11016000.i2c`), `/dev/i2c-6`
      (`1100d000.i2c`) e `/dev/i2c-7` (`11004000.i2c`), todos `i2c-mt65xx`.
    - **Read-byte ACKea todo en los dos buses:** i2c5 y i2c7 dan 112 ACK,
      0 no-ACK, 0 timeout con HWEN bajo y alto. Pero en i2c5 solo `0x6b`
      (SGM41510) devuelve datos reales y cambiantes (`0x07`, `0x04`, `0x06`,
      `0x04`); las demas direcciones dan `0x00`. Prueba que el adaptador no
      informa del no-ACK en read-byte y que `0x00` es la firma de "nadie
      responde" (o dato nulo).
    - **Write+read (I2C_RDWR) tampoco da no-ACK:** en i2c5 da 112 ACK con
      `0x6b` = `0x04` (y el resto `0x00`); en i2c7 da 109 ACK + 3 timeout
      (`0x37`, `0x3e`, `0x4e`, errno=110), el resto `0x00`. O sea, el
      adaptador mt65xx de este kernel trata igual el no-ACK en los dos
      metodos y no sirve para detectar presencia por ACK; solo sirve leer
      registros reales y ver datos con sentido.
    - **SDA/SCL no estan en bajo permanente:** i2c5 funciona normal (el
      cargador `0x6b` da valores reales y distintos); en i2c7, OCP `0x3e`
      responde `0x01=0x14` y `0x03=0x33` en todos los puntos; si SDA
      estuviera retenida en bajo nada de eso funcionaria. Los timeouts de
      `0x37`, `0x3e`, `0x4e` en write+read son de direcciones concretas, no
      del bus entero.
    - **Pines i2c:** `pinmux-pins` muestra `MUX UNCLAIMED` para los pines
      175/176 (i2c7) y 48/49 (i2c5); `pinconf-pins` muestra pull-up
      habilitado, input enabled y schmitt en los cuatro. El driver mtk i2c
      configura los pads por registros propios, por eso el pinctrl no los
      reclama. Falta medir el nivel real con multimetro.
    - **OCP `0x3e`:** antes de tocar i2c7 responde al primer intento; tras
      cualquier acceso a i2c7 (read-byte, write+read o lecturas SGM) el
      primer intento da timeout y el segundo da `0x14`/`0x33`. Tras los
      scans de i2c5, OCP responde al primer intento. No hay errores de i2c
      en dmesg.
    - **SGM `0x36`:** sigue `0x00` en `0x10`, `0x11`, `0x19`, `0x1a`, `0x1b`
      y `0x1f` con sep, rdwr y smbus, sin PORV, con HWEN bajo y alto. En el
      scan write+read, `0x36` responde `0x00` igual que las direcciones
      vacias; no se distingue de un chip ausente.
    - **HWEN en software:** `gpio-34` sale `out lo` con brillo 0 y `out hi`
      con 4095; `pinconf` nivel 0 y 1; pin 34 reclamado por `7-0036`. El
      shell y `penny-fb-test` dan rc=0; sin confirmacion visual.
    - Conclusion: el adaptador no distingue no-ACK en ningun scan de este
      kernel; el bus i2c7 no esta retenido en bajo; en i2c7 el unico chip
      con datos reales es OCP `0x3e`. El SGM en `0x36` se comporta como
      ausente (o sin alimentacion / HWEN / daÃ±ado). Siguiente (E67): medir
      con multimetro VIN del SGM (3.0 a 5.0 V), GPIO34 (0.0 a 0.4 V con
      brillo 0; 1.6 a 2.0 V con 4095) y SDA/SCL de i2c7 en reposo (~1.8 V)
      y durante un acceso; si VIN y HWEN llegan bien y sigue en `0x00`,
      probar un bit-bang i2c-gpio (kernel tiene `CONFIG_I2C_GPIO=y`) o
      revisar soldadura/esquema del SGM o si el chip esta en otra direccion.
  - Android y Magisk restaurados por fastboot tras E66: Android 11,
    modelo RMP2103, `sys.boot_completed=1` (42 s), `magisk=31.1:MAGISK:R`,
    `uid=0` con contexto `u:r:magisk:s0`. Hash de boot leido en Android =
    `287d56fd...9f6a` (Magisk 31.1).

### E67 (ejecutada 2026-12-19): nivel de SDA/SCL de i2c7 en modo GPIO

- Motivo: no hay multimetro. Se lee el nivel de los pines 175 (SCL) y
  176 (SDA) de i2c7 como entradas GPIO. Sin cambio de kernel: el mismo
  boot E66.
- Como funciona: en el kernel `pinmux-select` (debugfs, solo root) cambia
  la funcion del pin. El script escribe `GPIO175 func0` y `GPIO176 func0`
  para pasar los dos pines de i2c7 a GPIO. Luego `/etc/penny-gpio-test` pide
  las lineas 175 y 176 por el GPIO cdev v2 (`/dev/gpiochip0`, `CONFIG_GPIO_CDEV=y`)
  como entrada y lee el valor con tres bias: pull-up, bias deshabilitado y
  pull-down. Al final el script guarda `pinmux-pins` y `pinconf-pins`.
  Ojo: al cambiar el mux, i2c7 deja de funcionar hasta el siguiente
  arranque. Por eso el bloque E67 va al final de `cheip-conn.sh`, despues
  de todas las pruebas de i2c y del framebuffer.
- Lectura del resultado:
  - Con bias deshabilitado, 1 en un pin = hay pull-up externo (linea en
    reposo alta, ~1.8 V); 0 con pull-up y con bias deshabilitado = linea
    atrapada en bajo o sin alimentacion.
  - Si 175 y 176 dan 1 con bias deshabilitado y tambien con pull-down, las
    lineas tienen pull-up externo y no estan en bajo.
  - Si con pull-up dan 1 y con bias deshabilitado dan 0, el pin solo lo
    sostiene el pull-up interno: revisar soldadura/cortocircuito.
  - Si `pinmux-select` falla, el log muestra el error y el helper no lee
    el nivel; no se toca nada mas.
- Archivos:
  - `work-e67/penny-gpio-test.c` sha
    `fea1b78ab1717b940cfd38f490d52c1eb0b640a3baacccedb74326e1b704a1dc`,
    binario estatico aarch64 `penny-gpio-test` (706352 B) sha
    `08bc34c4e632ec92dbe48d814104356632f45549eb563c6f6c66967d293252ca`.
  - `work-e67/cheip-conn-e67.sh` sha
    `3098f0f89b4e808551ae171193315a959499a7003492caa88dec5ebd7274875e`
    (copia de E66 y bloque E67 al final; `sh -n` OK).
  - Rootfs `work-e67/rootfs.img` sha
    `c7e5fd1d4cfecefe6c0a2c981473b62d2236fa7a75d018ca4566d20ab910797c`
    (copia del E67 anterior en `rootfs.img.bak-e66` sha
    `41441c86a2c6b78750623c37224aac9b68d2acfb4746400910c6f5b846bdeb9f`).
    Inyectado con debugfs; read-back `cmp` OK en helper y script;
    `e2fsck -fy` rc=0. Registros en `rootfs-prep/e67-debugfs.cmds`,
    `e67-debugfs.log`, `e67-e2fsck.log`.
  - Boot `work-e67/boot-rmp2103-e67.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E66; sin cambio funcional.
  - Backup antes de E67 en `backups/realme Pad RMP2103/respaldos-e67/`:
    `boot-antes-e67.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (Magisk 31.1), `cache-antes-e67.img` sha
    `debf64687861926337f724016da8cafaa2447c19c0b17ef9d6c83d59c9697deb`
    (cache actual leido de la tablet con Android root).
  - Hashes en `work-e67/hashes-e67.txt`.
- Flash y ejecucion (2026-12-19, con permiso del usuario): boot y cache
  flasheados por fastboot (`OKAY`), arranque a Alpine, script completo
  (`cheip-conn: fin`), cache leido desde Android root
  (`work-e67/cache-e67.img` sha
  `0bda4370cc2337ff3655cda45f4184e7a1cb8752b11a6bac7f6d1cef326d68b4`).
  Logs en `datos/2026-12-19-e67/` (`cheip-conn.log`, `dmesg.log`,
  `cheip-shell.log`).
- Resultado E67:
  - `pinmux-select GPIO175 func0 rc=0` y `GPIO176 func0 rc=0`.
  - `penny-gpio-test rc=0`. Lecturas:
    - `bias=pull-up GPIO175(SCL)=1 (ALTO) GPIO176(SDA)=1 (ALTO)`
    - `bias=bias-disabled GPIO175(SCL)=1 (ALTO) GPIO176(SDA)=1 (ALTO)`
    - `bias=pull-down GPIO175(SCL)=1 (ALTO) GPIO176(SDA)=1 (ALTO)`
  - `pinconf-pins` de 175/176 no cambia: sigue `input bias pull up`.
    O sea, el bias pedido por GPIO cdev no se refleja en pinconf; aun asi,
    con bias deshabilitado ambos leen 1.
  - Interpretacion: SDA y SCL de i2c7 tienen pull-up externo (lineas en
    reposo en alto, ~1.8 V) y no estan en bajo ni cortadas a masa. Coincide
    con E66 (OCP 0x3e responde en i2c7). El bus tiene alimentacion en las
    lineas; el SGM en 0x36 sigue sin responder (0x00 en E66). No se puede
    medir VIN ni HWEN por software: probables causas = SGM sin VIN, HWEN
    no llega, chip dañado/soldadura, o el chip esta en otra direccion.
  - Siguiente: bit-bang i2c-gpio sobre 175/176 para confirmar que el chip
    no responde a nivel de bit (kernel tiene `CONFIG_I2C_GPIO=m`, falta el
    modulo y el platform device), o revisar HWEN/VIN del SGM.
- Android y Magisk restaurados por fastboot tras E67: Android 11,
  RMP2103, `sys.boot_completed=1`, `magisk=31.1:MAGISK:R`, `uid=0` con
  contexto `u:r:magisk:s0`.

### E68 (ejecutada 2026-12-19): bit-bang i2c-gpio sobre GPIO175/176

- Motivo: el SGM en 0x36 sigue sin responder por el adaptador i2c7
  (`i2c-mt65xx`), que no informa de no-ACK. Un bus bit-bang (i2c-gpio)
  sobre los mismos pines si distingue ACK de no-ACK.
- Como funciona: en el mismo boot E66/E67 (sin cambio de kernel):
  1. El script pone el mux de GPIO175 (SCL) y GPIO176 (SDA) en `func0`
     (GPIO) con `pinmux-select`, como en E67.
  2. Pone el brillo al maximo (HWEN alto) en el backlight.
  3. Carga `i2c-algo-bit.ko`, `i2c-gpio.ko` y `penny-i2c-gpio-init.ko`
     desde `/lib/modules/<krel>/`.
     - `penny-i2c-gpio-init.ko` (modulo propio, out-of-tree) crea el
       platform device `i2c-gpio.0` con `struct i2c_gpio_platform_data`
       (udelay 10 us, timeout 100 ms) y una tabla de lookup GPIO
       `pinctrl_paris` -> pines 176 (sda) y 175 (scl), con
       `GPIO_OPEN_DRAIN`. El driver `i2c-gpio` pide los GPIO con
       `gpiod_get("sda")` / `gpiod_get("scl")`. Si el pinctrl no
       soporta open drain, gpiolib lo emula (salida a 0, entrada para 1).
     - El adaptador queda como `/dev/i2c-0` (nombre `i2c-gpio0`).
  4. `/etc/penny-bb-test 0` abre `/dev/i2c-0`, escanea 0x08..0x77 con
     write+read (I2C_RDWR), lee los registros del SGM 0x36 (0x10, 0x11,
     0x19, 0x1a, 0x1b, 0x1f) con rdwr y write+read separados, y lee OCP
     0x3e (0x01, 0x03) como control de que el bus bit-bang funciona.
     En bit-bang un no-ACK da EREMOTEIO/ENXIO.
  - Con `i2c-gpio` el pin SCL se libera (entrada) para leer 1 y se baja
    a salida 0 para 0; SDA igual. El bus nativo i2c7 queda sin mux i2c7
    tras el cambio, pero ya no se usa despues.
- Lectura del resultado:
  - Si en el scan de i2c-0 aparecen 0x3e (OCP) con ACK, el bit-bang
    funciona. Si 0x36 tambien da ACK y devuelve valores con sentido
    (p.ej. 0x10/0x11), el SGM esta vivo y el problema es del adaptador
    i2c7. Si 0x36 da no-ACK y 0x3e da ACK, el SGM no responde a nivel de
    bit: revisar VIN, HWEN, soldadura o chip.
  - Si no aparece ningun ACK (tampoco 0x3e), el bit-bang no funciona:
    mirar dmesg (probe de i2c-gpio, lookup GPIO, open drain emulado).
- Archivos:
  - `work-e68/penny-i2c-gpio-init.c` sha
    `6bd7f2f849d8d47efc5b6a32aa5fbc7845a7f3bccac91020315a79619621957c`,
    modulo `penny-i2c-gpio-init.ko` sha
    `fa7de53b39d0e3e3bb3ed94f6a54f0ebfe2e98eefc371f0b2a499c87c2572071`
    (vermagic `7.4.0-rc6-next-20261211-g3691632d783d-dirty SMP preempt
    mod_unload aarch64`, igual que el kernel).
  - `work-e68/penny-bb-test.c` sha
    `3ebf49764d5057410007d4aa6c6e60a073d04eee7cff7087176aab0ad4d222af`,
    binario estatico aarch64 `penny-bb-test` sha
    `a8261bcdde1f2329b149c0a2c922d20184d93ae7894c0c6f20532add4c8943f7`.
  - Modulos del build del kernel en `work-e68/`: `i2c-algo-bit.ko` sha
    `9e5df2676eb1d620fb1e079a85c07bc35c28035fb4823900756cd3f7a46aa73a`,
    `i2c-gpio.ko` sha
    `b222662decd03e020ee64cfa427b8d4071b89cb70caafb71867b43bb9ec4474e`
    (depends: i2c-algo-bit).
  - `work-e68/cheip-conn-e68.sh` sha
    `ab733a1721438645c3da691392e95a90dd8f65cfdd78ac1bd4d63428065c797e`
    (copia de E67 y bloque E68 antes de `fin`; `sh -n` OK).
  - Rootfs `work-e68/rootfs.img` sha
    `d64d3feebcf942ca9f6817f7ab5b2c7da1865c5bc7f3956e2278ffc7f6e7808e`
    (copia E67 en `rootfs.img.bak-e67` sha
    `c7e5fd1d4cfecefe6c0a2c981473b62d2236fa7a75d018ca4566d20ab910797c`).
    Inyectado con debugfs (helper y script en `/etc`, los 3 `.ko` en
    `/lib/modules/<krel>/`); read-back `cmp` OK en los 5 archivos;
    `e2fsck -fy` rc=0. Registros en `rootfs-prep/e68-debugfs.cmds`,
    `e68-debugfs.log`, `e68-e2fsck.log`.
  - Boot `work-e68/boot-rmp2103-e68.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E66/E67; sin cambio funcional.
  - Backup antes de E68 en `backups/realme Pad RMP2103/respaldos-e68/`:
    `boot-antes-e68.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (Magisk 31.1), `cache-antes-e68.img` sha
    `0bda4370cc2337ff3655cda45f4184e7a1cb8752b11a6bac7f6d1cef326d68b4`
    (cache actual leido de la tablet con Android root).
  - Hashes en `work-e68/hashes-e68.txt`.
- Flash y ejecucion (2026-12-19, con permiso del usuario): boot y cache
  flasheados por fastboot (`OKAY`), `reboot` 16:58:50, arranque a Alpine,
  script completo (`cheip-conn: fin`). La tablet se quedo en Alpine (sin
  retorno automatico a fastboot). El usuario la puso en fastboot a mano.
  Cache leido desde Android root a `work-e68/cache-e68.img` (432 MiB) sha
  `9434eca80bb2bc95e731dd7223d48e04facee022cc4fae251df597c2115f01c3`.
  Logs en `datos/2026-12-19-e68/` (`cheip-conn.log`, `dmesg.log`,
  `cheip-shell.log`).
- Resultado E68:
  - `pinmux-select GPIO175 func0 rc=0` y `GPIO176 func0 rc=0`.
  - `insmod i2c-algo-bit rc=0`, `i2c-gpio rc=0`, `penny-i2c-gpio-init rc=0`.
  - Se crea `/dev/i2c-0` (nombre `i2c-gpio0`). dmesg:
    `i2c-gpio i2c-gpio.0: using lines 688 (SDA) and 687 (SCL)` y
    `penny-i2c-gpio-init: i2c-gpio.0 sda=176 scl=175 chip=pinctrl_paris udelay=10 timeout_ms=100`.
  - `penny-bb-test rc=0`. Scan de i2c-0: ACK en `0x37`, `0x3e` y `0x4e`
    (`ACK_count=3`, `noack=109`, `other=0`):
    - `0x37` value `0x02` (WT6670F?), `0x4e` value `0xcf`.
    - `0x3e` value `0x14` (OCP2138), igual que por i2c7 nativo.
  - SGM `0x36`: `sgm_0x36_ack=0`. Lecturas de 0x10/0x11/0x19/0x1a/
    0x1b/0x1f con rdwr y separadas: todas `FAIL errno=6 (no ACK)`.
  - Control OCP `0x3e`: `0x01=0x14`, `0x03=0x33` con rdwr OK (mismos
    valores que en E66 por i2c7 nativo).
  - Interpretacion: el bus bit-bang sobre GPIO175/176 funciona (da ACK
    del OCP y de 0x37/0x4e, con datos reales). El SGM en 0x36 NO da ACK
    a nivel de bit (errno 6, ENXIO). Entonces el fallo no es del adaptador
    i2c7 (`i2c-mt65xx`): el SGM no contesta en el bus. Causas probables:
    sin VIN, HWEN no llega (dmesg muestra
    `/mtk-lk-sink/i2c7/sgm_bl@36: could not get #gpio-cells for /mtk-lk-sink/pio`
    y `sgm37604a 7-0036: i2c write 0x19 = 0xff failed: -110`), soldadura o
    chip dañado, o el chip esta en otra direccion o en otro bus.
  - Siguiente: revisar esquema/soldadura del SGM y VIN/HWEN, o probar
    direcciones alternativas y escanear i2c5 por bit-bang.
- Android y Magisk restaurados por fastboot tras E68: boot
  `boot-magisk-31.1.img` escrito (`OKAY`), Android 11, RMP2103, parche
  2024-02-05, `sys.boot_completed=1` (40 s), `magisk=31.1:MAGISK:R`,
  `uid=0` con contexto `u:r:magisk:s0`.

### E69 (ejecutada 2026-12-19): alimentacion, HWEN y nodo sgm_bl@36

- Motivo: E68 mostro que el SGM en 0x36 no da ACK a nivel de bit ni en
  i2c7 nativo. E69 investiga por software su alimentacion y su HWEN, y
  prueba leer 0x36 con HWEN forzado directamente por GPIO34.
- Hallazgo previo en el DT y dmesg (sin flashear): el error
  `OF: /mtk-lk-sink/i2c7/sgm_bl@36: could not get #gpio-cells for /mtk-lk-sink/pio`
  viene de un nodo fantasma del overlay de fabrica (compatible
  `mediatek,sgm_bl`, con `sgm37604a,hwen-gpio = <0xffffffff 0x22 0x00>`)
  que LK aplica bajo `/mtk-lk-sink/i2c7` porque en `__symbols__` generado
  por `lk-compat.dtsi` las etiquetas `i2c7` y `pio` apuntan a los stubs
  de LK (`/mtk-lk-sink/i2c7`, `/mtk-lk-sink/pio`), y el pio de LK no tiene
  `#gpio-cells`. No es el nodo de nuestro driver: el driver `sgm37604a`
  usa `backlight@36` en el i2c7 real (compatible `sgmicro,sgm37604a`,
  `enable-gpios = <&pio 34>`, pinctrl principal). El error no impide el
  bind (E68: `pin 34 (GPIO34): 7-0036 ... function func0 group GPIO34` y
  `gpio-34 ... out hi`). E69 lo confirma en vivo con los nodos DT y
  `of_node` de 7-0036.
- Alimentacion: el nodo sgm de nuestro DT no tiene ninguna propiedad
  `*-supply`; el nodo `sgm_bl@36` de fabrica solo trae `hwen-gpio` o
  atributos sgm, sin regulador. El VIN del SGM no esta modelado en el DT,
  asi que no se puede medir por software. E69 vuelca el estado de todos
  los reguladores (`/sys/class/regulator/*`, `regulator_summary`). En
  E66-E68 se vieron encendidos: `lcd-1v8` (1800 mV, GPIO107),
  `vio28` (2800 mV, `vin-supply` del OCP2138), `vio18`, `vs1`, `vs2`,
  `vusb` y `lcd-vpos`/`lcd-vneg` (+-6 V del OCP2138).
- Como funciona el bloque E69: va ANTES del bloque E67, porque E67/E68
  cambian el mux de GPIO175/176 a GPIO y dejan sin funcionar el i2c7
  nativo. El bloque E69:
  1. Recorre `/sys/firmware/devicetree/base` y vuelca todo nodo con
     `compatible` que contenga `sgm` (propiedades en hex), los nodos
     `pio`/`pinctrl*` y sus propiedades, y el `of_node` de `7-0036`
     (`compatible`, `enable-gpios`, `pinctrl-0`, `*-supply`).
  2. Copia a `cheip-conn.log` las lineas de dmesg con `sgm|hwen|
     gpio-cells|backlight`.
  3. Vuelca reguladores filtrados y `regulator_summary` completo.
  4. Registra backlight y estado de `gpio-34`, pinmux y pinconf del pin 34.
  5. Hace `unbind` de `7-0036` del driver `sgm37604a` (libera GPIO34).
  6. Con `/etc/penny-gpio-set` (GPIO cdev v2 sobre `/dev/gpiochip0`)
     pide GPIO34 como salida, lo pone ALTO y espera 1 s; mientras el
     helper lo mantiene (22 s), corre `/etc/penny-i2c-test read
     e69_hwen_alto` (SGM 0x10/0x11/0x19/0x1a/0x1b/0x1f por sep, rdwr y
     smbus, y OCP 0x3e de control). Repite en BAJO
     (`e69_hwen_bajo`).
  7. Despues siguen E67 y E68. En E68, `/etc/penny-bb-test 0` se ejecuta
     mientras `/etc/penny-gpio-set` mantiene GPIO34 ALTO (30 s), para
     probar el SGM por bit-bang con HWEN forzado.
- Lectura del resultado:
  - Si 0x36 da ACK/datos con GPIO34 forzado ALTO (nativo o bit-bang),
    el SGM vive y el fallo es de control de HWEN (p.ej. el driver o el
    pinctrl no lo dejan alto a tiempo).
  - Si sigue sin ACK en ALTO y en BAJO, el SGM no contesta: revisar VIN,
    soldadura o chip. Los reguladores del log muestran que rieles estan
    activos.
  - El volcado del DT confirma cual nodo es el del driver y cual es el
    fantasma de LK.
- Archivos:
  - `work-e69/penny-gpio-set.c` sha
    `7271eda67c765ee2d8d2e08fc07a75da54f9e46d9f8b0c97da62355bf51ae46c`,
    binario estatico aarch64 `penny-gpio-set` sha
    `949309a9e59dc2dc07a1c80caa7ee0b1c9135a90fca2503a5842b003f41f82ae`.
  - `work-e69/e69-block.sh` sha
    `92d745c5e6b3d3e0acff2346b34088464148c66a5851e75620684de2a828a5fd`,
    `work-e69/cheip-conn-e69.sh` sha
    `0c16c5e26f4ceb1ee6427649edd0e9b372481b3a827d216e79f5247a15f6b5e1`
    (copia de E68 con el bloque E69 antes de E67 y HWEN forzado en el
    bb-test; `sh -n` OK).
  - Rootfs `work-e69/rootfs.img` sha
    `f670a94311be5dd9de0302008363e73af3f926b7f21741ab685dc72d2954be18`
    (copia E68 en `rootfs.img.bak-e68` sha
    `d64d3feebcf942ca9f6817f7ab5b2c7da1865c5bc7f3956e2278ffc7f6e7808e`).
    Inyectado con debugfs (`/etc/penny-gpio-set`, `/etc/cheip-conn.sh`);
    read-back `cmp` OK; los 3 modulos de E68 siguen presentes en
    `/lib/modules/<krel>/`; `e2fsck -fy` rc=0. Registros en
    `rootfs-prep/e69-debugfs.cmds`, `e69-debugfs.log`, `e69-e2fsck.log`.
  - Boot `work-e69/boot-rmp2103-e69.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E66/E67/E68; sin cambio funcional.
  - Backup antes de E69 en `backups/realme Pad RMP2103/respaldos-e69/`,
    leido de la tablet con Android root: `boot-antes-e69.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (Magisk 31.1), `cache-antes-e69.img` sha
    `9434eca80bb2bc95e731dd7223d48e04facee022cc4fae251df597c2115f01c3`
    (cache actual, con los logs de E68).
  - Hashes en `work-e69/hashes-e69.txt`.
- Flash y ejecucion (2026-12-19, con permiso del usuario): boot y cache
  flasheados por fastboot (`OKAY`), `reboot` tras ~19 min en Alpine.
  La tablet se quedo en Alpine (sin retorno automatico a fastboot); el
  usuario la puso en fastboot a mano. Cache leido desde Android root a
  `work-e69/cache-e69.img` (400 MiB) sha
  `f5b2b194ca4c18e5087d85991ce0d492c633b9531f8eae790a3f38e6c5141b46`.
  Logs en `datos/2026-12-19-e69/` (`cheip-conn.log`, `dmesg.log`,
  `cheip-shell.log`). Script completo (`cheip-conn: fin`).
- Resultado E69:
  - DT vivo: nodo del driver `/soc/i2c@11004000/backlight@36`
    (compatible `sgmicro,sgm37604a`, `enable-gpios = <&pio 34>`
    phandle 0x3a linea 0x22=34, `pinctrl-0` 0x52, `reg=0x36`, status
    `okay`); `supplies_count=0` (sin `*-supply`). Nodo fantasma
    `/mtk-lk-sink/i2c7/sgm_bl@36` (compatible `mediatek,sgm_bl`,
    `sgm37604a,hwen-gpio = <0x92 0x22 0>`) presente; su pio de LK
    (phandle 0x92) no tiene `#gpio-cells`, de ahi el error dmesg
    `OF: /mtk-lk-sink/i2c7/sgm_bl@36: could not get #gpio-cells for
    /mtk-lk-sink/pio` (y el mismo para muchos nodos LK). El error no
    impide el bind: `pin 34 (GPIO34): 7-0036 pinctrl_paris func0 group
    GPIO34`, `gpio-34 ... out hi` (enable).
  - dmesg: el mismo error `could not get #gpio-cells` para hall_switch,
    aw881xx/aw883xx, sgm_bl@36, sy6974, charger, aw9610x, touch. No
    bloqueante.
  - Reguladores activos: `lcd-1v8` 1800 mV, `vs1` 2000 mV, `vs2`
    1350 mV, `vio18` 1800 mV, `vusb` 3070 mV, `vxo22` 2200 mV,
    `vaux18` 1800 mV, `vemc` 3300 mV, `vio28` 2800 mV, `vcn33`
    3300 mV, `lcd-vpos`/`lcd-vneg` +6000/-6000 mV, `vcore` 650 mV.
    Desactivados: `vibr`, `vcamio`, `vcamd`, `vmch`, `vcama1/2`,
    `vldo28`, `vaud28`, `vgpu`. Ninguno esta marcado como supply del
    SGM (el nodo no tiene `*-supply`).
  - Backlight antes del unbind: `brightness=4095 max=4095`.
  - GPIO34 antes del unbind: `out hi` (enable). Unbind rc=0 deja la
    linea libre. Forzado ALTO con `/etc/penny-gpio-set`: linea 34 = 1
    (leido 1), helper 22 s. Forzado BAJO: linea 34 = 0 (leido 0).
  - Lecturas nativas i2c7 con HWEN forzado (ALTO y BAJO): el adaptador
    `i2c-mt65xx` devuelve `OK value=0x00` para todos los registros
    0x10/0x11/0x19/0x1a/0x1b/0x1f del SGM (0x36). Son falsos positivos:
    el adaptador no informa de no-ACK (mismo comportamiento visto en
    E66-E68). El control OCP 0x3e da `0x01=0x14`, `0x03=0x33`.
  - Bit-bang (i2c-gpio) con HWEN forzado ALTO (30 s): scan de i2c-0
    ACK solo en 0x37, 0x3e, 0x4e (`ACK_count=3`, `sgm_0x36_ack=0`);
    todos los registros del SGM 0x36 `FAIL errno=6 (no ACK)`; OCP 0x3e
    `0x01=0x14`, `0x03=0x33`. Igual que E68.
  - Interpretacion: forzar HWEN alto directamente por GPIO34 NO hace que
    el SGM responda. El control del pin funciona (se lee alto/bajo a
    voluntad), asi que el fallo no es el control de HWEN por software ni
    el adaptador i2c7. El chip no contesta en el bus. Causa probable:
    VIN del SGM no presente o no modelado (no hay `*-supply` en el DT; no
    se puede medir por software), soldadura o chip dañado. Los rieles
    activos listados no incluyen uno claramente dedicado al SGM.
  - Siguiente: revisar esquema/soldadura del SGM y su VIN con hardware;
    probar otras direcciones/buses por bit-bang si se sospecha otra
    direccion.
- Android y Magisk restaurados por fastboot tras E69: boot
  `boot-magisk-31.1.img` escrito (`OKAY`), Android 11, RMP2103, parche
  2024-02-05, `sys.boot_completed=1` (135 s), `magisk=31.1:MAGISK:R`,
  `uid=0` con contexto `u:r:magisk:s0`.
- Estado: ejecutada. Pendientes Bluetooth, Wi-Fi, DHCP y audio (UI).

### E70 (ejecutada 2026-12-20): bit-bang otros buses I2C y direcciones alternativas del SGM

- Motivo: E68/E69 mostraron que el SGM 0x36 no da ACK a nivel de bit en
  i2c7 (GPIO175/176) ni con HWEN forzado por GPIO34. Sin multimetro para
  medir VIN, E70 busca el SGM por bit-bang en los otros buses I2C del
  tablero y prueba direcciones alternativas con sonda de solo direccion.
- Datos: SGM37604A tiene direccion I2C fija 0x36 (hoja de datos SGMICRO,
  pagina 8). E70 igual escanea 0x08..0x77 en cada bus y prueba lista de
  candidatos (0x12, 0x30..0x41, 0x6b) y metodos directos en 0x36
  (quick write de 0 bytes, read de 1 byte, write de 1 byte, rdwr 0x00).
  En cada direccion con ACK lee el mapa del SGM (0x01, 0x10, 0x11, 0x19,
  0x1a, 0x1b, 0x1f).
- Buses por bit-bang (pines del DT de fabrica; i2c7 como control):
  - i2c7: SCL GPIO175, SDA GPIO176 (como E68).
  - i2c5: SCL GPIO48, SDA GPIO49 (charger SGM41510 @0x6b).
  - i2c6: SCL GPIO89, SDA GPIO90 (amplificadores aw88xx @0x34..0x41).
  - i2c3: SCL GPIO50, SDA GPIO51 (sensor SAR aw9610x @0x12).
- Como funciona el bloque E70 (despues de E68 y antes de `fin`):
  1. Arranca `/etc/penny-gpio-set /dev/gpiochip0 34 1 180000` para
     mantener HWEN alto (GPIO34 ya liberado por el unbind de E69).
  2. Para cada bus: descarga `penny-i2c-gpio-init` si esta cargado
     (`rmmod penny_i2c_gpio_init`), muxea SCL/SDA a `func0` con
     `pinmux-select`, volca `pinmux-functions`, `pinmux-pins` y
     `pinconf-pins` de esos pines, y lee niveles con `/etc/penny-gpio-get`
     (entrada, bias deshabilitado) para ver si hay pull-up externo.
  3. Carga `penny-i2c-gpio-init.ko` con parametros del modulo
     `sda_gpio=` y `scl_gpio=` (mismo modulo de E68, sin cambio de
     kernel), espera `/dev/i2c-0` y corre `/etc/penny-bb-scan 0`.
  4. `penny-bb-scan` usa sonda de escritura de 0 bytes (solo ACK de
     direccion), sonda de lectura de 1 byte, y luego lecturas rdwr del
     mapa SGM en las direcciones con ACK.
- Lectura del resultado:
  - Si i2c5 da ACK 0x6b, i2c6 da ACK en 0x34..0x41 o i2c3 da ACK 0x12,
    el bit-bang del bus funciona (control). i2c7 debe repetir 0x37/0x3e/
    0x4e.
  - Si 0x36 da ACK por quick/read en algun bus y devuelve valores del
    mapa SGM con sentido, el chip vive en ese bus y el fallo era de bus o
    direccion.
  - Si 0x36 no da ACK en ningun bus (ni por quick, read, write ni rdwr),
    el SGM no contesta en ninguna direccion ni bus en Alpine. Android
    enciende la pantalla sin problemas, asi que el chip y sus alimentaciones
    funcionan. El fallo esta en lo que hace Alpine distinto (puesta en
    marcha del panel, reguladores o estado de reposo del chip).
  - Si los niveles SCL/SDA de un bus leen BAJO o no hay ACK de ningun
    dispositivo conocido, el bus puede no estar poblado o sin pull-up.
- Archivos (preparados, no flasheados):
  - `work-e70/penny-bb-scan.c` sha
    `d227ad3f3c07bc9c202299fea14d2f185e6aa2ef408e83c7c0843b9cd702d6d0`,
    binario estatico aarch64 `penny-bb-scan` sha
    `6d8af2cdec2dcac0af948089f871930248210bc922279becf01f0d59624eef97`.
  - `work-e70/penny-gpio-get.c` sha
    `cdb7bd035fcb7cc1f4d57a84aae5d2a27bbdd79123eac8057599d18a9fcc33b7`,
    binario estatico aarch64 `penny-gpio-get` sha
    `c102fb262dbb81617463573ce8b0442e6e04cf4c17fbae54239997085541c611`.
  - `work-e70/e70-block.sh` sha
    `a58de5ea91a5c8afa993d8546272abe1722f1e5757c1bd9a9fce5c6a00e0fb05`,
    `work-e70/cheip-conn-e70.sh` sha
    `02457f290f198e3b506289b9c3d31bf87d0c82f34ee97f681bc20ef64ad8131c`
    (copia de E69 con el bloque E70 antes de `E68 dmesg final`; `sh -n` OK).
  - Rootfs `work-e70/rootfs.img` sha
    `72cab020b317dfc44c7c9d03bd64c8386810c25dbd6b149c43fda8a08d23bd8a`
    (copia E69 en `rootfs.img.bak-e69` sha
    `f670a94311be5dd9de0302008363e73af3f926b7f21741ab685dc72d2954be18`).
    Inyectado con debugfs (`/etc/penny-bb-scan`, `/etc/penny-gpio-get`,
    `/etc/cheip-conn.sh`); read-back `cmp` OK en los 3; los 3 modulos de
    E68 siguen presentes en `/lib/modules/<krel>/`; `e2fsck -fy` rc=0.
    Registros en `rootfs-prep/e70-debugfs.cmds`, `e70-debugfs.log`,
    `e70-e2fsck.log`.
  - Boot `work-e70/boot-rmp2103-e70.img` sha
    `a45620f2a055569a90e3edc6bfeb868f0956247cbd20d0489b082b15ec2544b1`,
    copia exacta del boot E66..E69; sin cambio funcional.
  - Backup antes de E70 (leido de la tablet con Android root, sin
    flashear) en `backups/realme Pad RMP2103/respaldos-e70/`:
    `boot-antes-e70.img` sha
    `287d56fd24da301ac98f84ab6d50039a3e4b931cb40a8e5643189800117b9f6a`
    (Magisk 31.1), `cache-antes-e70.img` sha
    `c785972a7870ea15ba66d82cf7471d1cf43b56d8be2355d8973aa66294d38fd7`
    (cache actual leido de la tablet el 2026-12-20).
  - Hashes en `work-e70/hashes-e70.txt`.
- Flash y ejecucion (2026-12-20, con permiso del usuario): boot y cache
  flasheados por fastboot (`OKAY`), `reboot` a Alpine. La consola serie
  USB (COM9, gadget Linux) aparecio pero no aceptaba comandos, y la
  tablet no volvio sola a fastboot. Tras ~9 min el usuario la puso en
  fastboot a mano. Boot Magisk 31.1 restaurado por fastboot (`OKAY`),
  Android 11, RMP2103, `sys.boot_completed=1` (36 s), `magisk=31.1:MAGISK:R`,
  `uid=0(root)` contexto `u:r:magisk:s0`. Cache leido desde Android root
  a `work-e70/cache-e70.img` (400 MiB) sha
  `92de4032b3598a6d3f96115ce0ef73602c04b26ff6c3df1ba44ac5d4a36a5895`.
  Logs en `datos/2026-12-20-e70/` (`cheip-conn.log` 369940 bytes,
  `dmesg.log` 54782 bytes, `cheip-shell.log` 151552 bytes). Script
  completo (`cheip-conn: fin`, `E70 gpio-set HWEN alto rc=0`).
- Resultado E70:
  - Los 4 buses bit-bang funcionan y tienen pull-up: niveles SCL/SDA
    leidos ALTO en i2c7 (175/176), i2c5 (48/49), i2c6 (89/90) e i2c3
    (50/51); pinmux a `func0` rc=0 y `pinconf` `input bias pull up`.
  - i2c7-control (SCL 175, SDA 176): ACK 0x37 (WT6670F?, lee 0x02),
    0x3e (OCP2138, lee 0x03), 0x4e (lee 0x29). Repite E69.
    `ACK_count=3 noack=109 other=0`.
  - i2c5 (SCL 48, SDA 49): ACK 0x6b (SGM41510 charger, lee 0x06).
    `ACK_count=1 noack=111`. Confirma que el bit-bang del bus funciona.
  - i2c6 (SCL 89, SDA 90): sin ACK en ninguna direccion
    (`ACK_count=0 noack=112`). Los amplificadores 0x34..0x41 no
    contestan; lineas ALTO (hay pull-up, no hay dispositivo respondiendo
    o esta apagado).
  - i2c3 (SCL 50, SDA 51): ACK 0x12 (aw9610x-SAR?, lee 0x00).
    `ACK_count=1 noack=111`.
  - SGM 0x36: NO ACK en ningun bus con ninguno de los 4 metodos
    (quick write 0 bytes, read 1 byte, write 1 byte, rdwr 0x00), todos
    `rc=-1 errno=6`. El escaneo 0x08..0x77 tampoco encontro ningun
    dispositivo desconocido que pudiera ser el SGM en otra direccion.
  - Lecturas del mapa SGM en las direcciones con ACK no son del SGM:
    0x37 devuelve todo 0x02, 0x3e devuelve 0x01=0x14 y 0x10..0x1f=0xff
    (OCP2138), 0x4e devuelve 0x01=0x29, 0x6b devuelve 0x01=0x06
    (SGM41510), 0x12 devuelve todo 0x00.
  - Conclusion: en Alpine, el SGM37604A no contesta en i2c7, i2c5, i2c6
    ni i2c3, ni en 0x36 ni en otra direccion, con HWEN forzado alto por
    GPIO34. El bit-bang y los buses estan sanos (i2c7, i2c5 e i2c3
    responden sus dispositivos conocidos).
  - Correccion (2026-12-20, dato del usuario): Android arranca y carga
    la pantalla sin ningun problema. Se descarta la causa de hardware
    (VIN ausente, HWEN sin llegar al chip, soldadura o chip danado). El
    chip, el panel y sus alimentaciones funcionan en Android. La
    diferencia esta en Alpine: algo del arranque de Android (secuencia
    del panel, reguladores, GPIO o estado del chip) deja el SGM en modo
    reposo y sin ACK. Siguiente paso por software: revisar la secuencia
    de encendido de la pantalla en el kernel/DTS de fabrica y replicarla
    en Alpine. No requiere tocar hardware.



## E71-E99 (27-28 dic 2026): Cheip OS carga en la tablet

Detalle completo en `reportes/` (un informe por experimento; los datos crudos
estan en `datos/`, fuera de git). Resumen:

| # | Fecha | Cambio | Resultado | Se queda |
|---|---|---|---|---|
| E71 | 27-dic | Solo lectura: secuencia de encendido de Android vs driver mainline | LCM stock sube GPIO34 y escribe 0x11=0x25; nuestro driver 0005 usaba 0x05/4095 | - |
| E72 | 27-dic | Backlight alineado con stock: 0x11=0x25, max 2047, bias 10 ms, probe-init | Kernel corre; 0x36 sin ACK (SGM); sin luz | no |
| E73 | 27-dic | HWEN (GPIO34) alto antes de probe-init | GPIO34 hi OK, 0x36 NOACK por bit-bang | no |
| E74 | 27-dic | Regulador va09 (0.9 V) boot-on en DTS | Riel presente; 0x36 sigue sin ACK | no |
| E75 | 27-dic | Arranque limpio sin tocar brillo (solo cache) | SGM por registro 0x00 no-PORV; OCP 0x14 ok; ACK_count=112 falso positivo mt65xx | no |
| E76 | 27-dic | Secuencia stock del panel (bias + reset GPIO45, solo rmp2103, kernel #23) | SGM sigue 0x00 no-PORV | no |
| E77 | 27-dic | Solo lectura: OCP a 5.5 V | OCP 0x14 = 6.0 V en mainline, igual que stock; 5.5 V daria 0x0f; no se aplica | - |
| E78 | 27-dic | Tactil (boot E76): FW_HX83102E_TXD.bin 131072 B en /lib/firmware | FW carga, sensing enabled, input1, sin warnings | si |
| E79 | 27-dic | Lector dd bs=16 | EINVAL (input_event arm64 = 24 B); sin datos | no |
| E80 | 27-dic | Lector dd bs=24 | Tactil validado con dedos en Alpine: 4000 eventos, 16 pulsaciones, X 14..1187, Y 811..1964 | si (lector) |
| E81 | 27-dic | TOUCH_FW dentro del initramfs pmOS | El probe inicial carga el firmware (boot E81) | si |
| E82 | 27-dic | Debugfs montado; HWEN GPIO34 salida real; panel preparado | 0x36 sigue NOACK | no |
| E83 | 27-dic | Bit-bang real con panel preparado | 0x36 NOACK con HWEN alto | no |
| E84 | 27-dic | REA Android: brillo normal por DCS 0x51 del panel; `has_backlight = true`; quitar `backlight = <&sgm_backlight>` | Imagen y control de brillo OK (DCS 0x51/0x52) | si |
| E85 | 27-dic | LUT exponencial stock (max normal 3604) en la backlight DCS | Verificada; imagen y brillo OK | si |
| E86 | 27-dic | Apagado stock 0x28/50ms/0x10/120ms | Reencendido falla (DCS NOP timeout -62); pantalla negra | no |
| E87 | 27-dic | blank=4 -> 0 sin leer actual_brightness con el panel apagado | Causa confirmada; ciclo OK | si |
| E88 | 27-dic | Driver: campos `prepared` y `last_brightness` (cache de brillo) | Ciclo 1 OK, ciclo 2 anomalo | si |
| E89 | 27-dic | 2 ciclos blank=4 -> leer apagado -> blank=0 | Fix confirmado; el commit no se cuelga | si |
| E90 | 27-dic | Causa del prepare espontaneo: poll de conectores DRM (`output_poll_execute`) a ~11.9 s | Cero timeouts; la pantalla vuelve sola | si |
| E91 | 27-dic | Apagado stock deep sleep sin gesto (0x28/40ms/0x10/70ms/0xB9/0xB1/10ms) | Ciclo limpio | si |
| E92 | 27-dic | Reanudacion con tiempos stock (0x11 -> 150 ms -> 0x29 -> 20 ms) | 2 ciclos limpios; "parpadeo 2 veces y volvio" | si |
| E93 | 27-dic | cheip-shell 0.6.42 sobre rootfs Cheip/Alpine (cache-e75) + initramfs pmOS + FW tactil; `cheip-conn.sh` sysinit sale rapido | Cheip OS visible; DCS 0x51/0x52 y brillo 1114->256, 3604->3584; tactil sin reaccion. El usuario pide reajustar tamano (SLINT_SCALE_FACTOR=3.33333) | si (montaje) |
| E94 | 27-dic | Diagnostico udev/libinput en cheip-shell | udev clasifica bien (ID_INPUT_TOUCHSCREEN=1); el shell abre event1 x2 y event0 x2; libinput cargado | - |
| E95 | 27-dic | Traza LD_PRELOAD v1 de libinput | 1 contexto (fd=21, seat0 rc=0), dispatch rc=0; llegan Touch reales (DOWN 57, UP 55, MOTION 323, FRAME 421) | - |
| E96 | 27-dic | Traza v2 de x/y_transformed + `SLINT_SCALE_FACTOR=2` | w=600 h=1000 siempre; x 184.5..587.5, y 11.0..996.0; HUD sale con teclas (keys.rs, evdev); el usuario ve la interfaz bien ajustada; tactil sin ir | si (escala 2) |
| E97 | 27/28-dic | Traza v3 (reloj ms, ioctl DRM, hilos, snapshots) + escala 2; logs NO extraidos | Cheip OS carga; el menu de reiniciar/apagar se cierra tocando -> el toque llega a Slint; la lectura del tactil empieza por el lado USB-C (abajo) y el otro extremo no responde. Hipotesis: eje Y invertido (`touchscreen-inverted-y`) | instrumentacion |
| E98 | 28-dic | Logs E97 recuperados; DTS sincronizado (sin backlight SGM, con regulator-va09) + `touchscreen-inverted-y` | E97: 224 ev/215 xy, identidad raw/2. E98: pantalla negra por DTS viejo. E98b: se ve Cheip OS; tactil "algo" pero destinos falsos (X 17..1165, Y 158..1979, 35 toques) | si (DTS sincronizado) |
| E99 | 28-dic | `touchscreen-inverted-x` + `touchscreen-inverted-y` en el nodo tactil | Usuario: "el tactil ahora mejoro bastante diria que ya funciona muy bien"; lag, sin wifi ni BT. Logs: 137 ev/82 xy, 53 toques, X 67..1180, Y 13..1989, gestos coherentes | si |
| E100 | 28-dic | Prueba limpia sin traza LD_PRELOAD ni lector raw | El lag de E99 era la instrumentacion; aun se nota lento con render por software. loadavg 0.00, sin errores | si |
| E101 | 28-dic | proc-supply en cci y cpu0..cpu7 (vproc12/vproc11) en DTS y patch 0007 | mediatek-cpufreq crea policy0 (500 MHz..1.8 GHz) y policy6 (850 MHz..2.0 GHz) con schedutil | si |
| E102 | 28-dic | `&gpu { mali-supply = <&mt6358_vgpu_reg>; status = "okay"; }` en DTS y patch 0007 | Panfrost registra card0/card1 y renderD128; femtovg falla por falta de libLLVM.so.23.1 | parcial |
| E103 | 28-dic | Anadir libLLVM.so.23.1 al rootfs | cheip-shell usa FemtoVG OpenGL, renderer GPU; usuario: "muy fluida! genial" | si |
| E104 | 28-dic | CPU en performance (policy0 y policy6); probar GPU fija | CPU 1.8/2.0 GHz fijos; GPU sube a 950 MHz a los ~17 s y se queda; 35-46 C | si |
| E105 | 28-dic | GPU min_freq=max_freq=950000000; quitar /lib/modules, /usr/share/X11 y weston | CPU performance, GPU fija a 950 MHz, 56 MiB libres; usuario: "muy fluida! genial". Se rompe xkbcommon | si |
| E106 | 28-dic | 12 modulos de conectividad + penny-wmtd-init/hci-up/bt-test + /usr/share/X11/xkb + cheip-conn E106 | Wi-Fi: wlan0, up rc=0, iw scan rc=0 con 24 BSS de 10 SSIDs. BT: hci0, HCI 5.1, inquiry y LE scan OK. Aviso cosmetico dev_addr_check. xkbcommon restaurado, 29.4 MiB libres | si (driver) |
| E109 | 28-dic | IIO simulado fijo a 90 grados + bind en /sys/bus/iio/devices + autorotate=1; Auto-rotate como interruptor manual | Logs: acelerometro en iio:device0, x=-1000 -> Some(90), screen at 90; al apagarse la pantalla -> 0. Sin confirmacion visual/tactil. Wi-Fi/BT sin probar | parcial |
| E111 | 28-dic | Diagnostico pasivo del tactil en horizontal: lector raw en C con reloj monotono, traza LD_PRELOAD de libinput y monitor | 85 down y 83 up en raw llegan a libinput; 133 xy coinciden a +-1 px (lag p50 7.8 ms, max 45.5 ms); siguen los avisos de lag (29-54 ms); con dedos apoyados el driver suelta y reabre tracking ids en el mismo punto | instrumentacion |
| E112 | 28-dic | Driver himax (patch 0006 con cabecera): diferir 20 ms el suelte de un frame vacio (num_points 0/0xff) y cancelarlo si llega un frame con puntos; cache sin traza LD_PRELOAD | 4 toques con 3 dedos a la vez, tracking ids 0..3 sin huecos, 0 pares up/down fantasma en el mismo punto (E111: 41 down en 8 s con pares a 8 ms); sin avisos de lag en la sesion corta; 0xED una vez; e2fsck limpio, 7091 bloques libres | si |

### E97: lo que falta del tactil

- El power-menu (`shell/ui/main.slint:974-1012`) solo se cierra con el TouchArea
  a pantalla completa del velo, con una pildora o con Power otra vez. Si se cerro
  tocando, el toque (DOWN+UP) llego a Slint y ejecuto un callback: la cadena
  libinput -> i-slint-core Touch -> TouchArea -> callback funciona.
- Queda el mapeo/orientacion: el driver 0006 reporta x/y con
  `touchscreen_report_pos()` (que aplica `touchscreen-inverted-x/y` y
  `touchscreen-swapped-x-y`), y el nodo tactil del patch 0007 no tiene ninguna
  de esas propiedades.
- Siguiente (E98): recuperar los logs de E97 (restaurar solo boot Android, sin
  tocar cache, y dd del cache), prueba controlada de orientacion y cambio unico
  `touchscreen-inverted-y` (o `inverted-x` / `swapped-x-y` si no).
- La tablet queda con boot E93 y cache E97 (Cheip OS); Android sin restaurar.

### E98: sincronizar el DTS y probar inverted-y

- E97 recuperado (solo boot Android, cache intacto): 224 eventos libinput,
  215 xy, w=600 h=1000, x 16.5..595.0, y 0.0..978.5; raw X 81..1190,
  Y 27..1952; la traza transformada es raw/2 (identidad), drm=0.
- Primer E98: pantalla negra. El DTS del repo tenia
  `backlight = <&sgm_backlight>` en `panel@0` y le faltaba
  `regulator-va09` (estado de E84/E92 en el arbol de kernel). Se sincronizo
  el DTS y el patch 0007 con el estado probado y se dejo
  `touchscreen-inverted-y`.
- E98b: el DTB difiere del E92 solo en `touchscreen-inverted-y`. Pantalla OK.
  Tactil: "funciona algo... muy mal, falsos positivos, y le das a un lugar y
  se abre algo que no corresponde". Logs: 68 ev/40 xy, raw 65536 B, 35 toques,
  X 17..1165, Y 158..1979. La pantalla negra posterior era suspension.
- Hallazgo: `compile-dts.sh` copia el DTS del repo sobre el arbol; si no esta
  sincronizado, el DTB cambia y la pantalla puede quedar negra.

### E99: inverted-x + inverted-y, tactil funcional

- Cambio unico: `touchscreen-inverted-x;` anadido tras
  `touchscreen-inverted-y;` en DTS y patch 0007. DTB E98b->E99: una linea.
- Boot E99 sha256 ac4e20cd...; cache E99 sha256 3e215f03... (bucle 110 s,
  dd count=8000, traza en /var/log/e97-trace.log porque la libreria lo
  hardcodea).
- Usuario: "el tactil ahora mejoro bastante diria que ya funciona muy bien, lo
  que si noto es el sistema muy lageado, wifi no va, bluethooth tampoco".
- Logs: shell pid 643 a t=8.12, fin t=121.12; 137 ev/82 xy; raw 98304 B,
  53 toques, X 67..1180, Y 13..1989, sin ABS_MT_SLOT; gestos coherentes por
  toda la pantalla; hilo haptic a partir de ~t=65.8 s.
- El lag encaja con la instrumentacion (LD_PRELOAD + dd raw + sync); Wi-Fi y
  Bluetooth siguen sin driver mainline (MT6631).
- Android restaurado despues (boot E72, boot_completed=1 a los 31 s); cache
  con rootfs E99.
- E100 confirmo que el lag de E99 era la instrumentacion, pero el render por
  software seguia lento.
- E101 (DTS): proc-supply en cci/cpus -> cpufreq con schedutil en dos
  dominios. E102 (DTS): Panfrost con mali-supply; el shell ya elige
  linuxkms-femtovg si existe /dev/dri/renderD128.
- E103: libLLVM.so.23.1 -> femtovg GPU, usuario "muy fluida! genial".
- E104: CPU performance. E105: GPU fija 950 MHz y recorte de rootfs (rompio
  xkbcommon); "muy fluida! genial" confirmado.
- E106: Wi-Fi y BT a nivel driver/firmware. Secuencia: insmod rfkill cfg80211
  pennyos_shim btif wmt_drv -> penny-wmtd-init -> insmod ecc kpp ecdh_generic
  bluetooth mtk_stp_hci wmt_chrdev_wifi wlan_drv_gen4m -> penny-hci-up ->
  penny-bt-test -> echo 1 > /dev/wmtWifi -> wlan0 -> up -> iw scan. hci0 con
  BD_ADDR 00:00:46:76:63:01, HCI 5.1, inquiry/LE ok; wlan0 MAC
  00:08:22:78:c5:fb, 24 BSS de 10 SSIDs. Aviso cosmetico dev_addr_check por
  el driver gen4m antiguo (no usa eth_hw_addr_set). xkb restaurado en
  /usr/share/X11/xkb; 7526 bloques libres.
- Autorotacion: Android usa el sensor hub SCP de MTK con firmware
  propietario (scp1/scp2, /dev/gsensor, sin nodos en i2c1 del DT vivo). No
  hay driver mainline; cheip-shell no encuentra acelerometro IIO. Pendiente
  decidir rotacion manual o horizontal por defecto.
- Logs: work-e100..work-e106/logs. Reportes en reportes/ (E100..E106 y
  autorotacion). Android restaurado tras E106 (boot E72, boot_completed=1 a
  los 31 s); el cache conserva el rootfs E106 (29.4 MiB libres).
- E107: capa de usuario Wi-Fi/BT (NetworkManager 1.58.1, BlueZ 5.88, dbus
  1.16.6, doas 6.8.2 y cheip-helper) sobre cache-e106; dbus y BlueZ OK, pero
  NM deja wlan0 unavailable y helper bt on devuelve 1. Reporte
  reportes/2026-12-28-wifi-bluetooth-e107.md.
- E108: causa de unavailable: dbus-daemon-launch-helper estaba en 0750 sin
  setuid y D-Bus no podia lanzar wpa_supplicant. Fix: 04750 root:messagebus,
  /var/run -> /run y helper bt on con "|| true". wlan0 pasa a disconnected
  (NM-MANAGED yes), nmcli rescan rc=0 y lista 28 redes; helper bt on rc=0 y
  controlador Powered yes. Pendiente probar conexion WPA y emparejamiento
  real. Reporte reportes/2026-12-28-wifi-bluetooth-e108.md.
- E109: horizontal por defecto sin recompilar cheip-shell. Se anade un IIO
  simulado en /usr/share/cheip-rmp2103/iio/iio:device0 (x=-1000, y=0, z=0),
  start-cheip.sh lo monta con bind sobre /sys/bus/iio/devices y siembra
  autorotate=1 en /.local/share/cheip/data.json. Auto-rotate screen queda como
  interruptor manual horizontal (on) / vertical (off). Logs: mount activo,
  accelerometer at iio:device0, x -1000 -> Some(90), screen at 90, luego
  screen at 0 al apagarse la pantalla por inactividad (~30 s). NM, BlueZ y
  wpa_supplicant siguen vivos; wlan0 disconnected, sin conexiones NM ni BT
  emparejados. El usuario no llego a probar orientacion, tactil, Wi-Fi ni BT
  y dejo la tablet en fastboot. e2fsck limpio, 7229 bloques libres.
  Reporte reportes/2026-12-28-orientacion-horizontal-e109.md. Android
  restaurado (boot E72, boot_completed=1 a los 12 s); cache con rootfs E109.
- E110: red USB por configfs. /usr/local/bin/usb-net.sh desliga g_serial
  (gadget.0) del bus gadget, monta configfs y crea el gadget cheip
  (1d6b:0104) con ACM (ttyGS0) y ECM (usb0) en el UDC musb-hdrc.5.auto;
  usb0 con MAC 02:1a:7d:da:71:01 y 10.42.0.1/24. Host: lsusb ve 1d6b:0104,
  interfaz enx021a7dda7102, ping IPv6 link-local a fe80::1a:7dff:feda:7101
  4/4 y 3/3 (0.25-0.67 ms), SSH llega a Dropbear (Permission denied
  publickey,password); monitor en tablet: carrier=1, udc configured, vecino
  REACHABLE/STALE y trafico rx/tx. Aviso cosmetico "write error: Invalid
  argument" al montar configfs; no hay DHCP en la tablet (NM del host se
  queda en getting IP configuration); ttyACM0 root:dialout 0660 (ACM sin
  probar). e2fsck limpio, 7227 bloques libres. Reporte
  reportes/2026-12-28-usb-networking-e110.md. Android restaurado (boot E72,
  boot_completed=1 a los 12 s); cache con rootfs E110.
- Usuario tras E110: "la rotacion de la tablet ya va, wifi ok, bluethooth ok,
  pero el tactil note ligeras fallas, en el medio superior, estando en
  horizontal". Horizontal confirmado; Auto-rotate alterna screen at 90/0 en
  los logs. Wi-Fi/BT reportados ok por el usuario pero sin asociacion WPA ni
  pairing en los logs (wlan0 disconnected, sin perfiles NM, solo "tv"
  Paired: no). Tactil: avisos libinput "event processing lagging behind by
  21-46ms" y rate limit en cheip-shell.log.
- Siguiente (E111): investigar el tactil en horizontal (fallas leves en la
  zona media superior) con diagnostico pasivo de eventos y coordenadas;
  pedir log de WPA/pairing si se prueba de nuevo.
- E111: diagnostico pasivo del tactil en horizontal. Rootfs E111 = cache E110
  + e111-touchlog (lector raw de event1, C estatico, CLOCK_MONOTONIC),
  e111-diag.sh (inittab, monitor de uptime/bytes/loadavg/dmesg y sync) y
  /usr/lib/cheip-input-trace.so con LD_PRELOAD en start-cheip.sh. Inodo 12
  reservado por e2fsck: s_first_ino 13 -> escribir -> 11, e2fsck limpio.
  Logs: 200.77 s, 5317 eventos raw (85 down, 83 up, 65 trazos) y traza
  libinput 85/83/52 + 133 xy. Las 133 xy coinciden con raw a +-1 px; lag
  p50 7.8 ms (down), p90 36 ms, max 45.5 ms. Zona media superior (tx
  180..820, ty<260): 8 down entre t=14.5 y 34.9 s, todos llegan a libinput.
  Siguen los 5 avisos de lag de 29-54 ms y el rate limit (igual que E110);
  el backend del shell renderiza y espera page flip en el hilo del bucle de
  eventos. Bloque final con 2-3 dedos apoyados: 41 down; cada pocos cientos
  de ms un frame con TRACKING_ID -1 y BTN_TOUCH 0 y 8 ms despues down de
  nuevo con tracking id nuevo en el mismo punto; el driver himax procesa
  como 0 contactos los eventos con num_points 0/0xff. 0xED una vez a t=1.575
  s; sin errores de checksum. Usuario: "El tactil funciona mejor ahora, y
  las camaras tampoco funcionan". e2fsck limpio, 7087 bloques libres.
  Reporte reportes/2026-12-28-tactil-horizontal-e111.md. Android restaurado
  (boot E72, boot_completed=1 a los 8 s); cache con rootfs E111.
- Siguiente (E112): quitar los up/down fantasma del tactil con dedos
  apoyados (driver himax: diferir o ignorar un frame vacio aislado). El lag
  de libinput (29-54 ms) necesita cambio en el shell (render/page flip
  asincrono) y queda para otro experimento.
- E112: tactil himax con dedos apoyados. Patch 0006 actualizado (con
  cabecera): struct con spinlock, delayed_work y touch_active; un frame con 0
  puntos (num_points 0x00/0xff) ya no suelta: si hay toque activo programa
  release_work a 20 ms; un frame con puntos cancela el trabajo y reporta; el
  trabajo solo suelta si touch_active sigue activo. input_mt_sync_frame e
  input_sync bajo el lock; remove() cancela el trabajo. Kernel recompilado
  con Image 46.828.032 B (sha256 4d86cbdc...b43) y boot-rmp2103-e112.img
  17.686.528 B (sha256 72016db0...a8c), ramdisk y DTB de E102. Cache E112 =
  E111 sin /usr/lib/cheip-input-trace.so y con start-cheip.sh de E110 (sin
  LD_PRELOAD), manteniendo e111-touchlog y e111-diag.sh; s_first_ino 13->11,
  e2fsck limpio, 7091 bloques libres. Logs: uptime 317 s, touchlog 4.92 s
  (t=309.744 s), 1168 eventos, 218 frames SYN; 4 down y 4 up, tracking ids
  0..3 sin huecos, max 3 dedos a la vez; 0 pares up/down fantasma <=50 ms y
  ninguna reapertura en el mismo slot (E111: 41 down en 8 s con pares a 8 ms).
  Zonas: tid0 (564..644,485..534), tid1 (888..933,62..100), tid2
  (279..284,86..100), tid3 (21..42,55..80). cheip-shell.log sin avisos de lag
  en esta sesion corta; sin e97-trace.log. dmesg: input1 y firmware OK, 0xED
  una vez a t=0.797 s, sin errores de checksum. Usuario: "Probado, en
  fastboot" y despues "mucho mejor, seguimos": confirma la mejora con dedos
  apoyados. Reporte reportes/2026-12-28-tactil-dedos-apoyados-e112.md.
  Android restaurado (boot E72, boot_completed=1 a los 18 s); cache con
  rootfs E112.
- Siguiente (E113): lag de libinput en el shell (29-54 ms en E110/E111): el
  backend renderiza y espera el page flip (drmoutput.rs wait_for_page_flip)
  en el hilo del bucle de eventos; sacar render/page flip del hilo o hacerlo
  asincrono para que libinput.dispatch no espere.
- E113: shell con page flip asincrono en el backend vendor
  i-slint-backend-linuxkms-1.19.1 (calloop_backend.rs, drmoutput.rs,
  fullscreenwindowadapter.rs y renderer/femtovg.rs): DisplayEventSource
  calloop sobre el fd DRM, page_flip_pending/process_page_flip, swap_buffers
  sin wait_for_page_flip y salto de dibujo mientras hay un flip pendiente.
  Binario cheip-shell 63405160 B (sha256 ca0fd2c5...); caches
  work-e113/cache-e113.img (sha256 02143c7e...),
  work-e113e/cache-e113e.img (0e872ea3...) y work-e113f/cache-e113f.img
  (dd5f7d69...); boot E112 en todas. Logs: E113 (logs/, logs2/) backend
  linuxkms-femtovg, 12 flips flipped=true y 0 errores; E113d (logs3/) anade
  sonda pasiva glReadPixels y diag con IPv4 192.168.7.2/24: GL no negro
  (nonblack=1200, err=0), DSI enabled/connected, plane-0 fb 77/78 rotando,
  bl_power 0->4 a los ~55 s por timeout de 30 s. E113e (work-e113e/logs1/)
  con screen_timeout=5: 38 muestras hasta 759.78 s, bl_power 0 hasta
  t=216.21, 4 y de vuelta a 0 en t=578.59 (Power dos veces), DSI/DRM/GL
  activos; usuario: "Sigue negra". E113f control (work-e113f/logs1/):
  binario shell E112 (6f8ae74d...) con el mismo start-cheip de E113e
  (LD_PRELOAD de E111, screen_timeout=5 y diag) y SSH: shell activo,
  bl_power=0, brightness=2048, DSI enabled/connected, plane-0 fb=79;
  usuario: "sigue en negra y por hoy acabamos". El control no era cache E112
  limpia. E113 no se confirma; la pantalla negra no esta demostrada como
  causa del page flip. Parche en work-e113/e113-page-flip-async.patch
  (sha256 40c9c61b..., 354 lineas); vendor revertido a HEAD. Reporte
  reportes/2026-12-29-e113-page-flip-asincrono.md. Android restaurado (boot
  E72, boot_completed=1); cache con la imagen de control E113f.
- E114: copia exacta de cache E112 (f24f3dd0...) + boot E112
  (72016db0...), sin cambios; pantalla negra. Descarta que la causa fueran
  los cambios de E113 (page flip, LD_PRELOAD o start-cheip).
- E115: cache E114 + /root/.ssh/authorized_keys + IPv4 192.168.7.2/24 en
  usb-net.sh; e2fsck limpio, SSH root OK. En vivo: shell activo, DSI
  enabled/connected, crtc-0 active=1, plane-0 con fb del shell, clocks DSI
  y reguladores lcd-1v8/vpos/vneg encendidos, gpio 33/35/45/107 hi. Solo
  existe backlight sgm37604a; forzar bl_power=0, brightness=2048/4095 y
  GPIO34 hi (y probar 0x10=0x1f, 0x11=0x25 stock por I2C) no da luz: el
  usuario ve "Todo negro". Android E72 se ve en la misma tablet.
- E116: causa encontrada: el patch 0004 del repo no tenia los cambios de
  pantalla de E76-E92 (stock_sequence, has_backlight, LUT y prepared); el
  kernel E112 recompilado desde el repo no registro el backlight DCS
  14014000.dsi.0. Kernel E116 desde ~/mt6768 (pantalla DCS+LUT) con el
  driver tactil E112: Image c3822a66..., boot 537974a1.... En vivo:
  14014000.dsi.0 max=4095, br=4095, act=3840, pwr=0; gpio 33/34/35/45/107
  hi; shell normal. Usuario: "Si, se ve la interfaz". Patch 0004
  actualizado (sha512 75fb6de7...) y APKBUILD corregido.
- Siguiente (E117): repetir el page flip asincrono de E113 sobre el kernel
  E116 (sin sonda ni LD_PRELOAD) y medir el lag de libinput.
- E118: sensores de camara identificados en Android vivo: trasera
  hi846a_mipi_raw (id 0x4608) en i2c2, 4 lanes, MCLK 24 MHz; frontal
  gc08a3b_mipi_raw (id 0x8a3) en i2c4, 4 lanes, MCLK 26 MHz; ambos
  3264x2448. dtbo: cam0 MCLK GPIO99/reset GPIO97 (vcama1), cam1 MCLK
  GPIO100/reset GPIO102 (vcama2), ambos con vcamd y vcamio. El vendor
  trae hi846a/b y gc08a3a/b (no sc800). Mainline tiene drivers hi846 y
  gc08a3 pero desactivados, y falta el host MTK de camara y libcamera.
  Datos en datos/2026-12-30-e118-android-camaras/. Reporte
  reportes/2026-12-30-camaras-sensores-e118.md. Android restaurado a
  Cheip OS E116.
