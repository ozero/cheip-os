# Lumia 636 (`microsoft-moneypenny-lte`): notes

Development notes, known issues and hardware details. The install and build
steps are in [README.md](README.md).

## Known issues

- **Sound card** ("Lumia 735") registers about 80 seconds after boot; sounds
  before that are silent.
- **Device tree name:** the tree is stored as
  `qcom-msm8926-microsoft-superman-lte.dtb`, the name `extlinux.conf` and
  `cheip-bootfix` expect. A kernel update over the air brings the stock 735
  tree back; `cheip-bootfix` patches it, so the phone still boots, without
  touch until the per-device tree name exists.
- **Edit the stock tree, never a tree already through `dtb-lumia.py`:**
  decompiling it turns `cpu-release-addr` into a string and the phone boots
  on one core.
- **dtc 1.7.0** writes string lists in a way that breaks the accelerometer's
  mount matrix; `dtb.py` stops on dtc older than 1.7.1.
- **Recovery:** if something talks to the lk1st fastboot device in its
  six-second window, lk1st stays in fastboot; `fastboot continue` boots
  Cheip OS.
- **Emergency calls** (`110` / `118` / `119` / `112` / `911`) are blocked and
  not supported on this phone. Do not rely on it as the only phone.
- **Charging on an OTA / bootfix re-run:** `scripts/dtb-lumia.py` runs again
  on the phone (overclock/deep-sleep switch, kernel update). The 636 needs a
  shared hook to keep the BL-5H charger values after that run; the device tree
  built by `dtb.py` and `--charger` are correct.
- **Device files waiting for shared hooks:** the modem setup, phone daemon,
  XTRA helper and SIM activation/SSD decrypt scripts are installed by the
  device package, but their callers in `cheip-shell` / `cheip-firmware` are
  separate shared changes and are not in the stable integration branch yet.
- **Deep sleep and experiments:** `cheip_wake`/`cheip_idle`/`cheip_plug`/
  `cheip_fwcache`, device power safety nets, the USB cable wake (kernel patch
  0019), Japanese input and the camera ISP are in the fork's experimental
  branches (`rm1027-callsms`, `rm1027-deepsleep`, `rm1027-shell-all`,
  `japanese-input`, `lumia-vfe40-hw-isp`), not in this stable integration
  branch.
- **Not in this branch yet:** emergency call signalling is not supported;
  Bluetooth call audio (HFP/SCO), call hold/second call and the headset
  microphone are not implemented. Proximity has no Linux driver and there is
  no light sensor.

## Hardware notes

Variant `DEVICE_MONEYPENNY_TDLTE_CU`, SoC package `SOC_QC8X26_16K`.

- Touch: ACPI `TSC1`, I2C5 address 0x4B, interrupt GPIO 17, reset GPIO 16.
  Synaptics `PLG0248-01`.
- Display: `NOKIA_PANEL`, video mode left running by the UEFI (simpledrm +
  Cheip's MDP pipe backend).
- Vibrator: LDO28 (1.81–2.0 V, 150 mA); not the PMIC's vibrator output.
- Accelerometer: Kionix KX022-1020 at I2C0 0x1E, interrupt GPIO 63.
- Battery: Nokia BL-5H profile (1830 mAh, 850 mA, 4.20 V / 4.10 V).
- Rear camera: 5 MP SMIA on CCI bus 0 at 0x10, wired to MSM8226 CAMSS
  (csiphy0, 2 data lanes).
- No front camera, no flash LED, no light sensor, no magnetometer.

## What is in this folder

- `device.json`: status and what works.
- `install.json`: the install steps the installer shows.
- `build.sh`: puts the 636 device tree in the shared image boot partition.
- `dtb.py`, `test_dtb.py`: device tree edits (sensors, backlight, camera,
  BL-5H charging) and their host tests.
- `kernel/`: this device's kernel patches and config additions:
  - `0012` PMIC WLED backlight fix
  - `0013`–`0017` MSM8226 CAMSS + SMIA/CCS + VFE 4.0
  - `0018`/`0020` WCD9306 headphone jack + RX routing
  - `config-additions`: WLED, camera and loopback audio options
- `pkg/`: device package (`APKBUILD`), helper scripts, OpenRC services,
  udev rule and host tests.
- `phone/`: Rust userspace VoLTE/IMS daemon source and its tests.

## Useful commands

Host tests (from the repository root):

```sh
(cd shell && cargo test --no-default-features --features screens --lib)
python3 -m unittest devices/microsoft-moneypenny-lte/test_dtb.py
(cd devices/microsoft-moneypenny-lte/pkg && \
 python3 -m unittest test_cheip_modem_setup test_cheip_jack test_cheip_xtra)
(cd devices/microsoft-moneypenny-lte/phone && cargo test --locked)
python3 tools/device_check.py devices/microsoft-moneypenny-lte
```

The phone's SSH/USB address used during bring-up was `dev@172.16.42.1`
(passwordless `doas`); the installer's shared address is documented in the
top-level Cheip OS docs.
