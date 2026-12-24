# Samsung Galaxy Tab 3 10.1 Wi-Fi (GT-P5210, `samsung-santos10wifi`)

First x86 port of Cheip OS. Tested on a GT-P5210: it boots to the shell;
touch, Wi-Fi, charging, battery and the hardware keys work.

## Hardware

| Part | Chip | Linux 3.4 driver (stock) |
|---|---|---|
| SoC | Intel Atom Z2560 Cloverview, 32-bit, 4 threads | SFI platform, `BOARD_CTP_SAMSUNG` |
| RAM | 1 GB | |
| Display | 1280x800 MIPI, TC358764 bridge (i2c 11-000f), CMC624 (0-0038) | `pnwdisp` (DRM card0) |
| GPU | PowerVR SGX544MP2 | `pvrsgx` (closed userspace, not usable) |
| Touch | Atmel mXT1188S (2-004a) | `mxt1188s_ts` |
| Wi-Fi / BT | Broadcom BCM4334 | `dhd` |
| Audio | Wolfson WM1811 (1-001a) + Intel SST | `wm8994` |
| PMIC / charger | MAX77693 (6-0066) | |
| Fuel gauge | MAX17050 (7-0036) | `sec-fuelgauge` |
| Sensors | accelerometer (5-0019), BH1730 light (5-0029), YAS532 magnetometer (5-002e) | |
| Cameras | S5K5CCGX, DB8131M | `atomisp` |

## Why the downstream kernel

Mainline Linux removed SFI and the Medfield/Clovertrail platform code in
5.12, and the Cloverview display controller was never upstream. A mainline
port would mean reviving all of that (months of work). This port keeps the
postmarketOS 3.4.34 kernel and builds Cheip OS for 32-bit x86.

## Limits

- The shell draws on the CPU (`linuxkms-software`): no open SGX544 driver.
- No Android apps: Waydroid needs a 64-bit CPU and a recent kernel.
- No OTA kernel updates: the kernel stays at 3.4.

## Install

1. Back up: stock firmware `P5210XXUBNK2` for the exact model, kept on the computer.
2. Download mode: Volume Down + Power (+ Home where present), then Volume Up.
3. Flash with Odin 3.14.4 (Heimdall fails on this bootloader): `boot.img` to
   `BOOT`, the system image from the pmbootstrap export to `SYSTEM` (Odin
   cannot write a full-size sparse image). Never touch the bootloader, OSIP or
   the partition table (Re-Partition and Nand Erase off).
4. The first boot takes several minutes (the root partition is set up):
   the Samsung logo stays on screen meanwhile.

## Kernel 3.4 workarounds

All in this folder, nothing done by hand:

- `build/prepare-aports.sh` (pmaports, before the build):
  - the kernel source moved to santos10-dev (same tarball, same sha512);
  - `kernel/0001-x86-boot-gnu89.patch`: the kernel builds with GCC 15;
  - gzip initramfs: the kernel has no zstd (it reboots at the logo);
  - `postmarketos-initramfs`, on kernel 3.x only: `losetup` without
    `--direct-io=on` (the loop thread oopses in `get_user_pages_fast` and the
    root never mounts), and no `resize_root_partition` (`parted resizepart`
    on the loop device hangs).
- `pkg/` (package `cheip-device-samsung-santos10wifi`, updated over the air):
  - NetworkManager cannot add addresses on this kernel (netlink `EINVAL`):
    IPv4/IPv6 off in NetworkManager, a dispatcher script runs `udhcpc` on
    `wlan0` up; NetworkManager does not apply `ipv4.method` from its
    defaults, so a boot script sets it to `disabled` on each Wi-Fi profile
    as it is saved;
  - `go_hispeed_load` 60 for the `interactive` governor (it was 99: the
    shell drew its frames at 800 MHz);
  - the root filesystem grows online to fill its partition at boot (the
    shell grows the partition on the first boot; the loop device shows the
    new size from the second boot);
  - `SLINT_SCALE_FACTOR=1.1` (1280x800 at 150 ppi).
- The framebuffer stays at 32 bpp: the panel does not honour 16 bpp.
- Known issue: a large transfer over the USB network (tens of MB at full
  speed) restarts the tablet. Copy big files over Wi-Fi.

## Build

`build.sh <pmaports-dir> <repo-dir>` builds the kernel, the device package
of pmaports, the firmware package (the port is archived: not on the
mirror) and the initramfs, for x86. It needs the x86 build of the shared
system. `build.sh <pmaports-dir> <repo-dir> odin` also installs the image
(password from `CHEIP_INSTALL_PASSWORD`) and packs `cheip-santos10wifi.tar.md5`
for the AP slot of Odin.

## Drawing speed

`psbfb` maps the framebuffer uncached. The fbdev display of the linuxkms
backend copies only the redrawn rectangles, with 16-byte SSE2 stores (a full
screen: 16 ms instead of 40), and the wallpaper is fitted to the screen once.
A full-screen animation frame is about 50-60 ms (it was 130-180).
`CHEIP_FRAME_STATS=1` in `shell.env` logs render and copy times.
