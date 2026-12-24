# Samsung Galaxy J2 Pro 2018 (`samsung-j2y18lte`)

SM-J250F: MSM8917 (Snapdragon 425, four Cortex-A53), 1.5 GB RAM, Adreno 308,
540×960 display. Maintainer: [Kyoto-v1](https://github.com/Kyoto-v1).

> **Not on postmarketOS yet.** This port runs Cheip OS on KaitoKID's Debian 13
> arm64 with [youheng7185's mainline kernel](https://github.com/youheng7185/linux_j2y18lte)
> and lk2nd. Builds, kernel config, patches and scripts live in
> [Kyoto-v1/j2pro-port](https://github.com/Kyoto-v1/j2pro-port), and
> updates come from that repository's signed releases.

## What works

Display, touch, GPU (freedreno), Wi-Fi, charging and battery level, USB,
power/volume/home keys, GPS, browser, Android apps through Waydroid
(LineageOS 20), updates over the air.

Not yet: calls and SMS (the modem registers, calls do not connect),
camera, flashlight, power off (restart works), rotation and sensors.

## Install

Android is gone after this; back up the phone first and copy the `efs`
partition to the PC (it holds the IMEI). Steps in [`install.json`](install.json).
The short form:

1. TWRP installed with Odin.
2. From the [install images](https://github.com/Kyoto-v1/j2pro-port/releases),
   in TWRP: Install, Install Image, `lk2nd.img`, Boot.
3. Reboot from TWRP: with no Cheip OS yet, lk2nd stops at its fastboot screen
   (`product: lk2nd-msm8952`).
4. `install.bat` (Windows) or `./install.sh`, or by hand:
   `fastboot -S 100M flash cache cache.img`, `fastboot -S 100M flash userdata samsung-j2y18lte.img`, `fastboot reboot`.

The kernel, device tree and initramfs sit on the ext2 `cache` partition,
where lk2nd finds `extlinux/extlinux.conf`; the root filesystem is on
`userdata` (label `debian-emmc`) and grows to the whole partition on the
first start.

Back to Android: a stock SM-J250F ROM with Odin.

## Credits

KaitoKID (Debian build, kernel config, device tree), youheng7185 (mainline
kernel), the lk2nd and msm8916-mainline people, Waydroid and LineageOS.
