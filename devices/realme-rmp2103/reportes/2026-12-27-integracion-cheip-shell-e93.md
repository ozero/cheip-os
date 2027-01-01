# E93 - cheip-shell sobre rootfs real: pantalla y brillo OK, tactil sin reaccion

- Fecha: 2026-12-27
- Autor: @vicentolabs (pantalla/backlight/tactil)
- Datos: `cheip-os/devices/realme-rmp2103/datos/2026-12-27-e93/`

## Objetivo
Probar pantalla + brillo + tactil en el rootfs real de Cheip/Alpine con `cheip-shell`,
usando initramfs estilo pmOS con la FW del tactil (como E81) y el kernel E92.
El rootfs pmOS real no estaba disponible localmente (release sin imagenes, CI
"Port images" en failure, pmbootstrap sin sudo); se uso `work-e75/cache-e75.img`.

## Montaje
- Boot: `work-e93/boot-rmp2103-e93-pmos.img` sha `eb80d1b86fe286113750c5860f8664163b4cb4a2f71e38dfa19fe810ef8218cc`
  (`sh build-boot.sh`: Image E92 `4875b6f4...`, DTB E84 `7641ab7f...`, FW `FW_HX83102E_TXD.bin` 131072 B en cpio).
- Cache: `work-e93/cache-e93.img` sha `65d1f3d9318f7d3ed28c752ab4d1e57db4a3e7ade9408d1dd0c9f9ab0cdd9868`
  = `cache-e75.img` + `/etc/cheip-conn.sh` nuevo. e2fsck rc=0, inyeccion cmp OK.
- `cheip-conn.sh` es `::sysinit:` en inittab: ahora sale rapido (`fin rapido`) y deja el
  trabajo en segundo plano; asi `start-desktop.sh` (udevd + trigger/settle + seatd) y
  `start-cheip.sh` arrancan. Antes (E84-E92) el script sysinit bloqueaba el resto.
- `start-desktop.sh` y `start-cheip.sh` sin tocar.
- Flasheo boot+cache OK; Android restaurado (`boot_completed=1`) y cache releido.

## Resultado
### Kernel y pantalla
- `kernel=7.4.0-rc6-next-20261211-g3691632d783d-dirty pid1=init`.
- Backlight `max=4095 actual=3840`; `dri=card0 input=event0 event1`; DRM `connected modes=1200x2000`.
- Driver tactil OK: `Product id: 83102e`, `Firmware loaded: 131072 bytes`, `FW reload OK`,
  `Firmware upload complete, sensing enabled`, `input: Himax HX83102E Touchscreen .../input1`
  (sin sufijo -2). Un `Exception event 0xED, reloading firmware` a 1.573 s (se recupera).
- Brillo mientras cheip-shell corre: `t13 brillo=1114 actual=256 dcs=3` y
  `t26 brillo=3604 actual=3584 dcs=4` (DCS 0x51/0x52 OK).
- `fb blank=4` pero los gpios 33/34/35/45/107 siguen `hi` (cheip-shell con linuxkms no
  hace blank; la pantalla esta encendida).

### cheip-shell
```
cheip-start: backend=linuxkms-software scale=3.33333 modes=1200x2000;
Using Software renderer
Rendering at 1200x2000
cheip-shell: backend linuxkms-software, renderer CPU
wayland: apps connect to wayland-1
fps: fixed 60 (panel 60 Hz)
```
Sin errores en `cheip-shell.log`. Procesos vivos a t12/t26: udevd, seatd, start-cheip.sh, cheip-shell.

### Tactil
`/var/log/tactil.raw`: 77824 B = 3242 eventos de 24 B (+16 B resto).
- Tipos: SYN 679; BTN_TOUCH 24 abajo / 24 arriba; TRACKING_ID 27 asign / 27 liber.
- X (ABS_MT_POSITION_X) 494 valores, rango 23..1174; Y 430 valores, rango 46..1826.
- Tambien ABS_X/ABS_Y, ABS_MT_SLOT, TOUCH_MAJOR, WIDTH_MAJOR.
=> El driver entrega toques reales por `/dev/input/event1` mientras cheip-shell corre.

### Observacion del usuario
- Primero "Pantalla negra" / "No reacciono"; luego "esta ya en cheip OS! pero el tactil no va".
- Nota anadida: "la resolucion del cheip os es demasiado grande, deberemos reajustarla tambien".

## Conclusion
- Pantalla y brillo funcionan en el rootfs real con cheip-shell.
- El kernel/driver tactil funciona y entrega eventos; el fallo esta entre event1 y la UI:
  libinput/udev podria no enumerar el dispositivo, o cheip-shell no lo consume.
- `start-cheip.sh` calcula `SLINT_SCALE_FACTOR = width/360 = 3.33333`, por eso la UI se ve
  demasiado grande (1200x2000 fisico -> 360x600 logico).

## Analisis previo (sin flashear)
- `cheip-shell` = binario ELF real en `/usr/bin/cheip-shell`; fuente `cheip-os/shell/`
  (APKBUILD: `--features device` = slint/backend-linuxkms + libinput + noseat + femtovg/software).
- Backend vendorizado: `DirectDeviceAccess::new()` -> `Libinput::new_with_udev` +
  `udev_assign_seat("seat0")` (con feature noseat, sin libseat). `process_events` llama
  `libinput.dispatch()`; Touch Down/Motion/Up -> `WindowEvent::internal(Touch)`.
- Rootfs: `/sbin/udevd` y `/bin/udevadm` son binarios reales eudev aarch64; las reglas se
  leen de `/usr/lib/udev/rules.d` (35 reglas, sin regla de ID_SEAT); udevd compilado para
  `/usr/lib/udev/rules.d`; NO existe hwdb.bin (solo aviso). `/etc/udev/rules.d` vacio.
  `/run` es un directorio en ext4 (no tmpfs); `/run/udev` no existia en la imagen.
- `start-desktop.sh`: lanza `udevd --daemon`, luego `udevadm trigger --action=add`, `settle`,
  sleep 3, wpa_supplicant, `seatd -g video &`, sleep 1. Posible carrera: trigger antes de que
  udevd cree `/run/udev/control`.
- `start-cheip.sh`: `LIBSEAT_BACKEND=noop`, `SLINT_BACKEND=linuxkms-software`,
  `SLINT_SCALE_FACTOR=w/360`.
- Driver: `touchscreen_parse_properties` + DTS `touchscreen-size-x=1200, y=2000` ->
  rangos ABS correctos; `INPUT_MT_DIRECT` => `INPUT_PROP_DIRECT`.

## Siguiente (E94, diagnostico)
Script sysinit rapido + background que registre en cache:
- `/proc/bus/input/devices`, `/sys/class/input/event1/device/capabilities/*` y `properties`.
- `udevadm info --query=all --name=/dev/input/event1` y contenido de `/run/udev/data/c13:65`.
- `ls -la /run/udev /run/udev/data | head`, `/run/udev/tags`.
- `ls -l /proc/<pid cheip-shell>/fd` (clave: si tiene abierto `/dev/input/event1`, libinput
  si enumero el dispositivo; si no, el problema es udev/seat/clasificacion).
- Salida/rc de `udevadm trigger` y `settle` (o estado de udevd).
- Opcional: log de libinput via `LIBINPUT_...` no aplica; `CHEIP_WL_DEBUG` solo wayland.
Diagnostico sin cambio funcional. Despues E95: corregir lo que salga (p. ej. esperar
`/run/udev/control` antes de trigger, o regla/permiso/seat). E96: reajustar escala
(`SLINT_SCALE_FACTOR`, p. ej. 2 en vez de 3.333) y validar visualmente.
