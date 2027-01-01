# E108 - Wi-Fi y Bluetooth con NetworkManager y BlueZ

- Fecha: 2026-12-28
- Autor: @vicentolabs
- Datos: work-e108/logs/
- Montaje: boot E102 + cache work-e108/cache-e108.img (sha256
  b15da00eb17e315075d1efbbc329de4879b64fe5b9f0b3061a7d558af69fb6ec).
- Base: cache E107 con los paquetes de red; script /etc/cheip-conn.sh E108.

## Cambio funcional
- /usr/libexec/dbus-daemon-launch-helper: uid 0, gid messagebus (104), modo
  04750. D-Bus ya puede activar servicios del sistema.
- Enlace /var/run -> /run en el rootfs; el script crea /run/wpa_supplicant.
- helper bt on: la linea de system-alias termina en "|| true"; sin
  /var/lib/cheip/devname ya devuelve rc=0.
- Diagnostico: activacion directa de fi.w1.wpa_supplicant1, log DEBUG de
  NetworkManager, nmcli -f GENERAL,WIFI-PROPERTIES dev show wlan0 y ps.

## Resultado
- wpa_supplicant: arranca por D-Bus (/sbin/wpa_supplicant -u, pid 423);
  StartServiceByName rc=0 e introspeccion D-Bus rc=0.
- NetworkManager 1.58.1: wlan0, wlan1 y ap0 pasan a disconnected (STATE 30);
  wlan0 con GENERAL.NM-MANAGED yes y GENERAL.REASON 42 (The supplicant is
  now available).
- nmcli device wifi rescan rc=0 y nmcli dev wifi list devuelve 28 filas de
  redes (Vic-Net-6, Vic-Guest-6, Vic-IoT-6, Vic-Lab-6, Wifi_9765,
  WIFI-PRIVADO-ACCESS, Livebox*, SmartLife*, MOVISTAR_1824, etc.).
- Bluetooth: doas cheip-helper bt on rc=0; rfkill unblock bluetooth rc=0;
  bluetoothctl power on rc=0 ("Changing power on succeeded"); controlador
  00:00:46:76:63:01 con Powered yes; bluetoothd y wpa_supplicant activos.
- cheip-shell: backend linuxkms-femtovg GPU, xkb sin errores. Siguen dos
  avisos cosmeticos: "python3: not found" en la linea 886 del helper y el
  WARN dev_addr_check al registrar wlan0/wlan1.
- Espacio: 7236 bloques libres (28.3 MiB), e2fsck limpio.
- Android restaurado tras la prueba (boot E72, boot_completed=1 a los 33 s).

## Pendiente (E109)
- Probar una conexion Wi-Fi real con contrasena desde la shell (el SSID y la
  clave se escriben en la tablet, no en el chat) y un emparejamiento
  Bluetooth real.
- Autorotacion automatica: sigue sin driver SCP; decidir rotacion manual o
  horizontal por defecto.
