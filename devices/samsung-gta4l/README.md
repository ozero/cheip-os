# Samsung Galaxy Tab A7 10.4 (2020) (`samsung-gta4l`)

## Hardware

- Model: Samsung Galaxy Tab A7 10.4 (2020), SM-T500 (Wi-Fi)
- Codename: `samsung-gta4l`
- SoC: Qualcomm Snapdragon 662 (SM6115), aarch64
- GPU: Adreno 610 (freedreno / Turnip)
- RAM: about 3 GB
- Storage: 32 GB eMMC

## Boot chain

postmarketOS boots a mainline 7.2 kernel through a device-specific U-Boot
chainloaded from Samsung ABL. There is no lk2nd.

- U-Boot: https://github.com/limonabisi/u-boot-gta4l
- Kernel: https://github.com/limonabisi/linux-gta4l
- postmarketOS ports: https://github.com/limonabisi/pmaports-gta4l
- Device page: https://wiki.nura.eco/wiki/Samsung_Galaxy_Tab_A7_(samsung-gta4l)

The U-Boot menu has a "Enter fastboot mode" entry, reachable with the volume
keys during boot. Download mode (Odin) is Volume Up + Volume Down while
plugging in the USB cable.

## Current status

Plain postmarketOS (Nura) boots and SSH over USB works. A hardware report from
2026-10-15 detected the DRM display (1200x2000), Himax HX83102E touchscreen,
Adreno 610, WCN3990 Wi-Fi, Bluetooth UART, WCD937x audio and Venus video
codec. Detection does not mean every path has been exercised end to end; only
boot, display and touch are currently marked as working in `device.json`.

Several panel variants exist. The bootloader selects the panel on the kernel
command line (`msm_drm.dsi_display0=...`). The Himax `lide_hsd` variant has a
firmware-header issue that the base port fixes with a converted firmware copy
in `/lib/firmware/updates`, a `modules-load.d` entry for `himax_hx83102e_spi`,
and a libinput calibration rule.

## To test

- GPU acceleration, Wi-Fi connectivity, Bluetooth, audio playback
- Battery and charging, suspend and resume
- Camera (no driver) and GPS

## Install

The image format and flash procedure for Cheip OS on this device are still
being verified. Do not flash bootloader, recovery or other internal partitions
while porting.

## Porting notes

The pmaports packages for this device live in the separate
`pmaports-gta4l` repository; the Cheip OS CI builds the image from those plus
the `cheip` packages produced by `scripts/pmaports-cheip.sh`.
