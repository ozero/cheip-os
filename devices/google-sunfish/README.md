# Google Pixel 4a (google-sunfish)

The 4G Pixel 4a (SM7150, 6 GB). Not the Pixel 4a 5G (bramble).

Cheip OS runs on the generic postmarketOS `qcom-sm7150` port: the sm7150-mainline
U-Boot in `boot_a` starts the mainline kernel (7.1-rc3) from `userdata`. This
folder adds the touchscreen, the board fixes and the first working modem
bring-up.

Status: **port**. Boots to the Cheip OS shell on one tested unit.

| | |
|---|---|
| Display | ✅ |
| Touch | ✅ STM FTS5 driver series + panel-follower patch (kernel/0001-0014), loaded by `stmfts-guard` |
| Wi-Fi | ✅ ath10k WCN3990. Some access points (iPhone hotspots) make the kernel clamp transmit power to 0 dBm, see Known issues |
| Battery percentage | ✅ PM6150 fuel gauge (DT fragment) |
| USB networking, SSH | ✅ `ssh user@172.16.42.1` |
| Suspend | ⚠️ the `cpuidle-s2idle-wfi-only` hook from the postmarketOS work is installed; not checked under Cheip OS yet |
| Modem | ⚠️ registers on LTE, by hand only: see Modem |
| Audio, camera, GPS, fingerprint | ❌ not worked on |

## Install

Android is replaced. Steps in [`install.json`](install.json). The short form:

1. Unlock the bootloader (`fastboot flashing unlock`, erases the phone).
2. In fastboot: `fastboot --set-active=a`, then `fastboot erase dtbo_a`
   (otherwise the bootloader stops with "error boot prepare").
3. `fastboot flash boot_a u-boot-sm7150-google-sunfish.img` (sm7150-mainline/u-boot
   release 2025-12-02). `fastboot boot` of U-Boot is refused by this bootloader.
4. `img2simg google-sunfish.img google-sunfish.simg` and
   `fastboot flash userdata google-sunfish.simg`. A raw image over 2 GB fails with
   some fastboot versions (fastboot 37 on macOS); the sparse one works.
5. `fastboot reboot`.
6. Once it runs, copy `modemst1`, `modemst2`, `fsg` and `persist` off the phone
   (they hold the IMEI and radio calibration). fastboot cannot read partitions on
   this bootloader, so do it from Cheip OS with `dd`.

Back to Android: flash a Google factory image (flash-all, or flash.android.com).

## What's here

| Path | What it is |
|---|---|
| `kernel/0001-0012` | *Input: support for STM FTS5* v4 (David Heidelberg, Petr Hodina) and its follow-ups |
| `kernel/0013-0014` | stmfts: include fix, power the in-cell touch as a DRM panel follower |
| `kernel/0015` | `google_modemsmem`: the Google modem board record (see Modem) |
| `kernel/config-additions` | `CONFIG_TOUCHSCREEN_STMFTS=m`, `CONFIG_QCOM_GOOGLE_MODEMSMEM=m` |
| `pkg/` | `cheip-device-google-sunfish`: the DTB (U-Boot's sunfish tree + touch, panel link, ADSP sleepstate and fuel gauge fragments, built at package time), `/etc/deviceinfo` pointing at it, `stmfts-guard`, the IPA blacklist, the s2idle hook, the accelerometer mount matrix |
| `modem/` | tqftpserv patch for the modem's carrier configs |
| `build.sh`, `build/prepare-aports.sh` | patch the pmaports `linux-postmarketos-qcom-sm7150` in place and add the device package |

No vendor files are included. The DTB built from `pkg/` is byte-identical
(sha256 `c397d5cc…`) to the one tested on the phone.

## Modem

Three things keep the modem off on mainline. All three are understood and were
fixed by hand on the tested phone, which then registered on LTE and showed up
in ModemManager as *registered, LTE*. None of it is automatic yet.

1. **The Google board record (SMEM item 134).** The bootloader reserves it and
   Google's kernel fills it before the modem boots (hardware platform, version,
   subtype). On mainline it stays zero, so the modem cannot choose its RF setup:
   mode `offline`, no bands, every "online" fails with `DeviceNotReady`.
   `kernel/0015` writes it. It has to run before the modem starts, e.g.
   `softdep qcom_q6v5_pas pre: google_modemsmem` in `/etc/modprobe.d/`. After
   the first restart the modem sat in "shutting-down" until restarted once more,
   then `qmicli -d qrtr://0 --dms-set-operating-mode=online` worked.
2. **Carrier configs (MCFG).** The modem asks the TFTP server for
   `/readonly/vendor/mbn/...`, which tqftpserv 1.3 rejects. `modem/` has a
   three-line patch that serves it from `<modem firmware dir>/mbn/`. The files are
   vendor data from the phone's own `vendor` partition
   (`rfs/msm/mpss/readonly/vendor/mbn`): copy them, don't redistribute them. Then
   select a platform config once, e.g. single SIM:
   `qmicli -d qrtr://0 --pdc-list-configs=platform` and
   `--pdc-activate-config=platform,<ID of SS-LA-SM7150>` (stored in the modem).
3. **IPA, loaded late.** If `ipa` loads while the modem is still starting, the
   whole SoC resets (no panic, empty pstore). That is why `pkg/` blacklists it.
   Loaded about 3 minutes after the modem is up
   (`modprobe --ignore-install ipa`, then restart ModemManager) it is stable,
   creates `rmnet_ipa0`, and ModemManager finds the modem. It cannot be loaded a
   second time without a reboot, and it must be unloaded before a reboot or
   modem restart (stop ModemManager, `ip link set rmnet_ipa0 down`,
   `modprobe -r ipa`).

Next: a service that runs these steps at boot. Mobile data, SMS and calls are
not tested yet; calls also need the voice audio path.

## Known issues

- **Touch disabled after an unrelated reset.** `stmfts-guard` skips the driver
  if the phone reset within 60 s of loading it, whatever the cause (an IPA reset
  counts too). Re-arm with `doas rm /var/lib/stmfts-guard/attempt` and reboot.
  Loading `stmfts` by hand long after boot reset the phone once; let the guard
  load it at boot. In `rc-status` the guard shows as crashed after it finishes,
  which is cosmetic.
- **Wi-Fi at 0 dBm.** With an iPhone hotspot the kernel logs "Limiting TX power to
  0 (-128 - 0) dBm" and keeps it there. On 5 GHz the WPA handshake then never
  completes; on 2.4 GHz ("Maximize Compatibility") it connects, with short range.
  iPhone hotspots also hide their name unless the Personal Hotspot screen is
  open: add the network as hidden by name.
- **Clock** starts in the past until NTP runs.
- The wiki notes OpenRC is not a supported init system for the `qcom-sm7150`
  device package; Cheip OS uses OpenRC and it boots, but expect rough edges.

## How it was tested

One Pixel 4a, bootloader s5-0.5-10252351, last Android 13 (August 2023), on
Cheip OS built with pmbootstrap 3.13 for `qcom-sm7150` and kernel
7.1-rc3 r3 (patches 0001-0014). Touch: 3 of 3 boots, input events reach the
shell. Wi-Fi: connected, internet reachable. Modem: by hand as above, with the
module form of `kernel/0015`; the in-tree form compiles (W=1) but has not been
booted yet.

## Credits

- **David Heidelberg** and **Petr Hodina**: the STM FTS5 driver series
  ([lore](https://lore.kernel.org/lkml/20260409-stmfts5-v4-0-64fe62027db5@ixit.cz/)).
- **miromraz**: Pixel 4a touch work, the Mobian port
  ([mobian-pixel4a-port](https://github.com/miromraz/mobian-pixel4a-port)):
  the panel-follower idea, the IPA reset diagnosis and the late-load idea, the
  ADSP sleepstate fix.
- **sm7150-mainline**: the kernel, U-Boot and firmware packages.
- **Google**: the downstream `modemsmem` driver this record follows.
