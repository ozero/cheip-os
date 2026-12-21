# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735, so it runs the 735's kernel, BootShim and lk1st unchanged;
only the device tree is its own (`dtb.py`).

Status: **port**, tested on 0.6.35. This is the fork integration branch
`cheip-636-stack`; [`device.json`](device.json) has the same list as the
table below. Notes, known issues and hardware details are in
[NOTES.md](NOTES.md).

## What works

| Works | Not in this build / limits |
|---|---|
| Display 480×854, GPU, touch (Synaptics), four cores | Rear camera (device tree and kernel patches are here; the camera app path is in the fork only) |
| Auto-rotate (KX022 accelerometer) | Voice calls (VoLTE daemon source and service are here; the shell hook is a separate change) |
| Charging; battery level estimated from voltage, as on the 735 | Emergency calls (`110` / `118` / `119` / `112` / `911`) are blocked and not supported |
| Speaker, earpiece, microphone (the 735's sound card) | SIM activation and the modem's TrustZone SSD auto-decryption (device scripts are here; the firmware hook is a separate change) |
| Vibration (LDO28), power and volume keys | XTRA satellite data (device helper is here; the shell hook is a separate change) |
| Wi-Fi (with a password), Bluetooth media audio, USB network, SSH | Automatic brightness (no light sensor) |
| Backlight (PMIC WLED, kernel 0012) | Proximity (the touchscreen's, no Linux driver) |
| Mobile data with the APN screen; SMS receive | Headset microphone is not switched |
| Automatic sleep (`s2idle`, `cheip-sleep`) | Deep sleep and the USB-cable wake (in the fork only) |
| Headphones: output switches on plug in / out (`cheip-jack`, kernel 0018 and 0020) | |

**Not tested yet:** the headphone plug when the phone starts with the plug
in, and sleep with the plug in or out.

## Install

Cheip OS runs from a microSD card. Windows Phone stays on the internal memory
and is one boot-menu change away. **Back up the phone first.**

1. **Unlock the bootloader** with
   [WPInternals](https://github.com/ReneLergner/WPinternals) (Windows),
   with the FFU of your RM-1027 and a donor FFU, as for the Lumia 735 on the
   [install page](https://cheipstudio-cmyk.github.io/cheip-os/install.html).
2. **Add Cheip OS to the boot menu.** WPInternals > Switch to Mass Storage
   mode, then step 3 of the install page with **Lumia 735** selected:
   it copies the same BootShim and lk1st and adds the same boot menu entry,
   which work on the 636. The original menu is kept as
   `EFIESP\efi\Microsoft\Boot\BCD.cheipbak`.
3. **Build the 636 image** on Linux (dtc 1.7.1 or later, debugfs, sfdisk,
   python3; no root):

   ```sh
   gh release download -R cheipstudio-cmyk/cheip-os -p dist-qcom-msm8226.img.xz
   xz -d dist-qcom-msm8226.img.xz
   sh devices/microsoft-moneypenny-lte/build.sh dist-qcom-msm8226.img
   ```

   `build.sh` writes this device's patched DTB into the shared Lumia image.
   To run the kernel built below, also replace `/vmlinuz` in the image's boot
   partition with `arch/arm/boot/zImage` and install the modules under
   `/lib/modules/6.16.12/` in the rootfs.
4. **Write it to the microSD** (8 GB or more, erased): `dd if=dist-qcom-msm8226.img of=/dev/sdX bs=4M conv=fsync`.
5. Restart (Power + Volume down). Cheip OS starts and grows to fill the card.

**Back to Windows Phone:** in Mass Storage mode copy `BCD.cheipbak` over
`BCD` in `EFIESP\efi\Microsoft\Boot`, or use "Start Windows Phone by
default" on the install page.

## Build from this branch

**Branch:** `cheip-636-stack` (verified 2026-12-21; code commit `2009379`).
It contains `origin/main`, the shared changes, this device folder, the
device kernel patches, the userspace phone source and the device package
sources. No branch merging is needed.

```sh
git clone -b cheip-636-stack https://github.com/ozero/cheip-os.git
cd cheip-os
```

### Packages (Ubuntu 24.04)

```sh
sudo apt install clang lld llvm libclang-dev pkg-config ninja-build \
  python3 file git curl bc bison flex libssl-dev libelf-dev dwarves cpio \
  zstd xz-utils lz4 device-tree-compiler e2fsprogs fdisk \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libglib2.0-dev
rustup target add armv7-unknown-linux-musleabihf
```

Rust stable (1.98 tested) and `git` are needed too.

### 1. Kernel

Source: `linux-postmarketos-qcom-msm8226` **6.16.12-r6039** (upstream
`msm8226-mainline/linux`, tag `v6.16.12-msm8226-u2`). The release does not
build a per-device kernel yet, so build it locally from the shared tree:

```sh
cd ..
git clone --depth 1 --branch v6.16.12-msm8226-u2 \
  https://github.com/msm8226-mainline/linux.git linux-6.16
cd linux-6.16

# Apply the shared Lumia patches first (0001-0011), then this device's
# patches in numeric order (0012-0018, 0020). 0019 is WIP in the fork.
for p in ../cheip-os/kernel/0*.patch \
         ../cheip-os/devices/microsoft-moneypenny-lte/kernel/0*.patch; do
	patch -N -p1 -i "$p" || exit 1
done

# config-msm8226-pmos is the base config; append the audio fragment and the
# device's config-additions, then resolve with olddefconfig.
cp ../cheip-os/kernel/config-msm8226-pmos .config
cat ../cheip-os/kernel/cheip-audio.config >> .config
cat ../cheip-os/devices/microsoft-moneypenny-lte/kernel/config-additions >> .config
make ARCH=arm LLVM=1 olddefconfig
make ARCH=arm LLVM=1 -j"$(nproc)" zImage modules dtbs
```

The patches are applied in numeric order: `0001`–`0011` from `kernel/`,
then `0012`–`0018` and `0020` from `devices/microsoft-moneypenny-lte/kernel/`.
Do not edit or recompile a device tree that has already been through
`dtb.py`.

### 2. Device tree and image

```sh
python3 devices/microsoft-moneypenny-lte/dtb.py <stock moneypenny dtb> /tmp/rm1027.dtb
```

The usual path is `build.sh` on the shared image (step 3 of **Install**).
`dtb.py` applies the accelerometer, vibration, I2C, backlight, camera and
BL-5H charging changes; it needs `dtc` 1.7.1 or later.

### 3. Shell (armv7)

```sh
sh scripts/cross-sysroot.sh "$PWD/sysroot"
CHEIP_FEATURES=device sh scripts/cross-shell.sh "$PWD/sysroot" /tmp/cheip-shell strip
```

On the phone:

```sh
doas install -m 0755 /tmp/cheip-shell /usr/bin/cheip-shell
doas setcap cap_sys_rawio+ep /usr/bin/cheip-shell
doas rc-service cheip-shell restart
```

`setcap` is needed again after every shell replacement. `device-skia` is
the default renderer in `cross-shell.sh`; `device` is the tested armv7
build here.

### 4. Phone daemon (armv7)

The source is in `phone/`; the daemon is built separately from the shell:

```sh
SYSROOT=$(readlink -f "$PWD/sysroot")
(
	. scripts/cross-env.sh
	cd devices/microsoft-moneypenny-lte/phone
	cargo build --locked --release --target "$RTARGET" --bin cheip-phone
	llvm-strip "target/$RTARGET/release/cheip-phone"
)
```

Install it and its service on the phone only after the shared shell hook is
present:

```sh
doas install -m 0755 devices/microsoft-moneypenny-lte/phone/target/armv7-unknown-linux-musleabihf/release/cheip-phone /usr/libexec/cheip/cheip-phone
doas install -m 0755 devices/microsoft-moneypenny-lte/pkg/cheip-phone.initd /etc/init.d/cheip-phone
doas install -m 0644 devices/microsoft-moneypenny-lte/pkg/78-cheip-ims.rules /etc/udev/rules.d/78-cheip-ims.rules
doas udevadm control --reload
```

### 5. Device package

`devices/microsoft-moneypenny-lte/pkg/APKBUILD` defines
`cheip-device-microsoft-moneypenny-lte`. It installs `cheip-sleep`,
`cheip-modem-setup`, `cheip-sim-activate`, `cheip-ssdtool`, `cheip-jack`
with its OpenRC service, `cheip-xtra`, and the `cheip-phone` service and
udev rule. Its source files are all in `pkg/`.

### 6. Tests

```sh
(cd shell && cargo test --no-default-features --features screens --lib)
python3 -m unittest devices/microsoft-moneypenny-lte/test_dtb.py
(cd devices/microsoft-moneypenny-lte/pkg && \
 python3 -m unittest test_cheip_modem_setup test_cheip_jack test_cheip_xtra)
(cd devices/microsoft-moneypenny-lte/phone && cargo test --locked)
```

All tests must pass. The 636 host tests are the device-tree, modem setup,
headphone jack and XTRA tests; the phone daemon has its own Rust tests.
