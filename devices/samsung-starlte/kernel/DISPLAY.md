# Galaxy S9 (starlte) display series

Plain kernel patches for the display half of the starlte port, against Linux
**v7.1**. This is the working display path from [bigOS](https://github.com/wrbl606/bigOS)
/ ztOS, converted from ztOS's Python patch scripts into a numbered series that
applies with `git am`/`git apply` in order.

## Patches

| Patch | What it does | Author / source |
|---|---|---|
| `0001-drm-s9p-add-DECON-scanout-takeover-driver-for-Exynos.patch` | Adds `drivers/gpu/drm/s9p/s9p-decon.c`: KMS scanout takeover for the bootloader-configured DECON0/DSIM0 panel (`drm_simple_display_pipe`, driver name `exynos` for Panfrost kmsro). | SheroAbi, `galaxy-s9plus-mainline-linux` (`bcee601`), GPL-2.0-only |
| `0002-drm-s9p-add-panel-backlight-device-to-s9p-decon.patch` | Adds `/sys/class/backlight/s9p-panel` (573 AOR levels over DSIM0), trigger masking around panel commands, self-mask off. | Ometh Abeyrathne / ztOS `kernel/s9p-decon-backlight.patch`, GPL-2.0-only |
| `0003-drm-s9p-wake-panel-without-static.patch` | Sleep-out, let a frame reach panel memory, restore brightness, then display-on. | Ometh Abeyrathne / ztOS `kernel/patch-decon-wake.py`, GPL-2.0-only |
| `0004-drm-s9p-complete-page-flips-in-one-refresh.patch` | Reports a flip at the TE latch instead of the next vblank (60 fps instead of ~30 fps). | Ometh Abeyrathne / ztOS `kernel/patch-decon-flip.py`, GPL-2.0-only |
| `0005-drm-s9p-serialize-flips-and-panel-commands.patch` | One mutex between flips, brightness writes and enable/blank so a brightness ramp cannot starve a flip. | Ometh Abeyrathne / ztOS `kernel/patch-decon-panel-lock.py`, GPL-2.0-only |
| `0006-drm-s9p-add-panel-reads-raw-panel-commands-and-bl_ta.patch` | Adds root-only `panel_read`, `panel_cmd`, `bl_table` sysfs nodes for the full S6E3HA8 brightness table computed from factory MTP calibration. | Ometh Abeyrathne / ztOS `kernel/patch-decon-panel-io.py`, GPL-2.0-only |
| `0007-arm64-dts-exynos-enable-DECON-scanout-on-starlte.patch` | Adds the `decon@16030000` node and a 320 MiB CMA pool below 4 GB to `exynos9810-starlte.dts`. | bigOS/ztOS `kernel/make-dts.py` + SheroAbi S9+ DT, GPL-2.0-only |

Every patch passes `git apply --check` on a pristine Linux v7.1 tree, in order; the same series also applies cleanly to Linux v6.16.12.
The userspace brightness-table generator from the same code is
[`kernel/s9p-bl-table.py`](https://github.com/wrbl606/bigOS/blob/development/kernel/s9p-bl-table.py);
`0006` is optional for the basic AOR backlight in `0002`.

## Scope: it takes over, it does not initialise DSI/panel

`0001` is **not** a full DSI host or panel-init driver. Samsung's bootloader
(and, in bigOS, uniLoader) leaves DECON0 scanning out `0xcc000000` through
DSIM0 with the S6E3HA8 panel already initialised in command (TE) mode.
`s9p-decon` adopts that live pipeline: it identifies the active fullscreen
window from inherited DECON registers (window 5, channel 0), writes only the
IDMA base address on flips plus the shadow update and hardware trigger
handshake, and sends a few DCS commands (`display on/off`, `sleep in/out`,
brightness) through the already-running DSIM0.

So this expects the boot chain to hand over a lit, configured panel. If Cheip
boots starlte in a way that resets or powers down the panel/DSIM0 before the
kernel, these patches alone will not bring it back up — a real panel/DSIM
driver would be needed on top.

These patches provide the KMS card (`/dev/dri/cardN`, `DSI-1`) and backlight.
Panfrost (`/dev/dri/renderD128`) additionally needs the GPU DT node and the
G3D clock/power-domain (plus ACPM BUCK6 rail) drivers from the SheroAbi S9+
tree; they are outside this display slice. On bigOS both are present, which
is why the evidence below shows both nodes.

## Evidence

The reference phone is the **SM-G960F** (`samsung,starlte`,
`samsung,exynos9810`). The running DT still reports `SM-G960N` because the
ztOS DT model string was hard-coded that way; that bug is fixed in
bigOS's `kernel/make-dts.py`. Kernel: mainline `7.1.0-zboot` built from the
same source + series.

`dmesg` (display lines; taken over USB SSH on the phone):

```
Linux version 7.1.0-zboot ... #2 SMP PREEMPT Fri Dec 25 07:20:26 UTC 2026
[    0.819260] s9p-decon 16030000.decon: window 5: enabled, chmap 5, start 00000000 end 0b8f059f
[    0.820268] s9p-decon 16030000.decon: inherited channel 0: shadow_base=cc000000 normal_base=cc000000 src_size=0b9005a0 img_size=0b9005a0 con=02000000
[    0.820372] s9p-decon 16030000.decon: take over win=5 ch=0 trig=00001001, 3 irq(s), command-mode
[    0.829527] [drm] Initialized exynos 1.1.0 for 16030000.decon on minor 2
[    0.975860] s9p-decon 16030000.decon: irq 93 (index 0) pending 00001000
[    0.985446] s9p-decon 16030000.decon: irq 94 (index 1) pending 00002000
[    1.119051] s9p-decon 16030000.decon: [drm] fb0: exynosdrmfb frame buffer device
[    1.119159] s9p-decon 16030000.decon: [drm] DECON scanout 1440x2960 on window 5
[    4.067116] s9p-decon 16030000.decon: brightness table: 512 levels of 16 bytes
```

(`/sys/firmware/devicetree/base/model` on this boot read
`Samsung Galaxy S9 (SM-G960N)` because of the ztOS model-string bug; hardware
is SM-G960F.)

`/dev/dri` and DRM drivers on that boot:

```
crw-rw----+ 1 root video  226,   1 card1
crw-rw----+ 1 root video  226,   2 card2
crw-rw-rw- 1 root render 226, 128 renderD128
platform-16030000.decon-card -> ../card2
platform-17500000.gpu-card -> ../card1
platform-17500000.gpu-render -> ../renderD128
card1 -> panfrost
card2 -> s9p-decon
card2-DSI-1 -> driver
# /sys/class/backlight/s9p-panel: max_brightness=511 brightness=235
```

`modetest -M exynos -c`:

```
Connectors:
id	encoder	status		name		size (mm)	modes	encoders
35	0	connected	DSI-1          	68x140		1	39
  modes:
  #0 1440x2960 59.99 1440 1568 1720 2000 2960 2963 2973 3065 367714 flags: nhsync, pvsync; type: preferred, driver
```

The phone running this is an SM-G960F; the `SM-G960N` model string in the
captured DT/model output below is the ztOS reporting bug, not the hardware.

## Licence

**GPL-2.0-only**, compatible with upstream Linux/exynos-linux. The base driver
carries `SPDX-License-Identifier: GPL-2.0` from
`SheroAbi/galaxy-s9plus-mainline-linux` (its `LICENSE` says GPL-2.0-only). The
ztOS/bigOS kernel/driver material is kept under GPL-2.0 in bigOS
(`kernel/LICENSE`), not the GPL-3.0 that covers the outer ztOS build/packaging
tree; every patch header records author, source and licence.

## Config

```
CONFIG_DRM=y
CONFIG_DRM_S9P_DECON=y          # selects APERTURE_HELPERS, DRM_CLIENT_SELECTION, GEM_DMA/KMS helpers
CONFIG_DRM_FBDEV_EMULATION=y    # for exynosdrmfb/fbcon handover
CONFIG_BACKLIGHT_CLASS_DEVICE=y
CONFIG_DMA_CMA=y                # CMA pool is in the patched DT (320 MiB)
```

The DT patch's 320 MiB CMA region is the one validated on the 4 GB S9 in
bigOS; each 1440x2960 XRGB8888 frame is 16.3 MiB and the DECON fetch address
is 32-bit.

## Not included

Touch (S6SY761), USB gadget, UFS, GPU clock/power, Wi-Fi, audio, modem and the
rest of the bigOS/ztOS port stay out of this slice. The display series is the
piece pham-noah asked to hand over in #335; the GPU clock/power + ACPM pieces
can be packaged the same way next if useful.
