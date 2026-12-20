# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735, so it runs the 735's kernel, BootShim and lk1st unchanged;
only the device tree is its own. Status: **port**, tested on 0.6.35.

**Looking for a maintainer.** `ozero` made this port but has little time for
it and cannot promise to test new releases. Anyone with a 636 is welcome to
take it over.

| Works | Checked on (2026) |
|---|---|
| Display, 480×854, GPU (real size: needs #180) | 0.6.34 (Dec 10), 0.6.35 (Dec 12) |
| Touch (Synaptics, I2C5) | 0.6.34 (Dec 10) |
| Four cores | 0.6.34 (Dec 10) |
| USB network, SSH | 0.6.34 (Dec 10) |
| Auto-rotate (KX022; landscape right way up: needs #181) | 0.6.34 (Dec 10), 0.6.35 (Dec 12) |
| Charging; battery level from the voltage, as on the 735 | 0.6.34 (Dec 10) |
| Speaker (the 735's sound card) | 0.6.35 (Dec 10) |
| Vibration (LDO28) | 0.6.35 (Dec 10) |
| Power and volume keys | 0.6.35 (Dec 10) |
| Wi-Fi (WPA2) | 0.6.35 (Dec 10), with a fix like the one in 0.6.36 |
| Bluetooth headphones (A2DP) | 0.6.35 (Dec 10), with sound changes not sent here yet |
| Automatic sleep; power key and alarms wake it (package below) | 0.6.35 (Dec 12), with a shell built from 0.6.42 |

All on one RM-1027, with the maintainer's own builds of the shell on top of
that version.

**0.6.42, nothing but the official image and `build.sh` (Dec 12):** it starts
from the microSD and shows the setup. The log has the four cores, GPU, touch
controller, accelerometer, vibrator, Wi-Fi and the sound card up. The setup's
button is outside the screen, so nobody gets past the first page until #180
is in; nothing after it was tried on 0.6.42.

Not in the official system yet, but working on this phone with the
maintainer's own changes to the shared kernel and shell:

| Needs a shared change | Checked on (2026) |
|---|---|
| Brightness slider, backlight off with the screen (WLED driver and a fix to it) | 0.6.35 (Dec 11) |
| Rear camera (CAMSS and CCS drivers, a camera path in the shell, more in the device tree) | 0.6.35 (Dec 12) |
| Mobile data, LTE band 3 (modem firmware decrypted at the first starts, SIM activation, a call to `cheip-modem-setup` from `cheip-firmware`, a SIM with PIN2 no longer taken for locked) | 0.6.35 (Dec 12) |

Not yet: calls (a call on an LTE-only network was refused by the modem,
Dec 12), proximity (the touchscreen's, no Linux driver). Not tested: SMS,
headphone jack, microphone. Never: automatic brightness, the phone has no
light sensor.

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

What has been done on a 636 (0.6.34, Dec 10 2026): the boot menu entry was
added from Linux with the install page's own code (`site/bcd.mjs`) on the
EFIESP partition in Mass Storage mode, and the image was written over
fastboot with the card in the phone. On Dec 12 the 0.6.42 image was written
with a card reader. The install page itself has not been tried with a 636.

**Automatic sleep** needs the phone's own package, built with each release
once this folder is in:
`doas apk add cheip-device-microsoft-moneypenny-lte`.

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
- [`pkg/`](pkg/): the package `cheip-device-microsoft-moneypenny-lte`, with
  `cheip-sleep` (suspend-to-idle). The shell calls it after 30 s with the
  screen off; it stays awake on a cable, while sound plays, while packages
  install and while the modem is registered. Log: `/var/log/cheip-sleep.txt`;
  `touch /var/lib/cheip/no-sleep` switches it off. And `cheip-modem-setup`:
  copies the APN of the saved mobile connection to the modem and makes it
  data centric, before its radio goes on. It does nothing until
  `cheip-firmware` calls it (shared change, above).
- [`build.sh`](build.sh): puts that tree in the boot partition of the shared
  image.

## Known issues

- **The phone cannot be used without the shared screen-size change (#180).**
  The shell draws 720x1280, the 480x854 screen shows a cropped corner and the
  first setup page has its button outside it (0.6.42).
- Auto-rotate needs the shared rotate change (#181). Without it landscape
  comes out upside down.
- The backlight stays as bright as the UEFI left it, with the screen off
  too, and the brightness cannot be set: the tree has its node (PM8226
  WLED), the shared kernel is built without `BACKLIGHT_QCOM_WLED`. With the
  driver on and its two-string register bug fixed the slider is smooth
  (0.6.35, own kernel, Dec 11).
- An alarm or a timer rings with the screen black until the power key is
  pressed, asleep or not. Needs a shared change (#185).
- Asleep, Wi-Fi is off: messages arrive when the phone wakes, at the latest
  after an hour. It is back about 1.5 s after waking (0.6.35, Dec 12).
- The power saved by sleeping has not been measured. The cores only reach
  WFI, not a deeper state.
- The sound card ("Lumia 735") registers late, about 80 seconds after boot on
  0.6.42 and two minutes on 0.6.35; sounds before that are silent.
- Wi-Fi fails to start a few times in the first minute of the first boot,
  then comes up by itself (0.6.42).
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
