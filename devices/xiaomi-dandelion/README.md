<h1 align="center">Cheip OS on the Xiaomi Redmi 9A</h1>

<p align="center"><code>xiaomi-dandelion</code> · M2006C3LG · MediaTek Helio G25 · PowerVR GE8320 · 2 GB RAM</p>

<p align="center">
  <img src="screens/home.webp" width="23%" alt="Home screen on the Redmi 9A">
  <img src="screens/about.webp" width="23%" alt="About phone: Cheip OS 0.6.46, Xiaomi Redmi 9A">
  <img src="screens/about-kernel.webp" width="23%" alt="About phone: 64-bit, kernel 7.4.0-rc7">
  <img src="screens/settings.webp" width="23%" alt="Settings: battery 100 %, charging">
</p>

<p align="center"><i>Taken from the phone's own screen, drawn by its GPU.</i></p>

A 2020 budget phone on a mainline-based Linux 7.4 kernel. Cheip OS starts by itself, touch works and the interface
runs on the GPU.

> [!NOTE]
> There is no image to download yet: [`build.sh`](build.sh) builds the kernel and the GPU driver, the root filesystem is
> put together by hand (Install).

## What works

| | Hardware | Notes |
|:-:|---|---|
| ✅ | Boot, display, touch | 720×1600, 60 Hz |
| ✅ | GPU | PowerVR GE8320, OpenGL ES |
| ✅ | Wi-Fi (2.4 GHz) | 2.4 to 3.1 MB/s down, 1.6 to 2 MB/s up, moves between access points |
| ✅ | System update | 0.6.40 to 0.6.46 over the air |
| ✅ | Speaker, volume | a tone played by the phone, measured with its own microphone |
| ✅ | Flashlight, brightness | from the quick settings |
| ✅ | Battery and charging status, USB, volume and power keys | |
| ☑️ | Earpiece, vibration, light, proximity, accelerometer | auto-rotate not tried yet |
| ☑️ | Bluetooth | turns on and finds devices; audio not tried |
| ❌ | Suspend, headphone jack, Android apps | not done |
| ❌ | Cameras, modem, GPS | no driver |

✅ checked under Cheip OS · ☑️ checked on this phone and kernel, not yet through the Cheip OS apps · ❌ missing

Networks that require protected management frames (WPA3, "PMF required") do not work: the Wi-Fi driver has no support for
them.

## Install

Draft: **there is no image to download yet**. These are the steps used on the porter's phone with a hand-built system.
Everything on the phone is erased. Back up first and charge to at least 50 %.

1. Unlock the bootloader.
2. Copy the firmware from your own phone (below) and build, as root on aarch64 Alpine (a container is fine):

   ```sh
   FW=<firmware dir> sh devices/xiaomi-dandelion/build.sh out     # out/boot.img, out/mesa-gl.tar.gz
   ```

   Pack an Alpine or postmarketOS root filesystem (ext4) with `cheip-shell`, `postmarketos-ui-cheip`,
   `cheip-device-xiaomi-dandelion`, `mesa-gl.tar.gz` unpacked in `/opt` and the touch firmware in `/lib/firmware`.
3. With the phone off, hold Volume Down + Power: fastboot. Connect the cable.
4. Write the images (`vbmeta.img` is the stock one):

   ```sh
   fastboot --disable-verity --disable-verification flash vbmeta vbmeta.img
   fastboot flash boot out/boot.img
   fastboot flash userdata rootfs.simg
   fastboot reboot
   ```

Never write to `preloader`, `lk`, `nvram`, `nvdata` or `md1img`. Back to MIUI: flash the stock fastboot ROM for dandelion.

## Kernel

`build.sh` does all of this. Base: [Linux-Mainline-on-MT6765/linux-mt6765](https://github.com/Linux-Mainline-on-MT6765/linux-mt6765), commit
`00bf501d5d6c` (7.4-rc7), then [`kernel/`](kernel) in order, with `config-xiaomi-dandelion.aarch64` as `.config`:

```sh
for p in kernel/0*.patch; do git apply "$p"; done
make ARCH=arm64 Image mediatek/mt6762g-xiaomi-dandelion.dtb
```

Xiaomi's LK crashes on a raw mainline image, so the kernel and its device tree are packed into
[uniLoader](https://github.com/ivoszbg/uniLoader) (`kernel/uniloader.config`), which looks like a stock kernel to LK.
LK write-protects `boot` in a normal start: try a new kernel in `recovery` first.

### Likely useful on other MT6765 phones (Redmi 9C and others)

Found the hard way on this phone; not tried on other models.

- **Reserve the modem's memory.** LK loads the modem firmware at `0x8e000000` (128 MB) and leaves it running. Without a
  reserved-memory node it writes over programs and the kernel: random crashes, damaged files (0001).
- **No CPU voltage below 0.8 V.** Tables read from the stock kernel go down to 0.61 V; at 900 MHz / 0.619 V the phone
  crashed at once (0001).

## Firmware

Not here: it is not ours to share. `build.sh` wants these in `FW`:

- from your own phone's stock `vendor` partition: `soc1_0_ram_bt_1_1_hdr.bin`, `soc1_0_ram_wifi_1_1_hdr.bin`,
  `soc1_0_ram_mcu_1_1_hdr.bin`, `soc1_0_patch_mcu_1_1_hdr.bin`, `WIFI_RAM_CODE_soc1_0_1_1.bin`;
- `stock.dtb`: the `dtb` that `unpack_bootimg` takes out of your stock `boot.img` (LK wants one there);
- `rogue_22.87.104.18_v1.fw` from Imagination's linux-firmware, branch `powervr`.

The touchscreen needs `novatek_ts_hlt_fw.bin`, also from `vendor`, in `/lib/firmware` of the root filesystem.

## GPU

Alpine's Mesa has no driver for the GE8320. Used here: the Gallium `powervr` driver of
[mesa-pvr-ge8320](https://github.com/Linux-Mainline-on-MT6765/mesa-pvr-ge8320), commit `36bb74ad963`, plus [`mesa/`](mesa).
`build.sh` builds it; `shell.env` uses `/opt/mesa-gl` when it is there and the CPU renderer otherwise.

Frame rate of the quick settings opening and closing, measured as page flips:

| | frames per second |
|---|---|
| released shell (FemtoVG), driver as it was | 14 |
| released shell, driver with the patches here | 23 |
| shell built with Skia (`--features device-skia`) | 33 |

Pages of the home screen and Settings scroll at 60 most of the time with Skia. The released 64-bit shell has no Skia.
`shell.env` takes one from `/opt/cheip-skia/cheip-shell` when `/opt/cheip-skia/version` names the installed version
(`0.6.46-r0`), so an update never leaves an old shell running.

## The package

[`pkg/`](pkg) is `cheip-device-xiaomi-dandelion`: screen backend, speaker and microphone routing, a `Master` volume, sensor
ranges, the phone's own Bluetooth address (read from its `nvdata` partition at every start), Wi-Fi settings, and what a
system update brings (`ota-packages`: without it the update asked for the Lumia kernel and failed). Built with abuild, installed and
checked after a restart on the porter's phone; not built by a release yet.

## Known traps

- `cheip-shell`'s first start grows the root partition. On this phone it already fills `userdata`; the porter's
  phone has `/var/lib/cheip/grown` created beforehand, so that step is untested here.
- The kernel shows a second, empty battery (the charger chip's): not fixed yet.
