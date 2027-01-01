# realme Pad (RMP2103)

Cheip OS runs on my realme Pad RMP2103. The shell starts, the panel lights up,
brightness and the hardware keys work. Touch works after setting
`touchscreen-inverted-y` (E98) and `touchscreen-inverted-x` (E99) in the
touch node. After E100 to E105 the shell runs on the Mali-G52 GPU (Panfrost
and femtovg) with CPU and GPU clocks raised, and it feels smooth. Wi-Fi and
Bluetooth (MT6631) bring up `wlan0` and `hci0` and scan in E106. Since E108
NetworkManager and BlueZ run on top: NetworkManager manages `wlan0` and
lists nearby networks, and BlueZ powers the controller. In E110 the user
confirmed that rotation works and reported Wi-Fi and Bluetooth OK; the logs
still show no WPA association or pairing. Auto-rotation is not available: the
sensors sit behind MediaTek's SCP sensor hub with proprietary firmware and no
mainline driver. Since E109 the rootfs feeds the shell's existing rotation path
a simulated IIO accelerometer fixed at 90 degrees, and the "Auto-rotate screen"
setting acts as a manual landscape/vertical switch. The user confirmed the
landscape image in E110, and noticed slight touch failures in the upper-middle
area of the screen. E111 logged touch in landscape: every touch reaches
libinput and the raw and transformed coordinates match, libinput still logs
29 to 54 ms client lag, and resting fingers make the touch driver release and
re-press the contacts (empty event frames). E112 changes the Himax driver to
defer the release 20 ms and cancel it when the next frame with points arrives;
a short test with up to three fingers logged 4 touches and no phantom
release/press pairs. The shell event loop is unchanged. E113 tried an
asynchronous page flip in the vendor Slint backend: the logs showed the page
flips landing and the GL framebuffer was not black, but the screen looked
black with E113 and also with the E112 shell as a control. I could not confirm
E113, so I reverted the vendor change and kept the patch outside the
repository. E114 and E115 kept showing a black screen even with the exact E112
cache and boot, while Android E72 showed the panel was fine. E116 found the
cause: the kernel E112 had been rebuilt without the panel DCS backlight changes
(they were in my working kernel tree but missing from patch 0004), so the
screen never got brightness. With the full panel patch in E116 the user
confirmed the interface is visible again. E110 also brings up USB networking
(ACM serial and ECM network over configfs): the host pings the tablet over
IPv6 link-local and SSH reaches Dropbear.
Anything listed in `works` in `device.json` is something I saw on this tablet;
everything else is in `missing`.

## The tablet

| | |
|---|---|
| Model | realme Pad RMP2103 (LTE). The Wi-Fi model is RMP2102 and will use codename `realme-rmp2102` |
| Product | RMP2103EEA (Europe, EUEX) |
| Device name | RE54C1L1 |
| SoC | MediaTek MT8786V/CA, MT6768 platform |
| CPU / GPU | 2x Cortex-A75 + 6x Cortex-A55 / Mali-G52 MC2 (Panfrost in mainline) |
| RAM / storage | 4 GB / 64 GB eMMC |
| Screen | 10.4 inch, 1200 x 2000 at 60 Hz |
| Panel | Himax HX83, stock name `hx83_hdp_dsi_vdo_txd`, video mode |
| Touch | Himax HX83102E (noflash) on SPI2, `himax,hx83102e_nf`. The vendor `gt9886` firmware files do not match the live device tree |
| Charging | SGM41510 on i2c5 0x6b, WT6670F USB PD on i2c7 0x37 |
| PMIC | mt6358 |
| Wi-Fi / Bluetooth | MediaTek MT6631; vendor gen4m and WMT modules ported in E106, NetworkManager and BlueZ in E108; user reports Wi-Fi and Bluetooth OK, real WPA connection and pairing still missing from the logs |
| Stock | Android 11, build `RMP2103_11_A.18`, kernel 4.14.186 |
| Bootloader | Unlocked (verified boot orange), rooted with Magisk v31.1 on a patched `boot` |

I read these values from the tablet with root and adb.

## What works

- **Boot**: mainline kernel 7.4.0-rc6-next starts from the `boot` partition.
  lk boots it directly, without lk2nd. The boot image is `boot.img`, with the
  board DTB and the patches in `kernel/` inside.
- **Display**: Himax HX83 panel at 1200 x 2000, 60 Hz.
- **Backlight**: brightness uses panel DCS commands 0x51 and 0x52 with the
  stock exponential LUT (max normal 3604). Off and on follow the stock Android
  11 deep sleep sequences; two off/on cycles ran clean.
- **Cheip OS shell**: cheip-shell 0.6.42 on an Alpine 3.25 aarch64 rootfs in
  the `cache` partition (400 MB, ext4), with `LIBSEAT_BACKEND=noop` and
  `SLINT_SCALE_FACTOR=2` (600 x 1000 logical pixels). The menu fits well at
  scale 2. Since E103 and E105 it renders with `linuxkms-femtovg` on the GPU,
  with CPU in `performance` and the GPU fixed at 950 MHz; the user called it
  "muy fluida! genial".
- **GPU**: Mali-G52 MC2 with Panfrost (E102), supply `mt6358_vgpu_reg`, plus
  `libLLVM.so.23.1` for Mesa gallium.
- **CPU frequency**: mediatek-cpufreq probes once the CPU and CCI nodes have
  `proc-supply` (E101).
- **Wi-Fi and Bluetooth (system level)**: E106 loads twelve vendor modules
  and `/etc/penny-*` tools from `/etc/cheip-conn.sh`; `wlan0` comes up and
  `iw scan` lists 24 BSS, and `hci0` reports HCI 5.1, BD_ADDR
  `00:00:46:76:63:01` and answers inquiry and LE scan. E107 adds
  NetworkManager 1.58.1, BlueZ 5.88, dbus and doas/cheip-helper. E108 fixes
  the missing setuid bit on `dbus-daemon-launch-helper` so D-Bus can start
  `wpa_supplicant`, adds `/var/run -> /run`, and makes `helper bt on` return
  0 without a custom device name. NetworkManager marks `wlan0` as managed
  (`disconnected`), `nmcli device wifi rescan` succeeds and `nmcli dev wifi
  list` shows 28 rows of nearby networks; `bluetoothctl` reports the
  controller Powered yes. A cosmetic `dev_addr_check` warning still appears
  when the driver registers `wlan0`/`wlan1`. E109 kept NetworkManager and
  BlueZ alive during the orientation test. In E110 the user reported that
  Wi-Fi and Bluetooth work on the tablet. The logs of that boot still show
  `wlan0` disconnected, no NetworkManager profiles and only an unpaired "tv"
  device, so a real WPA connection and pairing are not yet in the logs.
- **Landscape by default (E109, confirmed in E110)**: the existing
  auto-rotation path in cheip-shell 0.6.42 is used without recompiling. The
  rootfs bind-mounts `/usr/share/cheip-rmp2103/iio` over `/sys/bus/iio/devices`
  with a simulated accelerometer fixed at 90 degrees and seeds `autorotate=1`
  in `/.local/share/cheip/data.json`. The log shows the sensor found at
  `iio:device0`, `x -1000 y 0 z 0 -> Some(90)` and `screen at 90°`. In E110 the
  user confirmed the landscape screen ("la rotacion de la tablet ya va"); the
  logs show the shell alternating `screen at 90°` and `screen at 0°` as the
  "Auto-rotate screen" switch is used as a manual landscape/vertical switch.
  Touch works in landscape except for the slight failures in the upper-middle
  area listed under Known issues.
- **USB networking (E110)**: `/usr/local/bin/usb-net.sh` unbinds the legacy
  `g_serial` gadget and builds a configfs gadget with ACM (`ttyGS0`) and ECM
  (`usb0`) on `musb-hdrc.5.auto`. The host sees `1d6b:0104`, creates
  `enx021a7dda7102`, and `ping -6` to the tablet's link-local address
  `fe80::1a:7dff:feda:7101` answers (0.25 to 0.67 ms); SSH reaches Dropbear
  and is asked to authenticate. There is no DHCP server on the tablet yet, so
  the host stays on "getting IP configuration" and the test uses IPv6
  link-local; the ACM serial port on the host is `root:dialout` 0660 and not
  tested without root.
- **Hardware keys**: Volume + and Volume - show the volume HUD. Holding Power
  for 600 ms opens the power menu (Power off, Restart, Lock, Screenshot).
- **Touch**: the driver loads `FW_HX83102E_TXD.bin` and enables sensing. The
  touch node sets `touchscreen-inverted-y` and `touchscreen-inverted-x`; with
  both, taps, swipes and icons land where I touch (E99). The E98 and E99 runs
  used an LD_PRELOAD trace and a raw event reader that made the shell laggy;
  E100 removed them and E103/E105 moved rendering to the GPU. In landscape
  (E109) touch works in general, but in E110 the user reported slight
  failures in the upper-middle part of the screen; `cheip-shell.log` shows
  libinput "event processing lagging behind by 21 to 46 ms" warnings and then
  rate limiting. E111 logged 85 down and 83 up events raw and in libinput,
  all 133 transformed points matching the raw ones, so no touch is lost
  between the kernel and libinput. The 29 to 54 ms lag warnings remain: the
  shell renders and waits for the DRM page flip in its event loop thread
  (`drmoutput.rs wait_for_page_flip`), so it does not read libinput while it
  draws. With two or three fingers resting on the screen E111 also sees the
  driver release all slots (`TRACKING_ID -1`, `BTN_TOUCH 0`) and press them
  again 8 ms later at the same point: the Himax driver treats an event with
  zero points (`num_points` 0x00 or 0xff) as all fingers lifted. E112 fixes
  that in the driver (patch 0006): an empty frame only schedules a 20 ms
  delayed release, and the next frame with points cancels it. In the E112
  test (4.9 s, up to three fingers at once) the raw log has 4 down and 4 up,
  tracking ids 0 to 3 without gaps and no phantom pairs; no libinput lag
  warning appeared in that short session. The user confirmed E112: "mucho
  mejor, seguimos". E118 identified the camera sensors in live Android: rear hi846a_mipi_raw (id 0x4608, i2c2, MCLK 24 MHz) and front gc08a3b_mipi_raw (id 0x8a3, i2c4, MCLK 26 MHz); mainline still has no MTK camera host driver.

## What I tried

`experimentos.md` has the full log (E1 to E116), `reportes/` has the reports
for E71 to E118, and `progreso.md` summarizes each phase, what failed and what
is left.

- Boot bring-up (E1 to E36): lk checks the boot header and applies the dtbo
  overlays, so the DTS needs the symbols and reserved memory lk expects. After
  removing the ramoops conflict I got the USB serial gadget, the eMMC, pstore
  logs in `expdb`, DSI and OVL, then the panel and backlight.
- Display and backlight (E71 to E92): the stock firmware sets brightness through
  panel DCS 0x51. The SGM37604A never answered on I2C, so I dropped it and used
  the panel backlight. Off and on follow the stock deep sleep sequences.
- Touch (E78 to E99): I wrote the Himax HX83102E driver, put its firmware in the
  initramfs, traced libinput with an LD_PRELOAD library and measured the
  transformed coordinates. In E97 a tap reached Slint through the power menu
  scrim. E98 added `touchscreen-inverted-y` and recovered the E97 logs from
  the cache; that first boot showed no image because the repo DTS still had
  the old SGM backlight property, so E98b also synced the DTS with the tested
  E92 tree. With Y inverted the vertical axis matched but the horizontal one
  did not. E99 added `touchscreen-inverted-x`; the user then reported that
  touch works well. The driver calls `touchscreen_report_pos()`, which
  honours those properties.
- Smoothness (E100 to E105): E100 confirmed the E99 lag was the tracing. E101
  added `proc-supply` to the CPU/CCI nodes so cpufreq works; E102 enabled
  Panfrost with `mali-supply`; E103 added `libLLVM.so.23.1` so femtovg renders
  on the GPU; E104 set the CPU governor to `performance`; E105 pinned the GPU
  at 950 MHz and trimmed the rootfs. The user confirmed it feels smooth.
- Connectivity (E106 to E108): E106 ported the vendor connectivity modules and
  `/etc/penny-*` helpers. Load order matters: `penny-wmtd-init` right after
  `wmt_drv`, then the Bluetooth and WLAN modules. Wi-Fi scans and HCI
  responds. `xkb` was restored after E105. E107 added NetworkManager, BlueZ,
  dbus and doas/cheip-helper; E108 fixed the setuid helper that D-Bus needs
  to start `wpa_supplicant`, added `/var/run -> /run` and fixed `bt on`
  returning 1 when no device name is set. NetworkManager now manages `wlan0`,
  rescans and lists 28 networks; BlueZ powers the controller. Real WPA
  connection and pairing still need testing.
- Orientation (E109): auto-rotation hardware is out of reach because the
  sensors sit behind MediaTek's SCP sensor hub. Instead the rootfs presents a
  simulated IIO accelerometer fixed at 90 degrees and seeds `autorotate=1`; the
  logs show the existing shell rotation path turn the screen to 90 degrees.
  The "Auto-rotate screen" setting acts as a manual landscape/vertical switch.
  The user confirmed landscape in E110 and reported Wi-Fi and Bluetooth OK,
  but noted slight touch failures in the upper-middle area in landscape.
  E111 (passive log) shows no lost touches in libinput and no coordinate
  mismatch; it keeps the libinput lag warnings and finds phantom
  release/press pairs with resting fingers. E112 defers the empty-frame
  release in the Himax driver: 4 touches with up to three fingers, tracking
  ids 0 to 3 and no phantom pairs.
- Shell event loop (E113, not confirmed): I tried an asynchronous page flip
  in the vendor Slint linuxkms backend (calloop display event source,
  `page_flip_pending`, `swap_buffers` without waiting). Logs showed 12 page
  flips landing and `glReadPixels` rows not black, DSI enabled and DRM plane
  0 rotating. With `screen_timeout=5` `bl_power` stayed 0 until two Power
  presses. The screen looked black with E113 and also with the E112 shell
  as a control, whose cache still carried the E111 LD_PRELOAD trace. I
  reverted the vendor change and kept the patch in
  `work-e113/e113-page-flip-async.patch`.
- Black screen (E114 to E116): E114 used the exact E112 cache and boot and
  was still black. E115 added SSH and IPv4 in `usb-net.sh`; forcing the SGM
  backlight (GPIO 34 high) still gave no light, and Android E72 showed the
  panel was fine. E116 found that patch 0004 lacked the panel changes from
  E76-E92 (stock sequence, `has_backlight`, stock brightness LUT and
  `prepared`); the rebuilt E112 kernel only had the SGM backlight, which
  never answers on I2C. I rebuilt the kernel with the full panel driver and
  the E112 touch driver: `14014000.dsi.0` appeared with brightness 3840 and
  the user confirmed the interface is visible. Patch 0004 and its APKBUILD
  checksum are now updated.
- USB networking (E110): the configfs gadget with ACM and ECM comes up as
  `usb0`; the host pings the tablet over IPv6 link-local and SSH reaches
  Dropbear. There is no DHCP server on the tablet yet.
- Next: retest the asynchronous page flip on the working E116 kernel and
  measure the libinput lag, get a logged WPA connection and Bluetooth
  pairing, finish USB networking (DHCP, ACM console), then charging, audio,
  suspend, camera and the standard install.

## Install

These are the steps I ran on my tablet. Back up first: they overwrite `boot`
and `cache`, and without the stock images there is no way back to Android. I
keep my stock `boot.img` and `cache.img` from before the tests.

1. Unlock the bootloader and save the stock `boot` and `cache` images
   somewhere safe.
2. `adb reboot bootloader`
3. `fastboot flash boot boot.img`
4. `fastboot flash cache cache.img`
   In my tests this was a 400 MB ext4 image with the Alpine/Cheip aarch64 rootfs
   and cheip-shell, built locally. The cloud "Port images" workflow does not
   build the aarch64 Cheip packages yet.
5. `fastboot reboot`

To go back to Android, flash the stock images again:

```sh
fastboot flash boot stock-boot.img
fastboot flash cache stock-cache.img
fastboot reboot
```

The userdata install in `install.json` (`fastboot flash userdata
realme-rmp2103.img`) has not been tested end to end. I keep it there as the
standard install for later.

## Kernel

The kernel is mainline 7.4.0-rc6 from mt6768-mainline/linux, pinned to commit
`3691632d783d102dda1b201378ad84b2cc276d45`. The tarball of that commit has
sha512 `b741a3ff56b45f6f818be7f0cacab50f20dd3ffe637d6392731094dab06b212173dad337a65d11100b318df564b014deca024327fc5e9a43c6cbc037f74dad54`.
`build.sh` fetches that commit, checks the sha512 before building, adds the
seven patches in `kernel/` and the config in
`kernel/config-realme-rmp2103.aarch64`. The hash is also in `kernel/README.md`
and in the APKBUILD.

## Layout

| Part | Where |
|---|---|
| Device package | `device-realme-rmp2103/` (`deviceinfo`, `kernel-cmdline.conf`, `APKBUILD`) |
| Kernel package | `pmaports/linux-realme-rmp2103/APKBUILD` |
| Kernel patches and config | `kernel/` |
| Build script | `build.sh <pmaports-dir> <repo-dir>` |
| Device data | `device.json`, `install.json` |
| Board DTS | `mt6768-realme-rmp2103.dts`, `mt6768-realme-rmp2103-lk-compat.dtsi` |
| History | `experimentos.md`, `progreso.md`, `reportes/` |
| Photos | `evidencias/` |

## Known issues

- Touch works with both axes inverted (E99). In landscape (confirmed in
  E110) the user noticed slight failures in the upper-middle part of the
  screen. E111 finds no lost touches in libinput and matching coordinates,
  but libinput still logs 29 to 54 ms lag warnings (the shell waits for the
  page flip inside its event loop). E112 defers the empty-frame release in
  the Himax driver (20 ms, cancelled by the next frame with points); a short
  test with up to three fingers logged 4 touches, tracking ids 0 to 3 and no
  phantom release/press pairs. The shell event loop is still unchanged. E113
  tried an asynchronous page flip but it is still unconfirmed. E116 fixed the
  black screen (patch 0004 was missing the panel DCS backlight changes), so
  E113 can be retested on the working kernel.
- Wi-Fi and Bluetooth (MT6631) use ported vendor modules; driver and user-space
  layers come up, and the user reported both OK in E110, but a real WPA
  connection and Bluetooth pairing are still missing from the logs.
- The SGM41510 charger and the WT6670F PD controller have no mainline driver.
- Audio, suspend, automatic rotation and camera are not done. Landscape by
  default (E109) and the Auto-rotate switch are confirmed (E110). Camera was
  opened in E111 ("recents: picture of camera 2000x1200") but there is no
  mainline camera driver yet; the user reported it does not work.
- USB networking (E110) works over IPv6 link-local, with no DHCP server on the
  tablet, the ACM console untested (0660 root:dialout on the host) and a
  cosmetic `write error: Invalid argument` when configfs is mounted.
- The cloud CI build of the aarch64 Cheip packages is not green yet. My tests
  use a local aarch64 rootfs in the `cache` partition.
