# E106 - Wi-Fi y Bluetooth a nivel de driver

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e106/logs/
- Montaje: boot E102 + cache work-e106/cache-e106.img (sha256
  c534c5f4120d542905d7a3a61953a97ef021ffb27205dd9e5b73ff747885925a).
- Cambio funcional: anadir 12 modulos de conectividad (rfkill, cfg80211,
  pennyos_shim, btif, wmt_drv, ecc, kpp, ecdh_generic, bluetooth,
  mtk_stp_hci, wmt_chrdev_wifi, wlan_drv_gen4m; 20.9 MB), las herramientas
  /etc/penny-wmtd-init, penny-hci-up, penny-bt-test y el arbol
  /usr/share/X11/xkb. cheip-conn.sh de E106 hace la secuencia en segundo
  plano con log en /var/log/e106-conn.log.

## Secuencia que funciona
1. insmod rfkill cfg80211 pennyos_shim btif wmt_drv
2. /etc/penny-wmtd-init (rc=0)
3. insmod ecc kpp ecdh_generic bluetooth mtk_stp_hci wmt_chrdev_wifi
   wlan_drv_gen4m
4. /etc/penny-hci-up (rc=0) y /etc/penny-bt-test (rc=0)
5. echo 1 > /dev/wmtWifi, esperar wlan0, ip link set wlan0 up,
   iw dev wlan0 scan

No hizo falta cargar bt_drv.ko ni poner MAC local.

## Resultado
- Bluetooth: hci0 creado. HCIDEVUP da errno 114 al principio porque ya
  subio solo; penny-hci-up lo baja y lo sube ok. BD_ADDR 00:00:46:76:63:01,
  HCI 5.1, manufacturer 0x0046 MediaTek. Inquiry y LE scan responden.
- Wi-Fi: wlan0 creado al instante, MAC 00:08:22:78:c5:fb, up rc=0, rfkill
  sin bloqueo. iw dev wlan0 scan rc=0 con 24 BSS de 10 SSIDs (MOVISTAR_1824,
  Livebox7-88BF, Vic-*, etc.).
- xkbcommon vuelve a cargar. 7526 bloques libres (29.4 MiB). e2fsck limpio.
- Aviso cosmetico al subir wlan0: "WARNING: net/core/dev_addr_lists.c:693
  at dev_addr_check". El driver gen4m antiguo asigna dev->dev_addr sin
  actualizar el shadow (no usa eth_hw_addr_set). No bloquea up ni scan.

## Pendiente (E107)
- La shell usa NetworkManager (nmcli), BlueZ (bluetoothctl) y
  doas /usr/libexec/cheip/cheip-helper, que el rootfs no tiene. Hace falta
  la capa de usuario para conectarse desde la UI.
