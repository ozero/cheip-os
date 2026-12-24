# Samsung Galaxy S9 (`samsung-starlte`)

> **Port not started.** Nothing boots yet. This folder is the scaffold: what
> is missing, and the order to fix it in, is written down so the work can
> start from the record, not from memory.

SM-G960F, the Exynos variant of the Galaxy S9: Exynos 9810
(4× Mongoose M3 up to 2.7 GHz + 4× Cortex-A55), 4 GB RAM, Mali-G72 MP18,
1440×2960 Super AMOLED, 64 GB UFS. The Snapdragon variants (SM-G9600,
SM-G960U/U1/W) are different phones — the US/Canadian ones cannot be
bootloader-unlocked at all and are out of scope. The S9+ (SM-G965x,
`star2lte`) is a separate port.

## Where things stand

- Mainline Linux (6.14+) has `exynos9810-starlte.dts`: a
  simple-framebuffer at 1440×2960, GPIO power/volume/camera keys, and the
  memory map. `exynos9810.dtsi` covers CPUs, GIC and timer only.
- **Missing in mainline:** the DECON/DSI display controller and panel
  driver, touchscreen, USB, UFS storage, I²C buses, Wi-Fi, audio, sensors,
  Bluetooth, and any modem driver (the Shannon 360 has none).
- The GPU (Mali-G72, Bifrost v6) has a Mesa driver (Panfrost), but it
  needs a KMS display controller through kmsro. Until the display path
  exists there is no `/dev/dri/renderD128` and the Cheip shell cannot
  start — that is the go/no-go point of this port.
- The old postmarketOS `samsung-starlte` port is **archived** and runs on
  the downstream vendor kernel (4.9.299). It booted with display, touch
  and Wi-Fi in 2023 testing, on a kernel the shell cannot use (it needs
  DRM/KMS and Mesa). Useful as a data source — panel timings, GPIOs,
  firmware paths — not as a base.

There is no lk2nd for Exynos. The boot chain is Samsung's: `boot.img`
with `dt.img`, flashed from Download mode with Odin or Heimdall. No
fastboot on this phone.

## Plan

1. Harvest stock data while Android still runs (boot.img DTB, Samsung's
   `universal9810` kernel source, adb dumps). Unlocking erases the phone,
   and trips Knox permanently — Samsung Pay and Secure Folder never work
   again, even back on stock.
2. Boot plain postmarketOS (console UI) on a mainline kernel; SSH over USB
   networking is the first milestone.
3. Kernel bring-up in the order of `docs/PORTING.md`: display → touch →
   USB → battery/charging → Wi-Fi → GPU → sensors → Bluetooth → modem →
   audio → camera → suspend. Each fix is a numbered patch in [`kernel/`](kernel/).
4. Add Cheip OS (`scripts/pmaports-cheip.sh`, `pmbootstrap install --zap`).
   Done when the phone boots to the Cheip lock screen.

## What's here

- [`device.json`](device.json): status, what works (nothing yet — kept
  honest), maintainer.
- [`kernel/`](kernel/): kernel patches land here, numbered, once bring-up
  starts. See [`kernel/README.md`](kernel/README.md).

## Status

Scaffold only (12/2026). See [`device.json`](device.json) for the live list.
