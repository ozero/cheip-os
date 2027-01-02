# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735, so it runs the 735's kernel, BootShim and lk1st unchanged;
only the device tree is its own. Status: **port**, tested on 0.6.48 (full
stack userspace `rm1027-all-0648`, kernel/DTB unchanged from `6.16.12-r6039`).

| Works | Not yet / limits |
|---|---|
| Display (480×854, GPU) | Emergency calls (`110` / `118` / `119` / `112` / `911` are blocked and unsupported) |
| Touch (Synaptics, I2C5) | Proximity (the touchscreen's, no Linux driver) |
| Four cores | Bluetooth call audio (HFP/SCO), call hold / second call |
| Auto-rotate (KX022 accelerometer) | VoLTE checked only on Rakuten Mobile (`440-11`, Japan); other carriers untested |
| Rear camera (5 MP SMIA + AF, photos & video; optional VFE 4.0 HW ISP + Adreno 305B GPU preview/NR/HDR, low-light gain & night mode) | Automatic brightness (no light sensor) |
| Charging; battery level from the voltage, as on the 735 | |
| Speaker, earpiece, microphone (the 735's sound card) | |
| Headphones: automatic output switching on plug in / out (`cheip-jack`, kernel patches `0018` and `0020`) | Headset microphone not switched; a plug during a call is not followed |
| Vibration (LDO28) | |
| Power and volume keys | |
| USB network, SSH | |
| Wi-Fi, Bluetooth media audio; toggle reset/recovery for Wi-Fi, BT, mobile data & airplane mode | |
| Mobile data, SMS over IMS (send/receive/delete via `cheip-phone`), GPS with XTRA (`cheip-xtra`) | |
| Automatic sleep (`s2idle`, SPC) with modem wake (`cheip_wake.ko`) and low-battery safety net | |
| USB cable plugged in wakes it from sleep (`cheip_plug.ko`, or kernel patch 0019) | |
| VoLTE calls over userspace IMS (`phone/` -> `cheip-phone`, AMR / AMR-WB); IMS re-registers after a timeout without reboot | |

## Install

Cheip OS runs from a microSD card; Windows Phone stays on the internal
memory and is one boot menu change away. Back up the phone first.

1. **Unlock the bootloader** with
   [WPInternals](https://github.com/ReneLergner/WPinternals) (Windows),
   with the FFU of your RM-1027 and a donor FFU, as for the Lumia 735 on the
   [install page](https://cheipstudio-cmyk.github.io/cheip-os/install.html).
2. **Add Cheip OS to the boot menu.** WPInternals > Switch to Mass Storage
   mode, then step 3 of the install page with **Lumia 735** selected:
   it copies the same BootShim and lk1st and adds the same boot menu entry,
   which work on the 636. The original menu is kept as
   `EFIESP\efi\Microsoft\Boot\BCD.cheipbak`.
3. **Build the 636 image** on Linux (dtc 1.7.1 or later, debugfs, sfdisk,
   python3; no root):

   ```sh
   gh release download -R cheipstudio-cmyk/cheip-os -p dist-qcom-msm8226.img.xz
   xz -d dist-qcom-msm8226.img.xz
   sh devices/microsoft-moneypenny-lte/build.sh dist-qcom-msm8226.img
   ```

4. **Write it to the microSD** (8 GB or more, erased), with a card
   reader: `dd if=dist-qcom-msm8226.img of=/dev/sdX bs=4M conv=fsync`.
   Or leave the card in the phone: lk1st shows a fastboot device for six
   seconds at every start; talk to it in that window
   (`fastboot getvar product`) and write the image with
   `fastboot stage <chunk>` + `fastboot oem sd-write <sector-hex>`, as the
   install page's step 4 does.
5. Restart (Power + Volume down). Cheip OS starts and grows to fill the card.

**Back to Windows Phone:** in Mass Storage mode copy `BCD.cheipbak` over
`BCD` in `EFIESP\efi\Microsoft\Boot`, or use "Start Windows Phone by
default" on the install page.

## What's here

- [`device.json`](device.json): status, what works.
- [`dtb.py`](dtb.py): the 636 device tree from the kernel's Lumia 630 DTB
  (`qcom-msm8226-microsoft-moneypenny.dtb`): model and MSM8926 compatible,
  MSM8926 modem PIL, a gpio-hog that releases the touchscreen reset
  (GPIO 16; the Windows ACPI table drives it high, nothing does under
  Linux, and without it the Synaptics controller never answers), and the
  accelerometer's mount matrix (the chip sits turned half round from the
  735's), the vibrator on LDO28 and the unused I2C bus (QUP4) removed. Then
  `scripts/dtb-lumia.py` adds SMP, GPU, Wi-Fi and audio as on the 735: the
  636 ACPI MADT has the same parking mailboxes (0x301000 + n * 0x1000).
- [`build.sh`](build.sh): puts that tree in the boot partition of the shared
  image.
- [`pkg/`](pkg/): device package definition (`APKBUILD`) and scripts/rules:
  - `cheip-sleep`: `s2idle` suspend helper with SPC, wake reason/RPM stats and
    low-battery safety nets (stays awake on USB/charger, audio, package
    installs, or while `/run/cheip-phone.lock` is held). `cheip-login1` (with
    `modemmanager.confd` and the ModemManager D-Bus service file) gives
    ModemManager logind's `PrepareForSleep` so it stays quiet while asleep.
  - `cheip-modem-setup`: picks the last activated saved mobile connection
    (so a stale duplicate `Mobile data` cannot win), writes its APN and
    data-centric mode, and on Japanese SIMs sets LTE only after waiting for
    the SIM's home network before the modem radio starts.
  - `cheip-xtra`: downloads and injects Qualcomm XTRA satellite prediction data
    over QMI LOC for faster first GPS fixes.
  - `cheip-phone.initd` and `78-cheip-ims.rules`: OpenRC service and udev rule
    (keeps ModemManager off `DATA6_CNTL`) for the Rust VoLTE daemon in `phone/`.
    The daemon retries a timed-out REGISTER refresh on the same IMS PDN,
    re-attaches PS before rebuilding the IMS PDN after `WDS CallFailed` (0xe),
    and closes call audio capture before playback so SLIMbus teardown does not
    race.

## Building the full 636 stack (`rm1027-all-0648`)

> Branching, rebuild, upstream comparison, and backup rules for this port are
> documented in [`BRANCHING.md`](BRANCHING.md).

The branch `rm1027-all-0648` (HEAD `7c22144`, `RELEASE` = `0.6.48`) consolidates
the full Lumia 636 stack, the official upstream **`v0.6.48` (`b1b5df1`)**
release, and the separate local fixes from the previous worktrees into one
branch:

1. **Base (`0f5c097`, `feat/636-shell-sms-over-ims-0646`)**: `rm1027-all-0646`
   (`cc1e895`: sleep, XTRA, headphone jack, Japanese IME, GPU devfreq / clear
   memptrs, browser fixes, OOM protection) plus camera low-light gain / dark AF
   lock / night mode / shutter dim (`583508f`), browser tuning (1/3 scale, word
   wrap, rAF cap, font/media block, JS/image blocking toggles, disabling
   WebKit's GStreamer DMABUF video sink without an IOMMU, `80f22de..eb91eef`),
   and shell-side SMS over IMS routing (`0f5c097`).
2. **Official `v0.6.48` merge (`41ea7a2` ← `b1b5df1`)**:
   - `devices/microsoft-moneypenny-lte/` keeps the full-stack version (`--ours`)
     so `cheip-sleep`, `cheip-jack`, `cheip-login1`, `cheip-xtra`,
     `cheip-modem-setup`, `dtb.py`, and tests are preserved.
   - `translations/` uses upstream `v0.6.48` (`--theirs`).
   - Conflicts in `shell/src/`, `shell/ui/`, `system/cheip-helper`, and
     `system/cheip-web/cheip-web` are resolved by keeping both sides (VFE 4.0
     camera + upstream AF/flash & TAS2552 audio, CalDAV accounts, MPRIS,
     Bluetooth relay + 2ch fallback, `cheip-web` standby-cut-short + 2-strike
     GPU fallback + DMABUF sink disable).
3. **OOM protection list expansion (`3a9b378`)**: from `a/oom-service-list`
   (`4000304`) in `system/cheip-shell.initd`.
4. **Radio toggle reset/recovery (`3969f25`, `e9eaa21`, `4ac567c`, `2ad2755`)**:
   Wi-Fi (`8ba73b8`), Bluetooth (`f9dea4a`), mobile data (`112eee0`), and
   airplane mode (`b56aab0`).
5. **Status bar fix (`36d4247`)**: hide `4G`/`3G` text when mobile data is off
   in `shell/ui/components.slint` (from uncommitted `snaggletooth` diff).
   The other uncommitted `snaggletooth` file (`shell/src/ctl_wl.rs` tap-only
   keyboard guard) was already included in `0f5c097` as `4672a15`.
6. **`cheip-phone` SMS over IMS (`2057e13`, `489479f`)**: `fa0a594` and
   `3e5abc3` from `feat/636-sms-over-ims` (originally under
   `devices/microsoft-moneypenny-lte/phone/`) applied to `phone/`.
7. **Merge fixups (`7c22144`)**: removed duplicate `gsm_listed` /
   `mobile_connection_listing` in `shell/src/modem.rs`, qualified
   `crate::camera::set_torch` in `shell/src/camera.rs`, switched `HP_TOP_DB` to
   `hp_top_db()` in `shell/src/system.rs`, and added `..Default::default()` to
   `SRow` in `shell/src/ctl_settings.rs`.

All existing worktrees (`rm1027-all-0646`, `snaggletooth`, etc.) were left
untouched.

- **Headphone jack switching**: `cheip-jack` OpenRC daemon, kernel patches
  `0018` and `0020`, plug on TLMM GPIO 68. Uses make-before-break RX mixer
  ordering so WCD9302 `MCLK` stays alive during mid-stream plug/unplug, and
  leaves `RX1/RX2/RX3 Digital Volume` untouched so `cheip-shell`'s volume
  levels are preserved.
- **Japanese romaji IME**: place the five Igo dictionary files in
  `/usr/share/cheip/ime/ja/` on the phone.
- **Camera**: VFE 4.0 Bayer-to-NV12 hardware ISP preview & 5 MP stills,
  zero-copy GBM DMABUF Adreno 305B preview, 5 MP GLES 3.0 burst NR / monotonic
  HDR / 2-scale edge-aware sharpening, 5 MP micro-AF, low-light gain / dark AF
  lock / night mode / shutter dim, column-defect / hot-pixel cleanup,
  `libjpeg-turbo` save, and flicker-free high-contrast AE. Needs the kernel
  modules of step 5.
- **Browser**: "Faster pages" (1/3 scale) and "More faster pages", word wrap,
  rAF cap, font/media block, JS & image blocking toggles, GStreamer DMABUF
  video sink disabled without an IOMMU, and no waiting for the microSD on the
  display thread.

Prebuilt modules for the checked kernel (`6.16.12-r6039`) are in
`kernel/prebuilt/6.16.12/`; install the ones you need under
`/lib/modules/<kver>/extra/cheip/` and run `doas depmod -a`.

### Verified build outputs (`2027-01-01`, `rm1027-build/out-0648/`)

Full release build (`LTO` enabled, `codegen-units=1`, stripped ARMv7 musl via
`rm1027-build/xtools/build-shell.sh` without `FAST=1`, `cheip-shell` 16m 23s,
`cheip-phone` 8.57s):

| File | Size | SHA-256 | Install path |
| --- | ---: | --- | --- |
| `cheip-shell` | 62M | `567b5f8967f9bf1b91b3bd35e5aef47cbffdd695fd7bd12b95dd439d9de61462` | `/usr/bin/cheip-shell` (`setcap cap_sys_rawio+ep`) |
| `cheip-phone` | 952K | `e8ae175d2cbcfcf9f55ac9b7d1391222992fd96db2427b9738c8ec23439736cc` | `/usr/libexec/cheip/cheip-phone` |
| `cheip-helper` | 74K | `769aa00ff7e065b7a89f55dcf7e3c4f876e785c4f59bab99db17fc3e271caa7e` | `/usr/libexec/cheip/cheip-helper` |
| `cheip-web` | 68K | `0a6f781cff2e98346be8de2f2c65c06e7a06b7d8008b499d36dfa5548afab426` | `/usr/bin/cheip-web` |
| `cheip-shell.initd` | 18K | `33d11fe9c91d78178f9b178c302ac16478143a8695b2d3fb5a5ed4ba0586abdb` | `/etc/init.d/cheip-shell` |

ELF `NEEDED` check passed (`cheip-shell`: 14 standard system libraries;
`cheip-phone`: `libgcc_s.so.1`, `libc.musl-armv7.so.1`). The kernel and DTB
were unchanged between `v0.6.46` and `v0.6.48`.

Installed atomically onto the USB-connected Lumia 636 (`dev@172.16.42.1`,
8.8 GB free) with previous versions backed up as `*.pre-0648` (and
`/var/lib/cheip/cheip-shell.initd.pre-0648` so OpenRC ignores it). Both
services restarted cleanly:

- `cheip-shell` (`started`, PID 1878): `linuxkms-femtovg-mdp`, GPU renderer,
  `480x854`, `wayland-1`, rear camera `2592x1944`, `fps: fixed 30`.
- `cheip-phone` (`started`, PID 1431): `not ready: LTE IMS not ready yet`
  (same state as before the restart).

### 1. Cross-compile `cheip-shell` (armv7)

Using the repository's cross-compilation helper and an Alpine `armv7` sysroot:

```sh
CHEIP_FEATURES=device sh scripts/cross-shell.sh <path/to/armv7-sysroot> /tmp/cheip-shell strip
```

On the phone, install to `/usr/bin/cheip-shell` and grant raw I/O capability
for the MDP display pipe before restarting:

```sh
doas install -m 0755 /tmp/cheip-shell /usr/bin/cheip-shell
doas setcap cap_sys_rawio+ep /usr/bin/cheip-shell
doas rc-service cheip-shell restart
```

### 2. Cross-compile `cheip-phone` (Rust VoLTE/IMS daemon, armv7)

`cheip-phone` loads `libasound.so.2`, `libopencore-amrnb.so.0`,
`libopencore-amrwb.so.0`, and `libvo-amrwbenc.so.0` at runtime via `dlopen` (all
are already shipped in the Cheip OS image), so no extra `-dev` headers are
needed in the sysroot:

```sh
SYSROOT=$(readlink -f <path/to/armv7-sysroot>)
. scripts/cross-env.sh
(cd phone && cargo build --release --target "$RTARGET" --bin cheip-phone)
cp "phone/target/$RTARGET/release/cheip-phone" /tmp/cheip-phone
llvm-strip /tmp/cheip-phone
```

On the phone:

```sh
doas install -m 0755 /tmp/cheip-phone /usr/libexec/cheip/cheip-phone
doas install -m 0755 devices/microsoft-moneypenny-lte/pkg/cheip-phone.initd /etc/init.d/cheip-phone
doas install -m 0644 devices/microsoft-moneypenny-lte/pkg/78-cheip-ims.rules /etc/udev/rules.d/78-cheip-ims.rules
doas udevadm control --reload
doas rc-service cheip-phone start
# Optional: enable on boot after verifying calls
# doas rc-update add cheip-phone default
```

### 3. Build `cheip_wake.ko` (modem wake module for sleep)

Build against the exact kernel tree/version running on the phone (checked on
`6.16.12-r6039`, Alpine `edge` clang/lld):

```sh
make -C <path/to/phone-linux-tree> M="$PWD/kernel/wake" ARCH=arm LLVM=1 W=1 modules
llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base kernel/wake/cheip_wake.ko
```

On the phone (replace `<kver>` with `uname -r`):

```sh
doas install -Dm644 cheip_wake.ko "/lib/modules/<kver>/extra/cheip/cheip_wake.ko"
doas depmod -a
```

`kernel/plug/cheip_plug.ko` (the USB cable wakes the phone; `cheip-sleep`
loads it) is built and installed the same way, with `M="$PWD/kernel/plug"`.
Not needed with a kernel that has `kernel/0019-power-supply-qcom_smbb-wake-on-usb-plug.patch`.
`kernel/idle/cheip_idle.ko` (SPC) and `kernel/fwcache/cheip_fwcache.ko` (no
firmware reload before sleep) are installed the same way; prebuilt copies of
all four are in `kernel/prebuilt/6.16.12/`.

### 4. Build the SLIMbus module (ADSP sleeps after sound)

Apply `kernel/0021-slimbus-qcom-ngd-ctrl-implement-disable-stream-callback.patch`
to the phone's Linux tree (or use
`kernel/prebuilt/6.16.12/slim-qcom-ngd-ctrl.ko` for `6.16.12`), build and
install it under `extra/cheip/`:

```sh
make -C <path/to/phone-linux-tree> M=drivers/slimbus ARCH=arm LLVM=1 W=1 modules
llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base \
  <path/to/phone-linux-tree>/drivers/slimbus/slim-qcom-ngd-ctrl.ko
doas install -Dm644 slim-qcom-ngd-ctrl.ko "/lib/modules/<kver>/extra/cheip/slim-qcom-ngd-ctrl.ko"
doas depmod -a
```

Without this module (or the equivalent kernel patch) the ADSP stays awake
after playback or capture and the battery drains faster.

### 5. Optional: build VFE 4.0 HW ISP camera modules

To use the MSM8926 VFE 4.0 hardware Bayer-to-NV12 ISP (`msm_vfe0_pix` /
`/dev/video3`) and fast sensor power-cycling, apply these two patches to the
phone's Linux tree
(`6.16.12-r6039`):

- `kernel/0016-media-camss-cache-hints-and-ccs-fast-autosuspend.patch`
- `kernel/0017-media-qcom-camss-vfe40-bayer-pix-isp.patch`

Build and strip both modules:

```sh
make -C <path/to/phone-linux-tree> M=drivers/media/platform/qcom/camss ARCH=arm LLVM=1 modules
make -C <path/to/phone-linux-tree> M=drivers/media/i2c/ccs ARCH=arm LLVM=1 modules
llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base \
  <path/to/phone-linux-tree>/drivers/media/platform/qcom/camss/qcom-camss.ko \
  <path/to/phone-linux-tree>/drivers/media/i2c/ccs/ccs.ko
```

On the phone (replace `<kver>` with `uname -r`), install under `extra/cheip/`
so `depmod` overrides the stock modules, then reboot (or reload `qcom-camss`
and `ccs` while `cheip-shell` is stopped):

```sh
doas install -Dm644 qcom-camss.ko "/lib/modules/<kver>/extra/cheip/qcom-camss.ko"
doas install -Dm644 ccs.ko "/lib/modules/<kver>/extra/cheip/ccs.ko"
doas depmod -a
```

Runtime overrides for `cheip-shell` (optional):
- `CHEIP_CAM_ISP=sw` (force software RAW ISP on RDI0) or `hybrid` (HW preview + SW still)
- `CHEIP_CAM_GPU=0` (disable Adreno 305B GPU preview / burst NR / HDR)
- `CHEIP_CAM_BURST=1` / `CHEIP_CAM_HDR=1` (force 5 MP GPU burst NR or 2-EV HDR fusion)
- `CHEIP_CAM_MICRO_AF=0` (skip the 5 MP micro-AF refinement pass on daylight/indoor stills)
- `qcom-camss` module parameters: `bayer_lsc_enable`, `bayer_black_level`,
  `bayer_r_gain`, `bayer_g_gain`, `bayer_b_gain`.

### 6. Optional: build headphone jack detection module

To automatically move media audio between speaker and 3.5 mm headphones, apply
`kernel/0018-ASoC-codecs-wcd9306-headphone-jack-detection.patch` and
`kernel/0020-ASoC-codecs-wcd9306-reset-RX-routing-on-component-probe.patch`
to the phone's Linux tree (`6.16.12-r6039`), build and strip
`snd-soc-wcd9306.ko`, and install it under `extra/cheip/` with a `depmod.d`
search rule so `kmod` prefers `extra/cheip/` over the stock `.ko.zst`:

```sh
make -C <path/to/phone-linux-tree> M=sound/soc/codecs ARCH=arm LLVM=1 W=1 modules
llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base \
  <path/to/phone-linux-tree>/sound/soc/codecs/snd-soc-wcd9306.ko
```

On the phone (replace `<kver>` with `uname -r`), then reboot so the SLIMbus
codec binds fresh with the new module:

```sh
doas install -Dm644 snd-soc-wcd9306.ko "/lib/modules/<kver>/extra/cheip/snd-soc-wcd9306.ko"
doas mkdir -p /etc/depmod.d
printf 'search extra/cheip extra updates built-in\n' | doas tee /etc/depmod.d/cheip.conf >/dev/null
doas depmod -a
doas install -m 0755 devices/microsoft-moneypenny-lte/pkg/cheip-jack /usr/libexec/cheip/cheip-jack
doas install -m 0755 devices/microsoft-moneypenny-lte/pkg/cheip-jack.initd /etc/init.d/cheip-jack
doas rc-update add cheip-jack default
```

### 7. Install device helpers and system scripts

Install the scripts from `devices/microsoft-moneypenny-lte/pkg/` (same paths as
`pkg/APKBUILD`) and the updated `system/cheip-helper` / `system/cheip-firmware`
/ `system/cheip-sim-activate`:

```sh
doas install -m 0755 cheip-sleep cheip-modem-setup cheip-xtra cheip-login1 cheip-jack /usr/libexec/cheip/
doas install -Dm644 cheip-login1.conf /usr/share/dbus-1/system.d/cheip-login1.conf
doas install -Dm644 modemmanager.confd /etc/conf.d/modemmanager
doas install -Dm644 org.freedesktop.ModemManager1.service /usr/local/share/dbus-1/system-services/org.freedesktop.ModemManager1.service
doas install -m 0755 system/cheip-helper system/cheip-firmware system/cheip-sim-activate /usr/libexec/cheip/
doas install -m 0755 cheip-jack.initd /etc/init.d/cheip-jack
doas rc-update add cheip-jack default
```

For headphone jack plug detection, apply
`kernel/0018-ASoC-codecs-wcd9306-headphone-jack-detection.patch` and
`kernel/0020-ASoC-codecs-wcd9306-reset-RX-routing-on-component-probe.patch`
to the phone's Linux tree (`6.16.12-r6039`), build `snd-soc-wcd9306.ko`, and
install it under `/lib/modules/<kver>/extra/cheip/` (followed by
`doas depmod -a`).

### 8. Host tests

```sh
sh -n system/cheip-helper
sh -n system/cheip-shell.initd
python3 -m py_compile system/cheip-web/cheip-web
(cd phone && cargo test)
(cd shell && cargo test --no-default-features --features screens --lib)
# Standalone camera ISP / AF / AE unit tests (no GStreamer dev headers needed):
rustc --edition 2021 --test shell/src/camera_raw.rs -o /tmp/test_camera_raw && /tmp/test_camera_raw && rm -f /tmp/test_camera_raw
python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_modem_setup.py
python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_xtra.py
python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_login1.py
python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_idle_test.py
python3 system/test_cheip_charge.py
python3 -W error devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py
(cd devices/microsoft-moneypenny-lte/pkg && python3 -m unittest test_cheip_sleep)
```

Last run on `rm1027-all-0648` (`7c22144`, `2027-01-01`):
- `sh -n system/cheip-helper`, `sh -n system/cheip-shell.initd`,
  `python3 -m py_compile system/cheip-web/cheip-web`: OK
- `phone` `cargo test`: **43 passed; 0 failed**
- `shell` `cargo test --no-default-features --features screens --lib`:
  **479 passed; 0 failed; 3 ignored**

### Safety & limits

- **No emergency calls**: `110` / `118` / `119` / `112` / `911` are blocked in
  both `cheip-shell` and `cheip-phone`. Do not rely on this phone as your only
  phone.
- **Read-only EFS**: `rmtfs` stays read-only (`-r`). Nothing is written to the
  modem's EFS partitions.
- **Checked environments**:
  - `2027-01-01` (`rm1027-all-0648` / `7c22144`, `v0.6.48` merged): full release
    userspace artifacts (`cheip-shell`, `cheip-phone`, `cheip-helper`,
    `cheip-web`, `cheip-shell.initd`) built, verified with SHA-256, installed
    atomically on Lumia 636 (RM-1027) over USB (`dev@172.16.42.1`), and
    restarted cleanly (`cheip-shell` MDP GPU startup verified; `cheip-phone`
    running, `not ready: LTE IMS not ready yet` matching pre-restart state).
  - `2026-12-22`: Lumia 636 (RM-1027), kernel `6.16.12-r6039`, Rakuten Mobile
    (`440-11`, eSIM.me); full combined stack (`rm1027-phone` + `rm1027-jack` +
    `japanese-input` + `lumia-vfe40-hw-isp`) verified on device, including IMS
    re-registration after a REGISTER timeout and call audio teardown. No
    maintenance promise.

## Known issues

The shared changes named in the first two are in this branch.

- The 480x854 panel needs the shared screen-size change (branch
  `lumia-panel-size`: the MDP pipe backend reads the panel size from DRM,
  `cheip-session` scales to 360 points from any connected connector).
  Without it the shell draws 720x1280 and the screen shows a cropped corner.
- Auto-rotate needs the shared rotate change (branch `kionix-accel-matrix`:
  the shell reads the Kionix's `in_accel_mount_matrix`). Without it
  landscape comes out upside down.
- The sound card ("Lumia 735") registers about two minutes after boot;
  sounds before that are silent. The volume slider plays no sample; the
  ringtone list does.
- Headphone jack: the 735's codec driver has no plug detection;
  kernel patch `0018` adds it on the codec interrupt (TLMM GPIO 68, plug state
  in codec register `0x14B`, 20 ms init settle, edge-IRQ clear on report/resume)
  as the input device `"WCD9306 Headset Jack"`. `cheip-jack` switches between
  speaker and headphones with make-before-break RX mixer ordering so `MCLK`
  stays up during active playback and without overwriting `RX1/RX2/RX3 Digital
  Volume`. Verified 17 Dec 2026 on RM-1027 (`6db85cd`): mid-stream plug in/out,
  pause/resume, and volume keys all work cleanly. A plug
  left in at boot and one moved during sleep are handled in the code but not
  yet seen on the phone.
- Sound card bound again (after unbinding it by hand, for example): the
  mixer routing is set only at boot, so apply the UCM profile again
  (`alsaucm -c "Lumia 735" set _verb HiFi set _enadev Speaker set _enadev
  Mic`). Without patch `0020` the earpiece and speaker then stay silent,
  because the codec keeps reporting its RX channels as routed.
- The tree is stored as `qcom-msm8926-microsoft-superman-lte.dtb`, the name
  `extlinux.conf`, `cheip-bootfix` and `cheip-helper` expect. A kernel
  update over the air brings the stock 735 tree back and `cheip-bootfix`
  patches that one: the phone still boots, without touch. Fixed when the
  device tree name becomes per device (the shared system part of the
  second-device move).
- Edit the stock tree, never a tree already through `dtb-lumia.py`:
  decompiling it turns `cpu-release-addr` into a string and the phone boots
  on one core.
- dtc 1.7.0 writes string lists as one string with `\0` escapes, and
  compiling that back eats the "0"s of the accelerometer's mount matrix
  (the driver then fails with -EINVAL). `dtb.py` stops on dtc older than
  1.7.1.
- If something on the PC talks to the lk1st fastboot device during its six
  second window (fwupd, a fastboot command), lk1st stays in fastboot:
  `fastboot continue` boots Cheip OS.

## Hardware notes (from the Windows Phone partitions)

- Variant `DEVICE_MONEYPENNY_TDLTE_CU`, SoC package `SOC_QC8X26_16K`.
- Touch: ACPI `TSC1` (`NOKIA_TOUCH`), I2C5 address 0x4B, interrupt GPIO 17,
  reset GPIO 16; supplies S4, L6, L15. Synaptics `PLG0248-01` (S3202).
- Display: `NOKIA_PANEL`, video mode panel left running by the UEFI
  (simpledrm + Cheip's MDP pipe backend).
- Vibrator: ACPI `\_SB.VIBP`; Windows powers the motor from PMIC LDO28
  (1.81-2.0 V, 150 mA, votes in the PEP0 table), not from the PMIC's
  vibrator output.
- I2C: the 735's light and proximity sensor bus (BLSP1 QUP4) carries only
  an unused ACPI stub (`PM3P`) on the 636; reading it hangs the bus.
- Accelerometer: Kionix KX022-1020 (WHO_AM_I 0x14) at I2C0 0x1E, interrupt
  GPIO 63. Windows reads it through its sensor stack ("KX022 Square
  Kionix"); Linux drives it with kxcjk-1013 as a KX023-1025.
- Proximity: ACPI `CAP_PRX`, "Nokia capacitive proximity", a user-mode
  driver over the touchscreen. No separate chip, no light sensor, no
  magnetometer.
- Rear camera: ACPI `CAMS` (`QCOM2436`) / `CAMP` (`QCOM245E`), 5 MP SMIA 1.0
  sensor (Toshiba `0x0c-563a` rev `0302`, sensor `0x00-8658`) on CCI bus 0
  address `0x10`, with built-in VCM autofocus (`ACTUATOR_CAPABILITY` 0x04,
  `focus_change` at reg `0x0d80`). Supplies: `vana` L19 (2.85 V), `vcore`
  and CSI `vdda` L4 (1.2 V), `vio` LVS1 (1.8 V); MCLK0 on GPIO 26 (19.2 MHz);
  2 data lanes on CSIPHY0 (clock lane 1, data lanes 0 and 2). No front camera
  or flash LED. SoC ISP is VFE 4.0 (`VFE_0_HW_VERSION` `0x20010014` =
  `VFE40_8x26V2`); with `0017-media-qcom-camss-vfe40-bayer-pix-isp.patch`,
  `msm_vfe0_pix` (`/dev/video3`) runs hardware Bayer-to-NV12 (black level,
  13×10 Mesh Roll-Off LSC calibrated from OTP NVM, demosaic, live VSYNC-latched
  WB, CCM, sRGB gamma, BT.601 YCbCr), keeping sensor analogue gain at 1× to
  avoid column FPN.
