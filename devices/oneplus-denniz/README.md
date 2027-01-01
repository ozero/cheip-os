# OnePlus Nord 2 5G (`oneplus-denniz`)

MediaTek MT6893 (Dimensity 1200-AI), 8 GB RAM, 1080×2400 AMOLED,
8/128 GB UFS, non-A/B partitions. 64-bit (`aarch64`).

Status: **port in progress / bring-up**. Mainline Linux boots from the stock
OnePlus LK, and a Cheip OS image is installed on `userdata` with USB NCM
networking/SSH (`user@172.16.42.1`). Display, touch, the Panfrost GPU and
Cheip shell, USB networking, charging, the BQ28Z610 battery fuel gauge,
Wi-Fi, Bluetooth, speaker audio, microphone capture, haptics, the alert
slider, s2idle suspend and the modem (SIM registration, IPv4 mobile data
and SMS sending) work; calls, earpiece/headset audio, camera, ambient-light/
proximity sensors and NFC are still missing. It is not yet installable
through the Cheip OS installer.

## Hardware notes

- Panel: Samsung **AMS643YE05** AMOLED (vendor driver name
  `oplus20615_samsung_ams643ye05_1080p_dsi_cmd`), 1080×2400, command mode,
  DSC. The vendor dtbo creates `panel1@0` (YE01) and `panel2@0` (YE05) under
  `dsi@1400e000`; the DSI ports endpoint and `lcm=` cmdline select
  `panel2@0`, so the driver must match the YE05 compatible and keep the
  panel supplies in the base DTB for the dtbo merge.
- Panel bias: **FAN53870** on I2C8 (`0x35`), LDO5 at 1.504 V. I2C8 uses
  `ch_offset_default = <0x100>`: controller registers live at `base +
  0x100`, offset 0 is the shadow/CCU bank. The mainline `i2c-mt65xx` driver
  needs `ch_offset_default` support; without it every I2C8 transfer times
  out and the panel cannot power up.
- Touch: **FocalTech FT3518** on I2C0 (`0x38`), IRQ GPIO21, reset GPIO20,
  MT6360 LDO2 (`vtp`) 3.0 V. Mainline `edt-ft5x06` probes it with the
  generic FT5x06 path when given a `vcc` supply fallback. I2C0 uses
  `clock-div = <1>` (the vendor DTS value 5 made the mainline driver run
  the bus at ~2 MHz), and the driver reads reports with the vendor FT3518
  protocol (registers 0x01/0x10/0x3E, TD_STATUS point count, active-slot
  release). Touch is reliable in the Cheip OS shell.
- GPU: Mali-G77 MP9 via mainline Panfrost (`/dev/dri/renderD128`); Mesa
  26.3.3 uses the G57-compatible product ID exposed by the kernel patch.
  The Cheip OS shell renders on the GPU (FemtoVG) instead of llvmpipe.
- Charger: **MT6360** on I2C5 (`0x34`). The OnePlus bootloader leaves
  `CHG_EN` (CHG_CTRL2 bit 0) cleared and expects userspace to clear FSLP
  and enable charging; the patch sets CHG_EN and clears FSLP/OPA at probe.
  The BQ28Z610 fuel gauge is on I2C7 (`0x55`) via the mainline `bq27xxx`
  driver.
- USB: MTU3 gadget; a configfs ACM + RNDIS gadget gives a serial root shell
  and `172.16.42.1/24` network for bring-up.
- Wi-Fi/Bluetooth: MTK connsys (MT6635, CONNAC2X2_SOC3_0) with `wlan0`,
  `wlan1`, `p2p0`, `ap0` and `hci0`. The built-in mainline drivers request
  `conninfra.cfg`, `WIFI_RAM_CODE_soc3_0_1a_1.bin`, `soc3_0_ram_*`,
  `BT_FW.cfg` and the stock NVRAM blobs. `90-denniz-nvram.sh` runs in the
  initramfs, mounts `nvdata` read-only and writes
  `APCFG/APRDEB/WIFI` and `BT_Addr` into `/sys/kernel/mtk_nvram/*` before
  the drivers' deferred loaders time out. `deviceinfo_super_partitions`
  maps the stock `super` logical partitions with `make-dynpart-mappings`;
  `90-denniz-connsys-firmware.sh` mounts the vendor partition read-only and
  stages the connsys files (including the `wifi.cfg` alias of
  `wifi_20831.cfg`) into the initramfs and rootfs
  `/lib/firmware/postmarketos` paths. No vendor blobs are committed to the
  repository. NetworkManager is configured to manage `wlan0` only (`wlan1`,
  `ap0` and `p2p0` are unmanaged).
- Suspend: the kernel supports s2idle (`echo freeze`). Only the MT6358
  PMIC IRQ is armed as a wakeup source, covering the RTC alarm and the
  power/volume keys. The touch driver suspends safely with its optional
  regulators guarded, and the MTK WiFi AXI host IRQ is deliberately not
  armed for system wakeup (WoW is not implemented yet) so firmware
  interrupts do not abort suspend; normal WiFi IRQ handling continues
  after resume. `/usr/libexec/cheip/cheip-sleep` (shipped in
  `cheip-device-oneplus-denniz`) is called by the Cheip shell for automatic
  sleep when the screen is off: it sets the RTC wakealarm, refuses while
  plugged in, while sound/flashlight/packages are active, restores the
  backlight off state on RTC wake, and wakes the screen on power key.
- Boot chain: OnePlus LK loads `boot` and applies its signed `dtbo`
  (entry 2) to the DTB. The stock dtbo must stay flashed; the base DTS
  carries the 29 dummy labels its fixups reference, and must **not** have
  fixed reserved-memory mblocks (LK checks for conflicts and loops with
  `fatal error keep while (1)`). `ramoops` is passed on the kernel cmdline.

## Current status

Works in mainline 7.3.3 + postmarketOS edge (console/openrc):

- Mainline Linux 7.3.3 boot from LK (with stock dtbo)
- postmarketOS rootfs on userdata (nested GPT, auto-resized to 103.3 GB)
- USB RNDIS network (`usb0`, `172.16.42.1/16`) and SSH (`user@172.16.42.1`)
- DRM/KMS display: `card1-DSI-1` connected/enabled 1080×2400, `/dev/fb0`,
  backlight `1400e000.dsi.1`
- Touch input (FT3518/FT5x06) with reliable taps and drags
- GPU rendering through Panfrost and the Cheip OS shell (FemtoVG GPU
  renderer, booted from userdata)
- MT6360 charging enabled (status reads Full on a full battery)
- BQ28Z610 fuel gauge on I2C7 (`0x55`): `bq28z610-0` reports capacity,
  voltage, current, charge, temperature and cycle count (`capacity=64`,
  `status=Charging`, 8.16 V dual-cell pack)
- Wi-Fi: `wlan0`/`wlan1`/`phy0`; firmware is extracted at boot from the
  stock `super` vendor partition (no local firmware package required),
  NetworkManager scans 2.4/5 GHz, associates to WPA2 access points,
  completes DHCP and passes traffic (gateway/Internet ping and HTTP) across
  deep-sleep wake and reconnect. The kernel patch restores the MTK WFDMA TX
  rings that firmware backup/restore leaves unprogrammed after deep sleep.
- Bluetooth: `hci0` (BD address from nvdata `7E:9F:46:B1:57:64`), BlueZ
  powers it on and `bluetoothctl scan on` discovers devices (`bluez`,
  `bluez-openrc`, `bluez-btmgmt` installed for testing)
- Audio: dual NXP TFA9874 speaker amps on I2C8 (`0x34`, `0x37`, revision
  `0x0c74`) driven by AFE I2S3 through a `mediatek,mt6893-denniz-mt6359`
  sound card (`mt6893_mt6359`); 48 kHz S16_LE stereo playback works with
  the original TFA9874 driver (patch 0010). `denniz-audio.start` restores the
  volatile I2S3 mixer routes after each boot, and `50-denniz.conf` provides
  a 48 kHz S16_LE dmix default so the shell player, browser and system sounds
  can share `hw:0,0`. The MT6359 PMIC codec is wired through MTKAIF; main
  microphone capture (`UL1`/ADDA) is verified. Earpiece/TFA channel
  selection and call downlink/uplink routing are still being finished.
- Modem: MD1 through the mainline CCCI/CCIF/DPMAIF/SCP stack (patch 0022),
  with the stock R_11 SCP mailbox tables, MT6315 modem rails, a private
  modem filesystem working copy and the audited RPC policy. After the bring-up
  helper starts SCP and MD (`takeover`, `on`, `release-with-dl`), the modem
  reaches HS2/CCISM state 5, the SIM registers (`AT+CPIN? READY`,
  `AT+CEREG: 3,1`), IPv4 mobile data passes DNS/TCP/ping and SMS sending
  succeeds (`+CMGS`). ModemManager AT integration and boot-time automation
  are not wired yet; voice calls are still under bring-up.
- Suspend/s2idle: automatic sleep via `cheip-sleep` (Cheip shell helper),
  wakes on RTC alarms and power/volume keys, WiFi reconnects and passes
  traffic after resume; screen stays on when woken by the power key
- Haptics: Awinic AW8697 LRA driver on I2C9 (`0x5a`), reset GPIO110,
  IRQ GPIO135. Chip ID reads `0x97`, F0 calibration trims to `0x09`, and
  FF_RUMBLE effects drive the motor (checked by reading GLBSTATE 0x07 while
  playing). I2C9 uses `imp_iic_wrap_e` clock index 1 and the shared APDMA
  clock `0x49`; the vendor DT's index 2 / DMA index `0x70` do not exist in
  the mainline clock providers.
- Alert slider: two Magnachip **MXM1120** Hall sensors on I2C9 (`0x0c`
  down, `0x0d` up), already present in the stock dtbo merge. The mainline
  driver powers them, initialises the 80 Hz 10-bit measurement mode, polls
  every 100 ms while awake and reports top/middle/bottom as `EV_ABS`
  `ABS_SND_PROFILE` (`SILENT`/`VIBRATE`/`RING`). The `up - down` raw
  difference is about +70 at the top, +3 in the middle and -67 at the
  bottom; a 30-count threshold with a two-sample debounce selects the
  position. Polling is disabled during s2idle and restarted on resume;
  `/sys/bus/i2c/devices/9-000c/raw` and `9-000d/raw` show the raw values.
  The front ambient-light/proximity sensor is a **TCS3701** handled by the
  MTK SCP sensor hub/NanoHub firmware, and the MN29005 rear ALS node in the
  dtbo has `available_sensor = <0>` on this project, so no AP-I2C light
  sensor is populated.
- Minimal bring-up initramfs with ACM serial console + RNDIS shell

Missing / not ported yet:

- calls and earpiece/headset/call audio, ModemManager/boot-time modem
  automation, camera, ambient-light and proximity sensors (TCS3701 behind
  the MTK SCP sensor hub/NanoHub), NFC, deep SoC suspend (s2idle works;
  WiFi WoW/broad wakeup not implemented)
- installer/release integration: the Cheip OS shell runs locally on the
  device, but the port is not yet built and tested as an official image

## What's here

- [`device.json`](device.json): status and hardware summary.
- [`build.sh`](build.sh): copies the device and kernel packages into pmaports
  and builds `linux-postmarketos-mediatek-mt6893` and
  `device-oneplus-denniz` with pmbootstrap. Wi-Fi/Bluetooth firmware is
  extracted from the stock `super` vendor partition at boot; no local blob
  package is needed.
- [`device-oneplus-denniz/`](device-oneplus-denniz): postmarketOS device
  package: deviceinfo (mainline boot image layout, split gzip initramfs),
  kernel cmdline, and the initramfs NVRAM/firmware hooks.
- [`pkg/`](pkg): `cheip-device-oneplus-denniz` package (shell display
  settings and `cheip-sleep` automatic sleep helper).
- [`install.json`](install.json): fastboot install steps (keep the stock
  dtbo; write only `boot` and `userdata`).
- [`kernel/`](kernel): numbered kernel patches against
  `tupo-not/linux` branch `7.3.3-mt6893-infinix-x6710`
  (commit `20cad468a6a9e4d326a896fcfe524b30a451bb47`), plus a README with
  the build commands. Includes the denniz DTS, defconfig, AMS643YE05 panel
  driver, FAN53870 regulator driver, FT3518 vcc fallback and vendor report
  protocol, I2C ch_offset and per-transfer control fixes, I2C0 clock-divider
  fix, MediaTek v2 DSI late-panel fixes, MT6360 charger enable, BQ28Z610
  fuel gauge, TFA9874 speaker amps, AW8697 haptics, the Panfrost G77
  product-ID fix, a longer NVRAM staging retry window so the built-in
  connsys drivers pick up the blobs staged by the initramfs hook, MT6893
  WFDMA TX-ring restoration after deep sleep for WPA2 data TX, touch
  suspend/resume optional-regulator guards, keeping the WiFi host IRQ out
  of the wakeup path so s2idle suspends reliably, and the MXM1120 alert
  slider driver.

## Install

This port is still in bring-up and is not yet in the Cheip OS installer.
The web installer steps for the eventual image are in `install.json`; the
manual way to try a locally built image is:

1. Unlock the bootloader and keep the stock signed `dtbo` flashed. Never
   erase or overwrite `dtbo`, `persist`, `modem`, `nvram`, `nvcfg`,
   `nvdata`, `super`, `lk` or `seccfg`.
2. Build the kernel and postmarketOS device package with `sh build.sh`.
   Build/export a test image with pmbootstrap. Keep the stock `super`
   partition intact: Wi-Fi/Bluetooth firmware is read from its `vendor`
   logical partition on boot.
3. With the phone in fastboot, write the boot image and the rootfs image:
   `fastboot flash boot <boot>.img` and `fastboot flash userdata <rootfs>.img`.
   `userdata` is overwritten; back up anything you need first.
4. `fastboot reboot`. The first boot takes longer while the filesystem grows
   and USB networking appears; SSH over USB NCM at `user@172.16.42.1`.

To go back, flash a stock OxygenOS `boot` image and restore `userdata` from
a backup or a stock ROM.

## Bring-up notes

The DTB must be built with symbols (`DTC_FLAGS_... += -@`) so LK can apply
the signed dtbo. The boot image must be packed with `--base 0x40000000
--kernel_offset 0x0` (kernel text_offset is 0), with the DTB at
`0x47c80000`. Flashing is done with `fastboot flash boot boot.img` or via
UBports recovery `dd` to `/dev/block/by-name/boot`; never overwrite
`persist`, `modem`, `nvram`, `nvcfg`, `nvdata`, etc.

**Split initramfs is required**: a single boot image with the full ~22 MB
kernel+ramdisk and ~8 MB XZ initramfs did not boot (LK looped before the
kernel printed anything). The device package sets
`deviceinfo_create_initfs_extra="true"` and
`deviceinfo_initfs_compression="gzip"`, producing a ~16 MB `boot.img` with a
~1.5 MB stage-1 initramfs and an `initramfs-extra` in the pmOS `/boot`
partition. Normal boot (without `pmos.debug-shell`) keeps the RNDIS gadget
alive across `switch_root`; the debug-shell ACM teardown path can drop USB,
so use the debug shell only for initramfs-level debugging.
