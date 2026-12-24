# OnePlus 9 (`oneplus-lemonade`)

Snapdragon 888 (SM8350), 8 or 12 GB RAM, Adreno 660, 1080×2400 120 Hz AMOLED,
A/B slots, no microSD. 64-bit (`aarch64`).

This port runs Cheip OS on top of the mainline Linux 7.3 + postmarketOS `edge`
(`systemd`) base from
[ket0x4/oneplus9-postmarketos](https://github.com/ket0x4/oneplus9-postmarketos).

Status: `port`. Tested on a OnePlus 9 (`LE2115`, 2026-12-14).

## Status

**Works:**
- Display (`1080×2400 @ 120 Hz`, mainline DRM/KMS) and GPU (Adreno 660, Freedreno, Skia OpenGL)
- Touch (`s6sy792`)
- Backlight and auto-brightness (`ae94000.dsi.0` + SLPI ambient light sensor)
- Sensors and auto-rotation (SLPI accelerometer, ambient light, proximity, compass via patched `hexagonrpcd` + `iio-sensor-proxy`)
- USB networking (`172.16.42.1`) and SSH
- Battery and charging (`bq28z610-0`, `qcom-battmgr`)
- Wi-Fi 6 (`ath11k` + NetworkManager `iwd` backend, real MAC via `op9-addresses`)
- Bluetooth (`btqca` + `bluez-btmgmt`, real public BD_ADDR via `op9-addresses`)
- Audio (PipeWire + WirePlumber + OnePlus 9 ALSA UCM2)
- Modem (LTE + 5G NR), VoLTE calls (`81voltd` + `op9-callaudio`), SMS, and GPS (patched `ModemManager` with QMI LOC master-client registration)
- Deep sleep (`s2idle`) with full AMOLED panel power-off via `lemonade-sleepd`
- Waydroid (`LineageOS 20` `MAINLINE` container and session running on `wayland-1`)
- Browser (`cheip-web` with `webkit2gtk-6.0` + Firefox) and Store Linux apps (`gnome-console` / `kgx`)

**Partial / Missing:**
- Camera: all 4 sensors (`imx689`, `imx766`, `gc02m1b`, `imx471`) probe and stream preview in Cheip OS via `libcamera` SoftISP, but preview is inverted with a green tint, low brightness, and unstable autofocus.
- Fingerprint reader: not supported on mainline Linux due to TrustZone secure storage.

## Install

> **Warning:** Installing postmarketOS on OnePlus 9 erases Android. Back up
> `persist`, `modem_a/b`, `modemst1`, `modemst2`, `fsg`, `fsc`, and
> `vendor_boot_a/b` first. Never write to `xbl`, `persist`, `modem`, EFS, or
> `param`.

1. Install the mainline Linux 7.3 + postmarketOS `edge` (`systemd`) base on
   your OnePlus 9 following
   [oneplus9-postmarketos](https://github.com/ket0x4/oneplus9-postmarketos)
   and verify USB SSH (`ssh user@172.16.42.1`). Ensure `systemd-logind`,
   `bluez-btmgmt`, `webkit2gtk-6.0`, `gtk4.0`, `adwaita-icon-theme`,
   `pipewire-spa-libcamera`, `libcamera-gstreamer`, patched `hexagonrpcd`,
   and patched `ModemManager` (for GPS) are installed.
2. Cross-compile Cheip OS (`cheip-shell` with `device-skia` + `cheip-gpuflip`):
   ```sh
   JOBS=2 ./devices/oneplus-lemonade/build.sh
   ```
3. Deploy Cheip OS to the phone (or stage into a mounted rootfs with `--rootfs <dir>`):
   ```sh
   ./devices/oneplus-lemonade/deploy.sh user@172.16.42.1
   ```
4. Enable the Cheip OS systemd services on the phone:
   ```sh
   ssh user@172.16.42.1 '
     sudo loginctl enable-linger user
     sudo systemctl disable --now greetd.service phosh.service 2>/dev/null || true
     sudo systemctl enable --now cheip-shell.service lemonade-sleepd.service waydroid-container.service
   '
   ```

## What's here

- [`device.json`](device.json): device metadata, verified hardware list, and notes.
- [`install.json`](install.json): install instructions for the web installer.
- [`build.sh`](build.sh): self-contained Alpine `aarch64` musl sysroot + cross-compile script for `cheip-shell` (`device-skia`) and `cheip-gpuflip`.
- [`deploy.sh`](deploy.sh): safe rootfs-only deployment script (SSH or `--rootfs <dir>`).
- [`files/`](files): systemd units (`cheip-shell.service`, `lemonade-sleepd.service`, `waydroid-container.service`), session launcher (`SLINT_BACKEND=linuxkms-skia-opengl`, `SLINT_SCALE_FACTOR=3`), `cheip-helper` systemd wrapper, `cheip-pre-lemonade` (permissions, `/dev/media` bwrap fix, `imx471` reprobe), NetworkManager `iwd` config, Polkit/udev/sudoers/doas rules, and portal units.
