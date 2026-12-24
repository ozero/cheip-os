# Motorola Moto G 1st Gen (`motorola-falcon`, XT1032)

Cheip OS port for the Motorola Moto G (1st Gen, 3G, `msm8226`).

## Working Hardware
- **Boot:** Standalone boot via `lk2nd` flashed to `boot`, Cheip OS (`pmOS_boot` + `pmOS_root`) on `userdata`.
- **Display & GPU:** 720x1280 (`mipi_mot_video_cmi_hd_450`), Adreno 305 (`freedreno`, 96 MB CMA, 64 MB VRAM), 32-bpp XRGB8888 (`MDP5 RGB_0`).
- **Backlight:** `pm8226_1` WLED (`qcom,pm8941-wled`, 18 mA).
- **Touchscreen:** Synaptics `s2316` (`syna,rmi4-i2c` on `blsp1_i2c5` `0x20`).
- **Wi-Fi:** `wcn36xx` (`qcom,wcn3620` via `pronto` remoteproc).
- **Audio:** `ADSP` (`qcom_q6v5_pas`) + `SLIMbus NGD` + `WCD9302` (`wcd9306-slim`) + `qcom,apq8096-sndcard` (`Moto G`).

## Kernel Patches (`kernel/`)
- `0020-falcon-touch.patch`: Touchscreen (`blsp1_i2c5` + `syna,rmi4-i2c`), `&gpu`, and `96 MB` CMA.
- `0021-falcon-wcnss.patch`: `&pronto` (`vddmx` = `pm8226_l3`, `vddpx` = `pm8226_l6`) + `iris` (`qcom,wcn3620`: `vddxo` = `pm8226_l10`, `vddrfa` = `pm8226_l24`, `vddpa` = `pm8226_l16`, `vdddig` = `pm8226_l24`).
- `0022-falcon-wled-backlight.patch`: `pm8226_1` `wled@d800` backlight.
- `0023-falcon-audio.patch`: `&adsp`, `APR`, `SLIMbus NGD`, `WCD9306` codec, and `sound` (`Moto G`).
- `config-additions`: `CONFIG_BACKLIGHT_QCOM_WLED=y`.

## Overlay (`overlay/`) – Wi-Fi / audio boot ordering

The WCNSS (`pronto`) firmware must come up **before** the ADSP (`qcom_q6v5_pas`), otherwise `wcnss` fails with `status 38`. `btqcomsmd` races `wcn36xx` on the `WCNSS_CTRL` SMD channel, so it is disabled.

- `overlay/etc/modprobe.d/no-early-wcn-adsp.conf`: blacklists `wcn36xx`, `qcom_q6v5_pas` and `btqcomsmd` so udev does not autoload them in the wrong order.
- `overlay/etc/local.d/10-falcon-wifi-audio.start` (OpenRC `local` service, runs in background, logs to `/var/log/falcon-wifi-audio.txt`):
  1. restarts `remoteproc0` (pronto/WCNSS) and loads `wcn36xx`, brings up `wlan0`, triggers `nmcli dev wifi rescan`;
  2. then loads `qcom_q6v5_pas` and starts `remoteproc1` (ADSP);
  3. loads `q6asm_dai q6afe_dai q6adm q6routing snd_soc_msm8996`;
  4. reloads the machine driver: `modprobe -r snd_soc_apq8096`, then `modprobe snd_soc_apq8096`. On a cold boot the `sound` node probes before `wcd9306-slim` has registered the `wcd9306_rx1` DAI and stays deferred (`SLIM Playback: codec dai not found`); reloading it after the codec is attached reliably creates `0 [G]: apq8096 - Moto G`;
  5. enables the speaker (after the reload): `alsaucm -c hw:0 set _verb HiFi set _enadev Speaker`.

## Display / GPU settings (outside the kernel patches)

- **`overlay/usr/libexec/cheip/cheip-session` – MDP5 `RGB_0` pixel format:** the bootloader leaves the `RGB_0` pipe (`0xfd901e30`) in 24-bpp mode (`0x0002243f`), which gives wrong colours with the 32-bpp framebuffer. `cheip-session` rewrites it to **32-bpp XRGB8888**: `SRC_FORMAT = 0x000236ff`, `UNPACK_PATTERN = 0x03020001`.
- **`overlay/etc/modprobe.d/cheip-gpu.conf`:** `options msm allow_vram_carveout=1 vram=64m` (Adreno 305 with the `96 MB` CMA pool from `0020-falcon-touch.patch`).

## Install

The phone has no microSD slot: `lk2nd` goes to `boot`, Cheip OS goes to `userdata`.

### 1. Back up the stock boot partition (once)
From TWRP / rooted Android via ADB:
```sh
adb shell su -c "dd if=/dev/block/platform/msm_sdcc.1/by-name/boot of=/sdcard/stock-boot.img"
adb pull /sdcard/stock-boot.img
```

### 2. Build lk2nd
```sh
git clone https://github.com/msm8916-mainline/lk2nd.git
cd lk2nd
make TOOLCHAIN_PREFIX=arm-none-eabi- lk2nd-msm8226
# result: build-lk2nd-msm8226/lk2nd.img
```

### 3. Flash lk2nd + Cheip OS
```sh
fastboot flash boot build-lk2nd-msm8226/lk2nd.img
fastboot reboot            # hold Volume Down to stay in lk2nd fastboot
fastboot erase userdata
fastboot flash userdata cheip-os-motorola-falcon.img
fastboot reboot
```

### Restore stock boot
Enter the Motorola bootloader (Power + Volume Down) and:
```sh
fastboot flash boot stock-boot.img
fastboot reboot
```
(Restoring Android also requires reflashing/formatting `userdata`.)
