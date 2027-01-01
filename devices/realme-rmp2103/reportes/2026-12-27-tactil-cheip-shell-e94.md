# E94 - diagnostico tactil en cheip-shell: libinput SI abre event1; el fallo esta mas arriba

- Fecha: 2026-12-27
- Autor: @vicentolabs (pantalla/backlight/tactil)
- Datos: `cheip-os/devices/realme-rmp2103/datos/2026-12-27-e94/`
- Montaje: boot E93 (`eb80d1b8...`) + cache E94 (`259c4324...` = cache-e75 limpio + `/etc/cheip-conn.sh` E94).
  Solo diagnostico, sin cambios funcionales. Android restaurado (`boot_completed=1`).

## Hallazgos
### udev / clasificacion (OK)
- `/run/udev/data/c13:65`: `ID_BUS=spi`, `ID_INPUT=1`, `ID_INPUT_TOUCHSCREEN=1`,
  `ID_INTEGRATION=internal`, `ID_PATH=platform-11012000.spi`.
- `udevadm info --query=property/all --name=/dev/input/event1` rc=0; existe
  `/dev/input/by-path/platform-11012000.spi-event`.
- `/sys/class/input/event1/device`: name `Himax HX83102E Touchscreen`,
  `capabilities/abs=265800000000003` (ABS_X/Y, MT_SLOT, MT_TOUCH_MAJOR, MT_WIDTH_MAJOR,
  MT_POSITION_X/Y, MT_TRACKING_ID), `key=400` (BTN_TOUCH), `properties=2` (INPUT_PROP_DIRECT).
=> udev clasifica bien el tactil; no es un problema de reglas ni de seat.

### cheip-shell (pid 697, root, 16 hilos)
- environ: `SLINT_BACKEND=linuxkms-software`, `LIBSEAT_BACKEND=noop`,
  `SLINT_SCALE_FACTOR=3.33333`, `XDG_RUNTIME_DIR=/tmp/xdg`.
- fds: `/dev/dri/card0`; `/dev/input/event0` x2 (fds 15 y 24); `/dev/input/event1` x2 (fds 18 y 25).
- maps: `libinput.so.10.13.0`, `libudev.so.1.6.4`, `libdrm.so.2.134.0`.
=> `libinput` (y por tanto cheip-shell) SI abre `/dev/input/event1`: lo enumero y lo tiene abierto
   en los 3 muestreos (t=8.2, 16.2, 26.3 s). Dos fds por dispositivo = dos contextos libinput
   (probablemente el del backend Slint y otro del propio shell; a confirmar en E95).
- Log del shell sin errores: backend linuxkms-software, CPU, `Rendering at 1200x2000`, wayland-1, 60 fps.

### Toques (tactil.raw, 28672 B = 1194 eventos)
- 286 frames SYN; 21 pulsaciones (BTN_TOUCH 21 abajo / 21 arriba; TRACKING_ID 21 asignados y 21 a -1).
- Un solo dedo, slot 0 siempre (no hay eventos ABS_MT_SLOT); X/Y en el frame de bajada.
- dmesg: probe del himax OK; un `Exception event 0xED, reloading firmware` a 1.568 s; sin mas errores.
- Los toques se capturaron despues de `tfin` (t=30.3 s, `tactil=0`): el usuario toco mas tarde con
  cheip-shell ya corriendo, y el kernel los entrega igual.

### Usuario
"arranco CheipOS, pero la resolucion grandisima, y el tactil sigue sin ir".

## Conclusion
- El tactil llega a `/dev/input/event1` y libinput lo tiene abierto; el fallo esta entre
  libinput y la UI de Slint (dispatch de eventos en el event loop, o hit-test/render de la UI).
- Hipotesis a resolver en E95: (a) el bucle de cheip-shell no llama a `libinput_dispatch`/
  `libinput_get_event` para el contexto del backend; (b) los toques salen de libinput pero
  `window.dispatch_event` no llega o no se redibuja; (c) dos contextos libinput y el del
  backend no esta registrado en calloop.

## Siguiente (E95)
`LD_PRELOAD` con una .so aarch64 freestanding (`/usr/lib/cheip-input-trace.so`) que intercepta
`libinput_udev_create_context`, `libinput_udev_assign_seat`, `libinput_get_fd`,
`libinput_dispatch` y `libinput_get_event` (registra `libinput_event_get_type`: 400..404 = TOUCH)
en `/var/log/e95-libinput.log`. En `start-cheip.sh` solo se anade `export LD_PRELOAD=...`.
El script E95 espera a cheip-shell, captura `tactil.raw` y saca resumen a t20/t45/t70.
cache-e95 sha `09f534c75a96fc0466f4c3d5e41804ed4b376d649a0bc72e447633e72459d073`, boot E93.
