# Samsung Galaxy Tab S3 (`samsung-gts3lwifi` - SM-T820 / SM-T825)

I got Cheip OS 0.6.46 running on my SM-T825. It boots through lk2nd and lands on the shell at 2048x1536. This page says what worked when I tried it, and what still does not. `device.json` has the same list in machine readable form (`works` / `missing`, `tested: 0.6.46`).

The port covers both tablets:

- **SM-T820** (Wi-Fi, `gts3lwifi`, APQ8096, `qcom,msm-id = 291`)
- **SM-T825** (LTE, `gts3llte`, MSM8996, `qcom,msm-id = 246`)

They share one kernel and one rootfs. lk2nd picks the right device tree from `qcom,msm-id` and `board-id`, so I did not need two images.

## What I tested (SM-T825, 27 Dec 2026)

- Display works. 2048x1536 Super AMOLED (`ams968hh01`) at 60 Hz.
- GPU works. Adreno 530 with `freedreno`; the shell runs on `linuxkms-femtovg` and `skia-opengl`.
- Touch works. The Synaptics s5807 (RMI4) answers to real taps, and the W9019 digitizer registers too. S Pen input still does nothing.
- Wi-Fi and Bluetooth work. QCA6174 scans, joins my 5 GHz network, and the Bluetooth controller comes up under BlueZ. The firmware files come from the tablet itself (see Notes).
- Audio playback works through ADSP.
- Battery and charging report correctly through the SM5705 gauge.
- Flashlight works.
- Waydroid works. F-Droid and Aurora launch, though the first start is slow while the container wakes up.

What does not work yet: S Pen, camera, microphone, sensors, rotation, suspend, fingerprint, modem. The cameras are the closest miss - IMX258 and S5K5E3 show up through libcamera, then opening one times out on the CCI bus. I included small softisp tuning files in `pkg/` because the pipeline needs them once that timeout is fixed. The microphone lists ALSA routes but fails to record; it needs a proper UCM route for this tablet. The Egis ET510 fingerprint reader needs stock blobs and TrustZone, so I left it out.

Two settings came out of testing on the tablet itself. The automatic UI scale (5.69) made everything enormous and 1.5 was too small, so `pkg/shell.env` sets `SLINT_SCALE_FACTOR=2.5`. `gts3-cpu-governor` also pins every core to the `performance` governor with a 1.2 GHz floor, because `cheip-helper` keeps resetting it to `schedutil` and the UI felt laggy after each reboot.

Photos from my tablet are in this folder: `01-home-cheip-os-galaxy-tab-s3.jpg` (home screen, Aurora Store visible), `02-about-cheip-os-0.6.46.jpg` (About tablet page), and `03-lockscreen-cheip-os.jpg`.

## Install

lk2nd goes in the `boot` partition and Cheip OS goes in `userdata`, which replaces Android. The full steps live in [`install.json`](install.json); here is the short version.

1. Back up the tablet, then flash `lk2nd-gts3lwifi-odin.tar` (SM-T820) or `lk2nd-gts3llte-odin.tar` (SM-T825) with Odin in the AP slot.
2. From lk2nd fastboot, run `fastboot flash boot boot.img` and `fastboot flash userdata samsung-gts3lwifi.img`.
3. Run `fastboot reboot`.

To go back to Android, flash the stock firmware for your exact model and CSC with Odin.

## Files in this folder

- [`device.json`](device.json) - status and the works/missing list.
- [`install.json`](install.json) - the steps the web installer shows.
- [`pkg/`](pkg) - the `cheip-device-samsung-gts3lwifi` package. These OpenRC helpers stand in for the systemd units of `device-samsung-gts3lwifi`; [`pkg/gts3-openrc-compat.md`](pkg/gts3-openrc-compat.md) maps each one.
- [`kernel/README.md`](kernel/README.md) - where the kernel comes from and how it is pinned.
- [`build.sh`](build.sh) - builds the device and kernel packages from [wh1ter0z3/gts3lwifi-mainline](https://github.com/wh1ter0z3/gts3lwifi-mainline), pinned to commit `2f7425911323c3261133bed6aeacfe368ff5f83a` with the tarball checked by sha512. Add the `image` argument and it also installs and exports a flashable image.

## Bring-up notes worth knowing

On the first boot `venus` can fail with -2 until `gts3-firmware` copies its files over, and the same thing can happen once with the SLPI/ADSP files. Wi-Fi also depends on `board-2.bin` arriving the same way. If Wi-Fi or audio is missing right after the first boot, reboot once and check again before assuming something is broken.

## Notes

No proprietary firmware or stock images live in this folder. Please do not erase or format `efs`, `modem`, `apnhlos` or `system`: `gts3-firmware` reads Wi-Fi, GPU, Venus, ADSP and SLPI firmware plus calibration data from those partitions on first boot.