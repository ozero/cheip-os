# Progreso del port: realme Pad RMP2103

Que he intentado en cada fase, que paso, que fallo y que queda. El detalle
esta en `experimentos.md` (E1..E116) y en `reportes/` (un informe por
experimento desde E71). Las fotos estan en `evidencias/`.

## Fases

| Fase | Experimentos | Que intente | Que paso | Estado |
|---|---|---|---|---|
| Arranque | E1..E16 | Meter un kernel mainline en `boot` con el `dtb` propio y el formato que espera `lk` | El `dtb` de fabrica pasaba y el mio no. Con `mt6768-realme-rmp2103-lk-compat.dtsi` (simbolos y reserved-memory que pide el dtbo), sin `ramoops` y con el nodo SCP en `disabled`, `lk` salta al kernel | Hecho, base del port |
| Consola y disco | E17..E23 | Ver algo del arranque y guardar el log | El PMIC necesita su IRQ de GPIO 144. Con `MUSB_PIO_ONLY` sale el COM USB (g_serial). El eMMC necesita los pines y el DVFSRC. Con `pstore_blk` en `expdb` se recupera el log completo | Hecho |
| Pantalla | E24..E26 | Enlazar DSI, OVL y el panel | `mipi_tx0` en `okay`, parche de `mtk-dvfsrc` y el panel HX83 en `panel-himax-hx83102`. `fb0` registrado y sin aviso de 60 Hz | Hecho (sin luz todavia) |
| Tactil, driver | E27..E32 | Driver Himax HX83102E en SPI2 y firmware | Faltaba `mediatek,pad-select` en `spi2`. Despues el firmware carga y el driver entrega eventos reales de toque. El evento `0xED` se recupera recargando el firmware | Hecho |
| Watchdog y rootfs | E33..E36 | Evitar el reinicio a los 31 s y arrancar desde `cache` | El watchdog se apaga con `WDIOS_DISABLECARD` y borrando el bit 16 de `MTK_WDT_REQ_MODE`. El init hace `switch_root` al rootfs ext4 de `cache` | Hecho |
| Tarjeta y otros | E37..E70 | Wi-Fi, Bluetooth, audio, carga, USB, I2C del SGM | El SGM37604A no contesta en I2C (varios buses, bit-bang, OCP, riel). La pantalla sigue negra porque el brillo no era por ahi. Wi-Fi/BT no tienen driver | Sin avance firme; se deja el SGM |
| Luz | E71..E92 | Secuencia de encendido del panel y brillo | Android 11 usa el brillo DCS del panel (0x51/0x52), no el SGM. Se anade LUT exponencial stock (max normal 3604) y las secuencias de deep sleep stock. Dos ciclos apagado/encendido limpios y la pantalla se ve | Hecho |
| Cheip OS | E93..E99 | cheip-shell 0.6.42 sobre rootfs Alpine/Cheip aarch64 en `cache` y orientacion del tactil | La shell arranca, pinta a 1200x2000 y la escala 2 se ve bien. Teclas Volume y Power funcionan por evdev. El tactil llega a Slint (E97). E98 sincroniza el DTS con el arbol probado (quito el backlight SGM y anadio `regulator-va09`) y con `touchscreen-inverted-y` el eje vertical cuadra pero los destinos fallan. E99 anade `touchscreen-inverted-x`: el usuario confirma que el tactil funciona muy bien. La prueba iba con traza LD_PRELOAD y lector raw, que anaden lag. Wi-Fi/BT (MT6631) siguen sin driver | Cheip OS carga; pantalla y tactil funcionan |
| Fluidez y red | E100..E108 | Quitar instrumentacion, cpufreq (E101), Panfrost (E102), libLLVM y femtovg (E103), CPU performance (E104), GPU fija 950 MHz (E105), Wi-Fi/BT driver (E106) y capa de usuario Wi-Fi/BT (E107-E108) | La fluidez pasa de software lento a GPU con CPU a tope: el usuario confirma "muy fluida! genial" en E103 y E105. E101 da cpufreq en dos dominios (schedutil); E102 da card0/card1 y renderD128. E106: `wlan0` sube, `iw scan` da 24 BSS de 10 SSIDs; `hci0`, HCI 5.1, inquiry y LE scan OK. E107 anade NetworkManager 1.58.1, BlueZ 5.88, dbus y doas/cheip-helper. E108 arregla el helper setuid de D-Bus y el helper bt: wlan0 pasa a disconnected (NM-MANAGED yes), `nmcli device wifi rescan` rc=0 y lista 28 redes; `helper bt on` rc=0 y controlador Powered yes. Queda probar conexion WPA y emparejamiento real | GPU y capa de red/BT funcionan; conexion real pendiente |
| Orientacion | E109 | Poner horizontal por defecto sin recompilar cheip-shell: IIO simulado fijo a 90 y autorotate=1; Auto-rotate screen como interruptor manual | Logs: bind activo en /sys/bus/iio/devices, acelerometro en iio:device0, x=-1000 -> Some(90), screen at 90; al apagarse la pantalla por inactividad -> 0. En E110 el usuario confirma que la rotacion ya va; los logs ven screen at 90/0 alternando con el interruptor. Wi-Fi/BT: el usuario los da por buenos, pero sin conexion WPA ni pairing en los logs. Tactil en horizontal con ligeras fallas en la zona media superior | Horizontal confirmado; tactil en horizontal con fallas leves (E111) |
| Red USB | E110 | Gadget compuesto ACM (ttyGS0) + ECM (usb0) por configfs en el UDC musb-hdrc, desligando antes g_serial | Tablet: unbind g_serial rc=0, bind UDC rc=0, state=configured, usb0 up carrier=1, 10.42.0.1/24 y IPv6 link-local. Host: lsusb ve 1d6b:0104, enx021a7dda7102, ping IPv6 4/4 y 3/3 (0.25-0.67 ms), SSH llega a Dropbear (pide autenticacion). Monitor tablet: vecino REACHABLE/STALE y trafico rx/tx. Sin DHCP en la tablet ni consola ACM probada | Hecho: ping y SSH llegan; falta DHCP/ACM y pulir avisos |
| Tactil horizontal | E111 | Diagnostico pasivo del tactil en horizontal: lector raw de event1, traza LD_PRELOAD de libinput y monitor de tiempos | Sin perdida de toques en libinput: 85 down y 83 up en raw llegan a libinput, 133 xy coinciden a +-1 px, lag p50 7.8 ms y max 45.5 ms. Siguen los avisos de lag (29-54 ms). Con dedos apoyados el driver himax suelta y reabre los tracking ids cada pocos cientos de ms. Usuario: "El tactil funciona mejor ahora, y las camaras tampoco funcionan" | parcial |
| Tactil dedos apoyados | E112 | Driver himax (patch 0006 con cabecera): diferir 20 ms el suelte de un frame vacio (num_points 0/0xff) y cancelarlo si llega un frame con puntos; cache sin traza LD_PRELOAD | 4 toques con hasta 3 dedos a la vez, tracking ids 0..3 sin huecos, 0 pares up/down fantasma (E111 tenia 41 down en 8 s y reaperturas a 8 ms); sesion de 4.9 s sin avisos de lag; 0xED una vez; e2fsck limpio, 7091 bloques libres. Usuario: "mucho mejor, seguimos" | si |
| Shell sin lag | E113 | Page flip asincrono en el backend vendor del shell (DisplayEventSource calloop, page_flip_pending, swap_buffers sin espera) y diagnostico pasivo (glReadPixels, DRM, backlight) | El shell pinta con flips flipped=true y GL no negro; DSI/DRM activos y bl_power=0 con screen_timeout=5. La pantalla negra de E113 no era del page flip: E116 demostro que al kernel E112 le faltaba el brillo DCS por el patch 0004 incompleto. Parche vendor guardado fuera del repo y revertido | no confirmado |
| Pantalla negra | E114..E116 | Aislar la pantalla negra con cache/boot E112 exactos, SSH y backlight forzado; revisar el kernel y el patch del panel | E114 (cache y boot E112 exactos) y E115 (SSH, IPv4 y backlight forzado) siguen negros; Android E72 se ve. E116: patch 0004 sin has_backlight/secuencia stock/LUT; el kernel E112 solo tenia sgm37604a (sin ACK en I2C). Kernel E116 desde ~/mt6768 con tactil E112 registra 14014000.dsi.0 (4095/3840) y el usuario confirma "Si, se ve la interfaz". Patch 0004 y APKBUILD actualizados | hecho |

## Que fallo y por que

- El `dtb` propio no pasaba por `lk` hasta anadir los simbolos que pide el dtbo
  y quitar `ramoops` (chocaba con la reserva de `lk`).
- El PMIC `mt6358` reventaba sin la IRQ de GPIO 144.
- El SPI no creaba el hijo del tactil sin `mediatek,pad-select`.
- El SGM37604A nunca da ACK en I2C. El brillo real es DCS del panel.
- El primer `cheip-conn.sh` bloqueaba el init; se dejo en segundo plano.
- El tactil se leia al reves. El driver usa `touchscreen_report_pos()`, que
  respeta `touchscreen-inverted-x/y` y `touchscreen-swapped-x-y`; el nodo
  tactil del patch 0007 no tenia ninguna y hacian falta las dos: inverted-y
  (E98) e inverted-x (E99).
- E98 salio con pantalla negra porque el DTS del repo estaba desincronizado
  respecto al arbol de kernel probado (tenia `backlight = <&sgm_backlight>` en
  `panel@0` y le faltaba `regulator-va09`). `compile-dts.sh` copia el DTS
  del repo encima: el repo debe ser la fuente de verdad y compararse con el DTB
  probado antes de flashear.
- El lag de E99 era la instrumentacion (E100): sin traza desaparece, pero el
  render por software seguia lento.
- E102 fallo al abrir dri: faltaba `libLLVM.so.23.1` (lo pide
  `libgallium-26.3.1.so`). E103 lo mete en `/usr/lib` y el shell usa
  FemtoVG con GPU.
- E105 quito `/usr/share/X11` y rompio xkbcommon (`rules/evdev`); E106
  devuelve `/usr/share/X11/xkb`.
- En E106 el driver gen4m antiguo asigna `dev->dev_addr` sin
  `eth_hw_addr_set`; sale un WARN de `dev_addr_check` al subir `wlan0`, pero
  sube y escanea igual.
- El orden de modulos importa: `penny-wmtd-init` justo despues de `wmt_drv` y
  antes de `mtk_stp_hci`/`wlan_drv_gen4m`.
- E107 dejo `wlan0` unavailable porque NetworkManager 1.58 activa
  `wpa_supplicant` por D-Bus y `/usr/libexec/dbus-daemon-launch-helper`
  habia quedado en 0750 sin setuid al extraer los paquetes. E108 lo pone en
  04750 root:messagebus y anade `/var/run -> /run`.
- `helper bt on` devolvia 1 sin `/var/lib/cheip/devname` porque el test
  `[ -s ... ] && system-alias` era la ultima orden; E108 anade `|| true`.
- Autorotacion: Android usa el sensor hub SCP de MediaTek con firmware
  propietario (`scp1/scp2`, `/dev/gsensor`, nodos de sensores fuera del DT
  de i2c1). No hay driver mainline; la shell no encuentra acelerometro IIO.
  E109 lo rodea con un IIO simulado fijo a 90 grados y `autorotate=1`; no es
  autorotacion real.
- E109 reutilizaba el inodo 12 (orphan file de E108) al construir con
  `debugfs` y `e2fsck` borraba el arbol nuevo; se libero el inodo 12 en una
  copia antes de `debugfs` y `e2fsck -fy` limpio solo ese bit.
- E110: el kernel trae g_serial atado al UDC musb-hdrc y al arrancar avisa
  "couldn't find an available UDC"; el gadget de configfs no enlaza mientras
  g_serial siga ahi. Se desliga escribiendo gadget.0 en
  /sys/bus/gadget/devices/gadget.0/driver/unbind y luego se enlaza el UDC.
- E110: al montar configfs sale "write error: Invalid argument" (cosmetico, el
  gadget funciona). No hay servidor DHCP en la tablet, asi que NetworkManager
  del host se queda en "getting IP configuration" y la prueba usa IPv6
  link-local. /dev/ttyACM0 del host es root:dialout 0660 y el usuario no esta
  en dialout: la consola ACM no se probo sin root.
- Tactil en horizontal (E110): el usuario nota ligeras fallas en la zona media
  superior; cheip-shell.log tiene avisos de libinput "event processing lagging
  behind by 21-46ms" y luego "log rate limit exceeded". Hipotesis abiertas:
  mapeo/rotacion del tactil o lag del cliente; E111 lo investiga con
  diagnostico pasivo.
- E112: al recompilar el kernel el host no tenia flex, bison, m4, bc ni
  libssl-dev (se extrajeron .deb en /tmp/opencode/toolchain) y extract-cert
  fallo enlazando libcrypto.a; con libcrypto.so.3 del host enlazado en el
  toolchain compilo. La sesion de prueba solo tuvo 4.92 s de toques (4
  toques) porque la tablet estuvo inactiva hasta el final; aun asi incluye
  mantener dedos y 3 dedos a la vez.
- E111: el mapeo no falla (133 xy raw/libinput coinciden a +-1 px y no se
  pierde ningun down en la zona media superior), pero los avisos de lag
  siguen (29-54 ms). El backend del shell renderiza y espera el page flip
  (drmoutput.rs wait_for_page_flip) en el hilo del bucle de eventos: mientras
  dibuja no atiende libinput. Con dedos apoyados hay up/down fantasma: el
  driver himax convierte en "soltar todo" un evento con 0 puntos (num_points
  0x00/0xff) y libinput ve TRACKING_ID -1 y down nuevo 8 ms despues en el
  mismo punto. El usuario dice que el tactil va mejor, pero no hay cambio
  funcional en E111 que lo explique.
- E113: la pantalla se vio negra con el page flip asincrono y tambien con el
  control de shell E112. El control usaba el start-cheip de E113e (con
  LD_PRELOAD de la traza de E111, screen_timeout=5 y diag), asi que no
  descarta ni confirma E113. E114 (cache y boot E112 exactos) y E115 (SSH e
  IPv4, backlight forzado por sysfs) siguieron negros; Android E72 se vio
  bien. E116 encontro la causa: el patch 0004 del repo no tenia los cambios
  de pantalla de E76-E92 (has_backlight, secuencia stock, LUT, prepared) y
  el kernel E112 recompilado desde el repo no registraba el backlight DCS.
  El kernel E116 desde ~/mt6768 con el tactil E112 y el patch 0004
  actualizado muestra la interfaz (usuario: "Si, se ve la interfaz"). El
  parche vendor de E113 sigue en work-e113/e113-page-flip-async.patch y no
  se commitea.

## Que queda

0. Camaras (E118): sensores identificados en Android vivo: trasera
   hi846a_mipi_raw (id 0x4608) en i2c2 con MCLK 24 MHz y reset GPIO97;
   frontal gc08a3b_mipi_raw (id 0x8a3) en i2c4 con MCLK 26 MHz y reset
   GPIO102. Siguiente (E119): probar el probe de los sensores en
   mainline con nodos DT, pinctrl, reguladores y drivers hi846/gc08a3;
   despues portar PHY CSI-2, seninf, CAMSV y libcamera.
1. Page flip asincrono (E113, sin confirmar): repetirlo sobre E116 sin
   sonda ni LD_PRELOAD y medir el lag de libinput (29-54 ms en E110/E111).
2. Wi-Fi/BT: el usuario los da por buenos, pero falta log de una conexion
   WPA real y de un emparejamiento (SSID y clave se escriben solo en la
   tablet, no en el chat).
3. Red USB: servidor DHCP o IP fija en el host, consola ACM (ttyACM0
   0660 root:dialout), quitar el aviso cosmetico de configfs y dejar el
   gadget como parte de la instalacion estandar.
4. Autorotacion automatica: sin driver SCP no hay; E109 deja horizontal por
   defecto con interruptor manual, ya confirmado por el usuario.
5. Carga (SGM41510 y WT6670F), audio, suspend y camara.
6. Instalacion estandar de `install.json` con la imagen de sistema, que no se
   ha probado de principio a fin. El build aarch64 en la nube todavia no esta
   verde; las pruebas usan un rootfs local en `cache`.

## Estado de la tablet

La tablet esta en Cheip OS E116: boot `work-e116/boot-rmp2103-e116.img`
(sha256 537974a1...) y cache E115 (`work-e115/cache-e115.img`, modificada en
runtime con screen_timeout=5 y prefs de usuario). Para volver desde fastboot:
flashear ese boot y esa cache. Android E72 se probo visible en E114/E115.
