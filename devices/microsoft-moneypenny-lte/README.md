# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735. It runs the 735's kernel, BootShim and lk1st unchanged; only
the device tree is its own (`dtb.py`).

Status: **port**, tested on 0.6.35. [`device.json`](device.json) has the
same list as the table below.

This README describes the stable build (`cheip-636-stack`). Parts that are
still being tested are not in it; see *Not in this build*.

## What works

| Works | Not in this build / limits |
|---|---|
| Display 480×854, GPU, touch (Synaptics), four cores | Voice calls (VoLTE daemon, in the fork only) |
| Auto-rotate (KX022 accelerometer) | Rear camera (in the fork only) |
| Charging; battery level estimated from voltage, as on the 735 | Emergency calls (`110` `118` `119` `112` `911`) are blocked and not supported |
| Speaker, earpiece, microphone (the 735's sound card) | Automatic brightness (no light sensor) |
| Vibration (LDO28), power and volume keys | Proximity (the touchscreen's, no Linux driver) |
| Wi-Fi (with a password), Bluetooth media audio, USB network, SSH | Headset microphone is not switched |
| Backlight (PMIC WLED, kernel 0012) | Deep sleep and the USB-cable wake (in the fork only) |
| Mobile data with the APN screen; SMS receive | SIM activation and the modem's SSD auto-decryption (in the fork only) |
| Automatic sleep (`s2idle`, `cheip-sleep`) | |
| Headphones: output switches on plug in / out (`cheip-jack`, kernel 0018 and 0020) | |

**Not tested yet:** the headphone plug when the phone starts with the plug
in, and sleep with the plug in or out.

## Install

Cheip OS runs from a microSD card. Windows Phone stays on the internal memory
and is one boot-menu change away. **Back up the phone first.**

1. **Unlock the bootloader** with [WPInternals](https://github.com/ReneLergner/WPinternals) (Windows), with the FFU of your RM-1027 and a donor FFU, as for the Lumia 735 on the [install page](https://cheipstudio-cmyk.github.io/cheip-os/install.html).
2. **Add Cheip OS to the boot menu.** WPInternals > Switch to Mass Storage mode, then step 3 of the install page with **Lumia 735** selected. It copies the same BootShim and lk1st and adds the same boot menu entry, which work on the 636. The original menu is kept as `EFIESP\efi\Microsoft\Boot\BCD.cheipbak`.
3. **Build the 636 image** on Linux (dtc 1.7.1 or later, debugfs, sfdisk, python3; no root):

   ```sh
   gh release download -R cheipstudio-cmyk/cheip-os -p dist-qcom-msm8226.img.xz
   xz -d dist-qcom-msm8226.img.xz
   sh devices/microsoft-moneypenny-lte/build.sh dist-qcom-msm8226.img
   ```

4. **Write it to the microSD** (8 GB or more, erased): `dd if=dist-qcom-msm8226.img of=/dev/sdX bs=4M conv=fsync`.
5. Restart (Power + Volume down). Cheip OS starts and grows to fill the card.

**Back to Windows Phone:** in Mass Storage mode copy `BCD.cheipbak` over `BCD` in `EFIESP\efi\Microsoft\Boot`, or use "Start Windows Phone by default" on the install page.

## Build the stack

**Branch:** `cheip-636-stack` (commit recorded below when built). It is
`origin/main` with the shared changes merged in, plus this folder.

### Build environment

Verified on Ubuntu 24.04 with cargo 1.98:

```sh
sudo apt install libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libglib2.0-dev pkg-config
cd shell
cargo check -j2 --no-default-features --features screens --lib
cargo test -j2 --no-default-features --features screens --lib
```

### 1. Kernel patches (this folder)

The Lumia 735's patches `kernel/0001`–`0011` come with the release. This
folder adds three, which the 636 needs on top:

- `kernel/0012-backlight-qcom-wled-wled3-string-registers.patch`: the PMIC backlight.
- `kernel/0018-ASoC-codecs-wcd9306-headphone-jack-detection.patch`: plug detection on the WCD9306 codec (headphones).
- `kernel/0020-ASoC-codecs-wcd9306-reset-RX-routing-on-component-probe.patch`: keeps the RX routing when the sound card is bound again.

**TODO(verify):** how the 636 kernel is built from these patches (the
release does not build a device kernel yet), the apply order, and the kernel
tree version, **6.16.12-r6039**. The config is `kernel/config-msm8226-pmos`
at the top level of the repository.

### 2. Shell (armv7)

```sh
CHEIP_FEATURES=device sh scripts/cross-shell.sh <path/to/armv7-sysroot> /tmp/cheip-shell strip
```

`scripts/cross-shell.sh` defaults to `device-skia`; this command uses
`device`. **TODO(verify):** which renderer the release uses.

On the phone:

```sh
doas install -m 0755 /tmp/cheip-shell /usr/bin/cheip-shell
doas setcap cap_sys_rawio+ep /usr/bin/cheip-shell
doas rc-service cheip-shell restart
```

`setcap` is needed again after every shell replacement.

### 3. Device package

`pkg/APKBUILD` (`cheip-device-microsoft-moneypenny-lte`) installs
`cheip-sleep`, `cheip-modem-setup`, `cheip-jack` and its OpenRC service.

### 4. Host tests

```sh
python3 -W error devices/microsoft-moneypenny-lte/pkg/test_cheip_modem_setup.py
python3 -W error devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py
```

## Known issues

- **Sound card** ("Lumia 735") registers about 80 seconds after boot; sounds before that are silent.
- **Device tree name:** the tree is stored as `qcom-msm8926-microsoft-superman-lte.dtb`, the name `extlinux.conf` and `cheip-bootfix` expect. A kernel update over the air brings the stock 735 tree back; `cheip-bootfix` patches it, so the phone still boots, without touch until the per-device tree name exists.
- **Edit the stock tree, never a tree already through `dtb-lumia.py`:** decompiling it turns `cpu-release-addr` into a string and the phone boots on one core.
- **dtc 1.7.0** writes string lists in a way that breaks the accelerometer's mount matrix; `dtb.py` stops on dtc older than 1.7.1.
- **Recovery:** if something talks to the lk1st fastboot device in its six-second window, lk1st stays in fastboot; `fastboot continue` boots Cheip OS.

## Files

- [`device.json`](device.json): status and what works.
- [`install.json`](install.json): the install steps the installer shows.
- [`dtb.py`](dtb.py), [`build.sh`](build.sh): device tree and image.
- [`kernel/`](kernel/): device kernel patches.
- [`pkg/`](pkg/): device package (`APKBUILD`), scripts, OpenRC service, tests.

## Hardware notes

Variant `DEVICE_MONEYPENNY_TDLTE_CU`, SoC package `SOC_QC8X26_16K`.

- Touch: ACPI `TSC1`, I2C5 address 0x4B, interrupt GPIO 17, reset GPIO 16. Synaptics `PLG0248-01`.
- Display: `NOKIA_PANEL`, video mode left running by the UEFI (simpledrm + Cheip's MDP pipe backend).
- Vibrator: LDO28 (1.81–2.0 V, 150 mA); not the PMIC's vibrator output.
- Accelerometer: Kionix KX022-1020 at I2C0 0x1E, interrupt GPIO 63.
- Battery: Nokia BL-5H profile.
- No front camera, no flash LED, no light sensor, no magnetometer.
