# Nokia Lumia 930 (`nokia-martini`)

Nokia Lumia 930 (RM-1045): MSM8974AB (Snapdragon 800, 4x Krait 400, 32-bit
`armv7`), 2 GB RAM, Adreno 330, 5" 1080x1920 AMOLED ("Aurora") DSI video-mode
panel, 32 GB eMMC, **no microSD slot**.

> **Status: boots to the Cheip OS welcome screen on a real RM-1045
> (2026-12-26).** Display (panel + Adreno 330/freedreno), touch, USB gadget
> and charging are confirmed on hardware; see "Verified on hardware" below.

<p align="center">
  <img src="photos/lock.jpg" width="32%" alt="Cheip OS lock screen running on the Nokia Lumia 930">
</p>

## Boot chain

The 930 has no Android `aboot`: it boots through the Windows Phone UEFI,
exactly like the Lumia 1520 (`bandit`). The chain is already verified on an
RM-1045 by the LineageOS 18.1 port and `bandit-installer`:

```
Nokia UEFI -> bootmgr -> BCD "Cheip OS" -> BootShim.efi
    -> lk1st (lk2nd branch "martini", ELF entry 0x7cc00000)
    -> extlinux -> Linux (0x10008000, ramdisk 0x14000000, tags 0x13e00000)
```

- `build.sh` builds `out/emmc_appsboot.mbn` from
  [lumia-msm8974/lk2nd](https://github.com/lumia-msm8974/lk2nd) branch
  `martini` (commit `5650648a`) with three extra patches in `lk2nd/`:
  - `0001`: extlinux loads at `0x10000000` (`LK2ND_BOOT_BASE`), clear of the
    UEFI framebuffer at `0x00400000`;
  - `0002`: 3 s volume-down hold window before fastboot (release to boot
    extlinux, keep holding for fastboot);
  - `0003`: parse a GPT behind a protective MBR inside a container partition
    (needed because the Cheip OS disk image lives inside the stock `Data`
    partition).
  The martini branch already links at `0x7cc00000` and raises
  `ABOOT_FORCE_*_ADDR` above the framebuffer; those two changes from the Lumia
  1520 port are therefore **not** applied again.
- `BootShim.efi` is ARM32 `elf-loader-pre3` from
  [imbushuo/boot-shim](https://github.com/imbushuo/boot-shim), SHA-256
  `21fc9efd2090ece34fe681a513cc87f3590265100412b214128b5a12b3cc4981`.
  BootShim copies the ELF to `0x7cc00000`, so `emmc_appsboot.mbn` on EFIESP
  **must be the ELF** (`lk_s.elf`), not the flat `emmc_appsboot.mbn` from the
  LK build.
- No microSD: the Cheip OS disk image is a GPT (protective MBR) with
  `pmOS_boot` (ext2: `/extlinux/extlinux.conf`, kernel, initramfs, DTB) and
  `pmOS_root` (ext4), written into the stock `Data` partition. lk1st patch
  `0003` publishes those subpartitions. Booting Windows later may reformat
  `Data` and destroy Linux: treat the phone as Linux-first after installing.

## Kernel and hardware

Kernel: `linux-postmarketos-qcom-msm8974` v6.16.12 (`kernel/APKBUILD`), config
from the Pantech ef65s port with `CONFIG_DRM_PANEL_NOKIA_MARTINI=y`.

Patches in `kernel/`:

| Patch | What it does |
|---|---|
| `0001-ARM-qcom-boot-secondary-CPUs-through-the-parking-protocol.patch` | wakes CPUs 1-3 through the UEFI parking mailboxes (the Windows Phone firmware resets the phone if Linux uses `qcom,kpss-acc-v2`) |
| `0002-crypto-arm-kcfi-type-ids-for-indirectly-called-neon-asm.patch` | kCFI type IDs for ARM NEON crypto asm (avoids a whole-phone freeze with `CFI_CLANG=y`) |
| `0003-drm-msm-keep-the-shrinker-away-from-VRAM-carveout-buffers.patch` | keeps the MSM shrinker away from `msm.vram` carveout buffers |
| `0004-drm-panel-add-nokia-lumia-930-aurora-panel.patch` | `panel-nokia-martini.c`: "Aurora" 1080x1920 video-mode DSI panel (4 lanes, 60 Hz, DCS brightness 0x51, reset PM8941 GPIO19) |
| `0005-power-supply-qcom_smbb-pet-the-charger-watchdog.patch` | pets the PM8941 SMBB charger watchdog (from the Lumia 1520 port); without it the charger stops/reboots a few minutes after enabling `&smbb` |
| `0006-power-supply-add-a-fuel-gauge-for-the-qualcomm-pm8941-bms.patch` | PM8941 BMS coulomb-counter fuel gauge (from the Lumia 1520 port) driven by the BV-5QW OCV profile in the DTS |
| `0007-drm-panel-nokia-martini-debounce-brightness-updates.patch` | debounces backlight writes (150 ms) and sends DCS 0x51 in HS mode like the stock driver; LP commands during active video visibly disturbed the panel when the brightness changed |
| `0008-regmap-slimbus-pass-slim_device-as-bus-context.patch` | regmap-slimbus: pass the slim_device as bus context |
| `0009-slimbus-ngd-late-registration-recovery.patch` | qcom-ngd-ctrl: late registration recovery |
| `0010-slimbus-wcd9320-codec-core.patch` | WCD9320 "Taiko" SLIMbus codec core + PM8941 MCLK divider helper + minimal diagnostic card (Lumia 1520/2520 work by Korelis Labs) |
| `0011-asoc-qcom-lumia1520-q6-sndcard.patch` | Lumia Q6 sound card: MultiMedia1 -> SLIMBUS_0_RX -> WCD9320 and MultiMedia1 -> SECONDARY_MI2S_RX -> TAS2552 ("VISA" amp on I2C5 @0x40, PM8941 GPIO20), jack + capture links |
| `0012-iio-qcom-smgr-keep-a-working-default-sample-rate.patch` | qcom_smgr: cap the default sample rate at 100 Hz (the LIS2DH accelerometer sends nothing at its advertised 400 Hz), use the userspace-selected rate on buffer enable and keep it on stop |
| `0013-leds-add-Nokia-Lumia-930-1520-rear-flash-torch-driver.patch` | `white:flash` LED driver for the Lumia flash/torch IC on CCI master 0 @0x30 (powered by PM8941 L23/L12 + TLMM GPIO 83) |
| `0014-firmware-qcom-scm-SSD-decrypt-calls-and-probe.patch` | qcom_scm: SSD metadata parse / image decrypt calls (TrustZone, used for the Windows Phone modem images; from the Lumia 1520 port) |
| `0015-remoteproc-qcom-q6v5-mss-decrypt-an-ssd-mba.patch` | qcom_q6v5_mss: decrypt an SSD-encrypted MBA before loading it |
| `0016-remoteproc-qcom-q6v5-mss-decrypt-ssd-modem-segments.patch` | qcom_q6v5_mss: decrypt SSD-encrypted modem segments in place |
| `0017-net-wwan-qcom-bam-dmux-reset-channels-on-modem-shutdown.patch` | bam-dmux: forget remote channels when the modem stops/crashes |
| `0018-drm-msm-dsi-do-not-reprogram-link-clocks-for-every-command.patch` | drm/msm/dsi: stop calling `link_clk_set_rate()` for every DCS command (it reprogrammed the DSI PLL/byte clocks and made brightness updates flicker on the video stream) |
| `0019-drm-msm-vram-overflow-to-cma.patch` | drm/msm: when the 384 MB VRAM carveout is full, allocate the GEM buffer from CMA (`msm.vram_overflow=Y`) instead of failing with `-ENOSPC` / `get_pages: -28` (needed for the shell plus Waydroid video buffers; same as Cheip OS kernel 0011) |
| `0020-clk-qcom-msm8974-hfpll-krait-cpufreq.patch` | clk: qcom: add MSM8974 HFPLL data (`qcom,msm8974-hfpll`, config_val `0x04d0405d`) and fix the krait-cc-v2 secondary mux name (`apu_aux` -> `acpu_aux`) for CPU frequency scaling (phase 1, up to 960 MHz) |
| `0021-input-rmi4-add-F1A.patch` | Input: synaptics-rmi4: backport F1A (0x1A) capacitive keys support from Linux 6.17, with a separate `Synaptics PLG0169 keys` input device (`linux,keycodes` = Back/Home/Menu) so the touchscreen input keeps its ABS/three-finger handling |
| `0022-leds-qcom-lpg-pm8941-kpdbl.patch` | leds: qcom-lpg: add the PM8941 KPDBL keypad-backlight block (4 GPLED channels at `0xe400..0xe700`, rows 0..3 at `0xe200`, GPLED PWM/enable quirks) for the capacitive navigation-key backlight |
| `0023-cpufreq-msm8974-phase2-l2-saw-gang-rail-dvfs.patch` | cpufreq phase 2: PM8941/PM8841 L2 SAW2 gang-rail regulator (VDD_APC PM8841 S5–S8, VCTL/PMIC_STS, boot setpoint 915 mV, PWM + 4 phases), APC power-gate/MDD init in `krait-cc`, `clk-krait`/HFPLL fixes, CX power domain in `qcom-cpufreq-nvmem`; full Krait OPPs 300–2150.4 MHz |
| `0024-asoc-qcom-lumia1520-q6-tas2552-mute-and-gain.patch` | `lumia1520-q6`: expose TAS2552 CFG_1.MUTE as ALSA `Loudspeaker Mute` (real silence at volume 0); `Loudspeaker Volume` initially capped at Windows' +15 dB (raw 22) |
| `0025-drm-panel-nokia-martini-move-panel-off-to-disable.patch` | `panel-nokia-martini`: send the panel off/sleep DCS commands from `disable()` while the DSI link is still active; sending them from `unprepare()` after the MDP timing engine stopped timed out on every suspend (`SET_DISPLAY_OFF` -110) |
| `0026-asoc-qcom-lumia1520-q6-tas2552-full-gain.patch` | `lumia1520-q6`: allow the TAS2552 PGA control up to +24 dB (raw 31). The shell keeps it fixed at Windows' +15 dB (raw 22): above +15 dB the TAS2552 AGC/limiter compresses and distorts, and using the PGA as the volume knob exposes its slow AGC release (~0.9 s/dB). Media volume is instead the ALSA softvol `Master` in `50-martini.conf` |
| `0027-asoc-qcom-qdsp6-add-q6voice-for-nokia-martini.patch` | qdsp6: add q6voice CS-Voice APR services (`q6mvm`/`q6cvs`/`q6cvp`) and `CS-Voice` back-end link for call audio |
| `0028-media-camss-add-msm8974-support.patch` | media: camss: add MSM8974 CAMSS/VFE/ISPIF/CSID/CSIPHY support |
| `0029-arm-dts-msm8974-add-the-camss-node.patch` | arm: dts: msm8974: add the CAMSS node |
| `0030-arm-dts-msm8974-power-cci-from-camss-vfe-gdsc.patch` | arm: dts: msm8974: power CCI from CAMSS/VFE GDSC |
| `0031-clk-qcom-mmcc-msm8974-list-only-mclk-rates-without-mn.patch` | clk: qcom: mmcc-msm8974: list only MCLK rates without M/N counters (allows 9.6 MHz) |
| `0032-media-camss-let-the-board-set-the-csiphy-hs-settle-time.patch` | media: camss: let the board set the CSIPHY HS settle time |
| `0033-media-camss-size-the-msm8974-csid-and-vfe-clocks-for-16-bit-paths.patch` | media: camss: size MSM8974 CSID/VFE clocks for 16-bit paths |
| `0034-media-camss-capture-into-contiguous-buffers-without-an-iommu.patch` | media: camss: capture into contiguous buffers without an IOMMU |
| `0035-media-camss-vfe-4-1-stop-rdi-writes-at-the-end-of-the-buffer.patch` | media: camss: VFE 4.1: stop RDI writes at the end of the buffer |
| `0036-dma-direct-let-arm-allocate-buffers-without-a-kernel-mapping.patch` | dma-direct: let ARM allocate buffers without a kernel mapping |
| `0037-media-ccs-ignore-ccs-only-limits-on-smia-sensors.patch` | media: ccs: ignore CCS-only limits on SMIA sensors |
| `0038-media-ccs-initialise-the-binner-and-pixel-array-state.patch` | media: ccs: initialise binner and pixel-array state |
| `0039-media-ccs-keep-the-pixel-array-and-sink-formats-in-the-state.patch` | media: ccs: keep pixel-array and sink formats in the state |
| `0040-media-ccs-start-the-sensor-only-from-the-source-subdev.patch` | media: ccs: start the sensor only from the source subdev |
| `0041-media-ccs-give-quirk-register-tables-their-width.patch` | media: ccs: give quirk register tables their width |
| `0042-leds-lumia-flash-share-the-camera-platform-enable.patch` | leds: Lumia flash: share the camera platform-enable regulator with the sensor |
| `0043-media-i2c-add-nokia-karma-sensor-driver.patch` | media: i2c: add the Nokia Karma (Lumia 930/1520 rear 18.7 MP) sensor driver, RAW10 full and 2x2 binned modes; advertises the IMX214 gain model for libcamera's soft ISP helper |
| `0044-clk-qcom-mmcc-msm8974-add-266mhz-csi-clock.patch` | clk: qcom: mmcc-msm8974: add the 266.67 MHz CSI clock (full-size CSID pixel clock) |
| `0045-arm-dts-msm8974-add-cpu-thermal-cooling-maps.patch` | arm: dts: msm8974: add CPU thermal cooling maps (cpufreq cooling devices) |
| `0046-media-i2c-karma-add-focus-and-digital-gain.patch` | media: i2c: karma: add the VCM focus control (sensor serial-master bridge, 0..1023) and split the IMX214-modelled gain up to ~32x between the 1x..8x analogue code and the module's 10-bit per-channel digital gain (max `0x03ff`) |

Device tree: `kernel/qcom-msm8974-nokia-martini.dts` (`nokia,martini`,
`qcom,msm8974`; reserved-memory includes `ramoops@3e8e0000`, 2 MiB, for
pstore console/panic logs; per-device Wi-Fi/Bluetooth addresses are
injected into the built DTB at install time and never committed).

What is wired for the first boot:

- CPUs/PMICs: PM8841 + PM8941 regulators (voltages from mainline hammerhead,
  same PMIC), PM8941 resin key, power key, volume-up + camera keys.
- eMMC (`sdhc_1`, vmmc L20, vqmmc S3); USB peripheral gadget (`ci-hdrc` +
  HS PHY, L6/L24 range fix) for SSH at `172.16.42.1`.
- Display: MDP5 + DSI0 + Aurora panel; L2/L12/L22/LVS1 always-on; no WLED
  (AMOLED has no LCD backlight; brightness is DCS 0x51).
- **Kernel command line must include `msm.allow_vram_carveout=1`** (in
  `device-nokia-martini/kernel-cmdline.conf` and `extlinux.conf`, together
  with `msm.vram=384m`, `cma=512M` and `module_blacklist=simpledrm`).
  Adreno 330 has no IOMMU: without `allow_vram_carveout` the DRM/MSM GPU
  init fails with "No memory protection without IOMMU", the DSI host never
  attaches and the screen stays white. 384 MB of carveout (from a 512 MB CMA
  pool) is needed for the shell plus Waydroid; 192 MB filled up after an
  Android session and made cheip-shell fail with `get_pages: -28`. Patch
  0019 adds the CMA fallback (`msm.vram_overflow=Y`) so a full carveout
  no longer fails buffer allocation. Cheip 0.6.46's `cheip-cmdline` strips `msm.vram=` from `extlinux.conf`
  because on msm8226 `msm` is a module loaded by `cheip-gpu`; on the 930 it
  is built in, so `cheip-device-nokia-martini.post-install` removes that
  filter (keep `msm.vram` in the command line).
- Touch: Synaptics RMI4 at `blsp1_i2c2` 0x4b, IRQ TLMM 61, enable TLMM 60
  hogged high, rails L22/L6.
- Audio: ADSP (`&remoteproc_adsp`, APR q6core/afe/asm/adm), SLIMbus BAM+NGD,
  WCD9320 codec, PM8941 MCLK divider (GPIO15/DIV_CLK1 9.6 MHz), TAS2552
  ("VISA") on BLSP1 I2C5 @0x40 with enable PM8941 GPIO20, secondary MI2S
  (TLMM 79-82, SD1) and the Q6 sound card (`Lumia930-Q6`), patches
  0008-0011. ADSP firmware `adsp.mdt`/`adsp.bNN` is split from the phone's
  MainOS `qcadsp8974.mbn` and installed to `/lib/firmware/` (not committed).
  WCNSS and ADSP authenticating through PAS at the same time both fail with
  -5, so `qcom_q6v5_pas` is blacklisted from auto-load. The OpenRC service
  `martini-adsp` loads it after `cheip-firmware`/`networkmanager` and before
  `cheip-shell`, waiting for `wlan0` first (without blocking boot forever if
  Wi-Fi did not come up; `/etc/local.d/20-martini-audio.start` keeps the
  fallback). That service also makes sure the sensor core exists when the
  shell reads the hardware at startup, so Display settings show the
  Auto-rotate switch instead of "Needs a sensor driver". `20-martini-audio.start`
  selects the default speaker route and Loudspeaker switch and starts
  `martini-jack-watch`. `martini-jack-watch` watches the
  `Lumia930-Q6 Headphone Jack` input device and switches MultiMedia1
  between `SEC_MI2S_RX` (loudspeaker/TAS2552) and `SLIMBUS_0_RX`
  (WCD9320 headphone PA, `pa_on=1` in `dapm_state`); the device package
  depends on `alsa-utils` and `python3`.
  The host ALSA default (`/etc/alsa/conf.d/50-martini.conf`, installed by
  the device package) is a `plug` forced to **S16_LE stereo** followed by
  an ALSA **softvol `Master`** (-60..0 dB) into `hw:0,0`. S16_LE is
  required because the QDSP6 front end advertises `S24_LE` but the ADSP
  expects 24-bit samples in the top 24 bits of a 32-bit word, while ALSA
  `S24_LE` puts them in the low 24 bits: 24-bit streams came out ~48 dB
  down (silent). The playback rate is left free so 44.1 kHz reaches the
  ADSP front end (which resamples to the fixed 48 kHz back end) instead of
  the alsa-lib linear fallback (`speexrate` is not installed). Capture
  default is `plug` S16_LE 48 kHz mono on `hw:0,3`.
  The TAS2552 `Loudspeaker Volume` PGA stays fixed at Windows' +15 dB
  (raw 22) and unmuted; `martini-adsp` runs `/usr/libexec/martini-audio-open`
  before `cheip-shell` to create the softvol `Master` control for the rest
  of the boot. The shell maps media volume to `Master` (instant, no slow
  AGC release or distortion at +24 dB) while still updating the WCD9320
  RX1/RX2/RX3 digital gains for the headphone path. Opening an Android app
  stops the shell's GStreamer players first, releasing the exclusive
  `hw:0,0` PCM before Android's AudioFlinger opens it.
  The native **Sound Recorder** (`cheip-sound-recorder`, GTK4/GJS +
  GStreamer `alsasrc device=hw:0,3` -> Ogg Opus in `~/Music`) is installed
  with the `gnome-sound-recorder` package (icon/desktop/deps); the package
  post-install points `org.gnome.SoundRecorder.desktop` at it, the shell
  curated list includes it, and the shell lets it use the microphone by
  default. `neofetch` is installed too and both are device package depends.
- Rotation sensors: the ADSP sensor core loads `qcom/sensors/sns.reg`
  (generated from the Lumia 930 `sensor_def_qcomdev.conf`, in `pkg/sns.reg`)
  and `qcom_smgr` exposes `qcom-smgr-accel` (ST LIS2DH), `qcom-smgr-gyro`
  (ST L3G4IS) and `qcom-smgr-mag` (Alps PointC) as buffer-mode IIO devices
  at 100 Hz. `iio-sensor-proxy` reads them through the udev rule
  `70-martini-sensors.rules` (the SMGR frame is rotated 90°: x = -y, y = +x,
  z opposite; the rule applies `0, -1, 0; -1, 0, 0; 0, 0, -1`).
  `iio-sensor-proxy` is not in the boot runlevel; `20-martini-audio.start`
  starts it 12 s after cheip-shell starts (early orientation events can trip
  a GPU hangcheck loop). Microphone capture works via MultiMedia2 Capture
  (`hw:0,3`): `20-martini-audio.start` enables `Handset Mic Switch` and
  `MultiMedia2 Mixer SLIMBUS_0_TX` with `Capture Digital Volume` 124 (+40 dB, maximum decimator gain), and the
  native recorder adds +8 dB software gain so voice recordings reach a usable
  playback level.
  Call audio (q6voice, patch 0027): the DTS adds the APR services `q6mvm`
  (9), `q6cvs` (a) and `q6cvp` (b) and a `CS-Voice` back-end link to
  `q6voice-dai`; `CONFIG_SND_SOC_QDSP6_VOICE` and `..._VOICE_DAI` build the
  q6voice/q6mvm/q6cvs/q6cvp modules. `/etc/local.d/20-martini-audio.start`
  loads `q6voice-dai` before the card probes and the card exposes `CS-Voice`
  as PCM `hw:0,5`. The shell detects the Lumia 930 card by its `Earpiece
  Switch`/`Loudspeaker Switch` controls: for a call it opens `hw:0,5`
  through `cheip-voice` and routes the ADSP voice mixers — earpiece is
  `SLIMBUS_0_RX Voice Mixer CS-Voice=1` + `CS-Voice Capture Mixer
  SLIMBUS_0_TX=1` + `Earpiece Switch=1` with `Earpiece Volume` 6, `RX1
  Digital Volume` 84 and `Capture Digital Volume` 124; loudspeaker is
  `SEC_MI2S_RX Voice Mixer CS-Voice=1` + `Loudspeaker Switch=1` +
  `Loudspeaker Mute=0`; microphone mute sets `Capture Digital Volume` to
  0/124. Real incoming calls start and stop the q6voice path: MVM/CVS/CVP
  create, enable/attach/start, stop/detach/disable/destroy all return
  status `0x0`, and the SLIMbus BE hw_params run at 48 kHz (playback 2ch,
  capture 1ch). An active incoming call with the new shell set `SLIMBUS_0_RX
  Voice Mixer CS-Voice=on`, `CS-Voice Capture Mixer SLIMBUS_0_TX=on`,
  `SEC_MI2S_RX Voice Mixer CS-Voice=off`, `Earpiece Switch=on`, `Earpiece
  Volume=6`, `RX1 Digital Volume=84` and `Capture Digital Volume=124`, with
  `cheip-voice hw:0,5` running and `dapm_state` showing `ear_held=3f
  ear_pa=1` (`mclk_users=2`, no refusals/failures). The earpiece hardware
  path was also verified independently with a 1 kHz tone through
  `SLIMBUS_0_RX Audio Mixer MultiMedia1` (`ear_pa=1`, `ear_held=3f`,
  `aplay` rc=0).
- Android/Waydroid: `40-martini-waydroid.start` (and the package
  post-install hook) keeps `persist.waydroid.multi_windows = false` in
  `/var/lib/waydroid/waydroid.cfg`. In single-window mode Cheip still sees
  the window as `waydroid.<package>`, while the Android IME keyboard and
  video layers are inside that window instead of separate hidden Waydroid
  surfaces (which made the keyboard invisible and NewPipe videos black).
  The same script makes Android sound work without PulseAudio: Waydroid's
  `audio.primary.waydroid.so` opens the ALSA PCM `pulse`, so `/dev/snd` is
  bind-mounted into the container and `/var/lib/waydroid/alsa.conf` (the
  vendor `alsa.conf` with `pcm.pulse` rewritten as an asymmetric PCM:
  playback -> `plug` -> shared softvol `Master` -> `hw:0,0` in S16_LE
  48 kHz stereo, capture -> `hw:0,3` S16_LE 48 kHz mono; `ctl.pulse` ->
  card 0; the helper PCMs are `martini_android_hw/vol/play`, the same
  `Master` control the shell uses) is bind-mounted over
  `/vendor/usr/share/alsa/alsa.conf`.
  `62-martini-sound.rules` sets the sound nodes to 0666 for Android's
  `audioserver` (uid 1041). Without this, `audio_hw_primary` failed to open
  `pcm_out`, AudioFlinger blocked for ~4 s on every write and ExoPlayer
  froze video on the first frame; with it NewPipe plays video and routes
  audio to the Lumia speaker/headphones. The package post-install also
  patches `cheip-helper`'s `android freeze` action to send Android media
  pause (`input keyevent 127`) and wait for the audio HAL to close the ALSA
  PCM before freezing Waydroid; otherwise a frozen Android kept `pcmC0D0p`
  open and Cheip OS sound failed with "Device or resource busy" until
  Android was unfrozen. Android renders on the Adreno 330 (Mesa/freedreno,
  `Renderer = FD330`, `ro.hardware.gralloc=gbm`, `ro.hardware.egl=mesa`)
  instead of SwiftShader on the CPU; with patch 0019's CMA fallback the GPU
  boot takes about 48 s (CPU SwiftShader took ~105 s) and Organic Maps CPU
  use drops from ~47% to ~12%. `40-martini-waydroid.start` clears Cheip's
  sticky `/var/lib/cheip/android-soft` fallback marker when `vram_overflow`
  is present, so one interrupted boot cannot leave Android permanently on
  the CPU. After booting, `cheip-helper android slim` disables the unused
  Android system apps (calendar, clock, gallery, camera, recorder, ...).
  The post-install wraps its `settings`/`disable-user` calls with `|| true`
  so a package missing from the image no longer aborts the whole slim pass
  under `set -eu` (19 system packages disabled on the phone).
- GPS: `martini-gps` OpenRC service runs `martini-gps-bridge` (root, at
  boot) which keeps `cheip-helper modem gps-on` alive while Waydroid is
  unfrozen (the helper talks QMI LOC directly with `qmicli` via
  `qmi-proxy`, so it works even without a SIM and survives ModemManager's
  no-SIM reprobe every minute). It reads the latest valid NMEA line from
  `/run/cheip-gnss/nmea` and sends it to Android's `gps` and `network`
  test providers through `cmd location providers set-test-provider-location`
  (those providers are marked mock by Android). The bridge also triggers
  udev add on the wwan ports when ModemManager misses the modem and
  restarts the MSS if `/dev/wwan0qmi0` disappears while the remoteproc is
  running. Real GNSS fixes were received from the modem and delivered to
  the Android providers on hardware; the receiver is only powered while an
  Android app is in the foreground (the helper stops ~3 min after the last
  `gps-on` call). The package post-install also patches the helper's
  `modem gps-on` action: after boot the modem can report `shutting-down`,
  `offline` or `low-power`, where GNSS emits only empty NMEA with no
  satellites; the helper now switches it to `online` (`martini-gps-online`)
  instead of `low-power`.
- Flash/torch: `leds_lumia_flash` on CCI master 0 @0x30 (TLMM 19/20,
  L23 2.8 V, L12, GPIO 83) exposes `white:flash`; `61-martini-flash.rules`
  gives the `video` group write access. Register 0x07 reads back 0x0a while
  the torch is on and 0x00 faults; GPIO 83 returns low and the rails are
  off when brightness is 0. CCI master 1 is disabled in the DTS (unused and
  it made userspace I2C scans wait for timeouts).
- Light/proximity: APDS-9930 at `blsp1_i2c3` 0x39 ("avago,apds9930"); the
  `local.d` script `10-martini-sensors.start` raises the ALS gain to 8 once
  the IIO device exists (gain 1 reads 0 through the dark glass).
- GPU: Adreno 330 (`&gpu`, OPP table 27/200/320/389/450 MHz) with
  `qcom/a330_pm4.fw` + `qcom/a330_pfp.fw` (device package depends on
  `firmware-qcom-adreno-a330`); `CONFIG_PM_DEVFREQ=y` exposes
  `/sys/class/devfreq/fdb00000.gpu`.
- SMBB charger (`&smbb`, PM8941): enabled with conservative limits for the
  BV-5QW pack (4.15 V target, 4.20 V clamp, 900 mA fast charge, 500 mA USB)
  plus patch `0005`. Reports `smbb-bif/status=Charging`,
  `smbb-usbin/online=1` with USB connected, and `smbb-dcin` (Mains, 600 mA
  limit) for the Qi wireless receiver; PM8941 GPIO7 (`wc-en`) is hogged low
  to keep the receiver enabled like the stock Windows driver. Wireless
  charging works on a Qi pad (confirmed by the user). The PM8941 BMS fuel
  gauge (`pm8941-bms`, patch `0006` + OCV table) reports
  capacity/voltage/current.
- MSS modem: `&remoteproc_mss` enabled with patches 0014-0017; the Windows
  Phone `mba.b00` and `modem.mdt`/`.bNN` (split from the MainOS
  `qcdsp1v28974.mbn`/`qcdsp28974.mbn`, not committed) are SSD-decrypted by
  TrustZone and the modem remoteproc starts automatically at boot
  (`SSD MBA: decrypted`, `SSD MPSS: 20 segments`, `remote processor
  fc880000... is now up`, wwan0-7 + wwan0qmi0/at0/at1). rmtfs serves the
  four EFS partitions read-only (`-r`) and `30-martini-modem.start` starts
  qcom_q6v5_mss after rmtfs. The Windows MPSS leaves the USIM application
  DETECTED (no primary GW session) and keeps it in
  `check-personalization-state` with `UimUninitialized` for the IMSI until
  the host opens the primary GW provisioning session with the USIM AID and
  confirms the subscription (QMI UIM `Subscription OK`, 0x0040).
  `martini-uim-bootstrap` does both through the libqmi GI bindings (qmicli
  1.39 does not expose Subscription OK yet); `30-martini-modem.start` stops
  ModemManager, runs the helper before ModemManager probes the modem, then
  starts ModemManager and triggers udev add on the wwan ports. The helper
  exits early when there is no USIM or a PIN/PUK is required. ModemManager
  then exposes `[Nokia] 930`, reads the IMSI and the modem registers on the
  roaming network (verified on Orange F, UMTS, ~70 % signal, CS/PS
  attached; MODEM_FS hashes unchanged). The script also retries a deferred
  probe (`drivers_probe`). LTE: the modem advertises `gsm, umts, lte` and
  LTE bands 1/3/7/8/20, but the Windows MPSS boots with a 2G/3G-only mode
  preference. `30-martini-modem.start` now sets ModemManager
  `--set-allowed-modes=2g|3g|4g --set-preferred-mode=4g` once the modem
  object exists; the preference persists (current: allowed 2g/3g/4g,
  preferred 4g). On the test roaming SIM the modem tunes LTE cells (MCC
  208, RSRP about -87 dBm) but does not complete LTE registration and falls
  back to UMTS, so LTE attach is not verified yet.
- Wi-Fi/Bluetooth: `&pronto` enabled with the WCN3680 supplies and the
  gpio36-40/35/43/44 `wlan`/`bt` pinctrl; WCNSS firmware `wcnss.mdt`/`.bNN`
  (split from the phone's `MainOS/Windows/system32/qcwcnss8974.mbn` with
  pil-split) and the DPP NV `WLAN_CLPC.PROVISION` are installed on the
  device. Factory addresses from the DPP (`WLAN.PROVISION`,
  `BT.PROVISION`) are injected per device into the DTB as `local-mac-address`
  and `local-bd-address` (never committed). `wpa_supplicant` must be enabled
  in `default` before NetworkManager (the service is enabled on the phone).
- Camera: rear "Karma" module (`nokia,karma`, SMIA++ 0x4541, 18.7 MP
  active area 4992×3744, 2×2 binned 2496×1872) on CCI0 0x10,
  CSIPHY0/CSID0 4 lanes; mainline CAMSS/VFE/ISPIF/CSID/CSIPHY (patches
  0028–0035), CMA buffers (0036) and libcamera 0.8 simple pipeline with the
  CPU soft ISP (`/etc/libcamera/configuration.yaml`: `mode: cpu`,
  `threads: 2`, `99-martini-dma-heap.rules` for the `reserved`/`system`
  DMA heaps). The Karma driver exposes the IMX214 gain model to libcamera:
  analogue control 0..496 maps to 1×..8× native code 55..440 and, above
  8×, the module's 10-bit per-channel digital gain up to `0x03ff` (~32×
  total). `V4L2_CID_FOCUS_ABSOLUTE` drives the VCM behind the sensor serial
  master (0..1023; shell contrast autofocus sweeps ~150..850 and leaves
  the best code). Preview (1280×960) and full-size JPEG photos (4984×3744)
  verified; AGC/AWB use the uncalibrated soft-ISP tuning (no `imx214.yaml`
  yet) and no OIS/front camera. The LED torch/flash IC is driven by
  `leds_lumia_flash` (patch 0013/0042); it must not be switched on before
  the sensor stream starts (the shared camera rails/enable then fault and
  VFE gets no SOF frames). The shell turns it on only after the first
  still-capture frame; normal and flash still photos were verified.
- NFC: NXP PN544 (HCI) on BLSP1 QUP6/I2C6 (`f9928000`) at `0x2b`,
  400 kHz, with TLMM 59 (IRQ, pull-down), 57 (VEN) and 85 (FIRMWARE)
  pinctrl; the mainline `pn544_i2c` module autoloads and probes the chip
  (`nfc_en polarity : active high`, `/sys/class/nfc/nfc0` registered).
  HCI enable/poll/disable was validated with `nfctool`: `Powered: Yes`,
  `pn544_hci_start_poll protocols 0x7e 0x0`, RomLib 11, HW version 2,
  BSID 3. `neard`/`neard-openrc` are installed and in the device package;
  when started the service exposes `org.neard`, and `/org/neard/nfc0` can
  be powered and polling started/stopped (`StartPollLoop Initiator`) via
  D-Bus/`nfctool` (a fresh service reports `Powered=false` until enabled).
  It is not enabled at boot yet; no physical tag/card read has been tested
  and there is no NFC UI in Settings yet.
- Vibration: `gpio-vibrator` on PM8941 GPIO 8 (VIBRA_AMP_EN), FF_RUMBLE
  input device (`/dev/input/event4`).
- Keys: PM8941 GPIOs 3/4/5 (camera, camera focus, volume up) + resin
  (volume down) + pwrkey. The kernel emits KEY_POWER, KEY_VOLUMEUP,
  KEY_VOLUMEDOWN, KEY_CAMERA and KEY_CAMERA_FOCUS (verified with evdev).
- Capacitive navigation keys: the Synaptics PLG0169 exposes RMI4 F1A; the
  backported driver binds `rmi4-00.fn1a` and creates a separate
  `Synaptics PLG0169 keys` input (KEY_BACK / KEY_HOMEPAGE / KEY_MENU =
  158/172/139). Cheip shell's Settings > System navigation then offers
  **Hardware keys** (`nav_buttons=2`), hiding the on-screen 3-button/gesture
  bar and pill; Back/Home/Menu navigate immediately. The PM8941 KPDBL block
  is driven through `leds-qcom-lpg` (`qcom,pm8941-kpdbl-lpg`), exposing
  `/sys/class/leds/kpdbl-pwm-1..4` (`max_brightness=511`,
  `63-martini-kpdbl.rules` makes them writable by `cheip:video`).
  `martini-key-haptic` (OpenRC service in the device package) pulses the
  vibrator for 110 ms on each key press (respecting `Touch vibration`) and
  lights the key LEDs on screen/touch/key activity, turning them off after
  ~5 s idle or when the screen goes off (`/run/cheip-screen-off`); all three
  keys (Back/Start/Search) light at full brightness (the GPLED PWM value is
  9-bit, 511 = 0x01ff).
- CPU frequency scaling: full DVFS on the four Krait cores/OPPs
  `speed2-pvs2-v0` from 300 MHz to **2150.4 MHz** (voltages 775–1050 mV).
  The APCS/L2 SAW2 gang rail (PM8841 SMPS5–8, VDD_APC) is regulated through
  VCTL/PMIC_STS (`spm.c`, boot setpoint 915 mV adopted from the bootloader,
  SMPS in PWM with 4 phases), with APC power-gate/MDD init and HFPLL/mux
  fixes; CX uses `rpmpd` `MSM8974_VDDCX_AO` (`nom` up to 1036.8 MHz,
  `super_turbo` above). `schedutil` scales 300–2150.4 MHz; all OPP voltages
  were verified on hardware (`vdd_timeouts=0`). Patch 0045 adds CPU cooling
  devices/maps (`cpufreq-cpu0..3`, passive trip 75 °C, critical 110 °C) and
  `CONFIG_CPU_THERMAL`/`CPU_FREQ_THERMAL`: a 4-core load test raised the
  SoC temperature from 57 °C to ~77 °C, throttled the CPU maximum from
  2.15 GHz to 1.26 GHz, stabilised and returned to normal after the load
  stopped (no thermal shutdown). The earlier 98 °C figure was measured
  before passive throttling was enabled.

Still missing:

- Camera: front Skype_HD sensor, OIS firmware, per-sensor `imx214.yaml`
  colour/CCM/LSC tuning and lower low-light noise at max gain (~32×).
- NFC userspace/UI: the PN544 kernel driver and `neard` daemon are up, but
  no physical tag/card has been read and Settings has no NFC page yet.
- Modem data/SMS/calls: SIM detection, UIM initialization, IMSI read,
  registration and incoming calls work (see MSS modem and q6voice above),
  and the q6voice CS-Voice path starts and stops cleanly; outgoing calls
  and SMS are blocked by the test SIM's EUR 0.00 balance, and mobile data
  and LTE attach are not verified yet. The full call path (shell routing,
  `cheip-voice hw:0,5`, ADSP CVS/CVP, earpiece PA) was active on an answered
  call; audible quality still needs a human ear check.
- Repeated suspend: the first s2idle cycle now sleeps the panel cleanly
  (patch 0025) and resumes, but a second suspend after resume still aborts
  in `mdp5_pipe_release` / `msm_kms_pm_prepare` (-22) because the DRM
  suspend helpers do not duplicate MDP5's private_obj atomic state.

## Verified on hardware (RM-1045, 2026-12-26)

- Boot: UEFI -> BCD default `Cheip OS` -> BootShim -> lk1st -> extlinux ->
  Linux `6.16.12 ... armv7l`. No key combo needed once the Cheip OS BCD
  entry is the default.
- `/dev/dri/card0` + `renderD128`; cheip-shell (Slint, Skia/freedreno) runs
  at 60 Hz, touch from `Synaptics PLG0169-02`; brightness slider and
  adaptive brightness work (DCS 0x51 in HS, debounced).
- GPU devfreq: `fdb00000.gpu` 27/200/320/389/450 MHz; GPU rendering confirmed in the
  Cheip UI.
- USB gadget `1d6b:0104 Cheip OS`, CDC NCM, `172.16.42.1`, SSH
  `cheip@172.16.42.1` (password `147147`; `sudo`/`doas`/`su`/`pkexec` work
  with setuid).
- Wi-Fi: `wlan0` probes, scans 2.4/5 GHz (Networks listed in NetworkManager,
  user confirmed association works), factory MAC from the DPP.
- Bluetooth: `hci0` up with the factory address from DPP, BLE scan finds devices.
- APDS-9930 light/proximity: `iio:device0`, illuminance gives non-zero lux
  after gain 8; adaptive brightness moves the backlight by itself.
- Vibration: FF_RUMBLE pulse via `/dev/input/event3` moves the motor (user
  confirmed).
- Audio: card `Lumia930-Q6` registered, WCD9320 enumerated (0x0102/0x0001),
  `speaker-test -D hw:0,0` runs 48 kHz S16 stereo through SEC_MI2S_RX with
  the TAS2552 powered (visa_state powers_on=1, 0 i2c errors, i2s_spk_state
  enables=1); **speaker output confirmed by ear by the user**. The
  headphone route (`SLIMBUS_0_RX` + Headphones pin) powers the WCD9320
  headphone PA (`dapm_state pa_on=1 pa_r_on=1`) and is selected
  automatically by `martini-jack-watch`.
- Rotation sensors: `qcom_smgr` registers accel/gyro/mag at 100 Hz, live
  readings change, `iio-sensor-proxy` reports the accelerometer
  (`monitor-sensor --accel`: tilt `face-up` with the phone flat), and
  cheip-shell logs `rotate: accelerometer through iio-sensor-proxy`.
  Physical tests by the user: with the intermediate matrix
  (`0, 1, 0; 1, 0, 0; 0, 0, -1`) upright was correct but landscape was
  inverted; the final matrix (`0, -1, 0; -1, 0, 0; 0, 0, -1`) was confirmed
  correct by the user in both vertical and horizontal orientations. Flat
  face-up reads tilt `face-up`.
- Flashlight: `white:flash` appears, writable by user `cheip`; writing 1
  powers GPIO 83 and register 0x07 reads back 0x0a (torch pattern), faults
  0x00, writing 0 returns GPIO 83 low and the rails off. **LED confirmed
  working by the user.**
- Wireless charging: with the phone on a Qi pad the DC input/charging works
  (**confirmed by the user**; `smbb-dcin` reports online through the PM8941
  DC path and GPIO7 is low).
- Modem (automatic boot): `rmtfs -r` plus `qcom_q6v5_mss` gives
  `SSD MBA: decrypted by TrustZone (metadata 1764 bytes, image 236400 bytes)`,
  `MBA booted`, `SSD MPSS: metadata parsed`, `20 segments`,
  `fc880000.remoteproc is now up`, `wwan0qmi0/wwan0at0/wwan0at1`.
  `30-martini-modem.start` runs `martini-uim-bootstrap` before starting
  ModemManager: UIM goes DETECTED -> `check-personalization-state` ->
  READY (`initialization-completed`, IMSI read from EF_IMSI) with the
  primary GW provisioning session + Subscription OK, and ModemManager
  exposes `[Nokia] 930` with the SIM object. The modem registered on
  Orange F (UMTS, roaming, ~70 % signal, CS/PS attached) and later on
  F-Bouygues Telecom UMTS roaming; the MODEM_FS hashes are unchanged.
  ModemManager now allows 2G/3G/4G with LTE preferred (persisted by
  `30-martini-modem.start`); the modem tunes LTE cells but this roaming
  SIM does not attach to LTE yet.
- Calls / q6voice: incoming calls create ModemManager Call objects and the
  q6voice CS-Voice path starts/stops; an answered AI-agent test call with
  the new shell started `cheip-voice hw:0,5`, routed the CS-Voice mixers to
  the earpiece (`Earpiece Switch=on`, `ear_pa=1`, `ear_held=3f`, volume 6)
  and all ADSP MVM/CVS/CVP commands returned status `0x0`. Incoming SMS is
  received and stored by ModemManager/shell. Outgoing calls/SMS are blocked
  by the test SIM's EUR 0.00 balance; call audio still needs a human ear
  check.
- Power: `smbb-bif` Charging + `pm8941-bms` capacity/voltage/current;
  charger watchdog stays petted.
- Buttons: kernel evdev events verified for Power (116), Volume Up (115),
  Volume Down (114), Camera (212) and Camera Focus (528); the Cheip UI
  currently does not act on them (no audio stack for volume, no camera app
  for the camera key).
- Suspend: s2idle entry/exit works with RTC wake (`suspend_stats success=1`).
  Patch 0025 moves the panel off/sleep DCS sequence from `unprepare()` to
  `disable()` while the DSI link is still active: a suspend now sleeps the
  panel with no `SET_DISPLAY_OFF` timeout, the panel re-initialises on
  resume and the shell keeps running. A second suspend after resize still
  hits the separate MDP5 DRM atomic check (`-22`; see Still missing).
- Known cosmetic log noise: `libinput ... event processing lagging behind`
  on the 1080x1920 panel; does not block input.

### 2026-12-27: UI fixes and automated hardware checks

- User confirmed on the phone: the Display Auto-rotate switch is active and
  works in both orientations (ADSP/sensors loaded before cheip-shell), and
  the brightness slider changes smoothly with no flicker (kernel patch
  0018). The `martini-adsp` boot ordering and the ADSP fallback were fixed
  after a reboot after the first attempt blocked boot waiting for WLAN.
- Waydroid single-window + audio: NewPipe H.264/AAC live playback was
  checked by automation: ExoPlayer state `PLAYING`, consecutive Cheip
  screenshots show different video frames, ALSA `pcmC0D0p` state `RUNNING`
  and no `audio_hw_primary` open failures or `AudioFlinger write blocked`
  messages (previously blocked ~4 s per write and froze on the first frame).
  LibreTube was tried too but its player stayed buffering on YouTube SABR
  `[StreamProtectionStatus] Attestation pending` (no decoder started), an
  app/YouTube-side limitation at that time, not the device audio/video
  pipeline.
- GPS: `martini-gps` obtained real satellite fixes from the modem
  (`GNSS fix` in `/var/log/martini-gps.log`) and Android `dumpsys location`
  showed the `gps`/`network` providers receiving those coordinates. An
  injected test NMEA line was also delivered to both providers, confirming
  the full bridge path. The phone was near a window/outdoors; cold start
  took about 2 minutes indoors-to-fix and subsequent fixes update at 1 Hz
  while an Android app is foreground.
- Microphone capture: the `MultiMedia2 Capture` PCM (`hw:0,3`) first
  failed with `EINVAL` (no backend DAI). `20-martini-audio.start` now sets
  `Handset Mic Switch=1`, `MultiMedia2 Mixer SLIMBUS_0_TX=1` and
  `Capture Digital Volume=124`; `arecord -D hw:0,3 -f S16_LE -r 48000 -c 1`
  recorded a 1 kHz speaker-to-mic loopback at RMS 525 / peak 1054. In
  Android, `pcm.pulse` is an asymmetric PCM (playback `hw:0,0`, capture
  `hw:0,3`), and the LineageOS Recorder app was verified end to end:
  `AudioRecord` opened successfully, no `pcm_in` failure appeared, and the
  saved `.m4a` decoded to non-silent audio (AAC 8 kHz mono, 11.6 s).
- Audio freeze: while Android played video, `lxc-freeze` left `pcmC0D0p`
  open (`XRUN`) and host `aplay -D plughw:0,0` failed with "Resource busy".
  Sending Android `input keyevent 127` closes the PCM in ~3 s; the patched
  `cheip-helper android freeze` does this before `lxc-freeze` (verified:
  helper waits for the PCM to close; host playback works again).
- Kernel #10 (`6.16.12`, patch 0019, `/sys/module/msm/parameters/vram_overflow=Y`)
  was rebooted and the persistent configuration verified after a clean
  reboot: `martini-adsp` and `martini-gps` started, ADSP sensors enumerated
  before cheip-shell, Wi-Fi `up`, `Lumia930-Q6` card present, `/dev/snd`
  nodes 0666, `alsa.conf` and LXC mount entries present, Waydroid started
  on demand with the new mounts, and the bridge recreated its providers.
- CPU frequency scaling: clean reboot verified `krait-cc-v2` + HFPLLs +
  qfprom PVS (`speed2-pvs2-v0`) and the L2 SAW2 gang-rail regulator
  (`spm`, boot 915 mV, `vdd_timeouts=0`); `scaling_available_frequencies`
  300000–2150400, `schedutil`. Voltage tracked each OPP exactly
  (775 mV at 345.6 MHz to 1050 mV at 2150.4 MHz) with zero timeouts; all
  four cores reached 2150.4 MHz under stress without resets (max 98 °C in
  the 1.5 s test burst).
- Capacitive keys / backlight / haptic: clean reboot verified `rmi4-00.fn1a`
  bound, the separate `Synaptics PLG0169 keys` input, `kpdbl-pwm-1..4`
  (max 511, `cheip:video` writable), and `martini-key-haptic` running.
  The user confirmed Back/Home/Search work with Cheip's Hardware keys
  option (nav bar/pill hidden); the three key LEDs light at full brightness
  (9-bit GPLED PWM) on screen/touch/key activity and turn off after ~5 s or
  screen off; key presses vibrate for 110 ms. Factory Wi-Fi/BT MACs were
  preserved in the DTB after the reboot.

## Build

```sh
# bootloader (needs arm-none-eabi-gcc, dtc)
./devices/nokia-martini/build.sh

# kernel: use pmbootstrap with the Cheip OS scripts
sh scripts/pmaports-cheip.sh
sh devices/nokia-martini/build/prepare-aports.sh "$APORTS" "$PWD"
pmbootstrap config device nokia-martini
pmbootstrap build --arch armv7 linux-postmarketos-qcom-msm8974
```

Or run `work/build-local.sh` (outside the repo) to cross-build the kernel,
DTB, initramfs and the `nokia-martini.img` disk image from the Cheip OS
release rootfs without pmbootstrap.

## Install (manual, initial bring-up)

Prerequisites: RM-1045 bootloader unlocked with WPInternals (Windows-only),
full backup kept off the phone, and `EFIESP` + `Data` backups. Ask before
every write to the phone.

1. **EFIESP**: back up `BCD`; copy `out/BootShim.efi` to
   `EFIESP/Windows/System32/Boot/cheipshim.efi` and `out/emmc_appsboot.mbn`
   (the ELF) to `EFIESP/emmc_appsboot.mbn`; add a BCD entry `Cheip OS` that
   runs `\Windows\System32\Boot\cheipshim.efi` (same BCD writer as
   `bandit-installer` / `site/bcd.mjs`, keeping the Volume Up flash-mode
   action intact). Set `Cheip OS` as the **BCD default** and keep
   `DisplayOrder` empty: the 930 UEFI boots `DisplayOrder[0]` when it is not
   empty, which on a fresh entry always picked Cheip OS instead of the
   default. The resulting image is 32 MiB, raw EFIESP at GPT LBA `0x2D000`.
2. **RAM test first**: with lk1st in fastboot (`fastboot devices`),
   `fastboot boot out/boot.img` boots the kernel/initramfs in RAM without
   writing anything to eMMC. Check USB/SSH (`ssh cheip@172.16.42.1`,
   password `147147`) and `dmesg`.
3. **Internal storage (works on hardware)**: write the disk image over the
   start of `Data` at LBA `0x50C000` — the image is 1,679,818,752 bytes
   (`pmOS_boot` ext2 64 MiB + `pmOS_root` ext4 1.5 GiB). Verified path on
   the 930 with the unlocked bootloader and an RM-1045 partial FFU imported
   in WPInternals:
   - Windows: `WPinternals.exe -FlashRaw 0x2D000 efiesp.img` (32 MiB) and
     `WPinternals.exe -FlashRaw 0x50C000 nokia-martini.img` (1.6 GiB).
     `-FlashRaw` uses WPInternals' custom flash (works with flash app
     2.59 / protocol 2.34; it resets the phone and catches the ~10 s
     `0421:0714` BootMgr window by itself). Both writes completed with
     `Custom flash succeeded!`; the 1.6 GiB write took ~8 minutes.
   - Alternative with lk1st in fastboot (`18d1:d00d`):
     `fastboot flash EFIESP efiesp.img` and
     `fastboot flash Data nokia-martini.img`.
   - MainOS, EFIESP backup partitions and the modem partitions are untouched.
   - Verify the written bytes/checksum before rebooting.
4. Reboot: with the Cheip OS BCD entry as default, no key combo is needed.
   To enter fastboot instead, hold Volume Down while lk1st starts for > 3 s
   after a non-forced reboot (a Volume Down + Power long-press forced reset
   is deliberately ignored by `is_user_force_reset()` and boots normally).

Getting back: Volume Up at power-on still enters flash mode for WPInternals
(FFU restore); TWRP can also be started in RAM with
`fastboot boot twrp-3.7.0_9-2-martini.img` (from the `lumia-msm8974` project)
without flashing it. Booting Windows later may reformat `Data` and destroy
the Cheip OS install; restore EFIESP and Data from the backups to recover.

## Sources

- [KorelisLabs/lumia-1520-mainline](https://github.com/KorelisLabs/lumia-1520-mainline) — mainline 6.16 Lumia 1520 port (parking protocol, SMBB/BMS, panel/audio patches, tools)
- [lumia-msm8974/lk2nd](https://github.com/lumia-msm8974/lk2nd) branch `martini`
- [lumia-msm8974/bandit-installer](https://github.com/lumia-msm8974/bandit-installer) — unlock/EFIESP/BCD/phase 2 flow verified on RM-1045
- [lumia-msm8974/android_kernel_nokia_msm8974](https://github.com/lumia-msm8974/android_kernel_nokia_msm8974) branch `lineage-18.1-martini` — `msm8974-martini.dtsi` panel/touch/battery details
