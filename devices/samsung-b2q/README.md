# Samsung Galaxy Z Flip3 5G (`samsung-b2q`)

SM-F711B: Snapdragon 888 (SM8350), 8 GB RAM, Adreno 660, 6.7" 1080x2640 120 Hz
folding screen, 1.9" 260x512 outer screen, no microSD. 64-bit (`aarch64`).

Status: `port`. Cheip OS 0.6.46 has run from the internal storage of one
SM-F711B since 2026-12-25.

The kernel work is [linux-zflip3](https://github.com/noas-slopware/linux-zflip3)
by Noa Himesaka: mainline 7.3.5 with its patch series, made on the Korean
SM-F711N. This port adds four patches, the postmarketOS packages (the device
package started from pmaports merge request 9503 by Alicja Michalska) and
what Cheip OS needs.

## Status

**Works:**
- Main screen at 120 Hz on the GPU, touch, power and volume keys
- Wi-Fi with the phone's factory address, USB network and SSH
- Sensors, charging, battery level
- Loudspeaker
- Internal storage: the system grows to fill it at the first start

**Does not work:**
- Main microphone: it records silence. The audio DSP times out the LPI pin
  controller's clock vote at boot ("AFE failed to vote"). The second
  microphone works
- Fingerprint reader, deep sleep
- The modem shows up only two or three minutes after the start
- Outer screen: it stays dark, and closing the phone does nothing. A draft of
  the shell part is in
  [issue 450](https://github.com/cheipstudio-cmyk/cheip-os/issues/450)

**Not tried yet:** Bluetooth pairing (the controller is up), the three cameras
(all detected), the modem with a SIM (it is up), Android apps, updates over
the air.

## Install

> **Read this first.** Unlocking erases the phone and trips Knox for good:
> Samsung Pay, Secure Folder and the like never work again, not even back on
> Android. One UI 8 removes OEM unlocking on Samsung phones, so do not update
> past One UI 7. Download the stock firmware of your exact build **before** you
> start, all of it.
>
> Never write to `efs`, `sec_efs`, `modemst1`, `modemst2`, `fsg`, `persist` or
> `param` (the phone's identity and calibration), nor to the bootloaders.
> Nothing below does.

How it starts:

```
Samsung's bootloader -> boot: U-Boot -> recovery: Cheip OS boot image -> userdata: the system
```

You need a Mac or Linux computer with `heimdall`, `zstd`, `python3`, `adb` and
`telnet`, and an image you built yourself (see Build).

1. **Unlock.** Developer options, *OEM unlocking*. Power off, hold Volume Up +
   Volume Down, plug in the cable, hold Volume Up on the warning screen. Set
   Android up again and connect it to the internet.
2. **Wait for the second lock.** `adb shell getprop knox.kg.state` must say
   `Completed`. While it says `Checking` the phone can refuse images Samsung
   did not sign, for a week or more. Check once a day.
3. **Get U-Boot and the installer** from linux-zflip3's
   [`arch-ports-2026.11.18`](https://github.com/noas-slopware/linux-zflip3/releases/tag/arch-ports-2026.11.18)
   release: `u-boot`, `installer`, `dtbo-empty` and `sha256sums`. Check the
   sums, then `unzstd` the three.
4. **Turn off the signature check.** Take `vbmeta.img` out of the stock `AP`
   file (`lz4 -d` it if needed) and set its flags to 3. Without this our phone
   fell back to Download mode:

   ```sh
   printf '\003' | dd of=vbmeta.img bs=1 seek=123 conv=notrunc
   ```
5. **Write them** in one session, after `adb reboot download`:

   ```sh
   I=archlinux-zflip3-2026.11.18
   heimdall flash --VBMETA vbmeta.img --DTBO $I-dtbo-empty.img --BOOT $I-u-boot.img --RECOVERY $I-installer.img
   ```

   The phone restarts into the installer. It is 172.16.42.1 on the cable.
6. **Install.** The first command only checks, the second erases and writes.
   Both parts are read back and compared; `recovery` is written only when the
   system is in place.

   ```sh
   python3 devices/samsung-b2q/install/install.py samsung-b2q.img boot.img
   python3 devices/samsung-b2q/install/install.py samsung-b2q.img boot.img --yes-wipe
   ```
7. **Restart** with `reboot -f` in `telnet 172.16.42.1`.

**How far this was tested:** on 2026-12-26 an image built from this folder went
onto our phone with the released installer and `install.py` from a Mac (steps 6
and 7). The phone was unlocked before and already had a U-Boot built from the
same linux-zflip3 sources, and the installer was written to `recovery` from the
running system, not with heimdall. Steps 1 to 5 in one go from stock Android,
the released U-Boot, and `install.py` on Linux have not been done yet.

**Back to Android:** Volume Up + Volume Down with the cable plugged in, then
the complete stock firmware with Odin. Never a build with an older bootloader
revision (the fifth character from the end of the build number).

**If it does not start:** hold Volume Down while U-Boot starts and pick
fastboot; `fastboot boot` with the installer image gives the shell back.

## Build

Samsung's firmware is not redistributable, so it is not here: you extract it
from your own stock firmware. For the same reason the release cannot build
this image yet.

1. Make the firmware package's tarball, on Linux:

   ```sh
   git clone https://github.com/noas-slopware/linux-zflip3
   cd linux-zflip3
   tools/extract-qcom-firmware.sh BL_*.tar.md5 --out fw adsp cdsp slpi ipa_fws a660_zap vpu20_4v
   tools/extract-qcom-firmware.sh CP_*.tar.md5 --fat modem.bin --out fw modem
   tar -xf AP_*.tar.md5 super.img.lz4 && lz4 -d super.img.lz4
   simg2img super.img super.raw && lpunpack -p vendor super.raw .
   F=/path/to/cheip-os/devices/samsung-b2q/firmware
   sh $F/extract.sh fw/usr/lib/firmware/qcom/sm8350/Samsung/b2q vendor.img $F/firmware-samsung-b2q-2026.08.tar.gz
   ```
2. Build, from the cheip-os folder:

   ```sh
   sh scripts/pmaports-cheip.sh
   sh devices/samsung-b2q/build.sh
   pmbootstrap config device samsung-b2q
   pmbootstrap install --zap --no-sparse --add cheip-device-samsung-b2q
   pmbootstrap export out     # out/samsung-b2q.img and out/boot.img
   ```

## What's here

- [`device-samsung-b2q/`](device-samsung-b2q): the pmaports device package.
  Kernel updates write `recovery`; U-Boot in `boot` is never touched.
- [`kernel/`](kernel): `linux-samsung-b2q`, the linux-zflip3 series plus
  1. the outer panel paced by the display controller's timer (its own sync
     signal never arrives),
  2. stock's USB PHY tuning (without it a phone-to-phone cable link failed),
  3. a cable to another phone or a computer makes the Flip3 the USB device,
  4. the outer touch controller powered off again when it fails to start.
- [`firmware/`](firmware): the firmware package, without the files.
- [`pkg/`](pkg): `cheip-device-samsung-b2q`: factory addresses, sensors, the SIM
  session, sound, growing the system, the shell's settings.
- [`install/`](install): `install.py` for the computer, and the part it runs on
  the phone.
- [`build.sh`](build.sh), [`install.json`](install.json),
  [`device.json`](device.json).

The kernel patches are GPL-2.0-only. The files taken from linux-zflip3's
`userspace/` (sensors, SIM, addresses, sound profiles) are MIT, see
[`LICENSE.MIT.txt`](LICENSE.MIT.txt).
