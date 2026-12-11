# Lumia 636 (`microsoft-moneypenny-lte`)

RM-1027: MSM8926 (Snapdragon 400, four Cortex-A7), 1 GB RAM, Adreno 305,
480×854. It is the Lumia 630/635/636/638 board ("moneypenny") on the SoC of
the Lumia 735, so it runs the 735's kernel, BootShim and lk1st unchanged;
only the device tree is its own. Status: **port**, tested on 0.6.35.

| Works | Not yet |
|---|---|
| Display (480×854, GPU) | Modem, suspend |
| Touch (Synaptics, I2C5) | Proximity (the touchscreen's, no Linux driver) |
| Four cores | Headphones, microphone (untested) |
| Auto-rotate (KX022 accelerometer) | Bluetooth pairing (untested) |
| Rear camera (5 MP SMIA + AF, photos & video) | |
| Charging; battery level from the voltage, as on the 735 | |
| Speaker (the 735's sound card) | |
| Vibration (LDO28) | |
| Power and volume keys | |
| USB network, SSH | |
| Wi-Fi | |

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

## Known issues

- The 480x854 panel needs the shared screen-size change (branch
  `lumia-panel-size`: the MDP pipe backend reads the panel size from DRM,
  `cheip-session` scales to 360 points from any connected connector).
  Without it the shell draws 720x1280 and the screen shows a cropped corner.
- Auto-rotate needs the shared rotate change (branch `kionix-accel-matrix`:
  the shell reads the Kionix's `in_accel_mount_matrix`). Without it
  landscape comes out upside down.
- Connecting to a protected Wi-Fi network from Settings needs the shared
  Wi-Fi change (branch `wifi-connect-as-user`): the shell runs as `cheip`
  and cannot write the NetworkManager profile itself, `cheip-helper
  wifi-add` writes it. Without it the connection fails with the right
  password.
- The sound card ("Lumia 735") registers about two minutes after boot;
  sounds before that are silent. The volume slider plays no sample; the
  ringtone list does.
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
  or flash LED.
