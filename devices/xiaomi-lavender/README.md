# Xiaomi Redmi Note 7 (`xiaomi-lavender`)

Qualcomm Snapdragon 660 (SDM660, Kryo 260 ARMv8.0-A), 4 GB RAM (also sold in 3/6 GB variants), Adreno 512 GPU, 6.3" 1080×2340 IPS LCD, eMMC + microSD, single `boot` partition (no A/B slots). 64-bit (`aarch64`).

Status: `port` — boots into Cheip OS (`linux-postmarketos-qcom-sdm660` `7.2.15-sdm660`, `cheip-device-xiaomi-lavender` `0.1.0-r23`, upstream issue [#98](https://github.com/cheipstudio-cmyk/cheip-os/issues/98)).

> **CPU Note:** Snapdragon 660 Kryo 260 cores are ARMv8.0-A and do not support ARMv8.2-A instructions (`-mcpu=cortex-a55` in `scripts/cross-env.sh` causes `SIGILL`). Use [`build/cross-sysroot-aarch64.sh`](build/cross-sysroot-aarch64.sh) and [`build/cross-shell-aarch64.sh`](build/cross-shell-aarch64.sh) to compile `cheip-shell` for generic `aarch64` with `device-skia`.

## Status (Verified on Global M1901F7G, Shenchao panel)

| Subsystem | Status | Notes |
|---|---|---|
| **Display & GPU** | Working | `1080×2340` @ 60 Hz, Adreno 512 DRM/KMS (`linuxkms-skia-opengl` with `linuxkms-femtovg` fallback, `FD_MESA_DEBUG=inorder`, `SLINT_SCALE_FACTOR=3`, `0014` up to `647 MHz` + GPU floor `588 MHz` via `60-lavender-gpu.rules`); all 8 CPU cores unlocked |
| **Touchscreen** | Working | `nt36672a-ts` (`/dev/input/event3`) delivering live `libinput` touch + 3-finger screenshot swipe (`EV_ABS` MT Type B) |
| **USB Networking / SSH** | Working | Cheip OS composite gadget (`172.16.42.1`), USB-only `sshd` (`172.16.42.1:22`, `10-cheip-usb-ssh.conf` + `lavender-usb-ssh.start`) + `http://172.16.42.1/log.txt` |
| **Storage & Swap** | Working | `48.8 GB` ext4 rootfs on `userdata` + `4 GB` `zram0` (lz4) |
| **Battery & Charging** | Working | `qcom-battery` + `pm660-charger` with 80% Smart Charging limit (`lavender-charge-limit` + `62-lavender-charger.rules`); QC 3.0 18W HVDCP not supported in mainline yet |
| **Wi-Fi (`wlan0`)** | Working | `ath10k_snoc` (`wcn3990`) active with kernel patches `0003`/`0004`, scanning 2.4/5 GHz WPA2/WPA3 networks via `nmcli` |
| **Bluetooth (`hci0`)** | Working | BlueZ `5.88` powered on (`qca/crbtfw21.tlv` / `crnv21.bin`), UART `hci0` UP RUNNING |
| **Haptics & Power Key** | Working | `spmi_haptics` (`EVIOCSFF` rumble verified) and `pm8941_pwrkey` (`KEY_POWER` verified) |
| **Suspend (`s2idle`)** | Working | `echo freeze > /sys/power/state` + RTC wakealarm verified (`success` 0→1, `fail` 0); `cheip-sleep` packaged |
| **Audio** | Working | ALSA card `0: X7` (`MAX98937` rev `0x43` loudspeaker via `PRI_MI2S_RX` + UCM2 `HiFi` + `50-lavender.conf` + `CHEIP_AUDIO_SINK=alsasink` + `lavender-jack` 3.5 mm auto-switch) |
| **Flashlight** | Working | `pm660l_flash` `/sys/class/leds/white:flash` + `61-lavender-flash.rules` verified as non-root `cheip` |
| **GPS** | Working | `cheip-location` QMI LOC over QRTR + XTRA predictions |
| **Sensors** | Working | `iio-sensor-proxy` active (`accel`, `gyro`, `prox`, `mag`) with Polkit access for `wheel` |
| **CPU Frequency (`cpufreq`)** | Working | True physical scaling (`0010-clk-qcom-sdm660-cpu-osm-cprh.patch` via TZ SCM + Open-Loop CPRh + L2 SAW4 v4.1): Silver `300–1843.2 MHz` and Gold `300–2208.0 MHz` under `schedutil` / `performance` |
| **Cameras (Rear & Front)** | Working | `s5kgm1` rear + `ov13855` front over CAMSS + `libcamera` SoftISP (`s5kgm1.yaml`/`ov13855.yaml`); `qcom-venus` HW video codec masked in `shell.env` to software `avdec_h264` |
| **Modem / Calls / SMS** | Partial | Real USIM slot selection + `rmnet_ipa0` (`0011-net-ipa-sdm660-ipa-v2.6l.patch`), LTE registration (`IND TELKOMSEL`), SMS reception, Auto-APN (`lavender-modem-watch` -> `Mobile data`), and `0012` `q6voice` CS-Voice + `lavender-voice-hold` / ringtone `alsasink` playback verified locally; live 2-way voice call & active LTE cellular data bearer depend on SIM/operator verification |

## Display Panel Variants

Redmi Note 7 units shipped with three display panel variants, each with its own device tree in `linux-postmarketos-qcom-sdm660`:

| Panel | DTB (`qcom/sdm660-xiaomi-lavender-*`) | Touchscreen |
|---|---|---|
| `tianma` | `sdm660-xiaomi-lavender-tianma` | Novatek NT36672A (`novatek-nvt-ts`) |
| `shenchao` | `sdm660-xiaomi-lavender-shenchao` | Novatek NT36672A (`novatek-nvt-ts`) |
| `boe` | `sdm660-xiaomi-lavender-boe` | FocalTech / TD4320 |

Make sure you flash the `boot.img` built for your phone's panel variant.

## Install

Cheip OS replaces Android: everything on the phone is erased. Back up first, and keep a copy of the stock MIUI fastboot ROM. Never write to `modem`, `persist`, or bootloader partitions.

1. Unlock the bootloader (Xiaomi Mi Unlock).
2. With the phone off, hold Volume Down + Power until `FASTBOOT` appears.
3. If coming from stock MIUI with dm-verity/AVB enabled (or if provided in the build), disable verification on `vbmeta`:
   ```sh
   fastboot --disable-verity --disable-verification flash vbmeta vbmeta.img
   ```
4. Flash the kernel boot image matching your panel, flash the root filesystem, **erase Android's `dtbo` partition** (mandatory so Qualcomm ABL does not fail `ufdt apply overlay failed` against the mainline DTB and drop back into fastboot), and reboot:
   ```sh
   fastboot flash boot boot.img
   fastboot flash userdata xiaomi-lavender.img
   fastboot erase dtbo
   fastboot reboot
   ```

Back to Android: boot into fastboot (`Volume Down + Power`) and flash the stock MIUI fastboot ROM.

## What's Here

- [`device.json`](device.json): device metadata, bring-up status, and notes.
- [`install.json`](install.json): fastboot installation steps for the installer.
- [`build/cross-sysroot-aarch64.sh`](build/cross-sysroot-aarch64.sh): Alpine edge `aarch64` sysroot builder with `g++`, `freetype-dev`, and `aarch64-unknown-linux-musl` C++ symlinks for `skia-bindings`.
- [`build/cross-shell-aarch64.sh`](build/cross-shell-aarch64.sh): generic ARMv8.0-A cross-build script for `cheip-shell` (`device-skia`) on SDM660.
- [`build/prepare-kernel.sh`](build/prepare-kernel.sh): applies `kernel/*.patch` and `kernel/config-additions` onto `linux-postmarketos-qcom-sdm660` during image builds.
- [`kernel/`](kernel): mainline kernel patches `0001`–`0010` (`MAX98937` speaker, `pm660l_flash` LED, `ath10k_snoc` WCN3990 fixes, CAMSS + `s5kgm1`/`ov13855`/`s5k5e8` cameras, SDM660 CPU OSM + CPRh + SAW4 v4.1 `cpufreq`) and `config-additions`.
- [`pkg/`](pkg): the `cheip-device-xiaomi-lavender` package:
  - `APKBUILD`: depends on `openrc`, `libcamera(-gstreamer/-ipa)`, `iio-sensor-proxy(-openrc)`, and installs `/var/lib/cheip/remote-off`.
  - `shell.env`: unlocks all 8 cores once `cpufreq` is active (`taskset -p e1` fallback only if absent), sets `FD_MESA_DEBUG=inorder`, `SLINT_SCALE_FACTOR=3`, and `linuxkms-skia-opengl` / `linuxkms-femtovg` / `linuxkms-software` selection.
  - `cheip-shell.confd`: runs the shell as user `cheip`.
  - `91-cheip-lavender.rules`: grants the `video` group write access to backlight `bl_power`.
  - `60-lavender-gpu.rules`: keeps active Adreno 512 `5000000.gpu` `min_freq` at `588000000` (588 MHz, `polling_interval=10`) while runtime PM suspends when idle.
  - `61-lavender-flash.rules`: grants the `video` group write access to `/sys/class/leds/white:flash*` for torch/flash control.
  - `78-lavender-modem.rules`, `lavender-modem-watch`, `lavender-modem.initd`: creates `mmstub0`, skips Xiaomi dummy ICCID `8999999999999999`, provisions real USIM slot, and locks `gsm|umts` before `ModemManager` starts so LTE does not trigger `ipa_util.c:1089`.
  - `10-cheip-usb-ssh.conf`, `lavender-usb-ssh.start`: restricts `sshd` to `172.16.42.1:22` and starts it reliably on USB gadget bring-up.
  - `s5kgm1.yaml`, `ov13855.yaml`: `libcamera` softISP color/CCM tuning profiles for the rear sensors.
  - `50-lavender.conf` + `ucm2-HiFi.conf` + `ucm2-lavender.conf` + `lavender-audio.start`: sets ALSA default `asym` (`plughw:0,0` playback, `plughw:0,1` capture) and initializes UCM2 `HiFi` (`Speaker` `MAX98937`, `Earpiece`, `Mic`).
  - `lavender-jack` + `lavender-jack.initd`: watches the 3.5 mm headset jack and switches audio playback/mic and gain automatically.
  - `cheip-location`: QRTR QMI DMS/LOC GPS location helper.
  - `cheip-sleep`: `s2idle` suspend helper using RTC wakealarm.
  - `lavender-rtc` + `lavender-rtc.initd`: saves/restores the PM660 `rtc0` delta across reboots (`/var/lib/cheip/rtc-offset`) so date & time survive offline reboots.
  - `cheip-device-xiaomi-lavender.post-install` / `.post-upgrade`: enables Cheip OS OpenRC services (`polkit`, `iio-sensor-proxy`, `lavender-rtc`, `lavender-jack`, etc.) in `default`, removes `cheip-firmware`, and disables `tty1` getty.
