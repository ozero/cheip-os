# E107 - Capa de usuario Wi-Fi y Bluetooth (primer intento)

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e107/logs/
- Montaje: boot E102 + cache work-e107/cache-e107.img (sha256
  5ef24c44648fcbe55f7ab93ee072df48e7401e35b9912a91106b0e1f0d7ee510).

## Cambio funcional
- Rootfs E106 + paquetes Alpine 3.25 aarch64: NetworkManager 1.58.1,
  networkmanager-cli, networkmanager-wifi, dbus 1.16.6, bluez 5.88 y
  doas 6.8.2, instalados con apk-tools-static 3.0.15 --no-scripts.
- Config: usuario/grupo messagebus 104:104, /etc/machine-id, /run/dbus,
  NetworkManager.conf (keyfile, sin polkit, MAC permanente y escaneo sin
  aleatorizar), main.conf de BlueZ con AutoEnable=true, doas.conf y
  /usr/libexec/cheip/cheip-helper.
- /etc/cheip-conn.sh E107: igual que E106 mas dbus-daemon --system,
  bluetoothd -n, NetworkManager --no-daemon y pruebas de dbus-send,
  bluetoothctl, nmcli y helper.
- Journal ext4 eliminado (16 MiB) y xkb recortado; e2fsck limpio,
  7237 bloques libres (28.3 MiB).

## Resultado
- dbus: responde (dbus-send rc=0).
- BlueZ 5.88: bluetoothd arranca, management interface 1.23, controlador
  00:00:46:76:63:01 con Powered yes; bluetoothctl show/list rc=0; rfkill sin
  bloqueo.
- cheip-shell: backend linuxkms-femtovg con GPU, xkb sin errores.
- NetworkManager: arranca (disconnected, WIFI enabled), pero wlan0, wlan1 y
  ap0 aparecen unavailable (STATE 20); nmcli device wifi rescan falla con
  "Scanning not allowed while unavailable" y la lista de SSIDs sale vacia.
- helper bt on: rc=1 aunque Bluetooth queda encendido.

## Diagnostico (resuelto en E108)
- NetworkManager 1.58 activa wpa_supplicant por D-Bus. El rootfs tenia el
  servicio fi.w1.wpa_supplicant1.service y la politica, pero
  /usr/libexec/dbus-daemon-launch-helper quedo en modo 0750 sin setuid al
  extraer los paquetes como usuario normal. D-Bus no podia lanzar el helper
  y wpa_supplicant no arrancaba, por eso NM marcaba el Wi-Fi unavailable.
- helper bt on termina con "[ -s /var/lib/cheip/devname ] && ..."; sin
  devname ese test devuelve 1 y el helper sale con rc=1 pese a encender
  bien el adaptador.
- df de busybox muestra 0/100% por bloques reservados; no es fiable. El
  espacio real se mide con debugfs (7237 bloques libres).
