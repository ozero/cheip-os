# E110 - Red USB por configfs (ACM + ECM)

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e110/logs/
- Montaje: boot E102 + cache work-e110/cache-e110.img (sha256
  6b4257310da1ba2ade494c213223628ce3e382bd7ef15a4c08297e9e18aa5077).
- Base: cache E109.

## Cambio funcional
- /usr/local/bin/usb-net.sh (0755 root) y linea
  ::sysinit:/usr/local/bin/usb-net.sh en /etc/inittab.
- El script desliga el gadget legacy g_serial del bus gadget (escribe
  gadget.0 en /sys/bus/gadget/devices/gadget.0/driver/unbind), monta
  configfs en /sys/kernel/config y crea el gadget cheip:
  - idVendor 0x1d6b, idProduct 0x0104, bcdDevice 0x0100, bcdUSB 0x0200.
  - Funciones acm.GS0 (ttyGS0) y ecm.usb0 (usb0) en configs/c.1.
  - ECM con dev_addr 02:1a:7d:da:71:01, host_addr 02:1a:7d:da:71:02 e
    ifname usb0.
  - Enlace con el UDC musb-hdrc.5.auto.
- Tras crear usb0: ip link set usb0 up, ip addr add 10.42.0.1/24 y un
  monitor de 30 iteraciones cada 10 s en /var/log/e110-usb.log.

## Resultado (tablet y host)
- Tablet, /var/log/e110-usb.log: unbind gadget.0 driver=g_serial rc=0;
  mount configfs rc=0; funciones acm.GS0 y ecm.usb0; link config rc=0;
  bind UDC=musb-hdrc.5.auto rc=0; udc state=configured;
  net: lo usb0, ttyGS0=si; ip link up rc=0; ip addr add rc=0;
  usb0 mac=02:1a:7d:da:71:01 oper=up carrier=1;
  ip4 10.42.0.1/24; ip6 fe80::1a:7dff:feda:7101/64.
- Monitor de la tablet (30 iteraciones, t=16..306): usb0 sigue oper=up
  carrier=1 y el UDC en configured. Los contadores suben con el ping
  (por ejemplo 113 paquetes rx y 32 tx al final) y el vecino
  fe80::1dd3:675d:a3bf:23d1 (02:1a:7d:da:71:02) aparece REACHABLE y
  luego STALE.
- Host: lsusb ve 1d6b:0104 Linux Foundation Multifunction Composite
  Gadget; la interfaz enx021a7dda7102 queda UP con IPv6 link-local
  fe80::1dd3:675d:a3bf:23d1/64. ping -6 -I enx021a7dda7102
  fe80::1a:7dff:feda:7101 da 4/4 y luego 3/3, RTT 0.25-0.67 ms.
  SSH a Dropbear llega y responde Permission denied (publickey,password):
  hay red hasta el puerto 22, sin credenciales probadas.
- Avisos: al montar configfs sale "sh: write error: Invalid argument"
  (cosmetico, el gadget funciona). No hay servidor DHCP en la tablet, asi
  que NetworkManager del host se queda en "connecting (getting IP
  configuration)" y la prueba usa IPv6 link-local. /dev/ttyACM0 del host
  es root:dialout 0660 sin ACL y el usuario no esta en dialout: la consola
  ACM no se probo sin root.
- Siguen los avisos cosmeticos de E108: WARN dev_addr_check al registrar
  wlan0/wlan1 y "python3: not found" en la linea 886 de cheip-helper.

## Confirmacion del usuario (E110)
- Usuario: "la rotacion de la tablet ya va, wifi ok, bluethooth ok, pero
  el tactil note ligeras fallas, en el medio superior, estando en
  horizontal".
- Rotacion: confirmada visualmente; E109 queda validada. En la sesion
  E110 el monitor ve la shell alternar "rotate: screen at 90" y "screen
  at 0" varias veces (interruptor Auto-rotate screen) y el log registra
  "recents: picture of settings 2000x1200, lit 100%".
- Wi-Fi y Bluetooth: el usuario los da por buenos. Los logs de esta
  sesion no muestran asociacion WPA ni emparejamiento: wlan0 sigue
  disconnected en todas las muestras (i=2..18), no hay perfiles en
  /cache/etc/NetworkManager/system-connections y el unico dispositivo BT
  visto es "tv" 38:E7:C0:24:EC:18 con Paired: no (i=6 y 7). Se anota como
  reportado por el usuario y pendiente de log persistido.
- Tactil en horizontal: ligeras fallas en la zona media superior.
  /var/log/cheip-shell.log muestra avisos de libinput "event1 - Himax
  HX83102E Touchscreen: client bug: event processing lagging behind by
  46ms / 29ms / 21ms / 45ms" y luego "log rate limit exceeded". Siguiente
  experimento E111.

## Cierre
- Espacio: 7227 bloques libres (28.2 MiB), e2fsck -fn rc=0. Para
  construir la imagen se libero el inodo 12 (orphan file de E109) en la
  copia antes de debugfs; e2fsck -fy limpio solo ese bit.
- Android restaurado: boot E72, boot_completed=1 a los 12 s. Cache con el
  rootfs E110; logs extraidos a work-e110/logs/.

## Pendiente
- E111: investigar el tactil en horizontal (fallas leves en la zona media
  superior) y los avisos de lag de libinput.
- Wi-Fi/BT: conseguir evidencia en log de una conexion WPA real y de un
  emparejamiento (sin exponer claves).
- Red USB: servidor DHCP o IP fija en el host, consola ACM (ttyACM0
  0660 root:dialout), quitar el aviso cosmetico de configfs.
