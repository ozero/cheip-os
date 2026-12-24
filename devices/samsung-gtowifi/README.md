# Samsung Galaxy Tab A 8.0 (2019) Wi-Fi (`samsung-gtowifi`)

> **In progress.** Nothing has been booted on the tablet yet. The folder
> holds the kernel, the device package and the install steps, ready for the
> first bring-up.

SM-T290, the Wi-Fi-only tablet: SDM429 (Snapdragon 429, four Cortex-A53),
2 GB RAM, Adreno 504, 1280×800 8-inch IPS (ILI9881C panel), WCN36xx Wi-Fi
2.4/5 GHz, 3.5 mm jack, front and rear cameras. No modem, no GPS, no flash:
this is the Wi-Fi model (the LTE SM-T295 is not covered).

## Install

Cheip OS runs from the internal memory (userdata). Android is gone after
this; back up the tablet first. lk2nd already sits in the boot partition and
is never touched: `fastboot flash boot` writes 512 KiB into the partition,
behind it (lk2nd README). Steps in [`install.json`](install.json). The short
form:

1. lk2nd installed (it is on this tablet) and fastboot on the computer.
2. `fastboot flash userdata samsung-gtowifi.img` — the rootfs.
3. `fastboot boot samsung-gtowifi-boot.img` — a test from RAM: the boot
   partition stays as it is.
4. `fastboot flash boot samsung-gtowifi-boot.img` — the boot image, behind
   lk2nd.
5. `fastboot reboot`.

Back to Android: `fastboot flash boot stock-boot.img` and
`fastboot flash userdata stock-userdata.img` (or Odin with the stock
firmware).

## What's here

- [`device.json`](device.json): status, what works.
- [`device-samsung-gtowifi/`](device-samsung-gtowifi): the pmaports device
  package (`deviceinfo` + `APKBUILD`), copied to `device/testing` by
  [`build.sh`](build.sh) or by the Port images workflow.
- [`kernel/`](kernel): `linux-samsung-gtowifi` builds
  [yarons/linux_msm89x7](https://github.com/yarons/linux_msm89x7) branch
  `gtowifi/android-7.2.8-r21` (msm89x7-mainline 7.2.8 plus the whole
  gtowifi board work: `sdm429-samsung-gtowifi.dts`, MDP5 + 12nm DSI PHY +
  ILI9881C panel, PMI632 charger/gauge, wcn36xx Wi-Fi, ADSP audio with the
  aw87319 speaker amps, cameras, deep sleep — all of it validated on
  Android mainline, 2026-09). The branch already carries every board patch,
  so the kernel package has no patches of its own yet: fixes for this
  tablet go in `kernel/NNNN-*.patch` (numbered, with a header) and
  `kernel/config-additions`.
- [`pkg/`](pkg): the `cheip-device-samsung-gtowifi` package (`shell.env`).
- [`build.sh`](build.sh): kernel + device package with pmbootstrap, for the
  Port images workflow and for building by hand.

## Status

Nothing tested on hardware yet. The bring-up follows docs/PORTING.md, with
the notes of the reference kernel: display (MDP5, not DPU — the DPU never
gets a vblank interrupt on this SoC, see `kernel/config-additions`), touch
(mi439), USB, battery (PMI632), Wi-Fi (wcn36xx), GPU (freedreno a5xx),
sensors, Bluetooth, audio (ADSP + aw87319), camera, deep sleep. The modem
steps do not apply: this is the Wi-Fi-only tablet.

Wi-Fi firmware (WCN3660B) is not redistributable: it lives in the stock
partitions of the tablet and is copied on the tablet at first boot, never
committed.
